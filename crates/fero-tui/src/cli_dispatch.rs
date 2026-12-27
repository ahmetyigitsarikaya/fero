//! CLI subcommand dispatch and daemon connection/bootstrap helpers.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use clap::Parser;
use fero_protocol::DaemonEvent;
use serde_json::Value;

use fero_tui::client::FeroClient;
use fero_tui::{AutomationCommands, Cli, Commands, ConfigCommands, ProjectCommands};

use crate::app::run_tui;
use crate::cli_commands::{
    handle_agents_cli, handle_doctor_cli, handle_logs_cli, handle_model_cli, handle_provider_cli,
    handle_swarm_cli, handle_think_cli,
};
use crate::headless::run_headless_prompt;

pub async fn async_main() -> anyhow::Result<()> {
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

pub async fn detect_workspace_root() -> PathBuf {
    fero_core::config::find_project_root(None)
        .await
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub async fn discover_workspace_client() -> anyhow::Result<FeroClient> {
    let root = detect_workspace_root().await;
    if let Some(state) = FeroClient::discover_state(&root).await? {
        return Ok(FeroClient::new(state.ws_url));
    }
    Ok(FeroClient::new(FeroClient::default_url(47831)))
}

/// Zero-config auto-daemon for the current detected workspace.
pub async fn ensure_daemon_running(mock: bool) -> anyhow::Result<(FeroClient, Value)> {
    let root = detect_workspace_root().await;
    ensure_daemon_running_for_root(&root, mock).await
}

/// Zero-config auto-daemon for an explicit workspace `root` directory.
pub async fn ensure_daemon_running_for_root(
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

pub async fn try_running_workspace_client() -> Option<FeroClient> {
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

pub async fn try_live_workspace_client(root: &std::path::Path) -> Option<FeroClient> {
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
