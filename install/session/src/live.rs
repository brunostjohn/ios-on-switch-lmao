// SPDX-License-Identifier: GPL-3.0-or-later
//! Live `InstallerBackend` bridging `switch_session` to `switch_engine`, `switch_catalog`, and `switch_disk`.
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use switch_catalog::{Catalog, Role};
use switch_disk::{Bus, Disk, OpenOptions as DiskOpenOptions};
use switch_engine::{
    CancelToken, CardErrorState, EngineError, EngineEvent, EngineStep, LocalInputs, Mode as EngineMode, ProbeSlot,
    ProgressSink, ProgressUnit as EngineProgressUnit, RunRequest, RunSummary, StepOutcome, TargetSpec, VerifyReport,
    default_cache_dir, estimate_min_partition_bytes, load_catalog, probe_image, probe_mounted_boot_volume,
    run_detailed, verify_image,
};
use switch_session::{
    ALIGN_BYTES, BackendError, BackendRunEvent, BuildOption, CardOption, GIB, HostSpaceInfo, InstallerBackend,
    LocalOverrides, LogLevel, Mode, PendingJournal, ProgressUnit, RelocationEstimate, RunOutcome, RunStartRequest,
    SizeConstraints, SlotStatus, StageState, StageStatus, align_down, compute_card_fingerprint, disk_confirm_token,
    format_bytes,
};

const MIN_IOS_BYTES: u64 = 16 * GIB;
const HOST_OVERHEAD_BYTES: u64 = 8 * GIB;

pub struct LiveBackend {
    local: LocalOverrides,
    image_path: Option<PathBuf>,
    catalog_cache: Mutex<Option<Arc<Catalog>>>,
}

impl LiveBackend {
    pub fn new(local: LocalOverrides) -> Self {
        Self {
            local,
            image_path: None,
            catalog_cache: Mutex::new(None),
        }
    }

    pub fn with_image(image_path: PathBuf, local: LocalOverrides) -> Self {
        Self {
            local,
            image_path: Some(image_path),
            catalog_cache: Mutex::new(None),
        }
    }

    pub fn with_catalog(catalog: Catalog, local: LocalOverrides) -> Self {
        Self {
            local,
            image_path: None,
            catalog_cache: Mutex::new(Some(Arc::new(catalog))),
        }
    }

    pub fn load_or_cached_catalog(&self) -> Result<Arc<Catalog>, BackendError> {
        if let Ok(guard) = self.catalog_cache.lock()
            && let Some(cat) = guard.as_ref()
        {
            return Ok(Arc::clone(cat));
        }
        let cat = load_catalog(
            self.local.catalog_path.as_deref(),
            self.local.catalog_url.as_deref(),
            self.local.release_tag.as_deref(),
        )
        .map_err(|e| BackendError::Message(e.to_string()))?;
        let arc = Arc::new(cat);
        if let Ok(mut guard) = self.catalog_cache.lock() {
            *guard = Some(Arc::clone(&arc));
        }
        Ok(arc)
    }

    pub fn invalidate_catalog(&self) {
        if let Ok(mut guard) = self.catalog_cache.lock() {
            *guard = None;
        }
    }
}

impl InstallerBackend for LiveBackend {
    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
        if let Some(path) = &self.image_path {
            return Ok(vec![probe_image_card(path, 0)?]);
        }
        let disks = switch_disk::list().map_err(|e| BackendError::Message(e.to_string()))?;
        Ok(disks
            .into_iter()
            .filter(|d| d.pickable() && d.bus != Bus::Virtual)
            .map(|d| probe_disk_card(&d))
            .collect())
    }

    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
        let catalog = self.load_or_cached_catalog()?;
        Ok(catalog_to_build_options(&catalog))
    }

    fn probe_host_space(&self) -> HostSpaceInfo {
        let cache_dir = self.local.work_dir.clone().unwrap_or_else(default_cache_dir);
        let available_bytes = switch_disk::available_space(&cache_dir).ok();
        let total_bytes = switch_disk::total_space(&cache_dir).ok();
        HostSpaceInfo {
            cache_path: cache_dir.display().to_string(),
            available_bytes,
            total_bytes,
        }
    }

    fn start_run(
        &self,
        req: RunStartRequest,
        cancel: Arc<AtomicBool>,
        on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    ) -> Result<(), BackendError> {
        let merged_local = merge_local_overrides(&self.local, &req.local);
        let target = resolve_target(&req, self.image_path.as_deref())?;
        let engine_mode = to_engine_mode(req.plan.mode);

        let mut engine_req = RunRequest::new(engine_mode, target);
        engine_req.build_id = req.plan.build_id.clone();
        engine_req.partition_index = req.plan.partition_index;
        engine_req.ios_size_bytes = req.plan.ios_size_bytes;
        engine_req.resume_journal = req.plan.resume_journal;
        engine_req.work_dir = merged_local.work_dir.clone();
        engine_req.log_path = merged_local.log_path.clone();
        engine_req.local = to_engine_local(&merged_local);

        let cached_catalog = if engine_mode.needs_build() {
            self.catalog_cache.lock().ok().and_then(|g| g.clone())
        } else {
            None
        };

        std::thread::Builder::new()
            .name("switch-engine-run".to_owned())
            .spawn(move || {
                let mut sink = LiveSink::new(on_event);
                let result = run_detailed(
                    &engine_req,
                    cached_catalog.as_deref(),
                    &mut sink,
                    CancelToken::from_arc(cancel),
                );
                match result {
                    Ok(summary) => {
                        let outcome = summary_to_outcome(&summary);
                        (sink.on_event)(BackendRunEvent::Finished(outcome));
                    }
                    Err(failure) => {
                        let log_path = failure.log_path.as_ref().map(|p| p.display().to_string());
                        let outcome = if matches!(*failure.error, EngineError::Cancelled) {
                            RunOutcome::Cancelled {
                                message: if failure.irreversible {
                                    "Cancellation requested after writes started.".to_owned()
                                } else {
                                    "Installation cancelled before any card writes began. Your microSD card is untouched."
                                        .to_owned()
                                },
                                log_path,
                            }
                        } else {
                            RunOutcome::Failed {
                                title: "Installation Failed".to_owned(),
                                message: failure.error.to_string(),
                                failed_stage: failure.failed_step.clone().unwrap_or_else(|| "engine".to_owned()),
                                card_state: card_error_state_text(failure.card_state()),
                                log_path,
                            }
                        };
                        (sink.on_event)(BackendRunEvent::Finished(outcome));
                    }
                }
            })
            .map_err(|e| BackendError::Message(format!("spawn engine thread: {e}")))?;

        Ok(())
    }
}

pub fn probe_disk_card(disk: &Disk) -> CardOption {
    let device_path = disk.path.to_string_lossy().into_owned();
    let id = disk_confirm_token(&disk.path);
    let name = if disk.model.trim().is_empty() {
        format!("{} storage", bus_label(&disk.bus))
    } else {
        disk.model.trim().to_owned()
    };

    let mount_points: Vec<PathBuf> = disk.mounted().map(|v| v.mount_point.clone()).collect();
    let mounted_probe = probe_mounted_boot_volume(&mount_points);
    let has_hekate = mounted_probe.has_hekate;
    let mount_point = mounted_probe.mount_point.as_ref().map(|p| p.display().to_string());

    let slot = detect_slot_from_disk(disk);
    let scheme = format!("{} · {}", bus_label(&disk.bus), partition_summary(disk));
    let layout_summary = match disk.mounted().next() {
        Some(vol) => format!("{} at {}", vol.file_system, vol.mount_point.display()),
        None => format!("{} unmounted", format_bytes(disk.size)),
    };

    let other_partitions_bytes: u64 = disk.partitions.iter().skip(1).map(|p| p.size).sum();
    let fat_total_bytes = mounted_probe
        .total_bytes
        .or_else(|| disk.partitions.first().map(|p| p.size))
        .unwrap_or(disk.size.saturating_sub(other_partitions_bytes));

    let size_constraints = match mounted_probe.available_bytes {
        Some(avail) => {
            let max_bytes = align_down(avail.saturating_sub(256 << 20), ALIGN_BYTES);
            (max_bytes >= MIN_IOS_BYTES).then(|| {
                let fat_used = fat_total_bytes.saturating_sub(avail);
                SizeConstraints {
                    min_bytes: MIN_IOS_BYTES,
                    max_bytes,
                    default_bytes: None,
                    total_card_bytes: disk.size,
                    fat_total_bytes,
                    fat_used_bytes: fat_used,
                    other_partitions_bytes,
                    relocate_estimate: RelocationEstimate::Proportional,
                }
            })
        }
        None => (disk.size >= 32 * GIB).then(|| {
            let reserved = (disk.size / 10).max(8 * GIB);
            let max_bytes = align_down(disk.size.saturating_sub(reserved), ALIGN_BYTES).max(MIN_IOS_BYTES);
            SizeConstraints {
                min_bytes: MIN_IOS_BYTES,
                max_bytes,
                default_bytes: None,
                total_card_bytes: disk.size,
                fat_total_bytes: disk.size.saturating_sub(other_partitions_bytes),
                fat_used_bytes: reserved / 2,
                other_partitions_bytes,
                relocate_estimate: RelocationEstimate::Proportional,
            }
        }),
    };

    let card_fingerprint = compute_card_fingerprint(&id, &device_path, disk.size, &layout_summary);
    CardOption {
        id,
        device_path,
        name,
        capacity_bytes: disk.size,
        scheme,
        layout_summary,
        card_fingerprint,
        has_hekate,
        mount_point,
        confirm_case_sensitive: cfg!(not(target_os = "windows")),
        is_image_file: false,
        slot,
        pending_journal: None,
        size_constraints,
        unusable_reason: None,
    }
}

pub fn probe_image_card(path: &Path, image_used: u64) -> Result<CardOption, BackendError> {
    let probe = probe_image(path, image_used).map_err(|e| BackendError::Message(e.to_string()))?;
    let device_path = path.display().to_string();
    let id = disk_confirm_token(path);
    let slot = match probe.slot {
        ProbeSlot::None => SlotStatus::None,
        ProbeSlot::ExistingIos {
            size_bytes,
            partition_index,
        } => SlotStatus::ExistingIos {
            size_bytes,
            partition_index,
        },
        ProbeSlot::ExistingSetup {
            size_bytes,
            partition_index,
        } => SlotStatus::ExistingSetup {
            size_bytes,
            partition_index,
        },
        ProbeSlot::FreshCandidate {
            name,
            size_bytes,
            partition_index,
        } => SlotStatus::FreshCandidate {
            name,
            size_bytes,
            partition_index,
        },
    };
    let pending_journal = probe.pending_journal.map(|j| PendingJournal {
        stage: j.stage,
        detail: j.detail,
        progress_pct: 0,
        entry_index: Some(j.entry_index),
        ios_bytes: Some(j.ios_bytes),
    });
    let size_constraints = probe.size.and_then(|s| {
        (s.max_bytes >= s.min_bytes).then_some(SizeConstraints {
            min_bytes: s.min_bytes,
            max_bytes: s.max_bytes,
            default_bytes: Some(s.default_bytes),
            total_card_bytes: s.total_card_bytes,
            fat_total_bytes: s.fat_total_bytes,
            fat_used_bytes: s.fat_used_bytes,
            other_partitions_bytes: s.other_partitions_bytes,
            relocate_estimate: RelocationEstimate::Proportional,
        })
    });
    let scheme = if probe.mbr_only {
        "Image · MBR".to_owned()
    } else {
        "Image · GPT".to_owned()
    };
    let card_fingerprint = compute_card_fingerprint(&id, &device_path, probe.capacity_bytes, &probe.layout_summary);
    Ok(CardOption {
        id,
        device_path,
        name: format!(
            "Disk image ({})",
            path.file_name().and_then(|s| s.to_str()).unwrap_or("image")
        ),
        capacity_bytes: probe.capacity_bytes,
        scheme,
        layout_summary: probe.layout_summary,
        card_fingerprint,
        has_hekate: probe.has_boot_volume,
        mount_point: None,
        confirm_case_sensitive: true,
        is_image_file: true,
        slot,
        pending_journal,
        size_constraints,
        unusable_reason: probe.unusable_reason,
    })
}

pub fn catalog_to_build_options(catalog: &Catalog) -> Vec<BuildOption> {
    catalog
        .builds
        .iter()
        .map(|rec| {
            let release_tag = catalog.release.clone();
            match rec.plan() {
                Ok(build) => {
                    let min_partition_bytes = estimate_min_partition_bytes(&build);
                    let download_bytes: u64 = [Role::Os, Role::SystemCryptex, Role::AppCryptex]
                        .into_iter()
                        .map(|r| build.member(r).stored_size)
                        .sum::<u64>()
                        .saturating_add(rec.assets.values().map(|a| a.size).sum::<u64>());
                    let decoded_bytes: u64 = [Role::Os, Role::SystemCryptex, Role::AppCryptex]
                        .into_iter()
                        .filter_map(|r| build.container(r).map(|(_, p)| p.size))
                        .sum();
                    let host_workspace_bytes = download_bytes
                        .saturating_add(decoded_bytes)
                        .saturating_add(HOST_OVERHEAD_BYTES);
                    BuildOption {
                        id: rec.build.clone(),
                        label: format!("iPadOS {}", rec.version),
                        product: rec.product.clone(),
                        release_tag,
                        download_summary: format!("~{} download", format_bytes(download_bytes)),
                        min_partition_bytes,
                        host_workspace_bytes,
                        pretranslate: build.steps.pretranslate,
                        unsupported_reason: None,
                    }
                }
                Err(err) => BuildOption {
                    id: rec.build.clone(),
                    label: format!("iPadOS {}", rec.version),
                    product: rec.product.clone(),
                    release_tag,
                    download_summary: String::new(),
                    min_partition_bytes: MIN_IOS_BYTES,
                    host_workspace_bytes: 0,
                    pretranslate: false,
                    unsupported_reason: Some(err.to_string()),
                },
            }
        })
        .collect()
}

pub fn verify_card_or_image(path: &Path, is_image: bool) -> Result<VerifyReport, BackendError> {
    if is_image || path.is_file() {
        return verify_image(path).map_err(|e| BackendError::Message(e.to_string()));
    }
    let disks = switch_disk::list().map_err(|e| BackendError::Message(e.to_string()))?;
    let needle = path.to_string_lossy();
    let disk = disks
        .into_iter()
        .find(|d| {
            d.path == path
                || d.path.to_string_lossy() == needle
                || disk_confirm_token(&d.path).eq_ignore_ascii_case(&needle)
        })
        .ok_or_else(|| BackendError::Message(format!("target disk {} not found", path.display())))?;
    let spec = TargetSpec::Disk {
        disk,
        options: DiskOpenOptions::default(),
        eject: false,
    };
    let mut target = switch_engine::OpenedTarget::open(&spec).map_err(|e| BackendError::Message(e.to_string()))?;
    let report = switch_engine::verify_target(&mut target).map_err(|e| BackendError::Message(e.to_string()))?;
    let _ = target.finish();
    Ok(report)
}

fn detect_slot_from_disk(disk: &Disk) -> SlotStatus {
    for part in &disk.partitions {
        let lower = part.name.to_ascii_lowercase();
        if lower == "ios-setup" {
            return SlotStatus::ExistingSetup {
                size_bytes: part.size,
                partition_index: part.number,
            };
        }
    }
    for part in &disk.partitions {
        let lower = part.name.to_ascii_lowercase();
        if lower == "ios" {
            return SlotStatus::ExistingIos {
                size_bytes: part.size,
                partition_index: part.number,
            };
        }
    }
    for part in &disk.partitions {
        let lower = part.name.to_ascii_lowercase();
        if lower.contains("switchroot") || lower == "userdata" {
            return SlotStatus::FreshCandidate {
                name: part.name.clone(),
                size_bytes: part.size,
                partition_index: part.number,
            };
        }
    }
    SlotStatus::None
}

fn bus_label(bus: &Bus) -> &'static str {
    match bus {
        Bus::Sd => "SD",
        Bus::Usb => "USB",
        Bus::Sata => "SATA",
        Bus::Nvme => "NVMe",
        Bus::Scsi => "SCSI",
        Bus::Virtual => "Virtual",
        Bus::Other(_) => "Removable",
    }
}

fn partition_summary(disk: &Disk) -> String {
    match disk.partitions.len() {
        0 => "No partitions".to_owned(),
        1 => "1 partition".to_owned(),
        n => format!("{n} partitions"),
    }
}

fn resolve_target(req: &RunStartRequest, default_image: Option<&Path>) -> Result<TargetSpec, BackendError> {
    let path = PathBuf::from(&req.plan.device_path);
    if path.is_file() || default_image.is_some_and(|p| p == path) {
        return Ok(TargetSpec::image_file(path));
    }
    let disks = switch_disk::list().map_err(|e| BackendError::Message(e.to_string()))?;
    let found = disks
        .into_iter()
        .find(|d| d.path == path || disk_confirm_token(&d.path).eq_ignore_ascii_case(&req.plan.card_id))
        .ok_or_else(|| BackendError::Message(format!("microSD card {} is no longer connected", req.plan.card_id)))?;
    Ok(TargetSpec::Disk {
        disk: found,
        options: DiskOpenOptions {
            force_unmount: req.force_unmount,
            ..DiskOpenOptions::default()
        },
        eject: !req.no_eject,
    })
}

fn to_engine_mode(mode: Mode) -> EngineMode {
    match mode {
        Mode::Install => EngineMode::Install,
        Mode::Partition => EngineMode::Partition,
        Mode::PartitionAndInstall => EngineMode::PartitionAndInstall,
    }
}

fn merge_local_overrides(base: &LocalOverrides, over: &LocalOverrides) -> LocalOverrides {
    LocalOverrides {
        catalog_path: over.catalog_path.clone().or_else(|| base.catalog_path.clone()),
        catalog_url: over.catalog_url.clone().or_else(|| base.catalog_url.clone()),
        release_tag: over.release_tag.clone().or_else(|| base.release_tag.clone()),
        assets_dir: over.assets_dir.clone().or_else(|| base.assets_dir.clone()),
        boot_tar: over.boot_tar.clone().or_else(|| base.boot_tar.clone()),
        boot_files_dir: over.boot_files_dir.clone().or_else(|| base.boot_files_dir.clone()),
        ipsw_path: over.ipsw_path.clone().or_else(|| base.ipsw_path.clone()),
        os_dmg: over.os_dmg.clone().or_else(|| base.os_dmg.clone()),
        system_cryptex: over.system_cryptex.clone().or_else(|| base.system_cryptex.clone()),
        app_cryptex: over.app_cryptex.clone().or_else(|| base.app_cryptex.clone()),
        overlay_dir: over.overlay_dir.clone().or_else(|| base.overlay_dir.clone()),
        overlay_builtin_pin: over
            .overlay_builtin_pin
            .clone()
            .or_else(|| base.overlay_builtin_pin.clone()),
        overlay_seed_pin: over.overlay_seed_pin.clone().or_else(|| base.overlay_seed_pin.clone()),
        bootstrap_dir: over.bootstrap_dir.clone().or_else(|| base.bootstrap_dir.clone()),
        gpu_dir: over.gpu_dir.clone().or_else(|| base.gpu_dir.clone()),
        shader_seed_dir: over.shader_seed_dir.clone().or_else(|| base.shader_seed_dir.clone()),
        pretranslate_edits: over
            .pretranslate_edits
            .clone()
            .or_else(|| base.pretranslate_edits.clone()),
        translator_version: over
            .translator_version
            .clone()
            .or_else(|| base.translator_version.clone()),
        pretranslated_os_dir: over
            .pretranslated_os_dir
            .clone()
            .or_else(|| base.pretranslated_os_dir.clone()),
        pretranslated_system_cryptex_dir: over
            .pretranslated_system_cryptex_dir
            .clone()
            .or_else(|| base.pretranslated_system_cryptex_dir.clone()),
        pretranslated_app_cryptex_dir: over
            .pretranslated_app_cryptex_dir
            .clone()
            .or_else(|| base.pretranslated_app_cryptex_dir.clone()),
        work_dir: over.work_dir.clone().or_else(|| base.work_dir.clone()),
        log_path: over.log_path.clone().or_else(|| base.log_path.clone()),
    }
}

fn to_engine_local(local: &LocalOverrides) -> LocalInputs {
    LocalInputs {
        catalog_path: local.catalog_path.clone(),
        catalog_url: local.catalog_url.clone(),
        release_tag: local.release_tag.clone(),
        assets_dir: local.assets_dir.clone(),
        boot_tar: local.boot_tar.clone(),
        boot_files_dir: local.boot_files_dir.clone(),
        ipsw_path: local.ipsw_path.clone(),
        os_dmg: local.os_dmg.clone(),
        system_cryptex: local.system_cryptex.clone(),
        app_cryptex: local.app_cryptex.clone(),
        overlay_dir: local.overlay_dir.clone(),
        overlay_builtin_pin: local.overlay_builtin_pin.clone(),
        overlay_seed_pin: local.overlay_seed_pin.clone(),
        bootstrap_dir: local.bootstrap_dir.clone(),
        gpu_dir: local.gpu_dir.clone(),
        shader_seed_dir: local.shader_seed_dir.clone(),
        pretranslate_edits: local.pretranslate_edits.clone(),
        translator_version: local.translator_version.clone(),
        pretranslated_os_dir: local.pretranslated_os_dir.clone(),
        pretranslated_system_cryptex_dir: local.pretranslated_system_cryptex_dir.clone(),
        pretranslated_app_cryptex_dir: local.pretranslated_app_cryptex_dir.clone(),
    }
}

struct LiveSink {
    on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    active_step: Option<(String, Instant)>,
}

impl LiveSink {
    fn new(on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>) -> Self {
        Self {
            on_event,
            active_step: None,
        }
    }
}

impl ProgressSink for LiveSink {
    fn emit(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::SetSteps(steps) => {
                let stages = steps.into_iter().map(stage_from_engine_step).collect();
                (self.on_event)(BackendRunEvent::SetStages(stages));
            }
            EngineEvent::StepStarted { step_id, irreversible } => {
                self.active_step = Some((step_id.clone(), Instant::now()));
                (self.on_event)(BackendRunEvent::StageStarted {
                    stage_id: step_id,
                    irreversible,
                });
            }
            EngineEvent::StepProgress {
                step_id,
                unit,
                done,
                total,
                rate_per_sec,
                eta_secs,
                substage,
                detail,
            } => {
                let elapsed_ms = self
                    .active_step
                    .as_ref()
                    .filter(|(id, _)| id == &step_id)
                    .map_or(0, |(_, t)| t.elapsed().as_millis() as u64);
                (self.on_event)(BackendRunEvent::StageProgress {
                    stage_id: step_id.clone(),
                    done,
                    total,
                    unit: map_unit(&step_id, unit),
                    rate_per_sec,
                    eta_secs,
                    substage,
                    detail,
                    elapsed_ms,
                });
            }
            EngineEvent::StepFinished {
                step_id,
                outcome,
                elapsed,
            } => {
                if self.active_step.as_ref().is_some_and(|(id, _)| id == &step_id) {
                    self.active_step = None;
                }
                let status = match outcome {
                    StepOutcome::Done => StageStatus::Done,
                    StepOutcome::Failed => StageStatus::Failed,
                    StepOutcome::Skipped => StageStatus::Skipped,
                };
                (self.on_event)(BackendRunEvent::StageFinished {
                    stage_id: step_id,
                    status,
                    elapsed_ms: elapsed.as_millis() as u64,
                });
            }
            EngineEvent::SetIrreversible(flag) => {
                (self.on_event)(BackendRunEvent::SetIrreversible(flag));
            }
            EngineEvent::Log(message) => {
                let stage_id = self.active_step.as_ref().map(|(id, _)| id.clone());
                let level = if message.starts_with("Error:") {
                    LogLevel::Error
                } else if message.starts_with("Warning:") {
                    LogLevel::Warn
                } else {
                    LogLevel::Info
                };
                (self.on_event)(BackendRunEvent::Log {
                    level,
                    stage_id,
                    message,
                });
            }
        }
    }
}

fn map_unit(step_id: &str, unit: EngineProgressUnit) -> ProgressUnit {
    match unit {
        EngineProgressUnit::Bytes => ProgressUnit::Bytes,
        EngineProgressUnit::Shaders => ProgressUnit::ShaderBuckets,
        EngineProgressUnit::Items => match step_id {
            "pretranslate" => ProgressUnit::Binaries,
            "write_boot" => ProgressUnit::Files,
            _ => ProgressUnit::Tasks,
        },
        EngineProgressUnit::Clusters | EngineProgressUnit::Blocks | EngineProgressUnit::Percent => ProgressUnit::Tasks,
    }
}

fn stage_from_engine_step(step: EngineStep) -> StageState {
    let (short_label, unit, weight, irreversible) = match step.id.as_str() {
        "prepare" => ("Fetch & Decode", ProgressUnit::Bytes, 22, false),
        "pretranslate" => ("Pretranslate", ProgressUnit::Binaries, 24, false),
        "seed" => ("Shader Seed", ProgressUnit::ShaderBuckets, 18, false),
        "assemble" => ("Assemble", ProgressUnit::Tasks, 8, false),
        "partition" => ("Partition", ProgressUnit::Bytes, 14, true),
        "write_apfs" => ("Write APFS", ProgressUnit::Bytes, 24, true),
        "write_boot" => ("Boot Files", ProgressUnit::Files, 4, true),
        "verify" => ("Verify", ProgressUnit::Tasks, 2, true),
        _ => ("Step", ProgressUnit::Tasks, 5, false),
    };
    StageState {
        id: step.id,
        label: step.label,
        short_label: short_label.to_owned(),
        unit,
        weight,
        irreversible,
        status: StageStatus::Pending,
        substage: None,
        detail: String::new(),
        done: 0,
        total: None,
        rate_per_sec: None,
        eta_secs: None,
        elapsed_ms: 0,
    }
}

fn summary_to_outcome(summary: &RunSummary) -> RunOutcome {
    let preserved_note = match summary.mode {
        EngineMode::Partition => {
            if summary.resumed_journal {
                "Interrupted partition resumed cleanly. Horizon OS files and emuMMC were preserved.".to_owned()
            } else {
                "iOS-setup partition created. Horizon OS files and emuMMC were preserved.".to_owned()
            }
        }
        EngineMode::Install | EngineMode::PartitionAndInstall => {
            let build_str = summary.build.as_deref().unwrap_or("iPadOS");
            format!(
                "Installed {build_str} ({} boot files updated). Horizon OS files, saves, and emuMMC were preserved.",
                summary.boot_files_written
            )
        }
    };
    let next_steps = match summary.mode {
        EngineMode::Partition => {
            vec!["Re-run the installer in Install mode to write iPadOS into the new iOS-setup partition.".to_owned()]
        }
        EngineMode::Install | EngineMode::PartitionAndInstall => vec![
            "Insert the microSD card into your Switch OLED.".to_owned(),
            "Power on into hekate and select More Configs.".to_owned(),
            "Choose the iOS boot entry to start iPadOS.".to_owned(),
        ],
    };
    RunOutcome::Done {
        ejected: summary.ejected,
        preserved_note,
        next_steps,
        log_path: summary.log_path.as_ref().map(|p| p.display().to_string()),
    }
}

fn card_error_state_text(state: CardErrorState) -> String {
    match state {
        CardErrorState::Untouched => "Untouched (no sectors were modified on the card).".to_owned(),
        CardErrorState::Resumable(detail) | CardErrorState::Partial(detail) => detail,
    }
}
