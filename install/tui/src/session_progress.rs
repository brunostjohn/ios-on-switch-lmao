// SPDX-License-Identifier: GPL-3.0-or-later
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Gauge, Paragraph, Wrap};
use switch_session::{ActiveRunState, LogLevel, RunOutcome, StageStatus, format_duration};

use crate::screens::{panel, render_notice};
use crate::session_runner::SessionUiState;
use crate::theme;

pub(crate) fn render_progress_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    let Some(run) = state.snapshot.run.as_ref() else {
        let block = panel("Install");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled("No active installation.", theme::muted()))).block(block),
            area,
        );
        return;
    };

    match &run.outcome {
        RunOutcome::Running => render_running(frame, area, state, run, compact),
        RunOutcome::Done {
            ejected,
            preserved_note,
            next_steps,
            log_path,
        } => render_done(
            frame,
            area,
            state,
            run,
            *ejected,
            preserved_note,
            next_steps,
            log_path.as_deref(),
            compact,
        ),
        RunOutcome::Failed {
            title,
            message,
            failed_stage,
            card_state,
            log_path,
        } => render_failed(
            frame,
            area,
            state,
            run,
            title,
            message,
            failed_stage,
            card_state,
            log_path.as_deref(),
            compact,
        ),
        RunOutcome::Cancelled { message, log_path } => {
            render_cancelled(frame, area, state, run, message, log_path.as_deref(), compact);
        }
    }
}

fn render_running(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, run: &ActiveRunState, compact: bool) {
    let banner_h = if run.irreversible_entered { 2 } else { 0 };
    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(banner_h),
            Constraint::Length(3),
            Constraint::Min(6),
            Constraint::Length(notice_h),
        ])
        .split(area);

    if run.irreversible_entered {
        let banner = Line::from(vec![
            Span::styled("WARNING: ", theme::err_bold()),
            Span::styled(
                "Card writes are in progress. Do NOT unplug the microSD card or interrupt!",
                theme::warn_bold(),
            ),
        ]);
        frame.render_widget(Paragraph::new(banner).wrap(Wrap { trim: true }), chunks[0]);
    }

    render_active_gauge(frame, chunks[1], state, run);

    let stage_rows = (run.stages.len() as u16).saturating_add(2);
    let body_h = chunks[2].height;
    let stages_h = if compact {
        stage_rows.clamp(4, body_h.saturating_sub(3).max(4))
    } else {
        stage_rows.clamp(5, (body_h * 55 / 100).max(5))
    };
    let lower = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(stages_h), Constraint::Min(3)])
        .split(chunks[2]);

    render_stages(frame, lower[0], state, run);
    render_log_tail(frame, lower[1], state, run);
    render_notice(frame, chunks[3], state.notice.as_deref());
}

fn render_active_gauge(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, run: &ActiveRunState) {
    let overall_pct = (run.overall_fraction() * 100.0).round() as u32;
    let elapsed = format_duration(run.total_elapsed());
    let Some(stage) = run.active_stage() else {
        let line = Line::from(vec![
            Span::styled(state.spinner_frame(), theme::accent()),
            Span::raw(" Starting installation..."),
        ]);
        frame.render_widget(
            Paragraph::new(line).block(panel(&format!("Install · {overall_pct}% · {elapsed}"))),
            area,
        );
        return;
    };

    let title = match stage.substage.as_deref() {
        Some(sub) => format!("{} [{sub}] · {overall_pct}% · {elapsed}", stage.label),
        None => format!("{} · {overall_pct}% · {elapsed}", stage.label),
    };

    let ratio = if stage.total.is_some_and(|t| t > 0) {
        f64::from(stage.fraction()).clamp(0.0, 1.0)
    } else {
        f64::from(run.overall_fraction()).clamp(0.0, 1.0)
    };
    let summary = stage.progress_summary();
    let label = if stage.detail.is_empty() {
        summary
    } else if summary.is_empty() {
        stage.detail.clone()
    } else {
        format!("{summary} · {}", stage.detail)
    };

    let gauge = Gauge::default()
        .block(panel(&title))
        .gauge_style(if run.irreversible_entered {
            theme::warn()
        } else {
            theme::accent()
        })
        .ratio(ratio)
        .label(label);
    frame.render_widget(gauge, area);
}

fn render_stages(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, run: &ActiveRunState) {
    let visible = area.height.saturating_sub(2) as usize;
    let total = run.stages.len();
    let active_idx = run
        .stages
        .iter()
        .position(|s| s.status == StageStatus::Active)
        .unwrap_or_else(|| total.saturating_sub(1));
    let start = if total <= visible {
        0
    } else {
        active_idx
            .saturating_sub(visible / 2)
            .min(total.saturating_sub(visible))
    };

    let lines: Vec<Line<'_>> = run
        .stages
        .iter()
        .skip(start)
        .take(visible)
        .map(|stage| {
            let (glyph, glyph_style, label_style) = match stage.status {
                StageStatus::Pending => ("○", theme::muted(), theme::muted()),
                StageStatus::Active => (state.spinner_frame(), theme::accent(), theme::heading()),
                StageStatus::Done => ("✓", theme::ok_bold(), theme::ok()),
                StageStatus::Failed => ("✗", theme::err_bold(), theme::err_bold()),
                StageStatus::Skipped => ("-", theme::muted(), theme::dimmed()),
            };
            let metric = stage.compact_metric();
            let mut spans = vec![
                Span::styled(glyph, glyph_style),
                Span::raw(" "),
                Span::styled(stage.label.as_str(), label_style),
            ];
            if !metric.is_empty() {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(
                    metric,
                    if stage.status == StageStatus::Active {
                        theme::accent()
                    } else if stage.status == StageStatus::Failed {
                        theme::err_bold()
                    } else {
                        theme::muted()
                    },
                ));
            }
            if stage.status == StageStatus::Active {
                if let Some(sub) = &stage.substage {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(format!("[{sub}]"), theme::accent()));
                }
                let summary = stage.progress_summary();
                if !summary.is_empty() {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(summary, theme::muted()));
                }
            }
            Line::from(spans)
        })
        .collect();

    let title = format!("Stages ({})", format_duration(run.total_elapsed()));
    frame.render_widget(Paragraph::new(lines).block(panel(&title)), area);
}

fn render_log_tail(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, run: &ActiveRunState) {
    let inner_rows = area.height.saturating_sub(2) as usize;
    let (start, end) = state.visible_log_slice(inner_rows);
    let lines: Vec<Line<'_>> = run
        .logs
        .iter()
        .skip(start)
        .take(end.saturating_sub(start))
        .map(|entry| {
            let style = match entry.level {
                LogLevel::Error => theme::err(),
                LogLevel::Warn => theme::warn(),
                LogLevel::Milestone => theme::heading(),
                LogLevel::Info => theme::muted(),
            };
            Line::from(Span::styled(entry.message.as_str(), style))
        })
        .collect();

    let title = if state.follow_logs {
        format!("Log ({} lines)", run.logs.len())
    } else {
        format!("Log (paused, line {end}/{})", run.logs.len())
    };
    frame.render_widget(Paragraph::new(lines).block(panel(&title)), area);
}

#[allow(clippy::too_many_arguments)]
fn render_done(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &SessionUiState,
    run: &ActiveRunState,
    ejected: bool,
    preserved_note: &str,
    next_steps: &[String],
    log_path: Option<&str>,
    compact: bool,
) {
    let summary_h = if compact { 6 } else { 8 };
    let steps_h = (next_steps.len() as u16 + 2).clamp(4, 7);
    let has_logs = !run.logs.is_empty() && area.height >= summary_h + steps_h + 4;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(if has_logs {
            vec![
                Constraint::Length(summary_h),
                Constraint::Length(steps_h),
                Constraint::Min(4),
            ]
        } else {
            vec![Constraint::Length(summary_h), Constraint::Min(4)]
        })
        .split(area);

    let ok_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border_ok())
        .title(Span::styled(" Installation Complete ", theme::ok_bold()));

    let eject_line = if ejected {
        Line::from(vec![
            Span::styled("✓ ", theme::ok_bold()),
            Span::styled("The microSD card has been safely ejected.", theme::ok()),
        ])
    } else {
        Line::from(vec![
            Span::styled("! ", theme::warn_bold()),
            Span::styled("Safely eject the microSD card before removing it.", theme::warn()),
        ])
    };

    let mut summary_lines = vec![
        Line::from(vec![
            Span::styled("Target: ", theme::muted()),
            Span::styled(run.device_path.as_str(), theme::heading()),
        ]),
        Line::from(Span::styled(preserved_note, theme::muted())),
        eject_line,
    ];
    if let Some(path) = log_path {
        summary_lines.push(Line::from(vec![
            Span::styled("Log file: ", theme::muted()),
            Span::styled(path, theme::accent()),
        ]));
    }
    frame.render_widget(
        Paragraph::new(summary_lines).block(ok_block).wrap(Wrap { trim: true }),
        chunks[0],
    );

    let step_lines: Vec<Line<'_>> = next_steps
        .iter()
        .enumerate()
        .map(|(idx, step)| {
            Line::from(vec![
                Span::styled(format!("{}. ", idx + 1), theme::accent()),
                Span::raw(step.as_str()),
            ])
        })
        .collect();
    frame.render_widget(
        Paragraph::new(step_lines)
            .block(panel("Next Steps"))
            .wrap(Wrap { trim: true }),
        chunks[1],
    );

    if has_logs {
        render_log_tail(frame, chunks[2], state, run);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_failed(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &SessionUiState,
    run: &ActiveRunState,
    title: &str,
    message: &str,
    failed_stage: &str,
    card_state: &str,
    log_path: Option<&str>,
    compact: bool,
) {
    let has_logs = !run.logs.is_empty() && area.height >= 12;
    let (err_area, log_area) = if has_logs {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(if compact { 7 } else { 9 }), Constraint::Min(4)])
            .split(area);
        (split[0], Some(split[1]))
    } else {
        (area, None)
    };

    let err_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border_err())
        .title(Span::styled(format!(" {title} "), theme::err_bold()));

    let mut lines = vec![
        Line::from(Span::styled(message, theme::err_bold())),
        Line::from(vec![
            Span::styled("Failed stage: ", theme::muted()),
            Span::raw(failed_stage),
        ]),
        Line::from(vec![
            Span::styled("Card state: ", theme::muted()),
            Span::styled(card_state, theme::warn()),
        ]),
    ];
    if let Some(path) = log_path {
        lines.push(Line::from(vec![
            Span::styled("Log file: ", theme::muted()),
            Span::styled(path, theme::accent()),
        ]));
    }

    frame.render_widget(
        Paragraph::new(lines).block(err_block).wrap(Wrap { trim: true }),
        err_area,
    );
    if let Some(rect) = log_area {
        render_log_tail(frame, rect, state, run);
    }
}

fn render_cancelled(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &SessionUiState,
    run: &ActiveRunState,
    message: &str,
    log_path: Option<&str>,
    compact: bool,
) {
    let has_logs = !run.logs.is_empty() && area.height >= 10;
    let (top_area, log_area) = if has_logs {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(if compact { 5 } else { 6 }), Constraint::Min(4)])
            .split(area);
        (split[0], Some(split[1]))
    } else {
        (area, None)
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border_warn())
        .title(Span::styled(" Installation Cancelled ", theme::warn_bold()));

    let mut lines = vec![Line::from(Span::styled(message, theme::warn()))];
    if let Some(path) = log_path {
        lines.push(Line::from(vec![
            Span::styled("Log file: ", theme::muted()),
            Span::styled(path, theme::accent()),
        ]));
    }
    frame.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: true }), top_area);
    if let Some(rect) = log_area {
        render_log_tail(frame, rect, state, run);
    }
}
