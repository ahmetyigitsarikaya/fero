//! FeroInteraction Core Engine: Windows UI Automation, 720p Frame-Diff Capture,
//! Multi-Agent Input Lease Arbiter, Bezier `SendInput`, and Low-Level Safety Hooks.

pub mod arbiter;
pub mod capture;
pub mod hook;
pub mod input;
pub mod provider;
pub mod uia;

use std::sync::{Arc, Mutex};

use fero_protocol::interaction::{
    EmergencyTakeoverReason, InteractionConfig, InteractionMode, InteractionState,
};

use crate::bus::EventBus;

use self::arbiter::InteractionArbiter;
use self::hook::{install_safety_hook, SafetyHookGuard};

/// Top-level manager for FeroInteraction lifecycle, arbiter coordination, and safety hook arming.
#[derive(Clone)]
pub struct InteractionManager {
    arbiter: Arc<InteractionArbiter>,
    hook_guard: Arc<Mutex<Option<SafetyHookGuard>>>,
}

impl InteractionManager {
    pub fn new(config: InteractionConfig, bus: EventBus) -> Self {
        Self {
            arbiter: InteractionArbiter::new(config, bus),
            hook_guard: Arc::new(Mutex::new(None)),
        }
    }

    pub fn arbiter(&self) -> &Arc<InteractionArbiter> {
        &self.arbiter
    }

    pub fn config(&self) -> InteractionConfig {
        self.arbiter.config_snapshot()
    }

    pub fn state(&self) -> InteractionState {
        self.arbiter.state_snapshot()
    }

    pub async fn status(&self) -> serde_json::Value {
        let cfg = self.arbiter.config_snapshot();
        let state = self.arbiter.state_snapshot();
        let (holder, queued) = self.arbiter.lease_snapshot();
        let roster = self.arbiter.roster_snapshot();
        let tool_count = self::provider::InteractionProvider::tool_specs().len();
        serde_json::json!({
            "enabled": cfg.enabled,
            "mode": cfg.default_mode,
            "state": state,
            "config": cfg,
            "holder_agent_id": holder,
            "queued_agents": queued,
            "roster": roster,
            "tool_count": tool_count,
        })
    }

    pub async fn update_config(&self, cfg: InteractionConfig) {
        if !cfg.enabled || cfg.default_mode != InteractionMode::Autopilot {
            self.disarm_safety_hook();
        }
        self.arbiter.update_config(cfg).await;
    }

    pub async fn clear_annotations(&self, agent_id: Option<&str>) {
        self.arbiter.clear_annotations(agent_id).await;
    }

    pub async fn release_agent(&self, agent_id: &str) {
        self.arbiter.release_agent(agent_id).await;
    }

    pub async fn set_mode(&self, mode: InteractionMode) {
        if mode != InteractionMode::Autopilot {
            self.disarm_safety_hook();
        }
        self.arbiter.set_mode(mode).await;
    }

    pub async fn set_enabled(&self, enabled: bool) {
        if !enabled {
            self.disarm_safety_hook();
        }
        self.arbiter.set_enabled(enabled).await;
    }

    pub async fn emergency_stop(&self, reason: EmergencyTakeoverReason) {
        self.disarm_safety_hook();
        self.arbiter.emergency_stop(reason).await;
    }

    pub async fn resume(&self) {
        self.arbiter.resume().await;
    }

    pub async fn confirm_action(&self, action_id: &str, approved: bool) -> bool {
        self.arbiter.confirm_action(action_id, approved).await
    }

    /// Arm the low-level Win32 mouse/keyboard safety hook while `Autopilot` is acting.
    pub fn arm_safety_hook(&self) {
        let cfg = self.arbiter.config_snapshot();
        if !cfg.enabled || cfg.default_mode != InteractionMode::Autopilot {
            return;
        }
        let mut guard = match self.hook_guard.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.is_some() {
            return;
        }

        let arbiter = Arc::clone(&self.arbiter);
        let rt_handle = tokio::runtime::Handle::try_current().ok();
        let cb: Arc<dyn Fn(EmergencyTakeoverReason) + Send + Sync> = Arc::new(move |reason| {
            let arb = Arc::clone(&arbiter);
            if let Some(ref handle) = rt_handle {
                handle.spawn(async move {
                    arb.emergency_stop(reason).await;
                });
            }
        });
        *guard = Some(install_safety_hook(cb));
    }

    /// Disarm the low-level Win32 safety hook when idle or paused.
    pub fn disarm_safety_hook(&self) {
        let taken = match self.hook_guard.lock() {
            Ok(mut g) => g.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop(taken);
    }
}
