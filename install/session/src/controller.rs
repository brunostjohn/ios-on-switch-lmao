// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::backend::{BackendRunEvent, InstallerBackend, LocalOverrides, RunStartRequest};
use crate::format::DEFAULT_IOS_BYTES;
use crate::plan::{InstallPlan, build_plan_from_selection};
use crate::types::{
    ActiveRunState, BuildOption, CardOption, GateRejection, HardmodStatus, HostSpaceInfo, HostSpaceShortfall, LogEntry,
    Mode, ProgressUnit, RunOutcome, SizeConstraints, StageStatus, SwitchModel, WizardStep,
};

#[cfg(feature = "mock")]
use crate::types::DemoScenario;

const MAX_LOG_ENTRIES: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub session_id: String,
    pub revision: u64,
    pub pid: u32,
    pub version: String,
    pub mock: bool,
    pub connected_clients: usize,
    pub step: WizardStep,
    pub selected_model: Option<SwitchModel>,
    pub hardmod: Option<HardmodStatus>,
    pub rejection: Option<GateRejection>,
    pub mode: Mode,
    pub builds: Vec<BuildOption>,
    pub selected_build_id: Option<String>,
    pub cards: Vec<CardOption>,
    pub selected_card_id: Option<String>,
    pub ios_size_bytes: u64,
    pub resume_journal: bool,
    pub confirm_text: String,
    pub host_space: HostSpaceInfo,
    pub plan: Option<InstallPlan>,
    pub run: Option<ActiveRunState>,
    #[cfg(feature = "mock")]
    pub scenario: Option<DemoScenario>,
}

impl SessionSnapshot {
    pub fn visible_steps(&self) -> Vec<WizardStep> {
        let mut steps = vec![WizardStep::Model, WizardStep::Hardmod, WizardStep::Card];
        if !self.resume_journal {
            steps.push(WizardStep::Setup);
            if self.mode.needs_size() {
                steps.push(WizardStep::Size);
            }
        }
        steps.push(WizardStep::Confirm);
        steps.push(WizardStep::Progress);
        steps
    }

    pub fn selected_build(&self) -> Option<&BuildOption> {
        let id = self.selected_build_id.as_deref()?;
        self.builds.iter().find(|b| b.id == id)
    }

    pub fn selected_card(&self) -> Option<&CardOption> {
        let id = self.selected_card_id.as_deref()?;
        self.cards.iter().find(|c| c.id == id)
    }

    pub fn required_host_bytes(&self) -> u64 {
        if self.resume_journal || !self.mode.needs_build() {
            return 0;
        }
        self.selected_build().map_or(0, |b| b.host_workspace_bytes)
    }

    pub fn host_space_shortfall(&self) -> Option<HostSpaceShortfall> {
        let required_bytes = self.required_host_bytes();
        let available_bytes = self.host_space.available_bytes?;
        (required_bytes > 0 && available_bytes < required_bytes).then_some(HostSpaceShortfall {
            required_bytes,
            available_bytes,
        })
    }

    pub fn can_advance(&self) -> bool {
        if self.rejection.is_some() {
            return false;
        }
        match self.step {
            WizardStep::Model => self.selected_model.is_some(),
            WizardStep::Hardmod => self.hardmod.is_some(),
            WizardStep::Card => self.selected_card().is_some_and(|c| c.selectable_for_picker().is_ok()),
            WizardStep::Setup => {
                let mode_ok = self
                    .selected_card()
                    .is_some_and(|c| c.usable_for_mode(self.mode).is_ok());
                let build_ok = !self.mode.needs_build() || self.selected_build().is_some_and(BuildOption::is_supported);
                mode_ok && build_ok && self.host_space_shortfall().is_none()
            }
            WizardStep::Size => self.selected_card().and_then(|c| c.size_constraints.as_ref()).is_some(),
            WizardStep::Confirm => {
                self.selected_card()
                    .is_some_and(|c| (c.has_hekate || c.is_image_file) && c.matches_confirm(&self.confirm_text))
                    && self.host_space_shortfall().is_none()
            }
            WizardStep::Progress => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionCommand {
    SelectModel {
        model: SwitchModel,
    },
    SelectHardmod {
        status: HardmodStatus,
    },
    DismissRejection,
    SelectCard {
        card_id: String,
    },
    SelectMode {
        mode: Mode,
    },
    SelectBuild {
        build_id: String,
    },
    SetIosSize {
        bytes: u64,
    },
    AdjustIosSize {
        delta_bytes: i64,
    },
    ChooseResumeJournal {
        card_id: String,
    },
    SetConfirmText {
        text: String,
    },
    NextStep,
    PrevStep,
    JumpToStep {
        step: WizardStep,
    },
    RefreshCards,
    RefreshBuilds,
    RefreshHostSpace,
    StartInstall {
        confirm_token: String,
        plan_hash: Option<String>,
        no_eject: Option<bool>,
        force_unmount: Option<bool>,
    },
    CancelInstall,
    RetryInstall,
    Restart,
    #[cfg(feature = "mock")]
    SetScenario {
        scenario: DemoScenario,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SessionEvent {
    Snapshot {
        snapshot: Box<SessionSnapshot>,
    },
    StateChanged {
        revision: u64,
        step: WizardStep,
        snapshot: Box<SessionSnapshot>,
    },
    RunProgress {
        revision: u64,
        stage_id: String,
        done: u64,
        total: Option<u64>,
        unit: ProgressUnit,
        rate_per_sec: Option<f64>,
        eta_secs: Option<u64>,
        substage: Option<String>,
        detail: Option<String>,
    },
    LogAppended {
        revision: u64,
        entry: LogEntry,
    },
    ClientsChanged {
        revision: u64,
        connected_clients: usize,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("stale revision: expected {expected}, current is {actual}")]
    RevisionConflict { expected: u64, actual: u64 },
    #[error("plan hash mismatch: expected {expected}, current plan is {actual}")]
    PlanHashMismatch { expected: String, actual: String },
    #[error("confirmation token does not match target card {expected:?}")]
    ConfirmationMismatch { expected: String },
    #[error("invalid transition: {0}")]
    InvalidTransition(String),
    #[error("cannot cancel once card writes have started")]
    IrreversibleCancel,
    #[error("backend error: {0}")]
    Backend(String),
}

impl SessionError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::RevisionConflict { .. } => "revision_conflict",
            Self::PlanHashMismatch { .. } => "plan_hash_mismatch",
            Self::ConfirmationMismatch { .. } => "confirmation_mismatch",
            Self::InvalidTransition(_) => "invalid_transition",
            Self::IrreversibleCancel => "irreversible_cancel",
            Self::Backend(_) => "backend_error",
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::RevisionConflict { .. })
    }

    pub fn current_revision(&self) -> Option<u64> {
        match self {
            Self::RevisionConflict { actual, .. } => Some(*actual),
            _ => None,
        }
    }
}

pub struct Subscription {
    id: u64,
    rx: mpsc::Receiver<SessionEvent>,
    controller: Arc<InstallerController>,
}

impl Subscription {
    pub fn receiver(&self) -> &mpsc::Receiver<SessionEvent> {
        &self.rx
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.controller.unsubscribe(self.id);
    }
}

struct Subscriber {
    id: u64,
    tx: mpsc::Sender<SessionEvent>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct Inner {
    snapshot: SessionSnapshot,
    local: LocalOverrides,
    no_eject: bool,
    force_unmount: bool,
    next_log_seq: u64,
    cancel_flag: Option<Arc<AtomicBool>>,
    subscribers: Vec<Subscriber>,
}

pub struct InstallerController {
    backend: Arc<dyn InstallerBackend>,
    inner: Mutex<Inner>,
    next_sub_id: AtomicU64,
}

impl InstallerController {
    pub fn new(
        backend: Arc<dyn InstallerBackend>,
        session_id: impl Into<String>,
        version: impl Into<String>,
        local: LocalOverrides,
    ) -> Arc<Self> {
        let builds = backend.list_builds().unwrap_or_default();
        let cards = backend.list_cards().unwrap_or_default();
        let host_space = backend.probe_host_space();
        let selected_build_id = builds.iter().find(|b| b.is_supported()).map(|b| b.id.clone());
        let selected_card_id = first_selectable_card_id(&cards);
        let ios_size_bytes = selected_card_id
            .as_deref()
            .and_then(|id| cards.iter().find(|c| c.id == id))
            .and_then(|c| c.size_constraints.as_ref())
            .map_or(DEFAULT_IOS_BYTES, SizeConstraints::default_size);

        let mut snapshot = SessionSnapshot {
            session_id: session_id.into(),
            revision: 1,
            pid: std::process::id(),
            version: version.into(),
            mock: backend.is_mock(),
            connected_clients: 0,
            step: WizardStep::Model,
            selected_model: None,
            hardmod: None,
            rejection: None,
            mode: Mode::PartitionAndInstall,
            builds,
            selected_build_id,
            cards,
            selected_card_id,
            ios_size_bytes,
            resume_journal: false,
            confirm_text: String::new(),
            host_space,
            plan: None,
            run: None,
            #[cfg(feature = "mock")]
            scenario: backend.scenario(),
        };
        sync_mode_for_selected_card(&mut snapshot);
        sync_size_for_selected_card(&mut snapshot);
        recompute_plan(&mut snapshot);

        Arc::new(Self {
            backend,
            inner: Mutex::new(Inner {
                snapshot,
                local,
                no_eject: false,
                force_unmount: false,
                next_log_seq: 1,
                cancel_flag: None,
                subscribers: Vec::new(),
            }),
            next_sub_id: AtomicU64::new(1),
        })
    }

    pub fn backend(&self) -> &Arc<dyn InstallerBackend> {
        &self.backend
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone()
    }

    pub fn subscribe(self: &Arc<Self>, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Subscription {
        let id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.subscribers.push(Subscriber { id, tx, wake });
        Subscription {
            id,
            rx,
            controller: Arc::clone(self),
        }
    }

    fn unsubscribe(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.subscribers.retain(|s| s.id != id);
    }

    pub fn set_connected_clients(&self, count: usize) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.snapshot.connected_clients == count {
            return;
        }
        inner.snapshot.connected_clients = count;
        let rev = inner.snapshot.revision;
        broadcast(
            &mut inner,
            SessionEvent::ClientsChanged {
                revision: rev,
                connected_clients: count,
            },
        );
    }

    pub fn set_local_overrides(&self, local: LocalOverrides, no_eject: bool, force_unmount: bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.local = local;
        inner.no_eject = no_eject;
        inner.force_unmount = force_unmount;
    }

    pub fn sync_cards_from_backend(self: &Arc<Self>) -> Result<SessionSnapshot, SessionError> {
        let cards = self
            .backend
            .list_cards()
            .map_err(|e| SessionError::Backend(e.to_string()))?;
        let host_space = self.backend.probe_host_space();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        apply_refreshed_cards(&mut inner.snapshot, cards);
        inner.snapshot.host_space = host_space;
        recompute_plan(&mut inner.snapshot);
        inner.snapshot.revision += 1;
        let snap = inner.snapshot.clone();
        broadcast_state(&mut inner);
        Ok(snap)
    }

    pub fn dispatch(
        self: &Arc<Self>,
        expected_revision: Option<u64>,
        cmd: SessionCommand,
    ) -> Result<SessionSnapshot, SessionError> {
        if matches!(cmd, SessionCommand::RefreshCards) {
            if let Some(exp) = expected_revision {
                let actual = self.snapshot().revision;
                if actual != exp {
                    return Err(SessionError::RevisionConflict { expected: exp, actual });
                }
            }
            return self.sync_cards_from_backend();
        }
        if matches!(cmd, SessionCommand::RefreshBuilds) {
            if let Some(exp) = expected_revision {
                let actual = self.snapshot().revision;
                if actual != exp {
                    return Err(SessionError::RevisionConflict { expected: exp, actual });
                }
            }
            let builds = self
                .backend
                .list_builds()
                .map_err(|e| SessionError::Backend(e.to_string()))?;
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.snapshot.builds = builds;
            if inner.snapshot.selected_build().is_none() {
                inner.snapshot.selected_build_id = inner
                    .snapshot
                    .builds
                    .iter()
                    .find(|b| b.is_supported())
                    .map(|b| b.id.clone());
            }
            recompute_plan(&mut inner.snapshot);
            inner.snapshot.revision += 1;
            let snap = inner.snapshot.clone();
            broadcast_state(&mut inner);
            return Ok(snap);
        }
        if matches!(cmd, SessionCommand::RefreshHostSpace) {
            if let Some(exp) = expected_revision {
                let actual = self.snapshot().revision;
                if actual != exp {
                    return Err(SessionError::RevisionConflict { expected: exp, actual });
                }
            }
            let host_space = self.backend.probe_host_space();
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.snapshot.host_space = host_space;
            recompute_plan(&mut inner.snapshot);
            inner.snapshot.revision += 1;
            let snap = inner.snapshot.clone();
            broadcast_state(&mut inner);
            return Ok(snap);
        }

        let start_request: Option<(RunStartRequest, Arc<AtomicBool>)>;
        let snap = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exp) = expected_revision {
                let actual = inner.snapshot.revision;
                if actual != exp {
                    return Err(SessionError::RevisionConflict { expected: exp, actual });
                }
            }
            start_request = self.apply_command_locked(&mut inner, cmd)?;
            recompute_plan(&mut inner.snapshot);
            inner.snapshot.revision += 1;
            let snap = inner.snapshot.clone();
            broadcast_state(&mut inner);
            snap
        };

        if let Some((req, cancel)) = start_request {
            let controller = Arc::clone(self);
            let res = self.backend.start_run(
                req,
                cancel,
                Box::new(move |ev| {
                    controller.handle_backend_event(ev);
                }),
            );
            if let Err(err) = res {
                self.handle_backend_event(BackendRunEvent::Finished(RunOutcome::Failed {
                    title: "Failed to start installation".to_owned(),
                    message: err.to_string(),
                    failed_stage: "startup".to_owned(),
                    card_state: "Untouched".to_owned(),
                    log_path: None,
                }));
                return Err(SessionError::Backend(err.to_string()));
            }
            return Ok(self.snapshot());
        }

        Ok(snap)
    }

    fn apply_command_locked(
        &self,
        inner: &mut Inner,
        cmd: SessionCommand,
    ) -> Result<Option<(RunStartRequest, Arc<AtomicBool>)>, SessionError> {
        let s = &mut inner.snapshot;
        match cmd {
            SessionCommand::SelectModel { model } => {
                ensure_not_running(s)?;
                s.selected_model = Some(model);
                s.rejection = None;
            }
            SessionCommand::SelectHardmod { status } => {
                ensure_not_running(s)?;
                s.hardmod = Some(status);
                s.rejection = None;
            }
            SessionCommand::DismissRejection => {
                s.rejection = None;
            }
            SessionCommand::SelectCard { card_id } => {
                ensure_not_running(s)?;
                let card = s
                    .cards
                    .iter()
                    .find(|c| c.id == card_id || c.device_path == card_id)
                    .ok_or_else(|| SessionError::InvalidTransition(format!("card {card_id:?} not found")))?;
                if let Err(reason) = card.selectable_for_picker() {
                    return Err(SessionError::InvalidTransition(reason));
                }
                s.selected_card_id = Some(card.id.clone());
                s.rejection = None;
                s.resume_journal = false;
                s.confirm_text.clear();
                sync_mode_for_selected_card(s);
                sync_size_for_selected_card(s);
            }
            SessionCommand::SelectMode { mode } => {
                ensure_not_running(s)?;
                if let Some(card) = s.selected_card()
                    && let Err(reason) = card.usable_for_mode(mode)
                {
                    return Err(SessionError::InvalidTransition(reason));
                }
                s.mode = mode;
                s.resume_journal = false;
                sync_size_for_selected_card(s);
            }
            SessionCommand::SelectBuild { build_id } => {
                ensure_not_running(s)?;
                let b = s
                    .builds
                    .iter()
                    .find(|b| b.id == build_id)
                    .ok_or_else(|| SessionError::InvalidTransition(format!("build {build_id:?} not found")))?;
                if let Some(reason) = &b.unsupported_reason {
                    return Err(SessionError::InvalidTransition(reason.clone()));
                }
                s.selected_build_id = Some(b.id.clone());
            }
            SessionCommand::SetIosSize { bytes } => {
                ensure_not_running(s)?;
                if let Some(constraints) = s.selected_card().and_then(|c| c.size_constraints.as_ref()) {
                    s.ios_size_bytes = constraints.clamp_aligned(bytes);
                } else {
                    s.ios_size_bytes = bytes;
                }
            }
            SessionCommand::AdjustIosSize { delta_bytes } => {
                ensure_not_running(s)?;
                let target = if delta_bytes >= 0 {
                    s.ios_size_bytes.saturating_add(delta_bytes as u64)
                } else {
                    s.ios_size_bytes.saturating_sub(delta_bytes.unsigned_abs())
                };
                if let Some(constraints) = s.selected_card().and_then(|c| c.size_constraints.as_ref()) {
                    s.ios_size_bytes = constraints.clamp_aligned(target);
                }
            }
            SessionCommand::ChooseResumeJournal { card_id } => {
                ensure_not_running(s)?;
                let card = s
                    .cards
                    .iter()
                    .find(|c| c.id == card_id)
                    .ok_or_else(|| SessionError::InvalidTransition(format!("card {card_id:?} not found")))?;
                if card.pending_journal.is_none() {
                    return Err(SessionError::InvalidTransition("no pending journal on card".into()));
                }
                s.selected_card_id = Some(card.id.clone());
                s.rejection = None;
                s.resume_journal = true;
                s.confirm_text.clear();
                s.step = WizardStep::Confirm;
            }
            SessionCommand::SetConfirmText { text } => {
                ensure_not_running(s)?;
                s.confirm_text = text;
            }
            SessionCommand::NextStep => {
                if !s.can_advance() {
                    return Err(SessionError::InvalidTransition(format!(
                        "cannot advance from {:?}",
                        s.step
                    )));
                }
                match s.step {
                    WizardStep::Model => {
                        if let Some(model) = s.selected_model
                            && !model.is_supported()
                        {
                            s.rejection = Some(GateRejection::UnsupportedModel { model });
                            return Ok(None);
                        }
                    }
                    WizardStep::Hardmod => {
                        if let Some(status) = s.hardmod
                            && !status.is_supported()
                        {
                            s.rejection = Some(GateRejection::NotHardmodded);
                            return Ok(None);
                        }
                    }
                    WizardStep::Card => {
                        if let Some(card) = s.selected_card()
                            && !card.has_hekate
                            && !card.is_image_file
                        {
                            s.rejection = Some(GateRejection::HekateNotFound {
                                card_name: card.name.clone(),
                                card_id: card.id.clone(),
                                device_path: card.device_path.clone(),
                            });
                            return Ok(None);
                        }
                    }
                    _ => {}
                }
                s.rejection = None;
                let steps = s.visible_steps();
                if let Some(pos) = steps.iter().position(|st| *st == s.step)
                    && let Some(&next) = steps.get(pos + 1)
                {
                    s.step = next;
                    if next == WizardStep::Confirm {
                        s.confirm_text.clear();
                    } else if next == WizardStep::Progress {
                        let token = s.confirm_text.clone();
                        return Ok(Some(prepare_start_locked(inner, token, None, None, None)?));
                    }
                }
            }
            SessionCommand::PrevStep => {
                if s.step == WizardStep::Progress {
                    return Err(SessionError::InvalidTransition("cannot go back during progress".into()));
                }
                if s.rejection.is_some() {
                    s.rejection = None;
                    return Ok(None);
                }
                let steps = s.visible_steps();
                if let Some(pos) = steps.iter().position(|st| *st == s.step)
                    && pos > 0
                {
                    s.step = steps[pos - 1];
                }
            }
            SessionCommand::JumpToStep { step } => {
                if s.step == WizardStep::Progress || step == WizardStep::Progress {
                    return Err(SessionError::InvalidTransition("cannot jump to/from progress".into()));
                }
                let steps = s.visible_steps();
                if let Some(target_idx) = steps.iter().position(|st| *st == step)
                    && target_idx < steps.len()
                {
                    s.rejection = None;
                    s.step = step;
                }
            }
            SessionCommand::StartInstall {
                confirm_token,
                plan_hash,
                no_eject,
                force_unmount,
            } => {
                ensure_not_running(s)?;
                return Ok(Some(prepare_start_locked(
                    inner,
                    confirm_token,
                    plan_hash.as_deref(),
                    no_eject,
                    force_unmount,
                )?));
            }
            SessionCommand::CancelInstall => {
                let Some(run) = s.run.as_ref() else {
                    return Err(SessionError::InvalidTransition("no active install".into()));
                };
                if run.irreversible_entered {
                    return Err(SessionError::IrreversibleCancel);
                }
                if !matches!(run.outcome, RunOutcome::Running) {
                    return Err(SessionError::InvalidTransition("install is not running".into()));
                }
                if let Some(flag) = &inner.cancel_flag {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            SessionCommand::RetryInstall => {
                let token = s.confirm_text.clone();
                if token.is_empty()
                    && let Some(card) = s.selected_card()
                {
                    let id = card.id.clone();
                    return Ok(Some(prepare_start_locked(inner, id, None, None, None)?));
                }
                return Ok(Some(prepare_start_locked(inner, token, None, None, None)?));
            }
            SessionCommand::Restart => {
                if let Some(run) = s.run.as_ref()
                    && matches!(run.outcome, RunOutcome::Running)
                {
                    return Err(SessionError::InvalidTransition("cannot restart while running".into()));
                }
                s.step = WizardStep::Model;
                s.selected_model = None;
                s.hardmod = None;
                s.rejection = None;
                s.resume_journal = false;
                s.confirm_text.clear();
                s.run = None;
                inner.cancel_flag = None;
            }
            #[cfg(feature = "mock")]
            SessionCommand::SetScenario { scenario } => {
                if let Some(flag) = inner.cancel_flag.take() {
                    flag.store(true, Ordering::SeqCst);
                }
                self.backend.set_scenario(scenario);
                s.scenario = Some(scenario);
                let cards = self.backend.list_cards().unwrap_or_default();
                let host_space = self.backend.probe_host_space();
                s.cards = cards;
                s.host_space = host_space;
                s.rejection = None;
                s.resume_journal = false;
                s.confirm_text.clear();
                s.run = None;
                s.selected_card_id = first_selectable_card_id(&s.cards);
                sync_mode_for_selected_card(s);
                sync_size_for_selected_card(s);
                if s.step == WizardStep::Progress {
                    s.step = WizardStep::Card;
                }
            }
            SessionCommand::RefreshCards | SessionCommand::RefreshBuilds | SessionCommand::RefreshHostSpace => {
                unreachable!()
            }
        }
        Ok(None)
    }

    fn handle_backend_event(&self, ev: BackendRunEvent) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match ev {
            BackendRunEvent::SetStages(stages) => {
                if let Some(run) = inner.snapshot.run.as_mut() {
                    run.stages = stages;
                    run.active_index = 0;
                }
                inner.snapshot.revision += 1;
                broadcast_state(&mut inner);
            }
            BackendRunEvent::StageStarted { stage_id, irreversible } => {
                if let Some(run) = inner.snapshot.run.as_mut() {
                    if irreversible {
                        run.irreversible_entered = true;
                    }
                    if let Some((idx, stage)) = run.stages.iter_mut().enumerate().find(|(_, st)| st.id == stage_id) {
                        run.active_index = idx;
                        stage.status = StageStatus::Active;
                        stage.irreversible |= irreversible;
                    }
                }
                inner.snapshot.revision += 1;
                broadcast_state(&mut inner);
            }
            BackendRunEvent::StageProgress {
                stage_id,
                done,
                total,
                unit,
                rate_per_sec,
                eta_secs,
                substage,
                detail,
                elapsed_ms,
            } => {
                if let Some(run) = inner.snapshot.run.as_mut()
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
                        stage.substage = substage.clone();
                    }
                    if let Some(d) = &detail {
                        stage.detail = d.clone();
                    }
                    stage.elapsed_ms = elapsed_ms;
                }
                let rev = inner.snapshot.revision;
                broadcast(
                    &mut inner,
                    SessionEvent::RunProgress {
                        revision: rev,
                        stage_id,
                        done,
                        total,
                        unit,
                        rate_per_sec,
                        eta_secs,
                        substage,
                        detail,
                    },
                );
            }
            BackendRunEvent::StageFinished {
                stage_id,
                status,
                elapsed_ms,
            } => {
                if let Some(run) = inner.snapshot.run.as_mut()
                    && let Some(stage) = run.stages.iter_mut().find(|st| st.id == stage_id)
                {
                    stage.status = status;
                    stage.elapsed_ms = elapsed_ms;
                    if status == StageStatus::Done {
                        if let Some(total) = stage.total {
                            stage.done = total;
                        }
                        stage.detail = "Complete".to_owned();
                    }
                }
                inner.snapshot.revision += 1;
                broadcast_state(&mut inner);
            }
            BackendRunEvent::SetIrreversible(flag) => {
                if let Some(run) = inner.snapshot.run.as_mut() {
                    run.irreversible_entered |= flag;
                }
                inner.snapshot.revision += 1;
                broadcast_state(&mut inner);
            }
            BackendRunEvent::Log {
                level,
                stage_id,
                message,
            } => {
                let seq = inner.next_log_seq;
                inner.next_log_seq += 1;
                let entry = LogEntry {
                    seq,
                    timestamp_ms: now_ms(),
                    level,
                    stage_id,
                    message,
                };
                if let Some(run) = inner.snapshot.run.as_mut() {
                    run.logs.push(entry.clone());
                    if run.logs.len() > MAX_LOG_ENTRIES {
                        let excess = run.logs.len() - MAX_LOG_ENTRIES;
                        run.logs.drain(0..excess);
                    }
                }
                let rev = inner.snapshot.revision;
                broadcast(&mut inner, SessionEvent::LogAppended { revision: rev, entry });
            }
            BackendRunEvent::Finished(outcome) => {
                if let Some(run) = inner.snapshot.run.as_mut() {
                    run.outcome = outcome;
                }
                inner.cancel_flag = None;
                inner.snapshot.revision += 1;
                broadcast_state(&mut inner);
            }
        }
    }
}

fn ensure_not_running(s: &SessionSnapshot) -> Result<(), SessionError> {
    if s.run.as_ref().is_some_and(|r| matches!(r.outcome, RunOutcome::Running)) {
        return Err(SessionError::InvalidTransition(
            "cannot modify configuration while installation is running".into(),
        ));
    }
    Ok(())
}

fn prepare_start_locked(
    inner: &mut Inner,
    confirm_token: String,
    expected_plan_hash: Option<&str>,
    no_eject: Option<bool>,
    force_unmount: Option<bool>,
) -> Result<(RunStartRequest, Arc<AtomicBool>), SessionError> {
    recompute_plan(&mut inner.snapshot);
    let card = inner
        .snapshot
        .selected_card()
        .cloned()
        .ok_or_else(|| SessionError::InvalidTransition("no target card selected".into()))?;
    if !card.has_hekate && !card.is_image_file {
        return Err(SessionError::InvalidTransition(
            "hekate was not found on the selected card".into(),
        ));
    }
    if !card.is_image_file && !card.matches_confirm(&confirm_token) {
        return Err(SessionError::ConfirmationMismatch {
            expected: card.id.clone(),
        });
    }
    if let Some(shortfall) = inner.snapshot.host_space_shortfall() {
        return Err(SessionError::InvalidTransition(format!(
            "insufficient host disk space: need {} bytes, have {} bytes",
            shortfall.required_bytes, shortfall.available_bytes
        )));
    }
    let plan = inner
        .snapshot
        .plan
        .clone()
        .ok_or_else(|| SessionError::InvalidTransition("install plan is incomplete".into()))?;
    if let Some(expected) = expected_plan_hash
        && expected != plan.plan_hash
    {
        return Err(SessionError::PlanHashMismatch {
            expected: expected.to_owned(),
            actual: plan.plan_hash,
        });
    }

    let cancel = Arc::new(AtomicBool::new(false));
    inner.cancel_flag = Some(Arc::clone(&cancel));
    inner.snapshot.confirm_text = confirm_token.clone();
    inner.snapshot.step = WizardStep::Progress;
    inner.snapshot.run = Some(ActiveRunState {
        device_path: plan.device_path.clone(),
        build_id: plan.build_id.clone(),
        plan_hash: plan.plan_hash.clone(),
        resuming_journal: plan.resume_journal,
        stages: Vec::new(),
        active_index: 0,
        irreversible_entered: false,
        logs: Vec::new(),
        outcome: RunOutcome::Running,
    });

    Ok((
        RunStartRequest {
            plan,
            confirm_token,
            local: inner.local.clone(),
            no_eject: no_eject.unwrap_or(inner.no_eject),
            force_unmount: force_unmount.unwrap_or(inner.force_unmount),
        },
        cancel,
    ))
}

fn apply_refreshed_cards(s: &mut SessionSnapshot, cards: Vec<CardOption>) {
    s.cards = cards;
    if let Some(GateRejection::HekateNotFound { card_id, .. }) = &s.rejection
        && !s.cards.iter().any(|c| c.id == *card_id)
    {
        s.rejection = None;
    }
    let keep = s
        .selected_card_id
        .as_deref()
        .is_some_and(|id| s.cards.iter().any(|c| c.id == id && c.selectable_for_picker().is_ok()));
    if !keep {
        s.selected_card_id = first_selectable_card_id(&s.cards);
    }
    sync_mode_for_selected_card(s);
    sync_size_for_selected_card(s);
}

fn sync_mode_for_selected_card(s: &mut SessionSnapshot) {
    let Some(card) = s.selected_card() else {
        return;
    };
    if !card.has_hekate && !card.is_image_file {
        return;
    }
    if card.usable_for_mode(s.mode).is_err()
        && let Some(&fallback) = Mode::ALL.iter().find(|&&m| card.usable_for_mode(m).is_ok())
    {
        s.mode = fallback;
    }
}

fn sync_size_for_selected_card(s: &mut SessionSnapshot) {
    if let Some(constraints) = s.selected_card().and_then(|c| c.size_constraints.as_ref()) {
        s.ios_size_bytes = constraints.clamp_aligned(s.ios_size_bytes);
    }
}

fn recompute_plan(s: &mut SessionSnapshot) {
    let Some(card) = s.selected_card() else {
        s.plan = None;
        return;
    };
    let build = s.selected_build();
    let ios_size = (s.mode.needs_size() && !s.resume_journal).then_some(s.ios_size_bytes);
    s.plan = Some(build_plan_from_selection(
        s.mode,
        card,
        build,
        ios_size,
        card.slot.partition_index(),
        s.resume_journal,
        s.host_space.available_bytes,
    ));
}

fn first_selectable_card_id(cards: &[CardOption]) -> Option<String> {
    cards
        .iter()
        .find(|c| c.selectable_for_picker().is_ok())
        .map(|c| c.id.clone())
}

fn broadcast_state(inner: &mut Inner) {
    let ev = SessionEvent::StateChanged {
        revision: inner.snapshot.revision,
        step: inner.snapshot.step,
        snapshot: Box::new(inner.snapshot.clone()),
    };
    broadcast(inner, ev);
}

fn broadcast(inner: &mut Inner, ev: SessionEvent) {
    inner.subscribers.retain(|sub| {
        if sub.tx.send(ev.clone()).is_err() {
            return false;
        }
        if let Some(wake) = &sub.wake {
            wake();
        }
        true
    });
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
