//! Interactive Ratatui terminal lifecycle and main event loop.

use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use fero_protocol::InputRequest;
use ratatui::{backend::CrosstermBackend, Terminal};
use serde_json::Value;

use fero_tui::client::{FeroClient, FeroSessionClient};
use fero_tui::ui::App;

use crate::input::handle_key_event;

pub async fn run_tui(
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
