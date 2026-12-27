//! Screen annotations, UIA element cache, and frame-diff tracking.

use std::collections::HashMap;

use fero_protocol::interaction::InteractionRect;
use fero_protocol::DaemonEvent;

use super::InteractionArbiter;

impl InteractionArbiter {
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
}
