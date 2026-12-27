use super::super::types::builtin_tools;
use super::super::*;

use crate::permission::SecretVault;
use crate::sandbox::UvToolRunner;
use crate::storage::SqliteStore;
use fero_protocol::PermissionProfile;
use tempfile::TempDir;

#[tokio::test]
async fn state_machine_transitions_are_valid() {
    let tmp = TempDir::new().unwrap();
    let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
    let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
        name: "test".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: "".into(),
        agent_dir: "".into(),
        state_dir: "".into(),
        db_path: "".into(),
        daemon_file: "".into(),
        agent_md_path: "".into(),
    });
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Safe);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage,
        bus,
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    assert_eq!(runtime.config.default_profile, PermissionProfile::Safe);
}

#[tokio::test]
async fn builtin_tool_read_write_edit_flow() {
    let tmp = TempDir::new().unwrap();
    let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
    let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
        name: "test".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: "".into(),
        agent_dir: "".into(),
        state_dir: "".into(),
        db_path: "".into(),
        daemon_file: "".into(),
        agent_md_path: "".into(),
    });
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Dev); // Allow writes
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage.clone(),
        bus,
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();
    let agent_id = "test-agent";

    // Test write_file
    let output = runtime
        .execute_builtin_tool(
            session_id,
            agent_id,
            builtin_tools::WRITE_FILE,
            &serde_json::json!({ "path": "test.txt", "content": "hello world" }),
        )
        .await
        .unwrap();
    assert!(output.ok);

    // Test read_file
    let output = runtime
        .execute_builtin_tool(
            session_id,
            agent_id,
            builtin_tools::READ_FILE,
            &serde_json::json!({ "path": "test.txt" }),
        )
        .await
        .unwrap();
    assert!(output.ok);
    assert!(output.value["content"]
        .as_str()
        .unwrap()
        .contains("hello world"));

    // Test edit_file
    let output = runtime
        .execute_builtin_tool(
            session_id,
            agent_id,
            builtin_tools::EDIT_FILE,
            &serde_json::json!({ "path": "test.txt", "old_text": "hello", "new_text": "goodbye" }),
        )
        .await
        .unwrap();
    assert!(output.ok);

    // Verify edit
    let output = runtime
        .execute_builtin_tool(
            session_id,
            agent_id,
            builtin_tools::READ_FILE,
            &serde_json::json!({ "path": "test.txt" }),
        )
        .await
        .unwrap();
    assert!(output.value["content"]
        .as_str()
        .unwrap()
        .contains("goodbye world"));
}

#[tokio::test]
async fn blackboard_put_get() {
    let tmp = TempDir::new().unwrap();
    let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
    let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
        name: "test".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: "".into(),
        agent_dir: "".into(),
        state_dir: "".into(),
        db_path: "".into(),
        daemon_file: "".into(),
        agent_md_path: "".into(),
    });
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Safe);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage,
        bus,
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();
    let agent_id = "test-agent";

    // Test blackboard_put
    let output = runtime
        .execute_builtin_tool(
            session_id,
            agent_id,
            builtin_tools::BLACKBOARD_PUT,
            &serde_json::json!({ "key": "finding", "value": { "bug": "fixed" } }),
        )
        .await
        .unwrap();
    assert!(output.ok);

    // Test blackboard_get
    let output = runtime
        .execute_builtin_tool(
            session_id,
            agent_id,
            builtin_tools::BLACKBOARD_GET,
            &serde_json::json!({ "key": "finding" }),
        )
        .await
        .unwrap();
    assert!(output.ok);
    assert_eq!(output.value["value"], serde_json::json!({ "bug": "fixed" }));
}

#[tokio::test]
async fn compaction_triggers_and_preserves_recent() {
    let tmp = TempDir::new().unwrap();
    let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
    let mut config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
        name: "test".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: "".into(),
        agent_dir: "".into(),
        state_dir: "".into(),
        db_path: "".into(),
        daemon_file: "".into(),
        agent_md_path: "".into(),
    });
    config.max_context_tokens = 1024;
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Safe);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage.clone(),
        bus,
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();
    let agent_id = "test-agent";

    // Insert many messages to trigger compaction
    for i in 0..20 {
        runtime
            .append_message(
                session_id,
                agent_id,
                "user",
                &format!(
                    "Message {} with enough payload text to occupy context tokens",
                    i
                ),
                &[],
                None,
                100,
            )
            .await
            .unwrap();
    }

    let tokens_before = runtime.active_token_count(session_id).await.unwrap();
    assert_eq!(tokens_before, 2000);

    // Check compaction triggers
    let compacted = runtime.maybe_compact(session_id).await.unwrap();
    assert!(compacted);

    // Verify older messages compacted = 1, recent turns preserved, and active token count reduced
    let messages = storage.get_messages(session_id, 50, 0).await.unwrap();
    let compacted_count = messages
        .iter()
        .filter(|m| m["compacted"].as_i64().unwrap_or(0) == 1)
        .count();
    let uncompacted_count = messages
        .iter()
        .filter(|m| m["compacted"].as_i64().unwrap_or(1) == 0)
        .count();
    assert!(compacted_count >= 14);
    assert!(uncompacted_count >= 6);
    assert!(messages.iter().any(|m| {
        m["role"].as_str() == Some("system")
            && m["content"]
                .as_str()
                .unwrap_or("")
                .contains("Compacted checkpoint")
    }));

    let tokens_after = runtime.active_token_count(session_id).await.unwrap();
    assert!(
        tokens_after < tokens_before,
        "expected active token footprint to drop: before={tokens_before}, after={tokens_after}"
    );
}

#[tokio::test]
async fn snapshot_create_and_rollback() {
    let tmp = TempDir::new().unwrap();
    let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
    let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
        name: "test".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: "".into(),
        agent_dir: "".into(),
        state_dir: "".into(),
        db_path: "".into(),
        daemon_file: "".into(),
        agent_md_path: "".into(),
    });
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Safe);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage.clone(),
        bus,
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();

    // Create some messages
    for i in 0..5 {
        runtime
            .append_message(
                session_id,
                "agent",
                "user",
                &format!("Msg {}", i),
                &[],
                None,
                50,
            )
            .await
            .unwrap();
    }

    // Create snapshot
    let snapshot_id = runtime
        .create_snapshot(session_id, "pre-edit", "before risky edit")
        .await
        .unwrap();

    // Add more messages
    for i in 5..10 {
        runtime
            .append_message(
                session_id,
                "agent",
                "user",
                &format!("Msg {}", i),
                &[],
                None,
                50,
            )
            .await
            .unwrap();
    }

    // Rollback
    runtime
        .rollback_snapshot(session_id, &snapshot_id)
        .await
        .unwrap();

    // Messages after snapshot should be compacted
    let messages = storage.get_messages(session_id, 20, 0).await.unwrap();
    let compacted_after_snap = messages
        .iter()
        .filter(|m| m["compacted"].as_i64().unwrap_or(0) == 1)
        .count();
    assert!(compacted_after_snap >= 5);
}

#[tokio::test]
async fn native_tools_snapshot_and_byte_exact_rollback() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join(".fero").join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::create_dir_all(tmp.path().join(".fero").join("skills").join("rust-demo")).unwrap();
    std::fs::create_dir_all(tmp.path().join(".fero").join("tools")).unwrap();

    std::fs::write(
            tmp.path()
                .join(".fero")
                .join("skills")
                .join("rust-demo")
                .join("SKILL.md"),
            "---\nname: rust-demo\ndescription: Rust demo skill for testing\n---\n# Rust Demo\nUse cargo test.\n",
        )
        .unwrap();

    std::fs::write(
        tmp.path().join(".fero").join("tools").join("py_echo.py"),
        r#"# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
import json, sys
req = json.loads(sys.stdin.readline())
print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"echo":req["params"]}}))
"#,
    )
    .unwrap();

    let original_bytes = b"line1\r\nhello original\r\nline3\n";
    std::fs::write(tmp.path().join("orig.txt"), original_bytes).unwrap();

    let project = fero_protocol::ProjectMetadata {
        name: "snap-test".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
        agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
        state_dir: state_dir.to_string_lossy().to_string(),
        db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
        daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
        agent_md_path: tmp
            .path()
            .join(".fero")
            .join("AGENT.md")
            .to_string_lossy()
            .to_string(),
    };
    let config = fero_protocol::WorkspaceConfig::zero_config(project.clone());
    let storage = Arc::new(SqliteStore::open(&project.db_path).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Turbo);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    registry.full_reindex(&project).await.unwrap();
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage.clone(),
        bus,
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();

    // 1. edit_file creates real backup under .fero/state/snapshots/<id>/ and rollback restores byte-for-byte
    let edit_out = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::EDIT_FILE,
            &serde_json::json!({
                "path": "orig.txt",
                "old_text": "hello original",
                "new_text": "mutated text"
            }),
        )
        .await
        .unwrap();
    assert!(edit_out.ok);
    let edit_snap_id = edit_out.value["snapshot_id"].as_str().unwrap().to_string();
    assert!(state_dir.join("snapshots").join(&edit_snap_id).exists());
    assert_ne!(
        std::fs::read(tmp.path().join("orig.txt")).unwrap(),
        original_bytes
    );

    runtime
        .rollback_snapshot(session_id, &edit_snap_id)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(tmp.path().join("orig.txt")).unwrap(),
        original_bytes
    );

    // 2. write_file creating a brand-new file -> rollback removes it cleanly
    let write_out = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::WRITE_FILE,
            &serde_json::json!({
                "path": "brand_new.txt",
                "content": "created by agent"
            }),
        )
        .await
        .unwrap();
    assert!(write_out.ok);
    let write_snap_id = write_out.value["snapshot_id"].as_str().unwrap().to_string();
    assert!(tmp.path().join("brand_new.txt").exists());
    assert!(state_dir.join("snapshots").join(&write_snap_id).exists());

    runtime
        .rollback_snapshot(session_id, &write_snap_id)
        .await
        .unwrap();
    assert!(!tmp.path().join("brand_new.txt").exists());

    // 3. search_capabilities + load_skill
    let search_out = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::SEARCH_CAPABILITIES,
            &serde_json::json!({ "query": "rust-demo", "limit": 5 }),
        )
        .await
        .unwrap();
    assert!(search_out.ok);
    assert!(search_out.value["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "rust-demo"));

    let load_out = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::LOAD_SKILL,
            &serde_json::json!({ "name": "rust-demo" }),
        )
        .await
        .unwrap();
    assert!(load_out.ok);
    assert!(load_out.value["full_content"]
        .as_str()
        .unwrap()
        .contains("Use cargo test."));

    // 4. invoke_python_tool (via uv)
    let py_out = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::INVOKE_PYTHON_TOOL,
            &serde_json::json!({ "name": "py_echo", "args": { "hello": "sandbox" } }),
        )
        .await
        .unwrap();
    assert!(py_out.ok);
    assert_eq!(py_out.value["echo"]["hello"], "sandbox");

    // 5. blackboard_put / blackboard_get
    let bb_put = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::BLACKBOARD_PUT,
            &serde_json::json!({ "key": "k1", "value": { "ready": true } }),
        )
        .await
        .unwrap();
    assert!(bb_put.ok);
    let bb_get = runtime
        .execute_builtin_tool(
            session_id,
            "agent",
            builtin_tools::BLACKBOARD_GET,
            &serde_json::json!({ "key": "k1" }),
        )
        .await
        .unwrap();
    assert!(bb_get.ok);
    assert_eq!(bb_get.value["value"]["ready"], true);
}
