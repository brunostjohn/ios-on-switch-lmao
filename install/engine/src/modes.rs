// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;
use std::sync::Mutex;

use switch_apfs_format::BLOCK_SIZE;
use switch_apfs_format::io::FileSource;
use switch_apfs_read::{Container, Fs};
use switch_apfs_write::target::stale_descriptor_area;
use switch_apfs_write::{CheckpointAreas, NewVolume, Phase, SourcePins, WriteError, WriteOptions, WriteProgress};
use switch_card::{Card, SECTOR};
use switch_catalog::{Build, Catalog};
use switch_image::parse_uuid;
use switch_partition::{PartitionProgress, PartitionStage};
use switch_sd::{BootFile, SdFileAction, SdProgress};

use crate::assemble::{AssembleInput, AssembledVolumes, assemble_volumes};
use crate::boot::{BootOutputs, prepare_boot};
use crate::error::{EngineError, Result};
use crate::fetch::{prepare_members, resolve_release_assets};
use crate::gpu_seed::{load_gpu, prepare_seed};
use crate::pretranslate::prepare_pretranslated;
use crate::probe::read_pending_journal;
use crate::progress::{EngineProgress, EngineStep, ProgressUnit, StepOutcome, ThrottledProgress};
use crate::resume::{ResumeState, ResumeStore, partition_fingerprint};
use crate::target::OpenedTarget;
use crate::verify::verify_target;
use crate::{Mode, RunRequest, RunSummary, estimate_image_used_bytes};

pub fn steps_for_mode(mode: Mode, pretranslate: bool) -> Vec<EngineStep> {
    let mut steps = Vec::new();
    if matches!(mode, Mode::Install | Mode::PartitionAndInstall) {
        steps.push(EngineStep::new("prepare", "Fetch and decode release & IPSW"));
        if pretranslate {
            steps.push(EngineStep::new("pretranslate", "Pretranslate arm64e binaries"));
        }
        steps.push(EngineStep::new("seed", "Compile GPU shader seed"));
        steps.push(EngineStep::new("assemble", "Build boot files & assemble volumes"));
    }
    if matches!(mode, Mode::Partition | Mode::PartitionAndInstall) {
        steps.push(EngineStep::new("partition", "Partition microSD card"));
    }
    if matches!(mode, Mode::Install | Mode::PartitionAndInstall) {
        steps.push(EngineStep::new("write_apfs", "Stream APFS container to partition"));
        steps.push(EngineStep::new("write_boot", "Write FAT boot files & finalize GPT"));
        steps.push(EngineStep::new("verify", "Verify microSD card"));
    }
    steps
}

pub fn run_partition(request: &RunRequest, image_used: u64, progress: &mut EngineProgress<'_>) -> Result<RunSummary> {
    progress.set_steps(steps_for_mode(Mode::Partition, false));
    progress.check_cancel()?;
    let mut target = OpenedTarget::open(&request.target)?;
    let preflight = preflight_partition(&mut target, request, image_used)?;
    let part = execute_partition_stage(&mut target, preflight, progress)?;
    let ejected = target.finish()?;
    Ok(RunSummary {
        mode: Mode::Partition,
        card_label: request.target.label(),
        build: None,
        ejected,
        resumed_journal: part.resumed,
        partition_index: Some(part.entry_index),
        partition_bytes: Some(part.entry_bytes),
        boot_files_written: 0,
        log_path: progress.log_path(),
    })
}

pub fn run_install(
    request: &RunRequest,
    catalog: &Catalog,
    build: &Build,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<RunSummary> {
    progress.set_steps(steps_for_mode(Mode::Install, build.steps.pretranslate));
    progress.check_cancel()?;
    let mut target = OpenedTarget::open(&request.target)?;

    // Fail fast on a pending journal or unusable partition table before spending time on host stages.
    let pending = read_pending_journal(&mut target)?;
    if let Some(p) = &pending
        && !request.resume_journal
    {
        return Err(EngineError::PendingJournal {
            stage: p.stage.clone(),
            detail: p.detail.clone(),
        });
    }
    if pending.is_none() {
        let card = Card::open(&mut target)?;
        let _ = card.boot_volume()?;
        let min_need = build.container(switch_catalog::Role::Os).map_or(0, |(_, p)| p.size);
        let _ = card.plan(request.partition_index, min_need)?;
    }

    let prepared = execute_host_stages(request, catalog, build, work_dir, progress)?;
    let resumed = if let Some(p) = pending {
        resume_install_journal(&mut target, p, progress)?
    } else {
        false
    };
    let outcome = execute_card_writes(&mut target, request, build, work_dir, prepared, progress)?;
    let ejected = target.finish()?;

    Ok(RunSummary {
        mode: Mode::Install,
        card_label: request.target.label(),
        build: Some(build.build().to_owned()),
        ejected,
        resumed_journal: resumed,
        partition_index: Some(outcome.partition_index),
        partition_bytes: Some(outcome.partition_bytes),
        boot_files_written: outcome.boot_files_written,
        log_path: progress.log_path(),
    })
}

pub fn run_partition_and_install(
    request: &RunRequest,
    catalog: &Catalog,
    build: &Build,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<RunSummary> {
    progress.set_steps(steps_for_mode(Mode::PartitionAndInstall, build.steps.pretranslate));
    progress.check_cancel()?;

    let image_used = request
        .image_used_override
        .unwrap_or_else(|| estimate_image_used_bytes(build));
    let mut target = OpenedTarget::open(&request.target)?;

    // Survey and validate space up-front without modifying the card, then run all host-side stages before touching it.
    let preflight = preflight_partition(&mut target, request, image_used)?;
    let prepared = execute_host_stages(request, catalog, build, work_dir, progress)?;

    let part = execute_partition_stage(&mut target, preflight, progress)?;
    let mut install_req = request.clone();
    install_req.partition_index = Some(part.entry_index);
    let outcome = execute_card_writes(&mut target, &install_req, build, work_dir, prepared, progress)?;
    let ejected = target.finish()?;

    Ok(RunSummary {
        mode: Mode::PartitionAndInstall,
        card_label: request.target.label(),
        build: Some(build.build().to_owned()),
        ejected,
        resumed_journal: part.resumed,
        partition_index: Some(outcome.partition_index),
        partition_bytes: Some(outcome.partition_bytes),
        boot_files_written: outcome.boot_files_written,
        log_path: progress.log_path(),
    })
}

enum PartitionPreflight {
    Resume(crate::probe::ProbeJournal),
    Fresh {
        plan: switch_partition::Plan,
        ios_bytes: u64,
    },
}

fn preflight_partition(target: &mut OpenedTarget, request: &RunRequest, image_used: u64) -> Result<PartitionPreflight> {
    if let Some(pending) = read_pending_journal(target)? {
        return Ok(PartitionPreflight::Resume(pending));
    }
    let survey = switch_partition::survey(target)?;
    let limits = survey.limits(image_used);
    if !limits.possible() {
        return Err(EngineError::Config(format!(
            "not enough free space on boot volume: need at least {} bytes, at most {} bytes available",
            limits.min, limits.max
        )));
    }
    let ios_bytes = request.ios_size_bytes.unwrap_or(limits.default);
    let plan = survey.plan(ios_bytes, limits.min)?;
    Ok(PartitionPreflight::Fresh { plan, ios_bytes })
}

struct PartitionOutcome {
    entry_index: u32,
    entry_bytes: u64,
    resumed: bool,
}

fn execute_partition_stage(
    target: &mut OpenedTarget,
    preflight: PartitionPreflight,
    progress: &mut EngineProgress<'_>,
) -> Result<PartitionOutcome> {
    progress.check_cancel()?;
    progress.start_step("partition", true)?;
    let cancel_arc = progress.active_cancel_arc();

    match preflight {
        PartitionPreflight::Resume(pending) => {
            progress.log(format!("Resuming interrupted partition: {}", pending.stage));
            let throttled = ThrottledProgress::new(progress);
            let report = switch_partition::resume_with_progress(target, Some(&cancel_arc), |p: PartitionProgress| {
                emit_partition_progress(&throttled, &p);
            })
            .map_err(map_partition_error)?
            .ok_or_else(|| EngineError::Config("partition journal disappeared before resume".into()))?;
            drop(throttled);
            progress.log(format!(
                "Partition resumed ({} bytes moved, {} batches)",
                report.moved_bytes, report.batches
            ));
            progress.finish_step("partition", StepOutcome::Done);
            Ok(PartitionOutcome {
                entry_index: pending.entry_index,
                entry_bytes: pending.ios_bytes,
                resumed: true,
            })
        }
        PartitionPreflight::Fresh { plan, ios_bytes } => {
            progress.log(format!(
                "Carving {} iOS-setup partition at GPT index {} (LBA {}..={})",
                ios_bytes,
                plan.entry_index,
                plan.entry_first,
                plan.entry_last()
            ));
            let throttled = ThrottledProgress::new(progress);
            let report =
                switch_partition::run_with_progress(target, &plan, Some(&cancel_arc), |p: PartitionProgress| {
                    emit_partition_progress(&throttled, &p);
                })
                .map_err(map_partition_error)?;
            drop(throttled);
            progress.log(format!(
                "Partition complete ({} bytes relocated in {} batches)",
                report.moved_bytes, report.batches
            ));
            progress.finish_step("partition", StepOutcome::Done);
            Ok(PartitionOutcome {
                entry_index: plan.entry_index,
                entry_bytes: plan.entry_sectors.saturating_mul(SECTOR as u64),
                resumed: false,
            })
        }
    }
}

fn emit_partition_progress(throttled: &ThrottledProgress<'_, '_>, p: &PartitionProgress) {
    let (unit, substage) = match p.stage {
        PartitionStage::Survey => (ProgressUnit::Items, "Surveying boot volume"),
        PartitionStage::RelocateFat => (ProgressUnit::Bytes, "Relocating FAT/exFAT tail clusters"),
        PartitionStage::ResizeFat => (ProgressUnit::Items, "Shrinking boot volume header"),
        PartitionStage::WriteGpt => (ProgressUnit::Items, "Writing GPT & hybrid MBR"),
        PartitionStage::Commit => (ProgressUnit::Items, "Finalizing partition journal"),
    };
    let force = p.done == 0 || p.done >= p.total;
    throttled.emit(
        "partition",
        unit,
        p.done,
        Some(p.total.max(p.done)),
        Some(substage.to_owned()),
        Some(p.detail.clone()),
        force,
    );
}

fn resume_install_journal(
    target: &mut OpenedTarget,
    pending: crate::probe::ProbeJournal,
    progress: &mut EngineProgress<'_>,
) -> Result<bool> {
    progress.check_cancel()?;
    progress.set_irreversible(true);
    progress.log(format!(
        "Resuming interrupted partition before install: {}",
        pending.stage
    ));
    let cancel_arc = progress.active_cancel_arc();
    let report =
        switch_partition::resume_with_progress(target, Some(&cancel_arc), |_| {}).map_err(map_partition_error)?;
    if let Some(r) = report {
        progress.log(format!(
            "Interrupted partition finished ({} bytes moved)",
            r.moved_bytes
        ));
    }
    Ok(true)
}

struct HostPrepared {
    os_src: FileSource,
    system_uuid: [u8; 16],
    boot: BootOutputs,
    assembled: AssembledVolumes,
}

fn execute_host_stages(
    request: &RunRequest,
    catalog: &Catalog,
    build: &Build,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<HostPrepared> {
    progress.start_step("prepare", false)?;
    let assets = resolve_release_assets(catalog, build, &request.local, work_dir, progress)?;
    let need_im4p = request.local.boot_files_dir.is_none()
        || (build.steps.pretranslate
            && (request.local.pretranslated_os_dir.is_none()
                || request.local.pretranslated_app_cryptex_dir.is_none()
                || request.local.pretranslated_system_cryptex_dir.is_none()));
    let members = prepare_members(build, &request.local, work_dir, need_im4p, progress)?;
    progress.finish_step("prepare", StepOutcome::Done);

    let deltas = if build.steps.pretranslate {
        progress.start_step("pretranslate", false)?;
        let res = prepare_pretranslated(
            build,
            &request.local,
            assets.boot_tar.as_deref(),
            &members,
            work_dir,
            progress,
        )?;
        progress.finish_step("pretranslate", StepOutcome::Done);
        res
    } else {
        None
    };

    progress.start_step("seed", false)?;
    let gpu = load_gpu(build, &request.local, &assets, progress)?;
    let seed = prepare_seed(build, &request.local, &assets, &members, &gpu, work_dir, progress)?;
    progress.finish_step(
        "seed",
        if seed.is_some() {
            StepOutcome::Done
        } else {
            StepOutcome::Skipped
        },
    );

    progress.start_step("assemble", false)?;
    let os_src =
        FileSource::open(&members.os_container, 0).map_err(|e| EngineError::io_path(&members.os_container, e))?;
    let system_uuid = parse_uuid(&build.record.volumes.os_volume_uuid)?;
    let (boot, assembled) = {
        let os_container = Container::open(&os_src)?;
        let system_vol = os_container
            .volume(system_uuid)
            .ok_or_else(|| EngineError::Config("OS container lacks pinned System volume UUID".into()))?;
        let system_fs = Fs::open(&os_src, system_vol)?;

        let boot = prepare_boot(
            build,
            &request.local,
            assets.boot_tar.as_deref(),
            members.im4p.as_ref(),
            &system_fs,
            progress,
        )?;
        let assembled = assemble_volumes(
            AssembleInput {
                build,
                local: &request.local,
                assets: &assets,
                members: &members,
                system_fs: &system_fs,
                boot: &boot,
                deltas: deltas.as_ref(),
                gpu,
                seed,
                time_ns: request.time_ns,
            },
            progress,
        )?;
        (boot, assembled)
    };
    progress.finish_step("assemble", StepOutcome::Done);

    Ok(HostPrepared {
        os_src,
        system_uuid,
        boot,
        assembled,
    })
}

struct InstallOutcome {
    partition_index: u32,
    partition_bytes: u64,
    boot_files_written: usize,
}

fn execute_card_writes(
    target: &mut OpenedTarget,
    request: &RunRequest,
    build: &Build,
    work_dir: &Path,
    prepared: HostPrepared,
    progress: &mut EngineProgress<'_>,
) -> Result<InstallOutcome> {
    let mut card = Card::open(target)?;
    let (fat_first, fat_sectors) = card.boot_volume()?;
    let min_need = build.container(switch_catalog::Role::Os).map_or(0, |(_, p)| p.size);
    let card_plan = card.plan(request.partition_index, min_need)?;
    let target_entry = card.entries()[card_plan.target.index as usize];
    let fingerprint = partition_fingerprint(
        card.sector_count(),
        card_plan.target.index,
        card_plan.target.first,
        card_plan.target.sectors,
        &target_entry.unique_guid(),
    );

    let resume_store = ResumeStore::new(work_dir);
    let partition_win = target.partition_window(card_plan.target.first, card_plan.target.sectors)?;
    let mut resume_state = match resume_store.load(&fingerprint, card_plan.target.first, card_plan.target.sectors)? {
        Some(mut existing) if existing.phase_b_started => {
            existing.reconcile_build(build.build());
            progress.log(format!(
                "Loaded persisted stale descriptor areas ({}) for interrupted write resume",
                existing.stale_descriptor_areas.len()
            ));
            existing
        }
        _ => {
            // Read once before the first phase B because phase B zeroes block 0 first.
            let stale = stale_descriptor_area(&partition_win)?;
            ResumeState::new(
                fingerprint.clone(),
                build.build().to_owned(),
                card_plan.target.first,
                card_plan.target.sectors,
                &stale,
            )
        }
    };

    let target_blocks = partition_win.blocks();
    let stale_ranges = resume_state.stale_ranges();
    let new_volumes = [
        NewVolume {
            spec: &prepared.assembled.data_spec,
            tree: &prepared.assembled.data_tree,
        },
        NewVolume {
            spec: &prepared.assembled.preboot_spec,
            tree: &prepared.assembled.preboot_tree,
        },
    ];
    let write_opts = WriteOptions {
        target_blocks,
        areas: CheckpointAreas::Rule,
        time_ns: request.time_ns,
        formatted_by: "switch_engine".to_owned(),
    };
    let apfs_plan = switch_apfs_write::plan(
        &prepared.os_src,
        &SourcePins {
            system_uuid: prepared.system_uuid,
        },
        &new_volumes,
        &write_opts,
        &stale_ranges,
    )?;
    let planned_bytes = (apfs_plan.summary.copied_blocks
        + apfs_plan.summary.relocated_blocks
        + apfs_plan.summary.new_data_blocks
        + apfs_plan.metadata.len() as u64)
        .saturating_mul(BLOCK_SIZE as u64);
    progress.log(format!(
        "APFS plan ready: {} target blocks, {} free blocks (~{} bytes to write)",
        apfs_plan.target_blocks, apfs_plan.summary.free_blocks, planned_bytes
    ));

    progress.start_step("write_apfs", true)?;
    card.mark(target, &card_plan)?;
    resume_state.phase_b_started = true;
    resume_store.save(&resume_state)?;

    {
        let mut partition_win = target.partition_window(card_plan.target.first, card_plan.target.sectors)?;
        let cancel_arc = progress.active_cancel_arc();
        let phase_accum = Mutex::new((None::<Phase>, 0u64, 0u64));
        let throttled = ThrottledProgress::new(progress);
        let stats = switch_apfs_write::write_with_progress(
            &prepared.os_src,
            &mut partition_win,
            &apfs_plan,
            Some(&cancel_arc),
            |wp: WriteProgress| {
                let cumulative = if let Ok(mut state) = phase_accum.lock() {
                    if state.0 != Some(wp.phase) {
                        state.1 = state.1.saturating_add(state.2);
                        state.0 = Some(wp.phase);
                    }
                    state.2 = wp.done_bytes;
                    state.1.saturating_add(wp.done_bytes)
                } else {
                    wp.done_bytes
                };
                let substage = apfs_phase_label(wp.phase);
                let force = wp.done_bytes == 0 || wp.done_bytes >= wp.total_bytes;
                throttled.emit(
                    "write_apfs",
                    ProgressUnit::Bytes,
                    cumulative,
                    Some(planned_bytes.max(cumulative)),
                    Some(substage.to_owned()),
                    Some(substage.to_owned()),
                    force,
                );
            },
        )
        .map_err(|e| match e {
            WriteError::Cancelled => EngineError::Cancelled,
            other => EngineError::ApfsWrite(other),
        })?;
        drop(throttled);

        let total_written: u64 = stats.iter().map(|s| s.bytes).sum();
        for st in &stats {
            progress.log(format!(
                "APFS {:?}: {} writes, {} bytes ({:.1} MB/s)",
                st.phase,
                st.writes,
                st.bytes,
                st.mb_per_s()
            ));
        }
        progress.step_progress_rich(
            "write_apfs",
            ProgressUnit::Bytes,
            total_written,
            Some(total_written.max(planned_bytes)),
            Some("APFS container written".to_owned()),
            Some("APFS container written".to_owned()),
            true,
        );
    }
    progress.finish_step("write_apfs", StepOutcome::Done);

    progress.start_step("write_boot", true)?;
    let mut boot_files: Vec<BootFile<'_>> = prepared
        .boot
        .sd_files
        .iter()
        .map(|(path, data)| BootFile {
            path: path.as_str(),
            data: data.as_slice(),
        })
        .collect();
    if !boot_files
        .iter()
        .any(|f| f.path.eq_ignore_ascii_case(switch_sd::NEVER_INDEX))
    {
        boot_files.push(BootFile {
            path: switch_sd::NEVER_INDEX,
            data: b"",
        });
    }
    let cancel_arc = progress.active_cancel_arc();
    let throttled = ThrottledProgress::new(progress);
    let sd_summary = switch_sd::install_with_progress(
        target,
        fat_first,
        fat_sectors,
        &boot_files,
        Some(&cancel_arc),
        |p: SdProgress| {
            let (substage, verb) = match p.action {
                SdFileAction::Remove => ("Cleaning stale boot files", "Removing"),
                SdFileAction::Write => ("Writing boot files", "Writing"),
                SdFileAction::PatchIni => ("Updating hekate entry", "Updating"),
            };
            let force = p.done == 0 || p.done >= p.total;
            throttled.emit(
                "write_boot",
                ProgressUnit::Items,
                p.done,
                Some(p.total.max(p.done)),
                Some(substage.to_owned()),
                Some(format!("{verb} {}", p.path)),
                force,
            );
        },
    )
    .map_err(|e| match e {
        switch_sd::Error::Cancelled => EngineError::Cancelled,
        other => EngineError::Sd(other),
    })?;
    drop(throttled);

    progress.log(format!(
        "Boot volume updated: {} written, {} unchanged, {} removed",
        sd_summary.written.len(),
        sd_summary.unchanged.len(),
        sd_summary.removed.len()
    ));

    card.finish(target, &card_plan)?;
    resume_store.clear(&fingerprint)?;
    progress.log(format!(
        "Promoted GPT partition {} to iOS (demoted {} old root(s) to userdata)",
        card_plan.target.index,
        card_plan.others.len()
    ));
    progress.finish_step("write_boot", StepOutcome::Done);

    progress.start_step("verify", true)?;
    progress.step_progress_rich(
        "verify",
        ProgressUnit::Items,
        0,
        Some(3),
        Some("Verifying card structure".to_owned()),
        Some("Checking GPT, APFS container, and volumes".to_owned()),
        true,
    );
    let report = verify_target(target)?;
    progress.log(format!(
        "Verified GPT partition {} ({} bytes), {} APFS volumes ({}, {})",
        report.partition_index,
        report.partition_bytes,
        report.volume_count,
        report.data_volume_name,
        report.preboot_volume_name
    ));
    progress.step_progress_rich(
        "verify",
        ProgressUnit::Items,
        3,
        Some(3),
        Some("Verified".to_owned()),
        Some("Card verified and ready to boot".to_owned()),
        true,
    );
    progress.finish_step("verify", StepOutcome::Done);

    Ok(InstallOutcome {
        partition_index: card_plan.target.index,
        partition_bytes: card_plan.target.sectors.saturating_mul(SECTOR as u64),
        boot_files_written: sd_summary.written.len(),
    })
}

fn apfs_phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Invalidate => "Invalidating stale APFS headers",
        Phase::Data => "Streaming APFS data (pipelined)",
        Phase::Metadata => "Writing APFS metadata B-trees",
        Phase::Checkpoint => "Writing APFS checkpoint",
        Phase::BlockZero => "Committing APFS superblock",
    }
}

fn map_partition_error(err: switch_partition::Error) -> EngineError {
    match err {
        switch_partition::Error::Cancelled => EngineError::Cancelled,
        other => EngineError::Partition(other),
    }
}
