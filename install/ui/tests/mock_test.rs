// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use switch_session::{
    ALIGN_BYTES, BackendError, BackendRunEvent, BuildOption, CardOption, GIB, GateRejection, HardmodStatus,
    HostSpaceInfo, InstallerBackend, InstallerController, LocalOverrides, MIB, Mode, RelocationEstimate, RunOutcome,
    RunStartRequest, SessionCommand, SizeConstraints, SlotStatus, SwitchModel, WizardStep, align_down, align_up,
    compute_card_fingerprint, format_bytes, format_gib, snap_nearest,
};
use switch_ui::{
    WINDOW_DEFAULT_HEIGHT, WINDOW_DEFAULT_WIDTH, WINDOW_MAX_HEIGHT, WINDOW_MAX_WIDTH, WINDOW_MIN_HEIGHT,
    WINDOW_MIN_WIDTH, disk_confirm_token,
};

struct MutableStubBackend {
    cards: Mutex<Vec<CardOption>>,
    avail: Mutex<Option<u64>>,
}

impl MutableStubBackend {
    fn new(cards: Vec<CardOption>, avail: Option<u64>) -> Self {
        Self {
            cards: Mutex::new(cards),
            avail: Mutex::new(avail),
        }
    }

    fn set_cards(&self, cards: Vec<CardOption>) {
        *self.cards.lock().unwrap_or_else(|e| e.into_inner()) = cards;
    }

    fn set_avail(&self, avail: Option<u64>) {
        *self.avail.lock().unwrap_or_else(|e| e.into_inner()) = avail;
    }
}

impl InstallerBackend for MutableStubBackend {
    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
        Ok(self.cards.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
        Ok(vec![
            BuildOption {
                id: "24B119".to_owned(),
                label: "iPadOS 27.2".to_owned(),
                product: "iPad12,1".to_owned(),
                release_tag: "v0.2.0".to_owned(),
                download_summary: "~7.8 GiB".to_owned(),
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
                download_summary: "~6.1 GiB".to_owned(),
                min_partition_bytes: 16 * GIB,
                host_workspace_bytes: 16 * GIB,
                pretranslate: false,
                unsupported_reason: None,
            },
        ])
    }

    fn probe_host_space(&self) -> HostSpaceInfo {
        HostSpaceInfo {
            cache_path: "/tmp/switch-ios/cache".to_owned(),
            available_bytes: *self.avail.lock().unwrap_or_else(|e| e.into_inner()),
            total_bytes: Some(512 * GIB),
        }
    }

    fn start_run(
        &self,
        _req: RunStartRequest,
        _cancel: Arc<AtomicBool>,
        on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    ) -> Result<(), BackendError> {
        on_event(BackendRunEvent::Finished(RunOutcome::Done {
            ejected: true,
            preserved_note: "ok".to_owned(),
            next_steps: vec![],
            log_path: None,
        }));
        Ok(())
    }
}

fn sample_card(id: &str, has_hekate: bool) -> CardOption {
    let device_path = format!("/dev/{id}");
    let layout = "200 GiB FAT32";
    CardOption {
        id: id.to_owned(),
        device_path: device_path.clone(),
        name: "Sample SD".to_owned(),
        capacity_bytes: 256 * GIB,
        scheme: "GPT + hybrid MBR".to_owned(),
        layout_summary: layout.to_owned(),
        card_fingerprint: compute_card_fingerprint(id, &device_path, 256 * GIB, layout),
        has_hekate,
        mount_point: Some("/Volumes/SWITCH".to_owned()),
        confirm_case_sensitive: false,
        is_image_file: false,
        slot: SlotStatus::ExistingIos {
            size_bytes: 64 * GIB,
            partition_index: 2,
        },
        pending_journal: None,
        size_constraints: Some(SizeConstraints {
            min_bytes: 16 * GIB,
            max_bytes: 128 * GIB,
            default_bytes: Some(64 * GIB),
            total_card_bytes: 256 * GIB,
            fat_total_bytes: 200 * GIB,
            fat_used_bytes: 40 * GIB,
            other_partitions_bytes: 56 * GIB,
            relocate_estimate: RelocationEstimate::Proportional,
        }),
        unusable_reason: None,
    }
}

fn pass_hardware_gates(ctrl: &Arc<InstallerController>) {
    assert_eq!(ctrl.snapshot().step, WizardStep::Model);
    ctrl.dispatch(
        None,
        SessionCommand::SelectModel {
            model: SwitchModel::Oled,
        },
    )
    .expect("select OLED");
    ctrl.dispatch(None, SessionCommand::NextStep).expect("advance model");
    assert_eq!(ctrl.snapshot().step, WizardStep::Hardmod);
    ctrl.dispatch(
        None,
        SessionCommand::SelectHardmod {
            status: HardmodStatus::Yes,
        },
    )
    .expect("select hardmod");
    ctrl.dispatch(None, SessionCommand::NextStep).expect("advance hardmod");
    assert_eq!(ctrl.snapshot().step, WizardStep::Card);
}

#[test]
fn alignment_helpers_match_16_mib_boundary() {
    assert_eq!(align_down(64 * GIB + 7 * MIB, ALIGN_BYTES), 64 * GIB);
    assert_eq!(align_up(64 * GIB + 1, ALIGN_BYTES), 64 * GIB + 16 * MIB);
    assert_eq!(snap_nearest(64 * GIB + 7 * MIB, ALIGN_BYTES), 64 * GIB);
    assert_eq!(snap_nearest(64 * GIB + 8 * MIB, ALIGN_BYTES), 64 * GIB + 16 * MIB);
    assert_eq!(format_gib(64 * GIB), "64 GiB");
    assert_eq!(format_bytes(512 * MIB), "512.0 MiB");
}

#[test]
fn window_size_bounds_are_ordered() {
    assert!(WINDOW_MIN_WIDTH < WINDOW_DEFAULT_WIDTH && WINDOW_DEFAULT_WIDTH < WINDOW_MAX_WIDTH);
    assert!(WINDOW_MIN_HEIGHT < WINDOW_DEFAULT_HEIGHT && WINDOW_DEFAULT_HEIGHT < WINDOW_MAX_HEIGHT);
}

#[test]
fn confirm_token_normalizes_macos_linux_and_windows_device_paths() {
    assert_eq!(disk_confirm_token(Path::new("/dev/disk4")), "disk4");
    assert_eq!(disk_confirm_token(Path::new("/dev/sdb")), "sdb");
    assert_eq!(disk_confirm_token(Path::new("/dev/mmcblk0")), "mmcblk0");
    assert_eq!(disk_confirm_token(Path::new(r"\\.\PhysicalDrive2")), "PhysicalDrive2");
    assert_eq!(disk_confirm_token(Path::new(r"\\?\PhysicalDrive3")), "PhysicalDrive3");
}

#[test]
fn live_card_sync_adds_and_removes_cards_automatically() {
    let backend = Arc::new(MutableStubBackend::new(Vec::new(), Some(100 * GIB)));
    let ctrl = InstallerController::new(
        Arc::clone(&backend) as Arc<dyn InstallerBackend>,
        "test-hotplug",
        "0.1.0",
        LocalOverrides::default(),
    );
    pass_hardware_gates(&ctrl);
    assert!(ctrl.snapshot().cards.is_empty());

    backend.set_cards(vec![sample_card("disk9", false)]);
    let snap = ctrl.dispatch(None, SessionCommand::RefreshCards).expect("refresh");
    assert_eq!(snap.cards.len(), 1);
    assert_eq!(snap.selected_card_id.as_deref(), Some("disk9"));

    let rejected = ctrl.dispatch(None, SessionCommand::NextStep).expect("reject no hekate");
    assert!(matches!(rejected.rejection, Some(GateRejection::HekateNotFound { .. })));

    backend.set_cards(Vec::new());
    let empty = ctrl
        .dispatch(None, SessionCommand::RefreshCards)
        .expect("refresh empty");
    assert!(empty.cards.is_empty());
    assert_eq!(empty.rejection, None);
    assert_eq!(empty.selected_card_id, None);
}

#[test]
fn low_host_disk_space_blocks_setup_and_confirm() {
    let backend = Arc::new(MutableStubBackend::new(
        vec![sample_card("disk4", true)],
        Some(10 * GIB),
    ));
    let ctrl = InstallerController::new(
        Arc::clone(&backend) as Arc<dyn InstallerBackend>,
        "test-space",
        "0.1.0",
        LocalOverrides::default(),
    );
    pass_hardware_gates(&ctrl);
    ctrl.dispatch(None, SessionCommand::NextStep).expect("to setup");
    let snap = ctrl.snapshot();
    assert_eq!(snap.step, WizardStep::Setup);

    let shortfall = snap
        .host_space_shortfall()
        .expect("24 GiB build needs more than 10 GiB");
    assert_eq!(shortfall.required_bytes, 24 * GIB);
    assert_eq!(shortfall.deficit_bytes(), 14 * GIB);
    assert!(!snap.can_advance());

    backend.set_avail(Some(18 * GIB));
    let snap = ctrl
        .dispatch(None, SessionCommand::RefreshHostSpace)
        .expect("refresh space");
    assert!(!snap.can_advance());

    let snap = ctrl
        .dispatch(
            None,
            SessionCommand::SelectBuild {
                build_id: "21H461".to_owned(),
            },
        )
        .expect("select 17.7");
    assert_eq!(snap.host_space_shortfall(), None);
    assert!(snap.can_advance());

    let snap = ctrl
        .dispatch(
            None,
            SessionCommand::SelectBuild {
                build_id: "24B119".to_owned(),
            },
        )
        .expect("select 27.2");
    assert!(!snap.can_advance());

    let snap = ctrl
        .dispatch(None, SessionCommand::SelectMode { mode: Mode::Partition })
        .expect("partition mode");
    assert_eq!(snap.host_space_shortfall(), None);
    assert!(snap.can_advance());
}

#[cfg(feature = "mock")]
mod mock_tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use switch_session::mock_backend::demo_cards;
    use switch_session::{
        DemoScenario, GateRejection, HardmodStatus, InstallerController, LocalOverrides, MockBackend, Mode, RunOutcome,
        SessionCommand, SessionError, SwitchModel, WizardStep,
    };
    use switch_ui::disk_confirm_token;

    use super::pass_hardware_gates;

    fn mock_controller(scenario: DemoScenario) -> Arc<InstallerController> {
        let backend = Arc::new(MockBackend::with_tick_ms(scenario, 1));
        InstallerController::new(backend, "mock-test", "0.1.0", LocalOverrides::default())
    }

    fn wait_for_run_finish(ctrl: &Arc<InstallerController>) -> switch_session::SessionSnapshot {
        let sub = ctrl.subscribe(None);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snap = ctrl.snapshot();
            if let Some(run) = &snap.run
                && !matches!(run.outcome, RunOutcome::Running)
            {
                return snap;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "simulated run did not finish before timeout");
            let _ = sub.receiver().recv_timeout(remaining);
        }
    }

    #[test]
    fn non_oled_models_reject_on_next_and_block_advancing() {
        for unsupported in [SwitchModel::V1, SwitchModel::V2, SwitchModel::Lite] {
            let ctrl = mock_controller(DemoScenario::Standard);
            assert_eq!(ctrl.snapshot().step, WizardStep::Model);
            assert!(!ctrl.snapshot().can_advance());

            let s = ctrl
                .dispatch(None, SessionCommand::SelectModel { model: unsupported })
                .expect("select");
            assert!(s.can_advance());
            let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("reject");

            assert_eq!(s.step, WizardStep::Model);
            assert_eq!(
                s.rejection,
                Some(GateRejection::UnsupportedModel { model: unsupported })
            );
            assert!(!s.can_advance());

            let s = ctrl.dispatch(None, SessionCommand::PrevStep).expect("back");
            assert_eq!(s.step, WizardStep::Model);
            assert_eq!(s.rejection, None);
        }

        let ctrl = mock_controller(DemoScenario::Standard);
        ctrl.dispatch(
            None,
            SessionCommand::SelectModel {
                model: SwitchModel::Oled,
            },
        )
        .expect("select OLED");
        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("advance");
        assert_eq!(s.step, WizardStep::Hardmod);
        assert_eq!(s.rejection, None);
    }

    #[test]
    fn unmodified_oled_rejects_on_next_and_hardmodded_continues() {
        let ctrl = mock_controller(DemoScenario::Standard);
        ctrl.dispatch(
            None,
            SessionCommand::SelectModel {
                model: SwitchModel::Oled,
            },
        )
        .expect("select OLED");
        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("to hardmod");
        assert_eq!(s.step, WizardStep::Hardmod);
        assert!(!s.can_advance());

        let s = ctrl
            .dispatch(
                None,
                SessionCommand::SelectHardmod {
                    status: HardmodStatus::No,
                },
            )
            .expect("select no");
        assert!(s.can_advance());
        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("reject");

        assert_eq!(s.step, WizardStep::Hardmod);
        assert_eq!(s.rejection, Some(GateRejection::NotHardmodded));
        assert!(!s.can_advance());

        ctrl.dispatch(None, SessionCommand::DismissRejection).expect("dismiss");
        ctrl.dispatch(
            None,
            SessionCommand::SelectHardmod {
                status: HardmodStatus::Yes,
            },
        )
        .expect("select yes");
        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("to card");
        assert_eq!(s.step, WizardStep::Card);
        assert_eq!(s.rejection, None);
    }

    #[test]
    fn sd_card_without_hekate_rejects_on_next() {
        let ctrl = mock_controller(DemoScenario::Standard);
        pass_hardware_gates(&ctrl);

        let s = ctrl
            .dispatch(
                None,
                SessionCommand::SelectCard {
                    card_id: "disk6".to_owned(),
                },
            )
            .expect("select disk6");
        assert!(s.can_advance());
        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("reject");

        assert_eq!(s.step, WizardStep::Card);
        assert_eq!(
            s.rejection,
            Some(GateRejection::HekateNotFound {
                card_name: "Lexar PLAY 512GB".to_owned(),
                card_id: "disk6".to_owned(),
                device_path: "/dev/disk6".to_owned(),
            })
        );
        assert!(!s.can_advance());

        let s = ctrl.dispatch(None, SessionCommand::PrevStep).expect("dismiss");
        assert_eq!(s.rejection, None);
        ctrl.dispatch(
            None,
            SessionCommand::SelectCard {
                card_id: "disk4".to_owned(),
            },
        )
        .expect("select disk4");
        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("to setup");
        assert_eq!(s.step, WizardStep::Setup);
    }

    #[test]
    fn no_hekate_scenario_exposes_stock_card_and_blocks() {
        let ctrl = mock_controller(DemoScenario::NoHekate);
        pass_hardware_gates(&ctrl);
        assert_eq!(ctrl.snapshot().selected_card_id.as_deref(), Some("disk4"));

        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("reject");
        assert_eq!(s.step, WizardStep::Card);
        assert!(matches!(s.rejection, Some(GateRejection::HekateNotFound { .. })));
    }

    #[test]
    fn mode_controls_visible_steps_and_card_usability() {
        let ctrl = mock_controller(DemoScenario::Standard);
        pass_hardware_gates(&ctrl);
        assert_eq!(
            ctrl.snapshot().visible_steps(),
            vec![
                WizardStep::Model,
                WizardStep::Hardmod,
                WizardStep::Card,
                WizardStep::Setup,
                WizardStep::Size,
                WizardStep::Confirm,
                WizardStep::Progress,
            ]
        );

        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("to setup");
        assert_eq!(s.step, WizardStep::Setup);
        let s = ctrl
            .dispatch(None, SessionCommand::SelectMode { mode: Mode::Install })
            .expect("install mode");
        assert_eq!(
            s.visible_steps(),
            vec![
                WizardStep::Model,
                WizardStep::Hardmod,
                WizardStep::Card,
                WizardStep::Setup,
                WizardStep::Confirm,
                WizardStep::Progress,
            ]
        );

        assert!(s.cards[0].usable_for_mode(Mode::Install).is_ok());
        assert!(s.cards[1].usable_for_mode(Mode::Install).is_err());
        assert!(s.cards[2].usable_for_mode(Mode::PartitionAndInstall).is_err());
        assert!(s.cards[3].usable_for_mode(Mode::PartitionAndInstall).is_err());
    }

    #[test]
    fn confirm_requires_exact_device_token_before_starting() {
        let ctrl = mock_controller(DemoScenario::Standard);
        pass_hardware_gates(&ctrl);
        let s = ctrl
            .dispatch(
                None,
                SessionCommand::JumpToStep {
                    step: WizardStep::Confirm,
                },
            )
            .expect("to confirm");
        assert!(!s.can_advance());

        let s = ctrl
            .dispatch(
                None,
                SessionCommand::SetConfirmText {
                    text: "disk5".to_owned(),
                },
            )
            .expect("wrong token");
        assert!(!s.can_advance());

        let s = ctrl
            .dispatch(
                None,
                SessionCommand::SetConfirmText {
                    text: "disk4".to_owned(),
                },
            )
            .expect("right token");
        assert!(s.can_advance());

        let s = ctrl.dispatch(None, SessionCommand::NextStep).expect("start run");
        assert_eq!(s.step, WizardStep::Progress);
        assert!(s.run.is_some());
        let _ = wait_for_run_finish(&ctrl);
    }

    #[test]
    fn simulated_run_completes_and_locks_cancel_on_write() {
        let ctrl = mock_controller(DemoScenario::Standard);
        pass_hardware_gates(&ctrl);
        ctrl.dispatch(
            None,
            SessionCommand::JumpToStep {
                step: WizardStep::Confirm,
            },
        )
        .expect("to confirm");
        ctrl.dispatch(
            None,
            SessionCommand::SetConfirmText {
                text: "disk4".to_owned(),
            },
        )
        .expect("confirm text");
        ctrl.dispatch(None, SessionCommand::NextStep).expect("start run");

        let finished = wait_for_run_finish(&ctrl);
        let run = finished.run.as_ref().expect("run present");
        assert!(run.irreversible_entered);
        let cancel_err = ctrl
            .dispatch(None, SessionCommand::CancelInstall)
            .expect_err("cancel must fail after irreversible writes");
        assert!(matches!(cancel_err, SessionError::IrreversibleCancel));
        assert!(matches!(run.outcome, RunOutcome::Done { ejected: true, .. }));
        let stage_ids: Vec<&str> = run.stages.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            stage_ids,
            vec![
                "prepare",
                "pretranslate",
                "seed",
                "assemble",
                "partition",
                "write_apfs",
                "write_boot"
            ]
        );
        assert!(
            run.logs
                .iter()
                .any(|l| l.message.starts_with("$ switch-ios-installer "))
        );
        assert!(run.logs.iter().any(|l| l.message.starts_with("[ok] ")));
    }

    #[test]
    fn partition_segments_fill_entire_card() {
        for scenario in DemoScenario::ALL {
            for card in demo_cards(scenario) {
                if let Some(c) = card.size_constraints {
                    let seg = c.segments(c.default_size());
                    let sum = seg.fat_kept_bytes
                        + seg.fat_relocated_bytes
                        + seg.fat_free_bytes
                        + seg.ios_new_bytes
                        + seg.other_bytes;
                    assert_eq!(sum, seg.total_bytes, "card {}", card.id);
                }
            }
        }
    }

    #[test]
    fn write_error_scenario_stops_with_resumable_failure() {
        let ctrl = mock_controller(DemoScenario::WriteError);
        pass_hardware_gates(&ctrl);
        ctrl.dispatch(
            None,
            SessionCommand::JumpToStep {
                step: WizardStep::Confirm,
            },
        )
        .expect("to confirm");
        ctrl.dispatch(
            None,
            SessionCommand::SetConfirmText {
                text: "disk4".to_owned(),
            },
        )
        .expect("confirm text");
        ctrl.dispatch(None, SessionCommand::NextStep).expect("start run");

        let finished = wait_for_run_finish(&ctrl);
        let run = finished.run.as_ref().expect("run present");
        assert!(matches!(run.outcome, RunOutcome::Failed { .. }));
    }

    #[test]
    fn pending_journal_shortcuts_straight_to_confirm() {
        let ctrl = mock_controller(DemoScenario::PendingJournal);
        pass_hardware_gates(&ctrl);
        let s = ctrl
            .dispatch(
                None,
                SessionCommand::ChooseResumeJournal {
                    card_id: "disk4".to_owned(),
                },
            )
            .expect("resume journal");
        assert!(s.resume_journal);
        assert_eq!(s.step, WizardStep::Confirm);
        assert!(!s.visible_steps().contains(&WizardStep::Size));
        assert!(!s.visible_steps().contains(&WizardStep::Setup));
    }

    #[test]
    fn confirm_match_is_case_insensitive_and_trimmed() {
        let ctrl = mock_controller(DemoScenario::Standard);
        pass_hardware_gates(&ctrl);
        ctrl.dispatch(
            None,
            SessionCommand::JumpToStep {
                step: WizardStep::Confirm,
            },
        )
        .expect("to confirm");

        let s = ctrl
            .dispatch(
                None,
                SessionCommand::SetConfirmText {
                    text: "  DISK4  ".to_owned(),
                },
            )
            .expect("confirm text");
        assert!(s.can_advance());

        let mut win_card = demo_cards(DemoScenario::Standard).into_iter().next().expect("card");
        win_card.device_path = r"\\.\PhysicalDrive2".to_owned();
        win_card.id = disk_confirm_token(Path::new(&win_card.device_path));
        assert_eq!(win_card.id, "PhysicalDrive2");
        assert!(win_card.matches_confirm("physicaldrive2"));
        assert!(win_card.matches_confirm("PhysicalDrive2"));
        assert!(!win_card.matches_confirm("PhysicalDrive3"));
    }
}
