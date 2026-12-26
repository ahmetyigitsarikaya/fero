use fero_core::completion_guard::{evaluate_verification_gate, FileMutationLedger};
use fero_core::state_machine::AgentRuntime;
use fero_protocol::{ContractSpec, DaemonEvent, PlanDocument, PlanTaskSpec, TaskChecklistItem};
use tempfile::TempDir;
use uuid::Uuid;

#[tokio::test]
async fn tool_registry_advertises_only_backed_tools_and_omits_unregistered_python_tool() {
    let tmp = TempDir::new().unwrap();
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    let tools = daemon.state_machine.advertised_tool_names().await.unwrap();

    assert!(tools.contains(&"edit_file".to_string()));
    assert!(tools.contains(&"replace_lines".to_string()));
    assert!(tools.contains(&"finish_task".to_string()));
    assert!(tools.contains(&"create_plan".to_string()));
    assert!(tools.contains(&"update_plan".to_string()));
    assert!(
        !tools.contains(&"invoke_python_tool".to_string()),
        "invoke_python_tool must not be advertised when no Python tools are registered"
    );
    for name in &tools {
        assert!(
            daemon.state_machine.is_tool_handled(name).await,
            "advertised tool '{name}' has no handler"
        );
    }
}

#[tokio::test]
async fn create_plan_syncs_checklist_and_emits_plan_updated_event() {
    let tmp = TempDir::new().unwrap();
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    let session_id = Uuid::new_v4();
    let mut rx = daemon.bus.subscribe();

    let plan = PlanDocument {
        plan_id: "plan-1".into(),
        goal: "Build MiniLink API + UI".into(),
        complexity: "auto_plan".into(),
        contract: ContractSpec {
            api_routes: vec!["POST /api/links".into(), "GET /api/links".into()],
            response_shapes: vec!["{ id, shortUrl, targetUrl }".into()],
            db_schema_notes: vec!["links(id TEXT PRIMARY KEY, target_url TEXT)".into()],
            dom_ids_and_classes: vec!["#shorten-form".into(), ".link-row".into()],
        },
        tasks: vec![
            PlanTaskSpec {
                id: "backend".into(),
                title: "Implement API".into(),
                role: "backend".into(),
                owned_paths: vec!["src/server.js".into()],
                depends_on: vec![],
                acceptance_criteria: vec!["Exports createAppServer".into()],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
            PlanTaskSpec {
                id: "frontend".into(),
                title: "Implement UI".into(),
                role: "frontend".into(),
                owned_paths: vec!["public/index.html".into()],
                depends_on: vec!["backend".into()],
                acceptance_criteria: vec!["Uses /api/links".into()],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
        ],
        verification_commands: vec!["npm test".into()],
        updated_at: String::new(),
    };

    let out = daemon
        .state_machine
        .invoke_builtin_for_test(
            session_id,
            "create_plan",
            serde_json::to_value(&plan).unwrap(),
        )
        .await
        .unwrap();
    assert!(out.ok);
    assert_eq!(out.value["checklist_count"], 2);
    assert_eq!(out.value["ready_wave_tasks"], 1);

    let mut saw_plan = false;
    let mut saw_checklist = false;
    while let Ok(env) = rx.try_recv() {
        match env.event {
            DaemonEvent::PlanUpdated { plan: p, .. } => {
                assert_eq!(p.goal, "Build MiniLink API + UI");
                saw_plan = true;
            }
            DaemonEvent::TaskChecklistUpdated { items, .. } => {
                assert_eq!(items.len(), 2);
                saw_checklist = true;
            }
            _ => {}
        }
    }
    assert!(saw_plan && saw_checklist);
}

#[test]
fn verification_gate_rejects_broken_json_and_dirty_after_test_then_passes_clean() {
    let tmp = TempDir::new().unwrap();
    let cfg_path = tmp.path().join("package.json");
    std::fs::write(&cfg_path, "{ bad json ").unwrap();

    let mut ledger = FileMutationLedger::default();
    ledger.record_mutation("package.json");
    ledger.record_test_run("npm test", 0);

    let checklist = vec![TaskChecklistItem {
        id: "t1".into(),
        title: "Write package.json".into(),
        status: "completed".into(),
    }];

    let gate_bad = evaluate_verification_gate(tmp.path(), &checklist, &ledger, &[], &[]);
    assert!(!gate_bad.passed);

    std::fs::write(&cfg_path, r#"{"name":"ok","scripts":{"test":"echo ok"}}"#).unwrap();
    ledger.record_mutation("package.json");
    // Dirty after test must reject until test re-runs
    let gate_dirty = evaluate_verification_gate(tmp.path(), &checklist, &ledger, &[], &[]);
    assert!(!gate_dirty.passed);

    ledger.record_test_run("npm test", 0);
    let gate_ok = evaluate_verification_gate(tmp.path(), &checklist, &ledger, &[], &[]);
    assert!(gate_ok.passed, "expected clean gate pass: {:?}", gate_ok);
}

#[allow(dead_code)]
fn _assert_runtime_type(_: &AgentRuntime) {}
