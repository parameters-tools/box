use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap},
};
use std::borrow::Cow;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, FeedEntry, FeedKind, StepStatus};
use crate::commands::matching_commands;

// Claude Code Orange / Terracotta palette (#DA7756 / #EBA07D) + dark neutral frame
const ACCENT: Color = Color::Rgb(218, 119, 86); // Claude Code Terracotta Orange
const ACCENT_SOFT: Color = Color::Rgb(235, 160, 125); // Soft Peach Orange
const TEXT_PRIMARY: Color = Color::Rgb(235, 235, 240);
const TEXT_MUTED: Color = Color::Rgb(135, 138, 150);
const BORDER_DIM: Color = Color::Rgb(72, 75, 88);
const SUCCESS: Color = Color::Rgb(74, 222, 128);
const ERROR: Color = Color::Rgb(248, 113, 113);
const AMBER: Color = Color::Rgb(251, 191, 36);
const CYAN: Color = Color::Rgb(56, 189, 248);
const LAVENDER: Color = Color::Rgb(192, 132, 252);
const BG_PANEL: Color = Color::Rgb(26, 28, 34);
const BG_HIGHLIGHT: Color = Color::Rgb(48, 42, 40);

fn has_modal(app: &App) -> bool {
    app.resume_picker.is_some()
        || app.pending_confirm.is_some()
        || app.show_context_modal
        || app.setup_wizard.is_some()
        || app.containers_modal.is_some()
        || app.k8s_modal.is_some()
}

const BANNER_GRADIENT: [Color; 6] = [
    Color::Rgb(251, 191, 36), // Amber Gold
    Color::Rgb(245, 158, 11), // Warm Amber
    Color::Rgb(235, 136, 60), // Bright Terracotta
    Color::Rgb(218, 119, 86), // Claude Code Terracotta
    Color::Rgb(196, 98, 68),  // Deep Terracotta
    Color::Rgb(168, 78, 52),  // Burnt Sienna
];

const ASCII_BOX: &[&str] = &[
    " ██████╗  ██████╗ ██╗  ██╗",
    " ██╔══██╗██╔═══██╗╚██╗██╔╝",
    " ██████╔╝██║   ██║ ╚███╔╝ ",
    " ██╔══██╗██║   ██║ ██╔██╗ ",
    " ██████╔╝╚██████╔╝██╔╝ ██╗",
    " ╚═════╝  ╚═════╝ ╚═╝  ╚═╝",
];

pub fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let inner_width = area.width.saturating_sub(5).max(1) as usize;
    let wrapped_lines = count_wrapped_lines(&app.input, inner_width).clamp(1, 5) as u16;
    let input_height = wrapped_lines + 2;
    let header_height = if area.height >= 20 { 9 } else { 4 };
    let watch_height = if app.watch_state.is_some() { 1 } else { 0 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_height),
            Constraint::Min(4),
            Constraint::Length(watch_height),
            Constraint::Length(1),
            Constraint::Length(input_height),
        ])
        .split(area);

    render_header(f, chunks[0], app);
    render_feed(f, chunks[1], app);
    if watch_height > 0 {
        render_watch_bar(f, chunks[2], app);
    }
    render_status_bar(f, chunks[3], app);
    render_input_bar(f, chunks[4], app);

    if !has_modal(app) {
        let showed_slash = if app.input.starts_with('/') {
            let ac_matches = matching_commands(&app.input);
            if !ac_matches.is_empty() {
                render_autocomplete(f, chunks[4], &ac_matches, app.autocomplete_idx);
                true
            } else {
                false
            }
        } else {
            false
        };
        if !showed_slash && app.input.contains('@') {
            if let Some((_, files)) = app.matching_at_files() {
                render_at_autocomplete(f, chunks[4], &files, app.autocomplete_idx);
            }
        }
    }

    if let Some(picker) = &app.resume_picker {
        render_resume_picker(f, area, app, picker);
    }

    if let Some(confirm) = &app.pending_confirm {
        render_confirm_modal(f, area, confirm);
    }

    if app.show_context_modal {
        render_context_modal(f, area, app);
    }

    if let Some(wizard) = &app.setup_wizard {
        render_setup_modal(f, area, wizard);
    }

    if let Some(modal) = &mut app.containers_modal {
        render_containers_modal(f, area, modal);
    }

    if let Some(modal) = &app.k8s_modal {
        render_k8s_modal(f, area, modal);
    }

    if let Some(toast) = &app.toast {
        render_toast(f, area, toast);
    }
}

fn render_header(f: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_DIM));

    let inner = block.inner(area);
    f.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();
    if area.height >= 9 {
        for (i, row) in ASCII_BOX.iter().enumerate() {
            let row_color = BANNER_GRADIENT.get(i).copied().unwrap_or(ACCENT);
            let mut spans = vec![Span::styled(
                *row,
                Style::default().fg(row_color).add_modifier(Modifier::BOLD),
            )];
            if i == 1 {
                spans.push(Span::styled(
                    "   Container Deployment Agent",
                    Style::default()
                        .fg(TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ));
            } else if i == 2 {
                spans.push(Span::styled(
                    "   Dockerfile • Build • Smoke Test",
                    Style::default().fg(TEXT_MUTED),
                ));
            } else if i == 4 {
                let mode_color = match app.permission_mode {
                    crate::app::PermissionMode::Auto => SUCCESS,
                    crate::app::PermissionMode::Ask => ACCENT_SOFT,
                    crate::app::PermissionMode::Plan => Color::Rgb(251, 191, 36),
                };
                spans.push(Span::styled(
                    "   Docker: ",
                    Style::default().fg(TEXT_MUTED),
                ));
                spans.push(Span::styled(
                    if app.docker_ok { "connected" } else { "offline" },
                    Style::default().fg(if app.docker_ok { SUCCESS } else { ERROR }),
                ));
                if let Some(k8s) = &app.k8s_status {
                    let is_up = k8s.eq_ignore_ascii_case("running");
                    spans.push(Span::styled("   K8s: ", Style::default().fg(TEXT_MUTED)));
                    spans.push(Span::styled(
                        if is_up { "● running" } else { "○ stopped" },
                        Style::default().fg(if is_up { SUCCESS } else { TEXT_MUTED }),
                    ));
                }
                spans.push(Span::styled("   Mode: ", Style::default().fg(TEXT_MUTED)));
                spans.push(Span::styled(
                    app.permission_mode.label(),
                    Style::default().fg(mode_color).add_modifier(Modifier::BOLD),
                ));
            }
            lines.push(Line::from(spans));
        }
    } else {
        lines.push(Line::from(vec![
            Span::styled(
                " BOX ",
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  Container Deployment Agent",
                Style::default().fg(TEXT_MUTED),
            ),
        ]));
    }

    let model_text = format!(
        "{} ({})",
        app.agent_config.model,
        app.agent_config.provider.label()
    );
    let fixed_w = " Dir: ".width() + "   Model: ".width() + model_text.width();
    let max_dir_w = (inner.width as usize).saturating_sub(fixed_w).max(10);
    let ws_raw = app.workspace.display().to_string();
    let ws_display = tail_to_width(&ws_raw, max_dir_w);

    lines.push(Line::from(vec![
        Span::styled(" Dir: ", Style::default().fg(TEXT_MUTED)),
        Span::styled(
            ws_display,
            Style::default()
                .fg(TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("   Model: ", Style::default().fg(TEXT_MUTED)),
        Span::styled(model_text, Style::default().fg(ACCENT_SOFT)),
    ]));

    f.render_widget(Paragraph::new(Text::from(lines)), inner);
}

fn render_feed_entry(
    entry: &FeedEntry,
    width: u16,
    show_step_logs: bool,
    spinner: &'static str,
    lines: &mut Vec<Line<'static>>,
) {
    let content_w = width.saturating_sub(4).max(10) as usize;
    match entry.kind {
        FeedKind::UserPrompt => {
            lines.push(Line::from(""));
            let mut first = true;
            for text_line in entry.title.lines() {
                let (prefix, p_style) = if first {
                    first = false;
                    (
                        " ❯ ",
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("   ", Style::default())
                };
                push_wrapped_spans_styled(
                    prefix,
                    p_style,
                    "   ",
                    vec![Span::styled(
                        text_line.to_string(),
                        Style::default().fg(TEXT_PRIMARY),
                    )],
                    content_w,
                    lines,
                );
            }
        }
        FeedKind::Info => {
            push_wrapped_spans_styled(
                " ● ",
                Style::default().fg(ACCENT_SOFT),
                "   ",
                vec![Span::styled(
                    entry.title.clone(),
                    Style::default().fg(TEXT_PRIMARY),
                )],
                content_w,
                lines,
            );
        }
        FeedKind::StepTree => {
            let count = entry.steps.len();
            let has_logs = entry.steps.iter().any(|s| s.output.is_some());
            let (mut sub_count, mut plan_count, mut exec_count, mut watch_count) = (0, 0, 0, 0);
            for s in &entry.steps {
                if let Some((_, phase)) = parse_subagent_step(&s.name) {
                    sub_count += 1;
                    match phase {
                        Some("plan") => plan_count += 1,
                        Some("exec") => exec_count += 1,
                        Some("watch") => watch_count += 1,
                        _ => {}
                    }
                }
            }
            let mut header_spans = vec![
                Span::styled(" ● ", Style::default().fg(ACCENT)),
                Span::styled(
                    format!("Steps ({count})"),
                    Style::default()
                        .fg(TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            if sub_count > 0 {
                header_spans.push(Span::styled(
                    format!("  • {sub_count} subagent{}", if sub_count == 1 { "" } else { "s" }),
                    Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
                ));
                let mut parts = Vec::new();
                if plan_count > 0 {
                    parts.push(format!("{plan_count} plan"));
                }
                if exec_count > 0 {
                    parts.push(format!("{exec_count} exec"));
                }
                if watch_count > 0 {
                    parts.push(format!("{watch_count} watch"));
                }
                if !parts.is_empty() {
                    header_spans.push(Span::styled(
                        format!(" ({})", parts.join(" • ")),
                        Style::default().fg(TEXT_MUTED),
                    ));
                }
            }
            if has_logs {
                header_spans.push(Span::styled(
                    if show_step_logs {
                        "  (Ctrl+O collapse logs)"
                    } else {
                        "  (Ctrl+O expand logs)"
                    },
                    Style::default().fg(TEXT_MUTED),
                ));
            }
            lines.push(Line::from(header_spans));

            for (i, step) in entry.steps.iter().enumerate() {
                let is_last = i + 1 == count;
                let branch = if is_last { "   └─ " } else { "   ├─ " };
                let (icon, icon_color) = match step.status {
                    StepStatus::Running => (spinner, ACCENT),
                    StepStatus::Success => ("✓", SUCCESS),
                    StepStatus::Failed => ("✗", ERROR),
                };

                let mut spans = if let Some((role, phase)) = parse_subagent_step(&step.name) {
                    let role_color = subagent_role_color(role);
                    let (phase_label, phase_fg) = match phase {
                        Some("plan") => (" PLAN ", AMBER),
                        Some("exec") => (" EXEC ", SUCCESS),
                        Some("watch") => (" WATCH ", CYAN),
                        _ => (" TASK ", TEXT_MUTED),
                    };
                    let gutter = if step.status == StepStatus::Running {
                        Span::styled("▎", Style::default().fg(role_color).add_modifier(Modifier::BOLD))
                    } else {
                        Span::raw(" ")
                    };
                    let mut s = vec![
                        Span::styled(branch, Style::default().fg(BORDER_DIM)),
                        gutter,
                        Span::styled(
                            format!("{icon} "),
                            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(" {role} "),
                            Style::default()
                                .fg(Color::Black)
                                .bg(role_color)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(" "),
                        Span::styled(
                            phase_label,
                            Style::default()
                                .fg(phase_fg)
                                .bg(BG_HIGHLIGHT)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw("  "),
                    ];
                    if matches!(step.status, StepStatus::Running) && matches!(phase, Some("plan")) {
                        s.push(Span::styled("plan → review → exec  ", Style::default().fg(TEXT_MUTED)));
                    }
                    s
                } else {
                    vec![
                        Span::styled(branch, Style::default().fg(BORDER_DIM)),
                        Span::styled(
                            format!("{icon} "),
                            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("{:<18}", step.name),
                            Style::default()
                                .fg(ACCENT_SOFT)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]
                };
                if !step.detail.is_empty() {
                    spans.push(Span::styled(
                        step.detail.clone(),
                        Style::default().fg(match step.status {
                            StepStatus::Running => TEXT_MUTED,
                            StepStatus::Success => TEXT_PRIMARY,
                            StepStatus::Failed => ERROR,
                        }),
                    ));
                }
                if let Some(secs) = step.duration_secs {
                    spans.push(Span::styled(
                        format!("  ({secs:.1}s)"),
                        Style::default().fg(TEXT_MUTED),
                    ));
                }
                lines.push(Line::from(spans));

                let is_diff = step.name.starts_with("write_");
                let show_output = step.output.is_some()
                    && (show_step_logs || is_diff || step.status == StepStatus::Failed);
                if show_output {
                    if let Some(out) = &step.output {
                        let cont = if is_last { "      " } else { "   │  " };
                        let mut shown = 0usize;
                        let total_out = out.lines().count();
                        for raw_l in out.lines().take(24) {
                            shown += 1;
                            let line_style = if raw_l.starts_with("+ ") {
                                Style::default().fg(SUCCESS)
                            } else if raw_l.starts_with("- ") {
                                Style::default().fg(ERROR)
                            } else {
                                Style::default().fg(TEXT_MUTED)
                            };
                            lines.push(Line::from(vec![
                                Span::styled(cont, Style::default().fg(BORDER_DIM)),
                                Span::styled(format!("   {raw_l}"), line_style),
                            ]));
                        }
                        if total_out > shown {
                            lines.push(Line::from(vec![
                                Span::styled(cont, Style::default().fg(BORDER_DIM)),
                                Span::styled(
                                    format!("   … ({} more lines)", total_out - shown),
                                    Style::default().fg(TEXT_MUTED),
                                ),
                            ]));
                        }
                    }
                }
            }
        }
        FeedKind::Success => {
            push_wrapped_spans_styled(
                " ✓ ",
                Style::default().fg(SUCCESS),
                "   ",
                vec![Span::styled(
                    entry.title.clone(),
                    Style::default().fg(SUCCESS),
                )],
                content_w,
                lines,
            );
        }
        FeedKind::Error => {
            push_wrapped_spans_styled(
                " ✗ ",
                Style::default().fg(ERROR),
                "   ",
                vec![Span::styled(
                    entry.title.clone(),
                    Style::default().fg(ERROR),
                )],
                content_w,
                lines,
            );
        }
    }

    if let Some(detail) = &entry.detail {
        render_markdown_detail(detail, width, lines);
    }
}

fn render_feed(f: &mut Frame, area: Rect, app: &mut App) {
    let spinner = app.current_spinner();
    let show_step_logs = app.show_step_logs;

    if app.feed_cache.width != area.width
        || app.feed_cache.show_step_logs != show_step_logs
        || app.feed_cache.rendered_entries > app.feed.len()
    {
        app.feed_cache.invalidate();
        app.feed_cache.width = area.width;
        app.feed_cache.show_step_logs = show_step_logs;
    }

    // Incrementally cache finalized entries (never cache the last entry, which may still mutate,
    // and never cache a StepTree that still has a Running step).
    let cacheable_end = app.feed.len().saturating_sub(1);
    while app.feed_cache.rendered_entries < cacheable_end {
        let entry = &app.feed[app.feed_cache.rendered_entries];
        if matches!(entry.kind, FeedKind::StepTree)
            && entry.steps.iter().any(|s| s.status == StepStatus::Running)
        {
            break;
        }
        render_feed_entry(
            entry,
            area.width,
            show_step_logs,
            spinner,
            &mut app.feed_cache.lines,
        );
        app.feed_cache.rendered_entries += 1;
    }

    let mut tail_lines: Vec<Line<'static>> = Vec::new();
    for entry in &app.feed[app.feed_cache.rendered_entries..] {
        render_feed_entry(entry, area.width, show_step_logs, spinner, &mut tail_lines);
    }
    // Breathing room above the bottom status bar
    tail_lines.push(Line::from(""));

    let cached_len = app.feed_cache.lines.len();
    let total_lines = cached_len + tail_lines.len();
    let viewport_h = area.height as usize;
    let max_scroll = total_lines.saturating_sub(viewport_h);
    // Clamp stored scroll offset so repeated PgUp/ScrollUp past the top never creates a dead zone.
    app.scroll_from_bottom = app
        .scroll_from_bottom
        .min(max_scroll.min(u16::MAX as usize) as u16);
    let scroll_top = max_scroll.saturating_sub(app.scroll_from_bottom as usize);
    let win_end = (scroll_top + viewport_h).min(total_lines);

    // Only borrow visible lines for the current viewport (zero String cloning for cached lines).
    let mut visible_lines: Vec<Line<'_>> = Vec::with_capacity(win_end.saturating_sub(scroll_top));
    for i in scroll_top..win_end {
        let src = if i < cached_len {
            &app.feed_cache.lines[i]
        } else {
            &tail_lines[i - cached_len]
        };
        let spans = src
            .spans
            .iter()
            .map(|s| Span::styled(s.content.as_ref(), s.style))
            .collect();
        visible_lines.push(Line {
            spans,
            style: src.style,
            alignment: src.alignment,
        });
    }

    let para = Paragraph::new(Text::from(visible_lines));
    let feed_area = if max_scroll > 0 && area.width > 6 && area.height > 2 {
        Rect::new(area.x, area.y, area.width - 1, area.height)
    } else {
        area
    };
    f.render_widget(para, feed_area);

    // Subtle 1-column scrollbar on the right edge when transcript overflows viewport
    if max_scroll > 0 && area.width > 6 && area.height > 2 {
        let track_h = area.height as usize;
        let thumb_h = ((track_h * viewport_h) / total_lines.max(1)).clamp(1, track_h);
        let max_thumb_pos = track_h.saturating_sub(thumb_h);
        let thumb_pos = if max_scroll == 0 {
            max_thumb_pos
        } else {
            (scroll_top * max_thumb_pos) / max_scroll
        };
        let sb_lines: Vec<Line> = (0..track_h)
            .map(|row| {
                let in_thumb = row >= thumb_pos && row < thumb_pos + thumb_h;
                let (ch, col) = if in_thumb {
                    ("┃", ACCENT_SOFT)
                } else {
                    ("│", BORDER_DIM)
                };
                Line::from(Span::styled(ch, Style::default().fg(col)))
            })
            .collect();
        let sb_rect = Rect::new(area.x + area.width - 1, area.y, 1, area.height);
        f.render_widget(Paragraph::new(Text::from(sb_lines)), sb_rect);
    }

    // Show "↓ PgDn / End" pill at bottom-right of feed when scrolled up
    if app.scroll_from_bottom > 0 && area.width > 20 && area.height > 1 {
        let badge = " ↓ PgDn / End ";
        let bw = badge.width() as u16;
        let right_margin = if max_scroll > 0 && area.width > 6 { 2 } else { 1 };
        let badge_rect = Rect::new(
            area.x + area.width.saturating_sub(bw + right_margin),
            area.y + area.height - 1,
            bw,
            1,
        );
        f.render_widget(
            Paragraph::new(Span::styled(
                badge,
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT_SOFT)
                    .add_modifier(Modifier::BOLD),
            )),
            badge_rect,
        );
    }
}

fn render_watch_bar(f: &mut Frame, area: Rect, app: &App) {
    let Some(ws) = &app.watch_state else {
        return;
    };
    let (status_color, detail) = if let Some(snap) = &ws.snapshot {
        let color = if !snap.running || snap.health == "unhealthy" {
            ERROR
        } else {
            SUCCESS
        };
        let health_part = if snap.health == "none" {
            String::new()
        } else {
            format!(" ({})", snap.health)
        };
        (
            color,
            format!("{}{}  •  {}", snap.status, health_part, snap.stats),
        )
    } else {
        (ACCENT_SOFT, "connecting...".to_string())
    };

    // Pulsing heartbeat every ~0.5s (spinner_tick is 80ms)
    let heart = if (app.spinner_tick / 6) % 2 == 0 {
        "◉"
    } else {
        "◎"
    };

    let spark = render_cpu_sparkline(&ws.cpu_history);

    let mut spans = vec![
        Span::styled(
            format!(" {heart} "),
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("Watching {}  ", ws.container),
            Style::default()
                .fg(TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if !spark.is_empty() {
        spans.push(Span::styled(
            format!("{spark}  "),
            Style::default().fg(ACCENT),
        ));
    }
    spans.push(Span::styled(detail, Style::default().fg(status_color)));
    spans.push(Span::styled("  •  /unwatch", Style::default().fg(TEXT_MUTED)));

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_cpu_sparkline(history: &[f64]) -> String {
    if history.is_empty() {
        return String::new();
    }
    const MAX_SAMPLES: usize = 16;
    let slice = if history.len() > MAX_SAMPLES {
        &history[history.len() - MAX_SAMPLES..]
    } else {
        history
    };
    const BARS: &[char] = &['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max_val = slice.iter().copied().fold(5.0_f64, f64::max);
    slice
        .iter()
        .map(|&v| {
            let norm = (v / max_val).clamp(0.0, 1.0);
            let idx = ((norm * (BARS.len() - 1) as f64).round() as usize).min(BARS.len() - 1);
            BARS[idx]
        })
        .collect()
}

fn render_status_bar(f: &mut Frame, area: Rect, app: &App) {
    let stats = &app.cached_context_stats;
    let ctx_color = if stats.pct >= 90.0 {
        ERROR
    } else if stats.pct >= 70.0 {
        Color::Rgb(251, 191, 36) // Amber warning
    } else {
        ACCENT_SOFT
    };
    let ctx_label = format!("ctx: {:.1}% ", stats.pct);

    if app.is_busy {
        let spinner = app.current_spinner();
        let elapsed_str = format_elapsed(app.elapsed_secs());

        let mut spans = vec![Span::styled(
            format!(" {spinner} "),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )];
        spans.extend(shimmer_spans(&app.status_label, app.spinner_tick));
        spans.push(Span::styled(
            format!(" ({elapsed_str} • Esc to cancel)"),
            Style::default().fg(TEXT_MUTED),
        ));
        let left_w: usize = spans.iter().map(|s| s.content.width()).sum();
        let right_w = ctx_label.width();
        if (area.width as usize) > left_w + right_w + 2 {
            let pad = (area.width as usize).saturating_sub(left_w + right_w);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(
                ctx_label,
                Style::default().fg(ctx_color).add_modifier(Modifier::BOLD),
            ));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    } else {
        let left = Line::from(vec![
            Span::styled(
                " Enter ",
                Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("deploy   ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                "/ ",
                Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("commands   ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                "Ctrl+J ",
                Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("newline   ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                "Shift+Tab ",
                Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("mode   ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                "PgUp/PgDn ",
                Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("scroll   ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                "Ctrl+C ",
                Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("quit", Style::default().fg(TEXT_MUTED)),
        ]);

        let left_w = left.width();
        let right_w = ctx_label.width();
        if (area.width as usize) > left_w + right_w + 2 {
            let pad = (area.width as usize).saturating_sub(left_w + right_w);
            let mut spans = left.spans;
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(
                ctx_label,
                Style::default().fg(ctx_color).add_modifier(Modifier::BOLD),
            ));
            f.render_widget(Paragraph::new(Line::from(spans)), area);
        } else {
            f.render_widget(Paragraph::new(left), area);
        }
    }
}

fn format_elapsed(secs: f64) -> String {
    if secs >= 60.0 {
        let total = secs.floor() as u64;
        format!("{}m{:02}s", total / 60, total % 60)
    } else {
        format!("{secs:.1}s")
    }
}

fn shimmer_spans(text: &str, tick: usize) -> Vec<Span<'static>> {
    let char_count = text.chars().count();
    if char_count == 0 {
        return Vec::new();
    }
    let sweep = tick % (char_count + 6);
    let mut spans = Vec::with_capacity(5);
    let mut run_start = 0usize;
    let mut run_color: Option<Color> = None;

    for (char_idx, (byte_idx, ch)) in text.char_indices().enumerate() {
        let dist = char_idx.abs_diff(sweep);
        let color = if dist == 0 {
            Color::Rgb(255, 245, 210)
        } else if dist == 1 {
            Color::Rgb(251, 191, 36)
        } else {
            TEXT_PRIMARY
        };
        if run_color == Some(color) {
            continue;
        }
        if let Some(prev_color) = run_color {
            spans.push(Span::styled(
                text[run_start..byte_idx].to_string(),
                Style::default().fg(prev_color).add_modifier(Modifier::BOLD),
            ));
        }
        run_start = byte_idx;
        run_color = Some(color);
        let _ = ch;
    }

    if let Some(last_color) = run_color {
        spans.push(Span::styled(
            text[run_start..].to_string(),
            Style::default().fg(last_color).add_modifier(Modifier::BOLD),
        ));
    }
    spans
}

fn render_input_bar(f: &mut Frame, area: Rect, app: &App) {
    let border_color = if app.is_busy { ACCENT_SOFT } else { ACCENT };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));

    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.input.is_empty() {
        let placeholder = Line::from(vec![
            Span::styled(
                " ❯ ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Describe what to containerize & test, or type / for commands...",
                Style::default().fg(TEXT_MUTED),
            ),
        ]);
        f.render_widget(Paragraph::new(placeholder), inner);
        if !has_modal(app) {
            f.set_cursor_position((inner.x + 3, inner.y));
        }
        return;
    }

    let inner_width = inner.width.saturating_sub(3).max(1) as usize;
    let wrapped = wrap_with_cursor(&app.input, app.cursor, inner_width);

    let mut lines: Vec<Line> = Vec::new();
    for (idx, text) in wrapped.lines.iter().enumerate() {
        let prefix = if idx == 0 {
            Span::styled(
                " ❯ ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw("   ")
        };
        lines.push(Line::from(vec![
            prefix,
            Span::styled(text.clone(), Style::default().fg(TEXT_PRIMARY)),
        ]));
    }

    let max_vis = inner.height as usize;
    let scroll_y = wrapped.cursor_row.saturating_sub(max_vis.saturating_sub(1));

    let para = Paragraph::new(Text::from(lines)).scroll((scroll_y as u16, 0));
    f.render_widget(para, inner);

    let cy = inner.y + (wrapped.cursor_row - scroll_y) as u16;
    let raw_cx = inner.x + 3 + wrapped.cursor_col as u16;
    let max_cx = inner.x + inner.width.saturating_sub(1);
    let cx = raw_cx.min(max_cx);
    if !has_modal(app) && cy < inner.y + inner.height && inner.width > 0 {
        f.set_cursor_position((cx, cy));
    }
}

fn centered_rect(area: Rect, max_w: u16, max_h: u16) -> Rect {
    let width = area.width.min(max_w);
    let height = area.height.min(max_h);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

fn truncate_to_width(s: &str, max_w: usize) -> String {
    if s.width() <= max_w {
        return s.to_string();
    }
    if max_w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw + 1 > max_w {
            out.push('…');
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}

fn tail_to_width(s: &str, max_w: usize) -> String {
    if s.width() <= max_w {
        return s.to_string();
    }
    if max_w <= 1 {
        return "…".to_string();
    }
    let budget = max_w - 1;
    let mut kept = Vec::new();
    let mut w = 0usize;
    for ch in s.chars().rev() {
        let cw = ch.width().unwrap_or(0);
        if w + cw > budget {
            break;
        }
        kept.push(ch);
        w += cw;
    }
    kept.reverse();
    let mut out = String::with_capacity(1 + kept.len());
    out.push('…');
    out.extend(kept);
    out
}

fn clamp_context_cells(sys: &mut usize, convo: &mut usize, tool: &mut usize, total: usize) {
    while *sys + *convo + *tool > total {
        // Trim the largest bucket first (keeping at least 1 cell for any non-zero bucket when possible).
        let largest = (*sys).max(*convo).max(*tool);
        if largest <= 1 {
            if *tool > 0 {
                *tool -= 1;
            } else if *convo > 0 {
                *convo -= 1;
            } else if *sys > 0 {
                *sys -= 1;
            } else {
                break;
            }
        } else if *tool == largest {
            *tool -= 1;
        } else if *convo == largest {
            *convo -= 1;
        } else {
            *sys -= 1;
        }
    }
}

fn render_setup_modal(f: &mut Frame, area: Rect, wizard: &crate::app::SetupWizardState) {
    use crate::app::SetupStep;
    use crate::config::ALL_PRESETS;

    let modal = centered_rect(area, 68, 14);

    f.render_widget(Clear, modal);
    let block = Block::default()
        .title(Span::styled(
            " BOX API Setup (/setup • Esc to cancel) ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(BG_PANEL));

    let inner = block.inner(modal);
    f.render_widget(block, modal);

    match wizard.step {
        SetupStep::PickProvider => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(2),
                    Constraint::Min(4),
                    Constraint::Length(1),
                ])
                .split(inner);

            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " Select LLM Provider:",
                    Style::default()
                        .fg(TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ))),
                chunks[0],
            );

            let items: Vec<ListItem> = ALL_PRESETS
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let is_sel = i == wizard.preset_idx;
                    let bg = if is_sel { BG_HIGHLIGHT } else { BG_PANEL };
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if is_sel { " ❯ " } else { "   " },
                            Style::default().fg(ACCENT).bg(bg),
                        ),
                        Span::styled(
                            format!("{:<26}", p.display_name()),
                            Style::default()
                                .fg(if is_sel { ACCENT } else { TEXT_PRIMARY })
                                .bg(bg)
                                .add_modifier(if is_sel {
                                    Modifier::BOLD
                                } else {
                                    Modifier::empty()
                                }),
                        ),
                        Span::styled(
                            p.default_model(),
                            Style::default().fg(TEXT_MUTED).bg(bg),
                        ),
                    ]))
                    .style(Style::default().bg(bg))
                })
                .collect();

            f.render_widget(List::new(items), chunks[1]);
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " Up/Down select  •  Enter continue  •  Esc cancel",
                    Style::default().fg(TEXT_MUTED),
                ))),
                chunks[2],
            );
        }
        SetupStep::EnterKey => {
            let max_field_w = (inner.width as usize).saturating_sub(6).max(8);
            let masked = if wizard.api_key.is_empty() {
                "paste your API key...".to_string()
            } else {
                "*".repeat(wizard.api_key.chars().count().min(max_field_w))
            };
            let cursor_col = if wizard.api_key.is_empty() {
                0
            } else {
                masked.width()
            };
            let lines = vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled("  Provider: ", Style::default().fg(TEXT_MUTED)),
                    Span::styled(
                        wizard.preset().display_name(),
                        Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Enter API Key (saved to ~/.config/box/config.json, 0600):",
                    Style::default().fg(TEXT_PRIMARY),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::styled("  ❯ ", Style::default().fg(ACCENT)),
                    Span::styled(
                        masked,
                        Style::default().fg(if wizard.api_key.is_empty() {
                            TEXT_MUTED
                        } else {
                            TEXT_PRIMARY
                        }),
                    ),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Enter next  •  Backspace edit  •  Esc cancel",
                    Style::default().fg(TEXT_MUTED),
                )),
            ];
            f.render_widget(Paragraph::new(Text::from(lines)), inner);
            let cx = inner.x + 4 + (cursor_col as u16).min(inner.width.saturating_sub(5));
            let cy = inner.y + 5;
            if cy < inner.y + inner.height && cx < inner.x + inner.width {
                f.set_cursor_position((cx, cy));
            }
        }
        SetupStep::EnterModel => {
            let max_field_w = (inner.width as usize).saturating_sub(6).max(8);
            let display_model = tail_to_width(&wizard.model, max_field_w);
            let cursor_col = display_model.width();
            let lines = vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled("  Provider: ", Style::default().fg(TEXT_MUTED)),
                    Span::styled(
                        wizard.preset().display_name(),
                        Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Model Name (press Enter to keep default or edit):",
                    Style::default().fg(TEXT_PRIMARY),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::styled("  ❯ ", Style::default().fg(ACCENT)),
                    Span::styled(display_model, Style::default().fg(TEXT_PRIMARY)),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Enter save/next  •  Backspace edit  •  Esc cancel",
                    Style::default().fg(TEXT_MUTED),
                )),
            ];
            f.render_widget(Paragraph::new(Text::from(lines)), inner);
            let cx = inner.x + 4 + (cursor_col as u16).min(inner.width.saturating_sub(5));
            let cy = inner.y + 5;
            if cy < inner.y + inner.height && cx < inner.x + inner.width {
                f.set_cursor_position((cx, cy));
            }
        }
        SetupStep::EnterBaseUrl => {
            let max_field_w = (inner.width as usize).saturating_sub(6).max(8);
            let display_url = tail_to_width(&wizard.base_url, max_field_w);
            let cursor_col = display_url.width();
            let lines = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "  API Endpoint URL:",
                    Style::default().fg(TEXT_PRIMARY),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::styled("  ❯ ", Style::default().fg(ACCENT)),
                    Span::styled(display_url, Style::default().fg(TEXT_PRIMARY)),
                ]),
                Line::from(""),
                Line::from(Span::styled(
                    "  Enter save  •  Backspace edit  •  Esc cancel",
                    Style::default().fg(TEXT_MUTED),
                )),
            ];
            f.render_widget(Paragraph::new(Text::from(lines)), inner);
            let cx = inner.x + 4 + (cursor_col as u16).min(inner.width.saturating_sub(5));
            let cy = inner.y + 3;
            if cy < inner.y + inner.height && cx < inner.x + inner.width {
                f.set_cursor_position((cx, cy));
            }
        }
    }
}

fn fmt_k_tokens(tokens: u64) -> String {
    if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        format!("{tokens}")
    }
}

fn render_context_modal(f: &mut Frame, area: Rect, app: &App) {
    let modal = centered_rect(area, 72, 16);

    f.render_widget(Clear, modal);
    let block = Block::default()
        .title(Span::styled(
            " Context & Token Usage (Esc to close) ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(BG_PANEL));

    let inner = block.inner(modal);
    f.render_widget(block, modal);

    let stats = &app.cached_context_stats;
    let cyan = Color::Rgb(56, 189, 248);

    // 40-block (2 rows x 20 cols) Claude Code-style segmented context grid
    const TOTAL_CELLS: usize = 40;
    const COLS: usize = 20;
    let limit = stats.ctx_limit.max(1) as f64;
    let mut sys_cells = ((stats.system_tools_tokens as f64 / limit) * TOTAL_CELLS as f64).round() as usize;
    if stats.system_tools_tokens > 0 && sys_cells == 0 {
        sys_cells = 1;
    }
    let mut convo_cells = ((stats.convo_tokens as f64 / limit) * TOTAL_CELLS as f64).round() as usize;
    if stats.convo_tokens > 0 && convo_cells == 0 {
        convo_cells = 1;
    }
    let mut tool_cells = ((stats.tool_output_tokens as f64 / limit) * TOTAL_CELLS as f64).round() as usize;
    if stats.tool_output_tokens > 0 && tool_cells == 0 {
        tool_cells = 1;
    }
    clamp_context_cells(&mut sys_cells, &mut convo_cells, &mut tool_cells, TOTAL_CELLS);
    let used_cells = sys_cells + convo_cells + tool_cells;

    let mut grid_cells: Vec<Span<'static>> = Vec::with_capacity(TOTAL_CELLS);
    for idx in 0..TOTAL_CELLS {
        if idx < sys_cells {
            grid_cells.push(Span::styled("■ ", Style::default().fg(ACCENT)));
        } else if idx < sys_cells + convo_cells {
            grid_cells.push(Span::styled("■ ", Style::default().fg(ACCENT_SOFT)));
        } else if idx < used_cells {
            grid_cells.push(Span::styled("■ ", Style::default().fg(cyan)));
        } else {
            grid_cells.push(Span::styled("□ ", Style::default().fg(BORDER_DIM)));
        }
    }

    let mut row1 = vec![Span::raw("  ")];
    row1.extend(grid_cells[..COLS].iter().cloned());
    row1.push(Span::styled(
        format!("  {:.1}% used", stats.pct),
        Style::default()
            .fg(ACCENT_SOFT)
            .add_modifier(Modifier::BOLD),
    ));

    let mut row2 = vec![Span::raw("  ")];
    row2.extend(grid_cells[COLS..].iter().cloned());
    row2.push(Span::styled(
        format!(
            "  {} / {}",
            fmt_k_tokens(stats.active_tokens),
            fmt_k_tokens(stats.ctx_limit)
        ),
        Style::default().fg(TEXT_PRIMARY),
    ));

    let last_turn = if let Some(u) = &app.last_usage {
        format!(
            "In {}  •  Out {}  •  Total {}",
            u.prompt_tokens, u.completion_tokens, u.total_tokens
        )
    } else {
        format!("~{} est. tokens (no turns yet)", stats.est_history_tokens)
    };

    let lines = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled("  Model      ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                format!(
                    "{} ({})",
                    app.agent_config.model,
                    app.agent_config.provider.label()
                ),
                Style::default()
                    .fg(TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(""),
        Line::from(row1),
        Line::from(row2),
        Line::from(""),
        Line::from(vec![
            Span::styled("  ■ ", Style::default().fg(ACCENT)),
            Span::styled(
                format!("Sys/Tools {}   ", fmt_k_tokens(stats.system_tools_tokens)),
                Style::default().fg(TEXT_PRIMARY),
            ),
            Span::styled("■ ", Style::default().fg(ACCENT_SOFT)),
            Span::styled(
                format!("Chat {}   ", fmt_k_tokens(stats.convo_tokens)),
                Style::default().fg(TEXT_PRIMARY),
            ),
            Span::styled("■ ", Style::default().fg(cyan)),
            Span::styled(
                format!("Tools {}   ", fmt_k_tokens(stats.tool_output_tokens)),
                Style::default().fg(TEXT_PRIMARY),
            ),
            Span::styled("□ ", Style::default().fg(BORDER_DIM)),
            Span::styled(
                format!("Free {}", fmt_k_tokens(stats.free_tokens)),
                Style::default().fg(TEXT_MUTED),
            ),
        ]),
        Line::from(Span::styled(
            format!("  {}", "─".repeat((inner.width as usize).saturating_sub(4))),
            Style::default().fg(BORDER_DIM),
        )),
        Line::from(vec![
            Span::styled("  Messages   ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                format!(
                    "{} user  •  {} assistant  •  {} tool",
                    stats.user_msgs, stats.assistant_msgs, stats.tool_msgs
                ),
                Style::default().fg(TEXT_PRIMARY),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Last Turn  ", Style::default().fg(TEXT_MUTED)),
            Span::styled(last_turn, Style::default().fg(ACCENT_SOFT)),
        ]),
        Line::from(vec![
            Span::styled("  Session    ", Style::default().fg(TEXT_MUTED)),
            Span::styled(
                format!(
                    "In {}  •  Out {}  •  Total {}",
                    app.total_usage.prompt_tokens,
                    app.total_usage.completion_tokens,
                    app.total_usage.total_tokens
                ),
                Style::default().fg(SUCCESS),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  Esc / Enter to close  •  /compact or /new to free space",
            Style::default().fg(TEXT_MUTED),
        )),
    ];

    f.render_widget(Paragraph::new(Text::from(lines)), inner);
}

fn render_confirm_modal(f: &mut Frame, area: Rect, confirm: &crate::app::ConfirmPrompt) {
    let target_w = area.width.min(64);
    let text_w = target_w.saturating_sub(4).max(1) as usize;
    let detail_lines = count_wrapped_lines(&confirm.detail, text_w).clamp(1, 5) as u16;
    let title_lines = count_wrapped_lines(&confirm.title, text_w).clamp(1, 2) as u16;
    let desired_h = 5 + title_lines + detail_lines;
    let modal = centered_rect(area, target_w, desired_h);

    f.render_widget(Clear, modal);
    let block = Block::default()
        .title(Span::styled(
            " Confirm Destructive Action ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(BG_PANEL));

    let inner = block.inner(modal);
    f.render_widget(block, modal);

    let yes_style = if confirm.selected_yes {
        Style::default()
            .fg(Color::Black)
            .bg(SUCCESS)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT_PRIMARY).bg(BG_HIGHLIGHT)
    };
    let no_style = if !confirm.selected_yes {
        Style::default()
            .fg(Color::Black)
            .bg(ERROR)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT_PRIMARY).bg(BG_HIGHLIGHT)
    };

    let lines = vec![
        Line::from(Span::styled(
            format!(" {}", confirm.title),
            Style::default()
                .fg(TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!(" {}", confirm.detail),
            Style::default().fg(ACCENT_SOFT),
        )),
        Line::from(""),
        Line::from(vec![
            Span::raw("   "),
            Span::styled("  Yes (y)  ", yes_style),
            Span::raw("    "),
            Span::styled("  No (n)  ", no_style),
        ]),
        Line::from(Span::styled(
            "   y / n  •  Left/Right  •  Enter to confirm",
            Style::default().fg(TEXT_MUTED),
        )),
    ];

    f.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_resume_picker(
    f: &mut Frame,
    area: Rect,
    app: &App,
    picker: &crate::app::ResumePickerState,
) {
    let modal = centered_rect(area, 78, 20);

    f.render_widget(Clear, modal);
    let block = Block::default()
        .title(Span::styled(
            " Resume Conversation (Enter = Load, Esc = Close) ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(BG_PANEL));

    let inner = block.inner(modal);
    f.render_widget(block, modal);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(3)])
        .split(inner);

    let search_line = Line::from(vec![
        Span::styled(" Filter: ", Style::default().fg(ACCENT_SOFT)),
        Span::styled(
            if picker.query.is_empty() {
                "type to filter by title or directory...".to_string()
            } else {
                picker.query.clone()
            },
            Style::default().fg(if picker.query.is_empty() {
                TEXT_MUTED
            } else {
                TEXT_PRIMARY
            }),
        ),
    ]);
    f.render_widget(Paragraph::new(search_line), chunks[0]);

    let filtered = picker.filtered();
    let list_height = chunks[1].height as usize;
    let sel = if filtered.is_empty() {
        0
    } else {
        picker.selected.min(filtered.len() - 1)
    };
    let start = sel.saturating_sub(list_height.saturating_sub(1));

    if filtered.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  No matching conversations",
                Style::default().fg(TEXT_MUTED),
            ))),
            chunks[1],
        );
        return;
    }

    let items: Vec<ListItem> = filtered
        .iter()
        .skip(start)
        .take(list_height)
        .enumerate()
        .map(|(offset, s)| {
            let idx = start + offset;
            let is_sel = idx == sel;
            let is_active = s.id == app.session_id;
            let bg = if is_sel { BG_HIGHLIGHT } else { BG_PANEL };
            let marker = if is_active { "● " } else { "  " };
            let ws_short = s
                .workspace
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| s.workspace.display().to_string());
            let clean_title = s.title.replace(['\r', '\n'], " ");
            let title_trim = truncate_to_width(&clean_title, 38);
            let title_pad = 40usize.saturating_sub(title_trim.width());
            ListItem::new(Line::from(vec![
                Span::styled(marker, Style::default().fg(SUCCESS).bg(bg)),
                Span::styled(
                    format!("{title_trim}{}", " ".repeat(title_pad)),
                    Style::default()
                        .fg(if is_sel { ACCENT } else { TEXT_PRIMARY })
                        .bg(bg)
                        .add_modifier(if is_sel {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Span::styled(
                    format!(" [{ws_short}]"),
                    Style::default().fg(TEXT_MUTED).bg(bg),
                ),
            ]))
            .style(Style::default().bg(bg))
        })
        .collect();

    f.render_widget(List::new(items), chunks[1]);
}

fn render_autocomplete(
    f: &mut Frame,
    input_area: Rect,
    matches: &[&crate::commands::SlashCommand],
    selected: usize,
) {
    let total = matches.len();
    let max_visible = total.min(7);
    let sel = selected.min(total.saturating_sub(1));
    let start = sel.saturating_sub(max_visible.saturating_sub(1));

    let height = (max_visible as u16) + 2;
    let width = input_area.width.min(80);
    let y = input_area.y.saturating_sub(height);
    let popup = Rect::new(input_area.x, y, width, height);

    f.render_widget(Clear, popup);
    let block = Block::default()
        .title(Span::styled(
            format!(" Commands ({}/{}, Tab / Enter) ", sel + 1, total),
            Style::default().fg(ACCENT_SOFT),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_DIM))
        .style(Style::default().bg(BG_PANEL));

    let items: Vec<ListItem> = matches
        .iter()
        .skip(start)
        .take(max_visible)
        .enumerate()
        .map(|(offset, cmd)| {
            let i = start + offset;
            let is_sel = i == sel;
            let bg = if is_sel { BG_HIGHLIGHT } else { BG_PANEL };
            let name_style = if is_sel {
                Style::default()
                    .fg(ACCENT)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT_PRIMARY).bg(bg)
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {:<23}", cmd.usage), name_style),
                Span::styled(
                    cmd.description,
                    Style::default().fg(TEXT_MUTED).bg(bg),
                ),
            ]))
            .style(Style::default().bg(bg))
        })
        .collect();

    f.render_widget(List::new(items).block(block), popup);
}

fn render_at_autocomplete(
    f: &mut Frame,
    input_area: Rect,
    files: &[String],
    selected: usize,
) {
    let total = files.len();
    let max_visible = total.min(7);
    let sel = selected.min(total.saturating_sub(1));
    let start = sel.saturating_sub(max_visible.saturating_sub(1));

    let height = (max_visible as u16) + 2;
    let width = input_area.width.min(64);
    let y = input_area.y.saturating_sub(height);
    let popup = Rect::new(input_area.x, y, width, height);

    f.render_widget(Clear, popup);
    let block = Block::default()
        .title(Span::styled(
            format!(" Files ({}/{}, Tab / Enter) ", sel + 1, total),
            Style::default().fg(ACCENT_SOFT),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_DIM))
        .style(Style::default().bg(BG_PANEL));

    let items: Vec<ListItem> = files
        .iter()
        .skip(start)
        .take(max_visible)
        .enumerate()
        .map(|(offset, path)| {
            let i = start + offset;
            let is_sel = i == sel;
            let bg = if is_sel { BG_HIGHLIGHT } else { BG_PANEL };
            ListItem::new(Line::from(Span::styled(
                format!(" @{path}"),
                if is_sel {
                    Style::default()
                        .fg(ACCENT)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(TEXT_PRIMARY).bg(bg)
                },
            )))
            .style(Style::default().bg(bg))
        })
        .collect();

    f.render_widget(List::new(items).block(block), popup);
}

struct WrappedInput {
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
}

fn wrap_with_cursor(input: &str, cursor_byte: usize, max_width: usize) -> WrappedInput {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_w = 0usize;
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;
    let mut placed_cursor = false;

    for (idx, ch) in input.char_indices() {
        if !placed_cursor && idx >= cursor_byte {
            cursor_row = lines.len();
            cursor_col = current_w;
            placed_cursor = true;
        }
        if ch == '\n' {
            lines.push(current);
            current = String::new();
            current_w = 0;
            continue;
        }
        let cw = ch.width().unwrap_or(0);
        if current_w + cw > max_width && !current.is_empty() {
            lines.push(current);
            current = String::new();
            current_w = 0;
        }
        current.push(ch);
        current_w += cw;
    }

    if !placed_cursor {
        cursor_row = lines.len();
        cursor_col = current_w;
    }
    lines.push(current);

    WrappedInput {
        lines,
        cursor_row,
        cursor_col,
    }
}

fn count_wrapped_lines(input: &str, max_width: usize) -> usize {
    wrap_with_cursor(input, input.len(), max_width).lines.len()
}

fn render_markdown_detail(detail: &str, total_width: u16, out: &mut Vec<Line<'static>>) {
    let detail = detail.trim_start_matches(['\r', '\n']);
    if detail.is_empty() {
        return;
    }
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut first = true;
    let content_width = total_width.saturating_sub(7).max(20) as usize;
    let raw_lines: Vec<Cow<'_, str>> = detail
        .lines()
        .map(|r| {
            if r.contains('\t') {
                Cow::Owned(r.replace('\t', "    ").replace('\r', ""))
            } else if r.contains('\r') {
                Cow::Owned(r.replace('\r', ""))
            } else {
                Cow::Borrowed(r)
            }
        })
        .collect();

    let mut idx = 0;
    while idx < raw_lines.len() {
        let raw_line = &raw_lines[idx];
        let trimmed = raw_line.trim_start();
        let prefix = if first {
            first = false;
            "   ⎿  "
        } else {
            "      "
        };

        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            let lang = trimmed.trim_start_matches('`').trim();
            if in_code_block {
                code_lang = lang.to_lowercase();
                let mut spans = vec![
                    Span::styled(prefix, Style::default().fg(BORDER_DIM)),
                    Span::styled("┌─", Style::default().fg(ACCENT)),
                ];
                if !lang.is_empty() {
                    spans.push(Span::styled(
                        format!(" {lang}"),
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    ));
                }
                out.push(Line::from(spans));
            } else {
                code_lang.clear();
                out.push(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(BORDER_DIM)),
                    Span::styled("└─", Style::default().fg(ACCENT)),
                ]));
            }
            idx += 1;
            continue;
        }

        if in_code_block {
            let code_spans = highlight_code_line(raw_line, &code_lang);
            push_wrapped_spans_with_bar(
                prefix,
                "      ",
                Some(("│ ", Style::default().fg(ACCENT))),
                code_spans,
                content_width.saturating_sub(2).max(12),
                out,
            );
            idx += 1;
            continue;
        }

        // Horizontal rule: --- / *** / ___
        if is_horizontal_rule(trimmed) {
            let rule_w = content_width.min(48);
            out.push(Line::from(vec![
                Span::styled(prefix, Style::default().fg(BORDER_DIM)),
                Span::styled("─".repeat(rule_w), Style::default().fg(BORDER_DIM)),
            ]));
            idx += 1;
            continue;
        }

        // Blockquote: > ...
        if let Some(quote) = trimmed.strip_prefix("> ").or_else(|| {
            if trimmed == ">" {
                Some("")
            } else {
                None
            }
        }) {
            let q_spans = parse_inline_with_base(
                quote,
                Style::default().fg(TEXT_MUTED).add_modifier(Modifier::ITALIC),
            );
            push_wrapped_spans_with_bar(
                prefix,
                "      ",
                Some(("▎ ", Style::default().fg(ACCENT))),
                q_spans,
                content_width.saturating_sub(2).max(12),
                out,
            );
            idx += 1;
            continue;
        }

        // Detect Markdown table block: line contains '|' and next line is a separator like |---|---|
        if is_table_row(trimmed)
            && idx + 1 < raw_lines.len()
            && is_table_separator(raw_lines[idx + 1].trim())
        {
            let header_piped = trimmed.starts_with('|');
            let mut table_rows = Vec::new();
            table_rows.push(parse_table_cells(trimmed));
            idx += 2; // skip header + separator
            while idx < raw_lines.len() {
                let row_trimmed = raw_lines[idx].trim();
                if row_trimmed.is_empty()
                    || !row_trimmed.contains('|')
                    || (header_piped && !row_trimmed.starts_with('|'))
                {
                    break;
                }
                if !is_table_separator(row_trimmed) {
                    let cells = parse_table_cells(row_trimmed);
                    if !cells.iter().all(|c| c.is_empty()) {
                        table_rows.push(cells);
                    }
                }
                idx += 1;
            }
            render_markdown_table(prefix, &table_rows, content_width, out);
            continue;
        }

        if let Some(heading) = trimmed
            .strip_prefix("#### ")
            .or_else(|| trimmed.strip_prefix("### "))
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            let h_style = Style::default()
                .fg(ACCENT_SOFT)
                .add_modifier(Modifier::BOLD);
            let h_spans = parse_inline_with_base(heading, h_style);
            push_wrapped_spans(prefix, "      ", h_spans, content_width, out);
            idx += 1;
            continue;
        }

        let indent_len = raw_line.len() - trimmed.len();
        let content_line: Cow<'_, str> =
            if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                let indent = &raw_line[..indent_len];
                Cow::Owned(format!("{indent}• {rest}"))
            } else {
                Cow::Borrowed(raw_line.as_ref())
            };

        let spans = parse_inline_markdown(&content_line);
        push_wrapped_spans(prefix, "      ", spans, content_width, out);
        idx += 1;
    }
}

fn is_horizontal_rule(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3
        && (t.chars().all(|c| c == '-' || c == ' ') && t.matches('-').count() >= 3
            || t.chars().all(|c| c == '*' || c == ' ') && t.matches('*').count() >= 3
            || t.chars().all(|c| c == '_' || c == ' ') && t.matches('_').count() >= 3)
}

fn parse_subagent_step(name: &str) -> Option<(&str, Option<&str>)> {
    let inner = name.strip_prefix("subagent[")?.strip_suffix(']')?;
    if inner == "watcher" {
        return Some(("watcher", Some("watch")));
    }
    if let Some((role, phase)) = inner.rsplit_once(':') {
        Some((role, Some(phase)))
    } else {
        Some((inner, None))
    }
}

fn subagent_role_color(role: &str) -> Color {
    if role == "watcher" {
        return CYAN;
    }
    const PALETTE: [Color; 5] = [ACCENT_SOFT, CYAN, SUCCESS, AMBER, LAVENDER];
    let hash: usize = role.bytes().fold(0usize, |acc, b| acc.wrapping_add(b as usize));
    PALETTE[hash % PALETTE.len()]
}

fn render_toast(f: &mut Frame, area: Rect, toast: &crate::app::ToastState) {
    if area.width < 30 || area.height < 5 {
        return;
    }
    let icon = if toast.is_error { "✗ " } else { "✓ " };
    let border_color = if toast.is_error { ERROR } else { SUCCESS };
    let max_msg_w = (area.width as usize).saturating_sub(10).min(48);
    let msg = truncate_to_width(&toast.message, max_msg_w);
    let width = (icon.width() + msg.width() + 4) as u16;
    let x = area.x + area.width.saturating_sub(width + 2);
    let y = area.y + 1;
    let rect = Rect::new(x, y, width.min(area.width), 3.min(area.height));

    f.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(BG_PANEL));
    let line = Line::from(vec![
        Span::styled(
            format!(" {icon}"),
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(msg, Style::default().fg(TEXT_PRIMARY)),
    ]);
    f.render_widget(Paragraph::new(line).block(block), rect);
}

fn count_visual_lines(text: &str, width: usize) -> usize {
    if width == 0 {
        return 0;
    }
    text.lines()
        .map(|l| {
            let w = l.width();
            if w == 0 { 1 } else { w.div_ceil(width) }
        })
        .sum()
}

fn render_containers_modal(
    f: &mut Frame,
    area: Rect,
    modal_state: &mut crate::app::ContainersModalState,
) {
    let modal = centered_rect(area, 96, 20);
    f.render_widget(Clear, modal);

    let raw_title = if let Some(pt) = &modal_state.peek_title {
        format!(" {pt} (Esc/q back • ↑/↓/PgUp/PgDn scroll) ")
    } else if modal_state.loading {
        " Containers (/ps • Ctrl+P)  [refreshing…] ".to_string()
    } else {
        format!(" Containers (/ps • Ctrl+P)  [{}] ", modal_state.items.len())
    };
    let max_title_w = (modal.width as usize).saturating_sub(4).max(12);
    let title = truncate_to_width(&raw_title, max_title_w);

    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(BG_PANEL));

    let inner = block.inner(modal);
    f.render_widget(block, modal);
    if inner.height < 3 || inner.width < 12 {
        return;
    }

    if let Some(body) = &modal_state.peek_body {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(inner);

        let lines: Vec<Line> = body
            .lines()
            .map(|l| Line::from(highlight_code_line(l, "log")))
            .collect();
        let visual_lines = count_visual_lines(body, chunks[0].width as usize);
        let max_scroll = visual_lines.saturating_sub(chunks[0].height as usize);
        // Clamp stored scroll offset to eliminate dead-zone scrolling past the end.
        modal_state.peek_scroll = modal_state
            .peek_scroll
            .min(max_scroll.min(u16::MAX as usize) as u16);
        let scroll = modal_state.peek_scroll;
        f.render_widget(
            Paragraph::new(Text::from(lines))
                .scroll((scroll, 0))
                .wrap(Wrap { trim: false }),
            chunks[0],
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " ↑/↓ or PgUp/PgDn scroll  •  Esc / q back to list",
                Style::default().fg(TEXT_MUTED),
            ))),
            chunks[1],
        );
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let header_raw = format!(
        "    {:<20} {:<16} {:<10} {:<8} {:<12} {}",
        "NAME", "STATUS", "HEALTH", "CPU", "MEM", "PORTS"
    );
    let header = Line::from(vec![Span::styled(
        truncate_to_width(&header_raw, chunks[0].width as usize),
        Style::default()
            .fg(TEXT_MUTED)
            .add_modifier(Modifier::BOLD),
    )]);
    f.render_widget(Paragraph::new(header), chunks[0]);

    if let Some(err) = &modal_state.error {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!("  Docker error: {err}"),
                Style::default().fg(ERROR),
            ))),
            chunks[1],
        );
    } else if modal_state.items.is_empty() {
        let msg = if modal_state.loading {
            "  Loading containers…"
        } else {
            "  No containers found."
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                msg,
                Style::default().fg(TEXT_MUTED),
            ))),
            chunks[1],
        );
    } else {
        let list_h = chunks[1].height as usize;
        let sel = modal_state
            .selected
            .min(modal_state.items.len().saturating_sub(1));
        let start = sel.saturating_sub(list_h.saturating_sub(1));
        let ports_w = (chunks[1].width as usize).saturating_sub(75);

        let items: Vec<ListItem> = modal_state
            .items
            .iter()
            .skip(start)
            .take(list_h)
            .enumerate()
            .map(|(offset, c)| {
                let idx = start + offset;
                let is_sel = idx == sel;
                let bg = if is_sel { BG_HIGHLIGHT } else { BG_PANEL };
                let (dot, dot_color) = if !c.running {
                    ("○ ", TEXT_MUTED)
                } else if c.health == "unhealthy" {
                    ("● ", ERROR)
                } else if c.health == "starting" {
                    ("● ", AMBER)
                } else {
                    ("● ", SUCCESS)
                };
                let health_color = match c.health.as_str() {
                    "healthy" => SUCCESS,
                    "unhealthy" => ERROR,
                    "starting" => AMBER,
                    _ => TEXT_MUTED,
                };
                let name = truncate_to_width(&c.name, 19);
                let name_pad = " ".repeat(21usize.saturating_sub(name.width()));
                let status = truncate_to_width(&c.status, 15);
                let status_pad = " ".repeat(17usize.saturating_sub(status.width()));
                let ports = truncate_to_width(&c.ports, ports_w);

                ListItem::new(Line::from(vec![
                    Span::styled(if is_sel { " ❯" } else { "  " }, Style::default().fg(ACCENT).bg(bg)),
                    Span::styled(dot, Style::default().fg(dot_color).bg(bg)),
                    Span::styled(
                        format!("{name}{name_pad}"),
                        Style::default()
                            .fg(if is_sel { ACCENT } else { TEXT_PRIMARY })
                            .bg(bg)
                            .add_modifier(if is_sel {
                                Modifier::BOLD
                            } else {
                                Modifier::empty()
                            }),
                    ),
                    Span::styled(
                        format!("{status}{status_pad}"),
                        Style::default()
                            .fg(if c.running { TEXT_PRIMARY } else { TEXT_MUTED })
                            .bg(bg),
                    ),
                    Span::styled(
                        format!("{:<10} ", c.health),
                        Style::default().fg(health_color).bg(bg),
                    ),
                    Span::styled(
                        format!("{:<8} ", c.cpu),
                        Style::default().fg(ACCENT_SOFT).bg(bg),
                    ),
                    Span::styled(
                        format!("{:<12} ", c.mem),
                        Style::default().fg(TEXT_PRIMARY).bg(bg),
                    ),
                    Span::styled(ports, Style::default().fg(TEXT_MUTED).bg(bg)),
                ]))
                .style(Style::default().bg(bg))
            })
            .collect();
        f.render_widget(List::new(items), chunks[1]);
    }

    let footer = Line::from(vec![
        Span::styled(" ↑/↓ ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("select  ", Style::default().fg(TEXT_MUTED)),
        Span::styled("w ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("watch  ", Style::default().fg(TEXT_MUTED)),
        Span::styled("l ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("logs  ", Style::default().fg(TEXT_MUTED)),
        Span::styled("i ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("inspect  ", Style::default().fg(TEXT_MUTED)),
        Span::styled("s ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("stop  ", Style::default().fg(TEXT_MUTED)),
        Span::styled("r ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("refresh  ", Style::default().fg(TEXT_MUTED)),
        Span::styled("Esc ", Style::default().fg(ACCENT_SOFT).add_modifier(Modifier::BOLD)),
        Span::styled("close", Style::default().fg(TEXT_MUTED)),
    ]);
    f.render_widget(Paragraph::new(footer), chunks[2]);
}

fn highlight_code_line(line: &str, lang: &str) -> Vec<Span<'static>> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![Span::styled(
            line.to_string(),
            Style::default().fg(TEXT_MUTED),
        )];
    }

    // Split trailing inline # comment (ignoring quotes) for shell/yaml/dockerfile
    let is_hash_lang = lang.contains("docker")
        || matches!(
            lang,
            "yaml" | "yml" | "compose" | "sh" | "bash" | "zsh" | "shell" | "console" | ""
        );
    let (code_part, comment_part) = if is_hash_lang {
        split_inline_comment(line)
    } else {
        (line, "")
    };

    let mut spans = if lang.contains("docker") {
        highlight_dockerfile_line(code_part)
    } else if matches!(lang, "yaml" | "yml" | "compose") {
        highlight_yaml_line(code_part)
    } else if lang == "json" || lang == "jsonc" {
        highlight_json_line(code_part)
    } else if matches!(lang, "sh" | "bash" | "zsh" | "shell" | "console") {
        highlight_shell_line(code_part)
    } else if matches!(lang, "http" | "log" | "logs") || looks_like_log_or_http(trimmed) {
        highlight_log_or_http_line(code_part)
    } else {
        vec![Span::styled(
            code_part.to_string(),
            Style::default().fg(ACCENT_SOFT),
        )]
    };

    if !comment_part.is_empty() {
        spans.push(Span::styled(
            comment_part.to_string(),
            Style::default().fg(TEXT_MUTED),
        ));
    }
    spans
}

fn split_inline_comment(line: &str) -> (&str, &str) {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single && (i == 0 || bytes[i - 1] != b'\\') => in_double = !in_double,
            b'#' if !in_single && !in_double && i > 0 && bytes[i - 1].is_ascii_whitespace() => {
                return line.split_at(i - 1);
            }
            _ => {}
        }
    }
    (line, "")
}

fn highlight_dockerfile_line(line: &str) -> Vec<Span<'static>> {
    let trimmed = line.trim_start();
    const KEYWORDS: &[&str] = &[
        "FROM",
        "WORKDIR",
        "COPY",
        "ADD",
        "RUN",
        "ENV",
        "ARG",
        "EXPOSE",
        "USER",
        "HEALTHCHECK",
        "CMD",
        "ENTRYPOINT",
        "LABEL",
        "VOLUME",
    ];
    if let Some((first_word, rest)) = trimmed.split_once(char::is_whitespace) {
        let upper = first_word.to_uppercase();
        if KEYWORDS.contains(&upper.as_str()) {
            let indent_len = line.len() - trimmed.len();
            let mut spans = vec![
                Span::raw(line[..indent_len].to_string()),
                Span::styled(
                    first_word.to_string(),
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
            ];
            spans.extend(highlight_shell_tokens(rest, false));
            return spans;
        }
    }
    vec![Span::styled(
        line.to_string(),
        Style::default().fg(ACCENT_SOFT),
    )]
}

fn highlight_yaml_line(line: &str) -> Vec<Span<'static>> {
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let indent = &line[..indent_len];
    if let Some(after_dash) = trimmed.strip_prefix("- ") {
        let mut spans = vec![
            Span::raw(indent.to_string()),
            Span::styled("- ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
        ];
        spans.extend(highlight_yaml_value_or_kv(after_dash));
        return spans;
    }
    let mut spans = vec![Span::raw(indent.to_string())];
    spans.extend(highlight_yaml_value_or_kv(trimmed));
    spans
}

fn highlight_yaml_value_or_kv(s: &str) -> Vec<Span<'static>> {
    if let Some(colon) = s.find(':') {
        let key = &s[..colon];
        let after = &s[colon + 1..];
        let valid_key = !key.is_empty()
            && !key.starts_with('"')
            && !key.starts_with('\'')
            && !key.contains(' ')
            && (after.is_empty() || after.starts_with(' '));
        if valid_key {
            let mut spans = vec![
                Span::styled(
                    key.to_string(),
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                ),
                Span::styled(":", Style::default().fg(BORDER_DIM)),
            ];
            if !after.is_empty() {
                spans.extend(highlight_scalar_value(after));
            }
            return spans;
        }
    }
    highlight_scalar_value(s)
}

fn highlight_scalar_value(val: &str) -> Vec<Span<'static>> {
    let trimmed = val.trim();
    let lead_len = val.len() - val.trim_start().len();
    let lead = &val[..lead_len];
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        return vec![
            Span::raw(lead.to_string()),
            Span::styled(trimmed.to_string(), Style::default().fg(SUCCESS)),
        ];
    }
    if matches!(trimmed, "true" | "false" | "null" | "yes" | "no")
        || (!trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-'))
    {
        return vec![
            Span::raw(lead.to_string()),
            Span::styled(trimmed.to_string(), Style::default().fg(AMBER)),
        ];
    }
    vec![Span::styled(
        val.to_string(),
        Style::default().fg(ACCENT_SOFT),
    )]
}

fn highlight_json_line(line: &str) -> Vec<Span<'static>> {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end_q) = rest.find('"') {
            let after_key = &rest[end_q + 1..];
            if let Some(colon_idx) = after_key.find(':') {
                if after_key[..colon_idx].trim().is_empty() {
                    let key_str = format!("\"{}\"", &rest[..end_q]);
                    let val_raw = &after_key[colon_idx + 1..];
                    let val_clean = val_raw.trim().trim_end_matches(',');
                    let trailing_comma = if val_raw.trim_end().ends_with(',') { "," } else { "" };
                    let lead = &val_raw[..val_raw.len() - val_raw.trim_start().len()];
                    let val_style = if val_clean.starts_with('"') {
                        Style::default().fg(SUCCESS)
                    } else if matches!(val_clean, "true" | "false" | "null")
                        || (!val_clean.is_empty()
                            && val_clean.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-'))
                    {
                        Style::default().fg(AMBER)
                    } else {
                        Style::default().fg(ACCENT_SOFT)
                    };
                    return vec![
                        Span::raw(indent.to_string()),
                        Span::styled(key_str, Style::default().fg(ACCENT)),
                        Span::styled(":", Style::default().fg(BORDER_DIM)),
                        Span::raw(lead.to_string()),
                        Span::styled(val_clean.to_string(), val_style),
                        Span::styled(trailing_comma.to_string(), Style::default().fg(BORDER_DIM)),
                    ];
                }
            }
        }
    }
    highlight_scalar_value(line)
}

fn highlight_shell_line(line: &str) -> Vec<Span<'static>> {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let mut spans = vec![Span::raw(indent.to_string())];
    let body = if let Some(after_prompt) = trimmed.strip_prefix("$ ") {
        spans.push(Span::styled(
            "$ ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
        after_prompt
    } else {
        trimmed
    };
    spans.extend(highlight_shell_tokens(body, true));
    spans
}

fn highlight_shell_tokens(s: &str, highlight_cmd: bool) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut first = highlight_cmd;
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            spans.push(Span::raw(s[start..i].to_string()));
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != q {
                if q == b'"' && bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            spans.push(Span::styled(s[start..i].to_string(), Style::default().fg(SUCCESS)));
            first = false;
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let tok = &s[start..i];
        let style = if first {
            first = false;
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else if tok.starts_with('-') && tok.len() > 1 {
            Style::default().fg(CYAN)
        } else if matches!(tok, "|" | "&&" | "||" | ">" | ">>" | "AS") {
            Style::default().fg(AMBER).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(ACCENT_SOFT)
        };
        spans.push(Span::styled(tok.to_string(), style));
    }
    spans
}

fn looks_like_log_or_http(trimmed: &str) -> bool {
    trimmed.contains("HTTP/1.")
        || trimmed.contains("HTTP/2")
        || trimmed.contains("ERROR")
        || trimmed.contains("WARN")
        || trimmed.contains("INFO")
        || trimmed.starts_with("GET ")
        || trimmed.starts_with("POST ")
        || trimmed.starts_with("PUT ")
        || trimmed.starts_with("DELETE ")
        || trimmed.starts_with("PATCH ")
}

fn highlight_log_or_http_line(line: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut i = 0;
    let bytes = line.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            spans.push(Span::raw(line[start..i].to_string()));
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let tok = &line[start..i];
        let clean = tok.trim_matches(|c: char| matches!(c, '[' | ']' | ':' | ','));
        let style = match clean {
            "ERROR" | "FATAL" | "CRIT" | "CRITICAL" => {
                Style::default().fg(ERROR).add_modifier(Modifier::BOLD)
            }
            "WARN" | "WARNING" => Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
            "INFO" => Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
            "DEBUG" => Style::default().fg(TEXT_MUTED),
            "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "HEAD" => {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            }
            _ => {
                if clean.len() == 3 && clean.bytes().all(|b| b.is_ascii_digit()) {
                    match clean.as_bytes()[0] {
                        b'2' => Style::default().fg(SUCCESS).add_modifier(Modifier::BOLD),
                        b'3' => Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
                        b'4' => Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
                        b'5' => Style::default().fg(ERROR).add_modifier(Modifier::BOLD),
                        _ => Style::default().fg(TEXT_PRIMARY),
                    }
                } else {
                    Style::default().fg(TEXT_PRIMARY)
                }
            }
        };
        spans.push(Span::styled(tok.to_string(), style));
    }
    spans
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.contains('|') && t.split('|').count() >= 2
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('-') || !t.contains('|') {
        return false;
    }
    t.chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn parse_table_cells(line: &str) -> Vec<String> {
    let mut t = line.trim();
    if let Some(rest) = t.strip_prefix('|') {
        t = rest;
    }
    if let Some(rest) = t.strip_suffix('|') {
        if !rest.ends_with('\\') {
            t = rest;
        }
    }

    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let mut chars = t.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cur.push('|');
            continue;
        }
        if ch == '`' {
            in_code = !in_code;
            cur.push(ch);
            continue;
        }
        if ch == '|' && !in_code {
            cells.push(cur.trim().to_string());
            cur.clear();
            continue;
        }
        cur.push(ch);
    }
    cells.push(cur.trim().to_string());
    cells
}

fn render_k8s_modal(f: &mut Frame, area: Rect, modal_state: &crate::app::K8sModalState) {
    let modal = centered_rect(area, 86, 16);
    f.render_widget(Clear, modal);

    let raw_title = if let Some(busy) = &modal_state.busy_profile {
        format!(" Kubernetes (/k8s)  [{busy}…] ")
    } else if modal_state.loading {
        " Kubernetes (/k8s)  [refreshing…] ".to_string()
    } else {
        format!(" Kubernetes (/k8s)  [{} profile(s)] ", modal_state.items.len())
    };
    let max_title_w = (modal.width as usize).saturating_sub(4).max(12);
    let title = truncate_to_width(&raw_title, max_title_w);

    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(BG_PANEL));

    let inner = block.inner(modal);
    f.render_widget(block, modal);
    if inner.height < 3 || inner.width < 12 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let header_raw = format!(
        "    {:<18} {:<12} {:<10} {:<10} {}",
        "PROFILE", "STATUS", "DRIVER", "VERSION", "CPU / MEM"
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate_to_width(&header_raw, chunks[0].width as usize),
            Style::default()
                .fg(TEXT_MUTED)
                .add_modifier(Modifier::BOLD),
        ))),
        chunks[0],
    );

    if let Some(err) = &modal_state.error {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!("  Minikube error: {err}"),
                Style::default().fg(ERROR),
            ))),
            chunks[1],
        );
    } else if modal_state.items.is_empty() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if modal_state.loading {
                    "  Loading Minikube profiles…"
                } else {
                    "  No Minikube profiles found. Ask BOX to start one."
                },
                Style::default().fg(TEXT_MUTED),
            ))),
            chunks[1],
        );
    } else {
        let mut list_items = Vec::with_capacity(modal_state.items.len());
        for (idx, p) in modal_state.items.iter().enumerate() {
            let selected = idx == modal_state.selected;
            let cursor = if selected { " ▸ " } else { "   " };
            let is_up = p.status.eq_ignore_ascii_case("Running");
            let status_color = if is_up { SUCCESS } else { TEXT_MUTED };
            let res_str = if p.cpus > 0 && p.memory_mb > 0 {
                format!("{}c / {} MiB", p.cpus, p.memory_mb)
            } else {
                "-".to_string()
            };
            let bg = if selected { BG_HIGHLIGHT } else { BG_PANEL };
            list_items.push(ListItem::new(Line::from(vec![
                Span::styled(
                    cursor,
                    Style::default()
                        .fg(ACCENT)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<18} ", truncate_to_width(&p.name, 18)),
                    Style::default()
                        .fg(TEXT_PRIMARY)
                        .bg(bg)
                        .add_modifier(if selected {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Span::styled(
                    format!("{:<12} ", truncate_to_width(&p.status, 12)),
                    Style::default().fg(status_color).bg(bg),
                ),
                Span::styled(
                    format!("{:<10} ", truncate_to_width(&p.driver, 10)),
                    Style::default().fg(ACCENT_SOFT).bg(bg),
                ),
                Span::styled(
                    format!("{:<10} ", truncate_to_width(&p.k8s_version, 10)),
                    Style::default().fg(CYAN).bg(bg),
                ),
                Span::styled(res_str, Style::default().fg(TEXT_MUTED).bg(bg)),
            ])));
        }
        f.render_widget(List::new(list_items), chunks[1]);
    }

    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " ↑/↓ select  •  s start  •  x stop  •  r refresh  •  Esc / q close",
            Style::default().fg(TEXT_MUTED),
        ))),
        chunks[2],
    );
}

fn render_markdown_table(
    first_prefix: &'static str,
    rows: &[Vec<String>],
    max_width: usize,
    out: &mut Vec<Line<'static>>,
) {
    if rows.is_empty() {
        return;
    }
    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
    let mut col_widths = vec![1usize; col_count];

    // Detect dockerfile_benchmark comparison table to append proportional size bars & highlight winner.
    let header_lower: Vec<String> = rows[0]
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let size_col = header_lower.iter().position(|h| h == "size");
    let status_col = header_lower.iter().position(|h| h == "status");
    let is_bench_table =
        header_lower.iter().any(|h| h == "variant") && size_col.is_some() && status_col.is_some();

    let row_bytes: Vec<Option<f64>> = if is_bench_table {
        let sc = size_col.unwrap_or(1);
        rows.iter()
            .enumerate()
            .map(|(i, r)| {
                if i == 0 {
                    None
                } else {
                    r.get(sc).and_then(|s| parse_human_bytes(s))
                }
            })
            .collect()
    } else {
        vec![None; rows.len()]
    };
    let max_bytes = row_bytes
        .iter()
        .copied()
        .flatten()
        .fold(0.0_f64, f64::max);

    const BAR_WIDTH: usize = 6;
    let display_rows: Vec<Vec<String>> = rows
        .iter()
        .enumerate()
        .map(|(r_idx, row)| {
            row.iter()
                .enumerate()
                .map(|(c_idx, cell)| {
                    if is_bench_table && r_idx > 0 && size_col == Some(c_idx) && max_bytes > 0.0 {
                        if let Some(b) = row_bytes[r_idx] {
                            let bar = render_size_bar(b, max_bytes, BAR_WIDTH);
                            return format!("{cell} {bar}");
                        }
                    }
                    cell.clone()
                })
                .collect()
        })
        .collect();

    for row in &display_rows {
        for (c, cell) in row.iter().enumerate() {
            let parsed = parse_inline_markdown(cell);
            let vis_w: usize = parsed.iter().map(|s| s.content.width()).sum();
            col_widths[c] = col_widths[c].max(vis_w);
        }
    }

    // Clamp total table width if terminal is narrow by shrinking the widest columns first.
    let overhead = col_count * 4 + 1;
    let avail = max_width.saturating_sub(overhead);
    let mut total_w: usize = col_widths.iter().sum();
    while total_w > avail {
        let Some((idx, &w)) = col_widths.iter().enumerate().max_by_key(|&(_, &w)| w) else {
            break;
        };
        if w <= 3 {
            break;
        }
        col_widths[idx] -= 1;
        total_w -= 1;
    }

    let make_border = |left: &str, mid: &str, right: &str| -> String {
        let segs: Vec<String> = col_widths.iter().map(|&w| "─".repeat(w + 3)).collect();
        format!("{left}{}{right}", segs.join(mid))
    };

    out.push(Line::from(vec![
        Span::styled(first_prefix, Style::default().fg(BORDER_DIM)),
        Span::styled(make_border("┌", "┬", "┐"), Style::default().fg(BORDER_DIM)),
    ]));

    for (r_idx, row) in display_rows.iter().enumerate() {
        let is_winner_row = is_bench_table
            && r_idx > 0
            && status_col
                .and_then(|sc| row.get(sc))
                .is_some_and(|s| s.to_ascii_lowercase().contains("winner"));
        let mut spans = vec![
            Span::styled("      ", Style::default().fg(BORDER_DIM)),
            Span::styled("│", Style::default().fg(BORDER_DIM)),
        ];
        for (c_idx, &w) in col_widths.iter().enumerate() {
            let raw_cell = row.get(c_idx).map(String::as_str).unwrap_or("");
            let base = if r_idx == 0 {
                Style::default()
                    .fg(ACCENT_SOFT)
                    .add_modifier(Modifier::BOLD)
            } else if is_winner_row {
                Style::default().fg(SUCCESS).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT_PRIMARY)
            };
            let cell_spans = parse_inline_with_base(raw_cell, base);
            let vis_w: usize = cell_spans.iter().map(|s| s.content.width()).sum();

            spans.push(Span::raw(" "));
            if vis_w <= w {
                spans.extend(cell_spans);
                spans.push(Span::raw(" ".repeat(w - vis_w + 2)));
            } else {
                // Truncate gracefully to fit column width
                let plain: String = cell_spans.iter().map(|s| s.content.as_ref()).collect();
                let mut clipped = String::new();
                let mut cw = 0;
                for ch in plain.chars() {
                    let ch_w = ch.width().unwrap_or(0);
                    if cw + ch_w + 1 > w {
                        clipped.push('…');
                        cw += 1;
                        break;
                    }
                    clipped.push(ch);
                    cw += ch_w;
                }
                spans.push(Span::styled(clipped, base));
                spans.push(Span::raw(" ".repeat(w.saturating_sub(cw) + 2)));
            }
            spans.push(Span::styled("│", Style::default().fg(BORDER_DIM)));
        }
        out.push(Line::from(spans));

        if r_idx == 0 && rows.len() > 1 {
            out.push(Line::from(vec![
                Span::styled("      ", Style::default().fg(BORDER_DIM)),
                Span::styled(make_border("├", "┼", "┤"), Style::default().fg(BORDER_DIM)),
            ]));
        }
    }

    out.push(Line::from(vec![
        Span::styled("      ", Style::default().fg(BORDER_DIM)),
        Span::styled(make_border("└", "┴", "┘"), Style::default().fg(BORDER_DIM)),
    ]));
}

fn parse_human_bytes(raw: &str) -> Option<f64> {
    let mut parts = raw.trim().split_whitespace();
    let num: f64 = parts.next()?.parse().ok()?;
    let unit = parts.next()?.to_ascii_lowercase();
    let mult = match unit.as_str() {
        "b" => 1.0,
        "kib" | "kb" => 1024.0,
        "mib" | "mb" => 1024.0 * 1024.0,
        "gib" | "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some(num * mult)
}

fn render_size_bar(bytes: f64, max_bytes: f64, width: usize) -> String {
    if max_bytes <= 0.0 || width == 0 {
        return String::new();
    }
    let ratio = (bytes / max_bytes).clamp(0.0, 1.0);
    let filled = (ratio * width as f64).round().clamp(1.0, width as f64) as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

/// Word-wrap styled spans within `max_width` while keeping a consistent left gutter.
/// Keeps adjacent non-whitespace spans (e.g. `(` + `` `code` `` + `)`) together as one word cluster.
fn push_wrapped_spans(
    first_prefix: &'static str,
    rest_prefix: &'static str,
    spans: Vec<Span<'static>>,
    max_width: usize,
    out: &mut Vec<Line<'static>>,
) {
    push_wrapped_spans_with_bar(first_prefix, rest_prefix, None, spans, max_width, out);
}

fn push_wrapped_spans_with_bar(
    first_prefix: &'static str,
    rest_prefix: &'static str,
    bar: Option<(&'static str, Style)>,
    spans: Vec<Span<'static>>,
    max_width: usize,
    out: &mut Vec<Line<'static>>,
) {
    push_wrapped_spans_inner(
        first_prefix,
        Style::default().fg(BORDER_DIM),
        rest_prefix,
        bar,
        spans,
        max_width,
        out,
    );
}

fn push_wrapped_spans_styled(
    first_prefix: &'static str,
    first_prefix_style: Style,
    rest_prefix: &'static str,
    spans: Vec<Span<'static>>,
    max_width: usize,
    out: &mut Vec<Line<'static>>,
) {
    push_wrapped_spans_inner(
        first_prefix,
        first_prefix_style,
        rest_prefix,
        None,
        spans,
        max_width,
        out,
    );
}

fn push_wrapped_spans_inner(
    first_prefix: &'static str,
    first_prefix_style: Style,
    rest_prefix: &'static str,
    bar: Option<(&'static str, Style)>,
    spans: Vec<Span<'static>>,
    max_width: usize,
    out: &mut Vec<Line<'static>>,
) {
    let make_prefix = |is_first: bool| -> Vec<Span<'static>> {
        let mut v = if is_first {
            vec![Span::styled(first_prefix, first_prefix_style)]
        } else {
            vec![Span::styled(rest_prefix, Style::default().fg(BORDER_DIM))]
        };
        if let Some((bar_str, bar_style)) = bar {
            v.push(Span::styled(bar_str, bar_style));
        }
        v
    };

    if spans.is_empty() {
        out.push(Line::from(make_prefix(true)));
        return;
    }

    // Group into whitespace tokens and non-whitespace word clusters (preserving per-segment styles)
    enum Cluster {
        Space(Vec<(String, Style)>),
        Word(Vec<(String, Style)>),
    }

    let mut clusters: Vec<Cluster> = Vec::new();
    for span in spans {
        let style = span.style;
        let mut cur = String::new();
        let mut cur_ws: Option<bool> = None;

        let flush = |buf: String, is_ws: bool, clusters: &mut Vec<Cluster>| {
            if buf.is_empty() {
                return;
            }
            if is_ws {
                match clusters.last_mut() {
                    Some(Cluster::Space(seg)) => seg.push((buf, style)),
                    _ => clusters.push(Cluster::Space(vec![(buf, style)])),
                }
            } else {
                match clusters.last_mut() {
                    Some(Cluster::Word(seg)) => seg.push((buf, style)),
                    _ => clusters.push(Cluster::Word(vec![(buf, style)])),
                }
            }
        };

        for ch in span.content.chars() {
            let is_ws = ch.is_whitespace();
            if cur_ws == Some(is_ws) || cur_ws.is_none() {
                cur.push(ch);
                cur_ws = Some(is_ws);
            } else {
                flush(std::mem::take(&mut cur), cur_ws.unwrap_or(false), &mut clusters);
                cur.push(ch);
                cur_ws = Some(is_ws);
            }
        }
        flush(cur, cur_ws.unwrap_or(false), &mut clusters);
    }

    let mut current_spans: Vec<Span<'static>> = make_prefix(true);
    let mut current_w = 0usize;

    for cluster in clusters {
        let (segs, is_ws) = match cluster {
            Cluster::Space(s) => (s, true),
            Cluster::Word(s) => (s, false),
        };
        let cw: usize = segs.iter().map(|(t, _)| t.width()).sum();

        if current_w > 0 && current_w + cw > max_width {
            out.push(Line::from(current_spans));
            current_spans = make_prefix(false);
            current_w = 0;
            if is_ws {
                continue;
            }
        }

        // Break oversized single tokens (URLs, sha256 digests, long paths >= 20 cols) at char
        // boundaries so they never clip past the right edge of the terminal.
        if !is_ws && current_w == 0 && cw > max_width && cw >= 20 && max_width > 0 {
            for (t, style) in segs {
                let mut chunk = String::new();
                for ch in t.chars() {
                    let ch_w = ch.width().unwrap_or(0);
                    if current_w > 0 && current_w + ch_w > max_width {
                        if !chunk.is_empty() {
                            current_spans.push(Span::styled(std::mem::take(&mut chunk), style));
                        }
                        out.push(Line::from(current_spans));
                        current_spans = make_prefix(false);
                        current_w = 0;
                    }
                    chunk.push(ch);
                    current_w += ch_w;
                }
                if !chunk.is_empty() {
                    current_spans.push(Span::styled(chunk, style));
                }
            }
            continue;
        }

        current_w += cw;
        for (t, style) in segs {
            current_spans.push(Span::styled(t, style));
        }
    }

    out.push(Line::from(current_spans));
}

fn parse_inline_markdown(text: &str) -> Vec<Span<'static>> {
    parse_inline_with_base(text, Style::default().fg(TEXT_PRIMARY))
}

fn parse_inline_with_base(text: &str, base_style: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(end) = text[i + 1..].find('`') {
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), base_style));
                }
                let code = text[i + 1..i + 1 + end].to_string();
                let code_style = base_style.fg(ACCENT_SOFT).bg(BG_HIGHLIGHT);
                spans.push(Span::styled(code, code_style));
                i += end + 2;
                continue;
            }
        }

        // Bold: **...** (recursively parses inner `code` spans)
        if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'*' {
            if let Some(end) = text[i + 2..].find("**") {
                if !buf.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut buf), base_style));
                }
                let bold_style = base_style.add_modifier(Modifier::BOLD);
                spans.extend(parse_inline_with_base(&text[i + 2..i + 2 + end], bold_style));
                i += end + 4;
                continue;
            }
        }

        // Italic: *...*
        if bytes[i] == b'*' {
            let after = &text[i + 1..];
            if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
                if let Some(end) = after.find('*').filter(|&e| {
                    e > 0
                        && !after[..e].ends_with(char::is_whitespace)
                        && !after[e + 1..].starts_with('*')
                }) {
                    if !buf.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut buf), base_style));
                    }
                    let italic_style = base_style.add_modifier(Modifier::ITALIC);
                    spans.extend(parse_inline_with_base(&after[..end], italic_style));
                    i += end + 2;
                    continue;
                }
            }
        }

        let ch = text[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    if !buf.is_empty() {
        spans.push(Span::styled(buf, base_style));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_code_inside_bold() {
        let spans = parse_inline_markdown("**clear `Dockerfile` now**");
        let texts: Vec<&str> = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(texts, vec!["clear ", "Dockerfile", " now"]);
        assert!(spans[1].style.add_modifier == Modifier::BOLD);
        assert_eq!(spans[1].style.bg, Some(BG_HIGHLIGHT));
    }

    #[test]
    fn keeps_parens_with_inline_code_on_wrap() {
        let spans = parse_inline_markdown("Based on (`box-demo-api`), ok");
        let mut out = Vec::new();
        push_wrapped_spans("   ⎿  ", "      ", spans, 12, &mut out);
        let rendered: Vec<String> = out
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect();
        assert!(rendered.iter().any(|line| line.contains("(`box-demo-api`),") || line.contains("(box-demo-api),")));
    }

    #[test]
    fn renders_markdown_table_with_box_borders() {
        let md = "| File | Purpose |\n|---|---|\n| `app.py` | HTTP server |";
        let mut out = Vec::new();
        render_markdown_detail(md, 80, &mut out);
        let rendered: Vec<String> = out
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect();
        assert!(rendered.iter().any(|l| l.contains('┌') && l.contains('┬')));
        assert!(rendered.iter().any(|l| l.contains("app.py") && l.contains("HTTP server")));
        assert!(rendered.iter().any(|l| l.contains('└') && l.contains('┴')));
    }

    #[test]
    fn table_cells_ignore_pipes_inside_backticks_and_escaped() {
        let cells = parse_table_cells("| Info | Redundant `|| exit 1` and a\\|b |");
        assert_eq!(cells, vec!["Info", "Redundant `|| exit 1` and a|b"]);
    }

    #[test]
    fn parses_single_asterisk_italic() {
        let spans = parse_inline_markdown("in image *and* compose");
        let texts: Vec<&str> = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(texts, vec!["in image ", "and", " compose"]);
        assert!(spans[1].style.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn centered_rect_stays_within_small_area() {
        let small = Rect::new(0, 0, 20, 6);
        let modal = centered_rect(small, 72, 16);
        assert!(modal.x + modal.width <= small.width);
        assert!(modal.y + modal.height <= small.height);
    }

    #[test]
    fn clamp_context_cells_preserves_nonzero_sys_bucket() {
        let (mut sys, mut convo, mut tool) = (2, 25, 25);
        clamp_context_cells(&mut sys, &mut convo, &mut tool, 40);
        assert_eq!(sys + convo + tool, 40);
        assert!(sys >= 1);
    }

    #[test]
    fn preserves_nested_bullet_indentation() {
        let mut out = Vec::new();
        render_markdown_detail("- parent\n  - child", 60, &mut out);
        let lines: Vec<String> = out
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(lines[1].contains("  • child"), "got: {:?}", lines);
    }

    #[test]
    fn truncate_and_tail_respect_width() {
        assert_eq!(truncate_to_width("abcdef", 4), "abc…");
        assert_eq!(tail_to_width("https://example.com/v1/chat", 10), "…m/v1/chat");
    }

    #[test]
    fn parses_subagent_step_roles_and_phases() {
        assert_eq!(parse_subagent_step("subagent[backend:plan]"), Some(("backend", Some("plan"))));
        assert_eq!(parse_subagent_step("subagent[db:exec]"), Some(("db", Some("exec"))));
        assert_eq!(parse_subagent_step("subagent[watcher]"), Some(("watcher", Some("watch"))));
        assert_eq!(parse_subagent_step("subagent[reviewer]"), Some(("reviewer", None)));
        assert_eq!(parse_subagent_step("docker_build"), None);
    }

    #[test]
    fn highlights_yaml_json_shell_and_http() {
        let yaml = highlight_code_line("  restart: \"always\" # policy", "yaml");
        assert!(yaml.iter().any(|s| s.content == "restart" && s.style.fg == Some(ACCENT)));
        assert!(yaml.iter().any(|s| s.content == "\"always\"" && s.style.fg == Some(SUCCESS)));
        assert!(yaml.iter().any(|s| s.content.contains("# policy") && s.style.fg == Some(TEXT_MUTED)));

        let json = highlight_code_line("  \"healthy\": true,", "json");
        assert!(json.iter().any(|s| s.content == "\"healthy\"" && s.style.fg == Some(ACCENT)));
        assert!(json.iter().any(|s| s.content == "true" && s.style.fg == Some(AMBER)));

        let sh = highlight_code_line("$ docker build -t app \"a # b\"", "bash");
        assert!(sh.iter().any(|s| s.content == "-t" && s.style.fg == Some(CYAN)));
        assert!(sh.iter().any(|s| s.content == "\"a # b\"" && s.style.fg == Some(SUCCESS)));

        let log = highlight_code_line("ERROR GET /health 503", "log");
        assert!(log.iter().any(|s| s.content == "ERROR" && s.style.fg == Some(ERROR)));
        assert!(log.iter().any(|s| s.content == "GET" && s.style.fg == Some(ACCENT)));
        assert!(log.iter().any(|s| s.content == "503" && s.style.fg == Some(ERROR)));
    }

    #[test]
    fn sparkline_caps_sample_width() {
        let samples: Vec<f64> = (0..40).map(|i| i as f64).collect();
        let spark = render_cpu_sparkline(&samples);
        assert_eq!(spark.chars().count(), 16);
    }

    #[test]
    fn counts_visual_wrapped_lines() {
        assert_eq!(count_visual_lines("1234567890\nhi", 4), 4);
        assert_eq!(count_visual_lines("short\n\nline", 10), 3);
    }

    #[test]
    fn shimmer_spans_batches_color_runs_without_losing_text() {
        let text = "Thinking (step 2)…";
        let spans = shimmer_spans(text, 4);
        let joined: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(joined, text);
        assert!(spans.len() <= 5);
    }

    #[test]
    fn wraps_long_code_and_keeps_left_border_bar() {
        let md = "```bash\necho verylongtokenwithoutanyspaces1234567890abcdef\n```";
        let mut out = Vec::new();
        render_markdown_detail(md, 32, &mut out);
        let rendered: Vec<String> = out
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let code_lines: Vec<&String> = rendered.iter().filter(|l| l.contains('│')).collect();
        assert!(code_lines.len() >= 2, "expected wrapped code lines, got: {rendered:?}");
    }

    #[test]
    fn trims_leading_blank_lines_before_prefix() {
        let mut out = Vec::new();
        render_markdown_detail("\n\nHello world", 60, &mut out);
        let first: String = out[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(first.contains("⎿") && first.contains("Hello world"), "got: {first:?}");
    }

    #[test]
    fn table_stops_before_non_piped_prose() {
        let md = "| A | B |\n|---|---|\n| 1 | 2 |\nuse a || b here";
        let mut out = Vec::new();
        render_markdown_detail(md, 60, &mut out);
        let rendered: Vec<String> = out
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let last = rendered.last().unwrap();
        assert!(!last.contains('│') && last.contains("use a || b"), "got: {rendered:?}");
    }

    #[test]
    fn italic_does_not_match_trailing_space_before_star() {
        let spans = parse_inline_markdown("*a * b");
        assert!(spans.iter().all(|s| !s.style.add_modifier.contains(Modifier::ITALIC)));
    }

    #[test]
    fn formats_elapsed_seconds_and_minutes() {
        assert_eq!(format_elapsed(4.26), "4.3s");
        assert_eq!(format_elapsed(59.9), "59.9s");
        assert_eq!(format_elapsed(60.0), "1m00s");
        assert_eq!(format_elapsed(124.7), "2m04s");
    }

    #[test]
    fn renders_benchmark_table_with_size_bars_and_winner_highlight() {
        assert_eq!(parse_human_bytes("11.5 MiB"), Some(11.5 * 1024.0 * 1024.0));
        assert_eq!(parse_human_bytes("2.00 GiB"), Some(2.0 * 1024.0 * 1024.0 * 1024.0));
        assert_eq!(parse_human_bytes("-"), None);

        let md = "| Variant | Size | Build | Layers | Startup | Status |\n| :--- | :--- | :--- | :--- | :--- | :--- |\n| alpine | 11.5 MiB | 0.4s | 2 | 120ms | winner |\n| slim | 97.5 MiB | 0.8s | 9 | 300ms | ok |";
        let mut out = Vec::new();
        render_markdown_detail(md, 100, &mut out);
        let winner_line = out
            .iter()
            .find(|l| l.spans.iter().any(|s| s.content.contains("alpine")))
            .expect("missing winner row");
        let winner_text: String = winner_line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(winner_text.contains('█') && winner_text.contains('░'), "got: {winner_text}");
        assert!(
            winner_line
                .spans
                .iter()
                .any(|s| s.content.contains("winner") && s.style.fg == Some(SUCCESS)),
            "winner row should be highlighted in SUCCESS green"
        );
    }
}
