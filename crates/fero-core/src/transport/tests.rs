use super::*;
use tempfile::TempDir;

#[tokio::test]
async fn daemon_state_file_is_atomic_and_cleaned() {
    let temp = TempDir::new().unwrap();
    let state_dir = temp.path().join(".fero").join("state");
    tokio::fs::create_dir_all(&state_dir).await.unwrap();

    let project = fero_protocol::ProjectMetadata {
        name: "test".into(),
        root: temp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: temp.path().join(".fero").to_string_lossy().to_string(),
        agent_dir: temp.path().join(".agent").to_string_lossy().to_string(),
        state_dir: state_dir.to_string_lossy().to_string(),
        db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
        daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
        agent_md_path: temp
            .path()
            .join(".fero")
            .join("AGENT.md")
            .to_string_lossy()
            .to_string(),
    };
    let mut config = WorkspaceConfig::zero_config(project);
    config.project.daemon_file = state_dir.join("daemon.json").to_string_lossy().to_string();

    let manager = TransportManager::new(config.clone());
    let hash = crate::config::workspace_hash(temp.path());
    manager
        .write_daemon_descriptor(47831, &format!(r"\\.\pipe\fero-{hash}"))
        .await
        .unwrap();

    let state_path = state_dir.join("daemon.json");
    let bytes = tokio::fs::read(&state_path).await.unwrap();
    let state: fero_protocol::DaemonStateFile = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(state.ws_url, "ws://127.0.0.1:47831/ws");
    assert!(state.ipc_endpoint.contains("fero-"));
    assert!(state.pid > 0);

    let mut temp_files = 0;
    let mut entries = tokio::fs::read_dir(&state_dir).await.unwrap();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("daemon.json.tmp.")
        {
            temp_files += 1;
        }
    }
    assert_eq!(temp_files, 0);

    tokio::fs::remove_file(&state_path).await.unwrap();
    assert!(!state_path.exists());
}
