//! Destructive-action detection, confirmation gates, and emergency takeover.

use std::time::Duration;

use fero_protocol::interaction::{EmergencyTakeoverReason, InteractionState};
use fero_protocol::DaemonEvent;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::error::{CoreError, Result};

use super::InteractionArbiter;

impl InteractionArbiter {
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
