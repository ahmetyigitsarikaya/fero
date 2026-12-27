//! Per-agent identity, color palette, cursor tracking, and roster management.

use fero_protocol::interaction::{AgentIdentity, InteractionState};
use fero_protocol::DaemonEvent;

use super::{ArbiterInner, InteractionArbiter, AGENT_PALETTE, FALLBACK_NAMES};

impl InteractionArbiter {
    pub(super) fn build_roster_locked(guard: &ArbiterInner) -> Vec<AgentIdentity> {
        let mut agents: Vec<AgentIdentity> = guard.identities.values().cloned().collect();
        agents.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        agents
    }

    pub(super) fn next_color_locked(guard: &mut ArbiterInner) -> String {
        if let Some(color) = guard.available_colors.pop_front() {
            return color;
        }
        let color = AGENT_PALETTE[guard.color_overflow_seq % AGENT_PALETTE.len()].to_string();
        guard.color_overflow_seq = guard.color_overflow_seq.saturating_add(1);
        color
    }

    pub(super) fn return_color_locked(guard: &mut ArbiterInner, color_hex: &str) {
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

    pub(super) fn is_name_taken_locked(
        guard: &ArbiterInner,
        candidate: &str,
        exclude_agent_id: &str,
    ) -> bool {
        guard.identities.iter().any(|(id, ident)| {
            id != exclude_agent_id && ident.display_name.eq_ignore_ascii_case(candidate)
        })
    }

    pub(super) fn next_fallback_name_locked(
        guard: &ArbiterInner,
        exclude_agent_id: &str,
    ) -> String {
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

    pub(super) fn sanitize_name(raw: &str) -> String {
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

    pub(super) fn deduplicate_name_locked(
        guard: &ArbiterInner,
        base: &str,
        exclude_agent_id: &str,
    ) -> String {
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

    pub(super) fn sync_queued_flags_locked(guard: &mut ArbiterInner) -> bool {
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

    pub(super) fn ensure_identity_locked(
        guard: &mut ArbiterInner,
        agent_id: &str,
    ) -> (AgentIdentity, bool) {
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
}
