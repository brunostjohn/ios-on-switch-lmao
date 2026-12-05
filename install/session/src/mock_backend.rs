// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(feature = "mock")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "mock")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "mock")]
use std::thread;
#[cfg(feature = "mock")]
use std::time::{Duration, Instant};

#[cfg(feature = "mock")]
use crate::backend::{BackendError, BackendRunEvent, InstallerBackend, RunStartRequest};
#[cfg(feature = "mock")]
use crate::format::{GIB, MIB, format_gib};
#[cfg(feature = "mock")]
use crate::plan::compute_card_fingerprint;
#[cfg(feature = "mock")]
use crate::types::{
    BuildOption, CardOption, DemoScenario, HostSpaceInfo, LogLevel, Mode, PendingJournal, ProgressUnit,
    RelocationEstimate, RunOutcome, SizeConstraints, SlotStatus, StageState, StageStatus,
};

#[cfg(feature = "mock")]
const LOW_HOST_SPACE_BYTES: u64 = 8 * GIB + 400 * MIB;

#[cfg(feature = "mock")]
pub struct MockBackend {
    scenario: Mutex<DemoScenario>,
    tick_ms: u64,
}

#[cfg(feature = "mock")]
impl MockBackend {
    pub fn new(scenario: DemoScenario) -> Self {
        Self {
            scenario: Mutex::new(scenario),
            tick_ms: 120,
        }
    }

    pub fn with_tick_ms(scenario: DemoScenario, tick_ms: u64) -> Self {
        Self {
            scenario: Mutex::new(scenario),
            tick_ms,
        }
    }
}

#[cfg(feature = "mock")]
impl InstallerBackend for MockBackend {
    fn is_mock(&self) -> bool {
        true
    }

    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
        let scenario = *self.scenario.lock().unwrap_or_else(|e| e.into_inner());
        Ok(demo_cards(scenario))
    }

    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
        Ok(demo_builds())
    }

    fn probe_host_space(&self) -> HostSpaceInfo {
        let scenario = *self.scenario.lock().unwrap_or_else(|e| e.into_inner());
        HostSpaceInfo {
            cache_path: "~/Library/Application Support/switch-ios/cache".to_owned(),
            available_bytes: (scenario == DemoScenario::LowHostSpace).then_some(LOW_HOST_SPACE_BYTES),
            total_bytes: Some(512 * GIB),
        }
    }

    fn scenario(&self) -> Option<DemoScenario> {
        Some(*self.scenario.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn set_scenario(&self, scenario: DemoScenario) {
        *self.scenario.lock().unwrap_or_else(|e| e.into_inner()) = scenario;
    }

    fn start_run(
        &self,
        req: RunStartRequest,
        cancel: Arc<AtomicBool>,
        on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    ) -> Result<(), BackendError> {
        let scenario = *self.scenario.lock().unwrap_or_else(|e| e.into_inner());
        let fail_on_write = scenario == DemoScenario::WriteError;
        let tick = Duration::from_millis(self.tick_ms);
        thread::spawn(move || run_simulated(req, fail_on_write, tick, cancel, on_event));
        Ok(())
    }
}

#[cfg(feature = "mock")]
pub fn demo_builds() -> Vec<BuildOption> {
    vec![
        BuildOption {
            id: "24B119".to_owned(),
            label: "iPadOS 27.2".to_owned(),
            product: "iPad12,1".to_owned(),
            release_tag: "v0.2.0".to_owned(),
            download_summary: "~7.8 GiB download · ~24 GiB temp disk space · min 16 GiB card slot".to_owned(),
            min_partition_bytes: 16 * GIB,
            host_workspace_bytes: 24 * GIB,
            pretranslate: true,
            unsupported_reason: None,
        },
        BuildOption {
            id: "21H461".to_owned(),
            label: "iPadOS 17.7.11".to_owned(),
            product: "iPad7,1".to_owned(),
            release_tag: "v0.2.0".to_owned(),
            download_summary: "~6.1 GiB download · ~16 GiB temp disk space · min 16 GiB card slot".to_owned(),
            min_partition_bytes: 16 * GIB,
            host_workspace_bytes: 16 * GIB,
            pretranslate: false,
            unsupported_reason: None,
        },
        BuildOption {
            id: "25A999".to_owned(),
            label: "iPadOS 28.0".to_owned(),
            product: "iPad14,1".to_owned(),
            release_tag: "v0.3.0".to_owned(),
            download_summary: "~8.4 GiB download".to_owned(),
            min_partition_bytes: 16 * GIB,
            host_workspace_bytes: 26 * GIB,
            pretranslate: true,
            unsupported_reason: Some("Requires a newer installer (unknown step kind 'apfs_v3')".to_owned()),
        },
    ]
}

#[cfg(feature = "mock")]
pub fn demo_cards(scenario: DemoScenario) -> Vec<CardOption> {
    if scenario == DemoScenario::NoCards {
        return Vec::new();
    }
    if scenario == DemoScenario::NoHekate {
        return vec![stock_card_without_hekate("disk4")];
    }
    let pending = scenario == DemoScenario::PendingJournal;
    let layout1 = "820 GiB FAT32 (410 GiB used) · 64 GiB iOS · 32 GiB emuMMC · 38 GiB L4T";
    let layout2 = "206 GiB FAT32 (88 GiB used) · 32 GiB emuMMC";
    let layout4 = "119 GiB FAT32 (108 GiB used · 11 GiB free)";
    vec![
        CardOption {
            id: "disk4".to_owned(),
            device_path: "/dev/disk4".to_owned(),
            name: "SanDisk Extreme PRO 1TB".to_owned(),
            capacity_bytes: 954 * GIB,
            scheme: "GPT + hybrid MBR".to_owned(),
            layout_summary: layout1.to_owned(),
            card_fingerprint: compute_card_fingerprint("mock-disk4", "/dev/disk4", 954 * GIB, layout1),
            has_hekate: true,
            mount_point: Some("/Volumes/SWITCH".to_owned()),
            confirm_case_sensitive: false,
            is_image_file: false,
            slot: SlotStatus::ExistingIos {
                size_bytes: 64 * GIB,
                partition_index: 10,
            },
            pending_journal: pending.then(|| PendingJournal {
                stage: "Relocating FAT32 tail clusters".to_owned(),
                detail: "Carving 64 GiB iOS-setup partition from FAT32 tail".to_owned(),
                progress_pct: 62,
                entry_index: Some(10),
                ios_bytes: Some(64 * GIB),
            }),
            size_constraints: Some(SizeConstraints {
                min_bytes: 16 * GIB,
                max_bytes: 340 * GIB,
                default_bytes: Some(64 * GIB),
                total_card_bytes: 954 * GIB,
                fat_total_bytes: 820 * GIB,
                fat_used_bytes: 410 * GIB,
                other_partitions_bytes: 134 * GIB,
                relocate_estimate: RelocationEstimate::Samples {
                    points: vec![
                        (16 * GIB, 512 * MIB),
                        (64 * GIB, 4 * GIB + 256 * MIB),
                        (128 * GIB, 14 * GIB),
                        (340 * GIB, 68 * GIB),
                    ],
                },
            }),
            unusable_reason: None,
        },
        CardOption {
            id: "disk5".to_owned(),
            device_path: "/dev/disk5".to_owned(),
            name: "Samsung PRO Plus 256GB".to_owned(),
            capacity_bytes: 238 * GIB,
            scheme: "MBR-only hekate".to_owned(),
            layout_summary: layout2.to_owned(),
            card_fingerprint: compute_card_fingerprint("mock-disk5", "/dev/disk5", 238 * GIB, layout2),
            has_hekate: true,
            mount_point: Some("/Volumes/SWITCH256".to_owned()),
            confirm_case_sensitive: false,
            is_image_file: false,
            slot: SlotStatus::None,
            pending_journal: None,
            size_constraints: Some(SizeConstraints {
                min_bytes: 16 * GIB,
                max_bytes: 112 * GIB,
                default_bytes: Some(64 * GIB),
                total_card_bytes: 238 * GIB,
                fat_total_bytes: 206 * GIB,
                fat_used_bytes: 88 * GIB,
                other_partitions_bytes: 32 * GIB,
                relocate_estimate: RelocationEstimate::Proportional,
            }),
            unusable_reason: None,
        },
        stock_card_without_hekate("disk6"),
        CardOption {
            id: "disk7".to_owned(),
            device_path: "/dev/disk7".to_owned(),
            name: "Kingston Canvas Go! 128GB".to_owned(),
            capacity_bytes: 119 * GIB,
            scheme: "GPT + hybrid MBR".to_owned(),
            layout_summary: layout4.to_owned(),
            card_fingerprint: compute_card_fingerprint("mock-disk7", "/dev/disk7", 119 * GIB, layout4),
            has_hekate: true,
            mount_point: Some("/Volumes/SWITCH128".to_owned()),
            confirm_case_sensitive: false,
            is_image_file: false,
            slot: SlotStatus::None,
            pending_journal: None,
            size_constraints: None,
            unusable_reason: Some("Only 11.0 GiB free on FAT32. At least 16 GiB is required.".to_owned()),
        },
    ]
}

#[cfg(feature = "mock")]
fn stock_card_without_hekate(id: &str) -> CardOption {
    let device_path = format!("/dev/{id}");
    let layout = "476 GiB FAT32 (142 GiB used · Nintendo folder only)";
    CardOption {
        id: id.to_owned(),
        device_path: device_path.clone(),
        name: "Lexar PLAY 512GB".to_owned(),
        capacity_bytes: 476 * GIB,
        scheme: "FAT32".to_owned(),
        layout_summary: layout.to_owned(),
        card_fingerprint: compute_card_fingerprint(&format!("mock-{id}"), &device_path, 476 * GIB, layout),
        has_hekate: false,
        mount_point: Some(format!("/Volumes/{id}")),
        confirm_case_sensitive: false,
        is_image_file: false,
        slot: SlotStatus::None,
        pending_journal: None,
        size_constraints: Some(SizeConstraints {
            min_bytes: 16 * GIB,
            max_bytes: 280 * GIB,
            default_bytes: Some(64 * GIB),
            total_card_bytes: 476 * GIB,
            fat_total_bytes: 476 * GIB,
            fat_used_bytes: 142 * GIB,
            other_partitions_bytes: 0,
            relocate_estimate: RelocationEstimate::Proportional,
        }),
        unusable_reason: None,
    }
}

#[cfg(feature = "mock")]
struct SimStageSpec {
    state: StageState,
    ticks: u32,
    rate: f64,
}

#[cfg(feature = "mock")]
fn build_sim_stages(req: &RunStartRequest) -> Vec<SimStageSpec> {
    let pretranslate = req.plan.build_id.as_deref().is_some_and(|id| id.starts_with("24"));
    let mut specs = Vec::new();
    let mk = |id: &str,
              label: &str,
              short: &str,
              unit: ProgressUnit,
              weight: u32,
              irreversible: bool,
              total: u64,
              rate: f64,
              ticks: u32| SimStageSpec {
        state: StageState {
            id: id.to_owned(),
            label: label.to_owned(),
            short_label: short.to_owned(),
            unit,
            weight,
            irreversible,
            status: StageStatus::Pending,
            substage: None,
            detail: "Waiting".to_owned(),
            done: 0,
            total: Some(total),
            rate_per_sec: Some(rate),
            eta_secs: None,
            elapsed_ms: 0,
        },
        ticks,
        rate,
    };

    if req.plan.mode.needs_build() {
        specs.push(mk(
            "prepare",
            "Fetch and decode release & IPSW",
            "Fetch & decode IPSW",
            ProgressUnit::Bytes,
            18,
            false,
            6 * GIB + 200 * MIB,
            (48 * MIB) as f64,
            10,
        ));
        if pretranslate {
            specs.push(mk(
                "pretranslate",
                "Pretranslate arm64e binaries",
                "Pretranslate arm64e",
                ProgressUnit::Binaries,
                16,
                false,
                2_780,
                230.0,
                10,
            ));
        }
        specs.push(mk(
            "seed",
            "Compile GPU shader seed",
            "Compile GPU shaders",
            ProgressUnit::ShaderBuckets,
            24,
            false,
            256,
            14.0,
            12,
        ));
        specs.push(mk(
            "assemble",
            "Build boot files & plan APFS volumes",
            "Assemble APFS volumes",
            ProgressUnit::Tasks,
            10,
            false,
            6,
            1.0,
            8,
        ));
    }
    if req.plan.mode.needs_size() || req.plan.resume_journal {
        specs.push(mk(
            "partition",
            if req.plan.resume_journal {
                "Resume FAT32 relocation journal"
            } else {
                "Partition microSD card"
            },
            "Partition microSD",
            ProgressUnit::Bytes,
            12,
            true,
            12 * GIB + 400 * MIB,
            (52 * MIB) as f64,
            8,
        ));
    }
    if req.plan.mode.needs_build() {
        specs.push(mk(
            "write_apfs",
            "Stream APFS container to partition",
            "Stream APFS container",
            ProgressUnit::Bytes,
            16,
            true,
            11 * GIB + 200 * MIB,
            (64 * MIB) as f64,
            12,
        ));
        specs.push(mk(
            "write_boot",
            "Write FAT boot files & finalize GPT",
            "Stage boot & GPT",
            ProgressUnit::Files,
            4,
            true,
            14,
            14.0,
            6,
        ));
    }
    specs
}

#[cfg(feature = "mock")]
fn run_simulated(
    req: RunStartRequest,
    fail_on_write: bool,
    tick: Duration,
    cancel: Arc<AtomicBool>,
    on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
) {
    let specs = build_sim_stages(&req);
    on_event(BackendRunEvent::SetStages(
        specs.iter().map(|s| s.state.clone()).collect(),
    ));
    let size_arg = req
        .plan
        .ios_size_bytes
        .map_or_else(|| "existing".to_owned(), |b| format_gib(b).replace(' ', ""));
    on_event(BackendRunEvent::Log {
        level: LogLevel::Milestone,
        stage_id: None,
        message: format!(
            "$ switch-ios-installer install --card {} --mode {} --ios-size {size_arg} --plan-hash {}",
            req.plan.device_path,
            req.plan.mode.cli_name(),
            req.plan.plan_hash
        ),
    });

    let mut irreversible = false;
    for spec in specs {
        if !irreversible && cancel.load(Ordering::SeqCst) {
            on_event(BackendRunEvent::Log {
                level: LogLevel::Info,
                stage_id: None,
                message: "[info] Cancelled before any sectors were written.".to_owned(),
            });
            on_event(BackendRunEvent::Finished(RunOutcome::Cancelled {
                message: "Cancelled before touching the microSD card. No partitions or files were modified.".to_owned(),
                log_path: None,
            }));
            return;
        }
        if spec.state.irreversible && !irreversible {
            irreversible = true;
            on_event(BackendRunEvent::SetIrreversible(true));
            on_event(BackendRunEvent::Log {
                level: LogLevel::Milestone,
                stage_id: Some(spec.state.id.clone()),
                message: "[info] Card writes started; cancellation disabled until flush.".to_owned(),
            });
        }
        on_event(BackendRunEvent::StageStarted {
            stage_id: spec.state.id.clone(),
            irreversible: spec.state.irreversible,
        });
        let started = Instant::now();
        let total = spec.state.total.unwrap_or(100);
        for step in 1..=spec.ticks {
            thread::sleep(tick);
            if !irreversible && cancel.load(Ordering::SeqCst) {
                on_event(BackendRunEvent::Finished(RunOutcome::Cancelled {
                    message: "Cancelled before touching the microSD card. No partitions or files were modified."
                        .to_owned(),
                    log_path: None,
                }));
                return;
            }
            let done = (total.saturating_mul(u64::from(step)) / u64::from(spec.ticks)).min(total);
            if fail_on_write && spec.state.id == "write_apfs" && done * 2 >= total {
                on_event(BackendRunEvent::StageFinished {
                    stage_id: spec.state.id.clone(),
                    status: StageStatus::Failed,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
                on_event(BackendRunEvent::Log {
                    level: LogLevel::Error,
                    stage_id: Some(spec.state.id.clone()),
                    message: "[err] I/O error writing sector 0x0040_0000 (ENXIO)".to_owned(),
                });
                on_event(BackendRunEvent::Finished(RunOutcome::Failed {
                    title: "Write interrupted".to_owned(),
                    message: "I/O error while streaming the APFS container to the microSD card.".to_owned(),
                    failed_stage: spec.state.label.clone(),
                    card_state: "Horizon FAT32 and emuMMC are intact; the iOS partition can be rewritten safely."
                        .to_owned(),
                    log_path: None,
                }));
                return;
            }
            let remaining = total.saturating_sub(done);
            let eta_secs = (spec.rate > 0.0).then(|| (remaining as f64 / spec.rate).ceil() as u64);
            on_event(BackendRunEvent::StageProgress {
                stage_id: spec.state.id.clone(),
                done,
                total: Some(total),
                unit: spec.state.unit,
                rate_per_sec: Some(spec.rate),
                eta_secs,
                substage: None,
                detail: Some(format!("{} ({done}/{total})", spec.state.short_label)),
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
        on_event(BackendRunEvent::StageFinished {
            stage_id: spec.state.id.clone(),
            status: StageStatus::Done,
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
        on_event(BackendRunEvent::Log {
            level: LogLevel::Milestone,
            stage_id: Some(spec.state.id.clone()),
            message: format!("[ok] {} complete.", spec.state.short_label),
        });
    }

    let next_steps = match req.plan.mode {
        Mode::Partition => vec![
            "Re-run the installer in Install iPadOS mode to write an iPadOS release into the new slot.".to_owned(),
            "Horizon OS, saves, and emuMMC remain untouched on the microSD card.".to_owned(),
        ],
        Mode::Install | Mode::PartitionAndInstall => vec![
            "Safely remove the microSD card and insert it into your Nintendo Switch OLED.".to_owned(),
            "Boot into hekate.".to_owned(),
            "Open More Configs -> iOS to boot iPadOS.".to_owned(),
        ],
    };
    on_event(BackendRunEvent::Finished(RunOutcome::Done {
        ejected: !req.no_eject,
        preserved_note: "Horizon OS, Atmosphere, emuMMC, and bootargs.txt preserved intact.".to_owned(),
        next_steps,
        log_path: None,
    }));
}
