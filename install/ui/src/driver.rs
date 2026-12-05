// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Instant;

use switch_ipc::{IpcClient, SessionInfo};
use switch_session::{InstallerController, SessionCommand, SessionEvent, SessionSnapshot, StageStatus};

use crate::disk_watch::WakeSignal;

const MAX_LOG_ENTRIES: usize = 2_000;

struct LocalDriver {
    controller: Arc<InstallerController>,
    _ipc_info: Option<SessionInfo>,
    sub: switch_session::Subscription,
    bg_tx: mpsc::Sender<SessionCommand>,
}

struct RemoteState {
    snapshot: SessionSnapshot,
    stage_started: Option<(String, Instant)>,
    disconnected: bool,
}

struct RemoteDriver {
    state: Arc<Mutex<RemoteState>>,
    cmd_tx: mpsc::Sender<SessionCommand>,
    pending_confirm_edits: Arc<AtomicUsize>,
}

enum DriverInner {
    Local(LocalDriver),
    Remote(RemoteDriver),
}

pub(crate) struct SessionDriver(DriverInner);

impl SessionDriver {
    pub(crate) fn local(controller: Arc<InstallerController>, ipc_info: Option<SessionInfo>) -> (Self, WakeSignal) {
        let wake = WakeSignal::default();
        let wake_cb = wake.clone();
        let sub = controller.subscribe(Some(Arc::new(move || wake_cb.notify())));

        let (bg_tx, bg_rx) = mpsc::channel::<SessionCommand>();
        let bg_controller = Arc::clone(&controller);
        let _ = thread::Builder::new().name("switch-gui-bg".to_owned()).spawn(move || {
            while let Ok(cmd) = bg_rx.recv() {
                let _ = bg_controller.dispatch(None, cmd);
            }
        });

        (
            Self(DriverInner::Local(LocalDriver {
                controller,
                _ipc_info: ipc_info,
                sub,
                bg_tx,
            })),
            wake,
        )
    }

    pub(crate) fn remote(client: IpcClient, initial_snapshot: SessionSnapshot) -> (Self, WakeSignal) {
        let wake = WakeSignal::default();
        let info = client.info().clone();
        let initial_log_seq = initial_snapshot
            .run
            .as_ref()
            .and_then(|r| r.logs.last())
            .map_or(0, |l| l.seq.saturating_add(1));

        let state = Arc::new(Mutex::new(RemoteState {
            snapshot: initial_snapshot,
            stage_started: None,
            disconnected: false,
        }));
        let pending_confirm_edits = Arc::new(AtomicUsize::new(0));

        let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>();
        {
            let mut cmd_client = client;
            let cmd_state = Arc::clone(&state);
            let cmd_wake = wake.clone();
            let pending = Arc::clone(&pending_confirm_edits);
            let _ = thread::Builder::new()
                .name("switch-gui-ipc-cmd".to_owned())
                .spawn(move || {
                    while let Ok(cmd) = cmd_rx.recv() {
                        let is_confirm = matches!(cmd, SessionCommand::SetConfirmText { .. });
                        match cmd_client.dispatch(None, cmd) {
                            Ok(snap) => {
                                let mut guard = cmd_state.lock().unwrap_or_else(|e| e.into_inner());
                                if snap.revision > guard.snapshot.revision {
                                    sync_stage_clock(&mut guard.stage_started, &snap);
                                    guard.snapshot = snap;
                                }
                                drop(guard);
                                cmd_wake.notify();
                            }
                            Err(switch_ipc::IpcError::Io(_)) => {
                                let mut guard = cmd_state.lock().unwrap_or_else(|e| e.into_inner());
                                guard.disconnected = true;
                                drop(guard);
                                cmd_wake.notify();
                            }
                            Err(_) => {
                                cmd_wake.notify();
                            }
                        }
                        if is_confirm {
                            pending.fetch_sub(1, Ordering::SeqCst);
                            cmd_wake.notify();
                        }
                    }
                });
        }

        {
            let sub_state = Arc::clone(&state);
            let sub_wake = wake.clone();
            let _ = thread::Builder::new()
                .name("switch-gui-ipc-sub".to_owned())
                .spawn(move || {
                    let Ok((mut sub_client, _)) = IpcClient::connect_info(info, "gui-sub") else {
                        let mut guard = sub_state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.disconnected = true;
                        drop(guard);
                        sub_wake.notify();
                        return;
                    };
                    if sub_client.subscribe(initial_log_seq).is_err() {
                        let mut guard = sub_state.lock().unwrap_or_else(|e| e.into_inner());
                        guard.disconnected = true;
                        drop(guard);
                        sub_wake.notify();
                        return;
                    }
                    while let Ok(Some(ev)) = sub_client.next_event() {
                        let mut guard = sub_state.lock().unwrap_or_else(|e| e.into_inner());
                        apply_session_event(&mut guard, ev);
                        drop(guard);
                        sub_wake.notify();
                    }
                    let mut guard = sub_state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.disconnected = true;
                    drop(guard);
                    sub_wake.notify();
                });
        }

        (
            Self(DriverInner::Remote(RemoteDriver {
                state,
                cmd_tx,
                pending_confirm_edits,
            })),
            wake,
        )
    }

    pub(crate) fn is_local(&self) -> bool {
        matches!(self.0, DriverInner::Local(_))
    }

    pub(crate) fn is_disconnected(&self) -> bool {
        match &self.0 {
            DriverInner::Local(_) => false,
            DriverInner::Remote(r) => r.state.lock().unwrap_or_else(|e| e.into_inner()).disconnected,
        }
    }

    pub(crate) fn has_pending_confirm_edits(&self) -> bool {
        match &self.0 {
            DriverInner::Local(_) => false,
            DriverInner::Remote(r) => r.pending_confirm_edits.load(Ordering::SeqCst) > 0,
        }
    }

    pub(crate) fn snapshot(&self) -> SessionSnapshot {
        match &self.0 {
            DriverInner::Local(local) => {
                // Drain buffered events so the unbounded channel never grows while we pull the latest snapshot.
                while local.sub.receiver().try_recv().is_ok() {}
                local.controller.snapshot()
            }
            DriverInner::Remote(remote) => remote.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone(),
        }
    }

    pub(crate) fn dispatch(&self, cmd: SessionCommand) -> Option<SessionSnapshot> {
        match &self.0 {
            DriverInner::Local(local) => {
                if matches!(
                    cmd,
                    SessionCommand::RefreshCards | SessionCommand::RefreshBuilds | SessionCommand::RefreshHostSpace
                ) {
                    let _ = local.bg_tx.send(cmd);
                    return None;
                }
                local.controller.dispatch(None, cmd).ok()
            }
            DriverInner::Remote(remote) => {
                if matches!(cmd, SessionCommand::SetConfirmText { .. }) {
                    remote.pending_confirm_edits.fetch_add(1, Ordering::SeqCst);
                }
                let _ = remote.cmd_tx.send(cmd);
                None
            }
        }
    }
}

fn apply_session_event(state: &mut RemoteState, ev: SessionEvent) {
    match ev {
        SessionEvent::Snapshot { snapshot } => {
            if snapshot.revision >= state.snapshot.revision {
                sync_stage_clock(&mut state.stage_started, &snapshot);
                state.snapshot = *snapshot;
            }
        }
        SessionEvent::StateChanged { snapshot, .. } => {
            if snapshot.revision >= state.snapshot.revision {
                sync_stage_clock(&mut state.stage_started, &snapshot);
                state.snapshot = *snapshot;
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
            state.snapshot.revision = state.snapshot.revision.max(revision);
            let started = match &state.stage_started {
                Some((id, t)) if id == &stage_id => *t,
                _ => {
                    let now = Instant::now();
                    state.stage_started = Some((stage_id.clone(), now));
                    now
                }
            };
            if let Some(run) = state.snapshot.run.as_mut()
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
            state.snapshot.revision = state.snapshot.revision.max(revision);
            if let Some(run) = state.snapshot.run.as_mut()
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
            state.snapshot.revision = state.snapshot.revision.max(revision);
            state.snapshot.connected_clients = connected_clients;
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
