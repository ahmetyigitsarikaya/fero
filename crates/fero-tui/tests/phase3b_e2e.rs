//! Phase 3B E2E test: Global Project Registry (`FERO_HOME`) + cross-directory `fero project run`.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tempfile::TempDir;

struct DaemonCleanupGuard {
    fero_bin: String,
    core_bin: PathBuf,
    workspace: PathBuf,
    fero_home: PathBuf,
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
                .env("FERO_HOME", &self.fero_home)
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
fn global_project_registry_and_cross_directory_run_e2e() {
    let fero = env!("CARGO_BIN_EXE_fero");
    let core = locate_core_binary();
    assert!(
        core.exists(),
        "fero-core binary missing: {}",
        core.display()
    );

    let fero_home = TempDir::new().unwrap();
    let alpha = TempDir::new().unwrap();
    let beta = TempDir::new().unwrap();
    let caller_cwd = TempDir::new().unwrap();

    std::fs::write(
        alpha.path().join("Cargo.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        beta.path().join("Cargo.toml"),
        "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(beta.path().join("keep_me.txt"), "important\n").unwrap();

    let _guard = DaemonCleanupGuard {
        fero_bin: fero.to_string(),
        core_bin: core.clone(),
        workspace: alpha.path().to_path_buf(),
        fero_home: fero_home.path().to_path_buf(),
    };

    // 1. Register both projects
    let mut add_alpha = std::process::Command::new(fero);
    add_alpha
        .args([
            "project",
            "add",
            alpha.path().to_str().unwrap(),
            "--name",
            "project-alpha",
            "--profile",
            "dev",
        ])
        .env("FERO_HOME", fero_home.path());
    assert!(run_with_timeout(add_alpha, Duration::from_secs(10))
        .unwrap()
        .status
        .success());

    let mut add_beta = std::process::Command::new(fero);
    add_beta
        .args([
            "project",
            "add",
            beta.path().to_str().unwrap(),
            "--name",
            "project-beta",
            "--profile",
            "safe",
        ])
        .env("FERO_HOME", fero_home.path());
    assert!(run_with_timeout(add_beta, Duration::from_secs(10))
        .unwrap()
        .status
        .success());

    // 2. `fero project list` shows both
    let mut list_cmd = std::process::Command::new(fero);
    list_cmd
        .args(["project", "list"])
        .current_dir(caller_cwd.path())
        .env("FERO_HOME", fero_home.path());
    let list_out = run_with_timeout(list_cmd, Duration::from_secs(10)).unwrap();
    assert!(list_out.status.success());
    let list_stdout = String::from_utf8_lossy(&list_out.stdout);
    assert!(list_stdout.contains("project-alpha"));
    assert!(list_stdout.contains("project-beta"));

    // 3. From unrelated caller_cwd, run `fero project run project-alpha "cross-dir" --mock`
    let mut run_alpha = std::process::Command::new(fero);
    run_alpha
        .args(["project", "run", "project-alpha", "cross-dir", "--mock"])
        .current_dir(caller_cwd.path())
        .env("FERO_HOME", fero_home.path())
        .env("FERO_CORE_BIN", &core);
    let run_out = run_with_timeout(run_alpha, Duration::from_secs(20)).unwrap();
    assert!(
        run_out.status.success(),
        "fero project run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert!(alpha
        .path()
        .join(".fero")
        .join("state")
        .join("daemon.json")
        .exists());
    assert!(!beta
        .path()
        .join(".fero")
        .join("state")
        .join("daemon.json")
        .exists());

    // 4. Stop alpha's daemon cleanly
    let mut stop_alpha = std::process::Command::new(fero);
    stop_alpha
        .arg("stop")
        .current_dir(alpha.path())
        .env("FERO_HOME", fero_home.path())
        .env("FERO_CORE_BIN", &core);
    assert!(run_with_timeout(stop_alpha, Duration::from_secs(10))
        .unwrap()
        .status
        .success());

    // 5. Remove project-beta from registry WITHOUT deleting its files on disk
    let mut rm_beta = std::process::Command::new(fero);
    rm_beta
        .args(["project", "remove", "project-beta"])
        .env("FERO_HOME", fero_home.path());
    assert!(run_with_timeout(rm_beta, Duration::from_secs(10))
        .unwrap()
        .status
        .success());
    assert!(beta.path().join("keep_me.txt").exists());
}
