// SPDX-License-Identifier: GPL-3.0-or-later
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use switch_session::{
    COARSE_STEP_BYTES, FINE_STEP_BYTES, GIB, HardmodStatus, Mode, RunOutcome, SessionCommand, SwitchModel, WizardStep,
    format_bytes,
};

use crate::session_runner::{SessionTransport, SessionUiState};

const PAGE_STEP_BYTES: u64 = 8 * GIB;

pub(crate) enum LoopAction {
    Continue,
    Exit,
}

pub(crate) fn handle_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return LoopAction::Continue;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C')) {
        if state.snapshot.step == WizardStep::Progress
            && let Some(run) = &state.snapshot.run
            && matches!(run.outcome, RunOutcome::Running)
        {
            if !state.is_local {
                return LoopAction::Exit;
            }
            if run.irreversible_entered {
                state.notice = Some("Cannot cancel after card writes have started. Wait for flush.".to_owned());
            } else {
                state.send(transport, SessionCommand::CancelInstall);
                state.notice = Some("Cancelling...".to_owned());
            }
            return LoopAction::Continue;
        }
        return LoopAction::Exit;
    }

    match state.snapshot.step {
        WizardStep::Model => handle_model_key(state, transport, key),
        WizardStep::Hardmod => handle_hardmod_key(state, transport, key),
        WizardStep::Card => handle_card_key(state, transport, key),
        WizardStep::Setup => handle_setup_key(state, transport, key),
        WizardStep::Size => handle_size_key(state, transport, key),
        WizardStep::Confirm => handle_confirm_key(state, transport, key),
        WizardStep::Progress => handle_progress_key(state, transport, key),
    }
}

fn handle_rejection_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    match key.code {
        KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::DismissRejection);
            LoopAction::Continue
        }
        KeyCode::Char('q') if key.kind == KeyEventKind::Press => LoopAction::Exit,
        _ => LoopAction::Continue,
    }
}

fn handle_model_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    if state.snapshot.rejection.is_some() {
        return handle_rejection_key(state, transport, key);
    }

    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            state.model_cursor = state.model_cursor.saturating_sub(1);
            let model = SwitchModel::ALL[state.model_cursor];
            state.send(transport, SessionCommand::SelectModel { model });
        }
        KeyCode::Down | KeyCode::Char('j') => {
            state.model_cursor = (state.model_cursor + 1).min(SwitchModel::ALL.len() - 1);
            let model = SwitchModel::ALL[state.model_cursor];
            state.send(transport, SessionCommand::SelectModel { model });
        }
        KeyCode::Char(c @ '1'..='4') if key.kind == KeyEventKind::Press => {
            let idx = (c as u8 - b'1') as usize;
            state.model_cursor = idx;
            state.send(
                transport,
                SessionCommand::SelectModel {
                    model: SwitchModel::ALL[idx],
                },
            );
        }
        KeyCode::Enter if key.kind == KeyEventKind::Press => {
            let model = SwitchModel::ALL[state.model_cursor];
            if state.snapshot.selected_model != Some(model) {
                state.send(transport, SessionCommand::SelectModel { model });
            }
            state.send(transport, SessionCommand::NextStep);
        }
        KeyCode::Esc | KeyCode::Char('q') if key.kind == KeyEventKind::Press => return LoopAction::Exit,
        _ => {}
    }
    LoopAction::Continue
}

fn handle_hardmod_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    if state.snapshot.rejection.is_some() {
        return handle_rejection_key(state, transport, key);
    }

    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            state.hardmod_cursor = state.hardmod_cursor.saturating_sub(1);
            state.send(
                transport,
                SessionCommand::SelectHardmod {
                    status: HardmodStatus::ALL[state.hardmod_cursor],
                },
            );
        }
        KeyCode::Down | KeyCode::Char('j') => {
            state.hardmod_cursor = (state.hardmod_cursor + 1).min(HardmodStatus::ALL.len() - 1);
            state.send(
                transport,
                SessionCommand::SelectHardmod {
                    status: HardmodStatus::ALL[state.hardmod_cursor],
                },
            );
        }
        KeyCode::Char('1' | 'y' | 'Y') if key.kind == KeyEventKind::Press => {
            state.hardmod_cursor = 0;
            state.send(
                transport,
                SessionCommand::SelectHardmod {
                    status: HardmodStatus::Yes,
                },
            );
        }
        KeyCode::Char('2' | 'n' | 'N') if key.kind == KeyEventKind::Press => {
            state.hardmod_cursor = 1;
            state.send(
                transport,
                SessionCommand::SelectHardmod {
                    status: HardmodStatus::No,
                },
            );
        }
        KeyCode::Enter if key.kind == KeyEventKind::Press => {
            let status = HardmodStatus::ALL[state.hardmod_cursor];
            if state.snapshot.hardmod != Some(status) {
                state.send(transport, SessionCommand::SelectHardmod { status });
            }
            state.send(transport, SessionCommand::NextStep);
        }
        KeyCode::Esc | KeyCode::Backspace if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::PrevStep);
        }
        KeyCode::Char('q') if key.kind == KeyEventKind::Press => return LoopAction::Exit,
        _ => {}
    }
    LoopAction::Continue
}

fn handle_card_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    if state.snapshot.rejection.is_some() {
        return handle_rejection_key(state, transport, key);
    }

    match key.code {
        KeyCode::Up | KeyCode::Char('k') if !state.snapshot.cards.is_empty() => {
            state.card_cursor = state.card_cursor.saturating_sub(1);
            select_card_at_cursor(state, transport);
        }
        KeyCode::Down | KeyCode::Char('j') if !state.snapshot.cards.is_empty() => {
            state.card_cursor = (state.card_cursor + 1).min(state.snapshot.cards.len() - 1);
            select_card_at_cursor(state, transport);
        }
        KeyCode::Char('r' | 'R') if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::RefreshCards);
        }
        KeyCode::Char('J') if key.kind == KeyEventKind::Press => {
            let journal_card_id = state
                .snapshot
                .cards
                .get(state.card_cursor)
                .filter(|c| c.pending_journal.is_some())
                .or_else(|| state.snapshot.cards.iter().find(|c| c.pending_journal.is_some()))
                .map(|c| c.id.clone());
            if let Some(card_id) = journal_card_id {
                state.send(transport, SessionCommand::ChooseResumeJournal { card_id });
            }
        }
        KeyCode::Enter if key.kind == KeyEventKind::Press => {
            if let Some(card) = state.snapshot.cards.get(state.card_cursor) {
                if let Err(reason) = card.selectable_for_picker() {
                    state.notice = Some(reason);
                } else {
                    let card_id = card.id.clone();
                    if state.snapshot.selected_card_id.as_deref() != Some(card_id.as_str()) {
                        state.send(transport, SessionCommand::SelectCard { card_id });
                    }
                    state.send(transport, SessionCommand::NextStep);
                }
            } else {
                state.notice = Some("No removable microSD card detected.".to_owned());
            }
        }
        KeyCode::Esc | KeyCode::Backspace if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::PrevStep);
        }
        KeyCode::Char('q') if key.kind == KeyEventKind::Press => return LoopAction::Exit,
        _ => {}
    }
    LoopAction::Continue
}

fn select_card_at_cursor(state: &mut SessionUiState, transport: &mut SessionTransport) {
    if let Some(card) = state.snapshot.cards.get(state.card_cursor) {
        if card.selectable_for_picker().is_ok() {
            let card_id = card.id.clone();
            state.send(transport, SessionCommand::SelectCard { card_id });
        } else {
            state.notice = card.unusable_reason.clone();
        }
    }
}

fn handle_setup_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    let total_items = state.setup_item_count();
    match key.code {
        KeyCode::Up | KeyCode::Char('k') if total_items > 0 => {
            state.setup_cursor = state.setup_cursor.saturating_sub(1);
            apply_setup_cursor(state, transport);
        }
        KeyCode::Down | KeyCode::Char('j') if total_items > 0 => {
            state.setup_cursor = (state.setup_cursor + 1).min(total_items - 1);
            apply_setup_cursor(state, transport);
        }
        KeyCode::Tab if key.kind == KeyEventKind::Press => {
            if state.snapshot.mode.needs_build() && !state.snapshot.builds.is_empty() {
                if state.setup_cursor < Mode::ALL.len() {
                    let build_idx = state
                        .snapshot
                        .selected_build_id
                        .as_deref()
                        .and_then(|id| state.snapshot.builds.iter().position(|b| b.id == id))
                        .unwrap_or(0);
                    state.setup_cursor = Mode::ALL.len() + build_idx;
                } else {
                    state.setup_cursor = Mode::ALL.iter().position(|&m| m == state.snapshot.mode).unwrap_or(0);
                }
            }
        }
        KeyCode::Char(c @ '1'..='3') if key.kind == KeyEventKind::Press => {
            state.setup_cursor = (c as u8 - b'1') as usize;
            apply_setup_cursor(state, transport);
        }
        KeyCode::Char('r' | 'R') if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::RefreshHostSpace);
            if state.snapshot.builds.is_empty() {
                state.send(transport, SessionCommand::RefreshBuilds);
            }
        }
        KeyCode::Enter if key.kind == KeyEventKind::Press => {
            if let Some(shortfall) = state.snapshot.host_space_shortfall() {
                state.notice = Some(format!(
                    "Not enough free space on host ({} more needed).",
                    format_bytes(shortfall.deficit_bytes())
                ));
            } else {
                state.send(transport, SessionCommand::NextStep);
            }
        }
        KeyCode::Esc | KeyCode::Backspace if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::PrevStep);
        }
        KeyCode::Char('q') if key.kind == KeyEventKind::Press => return LoopAction::Exit,
        _ => {}
    }
    LoopAction::Continue
}

fn apply_setup_cursor(state: &mut SessionUiState, transport: &mut SessionTransport) {
    if state.setup_cursor < Mode::ALL.len() {
        let mode = Mode::ALL[state.setup_cursor];
        let usability = state
            .snapshot
            .selected_card()
            .map_or(Ok(()), |c| c.usable_for_mode(mode));
        match usability {
            Ok(()) => state.send(transport, SessionCommand::SelectMode { mode }),
            Err(reason) => state.notice = Some(reason),
        }
    } else if state.snapshot.mode.needs_build() {
        let build_idx = state.setup_cursor - Mode::ALL.len();
        if let Some(build) = state.snapshot.builds.get(build_idx) {
            if let Some(reason) = &build.unsupported_reason {
                state.notice = Some(reason.clone());
            } else {
                let build_id = build.id.clone();
                state.send(transport, SessionCommand::SelectBuild { build_id });
            }
        }
    }
}

fn handle_size_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    let adjust = |delta: i64| SessionCommand::AdjustIosSize { delta_bytes: delta };
    match key.code {
        KeyCode::Left | KeyCode::Char('h' | '-') => state.send(transport, adjust(-(COARSE_STEP_BYTES as i64))),
        KeyCode::Right | KeyCode::Char('l' | '+' | '=') => state.send(transport, adjust(COARSE_STEP_BYTES as i64)),
        KeyCode::PageUp => state.send(transport, adjust(PAGE_STEP_BYTES as i64)),
        KeyCode::PageDown => state.send(transport, adjust(-(PAGE_STEP_BYTES as i64))),
        KeyCode::Char('[') => state.send(transport, adjust(-(FINE_STEP_BYTES as i64))),
        KeyCode::Char(']') => state.send(transport, adjust(FINE_STEP_BYTES as i64)),
        KeyCode::Home => {
            if let Some(c) = state.snapshot.selected_card().and_then(|c| c.size_constraints.as_ref()) {
                state.send(transport, SessionCommand::SetIosSize { bytes: c.min_bytes });
            }
        }
        KeyCode::End => {
            if let Some(c) = state.snapshot.selected_card().and_then(|c| c.size_constraints.as_ref()) {
                state.send(transport, SessionCommand::SetIosSize { bytes: c.max_bytes });
            }
        }
        KeyCode::Enter if key.kind == KeyEventKind::Press => state.send(transport, SessionCommand::NextStep),
        KeyCode::Esc | KeyCode::Backspace if key.kind == KeyEventKind::Press => {
            state.send(transport, SessionCommand::PrevStep);
        }
        KeyCode::Char('q') if key.kind == KeyEventKind::Press => return LoopAction::Exit,
        _ => {}
    }
    LoopAction::Continue
}

fn handle_confirm_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('u' | 'U')) {
        state.send(transport, SessionCommand::SetConfirmText { text: String::new() });
        return LoopAction::Continue;
    }

    match key.code {
        KeyCode::Enter if key.kind == KeyEventKind::Press => {
            if state.snapshot.can_advance() {
                state.send(transport, SessionCommand::NextStep);
            } else if let Some(shortfall) = state.snapshot.host_space_shortfall() {
                state.notice = Some(format!(
                    "Not enough free space on host ({} more needed).",
                    format_bytes(shortfall.deficit_bytes())
                ));
            } else if let Some(card) = state.snapshot.selected_card() {
                state.notice = Some(format!("Type \"{}\" to confirm.", card.id));
            }
        }
        KeyCode::Esc if key.kind == KeyEventKind::Press => state.send(transport, SessionCommand::PrevStep),
        KeyCode::Backspace => {
            let mut text = state.snapshot.confirm_text.clone();
            if text.pop().is_some() {
                state.send(transport, SessionCommand::SetConfirmText { text });
            }
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            let mut text = state.snapshot.confirm_text.clone();
            text.push(c);
            state.send(transport, SessionCommand::SetConfirmText { text });
        }
        _ => {}
    }
    LoopAction::Continue
}

fn handle_progress_key(state: &mut SessionUiState, transport: &mut SessionTransport, key: KeyEvent) -> LoopAction {
    match key.code {
        KeyCode::Up | KeyCode::Char('k') => {
            state.scroll_logs(-1);
            return LoopAction::Continue;
        }
        KeyCode::Down | KeyCode::Char('j') => {
            state.scroll_logs(1);
            return LoopAction::Continue;
        }
        KeyCode::PageUp => {
            state.scroll_logs(-10);
            return LoopAction::Continue;
        }
        KeyCode::PageDown => {
            state.scroll_logs(10);
            return LoopAction::Continue;
        }
        KeyCode::Home | KeyCode::Char('g') => {
            state.log_offset = 0;
            state.follow_logs = false;
            return LoopAction::Continue;
        }
        KeyCode::End | KeyCode::Char('G') => {
            state.follow_logs = true;
            return LoopAction::Continue;
        }
        _ => {}
    }

    let running = state
        .snapshot
        .run
        .as_ref()
        .is_some_and(|r| matches!(r.outcome, RunOutcome::Running));
    let irreversible = state.snapshot.run.as_ref().is_some_and(|r| r.irreversible_entered);

    if running {
        match key.code {
            KeyCode::Char('c' | 'C') if key.kind == KeyEventKind::Press => {
                if irreversible {
                    state.notice = Some("Cannot cancel after card writes have started.".to_owned());
                } else {
                    state.send(transport, SessionCommand::CancelInstall);
                    state.notice = Some("Cancelling...".to_owned());
                }
            }
            KeyCode::Char('q') if key.kind == KeyEventKind::Press => {
                if !state.is_local {
                    return LoopAction::Exit;
                }
                if irreversible {
                    state.notice = Some("Card writes in progress: wait for flush before exiting.".to_owned());
                } else {
                    state.send(transport, SessionCommand::CancelInstall);
                    return LoopAction::Exit;
                }
            }
            _ => {}
        }
    } else {
        match key.code {
            KeyCode::Enter | KeyCode::Char('q') | KeyCode::Esc if key.kind == KeyEventKind::Press => {
                return LoopAction::Exit;
            }
            KeyCode::Char('r' | 'R') if key.kind == KeyEventKind::Press => {
                if matches!(
                    state.snapshot.run.as_ref().map(|r| &r.outcome),
                    Some(RunOutcome::Failed { .. } | RunOutcome::Cancelled { .. })
                ) {
                    state.send(transport, SessionCommand::RetryInstall);
                }
            }
            KeyCode::Char('s' | 'S') if key.kind == KeyEventKind::Press => {
                state.send(transport, SessionCommand::Restart);
            }
            _ => {}
        }
    }
    LoopAction::Continue
}
