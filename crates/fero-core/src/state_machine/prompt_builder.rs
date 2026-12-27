//! System prompt, intent protocol, brain memory, and completion guard helpers.

use crate::llm::LlmToolCall;
use uuid::Uuid;

pub(super) fn tail_utf8_preview(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_string()
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

/// Build the dynamic Stage-1 system prompt with gentle, non-coercive skill guidance
/// and the default English continuation prompt.
pub fn build_system_prompt(capability_summaries: &[String]) -> String {
    build_system_prompt_with_continuation(capability_summaries, None)
}

/// Build the dynamic Stage-1 system prompt with an optional global `continuation_prompt` override.
pub fn build_system_prompt_with_continuation(
    capability_summaries: &[String],
    continuation_prompt: Option<&str>,
) -> String {
    let continuation = continuation_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fero_protocol::DEFAULT_CONTINUATION_PROMPT);

    let os_shell_contract = if cfg!(windows) {
        "Runtime Shell Contract (Windows PowerShell 5.1): NEVER use bash operators (`&&`, `||`, `mkdir -p`, `rm -f`, `grep`, `head`, `curl -s`, `VAR=val cmd &`). Use `;`, `New-Item -ItemType Directory -Force`, `Remove-Item`, `Select-String`, `Invoke-RestMethod`, and `$env:PORT=3456`. Use `terminal_stop(task_id)` instead of global `taskkill /IM` or `Stop-Process -Name`."
    } else {
        "Runtime Shell Contract (POSIX sh): Use standard POSIX commands and `terminal_stop(task_id)` for managed background tasks; never run global `pkill`/`killall`."
    };

    let workflow_contract = "Planning & Completion Rules:\n\
- Simple Q&A or single-file edits: act directly without creating a heavy plan.\n\
- Multi-layer or multi-file tasks (3+ files, backend+frontend+DB+test): call `create_plan` first with shared `contract` (`api_routes`, `response_shapes`, `db_schema_notes`, `dom_ids_and_classes`), `tasks`, `owned_paths`, and `verification_commands`.\n\
- For surgical edits, prefer `edit_file` or `replace_lines(path, start_line, end_line, new_content)` instead of writing temporary `fix*.py` scripts.\n\
- For multi-step or file-mutating tasks, always finish by calling `finish_task(summary, verified_commands)` after all tests pass and temp files are removed.";

    if capability_summaries.is_empty() {
        format!(
            "You are Fero, a helpful coding agent. Prefer `ast_map` and `read_symbol` before reading full files so context stays lean.\n\n\
             {os_shell_contract}\n\n\
             {workflow_contract}\n\n\
             Continuation policy:\n{continuation}"
        )
    } else {
        format!(
            "You are Fero, a helpful coding agent. Prefer `ast_map` and `read_symbol` before reading full files so context stays lean.\n\n\
             {os_shell_contract}\n\n\
             {workflow_contract}\n\n\
             Available workspace capabilities and skills:\n{}\n\n\
             This workspace includes specialized skills listed above. Whenever a user's request overlaps with one of these domains (such as UI/frontend craft, architecture, testing, or tooling), you should check and load the relevant skill via `load_skill` (or discover more with `search_capabilities`) before implementing so your output follows those standards. Do not force-load unrelated skills for simple tasks that do not need them.\n\n\
             Continuation policy:\n{continuation}",
            capability_summaries.join("\n")
        )
    }
}

/// Normalize tool call IDs for a single LLM turn so empty, index-only (`"0"`), or duplicate
/// provider IDs are rewritten to globally unique `call_<8hex>` IDs within the session.
pub fn normalize_turn_tool_call_ids(
    tool_calls: &mut [LlmToolCall],
    seen: &mut std::collections::HashSet<String>,
) {
    for tc in tool_calls.iter_mut() {
        let trimmed = tc.id.trim();
        let is_weak = trimmed.is_empty()
            || trimmed.len() <= 2
            || trimmed.chars().all(|c| c.is_ascii_digit())
            || seen.contains(trimmed);
        if is_weak {
            let short: String = Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(8)
                .collect();
            tc.id = format!("call_{short}");
        }
        seen.insert(tc.id.clone());
    }
}

/// Build the mandatory always-on `intent-clarifier` & end-to-end delivery protocol section.
/// Ensures the agent deeply understands the user first (asking <= 3 high-leverage questions only
/// when ambiguous/high-impact), then designs -> plans (`create_plan`) -> executes (calling
/// `spawn_subagent` / Swarm waves when appropriate) -> keeps running continuously until verified
/// and approved by `finish_task`.
pub fn build_mandatory_intent_protocol_section(skill_body: Option<&str>) -> String {
    let skill_excerpt = skill_body
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(1800).collect::<String>())
        .unwrap_or_else(|| {
            "1. Check workspace & agent-brain context first.\n\
             2. Clarify ONLY when multiple valid interpretations, irreversible boundaries (DB/auth/API/security), or conflicting constraints exist — ask at most 2-3 high-leverage questions via `ask_user` with a `(Recommended)` default.\n\
             3. Never interrogate on clear, well-scoped requests; align quickly and proceed."
                .to_string()
        });

    format!(
        "\n\n## Mandatory User Intent & End-to-End Execution Protocol (`intent-clarifier` — ALWAYS ACTIVE)\n\
         {skill_excerpt}\n\n\
         ### End-to-End Delivery Flow (NEVER STOP HALFWAY)\n\
         1. **Understand the User First (`intent-clarifier`)**: Inspect existing workspace files and memory. If requirements are ambiguous or high-impact, align via `ask_user` (max 2-3 questions with recommended defaults). If the request is clear, move straight to design.\n\
         2. **Design & Plan (`create_plan`)**: For multi-file or full-stack projects, design the architecture and shared interface contract (`api_routes`, `response_shapes`, `db_schema_notes`, `dom_ids_and_classes`) and call `create_plan`.\n\
         3. **Execute & Delegate Smartly (`spawn_subagent` / Wave DAG)**: Handle small single-file tasks directly. For multi-layer or specialized work (backend + frontend + tests + verification), spawn specialist sub-agents on demand via `spawn_subagent` or let the Wave-Gated DAG run Wave 1 (code) -> Wave 2 (tester) -> Wave 3 (verify).\n\
         4. **Unbreakable Execution Bridge**: Keep working continuously until the entire project is complete, syntax-checked, tested, and approved by `finish_task`. If a tool or shell command fails, diagnose the root cause, fix the code, and re-run — NEVER stop early or leave partial work."
    )
}

/// Heuristic check for shell commands that execute project test suites.
pub(super) fn is_test_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    lower.contains("cargo test")
        || lower.contains("npm test")
        || lower.contains("npm run test")
        || lower.contains("pnpm test")
        || lower.contains("vitest")
        || lower.contains("jest")
        || lower.contains("pytest")
        || lower.contains("node --test")
}

/// Deterministic Autonomous Completion Guard: returns `Some(reason)` when the model emits a
/// text-only response while requested work is still visibly incomplete.
pub fn should_auto_continue(
    text: &str,
    checklist: &[fero_protocol::TaskChecklistItem],
    running_terminals: usize,
    last_turn_had_issue: bool,
) -> Option<String> {
    let unfinished: Vec<&str> = checklist
        .iter()
        .filter(|i| matches!(i.status.as_str(), "pending" | "in_progress"))
        .map(|i| i.title.as_str())
        .collect();
    if !unfinished.is_empty() {
        return Some(format!(
            "{} unfinished checklist item(s): {}",
            unfinished.len(),
            unfinished.join(", ")
        ));
    }
    if running_terminals > 0 {
        return Some(format!(
            "{running_terminals} background terminal task(s) still running — call terminal_status to monitor/verify"
        ));
    }
    if last_turn_had_issue {
        let lower = text.to_ascii_lowercase();
        const INTENT_PHRASES: &[&str] = &[
            "now i will",
            "let me ",
            "i'll now",
            "next i will",
            "şimdi ",
            "devam edeceğim",
            "checking...",
        ];
        if INTENT_PHRASES.iter().any(|p| lower.contains(p)) {
            return Some(
                "previous turn encountered an error/compaction and response narrated next steps without calling tools"
                    .into(),
            );
        }
    }
    None
}

/// Build the dynamic `agent-brain` MCP memory protocol section listing exact discovered tools.
pub fn build_brain_memory_prompt_section(brain: &fero_protocol::BrainMemoryStatus) -> String {
    if !brain.connected {
        return String::new();
    }
    let server = brain.server_id.as_deref().unwrap_or("agent-brain");
    let tools_list = if brain.tools.is_empty() {
        "(connected)".to_string()
    } else {
        brain
            .tools
            .iter()
            .map(|t| format!("`{t}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "\n\n## Persistent Brain Memory (`{server}` MCP)\n\
         Connected server: `{server}` | Discovered tools: {tools_list}\n\
         1. **Recall Before Acting:** At the start of a new session or non-trivial task, call `invoke_mcp_tool` on `{server}` with its discovered search/recall tool to retrieve project architecture, user preferences, past fixes, and reusable patterns.\n\
         2. **Compaction & Continuity:** After context compaction, rely on pinned task requirements + `{server}` recall to stay 100% aligned.\n\
         3. **Persist High-Value Knowledge:** After completing a significant feature, fixing a tricky root cause, or discovering an important convention, save a concise searchable entry via `{server}` (NEVER save API keys, secrets, or trivial chatter).\n"
    )
}

/// Build the token-efficient Swarm & Multi-Agent Operating Playbook injected into the
/// orchestrator system prompt whenever `swarm.enabled == true`.
/// Enforces strict opt-in multi-provider isolation: when `multi_provider_routing == false`,
/// secondary providers and `ModelPool` entries are NEVER exposed.
pub fn build_swarm_playbook_section(
    swarm_cfg: &fero_protocol::SwarmConfig,
    profiles: &[crate::swarm::profiles::AgentProfile],
    pool: &[crate::swarm::model_pool::ModelPoolEntry],
) -> String {
    if !swarm_cfg.enabled {
        return String::new();
    }

    let mut out = String::from("\n\n## Swarm & Multi-Agent Operating Playbook\n");
    out.push_str("You have first-class Swarm orchestration tools (`spawn_subagents`, `swarm_status`, `steer_subagent`, `resume_subagent`, `reassign_subagent`, `cancel_subagent`).\n\n");

    // 1. Dynamic Role Catalog
    out.push_str("### Active Specialist Roles\n");
    for p in profiles {
        let skills = if p.preload_skills.is_empty() {
            "none".to_string()
        } else {
            p.preload_skills.join(", ")
        };
        out.push_str(&format!(
            "- `{}` [isolation: `{}`, preload_skills: {}] — {}\n",
            p.name,
            p.isolation.as_str(),
            skills,
            p.description
        ));
    }

    // 2. Delegation & Orchestration Rules
    out.push_str(
        "\n### Delegation & Orchestration Rules\n\
         - **Direct vs. Delegate:** Handle single-file fixes, quick lookups, or small edits directly. Use `spawn_subagents` for multi-module features, full-stack (backend + frontend), independent parallel tasks, deep exploration + implementation, or build-test-review pipelines.\n\
         - **Parallel Fan-Out:** Dispatch independent tasks together in one `spawn_subagents` call with `isolation: \"worktree\"` (automatically falls back to `file_lease` in non-Git workspaces).\n\
         - **Dependent Verification Chain:** Wire `tester` with `depends_on: [\"backend\"]` and `share_worktree_of: \"backend\"` so `tester` executes inside `backend`'s exact worktree before merge.\n\
         - **Cross-Agent API Contracts (CRITICAL):** When splitting Backend and Frontend across parallel subagents, ALWAYS either specify the exact shared API endpoints + JSON response field schema upfront in BOTH prompts, OR instruct `backend` to send the exact contract via `send_agent_message(to_agent: \"frontend\", ...)` and instruct `frontend` to read it via `read_agent_messages` before writing client code.\n\
         - **Shared Knowledge & Skills:** Pass `preload_skills` for specialized roles (e.g., frontend/UI skills for `frontend`), share architectural plans via `Blackboard`, and instruct specialists to persist durable project conventions with `remember_agent_note`.\n\
         - **Live Control & Recovery:** Monitor with `swarm_status`, correct running agents with `steer_subagent`, apply targeted follow-ups in preserved worktrees with `resume_subagent`, halt a bad branch with `cancel_subagent`, and run `reviewer` before merging.\n\
         - **Merge Discipline:** Review diffs and verification outputs before merging multi-worktree work (respecting `auto_merge_verified` and user approval).\n",
    );

    // 3. Strict Conditional Opt-In Multi-Provider Guidance
    if !swarm_cfg.multi_provider_routing {
        out.push_str(
            "\n### Subagent Model Policy (Single-Model Mode)\n\
             Multi-provider subagent routing is currently OFF. All subagents automatically run on the active session model — do NOT pass alternate `provider` or `model` overrides.\n",
        );
    } else {
        let allowed = &swarm_cfg.allowed_providers;
        let healthy: Vec<String> = pool
            .iter()
            .filter(|e| {
                e.configured
                    && e.circuit_state != "open"
                    && e.cost_tier <= swarm_cfg.max_cost_tier
                    && (allowed.is_empty()
                        || allowed.iter().any(|a| a.eq_ignore_ascii_case(&e.provider)))
            })
            .map(|e| {
                format!(
                    "- `{}/{}` (cost={}, ctx={}k, tags=[{}])",
                    e.provider,
                    e.model,
                    e.cost_tier.as_str(),
                    e.context_window / 1024,
                    e.tags.join(", ")
                )
            })
            .collect();

        out.push_str("\n### Multi-Provider Subagent Routing (Opt-In Enabled)\n");
        if !healthy.is_empty() {
            out.push_str("Healthy permitted ModelPool:\n");
            out.push_str(&healthy.join("\n"));
            out.push('\n');
        }
        out.push_str(
            "- Assign the best-fit model per role (e.g., fast/local model for `explorer`, strong UI/reasoning model for `frontend`/`architect`/`reviewer`, reliable coding model for `coder`) and supply sensible `fallback_models`.\n\
             - If any subagent returns `status: \"needs_reassignment\"` (quota, auth error, timeout, or `tool_loop`), inspect its report and call `reassign_subagent(agent_id, provider, model, instruction)` to transfer its preserved worktree and checkpoint to a healthy alternative model instead of restarting from scratch.\n",
        );
    }

    out
}
