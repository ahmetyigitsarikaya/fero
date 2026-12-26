//! Main binary entrypoint for `fero`.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use clap::Parser;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use fero_protocol::{AgentState, DaemonEvent, InputKind, InputRequest};
use ratatui::{backend::CrosstermBackend, Terminal};
use serde_json::Value;

use fero_tui::client::{FeroClient, FeroSessionClient};
use fero_tui::ui::{parse_slash_command, App, ModelPickerEntry, ModelPickerState, SlashCommand};
use fero_tui::{
    AgentsCommands, AutomationCommands, Cli, Commands, ConfigCommands, ModelCommands,
    ProjectCommands, ProviderCommands, SwarmCommands,
};

fn main() -> anyhow::Result<()> {
    let builder = std::thread::Builder::new()
        .name("fero-main".into())
        .stack_size(8 * 1024 * 1024);
    let handle = builder
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 * 1024 * 1024)
                .build()?;
            rt.block_on(async_main())
        })
        .map_err(|e| anyhow::anyhow!("failed to spawn main thread: {e}"))?;
    match handle.join() {
        Ok(res) => res,
        Err(_) => anyhow::bail!("fero main thread panicked"),
    }
}

async fn async_main() -> anyhow::Result<()> {
    fero_core::telemetry::install_panic_hook("fero-tui");
    let cli = Cli::parse();

    match cli.command {
        Commands::Daemon { port, mock } => {
            println!("Starting Fero daemon on port {}...", port);
            println!("Run 'fero up' in another terminal to connect.");

            let core_binary = resolve_fero_core_binary();
            let mut cmd = std::process::Command::new(core_binary);
            cmd.arg("--port").arg(port.to_string()).arg("--foreground");
            if mock {
                cmd.arg("--mock");
            }
            let status = cmd
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()?;

            if !status.success() {
                anyhow::bail!("fero-core exited with status: {}", status);
            }
        }

        Commands::Up { profile, mock } => {
            let (client, health) = ensure_daemon_running(mock).await?;
            let _ = client
                .call(
                    "profile.set",
                    serde_json::json!({ "profile": profile.as_str() }),
                )
                .await;
            run_tui(client, health, profile.as_str(), mock).await?;
        }

        Commands::Turbo { mock } => {
            let (client, health) = ensure_daemon_running(mock).await?;
            let _ = client
                .call("profile.set", serde_json::json!({ "profile": "turbo" }))
                .await;
            run_tui(client, health, "turbo", mock).await?;
        }

        Commands::Stop => {
            let root = detect_workspace_root().await;
            let state_path = root.join(".fero").join("state").join("daemon.json");
            let Some(state) = FeroClient::discover_state(&root).await? else {
                println!("Fero daemon is already stopped.");
                return Ok(());
            };

            let client = FeroClient::new(state.ws_url);
            match client
                .call_with_timeout(
                    "daemon.shutdown",
                    serde_json::json!({}),
                    Duration::from_secs(3),
                )
                .await
            {
                Ok(_) => {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while Instant::now() < deadline && state_path.exists() {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                    if state_path.exists() {
                        let _ = tokio::fs::remove_file(&state_path).await;
                    }
                    println!("Fero daemon stopped (pid {}).", state.pid);
                }
                Err(_) => {
                    let _ = tokio::fs::remove_file(&state_path).await;
                    println!(
                        "Fero daemon was not reachable; cleaned up stale daemon.json (pid {}).",
                        state.pid
                    );
                }
            }
        }

        Commands::Run {
            prompt,
            profile,
            mock,
            session,
        } => {
            let root = detect_workspace_root().await;
            let exit_code = run_headless_prompt(&root, &prompt, profile, mock, session).await?;
            if exit_code != 0 {
                std::process::exit(exit_code);
            }
        }

        Commands::Project { command } => match command {
            ProjectCommands::Add {
                path,
                name,
                profile,
            } => {
                let target = match path {
                    Some(p) => p,
                    None => std::env::current_dir()?,
                };
                let perm = profile.map(|p| match p {
                    fero_tui::Profile::Safe => fero_protocol::PermissionProfile::Safe,
                    fero_tui::Profile::Dev => fero_protocol::PermissionProfile::Dev,
                    fero_tui::Profile::Turbo => fero_protocol::PermissionProfile::Turbo,
                });
                let registry = fero_core::projects::ProjectRegistry::default_registry()?;
                let rec = registry.register(&target, name.as_deref(), perm, None)?;
                println!(
                    "Registered project '{}' (id: {}, path: {}, profile: {})",
                    rec.name,
                    rec.id,
                    rec.root_path,
                    rec.default_profile.as_str()
                );
            }
            ProjectCommands::List => {
                let registry = fero_core::projects::ProjectRegistry::default_registry()?;
                let entries = registry.list()?;
                if entries.is_empty() {
                    println!(
                        "No registered projects. Run 'fero project add' in a project directory."
                    );
                } else {
                    println!(
                        "{:<18} {:<8} {:<8} {:<20} PATH",
                        "NAME", "PROFILE", "STATUS", "LAST OPENED"
                    );
                    for entry in entries {
                        let status = if entry.exists { "OK" } else { "MISSING" };
                        let opened = entry
                            .record
                            .last_opened_at
                            .format("%Y-%m-%d %H:%M")
                            .to_string();
                        println!(
                            "{:<18} {:<8} {:<8} {:<20} {}",
                            entry.record.name,
                            entry.record.default_profile.as_str(),
                            status,
                            opened,
                            entry.record.root_path
                        );
                    }
                }
            }
            ProjectCommands::Open {
                name_or_id,
                profile,
                mock,
            } => {
                let registry = fero_core::projects::ProjectRegistry::default_registry()?;
                let open_info = registry.open(&name_or_id)?;
                let target_root = PathBuf::from(&open_info.record.root_path);
                let prof_str = profile
                    .map(|p| p.as_str().to_string())
                    .unwrap_or_else(|| open_info.record.default_profile.as_str().to_string());
                let (client, health) = ensure_daemon_running_for_root(&target_root, mock).await?;
                let _ = client
                    .call("profile.set", serde_json::json!({ "profile": prof_str }))
                    .await;
                run_tui(client, health, &prof_str, mock).await?;
            }
            ProjectCommands::Run {
                name_or_id,
                prompt,
                profile,
                mock,
            } => {
                let registry = fero_core::projects::ProjectRegistry::default_registry()?;
                let open_info = registry.open(&name_or_id)?;
                let target_root = PathBuf::from(&open_info.record.root_path);
                let effective_profile = profile.or(Some(match open_info.record.default_profile {
                    fero_protocol::PermissionProfile::Safe => fero_tui::Profile::Safe,
                    fero_protocol::PermissionProfile::Dev => fero_tui::Profile::Dev,
                    fero_protocol::PermissionProfile::Turbo => fero_tui::Profile::Turbo,
                }));
                let exit_code =
                    run_headless_prompt(&target_root, &prompt, effective_profile, mock, None)
                        .await?;
                if exit_code != 0 {
                    std::process::exit(exit_code);
                }
            }
            ProjectCommands::Remove { name_or_id } => {
                let registry = fero_core::projects::ProjectRegistry::default_registry()?;
                if registry.remove(&name_or_id)? {
                    println!("Removed project '{name_or_id}' from global registry.");
                } else {
                    println!("Project '{name_or_id}' was not found in global registry.");
                }
            }
        },

        Commands::Watch { profile, mock } => {
            let root = detect_workspace_root().await;
            let (client, _health) = ensure_daemon_running_for_root(&root, mock).await?;
            if let Some(prof) = profile {
                let _ = client
                    .call(
                        "profile.set",
                        serde_json::json!({ "profile": prof.as_str() }),
                    )
                    .await;
            }
            let (_session_client, mut event_rx) = client.connect_session().await?;
            println!("Watching workspace automations & events (Ctrl+C to stop tailing)...");
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => break,
                    maybe_env = event_rx.recv() => {
                        let Some(env) = maybe_env else { break; };
                        match env.event {
                            DaemonEvent::AutomationTriggered { automation, trigger } => {
                                println!("[automation] {automation} triggered ({trigger})");
                            }
                            DaemonEvent::BudgetWarning { automation, used_today, budget } => {
                                eprintln!("[budget] {automation} paused ({used_today}/{budget} tokens)");
                            }
                            DaemonEvent::LogEntry { level, message } => {
                                println!("[{level}] {message}");
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        Commands::Automation { command } => {
            let client = discover_workspace_client().await?;
            match command {
                AutomationCommands::List => {
                    let resp = client
                        .call("automation.list", serde_json::json!({}))
                        .await?;
                    if let Some(result) = resp.result {
                        println!("{}", serde_json::to_string_pretty(&result)?);
                    } else if let Some(err) = resp.error {
                        anyhow::bail!("automation.list failed: {}", err.message);
                    }
                }
                AutomationCommands::Trigger {
                    name,
                    bypass_cooldown,
                } => {
                    let resp = client
                        .call_with_timeout(
                            "automation.trigger",
                            serde_json::json!({
                                "name": name,
                                "bypass_cooldown": bypass_cooldown,
                            }),
                            Duration::from_secs(30),
                        )
                        .await?;
                    if let Some(result) = resp.result {
                        println!("{}", serde_json::to_string_pretty(&result)?);
                    } else if let Some(err) = resp.error {
                        anyhow::bail!("automation.trigger failed: {}", err.message);
                    }
                }
            }
        }

        Commands::Provider { command } => {
            handle_provider_cli(command).await?;
        }

        Commands::Model { command } => {
            handle_model_cli(command).await?;
        }

        Commands::Think { level } => {
            handle_think_cli(&level).await?;
        }

        Commands::Logs {
            tail,
            level,
            follow,
        } => {
            handle_logs_cli(tail, level.as_deref(), follow).await?;
        }

        Commands::Doctor => {
            handle_doctor_cli().await?;
        }

        Commands::Agents { command } => {
            handle_agents_cli(command).await?;
        }

        Commands::Swarm { command } => {
            handle_swarm_cli(command).await?;
        }

        Commands::Index => {
            println!("Scanning .fero/ and .agent/ capabilities...");
            let daemon = fero_core::bootstrap(None).await?;
            let counts = daemon.reindex().await?;

            println!("\nCapability Index Summary:");
            println!("  Skills:        {}", counts.skills);
            println!("  Python Tools:  {}", counts.python_tools);
            println!("  MCP Servers:   {}", counts.mcp_tools);
            println!("  Slash Cmds:    {}", counts.slash_commands);
            println!("  Automations:   {}", counts.automations);
            println!("  Total:         {}", counts.total);

            let agent_md = std::path::Path::new(&daemon.config.project.agent_md_path);
            println!("\nGenerated: {}", agent_md.display());
        }

        Commands::Status => {
            let client = discover_workspace_client().await?;
            match client.call("daemon.health", serde_json::json!({})).await {
                Ok(resp) => {
                    if let Some(result) = resp.result {
                        println!("{}", serde_json::to_string_pretty(&result)?);
                    } else if let Some(error) = resp.error {
                        anyhow::bail!("Daemon error: {}", error.message);
                    }
                }
                Err(e) => {
                    println!("Daemon not reachable: {}", e);
                    println!("Run 'fero up' to start a daemon.");
                    std::process::exit(1);
                }
            }
        }

        Commands::Profile { profile } => {
            let client = discover_workspace_client().await?;
            match client
                .call(
                    "profile.set",
                    serde_json::json!({"profile": profile.as_str()}),
                )
                .await
            {
                Ok(resp) => {
                    if resp.error.is_some() {
                        anyhow::bail!("Failed to set profile");
                    }
                    println!("Profile set to: {}", profile.as_str());
                }
                Err(e) => {
                    anyhow::bail!("Failed to connect to daemon: {}", e);
                }
            }
        }

        Commands::Config { command } => match command {
            ConfigCommands::Init { force } => {
                let config_path = std::env::current_dir()?.join(".fero").join("config.toml");
                if config_path.exists() && !force {
                    anyhow::bail!(
                        "{} already exists; pass --force to overwrite",
                        config_path.display()
                    );
                }
                if let Some(parent) = config_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(
                    &config_path,
                    r#"default_profile = "dev"
active_provider = "local"
max_agent_turns = 24
max_context_tokens = 32768
compaction_threshold_ratio = 0.78

[providers.local]
kind = "openai_compat"
base_url = "http://127.0.0.1:18080/v1"
model = "qwen3.5-9b"
api_key_env = "FERO_LOCAL_API_KEY"
fallback = "openrouter"

[providers.openrouter]
kind = "openai_compat"
base_url = "https://openrouter.ai/api/v1"
model = "anthropic/claude-sonnet-4"
api_key_env = "OPENROUTER_API_KEY"
"#,
                )?;
                println!("Created {}", config_path.display());
            }
        },

        Commands::Eval {
            trace,
            list,
            run,
            case,
            provider,
            model,
            mock,
            compare,
        } => {
            if list {
                let cases = fero_core::eval::builtin_benchmark_suite();
                println!("Built-in Fero Benchmark Suite ({} cases):", cases.len());
                for c in cases {
                    println!(
                        "- {} — {} (verify: `{}`)",
                        c.id,
                        c.title,
                        c.verify_command.as_deref().unwrap_or("none")
                    );
                }
                return Ok(());
            }

            if let Some(paths) = compare {
                if paths.len() == 2 {
                    let m_a = fero_core::eval::replay_jsonl_trace(&paths[0])?;
                    let m_b = fero_core::eval::replay_jsonl_trace(&paths[1])?;
                    let label_a = paths[0]
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Model A");
                    let label_b = paths[1]
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Model B");
                    let rep_a = fero_core::eval::aggregate_report(vec![m_a]);
                    let rep_b = fero_core::eval::aggregate_report(vec![m_b]);
                    println!(
                        "{}",
                        fero_core::eval::runner::compare_reports_markdown(
                            label_a, &rep_a, label_b, &rep_b
                        )
                    );
                    return Ok(());
                }
            }

            if run {
                let cfg = fero_core::eval::runner::EvalRunConfig {
                    provider,
                    model,
                    case_filter: case,
                    mock,
                    timeout_secs: 180,
                };
                println!("Running Fero benchmark suite...");
                let report = fero_core::eval::runner::run_benchmark_suite(&cfg).await?;
                println!("{}", fero_core::eval::format_markdown_table(&report));
                return Ok(());
            }

            let target_path = if let Some(p) = trace {
                p
            } else {
                let root = detect_workspace_root().await;
                let log_dir = root.join(".fero").join("state").join("logs");
                let mut candidates: Vec<PathBuf> = std::fs::read_dir(&log_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok().map(|entry| entry.path()))
                    .filter(|p| {
                        p.extension()
                            .and_then(|ext| ext.to_str())
                            .map(|ext| ext.eq_ignore_ascii_case("jsonl"))
                            .unwrap_or(false)
                    })
                    .collect();
                candidates.sort();
                match candidates.pop() {
                    Some(latest) => latest,
                    None => {
                        println!(
                            "No JSONL traces found in {}. Pass --trace <path> or --list.",
                            log_dir.display()
                        );
                        return Ok(());
                    }
                }
            };

            let metrics = fero_core::eval::replay_jsonl_trace(&target_path)?;
            let report = fero_core::eval::aggregate_report(vec![metrics]);
            println!("{}", fero_core::eval::format_markdown_table(&report));
        }

        Commands::TestTool { path, args } => {
            let args_value: serde_json::Value = serde_json::from_str(&args).unwrap_or_else(|_| {
                let trimmed = args.trim();
                if let Some(inner) = trimmed.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
                    let mut parsed = serde_json::Map::new();
                    for pair in inner.split(',') {
                        if let Some((key, value)) = pair.split_once(':') {
                            parsed.insert(
                                key.trim().trim_matches('"').to_string(),
                                serde_json::Value::String(
                                    value.trim().trim_matches('"').to_string(),
                                ),
                            );
                        }
                    }
                    if parsed.is_empty() {
                        serde_json::json!({"raw_args": args})
                    } else {
                        serde_json::Value::Object(parsed)
                    }
                } else {
                    serde_json::json!({"raw_args": args})
                }
            });

            let runner = fero_core::sandbox::UvToolRunner::new(30);
            if !runner.is_available() {
                println!("uv is not available. PEP 723 tools cannot run.");
                println!("Install uv: pip install uv");
                return Ok(());
            }

            let request = fero_protocol::JsonRpcRequest::new(
                fero_protocol::RpcId::String("test-tool-1".into()),
                "execute",
                args_value,
            );

            match runner.invoke(&path, request, None).await {
                Ok(result) => {
                    println!("{}", serde_json::to_string_pretty(&result.response)?);
                    if !result.stderr.is_empty() {
                        eprintln!("stderr: {}", result.stderr);
                    }
                    println!("Duration: {}ms", result.duration_ms);
                }
                Err(e) => {
                    anyhow::bail!("Tool execution failed: {}", e);
                }
            }
        }
    }

    Ok(())
}

/// Resolve the `fero-core` binary path: `FERO_CORE_BIN` > sibling of current exe > `target/debug` > PATH.
fn resolve_fero_core_binary() -> PathBuf {
    if let Ok(explicit) = std::env::var("FERO_CORE_BIN") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return p;
        }
    }
    let exe_name = if cfg!(windows) {
        "fero-core.exe"
    } else {
        "fero-core"
    };
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(dir) = current_exe.parent() {
            let sibling = dir.join(exe_name);
            if sibling.exists() {
                return sibling;
            }
            // When running from `target/debug/deps` (integration tests), check parent `target/debug`
            if let Some(parent) = dir.parent() {
                let parent_sibling = parent.join(exe_name);
                if parent_sibling.exists() {
                    return parent_sibling;
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let debug_bin = cwd.join("target").join("debug").join(exe_name);
        if debug_bin.exists() {
            return debug_bin;
        }
    }
    PathBuf::from(exe_name)
}

async fn detect_workspace_root() -> PathBuf {
    fero_core::config::find_project_root(None)
        .await
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

async fn discover_workspace_client() -> anyhow::Result<FeroClient> {
    let root = detect_workspace_root().await;
    if let Some(state) = FeroClient::discover_state(&root).await? {
        return Ok(FeroClient::new(state.ws_url));
    }
    Ok(FeroClient::new(FeroClient::default_url(47831)))
}

/// Zero-config auto-daemon for the current detected workspace.
async fn ensure_daemon_running(mock: bool) -> anyhow::Result<(FeroClient, Value)> {
    let root = detect_workspace_root().await;
    ensure_daemon_running_for_root(&root, mock).await
}

/// Zero-config auto-daemon for an explicit workspace `root` directory.
async fn ensure_daemon_running_for_root(
    root: &std::path::Path,
    mock: bool,
) -> anyhow::Result<(FeroClient, Value)> {
    let state_path = root.join(".fero").join("state").join("daemon.json");

    if let Some(state) = FeroClient::discover_state(root).await? {
        let client = FeroClient::new(state.ws_url);
        if let Ok(resp) = client
            .call_with_timeout(
                "daemon.health",
                serde_json::json!({}),
                Duration::from_millis(1500),
            )
            .await
        {
            if let Some(result) = resp.result {
                return Ok((client, result));
            }
        }
        // Stale daemon.json
        let _ = tokio::fs::remove_file(&state_path).await;
    }

    // Spawn detached `fero-core --workspace <clean_root> --port 0 --foreground [--mock]`
    let clean_root = fero_core::tools::strip_windows_verbatim_prefix(root);
    let core_binary = resolve_fero_core_binary();
    let mut cmd = std::process::Command::new(core_binary);
    cmd.arg("--workspace")
        .arg(&clean_root)
        .arg("--port")
        .arg("0")
        .arg("--foreground")
        .current_dir(&clean_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if mock {
        cmd.arg("--mock");
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    }

    cmd.spawn()?;

    // Poll daemon.json + daemon.health up to 10 seconds
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(state) = FeroClient::discover_state(root).await? {
            let client = FeroClient::new(state.ws_url);
            if let Ok(resp) = client
                .call_with_timeout(
                    "daemon.health",
                    serde_json::json!({}),
                    Duration::from_millis(1000),
                )
                .await
            {
                if let Some(result) = resp.result {
                    return Ok((client, result));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    anyhow::bail!("Timed out waiting for auto-spawned Fero daemon to become healthy")
}

/// Headless one-shot execution: `fero run "<prompt>"`.
async fn run_headless_prompt(
    root: &std::path::Path,
    prompt: &str,
    profile: Option<fero_tui::Profile>,
    mock: bool,
    session_override: Option<String>,
) -> anyhow::Result<i32> {
    let (client, _health) = ensure_daemon_running_for_root(root, mock).await?;

    if let Some(prof) = profile {
        let _ = client
            .call(
                "profile.set",
                serde_json::json!({ "profile": prof.as_str() }),
            )
            .await?;
    }

    let (session_client, mut event_rx) = client.connect_session().await?;

    let session_id = if let Some(existing) = session_override {
        existing
    } else {
        let prof_str = profile.map(|p| p.as_str()).unwrap_or("dev");
        let resp = session_client
            .call("session.create", serde_json::json!({ "profile": prof_str }))
            .await?;
        resp.result
            .and_then(|v| {
                v.get("session_id")
                    .and_then(|s| s.as_str())
                    .map(String::from)
            })
            .ok_or_else(|| anyhow::anyhow!("session.create did not return session_id"))?
    };

    let submit = session_client
        .call(
            "agent.prompt",
            serde_json::json!({
                "session_id": session_id,
                "agent_id": "main",
                "prompt": prompt,
            }),
        )
        .await?;
    if let Some(err) = submit.error {
        anyhow::bail!("agent.prompt failed: {}", err.message);
    }

    let mut streamed_any = false;
    let mut stdout = io::stdout();

    while let Some(env) = event_rx.recv().await {
        if let Some(ev_sid) = env.session_id {
            if ev_sid.to_string() != session_id {
                continue;
            }
        }
        match env.event {
            DaemonEvent::TokenDelta { delta, .. } => {
                streamed_any = true;
                write!(stdout, "{delta}")?;
                stdout.flush()?;
            }
            DaemonEvent::ToolCallStarted { tool, .. } => {
                eprintln!("[tool] {tool}...");
            }
            DaemonEvent::ToolCallFinished {
                tool,
                ok,
                duration_ms,
                error,
                ..
            } => {
                if ok {
                    eprintln!("[tool] {tool} OK ({duration_ms}ms)");
                } else {
                    eprintln!(
                        "[tool] {tool} ERR ({duration_ms}ms): {}",
                        error.unwrap_or_default()
                    );
                }
            }
            DaemonEvent::InputRequested { request } => {
                let response_params = prompt_headless_input(&request)?;
                let _ = session_client.call("input.respond", response_params).await;
            }
            DaemonEvent::AgentStateChanged {
                current, reason, ..
            } => {
                eprintln!("[state] {current}");
                match current {
                    AgentState::Completed => {
                        if streamed_any {
                            writeln!(stdout)?;
                            stdout.flush()?;
                        }
                        return Ok(0);
                    }
                    AgentState::Failed | AgentState::Cancelled => {
                        if let Some(r) = reason {
                            eprintln!("[error] {r}");
                        }
                        return Ok(1);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    Ok(1)
}

fn prompt_headless_input(request: &InputRequest) -> anyhow::Result<Value> {
    let stdin = io::stdin();
    let mut line = String::new();
    match &request.kind {
        InputKind::PermissionApproval {
            action,
            target,
            rationale,
        } => {
            eprintln!(
                "\n[approval] {} on {} ({})",
                action.as_str(),
                target,
                rationale
            );
            eprint!("Allow? [y] once / [a] session / [n] deny: ");
            io::stderr().flush()?;
            stdin.read_line(&mut line)?;
            let choice = line.trim().to_lowercase();
            let (approved, remember) = match choice.as_str() {
                "y" | "yes" => (true, false),
                "a" | "always" => (true, true),
                _ => (false, false),
            };
            Ok(serde_json::json!({
                "request_id": request.request_id.to_string(),
                "approved": approved,
                "remember_for_session": remember,
            }))
        }
        InputKind::ClarificationQuestion {
            prompt, options, ..
        } => {
            eprintln!("\n[question] {prompt}");
            for (idx, opt) in options.iter().enumerate() {
                eprintln!("  [{}] {opt}", idx + 1);
            }
            eprint!("Answer: ");
            io::stderr().flush()?;
            stdin.read_line(&mut line)?;
            let trimmed = line.trim();
            let answer = if let Ok(num) = trimmed.parse::<usize>() {
                options
                    .get(num.saturating_sub(1))
                    .cloned()
                    .unwrap_or_else(|| trimmed.to_string())
            } else {
                trimmed.to_string()
            };
            Ok(serde_json::json!({
                "request_id": request.request_id.to_string(),
                "answer": answer,
            }))
        }
    }
}

async fn run_tui(
    client: FeroClient,
    health: Value,
    profile: &str,
    mock: bool,
) -> anyhow::Result<()> {
    let (mut session_client, mut event_rx) = client.connect_session().await?;

    // Create initial session
    let session_resp = session_client
        .call("session.create", serde_json::json!({ "profile": profile }))
        .await?;
    let session_id = session_resp.result.and_then(|v| {
        v.get("session_id")
            .and_then(|s| s.as_str())
            .map(String::from)
    });

    let mut app = App {
        running: true,
        connected: true,
        profile: profile.to_string(),
        project_name: health
            .get("project_name")
            .and_then(|v| v.as_str())
            .unwrap_or("workspace")
            .to_string(),
        provider: health
            .get("active_provider")
            .or_else(|| health.get("provider"))
            .and_then(|v| v.as_str())
            .unwrap_or("mock")
            .to_string(),
        model: health
            .get("active_model")
            .or_else(|| health.get("model"))
            .and_then(|v| v.as_str())
            .unwrap_or("mock-echo-1")
            .to_string(),
        think_level: health
            .get("think_level")
            .and_then(|v| v.as_str())
            .unwrap_or("off")
            .to_string(),
        capability_count: health
            .get("capabilities")
            .and_then(|c| c.get("total"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        max_tokens: health
            .get("max_context_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(32768),
        session_id,
        ..App::default()
    };

    // Fetch any already-pending input requests on connect
    if let Ok(pending_resp) = session_client
        .call("input.list_pending", serde_json::json!({}))
        .await
    {
        if let Some(arr) = pending_resp.result.and_then(|v| v.as_array().cloned()) {
            for item in arr {
                if let Ok(req) = serde_json::from_value::<InputRequest>(item) {
                    app.open_or_queue_modal(req);
                }
            }
        }
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let run_result = tui_event_loop(
        &mut terminal,
        &mut app,
        &mut session_client,
        &mut event_rx,
        mock,
    )
    .await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    run_result
}

async fn tui_event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    client: &mut FeroSessionClient,
    event_rx: &mut tokio::sync::mpsc::UnboundedReceiver<fero_protocol::EventEnvelope>,
    mock: bool,
) -> anyhow::Result<()> {
    let mut last_tick = Instant::now();
    let tick_rate = Duration::from_millis(80);

    while app.running {
        // Drain all available daemon events without blocking UI rendering
        while let Ok(env) = event_rx.try_recv() {
            app.apply_event(env.event);
        }

        if last_tick.elapsed() >= tick_rate {
            app.tick();
            last_tick = Instant::now();
        }

        terminal.draw(|frame| fero_tui::ui::widgets::render(frame, app))?;

        let timeout = tick_rate
            .checked_sub(last_tick.elapsed())
            .unwrap_or(Duration::from_millis(10));

        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    handle_key_event(app, client, event_rx, mock, key.code, key.modifiers).await;
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollUp => app.scroll_up(3),
                    MouseEventKind::ScrollDown => app.scroll_down(3),
                    _ => {}
                },
                _ => {}
            }
        }
    }
    Ok(())
}

async fn handle_key_event(
    app: &mut App,
    client: &mut FeroSessionClient,
    event_rx: &mut tokio::sync::mpsc::UnboundedReceiver<fero_protocol::EventEnvelope>,
    mock: bool,
    code: KeyCode,
    modifiers: KeyModifiers,
) {
    // Ctrl+C: cancel active agent turn, or detach cleanly when idle
    if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
        if app.is_agent_busy() {
            if let Some(ref sid) = app.session_id {
                let _ = client
                    .call("agent.cancel", serde_json::json!({ "session_id": sid }))
                    .await;
                app.push_system_notice("warn", "Cancellation requested.".into());
            }
        } else {
            app.running = false;
        }
        return;
    }

    // Ctrl+T: cycle ThinkLevel live (Off -> Low -> Medium -> High -> Off)
    if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('t') {
        let current = fero_protocol::ThinkLevel::parse(&app.think_level).unwrap_or_default();
        let next = current.next();
        match client
            .call(
                "thinking.set",
                serde_json::json!({ "level": next.as_str() }),
            )
            .await
        {
            Ok(_) => {
                app.think_level = next.as_str().to_string();
            }
            Err(e) => {
                app.push_system_notice("error", format!("Failed to change think level: {e}"));
            }
        }
        return;
    }

    // Active HITL modal intercepts key input
    if app.modal.is_some() {
        handle_modal_key(app, client, code).await;
        return;
    }

    // Active /model picker intercepts key input
    if app.model_picker.is_some() {
        handle_model_picker_key(app, client, code).await;
        return;
    }

    // Viewport scrolling shortcuts
    match code {
        KeyCode::PageUp => {
            app.scroll_up(10);
            return;
        }
        KeyCode::PageDown => {
            app.scroll_down(10);
            return;
        }
        KeyCode::Up if modifiers.contains(KeyModifiers::SHIFT) => {
            app.scroll_up(3);
            return;
        }
        KeyCode::Down if modifiers.contains(KeyModifiers::SHIFT) => {
            app.scroll_down(3);
            return;
        }
        _ => {}
    }

    // Single-line input editing & submission
    match code {
        KeyCode::Enter => {
            if let Some(line) = app.take_input() {
                if let Some(cmd) = parse_slash_command(&line) {
                    execute_slash_command(app, client, event_rx, mock, cmd).await;
                } else {
                    app.push_user_message(line.clone());
                    let sid = app.session_id.clone().unwrap_or_default();
                    let resp = client
                        .call(
                            "agent.prompt",
                            serde_json::json!({
                                "session_id": sid,
                                "agent_id": "main",
                                "prompt": line,
                            }),
                        )
                        .await;
                    if let Err(err) = resp {
                        app.push_system_notice("error", format!("Failed to send prompt: {err}"));
                    }
                }
            }
        }
        KeyCode::Char(c) => app.input_insert_char(c),
        KeyCode::Backspace => app.input_backspace(),
        KeyCode::Delete => app.input_delete(),
        KeyCode::Left => app.input_left(),
        KeyCode::Right => app.input_right(),
        KeyCode::Home => app.input_home(),
        KeyCode::End => {
            if !app.auto_follow && app.input.is_empty() {
                app.jump_to_bottom();
            } else {
                app.input_end();
            }
        }
        KeyCode::Up => app.history_prev(),
        KeyCode::Down => app.history_next(),
        _ => {}
    }
}

async fn handle_modal_key(app: &mut App, client: &FeroSessionClient, code: KeyCode) {
    let Some(modal) = app.modal.as_mut() else {
        return;
    };
    let req_id = modal.request.request_id.to_string();

    if modal.is_permission() {
        if modal.deny_feedback_mode {
            match code {
                KeyCode::Esc => {
                    modal.deny_feedback_mode = false;
                    modal.freeform.clear();
                }
                KeyCode::Backspace => {
                    modal.freeform.pop();
                }
                KeyCode::Char(c) => {
                    modal.freeform.push(c);
                }
                KeyCode::Enter => {
                    let note = modal.freeform.trim().to_string();
                    let _ = client
                        .call(
                            "input.respond",
                            serde_json::json!({
                                "request_id": req_id,
                                "approved": false,
                                "remember_for_session": false,
                                "reason": if note.is_empty() { Value::Null } else { Value::String(note) },
                            }),
                        )
                        .await;
                    app.close_modal();
                }
                _ => {}
            }
            return;
        }

        if matches!(code, KeyCode::Char('f') | KeyCode::Char('F')) {
            modal.deny_feedback_mode = true;
            modal.freeform.clear();
            return;
        }

        let decision = match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => Some((true, false, false)),
            KeyCode::Char('a') | KeyCode::Char('A') => Some((true, true, false)),
            KeyCode::Char('p') | KeyCode::Char('P') => Some((true, true, true)),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Some((false, false, false)),
            _ => None,
        };
        if let Some((approved, remember_session, remember_always)) = decision {
            let _ = client
                .call(
                    "input.respond",
                    serde_json::json!({
                        "request_id": req_id,
                        "approved": approved,
                        "remember_for_session": remember_session,
                        "remember_always": remember_always,
                    }),
                )
                .await;
            app.close_modal();
        }
        return;
    }

    // ClarificationQuestion mode
    match code {
        KeyCode::Up => modal.select_prev(),
        KeyCode::Down => modal.select_next(),
        KeyCode::Char(c) if c.is_ascii_digit() && modal.freeform.is_empty() => {
            let idx = (c as u8 - b'1') as usize;
            if let InputKind::ClarificationQuestion { options, .. } = &modal.request.kind {
                if let Some(opt) = options.get(idx).cloned() {
                    let _ = client
                        .call(
                            "input.respond",
                            serde_json::json!({ "request_id": req_id, "answer": opt }),
                        )
                        .await;
                    app.close_modal();
                }
            }
        }
        KeyCode::Char(c) if modal.allows_freeform() => {
            modal.freeform.push(c);
        }
        KeyCode::Backspace if modal.allows_freeform() => {
            modal.freeform.pop();
        }
        KeyCode::Enter => {
            let answer = if !modal.freeform.trim().is_empty() {
                modal.freeform.trim().to_string()
            } else if let InputKind::ClarificationQuestion { options, .. } = &modal.request.kind {
                options.get(modal.selected_idx).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            let _ = client
                .call(
                    "input.respond",
                    serde_json::json!({ "request_id": req_id, "answer": answer }),
                )
                .await;
            app.close_modal();
        }
        _ => {}
    }
}

async fn execute_slash_command(
    app: &mut App,
    client: &mut FeroSessionClient,
    event_rx: &mut tokio::sync::mpsc::UnboundedReceiver<fero_protocol::EventEnvelope>,
    mock: bool,
    cmd: SlashCommand,
) {
    match cmd {
        SlashCommand::Help => {
            app.push_system_notice(
                "info",
                [
                    "Slash commands:",
                    "  /help                     Show this reference",
                    "  /model                    Open interactive Model & Provider picker",
                    "  /provider [test <name>]   List or test configured LLM providers",
                    "  /think <off|low|med|high> Set reasoning effort (or press Ctrl+T)",
                    "  /logs [error|warn|info]   Inspect recent structured daemon logs",
                    "  /skills [query]           List or FTS5-search indexed capabilities",
                    "  /skill <name>             Inspect a skill preview",
                    "  /map [path]               Show compact tree-sitter AST symbol map",
                    "  /mcp                      Show external MCP server status & tool counts",
                    "  /projects                 List globally registered projects",
                    "  /project add [name]       Register current workspace in global registry",
                    "  /open <name>              Switch TUI cleanly to another registered project",
                    "  /agents                   List specialist subagent profiles & routing state",
                    "  /swarm [routing on|off]   Inspect Swarm runs, toggle routing, cancel/merge/reassign",
                    "  /worktrees                List active isolated Git worktrees",
                    "  /automations              Show zero-token automation status & budgets",
                    "  /trigger <name>           Manually trigger an automation rule",
                    "  /profile <safe|dev|turbo> Switch permission profile live",
                    "  /snapshots                List session rollback snapshots",
                    "  /rollback <id>            Restore a snapshot",
                    "  /compact                  Trigger context compaction",
                    "  /new                      Start a fresh session",
                    "  /cancel                   Cancel the active agent turn",
                    "  /clear                    Clear the viewport stream",
                    "  /quit                     Detach TUI (daemon keeps running)",
                ]
                .join("\n"),
            );
        }
        SlashCommand::Model => match client.call("provider.list", serde_json::json!({})).await {
            Ok(resp) => {
                let items: Vec<ModelPickerEntry> = resp
                    .result
                    .as_ref()
                    .and_then(|v| v.get("providers"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|p| ModelPickerEntry {
                                provider: p["provider"]
                                    .as_str()
                                    .or_else(|| p["id"].as_str())
                                    .unwrap_or("?")
                                    .to_string(),
                                model: p["model"].as_str().unwrap_or("?").to_string(),
                                kind: p["kind"].as_str().unwrap_or("openai_compat").to_string(),
                                active: p["active"]
                                    .as_bool()
                                    .or_else(|| p["is_active"].as_bool())
                                    .unwrap_or(false),
                                has_api_key: p["has_api_key"].as_bool().unwrap_or(true),
                                context_window: p["context_window"].as_u64().map(|n| n as u32),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                app.model_picker = Some(ModelPickerState::new(items));
            }
            Err(e) => app.push_system_notice("error", format!("Failed to load models: {e}")),
        },
        SlashCommand::Provider { sub } => {
            if let Some(arg) = sub.as_deref() {
                if let Some(name) = arg
                    .strip_prefix("test")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    match client
                        .call("provider.test", serde_json::json!({ "name": name }))
                        .await
                    {
                        Ok(resp) => {
                            let v = resp.result.unwrap_or(Value::Null);
                            let ok = v["ok"].as_bool().unwrap_or(false);
                            let ms = v["latency_ms"].as_u64().unwrap_or(0);
                            let count =
                                v["discovered_models"].as_array().map(Vec::len).unwrap_or(0);
                            if ok {
                                app.push_system_notice(
                                    "info",
                                    format!(
                                        "Provider '{name}' OK ({ms}ms, {count} models discovered)."
                                    ),
                                );
                            } else {
                                let err = v["error"].as_str().unwrap_or("unreachable");
                                app.push_system_notice(
                                    "error",
                                    format!("Provider '{name}' FAILED ({ms}ms): {err}"),
                                );
                            }
                        }
                        Err(e) => app.push_system_notice("error", format!("Test failed: {e}")),
                    }
                    return;
                }
            }
            match client.call("provider.list", serde_json::json!({})).await {
                Ok(resp) => {
                    let lines: Vec<String> = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("providers"))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .map(|p| {
                                    let active = if p["active"].as_bool().unwrap_or(false) {
                                        "*"
                                    } else {
                                        " "
                                    };
                                    let key = if p["has_api_key"].as_bool().unwrap_or(false) {
                                        "key:OK"
                                    } else {
                                        "key:MISSING"
                                    };
                                    format!(
                                        "{active} {} ({}) model={} [{}]",
                                        p["provider"].as_str().unwrap_or("?"),
                                        p["kind"].as_str().unwrap_or("?"),
                                        p["model"].as_str().unwrap_or("?"),
                                        key
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    app.push_system_notice(
                        "info",
                        if lines.is_empty() {
                            "No providers configured.".into()
                        } else {
                            format!(
                                "Providers (use `/model` to switch or `/provider test <name>`):\n{}",
                                lines.join("\n")
                            )
                        },
                    );
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list providers: {e}")),
            }
        }
        SlashCommand::Think { level } => {
            let target = match level {
                Some(l) => l,
                None => fero_protocol::ThinkLevel::parse(&app.think_level)
                    .unwrap_or_default()
                    .next()
                    .as_str()
                    .to_string(),
            };
            match client
                .call("thinking.set", serde_json::json!({ "level": target }))
                .await
            {
                Ok(resp) => {
                    if let Some(err) = resp.error {
                        app.push_system_notice("error", err.message);
                    } else {
                        app.think_level = target;
                    }
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to set think level: {e}"))
                }
            }
        }
        SlashCommand::Logs { level } => {
            let mut params = serde_json::json!({ "limit": 20 });
            if let Some(lvl) = level {
                params["level"] = Value::String(lvl);
            }
            match client.call("logs.tail", params).await {
                Ok(resp) => {
                    let entries = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("entries"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if entries.is_empty() {
                        app.push_system_notice("info", "No matching log entries.".into());
                    } else {
                        let lines: Vec<String> = entries
                            .iter()
                            .map(|e| {
                                format!(
                                    "[{}] {} ({}): {}",
                                    e["level"].as_str().unwrap_or("info").to_uppercase(),
                                    e["timestamp"].as_str().unwrap_or(""),
                                    e["target"].as_str().unwrap_or(""),
                                    e["message"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to read logs: {e}")),
            }
        }
        SlashCommand::Skills { query } => {
            let resp = if let Some(q) = query {
                client
                    .call(
                        "registry.search",
                        serde_json::json!({ "query": q, "limit": 15 }),
                    )
                    .await
            } else {
                client.call("registry.list", serde_json::json!({})).await
            };
            match resp {
                Ok(r) => {
                    let items = r
                        .result
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default();
                    if items.is_empty() {
                        app.push_system_notice("info", "No matching capabilities found.".into());
                    } else {
                        let lines: Vec<String> = items
                            .iter()
                            .take(15)
                            .map(|c| {
                                format!(
                                    "{} [{}] — {}",
                                    c["name"].as_str().unwrap_or("?"),
                                    c["kind"].as_str().unwrap_or("?"),
                                    c["summary"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to query skills: {e}")),
            }
        }
        SlashCommand::Skill { name } => {
            match client
                .call("registry.load_skill", serde_json::json!({ "name": name }))
                .await
            {
                Ok(r) => {
                    if let Some(content) = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("full_content"))
                        .and_then(|v| v.as_str())
                    {
                        let preview: String =
                            content.lines().take(12).collect::<Vec<_>>().join("\n");
                        app.push_system_notice("info", format!("Skill '{name}':\n{preview}"));
                    } else {
                        app.push_system_notice("warn", format!("Skill '{name}' not found."));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to load skill: {e}")),
            }
        }
        SlashCommand::Map { path } => {
            match client
                .call(
                    "ast.map",
                    serde_json::json!({ "path": path, "max_symbols": 100 }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    let outline = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("value"))
                        .and_then(|v| v.get("outline"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if outline.is_empty() {
                        app.push_system_notice("info", "No AST symbols found.".into());
                    } else {
                        app.push_system_notice("info", outline.to_string());
                    }
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "ast.map failed".into());
                    app.push_system_notice("error", format!("AST map failed: {msg}"));
                }
                Err(e) => app.push_system_notice("error", format!("AST map failed: {e}")),
            }
        }
        SlashCommand::Mcp => match client.call("mcp.status", serde_json::json!({})).await {
            Ok(r) => {
                let servers = r
                    .result
                    .as_ref()
                    .and_then(|v| v.get("servers"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if servers.is_empty() {
                    app.push_system_notice("info", "No MCP servers configured.".into());
                } else {
                    let lines: Vec<String> = servers
                        .iter()
                        .map(|s| {
                            let name = s["name"].as_str().unwrap_or("?");
                            let connected = s["connected"].as_bool().unwrap_or(false);
                            let disabled = s["disabled"].as_bool().unwrap_or(false);
                            let count = s["tool_count"].as_u64().unwrap_or(0);
                            let state = if disabled {
                                "disabled"
                            } else if connected {
                                "connected"
                            } else {
                                "disconnected"
                            };
                            format!("{name} [{state}] — {count} tools")
                        })
                        .collect();
                    app.push_system_notice("info", lines.join("\n"));
                }
            }
            Err(e) => app.push_system_notice("error", format!("MCP status failed: {e}")),
        },
        SlashCommand::Projects => match client.call("project.list", serde_json::json!({})).await {
            Ok(r) => {
                let list = r
                    .result
                    .as_ref()
                    .and_then(|v| v.get("projects"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if list.is_empty() {
                    app.push_system_notice(
                        "info",
                        "No registered projects. Use /project add [name] to register this workspace.".into(),
                    );
                } else {
                    let lines: Vec<String> = list
                        .iter()
                        .map(|p| {
                            let status = if p["exists"].as_bool().unwrap_or(false) {
                                "OK"
                            } else {
                                "MISSING"
                            };
                            format!(
                                "{} [{} | {}] — {}",
                                p["name"].as_str().unwrap_or("?"),
                                p["default_profile"].as_str().unwrap_or("dev"),
                                status,
                                p["root_path"].as_str().unwrap_or("")
                            )
                        })
                        .collect();
                    app.push_system_notice("info", lines.join("\n"));
                }
            }
            Err(e) => app.push_system_notice("error", format!("Failed to list projects: {e}")),
        },
        SlashCommand::ProjectAdd { name } => {
            match client
                .call("project.register", serde_json::json!({ "name": name }))
                .await
            {
                Ok(r) if !r.is_error() => {
                    let reg_name = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("workspace");
                    app.push_system_notice(
                        "info",
                        format!("Registered workspace as '{reg_name}' in global project memory."),
                    );
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "project.register failed".into());
                    app.push_system_notice("error", msg);
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to register project: {e}"))
                }
            }
        }
        SlashCommand::OpenProject { name_or_id } => {
            match client
                .call(
                    "project.open",
                    serde_json::json!({ "name_or_id": name_or_id }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    let Some(res) = r.result else {
                        app.push_system_notice(
                            "error",
                            "project.open returned empty result".into(),
                        );
                        return;
                    };
                    let root_path = res["record"]["root_path"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    let target_profile = res["record"]["default_profile"]
                        .as_str()
                        .unwrap_or("dev")
                        .to_string();
                    match ensure_daemon_running_for_root(std::path::Path::new(&root_path), mock)
                        .await
                    {
                        Ok((new_client, new_health)) => match new_client.connect_session().await {
                            Ok((new_sc, new_rx)) => {
                                let _ = new_sc
                                    .call(
                                        "profile.set",
                                        serde_json::json!({ "profile": target_profile }),
                                    )
                                    .await;
                                let new_sid = new_sc
                                    .call(
                                        "session.create",
                                        serde_json::json!({ "profile": target_profile }),
                                    )
                                    .await
                                    .ok()
                                    .and_then(|sr| {
                                        sr.result.and_then(|v| {
                                            v.get("session_id")
                                                .and_then(|s| s.as_str())
                                                .map(String::from)
                                        })
                                    });
                                *client = new_sc;
                                *event_rx = new_rx;
                                app.clear_stream();
                                app.profile = target_profile;
                                app.project_name = new_health
                                    .get("project_name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("workspace")
                                    .to_string();
                                app.provider = new_health
                                    .get("active_provider")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("mock")
                                    .to_string();
                                app.model = new_health
                                    .get("active_model")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("mock-echo-1")
                                    .to_string();
                                app.capability_count = new_health
                                    .get("capabilities")
                                    .and_then(|c| c.get("total"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0)
                                    as usize;
                                app.max_tokens = new_health
                                    .get("max_context_tokens")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(32768);
                                app.tokens_used = 0;
                                app.session_id = new_sid;
                                app.push_system_notice(
                                    "info",
                                    format!(
                                        "Switched to project '{}' ({}).",
                                        app.project_name, root_path
                                    ),
                                );
                            }
                            Err(e) => app.push_system_notice(
                                "error",
                                format!("Failed to connect to project session: {e}"),
                            ),
                        },
                        Err(e) => app.push_system_notice(
                            "error",
                            format!("Failed to start daemon for '{name_or_id}': {e}"),
                        ),
                    }
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "project.open failed".into());
                    app.push_system_notice("error", msg);
                }
                Err(e) => app.push_system_notice("error", format!("project.open failed: {e}")),
            }
        }
        SlashCommand::Agents => {
            let cfg_resp = client.call("swarm.config.get", serde_json::json!({})).await;
            let routing_on = cfg_resp
                .ok()
                .and_then(|r| r.result)
                .and_then(|v| v["multi_provider_routing"].as_bool())
                .unwrap_or(false);
            match client
                .call("swarm.agents.list", serde_json::json!({}))
                .await
            {
                Ok(resp) => {
                    let agents = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("agents"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut lines = vec![format!(
                        "Specialist Agent Profiles (multi_provider_routing: {}):",
                        if routing_on { "ON" } else { "OFF" }
                    )];
                    for a in agents {
                        let name = a["name"].as_str().unwrap_or("?");
                        let iso = a["isolation"].as_str().unwrap_or("worktree");
                        let src = a["source"].as_str().unwrap_or("builtin");
                        let desc = a["description"].as_str().unwrap_or("");
                        lines.push(format!("  - {name:<12} [{iso:<15}] ({src}) {desc}"));
                    }
                    app.push_system_notice("info", lines.join("\n"));
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list agents: {e}")),
            }
        }
        SlashCommand::Swarm { sub } => {
            if let Some(arg) = sub.as_deref() {
                let mut parts = arg.split_whitespace();
                match parts.next() {
                    Some("routing") => {
                        let on = match parts.next() {
                            Some("on") | Some("true") | Some("1") => true,
                            Some("off") | Some("false") | Some("0") => false,
                            _ => {
                                app.push_system_notice(
                                    "warn",
                                    "Usage: /swarm routing <on|off>".into(),
                                );
                                return;
                            }
                        };
                        match client
                            .call(
                                "swarm.config.set",
                                serde_json::json!({ "multi_provider_routing": on }),
                            )
                            .await
                        {
                            Ok(resp) => {
                                if let Some(err) = resp.error {
                                    app.push_system_notice("error", err.message);
                                } else {
                                    app.push_system_notice(
                                        "info",
                                        format!(
                                            "Multi-provider subagent routing set to {}.",
                                            if on { "ON" } else { "OFF" }
                                        ),
                                    );
                                }
                            }
                            Err(e) => app.push_system_notice(
                                "error",
                                format!("Failed to update swarm routing: {e}"),
                            ),
                        }
                        return;
                    }
                    Some("cancel") => {
                        if let Some(agent_id) = parts.next() {
                            match client
                                .call(
                                    "swarm.runs.cancel",
                                    serde_json::json!({ "agent_id": agent_id }),
                                )
                                .await
                            {
                                Ok(resp) => {
                                    let cancelled = resp
                                        .result
                                        .as_ref()
                                        .and_then(|v| v["cancelled"].as_bool())
                                        .unwrap_or(false);
                                    app.push_system_notice(
                                        "info",
                                        if cancelled {
                                            format!("Cancelled subagent '{agent_id}'.")
                                        } else {
                                            format!(
                                                "Subagent '{agent_id}' is not currently running."
                                            )
                                        },
                                    );
                                }
                                Err(e) => {
                                    app.push_system_notice("error", format!("Cancel failed: {e}"))
                                }
                            }
                        } else {
                            app.push_system_notice(
                                "warn",
                                "Usage: /swarm cancel <agent_id>".into(),
                            );
                        }
                        return;
                    }
                    Some("merge") => {
                        if let Some(agent_id) = parts.next() {
                            match client
                                .call(
                                    "swarm.runs.merge",
                                    serde_json::json!({ "agent_id": agent_id }),
                                )
                                .await
                            {
                                Ok(resp) => {
                                    let v = resp.result.unwrap_or(Value::Null);
                                    let merged = v["merged"].as_bool().unwrap_or(false);
                                    let msg = v["message"].as_str().unwrap_or("");
                                    app.push_system_notice(
                                        if merged { "info" } else { "warn" },
                                        format!("Merge '{agent_id}': {msg}"),
                                    );
                                }
                                Err(e) => {
                                    app.push_system_notice("error", format!("Merge failed: {e}"))
                                }
                            }
                        } else {
                            app.push_system_notice("warn", "Usage: /swarm merge <agent_id>".into());
                        }
                        return;
                    }
                    Some("reassign") => {
                        let (Some(agent_id), Some(spec)) = (parts.next(), parts.next()) else {
                            app.push_system_notice(
                                "warn",
                                "Usage: /swarm reassign <agent_id> <provider>/<model>".into(),
                            );
                            return;
                        };
                        let Some((provider, model)) = spec.split_once('/') else {
                            app.push_system_notice(
                                "warn",
                                "Model spec must be <provider>/<model>".into(),
                            );
                            return;
                        };
                        match client
                            .call(
                                "swarm.runs.reassign",
                                serde_json::json!({
                                    "agent_id": agent_id,
                                    "provider": provider,
                                    "model": model,
                                }),
                            )
                            .await
                        {
                            Ok(resp) => {
                                if let Some(err) = resp.error {
                                    app.push_system_notice("error", err.message);
                                } else {
                                    app.push_system_notice(
                                        "info",
                                        format!("Reassigned '{agent_id}' to {provider}/{model}."),
                                    );
                                }
                            }
                            Err(e) => {
                                app.push_system_notice("error", format!("Reassign failed: {e}"))
                            }
                        }
                        return;
                    }
                    _ => {}
                }
            }

            let cfg = client
                .call("swarm.config.get", serde_json::json!({}))
                .await
                .ok()
                .and_then(|r| r.result)
                .unwrap_or(Value::Null);
            let routing_on = cfg["multi_provider_routing"].as_bool().unwrap_or(false);
            match client
                .call("swarm.runs.list", serde_json::json!({ "limit": 20 }))
                .await
            {
                Ok(resp) => {
                    let runs = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("runs"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut lines = vec![format!(
                        "Swarm Dashboard (routing: {} | commands: /swarm routing on|off, /swarm cancel <id>, /swarm merge <id>, /swarm reassign <id> <prov/model>):",
                        if routing_on { "ON" } else { "OFF" }
                    )];
                    if runs.is_empty() {
                        lines.push("  No subagent runs recorded yet.".into());
                    } else {
                        for r in runs {
                            let id = r["agent_id"].as_str().unwrap_or("?");
                            let role = r["role"].as_str().unwrap_or("?");
                            let status = r["status"].as_str().unwrap_or("?");
                            let prov = r["provider"].as_str().unwrap_or("?");
                            let model = r["model"].as_str().unwrap_or("?");
                            let tok = r["tokens_used"].as_u64().unwrap_or(0);
                            let failovers = r["failover_history_json"]
                                .as_str()
                                .and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok())
                                .map(|arr| {
                                    if arr.is_empty() {
                                        String::new()
                                    } else {
                                        let arrow = arr
                                            .last()
                                            .map(|f| {
                                                format!(
                                                    " ({} → {})",
                                                    f["from_provider"].as_str().unwrap_or("?"),
                                                    f["to_provider"].as_str().unwrap_or("?")
                                                )
                                            })
                                            .unwrap_or_default();
                                        arrow
                                    }
                                })
                                .unwrap_or_default();
                            lines.push(format!(
                                "  - {id} [{role} · {prov}/{model}]{failovers} {status} ({tok} tok)"
                            ));
                        }
                    }
                    app.push_system_notice("info", lines.join("\n"));
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to fetch swarm runs: {e}"))
                }
            }
        }
        SlashCommand::Worktrees => {
            match client.call("worktree.list", serde_json::json!({})).await {
                Ok(r) => {
                    let wts = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("worktrees"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if wts.is_empty() {
                        app.push_system_notice("info", "No active Git worktrees.".into());
                    } else {
                        let lines: Vec<String> = wts
                            .iter()
                            .map(|w| {
                                format!(
                                    "{} [{}] — {}",
                                    w["task_id"].as_str().unwrap_or("?"),
                                    w["branch"].as_str().unwrap_or("?"),
                                    w["path"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list worktrees: {e}")),
            }
        }
        SlashCommand::Automations => {
            match client.call("automation.list", serde_json::json!({})).await {
                Ok(r) => {
                    let items = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("automations"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if items.is_empty() {
                        app.push_system_notice("info", "No automation rules configured.".into());
                    } else {
                        let lines: Vec<String> = items
                            .iter()
                            .map(|a| {
                                let state = if let Some(paused) = a["paused_reason"].as_str() {
                                    format!("PAUSED: {paused}")
                                } else if a["enabled"].as_bool().unwrap_or(false) {
                                    "enabled".into()
                                } else {
                                    "disabled".into()
                                };
                                format!(
                                    "{} [{}] — {} | runs: {}, skips: {}, tok: {}/{}",
                                    a["name"].as_str().unwrap_or("?"),
                                    state,
                                    a["trigger_summary"].as_str().unwrap_or(""),
                                    a["total_runs"].as_u64().unwrap_or(0),
                                    a["total_condition_skips"].as_u64().unwrap_or(0),
                                    a["daily_tokens_used"].as_u64().unwrap_or(0),
                                    a["daily_token_budget"].as_u64().unwrap_or(0),
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to list automations: {e}"))
                }
            }
        }
        SlashCommand::TriggerAutomation { name } => {
            match client
                .call(
                    "automation.trigger",
                    serde_json::json!({ "name": name, "bypass_cooldown": true }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    let invoked = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("invoked_llm"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let reason = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("skipped_reason"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if invoked {
                        app.push_system_notice(
                            "info",
                            format!("Automation '{name}' triggered and woke LLM."),
                        );
                    } else {
                        app.push_system_notice(
                            "info",
                            format!("Automation '{name}' skipped (0 tokens): {reason}"),
                        );
                    }
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "automation.trigger failed".into());
                    app.push_system_notice("error", msg);
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to trigger automation: {e}"))
                }
            }
        }
        SlashCommand::Profile { profile } => {
            if !matches!(profile.as_str(), "safe" | "dev" | "turbo") {
                app.push_system_notice("warn", "Invalid profile. Use: safe, dev, or turbo.".into());
                return;
            }
            match client
                .call("profile.set", serde_json::json!({ "profile": profile }))
                .await
            {
                Ok(_) => {
                    app.profile = profile;
                }
                Err(e) => app.push_system_notice("error", format!("Failed to set profile: {e}")),
            }
        }
        SlashCommand::Snapshots => {
            let Some(ref sid) = app.session_id else {
                app.push_system_notice("warn", "No active session.".into());
                return;
            };
            match client
                .call(
                    "session.snapshots",
                    serde_json::json!({ "session_id": sid }),
                )
                .await
            {
                Ok(r) => {
                    let snaps = r
                        .result
                        .and_then(|v| v.get("snapshots").and_then(|s| s.as_array()).cloned())
                        .unwrap_or_default();
                    if snaps.is_empty() {
                        app.push_system_notice("info", "No snapshots in this session yet.".into());
                    } else {
                        let lines: Vec<String> = snaps
                            .iter()
                            .map(|s| {
                                format!(
                                    "{}  {}  ({})",
                                    s["id"].as_str().unwrap_or("?"),
                                    s["label"].as_str().unwrap_or(""),
                                    s["created_at"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list snapshots: {e}")),
            }
        }
        SlashCommand::Rollback { id } => {
            let Some(ref sid) = app.session_id else {
                app.push_system_notice("warn", "No active session.".into());
                return;
            };
            match client
                .call(
                    "session.rollback",
                    serde_json::json!({ "session_id": sid, "snapshot_id": id }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    app.push_system_notice("info", format!("Rolled back to snapshot {id}."));
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "rollback failed".into());
                    app.push_system_notice("error", format!("Rollback failed: {msg}"));
                }
                Err(e) => app.push_system_notice("error", format!("Rollback failed: {e}")),
            }
        }
        SlashCommand::Compact => {
            let Some(ref sid) = app.session_id else {
                app.push_system_notice("warn", "No active session.".into());
                return;
            };
            match client
                .call("session.compact", serde_json::json!({ "session_id": sid }))
                .await
            {
                Ok(r) => {
                    let compacted = r
                        .result
                        .and_then(|v| v.get("compacted").and_then(|b| b.as_bool()))
                        .unwrap_or(false);
                    app.push_system_notice(
                        "info",
                        if compacted {
                            "Context compacted.".into()
                        } else {
                            "Context below compaction threshold.".into()
                        },
                    );
                }
                Err(e) => app.push_system_notice("error", format!("Compact failed: {e}")),
            }
        }
        SlashCommand::NewSession => {
            match client
                .call(
                    "session.create",
                    serde_json::json!({ "profile": app.profile }),
                )
                .await
            {
                Ok(r) => {
                    if let Some(new_sid) = r.result.and_then(|v| {
                        v.get("session_id")
                            .and_then(|s| s.as_str())
                            .map(String::from)
                    }) {
                        app.session_id = Some(new_sid.clone());
                        app.clear_stream();
                        app.tokens_used = 0;
                        app.push_system_notice("info", format!("Started new session {new_sid}."));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to create session: {e}")),
            }
        }
        SlashCommand::Cancel => {
            if let Some(ref sid) = app.session_id {
                let _ = client
                    .call("agent.cancel", serde_json::json!({ "session_id": sid }))
                    .await;
                app.push_system_notice("warn", "Cancellation requested.".into());
            }
        }
        SlashCommand::Clear => app.clear_stream(),
        SlashCommand::Quit => app.running = false,
        SlashCommand::Unknown(msg) => app.push_system_notice("warn", msg),
    }
}

async fn handle_model_picker_key(app: &mut App, client: &FeroSessionClient, code: KeyCode) {
    let Some(picker) = app.model_picker.as_mut() else {
        return;
    };
    match code {
        KeyCode::Esc => {
            app.model_picker = None;
        }
        KeyCode::Up => picker.select_prev(),
        KeyCode::Down => picker.select_next(),
        KeyCode::Backspace => {
            picker.query.pop();
            picker.selected_idx = 0;
        }
        KeyCode::Char(c) => {
            picker.query.push(c);
            picker.selected_idx = 0;
        }
        KeyCode::Enter => {
            let chosen = picker
                .selected_entry()
                .map(|e| (e.provider.clone(), e.model.clone()));
            app.model_picker = None;
            if let Some((provider, model)) = chosen {
                match client
                    .call(
                        "model.select",
                        serde_json::json!({ "provider": provider, "model": model }),
                    )
                    .await
                {
                    Ok(resp) => {
                        if let Some(err) = resp.error {
                            app.push_system_notice("error", err.message);
                        } else {
                            app.provider = provider;
                            app.model = model;
                        }
                    }
                    Err(e) => {
                        app.push_system_notice("error", format!("Failed to switch model: {e}"));
                    }
                }
            }
        }
        _ => {}
    }
}

async fn try_running_workspace_client() -> Option<FeroClient> {
    let root = detect_workspace_root().await;
    let state = FeroClient::discover_state(&root).await.ok().flatten()?;
    let client = FeroClient::new(state.ws_url);
    client
        .call_with_timeout(
            "daemon.health",
            serde_json::json!({}),
            Duration::from_secs(2),
        )
        .await
        .ok()?;
    Some(client)
}

async fn handle_provider_cli(command: ProviderCommands) -> anyhow::Result<()> {
    match command {
        ProviderCommands::List => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            let active = cfg.active_provider.as_deref().unwrap_or("");
            println!(
                "{:<2} {:<16} {:<14} {:<30} {:<8} BASE_URL",
                "", "NAME", "KIND", "MODEL", "KEY"
            );
            for p in &cfg.providers {
                let mark = if p.id == active { "*" } else { " " };
                let key = if fero_core::llm::has_api_key_configured(p) {
                    "OK"
                } else {
                    "MISSING"
                };
                println!(
                    "{:<2} {:<16} {:<14} {:<30} {:<8} {}",
                    mark,
                    p.id,
                    p.kind.as_str(),
                    p.model,
                    key,
                    p.base_url.as_deref().unwrap_or("-")
                );
            }
        }
        ProviderCommands::Add {
            name,
            kind,
            base_url,
            model,
            api_key_env,
            api_key,
            fallback,
        } => {
            let parsed_kind = fero_protocol::ProviderKind::parse(&kind)
                .ok_or_else(|| anyhow::anyhow!("unsupported provider kind '{kind}'"))?;
            if let Some(ref raw_key) = api_key {
                fero_core::llm::save_local_secret(&name, raw_key)?;
            }
            let entry = fero_protocol::RuntimeProviderConfig {
                kind: parsed_kind.as_str().to_string(),
                base_url: base_url.clone().unwrap_or_default(),
                model: model.clone(),
                models: Vec::new(),
                api_key_env: api_key_env.clone(),
                fallback: fallback.clone(),
                preset: None,
                context_window: None,
                supports_tools: Some(true),
                supports_thinking: Some(true),
                extra_headers: std::collections::HashMap::new(),
            };
            fero_core::config::persist_global_provider_upsert(&name, entry)?;
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call(
                        "provider.upsert",
                        serde_json::json!({
                            "name": name,
                            "kind": parsed_kind.as_str(),
                            "base_url": base_url,
                            "model": model,
                            "api_key_env": api_key_env,
                            "fallback": fallback,
                        }),
                    )
                    .await;
            }
            println!(
                "Saved provider '{}' ({}) model='{}'.",
                name,
                parsed_kind.as_str(),
                model
            );
        }
        ProviderCommands::Test { name } => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            let provider = cfg
                .providers
                .iter()
                .find(|p| p.id == name)
                .ok_or_else(|| anyhow::anyhow!("unknown provider '{name}'"))?;
            let res = fero_core::llm::test_provider_connection(provider).await;
            if res.ok {
                println!(
                    "OK: provider '{}' reachable in {}ms ({} models discovered).",
                    name,
                    res.latency_ms,
                    res.discovered_models.len()
                );
                for m in res.discovered_models.iter().take(15) {
                    println!("  - {}", m.id);
                }
            } else {
                eprintln!(
                    "FAILED: provider '{}' unreachable ({}ms): {}",
                    name,
                    res.latency_ms,
                    res.error.as_deref().unwrap_or("unknown error")
                );
                std::process::exit(1);
            }
        }
        ProviderCommands::Use { name, model } => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            let target_model = match model {
                Some(m) => m,
                None => cfg
                    .providers
                    .iter()
                    .find(|p| p.id == name)
                    .map(|p| p.model.clone())
                    .ok_or_else(|| anyhow::anyhow!("unknown provider '{name}'"))?,
            };
            fero_core::config::persist_global_model_selection(&name, &target_model)?;
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call(
                        "model.select",
                        serde_json::json!({ "provider": name, "model": target_model }),
                    )
                    .await;
            }
            println!("Active provider set to '{name}/{target_model}'.");
        }
        ProviderCommands::Remove { name } => {
            fero_core::config::persist_global_provider_delete(&name)?;
            let _ = fero_core::llm::delete_local_secret(&name);
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call("provider.delete", serde_json::json!({ "name": name }))
                    .await;
            }
            println!("Removed provider '{name}'.");
        }
    }
    Ok(())
}

async fn handle_model_cli(command: ModelCommands) -> anyhow::Result<()> {
    match command {
        ModelCommands::List { provider } => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            if let Some(prov_name) = provider {
                let p = cfg
                    .providers
                    .iter()
                    .find(|p| p.id == prov_name)
                    .ok_or_else(|| anyhow::anyhow!("unknown provider '{prov_name}'"))?;
                let models = fero_core::llm::discover_models(p).await?;
                println!(
                    "Models for provider '{prov_name}' ({} found):",
                    models.len()
                );
                for m in models {
                    let ctx = m
                        .context_window
                        .map(|c| format!(" [{}k]", c / 1000))
                        .unwrap_or_default();
                    let think = if m.supports_thinking { " [think]" } else { "" };
                    println!("  - {}{}{}", m.id, ctx, think);
                }
            } else {
                let active = cfg.active_provider.as_deref().unwrap_or("");
                println!("{:<2} {:<16} {:<32} KIND", "", "PROVIDER", "MODEL");
                for p in &cfg.providers {
                    let mark = if p.id == active { "*" } else { " " };
                    println!(
                        "{:<2} {:<16} {:<32} {}",
                        mark,
                        p.id,
                        p.model,
                        p.kind.as_str()
                    );
                }
            }
        }
        ModelCommands::Use { spec } => {
            let (provider, model) = spec
                .split_once('/')
                .ok_or_else(|| anyhow::anyhow!("expected '<provider>/<model>', got '{spec}'"))?;
            fero_core::config::persist_global_model_selection(provider, model)?;
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call(
                        "model.select",
                        serde_json::json!({ "provider": provider, "model": model }),
                    )
                    .await;
            }
            println!("Active model switched to '{provider}/{model}'.");
        }
    }
    Ok(())
}

async fn handle_think_cli(level: &str) -> anyhow::Result<()> {
    let parsed = fero_protocol::ThinkLevel::parse(level).ok_or_else(|| {
        anyhow::anyhow!("invalid think level '{level}' (expected off|low|medium|high)")
    })?;
    fero_core::config::persist_global_think_level(parsed)?;
    if let Some(client) = try_running_workspace_client().await {
        let _ = client
            .call(
                "thinking.set",
                serde_json::json!({ "level": parsed.as_str() }),
            )
            .await;
    }
    println!("Think level set to '{}'.", parsed.as_str());
    Ok(())
}

async fn handle_logs_cli(tail: usize, level: Option<&str>, follow: bool) -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    let state_dir = root.join(".fero").join("state");
    let logger = fero_core::telemetry::TelemetryLogger::for_workspace(&state_dir);
    let entries = logger.tail(tail, level, None, None);
    if entries.is_empty() {
        println!("No log entries found in {}.", logger.log_dir().display());
    } else {
        for rec in &entries {
            println!(
                "{} [{:<5}] {:<18} {}",
                rec.timestamp,
                rec.level.to_uppercase(),
                rec.target,
                rec.message
            );
        }
    }
    if follow {
        let mut last_seen = entries
            .last()
            .map(|r| r.timestamp.clone())
            .unwrap_or_default();
        println!(
            "--- following {} (Ctrl+C to stop) ---",
            logger.current_log_file().display()
        );
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    let latest = logger.tail(50, level, None, None);
                    for rec in latest {
                        if rec.timestamp > last_seen {
                            println!(
                                "{} [{:<5}] {:<18} {}",
                                rec.timestamp,
                                rec.level.to_uppercase(),
                                rec.target,
                                rec.message
                            );
                            last_seen = rec.timestamp;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

async fn handle_doctor_cli() -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
    let uv_bin = fero_core::config::find_uv_binary();
    let uv_ver = uv_bin.as_ref().and_then(|p| {
        let mut cmd = std::process::Command::new(p);
        fero_core::process_util::configure_hidden_std_command(&mut cmd);
        cmd.arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    });
    let git_ver = {
        let mut cmd = std::process::Command::new("git");
        fero_core::process_util::configure_hidden_std_command(&mut cmd);
        cmd.arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };

    let daemon_state = FeroClient::discover_state(&root).await.ok().flatten();
    let daemon_health = if let Some(ref st) = daemon_state {
        let client = FeroClient::new(st.ws_url.clone());
        client
            .call_with_timeout(
                "daemon.health",
                serde_json::json!({}),
                Duration::from_secs(2),
            )
            .await
            .ok()
            .and_then(|r| r.result)
    } else {
        None
    };

    let log_dir = std::path::Path::new(&cfg.project.state_dir).join("logs");
    let log_count = std::fs::read_dir(&log_dir)
        .ok()
        .map(|rd| rd.filter_map(|e| e.ok()).count())
        .unwrap_or(0);

    let clean_ws =
        fero_core::tools::strip_windows_verbatim_prefix(std::path::Path::new(&cfg.project.root));
    let clean_log_dir = fero_core::tools::strip_windows_verbatim_prefix(&log_dir);
    println!("FERO DOCTOR — Production Health Check");
    println!("=====================================");
    println!(
        "OS / Arch        : {} / {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("Fero Version     : {}", env!("CARGO_PKG_VERSION"));
    println!("Workspace Root   : {}", clean_ws.display());
    println!("Default Profile  : {}", cfg.default_profile.as_str());
    println!("Think Level      : {}", cfg.think_level.as_str());
    println!(
        "uv Runtime       : {}",
        uv_ver.unwrap_or_else(|| "NOT FOUND".into())
    );
    println!(
        "git Binary       : {}",
        git_ver.unwrap_or_else(|| "NOT FOUND".into())
    );
    match (&daemon_state, &daemon_health) {
        (Some(st), Some(h)) => {
            println!(
                "Daemon           : RUNNING (pid={}, ws={}, uptime={}s)",
                st.pid,
                st.ws_url,
                h["uptime_secs"].as_u64().unwrap_or(0)
            );
            println!(
                "Capabilities     : total={} (skills={}, py={}, mcp={}, auto={})",
                h["capabilities"]["total"].as_u64().unwrap_or(0),
                h["capabilities"]["skills"].as_u64().unwrap_or(0),
                h["capabilities"]["python_tools"].as_u64().unwrap_or(0),
                h["capabilities"]["mcp_tools"].as_u64().unwrap_or(0),
                h["capabilities"]["automations"].as_u64().unwrap_or(0),
            );
            let brain_connected = h["brain_memory"]["connected"].as_bool().unwrap_or(false);
            let brain_tools = h["brain_memory"]["tools"]
                .as_array()
                .map(Vec::len)
                .unwrap_or(0);
            println!(
                "Brain Memory     : {}",
                if brain_connected {
                    format!(
                        "ACTIVE ({}, {} tools)",
                        h["brain_memory"]["server_id"]
                            .as_str()
                            .unwrap_or("agent-brain"),
                        brain_tools
                    )
                } else {
                    "OFFLINE".into()
                }
            );
        }
        (Some(st), None) => {
            println!(
                "Daemon           : STALE daemon.json (pid={}, not reachable)",
                st.pid
            );
        }
        (None, _) => {
            println!("Daemon           : STOPPED (will auto-start on `fero up` or `fero run`)");
        }
    }
    println!(
        "Log Directory    : {} ({} file(s))",
        clean_log_dir.display(),
        log_count
    );

    println!("\nConfigured Providers (live reachability check):");
    let active_id = cfg.active_provider.as_deref().unwrap_or("");
    for p in &cfg.providers {
        let mark = if p.id == active_id { "*" } else { " " };
        let res = fero_core::llm::test_provider_connection(p).await;
        if res.ok {
            println!(
                "  {mark} {:<14} [{:<13}] model={:<24} OK ({}ms, {} models)",
                p.id,
                p.kind.as_str(),
                p.model,
                res.latency_ms,
                res.discovered_models.len()
            );
        } else {
            println!(
                "  {mark} {:<14} [{:<13}] model={:<24} WARN ({}ms: {})",
                p.id,
                p.kind.as_str(),
                p.model,
                res.latency_ms,
                res.error.as_deref().unwrap_or("unreachable")
            );
        }
    }
    Ok(())
}

async fn try_live_workspace_client(root: &std::path::Path) -> Option<FeroClient> {
    let state = FeroClient::discover_state(root).await.ok().flatten()?;
    let client = FeroClient::new(state.ws_url);
    // Verify the daemon is actually reachable before routing CLI calls to it.
    client
        .call_with_timeout(
            "daemon.health",
            serde_json::json!({}),
            Duration::from_secs(1),
        )
        .await
        .ok()?;
    Some(client)
}

async fn handle_agents_cli(command: AgentsCommands) -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    match command {
        AgentsCommands::List => {
            let agents: Vec<Value> = if let Some(client) = try_live_workspace_client(&root).await {
                client
                    .call("swarm.agents.list", serde_json::json!({}))
                    .await
                    .ok()
                    .and_then(|r| r.result)
                    .and_then(|v| v.get("agents").and_then(|a| a.as_array()).cloned())
                    .unwrap_or_else(|| {
                        fero_core::swarm::profiles::load_all_profiles(&root)
                            .into_iter()
                            .filter_map(|p| serde_json::to_value(p).ok())
                            .collect()
                    })
            } else {
                fero_core::swarm::profiles::load_all_profiles(&root)
                    .into_iter()
                    .filter_map(|p| serde_json::to_value(p).ok())
                    .collect()
            };

            println!(
                "{:<14} {:<16} {:<14} {:<24} SKILLS",
                "ROLE", "ISOLATION", "SOURCE", "PREFERRED MODEL"
            );
            for a in agents {
                let role = a["name"].as_str().unwrap_or("?");
                let iso = a["isolation"].as_str().unwrap_or("worktree");
                let src = a["source"].as_str().unwrap_or("builtin");
                let pref = match (
                    a["preferred_provider"].as_str(),
                    a["preferred_model"].as_str(),
                ) {
                    (Some(p), Some(m)) => format!("{p}/{m}"),
                    (Some(p), None) => p.to_string(),
                    (None, Some(m)) => m.to_string(),
                    _ => "-".to_string(),
                };
                let skills = a["preload_skills"]
                    .as_array()
                    .map(|arr| {
                        let s: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
                        if s.is_empty() {
                            "-".to_string()
                        } else {
                            s.join(",")
                        }
                    })
                    .unwrap_or_else(|| "-".to_string());
                println!("{role:<14} {iso:<16} {src:<14} {pref:<24} {skills}");
            }
        }
    }
    Ok(())
}

async fn handle_swarm_cli(command: SwarmCommands) -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    match command {
        SwarmCommands::Routing { state } => {
            let on = match state.trim().to_ascii_lowercase().as_str() {
                "on" | "true" | "1" => true,
                "off" | "false" | "0" => false,
                other => anyhow::bail!("Invalid routing state '{other}'. Expected 'on' or 'off'."),
            };
            if let Some(client) = try_live_workspace_client(&root).await {
                let resp = client
                    .call(
                        "swarm.config.set",
                        serde_json::json!({ "multi_provider_routing": on }),
                    )
                    .await?;
                if let Some(err) = resp.error {
                    anyhow::bail!("swarm.config.set failed: {}", err.message);
                }
            } else {
                let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                let mut swarm_cfg = cfg.swarm.clone();
                swarm_cfg.multi_provider_routing = on;
                fero_core::swarm::config::persist_global_swarm_config(&swarm_cfg.sanitized())?;
            }
            println!(
                "Swarm multi_provider_routing: {}",
                if on { "ON" } else { "OFF" }
            );
        }
        SwarmCommands::Allow { providers } => {
            let allowed: Vec<String> =
                if providers.trim().eq_ignore_ascii_case("all") || providers.trim().is_empty() {
                    Vec::new()
                } else {
                    providers
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect()
                };
            if let Some(client) = try_live_workspace_client(&root).await {
                let resp = client
                    .call(
                        "swarm.config.set",
                        serde_json::json!({ "allowed_providers": allowed }),
                    )
                    .await?;
                if let Some(err) = resp.error {
                    anyhow::bail!("swarm.config.set failed: {}", err.message);
                }
            } else {
                let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                let mut swarm_cfg = cfg.swarm.clone();
                swarm_cfg.allowed_providers = allowed.clone();
                fero_core::swarm::config::persist_global_swarm_config(&swarm_cfg.sanitized())?;
            }
            println!(
                "Swarm allowed_providers: {}",
                if allowed.is_empty() {
                    "all".to_string()
                } else {
                    allowed.join(", ")
                }
            );
        }
        SwarmCommands::Pool => {
            let (routing_on, allowed, pool) =
                if let Some(client) = try_live_workspace_client(&root).await {
                    let resp = client
                        .call("swarm.model_pool", serde_json::json!({}))
                        .await?;
                    let v = resp.result.unwrap_or(Value::Null);
                    let on = v["multi_provider_routing"].as_bool().unwrap_or(false);
                    let allow: Vec<String> = v["allowed_providers"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    let entries = v["pool"].as_array().cloned().unwrap_or_default();
                    (on, allow, entries)
                } else {
                    let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                    let router = fero_core::llm::ProviderRouter::new(&cfg)?;
                    let opts = router.list_enabled_model_entries().await;
                    let pool_mgr = fero_core::swarm::model_pool::ModelPool::new();
                    let entries: Vec<Value> = pool_mgr
                        .snapshot(&opts)
                        .into_iter()
                        .filter_map(|e| serde_json::to_value(e).ok())
                        .collect();
                    (
                        cfg.swarm.multi_provider_routing,
                        cfg.swarm.allowed_providers,
                        entries,
                    )
                };

            println!(
                "Swarm Multi-Provider Routing: {}  (allowed: {})",
                if routing_on { "ON" } else { "OFF" },
                if allowed.is_empty() {
                    "all".to_string()
                } else {
                    allowed.join(",")
                }
            );
            println!(
                "{:<14} {:<26} {:<6} {:<18} {:<16} TAGS",
                "PROVIDER", "MODEL", "COST", "CIRCUIT", "KEY"
            );
            for e in pool {
                let prov = e["provider"].as_str().unwrap_or("?");
                let model = e["model"].as_str().unwrap_or("?");
                let cost = e["cost_tier"].as_str().unwrap_or("mid");
                let circuit = match e["circuit_state"].as_str().unwrap_or("closed") {
                    "open" => format!(
                        "COOLDOWN {}s",
                        e["cooldown_remaining_sec"].as_u64().unwrap_or(0)
                    ),
                    "half_open" => "HALF-OPEN".to_string(),
                    _ => "HEALTHY".to_string(),
                };
                let key = if e["configured"].as_bool().unwrap_or(false) {
                    "OK"
                } else {
                    "MISSING"
                };
                let tags = e["tags"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                println!("{prov:<14} {model:<26} {cost:<6} {circuit:<18} {key:<16} {tags}");
            }
        }
        SwarmCommands::Status => {
            let (routing_on, runs) = if let Some(client) = try_live_workspace_client(&root).await {
                let cfg = client
                    .call("swarm.config.get", serde_json::json!({}))
                    .await
                    .ok()
                    .and_then(|r| r.result)
                    .unwrap_or(Value::Null);
                let on = cfg["multi_provider_routing"].as_bool().unwrap_or(false);
                let resp = client
                    .call("swarm.runs.list", serde_json::json!({ "limit": 30 }))
                    .await?;
                let list = resp
                    .result
                    .as_ref()
                    .and_then(|v| v.get("runs"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                (on, list)
            } else {
                let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                let db_path = std::path::Path::new(&cfg.project.state_dir).join("fero.db");
                let list = if db_path.exists() {
                    if let Ok(store) = fero_core::storage::SqliteStore::open(&db_path).await {
                        store
                            .list_subagent_runs(30)
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|r| serde_json::to_value(r).ok())
                            .collect()
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                (cfg.swarm.multi_provider_routing, list)
            };

            println!(
                "Swarm Status (multi_provider_routing: {})",
                if routing_on { "ON" } else { "OFF" }
            );
            if runs.is_empty() {
                println!("No subagent runs recorded.");
            } else {
                println!(
                    "{:<18} {:<11} {:<16} {:<26} {:<8} WORKTREE",
                    "AGENT ID", "ROLE", "STATUS", "MODEL", "TOKENS"
                );
                for r in runs {
                    let id = r["agent_id"].as_str().unwrap_or("?");
                    let role = r["role"].as_str().unwrap_or("?");
                    let status = r["status"].as_str().unwrap_or("?");
                    let model = format!(
                        "{}/{}",
                        r["provider"].as_str().unwrap_or("?"),
                        r["model"].as_str().unwrap_or("?")
                    );
                    let tok = r["tokens_used"].as_u64().unwrap_or(0);
                    let wt = r["worktree_id"].as_str().unwrap_or("-");
                    println!("{id:<18} {role:<11} {status:<16} {model:<26} {tok:<8} {wt}");
                }
            }
        }
    }
    Ok(())
}
