use super::*;

use fero_protocol::interaction::{EmergencyTakeoverReason, InteractionConfig, InteractionMode};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn autopilot_config() -> InteractionConfig {
    InteractionConfig {
        enabled: true,
        default_mode: InteractionMode::Autopilot,
        confirm_destructive_secs: 1,
        ..InteractionConfig::default()
    }
}

#[tokio::test]
async fn three_parallel_agents_acquire_lease_sequentially_without_overlap() {
    let bus = EventBus::memory_only();
    let mut rx = bus.subscribe();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let active = Arc::new(AtomicUsize::new(0));
    let max_concurrent = Arc::new(AtomicUsize::new(0));
    let order = Arc::new(Mutex::new(Vec::<String>::new()));

    let mut handles = Vec::new();
    for idx in 1..=3 {
        let arb = Arc::clone(&arbiter);
        let active_c = Arc::clone(&active);
        let max_c = Arc::clone(&max_concurrent);
        let order_c = Arc::clone(&order);
        handles.push(tokio::spawn(async move {
            let agent_id = format!("agent-{idx}");
            let lease = arb.acquire_input_lease(&agent_id).await.expect("acquire");
            let now_active = active_c.fetch_add(1, Ordering::SeqCst) + 1;
            max_c.fetch_max(now_active, Ordering::SeqCst);
            if let Ok(mut o) = order_c.lock() {
                o.push(agent_id);
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
            active_c.fetch_sub(1, Ordering::SeqCst);
            lease.release().await;
        }));
    }

    for h in handles {
        h.await.expect("task join");
    }

    assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
    assert_eq!(order.lock().expect("order lock").len(), 3);

    let mut lease_events = 0usize;
    while let Ok(env) = rx.try_recv() {
        if matches!(env.event, DaemonEvent::InteractionLeaseChanged { .. }) {
            lease_events += 1;
        }
    }
    assert!(lease_events >= 3);
}

#[tokio::test]
async fn guide_mode_rejects_input_lease_with_actionable_message() {
    let bus = EventBus::memory_only();
    let cfg = InteractionConfig {
        enabled: true,
        default_mode: InteractionMode::Guide,
        ..InteractionConfig::default()
    };
    let arbiter = InteractionArbiter::new(cfg, bus);

    let err = match arbiter.acquire_input_lease("agent-guide").await {
        Ok(_) => panic!("expected Guide mode to reject physical input lease"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(msg.contains("Guide"));
    assert!(msg.contains("fi_annotate"));
}

#[tokio::test]
async fn emergency_stop_revokes_active_and_queued_waiters_under_50ms() {
    for reason in [
        EmergencyTakeoverReason::UserMouseMove,
        EmergencyTakeoverReason::VoiceInterrupt,
    ] {
        let bus = EventBus::memory_only();
        let arbiter = InteractionArbiter::new(autopilot_config(), bus);

        let active_lease = arbiter
            .acquire_input_lease("agent-1")
            .await
            .expect("holder lease");
        let token = active_lease.token();

        let arb2 = Arc::clone(&arbiter);
        let w2 = tokio::spawn(async move { arb2.acquire_input_lease("agent-2").await });
        let arb3 = Arc::clone(&arbiter);
        let w3 = tokio::spawn(async move { arb3.acquire_input_lease("agent-3").await });

        // Yield briefly so w2 and w3 enter the FIFO queue.
        tokio::time::sleep(Duration::from_millis(5)).await;

        let started = Instant::now();
        arbiter.emergency_stop(reason).await;
        let r2 = w2.await.expect("w2 join");
        let r3 = w3.await.expect("w3 join");
        let elapsed = started.elapsed();

        assert!(token.is_cancelled());
        assert!(active_lease.is_cancelled());
        assert!(r2.is_err());
        assert!(r3.is_err());
        assert_eq!(arbiter.state_snapshot(), InteractionState::PausedByUser);
        assert!(
            elapsed < Duration::from_millis(50),
            "emergency_stop took {:?}",
            elapsed
        );
    }
}

#[test]
fn destructive_action_detector_catches_keywords_and_keys() {
    assert!(InteractionArbiter::is_destructive_action("Satın Al", &[]));
    assert!(InteractionArbiter::is_destructive_action(
        "Delete Account",
        &[]
    ));
    assert!(InteractionArbiter::is_destructive_action(
        "",
        &["Shift".to_string(), "Delete".to_string()]
    ));
    assert!(!InteractionArbiter::is_destructive_action(
        "Open Settings",
        &["Ctrl".to_string(), "S".to_string()]
    ));
}

#[tokio::test]
async fn four_parallel_agents_get_distinct_colors_from_palette() {
    let bus = EventBus::memory_only();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let mut colors = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for idx in 1..=4 {
        let ident = arbiter.ensure_agent_identity(&format!("sub-{idx}")).await;
        assert!(AGENT_PALETTE.contains(&ident.color_hex.as_str()));
        assert!(!ident.display_name.is_empty());
        colors.insert(ident.color_hex);
        names.insert(ident.display_name);
    }
    assert_eq!(colors.len(), 4);
    assert_eq!(names.len(), 4);
    assert_eq!(arbiter.roster_snapshot().len(), 4);
}

#[tokio::test]
async fn claim_identity_updates_roster_and_style_for_cursor_and_annotations() {
    let bus = EventBus::memory_only();
    let mut rx = bus.subscribe();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let initial = arbiter.ensure_agent_identity("agent-a").await;
    assert_eq!(initial.display_name, "Nova");

    let claimed = arbiter
        .claim_identity("agent-a", "  Scout  ", Some("UI Inspector"))
        .await;
    assert_eq!(claimed.display_name, "Scout");
    assert_eq!(claimed.short_role.as_deref(), Some("UI Inspector"));
    assert_eq!(claimed.color_hex, initial.color_hex);

    let (style_color, style_name) = arbiter.agent_style("agent-a");
    assert_eq!(style_color, claimed.color_hex);
    assert_eq!(style_name, "Scout");

    let mut saw_claimed_roster = false;
    while let Ok(env) = rx.try_recv() {
        if let DaemonEvent::InteractionRosterUpdated { agents } = env.event {
            if agents
                .iter()
                .any(|a| a.agent_id == "agent-a" && a.display_name == "Scout")
            {
                saw_claimed_roster = true;
            }
        }
    }
    assert!(saw_claimed_roster);
}

#[tokio::test]
async fn duplicate_names_are_deduplicated_case_insensitively() {
    let bus = EventBus::memory_only();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let a1 = arbiter.claim_identity("a1", "Scout", None).await;
    let a2 = arbiter.claim_identity("a2", "scout", None).await;
    let a3 = arbiter.claim_identity("a3", "SCOUT", None).await;

    assert_eq!(a1.display_name, "Scout");
    assert_eq!(a2.display_name, "scout-2");
    assert_eq!(a3.display_name, "SCOUT-3");
}

#[tokio::test]
async fn releasing_agent_returns_color_to_pool() {
    let bus = EventBus::memory_only();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let a1 = arbiter.ensure_agent_identity("a1").await;
    let freed_color = a1.color_hex.clone();

    // Occupy the remaining 7 slots so only `freed_color` will be left after releasing `a1`.
    for idx in 2..=8 {
        arbiter.ensure_agent_identity(&format!("a{idx}")).await;
    }
    arbiter.release_agent("a1").await;

    let a9 = arbiter.ensure_agent_identity("a9").await;
    assert_eq!(a9.color_hex, freed_color);
    assert_eq!(arbiter.roster_snapshot().len(), 8);
}

#[tokio::test]
async fn keyboard_leases_run_concurrently_for_different_windows() {
    let bus = EventBus::memory_only();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let lease1 = arbiter
        .acquire_keyboard_lease("agent-1", Some(1001))
        .await
        .expect("agent-1 lease on hwnd 1001");
    let lease2 = arbiter
        .acquire_keyboard_lease("agent-2", Some(2002))
        .await
        .expect("agent-2 lease on hwnd 2002 concurrently");

    lease1.release().await;
    lease2.release().await;
}

#[tokio::test]
async fn keyboard_leases_queue_fifo_for_same_window_and_global() {
    let bus = EventBus::memory_only();
    let arbiter = InteractionArbiter::new(autopilot_config(), bus);

    let lease1 = arbiter
        .acquire_keyboard_lease("agent-1", Some(1001))
        .await
        .expect("agent-1 lease on hwnd 1001");

    let arb_clone = Arc::clone(&arbiter);
    let waiter = tokio::spawn(async move {
        let l2 = arb_clone
            .acquire_keyboard_lease("agent-2", Some(1001))
            .await
            .expect("agent-2 waits and acquires hwnd 1001");
        l2.release().await;
    });

    tokio::task::yield_now().await;
    assert!(!waiter.is_finished(), "agent-2 must queue behind agent-1");

    lease1.release().await;
    waiter.await.expect("agent-2 finishes cleanly");
}
