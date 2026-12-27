//! `InteractionArbiter` and RAII `DesktopInputLease` coordinating multi-agent
//! desktop input turns, per-agent accent palettes, destructive-action confirmations,
//! UIA element caching, frame-diff state, and sub-5ms emergency takeover.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use fero_protocol::interaction::{
    AgentIdentity, InteractionConfig, InteractionMode, InteractionRect, InteractionState,
};
use fero_protocol::DaemonEvent;
use tokio::sync::{oneshot, Notify};
use tokio_util::sync::CancellationToken;

use crate::bus::EventBus;

mod annotations;
mod identity;
mod lease;
mod safety;

#[cfg(test)]
mod tests;

pub use lease::{DesktopInputLease, KeyboardLeaseGuard};

pub(super) const AGENT_PALETTE: [&str; 8] = [
    "#22D3EE", "#A855F7", "#10B981", "#F59E0B", "#F43F5E", "#38BDF8", "#84CC16", "#FB7185",
];

pub(super) const FALLBACK_NAMES: [&str; 8] = [
    "Nova", "Atlas", "Vega", "Koda", "Echo", "Lyra", "Orion", "Zeta",
];

pub(super) struct ArbiterInner {
    pub(super) config: InteractionConfig,
    pub(super) state: InteractionState,
    pub(super) generation: u64,
    pub(super) stop_token: CancellationToken,
    pub(super) holder: Option<String>,
    pub(super) queue: VecDeque<String>,
    pub(super) identities: HashMap<String, AgentIdentity>,
    pub(super) available_colors: VecDeque<String>,
    pub(super) color_overflow_seq: usize,
    pub(super) last_cursor: HashMap<String, (f64, f64)>,
    pub(super) last_target_hwnd: HashMap<String, isize>,
    pub(super) keyboard_holders: HashMap<Option<isize>, String>,
    pub(super) keyboard_queues: HashMap<Option<isize>, VecDeque<String>>,
    pub(super) uia_elements: HashMap<String, InteractionRect>,
    pub(super) prev_capture_frame: Option<Vec<u8>>,
    pub(super) pending_confirms: HashMap<String, oneshot::Sender<bool>>,
}

/// Central arbiter for FeroInteraction desktop control, lease scheduling, and safety takeover.
pub struct InteractionArbiter {
    pub(super) bus: EventBus,
    pub(super) inner: Mutex<ArbiterInner>,
    notify: Notify,
    keyboard_notify: Notify,
}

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

    pub fn state_snapshot(&self) -> InteractionState {
        match self.inner.lock() {
            Ok(g) => g.state,
            Err(poisoned) => poisoned.into_inner().state,
        }
    }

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
}
