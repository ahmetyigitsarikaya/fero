//! Managed Hidden Streaming Terminal & Background Task Engine.
//!
//! Replaces blocking shell execution with a first-class, real-time streaming task manager:
//! - Runs every process completely hidden (`CREATE_NO_WINDOW` on Windows).
//! - Streams stdout/stderr line-by-line into a bounded 5,000-line ring buffer per task.
//! - Broadcasts throttled `TerminalOutputDelta` events live over `EventBus` (zero SQLite spam).
//! - Supports non-blocking `run_shell` (`wait_ms`), live polling/waiting via `terminal_status`,
//!   process-tree termination via `terminal_stop`, and clean `shutdown_all`.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use fero_protocol::{DaemonEvent, TerminalTaskInfo, TerminalTaskStatus};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bus::EventBus;
use crate::error::{CoreError, Result};
use crate::permission::{check_dangerous_global_kill, SecretVault};
use crate::process_util::{
    assign_child_to_job, configure_hidden_tokio_command, kill_process_tree,
    set_clean_current_dir_tokio, WindowsJobObject,
};
use crate::tools::resolve_workspace_path;

/// Maximum numbered lines kept in memory per terminal task.
const MAX_RING_LINES: usize = 5_000;
/// Maximum recent tasks kept in memory.
const MAX_RETAINED_TASKS: usize = 100;
/// Default number of trailing merged stdout+stderr lines returned to callers.
const DEFAULT_TAIL_LINES: usize = 80;
/// Default idle-output watchdog timeout (seconds) for foreground waits.
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone, Serialize)]
pub struct TerminalOutputLine {
    pub line_number: usize,
    pub stream: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalOutputPage {
    pub task: TerminalTaskInfo,
    pub lines: Vec<TerminalOutputLine>,
    pub total_lines: usize,
    pub truncated_before: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalWaitResult {
    pub task: TerminalTaskInfo,
    pub recent_output: String,
    pub idle_timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl TerminalWaitResult {
    pub fn combined_output(&self) -> String {
        match &self.warning {
            Some(w) if self.recent_output.is_empty() => w.clone(),
            Some(w) => format!("{}\n\n[WATCHDOG WARNING] {w}", self.recent_output),
            None => self.recent_output.clone(),
        }
    }
}

fn format_output_line(line: &TerminalOutputLine) -> String {
    format!("{:>4} [{}] | {}", line.line_number, line.stream, line.text)
}

fn idle_watchdog_warning(idle_secs: u64) -> String {
    format!(
        "No new output for {idle_secs}s — command may be hung (e.g. pending HTTP request or unhandled promise rejection). Inspect output above or call terminal_stop(task_id)."
    )
}

struct ManagedTask {
    info: TerminalTaskInfo,
    started_instant: Instant,
    last_output_at: Instant,
    /// Bounded ring buffer of numbered output lines.
    lines: VecDeque<TerminalOutputLine>,
    total_lines_written: usize,
    cancel: CancellationToken,
    /// Notified whenever new output arrives or the task finishes.
    notify: Arc<Notify>,
    /// OS-level process tree isolation handle (Windows Job Object with KILL_ON_JOB_CLOSE).
    job: Option<WindowsJobObject>,
}

impl ManagedTask {
    fn push_line(&mut self, stream: &str, text: String) -> usize {
        self.total_lines_written = self.total_lines_written.saturating_add(1);
        let line_no = self.total_lines_written;
        if self.lines.len() >= MAX_RING_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(TerminalOutputLine {
            line_number: line_no,
            stream: stream.to_string(),
            text,
        });
        self.last_output_at = Instant::now();
        self.info.line_count = self.total_lines_written;
        self.info.duration_ms = self.started_instant.elapsed().as_millis() as u64;
        line_no
    }

    fn snapshot_info(&self) -> TerminalTaskInfo {
        let mut info = self.info.clone();
        if info.status == TerminalTaskStatus::Running {
            info.duration_ms = self.started_instant.elapsed().as_millis() as u64;
        }
        info.line_count = self.total_lines_written;
        info
    }

    fn tail_text(&self, max_lines: usize) -> String {
        let start = self.lines.len().saturating_sub(max_lines);
        self.lines
            .iter()
            .skip(start)
            .map(format_output_line)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Thread-safe Managed Terminal Task Engine (uses `std::sync::RwLock`, never held across `.await`).
#[derive(Clone)]
pub struct TerminalManager {
    workspace_root: PathBuf,
    bus: EventBus,
    vault: SecretVault,
    tasks: Arc<StdRwLock<HashMap<String, ManagedTask>>>,
    order: Arc<StdRwLock<VecDeque<String>>>,
}

impl TerminalManager {
    pub fn new(workspace_root: PathBuf, bus: EventBus, vault: SecretVault) -> Self {
        Self {
            workspace_root,
            bus,
            vault,
            tasks: Arc::new(StdRwLock::new(HashMap::new())),
            order: Arc::new(StdRwLock::new(VecDeque::new())),
        }
    }

    /// Spawn a hidden shell task, stream its stdout/stderr live, and wait up to `wait_ms`
    /// (unless `background == true`). If still running after `wait_ms`, transitions to background
    /// cleanly without killing the process!
    #[allow(clippy::too_many_arguments)]
    pub async fn run_command(
        &self,
        session_id: Uuid,
        origin_agent_id: Option<String>,
        command: &str,
        cwd: Option<&str>,
        wait_ms: u64,
        timeout_ms: Option<u64>,
        background: bool,
    ) -> Result<(TerminalTaskInfo, String)> {
        let res = self
            .run_command_with_idle_timeout(
                session_id,
                origin_agent_id,
                command,
                cwd,
                wait_ms,
                timeout_ms,
                background,
                None,
            )
            .await?;
        let combined = res.combined_output();
        Ok((res.task, combined))
    }

    /// Spawn a hidden shell task with an explicit `idle_timeout_secs` watchdog
    /// (defaults to 15s for foreground waits; skipped when `background == true` or `Some(0)`).
    #[allow(clippy::too_many_arguments)]
    pub async fn run_command_with_idle_timeout(
        &self,
        session_id: Uuid,
        origin_agent_id: Option<String>,
        command: &str,
        cwd: Option<&str>,
        wait_ms: u64,
        timeout_ms: Option<u64>,
        background: bool,
        idle_timeout_secs: Option<u64>,
    ) -> Result<TerminalWaitResult> {
        if let Some(reason) = check_dangerous_global_kill(command) {
            return Err(CoreError::PermissionDenied(reason));
        }

        let run_dir = match cwd.filter(|s| !s.trim().is_empty()) {
            Some(rel) => resolve_workspace_path(&self.workspace_root, rel)?,
            None => self.workspace_root.clone(),
        };
        let clean_dir = crate::tools::strip_windows_verbatim_prefix(&run_dir);
        let task_id = format!("term-{}", &Uuid::new_v4().to_string()[..8]);

        let mut cmd = build_hidden_shell_command(command);
        set_clean_current_dir_tokio(&mut cmd, &clean_dir);
        self.vault.apply_to_command(&mut cmd, None).await;
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| CoreError::Config(format!("failed to spawn shell command: {e}")))?;
        let job = assign_child_to_job(&child);
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let notify = Arc::new(Notify::new());
        let cancel = CancellationToken::new();
        let started_at = Utc::now().to_rfc3339();
        let now = Instant::now();
        let info = TerminalTaskInfo {
            task_id: task_id.clone(),
            session_id,
            origin_agent_id,
            command: command.to_string(),
            cwd: clean_dir.to_string_lossy().to_string(),
            status: TerminalTaskStatus::Running,
            exit_code: None,
            pid,
            started_at,
            ended_at: None,
            duration_ms: 0,
            line_count: 0,
            is_background: background,
        };

        {
            if let Ok(mut guard) = self.tasks.write() {
                guard.insert(
                    task_id.clone(),
                    ManagedTask {
                        info: info.clone(),
                        started_instant: now,
                        last_output_at: now,
                        lines: VecDeque::new(),
                        total_lines_written: 0,
                        cancel: cancel.clone(),
                        notify: notify.clone(),
                        job,
                    },
                );
            }
            if let Ok(mut ord) = self.order.write() {
                ord.push_back(task_id.clone());
                while ord.len() > MAX_RETAINED_TASKS {
                    if let Some(old_id) = ord.pop_front() {
                        if let Ok(mut guard) = self.tasks.write() {
                            if guard
                                .get(&old_id)
                                .map(|t| t.info.status.is_terminal())
                                .unwrap_or(true)
                            {
                                guard.remove(&old_id);
                            }
                        }
                    }
                }
            }
        }

        let _ = self
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::TerminalTaskStarted {
                    session_id,
                    task: info.clone(),
                },
            )
            .await;

        // Spawn reader tasks for stdout and stderr
        let tasks_ref = self.tasks.clone();
        let bus_ref = self.bus.clone();
        let tid_out = task_id.clone();
        let notify_out = notify.clone();
        let out_handle = tokio::spawn(async move {
            if let Some(out) = stdout {
                stream_pipe(
                    out, "stdout", session_id, tid_out, tasks_ref, bus_ref, notify_out,
                )
                .await;
            }
        });

        let tasks_ref2 = self.tasks.clone();
        let bus_ref2 = self.bus.clone();
        let tid_err = task_id.clone();
        let notify_err = notify.clone();
        let err_handle = tokio::spawn(async move {
            if let Some(err) = stderr {
                stream_pipe(
                    err, "stderr", session_id, tid_err, tasks_ref2, bus_ref2, notify_err,
                )
                .await;
            }
        });

        // Supervisor task: waits for process exit, cancellation, or hard timeout
        let sup_tasks = self.tasks.clone();
        let sup_bus = self.bus.clone();
        let sup_tid = task_id.clone();
        let sup_notify = notify.clone();
        let sup_cancel = cancel.clone();
        let hard_timeout = timeout_ms.map(Duration::from_millis);
        tokio::spawn(async move {
            let (final_status, exit_code) = tokio::select! {
                biased;
                _ = sup_cancel.cancelled() => {
                    if let Some(p) = pid {
                        kill_process_tree(p).await;
                    }
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    (TerminalTaskStatus::Cancelled, None)
                }
                _ = async {
                    if let Some(d) = hard_timeout {
                        tokio::time::sleep(d).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    if let Some(p) = pid {
                        kill_process_tree(p).await;
                    }
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    (TerminalTaskStatus::TimedOut, None)
                }
                res = child.wait() => {
                    if sup_cancel.is_cancelled() {
                        (TerminalTaskStatus::Cancelled, None)
                    } else {
                        match res {
                            Ok(status) => {
                                let code = status.code();
                                if status.success() {
                                    (TerminalTaskStatus::Completed, code)
                                } else {
                                    (TerminalTaskStatus::Failed, code)
                                }
                            }
                            Err(_) => (TerminalTaskStatus::Failed, None),
                        }
                    }
                }
            };

            let _ = out_handle.await;
            let _ = err_handle.await;

            let duration_ms = if let Ok(mut guard) = sup_tasks.write() {
                if let Some(task) = guard.get_mut(&sup_tid) {
                    let dur = task.started_instant.elapsed().as_millis() as u64;
                    task.info.status = final_status;
                    task.info.exit_code = exit_code;
                    task.info.ended_at = Some(Utc::now().to_rfc3339());
                    task.info.duration_ms = dur;
                    if matches!(
                        final_status,
                        TerminalTaskStatus::Cancelled | TerminalTaskStatus::TimedOut
                    ) {
                        task.job.take();
                    }
                    dur
                } else {
                    0
                }
            } else {
                0
            };

            sup_notify.notify_waiters();
            let _ = sup_bus
                .emit(
                    Some(session_id),
                    DaemonEvent::TerminalTaskFinished {
                        session_id,
                        task_id: sup_tid,
                        status: final_status,
                        exit_code,
                        duration_ms,
                    },
                )
                .await;
        });

        let effective_idle_secs = if background {
            None
        } else {
            match idle_timeout_secs {
                Some(0) => None,
                Some(secs) => Some(secs),
                None => Some(DEFAULT_IDLE_TIMEOUT_SECS),
            }
        };

        let mut idle_timed_out = false;
        let mut warning = None;

        // If foreground, wait up to `wait_ms` for completion (with idle-output watchdog)
        if !background && wait_ms > 0 {
            let deadline = Instant::now() + Duration::from_millis(wait_ms);
            let idle_dur = effective_idle_secs.map(Duration::from_secs);
            loop {
                if self.is_terminal(&task_id) {
                    break;
                }
                let remaining_wait = deadline.saturating_duration_since(Instant::now());
                let remaining_idle = idle_dur.map(|d| {
                    let last_out = self
                        .tasks
                        .read()
                        .ok()
                        .and_then(|g| g.get(&task_id).map(|t| t.last_output_at))
                        .unwrap_or(now);
                    d.saturating_sub(last_out.elapsed())
                });

                if remaining_idle == Some(Duration::ZERO) {
                    if let Ok(mut guard) = self.tasks.write() {
                        if let Some(t) = guard.get_mut(&task_id) {
                            t.info.is_background = true;
                        }
                    }
                    idle_timed_out = true;
                    if let Some(secs) = effective_idle_secs {
                        warning = Some(idle_watchdog_warning(secs));
                    }
                    break;
                }

                if remaining_wait.is_zero() {
                    if let Ok(mut guard) = self.tasks.write() {
                        if let Some(t) = guard.get_mut(&task_id) {
                            t.info.is_background = true;
                        }
                    }
                    break;
                }

                let sleep_for = match remaining_idle {
                    Some(ri) => remaining_wait.min(ri),
                    None => remaining_wait,
                };
                let _ = tokio::time::timeout(sleep_for, notify.notified()).await;
            }
        }

        let (final_info, recent_output) = self
            .snapshot_with_tail(&task_id, DEFAULT_TAIL_LINES)
            .ok_or_else(|| {
                CoreError::InvalidParams(format!("terminal task '{task_id}' not found"))
            })?;
        Ok(TerminalWaitResult {
            task: final_info,
            recent_output,
            idle_timed_out,
            warning,
        })
    }

    /// Wait up to `wait_ms` for either task completion or new output lines beyond `from_line`.
    pub async fn wait_status(
        &self,
        task_id: &str,
        wait_ms: u64,
        from_line: Option<usize>,
        tail_lines: usize,
    ) -> Result<(TerminalTaskInfo, String)> {
        let res = self
            .wait_status_with_idle_timeout(task_id, wait_ms, from_line, tail_lines, None)
            .await?;
        let combined = res.combined_output();
        Ok((res.task, combined))
    }

    /// Wait up to `wait_ms` with an explicit `idle_timeout_secs` watchdog
    /// (defaults to 15s; skipped when `Some(0)`). Always returns at least 80 trailing lines
    /// when `from_line` is `None`.
    pub async fn wait_status_with_idle_timeout(
        &self,
        task_id: &str,
        wait_ms: u64,
        from_line: Option<usize>,
        tail_lines: usize,
        idle_timeout_secs: Option<u64>,
    ) -> Result<TerminalWaitResult> {
        let (notify, initial_lines) = {
            let guard = self
                .tasks
                .read()
                .map_err(|_| CoreError::Config("terminal lock poisoned".into()))?;
            let task = guard.get(task_id).ok_or_else(|| {
                CoreError::InvalidParams(format!("terminal task '{task_id}' not found"))
            })?;
            (task.notify.clone(), task.total_lines_written)
        };

        let effective_idle_secs = match idle_timeout_secs {
            Some(0) => None,
            Some(secs) => Some(secs),
            None => Some(DEFAULT_IDLE_TIMEOUT_SECS),
        };
        let mut idle_timed_out = false;
        let mut warning = None;

        let clamped_wait = wait_ms.min(60_000);
        if clamped_wait > 0 && !self.is_terminal(task_id) {
            let wait_started = Instant::now();
            let deadline = wait_started + Duration::from_millis(clamped_wait);
            let baseline = from_line.unwrap_or(initial_lines);
            let idle_dur = effective_idle_secs.map(Duration::from_secs);
            loop {
                if self.is_terminal(task_id) {
                    break;
                }
                let (current_lines, last_output_at) = self
                    .tasks
                    .read()
                    .ok()
                    .and_then(|g| {
                        g.get(task_id)
                            .map(|t| (t.total_lines_written, t.last_output_at))
                    })
                    .unwrap_or((0, wait_started));
                if from_line.is_some() && current_lines > baseline {
                    break;
                }
                let remaining_idle = idle_dur.map(|d| {
                    let anchor = last_output_at.max(wait_started);
                    d.saturating_sub(anchor.elapsed())
                });
                if remaining_idle == Some(Duration::ZERO) {
                    idle_timed_out = true;
                    if let Some(secs) = effective_idle_secs {
                        warning = Some(idle_watchdog_warning(secs));
                    }
                    break;
                }
                let remaining_wait = deadline.saturating_duration_since(Instant::now());
                if remaining_wait.is_zero() {
                    break;
                }
                let sleep_for = match remaining_idle {
                    Some(ri) => remaining_wait.min(ri),
                    None => remaining_wait,
                };
                let _ = tokio::time::timeout(sleep_for, notify.notified()).await;
            }
        }

        let effective_tail = if from_line.is_some() {
            tail_lines.max(1)
        } else {
            tail_lines.max(DEFAULT_TAIL_LINES)
        };
        let page = self.get_output(task_id, from_line, effective_tail)?;
        let recent_output = page
            .lines
            .iter()
            .map(format_output_line)
            .collect::<Vec<_>>()
            .join("\n");
        Ok(TerminalWaitResult {
            task: page.task,
            recent_output,
            idle_timed_out,
            warning,
        })
    }

    /// Stop a running terminal task and kill its entire process tree.
    pub async fn stop_task(&self, task_id: &str) -> Result<(TerminalTaskInfo, String)> {
        let (cancel, notify, pid) = {
            let mut guard = self
                .tasks
                .write()
                .map_err(|_| CoreError::Config("terminal lock poisoned".into()))?;
            let task = guard.get_mut(task_id).ok_or_else(|| {
                CoreError::InvalidParams(format!("terminal task '{task_id}' not found"))
            })?;
            // Cancel token FIRST so the supervisor records `Cancelled` instead of racing `Completed`
            // when dropping the Windows Job Object terminates the child process.
            task.cancel.cancel();
            task.job.take();
            (task.cancel.clone(), task.notify.clone(), task.info.pid)
        };

        cancel.cancel();
        if let Some(p) = pid {
            kill_process_tree(p).await;
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        while !self.is_terminal(task_id) && Instant::now() < deadline {
            let _ = tokio::time::timeout(Duration::from_millis(100), notify.notified()).await;
        }

        let (info, tail) = self
            .snapshot_with_tail(task_id, DEFAULT_TAIL_LINES)
            .ok_or_else(|| {
                CoreError::InvalidParams(format!("terminal task '{task_id}' not found"))
            })?;
        Ok((info, tail))
    }

    /// List all tracked terminal tasks (newest first), optionally filtered by `session_id` or `active_only`.
    pub fn list_tasks(&self, session_id: Option<Uuid>, active_only: bool) -> Vec<TerminalTaskInfo> {
        let mut out = Vec::new();
        let ids: Vec<String> = self
            .order
            .read()
            .map(|o| o.iter().rev().cloned().collect())
            .unwrap_or_default();
        if let Ok(guard) = self.tasks.read() {
            for id in ids {
                if let Some(task) = guard.get(&id) {
                    let info = task.snapshot_info();
                    if let Some(sid) = session_id {
                        if info.session_id != sid {
                            continue;
                        }
                    }
                    if active_only && info.status != TerminalTaskStatus::Running {
                        continue;
                    }
                    out.push(info);
                }
            }
        }
        out
    }

    /// Fetch numbered output lines for `task_id` (`from_line` 1-indexed inclusive, or last `limit` lines).
    pub fn get_output(
        &self,
        task_id: &str,
        from_line: Option<usize>,
        limit: usize,
    ) -> Result<TerminalOutputPage> {
        let guard = self
            .tasks
            .read()
            .map_err(|_| CoreError::Config("terminal lock poisoned".into()))?;
        let task = guard.get(task_id).ok_or_else(|| {
            CoreError::InvalidParams(format!("terminal task '{task_id}' not found"))
        })?;
        let total = task.total_lines_written;
        let truncated_before = task
            .lines
            .front()
            .map(|l| l.line_number.saturating_sub(1))
            .unwrap_or(0);

        let cap = limit.clamp(1, MAX_RING_LINES);
        let lines: Vec<TerminalOutputLine> = match from_line {
            Some(start) => task
                .lines
                .iter()
                .filter(|l| l.line_number >= start)
                .take(cap)
                .cloned()
                .collect(),
            None => {
                let skip = task.lines.len().saturating_sub(cap);
                task.lines.iter().skip(skip).cloned().collect()
            }
        };

        Ok(TerminalOutputPage {
            task: task.snapshot_info(),
            lines,
            total_lines: total,
            truncated_before,
        })
    }

    /// Return count of currently running tasks for a session.
    pub fn running_count(&self, session_id: Uuid) -> usize {
        self.list_tasks(Some(session_id), true).len()
    }

    /// Terminate all active child process trees cleanly on daemon shutdown.
    pub async fn shutdown_all(&self) {
        let active: Vec<(String, CancellationToken, Option<u32>)> = self
            .tasks
            .write()
            .ok()
            .map(|mut g| {
                g.iter_mut()
                    .filter(|(_, t)| t.info.status == TerminalTaskStatus::Running)
                    .map(|(id, t)| {
                        t.job.take();
                        (id.clone(), t.cancel.clone(), t.info.pid)
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (_id, cancel, pid) in active {
            cancel.cancel();
            if let Some(p) = pid {
                kill_process_tree(p).await;
            }
        }
    }

    fn is_terminal(&self, task_id: &str) -> bool {
        self.tasks
            .read()
            .ok()
            .and_then(|g| g.get(task_id).map(|t| t.info.status.is_terminal()))
            .unwrap_or(true)
    }

    fn snapshot_with_tail(
        &self,
        task_id: &str,
        max_lines: usize,
    ) -> Option<(TerminalTaskInfo, String)> {
        let guard = self.tasks.read().ok()?;
        let task = guard.get(task_id)?;
        Some((task.snapshot_info(), task.tail_text(max_lines)))
    }
}

fn build_hidden_shell_command(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    {
        static PS_BIN: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
        let ps_bin = *PS_BIN.get_or_init(|| {
            let mut probe = std::process::Command::new("pwsh");
            probe
                .args(["-NoProfile", "-Command", "exit 0"])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            crate::process_util::configure_hidden_std_command(&mut probe);
            if probe.status().map(|s| s.success()).unwrap_or(false) {
                "pwsh"
            } else {
                "powershell"
            }
        });
        let utf8_cmd = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; {command}"
        );
        let mut c = tokio::process::Command::new(ps_bin);
        c.args(["-NoProfile", "-NonInteractive", "-Command", &utf8_cmd]);
        configure_hidden_tokio_command(&mut c);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        configure_hidden_tokio_command(&mut c);
        c
    }
}

async fn stream_pipe<R: tokio::io::AsyncRead + Unpin>(
    pipe: R,
    stream_name: &'static str,
    session_id: Uuid,
    task_id: String,
    tasks: Arc<StdRwLock<HashMap<String, ManagedTask>>>,
    bus: EventBus,
    notify: Arc<Notify>,
) {
    let mut reader = BufReader::new(pipe).lines();
    let mut batch: Vec<String> = Vec::new();
    let mut batch_start_line: usize = 0;
    let mut last_flush = Instant::now();

    while let Ok(Some(line)) = reader.next_line().await {
        let line_no = if let Ok(mut guard) = tasks.write() {
            guard
                .get_mut(&task_id)
                .map(|t| t.push_line(stream_name, line.clone()))
                .unwrap_or(0)
        } else {
            0
        };
        if batch.is_empty() {
            batch_start_line = line_no;
        }
        batch.push(line);
        notify.notify_waiters();

        if batch.len() >= 25 || last_flush.elapsed() >= Duration::from_millis(50) {
            let lines_to_send = std::mem::take(&mut batch);
            let _ = bus
                .emit(
                    Some(session_id),
                    DaemonEvent::TerminalOutputDelta {
                        session_id,
                        task_id: task_id.clone(),
                        start_line: batch_start_line,
                        lines: lines_to_send,
                        stream: stream_name.to_string(),
                    },
                )
                .await;
            last_flush = Instant::now();
        }
    }

    if !batch.is_empty() {
        let _ = bus
            .emit(
                Some(session_id),
                DaemonEvent::TerminalOutputDelta {
                    session_id,
                    task_id,
                    start_line: batch_start_line,
                    lines: batch,
                    stream: stream_name.to_string(),
                },
            )
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SqliteStore;
    use fero_protocol::PermissionProfile;

    async fn make_test_manager() -> (TerminalManager, Uuid, PathBuf) {
        let temp_root = std::env::temp_dir().join(format!("fero-term-test-{}", Uuid::new_v4()));
        let state_dir = temp_root.join(".fero");
        std::fs::create_dir_all(&state_dir).unwrap();
        let storage = Arc::new(SqliteStore::open(&state_dir.join("fero.db")).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let tm = TerminalManager::new(temp_root.clone(), bus, SecretVault::default());
        let sid = Uuid::new_v4();
        storage
            .create_session(sid, "term-unit-test", PermissionProfile::Turbo)
            .await
            .unwrap();
        (tm, sid, temp_root)
    }

    #[tokio::test]
    async fn run_command_blocks_global_process_kill() {
        let (tm, sid, temp_root) = make_test_manager().await;
        for blocked in ["taskkill /IM node.exe", "pkill -f node", "killall python"] {
            let err = tm
                .run_command(sid, None, blocked, None, 1_000, None, false)
                .await
                .unwrap_err();
            assert!(
                matches!(err, CoreError::PermissionDenied(_)),
                "expected PermissionDenied for `{blocked}`, got {err:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[tokio::test]
    async fn tail_includes_last_80_merged_stdout_and_stderr_lines_on_status_and_stop() {
        let (tm, sid, temp_root) = make_test_manager().await;
        let cmd = if cfg!(windows) {
            "1..100 | ForEach-Object { if ($_ % 2 -eq 0) { [Console]::Error.WriteLine(\"ERR_$_\") } else { Write-Output \"OUT_$_\" } }; Start-Sleep -Seconds 30"
        } else {
            "i=1; while [ $i -le 100 ]; do if [ $((i % 2)) -eq 0 ]; then echo ERR_$i >&2; else echo OUT_$i; fi; i=$((i+1)); done; sleep 30"
        };

        let bg = tm
            .run_command_with_idle_timeout(
                sid,
                None,
                cmd,
                None,
                3_000,
                Some(60_000),
                false,
                Some(2),
            )
            .await
            .unwrap();
        assert_eq!(bg.task.status, TerminalTaskStatus::Running);

        //Wait briefly until all 100 lines have been flushed, then check wait_status & stop_task
        let mut status_res = tm
            .wait_status_with_idle_timeout(&bg.task.task_id, 5_000, None, 10, Some(2))
            .await
            .unwrap();
        if status_res.task.line_count < 100 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            status_res = tm
                .wait_status_with_idle_timeout(&bg.task.task_id, 100, None, 10, Some(0))
                .await
                .unwrap();
        }

        let status_lines: Vec<&str> = status_res.recent_output.lines().collect();
        assert_eq!(
            status_lines.len(),
            80,
            "wait_status must return at least 80 trailing lines"
        );
        assert!(status_res.recent_output.contains("[stderr] | ERR_100"));
        assert!(status_res.recent_output.contains("[stdout] | OUT_99"));
        assert!(!status_res.recent_output.contains("OUT_1\n"));

        let (stopped, stop_tail) = tm.stop_task(&bg.task.task_id).await.unwrap();
        assert_eq!(stopped.status, TerminalTaskStatus::Cancelled);
        let stop_lines: Vec<&str> = stop_tail.lines().collect();
        assert_eq!(
            stop_lines.len(),
            80,
            "stop_task must return 80 trailing lines"
        );
        assert!(stop_tail.contains("[stderr] | ERR_100"));

        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[tokio::test]
    async fn idle_output_watchdog_triggers_on_silent_process_and_skips_when_disabled() {
        let (tm, sid, temp_root) = make_test_manager().await;
        let sleep_cmd = if cfg!(windows) {
            "Write-Output 'BOOTING'; Start-Sleep -Seconds 30"
        } else {
            "echo BOOTING; sleep 30"
        };

        // Foreground wait with 1s idle watchdog should return early with idle_timed_out = true
        let start = Instant::now();
        let res = tm
            .run_command_with_idle_timeout(
                sid,
                None,
                sleep_cmd,
                None,
                20_000,
                Some(60_000),
                false,
                Some(1),
            )
            .await
            .unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "watchdog should return long before 20s wait_ms"
        );
        assert!(res.idle_timed_out);
        assert_eq!(res.task.status, TerminalTaskStatus::Running);
        assert!(res.recent_output.contains("BOOTING"));
        let warn = res.warning.as_deref().unwrap_or("");
        assert!(warn.contains("command may be hung"));
        assert!(warn.contains("terminal_stop(task_id)"));

        // wait_status with 1s idle watchdog should also trigger idle_timed_out = true
        let ws = tm
            .wait_status_with_idle_timeout(&res.task.task_id, 20_000, None, 80, Some(1))
            .await
            .unwrap();
        assert!(ws.idle_timed_out);
        assert!(ws.warning.is_some());

        let _ = tm.stop_task(&res.task.task_id).await;

        // background == true skips idle watchdog and returns immediately
        let bg = tm
            .run_command_with_idle_timeout(
                sid,
                None,
                sleep_cmd,
                None,
                20_000,
                Some(60_000),
                true,
                Some(1),
            )
            .await
            .unwrap();
        assert!(!bg.idle_timed_out);
        assert!(bg.warning.is_none());
        let _ = tm.stop_task(&bg.task.task_id).await;

        let _ = std::fs::remove_dir_all(&temp_root);
    }
}
