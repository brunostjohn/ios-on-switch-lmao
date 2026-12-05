// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event};
use switch_ipc::{IpcClient, SessionInfo};
use switch_session::{
    HardmodStatus, InstallerController, Mode, RunOutcome, SessionCommand, SessionEvent, SessionSnapshot, StageStatus,
    Subscription, SwitchModel,
};

use crate::model::TuiError;
use crate::session_input::{LoopAction, handle_key};
use crate::session_render::render_session;
use crate::terminal::TerminalGuard;

const TICK_RATE: Duration = Duration::from_millis(50);
const MAX_LOG_ENTRIES: usize = 2_000;
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub(crate) enum RemoteUpdate {
    Event(SessionEvent),
    Disconnected,
}

pub(crate) enum SessionTransport {
    Local {
        controller: Arc<InstallerController>,
        sub: Subscription,
    },
    Remote {
        client: IpcClient,
        rx: Receiver<RemoteUpdate>,
    },
}

impl SessionTransport {
    pub(crate) fn dispatch(&mut self, cmd: SessionCommand) -> Result<SessionSnapshot, String> {
        match self {
            Self::Local { controller, .. } => controller.dispatch(None, cmd).map_err(|e| e.to_string()),
            Self::Remote { client, .. } => client.dispatch(None, cmd).map_err(|e| e.to_string()),
        }
    }

    fn drain_updates(&mut self, state: &mut SessionUiState) {
        match self {
            Self::Local { controller, sub } => {
                let mut changed = false;
                while sub.receiver().try_recv().is_ok() {
                    changed = true;
                }
                if changed {
                    state.apply_snapshot(controller.snapshot());
                }
            }
            Self::Remote { rx, .. } => loop {
                match rx.try_recv() {
                    Ok(RemoteUpdate::Event(ev)) => state.apply_event(ev),
                    Ok(RemoteUpdate::Disconnected) => {
                        state.disconnected = true;
                        state.notice = Some("Session disconnected.".to_owned());
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !state.disconnected {
                            state.disconnected = true;
                            state.notice = Some("Session disconnected.".to_owned());
                        }
                        break;
                    }
                }
            },
        }
    }
}

pub(crate) struct SessionUiState {
    pub(crate) snapshot: SessionSnapshot,
    pub(crate) session_id: Option<String>,
    pub(crate) is_local: bool,
    pub(crate) disconnected: bool,
    pub(crate) notice: Option<String>,
    pub(crate) model_cursor: usize,
    pub(crate) hardmod_cursor: usize,
    pub(crate) card_cursor: usize,
    pub(crate) setup_cursor: usize,
    pub(crate) log_offset: usize,
    pub(crate) follow_logs: bool,
    pub(crate) tick_count: usize,
    stage_started: Option<(String, Instant)>,
}

impl SessionUiState {
    fn new(snapshot: SessionSnapshot, session_id: Option<String>, is_local: bool) -> Self {
        let mut state = Self {
            snapshot,
            session_id,
            is_local,
            disconnected: false,
            notice: None,
            model_cursor: 3,
            hardmod_cursor: 0,
            card_cursor: 0,
            setup_cursor: 0,
            log_offset: 0,
            follow_logs: true,
            tick_count: 0,
            stage_started: None,
        };
        state.sync_cursors();
        state
    }

    pub(crate) fn spinner_frame(&self) -> &'static str {
        SPINNER_FRAMES[self.tick_count % SPINNER_FRAMES.len()]
    }

    pub(crate) fn visible_log_slice(&self, visible_rows: usize) -> (usize, usize) {
        let len = self.snapshot.run.as_ref().map_or(0, |r| r.logs.len());
        if len == 0 || visible_rows == 0 {
            return (0, 0);
        }
        let max_start = len.saturating_sub(visible_rows);
        let start = if self.follow_logs {
            max_start
        } else {
            self.log_offset.min(max_start)
        };
        (start, (start + visible_rows).min(len))
    }

    pub(crate) fn setup_item_count(&self) -> usize {
        Mode::ALL.len()
            + if self.snapshot.mode.needs_build() {
                self.snapshot.builds.len()
            } else {
                0
            }
    }

    pub(crate) fn send(&mut self, transport: &mut SessionTransport, cmd: SessionCommand) {
        match transport.dispatch(cmd) {
            Ok(snap) => {
                self.notice = None;
                self.apply_snapshot(snap);
            }
            Err(err) => {
                self.notice = Some(err);
            }
        }
    }

    pub(crate) fn scroll_logs(&mut self, delta: isize) {
        let len = self.snapshot.run.as_ref().map_or(0, |r| r.logs.len());
        if len == 0 {
            return;
        }
        if delta < 0 {
            let base = if self.follow_logs {
                len.saturating_sub(1)
            } else {
                self.log_offset
            };
            self.log_offset = base.saturating_sub(delta.unsigned_abs());
            self.follow_logs = false;
        } else if !self.follow_logs {
            let next = self.log_offset.saturating_add(delta as usize);
            if next >= len.saturating_sub(1) {
                self.follow_logs = true;
                self.log_offset = len.saturating_sub(1);
            } else {
                self.log_offset = next;
            }
        }
    }

    fn apply_snapshot(&mut self, next: SessionSnapshot) {
        let prev_logs = self.snapshot.run.as_ref().map_or(0, |r| r.logs.len());
        let next_logs = next.run.as_ref().map_or(0, |r| r.logs.len());
        sync_stage_clock(&mut self.stage_started, &next);
        self.snapshot = next;
        if next_logs < prev_logs {
            self.log_offset = 0;
            self.follow_logs = true;
        }
        self.sync_cursors();
    }

    fn apply_event(&mut self, ev: SessionEvent) {
        match ev {
            SessionEvent::Snapshot { snapshot } | SessionEvent::StateChanged { snapshot, .. } => {
                if snapshot.revision >= self.snapshot.revision {
                    self.apply_snapshot(*snapshot);
                }
            }
            SessionEvent::RunProgress {
                revision,
                stage_id,
                done,
                total,
                unit,
                rate_per_sec,
                eta_secs,
                substage,
                detail,
            } => {
                self.snapshot.revision = self.snapshot.revision.max(revision);
                let started = match &self.stage_started {
                    Some((id, t)) if id == &stage_id => *t,
                    _ => {
                        let now = Instant::now();
                        self.stage_started = Some((stage_id.clone(), now));
                        now
                    }
                };
                if let Some(run) = self.snapshot.run.as_mut()
                    && let Some(stage) = run.stages.iter_mut().find(|st| st.id == stage_id)
                {
                    stage.done = done;
                    if total.is_some() {
                        stage.total = total;
                    }
                    stage.unit = unit;
                    stage.rate_per_sec = rate_per_sec;
                    stage.eta_secs = eta_secs;
                    if substage.is_some() {
                        stage.substage = substage;
                    }
                    if let Some(d) = detail {
                        stage.detail = d;
                    }
                    stage.elapsed_ms = stage.elapsed_ms.max(started.elapsed().as_millis() as u64);
                }
            }
            SessionEvent::LogAppended { revision, entry } => {
                self.snapshot.revision = self.snapshot.revision.max(revision);
                if let Some(run) = self.snapshot.run.as_mut()
                    && run.logs.last().is_none_or(|last| last.seq < entry.seq)
                {
                    run.logs.push(entry);
                    if run.logs.len() > MAX_LOG_ENTRIES {
                        let excess = run.logs.len() - MAX_LOG_ENTRIES;
                        run.logs.drain(0..excess);
                    }
                }
            }
            SessionEvent::ClientsChanged {
                revision,
                connected_clients,
            } => {
                self.snapshot.revision = self.snapshot.revision.max(revision);
                self.snapshot.connected_clients = connected_clients;
            }
        }
    }

    fn sync_cursors(&mut self) {
        if let Some(model) = self.snapshot.selected_model
            && let Some(idx) = SwitchModel::ALL.iter().position(|&m| m == model)
        {
            self.model_cursor = idx;
        }
        if let Some(status) = self.snapshot.hardmod
            && let Some(idx) = HardmodStatus::ALL.iter().position(|&s| s == status)
        {
            self.hardmod_cursor = idx;
        }
        if let Some(card_id) = self.snapshot.selected_card_id.as_deref()
            && let Some(idx) = self.snapshot.cards.iter().position(|c| c.id == card_id)
        {
            self.card_cursor = idx;
        } else if !self.snapshot.cards.is_empty() {
            self.card_cursor = self.card_cursor.min(self.snapshot.cards.len() - 1);
        } else {
            self.card_cursor = 0;
        }
        let setup_len = self.setup_item_count();
        if setup_len > 0 {
            self.setup_cursor = self.setup_cursor.min(setup_len - 1);
        } else {
            self.setup_cursor = 0;
        }
    }
}

pub fn run_tui_controller(
    controller: Arc<InstallerController>,
    ipc_info: Option<SessionInfo>,
) -> Result<bool, TuiError> {
    let sub = controller.subscribe(None);
    let initial = controller.snapshot();
    let session_id = ipc_info
        .as_ref()
        .map(|i| i.session_id.clone())
        .or_else(|| (!initial.session_id.is_empty()).then(|| initial.session_id.clone()));
    let mut transport = SessionTransport::Local { controller, sub };
    let mut state = SessionUiState::new(initial, session_id, true);
    run_session_loop(&mut transport, &mut state)
}

pub fn run_tui_attached(client: IpcClient, initial_snapshot: SessionSnapshot) -> Result<bool, TuiError> {
    let info = client.info().clone();
    let session_id = Some(info.session_id.clone());
    let initial_log_seq = initial_snapshot
        .run
        .as_ref()
        .and_then(|r| r.logs.last())
        .map_or(0, |l| l.seq.saturating_add(1));

    let (tx, rx) = mpsc::channel::<RemoteUpdate>();
    let _ = thread::Builder::new()
        .name("switch-tui-ipc-sub".to_owned())
        .spawn(move || {
            let Ok((mut sub_client, _)) = IpcClient::connect_info(info, "tui-sub") else {
                let _ = tx.send(RemoteUpdate::Disconnected);
                return;
            };
            if sub_client.subscribe(initial_log_seq).is_err() {
                let _ = tx.send(RemoteUpdate::Disconnected);
                return;
            }
            while let Ok(Some(ev)) = sub_client.next_event() {
                if tx.send(RemoteUpdate::Event(ev)).is_err() {
                    return;
                }
            }
            let _ = tx.send(RemoteUpdate::Disconnected);
        });

    let mut transport = SessionTransport::Remote { client, rx };
    let mut state = SessionUiState::new(initial_snapshot, session_id, false);
    run_session_loop(&mut transport, &mut state)
}

fn run_session_loop(transport: &mut SessionTransport, state: &mut SessionUiState) -> Result<bool, TuiError> {
    let mut guard = TerminalGuard::enter()?;
    let mut last_tick = Instant::now();

    loop {
        transport.drain_updates(state);
        guard.terminal.draw(|frame| render_session(frame, state))?;

        let timeout = TICK_RATE.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
            && matches!(handle_key(state, transport, key), LoopAction::Exit)
        {
            return Ok(matches!(
                state.snapshot.run.as_ref().map(|r| &r.outcome),
                Some(RunOutcome::Done { .. })
            ));
        }

        if last_tick.elapsed() >= TICK_RATE {
            state.tick_count = state.tick_count.wrapping_add(1);
            last_tick = Instant::now();
        }
    }
}

fn sync_stage_clock(stage_started: &mut Option<(String, Instant)>, snapshot: &SessionSnapshot) {
    let active_id = snapshot
        .run
        .as_ref()
        .and_then(|run| run.stages.iter().find(|s| s.status == StageStatus::Active))
        .map(|s| s.id.as_str());
    match active_id {
        Some(id) => {
            if stage_started.as_ref().is_none_or(|(cur, _)| cur != id) {
                *stage_started = Some((id.to_owned(), Instant::now()));
            }
        }
        None => {
            *stage_started = None;
        }
    }
}
