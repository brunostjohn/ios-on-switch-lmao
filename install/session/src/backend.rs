// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::plan::InstallPlan;
use crate::types::{
    BuildOption, CardOption, HostSpaceInfo, LogLevel, ProgressUnit, RunOutcome, StageState, StageStatus,
};

#[cfg(feature = "mock")]
use crate::types::DemoScenario;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalOverrides {
    pub catalog_path: Option<PathBuf>,
    pub catalog_url: Option<String>,
    pub release_tag: Option<String>,
    pub assets_dir: Option<PathBuf>,
    pub boot_tar: Option<PathBuf>,
    pub boot_files_dir: Option<PathBuf>,
    pub ipsw_path: Option<PathBuf>,
    pub os_dmg: Option<PathBuf>,
    pub system_cryptex: Option<PathBuf>,
    pub app_cryptex: Option<PathBuf>,
    pub overlay_dir: Option<PathBuf>,
    pub overlay_builtin_pin: Option<PathBuf>,
    pub overlay_seed_pin: Option<PathBuf>,
    pub bootstrap_dir: Option<PathBuf>,
    pub gpu_dir: Option<PathBuf>,
    pub shader_seed_dir: Option<PathBuf>,
    pub pretranslate_edits: Option<PathBuf>,
    pub translator_version: Option<String>,
    pub pretranslated_os_dir: Option<PathBuf>,
    pub pretranslated_system_cryptex_dir: Option<PathBuf>,
    pub pretranslated_app_cryptex_dir: Option<PathBuf>,
    pub work_dir: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStartRequest {
    pub plan: InstallPlan,
    pub confirm_token: String,
    pub local: LocalOverrides,
    pub no_eject: bool,
    pub force_unmount: bool,
}

#[derive(Clone, Debug)]
pub enum BackendRunEvent {
    SetStages(Vec<StageState>),
    StageStarted {
        stage_id: String,
        irreversible: bool,
    },
    StageProgress {
        stage_id: String,
        done: u64,
        total: Option<u64>,
        unit: ProgressUnit,
        rate_per_sec: Option<f64>,
        eta_secs: Option<u64>,
        substage: Option<String>,
        detail: Option<String>,
        elapsed_ms: u64,
    },
    StageFinished {
        stage_id: String,
        status: StageStatus,
        elapsed_ms: u64,
    },
    SetIrreversible(bool),
    Log {
        level: LogLevel,
        stage_id: Option<String>,
        message: String,
    },
    Finished(RunOutcome),
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("{0}")]
    Message(String),
}

impl From<String> for BackendError {
    fn from(value: String) -> Self {
        Self::Message(value)
    }
}

pub trait InstallerBackend: Send + Sync {
    fn is_mock(&self) -> bool {
        false
    }

    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError>;
    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError>;
    fn probe_host_space(&self) -> HostSpaceInfo;

    fn start_run(
        &self,
        req: RunStartRequest,
        cancel: Arc<AtomicBool>,
        on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    ) -> Result<(), BackendError>;

    #[cfg(feature = "mock")]
    fn scenario(&self) -> Option<DemoScenario> {
        None
    }

    #[cfg(feature = "mock")]
    fn set_scenario(&self, _scenario: DemoScenario) {}
}
