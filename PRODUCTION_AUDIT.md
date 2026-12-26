# Fero Production Hardening & Ecosystem Overhaul Audit (`PRODUCTION_AUDIT.md`)

**Date:** 2026-12-25  
**Scope:** `fero-protocol`, `fero-core`, `fero-tui`, `fero-gui` (Rust + React/TypeScript)  
**Status:** **COMPLETED & VERIFIED (134/134 Automated Tests + 100% Live Manual E2E Pass, 0 Warnings, 0 Leaked Secrets)**

---

## 1. Track 0A — Exhaustive Codebase Audit Findings (All Resolved)

### 1.1 Critical Security & Correctness Defects
- [x] **Path Traversal Bypass (`fero-core/src/tools.rs`)**: Added `resolve_workspace_path()` rejecting `Component::ParentDir`, absolute escapes, and symlink escapes across `read_file`, `list_dir`, `edit_file`, `write_file`, and `append_file`. Covered by `file_tools_block_path_traversal_escapes`.
- [x] **Unbounded `tool_calls[idx]` Allocation (`state_machine.rs`)**: Clamped `index` (`<= 64`) and switched `OpenAiSseAssembler` / `AnthropicSseAssembler` to `BTreeMap<u32, _>`.
- [x] **Tokio `blocking_read`/`blocking_write` Panic Hazard (`permission.rs`)**: Replaced async `RwLock` on `PermissionProfile` with `std::sync::RwLock` so `current_profile()` / `set_profile()` never panic inside Tokio.
- [x] **RwLock Across `.await` (`mcp/manager.rs`)**: Snapshotted `clients` & `tools_cache` before awaiting `c.is_alive().await`.
- [x] **WebSocket Task Leak (`transport/ws.rs`)**: Aborted sibling tasks immediately on disconnect in `tokio::select!`.

### 1.2 Non-Test `.unwrap()` / `.expect()` / `panic!()` Remediation
- [x] `crates/fero-core/src/storage/sqlite.rs`: Replaced all 6 `CapabilityKind::parse`/`CapabilitySource::parse` `.unwrap()` calls with typed `rusqlite::Error`; fixed FTS5 empty query crash.
- [x] `crates/fero-core/src/transport/ws.rs`: Replaced `axum::serve(...).await.unwrap()` with error logging.
- [x] `crates/fero-core/src/llm/` (replaced `llm.rs`): Zero `.expect()` on `reqwest::Client::builder()`; typed `CoreError::LlmProvider`.
- [x] `crates/fero-core/src/sandbox/uv_runner.rs`: Removed `.expect("uv not found")` in `build_command`.
- [x] `crates/fero-core/src/automation/engine.rs`: Removed `.unwrap()` in `merged.remove(&name)`.
- [x] `crates/fero-core/src/main.rs`: Removed `.expect()` on signal handlers and installed panic hook.

### 1.3 Windows & Platform Hardening
- [x] Stripped `\\?\` verbatim prefixes before child process spawning in `mcp/client.rs`, `worktree/mod.rs`, `sandbox/uv_runner.rs`, `fero-gui/src/commands.rs`, and `fero-tui/src/main.rs` (`ensure_daemon_running_for_root` + `fero doctor`).
- [x] Preserved essential Windows env vars (`PATHEXT`, `COMSPEC`, `WINDIR`, `APPDATA`, `LOCALAPPDATA`, `ProgramFiles`, `ProgramFiles(x86)`, `USERNAME`) in `SecretVault::build_env` and wired `SecretVault` into `UvToolRunner`.
- [x] Implemented `atomic_write_string()` with unique UUID temp files (used across `config.rs`, `tools.rs`, `llm/catalog.rs`, `fero-gui/src/commands.rs`).
- [x] Fixed `open_path_in_os` in `fero-gui` for Windows separators and `http://`/`https://` URLs, plus `</script>` escaping in `build_html_preview_bundle`.

### 1.4 Provider, Streaming, HITL, Sessions & Observability Upgrades
- [x] Modularized `crates/fero-core/src/llm/` (`mod.rs`, `types.rs`, `openai_compat.rs`, `anthropic.rs`, `gemini.rs`, `catalog.rs`, `stream_normalizer.rs`, `router.rs`, `mock.rs`).
- [x] Implemented byte-safe `Utf8CarryBuffer`, `SseFramer`, stateful `ThinkTagParser` (`<think>`/`<thought>`), `DaemonEvent::ReasoningDelta`, `ThinkLevel` (`Off | Low | Medium | High`).
- [x] Implemented `stream_options` 400 auto-fallback, o-series/GPT-5 `max_completion_tokens`, non-streaming JSON fallback, tool-call JSON healing, deterministic fallback IDs (including 9-char Mistral IDs), `Retry-After` backoff, and automatic `fallback` provider failover.
- [x] Wired real `LlmChunk::Usage`, TTFT (ms), `tok/s` (`DaemonEvent::TurnTelemetry`), `DaemonEvent::UserMessage`, `DaemonEvent::ModelChanged`, and real `uptime_secs` in `daemon.health`.
- [x] Upgraded HITL with `InputDecision` (`AllowOnce`, `AllowSession`, `AllowAlways` persisted in `.fero/permissions.toml`, `Deny { reason }`, `ApproveWithModifiedArgs`) and fixed `selected_option` in `input.respond`.
- [x] Added `crates/fero-core/src/telemetry.rs`: rotating JSONL logs in `.fero/state/logs/` + `~/.fero/logs/`, central regex + vault secret redactor, panic hook, and `logs.tail` / `logs.export` RPCs.

---

## 2. Track 0B — OSS Coding Agent Benchmark Patterns Adopted

Synthesized from **OpenCode**, **Cline / Roo Code**, **Codex CLI**, **Aider**, **Goose**, **Zed Agent**, and **Continue**:
1. **3-Dialect Capability-Driven Wire Architecture**: `OpenAiCompat`, `AnthropicMessages`, `GeminiGenerate` with 16 built-in presets.
2. **Byte-Safe UTF-8 Carry Buffer + Stateful `<think>` Holdback Parser**: Zero corrupted multi-byte UTF-8 or leaked partial tags across TCP boundaries.
3. **Self-Healing Tool Calls**: `BTreeMap` index assembly, deterministic fallback IDs, JSON auto-repair, and fenced tool-call extraction.
4. **Hot-Swappable Provider/Model & Think Controls**: Live `provider.*`, `model.select`, `thinking.set` synced across daemon, TUI (`/model`, `/provider`, `/think`, `Ctrl+T`), and GUI (`TopBar`, `ModelsSettingsModal`, Composer Think toggle).
5. **Rich HITL Approvals**: Allow Once / Session / Always (`.fero/permissions.toml`) / Deny-with-feedback sent directly to the LLM.
6. **Observability & Diagnostics**: TTFT + `tok/s` telemetry, secret redaction, rotating JSONL logs, `fero logs`, `fero doctor`, and GUI `LogsDiagnosticsView`.

---

## 3. Execution Tracker

- **Wave 0:** Audit & OSS Benchmark — **DONE**
- **Wave 1:** `fero-protocol` + `fero-core` (Modular LLM, Telemetry, Security/Concurrency Fixes, HITL, Provider RPCs) — **DONE**
- **Wave 2:** `fero-tui` (CLI `provider`/`model`/`think`/`logs`/`doctor` + TUI `/model` picker, reasoning blocks, HITL feedback, telemetry) — **DONE**
- **Wave 3:** `fero-gui` (`ModelsSettingsModal`, TopBar Model Switcher, Think Toggle, Reasoning Accordion, HITL feedback, `LogsDiagnosticsView`) — **DONE**
- **Wave 4:** Automated Wire/Redaction/Vitest Suite (102/102) + Real Live Manual E2E Testing — **DONE**

---

## 4. Swarm v2 Production Upgrade (Fault-Tolerant Multi-Agent Mesh)

- [x] **Modular `crates/fero-core/src/swarm/`**: `config.rs`, `profiles.rs` (6 built-in roles + `.fero/agents/*.md` / `.agent/agents/*.md` YAML frontmatter), `model_pool.rs` (3-state `Closed | Open | HalfOpen` circuit breaker + strict opt-in `resolve_route`), `dag.rs` (Kahn cycle detection, implicit `share_worktree_of` ordering, failure cascade), `file_lease.rs` (Windows case-folding RAII `AgentLeaseScope`), `mailbox.rs` (bounded 64 msgs / 4 KB peer mailbox), `guard.rs` (shared atomic `SwarmTokenBudget` + `ToolLoopDetector`), `runner.rs` (Context Firewall, preloaded skills + disk fallback, role memory, Tier-1 auto-failover, Tier-2 `NeedsReassignment`, tagged HITL with cancel unblocking), and `mod.rs` (`SwarmCoordinator` + boot-time `reconcile_on_startup`).
- [x] **Strict Opt-In Multi-Provider Routing (`multi_provider_routing = false` by default)**: Enforced at both system-prompt and `ModelPool::resolve_route` runtime layers; verified with 0 secondary HTTP calls in both automated and live manual E2E tests.
- [x] **SQLite v5 Migration & Worktree Hardening**: Added `subagent_runs`, `subagent_mailbox`, `agent_memory`; dirty main-tree conflict guard; Windows retry backoff on `git worktree remove --force`; unborn HEAD -> `file_lease` fallback.
- [x] **TUI/CLI & GUI Mission Control**: `fero agents list`, `fero swarm routing|allow|pool|status`, `/agents`, `/swarm`, tagged HITL origin pills, GUI `SwarmWorktreeView` Mission Control + `AgentsConfigView` + inline `ChatPanel` Swarm Group Cards + `ModelsSettingsModal` opt-in toggle.
- [x] **Verification**: 102/102 Rust tests (including 9/9 `swarm_v2_e2e.rs` adversarial tests) + 14/14 Vitest tests = **116/116 PASS**, 0 clippy warnings, 0 leaked secrets, plus full Wave 4.2 live manual E2E pass.

---

## 5. Phase 4A.4 / Swarm v2.1 Upgrade (Unified Settings Hub, Swarm Playbook & Specialist Hardening)

- [x] **Unified Config & Control RPCs**: Added `config.get`, `config.update` (scoped atomic write to `project` `.fero/config.toml` or `global` `~/.fero/config.toml` + live hot-apply + `DaemonEvent::ConfigChanged`), `permissions.rules.list`/`add`/`delete` (`.fero/permissions.toml`), `swarm.pool.reset_breaker`, and `daemon.doctor`.
- [x] **Explicit Orchestrator Swarm Playbook (`state_machine.rs`)**: Injected dynamic role catalog, direct-vs-delegate rules, `depends_on`/`share_worktree_of` DAG patterns, cross-agent API contract Mailbox rules, live recovery controls, and strict conditional opt-in routing guidance (`multi_provider_routing == false` omits secondary providers; `true` exposes healthy permitted `ModelPool` + `reassign_subagent`).
- [x] **Hardened Specialist Profiles (`swarm/profiles.rs`)**: Upgraded `coder` (exportable factory + main-module guard, consistent POST/GET API contracts, strict `new URL` + `http:`/`https:`, 1 MB body limit, separator-safe path traversal check, atomic writes), `frontend` (skill-first, relative `/api/...` + `window.location.origin`, contract check, CSS Grid/DOM self-check), `tester` (zero fake/duplicate servers, real module imports on ephemeral port 0 + adversarial edge cases), and `reviewer` (mandatory 5-point cross-file audit checklist with BLOCKER flags and `APPROVE`/`REQUEST_CHANGES` verdict).
- [x] **GUI Unified Settings Hub & Prominent Swarm Controls**: Added 7-section `SettingsView.tsx`, TopBar clickable `Swarm` pill + Settings gear, ActivityRail running badge/routing dot + Settings icon, and 5-tab `SwarmWorktreeView.tsx` (`Runs & Inspector`, `Routing & Pool` with `Reset Cooldown`, `Agent Profiles`, `Worktrees & Diff`, `Blackboard & Mailbox`).
- [x] **Verification**: **105/105 Rust tests + 18/18 Vitest tests = 123/123 PASS**, 0 warnings, plus live manual QA of `fero doctor`, WebSocket `config.get`/`config.update`/`permissions.rules.*`/`swarm.pool.reset_breaker`/`daemon.doctor`, and standalone `fero-gui.exe` bundle verification.

---

## 6. Phase 4A.5 Overhaul (Autonomous Completion Engine, Hidden Managed Terminal, `agent-brain` MCP & On-Demand Drawer GUI)

- [x] **Wave 1 (5 Core/Swarm/GUI Bug Fixes)**: `list_dir` excludes `.fero`/`.agent`/`.git`/`node_modules`/`target`/`.venv`/`__pycache__`/`dist`/`.next` by default (200-entry cap); Stage-1 skill catalog bounded to 20 entries / ~1,500 chars; `SwarmTaskSpec` optional `name`/`agent_id` matching LLM JSON schema 1:1; globally unique `tool_call_id` normalization + strict `call_id` GUI reconciliation & stale-spinner cleanup; `[Pinned Task Requirements — DO NOT FORGET]` preserved verbatim across `compact_session`; `effective_isolation` & `isolation_fallback_reason` surfaced on `SwarmTaskResult`; `coder`/`tester` ESM `import` & `package.json` `scripts` hygiene.
- [x] **Wave 2 (Zero-Popup Hidden Processes & Managed Terminal Engine)**: Central `process_util.rs` (`CREATE_NO_WINDOW = 0x0800_0000` + `kill_process_tree`) routed across all spawns; `terminal/mod.rs` (`TerminalManager`) with 5,000-line ring buffer, 50ms throttled live `TerminalOutputDelta`, non-blocking `run_shell` (`wait_ms`), `terminal_status`, `terminal_stop`, `terminal_list`, `terminal.*` RPCs, and clean shutdown teardown.
- [x] **Wave 3 (Autonomous Completion Engine)**: `update_task_checklist` + `DaemonEvent::TaskChecklistUpdated`, configurable `max_agent_turns` (default 50) & `max_auto_continues` (default 6), deterministic `should_auto_continue()` guard preventing premature text-only stops while checklist items or background terminals remain active (immediate `agent.cancel` abort).
- [x] **Wave 4 (First-Class `agent-brain` MCP Integration)**: `McpManager::brain_status()` auto-detection, frictionless read auto-allow in `SAFE`/`DEV` (and write auto-allow in `DEV`/`TURBO`), dynamic `build_brain_memory_prompt_section()` in main & subagent prompts, and live GUI "Search Brain Memory" box.
- [x] **Wave 5 (Conversation-First + On-Demand Collapsible Right Drawer GUI)**: Matte Obsidian (`#0C0D10`) redesign with collapsible Left Sidebar, primary Conversation Stage (`max-width: 860px` when drawer closed), Right Workbench Drawer closed by default (`Terminal` split output/tasks panel, `Review`, `Code`, `Preview`, `Swarm`), and **0 mock data**.
- [x] **Wave 6 (Verification)**: **112/112 Rust tests + 22/22 Vitest tests = 134/134 PASS**, 0 clippy warnings, 0 leaked secrets, plus full Wave 6.2 live manual E2E pass.
