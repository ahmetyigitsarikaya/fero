use crate::bus::{Blackboard, EventBus};
use crate::hooks::HookRegistry;
use crate::llm::{LlmChunk, MockLlmProvider, ProviderRouter};
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::SqliteStore;
use crate::swarm::{SwarmCoordinator, SwarmTaskSpec};
use crate::worktree::{MergeStrategy, WorktreeManager};
use fero_protocol::{PermissionProfile, WorkspaceConfig};
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[tokio::test]
async fn parallel_git_worktrees_swarm_merge_and_conflict_abort() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join(".fero").join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::write(tmp.path().join("shared.txt"), "base-line\n").unwrap();

    let dirs = crate::config::resolve_project_dirs(tmp.path());
    let mut config = WorkspaceConfig::zero_config(crate::config::build_metadata(&dirs));
    config.default_profile = PermissionProfile::Turbo;

    let storage = Arc::new(SqliteStore::open(state_dir.join("fero.db")).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let gate = PermissionGate::new(PermissionProfile::Turbo);
    let vault = SecretVault::new();
    let sandbox = UvToolRunner::new(10);
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());
    let wt_mgr = WorktreeManager::new(tmp.path(), &state_dir);
    wt_mgr.ensure_git_repo().await.unwrap();

    let mock = Arc::new(MockLlmProvider::new());
    mock.add_script(
        "TASK_ALPHA",
        vec![
            LlmChunk::ToolCallComplete {
                id: "c_a".into(),
                name: "write_file".into(),
                arguments: r#"{"path":"file_a.txt","content":"alpha-ok\n"}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ],
    )
    .await;
    mock.add_script(
        "TASK_BETA",
        vec![
            LlmChunk::ToolCallComplete {
                id: "c_b".into(),
                name: "write_file".into(),
                arguments: r#"{"path":"file_b.txt","content":"beta-ok\n"}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ],
    )
    .await;

    let router = ProviderRouter::with_provider(mock);
    let swarm = SwarmCoordinator::new(
        config,
        storage.clone(),
        bus,
        hooks,
        gate,
        vault,
        sandbox,
        router,
        registry,
        blackboard.clone(),
        wt_mgr.clone(),
    );

    let parent_sid = Uuid::new_v4();
    storage
        .create_session(
            parent_sid,
            &tmp.path().to_string_lossy(),
            PermissionProfile::Turbo,
        )
        .await
        .unwrap();

    let results = swarm
        .spawn_batch(
            parent_sid,
            vec![
                SwarmTaskSpec {
                    name: "alpha".into(),
                    prompt: "TASK_ALPHA write file_a".into(),
                    isolate_worktree: true,
                    ..Default::default()
                },
                SwarmTaskSpec {
                    name: "beta".into(),
                    prompt: "TASK_BETA write file_b".into(),
                    isolate_worktree: true,
                    ..Default::default()
                },
            ],
            true,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.ok));
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("file_a.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "alpha-ok\n"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("file_b.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "beta-ok\n"
    );
    assert!(blackboard
        .get(parent_sid, "swarm.result.alpha")
        .await
        .unwrap()
        .is_some());

    // Verify conflict detection + clean git merge --abort
    let wt1 = wt_mgr.create("conflict_1", None).await.unwrap();
    let wt2 = wt_mgr.create("conflict_2", None).await.unwrap();
    std::fs::write(PathBuf::from(&wt1.path).join("shared.txt"), "branch-1\n").unwrap();
    std::fs::write(PathBuf::from(&wt2.path).join("shared.txt"), "branch-2\n").unwrap();

    let m1 = wt_mgr
        .merge_back("conflict_1", MergeStrategy::Merge)
        .await
        .unwrap();
    assert!(m1.merged);
    let m2 = wt_mgr
        .merge_back("conflict_2", MergeStrategy::Merge)
        .await
        .unwrap();
    assert!(!m2.merged);
    assert!(m2.conflicts.iter().any(|c| c.contains("shared.txt")));
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("shared.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "branch-1\n"
    );
    wt_mgr.cleanup("conflict_1").await.unwrap();
    wt_mgr.cleanup("conflict_2").await.unwrap();
}
