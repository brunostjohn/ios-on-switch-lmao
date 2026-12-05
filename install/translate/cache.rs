// SPDX-License-Identifier: GPL-3.0-or-later
//! The SystemOS cryptex's dyld shared caches, the main one and DriverKit's: each planned, then every file translated
//! with its plan, the prebuilt loaders' cdhashes of on-disk binaries replaced, and re-signed (`arm64e dsc-apply`).

use std::ffi::c_char;
use std::sync::atomic::AtomicBool;
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use rayon::prelude::*;
use sha2::{Digest, Sha256};
use switch_trustcache::Entry as TrustEntry;

use crate::buffer::{AnonBuffer, Buffer};
use crate::ffi::{self, CDHASH, CdhashPair};
use crate::manifest::Entry;
use crate::mmap::Mapped;
use crate::output::Output;
use crate::progress::{ParItemProgress, TranslateProgress, TranslateStage, check_cancel, is_cancelled};
use crate::role::Role;
use crate::trust::Categories;
use crate::volume::{Backing, Source, Volume};
use crate::{Error, plan};

/// Each cache directory and the infix its plan's name takes after the role's.
pub const CACHES: [(&str, &str); 2] = [
    ("/System/Library/Caches/com.apple.dyld", ""),
    ("/System/DriverKit/System/Library/dyld", ".driverkit"),
];
const MAIN: &str = "dyld_shared_cache_arm64e";
const SUBCACHES: usize = 0x188;
const SUBCACHE_ENTRY: usize = 56;
const CODE_DIRECTORY: [u8; 4] = [0xfa, 0xde, 0x0c, 0x02];
const BUDGET_ENV_VAR: &str = "SWITCH_INSTALLER_MEM_BUDGET_MIB";
const MIB: u64 = 1 << 20;
const ENV_BUDGET_MIN_MIB: u64 = 128;
const ENV_BUDGET_MAX_MIB: u64 = 8 * 1024;
const AUTO_BUDGET_MIN_BYTES: u64 = 512 * MIB;
const AUTO_BUDGET_MAX_BYTES: u64 = 2048 * MIB;
const FALLBACK_BUDGET_BYTES: u64 = 512 * MIB;

pub(crate) fn compute_apply_budget(env_val: Option<&str>, phys_ram_bytes: Option<u64>) -> usize {
    let bytes = if let Some(mib) = env_val.and_then(|s| s.trim().parse::<u64>().ok()) {
        mib.clamp(ENV_BUDGET_MIN_MIB, ENV_BUDGET_MAX_MIB).saturating_mul(MIB)
    } else if let Some(ram) = phys_ram_bytes.filter(|&b| b > 0) {
        (ram / 4).clamp(AUTO_BUDGET_MIN_BYTES, AUTO_BUDGET_MAX_BYTES)
    } else {
        FALLBACK_BUDGET_BYTES
    };
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

pub(crate) fn apply_budget_bytes() -> usize {
    let env_val = std::env::var(BUDGET_ENV_VAR).ok();
    compute_apply_budget(env_val.as_deref(), host_physical_ram_bytes())
}

#[cfg(target_os = "macos")]
pub(crate) fn host_physical_ram_bytes() -> Option<u64> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;

    let mut memsize: u64 = 0;
    let mut len = size_of::<u64>();
    // SAFETY: `hw.memsize` writes a `u64` into `memsize` bounded by `len`.
    let rc = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut memsize).cast::<c_void>(),
            &raw mut len,
            ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len == size_of::<u64>() && memsize > 0).then_some(memsize)
}

#[cfg(target_os = "linux")]
pub(crate) fn host_physical_ram_bytes() -> Option<u64> {
    // SAFETY: `sysconf` with `_SC_PHYS_PAGES` and `_SC_PAGESIZE` has no preconditions.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let pages = u64::try_from(pages).ok().filter(|&v| v > 0)?;
    let page_size = u64::try_from(page_size).ok().filter(|&v| v > 0)?;
    pages.checked_mul(page_size)
}

#[cfg(windows)]
pub(crate) fn host_physical_ram_bytes() -> Option<u64> {
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: `MEMORYSTATUSEX` is a plain C struct; setting `dwLength` satisfies `GlobalMemoryStatusEx`.
    let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
    (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn host_physical_ram_bytes() -> Option<u64> {
    None
}

#[derive(Default)]
pub struct Caches {
    /// Every cache file's cdhash after translation, in order: `a64x-cache-pretranslated.bin`.
    pub listed: Vec<[u8; CDHASH]>,
    pub trust: Vec<TrustEntry>,
    pub manifest: Vec<Entry>,
    /// Each plan's report, for the log.
    pub logs: Vec<String>,
}

pub struct Job<'a> {
    pub volume: &'a Volume<'a>,
    pub src: Source<'a>,
    pub backing: Option<Backing<'a>>,
    pub role: Role,
    /// Sorted by old cdhash.
    pub pairs: &'a [CdhashPair],
    pub apple: &'a Categories,
    pub out: &'a Output,
    pub cancel: Option<&'a AtomicBool>,
    pub on_progress: &'a (dyn Fn(TranslateProgress) + Sync),
}

pub fn translate(job: &Job) -> Result<Caches, Error> {
    let mut caches = Caches::default();
    for (idx, (dir, infix)) in CACHES.into_iter().enumerate() {
        check_cancel(job.cancel)?;
        if job.volume.file(&format!("{dir}/{MAIN}"))?.is_some() {
            translate_dir(job, idx, dir, infix, &mut caches)?;
        }
    }
    Ok(caches)
}

fn cache_item_label(infix: &str, suffix: &str) -> String {
    let scope = infix.trim_start_matches('.');
    if scope.is_empty() {
        format!("{MAIN}{suffix}")
    } else {
        format!("{scope}/{MAIN}{suffix}")
    }
}

fn translate_dir(job: &Job, dir_idx: usize, dir: &str, infix: &str, caches: &mut Caches) -> Result<(), Error> {
    let started = Instant::now();
    let (src, backing, sealed, cancel) = (job.src, job.backing, job.volume.sealed, job.cancel);
    check_cancel(cancel)?;
    let main_label = cache_item_label(infix, "");
    (job.on_progress)(TranslateProgress {
        role: job.role,
        stage: TranslateStage::CacheMap,
        done: 0,
        total: None,
        detail: main_label.clone(),
    });
    // Declared before `main` and `files` so every mapping unmaps and deletes its temp file before `.cache-tmp` drops.
    let temp = job.out.temp_dir(&format!(".cache-tmp-{dir_idx}"))?;
    let main = job
        .volume
        .file(&format!("{dir}/{MAIN}"))?
        .ok_or_else(|| Error::Refused(format!("{dir}: no {MAIN}")))?
        .map_contents(src, backing, sealed, temp.path(), "0")?;
    let mut found = Vec::new();
    for suffix in subcache_suffixes(&main).map_err(|e| e.at(dir))? {
        check_cancel(cancel)?;
        if let Some(f) = job.volume.file(&format!("{dir}/{MAIN}{suffix}"))? {
            found.push((suffix, f));
        }
    }
    let total = found.len();
    let map_progress = ParItemProgress::new(job.role, TranslateStage::CacheMap, 1 + total as u64, job.on_progress);
    map_progress.record(&main_label);
    let (compressed, plain): (Vec<_>, Vec<_>) =
        found.into_iter().enumerate().partition(|(_, (_, f))| f.is_compressed());
    let plain_mapped = plain
        .into_par_iter()
        .map(|(i, (suffix, f))| {
            check_cancel(cancel)?;
            let tag = (i + 1).to_string();
            let mapped = f.map_contents(src, backing, sealed, temp.path(), &tag)?;
            map_progress.record(&cache_item_label(infix, &suffix));
            Ok((i, suffix, mapped))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    // Decompress large compressed subcaches one at a time so their transient heap buffers never overlap.
    let mut ordered: Vec<Option<(String, Mapped)>> = (0..total).map(|_| None).collect();
    for (i, suffix, mapped) in plain_mapped {
        ordered[i] = Some((suffix, mapped));
    }
    for (i, (suffix, f)) in compressed {
        check_cancel(cancel)?;
        let tag = (i + 1).to_string();
        let mapped = f.map_contents(src, backing, sealed, temp.path(), &tag)?;
        map_progress.record(&cache_item_label(infix, &suffix));
        ordered[i] = Some((suffix, mapped));
    }
    let mut files: Vec<(String, Mapped)> = Vec::with_capacity(1 + total);
    files.push((String::new(), main));
    for slot in ordered {
        files.push(slot.expect("every subcache slot filled"));
    }
    let size: usize = files.iter().map(|(_, b)| b.len()).sum();
    caches.logs.push(format!(
        "{dir}: {} files, {size} bytes, mapped in {:.1?}",
        files.len(),
        started.elapsed()
    ));

    check_cancel(cancel)?;
    let started = Instant::now();
    (job.on_progress)(TranslateProgress {
        role: job.role,
        stage: TranslateStage::CachePlan,
        done: 0,
        total: Some(1),
        detail: main_label.clone(),
    });
    let views: Vec<(&str, &[u8])> = files.iter().map(|(s, b)| (s.as_str(), &b[..])).collect();
    let plan = plan::make(dir, &views)?;
    drop(views);
    check_cancel(cancel)?;
    job.out
        .write(&format!("{}{infix}.a64xplan", job.role.name()), &plan.bytes)?;
    (job.on_progress)(TranslateProgress {
        role: job.role,
        stage: TranslateStage::CachePlan,
        done: 1,
        total: Some(1),
        detail: main_label.clone(),
    });
    caches.logs.push(plan.log);
    caches.logs.push(format!("{dir}: planned in {:.1?}", started.elapsed()));
    let plan = Buffer::from_vec(plan.bytes);
    let started = Instant::now();

    check_cancel(cancel)?;
    files.retain(|(suffix, _)| !suffix.ends_with(".symbols") && !suffix.ends_with(".atlas"));
    for (_, mapped) in &files {
        mapped.advise_dontneed();
    }
    let apply_progress = ParItemProgress::new(
        job.role,
        TranslateStage::CacheApply,
        files.len() as u64,
        job.on_progress,
    );
    apply_progress.emit_initial(&main_label);
    let (pairs, out) = (job.pairs, job.out);
    let budget = Budget::new(apply_budget_bytes());
    let applied = files
        .into_par_iter()
        .map(|(suffix, bytes)| {
            let res = apply(
                pairs,
                out,
                &budget,
                cancel,
                &format!("{dir}/{MAIN}{suffix}"),
                &plan,
                &bytes,
            )?;
            apply_progress.record(&cache_item_label(infix, &suffix));
            Ok(res)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    check_cancel(cancel)?;
    for (cdhash, changed) in applied {
        caches.listed.push(cdhash);
        if let Some((entry, original)) = changed {
            let (flags, category) = job.apple.get(&original).copied().unwrap_or((0, 0));
            caches.trust.push(TrustEntry {
                cdhash,
                flags,
                category,
            });
            caches.manifest.push(entry);
        }
    }
    caches.logs.push(format!("{dir}: applied in {:.1?}", started.elapsed()));
    Ok(())
}

type Applied = ([u8; CDHASH], Option<(Entry, [u8; CDHASH])>);

struct Budget {
    limit: usize,
    in_flight: Mutex<usize>,
    ready: Condvar,
}

struct Permit<'a> {
    budget: &'a Budget,
    bytes: usize,
}

impl Budget {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            in_flight: Mutex::new(0),
            ready: Condvar::new(),
        }
    }

    fn acquire(&self, bytes: usize, cancel: Option<&AtomicBool>) -> Result<Permit<'_>, Error> {
        check_cancel(cancel)?;
        let mut used = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        while *used > 0 && used.saturating_add(bytes) > self.limit {
            if is_cancelled(cancel) {
                return Err(Error::Cancelled);
            }
            used = self.ready.wait(used).unwrap_or_else(|p| p.into_inner());
        }
        check_cancel(cancel)?;
        *used = used.saturating_add(bytes);
        Ok(Permit { budget: self, bytes })
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut used = self.budget.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        *used = used.saturating_sub(self.bytes);
        self.budget.ready.notify_all();
    }
}

fn apply(
    pairs: &[CdhashPair],
    out_dir: &Output,
    budget: &Budget,
    cancel: Option<&AtomicBool>,
    path: &str,
    plan: &[u8],
    input: &Mapped,
) -> Result<Applied, Error> {
    check_cancel(cancel)?;
    input.advise_sequential();
    let permit = budget.acquire(input.len(), cancel)?;
    check_cancel(cancel)?;
    let mut out = AnonBuffer::zeroed(input.len())?;
    let mut cdhash = [0u8; CDHASH];
    let mut err = [0 as c_char; ffi::ERR_LEN];
    // SAFETY: each buffer is as long as its length, `cdhash` holds CDHASH bytes and `err` ERR_LEN.
    let rc = unsafe {
        ffi::switch_translate_dsc(
            plan.as_ptr(),
            plan.len(),
            input.as_ptr(),
            input.len(),
            pairs.as_ptr(),
            pairs.len(),
            out.as_mut_ptr(),
            cdhash.as_mut_ptr(),
            err.as_mut_ptr(),
        )
    };
    if rc != 0 {
        return Err(Error::Translate {
            path: path.to_owned(),
            message: ffi::message(&err),
        });
    }
    if out[..] == input[..] {
        return Ok((cdhash, None));
    }
    check_cancel(cancel)?;
    out_dir.write(&format!("files{path}"), &out)?;
    let sha256_out = hex::encode(Sha256::digest(&out[..]));
    drop(out);
    drop(permit);
    let entry = Entry {
        path: path.to_owned(),
        sha256_in: hex::encode(Sha256::digest(&input[..])),
        sha256_out,
        cdhash: vec![hex::encode(cdhash)],
    };
    Ok((cdhash, Some((entry, original_cdhash(input).map_err(|e| e.at(path))?))))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The suffixes of the subcaches the main cache file names (`dyld_subcache_entry`: suffix at 24, 32 bytes).
fn subcache_suffixes(main: &[u8]) -> Result<Vec<String>, Error> {
    let bad = || Error::Refused("the main cache file's subcache table is cut short".into());
    let (off, count) = (
        u32_at(main, SUBCACHES).ok_or_else(bad)?,
        u32_at(main, SUBCACHES + 4).ok_or_else(bad)?,
    );
    (0..count as usize)
        .map(|i| {
            let at = off as usize + SUBCACHE_ENTRY * i;
            let raw = main.get(at + 24..at + SUBCACHE_ENTRY).ok_or_else(bad)?;
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            String::from_utf8(raw[..end].to_vec()).map_err(|_| Error::Refused("a subcache suffix isn't UTF-8".into()))
        })
        .collect()
}

/// The cdhash of a cache file as Apple signed it: its first CodeDirectory at or after the signature.
fn original_cdhash(data: &[u8]) -> Result<[u8; CDHASH], Error> {
    let bad = || Error::Refused("no CodeDirectory in the cache file's signature".into());
    let sig = data
        .get(0x28..0x30)
        .map(|b| u64::from_le_bytes(b.try_into().expect("eight bytes")))
        .ok_or_else(bad)?;
    let from = usize::try_from(sig).map_err(|_| bad())?;
    let at = data
        .get(from..)
        .and_then(|rest| rest.windows(4).position(|w| w == CODE_DIRECTORY))
        .map(|p| from + p)
        .ok_or_else(bad)?;
    let len = data
        .get(at + 4..at + 8)
        .map(|b| u32::from_be_bytes(b.try_into().expect("four bytes")) as usize)
        .ok_or_else(bad)?;
    let cd = data.get(at..at + len).ok_or_else(bad)?;
    Ok(Sha256::digest(cd)[..CDHASH].try_into().expect("twenty bytes"))
}
