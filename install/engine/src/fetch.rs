// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::{Client, Url};
use switch_catalog::{Asset, Build, Catalog, Container, Member, Role};
use switch_fetch::{fetch_release_with_progress, fetch_span_parallel, verify_file};

use crate::LocalInputs;
use crate::decode::{
    decode_stored_to_file_parallel, extract_ipsw_span, prepare_local_disk_override, unwrap_udif_to_path,
};
use crate::error::{EngineError, Result};
use crate::progress::{EngineProgress, ProgressUnit, ThrottledProgress};
use crate::resume::{load_stamp, save_stamp};

pub const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
pub const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(60);

pub fn build_http_client() -> Result<Client> {
    switch_fetch::http_client_builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .read_timeout(HTTP_READ_TIMEOUT)
        .build()
        .map_err(|e| EngineError::Http(e.to_string()))
}

fn build_blocking_http_client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .timeout(HTTP_READ_TIMEOUT)
        .user_agent("switch-ios-installer")
        .build()
        .map_err(|e| EngineError::Http(e.to_string()))
}

pub fn load_catalog(local_path: Option<&Path>, url_override: Option<&str>, tag: Option<&str>) -> Result<Catalog> {
    if let Some(path) = local_path {
        let bytes = fs::read(path).map_err(|e| EngineError::io_path(path, e))?;
        return Ok(Catalog::parse(&bytes)?);
    }
    let url_str = match url_override {
        Some(u) => u.to_owned(),
        None => switch_catalog::catalog_url(tag),
    };
    let client = build_http_client()?;
    let rt = new_runtime()?;
    let bytes = rt.block_on(async move {
        let resp = client
            .get(&url_str)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| EngineError::Http(format!("{url_str}: {e}")))?;
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| EngineError::Http(format!("{url_str}: {e}")))
    })?;
    Ok(Catalog::parse(&bytes)?)
}

pub struct Im4pMembers {
    pub kernelcache: Vec<u8>,
    pub device_tree: Vec<u8>,
    pub static_trust_cache: Vec<u8>,
    pub system_cryptex_trust_cache: Vec<u8>,
    pub app_cryptex_trust_cache: Vec<u8>,
}

pub struct PreparedMembers {
    pub os_container: PathBuf,
    pub system_cryptex: PathBuf,
    pub app_cryptex: PathBuf,
    pub im4p: Option<Im4pMembers>,
}

#[derive(Clone, Debug, Default)]
pub struct PreparedAssets {
    pub boot_tar: Option<PathBuf>,
    pub overlay_tar: Option<PathBuf>,
    pub bootstrap_tar: Option<PathBuf>,
    pub gpu_tar: Option<PathBuf>,
    pub seed_tar: Option<PathBuf>,
}

struct PendingAsset {
    role: &'static str,
    asset: Asset,
    dest: PathBuf,
    stamp_path: PathBuf,
    expected_hex: String,
}

pub fn resolve_release_assets(
    catalog: &Catalog,
    build: &Build,
    local: &LocalInputs,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<PreparedAssets> {
    progress.check_cancel()?;
    let assets_dir = local.assets_dir.as_deref();
    let assets_cache = work_dir.join("cache").join(&catalog.release).join("assets");
    let mut resolved: BTreeMap<&'static str, PathBuf> = BTreeMap::new();
    let mut pending: Vec<PendingAsset> = Vec::new();

    let roles: [(&'static str, bool, Option<&Path>); 5] = [
        ("boot", local.boot_files_dir.is_some(), local.boot_tar.as_deref()),
        ("overlay", local.overlay_dir.is_some(), None),
        ("bootstrap", local.bootstrap_dir.is_some(), None),
        ("gpu", local.gpu_dir.is_some(), None),
        ("seed", local.shader_seed_dir.is_some(), None),
    ];

    for (role, skip, override_path) in roles {
        if skip {
            continue;
        }
        if role == "boot" {
            let _ = build.asset("boot")?;
        }
        if let Some(path) = override_path {
            progress.log(format!("Using local {role} asset {}", path.display()));
            resolved.insert(role, path.to_path_buf());
            continue;
        }
        let Some(asset) = build.record.assets.get(role) else {
            continue;
        };
        if let Some(candidate) = assets_dir.map(|d| d.join(&asset.name)).filter(|p| p.is_file()) {
            progress.log(format!("Using local {role} asset {}", candidate.display()));
            resolved.insert(role, candidate);
            continue;
        }
        fs::create_dir_all(&assets_cache).map_err(|e| EngineError::io_path(&assets_cache, e))?;
        let dest = assets_cache.join(&asset.name);
        let stamp_path = assets_cache.join(format!("{}.stamp.json", asset.name));
        let expected_hex = asset.sha256.to_string();
        if dest.is_file() {
            if load_stamp(&stamp_path).is_some_and(|s| s.matches_file(&dest, asset.size, &expected_hex)) {
                progress.log(format!("Reusing cached {role} asset {}", dest.display()));
                resolved.insert(role, dest);
                continue;
            }
            if check_asset_matches(asset, &dest).is_ok() {
                save_stamp(&stamp_path, asset.size, &expected_hex)?;
                progress.log(format!("Reusing cached {role} asset {}", dest.display()));
                resolved.insert(role, dest);
                continue;
            }
            let _ = fs::remove_file(&dest);
        }
        pending.push(PendingAsset {
            role,
            asset: asset.clone(),
            dest,
            stamp_path,
            expected_hex,
        });
    }

    if !pending.is_empty() {
        let base_url = Url::parse(&catalog.assets_url())
            .map_err(|e| EngineError::Http(format!("invalid release URL {}: {e}", catalog.assets_url())))?;
        let client = build_http_client()?;
        let cancel_arc = progress.active_cancel_arc();
        let total_bytes: u64 = pending.iter().map(|p| p.asset.size).sum();
        let asset_list: Vec<Asset> = pending.iter().map(|p| p.asset.clone()).collect();
        let names: Vec<&str> = pending.iter().map(|p| p.role).collect();
        progress.log(format!(
            "Downloading {} release asset(s) [{}] ({total_bytes} bytes)",
            pending.len(),
            names.join(", ")
        ));

        let slots: Vec<(String, AtomicU64)> = pending
            .iter()
            .map(|p| (p.asset.name.clone(), AtomicU64::new(0)))
            .collect();
        let slots = Arc::new(slots);
        let slots_cb = Arc::clone(&slots);
        let throttled = ThrottledProgress::new(progress);
        throttled.emit(
            "prepare",
            ProgressUnit::Bytes,
            0,
            Some(total_bytes),
            Some("Downloading release assets".to_owned()),
            Some(format!("Fetching {}", names.join(", "))),
            true,
        );

        let rt = new_runtime()?;
        let fetch_res = rt.block_on(async {
            fetch_release_with_progress(
                &client,
                &base_url,
                &asset_list,
                &assets_cache,
                &cancel_arc,
                |name, done, _| {
                    let mut sum = 0u64;
                    for (slot_name, atom) in slots_cb.iter() {
                        if slot_name == name {
                            atom.store(done, Ordering::Relaxed);
                            sum = sum.saturating_add(done);
                        } else {
                            sum = sum.saturating_add(atom.load(Ordering::Relaxed));
                        }
                    }
                    throttled.emit(
                        "prepare",
                        ProgressUnit::Bytes,
                        sum.min(total_bytes),
                        Some(total_bytes),
                        Some("Downloading release assets".to_owned()),
                        Some(format!("Downloading {name}")),
                        false,
                    );
                },
            )
            .await
            .map_err(map_fetch_error)
        });
        drop(throttled);
        fetch_res?;

        for item in pending {
            save_stamp(&item.stamp_path, item.asset.size, &item.expected_hex)?;
            resolved.insert(item.role, item.dest);
        }
        progress.step_progress_rich(
            "prepare",
            ProgressUnit::Bytes,
            total_bytes,
            Some(total_bytes),
            Some("Downloading release assets".to_owned()),
            Some("Release assets ready".to_owned()),
            true,
        );
    }

    Ok(PreparedAssets {
        boot_tar: resolved.remove("boot"),
        overlay_tar: resolved.remove("overlay"),
        bootstrap_tar: resolved.remove("bootstrap"),
        gpu_tar: resolved.remove("gpu"),
        seed_tar: resolved.remove("seed"),
    })
}

pub fn resolve_boot_asset_tar(
    catalog: &Catalog,
    build: &Build,
    local: &LocalInputs,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<PathBuf> {
    let _ = build.asset("boot")?;
    resolve_release_asset(
        catalog,
        build,
        "boot",
        local.boot_tar.as_deref(),
        local.assets_dir.as_deref(),
        work_dir,
        progress,
    )?
    .ok_or_else(|| {
        EngineError::Catalog(switch_catalog::Error::NoAsset {
            build: build.build().to_owned(),
            role: "boot".to_owned(),
        })
    })
}

pub fn resolve_release_asset(
    catalog: &Catalog,
    build: &Build,
    role: &str,
    override_path: Option<&Path>,
    assets_dir: Option<&Path>,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<Option<PathBuf>> {
    progress.check_cancel()?;
    if let Some(path) = override_path {
        progress.log(format!("Using local {role} asset {}", path.display()));
        return Ok(Some(path.to_path_buf()));
    }
    let Some(asset) = build.record.assets.get(role) else {
        return Ok(None);
    };
    if let Some(candidate) = assets_dir.map(|d| d.join(&asset.name)).filter(|p| p.is_file()) {
        progress.log(format!("Using local {role} asset {}", candidate.display()));
        return Ok(Some(candidate));
    }

    let assets_cache = work_dir.join("cache").join(&catalog.release).join("assets");
    fs::create_dir_all(&assets_cache).map_err(|e| EngineError::io_path(&assets_cache, e))?;
    let dest = assets_cache.join(&asset.name);
    let stamp_path = assets_cache.join(format!("{}.stamp.json", asset.name));
    let expected_hex = asset.sha256.to_string();
    if dest.is_file() {
        if load_stamp(&stamp_path).is_some_and(|s| s.matches_file(&dest, asset.size, &expected_hex)) {
            progress.log(format!("Reusing cached {role} asset {}", dest.display()));
            return Ok(Some(dest));
        }
        if check_asset_matches(asset, &dest).is_ok() {
            save_stamp(&stamp_path, asset.size, &expected_hex)?;
            progress.log(format!("Reusing cached {role} asset {}", dest.display()));
            return Ok(Some(dest));
        }
        let _ = fs::remove_file(&dest);
    }

    let base_url = Url::parse(&catalog.assets_url())
        .map_err(|e| EngineError::Http(format!("invalid release URL {}: {e}", catalog.assets_url())))?;
    let client = build_http_client()?;
    let cancel_arc = progress.active_cancel_arc();
    let total = asset.size;
    progress.log(format!(
        "Downloading {role} release asset {} ({total} bytes)",
        asset.name
    ));
    let throttled = ThrottledProgress::new(progress);
    let rt = new_runtime()?;
    let res = rt.block_on(async {
        fetch_release_with_progress(
            &client,
            &base_url,
            std::slice::from_ref(asset),
            &assets_cache,
            &cancel_arc,
            |name, done, _| {
                throttled.emit(
                    "prepare",
                    ProgressUnit::Bytes,
                    done,
                    Some(total),
                    Some("Downloading release assets".to_owned()),
                    Some(format!("Downloading {name}")),
                    false,
                );
            },
        )
        .await
        .map_err(map_fetch_error)
    });
    drop(throttled);
    res?;
    save_stamp(&stamp_path, asset.size, &expected_hex)?;
    progress.step_progress_rich(
        "prepare",
        ProgressUnit::Bytes,
        total,
        Some(total),
        Some("Downloading release assets".to_owned()),
        Some(format!("Fetched {}", asset.name)),
        true,
    );
    Ok(Some(dest))
}

struct DiskMemberPlan {
    role: Role,
    member: Member,
    container_kind: Container,
    expected_size: u64,
    expected_sha256: [u8; 32],
    expected_hex: String,
    stored_path: PathBuf,
    content_path: PathBuf,
    content_stamp: PathBuf,
    final_path: PathBuf,
    stamp_path: PathBuf,
    need_fetch: bool,
    need_decode: bool,
}

struct Im4pPlan {
    role: Role,
    member: Member,
    cache_path: PathBuf,
    stamp_path: PathBuf,
    stored_path: PathBuf,
    content_hex: String,
}

pub fn prepare_members(
    build: &Build,
    local: &LocalInputs,
    work_dir: &Path,
    need_im4p: bool,
    progress: &mut EngineProgress<'_>,
) -> Result<PreparedMembers> {
    progress.check_cancel()?;
    let build_cache = work_dir.join("cache").join(build.build());
    let ipsw_dir = build_cache.join("ipsw");
    let decoded_dir = build_cache.join("decoded");
    fs::create_dir_all(&ipsw_dir).map_err(|e| EngineError::io_path(&ipsw_dir, e))?;
    fs::create_dir_all(&decoded_dir).map_err(|e| EngineError::io_path(&decoded_dir, e))?;

    let mut disk_results: BTreeMap<Role, PathBuf> = BTreeMap::new();
    let mut disk_plans: Vec<DiskMemberPlan> = Vec::new();
    let disk_specs = [
        (Role::Os, local.os_dmg.as_deref()),
        (Role::SystemCryptex, local.system_cryptex.as_deref()),
        (Role::AppCryptex, local.app_cryptex.as_deref()),
    ];

    for (role, local_override) in disk_specs {
        progress.check_cancel()?;
        let member = build.member(role);
        let (container_kind, container_pins) = build
            .container(role)
            .ok_or_else(|| EngineError::Config(format!("{} has no container pins", role.name())))?;
        let expected_hex = container_pins.sha256.to_string();

        if let Some(path) = local_override {
            let p = prepare_local_disk_override(
                path,
                member,
                container_kind,
                container_pins.size,
                &container_pins.sha256.0,
                &decoded_dir,
                role,
                progress,
            )?;
            disk_results.insert(role, p);
            continue;
        }

        let final_path = decoded_dir.join(format!("{}.apfs", role.name()));
        let stamp_path = decoded_dir.join(format!("{}.apfs.stamp.json", role.name()));
        if let Some(stamp) = load_stamp(&stamp_path)
            && stamp.matches_file(&final_path, container_pins.size, &expected_hex)
        {
            progress.log(format!("Reusing cached {} container", role.name()));
            disk_results.insert(role, final_path);
            continue;
        }

        let content_path = decoded_dir.join(format!("{}.content", role.name()));
        let content_stamp = decoded_dir.join(format!("{}.content.stamp.json", role.name()));
        let content_hex = member.content_sha256.to_string();
        let content_ready = load_stamp(&content_stamp)
            .is_some_and(|s| s.matches_file(&content_path, member.content_size(), &content_hex));

        let stored_path = ipsw_dir.join(format!("{}.stored", role.name()));
        let stored_ready =
            stored_path.is_file() && fs::metadata(&stored_path).is_ok_and(|m| m.len() == member.stored_size);

        disk_plans.push(DiskMemberPlan {
            role,
            member: member.clone(),
            container_kind,
            expected_size: container_pins.size,
            expected_sha256: container_pins.sha256.0,
            expected_hex,
            stored_path,
            content_path,
            content_stamp,
            final_path,
            stamp_path,
            need_fetch: !content_ready && !stored_ready,
            need_decode: !content_ready,
        });
    }

    let mut im4p_results: BTreeMap<Role, Vec<u8>> = BTreeMap::new();
    let mut im4p_plans: Vec<Im4pPlan> = Vec::new();
    if need_im4p {
        for role in [
            Role::Kernelcache,
            Role::DeviceTree,
            Role::StaticTrustCache,
            Role::SystemCryptexTrustCache,
            Role::AppCryptexTrustCache,
        ] {
            progress.check_cancel()?;
            let member = build.member(role);
            let cache_path = decoded_dir.join(format!("{}.im4p", role.name()));
            let stamp_path = decoded_dir.join(format!("{}.im4p.stamp.json", role.name()));
            let content_hex = member.content_sha256.to_string();
            if let Some(stamp) = load_stamp(&stamp_path)
                && stamp.matches_file(&cache_path, member.size, &content_hex)
            {
                let bytes = fs::read(&cache_path).map_err(|e| EngineError::io_path(&cache_path, e))?;
                im4p_results.insert(role, bytes);
                continue;
            }
            im4p_plans.push(Im4pPlan {
                role,
                member: member.clone(),
                cache_path,
                stamp_path,
                stored_path: ipsw_dir.join(format!("{}.stored", role.name())),
                content_hex,
            });
        }
    }

    if !disk_plans.is_empty() || !im4p_plans.is_empty() {
        run_member_pipeline(
            build,
            local.ipsw_path.as_deref(),
            &disk_plans,
            &im4p_plans,
            &mut disk_results,
            &mut im4p_results,
            progress,
        )?;
    }

    let os_container = disk_results
        .remove(&Role::Os)
        .ok_or_else(|| EngineError::Config("missing prepared OS container".into()))?;
    let system_cryptex = disk_results
        .remove(&Role::SystemCryptex)
        .ok_or_else(|| EngineError::Config("missing prepared SystemCryptex container".into()))?;
    let app_cryptex = disk_results
        .remove(&Role::AppCryptex)
        .ok_or_else(|| EngineError::Config("missing prepared AppCryptex container".into()))?;

    let im4p = if need_im4p {
        Some(Im4pMembers {
            kernelcache: im4p_results.remove(&Role::Kernelcache).unwrap_or_default(),
            device_tree: im4p_results.remove(&Role::DeviceTree).unwrap_or_default(),
            static_trust_cache: im4p_results.remove(&Role::StaticTrustCache).unwrap_or_default(),
            system_cryptex_trust_cache: im4p_results.remove(&Role::SystemCryptexTrustCache).unwrap_or_default(),
            app_cryptex_trust_cache: im4p_results.remove(&Role::AppCryptexTrustCache).unwrap_or_default(),
        })
    } else {
        None
    };

    Ok(PreparedMembers {
        os_container,
        system_cryptex,
        app_cryptex,
        im4p,
    })
}

fn run_member_pipeline(
    build: &Build,
    local_ipsw: Option<&Path>,
    disk_plans: &[DiskMemberPlan],
    im4p_plans: &[Im4pPlan],
    disk_results: &mut BTreeMap<Role, PathBuf>,
    im4p_results: &mut BTreeMap<Role, Vec<u8>>,
    progress: &mut EngineProgress<'_>,
) -> Result<()> {
    let cancel_arc = progress.active_cancel_arc();
    let fcs_pem_cache = Arc::new(Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
    let blocking_client = Arc::new(build_blocking_http_client()?);

    let total_fetch: u64 = disk_plans
        .iter()
        .filter(|p| p.need_fetch)
        .map(|p| p.member.stored_size)
        .sum::<u64>()
        .saturating_add(im4p_plans.iter().map(|p| p.member.stored_size).sum::<u64>());
    let total_decode: u64 = disk_plans
        .iter()
        .filter(|p| p.need_decode)
        .map(|p| p.member.content_size())
        .sum();
    let total_bytes = total_fetch.saturating_add(total_decode).max(1);

    let slot_count = disk_plans.len() * 2 + im4p_plans.len();
    let slots: Arc<Vec<AtomicU64>> = Arc::new((0..slot_count).map(|_| AtomicU64::new(0)).collect());
    let sum_slots = |s: &[AtomicU64]| -> u64 {
        s.iter()
            .fold(0u64, |acc, a| acc.saturating_add(a.load(Ordering::Relaxed)))
    };

    let ipsw_url = if local_ipsw.is_none() {
        Some(
            Url::parse(&build.record.ipsw.url)
                .map_err(|e| EngineError::Http(format!("invalid IPSW URL {}: {e}", build.record.ipsw.url)))?,
        )
    } else {
        None
    };

    let client = if ipsw_url.is_some() {
        Some(build_http_client()?)
    } else {
        None
    };

    progress.reset_rate();
    let throttled = ThrottledProgress::new(progress);
    let initial_stage = if local_ipsw.is_some() {
        "Extracting & decoding local IPSW"
    } else if total_fetch > 0 {
        "Downloading & decoding IPSW"
    } else {
        "Decoding IPSW containers"
    };
    throttled.emit(
        "prepare",
        ProgressUnit::Bytes,
        0,
        Some(total_bytes),
        Some(initial_stage.to_owned()),
        Some("Starting parallel IPSW pipeline".to_owned()),
        true,
    );

    let rt = new_runtime()?;
    let run_res: Result<(Vec<(Role, PathBuf)>, Vec<(Role, Vec<u8>)>)> = rt.block_on(async {
        let mut disk_futs = Vec::with_capacity(disk_plans.len());
        for (idx, plan) in disk_plans.iter().enumerate() {
            let fetch_slot = idx;
            let decode_slot = disk_plans.len() + idx;
            let slots = Arc::clone(&slots);
            let cancel = Arc::clone(&cancel_arc);
            let fcs_cache = Arc::clone(&fcs_pem_cache);
            let blocking = Arc::clone(&blocking_client);
            let client_ref = client.as_ref();
            let url_ref = ipsw_url.as_ref();
            let throttled_ref = &throttled;

            disk_futs.push(async move {
                if plan.need_fetch {
                    if let Some(ipsw_path) = local_ipsw {
                        throttled_ref.log(format!(
                            "Reading {} from local IPSW {}",
                            plan.role.name(),
                            ipsw_path.display()
                        ));
                        let ipsw_owned = ipsw_path.to_path_buf();
                        let member = plan.member.clone();
                        let stored_dest = plan.stored_path.clone();
                        let cancel_b = Arc::clone(&cancel);
                        let slots_b = Arc::clone(&slots);
                        tokio::task::spawn_blocking(move || {
                            extract_ipsw_span(&ipsw_owned, &member, &stored_dest, &cancel_b, |done| {
                                slots_b[fetch_slot].store(done, Ordering::Relaxed);
                            })
                        })
                        .await
                        .map_err(|e| EngineError::Config(format!("IPSW span task panicked: {e}")))??;
                        slots[fetch_slot].store(plan.member.stored_size, Ordering::Relaxed);
                        throttled_ref.emit(
                            "prepare",
                            ProgressUnit::Bytes,
                            sum_slots(&slots).min(total_bytes),
                            Some(total_bytes),
                            Some(initial_stage.to_owned()),
                            Some(format!("Extracted {}", plan.role.name())),
                            false,
                        );
                    } else {
                        let url = url_ref.expect("remote IPSW URL");
                        let client = client_ref.expect("HTTP client");
                        throttled_ref.log(format!(
                            "Downloading IPSW member {} ({} bytes)",
                            plan.role.name(),
                            plan.member.stored_size
                        ));
                        let role_name = plan.role.name();
                        fetch_span_parallel(
                            client,
                            url,
                            (plan.member.offset, plan.member.stored_size),
                            &plan.stored_path,
                            Some(plan.member.sha256.0),
                            &cancel,
                            |done, _| {
                                slots[fetch_slot].store(done, Ordering::Relaxed);
                                throttled_ref.emit(
                                    "prepare",
                                    ProgressUnit::Bytes,
                                    sum_slots(&slots).min(total_bytes),
                                    Some(total_bytes),
                                    Some("Downloading & decoding IPSW".to_owned()),
                                    Some(format!("Downloading {role_name}")),
                                    false,
                                );
                            },
                        )
                        .await
                        .map_err(map_fetch_error)?;
                        slots[fetch_slot].store(plan.member.stored_size, Ordering::Relaxed);
                    }
                }

                // Immediately decode + unwrap on blocking pool while sibling downloads continue.
                let role = plan.role;
                let member = plan.member.clone();
                let stored_path = plan.stored_path.clone();
                let content_path = plan.content_path.clone();
                let content_stamp = plan.content_stamp.clone();
                let final_path = plan.final_path.clone();
                let stamp_path = plan.stamp_path.clone();
                let container_kind = plan.container_kind;
                let expected_size = plan.expected_size;
                let expected_sha256 = plan.expected_sha256;
                let expected_hex = plan.expected_hex.clone();
                let need_decode = plan.need_decode;
                let slots_d = Arc::clone(&slots);
                let cancel_d = Arc::clone(&cancel);

                if need_decode {
                    throttled_ref.log(format!("Decoding {} ({})", role.name(), member.file_name()));
                }
                let decode_logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
                let decode_logs_cb = Arc::clone(&decode_logs);
                let decoded_path = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
                    if need_decode {
                        let tmp = content_path.with_extension("content.tmp");
                        let log_cb = move |msg: String| {
                            if let Ok(mut g) = decode_logs_cb.lock() {
                                g.push(msg);
                            }
                        };
                        decode_stored_to_file_parallel(
                            &stored_path,
                            &member,
                            &tmp,
                            &fcs_cache,
                            &blocking,
                            &cancel_d,
                            &log_cb,
                            |done, _| {
                                slots_d[decode_slot].store(done, Ordering::Relaxed);
                            },
                        )?;
                        fs::rename(&tmp, &content_path).map_err(|e| EngineError::io_path(&content_path, e))?;
                        save_stamp(
                            &content_stamp,
                            member.content_size(),
                            &member.content_sha256.to_string(),
                        )?;
                        slots_d[decode_slot].store(member.content_size(), Ordering::Relaxed);
                    }
                    if cancel_d.load(Ordering::Acquire) {
                        return Err(EngineError::Cancelled);
                    }
                    match container_kind {
                        Container::Apfs => {
                            if expected_size != member.content_size() || expected_sha256 != member.content_sha256.0 {
                                verify_file(&content_path, &expected_sha256)?;
                            }
                            if final_path != content_path {
                                fs::rename(&content_path, &final_path)
                                    .map_err(|e| EngineError::io_path(&final_path, e))?;
                            }
                            save_stamp(&stamp_path, expected_size, &expected_hex)?;
                            Ok(final_path)
                        }
                        Container::Udif => {
                            let src = File::open(&content_path).map_err(|e| EngineError::io_path(&content_path, e))?;
                            unwrap_udif_to_path(src, &member, &final_path)?;
                            save_stamp(&stamp_path, expected_size, &expected_hex)?;
                            Ok(final_path)
                        }
                    }
                })
                .await
                .map_err(|e| EngineError::Config(format!("decode task panicked: {e}")))??;

                if let Ok(logs) = decode_logs.lock() {
                    for msg in logs.iter() {
                        throttled_ref.log(msg.clone());
                    }
                }
                throttled_ref.emit(
                    "prepare",
                    ProgressUnit::Bytes,
                    sum_slots(&slots).min(total_bytes),
                    Some(total_bytes),
                    Some("Decoding IPSW containers".to_owned()),
                    Some(format!("Prepared {}", role.name())),
                    false,
                );
                Ok::<(Role, PathBuf), EngineError>((role, decoded_path))
            });
        }

        let mut im4p_futs = Vec::with_capacity(im4p_plans.len());
        for (idx, plan) in im4p_plans.iter().enumerate() {
            let slot_idx = disk_plans.len() * 2 + idx;
            let slots = Arc::clone(&slots);
            let cancel = Arc::clone(&cancel_arc);
            let client_ref = client.as_ref();
            let url_ref = ipsw_url.as_ref();
            let throttled_ref = &throttled;

            im4p_futs.push(async move {
                let bytes = if let Some(ipsw_path) = local_ipsw {
                    let ipsw_owned = ipsw_path.to_path_buf();
                    let member = plan.member.clone();
                    let stored_path = plan.stored_path.clone();
                    let cache_path = plan.cache_path.clone();
                    let stamp_path = plan.stamp_path.clone();
                    let content_hex = plan.content_hex.clone();
                    let cancel_b = Arc::clone(&cancel);
                    let slots_b = Arc::clone(&slots);
                    tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
                        if !(stored_path.is_file()
                            && fs::metadata(&stored_path).is_ok_and(|m| m.len() == member.stored_size))
                        {
                            extract_ipsw_span(&ipsw_owned, &member, &stored_path, &cancel_b, |done| {
                                slots_b[slot_idx].store(done, Ordering::Relaxed);
                            })?;
                        }
                        let stored = File::open(&stored_path).map_err(|e| EngineError::io_path(&stored_path, e))?;
                        let mut out = Vec::with_capacity(member.size as usize);
                        switch_ipsw::extract_with_progress(
                            BufReader::new(stored),
                            &member,
                            &mut out,
                            &cancel_b,
                            |_, _| {},
                        )
                        .map_err(map_ipsw_error)?;
                        fs::write(&cache_path, &out).map_err(|e| EngineError::io_path(&cache_path, e))?;
                        save_stamp(&stamp_path, member.size, &content_hex)?;
                        slots_b[slot_idx].store(member.stored_size, Ordering::Relaxed);
                        Ok(out)
                    })
                    .await
                    .map_err(|e| EngineError::Config(format!("IM4P task panicked: {e}")))??
                } else {
                    let url = url_ref.expect("remote IPSW URL");
                    let client = client_ref.expect("HTTP client");
                    let role_name = plan.role.name();
                    switch_ipsw::extract_member_with_progress(
                        client,
                        url,
                        &plan.member,
                        &plan.cache_path,
                        &cancel,
                        |done, _| {
                            slots[slot_idx].store(done.min(plan.member.stored_size), Ordering::Relaxed);
                            throttled_ref.emit(
                                "prepare",
                                ProgressUnit::Bytes,
                                sum_slots(&slots).min(total_bytes),
                                Some(total_bytes),
                                Some("Downloading & decoding IPSW".to_owned()),
                                Some(format!("Downloading {role_name}")),
                                false,
                            );
                        },
                    )
                    .await
                    .map_err(map_ipsw_error)?;
                    slots[slot_idx].store(plan.member.stored_size, Ordering::Relaxed);
                    save_stamp(&plan.stamp_path, plan.member.size, &plan.content_hex)?;
                    fs::read(&plan.cache_path).map_err(|e| EngineError::io_path(&plan.cache_path, e))?
                };
                Ok::<(Role, Vec<u8>), EngineError>((plan.role, bytes))
            });
        }

        // Poll disk and IM4P futures concurrently using join_all-like manual future driver via tokio::try_join!
        // plus a lightweight ticker so decode progress updates smoothly even while downloads are idle.
        let ticker_slots = Arc::clone(&slots);
        let ticker_cancel = Arc::clone(&cancel_arc);
        let ticker_done = Arc::new(AtomicBool::new(false));
        let ticker_done_c = Arc::clone(&ticker_done);
        let throttled_t = &throttled;

        let ticker = async move {
            while !ticker_done_c.load(Ordering::Relaxed) && !ticker_cancel.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(90)).await;
                let cur = sum_slots(&ticker_slots).min(total_bytes);
                if cur > 0 {
                    throttled_t.emit(
                        "prepare",
                        ProgressUnit::Bytes,
                        cur,
                        Some(total_bytes),
                        Some(initial_stage.to_owned()),
                        None,
                        false,
                    );
                }
            }
            Ok::<(), EngineError>(())
        };

        let work = async {
            let (disks, im4ps) = tokio::try_join!(try_join_vec(disk_futs), try_join_vec(im4p_futs))?;
            ticker_done.store(true, Ordering::Relaxed);
            Ok::<_, EngineError>((disks, im4ps))
        };

        let (res, _) = tokio::try_join!(work, ticker)?;
        Ok(res)
    });
    drop(throttled);

    let (disks, im4ps) = run_res?;
    for (role, path) in disks {
        disk_results.insert(role, path);
    }
    for (role, bytes) in im4ps {
        im4p_results.insert(role, bytes);
    }
    progress.step_progress_rich(
        "prepare",
        ProgressUnit::Bytes,
        total_bytes,
        Some(total_bytes),
        Some("IPSW ready".to_owned()),
        Some("All release and IPSW files verified".to_owned()),
        true,
    );
    Ok(())
}

async fn try_join_vec<F, T, E>(futs: Vec<F>) -> std::result::Result<Vec<T>, E>
where
    F: std::future::Future<Output = std::result::Result<T, E>>,
    T: Unpin,
{
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct JoinAll<F, T> {
        futs: Vec<Option<Pin<Box<F>>>>,
        out: Vec<Option<T>>,
    }

    impl<F, T, E> std::future::Future for JoinAll<F, T>
    where
        F: std::future::Future<Output = std::result::Result<T, E>>,
        T: Unpin,
    {
        type Output = std::result::Result<Vec<T>, E>;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let this = self.get_mut();
            let mut all_done = true;
            for idx in 0..this.futs.len() {
                if let Some(fut) = this.futs[idx].as_mut() {
                    match fut.as_mut().poll(cx) {
                        Poll::Ready(Ok(val)) => {
                            this.futs[idx] = None;
                            this.out[idx] = Some(val);
                        }
                        Poll::Ready(Err(err)) => {
                            this.futs.clear();
                            return Poll::Ready(Err(err));
                        }
                        Poll::Pending => {
                            all_done = false;
                        }
                    }
                }
            }
            if all_done {
                let res = this.out.drain(..).map(|v| v.expect("completed")).collect();
                Poll::Ready(Ok(res))
            } else {
                Poll::Pending
            }
        }
    }

    let len = futs.len();
    JoinAll {
        futs: futs.into_iter().map(|f| Some(Box::pin(f))).collect(),
        out: (0..len).map(|_| None).collect(),
    }
    .await
}

fn map_fetch_error(err: switch_fetch::Error) -> EngineError {
    match err {
        switch_fetch::Error::Cancelled => EngineError::Cancelled,
        other => EngineError::Fetch(other),
    }
}

fn map_ipsw_error(err: switch_ipsw::Error) -> EngineError {
    match err {
        switch_ipsw::Error::Cancelled => EngineError::Cancelled,
        other => EngineError::Ipsw(other),
    }
}

fn new_runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| EngineError::io("tokio runtime", e))
}

pub fn check_asset_matches(asset: &Asset, path: &Path) -> Result<()> {
    let file = File::open(path).map_err(|e| EngineError::io_path(path, e))?;
    asset.check(BufReader::new(file))?;
    Ok(())
}
