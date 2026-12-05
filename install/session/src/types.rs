// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::format::{
    ALIGN_BYTES, DEFAULT_IOS_BYTES, align_down, align_up, format_bytes, format_count, format_duration,
    interpolate_samples, snap_nearest,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchModel {
    V1,
    V2,
    Lite,
    Oled,
}

impl SwitchModel {
    pub const ALL: [SwitchModel; 4] = [SwitchModel::V1, SwitchModel::V2, SwitchModel::Lite, SwitchModel::Oled];

    pub fn label(self) -> &'static str {
        match self {
            Self::V1 => "Switch (V1)",
            Self::V2 => "Switch (V2)",
            Self::Lite => "Switch Lite",
            Self::Oled => "Switch OLED",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::V1 => "HAC-001",
            Self::V2 => "HAC-001(-01)",
            Self::Lite => "HDH-001",
            Self::Oled => "HEG-001",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::V1 => "Original 2017-2019 console · 6.2\" LCD · narrow kickstand",
            Self::V2 => "2019+ battery-revision console · 6.2\" LCD · narrow kickstand",
            Self::Lite => "Handheld-only console · 5.5\" LCD · attached controls",
            Self::Oled => "7\" OLED screen · wide adjustable stand · LAN dock",
        }
    }

    pub fn is_supported(self) -> bool {
        matches!(self, Self::Oled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardmodStatus {
    Yes,
    No,
}

impl HardmodStatus {
    pub const ALL: [HardmodStatus; 2] = [HardmodStatus::Yes, HardmodStatus::No];

    pub fn label(self) -> &'static str {
        match self {
            Self::Yes => "Yes, it is hardmodded",
            Self::No => "No, it is unmodified",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Yes => "A modchip (Picofly, HWFLY, Instinct-NX, or similar) is installed and can boot hekate.",
            Self::No => "Stock console with no modchip installed; boots straight into Nintendo software.",
        }
    }

    pub fn is_supported(self) -> bool {
        matches!(self, Self::Yes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GateRejection {
    UnsupportedModel {
        model: SwitchModel,
    },
    NotHardmodded,
    HekateNotFound {
        card_name: String,
        card_id: String,
        device_path: String,
    },
}

#[cfg(feature = "mock")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DemoScenario {
    Standard,
    NoHekate,
    LowHostSpace,
    PendingJournal,
    WriteError,
    NoCards,
}

#[cfg(feature = "mock")]
impl DemoScenario {
    pub const ALL: [DemoScenario; 6] = [
        DemoScenario::Standard,
        DemoScenario::NoHekate,
        DemoScenario::LowHostSpace,
        DemoScenario::PendingJournal,
        DemoScenario::WriteError,
        DemoScenario::NoCards,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::NoHekate => "No hekate",
            Self::LowHostSpace => "Low Host Space",
            Self::PendingJournal => "Pending Journal",
            Self::WriteError => "Write Error",
            Self::NoCards => "No Card",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSpaceShortfall {
    pub required_bytes: u64,
    pub available_bytes: u64,
}

impl HostSpaceShortfall {
    pub fn deficit_bytes(self) -> u64 {
        self.required_bytes.saturating_sub(self.available_bytes)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSpaceInfo {
    pub cache_path: String,
    pub available_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WizardStep {
    Model,
    Hardmod,
    Card,
    Setup,
    Size,
    Confirm,
    Progress,
}

impl WizardStep {
    pub fn label(self) -> &'static str {
        match self {
            Self::Model => "Model",
            Self::Hardmod => "Modchip",
            Self::Card => "microSD",
            Self::Setup => "Setup",
            Self::Size => "Allocation",
            Self::Confirm => "Review",
            Self::Progress => "Install",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Model => "Which Switch do you have?",
            Self::Hardmod => "Is your Switch OLED hardmodded?",
            Self::Card => "Choose a microSD card",
            Self::Setup => "Set up your install",
            Self::Size => "Choose a partition size",
            Self::Confirm => "Review your changes",
            Self::Progress => "Installation progress",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Model => "Check the model number printed on the back of your console (HAC-001, HDH-001, or HEG-001).",
            Self::Hardmod => "Confirm whether your Switch OLED has a hardware modchip installed.",
            Self::Card => "Insert the microSD card from your Switch and select it below.",
            Self::Setup => "Choose the operation and iPadOS release to stage onto your card.",
            Self::Size => "Allocate a 16 MiB-aligned APFS container from FAT32 free space.",
            Self::Confirm => "Verify what stays untouched and confirm the target device.",
            Self::Progress => "Keep the microSD card connected until installation finishes.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    PartitionAndInstall,
    Install,
    Partition,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::PartitionAndInstall, Mode::Install, Mode::Partition];

    pub fn needs_build(self) -> bool {
        matches!(self, Mode::PartitionAndInstall | Mode::Install)
    }

    pub fn needs_size(self) -> bool {
        matches!(self, Mode::PartitionAndInstall | Mode::Partition)
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::PartitionAndInstall => "Partition & Install",
            Mode::Install => "Install iPadOS",
            Mode::Partition => "Partition microSD",
        }
    }

    pub fn cli_name(self) -> &'static str {
        match self {
            Mode::PartitionAndInstall => "partition-and-install",
            Mode::Install => "install",
            Mode::Partition => "partition",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Mode::PartitionAndInstall => {
                "Shrink Horizon FAT32, carve a 16 MiB-aligned iOS partition, and write iPadOS."
            }
            Mode::Install => "Write iPadOS into an existing iOS, iOS-setup, or Linux partition on the card.",
            Mode::Partition => "Shrink Horizon FAT32 and carve an empty iOS-setup slot without installing yet.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildOption {
    pub id: String,
    pub label: String,
    pub product: String,
    pub release_tag: String,
    pub download_summary: String,
    pub min_partition_bytes: u64,
    pub host_workspace_bytes: u64,
    pub pretranslate: bool,
    pub unsupported_reason: Option<String>,
}

impl BuildOption {
    pub fn is_supported(&self) -> bool {
        self.unsupported_reason.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SlotStatus {
    None,
    ExistingIos {
        size_bytes: u64,
        partition_index: u32,
    },
    ExistingSetup {
        size_bytes: u64,
        partition_index: u32,
    },
    FreshCandidate {
        name: String,
        size_bytes: u64,
        partition_index: u32,
    },
}

impl SlotStatus {
    pub fn label(&self) -> String {
        match self {
            SlotStatus::None => "No iOS slot".to_owned(),
            SlotStatus::ExistingIos {
                size_bytes,
                partition_index,
            } => format!("iOS slot #{partition_index} ({})", format_bytes(*size_bytes)),
            SlotStatus::ExistingSetup {
                size_bytes,
                partition_index,
            } => format!("iOS-setup #{partition_index} ({})", format_bytes(*size_bytes)),
            SlotStatus::FreshCandidate {
                name,
                size_bytes,
                partition_index,
            } => format!("{name} #{partition_index} ({})", format_bytes(*size_bytes)),
        }
    }

    pub fn partition_index(&self) -> Option<u32> {
        match self {
            SlotStatus::None => None,
            SlotStatus::ExistingIos { partition_index, .. }
            | SlotStatus::ExistingSetup { partition_index, .. }
            | SlotStatus::FreshCandidate { partition_index, .. } => Some(*partition_index),
        }
    }

    pub fn has_slot(&self) -> bool {
        !matches!(self, SlotStatus::None)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingJournal {
    pub stage: String,
    pub detail: String,
    pub progress_pct: u8,
    pub entry_index: Option<u32>,
    pub ios_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RelocationEstimate {
    Samples { points: Vec<(u64, u64)> },
    Proportional,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeConstraints {
    pub min_bytes: u64,
    pub max_bytes: u64,
    pub default_bytes: Option<u64>,
    pub total_card_bytes: u64,
    pub fat_total_bytes: u64,
    pub fat_used_bytes: u64,
    pub other_partitions_bytes: u64,
    pub relocate_estimate: RelocationEstimate,
}

impl SizeConstraints {
    pub fn estimate_relocation(&self, ios_bytes: u64) -> u64 {
        match &self.relocate_estimate {
            RelocationEstimate::Samples { points } => interpolate_samples(points, ios_bytes),
            RelocationEstimate::Proportional => {
                if self.fat_total_bytes == 0 || self.fat_used_bytes == 0 {
                    return 0;
                }
                let carved = ios_bytes.min(self.fat_total_bytes) as u128;
                let est = (self.fat_used_bytes as u128 * carved) / (self.fat_total_bytes as u128);
                (est as u64).min(self.fat_used_bytes)
            }
        }
    }

    pub fn clamp_aligned(&self, raw: u64) -> u64 {
        let min = align_up(self.min_bytes, ALIGN_BYTES);
        let max = align_down(self.max_bytes, ALIGN_BYTES).max(min);
        snap_nearest(raw, ALIGN_BYTES).clamp(min, max)
    }

    pub fn default_size(&self) -> u64 {
        self.clamp_aligned(self.default_bytes.unwrap_or(DEFAULT_IOS_BYTES))
    }

    pub fn segments(&self, ios_bytes: u64) -> DiskSegments {
        let ios = self.clamp_aligned(ios_bytes);
        let relocated = self.estimate_relocation(ios).min(self.fat_used_bytes);
        let fat_kept = self.fat_used_bytes.saturating_sub(relocated);
        let new_fat_total = self.fat_total_bytes.saturating_sub(ios);
        let fat_free = new_fat_total.saturating_sub(self.fat_used_bytes);
        DiskSegments {
            fat_kept_bytes: fat_kept,
            fat_relocated_bytes: relocated,
            fat_free_bytes: fat_free,
            ios_new_bytes: ios,
            other_bytes: self.other_partitions_bytes,
            total_bytes: self.total_card_bytes.max(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSegments {
    pub fat_kept_bytes: u64,
    pub fat_relocated_bytes: u64,
    pub fat_free_bytes: u64,
    pub ios_new_bytes: u64,
    pub other_bytes: u64,
    pub total_bytes: u64,
}

impl DiskSegments {
    pub fn remaining_fat_bytes(self) -> u64 {
        self.fat_kept_bytes
            .saturating_add(self.fat_relocated_bytes)
            .saturating_add(self.fat_free_bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardOption {
    pub id: String,
    pub device_path: String,
    pub name: String,
    pub capacity_bytes: u64,
    pub scheme: String,
    pub layout_summary: String,
    pub card_fingerprint: String,
    pub has_hekate: bool,
    pub mount_point: Option<String>,
    pub confirm_case_sensitive: bool,
    pub is_image_file: bool,
    pub slot: SlotStatus,
    pub pending_journal: Option<PendingJournal>,
    pub size_constraints: Option<SizeConstraints>,
    pub unusable_reason: Option<String>,
}

impl CardOption {
    pub fn selectable_for_picker(&self) -> Result<(), String> {
        if let Some(reason) = &self.unusable_reason {
            return Err(reason.clone());
        }
        Ok(())
    }

    pub fn usable_for_mode(&self, mode: Mode) -> Result<(), String> {
        if let Some(reason) = &self.unusable_reason {
            return Err(reason.clone());
        }
        if !self.has_hekate && !self.is_image_file {
            return Err("hekate was not found on this card.".to_owned());
        }
        match mode {
            Mode::Install if !self.slot.has_slot() => {
                Err("No existing iOS slot on this card. Choose Partition & Install.".to_owned())
            }
            Mode::Partition | Mode::PartitionAndInstall if self.size_constraints.is_none() => {
                Err("Not enough contiguous free space on FAT32 to carve a 16 GiB slot.".to_owned())
            }
            _ => Ok(()),
        }
    }

    pub fn matches_confirm(&self, typed: &str) -> bool {
        let trimmed = typed.trim();
        if self.confirm_case_sensitive {
            trimmed == self.id
        } else {
            trimmed.eq_ignore_ascii_case(&self.id)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    Pending,
    Active,
    Done,
    Failed,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    Bytes,
    Binaries,
    ShaderBuckets,
    Tasks,
    Files,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Milestone,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub level: LogLevel,
    pub stage_id: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageState {
    pub id: String,
    pub label: String,
    pub short_label: String,
    pub unit: ProgressUnit,
    pub weight: u32,
    pub irreversible: bool,
    pub status: StageStatus,
    pub substage: Option<String>,
    pub detail: String,
    pub done: u64,
    pub total: Option<u64>,
    pub rate_per_sec: Option<f64>,
    pub eta_secs: Option<u64>,
    pub elapsed_ms: u64,
}

impl StageState {
    pub fn fraction(&self) -> f32 {
        match self.status {
            StageStatus::Done | StageStatus::Skipped => 1.0,
            StageStatus::Pending => 0.0,
            StageStatus::Active | StageStatus::Failed => match self.total {
                Some(total) if total > 0 => (self.done as f64 / total as f64).clamp(0.0, 1.0) as f32,
                _ => 0.0,
            },
        }
    }

    pub fn elapsed(&self) -> Duration {
        Duration::from_millis(self.elapsed_ms)
    }

    pub fn progress_summary(&self) -> String {
        let eta_suffix = self
            .eta_secs
            .filter(|&s| s > 0)
            .map(|s| format!(" · ETA {}", format_duration(Duration::from_secs(s))))
            .unwrap_or_default();
        let total = self.total.unwrap_or(0);
        let rate = self.rate_per_sec.map(|r| r.max(0.0) as u64);
        match self.unit {
            ProgressUnit::Bytes => match (self.total, rate) {
                (Some(t), Some(r)) if t > 0 && r > 0 => {
                    format!(
                        "{} / {} · {}/s{eta_suffix}",
                        format_bytes(self.done),
                        format_bytes(t),
                        format_bytes(r)
                    )
                }
                (Some(t), _) if t > 0 => format!("{} / {}{eta_suffix}", format_bytes(self.done), format_bytes(t)),
                (_, Some(r)) if r > 0 => format!("{} · {}/s", format_bytes(self.done), format_bytes(r)),
                _ => format_bytes(self.done),
            },
            ProgressUnit::Binaries => match rate {
                Some(r) if r > 0 => format!(
                    "{} / {} binaries · {r}/s{eta_suffix}",
                    format_count(self.done),
                    format_count(total)
                ),
                _ => format!(
                    "{} / {} binaries{eta_suffix}",
                    format_count(self.done),
                    format_count(total)
                ),
            },
            ProgressUnit::ShaderBuckets => match rate {
                Some(r) if r > 0 => format!("{} / {} buckets · {r}/s{eta_suffix}", self.done, total),
                _ => format!("{} / {} buckets{eta_suffix}", self.done, total),
            },
            ProgressUnit::Tasks => format!("{} / {} steps{eta_suffix}", self.done, total),
            ProgressUnit::Files => format!("{} / {} files{eta_suffix}", self.done, total),
        }
    }

    pub fn compact_metric(&self) -> String {
        match self.status {
            StageStatus::Done => format_duration(self.elapsed()),
            StageStatus::Skipped => "skip".to_owned(),
            StageStatus::Pending => String::new(),
            StageStatus::Failed => "ERR".to_owned(),
            StageStatus::Active => match (self.unit, self.total) {
                (ProgressUnit::ShaderBuckets | ProgressUnit::Tasks, Some(t)) if t > 0 => {
                    format!("{}/{t}", self.done)
                }
                (_, Some(t)) if t > 0 => format!("{}%", (self.fraction() * 100.0).round() as u32),
                _ => "...".to_owned(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunOutcome {
    Running,
    Done {
        ejected: bool,
        preserved_note: String,
        next_steps: Vec<String>,
        log_path: Option<String>,
    },
    Failed {
        title: String,
        message: String,
        failed_stage: String,
        card_state: String,
        log_path: Option<String>,
    },
    Cancelled {
        message: String,
        log_path: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActiveRunState {
    pub device_path: String,
    pub build_id: Option<String>,
    pub plan_hash: String,
    pub resuming_journal: bool,
    pub stages: Vec<StageState>,
    pub active_index: usize,
    pub irreversible_entered: bool,
    pub logs: Vec<LogEntry>,
    pub outcome: RunOutcome,
}

impl ActiveRunState {
    pub fn overall_fraction(&self) -> f32 {
        let total_weight: u32 = self.stages.iter().map(|s| s.weight).sum();
        if total_weight == 0 {
            return 1.0;
        }
        let weighted: f32 = self.stages.iter().map(|s| s.fraction() * s.weight as f32).sum();
        (weighted / total_weight as f32).clamp(0.0, 1.0)
    }

    pub fn total_elapsed(&self) -> Duration {
        Duration::from_millis(self.stages.iter().map(|s| s.elapsed_ms).sum())
    }

    pub fn active_stage(&self) -> Option<&StageState> {
        self.stages.get(self.active_index)
    }
}
