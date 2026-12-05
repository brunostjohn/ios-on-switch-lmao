// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use switch_apfs_format::io::FileSource;
use switch_catalog::{Build, Role as CatalogRole};
use switch_image::parse_uuid;
use switch_translate::{
    CdhashPair, Inputs, Pins, Role as TranslateRole, TranslateProgress, TranslateStage, edits,
    translate_file_with_progress,
};

use crate::LocalInputs;
use crate::error::{EngineError, Result};
use crate::fetch::PreparedMembers;
use crate::progress::{EngineProgress, ProgressUnit, ThrottledProgress};

const DEFAULT_TRANSLATOR_VERSION: &str = "switch_translate";
const CACHE_LIST_NAME: &str = "a64x-cache-pretranslated.bin";

pub struct PreparedDeltas {
    pub os_dir: PathBuf,
    pub app_cryptex_dir: PathBuf,
    pub system_cryptex_dir: PathBuf,
}

pub fn prepare_pretranslated(
    build: &Build,
    local: &LocalInputs,
    boot_tar: Option<&Path>,
    members: &PreparedMembers,
    work_dir: &Path,
    progress: &mut EngineProgress<'_>,
) -> Result<Option<PreparedDeltas>> {
    if !build.steps.pretranslate {
        return Ok(None);
    }
    progress.check_cancel()?;

    let pins = build_pins(build);
    let cache_root = work_dir.join("cache").join(build.build()).join("pretranslated");
    fs::create_dir_all(&cache_root).map_err(|e| EngineError::io_path(&cache_root, e))?;

    let os_override = local.pretranslated_os_dir.as_deref();
    let app_override = local.pretranslated_app_cryptex_dir.as_deref();
    let sys_override = local.pretranslated_system_cryptex_dir.as_deref();

    if let (Some(os), Some(app), Some(sys)) = (os_override, app_override, sys_override) {
        progress.log("Using precomputed pretranslation delta directories");
        return Ok(Some(PreparedDeltas {
            os_dir: os.to_path_buf(),
            app_cryptex_dir: app.to_path_buf(),
            system_cryptex_dir: sys.to_path_buf(),
        }));
    }

    let decoded_trust = decode_trust_caches(build, members)?;
    let os_edits = load_edits(build, local, boot_tar)?;
    let translator = local
        .translator_version
        .as_deref()
        .unwrap_or(DEFAULT_TRANSLATOR_VERSION);
    let os_uuid = parse_uuid(&build.record.volumes.os_volume_uuid)?;
    let cancel_arc = progress.active_cancel_arc();

    // OS and AppCryptex are independent; run them concurrently before SystemCryptex consumes both pair sets.
    let empty_edits = BTreeMap::new();
    let os_done = AtomicU64::new(0);
    let os_total = AtomicU64::new(0);
    let app_done = AtomicU64::new(0);
    let app_total = AtomicU64::new(0);
    let throttled = ThrottledProgress::new(progress);
    let emit_pair = |tp: TranslateProgress, role_is_os: bool| {
        if role_is_os {
            os_done.store(tp.done, Ordering::Relaxed);
            if let Some(t) = tp.total {
                os_total.store(t, Ordering::Relaxed);
            }
        } else {
            app_done.store(tp.done, Ordering::Relaxed);
            if let Some(t) = tp.total {
                app_total.store(t, Ordering::Relaxed);
            }
        }
        let done = os_done
            .load(Ordering::Relaxed)
            .saturating_add(app_done.load(Ordering::Relaxed));
        let total_sum = os_total
            .load(Ordering::Relaxed)
            .saturating_add(app_total.load(Ordering::Relaxed));
        let total = (total_sum > 0).then_some(total_sum.max(done));
        let force = tp.done == 0 || tp.total.is_some_and(|t| tp.done >= t);
        throttled.emit(
            "pretranslate",
            ProgressUnit::Items,
            done,
            total,
            Some(stage_label(tp.stage).to_owned()),
            Some(format!("{}: {}", tp.role.name(), tp.detail)),
            force,
        );
    };

    let (os_res, app_res) = rayon::join(
        || {
            ensure_role_delta(
                TranslateRole::Os,
                &members.os_container,
                Some(os_uuid),
                &decoded_trust.os,
                &os_edits,
                &[],
                translator,
                &pins,
                os_override,
                &cache_root,
                &cancel_arc,
                &throttled,
                |tp| emit_pair(tp, true),
            )
        },
        || {
            ensure_role_delta(
                TranslateRole::AppCryptex,
                &members.app_cryptex,
                None,
                &decoded_trust.app,
                &empty_edits,
                &[],
                translator,
                &pins,
                app_override,
                &cache_root,
                &cancel_arc,
                &throttled,
                |tp| emit_pair(tp, false),
            )
        },
    );
    drop(throttled);

    let os_dir = os_res?;
    let app_cryptex_dir = app_res?;
    progress.check_cancel()?;

    let os_pairs = read_pairs(&os_dir, TranslateRole::Os)?;
    let app_pairs = read_pairs(&app_cryptex_dir, TranslateRole::AppCryptex)?;
    let mut combined_pairs = Vec::with_capacity(os_pairs.len() + app_pairs.len());
    combined_pairs.extend_from_slice(&os_pairs);
    combined_pairs.extend_from_slice(&app_pairs);

    progress.reset_rate();
    let throttled = ThrottledProgress::new(progress);
    let sys_res = ensure_role_delta(
        TranslateRole::SystemCryptex,
        &members.system_cryptex,
        None,
        &decoded_trust.system,
        &empty_edits,
        &combined_pairs,
        translator,
        &pins,
        sys_override,
        &cache_root,
        &cancel_arc,
        &throttled,
        |tp| {
            let force = tp.done == 0 || tp.total.is_some_and(|t| tp.done >= t);
            throttled.emit(
                "pretranslate",
                ProgressUnit::Items,
                tp.done,
                tp.total,
                Some(stage_label(tp.stage).to_owned()),
                Some(format!("system_cryptex: {}", tp.detail)),
                force,
            );
        },
    );
    drop(throttled);
    let system_cryptex_dir = sys_res?;

    Ok(Some(PreparedDeltas {
        os_dir,
        app_cryptex_dir,
        system_cryptex_dir,
    }))
}

fn stage_label(stage: TranslateStage) -> &'static str {
    match stage {
        TranslateStage::Walk => "Scanning APFS volume",
        TranslateStage::Macho => "Translating Mach-O binaries",
        TranslateStage::CacheMap => "Mapping dyld shared cache",
        TranslateStage::CachePlan => "Planning shared cache patches",
        TranslateStage::CacheApply => "Rewriting dyld shared cache",
        TranslateStage::Finalize => "Finalizing pretranslation delta",
    }
}

#[allow(clippy::too_many_arguments)]
fn ensure_role_delta<P>(
    role: TranslateRole,
    image_path: &Path,
    volume: Option<[u8; 16]>,
    apple_trust: &[Vec<u8>],
    edits_table: &BTreeMap<String, Vec<edits::Edit>>,
    pairs: &[CdhashPair],
    translator: &str,
    pins: &Pins,
    override_dir: Option<&Path>,
    cache_root: &Path,
    cancel: &AtomicBool,
    throttled: &ThrottledProgress<'_, '_>,
    on_progress: P,
) -> Result<PathBuf>
where
    P: Fn(TranslateProgress) + Sync,
{
    if cancel.load(Ordering::Acquire) {
        return Err(EngineError::Cancelled);
    }
    if let Some(dir) = override_dir {
        throttled.log(format!("Using local {} delta {}", role.name(), dir.display()));
        return Ok(dir.to_path_buf());
    }

    let out_dir = cache_root.join(role.name());
    if delta_cache_valid(&out_dir, role, pins) {
        throttled.log(format!("Reusing cached {} pretranslation delta", role.name()));
        return Ok(out_dir);
    }
    if out_dir.exists() {
        fs::remove_dir_all(&out_dir).map_err(|e| EngineError::io_path(&out_dir, e))?;
    }

    throttled.log(format!("Pretranslating {} from {}", role.name(), image_path.display()));
    let src = FileSource::open(image_path, 0).map_err(|e| EngineError::io_path(image_path, e))?;
    let inputs = Inputs {
        role,
        source: &src,
        volume,
        apple_trust,
        edits: edits_table,
        pairs,
        translator,
        pins,
    };
    let delta = translate_file_with_progress(&inputs, image_path, 0, &out_dir, Some(cancel), on_progress).map_err(
        |e| match e {
            switch_translate::Error::Cancelled => EngineError::Cancelled,
            other => EngineError::Translate(other),
        },
    )?;
    for line in &delta.log {
        throttled.log(line.clone());
    }
    Ok(delta.dir)
}

fn delta_cache_valid(dir: &Path, role: TranslateRole, pins: &Pins) -> bool {
    let manifest = dir.join(format!("{}.manifest.json", role.name()));
    let pairs = dir.join(format!("{}.cdhash-pairs", role.name()));
    let trust_name = format!("{}.trustcache", role.name());
    let trust_path = dir.join(&trust_name);
    if !manifest.is_file() || !pairs.is_file() || !trust_path.is_file() {
        return false;
    }
    let Ok(trust_bytes) = fs::read(&trust_path) else {
        return false;
    };
    if pins.check(&trust_name, &trust_bytes).is_err() {
        return false;
    }
    if role == TranslateRole::SystemCryptex {
        let Ok(list_bytes) = fs::read(dir.join(CACHE_LIST_NAME)) else {
            return false;
        };
        if pins.check(CACHE_LIST_NAME, &list_bytes).is_err() {
            return false;
        }
    }
    true
}

fn read_pairs(dir: &Path, role: TranslateRole) -> Result<Vec<CdhashPair>> {
    let path = dir.join(format!("{}.cdhash-pairs", role.name()));
    let text = fs::read_to_string(&path).map_err(|e| EngineError::io_path(&path, e))?;
    Ok(switch_translate::parse_pairs(&text)?)
}

fn build_pins(build: &Build) -> Pins {
    let map = build
        .record
        .derived
        .pretranslated
        .iter()
        .map(|(k, v)| (k.clone(), v.to_string()))
        .collect();
    Pins::from_map(map)
}

struct RoleTrustCaches {
    os: Vec<Vec<u8>>,
    app: Vec<Vec<u8>>,
    system: Vec<Vec<u8>>,
}

fn decode_trust_caches(build: &Build, members: &PreparedMembers) -> Result<RoleTrustCaches> {
    let im4p = members
        .im4p
        .as_ref()
        .ok_or_else(|| EngineError::Config("IM4P trust caches are required for pretranslation".into()))?;
    let static_tc = switch_img4::member_payload(&im4p.static_trust_cache, build.member(CatalogRole::StaticTrustCache))?;
    let system_tc = switch_img4::member_payload(
        &im4p.system_cryptex_trust_cache,
        build.member(CatalogRole::SystemCryptexTrustCache),
    )?;
    let app_tc = switch_img4::member_payload(
        &im4p.app_cryptex_trust_cache,
        build.member(CatalogRole::AppCryptexTrustCache),
    )?;
    Ok(RoleTrustCaches {
        os: vec![static_tc.clone()],
        app: vec![app_tc],
        system: vec![static_tc, system_tc],
    })
}

fn load_edits(
    build: &Build,
    local: &LocalInputs,
    boot_tar: Option<&Path>,
) -> Result<BTreeMap<String, Vec<edits::Edit>>> {
    if let Some(path) = &local.pretranslate_edits {
        let bytes = fs::read(path).map_err(|e| EngineError::io_path(path, e))?;
        return Ok(edits::parse(&bytes)?);
    }
    if let Some(tar_path) = boot_tar
        && let Some(bytes) = crate::boot::read_pretranslated_edits_from_boot_tar(tar_path)?
    {
        return Ok(edits::parse(&bytes)?);
    }
    if let Some(dir) = &local.assets_dir {
        let candidate = dir.join(format!("edits_{}.json", build.build()));
        if candidate.is_file() {
            let bytes = fs::read(&candidate).map_err(|e| EngineError::io_path(&candidate, e))?;
            return Ok(edits::parse(&bytes)?);
        }
    }
    Ok(BTreeMap::new())
}
