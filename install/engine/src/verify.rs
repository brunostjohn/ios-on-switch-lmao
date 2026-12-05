// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;

use switch_apfs_read::{Container, Fs};
use switch_card::{Card, SECTOR};
use switch_image::{DEFAULT_DATA_NAME, DEFAULT_PREBOOT_NAME, parse_uuid};

use crate::error::{EngineError, Result};
use crate::probe::read_pending_journal;
use crate::target::OpenedTarget;
use crate::{DATA_VOLUME_UUID_STR, PREBOOT_VOLUME_UUID_STR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    pub partition_index: u32,
    pub partition_bytes: u64,
    pub boot_volume_sectors: u64,
    pub volume_count: usize,
    pub data_volume_name: String,
    pub preboot_volume_name: String,
    pub has_overlay: bool,
    pub has_bootstrap: bool,
    pub has_gpu_stage: bool,
}

pub fn verify_image(path: &Path) -> Result<VerifyReport> {
    let mut target = OpenedTarget::open_image_readonly(path, SECTOR as u32)?;
    verify_target(&mut target)
}

pub fn verify_target(target: &mut OpenedTarget) -> Result<VerifyReport> {
    if let Some(pending) = read_pending_journal(target)? {
        return Err(EngineError::PendingJournal {
            stage: pending.stage,
            detail: pending.detail,
        });
    }

    let card = Card::open(target)?;
    if card.torn() {
        return Err(EngineError::Config(
            "partition table is torn (GPT and hybrid MBR disagree)".to_owned(),
        ));
    }

    let (_, boot_volume_sectors) = card.boot_volume()?;
    let roots = card.roots();
    if roots.len() != 1 {
        return Err(EngineError::Config(format!(
            "expected exactly 1 iOS GPT root partition, found {}",
            roots.len()
        )));
    }
    let root_idx = roots[0];
    let entry = card.entries()[root_idx as usize];
    let partition_bytes = entry.sectors().saturating_mul(SECTOR as u64);

    let win = target.partition_window(entry.first(), entry.sectors())?;
    let container = Container::open(&win)?;
    let volume_count = container.volumes.len();

    let data_uuid = parse_uuid(DATA_VOLUME_UUID_STR)?;
    let preboot_uuid = parse_uuid(PREBOOT_VOLUME_UUID_STR)?;

    let data_vol = container.volume(data_uuid).ok_or_else(|| {
        EngineError::Config(format!(
            "APFS container is missing {DEFAULT_DATA_NAME} volume ({DATA_VOLUME_UUID_STR})"
        ))
    })?;
    let preboot_vol = container.volume(preboot_uuid).ok_or_else(|| {
        EngineError::Config(format!(
            "APFS container is missing {DEFAULT_PREBOOT_NAME} volume ({PREBOOT_VOLUME_UUID_STR})"
        ))
    })?;

    let data_fs = Fs::open(&win, data_vol)?;
    let _preboot_fs = Fs::open(&win, preboot_vol)?;

    let has_overlay = data_fs.lookup("/Switch/overlay")?.is_some();
    let has_bootstrap = data_fs.lookup("/Switch/bootstrap")?.is_some();
    let has_gpu_stage = data_fs.lookup("/Switch/gpu")?.is_some() || data_fs.lookup("/ngpu")?.is_some();

    Ok(VerifyReport {
        partition_index: root_idx,
        partition_bytes,
        boot_volume_sectors,
        volume_count,
        data_volume_name: data_vol.sb.name().to_owned(),
        preboot_volume_name: preboot_vol.sb.name().to_owned(),
        has_overlay,
        has_bootstrap,
        has_gpu_stage,
    })
}
