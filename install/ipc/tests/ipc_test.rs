// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;

use switch_ipc::{IpcClient, IpcError, IpcServer, list_sessions};
use switch_session::{
    BackendError, BackendRunEvent, BuildOption, CardOption, GIB, HostSpaceInfo, InstallerBackend, InstallerController,
    LocalOverrides, Mode, RelocationEstimate, RunOutcome, RunStartRequest, SessionCommand, SessionEvent,
    SizeConstraints, SlotStatus, SwitchModel, compute_card_fingerprint,
};

struct TestBackend;

impl InstallerBackend for TestBackend {
    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
        let layout = "200 GiB FAT32";
        Ok(vec![CardOption {
            id: "disk4".to_owned(),
            device_path: "/dev/disk4".to_owned(),
            name: "Test Card".to_owned(),
            capacity_bytes: 256 * GIB,
            scheme: "GPT".to_owned(),
            layout_summary: layout.to_owned(),
            card_fingerprint: compute_card_fingerprint("test-4", "/dev/disk4", 256 * GIB, layout),
            has_hekate: true,
            mount_point: None,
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
                fat_used_bytes: 20 * GIB,
                other_partitions_bytes: 56 * GIB,
                relocate_estimate: RelocationEstimate::Proportional,
            }),
            unusable_reason: None,
        }])
    }

    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
        Ok(vec![BuildOption {
            id: "24B119".to_owned(),
            label: "iPadOS 27.2".to_owned(),
            product: "iPad12,1".to_owned(),
            release_tag: "v0.1.0".to_owned(),
            download_summary: "~7.8 GiB".to_owned(),
            min_partition_bytes: 16 * GIB,
            host_workspace_bytes: 24 * GIB,
            pretranslate: true,
            unsupported_reason: None,
        }])
    }

    fn probe_host_space(&self) -> HostSpaceInfo {
        HostSpaceInfo {
            cache_path: "/tmp".to_owned(),
            available_bytes: Some(100 * GIB),
            total_bytes: Some(500 * GIB),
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
            preserved_note: "done".to_owned(),
            next_steps: vec![],
            log_path: None,
        }));
        Ok(())
    }
}

#[test]
fn ipc_codriving_and_revision_conflict() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Isolated runtime dir for this test process.
    unsafe {
        std::env::set_var("SWITCH_INSTALLER_RUNTIME_DIR", dir.path());
    }

    let ctrl = InstallerController::new(Arc::new(TestBackend), "test-ipc-1", "0.1.0", LocalOverrides::default());
    let server = IpcServer::bind(Arc::clone(&ctrl)).expect("bind server");
    let listed = list_sessions(false).expect("list sessions");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].session_id, server.info().session_id);

    let (mut watcher, _) = IpcClient::connect(Some("test-ipc-1"), false, "watcher").expect("connect watcher");
    watcher.subscribe(0).expect("subscribe");
    let initial = watcher.next_event().expect("initial snapshot");
    assert!(matches!(initial, Some(SessionEvent::Snapshot { .. })));

    let (mut agent, welcome) = IpcClient::connect(Some("test-ipc-1"), false, "agent").expect("connect agent");
    let rev = welcome.revision;
    let updated = agent
        .dispatch(
            Some(rev),
            SessionCommand::SelectModel {
                model: SwitchModel::Oled,
            },
        )
        .expect("select model via ipc");
    assert_eq!(updated.selected_model, Some(SwitchModel::Oled));
    assert!(updated.revision > rev);

    // Concurrent stale mutation fails cleanly with revision_conflict.
    let err = agent
        .dispatch(Some(rev), SessionCommand::SelectMode { mode: Mode::Install })
        .expect_err("stale revision must fail over ipc");
    match err {
        IpcError::Remote {
            code,
            retryable,
            current_revision,
            ..
        } => {
            assert_eq!(code, "revision_conflict");
            assert!(retryable);
            assert_eq!(current_revision, Some(updated.revision));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // Watcher receives pushed StateChanged without polling.
    let watcher_thread = thread::spawn(move || {
        for _ in 0..4 {
            if let Ok(Some(SessionEvent::StateChanged { snapshot, .. })) = watcher.next_event()
                && snapshot.selected_model == Some(SwitchModel::Oled)
            {
                return true;
            }
        }
        false
    });
    assert!(watcher_thread.join().expect("watcher join"));
    drop(agent);
    drop(server);

    // Regression guard: deeply nested runtime dirs (>104 bytes) must still bind cleanly on macOS/Unix.
    let deep = dir
        .path()
        .join("a_very_deep_nested_directory_name_segment_one")
        .join("another_deep_nested_directory_name_segment_two")
        .join("third_segment_past_macos_sun_len_limit");
    unsafe {
        std::env::set_var("SWITCH_INSTALLER_RUNTIME_DIR", &deep);
    }
    let ctrl_deep = InstallerController::new(
        Arc::new(TestBackend),
        "test-deep-ipc",
        "0.1.0",
        LocalOverrides::default(),
    );
    let server_deep = IpcServer::bind(Arc::clone(&ctrl_deep)).expect("bind under >104 byte runtime dir");
    let (mut client_deep, snap_deep) =
        IpcClient::connect(Some("test-deep-ipc"), false, "deep-client").expect("connect deep client");
    assert_eq!(snap_deep.session_id, "test-deep-ipc");
    assert_eq!(client_deep.status().expect("deep status").session_id, "test-deep-ipc");
    drop(client_deep);
    drop(server_deep);
}
