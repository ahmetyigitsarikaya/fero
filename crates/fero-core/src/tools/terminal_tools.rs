//! Shell execution, localhost HTTP probe, TCP port wait, and sleep tools.

use super::schema::{DEFAULT_SHELL_TIMEOUT_MS, MAX_SHELL_OUTPUT_BYTES, MAX_SHELL_TIMEOUT_MS};
use super::{strip_windows_verbatim_prefix, ToolOutput};
use crate::error::{CoreError, Result};
use serde_json::Value;
use std::path::Path;

const MAX_HTTP_PROBE_BODY_BYTES: usize = 4096;

fn truncate_utf8(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(bytes).to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !std::str::from_utf8(&bytes[..end]).is_ok() {
        end -= 1;
    }
    let mut s = String::from_utf8_lossy(&bytes[..end]).to_string();
    s.push_str("\n...[truncated]");
    (s, true)
}

/// Execute a shell command inside `workspace` with `SecretVault` env filtering,
/// configurable timeout (default 30s, max 300s), and 24 KB stdout/stderr truncation.
pub async fn run_shell(
    workspace: &Path,
    command: &str,
    cwd: Option<&str>,
    shell: Option<&str>,
    timeout_ms: Option<u64>,
    vault: &crate::permission::SecretVault,
) -> Result<ToolOutput> {
    if command.trim().is_empty() {
        return Err(CoreError::Config(
            "run_shell: command cannot be empty".into(),
        ));
    }

    let workdir_raw = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(rel) => {
            let candidate = workspace.join(rel);
            let canon_ws = workspace
                .canonicalize()
                .unwrap_or_else(|_| workspace.to_path_buf());
            let canon_cand = candidate
                .canonicalize()
                .map_err(|e| CoreError::Config(format!("invalid cwd '{rel}': {e}")))?;
            if !canon_cand.starts_with(&canon_ws) {
                return Err(CoreError::PermissionDenied("cwd escapes workspace".into()));
            }
            canon_cand
        }
        None => workspace.to_path_buf(),
    };
    let workdir = strip_windows_verbatim_prefix(&workdir_raw);

    let timeout = Duration::from_millis(
        timeout_ms
            .unwrap_or(DEFAULT_SHELL_TIMEOUT_MS)
            .clamp(100, MAX_SHELL_TIMEOUT_MS),
    );

    let mut cmd = if cfg!(windows) {
        if shell
            .map(|s| s.eq_ignore_ascii_case("cmd"))
            .unwrap_or(false)
        {
            let mut c = tokio::process::Command::new("cmd");
            c.args(["/C", command]);
            c
        } else {
            let ps_bin = if shell
                .map(|s| s.eq_ignore_ascii_case("pwsh"))
                .unwrap_or(false)
            {
                "pwsh"
            } else {
                "powershell.exe"
            };
            let utf8_command = format!(
                "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [System.Text.UTF8Encoding]::new($false); {command}"
            );
            let mut c = tokio::process::Command::new(ps_bin);
            c.args(["-NoProfile", "-NonInteractive", "-Command", &utf8_command]);
            c
        }
    } else {
        let bin = shell.unwrap_or("sh");
        let mut c = tokio::process::Command::new(bin);
        c.args(["-c", command]);
        c
    };

    crate::process_util::configure_hidden_tokio_command(&mut cmd);
    cmd.current_dir(&workdir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    vault.apply_to_command(&mut cmd, None).await;

    let start = std::time::Instant::now();
    let mut child = cmd.spawn()?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            use tokio::io::AsyncReadExt;
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            use tokio::io::AsyncReadExt;
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });

    let wait_res = tokio::time::timeout(timeout, child.wait()).await;
    let duration_ms = start.elapsed().as_millis() as u64;

    match wait_res {
        Ok(Ok(status)) => {
            let raw_out = stdout_task.await.unwrap_or_default();
            let raw_err = stderr_task.await.unwrap_or_default();
            let (stdout, stdout_truncated) = truncate_utf8(&raw_out, MAX_SHELL_OUTPUT_BYTES);
            let (stderr, stderr_truncated) = truncate_utf8(&raw_err, MAX_SHELL_OUTPUT_BYTES);
            let exit_code = status.code().unwrap_or(-1);
            let ok = status.success();

            Ok(ToolOutput {
                ok,
                value: serde_json::json!({
                    "exit_code": exit_code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "truncated": stdout_truncated || stderr_truncated,
                    "duration_ms": duration_ms,
                    "timed_out": false,
                }),
            })
        }
        Ok(Err(err)) => Err(CoreError::Io(err)),
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            Ok(ToolOutput {
                ok: false,
                value: serde_json::json!({
                    "exit_code": -1,
                    "stdout": "",
                    "stderr": format!("command timed out after {} ms", timeout.as_millis()),
                    "truncated": false,
                    "duration_ms": duration_ms,
                    "timed_out": true,
                    "error": format!("command timed out after {} ms", timeout.as_millis()),
                }),
            })
        }
    }
}

use std::time::Duration;

fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]" | "::1"
    )
}

/// Native HTTP probe for local server/API verification (blocks external hosts unless `allow_external`).
pub async fn http_probe(
    method: &str,
    url: &str,
    headers: Option<&serde_json::Map<String, Value>>,
    body: Option<&str>,
    timeout_ms: u64,
    allow_external: bool,
) -> Result<ToolOutput> {
    let parsed_url = reqwest::Url::parse(url.trim())
        .map_err(|error| CoreError::InvalidParams(format!("http_probe: invalid URL: {error}")))?;
    if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err(CoreError::PermissionDenied(format!(
            "http_probe: unsupported URL scheme '{}'",
            parsed_url.scheme()
        )));
    }
    let host = parsed_url
        .host_str()
        .ok_or_else(|| CoreError::InvalidParams("http_probe: URL must include a host".into()))?;
    if !allow_external && !is_loopback_host(host) {
        return Err(CoreError::PermissionDenied(format!(
            "http_probe: external host '{host}' is blocked (only localhost/127.0.0.1/::1 allowed)"
        )));
    }

    let http_method = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|error| {
            CoreError::InvalidParams(format!(
                "http_probe: invalid HTTP method '{method}': {error}"
            ))
        })?;

    let effective_timeout = if timeout_ms == 0 {
        10_000
    } else {
        timeout_ms.clamp(100, 60_000)
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(effective_timeout))
        .build()
        .map_err(|error| CoreError::Transport(format!("http_probe client error: {error}")))?;

    let mut req = client.request(http_method, parsed_url);
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|error| {
                CoreError::InvalidParams(format!("http_probe: invalid header name '{k}': {error}"))
            })?;
            let raw_val = match v.as_str() {
                Some(s) => s.to_string(),
                None => v.to_string(),
            };
            let val = reqwest::header::HeaderValue::from_str(&raw_val).map_err(|error| {
                CoreError::InvalidParams(format!(
                    "http_probe: invalid header value for '{k}': {error}"
                ))
            })?;
            req = req.header(name, val);
        }
    }
    if let Some(payload) = body {
        req = req.body(payload.to_string());
    }

    let start = std::time::Instant::now();
    let resp = req
        .send()
        .await
        .map_err(|error| CoreError::Transport(format!("http_probe request failed: {error}")))?;
    let latency_ms = start.elapsed().as_millis() as u64;

    let status = resp.status().as_u16();
    let ok = resp.status().is_success();

    let mut resp_headers = serde_json::Map::new();
    let mut set_cookie = Vec::new();
    for (name, value) in resp.headers() {
        let key = name.as_str().to_string();
        let val_str = value.to_str().unwrap_or("").to_string();
        if key.eq_ignore_ascii_case("set-cookie") {
            set_cookie.push(val_str.clone());
        }
        resp_headers.insert(key, Value::String(val_str));
    }

    let bytes = resp.bytes().await.map_err(|error| {
        CoreError::Transport(format!("http_probe failed reading response body: {error}"))
    })?;
    let (body_snippet, _) = truncate_utf8(&bytes, MAX_HTTP_PROBE_BODY_BYTES);

    Ok(ToolOutput {
        ok,
        value: serde_json::json!({
            "status": status,
            "ok": ok,
            "latency_ms": latency_ms,
            "headers": Value::Object(resp_headers),
            "set_cookie": set_cookie,
            "body_snippet": body_snippet,
        }),
    })
}

/// Poll `TcpStream::connect((host, port))` every 100ms until connected or `timeout_secs` (1..=60) elapses.
pub async fn wait_for_port(host: &str, port: u16, timeout_secs: u64) -> Result<ToolOutput> {
    let host_trimmed = host.trim();
    if host_trimmed.is_empty() {
        return Err(CoreError::InvalidParams(
            "wait_for_port: 'host' cannot be empty".into(),
        ));
    }
    let deadline = Duration::from_secs(timeout_secs.clamp(1, 60));
    let start = std::time::Instant::now();

    loop {
        let remaining = deadline.saturating_sub(start.elapsed());
        let attempt_timeout = remaining
            .min(Duration::from_millis(500))
            .max(Duration::from_millis(1));
        if let Ok(Ok(_stream)) = tokio::time::timeout(
            attempt_timeout,
            tokio::net::TcpStream::connect((host_trimmed, port)),
        )
        .await
        {
            return Ok(ToolOutput {
                ok: true,
                value: serde_json::json!({
                    "ok": true,
                    "host": host_trimmed,
                    "port": port,
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                }),
            });
        }

        if start.elapsed() >= deadline {
            return Ok(ToolOutput {
                ok: false,
                value: serde_json::json!({
                    "ok": false,
                    "host": host_trimmed,
                    "port": port,
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                }),
            });
        }

        let sleep_dur = Duration::from_millis(100).min(deadline.saturating_sub(start.elapsed()));
        tokio::time::sleep(sleep_dur).await;
    }
}

/// Sleep for up to 15,000 ms (clamped).
pub async fn sleep_ms(ms: u64) -> Result<ToolOutput> {
    let clamped = ms.min(15_000);
    tokio::time::sleep(Duration::from_millis(clamped)).await;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "ok": true,
            "slept_ms": clamped,
        }),
    })
}
