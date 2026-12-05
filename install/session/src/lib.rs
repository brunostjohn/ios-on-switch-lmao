// SPDX-License-Identifier: GPL-3.0-or-later
pub mod backend;
pub mod controller;
pub mod format;
#[cfg(feature = "mock")]
pub mod mock_backend;
pub mod plan;
pub mod types;

pub use backend::{BackendError, BackendRunEvent, InstallerBackend, LocalOverrides, RunStartRequest};
pub use controller::{InstallerController, SessionCommand, SessionError, SessionEvent, SessionSnapshot, Subscription};
pub use format::{
    ALIGN_BYTES, COARSE_STEP_BYTES, DEFAULT_IOS_BYTES, FINE_STEP_BYTES, GIB, KIB, MIB, TIB, align_down, align_up,
    disk_confirm_token, format_bytes, format_count, format_duration, format_gib, interpolate_samples, snap_nearest,
};
#[cfg(feature = "mock")]
pub use mock_backend::MockBackend;
pub use plan::{InstallPlan, build_plan_from_selection, compute_card_fingerprint, compute_plan_hash};
#[cfg(feature = "mock")]
pub use types::DemoScenario;
pub use types::{
    ActiveRunState, BuildOption, CardOption, DiskSegments, GateRejection, HardmodStatus, HostSpaceInfo,
    HostSpaceShortfall, LogEntry, LogLevel, Mode, PendingJournal, ProgressUnit, RelocationEstimate, RunOutcome,
    SizeConstraints, SlotStatus, StageState, StageStatus, SwitchModel, WizardStep,
};
