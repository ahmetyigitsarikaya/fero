use super::*;
use crate::permission::SecretVault;
use tempfile::TempDir;

#[tokio::test]
async fn run_shell_captures_stdout_stderr_and_timeout() {
    let tmp = TempDir::new().unwrap();
    let vault = SecretVault::new();

    // 1. Success stdout
    let ok_cmd = if cfg!(windows) {
        "Write-Output 'hello-shell'"
    } else {
        "echo hello-shell"
    };
    let out = run_shell(tmp.path(), ok_cmd, None, None, Some(10_000), &vault)
        .await
        .unwrap();
    assert!(out.ok);
    assert_eq!(out.value["exit_code"], 0);
    assert_eq!(out.value["timed_out"], false);
    assert!(out.value["stdout"]
        .as_str()
        .unwrap()
        .contains("hello-shell"));

    // 2. Non-zero exit + stderr
    let err_cmd = if cfg!(windows) {
        "[Console]::Error.WriteLine('boom-err'); exit 7"
    } else {
        "echo boom-err >&2; exit 7"
    };
    let err_out = run_shell(tmp.path(), err_cmd, None, None, Some(10_000), &vault)
        .await
        .unwrap();
    assert!(!err_out.ok);
    assert_eq!(err_out.value["exit_code"], 7);
    assert!(err_out.value["stderr"]
        .as_str()
        .unwrap()
        .contains("boom-err"));

    // 3. Timeout kills sleeping process cleanly
    let sleep_cmd = if cfg!(windows) {
        "Start-Sleep -Seconds 30"
    } else {
        "sleep 30"
    };
    let timeout_out = run_shell(tmp.path(), sleep_cmd, None, None, Some(300), &vault)
        .await
        .unwrap();
    assert!(!timeout_out.ok);
    assert_eq!(timeout_out.value["timed_out"], true);
}

#[test]
fn write_and_edit_reject_empty_or_directory_paths() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join("subdir")).unwrap();

    assert!(write_file(tmp.path(), "", "x").is_err());
    assert!(write_file(tmp.path(), "subdir", "x").is_err());
    assert!(edit_file(tmp.path(), "", "a", "b", false).is_err());
    assert!(edit_file(tmp.path(), "subdir", "a", "b", false).is_err());
}

#[test]
fn edit_file_lf_and_crlf_preservation() {
    let tmp = TempDir::new().unwrap();
    // 1. LF match
    let lf_path = tmp.path().join("lf.txt");
    std::fs::write(&lf_path, "alpha\nbeta\ngamma\n").unwrap();
    let out = edit_file(tmp.path(), "lf.txt", "beta", "BETA", false).unwrap();
    assert!(out.ok);
    let after_lf = std::fs::read_to_string(&lf_path).unwrap();
    assert_eq!(after_lf, "alpha\nBETA\ngamma\n");
    assert!(!after_lf.contains("\r\n"));

    // 2. CRLF file edited with LF old_text & LF new_text -> preserves CRLF
    let crlf_path = tmp.path().join("crlf.txt");
    std::fs::write(&crlf_path, "line1\r\nline2\r\nline3\r\n").unwrap();
    let out2 = edit_file(
        tmp.path(),
        "crlf.txt",
        "line1\nline2",
        "LINE_ONE\nLINE_TWO",
        false,
    )
    .unwrap();
    assert!(out2.ok);
    let after_crlf = std::fs::read_to_string(&crlf_path).unwrap();
    assert_eq!(after_crlf, "LINE_ONE\r\nLINE_TWO\r\nline3\r\n");
}

#[test]
fn edit_file_stage3_trim_end_match_and_preserves_crlf() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("trailing.txt");
    std::fs::write(
        &path,
        "fn a() {   \r\n    let x = 1;\t\r\n}\r\nother   \r\n",
    )
    .unwrap();

    let out = edit_file(
        tmp.path(),
        "trailing.txt",
        "fn a() {\n    let x = 1;\n}",
        "fn a() {\n    let x = 2;\n}",
        false,
    )
    .unwrap();
    assert!(out.ok);
    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after, "fn a() {\r\n    let x = 2;\r\n}\r\nother   \r\n");
}

#[test]
fn edit_file_zero_and_multiple_match_errors_are_actionable() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("diag.rs");
    std::fs::write(
            &path,
            "fn alpha() {\n    println!(\"hello\");\n}\n\nfn beta() {\n    let x = 1;\n    let y = 2;\n}\n\nfn gamma() {\n    println!(\"hello\");\n}\n",
        )
        .unwrap();

    // 0 matches -> closest block + line numbers + replace_lines hint
    let err_zero = edit_file(
        tmp.path(),
        "diag.rs",
        "fn beta() {\n    let x = 999;\n    let y = 2;\n}",
        "replaced",
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err_zero.contains("lines 5..8"), "got: {err_zero}");
    assert!(err_zero.contains("replace_lines"), "got: {err_zero}");
    assert!(err_zero.contains("let y = 2;"), "got: {err_zero}");

    // N > 1 matches -> all matching line numbers + previews
    let err_multi = edit_file(
        tmp.path(),
        "diag.rs",
        "println!(\"hello\");",
        "println!(\"world\");",
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err_multi.contains("2 matches"), "got: {err_multi}");
    assert!(err_multi.contains("line 2"), "got: {err_multi}");
    assert!(err_multi.contains("line 11"), "got: {err_multi}");
}

#[test]
fn replace_lines_happy_path_anchor_mismatch_and_crlf_preservation() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("lines.txt");
    std::fs::write(&path, "one\r\ntwo\r\nthree\r\nfour\r\n").unwrap();

    // Anchor mismatch fails cleanly with actual lines
    let mismatch = replace_lines(
        tmp.path(),
        "lines.txt",
        2,
        3,
        "TWO\nTHREE",
        Some("not_present"),
    )
    .unwrap_err()
    .to_string();
    assert!(
        mismatch.contains("expected_anchor mismatch"),
        "got: {mismatch}"
    );
    assert!(mismatch.contains("two"), "got: {mismatch}");

    // Happy path with matching anchor preserves CRLF and trailing newline
    let res = replace_lines(
        tmp.path(),
        "lines.txt",
        2,
        3,
        "TWO\nTHREE",
        Some("two\r\nthree"),
    )
    .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["start_line"], 2);
    assert_eq!(res["end_line"], 3);
    assert_eq!(res["lines_replaced"], 2);
    assert!(res["diff"].as_str().unwrap().contains("-two"));
    assert!(res["diff"].as_str().unwrap().contains("+TWO"));

    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after, "one\r\nTWO\r\nTHREE\r\nfour\r\n");
}

#[test]
fn resolve_workspace_path_accepts_internal_absolute_and_rejects_escapes() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    let existing = ws.join("src").join("lib.rs");
    std::fs::write(&existing, "// ok\n").unwrap();

    // Existing workspace-internal absolute path
    let abs_str = existing.to_string_lossy().to_string();
    let resolved = resolve_workspace_path(ws, &abs_str).unwrap();
    assert!(resolved.ends_with(Path::new("src").join("lib.rs")));
    assert!(!resolved.to_string_lossy().starts_with(r"\\?\"));

    // Workspace-internal absolute path with '..' that stays inside workspace
    let dotdot_inside = ws
        .join("src")
        .join("..")
        .join("src")
        .join("new_file.rs")
        .to_string_lossy()
        .to_string();
    let resolved_new = resolve_workspace_path(ws, &dotdot_inside).unwrap();
    assert!(resolved_new.ends_with(Path::new("src").join("new_file.rs")));

    // Verbatim prefix on Windows (or noop on POSIX)
    #[cfg(windows)]
    {
        let verbatim = format!(
            r"\\?\{}",
            strip_windows_verbatim_prefix(&existing).display()
        );
        let resolved_verb = resolve_workspace_path(ws, &verbatim).unwrap();
        assert!(!resolved_verb.to_string_lossy().starts_with(r"\\?\"));

        // Other drive escape
        assert!(resolve_workspace_path(ws, r"Z:\outside\secret.txt").is_err());
        // Rooted POSIX-style escape on Windows
        assert!(resolve_workspace_path(ws, "/etc/passwd").is_err());
    }

    #[cfg(not(windows))]
    {
        assert!(resolve_workspace_path(ws, "/etc/passwd").is_err());
    }

    // Escape via ..
    assert!(resolve_workspace_path(ws, "../outside.txt").is_err());
    let abs_escape = ws
        .join("..")
        .join("outside.txt")
        .to_string_lossy()
        .to_string();
    assert!(resolve_workspace_path(ws, &abs_escape).is_err());
}

#[test]
fn grep_search_v2_filters_glob_case_ignored_dirs_and_truncates() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(ws.join(".fero")).unwrap();
    std::fs::create_dir_all(ws.join(".agent")).unwrap();
    std::fs::create_dir_all(ws.join("target/debug")).unwrap();

    std::fs::write(
        ws.join("src/lib.rs"),
        "pub fn HelloWorld() {}\nlet x = 1;\nhello_world();\n",
    )
    .unwrap();
    std::fs::write(ws.join("src/notes.txt"), "HelloWorld in text\n").unwrap();
    std::fs::write(ws.join("node_modules/pkg/index.js"), "HelloWorld\n").unwrap();
    std::fs::write(ws.join(".fero/state.json"), "HelloWorld\n").unwrap();
    std::fs::write(ws.join(".agent/memo.md"), "HelloWorld\n").unwrap();
    std::fs::write(ws.join("target/debug/out.rs"), "HelloWorld\n").unwrap();

    // Case-insensitive + glob *.rs skips ignored dirs and .txt
    let out = grep_search_v2(ws, "hello_?world", Some("src"), Some("*.rs"), 10, true).unwrap();
    assert!(out.ok);
    assert_eq!(out.value["total"], 2);
    assert_eq!(out.value["truncated"], false);
    let matches = out.value["matches"].as_array().unwrap();
    assert_eq!(matches[0]["file"], "src/lib.rs");
    assert_eq!(matches[0]["line"], 1);
    assert!(matches[0]["text"].as_str().unwrap().contains("HelloWorld"));

    // Truncation when max_results = 1
    let trunc = grep_search_v2(ws, "hello_?world", None, None, 1, true).unwrap();
    assert!(trunc.ok);
    assert_eq!(trunc.value["total"], 1);
    assert_eq!(trunc.value["truncated"], true);

    // Ignored dirs are never returned even when searching whole workspace
    let all = grep_search_v2(ws, "HelloWorld", None, None, 50, false).unwrap();
    assert_eq!(all.value["total"], 2); // src/lib.rs + src/notes.txt only
    assert_eq!(all.value["truncated"], false);
}

#[test]
fn glob_files_discovers_matches_and_skips_ignored_dirs() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join("src/api")).unwrap();
    std::fs::create_dir_all(ws.join("node_modules/lib")).unwrap();
    std::fs::create_dir_all(ws.join("target/build")).unwrap();
    std::fs::create_dir_all(ws.join(".git/objects")).unwrap();

    std::fs::write(ws.join("src/main.rs"), "fn main() {}").unwrap();
    std::fs::write(ws.join("src/api/routes.rs"), "pub fn r() {}").unwrap();
    std::fs::write(ws.join("src/readme.md"), "# hi").unwrap();
    std::fs::write(ws.join("node_modules/lib/a.rs"), "// ignored").unwrap();
    std::fs::write(ws.join("target/build/b.rs"), "// ignored").unwrap();
    std::fs::write(ws.join(".git/objects/c.rs"), "// ignored").unwrap();

    let out = glob_files(ws, "*.rs", None, 20).unwrap();
    assert!(out.ok);
    assert_eq!(out.value["total"], 2);
    assert_eq!(out.value["truncated"], false);
    let files: Vec<&str> = out.value["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(files, vec!["src/api/routes.rs", "src/main.rs"]);

    // Truncation check
    let trunc = glob_files(ws, "**/*.rs", Some("src"), 1).unwrap();
    assert!(trunc.ok);
    assert_eq!(trunc.value["total"], 1);
    assert_eq!(trunc.value["truncated"], true);
}

#[test]
fn delete_file_removes_file_and_rejects_dirs_and_escapes() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join("subdir")).unwrap();
    let target = ws.join("subdir/temp.txt");
    std::fs::write(&target, "bye").unwrap();

    // Rejects directory
    assert!(delete_file(ws, "subdir").is_err());

    // Rejects workspace escape
    let escape_err = delete_file(ws, "../outside.txt").unwrap_err();
    assert!(matches!(escape_err, CoreError::PermissionDenied(_)));

    // Deletes valid workspace file
    let out = delete_file(ws, "subdir/temp.txt").unwrap();
    assert!(out.ok);
    assert_eq!(out.value["ok"], true);
    assert_eq!(out.value["deleted"], "subdir/temp.txt");
    assert!(!target.exists());
}

#[tokio::test]
async fn http_probe_local_axum_get_post_and_blocks_external() {
    use axum::{
        http::{header, HeaderMap, StatusCode},
        routing::{get, post},
        Router,
    };

    // External host blocked when allow_external = false
    let ext_err = http_probe("GET", "https://example.com/health", None, None, 2000, false)
        .await
        .unwrap_err();
    assert!(matches!(ext_err, CoreError::PermissionDenied(_)));

    // Spin up ephemeral local axum server
    let app = Router::new()
        .route(
            "/ping",
            get(|| async {
                let mut headers = HeaderMap::new();
                headers.insert(
                    header::SET_COOKIE,
                    header::HeaderValue::from_static("sid=abc123; HttpOnly"),
                );
                (StatusCode::OK, headers, "pong-ok")
            }),
        )
        .route(
            "/echo",
            post(|headers: HeaderMap, body: String| async move {
                let custom = headers
                    .get("x-test")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("none");
                (StatusCode::CREATED, format!("{custom}:{body}"))
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // GET /ping
    let get_res = http_probe(
        "GET",
        &format!("http://127.0.0.1:{}/ping", addr.port()),
        None,
        None,
        5000,
        false,
    )
    .await
    .unwrap();
    assert!(get_res.ok);
    assert_eq!(get_res.value["status"], 200);
    assert_eq!(get_res.value["ok"], true);
    assert_eq!(get_res.value["body_snippet"], "pong-ok");
    let cookies = get_res.value["set_cookie"].as_array().unwrap();
    assert_eq!(cookies.len(), 1);
    assert!(cookies[0].as_str().unwrap().contains("sid=abc123"));

    // POST /echo with header + body
    let mut req_headers = serde_json::Map::new();
    req_headers.insert("x-test".into(), Value::String("fero".into()));
    let post_res = http_probe(
        "POST",
        &format!("http://localhost:{}/echo", addr.port()),
        Some(&req_headers),
        Some("hello-body"),
        5000,
        false,
    )
    .await
    .unwrap();
    assert!(post_res.ok);
    assert_eq!(post_res.value["status"], 201);
    assert_eq!(post_res.value["body_snippet"], "fero:hello-body");

    server.abort();
}

#[tokio::test]
async fn wait_for_port_detects_ephemeral_listener() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accept_task = tokio::spawn(async move {
        let _ = listener.accept().await;
    });

    let out = wait_for_port("127.0.0.1", port, 3).await.unwrap();
    assert!(out.ok);
    assert_eq!(out.value["ok"], true);
    assert_eq!(out.value["host"], "127.0.0.1");
    assert_eq!(out.value["port"], port);

    accept_task.abort();
}

#[tokio::test]
async fn sleep_ms_sleeps_and_reports_clamped_ms() {
    let out = sleep_ms(25).await.unwrap();
    assert!(out.ok);
    assert_eq!(out.value["ok"], true);
    assert_eq!(out.value["slept_ms"], 25);
}
