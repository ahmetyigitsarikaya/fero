//! `fero-gui` — Phase 4A Tauri v2 desktop workbench (strict thin client of `fero-core`).

pub mod commands;

use fero_protocol::{DEFAULT_WS_HOST, DEFAULT_WS_PORT, PROTOCOL_VERSION};

/// Logical client identifier presented by the desktop workbench.
pub const CLIENT_NAME: &str = "fero-gui";

/// Phase in which the Tauri v2 desktop shell ships.
pub const PLANNED_PHASE: u8 = 4;

/// Client contract descriptor pinned since Phase 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiReservation {
    pub client_name: &'static str,
    pub planned_phase: u8,
    pub protocol_version: &'static str,
    pub default_endpoint: String,
}

impl GuiReservation {
    pub fn current() -> Self {
        Self {
            client_name: CLIENT_NAME,
            planned_phase: PLANNED_PHASE,
            protocol_version: PROTOCOL_VERSION,
            default_endpoint: format!("ws://{DEFAULT_WS_HOST}:{DEFAULT_WS_PORT}"),
        }
    }
}

/// Launch the Tauri v2 desktop application.
pub fn run() {
    fero_core::telemetry::install_panic_hook(CLIENT_NAME);

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::list_projects,
            commands::pick_project_folder,
            commands::add_project,
            commands::remove_project,
            commands::ensure_project_daemon,
            commands::stop_project_daemon,
            commands::open_path_in_os,
            commands::read_project_tree,
            commands::read_project_file,
            commands::write_project_file,
            commands::build_html_preview_bundle,
            commands::open_interaction_windows,
            commands::close_interaction_windows,
            commands::set_interaction_hud_expanded,
            commands::open_interaction_app,
            commands::minimize_interaction_to_hud,
            commands::expand_interaction_from_hud,
            commands::set_interaction_app_always_on_top,
        ])
        .run(tauri::generate_context!());

    if let Err(err) = result {
        tracing::error!(error = %err, "fero-gui runtime error");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservation_points_at_local_daemon() {
        let r = GuiReservation::current();
        assert_eq!(r.client_name, "fero-gui");
        assert_eq!(r.planned_phase, 4);
        assert!(r.default_endpoint.starts_with("ws://127.0.0.1:"));
    }
}
