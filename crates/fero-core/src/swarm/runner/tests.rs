use super::cache::{is_path_owned, WorkerExplorationCache};
use super::prompts::build_filtered_tools;
use super::*;
use crate::bus::{Blackboard, EventBus};
use crate::llm::{LlmChunk, MockLlmProvider, ProviderRouter};
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::SqliteStore;
use crate::swarm::file_lease::FileLeaseManager;
use crate::swarm::guard::SwarmTokenBudget;
use crate::swarm::mailbox::SwarmMailbox;
use crate::swarm::model_pool::ModelPool;
use crate::swarm::profiles::{resolve_profile, IsolationMode};
use fero_protocol::{PermissionProfile, ThinkLevel, WorkspaceConfig};
use std::sync::Arc;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn build_test_ctx(
    tmp: &TempDir,
    mock: Arc<MockLlmProvider>,
) -> (SubagentRunContext, Uuid, Arc<SqliteStore>) {
    let state_dir = tmp.path().join(".fero").join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let dirs = crate::config::resolve_project_dirs(tmp.path());
    let mut config = WorkspaceConfig::zero_config(crate::config::build_metadata(&dirs));
    config.default_profile = PermissionProfile::Turbo;
    let storage = Arc::new(SqliteStore::open(state_dir.join("fero.db")).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let session_id = Uuid::new_v4();
    storage
        .create_session(
            session_id,
            &tmp.path().to_string_lossy(),
            PermissionProfile::Turbo,
        )
        .await
        .unwrap();
    let ctx = SubagentRunContext {
        config: config.clone(),
        swarm_cfg: config.swarm.clone(),
        storage: storage.clone(),
        bus,
        permission_gate: PermissionGate::new(PermissionProfile::Turbo),
        secret_vault: SecretVault::new(),
        sandbox: UvToolRunner::new(10),
        llm_router: ProviderRouter::with_provider(mock),
        registry: CapabilityRegistry::new(storage.clone()),
        blackboard: Blackboard::new(storage.clone()),
        ast_indexer: None,
        mcp_manager: None,
        browser_manager: None,
        interaction_manager: None,
        pending_inputs: None,
        model_pool: ModelPool::new(),
        file_leases: FileLeaseManager::new(),
        mailbox: SwarmMailbox::new(),
        swarm_budget: SwarmTokenBudget::new(100_000),
        steer_queue: SteerQueue::default(),
        cancel_token: CancellationToken::new(),
    };
    (ctx, session_id, storage)
}

#[tokio::test]
async fn worker_list_dir_and_read_file_anti_loop_blocks_duplicates() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("hello.txt"), "world\n").unwrap();
    let mock = Arc::new(MockLlmProvider::new());
    let (ctx, session_id, _) = build_test_ctx(&tmp, mock.clone()).await;

    mock.add_script(
        "ANTI_LOOP",
        vec![
            LlmChunk::ToolCallComplete {
                id: "c1".into(),
                name: "list_dir".into(),
                arguments: r#"{"path":".","depth":1}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ],
    )
    .await;
    mock.add_script(
        "Duplicate exploration call blocked",
        vec![
            LlmChunk::TextDelta {
                text: "Proceeding after cached listing.".into(),
            },
            LlmChunk::Done {
                finish_reason: "stop".into(),
            },
        ],
    )
    .await;

    let profile = resolve_profile(tmp.path(), Some("coder"));
    let report = run_subagent_loop(
        ctx,
        SubagentLaunchParams {
            run_id: "run-antiloop".into(),
            session_id,
            agent_id: "sub-antiloop".into(),
            task_name: "antiloop".into(),
            prompt: "ANTI_LOOP".into(),
            profile,
            provider: "mock".into(),
            model: "mock-model".into(),
            think_level: ThinkLevel::Low,
            isolation: IsolationMode::FileLease,
            workspace_dir: tmp.path().to_path_buf(),
            worktree_id: None,
            depth: 1,
            blackboard_keys: vec![],
            extra_skills: vec![],
            owned_paths: vec![],
            initial_messages: None,
            prior_failovers: vec![],
            wave_index: 0,
            extra_capabilities: vec![],
            wall_timeout_secs: 0,
            handoff_context: None,
            require_finish_subtask: false,
            thinking_mode: None,
            context_profile: None,
            context_limit_tokens: None,
            max_steps: None,
            inherit_full_capabilities: true,
        },
    )
    .await;

    // First turn calls list_dir; mock replays ANTI_LOOP on 2nd turn because tool output
    // doesn't match ANTI_LOOP -> wait: MockLlmProvider matches the LAST user/tool message!
    // Let's also verify WorkerExplorationCache directly for both list_dir and read_file.
    assert_eq!(report.status, "completed");

    let mut cache = WorkerExplorationCache::default();
    assert!(cache.check_list_dir(".", 1).is_none());
    cache.record_list_dir(".", 1, serde_json::json!({"entries": ["hello.txt"]}));
    assert!(cache.check_list_dir("./", 1).is_some());

    // read_file allows 2 reads, blocks 3rd without edit, resets on invalidate_file
    assert!(cache.check_read_file("hello.txt", None, None).is_none());
    cache.record_read_file(
        "hello.txt",
        None,
        None,
        serde_json::json!({"content": "world"}),
    );
    assert!(cache.check_read_file("hello.txt", None, None).is_none());
    cache.record_read_file(
        "hello.txt",
        None,
        None,
        serde_json::json!({"content": "world"}),
    );
    assert!(cache.check_read_file("./hello.txt", None, None).is_some());
    cache.invalidate_file("hello.txt");
    assert!(cache.check_read_file("hello.txt", None, None).is_none());
}

#[test]
fn worker_owned_paths_enforces_scope_and_blocks_traversal() {
    let owned = vec!["src/backend/".to_string(), "package.json".to_string()];
    assert!(is_path_owned(&owned, "src/backend/server.js"));
    assert!(is_path_owned(&owned, "./package.json"));
    assert!(!is_path_owned(&owned, "src/frontend/app.js"));
    assert!(!is_path_owned(&owned, "src/backend/../../etc/passwd"));
}

#[tokio::test]
async fn worker_tool_aborted_emits_cleanup_events_on_mid_tool_cancel() {
    let tmp = TempDir::new().unwrap();
    let mock = Arc::new(MockLlmProvider::new());
    let (ctx, session_id, storage) = build_test_ctx(&tmp, mock.clone()).await;
    let cancel = ctx.cancel_token.clone();

    mock.add_script(
        "CANCEL_MID_TOOL",
        vec![
            LlmChunk::ToolCallComplete {
                id: "call-slow-1".into(),
                name: "run_shell".into(),
                arguments: r#"{"command":"ping -n 6 127.0.0.1"}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ],
    )
    .await;

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        cancel.cancel();
    });

    let profile = resolve_profile(tmp.path(), Some("coder"));
    let report = run_subagent_loop(
        ctx,
        SubagentLaunchParams {
            run_id: "run-abort".into(),
            session_id,
            agent_id: "sub-abort".into(),
            task_name: "abort-test".into(),
            prompt: "CANCEL_MID_TOOL".into(),
            profile,
            provider: "mock".into(),
            model: "mock-model".into(),
            think_level: ThinkLevel::Low,
            isolation: IsolationMode::FileLease,
            workspace_dir: tmp.path().to_path_buf(),
            worktree_id: None,
            depth: 1,
            blackboard_keys: vec![],
            extra_skills: vec![],
            owned_paths: vec![],
            initial_messages: None,
            prior_failovers: vec![],
            wave_index: 0,
            extra_capabilities: vec![],
            wall_timeout_secs: 0,
            handoff_context: None,
            require_finish_subtask: false,
            thinking_mode: None,
            context_profile: None,
            context_limit_tokens: None,
            max_steps: None,
            inherit_full_capabilities: true,
        },
    )
    .await;

    assert_eq!(report.status, "cancelled");
    let events = storage.get_events(session_id, 100, 0).await.unwrap();
    let has_finished_aborted = events.iter().any(|env| {
        matches!(
            &env.event,
            DaemonEvent::SubagentToolCallFinished {
                call_id,
                ok: false,
                error: Some(err),
                ..
            } if call_id == "call-slow-1" && err == "aborted"
        )
    });
    let has_worker_tool_aborted = events.iter().any(|env| {
        matches!(
            &env.event,
            DaemonEvent::WorkerToolAborted {
                call_id,
                tool,
                ..
            } if call_id == "call-slow-1" && tool == "run_shell"
        )
    });
    assert!(
        has_finished_aborted,
        "expected SubagentToolCallFinished(ok=false, error=aborted)"
    );
    assert!(
        has_worker_tool_aborted,
        "expected WorkerToolAborted event on mid-tool cancellation"
    );
}

#[test]
fn swarm_workers_receive_web_search_and_web_fetch_tools() {
    let profiles = crate::swarm::profiles::builtin_profiles();
    for role in ["researcher", "explorer", "architect", "coder", "frontend"] {
        let profile = profiles
            .iter()
            .find(|p| p.name == role)
            .unwrap_or_else(|| panic!("missing builtin profile '{role}'"));
        let tools = build_filtered_tools(profile, profile.isolation, &[]);
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert!(
            names.contains(&"web_search"),
            "role '{role}' should have web_search"
        );
        assert!(
            names.contains(&"web_fetch"),
            "role '{role}' should have web_fetch"
        );
    }

    // Respect explicit deny_tools
    let mut restricted = profiles
        .into_iter()
        .find(|p| p.name == "researcher")
        .unwrap();
    restricted.deny_tools.push("web_fetch".into());
    let tools = build_filtered_tools(&restricted, restricted.isolation, &[]);
    assert!(tools.iter().any(|t| t.name == "web_search"));
    assert!(!tools.iter().any(|t| t.name == "web_fetch"));
}
