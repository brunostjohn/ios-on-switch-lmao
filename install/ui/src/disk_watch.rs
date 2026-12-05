// SPDX-License-Identifier: GPL-3.0-or-later
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

#[derive(Default)]
struct WakeState {
    pending: bool,
    waker: Option<Waker>,
}

#[derive(Clone, Default)]
pub(crate) struct WakeSignal(Arc<Mutex<WakeState>>);

impl WakeSignal {
    pub(crate) fn notify(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.pending = true;
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    pub(crate) fn wait(&self) -> WakeWaiter {
        WakeWaiter(self.0.clone())
    }
}

pub(crate) struct WakeWaiter(Arc<Mutex<WakeState>>);

impl Future for WakeWaiter {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending {
            state.pending = false;
            Poll::Ready(())
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[cfg(not(feature = "mock"))]
mod preview {
    use std::env;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use switch_disk::{Bus, Disk};
    use switch_session::{
        ALIGN_BYTES, BackendError, BackendRunEvent, BuildOption, CardOption, GIB, HostSpaceInfo, InstallerBackend,
        RelocationEstimate, RunStartRequest, SizeConstraints, SlotStatus, align_down, compute_card_fingerprint,
        disk_confirm_token, format_bytes,
    };

    const MIN_IOS_BYTES: u64 = 16 * GIB;
    const APP_DATA_DIR_NAME: &str = "switch-ios";

    pub struct PreviewBackend;

    impl InstallerBackend for PreviewBackend {
        fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
            Ok(probe_live_cards())
        }

        fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
            Ok(Vec::new())
        }

        fn probe_host_space(&self) -> HostSpaceInfo {
            let cache_dir = default_cache_dir();
            HostSpaceInfo {
                cache_path: cache_dir.display().to_string(),
                available_bytes: switch_disk::available_space(&cache_dir).ok(),
                total_bytes: switch_disk::total_space(&cache_dir).ok(),
            }
        }

        fn start_run(
            &self,
            _req: RunStartRequest,
            _cancel: Arc<AtomicBool>,
            _on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
        ) -> Result<(), BackendError> {
            Err(BackendError::Message(
                "Preview mode is read-only. Launch the installer binary for live writes.".to_owned(),
            ))
        }
    }

    fn default_cache_dir() -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = env::var_os("HOME") {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join(APP_DATA_DIR_NAME)
                    .join("cache");
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(local) = env::var_os("LOCALAPPDATA") {
                return PathBuf::from(local).join(APP_DATA_DIR_NAME).join("cache");
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(xdg) = env::var_os("XDG_CACHE_HOME")
                && !xdg.is_empty()
            {
                return PathBuf::from(xdg).join(APP_DATA_DIR_NAME);
            }
            if let Some(home) = env::var_os("HOME") {
                return PathBuf::from(home).join(".cache").join(APP_DATA_DIR_NAME);
            }
        }
        env::temp_dir().join(APP_DATA_DIR_NAME).join("cache")
    }

    pub fn probe_live_cards() -> Vec<CardOption> {
        let Ok(disks) = switch_disk::list() else {
            return Vec::new();
        };
        disks
            .into_iter()
            .filter(|d| d.pickable() && d.bus != Bus::Virtual)
            .map(disk_to_card)
            .collect()
    }

    fn disk_to_card(disk: Disk) -> CardOption {
        let device_path = disk.path.to_string_lossy().into_owned();
        let id = disk_confirm_token(&disk.path);

        let name = if disk.model.trim().is_empty() {
            format!("{} storage", bus_label(&disk.bus))
        } else {
            disk.model.trim().to_owned()
        };

        let hekate_vol = disk.mounted().find(|vol| {
            vol.mount_point.join("bootloader/hekate_ipl.ini").is_file()
                && vol.mount_point.join("bootloader/payloads").is_dir()
        });
        let has_hekate = hekate_vol.is_some();
        let mount_point = hekate_vol.map(|vol| vol.mount_point.display().to_string());

        let slot = detect_slot(&disk);
        let scheme = format!("{} · {}", bus_label(&disk.bus), partition_summary(&disk));
        let layout_summary = match disk.mounted().next() {
            Some(vol) => format!("{} at {}", vol.file_system, vol.mount_point.display()),
            None => format!("{} unmounted", format_bytes(disk.size)),
        };

        let size_constraints = (disk.size >= 32 * GIB).then(|| {
            let reserved = (disk.size / 10).max(8 * GIB);
            let max_bytes = align_down(disk.size.saturating_sub(reserved), ALIGN_BYTES).max(MIN_IOS_BYTES);
            SizeConstraints {
                min_bytes: MIN_IOS_BYTES,
                max_bytes,
                default_bytes: None,
                total_card_bytes: disk.size,
                fat_total_bytes: disk.size.saturating_sub(reserved / 2),
                fat_used_bytes: reserved / 2,
                other_partitions_bytes: reserved / 2,
                relocate_estimate: RelocationEstimate::Proportional,
            }
        });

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

    fn detect_slot(disk: &Disk) -> SlotStatus {
        for part in &disk.partitions {
            if part.name.eq_ignore_ascii_case("ios-setup") {
                return SlotStatus::ExistingSetup {
                    size_bytes: part.size,
                    partition_index: part.number,
                };
            }
        }
        for part in &disk.partitions {
            if part.name.eq_ignore_ascii_case("ios") {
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
}

#[cfg(not(feature = "mock"))]
pub(crate) use preview::PreviewBackend;
