import { describe, expect, it, vi } from "vitest";
import type { FeroFullConfig, ModelPoolEntry, ProjectEntry } from "../lib/protocol";
import type { FeroRpcClient } from "../lib/rpcClient";
import {
  MAX_SUBAGENT_BUFFER,
  MAX_TERMINAL_OUTPUT_LINES,
  addPermissionRule,
  applyDaemonEvent,
  applyDaemonEventForEpoch,
  applyFullConfig,
  applyHistoryEnvelope,
  applyModelPool,
  applyPermissionRules,
  applyProviderModelsToggle,
  beginProjectSwitch,
  closeRightDrawer,
  createDefaultSwarmConfig,
  createInitialState,
  deletePermissionRule,
  extractPartialJsonStringField,
  mergeProjectList,
  openRightDrawer,
  refreshFullConfig,
  resetModelBreaker,
  resolveActiveModelCapabilities,
  toggleProviderModel,
  toggleRightDrawer,
  updateFullConfig,
  updateSwarmConfig,
} from "./useFeroStore";

function makeProject(id: string, name: string, root: string): ProjectEntry {
  return {
    id,
    name,
    root_path: root,
    default_profile: "dev",
    created_at: "2026-12-24T20:00:00Z",
    last_opened_at: "2026-12-24T20:00:00Z",
    exists: true,
    daemon_running: true,
  };
}

describe("useFeroStore reducer", () => {
  it("streams TokenDelta and updates ToolCallStarted/Finished lifecycle", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "token_delta",
      agent_id: "main",
      delta: "Hello ",
    });
    state = applyDaemonEvent(state, {
      type: "token_delta",
      agent_id: "main",
      delta: "Fero",
    });
    expect(state.stream).toHaveLength(1);
    expect(state.stream[0]).toMatchObject({
      kind: "assistant",
      text: "Hello Fero",
      streaming: true,
    });

    state = applyDaemonEvent(state, {
      type: "tool_call_started",
      call_id: "c1",
      tool: "ast_map",
      args: { path: "src" },
    });
    expect(state.stream).toHaveLength(2);
    expect(state.stream[1]).toMatchObject({
      kind: "tool",
      tool: "ast_map",
      status: "running",
    });

    state = applyDaemonEvent(state, {
      type: "tool_call_finished",
      call_id: "c1",
      tool: "ast_map",
      ok: true,
      duration_ms: 14,
      output: { count: 12 },
    });
    expect(state.stream[1]).toMatchObject({
      kind: "tool",
      status: "ok",
      duration_ms: 14,
    });
  });

  it("handles InputRequested/InputResolved, ProfileChanged, and BlackboardUpdated", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "input_requested",
      request: {
        request_id: "req-1",
        session_id: "sess-1",
        agent_id: "main",
        created_at: "2026-12-24T20:00:00Z",
        kind: {
          kind: "permission_approval",
          action: "run_shell",
          target: "cargo test",
          rationale: "Run workspace tests",
        },
      },
    });
    expect(state.agentState).toBe("waiting_for_user");
    expect(state.pendingInputs).toHaveLength(1);

    state = applyDaemonEvent(state, {
      type: "input_resolved",
      request_id: "req-1",
      session_id: "sess-1",
      approved: true,
    });
    expect(state.pendingInputs).toHaveLength(0);

    state = applyDaemonEvent(state, {
      type: "profile_changed",
      previous: "dev",
      current: "turbo",
    });
    expect(state.profile).toBe("turbo");

    state = applyDaemonEvent(state, {
      type: "blackboard_updated",
      session_id: "sess-1",
      key: "swarm:alpha",
      agent_id: "subagent-1",
    });
    expect(state.blackboardFeed).toHaveLength(1);
    expect(state.blackboardFeed[0].key).toBe("swarm:alpha");
  });

  it("pins activeProjectId, increments connectionEpoch, and ignores late events from superseded project", () => {
    const projectA = makeProject("proj-a", "Alpha", "C:/work/alpha");
    const projectB = makeProject("proj-b", "Beta", "C:/work/beta");

    let state = createInitialState();
    state = mergeProjectList(state, [projectA]);
    state = beginProjectSwitch(state, projectA);
    const epochA = state.connectionEpoch;
    expect(state.activeProjectId).toBe("proj-a");

    // Emit a message in Project A
    state = applyDaemonEventForEpoch(state, epochA, {
      type: "token_delta",
      agent_id: "main",
      delta: "Alpha stream",
    });
    expect(state.stream).toHaveLength(1);

    // Switch to newly added Project B
    state = beginProjectSwitch(state, projectB);
    const epochB = state.connectionEpoch;
    expect(epochB).toBeGreaterThan(epochA);
    expect(state.activeProjectId).toBe("proj-b");
    expect(state.stream).toHaveLength(0);

    // Late event from Project A (epochA) MUST be dropped
    state = applyDaemonEventForEpoch(state, epochA, {
      type: "token_delta",
      agent_id: "main",
      delta: "Stale Alpha token",
    });
    expect(state.stream).toHaveLength(0);

    // Refreshing project list with Project A sorted first MUST NOT jump activeProjectId back
    state = mergeProjectList(state, [projectA, projectB]);
    expect(state.activeProjectId).toBe("proj-b");
    expect(state.activeProject?.id).toBe("proj-b");

    // Events for epochB are applied cleanly
    state = applyDaemonEventForEpoch(state, epochB, {
      type: "token_delta",
      agent_id: "main",
      delta: "Beta stream",
    });
    expect(state.stream).toHaveLength(1);
    expect(state.stream[0]).toMatchObject({ kind: "assistant", text: "Beta stream" });
  });

  it("displays live ask_user InputRequested immediately without switching sessions and clears on InputResolved", () => {
    const project = makeProject("proj-1", "Demo", "C:/work/demo");
    let state = createInitialState();
    state = beginProjectSwitch(state, project);
    const epoch = state.connectionEpoch;

    state = applyDaemonEventForEpoch(state, epoch, {
      type: "input_requested",
      request: {
        request_id: "ask-42",
        session_id: "sess-live-1",
        agent_id: "main",
        created_at: "2026-12-25T00:00:00Z",
        kind: {
          kind: "clarification_question",
          prompt: "Which theme palette do you prefer?",
          options: ["Obsidian", "Slate"],
          allow_freeform: true,
        },
      },
    });

    expect(state.activeSessionId).toBe("sess-live-1");
    expect(state.agentState).toBe("waiting_for_user");
    expect(state.pendingInputs).toHaveLength(1);
    expect(state.pendingInputs[0].request_id).toBe("ask-42");

    state = applyDaemonEventForEpoch(state, epoch, {
      type: "input_resolved",
      request_id: "ask-42",
      session_id: "sess-live-1",
      answer: "Obsidian",
    });
    expect(state.pendingInputs).toHaveLength(0);
  });

  it("streams incremental ToolCallArgsDelta into liveCodeStream and clears on ToolCallFinished", () => {
    expect(
      extractPartialJsonStringField('{"path":"src/app.ts","content":"const a = 1;\\nconst b = ', "content"),
    ).toBe("const a = 1;\nconst b = ");

    let state = createInitialState();
    state = applyDaemonEvent(state, {
      type: "tool_call_args_delta",
      session_id: "s1",
      tool_call_id: "call_0",
      tool_name: "write_file",
      arguments_delta: '{"path":"index.html","content":"<h1>Hel',
    });
    expect(state.liveCodeStream?.filePath).toBe("index.html");
    expect(state.liveCodeStream?.content).toBe("<h1>Hel");
    expect(state.centerMode).toBe("code");

    state = applyDaemonEvent(state, {
      type: "tool_call_args_delta",
      session_id: "s1",
      tool_call_id: "call_0",
      tool_name: "write_file",
      arguments_delta: 'lo</h1>\\n<p>World</p>"}',
    });
    expect(state.liveCodeStream?.content).toBe("<h1>Hello</h1>\n<p>World</p>");

    state = applyDaemonEvent(state, {
      type: "tool_call_finished",
      call_id: "call_0",
      tool: "write_file",
      ok: true,
      duration_ms: 9,
      output: { path: "index.html", added_lines: 2, removed_lines: 0 },
    });
    expect(state.liveCodeStream).toBeNull();
  });

  it("streams reasoning_delta into assistant reasoning and combines with token_delta", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "reasoning_delta",
      agent_id: "main",
      delta: "Step 1: inspect files. ",
    });
    state = applyDaemonEvent(state, {
      type: "reasoning_delta",
      agent_id: "main",
      delta: "Step 2: plan edit.",
    });
    expect(state.stream).toHaveLength(1);
    expect(state.stream[0]).toMatchObject({
      kind: "assistant",
      text: "",
      reasoning: "Step 1: inspect files. Step 2: plan edit.",
      streaming: true,
    });

    state = applyDaemonEvent(state, {
      type: "token_delta",
      agent_id: "main",
      delta: "Done!",
    });
    expect(state.stream).toHaveLength(1);
    expect(state.stream[0]).toMatchObject({
      kind: "assistant",
      text: "Done!",
      reasoning: "Step 1: inspect files. Step 2: plan edit.",
      streaming: true,
    });

    state = applyDaemonEvent(state, {
      type: "message_completed",
      agent_id: "main",
      message: "Done!",
    });
    expect(state.stream[0]).toMatchObject({
      kind: "assistant",
      text: "Done!",
      reasoning: "Step 1: inspect files. Step 2: plan edit.",
      streaming: false,
    });
  });

  it("restores user_message bubbles and deduplicates consecutive identical prompts", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "user_message",
      agent_id: "main",
      content: "Explain the architecture",
    });
    // Duplicate immediate emission should not double-render
    state = applyDaemonEvent(state, {
      type: "user_message",
      agent_id: "main",
      content: "Explain the architecture",
    });
    expect(state.stream).toHaveLength(1);
    expect(state.stream[0]).toMatchObject({
      kind: "user",
      text: "Explain the architecture",
    });

    state = applyDaemonEvent(state, {
      type: "message_completed",
      agent_id: "main",
      message: "It is a 3-pane workbench.",
    });
    state = applyDaemonEvent(state, {
      type: "user_message",
      agent_id: "main",
      content: "Explain the architecture",
    });
    expect(state.stream).toHaveLength(3);
    expect(state.stream[2]).toMatchObject({
      kind: "user",
      text: "Explain the architecture",
    });
  });

  it("applies model_changed and turn_telemetry to thinkLevel, providers, health, and telemetry", () => {
    let state = createInitialState();
    state = {
      ...state,
      health: {
        status: "ok",
        version: "0.1.0",
        project_root: "C:/work/demo",
        project_name: "demo",
        profile: "dev",
        provider: "local",
        active_provider: "local",
        model: "qwen3-8b",
        active_model: "qwen3-8b",
        max_context_tokens: 32768,
        capabilities: {
          skills: 0,
          python_tools: 0,
          mcp_tools: 0,
          slash_commands: 0,
          automations: 0,
          total: 0,
        },
        uv_available: false,
        pid: 1234,
        think_level: "off",
      },
      modelOptions: [
        { id: "local", kind: "openai_compatible", model: "qwen3-8b", is_active: true },
        { id: "openai", kind: "openai_compatible", model: "gpt-4o", is_active: false },
      ],
    };

    state = applyDaemonEvent(state, {
      type: "model_changed",
      provider: "openai",
      model: "gpt-4.1",
      think_level: "high",
    });
    expect(state.thinkLevel).toBe("high");
    expect(state.health?.active_provider).toBe("openai");
    expect(state.health?.active_model).toBe("gpt-4.1");
    expect(state.health?.think_level).toBe("high");
    expect(state.modelOptions.find((m) => m.id === "openai")).toMatchObject({
      is_active: true,
      model: "gpt-4.1",
    });
    expect(state.modelOptions.find((m) => m.id === "local")?.is_active).toBe(false);

    state = applyDaemonEvent(state, {
      type: "turn_telemetry",
      agent_id: "main",
      provider: "openai",
      model: "gpt-4.1",
      ttft_ms: 215,
      duration_ms: 1420,
      prompt_tokens: 1800,
      completion_tokens: 340,
      tokens_per_sec: 48.6,
    });
    expect(state.lastTelemetry).toEqual({
      agent_id: "main",
      provider: "openai",
      model: "gpt-4.1",
      ttft_ms: 215,
      duration_ms: 1420,
      prompt_tokens: 1800,
      completion_tokens: 340,
      tokens_per_sec: 48.6,
    });
    expect(state.tokensUsed).toBe(2140);
  });

  it("defaults swarmConfig.multi_provider_routing to false and applies SwarmConfigChanged", () => {
    let state = createInitialState();
    expect(state.swarmConfig.multi_provider_routing).toBe(false);

    state = applyDaemonEvent(state, {
      type: "swarm_config_changed",
      config: {
        ...state.swarmConfig,
        multi_provider_routing: true,
        allowed_providers: ["openai", "anthropic"],
        max_cost_tier: "mid",
      },
    });
    expect(state.swarmConfig.multi_provider_routing).toBe(true);
    expect(state.swarmConfig.allowed_providers).toEqual(["openai", "anthropic"]);
    expect(state.swarmConfig.max_cost_tier).toBe("mid");
  });

  it("tracks SubagentSpawned, SubagentFailover, SubagentMailboxMessage, and SubagentCompleted", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "subagent_spawned",
      run_id: "run-1",
      agent_id: "sub-rust-1",
      role: "rust-auditor",
      task_name: "Audit Cargo crates",
      provider: "openai",
      model: "gpt-4.1",
      isolation: "worktree",
      depth: 1,
      preloaded_skills: ["rust-systems-craft"],
    });

    expect(state.subagentLive["sub-rust-1"]).toMatchObject({
      role: "rust-auditor",
      task_name: "Audit Cargo crates",
      status: "running",
      provider: "openai",
      model: "gpt-4.1",
      preloaded_skills: ["rust-systems-craft"],
    });
    expect(state.subagentRuns).toHaveLength(1);
    expect(state.selectedSubagentId).toBe("sub-rust-1");

    state = applyDaemonEvent(state, {
      type: "subagent_failover",
      run_id: "run-1",
      agent_id: "sub-rust-1",
      from_provider: "openai",
      from_model: "gpt-4.1",
      to_provider: "anthropic",
      to_model: "claude-sonnet-4",
      reason: "429 rate_limit",
      tier: 2,
    });
    expect(state.subagentLive["sub-rust-1"].provider).toBe("anthropic");
    expect(state.subagentLive["sub-rust-1"].model).toBe("claude-sonnet-4");
    expect(state.subagentLive["sub-rust-1"].previousProvider).toBe("openai");
    expect(state.subagentLive["sub-rust-1"].previousModel).toBe("gpt-4.1");
    expect(state.subagentLive["sub-rust-1"].failovers).toHaveLength(1);
    expect(state.subagentLive["sub-rust-1"].failovers[0].reason).toBe("429 rate_limit");

    state = applyDaemonEvent(state, {
      type: "subagent_mailbox_message",
      run_id: "run-1",
      from_agent: "sub-rust-1",
      to_agent: "sub-ui-2",
      subject: "API schema frozen",
      body: "RPC methods are ready for GUI wiring.",
    });
    expect(state.subagentLive["sub-rust-1"].mailbox).toHaveLength(1);
    expect(state.subagentLive["sub-ui-2"].mailbox).toHaveLength(1);
    expect(state.subagentLive["sub-ui-2"].mailbox[0].subject).toBe("API schema frozen");

    state = applyDaemonEvent(state, {
      type: "subagent_completed",
      run_id: "run-1",
      agent_id: "sub-rust-1",
      role: "rust-auditor",
      status: "completed",
      summary: "All crates verified cleanly.",
      tokens_used: 3420,
      duration_ms: 8200,
      changed_files: ["crates/fero-core/src/lib.rs"],
      worktree_id: "wt-rust-1",
    });
    expect(state.subagentLive["sub-rust-1"]).toMatchObject({
      status: "completed",
      summary: "All crates verified cleanly.",
      tokens_used: 3420,
      duration_ms: 8200,
      worktree_id: "wt-rust-1",
    });
    expect(state.subagentRuns[0]).toMatchObject({
      agent_id: "sub-rust-1",
      status: "completed",
      tokens_used: 3420,
      worktree_id: "wt-rust-1",
    });
  });

  it("preserves origin_* provenance fields on subagent-tagged HITL InputRequested", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "input_requested",
      request: {
        request_id: "hitl-sub-1",
        session_id: "sess-1",
        agent_id: "sub-sec-1",
        created_at: "2026-12-25T08:00:00Z",
        origin_agent_id: "sub-sec-1",
        origin_role: "security-auditor",
        origin_provider: "anthropic",
        origin_model: "claude-sonnet-4",
        kind: {
          kind: "permission_approval",
          action: "run_shell",
          target: "cargo audit",
          rationale: "Check workspace dependencies for CVEs",
        },
      },
    });

    expect(state.pendingInputs).toHaveLength(1);
    expect(state.pendingInputs[0]).toMatchObject({
      origin_agent_id: "sub-sec-1",
      origin_role: "security-auditor",
      origin_provider: "anthropic",
      origin_model: "claude-sonnet-4",
    });
  });

  it("clamps per-subagent streamText and reasoningText buffers to MAX_SUBAGENT_BUFFER (8000 chars)", () => {
    let state = createInitialState();
    const chunkA = "A".repeat(5000);
    const chunkB = "B".repeat(5000);

    state = applyDaemonEvent(state, {
      type: "subagent_token_delta",
      run_id: "run-buf",
      agent_id: "sub-stream-1",
      delta: chunkA,
    });
    state = applyDaemonEvent(state, {
      type: "subagent_token_delta",
      run_id: "run-buf",
      agent_id: "sub-stream-1",
      delta: chunkB,
    });

    state = applyDaemonEvent(state, {
      type: "subagent_reasoning_delta",
      run_id: "run-buf",
      agent_id: "sub-stream-1",
      delta: chunkA,
    });
    state = applyDaemonEvent(state, {
      type: "subagent_reasoning_delta",
      run_id: "run-buf",
      agent_id: "sub-stream-1",
      delta: chunkB,
    });

    const buf = state.subagentLive["sub-stream-1"];
    expect(buf.streamText.length).toBeLessThanOrEqual(MAX_SUBAGENT_BUFFER);
    expect(buf.streamText.length).toBe(8000);
    expect(buf.streamText.endsWith("B".repeat(5000))).toBe(true);
    expect(buf.reasoningText.length).toBeLessThanOrEqual(MAX_SUBAGENT_BUFFER);
    expect(buf.reasoningText.length).toBe(8000);
  });

  it("syncs config.get & config.update round-trip state and handles config_changed events", async () => {
    const sampleConfig: FeroFullConfig = {
      general: {
        default_profile: "safe",
        auto_seed_skills_on_project_add: true,
        workspace_root: "C:/work/demo",
        global_config_path: "C:/Users/syntax/.fero/config.toml",
        project_config_path: "C:/work/demo/.fero/config.toml",
      },
      llm: {
        active_provider: "openai",
        active_model: "gpt-4.1",
        has_api_key: true,
        api_key_env: "OPENAI_API_KEY",
        think_level: "medium",
        max_context_tokens: 128_000,
        compaction_threshold_ratio: 0.8,
        stream_enabled: true,
        request_timeout_sec: 150,
      },
      swarm: {
        ...createDefaultSwarmConfig(),
        max_parallel_agents: 6,
      },
      permissions: {
        active_profile: "safe",
        shell_default_timeout_ms: 45_000,
        shell_max_timeout_ms: 600_000,
        allow_always_rules: [{ action: "run_shell", target: "cargo test" }],
      },
      automations: {
        enabled: true,
        default_cooldown_sec: 120,
        default_daily_token_budget: 300_000,
      },
      telemetry: {
        log_level: "debug",
        log_dir: "C:/work/demo/.fero/logs",
        max_log_file_mb: 50,
        retain_days: 30,
      },
    };

    const callMock = vi.fn(async (method: string, params?: Record<string, unknown>) => {
      if (method === "config.get") return sampleConfig;
      if (method === "permissions.rules.list") {
        return { rules: sampleConfig.permissions.allow_always_rules };
      }
      if (method === "config.update") {
        return {
          updated: true,
          scope: String(params?.scope ?? "project"),
          sections: ["llm", "swarm"],
          saved_path: sampleConfig.general.project_config_path,
        };
      }
      throw new Error(`unexpected method ${method}`);
    });
    const fakeClient = { call: callMock } as unknown as FeroRpcClient;

    let state = createInitialState();
    const fetched = await refreshFullConfig(fakeClient);
    state = applyPermissionRules(applyFullConfig(state, fetched.config), fetched.rules);

    expect(state.fullConfig?.llm.max_context_tokens).toBe(128_000);
    expect(state.maxTokens).toBe(128_000);
    expect(state.profile).toBe("safe");
    expect(state.thinkLevel).toBe("medium");
    expect(state.swarmConfig.max_parallel_agents).toBe(6);
    expect(state.permissionRules).toEqual([{ action: "run_shell", target: "cargo test" }]);

    const updateRes = await updateFullConfig(fakeClient, {
      scope: "project",
      llm: { think_level: "high" },
      swarm: { max_parallel_agents: 8 },
    });
    expect(updateRes.updated).toBe(true);
    expect(callMock).toHaveBeenCalledWith("config.update", {
      scope: "project",
      llm: { think_level: "high" },
      swarm: { max_parallel_agents: 8 },
    });

    const revBefore = state.configRevision;
    state = applyDaemonEvent(state, {
      type: "config_changed",
      scope: "project",
      sections: ["llm", "swarm"],
    });
    expect(state.configRevision).toBe(revBefore + 1);
  });

  it("updates permissionRules cleanly via permissions.rules.add and permissions.rules.delete", async () => {
    let rules = [{ action: "run_shell", target: "cargo check" }];
    const callMock = vi.fn(async (method: string, params?: Record<string, unknown>) => {
      if (method === "permissions.rules.add") {
        rules = [
          ...rules,
          { action: String(params?.action), target: String(params?.target) },
        ];
        return { rules };
      }
      if (method === "permissions.rules.delete") {
        rules = rules.filter(
          (r) => !(r.action === params?.action && r.target === params?.target),
        );
        return { deleted: true, rules };
      }
      throw new Error(`unexpected method ${method}`);
    });
    const fakeClient = { call: callMock } as unknown as FeroRpcClient;

    let state = applyPermissionRules(createInitialState(), rules);
    expect(state.permissionRules).toHaveLength(1);

    const afterAdd = await addPermissionRule(fakeClient, "write_file", "src/**");
    state = applyPermissionRules(state, afterAdd);
    expect(state.permissionRules).toHaveLength(2);
    expect(state.permissionRules[1]).toEqual({ action: "write_file", target: "src/**" });

    const afterDel = await deletePermissionRule(fakeClient, "run_shell", "cargo check");
    expect(afterDel.deleted).toBe(true);
    state = applyPermissionRules(state, afterDel.rules);
    expect(state.permissionRules).toEqual([{ action: "write_file", target: "src/**" }]);
  });

  it("resets open circuit breakers to closed via swarm.pool.reset_breaker", async () => {
    const openEntry: ModelPoolEntry = {
      provider: "openai",
      model: "gpt-4.1",
      dialect: "openai_compatible",
      context_window: 128_000,
      supports_tools: true,
      supports_thinking: true,
      cost_tier: "mid",
      tags: ["coding"],
      configured: true,
      circuit_state: "open",
      cooldown_remaining_sec: 45,
      last_failure_kind: "rate_limit",
      last_error: "429 Too Many Requests",
    };
    const closedEntry: ModelPoolEntry = {
      ...openEntry,
      circuit_state: "closed",
      cooldown_remaining_sec: 0,
      last_failure_kind: null,
      last_error: null,
    };

    const callMock = vi.fn(async (method: string) => {
      if (method === "swarm.pool.reset_breaker") {
        return { reset_count: 1, pool: [closedEntry] };
      }
      throw new Error(`unexpected method ${method}`);
    });
    const fakeClient = { call: callMock } as unknown as FeroRpcClient;

    let state = applyModelPool(createInitialState(), [openEntry]);
    expect(state.modelPool[0].circuit_state).toBe("open");

    const res = await resetModelBreaker(fakeClient, "openai", "gpt-4.1");
    expect(res.reset_count).toBe(1);
    expect(callMock).toHaveBeenCalledWith("swarm.pool.reset_breaker", {
      provider: "openai",
      model: "gpt-4.1",
    });

    state = applyModelPool(state, res.pool);
    expect(state.modelPool[0].circuit_state).toBe("closed");
    expect(state.modelPool[0].cooldown_remaining_sec).toBe(0);
  });

  it("defaults multi_provider_routing to false and flips cleanly on swarm.config.set update", async () => {
    let state = createInitialState();
    expect(state.swarmConfig.enabled).toBe(true);
    expect(state.swarmConfig.multi_provider_routing).toBe(false);

    const callMock = vi.fn(async (method: string, params?: Record<string, unknown>) => {
      if (method === "swarm.config.set") {
        return {
          ...state.swarmConfig,
          ...(params ?? {}),
        };
      }
      throw new Error(`unexpected method ${method}`);
    });
    const fakeClient = { call: callMock } as unknown as FeroRpcClient;

    const updated = await updateSwarmConfig(fakeClient, {
      multi_provider_routing: true,
    });
    state = { ...state, swarmConfig: updated };
    expect(state.swarmConfig.multi_provider_routing).toBe(true);

    const turnedOff = await updateSwarmConfig(fakeClient, {
      multi_provider_routing: false,
    });
    state = { ...state, swarmConfig: turnedOff };
    expect(state.swarmConfig.multi_provider_routing).toBe(false);
  });

  it("defaults rightDrawerOpen to false and opens/closes/toggles on demand", () => {
    let state = createInitialState();
    expect(state.rightDrawerOpen).toBe(false);
    expect(state.rightDrawerTab).toBe("terminal");

    state = openRightDrawer(state, "code");
    expect(state.rightDrawerOpen).toBe(true);
    expect(state.rightDrawerTab).toBe("code");

    state = toggleRightDrawer(state);
    expect(state.rightDrawerOpen).toBe(false);

    state = toggleRightDrawer(state);
    expect(state.rightDrawerOpen).toBe(true);

    state = closeRightDrawer(state);
    expect(state.rightDrawerOpen).toBe(false);
  });

  it("handles terminal_task_started, terminal_output_delta, and terminal_task_finished cleanly", () => {
    let state = createInitialState();

    state = applyDaemonEvent(state, {
      type: "terminal_task_started",
      session_id: "sess-1",
      task: {
        task_id: "task-1",
        session_id: "sess-1",
        command: "cargo test --workspace",
        cwd: "C:/work/demo",
        status: "running",
        pid: 4242,
        started_at: "2026-12-25T10:00:00Z",
        duration_ms: 0,
        line_count: 0,
        is_background: false,
      },
    });
    expect(state.terminalTasks).toHaveLength(1);
    expect(state.selectedTerminalTaskId).toBe("task-1");

    state = applyDaemonEvent(state, {
      type: "terminal_output_delta",
      session_id: "sess-1",
      task_id: "task-1",
      start_line: 1,
      lines: ["compiling fero-core...", "running 12 tests"],
      stream: "stdout",
    });
    state = applyDaemonEvent(state, {
      type: "terminal_output_delta",
      session_id: "sess-1",
      task_id: "task-1",
      start_line: 3,
      lines: ["warning: unused var"],
      stream: "stderr",
    });
    expect(state.terminalOutputs["task-1"]).toHaveLength(3);
    expect(state.terminalOutputs["task-1"][2]).toEqual({
      line_number: 3,
      stream: "stderr",
      text: "warning: unused var",
    });
    expect(state.terminalTasks[0].line_count).toBe(3);

    // Verify bounding to MAX_TERMINAL_OUTPUT_LINES (2000)
    const manyLines = Array.from({ length: 2100 }, (_, i) => `line-${i}`);
    state = applyDaemonEvent(state, {
      type: "terminal_output_delta",
      session_id: "sess-1",
      task_id: "task-1",
      start_line: 4,
      lines: manyLines,
      stream: "stdout",
    });
    expect(state.terminalOutputs["task-1"].length).toBe(MAX_TERMINAL_OUTPUT_LINES);

    state = applyDaemonEvent(state, {
      type: "terminal_task_finished",
      session_id: "sess-1",
      task_id: "task-1",
      status: "completed",
      exit_code: 0,
      duration_ms: 1850,
    });
    expect(state.terminalTasks[0]).toMatchObject({
      task_id: "task-1",
      status: "completed",
      exit_code: 0,
      duration_ms: 1850,
    });
  });

  it("reconciles parallel tool calls strictly by unique call_id and clears stale running spinners on idle", () => {
    let state = createInitialState();

    // Two parallel calls to the SAME tool name with distinct call_ids
    state = applyDaemonEvent(state, {
      type: "tool_call_started",
      call_id: "call-a",
      tool: "read_file",
      args: { path: "src/a.ts" },
    });
    state = applyDaemonEvent(state, {
      type: "tool_call_started",
      call_id: "call-b",
      tool: "read_file",
      args: { path: "src/b.ts" },
    });
    state = applyDaemonEvent(state, {
      type: "tool_call_started",
      call_id: "call-c",
      tool: "run_shell",
      args: { command: "echo hi" },
    });

    // Finish call-b BEFORE call-a -> must match call-b strictly (no swapped outputs)
    state = applyDaemonEvent(state, {
      type: "tool_call_finished",
      call_id: "call-b",
      tool: "read_file",
      ok: true,
      duration_ms: 12,
      output: { path: "src/b.ts", content: "B" },
    });

    const entryA = state.stream.find((e) => e.kind === "tool" && e.call_id === "call-a");
    const entryB = state.stream.find((e) => e.kind === "tool" && e.call_id === "call-b");
    expect(entryA).toMatchObject({ kind: "tool", call_id: "call-a", status: "running" });
    expect(entryB).toMatchObject({
      kind: "tool",
      call_id: "call-b",
      status: "ok",
      output: { path: "src/b.ts", content: "B" },
    });

    // Agent transitions to idle while call-a and call-c are still marked running -> must clear stale spinners
    state = applyDaemonEvent(state, {
      type: "agent_state_changed",
      agent_id: "main",
      previous: "running",
      current: "idle",
    });

    const staleRunning = state.stream.filter(
      (e) => e.kind === "tool" && e.status === "running",
    );
    expect(staleRunning).toHaveLength(0);
    const reconciledA = state.stream.find(
      (e) => e.kind === "tool" && e.call_id === "call-a",
    );
    expect(reconciledA).toMatchObject({ kind: "tool", call_id: "call-a", status: "err" });
  });

  it("updates taskChecklist on task_checklist_updated events", () => {
    let state = createInitialState();
    expect(state.taskChecklist).toEqual([]);

    state = applyDaemonEvent(state, {
      type: "task_checklist_updated",
      session_id: "sess-1",
      items: [
        { id: "1", title: "Audit protocol contracts", status: "completed" },
        { id: "2", title: "Implement TerminalTasksPanel", status: "in_progress" },
        { id: "3", title: "Run build and tests", status: "pending" },
      ],
    });
    expect(state.taskChecklist).toHaveLength(3);
    expect(state.taskChecklist[0].status).toBe("completed");
    expect(state.taskChecklist[1].status).toBe("in_progress");
  });

  it("populates model, durationMs, and totalTokens on assistant messages from message_completed and session.history metadata", () => {
    let state = createInitialState();
    state = {
      ...state,
      health: {
        status: "ok",
        version: "0.1.0",
        project_root: "C:/work/demo",
        project_name: "demo",
        profile: "dev",
        provider: "local",
        active_provider: "local",
        model: "qwen3.5-9b",
        active_model: "qwen3.5-9b",
        max_context_tokens: 32768,
        capabilities: {
          skills: 0,
          python_tools: 0,
          mcp_tools: 0,
          slash_commands: 0,
          automations: 0,
          total: 0,
        },
        uv_available: false,
      },
    };

    // Streaming delta immediately tags active provider/model
    state = applyDaemonEvent(state, {
      type: "token_delta",
      agent_id: "main",
      delta: "Working on it",
    });
    expect(state.stream[0]).toMatchObject({
      kind: "assistant",
      streaming: true,
      provider: "local",
      model: "qwen3.5-9b",
    });

    // message_completed updates durationMs & token counts
    state = applyDaemonEvent(state, {
      type: "message_completed",
      agent_id: "main",
      message: "Working on it",
      provider: "local",
      model: "qwen3.5-9b",
      duration_ms: 1840,
      prompt_tokens: 900,
      completion_tokens: 340,
      total_tokens: 1240,
    });
    expect(state.stream[0]).toMatchObject({
      kind: "assistant",
      streaming: false,
      provider: "local",
      model: "qwen3.5-9b",
      durationMs: 1840,
      promptTokens: 900,
      completionTokens: 340,
      totalTokens: 1240,
    });

    // Historical session.history envelope with metadata hydrates assistant entry
    state = applyHistoryEnvelope(state, {
      seq: 2,
      timestamp: "2026-12-25T11:00:00Z",
      session_id: "sess-1",
      event: {
        type: "message_completed",
        agent_id: "main",
        message: "Historical response",
      },
      metadata: {
        provider: "anthropic",
        model: "claude-sonnet-4",
        duration_ms: 2150,
        prompt_tokens: 1000,
        completion_tokens: 500,
        total_tokens: 1500,
      },
    });
    expect(state.stream[1]).toMatchObject({
      kind: "assistant",
      text: "Historical response",
      streaming: false,
      provider: "anthropic",
      model: "claude-sonnet-4",
      durationMs: 2150,
      totalTokens: 1500,
    });
  });

  it("updates providers[i].models enabled/disabled state via toggleProviderModel", async () => {
    let state = createInitialState();
    state = {
      ...state,
      modelOptions: [
        {
          id: "openrouter",
          kind: "openai_compatible",
          model: "anthropic/claude-sonnet-4",
          is_active: true,
          models: [
            {
              id: "anthropic/claude-sonnet-4",
              enabled: true,
              context_window: 200_000,
              supports_thinking: true,
              supported_think_levels: ["off", "low", "medium", "high"],
            },
            {
              id: "deepseek/deepseek-r1",
              enabled: false,
              context_window: 128_000,
              supports_thinking: true,
              supported_think_levels: ["off", "medium", "high"],
            },
          ],
        },
      ],
    };

    const callMock = vi.fn(async (method: string, params?: Record<string, unknown>) => {
      if (method === "provider.models.toggle") {
        const updatedModels = [
          {
            id: "anthropic/claude-sonnet-4",
            enabled: true,
            context_window: 200_000,
            supports_thinking: true,
            supported_think_levels: ["off", "low", "medium", "high"] as const,
          },
          {
            id: String(params?.model ?? "deepseek/deepseek-r1"),
            enabled: Boolean(params?.enabled),
            context_window: 128_000,
            supports_thinking: true,
            supported_think_levels: ["off", "medium", "high"] as const,
          },
        ];
        return {
          provider: "openrouter",
          models: updatedModels,
          providers: [
            {
              ...state.modelOptions[0],
              models: updatedModels,
            },
          ],
        };
      }
      throw new Error(`unexpected method ${method}`);
    });
    const fakeClient = { call: callMock } as unknown as FeroRpcClient;

    const res = await toggleProviderModel(fakeClient, {
      provider: "openrouter",
      model: "deepseek/deepseek-r1",
      enabled: true,
    });
    expect(callMock).toHaveBeenCalledWith("provider.models.toggle", {
      provider: "openrouter",
      model: "deepseek/deepseek-r1",
      enabled: true,
    });

    state = applyProviderModelsToggle(state, res);
    expect(state.modelOptions[0].models?.[1]).toMatchObject({
      id: "deepseek/deepseek-r1",
      enabled: true,
    });
  });

  it("resolves per-model supports_thinking and supported_think_levels accurately", () => {
    const providers = [
      {
        id: "openrouter",
        kind: "openai_compatible",
        model: "gpt-4o",
        is_active: true,
        supports_thinking: false,
        models: [
          {
            id: "gpt-4o",
            enabled: true,
            context_window: 128_000,
            supports_thinking: false,
            supported_think_levels: [],
          },
          {
            id: "deepseek/deepseek-r1",
            enabled: true,
            context_window: 64_000,
            supports_thinking: true,
            supported_think_levels: ["off", "medium", "high"] as ("off" | "medium" | "high")[],
          },
        ],
      },
    ];

    const nonThinkCaps = resolveActiveModelCapabilities(providers, "openrouter", "gpt-4o");
    expect(nonThinkCaps.supportsThinking).toBe(false);
    expect(nonThinkCaps.supportedThinkLevels).toEqual([]);
    expect(nonThinkCaps.contextWindow).toBe(128_000);

    const thinkCaps = resolveActiveModelCapabilities(
      providers,
      "openrouter",
      "deepseek/deepseek-r1",
    );
    expect(thinkCaps.supportsThinking).toBe(true);
    expect(thinkCaps.supportedThinkLevels).toEqual(["off", "medium", "high"]);
    expect(thinkCaps.contextWindow).toBe(64_000);
  });
});
