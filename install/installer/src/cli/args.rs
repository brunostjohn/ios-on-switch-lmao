// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use switch_session::{HardmodStatus, SwitchModel, WizardStep};

use crate::cli::CliMode;
use crate::cli::overrides::{CatalogArgs, LocalOverrideArgs};
use crate::validate::parse_size_bytes;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliSwitchModel {
    V1,
    V2,
    Lite,
    Oled,
}

impl From<CliSwitchModel> for SwitchModel {
    fn from(value: CliSwitchModel) -> Self {
        match value {
            CliSwitchModel::V1 => SwitchModel::V1,
            CliSwitchModel::V2 => SwitchModel::V2,
            CliSwitchModel::Lite => SwitchModel::Lite,
            CliSwitchModel::Oled => SwitchModel::Oled,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliHardmod {
    Yes,
    No,
}

impl From<CliHardmod> for HardmodStatus {
    fn from(value: CliHardmod) -> Self {
        match value {
            CliHardmod::Yes => HardmodStatus::Yes,
            CliHardmod::No => HardmodStatus::No,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliWizardStep {
    Model,
    Hardmod,
    Card,
    Setup,
    Size,
    Confirm,
}

impl From<CliWizardStep> for WizardStep {
    fn from(value: CliWizardStep) -> Self {
        match value {
            CliWizardStep::Model => WizardStep::Model,
            CliWizardStep::Hardmod => WizardStep::Hardmod,
            CliWizardStep::Card => WizardStep::Card,
            CliWizardStep::Setup => WizardStep::Setup,
            CliWizardStep::Size => WizardStep::Size,
            CliWizardStep::Confirm => WizardStep::Confirm,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliDemoScenario {
    Standard,
    #[value(name = "no-hekate")]
    NoHekate,
    #[value(name = "low-host-space")]
    LowHostSpace,
    #[value(name = "pending-journal")]
    PendingJournal,
    #[value(name = "write-error")]
    WriteError,
    #[value(name = "no-cards")]
    NoCards,
}

#[cfg(feature = "mock")]
impl From<CliDemoScenario> for switch_session::DemoScenario {
    fn from(value: CliDemoScenario) -> Self {
        match value {
            CliDemoScenario::Standard => Self::Standard,
            CliDemoScenario::NoHekate => Self::NoHekate,
            CliDemoScenario::LowHostSpace => Self::LowHostSpace,
            CliDemoScenario::PendingJournal => Self::PendingJournal,
            CliDemoScenario::WriteError => Self::WriteError,
            CliDemoScenario::NoCards => Self::NoCards,
        }
    }
}

#[derive(Clone, Debug, Args)]
pub struct DescribeArgs {
    /// Optional command path to inspect (e.g. `install` or `session set`).
    pub command: Vec<String>,
}

#[derive(Clone, Debug, Args)]
pub struct DoctorArgs {
    #[command(flatten)]
    pub catalog: CatalogArgs,
    /// Override cache/work directory to check free space on.
    #[arg(long)]
    pub cache_dir: Option<PathBuf>,
    /// Skip remote catalog reachability probe.
    #[arg(long)]
    pub offline: bool,
}

#[derive(Clone, Debug, Subcommand)]
pub enum CardsCommand {
    /// List removable microSD cards (or inspect a single --image).
    List {
        /// Inspect a local disk-image file instead of removable hardware cards.
        #[arg(long)]
        image: Option<PathBuf>,
    },
    /// Inspect one removable card id, device path, or disk image file in detail.
    Inspect {
        /// Card id (e.g. disk4, sdb, PhysicalDrive2), device path, or image file path.
        target: String,
    },
}

#[derive(Clone, Debug, Subcommand)]
pub enum BuildsCommand {
    /// List available iPadOS builds from the release catalog.
    List(CatalogArgs),
}

#[derive(Clone, Debug, Args)]
pub struct PlanArgs {
    /// Operation mode to plan.
    #[arg(long, value_enum)]
    pub mode: Option<CliMode>,
    /// Target removable disk id or device path.
    #[arg(long, conflicts_with = "image")]
    pub card: Option<String>,
    /// Target local disk-image file.
    #[arg(long, conflicts_with = "card")]
    pub image: Option<PathBuf>,
    /// Target build id from the catalog.
    #[arg(long)]
    pub build: Option<String>,
    /// Desired iOS partition size (e.g. 64G, 64GiB, 32768M, or bytes; 16 MiB aligned).
    #[arg(long, value_parser = parse_size_bytes)]
    pub ios_size: Option<u64>,
    /// Explicit GPT partition index for install mode.
    #[arg(long)]
    pub partition: Option<u32>,
    /// Plan resuming an interrupted partition journal.
    #[arg(long)]
    pub resume: bool,
    #[command(flatten)]
    pub local: LocalOverrideArgs,
}

#[derive(Clone, Debug, Args)]
pub struct InstallArgs {
    /// Install mode (defaults to install; pass partition-and-install to carve and install in one pass).
    #[arg(long, value_enum)]
    pub mode: Option<CliMode>,
    /// Target removable disk id or device path.
    #[arg(long, conflicts_with = "image")]
    pub card: Option<String>,
    /// Target local disk-image file.
    #[arg(long, conflicts_with = "card")]
    pub image: Option<PathBuf>,
    /// Target build id from the catalog.
    #[arg(long)]
    pub build: Option<String>,
    /// Desired iOS partition size when carving a partition (16 MiB aligned).
    #[arg(long, value_parser = parse_size_bytes)]
    pub ios_size: Option<u64>,
    /// Explicit GPT partition index.
    #[arg(long)]
    pub partition: Option<u32>,
    /// Resume an interrupted partition journal before installing.
    #[arg(long)]
    pub resume: bool,
    /// Exact device confirmation token matching the target card id.
    #[arg(long = "confirm-device", alias = "confirm")]
    pub confirm_device: Option<String>,
    /// Expected plan_hash returned by `plan`; refuses execution if the target drifted.
    #[arg(long)]
    pub plan_hash: Option<String>,
    /// Confirm destructive writes non-interactively.
    #[arg(long, alias = "no-input", alias = "non-interactive")]
    pub yes: bool,
    /// Leave the card attached instead of ejecting after completion.
    #[arg(long)]
    pub no_eject: bool,
    /// Force-unmount busy volumes on the selected card.
    #[arg(long)]
    pub force_unmount: bool,
    /// Stream NDJSON progress events to stdout during execution.
    #[arg(long)]
    pub stream: bool,
    /// Wait for completion (pass --wait=false to start a detached background session).
    #[arg(long, default_value_t = true, default_missing_value = "true", num_args = 0..=1, action = clap::ArgAction::Set)]
    pub wait: bool,
    #[command(flatten)]
    pub local: LocalOverrideArgs,
}

#[derive(Clone, Debug, Args)]
pub struct PartitionArgs {
    /// Target removable disk id or device path.
    #[arg(long, conflicts_with = "image")]
    pub card: Option<String>,
    /// Target local disk-image file.
    #[arg(long, conflicts_with = "card")]
    pub image: Option<PathBuf>,
    /// Desired iOS partition size (e.g. 64G; 16 MiB aligned).
    #[arg(long, value_parser = parse_size_bytes)]
    pub ios_size: Option<u64>,
    /// Resume an interrupted partition journal.
    #[arg(long)]
    pub resume: bool,
    /// Exact device confirmation token matching the target card id.
    #[arg(long = "confirm-device", alias = "confirm")]
    pub confirm_device: Option<String>,
    /// Expected plan_hash returned by `plan`.
    #[arg(long)]
    pub plan_hash: Option<String>,
    /// Confirm destructive writes non-interactively.
    #[arg(long, alias = "no-input", alias = "non-interactive")]
    pub yes: bool,
    /// Leave the card attached instead of ejecting after completion.
    #[arg(long)]
    pub no_eject: bool,
    /// Force-unmount busy volumes on the selected card.
    #[arg(long)]
    pub force_unmount: bool,
    /// Stream NDJSON progress events to stdout during execution.
    #[arg(long)]
    pub stream: bool,
    /// Wait for completion (pass --wait=false to start a detached background session).
    #[arg(long, default_value_t = true, default_missing_value = "true", num_args = 0..=1, action = clap::ArgAction::Set)]
    pub wait: bool,
    /// Override cache/work directory.
    #[arg(long)]
    pub cache_dir: Option<PathBuf>,
    /// Override run log file path.
    #[arg(long)]
    pub log_file: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct ResumeArgs {
    /// Target removable disk id or device path.
    #[arg(long, conflicts_with = "image")]
    pub card: Option<String>,
    /// Target local disk-image file.
    #[arg(long, conflicts_with = "card")]
    pub image: Option<PathBuf>,
    /// Exact device confirmation token matching the target card id.
    #[arg(long = "confirm-device", alias = "confirm")]
    pub confirm_device: Option<String>,
    /// Expected plan_hash returned by `plan`.
    #[arg(long)]
    pub plan_hash: Option<String>,
    /// Confirm destructive writes non-interactively.
    #[arg(long, alias = "no-input", alias = "non-interactive")]
    pub yes: bool,
    /// Leave the card attached instead of ejecting after completion.
    #[arg(long)]
    pub no_eject: bool,
    /// Force-unmount busy volumes on the selected card.
    #[arg(long)]
    pub force_unmount: bool,
    /// Stream NDJSON progress events to stdout during execution.
    #[arg(long)]
    pub stream: bool,
    /// Wait for completion (pass --wait=false to start a detached background session).
    #[arg(long, default_value_t = true, default_missing_value = "true", num_args = 0..=1, action = clap::ArgAction::Set)]
    pub wait: bool,
    /// Override cache/work directory.
    #[arg(long)]
    pub cache_dir: Option<PathBuf>,
    /// Override run log file path.
    #[arg(long)]
    pub log_file: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct VerifyArgs {
    /// Target removable card id, device path, or local disk image path.
    pub target: String,
    /// Force treating target as a local disk-image file.
    #[arg(long)]
    pub image: bool,
}

#[derive(Clone, Debug, Args)]
pub struct StatusArgs {
    /// Session id (defaults to the most recent active session).
    #[arg(long)]
    pub session: Option<String>,
}

#[derive(Clone, Debug, Args)]
pub struct WaitArgs {
    /// Session id (defaults to the most recent active session).
    #[arg(long)]
    pub session: Option<String>,
    /// Maximum seconds to wait before returning a retryable timeout error.
    #[arg(long)]
    pub timeout: Option<u64>,
    /// Stream NDJSON session events while waiting.
    #[arg(long)]
    pub stream: bool,
}

#[derive(Clone, Debug, Args)]
pub struct UiLaunchArgs {
    /// Attach to an existing live session (omit value to attach to the newest session).
    #[arg(long, num_args = 0..=1, value_name = "SESSION_ID")]
    pub attach: Option<Option<String>>,
    /// Open with a local disk-image file as the single target card.
    #[arg(long)]
    pub image: Option<PathBuf>,
    /// Leave the real card attached instead of ejecting after completion.
    #[arg(long)]
    pub no_eject: bool,
    /// Force-unmount busy volumes on the selected card.
    #[arg(long)]
    pub force_unmount: bool,
    #[command(flatten)]
    pub local: LocalOverrideArgs,
}

#[derive(Clone, Debug, Subcommand)]
pub enum SessionCliCommand {
    /// List active local installer sessions (pruning dead PIDs).
    List {
        /// Include dev mock sessions alongside live sessions.
        #[arg(long)]
        include_mock: bool,
    },
    /// Read the full state snapshot of a live session.
    Status {
        /// Session id (defaults to the most recent active session).
        #[arg(long)]
        session: Option<String>,
    },
    /// Mutate live wizard selections or navigation with optimistic concurrency.
    Set(SessionSetArgs),
    /// Start installation inside an active GUI or TUI session.
    Start(SessionStartArgs),
    /// Request clean cancellation before irreversible writes begin.
    Cancel {
        /// Session id (defaults to the most recent active session).
        #[arg(long)]
        session: Option<String>,
        /// Optimistic concurrency revision guard.
        #[arg(long)]
        expected_revision: Option<u64>,
    },
    /// Stream live NDJSON events from an active session.
    Watch {
        /// Session id (defaults to the most recent active session).
        #[arg(long)]
        session: Option<String>,
        /// Replay buffered log entries starting from this sequence number.
        #[arg(long, default_value_t = 0)]
        from_log_seq: u64,
        /// Stop automatically when the active run reaches a terminal outcome.
        #[arg(long)]
        until_done: bool,
    },
}

#[derive(Clone, Debug, Args)]
pub struct SessionSetArgs {
    /// Session id (defaults to the most recent active session).
    #[arg(long)]
    pub session: Option<String>,
    /// Optimistic concurrency revision guard from the last read.
    #[arg(long)]
    pub expected_revision: Option<u64>,
    /// Select Nintendo Switch hardware model.
    #[arg(long, value_enum)]
    pub model: Option<CliSwitchModel>,
    /// Select whether the console has a hardware modchip installed.
    #[arg(long, value_enum)]
    pub hardmod: Option<CliHardmod>,
    /// Select target card id or device path.
    #[arg(long)]
    pub card: Option<String>,
    /// Select install mode.
    #[arg(long, value_enum)]
    pub mode: Option<CliMode>,
    /// Select iPadOS build id.
    #[arg(long)]
    pub build: Option<String>,
    /// Set desired iOS partition size (e.g. 64G).
    #[arg(long, value_parser = parse_size_bytes)]
    pub ios_size: Option<u64>,
    /// Fill confirmation device token in the wizard review step.
    #[arg(long = "confirm-device", alias = "confirm")]
    pub confirm_device: Option<String>,
    /// Jump to a specific wizard step.
    #[arg(long, value_enum)]
    pub step: Option<CliWizardStep>,
    /// Switch into pending-journal resume flow for a card id.
    #[arg(long)]
    pub resume_card: Option<String>,
    /// Dismiss an active compatibility gate rejection modal.
    #[arg(long)]
    pub dismiss_rejection: bool,
    /// Advance to the next wizard step.
    #[arg(long)]
    pub next: bool,
    /// Return to the previous wizard step.
    #[arg(long)]
    pub prev: bool,
    /// Refresh cards, builds, and host free space from the backend.
    #[arg(long)]
    pub refresh: bool,
    /// Reset the wizard back to the first step.
    #[arg(long)]
    pub restart: bool,
    /// Switch demo scenario (dev mock builds only).
    #[arg(long, value_enum)]
    pub scenario: Option<CliDemoScenario>,
}

#[derive(Clone, Debug, Args)]
pub struct SessionStartArgs {
    /// Session id (defaults to the most recent active session).
    #[arg(long)]
    pub session: Option<String>,
    /// Exact device confirmation token matching the selected card id.
    #[arg(long = "confirm-device", alias = "confirm")]
    pub confirm_device: String,
    /// Expected plan_hash from `session status` or `plan`.
    #[arg(long)]
    pub plan_hash: Option<String>,
    /// Optimistic concurrency revision guard.
    #[arg(long)]
    pub expected_revision: Option<u64>,
    /// Override card ejection behavior after completion.
    #[arg(long)]
    pub no_eject: bool,
    /// Force-unmount busy volumes on the selected card.
    #[arg(long)]
    pub force_unmount: bool,
}

#[derive(Clone, Debug, Args)]
pub struct UpdateArgs {
    /// Check the release manifest for a newer version without modifying this binary.
    #[arg(long, conflicts_with = "apply")]
    pub check: bool,
    /// Download, verify SHA-256, and atomically replace this binary when a newer release exists.
    #[arg(long, conflicts_with = "check")]
    pub apply: bool,
    /// Override remote release-manifest.json URL.
    #[arg(long)]
    pub release_url: Option<String>,
    /// Read a local release-manifest.json file (offline/test verification).
    #[arg(long)]
    pub manifest: Option<PathBuf>,
}

#[derive(Clone, Debug, Args)]
pub struct WorkerArgs {
    #[arg(long)]
    pub session_id: String,
    #[arg(long, value_enum)]
    pub mode: CliMode,
    #[arg(long)]
    pub card: Option<String>,
    #[arg(long)]
    pub image: Option<PathBuf>,
    #[arg(long)]
    pub build: Option<String>,
    #[arg(long, value_parser = parse_size_bytes)]
    pub ios_size: Option<u64>,
    #[arg(long)]
    pub partition: Option<u32>,
    #[arg(long)]
    pub resume: bool,
    #[arg(long)]
    pub confirm_device: String,
    #[arg(long)]
    pub plan_hash: Option<String>,
    #[arg(long)]
    pub no_eject: bool,
    #[arg(long)]
    pub force_unmount: bool,
    #[command(flatten)]
    pub local: LocalOverrideArgs,
}
