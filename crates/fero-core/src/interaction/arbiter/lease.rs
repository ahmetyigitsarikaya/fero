//! RAII desktop input and per-window keyboard leases.

use std::sync::Arc;

use fero_protocol::interaction::{AgentIdentity, InteractionMode, InteractionState};
use fero_protocol::DaemonEvent;
use tokio_util::sync::CancellationToken;

use crate::error::{CoreError, Result};

use super::InteractionArbiter;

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
    pub fn lease_snapshot(&self) -> (Option<String>, Vec<String>) {
        match self.inner.lock() {
            Ok(g) => (g.holder.clone(), g.queue.iter().cloned().collect()),
            Err(poisoned) => {
                let g = poisoned.into_inner();
                (g.holder.clone(), g.queue.iter().cloned().collect())
            }
        }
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
}
