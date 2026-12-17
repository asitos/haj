use super::{App, centered_rect};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, LineGauge, Paragraph},
};

fn clamped_modal(area: Rect, width_pct: u16, height_pct: u16, min_w: u16, min_h: u16) -> Rect {
    let base = centered_rect(width_pct, height_pct, area);
    let w = base.width.max(min_w).min(area.width);
    let h = base.height.max(min_h).min(area.height);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

fn pulse_bar_spans(
    width: usize,
    time_ms: u128,
    accent: Color,
    secondary: Color,
    muted: Color,
) -> Line<'static> {
    let w = width.max(6);
    let head = ((time_ms / 55) % w as u128) as usize;
    let tail_len = 5usize.min(w);
    let mut spans = Vec::with_capacity(w);
    for col in 0..w {
        let dist = (head + w - col) % w;
        if dist == 0 {
            spans.push(Span::styled(
                "█",
                Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ));
        } else if dist < tail_len {
            let sym = if dist == 1 { "▓" } else { "━" };
            let fg = if dist <= 2 { accent } else { secondary };
            spans.push(Span::styled(sym, Style::default().fg(fg)));
        } else {
            spans.push(Span::styled("┄", Style::default().fg(muted)));
        }
    }
    Line::from(spans)
}

fn push_wrapped_log_lines<'a>(out: &mut Vec<Line<'a>>, app: &App, log: &'a str, max_width: usize) {
    let t = &app.theme;
    let trimmed = log.trim_start();
    let style = if app.tx_failed
        || trimmed.starts_with("error:")
        || trimmed.starts_with("E:")
        || trimmed.starts_with("✗")
        || trimmed.contains("failed")
    {
        Style::default().fg(t.error)
    } else if trimmed.starts_with("warning:") || trimmed.starts_with("W:") {
        Style::default().fg(t.warning)
    } else if trimmed.starts_with("✓")
        || trimmed.starts_with("Setting up ")
        || trimmed.starts_with("installed ")
        || trimmed.contains("completed")
    {
        Style::default().fg(t.success)
    } else if trimmed.starts_with("::")
        || trimmed.starts_with("==>")
        || trimmed.starts_with("Get:")
        || trimmed.starts_with("Unpacking ")
        || trimmed.starts_with("Reading ")
    {
        Style::default().fg(t.accent)
    } else {
        Style::default().fg(t.muted)
    };

    let text_w = max_width.saturating_sub(3).max(8);
    let mut rest = log;
    loop {
        let mut split_idx = rest.len();
        for (count, (byte_idx, _)) in rest.char_indices().enumerate() {
            if count == text_w {
                split_idx = byte_idx;
                break;
            }
        }
        let (chunk, tail) = rest.split_at(split_idx);
        out.push(Line::from(vec![
            Span::styled(" │ ", Style::default().fg(t.muted)),
            Span::styled(chunk, style),
        ]));
        if tail.is_empty() {
            break;
        }
        rest = tail;
    }
}

pub fn render_popup(f: &mut Frame, app: &App) {
    if !app.is_installing {
        return;
    }

    let t = &app.theme;
    let area = clamped_modal(f.area(), 64, 52, 54, 14);
    f.render_widget(Clear, area);

    let is_complete = !app.tx_failed
        && (app.current_action == "changes complete"
            || (app.progress == 100 && app.current_action == "system clean"));

    let (title_text, status_pill, border_color, bottom_hint) = if app.tx_failed {
        (
            " ✗ transaction failed ",
            " FAILED ",
            t.error,
            " [esc / enter / q] close ",
        )
    } else if is_complete {
        (
            " ✓ transaction complete ",
            " DONE ",
            t.success,
            " finishing up... ",
        )
    } else {
        (
            " ◈ live transaction ",
            " LIVE ",
            t.accent,
            " [q / ctrl+c] abort ",
        )
    };

    let block = Block::default()
        .title(Line::from(Span::styled(
            title_text,
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        )))
        .title_bottom(
            Line::from(Span::styled(bottom_hint, Style::default().fg(t.muted)))
                .alignment(Alignment::Right),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));

    let inner_area = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(2)
        .vertical_margin(1)
        .constraints([
            Constraint::Length(1), // action + badge
            Constraint::Length(1), // progress bar
            Constraint::Length(1), // divider
            Constraint::Min(0),    // tailed logs
        ])
        .split(inner_area);

    let time_ms = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let spinner_chars = crate::ui::SHARK_FRAMES;
    let spinner_idx = ((time_ms / 120) % spinner_chars.len() as u128) as usize;
    let lead_glyph = if app.tx_failed {
        "✗"
    } else if is_complete {
        "✓"
    } else {
        spinner_chars[spinner_idx]
    };

    let right_badge = if app.tx_failed || is_complete {
        status_pill.to_string()
    } else if app.progress > 0 {
        format!(" {:>3}% ", app.progress)
    } else {
        status_pill.to_string()
    };

    let badge_width = right_badge.chars().count() as u16;
    let header_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(badge_width)])
        .split(chunks[0]);

    let action_text = Paragraph::new(Line::from(vec![
        Span::styled(
            lead_glyph,
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            &app.current_action,
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
    ]));
    f.render_widget(action_text, header_cols[0]);

    let badge = Paragraph::new(Span::styled(
        right_badge,
        Style::default()
            .fg(Color::Black)
            .bg(border_color)
            .add_modifier(Modifier::BOLD),
    ));
    f.render_widget(badge, header_cols[1]);

    if app.tx_failed {
        let err_bar = Paragraph::new(Line::from(Span::styled(
            "command exited with errors — inspect log output below",
            Style::default().fg(t.error),
        )));
        f.render_widget(err_bar, chunks[1]);
    } else if app.progress == 0 {
        let pulse = pulse_bar_spans(
            chunks[1].width as usize,
            time_ms,
            t.accent,
            t.secondary,
            t.muted,
        );
        f.render_widget(Paragraph::new(pulse), chunks[1]);
    } else {
        let ratio = f64::from(app.progress).clamp(0.0, 100.0) / 100.0;
        let gauge = LineGauge::default()
            .filled_style(
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            )
            .filled_symbol("━")
            .unfilled_symbol("─")
            .ratio(ratio);
        f.render_widget(gauge, chunks[1]);
    }

    let div_w = chunks[2].width as usize;
    let label = " output ";
    let side = div_w.saturating_sub(label.len()) / 2;
    let divider = Line::from(vec![
        Span::styled("─".repeat(side), Style::default().fg(t.muted)),
        Span::styled(label, Style::default().fg(t.heading)),
        Span::styled(
            "─".repeat(div_w.saturating_sub(side + label.len())),
            Style::default().fg(t.muted),
        ),
    ]);
    f.render_widget(Paragraph::new(divider), chunks[2]);

    let log_width = chunks[3].width as usize;
    let log_lines: Vec<Line> = if app.transaction_logs.is_empty() {
        vec![Line::from(Span::styled(
            " │ waiting for package manager output...",
            Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
        ))]
    } else {
        let mut out = Vec::with_capacity(app.transaction_logs.len());
        for log in &app.transaction_logs {
            push_wrapped_log_lines(&mut out, app, log, log_width);
        }
        out
    };

    let visible_rows = chunks[3].height as usize;
    let scroll_y = log_lines.len().saturating_sub(visible_rows) as u16;
    let logs_paragraph = Paragraph::new(log_lines)
        .scroll((scroll_y, 0))
        .block(Block::default().borders(Borders::NONE));

    f.render_widget(logs_paragraph, chunks[3]);
}

pub fn render_confirm_popup(f: &mut Frame, app: &App) {
    if !app.show_prompt {
        return;
    }

    let t = &app.theme;
    let action_color = if app.prompt_type == "install" {
        t.success
    } else {
        t.error
    };

    let preview_limit = 5usize;
    let shown = app.prompt_targets.len().min(preview_limit);
    let has_more = app.prompt_targets.len() > preview_limit;
    let desired_h = (8 + shown + usize::from(has_more)) as u16;
    let mut area = clamped_modal(f.area(), 48, 36, 42, 10);
    area.height = desired_h.max(10).min(f.area().height);
    area.y = f.area().y + f.area().height.saturating_sub(area.height) / 2;

    f.render_widget(Clear, area);

    let title = format!(" confirm {} ", app.prompt_type);
    let block = Block::default()
        .title(Line::from(Span::styled(
            title,
            Style::default()
                .fg(action_color)
                .add_modifier(Modifier::BOLD),
        )))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(action_color));

    let mut text = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled(
                format!("proceed to {} ", app.prompt_type),
                Style::default().fg(t.text),
            ),
            Span::styled(
                format!("{}", app.prompt_targets.len()),
                Style::default()
                    .fg(action_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" package(s):", Style::default().fg(t.text)),
        ]),
        Line::from(""),
    ];

    for pkg in app.prompt_targets.iter().take(preview_limit) {
        text.push(Line::from(vec![
            Span::styled("• ", Style::default().fg(action_color)),
            Span::styled(
                pkg,
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
        ]));
    }
    if has_more {
        text.push(Line::from(Span::styled(
            format!("... and {} more", app.prompt_targets.len() - preview_limit),
            Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
        )));
    }

    text.push(Line::from(""));
    text.push(Line::from(vec![
        Span::styled(
            " [y / enter] ",
            Style::default()
                .fg(Color::Black)
                .bg(action_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" confirm   ", Style::default().fg(t.text)),
        Span::styled("[n / esc]", Style::default().fg(t.muted)),
        Span::styled(" cancel", Style::default().fg(t.muted)),
    ]));

    let paragraph = Paragraph::new(text)
        .block(block)
        .alignment(Alignment::Center);

    f.render_widget(paragraph, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    fn buf_text(buf: &Buffer) -> String {
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push(buf[(x, y)].symbol().chars().next().unwrap_or(' '));
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn test_transaction_and_confirm_modals_render_cleanly() {
        let mut app = App::new("apt", false);
        app.show_prompt = true;
        app.prompt_type = "install".into();
        app.prompt_targets = vec!["htop".into(), "tree".into()];

        let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
        term.draw(|f| render_confirm_popup(f, &app)).unwrap();
        let confirm_out = buf_text(term.backend().buffer());
        assert!(confirm_out.contains("confirm install"));
        assert!(confirm_out.contains("htop"));
        assert!(confirm_out.contains("[y / enter]"));

        app.show_prompt = false;
        app.is_installing = true;
        app.current_action = "installing packages...".into();
        app.progress = 42;
        app.transaction_logs = vec![
            "Get:1 http://archive.ubuntu.com noble/universe amd64 htop".into(),
            "Setting up htop (3.3.0-4build1) ...".into(),
        ];
        term.draw(|f| render_popup(f, &app)).unwrap();
        let live_out = buf_text(term.backend().buffer());
        assert!(live_out.contains("live transaction"));
        assert!(live_out.contains("42%"));
        assert!(live_out.contains("Setting up htop"));
    }
}
