// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use switch_session::{
    BackendError, BackendRunEvent, BuildOption, CardOption, GIB, HardmodStatus, HostSpaceInfo, InstallerBackend,
    InstallerController, LocalOverrides, Mode, RelocationEstimate, RunStartRequest, SessionCommand, SessionError,
    SizeConstraints, SlotStatus, SwitchModel, WizardStep, compute_card_fingerprint,
};

struct StubBackend {
    cards: Vec<CardOption>,
    builds: Vec<BuildOption>,
    avail: Option<u64>,
}

impl StubBackend {
    fn sample() -> Self {
        let layout = "200 GiB FAT32";
        Self {
            cards: vec![CardOption {
                id: "disk4".to_owned(),
                device_path: "/dev/disk4".to_owned(),
                name: "Test SD".to_owned(),
                capacity_bytes: 256 * GIB,
                scheme: "GPT + hybrid MBR".to_owned(),
                layout_summary: layout.to_owned(),
                card_fingerprint: compute_card_fingerprint("id-4", "/dev/disk4", 256 * GIB, layout),
                has_hekate: true,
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
            }],
            builds: vec![BuildOption {
                id: "24B119".to_owned(),
                label: "iPadOS 27.2".to_owned(),
                product: "iPad12,1".to_owned(),
                release_tag: "v0.1.0".to_owned(),
                download_summary: "~7.8 GiB".to_owned(),
                min_partition_bytes: 16 * GIB,
                host_workspace_bytes: 24 * GIB,
                pretranslate: true,
                unsupported_reason: None,
            }],
            avail: Some(100 * GIB),
        }
    }
}

impl InstallerBackend for StubBackend {
    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
        Ok(self.cards.clone())
    }

    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
        Ok(self.builds.clone())
    }

    fn probe_host_space(&self) -> HostSpaceInfo {
        HostSpaceInfo {
            cache_path: "/tmp/cache".to_owned(),
            available_bytes: self.avail,
            total_bytes: Some(500 * GIB),
        }
    }

    fn start_run(
        &self,
        _req: RunStartRequest,
        _cancel: Arc<AtomicBool>,
        on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    ) -> Result<(), BackendError> {
        on_event(BackendRunEvent::Finished(switch_session::RunOutcome::Done {
            ejected: true,
            preserved_note: "ok".to_owned(),
            next_steps: vec![],
            log_path: None,
        }));
        Ok(())
    }
}

#[test]
fn revision_guard_rejects_stale_updates() {
    let ctrl = InstallerController::new(
        Arc::new(StubBackend::sample()),
        "s-1",
        "0.1.0",
        LocalOverrides::default(),
    );
    let snap = ctrl.snapshot();
    assert_eq!(snap.revision, 1);

    let snap2 = ctrl
        .dispatch(
            Some(1),
            SessionCommand::SelectModel {
                model: SwitchModel::Oled,
            },
        )
        .expect("select model");
    assert_eq!(snap2.revision, 2);

    let err = ctrl
        .dispatch(
            Some(1),
            SessionCommand::SelectHardmod {
                status: HardmodStatus::Yes,
            },
        )
        .expect_err("stale revision must fail");
    assert!(matches!(err, SessionError::RevisionConflict { expected: 1, actual: 2 }));
}

#[test]
fn plan_hash_changes_on_selection_change_and_guards_start() {
    let ctrl = InstallerController::new(
        Arc::new(StubBackend::sample()),
        "s-2",
        "0.1.0",
        LocalOverrides::default(),
    );
    let s1 = ctrl.snapshot();
    let hash1 = s1.plan.as_ref().expect("plan").plan_hash.clone();
    assert_eq!(hash1.len(), 12);

    let s2 = ctrl
        .dispatch(None, SessionCommand::SelectMode { mode: Mode::Install })
        .expect("mode");
    let hash2 = s2.plan.as_ref().expect("plan").plan_hash.clone();
    assert_ne!(hash1, hash2);

    let err = ctrl
        .dispatch(
            None,
            SessionCommand::StartInstall {
                confirm_token: "disk4".to_owned(),
                plan_hash: Some(hash1),
                no_eject: None,
                force_unmount: None,
            },
        )
        .expect_err("mismatched plan hash must fail");
    assert!(matches!(err, SessionError::PlanHashMismatch { .. }));

    let done = ctrl
        .dispatch(
            None,
            SessionCommand::StartInstall {
                confirm_token: "disk4".to_owned(),
                plan_hash: Some(hash2),
                no_eject: None,
                force_unmount: None,
            },
        )
        .expect("matching plan hash succeeds");
    assert_eq!(done.step, WizardStep::Progress);
}

#[cfg(feature = "mock")]
#[test]
fn mock_backend_scenarios_switch_cleanly() {
    use switch_session::{DemoScenario, MockBackend};

    let backend = Arc::new(MockBackend::with_tick_ms(DemoScenario::Standard, 1));
    let ctrl = InstallerController::new(backend, "dev-1", "0.1.0", LocalOverrides::default());
    assert!(ctrl.snapshot().mock);
    assert_eq!(ctrl.snapshot().cards.len(), 4);

    let low = ctrl
        .dispatch(
            None,
            SessionCommand::SetScenario {
                scenario: DemoScenario::LowHostSpace,
            },
        )
        .expect("low space");
    assert!(low.host_space_shortfall().is_some());

    let no_cards = ctrl
        .dispatch(
            None,
            SessionCommand::SetScenario {
                scenario: DemoScenario::NoCards,
            },
        )
        .expect("no cards");
    assert!(no_cards.cards.is_empty());
}
