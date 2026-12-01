use super::theme::Theme;
use crate::tui::App;
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

pub fn render(f: &mut Frame, app: &mut App) {
    let t = &app.theme;
    let main_chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints(
            [
                Constraint::Length(1),
                Constraint::Length(6),
                Constraint::Length(6),
                Constraint::Length(6),
                Constraint::Length(3),
                Constraint::Length(1),
            ]
            .as_ref(),
        )
        .split(f.area());

    f.render_widget(
        Paragraph::new(Span::styled(
            "system health & statistics",
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Center),
        main_chunks[0],
    );

    let row1 = split_row(main_chunks[1]);
    let row2 = split_row(main_chunks[2]);
    let row3 = split_row(main_chunks[3]);

    let installed_count = app.package_list.iter().filter(|p| p.is_installed).count();
    let updates_count = app.package_list.iter().filter(|p| p.is_upgradable).count();
    let deps_count = installed_count.saturating_sub(app.explicit_count);
    let total_size_mb: f64 = app
        .package_list
        .iter()
        .filter(|p| p.is_installed)
        .map(|p| p.size_mb)
        .sum();
    let total_size_str = format!("{:.1} gib", total_size_mb / 1024.0);

    let mut health = 100i32;
    health -= app.orphan_count as i32 * 3;
    health -= updates_count as i32;
    let health = health.clamp(0, 100) as u16;
    let health_color = if health > 90 {
        t.success
    } else if health > 70 {
        t.warning
    } else {
        t.error
    };

    let pkg_lines = vec![
        format_stat(t, "installed", &installed_count.to_string(), t.text),
        format_stat(t, "explicit", &app.explicit_count.to_string(), t.text),
        format_stat(t, "dependencies", &deps_count.to_string(), t.text),
        format_stat(
            t,
            "orphans",
            &format!(
                "{} {}",
                app.orphan_count,
                if app.orphan_count == 0 { "✓" } else { "!" }
            ),
            if app.orphan_count == 0 {
                t.success
            } else {
                t.warning
            },
        ),
    ];
    f.render_widget(
        Paragraph::new(pkg_lines).block(create_card(t, " packages ")),
        row1[0],
    );

    let storage_lines = vec![
        format_stat(t, "installed size", &total_size_str, t.text),
        format_stat(t, "cache size", &app.cache_size, t.text),
        format_stat(t, "free space", &app.free_space, t.text),
    ];
    f.render_widget(
        Paragraph::new(storage_lines).block(create_card(t, " storage ")),
        row1[1],
    );

    let updates_lines = vec![
        format_stat(
            t,
            "pending updates",
            &format!(
                "{} {}",
                updates_count,
                if updates_count == 0 { "✓" } else { "⬆" }
            ),
            if updates_count == 0 {
                t.success
            } else {
                t.warning
            },
        ),
        format_stat(t, "last sync", &app.last_sync, t.text),
        format_stat(
            t,
            &format!("{} db", app.backend_name),
            "healthy ✓",
            t.success,
        ),
    ];
    f.render_widget(
        Paragraph::new(updates_lines).block(create_card(t, " updates ")),
        row2[0],
    );

    let sys_lines = vec![
        format_stat(t, "kernel", &app.kernel, t.text),
        format_stat(t, "uptime", &app.uptime, t.text),
    ];
    f.render_widget(
        Paragraph::new(sys_lines).block(create_card(t, " system ")),
        row2[1],
    );

    let exp_pct = if installed_count > 0 {
        (app.explicit_count as f64 / installed_count as f64) * 100.0
    } else {
        0.0
    };
    let dist_lines = vec![
        Line::from(vec![Span::styled(
            format!("{:<15}", "system health"),
            Style::default().fg(t.heading),
        )]),
        Line::from(vec![
            Span::styled(
                draw_bar(f64::from(health), 20),
                Style::default().fg(health_color),
            ),
            Span::styled(format!(" {health}%"), Style::default().fg(t.text)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                format!("{:<15}", "explicit"),
                Style::default().fg(t.heading),
            ),
            Span::styled(
                format!(" ({})", app.explicit_count),
                Style::default().fg(t.text),
            ),
        ]),
        Line::from(vec![
            Span::styled(draw_bar(exp_pct, 20), Style::default().fg(t.accent)),
            Span::styled(format!(" {exp_pct:.0}%"), Style::default().fg(t.text)),
        ]),
    ];
    f.render_widget(
        Paragraph::new(dist_lines).block(create_card(t, " diagnostics ")),
        row3[0],
    );

    let mut sorted_pkgs = app
        .package_list
        .iter()
        .filter(|p| p.is_installed)
        .collect::<Vec<_>>();
    sorted_pkgs.sort_by(|a, b| {
        b.size_mb
            .partial_cmp(&a.size_mb)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut top_pkgs = Vec::new();
    for pkg in sorted_pkgs.iter().take(4) {
        top_pkgs.push(format_stat(
            t,
            &pkg.name,
            &format!("{:.0} mb", pkg.size_mb),
            t.text,
        ));
    }
    f.render_widget(
        Paragraph::new(top_pkgs).block(create_card(t, " largest packages ")),
        row3[1],
    );

    // Status Banner
    let status_msg = if app.orphan_count > 0 {
        Span::styled(
            format!(" ! {} orphan packages can be removed.", app.orphan_count),
            Style::default().fg(t.warning),
        )
    } else if updates_count > 0 {
        Span::styled(
            format!(" ⬆ {updates_count} packages can be upgraded."),
            Style::default().fg(t.accent),
        )
    } else {
        Span::styled(
            " :3c nothing needs attention.",
            Style::default().fg(t.success),
        )
    };

    let status_block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(t.muted));
    f.render_widget(
        Paragraph::new(status_msg)
            .block(status_block)
            .alignment(Alignment::Left),
        main_chunks[4],
    );

    // Contextual Footer
    let footer_text = format!(
        " r refresh • h history • ? help • esc back     last refreshed: {}",
        app.last_refreshed
    );
    f.render_widget(
        Paragraph::new(Span::styled(footer_text, Style::default().fg(t.muted)))
            .alignment(Alignment::Center),
        main_chunks[5],
    );
}

fn split_row(area: Rect) -> std::rc::Rc<[Rect]> {
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)].as_ref())
        .split(area)
}

fn create_card(theme: &Theme, title: &str) -> Block<'static> {
    Block::default()
        .title(Span::styled(
            title.to_string(),
            Style::default().fg(theme.accent),
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.muted))
}

fn format_stat(theme: &Theme, label: &str, value: &str, val_color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {label:<18}"), Style::default().fg(theme.heading)),
        Span::styled(
            format!("{value:>14}"),
            Style::default().fg(val_color).add_modifier(Modifier::BOLD),
        ),
    ])
}

fn draw_bar(pct: f64, width: usize) -> String {
    let filled = ((pct / 100.0) * width as f64).round() as usize;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}
