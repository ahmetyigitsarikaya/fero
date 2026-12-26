//! Live E2E test for Fero's Sandboxed Chromium Engine (CDP + Soft Glowing AI Cursor +
//! Click/Type/KeyCombo/Console/Screenshot/Clean Shutdown).

use axum::{routing::get, Router};
use fero_core::browser::discover_chromium_binary;
use serde_json::json;
use tempfile::TempDir;

const TEST_HTML: &str = r#"<!doctype html>
<html lang="tr">
<head><meta charset="utf-8"><title>Fero Sandbox Demo</title></head>
<body style="background:#0b0f17;color:#e2e8f0;font-family:sans-serif;padding:40px">
  <h1>Fero Live Sandbox</h1>
  <input id="note-input" type="text" placeholder="Not yaz..." style="padding:8px;width:260px" />
  <button id="save-btn" style="padding:8px 16px;margin-left:8px">Kaydet</button>
  <div id="status">idle</div>
  <div id="combo-status">none</div>
  <script>
    document.getElementById('save-btn').addEventListener('click', () => {
      const val = document.getElementById('note-input').value;
      document.getElementById('status').textContent = 'saved:' + val;
      console.error('BOOM_TEST_CONSOLE_ERR');
    });
    window.addEventListener('keydown', (e) => {
      if (e.ctrlKey && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        document.getElementById('combo-status').textContent = 'ctrl+k-ok';
      }
    });
  </script>
</body>
</html>"#;

#[tokio::test]
async fn live_sandboxed_chromium_cursor_click_type_combo_console_and_screenshot() {
    if discover_chromium_binary().is_none() {
        eprintln!("Skipping live Chromium E2E test: no local Chrome/Edge/Chromium binary found");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();

    // Serve interactive local test page
    let app = Router::new().route(
        "/",
        get(|| async { ([("content-type", "text/html; charset=utf-8")], TEST_HTML) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}/");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Launch isolated sandboxed Chromium
    let bm = daemon.browser_manager.clone();
    let st = bm.open(Some(&url), true).await.expect("browser_open");
    assert!(st.active);
    assert!(st.url.starts_with(&url));

    // 2. Verify stealth (navigator.webdriver == undefined) & soft AI cursor overlay injected
    let check = bm
        .eval_js("({ webdriver: navigator.webdriver === undefined, hasCursor: Boolean(window.__feroCursor), hasHost: Boolean(document.getElementById('__fero_ai_cursor_host')) })")
        .await
        .expect("eval_js");
    assert_eq!(check["webdriver"], json!(true));
    assert_eq!(check["hasCursor"], json!(true));
    assert_eq!(check["hasHost"], json!(true));

    // 3. Snapshot interactive elements
    let snap = bm.snapshot(40).await.expect("snapshot");
    let elements = snap["elements"].as_array().expect("elements array");
    assert!(
        elements.len() >= 2,
        "expected input and button in snapshot, got: {elements:?}"
    );

    // 4. Type into #note-input and click #save-btn with animated soft AI cursor
    bm.type_text(None, Some("#note-input"), "Merhaba Fero", true, false)
        .await
        .expect("type_text");
    bm.click(None, Some("#save-btn"), None, None, "left", 1)
        .await
        .expect("click");

    // 5. Press keyboard combo Control+K
    bm.press_key("Control+K").await.expect("press_key");

    // 6. Verify DOM mutations from click, type, and Ctrl+K combo
    let dom = bm
        .eval_js("({ status: document.getElementById('status').textContent, combo: document.getElementById('combo-status').textContent })")
        .await
        .expect("eval_js dom check");
    assert_eq!(dom["status"], json!("saved:Merhaba Fero"));
    assert_eq!(dom["combo"], json!("ctrl+k-ok"));

    // 7. Verify console error was captured
    let logs = bm
        .console_and_network(false)
        .await
        .expect("console_and_network");
    let console_entries = logs["console"].as_array().expect("console array");
    assert!(
        console_entries.iter().any(|e| e["text"]
            .as_str()
            .unwrap_or("")
            .contains("BOOM_TEST_CONSOLE_ERR")),
        "expected BOOM_TEST_CONSOLE_ERR in captured console: {console_entries:?}"
    );

    // 8. Capture PNG screenshot and verify PNG header
    let shot = bm.screenshot(false).await.expect("screenshot");
    let shot_path = shot["path"].as_str().expect("screenshot path");
    let png_bytes = std::fs::read(shot_path).expect("read screenshot png");
    assert!(png_bytes.len() > 100);
    assert_eq!(&png_bytes[0..4], b"\x89PNG");

    // 9. Close cleanly
    let closed = bm.close().await.expect("close");
    assert!(!closed.active);
}
