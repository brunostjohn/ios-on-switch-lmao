// SPDX-License-Identifier: GPL-3.0-or-later
//! Writes a plan in an order that never leaves a mountable half-written container: the old container is invalidated
//! first, and block 0 lands last. Nothing written is ever read back, and a rerun from phase B writes the same bytes
//! to the same blocks, so it finishes an interrupted run exactly.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use switch_apfs_format::BLOCK_SIZE;
use switch_apfs_format::io::{BlockSource, BlockTarget};

use crate::WriteError;
use crate::content::Window;
use crate::place::NewContent;
use crate::plan::Plan;

const BS: u64 = BLOCK_SIZE as u64;
/// 8 MiB requests: large enough that the target sees sequential writes, small enough to keep buffers cheap.
const REQUEST_BLOCKS: u64 = 2048;
const PIPELINE_DEPTH: usize = 3;
const POOL_BUFFERS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// B: block 0 zeroed and flushed, then the descriptor areas zeroed.
    Invalidate,
    /// C: the source's blocks, the copied extents a second time, and new file data.
    Data,
    /// D: every volume's objects, the container object map, the space manager's blocks.
    Metadata,
    /// E, first half: the checkpoint's ephemeral objects, map and superblock.
    Checkpoint,
    /// E, last: block 0.
    BlockZero,
}

pub const PHASES: [Phase; 5] = [
    Phase::Invalidate,
    Phase::Data,
    Phase::Metadata,
    Phase::Checkpoint,
    Phase::BlockZero,
];

#[derive(Clone, Copy, Debug)]
pub struct PhaseStats {
    pub phase: Phase,
    pub writes: u64,
    pub bytes: u64,
    pub elapsed: Duration,
}

impl PhaseStats {
    pub fn mb_per_s(&self) -> f64 {
        self.bytes as f64 / 1e6 / self.elapsed.as_secs_f64().max(1e-9)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteProgress {
    pub phase: Phase,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), WriteError> {
    if is_cancelled(cancel) {
        return Err(WriteError::Cancelled);
    }
    Ok(())
}

fn planned_total_bytes(plan: &Plan, last: Phase) -> u64 {
    let mut blocks = 0u64;
    for phase in PHASES.into_iter().filter(|&p| p <= last) {
        blocks = blocks.saturating_add(match phase {
            Phase::Invalidate => {
                let mut n = 1u64;
                for range in &plan.invalidate {
                    let start = range.start.max(1);
                    n = n.saturating_add(range.end.saturating_sub(start));
                }
                n
            }
            Phase::Data => {
                let copy = plan.copy.count_set(0..plan.copy.len());
                let reloc: u64 = plan.relocations.iter().map(|r| r.blocks).sum();
                let new_data: u64 = plan.new_data.iter().map(|d| d.blocks).sum();
                copy.saturating_add(reloc).saturating_add(new_data)
            }
            Phase::Metadata => plan.metadata.len() as u64,
            Phase::Checkpoint => plan.checkpoint.ephemeral.len() as u64 + 2,
            Phase::BlockZero => 1,
        });
    }
    blocks.saturating_mul(BS)
}

pub fn write(src: &dyn BlockSource, target: &mut dyn BlockTarget, plan: &Plan) -> Result<Vec<PhaseStats>, WriteError> {
    write_until(src, target, plan, Phase::BlockZero)
}

/// Writes up to and including `last`.
pub fn write_until(
    src: &dyn BlockSource,
    target: &mut dyn BlockTarget,
    plan: &Plan,
    last: Phase,
) -> Result<Vec<PhaseStats>, WriteError> {
    let mut stats = Vec::new();
    let mut out = Counted::new(target, 0, None, None);
    for phase in PHASES.into_iter().filter(|&p| p <= last) {
        let started = Instant::now();
        let (writes, bytes) = (out.writes, out.bytes);
        out.phase = phase;
        match phase {
            Phase::Invalidate => invalidate(&mut out, plan, None)?,
            Phase::Data => data(src, &mut out, plan)?,
            Phase::Metadata => metadata(&mut out, plan, None)?,
            Phase::Checkpoint => checkpoint(&mut out, plan, None)?,
            Phase::BlockZero => out.write_blocks(0, &plan.checkpoint.superblock[..])?,
        }
        out.target.flush()?;
        stats.push(PhaseStats {
            phase,
            writes: out.writes - writes,
            bytes: out.bytes - bytes,
            elapsed: started.elapsed(),
        });
    }
    Ok(stats)
}

pub fn write_with_progress(
    src: &(dyn BlockSource + Sync),
    target: &mut dyn BlockTarget,
    plan: &Plan,
    cancel: Option<&AtomicBool>,
    on_progress: impl Fn(WriteProgress) + Sync,
) -> Result<Vec<PhaseStats>, WriteError> {
    write_until_with_progress(src, target, plan, Phase::BlockZero, cancel, on_progress)
}

/// Writes up to and including `last`, pipelining `Phase::Data` reads and writes and reporting monotonic byte progress.
pub fn write_until_with_progress(
    src: &(dyn BlockSource + Sync),
    target: &mut dyn BlockTarget,
    plan: &Plan,
    last: Phase,
    cancel: Option<&AtomicBool>,
    on_progress: impl Fn(WriteProgress) + Sync,
) -> Result<Vec<PhaseStats>, WriteError> {
    check_cancel(cancel)?;
    let total_bytes = planned_total_bytes(plan, last);
    let mut stats = Vec::new();
    let mut out = Counted::new(target, total_bytes, cancel, Some(&on_progress));
    for phase in PHASES.into_iter().filter(|&p| p <= last) {
        check_cancel(cancel)?;
        let started = Instant::now();
        let (writes, bytes) = (out.writes, out.bytes);
        out.phase = phase;
        out.emit();
        let res = match phase {
            Phase::Invalidate => invalidate(&mut out, plan, cancel),
            Phase::Data => data_pipelined(src, &mut out, plan, cancel),
            Phase::Metadata => metadata(&mut out, plan, cancel),
            Phase::Checkpoint => checkpoint(&mut out, plan, cancel),
            Phase::BlockZero => out
                .write_blocks(0, &plan.checkpoint.superblock[..])
                .map_err(WriteError::from),
        };
        if out.cancelled {
            return Err(WriteError::Cancelled);
        }
        res?;
        out.target.flush()?;
        out.emit();
        stats.push(PhaseStats {
            phase,
            writes: out.writes - writes,
            bytes: out.bytes - bytes,
            elapsed: started.elapsed(),
        });
    }
    Ok(stats)
}

fn metadata(out: &mut Counted<'_>, plan: &Plan, cancel: Option<&AtomicBool>) -> Result<(), WriteError> {
    let mut batch = Batch::new(REQUEST_BLOCKS);
    for (paddr, block) in &plan.metadata {
        check_cancel(cancel)?;
        batch.put(out, *paddr, &block[..])?;
    }
    batch.finish(out)?;
    Ok(())
}

fn checkpoint(out: &mut Counted<'_>, plan: &Plan, cancel: Option<&AtomicBool>) -> Result<(), WriteError> {
    let cp = &plan.checkpoint;
    let mut batch = Batch::new(REQUEST_BLOCKS);
    for (paddr, block) in &cp.ephemeral {
        check_cancel(cancel)?;
        batch.put(out, *paddr, &block[..])?;
    }
    check_cancel(cancel)?;
    batch.put(out, cp.map.0, &cp.map.1[..])?;
    batch.put(out, cp.superblock_paddr, &cp.superblock[..])?;
    batch.finish(out)?;
    Ok(())
}

fn invalidate(out: &mut Counted<'_>, plan: &Plan, cancel: Option<&AtomicBool>) -> Result<(), WriteError> {
    let zeros = vec![0u8; REQUEST_BLOCKS as usize * BLOCK_SIZE];
    // Block 0 reaches the medium before any area is zeroed, so no cut leaves an older container's block 0 naming a
    // half-zeroed descriptor area that would mount from an older checkpoint.
    check_cancel(cancel)?;
    out.write_blocks(0, &zeros[..BLOCK_SIZE])?;
    out.flush()?;
    for range in &plan.invalidate {
        let mut at = range.start.max(1);
        while at < range.end {
            check_cancel(cancel)?;
            let n = (range.end - at).min(REQUEST_BLOCKS);
            out.write_blocks(at, &zeros[..(n * BS) as usize])?;
            at += n;
        }
    }
    Ok(())
}

/// One pass through the source in block order: each run of kept blocks goes to its own block number, and the part
/// of it a new volume also holds goes again to that volume's blocks from the same buffer. New file data follows.
fn data(src: &dyn BlockSource, out: &mut Counted<'_>, plan: &Plan) -> Result<(), WriteError> {
    let mut buffer = vec![0u8; (REQUEST_BLOCKS * BS) as usize];
    let mut moved = Batch::new(REQUEST_BLOCKS);
    let relocations = &plan.relocations;
    let mut next = 0usize;
    for run in plan.copy.set_runs() {
        let mut at = run.start;
        while at < run.end {
            let count = (run.end - at).min(REQUEST_BLOCKS);
            let bytes = &mut buffer[..(count * BS) as usize];
            src.read_blocks(at, bytes)?;
            out.write_blocks(at, bytes)?;
            let end = at + count;
            while next < relocations.len() && relocations[next].src + relocations[next].blocks <= at {
                next += 1;
            }
            let mut r = next;
            while r < relocations.len() && relocations[r].src < end {
                let rel = relocations[r];
                let from = rel.src.max(at);
                let to = (rel.src + rel.blocks).min(end);
                let slice = &bytes[((from - at) * BS) as usize..((to - at) * BS) as usize];
                moved.put(out, rel.dst + (from - rel.src), slice)?;
                r += 1;
            }
            at = end;
        }
    }
    moved.finish(out)?;
    write_new_data(out, plan, None)
}

struct DataChunk {
    at: u64,
    len: usize,
    buf: Vec<u8>,
}

enum ReadMsg {
    Chunk(DataChunk),
    Io(io::Error),
    Cancelled,
}

fn data_pipelined(
    src: &(dyn BlockSource + Sync),
    out: &mut Counted<'_>,
    plan: &Plan,
    cancel: Option<&AtomicBool>,
) -> Result<(), WriteError> {
    let buf_blocks = plan
        .copy
        .set_runs()
        .map(|r| r.end - r.start)
        .max()
        .unwrap_or(0)
        .min(REQUEST_BLOCKS);

    if buf_blocks > 0 {
        let stop = AtomicBool::new(false);
        let stop_ref = &stop;
        let copy = &plan.copy;
        let res: Result<(), WriteError> = std::thread::scope(|s| {
            let (full_tx, full_rx) = mpsc::sync_channel::<ReadMsg>(PIPELINE_DEPTH);
            let (free_tx, free_rx) = mpsc::sync_channel::<Vec<u8>>(POOL_BUFFERS);
            for _ in 0..POOL_BUFFERS {
                free_tx
                    .send(vec![0u8; (buf_blocks * BS) as usize])
                    .expect("recycle pool capacity matches POOL_BUFFERS");
            }
            struct StopOnDrop<'a>(&'a AtomicBool);
            impl Drop for StopOnDrop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _stop_guard = StopOnDrop(stop_ref);

            let producer = s.spawn(move || {
                'runs: for run in copy.set_runs() {
                    let mut at = run.start;
                    while at < run.end {
                        if stop_ref.load(Ordering::Acquire) {
                            break 'runs;
                        }
                        if is_cancelled(cancel) {
                            let _ = full_tx.send(ReadMsg::Cancelled);
                            break 'runs;
                        }
                        let Ok(mut buf) = free_rx.recv() else {
                            break 'runs;
                        };
                        if stop_ref.load(Ordering::Acquire) {
                            break 'runs;
                        }
                        if is_cancelled(cancel) {
                            let _ = full_tx.send(ReadMsg::Cancelled);
                            break 'runs;
                        }
                        let count = (run.end - at).min(REQUEST_BLOCKS);
                        let len = (count * BS) as usize;
                        match src.read_blocks(at, &mut buf[..len]) {
                            Ok(()) => {
                                if full_tx.send(ReadMsg::Chunk(DataChunk { at, len, buf })).is_err() {
                                    break 'runs;
                                }
                            }
                            Err(e) => {
                                let _ = full_tx.send(ReadMsg::Io(e));
                                break 'runs;
                            }
                        }
                        at += count;
                    }
                }
                drop(full_tx);
                drop(free_rx);
            });

            let consume_res = consume_chunks(&full_rx, &free_tx, out, plan, cancel);

            // Consumer-first teardown: unblock producer on either channel before joining.
            stop_ref.store(true, Ordering::Release);
            drop(full_rx);
            drop(free_tx);
            if let Err(payload) = producer.join() {
                std::panic::resume_unwind(payload);
            }
            consume_res
        });
        if out.cancelled {
            return Err(WriteError::Cancelled);
        }
        res?;
    }

    write_new_data(out, plan, cancel)
}

fn consume_chunks(
    full_rx: &mpsc::Receiver<ReadMsg>,
    free_tx: &mpsc::SyncSender<Vec<u8>>,
    out: &mut Counted<'_>,
    plan: &Plan,
    cancel: Option<&AtomicBool>,
) -> Result<(), WriteError> {
    let mut moved = Batch::new(REQUEST_BLOCKS);
    let relocations = &plan.relocations;
    let mut next = 0usize;
    for msg in full_rx {
        check_cancel(cancel)?;
        let chunk = match msg {
            ReadMsg::Chunk(chunk) => chunk,
            ReadMsg::Io(e) => return Err(WriteError::Io(e)),
            ReadMsg::Cancelled => return Err(WriteError::Cancelled),
        };
        let bytes = &chunk.buf[..chunk.len];
        out.write_blocks(chunk.at, bytes)?;
        let count = (chunk.len / BLOCK_SIZE) as u64;
        let end = chunk.at + count;
        while next < relocations.len() && relocations[next].src + relocations[next].blocks <= chunk.at {
            next += 1;
        }
        let mut r = next;
        while r < relocations.len() && relocations[r].src < end {
            let rel = relocations[r];
            let from = rel.src.max(chunk.at);
            let to = (rel.src + rel.blocks).min(end);
            let slice = &bytes[((from - chunk.at) * BS) as usize..((to - chunk.at) * BS) as usize];
            moved.put(out, rel.dst + (from - rel.src), slice)?;
            r += 1;
        }
        let _ = free_tx.send(chunk.buf);
    }
    check_cancel(cancel)?;
    moved.finish(out)?;
    Ok(())
}

fn write_new_data(out: &mut Counted<'_>, plan: &Plan, cancel: Option<&AtomicBool>) -> Result<(), WriteError> {
    let mut batch = Batch::new(REQUEST_BLOCKS);
    for d in &plan.new_data {
        check_cancel(cancel)?;
        match &d.content {
            NewContent::Bytes { bytes, offset } => {
                let mut block = 0;
                while block < d.blocks {
                    check_cancel(cancel)?;
                    let n = (d.blocks - block).min(REQUEST_BLOCKS);
                    let start = (offset + (block * BS) as usize).min(bytes.len());
                    let end = (start + (n * BS) as usize).min(bytes.len());
                    let mut chunk = bytes[start..end].to_vec();
                    chunk.resize((n * BS) as usize, 0);
                    batch.put(out, d.dst + block, &chunk)?;
                    block += n;
                }
            }
            NewContent::Fill(fill) => {
                batch.finish(out)?;
                if out.cancelled {
                    return Err(WriteError::Cancelled);
                }
                check_cancel(cancel)?;
                let mut window = Window::new(out, d.dst, d.blocks);
                let fill_res = fill.fill(&mut window);
                let unwritten = window.unwritten();
                drop(window);
                if out.cancelled {
                    return Err(WriteError::Cancelled);
                }
                fill_res?;
                if unwritten > 0 {
                    return Err(WriteError::Refused(format!(
                        "a fill left {unwritten} of the {} blocks at {} unwritten",
                        d.blocks, d.dst
                    )));
                }
            }
        }
    }
    batch.finish(out)?;
    if out.cancelled {
        return Err(WriteError::Cancelled);
    }
    Ok(())
}

/// Counts what reaches the target and emits live progress when configured.
struct Counted<'a> {
    target: &'a mut dyn BlockTarget,
    writes: u64,
    bytes: u64,
    phase: Phase,
    total_bytes: u64,
    cancel: Option<&'a AtomicBool>,
    cancelled: bool,
    on_progress: Option<&'a (dyn Fn(WriteProgress) + Sync)>,
}

impl<'a> Counted<'a> {
    fn new(
        target: &'a mut dyn BlockTarget,
        total_bytes: u64,
        cancel: Option<&'a AtomicBool>,
        on_progress: Option<&'a (dyn Fn(WriteProgress) + Sync)>,
    ) -> Self {
        Self {
            target,
            writes: 0,
            bytes: 0,
            phase: Phase::Invalidate,
            total_bytes,
            cancel,
            cancelled: false,
            on_progress,
        }
    }

    fn emit(&self) {
        if let Some(cb) = self.on_progress {
            cb(WriteProgress {
                phase: self.phase,
                done_bytes: self.bytes.min(self.total_bytes),
                total_bytes: self.total_bytes,
            });
        }
    }
}

impl BlockTarget for Counted<'_> {
    fn write_blocks(&mut self, paddr: u64, data: &[u8]) -> io::Result<()> {
        if is_cancelled(self.cancel) {
            self.cancelled = true;
            return Err(io::Error::other("cancelled"));
        }
        self.target.write_blocks(paddr, data)?;
        self.writes += 1;
        self.bytes += data.len() as u64;
        self.emit();
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.target.flush()
    }
}

/// Joins writes to consecutive blocks into one request.
struct Batch {
    start: u64,
    buf: Vec<u8>,
    max: usize,
}

impl Batch {
    fn new(blocks: u64) -> Self {
        Self {
            start: 0,
            buf: Vec::new(),
            max: (blocks * BS) as usize,
        }
    }

    fn put(&mut self, out: &mut dyn BlockTarget, paddr: u64, data: &[u8]) -> std::io::Result<()> {
        let end = self.start + (self.buf.len() / BLOCK_SIZE) as u64;
        if !self.buf.is_empty() && (paddr != end || self.buf.len() + data.len() > self.max) {
            self.finish(out)?;
        }
        if self.buf.is_empty() {
            self.start = paddr;
        }
        if data.len() >= self.max {
            return out.write_blocks(paddr, data);
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }

    fn finish(&mut self, out: &mut dyn BlockTarget) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            out.write_blocks(self.start, &self.buf)?;
            self.buf.clear();
        }
        Ok(())
    }
}
