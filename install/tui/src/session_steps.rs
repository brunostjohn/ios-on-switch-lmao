// SPDX-License-Identifier: GPL-3.0-or-later
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap};
use switch_session::{CardOption, Mode, format_bytes, format_gib};

use crate::screens::{panel, render_notice};
use crate::session_runner::SessionUiState;
use crate::theme;

pub(crate) fn render_setup_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    let shortfall = state.snapshot.host_space_shortfall();
    let warn_h = if shortfall.is_some() { 3 } else { 0 };
    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let mode_h = if compact { 5 } else { 7 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(mode_h),
            Constraint::Min(4),
            Constraint::Length(warn_h),
            Constraint::Length(notice_h),
        ])
        .split(area);

    let mode_focused = state.setup_cursor < Mode::ALL.len();
    let mode_items: Vec<ListItem<'_>> = Mode::ALL
        .iter()
        .enumerate()
        .map(|(i, &mode)| {
            let usability = state
                .snapshot
                .selected_card()
                .map_or(Ok(()), |c| c.usable_for_mode(mode));
            let avail = usability.is_ok();
            let focused = i == state.setup_cursor;
            let active = state.snapshot.mode == mode;
            let marker = if focused {
                "▸ "
            } else if active {
                "• "
            } else {
                "  "
            };
            let style = if !avail {
                theme::dimmed()
            } else if focused || active {
                theme::selected_row()
            } else {
                theme::heading()
            };
            let detail = match usability {
                Ok(()) => mode.summary().to_owned(),
                Err(reason) => reason,
            };
            let mut lines = vec![Line::from(vec![
                Span::styled(marker, style),
                Span::styled(format!("{}. {}", i + 1, mode.label()), style),
            ])];
            if !compact {
                lines.push(Line::from(vec![
                    Span::raw("     "),
                    Span::styled(detail, theme::muted()),
                ]));
            }
            ListItem::new(lines)
        })
        .collect();
    let mode_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if mode_focused {
            theme::border_focused()
        } else {
            theme::border()
        })
        .title(Span::styled(" Operation ", theme::heading()));
    let mut mode_state = ListState::default();
    if mode_focused {
        mode_state.select(Some(state.setup_cursor));
    }
    frame.render_stateful_widget(List::new(mode_items).block(mode_block), chunks[0], &mut mode_state);

    if state.snapshot.mode.needs_build() {
        let build_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(if !mode_focused {
                theme::border_focused()
            } else {
                theme::border()
            })
            .title(Span::styled(" iPadOS Release ", theme::heading()));
        if state.snapshot.builds.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "No iPadOS releases loaded. Press 'r' to refresh or switch to Partition microSD.",
                    theme::muted(),
                )))
                .block(build_block)
                .wrap(Wrap { trim: true }),
                chunks[1],
            );
        } else {
            let build_items: Vec<ListItem<'_>> = state
                .snapshot
                .builds
                .iter()
                .enumerate()
                .map(|(i, build)| {
                    let focused = state.setup_cursor == Mode::ALL.len() + i;
                    let active = state.snapshot.selected_build_id.as_deref() == Some(build.id.as_str());
                    let supported = build.is_supported();
                    let marker = if focused {
                        "▸ "
                    } else if active {
                        "• "
                    } else {
                        "  "
                    };
                    let style = if !supported {
                        theme::dimmed()
                    } else if focused || active {
                        theme::selected_row()
                    } else {
                        theme::heading()
                    };
                    let mut lines = vec![Line::from(vec![
                        Span::styled(marker, style),
                        Span::styled(build.label.as_str(), style),
                        Span::raw("  "),
                        Span::styled(
                            format!("{} · {} · {}", build.id, build.product, build.release_tag),
                            theme::muted(),
                        ),
                    ])];
                    if !compact {
                        let note = build
                            .unsupported_reason
                            .as_deref()
                            .unwrap_or(build.download_summary.as_str());
                        lines.push(Line::from(vec![
                            Span::raw("  "),
                            Span::styled(note, if supported { theme::muted() } else { theme::warn() }),
                        ]));
                    }
                    ListItem::new(lines)
                })
                .collect();
            let mut build_state = ListState::default();
            if !mode_focused {
                build_state.select(Some(state.setup_cursor.saturating_sub(Mode::ALL.len())));
            }
            frame.render_stateful_widget(List::new(build_items).block(build_block), chunks[1], &mut build_state);
        }
    } else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Partition-only mode creates a 16 MiB-aligned iOS-setup slot without downloading an IPSW.",
                theme::muted(),
            )))
            .block(panel("iPadOS Release"))
            .wrap(Wrap { trim: true }),
            chunks[1],
        );
    }

    if let Some(sf) = shortfall {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::border_warn())
            .title(Span::styled(" Low Host Disk Space ", theme::warn_bold()));
        let line = Line::from(Span::styled(
            format!(
                "Need {} temporary space, only {} available ({} more needed). Press 'r' to recheck.",
                format_gib(sf.required_bytes),
                format_bytes(sf.available_bytes),
                format_bytes(sf.deficit_bytes()),
            ),
            theme::warn(),
        ));
        frame.render_widget(Paragraph::new(line).block(block).wrap(Wrap { trim: true }), chunks[2]);
    }
    render_notice(frame, chunks[3], state.notice.as_deref());
}

pub(crate) fn render_size_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    let Some(card) = state.snapshot.selected_card() else {
        return;
    };
    let Some(c) = card.size_constraints.as_ref() else {
        frame.render_widget(
            Paragraph::new("Selected card cannot be partitioned.").block(panel("Allocation")),
            area,
        );
        return;
    };

    let seg = c.segments(state.snapshot.ios_size_bytes);
    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if compact { 4 } else { 5 }),
            Constraint::Length(if compact { 4 } else { 5 }),
            Constraint::Min(3),
            Constraint::Length(notice_h),
        ])
        .split(area);

    let inner_w = chunks[0].width.saturating_sub(2) as usize;
    let rem_fat = seg.remaining_fat_bytes();
    let total = seg.total_bytes.max(1);
    let ios_w = ((seg.ios_new_bytes as u128 * inner_w as u128) / total as u128) as usize;
    let other_w = ((seg.other_bytes as u128 * inner_w as u128) / total as u128) as usize;
    let fat_w = inner_w.saturating_sub(ios_w.saturating_add(other_w));

    let bar_lines = vec![
        Line::from(vec![
            Span::styled("█".repeat(fat_w), theme::bar_fat()),
            Span::styled("▓".repeat(ios_w), theme::bar_ios()),
            Span::styled("░".repeat(other_w), theme::bar_other()),
        ]),
        Line::from(vec![
            Span::styled("█ ", theme::bar_fat()),
            Span::raw(format!("FAT32 {}  ", format_bytes(rem_fat))),
            Span::styled("▓ ", theme::bar_ios()),
            Span::raw(format!("iOS {}  ", format_gib(seg.ios_new_bytes))),
            Span::styled("░ ", theme::bar_other()),
            Span::raw(format!("Other {}", format_bytes(seg.other_bytes))),
        ]),
    ];
    frame.render_widget(Paragraph::new(bar_lines).block(panel("Card Layout Preview")), chunks[0]);

    let alloc_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border_focused())
        .title(Span::styled(" iOS Partition Size ", theme::title()));
    let alloc_lines = vec![
        Line::from(vec![
            Span::styled("Selected: ", theme::muted()),
            Span::styled(format_gib(seg.ios_new_bytes), theme::title()),
            Span::styled("  (16 MiB AU aligned)", theme::muted()),
        ]),
        Line::from(vec![
            Span::styled("Range: ", theme::muted()),
            Span::raw(format!(
                "{} .. {}  (Left/Right +/-1 GiB, [/] +/-16 MiB, PgUp/Dn +/-8 GiB)",
                format_gib(c.min_bytes),
                format_gib(c.max_bytes)
            )),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(alloc_lines).block(alloc_block).wrap(Wrap { trim: true }),
        chunks[1],
    );

    let impact_lines = vec![
        Line::from(vec![
            Span::styled("Remaining Horizon FAT32: ", theme::muted()),
            Span::styled(format_bytes(rem_fat), theme::ok()),
            Span::styled(format!(" ({} free)", format_bytes(seg.fat_free_bytes)), theme::muted()),
        ]),
        Line::from(vec![
            Span::styled("Estimated tail relocation: ", theme::muted()),
            Span::styled(
                format_bytes(seg.fat_relocated_bytes),
                if seg.fat_relocated_bytes > 0 {
                    theme::warn()
                } else {
                    theme::ok()
                },
            ),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(impact_lines)
            .block(panel("Impact"))
            .wrap(Wrap { trim: true }),
        chunks[2],
    );
    render_notice(frame, chunks[3], state.notice.as_deref());
}

pub(crate) fn render_confirm_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    let Some(card) = state.snapshot.selected_card() else {
        return;
    };
    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if compact { 5 } else { 7 }),
            Constraint::Min(4),
            Constraint::Length(3),
            Constraint::Length(notice_h),
        ])
        .split(area);

    render_confirm_summary(frame, chunks[0], state, card);

    let preserved = state.snapshot.plan.as_ref().map_or(&[][..], |p| p.preserved.as_slice());
    let overwritten = state
        .snapshot
        .plan
        .as_ref()
        .map_or(&[][..], |p| p.overwritten.as_slice());
    if chunks[1].width >= 72 && !compact {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[1]);
        let p_lines: Vec<Line<'_>> = preserved
            .iter()
            .map(|s| Line::from(vec![Span::styled("✓ ", theme::ok_bold()), Span::raw(s.as_str())]))
            .collect();
        let o_lines: Vec<Line<'_>> = overwritten
            .iter()
            .map(|s| Line::from(vec![Span::styled("! ", theme::warn_bold()), Span::raw(s.as_str())]))
            .collect();
        frame.render_widget(
            Paragraph::new(p_lines)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(theme::border_ok())
                        .title(Span::styled(" Preserved ", theme::ok_bold())),
                )
                .wrap(Wrap { trim: true }),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(o_lines)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(theme::border_warn())
                        .title(Span::styled(" Modified or Overwritten ", theme::warn_bold())),
                )
                .wrap(Wrap { trim: true }),
            cols[1],
        );
    } else {
        let lines = vec![
            Line::from(vec![
                Span::styled("✓ Preserved: ", theme::ok_bold()),
                Span::raw(preserved.join(", ")),
            ]),
            Line::from(vec![
                Span::styled("! Modified: ", theme::warn_bold()),
                Span::raw(overwritten.join(", ")),
            ]),
        ];
        frame.render_widget(
            Paragraph::new(lines).block(panel("Impact")).wrap(Wrap { trim: true }),
            chunks[1],
        );
    }

    let matched = card.matches_confirm(&state.snapshot.confirm_text);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if matched {
            theme::border_ok()
        } else {
            theme::border_focused()
        })
        .title(Span::styled(
            format!(" Type \"{}\" and press Enter to start ", card.id),
            if matched { theme::ok_bold() } else { theme::warn_bold() },
        ));
    let input_line = Line::from(vec![
        Span::styled("> ", theme::accent()),
        Span::styled(
            state.snapshot.confirm_text.as_str(),
            if matched { theme::ok_bold() } else { theme::heading() },
        ),
        Span::styled("_", theme::accent()),
    ]);
    frame.render_widget(Paragraph::new(input_line).block(block), chunks[2]);
    render_notice(frame, chunks[3], state.notice.as_deref());
}

fn render_confirm_summary(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, card: &CardOption) {
    let mut lines = vec![Line::from(vec![
        Span::styled("Operation: ", theme::muted()),
        Span::styled(state.snapshot.mode.label(), theme::heading()),
        Span::raw("   "),
        Span::styled("Target: ", theme::muted()),
        Span::styled(
            format!(
                "{} ({} · {})",
                card.name,
                card.device_path,
                format_bytes(card.capacity_bytes)
            ),
            theme::warn_bold(),
        ),
    ])];
    if let Some(build) = state.snapshot.selected_build()
        && state.snapshot.mode.needs_build()
    {
        lines.push(Line::from(vec![
            Span::styled("iPadOS Build: ", theme::muted()),
            Span::styled(build.label.as_str(), theme::accent()),
            Span::styled(format!(" ({} · {})", build.id, build.product), theme::muted()),
        ]));
    }
    let alloc = if state.snapshot.resume_journal {
        "Resume pending journal".to_owned()
    } else if state.snapshot.mode.needs_size() {
        format_gib(state.snapshot.ios_size_bytes)
    } else {
        card.slot.label()
    };
    let mut alloc_spans = vec![
        Span::styled("Allocation: ", theme::muted()),
        Span::styled(alloc, theme::heading()),
    ];
    if let Some(plan) = &state.snapshot.plan {
        alloc_spans.push(Span::raw("   "));
        alloc_spans.push(Span::styled("Plan hash: ", theme::muted()));
        alloc_spans.push(Span::styled(plan.plan_hash.as_str(), theme::accent()));
    }
    lines.push(Line::from(alloc_spans));
    frame.render_widget(
        Paragraph::new(lines)
            .block(panel("Installation Plan"))
            .wrap(Wrap { trim: true }),
        area,
    );
}
