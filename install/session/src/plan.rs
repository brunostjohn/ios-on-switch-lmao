// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::format::format_gib;
use crate::types::{BuildOption, CardOption, HostSpaceShortfall, Mode};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPlan {
    pub mode: Mode,
    pub card_id: String,
    pub device_path: String,
    pub card_fingerprint: String,
    pub build_id: Option<String>,
    pub partition_index: Option<u32>,
    pub ios_size_bytes: Option<u64>,
    pub resume_journal: bool,
    pub host_required_bytes: u64,
    pub host_available_bytes: Option<u64>,
    pub preserved: Vec<String>,
    pub overwritten: Vec<String>,
    pub warnings: Vec<String>,
    pub plan_hash: String,
}

#[derive(Serialize)]
struct PlanHashInput<'a> {
    mode: Mode,
    card_id: &'a str,
    device_path: &'a str,
    card_fingerprint: &'a str,
    build_id: Option<&'a str>,
    partition_index: Option<u32>,
    ios_size_bytes: Option<u64>,
    resume_journal: bool,
}

pub fn compute_plan_hash(
    mode: Mode,
    card_id: &str,
    device_path: &str,
    card_fingerprint: &str,
    build_id: Option<&str>,
    partition_index: Option<u32>,
    ios_size_bytes: Option<u64>,
    resume_journal: bool,
) -> String {
    let payload = PlanHashInput {
        mode,
        card_id,
        device_path,
        card_fingerprint,
        build_id,
        partition_index,
        ios_size_bytes,
        resume_journal,
    };
    let canonical = serde_json::to_vec(&payload).expect("serialize plan hash input");
    let digest = Sha256::digest(&canonical);
    hex::encode(&digest[..6])
}

pub fn compute_card_fingerprint(disk_id: &str, device_path: &str, capacity_bytes: u64, layout_summary: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(disk_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(device_path.as_bytes());
    hasher.update(b"\0");
    hasher.update(capacity_bytes.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(layout_summary.as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..8])
}

pub fn build_plan_from_selection(
    mode: Mode,
    card: &CardOption,
    build: Option<&BuildOption>,
    ios_size_bytes: Option<u64>,
    partition_index: Option<u32>,
    resume_journal: bool,
    host_available_bytes: Option<u64>,
) -> InstallPlan {
    let build_id = mode.needs_build().then(|| build.map(|b| b.id.clone())).flatten();
    let effective_ios_size = (mode.needs_size() && !resume_journal)
        .then_some(ios_size_bytes)
        .flatten();
    let effective_partition = partition_index.or_else(|| card.slot.partition_index());
    let host_required_bytes = if resume_journal || !mode.needs_build() {
        0
    } else {
        build.map_or(0, |b| b.host_workspace_bytes)
    };

    let mut preserved = vec![
        "Horizon OS games, screenshots, and Atmosphere files on FAT32".to_owned(),
        "Existing emuMMC and L4T Linux partitions".to_owned(),
        "Existing bootloader/hekate_ipl.ini and switchroot/ios/bootargs.txt".to_owned(),
    ];
    if mode == Mode::Partition {
        preserved.push("No iPadOS files written yet (partition slot only)".to_owned());
    }

    let mut overwritten = Vec::new();
    if resume_journal {
        overwritten.push("Finish interrupted FAT32 tail relocation and commit the iOS-setup partition".to_owned());
    } else if let Some(size) = effective_ios_size {
        overwritten.push(format!(
            "Shrink Horizon FAT32 by {} and rewrite GPT + hybrid MBR",
            format_gib(size)
        ));
    }
    if mode.needs_build() {
        overwritten.push(format!(
            "Format and replace the target {} with a fresh APFS container",
            card.slot.label()
        ));
        overwritten.push("Update switchroot/ios/ boot payload and bootloader/ini/ios.ini".to_owned());
    }

    let mut warnings = Vec::new();
    if let Some(avail) = host_available_bytes
        && host_required_bytes > 0
        && avail < host_required_bytes
    {
        let shortfall = HostSpaceShortfall {
            required_bytes: host_required_bytes,
            available_bytes: avail,
        };
        warnings.push(format!(
            "Host cache volume needs {} more free space ({} available, {} required).",
            crate::format::format_bytes(shortfall.deficit_bytes()),
            crate::format::format_bytes(avail),
            crate::format::format_bytes(host_required_bytes)
        ));
    }
    if !card.has_hekate && !card.is_image_file {
        warnings.push("hekate was not detected on this card.".to_owned());
    }

    let plan_hash = compute_plan_hash(
        mode,
        &card.id,
        &card.device_path,
        &card.card_fingerprint,
        build_id.as_deref(),
        effective_partition,
        effective_ios_size,
        resume_journal,
    );

    InstallPlan {
        mode,
        card_id: card.id.clone(),
        device_path: card.device_path.clone(),
        card_fingerprint: card.card_fingerprint.clone(),
        build_id,
        partition_index: effective_partition,
        ios_size_bytes: effective_ios_size,
        resume_journal,
        host_required_bytes,
        host_available_bytes,
        preserved,
        overwritten,
        warnings,
        plan_hash,
    }
}
