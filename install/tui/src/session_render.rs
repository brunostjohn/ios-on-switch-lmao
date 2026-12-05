// SPDX-License-Identifier: GPL-3.0-or-later
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap};
use switch_session::{GateRejection, HardmodStatus, RunOutcome, SwitchModel, WizardStep, format_bytes};

use crate::screens::{panel, render_notice};
use crate::session_progress::render_progress_step;
use crate::session_runner::SessionUiState;
use crate::session_steps::{render_confirm_step, render_setup_step, render_size_step};
use crate::theme;

const MAX_CONTENT_WIDTH: u16 = 112;

pub(crate) fn render_session(frame: &mut Frame<'_>, state: &SessionUiState) {
    let area = frame.area();
    if area.width < 10 || area.height < 6 {
        return;
    }

    let root = centered_area(area, MAX_CONTENT_WIDTH);
    let compact = root.height < 22 || root.width < 70;
    let header_h = if compact { 2 } else { 3 };
    let footer_h = if compact { 1 } else { 2 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h),
            Constraint::Min(3),
            Constraint::Length(footer_h),
        ])
        .split(root);

    render_header(frame, chunks[0], state, compact);

    match state.snapshot.step {
        WizardStep::Model => render_model_step(frame, chunks[1], state),
        WizardStep::Hardmod => render_hardmod_step(frame, chunks[1], state),
        WizardStep::Card => render_card_step(frame, chunks[1], state, compact),
        WizardStep::Setup => render_setup_step(frame, chunks[1], state, compact),
        WizardStep::Size => render_size_step(frame, chunks[1], state, compact),
        WizardStep::Confirm => render_confirm_step(frame, chunks[1], state, compact),
        WizardStep::Progress => render_progress_step(frame, chunks[1], state, compact),
    }

    render_footer(frame, chunks[2], state, compact);
}

fn centered_area(area: Rect, max_width: u16) -> Rect {
    if area.width <= max_width {
        return area;
    }
    let margin = (area.width - max_width) / 2;
    Rect {
        x: area.x + margin,
        y: area.y,
        width: max_width,
        height: area.height,
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(if compact {
            vec![Constraint::Length(1), Constraint::Length(1)]
        } else {
            vec![Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)]
        })
        .split(area);

    let title = if state.snapshot.mock {
        "Switch iPadOS Installer (Mock)"
    } else {
        "Switch iPadOS Installer"
    };
    let badge = if state.disconnected {
        Some(("Session disconnected".to_owned(), theme::err_bold()))
    } else if state.snapshot.connected_clients > 0 {
        Some((
            format!("Agent connected · rev {}", state.snapshot.revision),
            theme::accent(),
        ))
    } else {
        None
    };

    if let Some((text, style)) = badge {
        let badge_w = (text.chars().count() as u16).min(rows[0].width / 2);
        let top = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(1), Constraint::Length(badge_w)])
            .split(rows[0]);
        frame.render_widget(Paragraph::new(Line::from(Span::styled(title, theme::title()))), top[0]);
        frame.render_widget(Paragraph::new(Line::from(Span::styled(text, style))), top[1]);
    } else {
        frame.render_widget(Paragraph::new(Line::from(Span::styled(title, theme::title()))), rows[0]);
    }

    let steps = state.snapshot.visible_steps();
    let current = steps.iter().position(|s| *s == state.snapshot.step).unwrap_or(0);
    let mut crumbs: Vec<Span<'static>> = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        if idx > 0 {
            crumbs.push(Span::styled(" -> ", theme::muted()));
        }
        let style = if idx == current {
            theme::title()
        } else if idx < current {
            theme::ok()
        } else {
            theme::muted()
        };
        crumbs.push(Span::styled(step.label(), style));
    }
    frame.render_widget(Paragraph::new(Line::from(crumbs)), rows[1]);

    if !compact {
        let rule = "─".repeat(rows[2].width as usize);
        frame.render_widget(Paragraph::new(Line::from(Span::styled(rule, theme::border()))), rows[2]);
    }
}

fn render_model_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState) {
    if let Some(GateRejection::UnsupportedModel { model }) = state.snapshot.rejection {
        render_rejection(
            frame,
            area,
            "Sorry, not supported",
            &[
                format!(
                    "You selected {} ({}). This port runs on the Nintendo Switch OLED (HEG-001) only.",
                    model.label(),
                    model.code()
                ),
                "Switch V1, Switch V2, and Switch Lite are not supported. Press Enter or Esc to go back.".to_owned(),
            ],
        );
        return;
    }

    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(notice_h)])
        .split(area);

    let items: Vec<ListItem<'_>> = SwitchModel::ALL
        .iter()
        .enumerate()
        .map(|(i, model)| {
            let focused = i == state.model_cursor;
            let selected = state.snapshot.selected_model == Some(*model);
            let marker = if focused { "▸ " } else { "  " };
            let style = if focused || selected {
                theme::selected_row()
            } else {
                theme::heading()
            };
            ListItem::new(vec![
                Line::from(vec![
                    Span::styled(marker, style),
                    Span::styled(format!("{}. {}", i + 1, model.label()), style),
                    Span::raw("  "),
                    Span::styled(format!("[{}]", model.code()), theme::muted()),
                ]),
                Line::from(vec![Span::raw("     "), Span::styled(model.summary(), theme::muted())]),
            ])
        })
        .collect();

    let mut list_state = ListState::default();
    list_state.select(Some(state.model_cursor));
    frame.render_stateful_widget(
        List::new(items).block(panel("Which Switch do you have?")),
        chunks[0],
        &mut list_state,
    );
    render_notice(frame, chunks[1], state.notice.as_deref());
}

fn render_hardmod_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState) {
    if state.snapshot.rejection == Some(GateRejection::NotHardmodded) {
        render_rejection(
            frame,
            area,
            "Sorry, not supported",
            &[
                "An unmodified Switch OLED cannot boot hekate or iPadOS. A hardware modchip is required.".to_owned(),
                "Press Enter or Esc to go back.".to_owned(),
            ],
        );
        return;
    }

    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(notice_h)])
        .split(area);

    let items: Vec<ListItem<'_>> = HardmodStatus::ALL
        .iter()
        .enumerate()
        .map(|(i, status)| {
            let focused = i == state.hardmod_cursor;
            let selected = state.snapshot.hardmod == Some(*status);
            let marker = if focused { "▸ " } else { "  " };
            let style = if focused || selected {
                theme::selected_row()
            } else {
                theme::heading()
            };
            ListItem::new(vec![
                Line::from(vec![
                    Span::styled(marker, style),
                    Span::styled(format!("{}. {}", i + 1, status.label()), style),
                ]),
                Line::from(vec![Span::raw("     "), Span::styled(status.summary(), theme::muted())]),
            ])
        })
        .collect();

    let mut list_state = ListState::default();
    list_state.select(Some(state.hardmod_cursor));
    frame.render_stateful_widget(
        List::new(items).block(panel("Is your Switch OLED hardmodded?")),
        chunks[0],
        &mut list_state,
    );
    render_notice(frame, chunks[1], state.notice.as_deref());
}

fn render_card_step(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    if let Some(GateRejection::HekateNotFound {
        card_name, device_path, ..
    }) = &state.snapshot.rejection
    {
        render_rejection(
            frame,
            area,
            "hekate not found",
            &[
                format!("hekate was not found on {card_name} ({device_path})."),
                "Expected on FAT32 root: bootloader/hekate_ipl.ini and bootloader/payloads/".to_owned(),
                "Press Enter or Esc to choose a different card.".to_owned(),
            ],
        );
        return;
    }

    let journal_card = state.snapshot.cards.iter().find(|c| c.pending_journal.is_some());
    let banner_h = if journal_card.is_some() { 3 } else { 0 };
    let notice_h = if state.notice.is_some() { 1 } else { 0 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(banner_h),
            Constraint::Min(5),
            Constraint::Length(notice_h),
        ])
        .split(area);

    if let Some(card) = journal_card
        && let Some(j) = &card.pending_journal
    {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::border_warn())
            .title(Span::styled(
                format!(" Pending Journal on {} (press J to resume) ", card.device_path),
                theme::warn_bold(),
            ));
        let line = Line::from(vec![
            Span::styled(format!("{} ({}%): ", j.stage, j.progress_pct), theme::warn()),
            Span::styled(j.detail.as_str(), theme::muted()),
        ]);
        frame.render_widget(Paragraph::new(line).block(block).wrap(Wrap { trim: true }), chunks[0]);
    }

    if state.snapshot.cards.is_empty() {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::border_warn())
            .title(Span::styled(" Select microSD Card ", theme::warn_bold()));
        let lines = vec![
            Line::from(Span::styled("No removable microSD cards detected.", theme::warn_bold())),
            Line::from(Span::styled(
                "Insert a Switch microSD card formatted by hekate and press 'r' to refresh.",
                theme::muted(),
            )),
        ];
        frame.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: true }), chunks[1]);
        render_notice(frame, chunks[2], state.notice.as_deref());
        return;
    }

    let items: Vec<ListItem<'_>> = state
        .snapshot
        .cards
        .iter()
        .enumerate()
        .map(|(i, card)| {
            let focused = i == state.card_cursor;
            let usable = card.selectable_for_picker().is_ok();
            let marker = if focused { "▸ " } else { "  " };
            let style = if !usable {
                theme::dimmed()
            } else if focused {
                theme::selected_row()
            } else {
                theme::heading()
            };
            let badge = if card.pending_journal.is_some() {
                "[RESUME]".to_owned()
            } else if card.has_hekate || card.is_image_file {
                format!("[{}]", card.slot.label())
            } else {
                "[FAT32]".to_owned()
            };
            let mut lines = vec![Line::from(vec![
                Span::styled(marker, if focused { theme::accent() } else { style }),
                Span::styled(card.name.as_str(), style),
                Span::raw("  "),
                Span::styled(card.device_path.as_str(), theme::muted()),
                Span::raw("  "),
                Span::styled(format_bytes(card.capacity_bytes), theme::muted()),
                Span::raw("  "),
                Span::styled(badge, if usable { theme::accent() } else { theme::warn() }),
            ])];
            if !compact {
                let sub = card
                    .unusable_reason
                    .clone()
                    .unwrap_or_else(|| format!("{} · {}", card.scheme, card.layout_summary));
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(sub, if usable { theme::muted() } else { theme::warn() }),
                ]));
            }
            ListItem::new(lines)
        })
        .collect();

    let mut list_state = ListState::default();
    list_state.select(Some(state.card_cursor));
    frame.render_stateful_widget(
        List::new(items).block(panel("Choose a microSD card")),
        chunks[1],
        &mut list_state,
    );
    render_notice(frame, chunks[2], state.notice.as_deref());
}

fn render_rejection(frame: &mut Frame<'_>, area: Rect, title: &str, lines: &[String]) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme::border_warn())
        .title(Span::styled(format!(" {title} "), theme::warn_bold()));
    let content: Vec<Line<'_>> = lines
        .iter()
        .enumerate()
        .map(|(i, text)| {
            Line::from(Span::styled(
                text.as_str(),
                if i == 0 { theme::warn_bold() } else { theme::muted() },
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(content).block(block).wrap(Wrap { trim: true }), area);
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, state: &SessionUiState, compact: bool) {
    let hint_area = if compact {
        area
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(area);
        let rule = "─".repeat(rows[0].width as usize);
        frame.render_widget(Paragraph::new(Line::from(Span::styled(rule, theme::border()))), rows[0]);
        rows[1]
    };

    let hints = build_footer_hints(state);
    if let Some(sid) = &state.session_id {
        let tag = format!("session: {sid}");
        let tag_w = (tag.chars().count() as u16).min(hint_area.width / 2);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(1), Constraint::Length(tag_w)])
            .split(hint_area);
        frame.render_widget(Paragraph::new(hints), cols[0]);
        frame.render_widget(Paragraph::new(Line::from(Span::styled(tag, theme::muted()))), cols[1]);
    } else {
        frame.render_widget(Paragraph::new(hints), hint_area);
    }
}

fn push_hint(spans: &mut Vec<Span<'static>>, key: &'static str, label: &'static str) {
    if !spans.is_empty() {
        spans.push(Span::raw("  "));
    }
    spans.push(Span::styled(key, theme::keycap()));
    spans.push(Span::raw(" "));
    spans.push(Span::styled(label, theme::muted()));
}

fn build_footer_hints(state: &SessionUiState) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();

    if state.snapshot.rejection.is_some() {
        push_hint(&mut spans, "Enter/Esc", "Back");
        push_hint(&mut spans, "q", "Quit");
        return Line::from(spans);
    }

    match state.snapshot.step {
        WizardStep::Model => {
            push_hint(&mut spans, "Up/Down", "Select");
            push_hint(&mut spans, "Enter", "Continue");
            push_hint(&mut spans, "q", "Quit");
        }
        WizardStep::Hardmod => {
            push_hint(&mut spans, "Up/Down", "Select");
            push_hint(&mut spans, "Enter", "Continue");
            push_hint(&mut spans, "Esc", "Back");
            push_hint(&mut spans, "q", "Quit");
        }
        WizardStep::Card => {
            push_hint(&mut spans, "Up/Down", "Select");
            push_hint(&mut spans, "Enter", "Continue");
            push_hint(&mut spans, "r", "Refresh");
            if state.snapshot.cards.iter().any(|c| c.pending_journal.is_some()) {
                push_hint(&mut spans, "J", "Resume");
            }
            push_hint(&mut spans, "Esc", "Back");
            push_hint(&mut spans, "q", "Quit");
        }
        WizardStep::Setup => {
            push_hint(&mut spans, "Up/Down", "Move");
            push_hint(&mut spans, "Tab", "Section");
            push_hint(&mut spans, "Enter", "Continue");
            push_hint(&mut spans, "Esc", "Back");
            push_hint(&mut spans, "q", "Quit");
        }
        WizardStep::Size => {
            push_hint(&mut spans, "Left/Right", "+/-1 GiB");
            push_hint(&mut spans, "[/]", "+/-16 MiB");
            push_hint(&mut spans, "Enter", "Continue");
            push_hint(&mut spans, "Esc", "Back");
            push_hint(&mut spans, "q", "Quit");
        }
        WizardStep::Confirm => {
            push_hint(&mut spans, "Type ID", "Unlock");
            push_hint(&mut spans, "Enter", "Start");
            push_hint(&mut spans, "Esc", "Back");
            push_hint(&mut spans, "Ctrl+C", "Quit");
        }
        WizardStep::Progress => match state.snapshot.run.as_ref().map(|r| &r.outcome) {
            Some(RunOutcome::Running) => {
                push_hint(&mut spans, "Up/Down", "Logs");
                if !state.follow_logs {
                    push_hint(&mut spans, "End", "Follow");
                }
                if state.snapshot.run.as_ref().is_some_and(|r| r.irreversible_entered) {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled("Do NOT unplug microSD", theme::warn_bold()));
                } else {
                    push_hint(&mut spans, "c", "Cancel");
                }
                if !state.is_local {
                    push_hint(&mut spans, "q", "Detach");
                }
            }
            Some(RunOutcome::Failed { .. } | RunOutcome::Cancelled { .. }) => {
                push_hint(&mut spans, "Up/Down", "Logs");
                push_hint(&mut spans, "r", "Retry");
                push_hint(&mut spans, "s", "Restart");
                push_hint(&mut spans, "Enter/q", "Exit");
            }
            _ => {
                push_hint(&mut spans, "Up/Down", "Logs");
                push_hint(&mut spans, "s", "Restart");
                push_hint(&mut spans, "Enter/q", "Exit");
            }
        },
    }
    Line::from(spans)
}
