use super::*;

use tempfile::TempDir;
use uuid::Uuid;

#[tokio::test]
async fn session_runtime_state_survives_restart_and_partial_upsert() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("fero_runtime_state.db");
    let session_id = Uuid::new_v4();

    let initial_row = SessionRuntimeStateRow {
        session_id: session_id.to_string(),
        plan_json: Some(r#"{"steps":["analyze","implement"]}"#.to_string()),
        checklist_json: Some(r#"[{"id":1,"done":false}]"#.to_string()),
        ledger_json: Some(r#"{"tokens":1200}"#.to_string()),
        waves_json: Some(r#"[{"wave":1,"status":"running"}]"#.to_string()),
        updated_at: "2026-12-25T20:00:00Z".to_string(),
    };

    {
        let store = SqliteStore::open(&db_path).await?;
        store.upsert_session_runtime_state(&initial_row).await?;
    }

    // Reopen on the same file to simulate daemon crash/restart.
    let reopened = SqliteStore::open(&db_path).await?;
    let restored = reopened
        .get_session_runtime_state(session_id)
        .await?
        .expect("expected persisted session_runtime_state row after restart");
    assert_eq!(restored, initial_row);

    // Partial upsert updating only checklist_json must preserve plan_json, ledger_json, waves_json.
    let partial_update = SessionRuntimeStateRow {
        session_id: session_id.to_string(),
        plan_json: None,
        checklist_json: Some(r#"[{"id":1,"done":true}]"#.to_string()),
        ledger_json: None,
        waves_json: None,
        updated_at: "2026-12-25T20:05:00Z".to_string(),
    };
    reopened
        .upsert_session_runtime_state(&partial_update)
        .await?;

    let after_partial = reopened
        .get_session_runtime_state(session_id)
        .await?
        .expect("expected session_runtime_state row after partial upsert");
    assert_eq!(after_partial.plan_json, initial_row.plan_json);
    assert_eq!(after_partial.checklist_json, partial_update.checklist_json);
    assert_eq!(after_partial.ledger_json, initial_row.ledger_json);
    assert_eq!(after_partial.waves_json, initial_row.waves_json);
    assert_eq!(after_partial.updated_at, partial_update.updated_at);

    // Delete removes the persisted state cleanly.
    reopened.delete_session_runtime_state(session_id).await?;
    assert!(reopened
        .get_session_runtime_state(session_id)
        .await?
        .is_none());

    Ok(())
}
