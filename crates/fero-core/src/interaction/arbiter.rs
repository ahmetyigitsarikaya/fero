//! `InteractionArbiter` and RAII `DesktopInputLease` coordinating multi-agent
//! desktop input turns, per-agent accent palettes, destructive-action confirmations,
//! UIA element caching, frame-diff state, and sub-5ms emergency takeover.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fero_protocol::interaction::{
    AgentIdentity, EmergencyTakeoverReason, InteractionConfig, InteractionMode, InteractionRect,
    InteractionState,
};
use fero_protocol::DaemonEvent;
use tokio::sync::{oneshot, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bus::EventBus;
use crate::error::{CoreError, Result};

const AGENT_PALETTE: [&str; 8] = [
    "#22D3EE", "#A855F7", "#10B981", "#F59E0B", "#F43F5E", "#38BDF8", "#84CC16", "#FB7185",
];

const FALLBACK_NAMES: [&str; 8] = [
    "Nova", "Atlas", "Vega", "Koda", "Echo", "Lyra", "Orion", "Zeta",
];

struct ArbiterInner {
    config: InteractionConfig,
    state: InteractionState,
    generation: u64,
    stop_token: CancellationToken,
    holder: Option<String>,
    queue: VecDeque<String>,
    identities: HashMap<String, AgentIdentity>,
    available_colors: VecDeque<String>,
    color_overflow_seq: usize,
    last_cursor: HashMap<String, (f64, f64)>,
    last_target_hwnd: HashMap<String, isize>,
    keyboard_holders: HashMap<Option<isize>, String>,
    keyboard_queues: HashMap<Option<isize>, VecDeque<String>>,
    uia_elements: HashMap<String, InteractionRect>,
    prev_capture_frame: Option<Vec<u8>>,
    pending_confirms: HashMap<String, oneshot::Sender<bool>>,
}

/// Central arbiter for FeroInteraction desktop control, lease scheduling, and safety takeover.
pub struct InteractionArbiter {
    bus: EventBus,
    inner: Mutex<ArbiterInner>,
    notify: Notify,
    keyboard_notify: Notify,
}

/// RAII lease granting keyboard access for a specific target window (`Some(hwnd)`) or
/// globally (`None`). Different windows run concurrently; same-window and global requests
/// serialize cleanly in FIFO order.
pub struct KeyboardLeaseGuard {
    arbiter: Arc<InteractionArbiter>,
    agent_id: String,
    target_hwnd: Option<isize>,
    token: CancellationToken,
    released: bool,
}

impl KeyboardLeaseGuard {
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    pub async fn release(mut self) {
        self.released = true;
        self.arbiter
            .release_keyboard_lease_async(&self.agent_id, self.target_hwnd)
            .await;
    }
}

impl Drop for KeyboardLeaseGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        if let Some(roster) = self
            .arbiter
            .release_keyboard_lease_sync(&self.agent_id, self.target_hwnd)
        {
            self.arbiter.keyboard_notify.notify_waiters();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let bus = self.arbiter.bus.clone();
                handle.spawn(async move {
                    bus.broadcast_live(
                        None,
                        DaemonEvent::InteractionRosterUpdated { agents: roster },
                    )
                    .await;
                });
            }
        } else {
            self.arbiter.keyboard_notify.notify_waiters();
        }
    }
}

/// RAII lease granting exclusive desktop input (`SendInput`) to a single agent.
/// Dropping the lease automatically releases the turn and wakes the next queued agent.
pub struct DesktopInputLease {
    arbiter: Arc<InteractionArbiter>,
    agent_id: String,
    token: CancellationToken,
    released: bool,
}

impl DesktopInputLease {
    /// Returns the cancellation token that fires immediately on emergency takeover.
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// Returns `true` if emergency takeover has revoked this lease.
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Explicitly release the lease and emit `InteractionLeaseChanged`.
    pub async fn release(mut self) {
        self.released = true;
        self.arbiter.release_lease_async(&self.agent_id).await;
    }
}

impl Drop for DesktopInputLease {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        if let Some((holder, queued, roster)) = self.arbiter.release_lease_sync(&self.agent_id) {
            self.arbiter.notify.notify_waiters();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let bus = self.arbiter.bus.clone();
                handle.spawn(async move {
                    bus.broadcast_live(
                        None,
                        DaemonEvent::InteractionLeaseChanged {
                            holder_agent_id: holder,
                            queued_agents: queued,
                        },
                    )
                    .await;
                    if let Some(agents) = roster {
                        bus.broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                            .await;
                    }
                });
            }
        }
    }
}

type ReleaseLeaseResult = (Option<String>, Vec<String>, Option<Vec<AgentIdentity>>);

impl InteractionArbiter {
    pub fn new(config: InteractionConfig, bus: EventBus) -> Arc<Self> {
        let sanitized = config.sanitized();
        Arc::new(Self {
            bus,
            inner: Mutex::new(ArbiterInner {
                config: sanitized,
                state: InteractionState::Idle,
                generation: 0,
                stop_token: CancellationToken::new(),
                holder: None,
                queue: VecDeque::new(),
                identities: HashMap::new(),
                available_colors: AGENT_PALETTE.iter().map(|c| (*c).to_string()).collect(),
                color_overflow_seq: 0,
                last_cursor: HashMap::new(),
                last_target_hwnd: HashMap::new(),
                keyboard_holders: HashMap::new(),
                keyboard_queues: HashMap::new(),
                uia_elements: HashMap::new(),
                prev_capture_frame: None,
                pending_confirms: HashMap::new(),
            }),
            notify: Notify::new(),
            keyboard_notify: Notify::new(),
        })
    }

    pub fn bus(&self) -> &EventBus {
        &self.bus
    }

    pub fn config_snapshot(&self) -> InteractionConfig {
        match self.inner.lock() {
            Ok(g) => g.config.clone(),
            Err(poisoned) => poisoned.into_inner().config.clone(),
        }
    }

    pub fn lease_snapshot(&self) -> (Option<String>, Vec<String>) {
        match self.inner.lock() {
            Ok(g) => (g.holder.clone(), g.queue.iter().cloned().collect()),
            Err(poisoned) => {
                let g = poisoned.into_inner();
                (g.holder.clone(), g.queue.iter().cloned().collect())
            }
        }
    }

    pub async fn update_config(&self, cfg: InteractionConfig) {
        let sanitized = cfg.sanitized();
        let state = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.config = sanitized.clone();
            guard.state
        };
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled: sanitized.enabled,
                    mode: sanitized.default_mode,
                    state,
                },
            )
            .await;
    }

    pub async fn clear_annotations(&self, agent_id: Option<&str>) {
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionAnnotationClear {
                    agent_id: agent_id.map(str::to_string),
                },
            )
            .await;
    }

    pub fn record_target_hwnd(&self, agent_id: &str, hwnd: isize) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.last_target_hwnd.insert(agent_id.to_string(), hwnd);
    }

    pub fn last_target_hwnd(&self, agent_id: &str) -> Option<isize> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.last_target_hwnd.get(agent_id).copied()
    }

    /// Acquire a per-window (`Some(hwnd)`) or global (`None`) keyboard lease.
    /// Agents typing into different windows run concurrently; agents targeting the same
    /// window or global keyboard serialize cleanly in FIFO order.
    pub async fn acquire_keyboard_lease(
        self: &Arc<Self>,
        agent_id: &str,
        target_hwnd: Option<isize>,
    ) -> Result<KeyboardLeaseGuard> {
        loop {
            let notified = self.keyboard_notify.notified();
            let token = {
                let guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if !guard.config.enabled || guard.config.default_mode != InteractionMode::Autopilot
                {
                    return Err(CoreError::PermissionDenied(
                        "FeroInteraction klavye girişi yalnızca Otopilot (Autopilot) modunda izinlidir".into(),
                    ));
                }
                if guard.state == InteractionState::PausedByUser || guard.stop_token.is_cancelled()
                {
                    return Err(CoreError::PermissionDenied(
                        "FeroInteraction kullanıcı tarafından duraklatıldı".into(),
                    ));
                }
                guard.stop_token.clone()
            };

            let acquired: Option<(KeyboardLeaseGuard, Option<Vec<AgentIdentity>>)> = {
                let mut guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                Self::ensure_identity_locked(&mut guard, agent_id);
                let queue = guard.keyboard_queues.entry(target_hwnd).or_default();
                if !queue.iter().any(|id| id == agent_id) {
                    queue.push_back(agent_id.to_string());
                }

                let is_head = guard
                    .keyboard_queues
                    .get(&target_hwnd)
                    .and_then(|q| q.front())
                    .map(|id| id == agent_id)
                    .unwrap_or(false);

                let blocked = match target_hwnd {
                    None => !guard.keyboard_holders.is_empty(),
                    Some(h) => {
                        guard.keyboard_holders.contains_key(&Some(h))
                            || guard.keyboard_holders.contains_key(&None)
                    }
                };

                if is_head && !blocked {
                    if let Some(q) = guard.keyboard_queues.get_mut(&target_hwnd) {
                        q.pop_front();
                    }
                    guard
                        .keyboard_holders
                        .insert(target_hwnd, agent_id.to_string());
                    let mut roster_changed = false;
                    if let Some(ident) = guard.identities.get_mut(agent_id) {
                        if ident.queued || ident.state != InteractionState::Acting {
                            ident.queued = false;
                            ident.state = InteractionState::Acting;
                            roster_changed = true;
                        }
                    }
                    let roster_opt = if roster_changed {
                        Some(Self::build_roster_locked(&guard))
                    } else {
                        None
                    };
                    Some((
                        KeyboardLeaseGuard {
                            arbiter: Arc::clone(self),
                            agent_id: agent_id.to_string(),
                            target_hwnd,
                            token: guard.stop_token.clone(),
                            released: false,
                        },
                        roster_opt,
                    ))
                } else {
                    if let Some(ident) = guard.identities.get_mut(agent_id) {
                        ident.queued = true;
                    }
                    None
                }
            };

            if let Some((lease, roster_opt)) = acquired {
                if let Some(agents) = roster_opt {
                    self.bus
                        .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                        .await;
                }
                return Ok(lease);
            }

            tokio::select! {
                biased;
                _ = token.cancelled() => {
                    let mut guard = match self.inner.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if let Some(q) = guard.keyboard_queues.get_mut(&target_hwnd) {
                        q.retain(|id| id != agent_id);
                    }
                    if let Some(ident) = guard.identities.get_mut(agent_id) {
                        ident.queued = false;
                    }
                    return Err(CoreError::PermissionDenied(
                        "acil devralma nedeniyle klavye sırası iptal edildi".into(),
                    ));
                }
                _ = notified => {}
            }
        }
    }

    fn release_keyboard_lease_sync(
        &self,
        agent_id: &str,
        target_hwnd: Option<isize>,
    ) -> Option<Vec<AgentIdentity>> {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut changed = false;
        if guard
            .keyboard_holders
            .get(&target_hwnd)
            .map(|id| id == agent_id)
            .unwrap_or(false)
        {
            guard.keyboard_holders.remove(&target_hwnd);
            changed = true;
        }
        if let Some(q) = guard.keyboard_queues.get_mut(&target_hwnd) {
            let before = q.len();
            q.retain(|id| id != agent_id);
            if q.len() != before {
                changed = true;
            }
        }
        if let Some(ident) = guard.identities.get_mut(agent_id) {
            if ident.queued || ident.state == InteractionState::Acting {
                ident.queued = false;
                ident.state = InteractionState::Idle;
                changed = true;
            }
        }
        if changed {
            Some(Self::build_roster_locked(&guard))
        } else {
            None
        }
    }

    async fn release_keyboard_lease_async(&self, agent_id: &str, target_hwnd: Option<isize>) {
        let roster_opt = self.release_keyboard_lease_sync(agent_id, target_hwnd);
        self.keyboard_notify.notify_waiters();
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }
    }

    pub fn state_snapshot(&self) -> InteractionState {
        match self.inner.lock() {
            Ok(g) => g.state,
            Err(poisoned) => poisoned.into_inner().state,
        }
    }

    fn build_roster_locked(guard: &ArbiterInner) -> Vec<AgentIdentity> {
        let mut agents: Vec<AgentIdentity> = guard.identities.values().cloned().collect();
        agents.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        agents
    }

    fn next_color_locked(guard: &mut ArbiterInner) -> String {
        if let Some(color) = guard.available_colors.pop_front() {
            return color;
        }
        let color = AGENT_PALETTE[guard.color_overflow_seq % AGENT_PALETTE.len()].to_string();
        guard.color_overflow_seq = guard.color_overflow_seq.saturating_add(1);
        color
    }

    fn return_color_locked(guard: &mut ArbiterInner, color_hex: &str) {
        if AGENT_PALETTE.contains(&color_hex)
            && !guard
                .identities
                .values()
                .any(|id| id.color_hex == color_hex)
            && !guard.available_colors.iter().any(|c| c == color_hex)
        {
            guard.available_colors.push_back(color_hex.to_string());
        }
    }

    fn is_name_taken_locked(guard: &ArbiterInner, candidate: &str, exclude_agent_id: &str) -> bool {
        guard.identities.iter().any(|(id, ident)| {
            id != exclude_agent_id && ident.display_name.eq_ignore_ascii_case(candidate)
        })
    }

    fn next_fallback_name_locked(guard: &ArbiterInner, exclude_agent_id: &str) -> String {
        for name in FALLBACK_NAMES {
            if !Self::is_name_taken_locked(guard, name, exclude_agent_id) {
                return name.to_string();
            }
        }
        let mut n = 1usize;
        loop {
            let candidate = format!("Agent-{n}");
            if !Self::is_name_taken_locked(guard, &candidate, exclude_agent_id) {
                return candidate;
            }
            n = n.saturating_add(1);
        }
    }

    fn sanitize_name(raw: &str) -> String {
        let cleaned: String = raw
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(24)
            .collect();
        cleaned.trim().to_string()
    }

    fn deduplicate_name_locked(guard: &ArbiterInner, base: &str, exclude_agent_id: &str) -> String {
        if !Self::is_name_taken_locked(guard, base, exclude_agent_id) {
            return base.to_string();
        }
        let mut suffix = 2usize;
        loop {
            let candidate = format!("{base}-{suffix}");
            if !Self::is_name_taken_locked(guard, &candidate, exclude_agent_id) {
                return candidate;
            }
            suffix = suffix.saturating_add(1);
        }
    }

    fn sync_queued_flags_locked(guard: &mut ArbiterInner) -> bool {
        let mut changed = false;
        for (id, ident) in guard.identities.iter_mut() {
            let is_queued = guard.queue.iter().any(|q| q == id);
            if ident.queued != is_queued {
                ident.queued = is_queued;
                changed = true;
            }
        }
        changed
    }

    fn ensure_identity_locked(guard: &mut ArbiterInner, agent_id: &str) -> (AgentIdentity, bool) {
        if let Some(existing) = guard.identities.get(agent_id) {
            return (existing.clone(), false);
        }
        let color_hex = Self::next_color_locked(guard);
        let display_name = Self::next_fallback_name_locked(guard, agent_id);
        let queued = guard.queue.iter().any(|id| id == agent_id);
        let ident = AgentIdentity {
            agent_id: agent_id.to_string(),
            display_name,
            color_hex,
            short_role: None,
            state: InteractionState::Idle,
            queued,
        };
        guard.identities.insert(agent_id.to_string(), ident.clone());
        (ident, true)
    }

    /// Return a deterministic snapshot of all currently active agent identities.
    pub fn roster_snapshot(&self) -> Vec<AgentIdentity> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        Self::build_roster_locked(&guard)
    }

    /// Ensure `agent_id` has an `AgentIdentity` (assigning a unique color and fallback name
    /// if new) and emit `InteractionRosterUpdated` when newly registered.
    pub async fn ensure_agent_identity(&self, agent_id: &str) -> AgentIdentity {
        let (ident, roster_opt) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let (ident, created) = Self::ensure_identity_locked(&mut guard, agent_id);
            let roster_opt = if created {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            (ident, roster_opt)
        };
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }
        ident
    }

    /// Claim or update a sanitized, deduplicated `display_name` and optional `short_role`
    /// for `agent_id`, emitting `InteractionRosterUpdated`.
    pub async fn claim_identity(
        &self,
        agent_id: &str,
        name: &str,
        short_role: Option<&str>,
    ) -> AgentIdentity {
        let (ident, roster) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let _ = Self::ensure_identity_locked(&mut guard, agent_id);
            let sanitized = Self::sanitize_name(name);
            let base = if sanitized.is_empty() {
                Self::next_fallback_name_locked(&guard, agent_id)
            } else {
                sanitized
            };
            let unique_name = Self::deduplicate_name_locked(&guard, &base, agent_id);
            let sanitized_role = short_role.map(Self::sanitize_name);

            if let Some(entry) = guard.identities.get_mut(agent_id) {
                entry.display_name = unique_name;
                if let Some(role) = sanitized_role {
                    entry.short_role = if role.is_empty() { None } else { Some(role) };
                }
            }
            let updated =
                guard
                    .identities
                    .get(agent_id)
                    .cloned()
                    .unwrap_or_else(|| AgentIdentity {
                        agent_id: agent_id.to_string(),
                        display_name: base,
                        color_hex: AGENT_PALETTE[0].to_string(),
                        short_role: None,
                        state: InteractionState::Idle,
                        queued: false,
                    });
            let roster = Self::build_roster_locked(&guard);
            (updated, roster)
        };

        self.bus
            .broadcast_live(
                None,
                DaemonEvent::InteractionRosterUpdated { agents: roster },
            )
            .await;
        ident
    }

    /// Release an agent from the active roster, returning its color to the pool and
    /// clearing any held/queued lease for `agent_id`.
    pub async fn release_agent(&self, agent_id: &str) {
        let (lease_snapshot, roster_opt) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.last_cursor.remove(agent_id);

            let mut lease_changed = false;
            if guard.holder.as_deref() == Some(agent_id) {
                guard.holder = None;
                lease_changed = true;
            }
            let prev_q_len = guard.queue.len();
            guard.queue.retain(|id| id != agent_id);
            if guard.queue.len() != prev_q_len {
                lease_changed = true;
            }

            let removed = guard.identities.remove(agent_id);
            if let Some(ref ident) = removed {
                Self::return_color_locked(&mut guard, &ident.color_hex);
            }
            let queued_changed = Self::sync_queued_flags_locked(&mut guard);

            let lease_snapshot = if lease_changed {
                Some((
                    guard.holder.clone(),
                    guard.queue.iter().cloned().collect::<Vec<_>>(),
                ))
            } else {
                None
            };
            let roster_opt = if removed.is_some() || queued_changed {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            (lease_snapshot, roster_opt)
        };

        if let Some((holder, queued)) = lease_snapshot {
            self.notify.notify_waiters();
            self.keyboard_notify.notify_waiters();
            self.bus
                .broadcast_live(
                    None,
                    DaemonEvent::InteractionLeaseChanged {
                        holder_agent_id: holder,
                        queued_agents: queued,
                    },
                )
                .await;
        }
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }
    }

    /// Record the latest cursor coordinates for `agent_id`.
    pub fn record_cursor_position(&self, agent_id: &str, x: f64, y: f64) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.last_cursor.insert(agent_id.to_string(), (x, y));
    }

    /// Return the last recorded cursor coordinates for `agent_id`, if any.
    pub fn last_cursor_position(&self, agent_id: &str) -> Option<(f64, f64)> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.last_cursor.get(agent_id).copied()
    }

    /// Assign or return a stable `(color_hex, display_name)` pair for `agent_id`.
    pub fn agent_style(&self, agent_id: &str) -> (String, String) {
        let (ident, roster_opt) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let (ident, created) = Self::ensure_identity_locked(&mut guard, agent_id);
            let roster_opt = if created {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            (ident, roster_opt)
        };
        if let Some(agents) = roster_opt {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let bus = self.bus.clone();
                handle.spawn(async move {
                    bus.broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                        .await;
                });
            }
        }
        (ident.color_hex, ident.display_name)
    }

    /// Update the latest UIA element bounding-box map (`e1..e80`).
    pub fn set_uia_elements(&self, elements: HashMap<String, InteractionRect>) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.uia_elements = elements;
    }

    /// Resolve a UIA element ID (`e1..e80`) from the latest `fi_inspect_ui` snapshot.
    pub fn resolve_element_rect(&self, element_id: &str) -> Option<InteractionRect> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.uia_elements.get(element_id).copied()
    }

    /// Snapshot all currently cached UIA element boxes for Set-of-Mark rendering.
    pub fn uia_boxes_snapshot(&self) -> Vec<(String, InteractionRect)> {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut list: Vec<(String, InteractionRect)> = guard
            .uia_elements
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list
    }

    /// Compare a new raw BGRA frame against the cached previous frame; returns the diff score.
    /// Updates the cached frame when `commit == true`.
    pub fn check_and_update_frame(&self, frame: &[u8], commit: bool) -> f64 {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let diff = match guard.prev_capture_frame.as_deref() {
            Some(prev) => crate::interaction::capture::compute_frame_diff(prev, frame),
            None => 1.0,
        };
        if commit {
            guard.prev_capture_frame = Some(frame.to_vec());
        }
        diff
    }

    /// Update the live `InteractionState` and emit `InteractionStateChanged` (and
    /// `InteractionRosterUpdated` if any agent identity state changed).
    pub async fn set_state(&self, next: InteractionState) {
        let (enabled, mode, changed, roster_opt) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let changed = guard.state != next;
            guard.state = next;
            let mut roster_changed = false;
            if next == InteractionState::PausedByUser || next == InteractionState::Idle {
                for ident in guard.identities.values_mut() {
                    if ident.state != next {
                        ident.state = next;
                        roster_changed = true;
                    }
                }
            }
            let roster_opt = if roster_changed {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            (
                guard.config.enabled,
                guard.config.default_mode,
                changed,
                roster_opt,
            )
        };
        if changed {
            let _ = self
                .bus
                .emit(
                    None,
                    DaemonEvent::InteractionStateChanged {
                        enabled,
                        mode,
                        state: next,
                    },
                )
                .await;
        }
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }
    }

    /// Update both the global `InteractionState` and `agent_id`'s roster state.
    pub async fn set_agent_state(&self, agent_id: &str, next: InteractionState) {
        let (enabled, mode, state_changed, roster_opt) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let state_changed = guard.state != next;
            guard.state = next;
            let (_, created) = Self::ensure_identity_locked(&mut guard, agent_id);
            let mut ident_changed = created;
            if let Some(ident) = guard.identities.get_mut(agent_id) {
                if ident.state != next {
                    ident.state = next;
                    ident_changed = true;
                }
            }
            let roster_opt = if ident_changed {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            (
                guard.config.enabled,
                guard.config.default_mode,
                state_changed,
                roster_opt,
            )
        };
        if state_changed {
            let _ = self
                .bus
                .emit(
                    None,
                    DaemonEvent::InteractionStateChanged {
                        enabled,
                        mode,
                        state: next,
                    },
                )
                .await;
        }
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }
    }

    /// Update `InteractionMode` (e.g. `Off`, `Guide`, `Autopilot`) and emit state event.
    pub async fn set_mode(&self, mode: InteractionMode) {
        let (enabled, state) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.config.default_mode = mode;
            if mode == InteractionMode::Off {
                guard.state = InteractionState::Idle;
            } else if guard.state == InteractionState::PausedByUser {
                guard.state = InteractionState::Idle;
                guard.stop_token = CancellationToken::new();
            }
            (guard.config.enabled, guard.state)
        };
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled,
                    mode,
                    state,
                },
            )
            .await;
    }

    /// Enable or disable FeroInteraction and emit `InteractionStateChanged`.
    pub async fn set_enabled(&self, enabled: bool) {
        let (mode, state) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.config.enabled = enabled;
            if !enabled {
                guard.state = InteractionState::Idle;
            } else if guard.state == InteractionState::PausedByUser {
                guard.state = InteractionState::Idle;
                guard.stop_token = CancellationToken::new();
            }
            (guard.config.default_mode, guard.state)
        };
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled,
                    mode,
                    state,
                },
            )
            .await;
    }

    /// Resume from `PausedByUser` with a fresh cancellation token generation.
    pub async fn resume(&self) {
        let (enabled, mode, state) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.generation = guard.generation.saturating_add(1);
            guard.stop_token = CancellationToken::new();
            guard.state = InteractionState::Idle;
            (guard.config.enabled, guard.config.default_mode, guard.state)
        };
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled,
                    mode,
                    state,
                },
            )
            .await;
    }

    /// Acquire the exclusive `DesktopInputLease` in strict FIFO order.
    pub async fn acquire_input_lease(
        self: &Arc<Self>,
        agent_id: &str,
    ) -> Result<DesktopInputLease> {
        let (immediate_lease, emit_snapshot, roster_opt, token) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };

            if !guard.config.enabled || guard.config.default_mode == InteractionMode::Off {
                return Err(CoreError::PermissionDenied(
                    "FeroInteraction devre dışı (Off); etkinleştirmeden fiziksel giriş yapılamaz."
                        .into(),
                ));
            }
            if guard.state == InteractionState::PausedByUser || guard.stop_token.is_cancelled() {
                return Err(CoreError::PermissionDenied(
                    "FeroInteraction kullanıcı tarafından duraklatıldı (PausedByUser).".into(),
                ));
            }
            if guard.config.default_mode == InteractionMode::Guide {
                return Err(CoreError::PermissionDenied(
                    "Rehber modundasın (Guide); fiziksel tıklama/yazma yerine fi_annotate ile kullanıcıya nereye tıklayacağını göster."
                        .into(),
                ));
            }

            let (_, created) = Self::ensure_identity_locked(&mut guard, agent_id);
            let token = guard.stop_token.clone();
            if guard.holder.is_none() && guard.queue.is_empty() {
                guard.holder = Some(agent_id.to_string());
                let queued_changed = Self::sync_queued_flags_locked(&mut guard);
                let queued: Vec<String> = guard.queue.iter().cloned().collect();
                let roster_opt = if created || queued_changed {
                    Some(Self::build_roster_locked(&guard))
                } else {
                    None
                };
                (
                    true,
                    Some((Some(agent_id.to_string()), queued)),
                    roster_opt,
                    token,
                )
            } else {
                if !guard.queue.iter().any(|id| id == agent_id)
                    && guard.holder.as_deref() != Some(agent_id)
                {
                    guard.queue.push_back(agent_id.to_string());
                }
                let queued_changed = Self::sync_queued_flags_locked(&mut guard);
                let queued: Vec<String> = guard.queue.iter().cloned().collect();
                let roster_opt = if created || queued_changed {
                    Some(Self::build_roster_locked(&guard))
                } else {
                    None
                };
                (
                    false,
                    Some((guard.holder.clone(), queued)),
                    roster_opt,
                    token,
                )
            }
        };

        if let Some((holder, queued)) = emit_snapshot {
            self.bus
                .broadcast_live(
                    None,
                    DaemonEvent::InteractionLeaseChanged {
                        holder_agent_id: holder,
                        queued_agents: queued,
                    },
                )
                .await;
        }
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }

        if immediate_lease {
            return Ok(DesktopInputLease {
                arbiter: Arc::clone(self),
                agent_id: agent_id.to_string(),
                token,
                released: false,
            });
        }

        loop {
            let notified = self.notify.notified();
            let acquired_or_err = {
                let mut guard = match self.inner.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };

                if guard.stop_token.is_cancelled() || guard.state == InteractionState::PausedByUser
                {
                    guard.queue.retain(|id| id != agent_id);
                    Self::sync_queued_flags_locked(&mut guard);
                    Err(CoreError::PermissionDenied(
                        "acil devralma (emergency takeover) nedeniyle giriş izni iptal edildi"
                            .into(),
                    ))
                } else if guard.holder.is_none()
                    && guard.queue.front().map(String::as_str) == Some(agent_id)
                {
                    guard.queue.pop_front();
                    guard.holder = Some(agent_id.to_string());
                    let queued_changed = Self::sync_queued_flags_locked(&mut guard);
                    let queued: Vec<String> = guard.queue.iter().cloned().collect();
                    let roster_opt = if queued_changed {
                        Some(Self::build_roster_locked(&guard))
                    } else {
                        None
                    };
                    Ok(Some((
                        DesktopInputLease {
                            arbiter: Arc::clone(self),
                            agent_id: agent_id.to_string(),
                            token: guard.stop_token.clone(),
                            released: false,
                        },
                        Some(agent_id.to_string()),
                        queued,
                        roster_opt,
                    )))
                } else {
                    Ok(None)
                }
            };

            match acquired_or_err {
                Err(err) => return Err(err),
                Ok(Some((lease, holder, queued, roster_opt))) => {
                    self.bus
                        .broadcast_live(
                            None,
                            DaemonEvent::InteractionLeaseChanged {
                                holder_agent_id: holder,
                                queued_agents: queued,
                            },
                        )
                        .await;
                    if let Some(agents) = roster_opt {
                        self.bus
                            .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                            .await;
                    }
                    return Ok(lease);
                }
                Ok(None) => {}
            }

            tokio::select! {
                biased;
                _ = token.cancelled() => {
                    let snapshot = {
                        let mut guard = match self.inner.lock() {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        let before = guard.queue.len();
                        guard.queue.retain(|id| id != agent_id);
                        if guard.queue.len() != before {
                            Some((guard.holder.clone(), guard.queue.iter().cloned().collect::<Vec<_>>()))
                        } else {
                            None
                        }
                    };
                    if let Some((holder, queued)) = snapshot {
                        self.bus
                            .broadcast_live(
                                None,
                                DaemonEvent::InteractionLeaseChanged {
                                    holder_agent_id: holder,
                                    queued_agents: queued,
                                },
                            )
                            .await;
                    }
                    return Err(CoreError::PermissionDenied(
                        "acil devralma (emergency takeover) nedeniyle giriş izni iptal edildi"
                            .into(),
                    ));
                }
                _ = notified => {}
            }
        }
    }

    fn release_lease_sync(&self, agent_id: &str) -> Option<ReleaseLeaseResult> {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.holder.as_deref() == Some(agent_id) {
            guard.holder = None;
            let mut roster_changed = Self::sync_queued_flags_locked(&mut guard);
            if let Some(ident) = guard.identities.get_mut(agent_id) {
                if ident.state == InteractionState::Acting {
                    ident.state = InteractionState::Idle;
                    roster_changed = true;
                }
            }
            let queued: Vec<String> = guard.queue.iter().cloned().collect();
            let roster_opt = if roster_changed {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            Some((None, queued, roster_opt))
        } else {
            None
        }
    }

    async fn release_lease_async(&self, agent_id: &str) {
        let snapshot = self.release_lease_sync(agent_id);
        self.notify.notify_waiters();
        if let Some((holder, queued, roster_opt)) = snapshot {
            self.bus
                .broadcast_live(
                    None,
                    DaemonEvent::InteractionLeaseChanged {
                        holder_agent_id: holder,
                        queued_agents: queued,
                    },
                )
                .await;
            if let Some(agents) = roster_opt {
                self.bus
                    .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                    .await;
            }
        }
    }

    /// Detect potentially destructive actions by label/text or hotkey combination.
    pub fn is_destructive_action(label_or_text: &str, keys: &[String]) -> bool {
        let joined_keys = keys
            .iter()
            .map(|k| k.trim().to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join("+");
        if joined_keys == "delete"
            || joined_keys == "del"
            || joined_keys == "shift+delete"
            || joined_keys == "shift+del"
        {
            return true;
        }

        let lower = label_or_text.to_lowercase();
        const KEYWORDS: [&str; 8] = [
            "sil",
            "gönder",
            "onayla",
            "satın al",
            "delete",
            "submit",
            "confirm",
            "purchase",
        ];
        KEYWORDS.iter().any(|kw| lower.contains(kw))
    }

    /// Emit `InteractionConfirmRequired` and wait up to `confirm_destructive_secs`
    /// unless resolved early via `confirm_action` or aborted by `emergency_stop`.
    pub async fn request_confirmation_if_destructive(
        &self,
        agent_id: &str,
        summary: &str,
    ) -> Result<()> {
        let (countdown_secs, prev_state, enabled, mode, stop_token) = {
            let guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            (
                guard.config.confirm_destructive_secs,
                guard.state,
                guard.config.enabled,
                guard.config.default_mode,
                guard.stop_token.clone(),
            )
        };

        if countdown_secs == 0 {
            return Ok(());
        }

        let action_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.pending_confirms.insert(action_id.clone(), tx);
            guard.state = InteractionState::AwaitingConfirm;
        }

        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled,
                    mode,
                    state: InteractionState::AwaitingConfirm,
                },
            )
            .await;

        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionConfirmRequired {
                    action_id: action_id.clone(),
                    agent_id: agent_id.to_string(),
                    summary: summary.to_string(),
                    countdown_secs,
                },
            )
            .await;

        let result = tokio::select! {
            biased;
            _ = stop_token.cancelled() => Err(CoreError::PermissionDenied(
                "acil devralma nedeniyle onay bekleyen işlem iptal edildi".into(),
            )),
            res = rx => match res {
                Ok(true) => Ok(()),
                Ok(false) => Err(CoreError::PermissionDenied(
                    "yıkıcı işlem kullanıcı tarafından reddedildi".into(),
                )),
                Err(_) => Err(CoreError::PermissionDenied(
                    "yıkıcı işlem onayı iptal edildi".into(),
                )),
            },
            _ = tokio::time::sleep(Duration::from_secs(countdown_secs)) => Ok(()),
        };

        let restore_state = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.pending_confirms.remove(&action_id);
            if guard.state == InteractionState::AwaitingConfirm {
                guard.state = prev_state;
            }
            guard.state
        };

        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled,
                    mode,
                    state: restore_state,
                },
            )
            .await;

        result
    }

    /// Resolve a pending destructive-action confirmation early.
    pub async fn confirm_action(&self, action_id: &str, approved: bool) -> bool {
        let tx = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.pending_confirms.remove(action_id)
        };
        if let Some(sender) = tx {
            let _ = sender.send(approved);
            true
        } else {
            false
        }
    }

    /// Immediately cancel active input lease, wake and abort all queued waiters,
    /// transition to `PausedByUser`, and broadcast emergency takeover events.
    pub async fn emergency_stop(&self, reason: EmergencyTakeoverReason) {
        let (enabled, mode, pending, roster_opt) = {
            let mut guard = match self.inner.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.stop_token.cancel();
            guard.holder = None;
            guard.queue.clear();
            guard.state = InteractionState::PausedByUser;
            let mut roster_changed = Self::sync_queued_flags_locked(&mut guard);
            for ident in guard.identities.values_mut() {
                if ident.state != InteractionState::PausedByUser {
                    ident.state = InteractionState::PausedByUser;
                    roster_changed = true;
                }
            }
            let roster_opt = if roster_changed {
                Some(Self::build_roster_locked(&guard))
            } else {
                None
            };
            let pending: Vec<oneshot::Sender<bool>> =
                guard.pending_confirms.drain().map(|(_, tx)| tx).collect();
            (
                guard.config.enabled,
                guard.config.default_mode,
                pending,
                roster_opt,
            )
        };

        for tx in pending {
            let _ = tx.send(false);
        }
        self.notify.notify_waiters();

        self.bus
            .broadcast_live(
                None,
                DaemonEvent::InteractionLeaseChanged {
                    holder_agent_id: None,
                    queued_agents: Vec::new(),
                },
            )
            .await;
        if let Some(agents) = roster_opt {
            self.bus
                .broadcast_live(None, DaemonEvent::InteractionRosterUpdated { agents })
                .await;
        }
        let _ = self
            .bus
            .emit(None, DaemonEvent::InteractionEmergencyTakeover { reason })
            .await;
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::InteractionStateChanged {
                    enabled,
                    mode,
                    state: InteractionState::PausedByUser,
                },
            )
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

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
}
