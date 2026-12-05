// SPDX-License-Identifier: GPL-3.0-or-later
pub mod args;
pub mod overrides;
pub mod parse_error;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use switch_engine::Mode as EngineMode;
use switch_session::{ALIGN_BYTES, Mode as SessionMode};

pub use args::{
    BuildsCommand, CardsCommand, CliDemoScenario, CliHardmod, CliSwitchModel, CliWizardStep, DescribeArgs, DoctorArgs,
    InstallArgs, PartitionArgs, PlanArgs, ResumeArgs, SessionCliCommand, SessionSetArgs, SessionStartArgs, StatusArgs,
    UiLaunchArgs, UpdateArgs, VerifyArgs, WaitArgs, WorkerArgs,
};
pub use overrides::{CatalogArgs, LocalOverrideArgs};
pub use parse_error::clap_error_to_cli_error;

use crate::envelope::{OutputMode, VERSION};
use crate::validate::parse_size_bytes;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum OutputChoice {
    #[default]
    Auto,
    Human,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliMode {
    Install,
    Partition,
    #[value(name = "partition-and-install", alias = "partition+install")]
    PartitionAndInstall,
}

impl From<CliMode> for EngineMode {
    fn from(value: CliMode) -> Self {
        match value {
            CliMode::Install => EngineMode::Install,
            CliMode::Partition => EngineMode::Partition,
            CliMode::PartitionAndInstall => EngineMode::PartitionAndInstall,
        }
    }
}

impl From<CliMode> for SessionMode {
    fn from(value: CliMode) -> Self {
        match value {
            CliMode::Install => SessionMode::Install,
            CliMode::Partition => SessionMode::Partition,
            CliMode::PartitionAndInstall => SessionMode::PartitionAndInstall,
        }
    }
}

#[derive(Clone, Debug, Default, Args)]
pub struct GlobalOpts {
    /// Emit machine-readable JSON envelope on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Select output format (auto defaults to json when stdout is not a TTY).
    #[arg(long, value_enum, default_value_t = OutputChoice::Auto, global = true)]
    pub output: OutputChoice,
    /// Print minimal bare values in human mode.
    #[arg(short, long, global = true)]
    pub quiet: bool,
    /// Disable ANSI color output (also honors NO_COLOR).
    #[arg(long, global = true)]
    pub no_color: bool,
    /// Comma-separated JSON fields to keep in data objects or list elements.
    #[arg(long, value_delimiter = ',', global = true)]
    pub fields: Vec<String>,
    /// Maximum items returned by list commands.
    #[arg(long, global = true)]
    pub limit: Option<usize>,
    /// Analyze and report the plan without writing to any card, image, or binary.
    #[arg(long, global = true)]
    pub dry_run: bool,
    /// Print extra diagnostic details to stderr.
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// Use the in-memory mock backend (available in dev builds compiled with mock support).
    #[arg(long, global = true)]
    pub mock: bool,
}

#[derive(Clone, Debug, Default, Args)]
pub struct LegacyOpts {
    /// Disable desktop GUI launch when invoked with zero arguments (fall back to TUI).
    #[arg(long)]
    pub no_gui: bool,
    /// Legacy top-level install mode flag (prefer `plan`, `install`, or `partition`).
    #[arg(long, value_enum)]
    pub mode: Option<CliMode>,
    #[arg(long)]
    pub build: Option<String>,
    /// Target removable disk path or id (e.g. disk4, /dev/sdb, \\.\PhysicalDrive2).
    #[arg(long, conflicts_with = "image")]
    pub card: Option<String>,
    /// Local disk-image file target instead of a removable hardware card.
    #[arg(long, conflicts_with = "card")]
    pub image: Option<PathBuf>,
    /// GPT partition index for install mode (auto-selected when omitted).
    #[arg(long)]
    pub partition: Option<u32>,
    /// Size of the carved iOS partition (e.g. 64G, 64GiB, 48.5G, 65536M, or bytes).
    #[arg(long, value_parser = parse_size_bytes)]
    pub ios_size: Option<u64>,
    /// Resume an interrupted partition journal before continuing.
    #[arg(long)]
    pub resume: bool,
    /// Non-interactive confirmation; destructive writes also require --confirm-device <token>.
    #[arg(long, alias = "no-input", alias = "non-interactive")]
    pub yes: bool,
    /// Exact device confirmation token required for destructive non-interactive writes.
    #[arg(long = "confirm", alias = "confirm-device")]
    pub confirm: Option<String>,
    /// Disable the interactive TUI and print plain-text progress.
    #[arg(long)]
    pub no_tui: bool,
    /// Leave the real card attached instead of ejecting after completion.
    #[arg(long)]
    pub no_eject: bool,
    /// Force-unmount busy volumes on the selected card.
    #[arg(long)]
    pub force_unmount: bool,
    /// Legacy alias for `cards list`.
    #[arg(long)]
    pub list_cards: bool,
    /// Legacy alias for `builds list`.
    #[arg(long)]
    pub list_builds: bool,
    #[command(flatten)]
    pub local: LocalOverrideArgs,
}

impl LegacyOpts {
    pub fn has_action_flags(&self) -> bool {
        self.mode.is_some()
            || self.build.is_some()
            || self.card.is_some()
            || self.image.is_some()
            || self.partition.is_some()
            || self.ios_size.is_some()
            || self.resume
            || self.yes
            || self.confirm.is_some()
            || self.no_tui
            || self.no_eject
            || self.force_unmount
            || self.list_cards
            || self.list_builds
            || self.local.has_any_set()
    }
}

#[derive(Clone, Debug, Parser)]
#[command(
    name = "switch-ios-installer",
    version = VERSION,
    about = "Install iPadOS onto a Nintendo Switch microSD card or disk image",
    long_about = "Unified desktop GUI, terminal TUI, and scriptable CLI for partitioning and installing iPadOS onto Nintendo Switch microSD cards.\n\nRun with no arguments to open the desktop GUI (or TUI over SSH/headless terminals). Use subcommands with --json for automated workflows."
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOpts,
    #[command(subcommand)]
    pub command: Option<Command>,
    #[command(flatten)]
    pub legacy: LegacyOpts,
}

impl Cli {
    pub fn should_use_tui(&self, is_tty: bool) -> bool {
        is_tty
            && self.command.is_none()
            && !self.legacy.no_tui
            && !self.legacy.yes
            && !self.global.dry_run
            && !self.legacy.list_cards
            && !self.legacy.list_builds
            && !self.global.json
            && self.global.output != OutputChoice::Json
            && self.legacy.mode.is_none()
    }
}

#[derive(Clone, Debug, Subcommand)]
pub enum Command {
    /// Print installer version, IPC protocol version, platform, and privilege state.
    Version,
    /// Print machine-readable schema for all commands, flags, risk levels, and exit codes.
    Describe(DescribeArgs),
    /// Check host readiness: free space, privileges, display, catalog, and active sessions.
    Doctor(DoctorArgs),
    /// Discover and inspect removable microSD cards or disk images.
    Cards {
        #[command(subcommand)]
        action: CardsCommand,
    },
    /// Query available iPadOS builds from the release catalog.
    Builds {
        #[command(subcommand)]
        action: BuildsCommand,
    },
    /// Compute an execution plan and plan_hash without modifying any card or image.
    Plan(PlanArgs),
    /// Write iPadOS to a microSD card or disk image (requires --confirm-device and --yes).
    Install(InstallArgs),
    /// Shrink Horizon FAT32 and carve an aligned iOS-setup partition (requires --confirm-device and --yes).
    Partition(PartitionArgs),
    /// Resume an interrupted partition journal safely (requires --confirm-device and --yes).
    Resume(ResumeArgs),
    /// Verify an installed iOS partition and APFS volumes read-only.
    Verify(VerifyArgs),
    /// Read the current state snapshot of a live GUI, TUI, or background installer session.
    Status(StatusArgs),
    /// Wait for a live installer session run to reach a terminal state.
    Wait(WaitArgs),
    /// Launch the desktop GUI (or attach to an already running session).
    Gui(UiLaunchArgs),
    /// Launch the interactive terminal UI (or attach to an already running session).
    Tui(UiLaunchArgs),
    /// Inspect and co-drive a live GUI, TUI, or background session over local IPC.
    Session {
        #[command(subcommand)]
        action: SessionCliCommand,
    },
    /// Print the bundled companion agent skill document (SKILL.md).
    Skill,
    /// Explicitly check for or apply an installer release update.
    Update(UpdateArgs),
    #[command(name = "__run-worker", hide = true)]
    RunWorker(WorkerArgs),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum GuardError {
    #[error("non-interactive mode requires --mode <install|partition|partition-and-install>")]
    MissingMode,
    #[error("non-interactive mode requires --card <device> or --image <path>")]
    MissingTarget,
    #[error("refusing destructive card write without --yes and --confirm-device <token> (expected {expected:?})")]
    MissingConfirmation { expected: String },
    #[error("confirmation token {got:?} does not match target card token {expected:?}")]
    ConfirmMismatch { got: String, expected: String },
    #[error("iOS partition size {0} bytes is not aligned to 16 MiB")]
    UnalignedSize(u64),
}

pub fn validate_non_interactive(
    cli: &Cli,
    expected_confirm_token: Option<&str>,
    confirm_case_sensitive: bool,
) -> Result<EngineMode, GuardError> {
    let mode: EngineMode = cli.legacy.mode.ok_or(GuardError::MissingMode)?.into();
    if cli.legacy.card.is_none() && cli.legacy.image.is_none() {
        return Err(GuardError::MissingTarget);
    }
    if let Some(bytes) = cli.legacy.ios_size
        && (bytes == 0 || !bytes.is_multiple_of(ALIGN_BYTES))
    {
        return Err(GuardError::UnalignedSize(bytes));
    }
    if cli.global.dry_run || cli.legacy.image.is_some() {
        return Ok(mode);
    }
    let expected = expected_confirm_token.unwrap_or("");
    if !cli.legacy.yes {
        return Err(GuardError::MissingConfirmation {
            expected: expected.to_owned(),
        });
    }
    let Some(got) = cli.legacy.confirm.as_deref() else {
        return Err(GuardError::MissingConfirmation {
            expected: expected.to_owned(),
        });
    };
    let matches = if confirm_case_sensitive {
        got == expected
    } else {
        got.eq_ignore_ascii_case(expected)
    };
    if !matches {
        return Err(GuardError::ConfirmMismatch {
            got: got.to_owned(),
            expected: expected.to_owned(),
        });
    }
    Ok(mode)
}

/// Scans raw argv before clap parsing so parse failures still honor `--json` / `--output` / non-TTY.
pub fn resolve_output_mode_from_raw(argv: &[String], is_stdout_tty: bool) -> OutputMode {
    let mut explicit: Option<OutputMode> = None;
    let mut iter = argv.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--json" {
            explicit = Some(OutputMode::Json);
        } else if let Some(val) = arg.strip_prefix("--output=") {
            explicit = parse_output_str(val);
        } else if arg == "--output"
            && let Some(val) = iter.next()
        {
            explicit = parse_output_str(val);
        }
    }
    if let Some(mode) = explicit {
        return mode;
    }
    if let Ok(env_val) = std::env::var("SWITCH_INSTALLER_OUTPUT")
        && let Some(mode) = parse_output_str(&env_val)
    {
        return mode;
    }
    if is_stdout_tty {
        OutputMode::Human
    } else {
        OutputMode::Json
    }
}

pub fn resolve_output_mode(global: &GlobalOpts, is_stdout_tty: bool) -> OutputMode {
    if global.json || global.output == OutputChoice::Json {
        return OutputMode::Json;
    }
    if global.output == OutputChoice::Human {
        return OutputMode::Human;
    }
    if let Ok(env_val) = std::env::var("SWITCH_INSTALLER_OUTPUT")
        && let Some(mode) = parse_output_str(&env_val)
    {
        return mode;
    }
    if is_stdout_tty {
        OutputMode::Human
    } else {
        OutputMode::Json
    }
}

pub fn explicit_json_requested(argv: &[String]) -> bool {
    let mut iter = argv.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--json" || arg.eq_ignore_ascii_case("--output=json") {
            return true;
        }
        if arg == "--output"
            && let Some(val) = iter.next()
            && val.eq_ignore_ascii_case("json")
        {
            return true;
        }
    }
    false
}

fn parse_output_str(raw: &str) -> Option<OutputMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "json" => Some(OutputMode::Json),
        "human" => Some(OutputMode::Human),
        _ => None,
    }
}
