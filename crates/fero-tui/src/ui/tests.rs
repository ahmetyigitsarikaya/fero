use super::*;

use fero_protocol::{
    ActionKind, AgentState, DaemonEvent, InputKind, InputRequest, PermissionProfile,
};
use uuid::Uuid;

#[test]
fn reducer_handles_streaming_tokens_and_tool_calls() {
    let mut app = App::default();
    app.clear_stream();

    app.apply_event(DaemonEvent::TokenDelta {
        agent_id: "main".into(),
        delta: "Hello ".into(),
    });
    app.apply_event(DaemonEvent::TokenDelta {
        agent_id: "main".into(),
        delta: "world!".into(),
    });
    assert_eq!(app.items.len(), 1);
    assert_eq!(
        app.items[0],
        StreamItem::AssistantMessage {
            text: "Hello world!".into(),
            reasoning: String::new(),
            streaming: true,
        }
    );

    app.apply_event(DaemonEvent::ReasoningDelta {
        agent_id: "main".into(),
        delta: "step 1".into(),
    });
    assert_eq!(
        app.items[0],
        StreamItem::AssistantMessage {
            text: "Hello world!".into(),
            reasoning: "step 1".into(),
            streaming: true,
        }
    );

    app.apply_event(DaemonEvent::ModelChanged {
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        think_level: fero_protocol::ThinkLevel::High,
    });
    assert_eq!(app.provider, "anthropic");
    assert_eq!(app.model, "claude-sonnet-4");
    assert_eq!(app.think_level, "high");

    app.apply_event(DaemonEvent::TurnTelemetry {
        agent_id: "main".into(),
        provider: "anthropic".into(),
        model: "claude-sonnet-4".into(),
        ttft_ms: 45,
        duration_ms: 420,
        prompt_tokens: 100,
        completion_tokens: 50,
        tokens_per_sec: 133.3,
    });
    assert_eq!(app.last_ttft_ms, Some(45));
    assert_eq!(app.tokens_used, 150);

    // Reset to test tool call card right after assistant message
    app.items.truncate(1);

    app.apply_event(DaemonEvent::ToolCallStarted {
        call_id: "c1".into(),
        tool: "edit_file".into(),
        args: serde_json::json!({ "path": "src/main.rs" }),
    });
    assert_eq!(app.items.len(), 2);
    assert!(matches!(
        &app.items[1],
        StreamItem::ToolCall {
            status: ToolCallStatus::Running,
            ..
        }
    ));

    app.apply_event(DaemonEvent::ToolCallFinished {
        call_id: "c1".into(),
        tool: "edit_file".into(),
        ok: false,
        duration_ms: 42,
        output: None,
        error: Some("permission denied by user".into()),
    });
    assert!(matches!(
        &app.items[1],
        StreamItem::ToolCall {
            status: ToolCallStatus::Denied,
            duration_ms: Some(42),
            ..
        }
    ));
}

#[test]
fn reducer_opens_and_closes_input_modal() {
    let mut app = App::default();
    let req = InputRequest::new(
        Uuid::new_v4(),
        "main",
        InputKind::PermissionApproval {
            action: ActionKind::WriteFileWorkspace,
            target: "src/lib.rs".into(),
            rationale: "Edit file".into(),
        },
    );
    let req_id = req.request_id;
    let sid = req.session_id;

    app.apply_event(DaemonEvent::InputRequested { request: req });
    assert!(app.modal.is_some());
    assert_eq!(app.agent_state, AgentState::WaitingForUser);

    app.apply_event(DaemonEvent::InputResolved {
        request_id: req_id,
        session_id: sid,
        approved: Some(true),
        answer: None,
        selected_option: None,
        cancelled: false,
    });
    assert!(app.modal.is_none());
}

#[test]
fn slash_command_parser_covers_core_commands() {
    assert_eq!(parse_slash_command("/help"), Some(SlashCommand::Help));
    assert_eq!(
        parse_slash_command("/profile turbo"),
        Some(SlashCommand::Profile {
            profile: "turbo".into()
        })
    );
    assert_eq!(
        parse_slash_command("/skills rust"),
        Some(SlashCommand::Skills {
            query: Some("rust".into())
        })
    );
    assert_eq!(parse_slash_command("/agents"), Some(SlashCommand::Agents));
    assert_eq!(
        parse_slash_command("/swarm routing on"),
        Some(SlashCommand::Swarm {
            sub: Some("routing on".into())
        })
    );
    assert_eq!(
        parse_slash_command("/skill rust-demo"),
        Some(SlashCommand::Skill {
            name: "rust-demo".into()
        })
    );
    assert_eq!(
        parse_slash_command("/map src"),
        Some(SlashCommand::Map {
            path: Some("src".into())
        })
    );
    assert_eq!(parse_slash_command("/mcp"), Some(SlashCommand::Mcp));
    assert_eq!(
        parse_slash_command("/projects"),
        Some(SlashCommand::Projects)
    );
    assert_eq!(
        parse_slash_command("/project add my-app"),
        Some(SlashCommand::ProjectAdd {
            name: Some("my-app".into())
        })
    );
    assert_eq!(
        parse_slash_command("/open my-app"),
        Some(SlashCommand::OpenProject {
            name_or_id: "my-app".into()
        })
    );
    assert_eq!(
        parse_slash_command("/worktrees"),
        Some(SlashCommand::Worktrees)
    );
    assert_eq!(
        parse_slash_command("/automations"),
        Some(SlashCommand::Automations)
    );
    assert_eq!(
        parse_slash_command("/trigger watch-tests"),
        Some(SlashCommand::TriggerAutomation {
            name: "watch-tests".into()
        })
    );
    assert_eq!(parse_slash_command("/clear"), Some(SlashCommand::Clear));
    assert_eq!(parse_slash_command("/compact"), Some(SlashCommand::Compact));
    assert_eq!(
        parse_slash_command("/rollback abc123"),
        Some(SlashCommand::Rollback {
            id: "abc123".into()
        })
    );
    assert_eq!(parse_slash_command("normal prompt"), None);
}

#[test]
fn profile_event_updates_state() {
    let mut app = App::default();
    app.apply_event(DaemonEvent::ProfileChanged {
        previous: PermissionProfile::Safe,
        current: PermissionProfile::Turbo,
    });
    assert_eq!(app.profile, "turbo");
}
