//! Phase 2C end-to-end CLI tests: auto-daemon, `fero run --mock`, `fero stop`, and `fero config init`.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// RAII cleanup guard that ensures any auto-spawned daemon in `workspace` is stopped on drop.
struct DaemonCleanupGuard {
    fero_bin: String,
    core_bin: PathBuf,
    workspace: PathBuf,
}

impl Drop for DaemonCleanupGuard {
    fn drop(&mut self) {
        let state_path = self
            .workspace
            .join(".fero")
            .join("state")
            .join("daemon.json");
        if state_path.exists() {
            let _ = std::process::Command::new(&self.fero_bin)
                .arg("stop")
                .current_dir(&self.workspace)
                .env("FERO_CORE_BIN", &self.core_bin)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn locate_core_binary() -> PathBuf {
    let workspace = std::env::var("CARGO_MANIFEST_DIR")
        .ok()
        .and_then(|manifest| {
            let crate_dir = std::path::Path::new(&manifest);
            crate_dir
                .parent()
                .and_then(|crates_dir| crates_dir.parent())
                .map(|p| p.to_path_buf())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap());

    workspace
        .join("target")
        .join("debug")
        .join(if cfg!(windows) {
            "fero-core.exe"
        } else {
            "fero-core"
        })
}

fn run_with_timeout(
    mut command: std::process::Command,
    timeout: Duration,
) -> std::io::Result<std::process::Output> {
    use std::io::{Read, Seek, SeekFrom};

    let mut stdout_file = tempfile::tempfile()?;
    let mut stderr_file = tempfile::tempfile()?;
    let stdout_stdio = Stdio::from(stdout_file.try_clone()?);
    let stderr_stdio = Stdio::from(stderr_file.try_clone()?);

    let mut child = command.stdout(stdout_stdio).stderr(stderr_stdio).spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            stdout_file.seek(SeekFrom::Start(0))?;
            stderr_file.seek(SeekFrom::Start(0))?;
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let _ = stdout_file.read_to_end(&mut stdout);
            let _ = stderr_file.read_to_end(&mut stderr);
            return Ok(std::process::Output {
                status,
                stdout,
                stderr,
            });
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "subprocess exceeded timeout",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn headless_run_auto_daemon_status_and_stop_e2e() {
    let fero = env!("CARGO_BIN_EXE_fero");
    let core = locate_core_binary();
    assert!(
        core.exists(),
        "fero-core binary not found at {}",
        core.display()
    );

    let temp = TempDir::new().unwrap();
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"phase2c-e2e\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();

    let _guard = DaemonCleanupGuard {
        fero_bin: fero.to_string(),
        core_bin: core.clone(),
        workspace: temp.path().to_path_buf(),
    };

    let state_path = temp.path().join(".fero").join("state").join("daemon.json");
    assert!(!state_path.exists(), "expected no daemon running initially");

    // 1. Run `fero run "hello fero" --mock` with no daemon running -> auto-spawns daemon & streams output
    let mut run_cmd = std::process::Command::new(fero);
    run_cmd
        .args(["run", "hello fero", "--mock"])
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let run_out = run_with_timeout(run_cmd, Duration::from_secs(20)).unwrap();
    assert!(
        run_out.status.success(),
        "fero run failed: stderr={}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&run_out.stdout);
    assert!(
        stdout.contains("hello fero") || stdout.contains("mock response"),
        "expected streamed mock output, got: {stdout}"
    );

    // 2. Assert daemon.json exists and `fero status` exits 0
    assert!(state_path.exists(), "expected daemon.json after auto-spawn");
    let mut status_cmd = std::process::Command::new(fero);
    status_cmd
        .arg("status")
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let status_out = run_with_timeout(status_cmd, Duration::from_secs(10)).unwrap();
    assert!(
        status_out.status.success(),
        "fero status failed: stderr={}",
        String::from_utf8_lossy(&status_out.stderr)
    );

    // 3. Run `fero stop` -> daemon shuts down cleanly and daemon.json is removed
    let mut stop_cmd = std::process::Command::new(fero);
    stop_cmd
        .arg("stop")
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let stop_out = run_with_timeout(stop_cmd, Duration::from_secs(10)).unwrap();
    assert!(
        stop_out.status.success(),
        "fero stop failed: stderr={}",
        String::from_utf8_lossy(&stop_out.stderr)
    );
    assert!(
        !state_path.exists(),
        "expected daemon.json to be removed after fero stop"
    );

    // 4. Running `fero stop` again handles "already stopped" gracefully
    let mut stop_again = std::process::Command::new(fero);
    stop_again
        .arg("stop")
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let stop_again_out = run_with_timeout(stop_again, Duration::from_secs(5)).unwrap();
    assert!(stop_again_out.status.success());
}

#[test]
fn config_init_creates_valid_toml_and_protects_overwrite() {
    let fero = env!("CARGO_BIN_EXE_fero");
    let temp = TempDir::new().unwrap();

    // 1. Initial `fero config init` succeeds
    let mut init_cmd = std::process::Command::new(fero);
    init_cmd.args(["config", "init"]).current_dir(temp.path());
    let init_out = run_with_timeout(init_cmd, Duration::from_secs(10)).unwrap();
    assert!(
        init_out.status.success(),
        "fero config init failed: stderr={}",
        String::from_utf8_lossy(&init_out.stderr)
    );

    let config_path = temp.path().join(".fero").join("config.toml");
    assert!(config_path.exists());

    // 2. Verify valid parsing by fero-core
    let parsed = fero_core::config::load_runtime_config(temp.path()).unwrap();
    assert_eq!(parsed.default_profile, "dev");
    assert_eq!(parsed.max_agent_turns, 24);
    assert_eq!(parsed.max_context_tokens, 32768);
    assert!((parsed.compaction_threshold_ratio - 0.78).abs() < 0.001);
    assert!(parsed.providers.contains_key("local"));
    assert!(parsed.providers.contains_key("openrouter"));
    assert_eq!(
        parsed.providers["local"].base_url,
        "http://127.0.0.1:18080/v1"
    );

    // 3. Second `fero config init` without --force fails (non-overwrite protection)
    let mut dup_cmd = std::process::Command::new(fero);
    dup_cmd.args(["config", "init"]).current_dir(temp.path());
    let dup_out = run_with_timeout(dup_cmd, Duration::from_secs(10)).unwrap();
    assert!(
        !dup_out.status.success(),
        "expected non-overwrite failure without --force"
    );

    // 4. `fero config init --force` succeeds
    let mut force_cmd = std::process::Command::new(fero);
    force_cmd
        .args(["config", "init", "--force"])
        .current_dir(temp.path());
    let force_out = run_with_timeout(force_cmd, Duration::from_secs(10)).unwrap();
    assert!(force_out.status.success());
}
