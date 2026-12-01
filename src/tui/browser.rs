use super::{App, InputMode};
use crate::tui::{BrowserCache, BrowserTab};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Tabs},
};

pub fn render(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints(
            [
                Constraint::Length(4),
                Constraint::Min(0),
                Constraint::Length(1),
            ]
            .as_ref(),
        )
        .split(f.area());

    render_header(f, app, chunks[0]);

    let body_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(35), Constraint::Percentage(65)].as_ref())
        .split(chunks[1]);

    render_list(f, app, body_chunks[0]);
    render_details(f, app, body_chunks[1]);
    render_footer(f, app, chunks[2]);
}

fn render_header(f: &mut Frame, app: &mut App, area: Rect) {
    let t = &app.theme;
    let (border_color, cursor) = match app.input_mode {
        InputMode::Editing => (t.accent, "█"),
        InputMode::Normal => (t.muted, ""),
    };

    let search_line = Line::from(vec![
        Span::styled(
            " search (/): ",
            Style::default().fg(t.heading).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{}{}", app.search_query, cursor),
            Style::default().fg(t.text),
        ),
    ]);

    let repo_line = Line::from(vec![
        Span::styled(
            " filter: ",
            Style::default().fg(t.heading).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{} (tab)", app.filters[app.filter_idx]),
            Style::default().fg(t.accent),
        ),
    ]);

    let sort_line = Line::from(vec![
        Span::styled(
            " sort:   ",
            Style::default().fg(t.heading).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{} (S)", app.sort_mode),
            Style::default().fg(t.accent),
        ),
    ]);

    let header_block = Paragraph::new(vec![search_line, repo_line, sort_line]).block(
        Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::default().fg(border_color)),
    );

    f.render_widget(header_block, area);
}

fn render_list(f: &mut Frame, app: &mut App, area: Rect) {
    let total = app.filtered_packages.len();
    let visible_rows = area.height.saturating_sub(2) as usize;
    let selected = app.list_state.selected();
    let mut offset = app.list_state.offset();

    if let Some(sel) = selected {
        if sel < offset {
            offset = sel;
        } else if visible_rows > 0 && sel >= offset + visible_rows {
            offset = sel + 1 - visible_rows;
        }
    } else {
        offset = 0;
    }
    let max_offset = total.saturating_sub(visible_rows.max(1));
    offset = offset.min(max_offset);
    *app.list_state.offset_mut() = offset;

    let start = offset.min(total);
    let end = if visible_rows == 0 {
        start
    } else {
        (start + visible_rows).min(total)
    };

    let t = &app.theme;
    let items: Vec<ListItem> = app.filtered_packages[start..end]
        .iter()
        .map(|pkg| {
            let is_queued = app.is_package_selected(&pkg.name);
            let queue_indicator = if is_queued {
                Span::styled(" ■ ", Style::default().fg(t.warning))
            } else {
                Span::raw("   ")
            };

            let status_icon = if pkg.is_upgradable {
                Span::styled(
                    "↑ ",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                )
            } else if pkg.is_installed {
                Span::styled(
                    "✓ ",
                    Style::default().fg(t.success).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("○ ", Style::default().fg(t.muted))
            };

            let repo_color = if pkg.is_external() {
                t.repo_aur
            } else {
                match pkg.repo.as_str() {
                    "core" => t.repo_core,
                    "extra" => t.repo_extra,
                    "multilib" => t.repo_multilib,
                    _ => t.text,
                }
            };

            ListItem::new(Line::from(vec![
                queue_indicator,
                status_icon,
                Span::styled(format!("{:<30}", pkg.name), Style::default().fg(repo_color)),
            ]))
        })
        .collect();

    let mut visible_state = ratatui::widgets::ListState::default()
        .with_selected(selected.map(|s| s.saturating_sub(start)));

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.muted))
                .title(format!(" packages ({}) ", total)),
        )
        .highlight_style(
            Style::default()
                .bg(t.accent)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(">> ");

    f.render_stateful_widget(list, area, &mut visible_state);
}

fn render_details(f: &mut Frame, app: &mut App, area: Rect) {
    let t = &app.theme;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)].as_ref())
        .split(area);

    let tab_titles = vec![
        Line::from(Span::styled("[1] overview", Style::default().fg(t.text))),
        Line::from(Span::styled(
            "[2] dependencies",
            Style::default().fg(t.text),
        )),
        Line::from(Span::styled("[3] files", Style::default().fg(t.text))),
        Line::from(Span::styled("[4] queue", Style::default().fg(t.text))),
    ];

    let tab_idx = match app.browser_tab {
        BrowserTab::Overview => 0,
        BrowserTab::Dependencies => 1,
        BrowserTab::Files => 2,
        BrowserTab::Queue => 3,
    };

    let tabs = Tabs::new(tab_titles)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.muted)),
        )
        .select(tab_idx)
        .highlight_style(Style::default().fg(t.accent).add_modifier(Modifier::BOLD))
        .divider(Span::styled(" | ", Style::default().fg(t.muted)));

    f.render_widget(tabs, chunks[0]);

    if app.browser_tab == BrowserTab::Queue {
        render_queue_tab(f, app, chunks[1]);
        return;
    }

    if let Some(idx) = app.list_state.selected()
        && let Some(pkg) = app.filtered_packages.get(idx)
    {
        if let Some(cache) = app.browser_caches.get(&pkg.name) {
            if cache.loading_info && app.browser_tab != BrowserTab::Files {
                let loading_ui = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "  fetching package metadata...",
                        Style::default().fg(t.accent),
                    )),
                    Line::from("  ██████░░░░░"),
                ])
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.muted)),
                );
                f.render_widget(loading_ui, chunks[1]);
            } else if cache.loading_files && app.browser_tab == BrowserTab::Files {
                let loading_ui = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "  reading file list...",
                        Style::default().fg(t.accent),
                    )),
                    Line::from("  ██████░░░░░"),
                ])
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.muted)),
                );
                f.render_widget(loading_ui, chunks[1]);
            } else {
                match app.browser_tab {
                    BrowserTab::Overview => render_overview_tab(f, app, pkg, cache, chunks[1]),
                    BrowserTab::Dependencies => render_deps_tab(f, app, cache, chunks[1]),
                    BrowserTab::Files => render_files_tab(f, app, cache, chunks[1]),
                    _ => {}
                }
            }
        } else {
            f.render_widget(
                Paragraph::new("waiting for cache...").block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.muted)),
                ),
                chunks[1],
            );
        }
    }
}

fn render_overview_tab(
    f: &mut Frame,
    app: &App,
    pkg: &crate::core::package::PackageModel,
    cache: &BrowserCache,
    area: Rect,
) {
    let t = &app.theme;
    let mut header_spans = vec![
        Span::styled(
            pkg.name.clone(),
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" v{}", pkg.version), Style::default().fg(t.text)),
        Span::styled(
            format!(" [{}]", pkg.repo),
            Style::default().fg(if pkg.is_external() {
                t.repo_aur
            } else {
                t.repo_multilib
            }),
        ),
    ];
    if pkg.is_upgradable {
        header_spans.push(Span::styled(
            " [upgradable]",
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ));
    } else if pkg.is_installed {
        header_spans.push(Span::styled(" [installed]", Style::default().fg(t.success)));
    }
    let mut details = vec![Line::from(header_spans), Line::from("")];

    for line in cache.info.lines() {
        if let Some((key, val)) = line.split_once(':') {
            let key_str = key.trim();
            if key_str == "depends on" || key_str == "optional deps" || key_str == "required by" {
                continue;
            }
            details.push(Line::from(vec![
                Span::styled(format!("{key_str:<18}"), Style::default().fg(t.heading)),
                Span::raw(format!(": {}", val.trim())),
            ]));
        }
    }

    let start = app.browser_scroll as usize;
    let end = (start + area.height.saturating_sub(2) as usize).min(details.len());
    let visible = if start < details.len() {
        details[start..end].to_vec()
    } else {
        vec![]
    };

    f.render_widget(
        Paragraph::new(visible).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.muted)),
        ),
        area,
    );
}

fn render_deps_tab(f: &mut Frame, app: &App, cache: &BrowserCache, area: Rect) {
    let t = &app.theme;
    let mut details = vec![];
    for dep in &cache.dependencies {
        details.push(Line::from(vec![
            Span::styled("  ↳ ", Style::default().fg(t.muted)),
            Span::styled(dep.clone(), Style::default().fg(t.text)),
        ]));
    }

    if details.is_empty() {
        details.push(Line::from(Span::styled(
            "no dependency information available.",
            Style::default().fg(t.muted),
        )));
    }

    let start = app.browser_scroll as usize;
    let end = (start + area.height.saturating_sub(2) as usize).min(details.len());
    let visible = if start < details.len() {
        details[start..end].to_vec()
    } else {
        vec![]
    };

    f.render_widget(
        Paragraph::new(visible).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.muted)),
        ),
        area,
    );
}

fn render_files_tab(f: &mut Frame, app: &App, cache: &BrowserCache, area: Rect) {
    let start = app.browser_scroll as usize;
    let end = (start + area.height.saturating_sub(2) as usize).min(cache.files.len());

    let visible_lines: Vec<Line> = if start < cache.files.len() {
        cache.files[start..end]
            .iter()
            .map(|f| Line::from(Span::raw(f.clone())))
            .collect()
    } else {
        vec![]
    };

    f.render_widget(
        Paragraph::new(visible_lines).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(app.theme.muted)),
        ),
        area,
    );
}

fn render_queue_tab(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let mut lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  install / remove queue",
            Style::default().fg(t.heading).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];

    let selected_count = app.get_selected_count();

    if selected_count == 0 {
        lines.push(Line::from(Span::styled(
            "  queue is empty.",
            Style::default().fg(t.muted),
        )));
    } else {
        use crate::tui::SelectionMode;

        lines.push(Line::from(vec![
            Span::styled("  mode: ", Style::default().fg(t.heading)),
            Span::raw(if app.selection_mode == SelectionMode::AllVisible {
                "all visible"
            } else {
                "explicit"
            }),
        ]));
        lines.push(Line::from(vec![
            Span::styled("  packages: ", Style::default().fg(t.heading)),
            Span::raw(selected_count.to_string()),
        ]));
        lines.push(Line::from(""));

        if app.selection_mode == SelectionMode::AllVisible {
            if app.deselected_packages.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no exceptions.",
                    Style::default().fg(t.muted),
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    "  exceptions:",
                    Style::default().fg(t.heading),
                )));
                for name in app.deselected_packages.iter().take(50) {
                    lines.push(Line::from(vec![
                        Span::styled("  • ", Style::default().fg(t.error)),
                        Span::raw(name.clone()),
                    ]));
                }
                if app.deselected_packages.len() > 50 {
                    lines.push(Line::from(Span::styled(
                        format!("  ... and {} more", app.deselected_packages.len() - 50),
                        Style::default().fg(t.muted),
                    )));
                }
            }
        } else {
            for name in app.selected_packages.iter().take(50) {
                lines.push(Line::from(vec![
                    Span::styled("  ■ ", Style::default().fg(t.warning)),
                    Span::raw(name.clone()),
                ]));
            }
            if app.selected_packages.len() > 50 {
                lines.push(Line::from(Span::styled(
                    format!("  ... and {} more", app.selected_packages.len() - 50),
                    Style::default().fg(t.muted),
                )));
            }
        }
    }

    let start = app.browser_scroll as usize;
    let end = (start + area.height.saturating_sub(2) as usize).min(lines.len());
    let visible = if start < lines.len() {
        lines[start..end].to_vec()
    } else {
        vec![]
    };

    f.render_widget(
        Paragraph::new(visible).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.muted)),
        ),
        area,
    );
}

fn render_footer(f: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let stats = format!(
        " total: {} | queued: {} | updates: {} ",
        app.package_list.len(),
        app.get_selected_count(),
        app.updates_count
    );
    let keys = " /:search • tab:filter • space:queue • i:install • r:remove • R:refresh • ?:help ";
    let layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(70), Constraint::Percentage(30)])
        .split(area);

    f.render_widget(
        Paragraph::new(Span::styled(keys, Style::default().fg(t.muted))).alignment(Alignment::Left),
        layout[0],
    );
    f.render_widget(
        Paragraph::new(Span::styled(stats, Style::default().fg(t.accent)))
            .alignment(Alignment::Right),
        layout[1],
    );
}
