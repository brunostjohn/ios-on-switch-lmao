// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, ScopedJoinHandle};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use sha2::{Digest, Sha256};

use switch_catalog::Member;

use crate::index::Index;
use crate::wkms::{fetch_fcs_key_pem, unwrap_member_key_with};
use crate::{Error, Result};

// Three stages can hold one batch each (reader, decode, writer) plus two cap-1 channels, so bounding both compressed
// (32 MiB) and decompressed (48 MiB) bytes per batch keeps total in-flight memory under 256 MiB.
pub(crate) const MAX_BATCH_STORED_BYTES: u64 = 32 << 20;
pub(crate) const MAX_BATCH_RAW_BYTES: u64 = 48 << 20;

const EMIT_INTERVAL: Duration = Duration::from_millis(50);
const MIN_EMIT_STEP: u64 = 64 << 10;
const MAX_EMIT_STEP: u64 = 4 << 20;
const FILE_WRITER_BUF: usize = 4 << 20;

type Batch = Vec<Vec<u8>>;

/// Decrypts `archive` into `out` and returns the bytes written, once they hash to `content_sha256`.
///
/// One thread reads the stored segments in order, rayon decrypts and decompresses each batch of them, and another
/// thread writes and hashes the output in order. `progress` gets the output bytes written so far.
pub fn decrypt<R, W, P>(archive: R, key: &[u8; 32], out: W, content_sha256: &[u8; 32], progress: P) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64) + Sync,
{
    let never = AtomicBool::new(false);
    run(archive, key, None, out, content_sha256, &never, |done, _| {
        progress(done)
    })
}

/// Like [`decrypt`], stopping cleanly when `cancel` is set and reporting monotonic `(done, total)` output bytes.
pub fn decrypt_with_progress<R, W, P>(
    archive: R,
    key: &[u8; 32],
    out: W,
    content_sha256: &[u8; 32],
    cancel: &AtomicBool,
    on_progress: P,
) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64, u64) + Send + Sync,
{
    run(archive, key, None, out, content_sha256, cancel, on_progress)
}

/// Decrypts `archive_path` into an atomic `<dest>.part` file and renames it to `dest` once verified, removing `.part`
/// on error or cancellation.
pub fn decrypt_to_file_with_progress<P>(
    archive_path: &Path,
    key: &[u8; 32],
    dest: &Path,
    content_sha256: &[u8; 32],
    cancel: &AtomicBool,
    on_progress: P,
) -> Result<u64>
where
    P: Fn(u64, u64) + Send + Sync,
{
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let archive = File::open(archive_path).map_err(Error::Read)?;
    let part_path = part_path_of(dest);
    let mut guard = PartGuard::new(&part_path);
    let part_file = File::create(&part_path).map_err(Error::Write)?;
    let mut writer = BufWriter::with_capacity(FILE_WRITER_BUF, part_file);
    let written = decrypt_with_progress(archive, key, &mut writer, content_sha256, cancel, on_progress)?;
    writer.flush().map_err(Error::Write)?;
    let part_file = writer.into_inner().map_err(|e| Error::Write(e.into_error()))?;
    part_file.sync_data().map_err(Error::Write)?;
    drop(part_file);
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    fs::rename(&part_path, dest).map_err(Error::Write)?;
    guard.disarm();
    Ok(written)
}

/// A member's archive decrypted by unwrapping its WKMS symmetric key from Apple's key server, refused before any
/// segment is read unless it decrypts to the pinned size, and at the end unless the output is the pinned content.
pub fn decrypt_member<R, W, P>(archive: R, member: &Member, out: W, progress: P) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64) + Sync,
{
    decrypt_member_with_key_fetch(archive, member, fetch_fcs_key_pem, out, progress)
}

/// Like [`decrypt_member`], stopping cleanly on `cancel` and reporting monotonic `(done, total)` bytes.
pub fn decrypt_member_with_progress<R, W, P>(
    archive: R,
    member: &Member,
    out: W,
    cancel: &AtomicBool,
    on_progress: P,
) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64, u64) + Send + Sync,
{
    decrypt_member_with_key_fetch_and_progress(archive, member, fetch_fcs_key_pem, out, cancel, on_progress)
}

/// Like [`decrypt_member`], using `fetch` to obtain the private key PEM from the archive's `fcs-key-url`.
pub fn decrypt_member_with_key_fetch<R, W, P, F>(
    mut archive: R,
    member: &Member,
    fetch: F,
    out: W,
    progress: P,
) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64) + Sync,
    F: FnMut(&str) -> Result<Vec<u8>>,
{
    let aea = member
        .aea
        .as_ref()
        .ok_or_else(|| Error::NotEncrypted(member.member.clone()))?;
    let key = unwrap_member_key_with(&mut archive, fetch)?;
    let never = AtomicBool::new(false);
    run(
        archive,
        &key,
        Some(aea.raw_size),
        out,
        &member.content_sha256.0,
        &never,
        |done, _| progress(done),
    )
}

/// Like [`decrypt_member_with_key_fetch`], stopping cleanly on `cancel` and reporting monotonic `(done, total)` bytes.
pub fn decrypt_member_with_key_fetch_and_progress<R, W, P, F>(
    mut archive: R,
    member: &Member,
    fetch: F,
    out: W,
    cancel: &AtomicBool,
    on_progress: P,
) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64, u64) + Send + Sync,
    F: FnMut(&str) -> Result<Vec<u8>>,
{
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let aea = member
        .aea
        .as_ref()
        .ok_or_else(|| Error::NotEncrypted(member.member.clone()))?;
    let key = unwrap_member_key_with(&mut archive, fetch)?;
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    run(
        archive,
        &key,
        Some(aea.raw_size),
        out,
        &member.content_sha256.0,
        cancel,
        on_progress,
    )
}

fn run<R, W, P>(
    mut archive: R,
    key: &[u8; 32],
    raw_size: Option<u64>,
    mut out: W,
    content_sha256: &[u8; 32],
    cancel: &AtomicBool,
    progress: P,
) -> Result<u64>
where
    R: Read + Seek + Send,
    W: Write + Send,
    P: Fn(u64, u64) + Sync,
{
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let index = Index::read_cancellable(&mut archive, key, cancel)?;
    if let Some(pinned) = raw_size
        && pinned != index.raw_size()
    {
        return Err(Error::RawSize {
            archive: index.raw_size(),
            pinned,
        });
    }
    let total = index.raw_size();
    let done = AtomicU64::new(0);
    let batches = batches(&index, 2 * rayon::current_num_threads());
    let (stored_tx, stored_rx) = sync_channel(1);
    let (plain_tx, plain_rx) = sync_channel(1);
    // Each stage stops when the next one hangs up, so the first error ends all three without a deadlock.
    let (read, decoded, written) = thread::scope(|scope| {
        let reader = scope.spawn(|| read_batches(&mut archive, &index, &batches, cancel, stored_tx));
        let writer = scope.spawn(|| write_batches(&mut out, plain_rx, total, &done, cancel, &progress));
        let decoded = decode_batches(&index, &batches, cancel, stored_rx, plain_tx);
        (join(reader), decoded, join(writer))
    });
    read?;
    decoded?;
    let (written, digest) = written?;
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    if written != total {
        return Err(Error::Length {
            got: written,
            expected: total,
        });
    }
    if digest != *content_sha256 {
        return Err(Error::Content {
            got: hex::encode(digest),
            expected: hex::encode(content_sha256),
        });
    }
    Ok(written)
}

pub(crate) fn batches(index: &Index, most: usize) -> Vec<Range<usize>> {
    let most = most.max(1);
    let mut batches = Vec::new();
    let (mut start, mut stored_bytes, mut raw_bytes) = (0, 0u64, 0u64);
    for (i, segment) in index.segments().iter().enumerate() {
        let next_stored = stored_bytes + u64::from(segment.stored_len);
        let next_raw = raw_bytes + u64::from(segment.raw_len);
        if i > start && (i - start == most || next_stored > MAX_BATCH_STORED_BYTES || next_raw > MAX_BATCH_RAW_BYTES) {
            batches.push(start..i);
            (start, stored_bytes, raw_bytes) = (i, 0, 0);
        }
        stored_bytes += u64::from(segment.stored_len);
        raw_bytes += u64::from(segment.raw_len);
    }
    if start < index.segments().len() {
        batches.push(start..index.segments().len());
    }
    batches
}

fn read_batches<R: Read + Seek>(
    archive: &mut R,
    index: &Index,
    batches: &[Range<usize>],
    cancel: &AtomicBool,
    tx: SyncSender<Batch>,
) -> Result<()> {
    let mut position = None;
    for range in batches {
        let mut batch = Vec::with_capacity(range.len());
        for segment in &index.segments()[range.clone()] {
            if cancel.load(Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            if position != Some(segment.offset) {
                archive.seek(SeekFrom::Start(segment.offset)).map_err(Error::Read)?;
            }
            let mut stored = vec![0u8; segment.stored_len as usize];
            archive.read_exact(&mut stored).map_err(Error::Read)?;
            position = Some(segment.offset + u64::from(segment.stored_len));
            batch.push(stored);
        }
        if tx.send(batch).is_err() {
            return Ok(());
        }
    }
    index.verify_padding_cancellable(archive, cancel)
}

fn decode_batches(
    index: &Index,
    batches: &[Range<usize>],
    cancel: &AtomicBool,
    rx: Receiver<Batch>,
    tx: SyncSender<Batch>,
) -> Result<()> {
    for (range, stored) in batches.iter().zip(rx) {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        let plain: Vec<Result<Vec<u8>>> = index.segments()[range.clone()]
            .par_iter()
            .zip(stored)
            .map(|(segment, stored)| {
                if cancel.load(Ordering::Acquire) {
                    return Err(Error::Cancelled);
                }
                index.decode(segment, stored)
            })
            .collect();
        let plain = plain.into_iter().collect::<Result<Vec<Vec<u8>>>>()?;
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        if tx.send(plain).is_err() {
            break;
        }
    }
    Ok(())
}

fn write_batches<W: Write>(
    out: &mut W,
    rx: Receiver<Batch>,
    total: u64,
    done: &AtomicU64,
    cancel: &AtomicBool,
    progress: &impl Fn(u64, u64),
) -> Result<(u64, [u8; 32])> {
    let mut hash = Sha256::new();
    let step = (total / 32).clamp(MIN_EMIT_STEP, MAX_EMIT_STEP);
    let mut last_emitted = 0u64;
    let mut last_emit_at = Instant::now();
    progress(0, total);
    for batch in rx {
        for plain in batch {
            if cancel.load(Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            out.write_all(&plain).map_err(Error::Write)?;
            hash.update(&plain);
            let written = done
                .fetch_add(plain.len() as u64, Ordering::Relaxed)
                .saturating_add(plain.len() as u64);
            let shown = written.min(total);
            if shown > last_emitted
                && (shown >= last_emitted.saturating_add(step) || last_emit_at.elapsed() >= EMIT_INTERVAL)
            {
                last_emitted = shown;
                last_emit_at = Instant::now();
                progress(shown, total);
            }
        }
    }
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    out.flush().map_err(Error::Write)?;
    let written = done.load(Ordering::Relaxed);
    let final_shown = written.min(total);
    if final_shown > last_emitted {
        progress(final_shown, total);
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&hash.finalize());
    Ok((written, digest))
}

fn part_path_of(dest: &Path) -> PathBuf {
    let mut path = dest.as_os_str().to_owned();
    path.push(".part");
    PathBuf::from(path)
}

struct PartGuard<'a> {
    path: &'a Path,
    active: bool,
}

impl<'a> PartGuard<'a> {
    fn new(path: &'a Path) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for PartGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_file(self.path);
        }
    }
}

fn join<T>(handle: ScopedJoinHandle<'_, T>) -> T {
    handle.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}
