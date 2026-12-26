//! OLED-dark minimal Ratatui layout and widgets.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

use crate::ui::{App, StreamItem, ToolCallStatus};

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Render the full interactive Fero TUI frame.
pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();

    // OLED-dark full background
    frame.render_widget(
        Block::default().style(Style::default().bg(Color::Black)),
        area,
    );

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header strip
            Constraint::Min(8),    // Main conversation stream
            Constraint::Length(1), // Status strip
            Constraint::Length(3), // Input bar
        ])
        .split(area);

    render_header(frame, app, chunks[0]);
    render_stream(frame, app, chunks[1]);
    render_status_strip(frame, app, chunks[2]);
    render_input_bar(frame, app, chunks[3]);

    if let Some(ref modal) = app.modal {
        crate::ui::modal::render_modal(frame, modal);
    } else if let Some(ref picker) = app.model_picker {
        crate::ui::modal::render_model_picker(frame, picker);
    }
}

fn render_header(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let profile_upper = app.profile.to_uppercase();
    let profile_color = match app.profile.as_str() {
        "safe" => Color::Green,
        "dev" => Color::Yellow,
        "turbo" => Color::Red,
        _ => Color::Cyan,
    };

    let conn_span = if app.connected {
        Span::styled(" ● ", Style::default().fg(Color::Green))
    } else {
        Span::styled(" ○ ", Style::default().fg(Color::Red))
    };

    let think_pill = match app.think_level.as_str() {
        "low" => ("LOW", Color::Cyan),
        "medium" => ("MED", Color::Yellow),
        "high" => ("HIGH", Color::Magenta),
        _ => ("OFF", Color::DarkGray),
    };

    let line = Line::from(vec![
        Span::styled(
            " FERO ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", app.project_name),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("│ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("{}/{}", app.provider, app.model),
            Style::default().fg(Color::Gray),
        ),
        Span::styled(" │ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("[THINK: {}]", think_pill.0),
            Style::default()
                .fg(think_pill.1)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" │ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("[{profile_upper}]"),
            Style::default()
                .fg(profile_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" │ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("caps: {}", app.capability_count),
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(" │ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("tok: {}/{}", app.tokens_used, app.max_tokens),
            Style::default().fg(Color::DarkGray),
        ),
        conn_span,
    ]);

    let header = Paragraph::new(line).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray))
            .style(Style::default().bg(Color::Black)),
    );
    frame.render_widget(header, area);
}

fn render_stream(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let mut lines: Vec<Line> = Vec::new();
    let spinner = SPINNER_FRAMES[app.spinner_tick % SPINNER_FRAMES.len()];

    for item in &app.items {
        match item {
            StreamItem::UserMessage { text } => {
                lines.push(Line::from(vec![
                    Span::styled(
                        "YOU ",
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("› ", Style::default().fg(Color::DarkGray)),
                    Span::styled(text.as_str(), Style::default().fg(Color::White)),
                ]));
                lines.push(Line::from(""));
            }
            StreamItem::AssistantMessage {
                text,
                reasoning,
                streaming,
            } => {
                let header_label = if *streaming {
                    format!("FERO {spinner}")
                } else {
                    "FERO".to_string()
                };
                lines.push(Line::from(Span::styled(
                    header_label,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )));

                if !reasoning.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "  ▸ Reasoning",
                        Style::default()
                            .fg(Color::DarkGray)
                            .add_modifier(Modifier::ITALIC),
                    )));
                    for r_line in reasoning.lines().take(6) {
                        lines.push(Line::from(Span::styled(
                            format!("    {r_line}"),
                            Style::default()
                                .fg(Color::DarkGray)
                                .add_modifier(Modifier::ITALIC),
                        )));
                    }
                }

                let mut in_code_block = false;
                for raw_line in text.lines() {
                    if raw_line.trim_start().starts_with("```") {
                        in_code_block = !in_code_block;
                        lines.push(Line::from(Span::styled(
                            format!("  {raw_line}"),
                            Style::default().fg(Color::DarkGray),
                        )));
                    } else if in_code_block {
                        lines.push(Line::from(Span::styled(
                            format!("  {raw_line}"),
                            Style::default().fg(Color::LightCyan),
                        )));
                    } else {
                        lines.push(Line::from(Span::styled(
                            format!("  {raw_line}"),
                            Style::default().fg(Color::Gray),
                        )));
                    }
                }
                lines.push(Line::from(""));
            }
            StreamItem::SystemNotice { level, text } => {
                let color = match level.as_str() {
                    "warn" | "error" => Color::Yellow,
                    _ => Color::DarkGray,
                };
                for line in text.lines() {
                    lines.push(Line::from(Span::styled(
                        format!("  · {line}"),
                        Style::default().fg(color),
                    )));
                }
                lines.push(Line::from(""));
            }
            StreamItem::ToolCall {
                tool,
                args_preview,
                status,
                duration_ms,
                error,
                ..
            } => {
                let (badge, badge_color) = match status {
                    ToolCallStatus::Running => (format!("{spinner} RUN"), Color::Cyan),
                    ToolCallStatus::Ok => {
                        (format!("OK ({}ms)", duration_ms.unwrap_or(0)), Color::Green)
                    }
                    ToolCallStatus::Denied => ("DENIED".to_string(), Color::Yellow),
                    ToolCallStatus::Err => ("ERR".to_string(), Color::Red),
                };

                let mut spans = vec![
                    Span::styled("  ┌ ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        tool.as_str(),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("[{badge}]"),
                        Style::default()
                            .fg(badge_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                if !args_preview.is_empty() {
                    spans.push(Span::styled(
                        format!("  {args_preview}"),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                lines.push(Line::from(spans));

                if let Some(err) = error {
                    lines.push(Line::from(vec![
                        Span::styled("  └ ", Style::default().fg(Color::DarkGray)),
                        Span::styled(err.as_str(), Style::default().fg(Color::Red)),
                    ]));
                }
            }
        }
    }

    let title = if app.auto_follow {
        " Stream "
    } else {
        " Stream (scrolled — End to follow) "
    };

    let inner_width = area.width.saturating_sub(2).max(1) as usize;
    let inner_height = area.height.saturating_sub(2) as usize;
    let total_wrapped_rows = wrapped_line_count(&lines, inner_width);
    let max_scroll = total_wrapped_rows.saturating_sub(inner_height) as u16;
    app.last_max_scroll.set(max_scroll);

    let scroll = if app.auto_follow {
        max_scroll
    } else {
        app.scroll_offset.min(max_scroll)
    };

    let viewport = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray))
                .title(Span::styled(title, Style::default().fg(Color::Gray)))
                .style(Style::default().bg(Color::Black)),
        );
    frame.render_widget(viewport, area);
}

fn wrapped_line_count(lines: &[Line<'_>], width: usize) -> usize {
    if width == 0 {
        return lines.len();
    }
    let mut total = 0usize;
    for line in lines {
        let mut col = 0usize;
        let mut rows = 1usize;
        for span in &line.spans {
            for word in span.content.split_inclusive(' ') {
                let w = word.chars().count();
                if w > width {
                    if col > 0 {
                        rows += 1;
                    }
                    rows += (w - 1) / width;
                    col = ((w - 1) % width) + 1;
                } else if col + w > width {
                    rows += 1;
                    col = w;
                } else {
                    col += w;
                }
            }
        }
        total += rows;
    }
    total
}

fn render_status_strip(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let state_color = match app.agent_state {
        fero_protocol::AgentState::Idle | fero_protocol::AgentState::Completed => Color::DarkGray,
        fero_protocol::AgentState::Planning
        | fero_protocol::AgentState::Running
        | fero_protocol::AgentState::Resumed => Color::Cyan,
        fero_protocol::AgentState::WaitingForUser => Color::Yellow,
        fero_protocol::AgentState::Failed | fero_protocol::AgentState::Cancelled => Color::Red,
    };

    let mut spans = vec![
        Span::styled(" state: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            app.agent_state.to_string(),
            Style::default()
                .fg(state_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  │  session: ", Style::default().fg(Color::DarkGray)),
        Span::styled(app.session_short_id(), Style::default().fg(Color::Gray)),
    ];
    if let (Some(ttft), Some(tps)) = (app.last_ttft_ms, app.last_tok_per_sec) {
        spans.push(Span::styled("  │  ", Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(
            format!("TTFT: {ttft}ms · {tps:.1} tok/s"),
            Style::default().fg(Color::Cyan),
        ));
    }
    spans.push(Span::styled(
        "  │  Ctrl+T: think │ /model │ /help",
        Style::default().fg(Color::DarkGray),
    ));

    let line = Line::from(spans);

    let strip = Paragraph::new(line).style(Style::default().bg(Color::Black));
    frame.render_widget(strip, area);
}

fn render_input_bar(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let prompt_prefix = if app.modal.is_some() { " ! " } else { " > " };
    let line = Line::from(vec![
        Span::styled(
            prompt_prefix,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(app.input.as_str(), Style::default().fg(Color::White)),
    ]);

    let input = Paragraph::new(line).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray))
            .title(Span::styled(" Input ", Style::default().fg(Color::Gray)))
            .style(Style::default().bg(Color::Black)),
    );
    frame.render_widget(input, area);

    if app.modal.is_none() {
        let cursor_x = area
            .x
            .saturating_add(1)
            .saturating_add(prompt_prefix.len() as u16)
            .saturating_add(app.cursor as u16)
            .min(area.x + area.width.saturating_sub(2));
        let cursor_y = area.y.saturating_add(1);
        frame.set_cursor_position((cursor_x, cursor_y));
    }
}
