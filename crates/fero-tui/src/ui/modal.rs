//! Interactive HITL modal for `PermissionApproval` and `ClarificationQuestion`.

use fero_protocol::InputKind;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};

use crate::ui::{ModalState, ModelPickerState};

/// Render the active HITL modal centered over the viewport.
pub fn render_modal(frame: &mut Frame, modal: &ModalState) {
    let area = frame.area();
    let popup = centered_rect(68, 42, area);
    frame.render_widget(Clear, popup);

    let origin_badge = modal.request.origin_agent_id.as_deref().map(|_| {
        let role = modal.request.origin_role.as_deref().unwrap_or("subagent");
        let prov = modal.request.origin_provider.as_deref().unwrap_or("?");
        let model = modal.request.origin_model.as_deref().unwrap_or("?");
        format!("[{role} · {prov}/{model}]")
    });

    match &modal.request.kind {
        InputKind::PermissionApproval {
            action,
            target,
            rationale,
        } => {
            let title = match &origin_badge {
                Some(b) => format!(" Permission Approval Required {b} "),
                None => " Permission Approval Required ".to_string(),
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow))
                .title(Span::styled(
                    title,
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ))
                .style(Style::default().bg(Color::Black));

            let lines = vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled("  Action:    ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        action.as_str(),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("  Target:    ", Style::default().fg(Color::DarkGray)),
                    Span::styled(target.as_str(), Style::default().fg(Color::White)),
                ]),
                Line::from(vec![
                    Span::styled("  Rationale: ", Style::default().fg(Color::DarkGray)),
                    Span::styled(rationale.as_str(), Style::default().fg(Color::Gray)),
                ]),
                Line::from(""),
                if modal.deny_feedback_mode {
                    Line::from(vec![
                        Span::styled("  Deny note: ", Style::default().fg(Color::Red)),
                        Span::styled(modal.freeform.as_str(), Style::default().fg(Color::White)),
                        Span::styled("▌", Style::default().fg(Color::Red)),
                    ])
                } else {
                    Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            "[y]",
                            Style::default()
                                .fg(Color::Green)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" Once  ", Style::default().fg(Color::White)),
                        Span::styled(
                            "[a]",
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" Session  ", Style::default().fg(Color::White)),
                        Span::styled(
                            "[p]",
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" Always  ", Style::default().fg(Color::White)),
                        Span::styled(
                            "[n]",
                            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" Deny  ", Style::default().fg(Color::White)),
                        Span::styled(
                            "[f]",
                            Style::default()
                                .fg(Color::Magenta)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" Deny+Note", Style::default().fg(Color::White)),
                    ])
                },
            ];

            let paragraph = Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(block)
                .alignment(Alignment::Left);
            frame.render_widget(paragraph, popup);
        }

        InputKind::ClarificationQuestion {
            prompt,
            options,
            allow_freeform,
        } => {
            let title = match &origin_badge {
                Some(b) => format!(" Agent Question {b} "),
                None => " Agent Question ".to_string(),
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(Span::styled(
                    title,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ))
                .style(Style::default().bg(Color::Black));

            let mut lines = vec![
                Line::from(""),
                Line::from(Span::styled(
                    format!("  {prompt}"),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];

            for (idx, opt) in options.iter().enumerate() {
                let selected = idx == modal.selected_idx && modal.freeform.is_empty();
                let prefix = if selected { "  ▸ " } else { "    " };
                let style = if selected {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                lines.push(Line::from(Span::styled(
                    format!("{prefix}[{}] {opt}", idx + 1),
                    style,
                )));
            }

            if *allow_freeform {
                lines.push(Line::from(""));
                lines.push(Line::from(vec![
                    Span::styled("  Answer: ", Style::default().fg(Color::Cyan)),
                    Span::styled(modal.freeform.as_str(), Style::default().fg(Color::White)),
                    Span::styled("▌", Style::default().fg(Color::Cyan)),
                ]));
            }

            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  Up/Down or 1-9 to choose · Enter to submit",
                Style::default().fg(Color::DarkGray),
            )));

            let paragraph = Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(block)
                .alignment(Alignment::Left);
            frame.render_widget(paragraph, popup);
        }
    }
}

/// Render the searchable `/model` picker modal centered over the viewport.
pub fn render_model_picker(frame: &mut Frame, picker: &ModelPickerState) {
    let area = frame.area();
    let popup = centered_rect(72, 56, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(Span::styled(
            " Model & Provider Picker ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(Color::Black));

    let mut lines = vec![
        Line::from(vec![
            Span::styled("  Search: ", Style::default().fg(Color::Cyan)),
            Span::styled(picker.query.as_str(), Style::default().fg(Color::White)),
            Span::styled("▌", Style::default().fg(Color::Cyan)),
        ]),
        Line::from(""),
    ];

    let filtered = picker.filtered();
    if filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No matching providers/models.",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for (idx, item) in filtered.iter().enumerate() {
            let selected = idx == picker.selected_idx;
            let marker = if item.active { "●" } else { "○" };
            let key_badge = if item.has_api_key { "READY" } else { "NO KEY" };
            let ctx = item
                .context_window
                .map(|c| format!(" {}k", c / 1000))
                .unwrap_or_default();
            let row = format!(
                "  {} {}/{}  [{}]{}  ({})",
                marker, item.provider, item.model, item.kind, ctx, key_badge
            );
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else if item.active {
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            lines.push(Line::from(Span::styled(row, style)));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  Type to filter · Up/Down to select · Enter to switch · Esc to close",
        Style::default().fg(Color::DarkGray),
    )));

    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(block)
        .alignment(Alignment::Left);
    frame.render_widget(paragraph, popup);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}
