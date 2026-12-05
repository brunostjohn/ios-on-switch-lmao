// SPDX-License-Identifier: GPL-3.0-or-later
//! The commit's write order and what it refuses from a `Fill`, on hand-made plans; and how a reinstall finds the
//! descriptor areas of the container a partition held before.

use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use switch_apfs_alloc::Bitmap;
use switch_apfs_format::container::{NX_MAGIC, NxSuperblock, XP_NONCONTIGUOUS};
use switch_apfs_format::io::{BlockSource, BlockTarget};
use switch_apfs_format::object::{OBJ_PHYSICAL, ObjPhys, TYPE_NX_SUPERBLOCK};
use switch_apfs_format::{BLOCK_SIZE, put, seal};
use zerocopy::FromZeros;
use zerocopy::little_endian::{U32, U64};

use crate::WriteError;
use crate::checkpoint::Committed;
use crate::commit::{Phase, WriteProgress, write, write_until, write_until_with_progress, write_with_progress};
use crate::content::{Fill, Sequential};
use crate::place::{NewContent, NewData, Relocation};
use crate::plan::Plan;
use crate::target::{CutTarget, MemTarget, stale_descriptor_area};

fn bare_plan(invalidate: Vec<Range<u64>>, new_data: Vec<NewData>) -> Plan {
    let block = || Box::new([0u8; BLOCK_SIZE]);
    Plan {
        target_blocks: 100,
        xid: 2,
        desc_area: 10..12,
        data_area: 12..20,
        invalidate,
        copy: Bitmap::new(100),
        relocations: Vec::new(),
        new_data,
        metadata: Vec::new(),
        checkpoint: Committed {
            ephemeral: Vec::new(),
            map: (10, block()),
            superblock: block(),
            superblock_paddr: 11,
        },
        summary: Default::default(),
    }
}

#[derive(Default)]
struct Log(Vec<(&'static str, u64)>);

impl BlockTarget for Log {
    fn write_blocks(&mut self, paddr: u64, _: &[u8]) -> io::Result<()> {
        self.0.push(("write", paddr));
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.push(("flush", 0));
        Ok(())
    }
}

#[test]
fn block_zero_reaches_the_medium_before_the_areas_are_zeroed() {
    let plan = bare_plan(vec![0..1, 10..12, 50..58], Vec::new());
    let mut log = Log::default();
    write_until(&MemTarget::default(), &mut log, &plan, Phase::Invalidate).unwrap();
    assert_eq!(log.0[..2], [("write", 0), ("flush", 0)], "phase B wrote {:?}", log.0);
    assert_eq!(log.0.iter().filter(|(w, _)| *w == "write").count(), 3);
}

fn fill_plan(fill: Arc<dyn Fill>) -> Plan {
    let data = NewData {
        dst: 30,
        blocks: 3,
        content: NewContent::Fill(fill),
    };
    bare_plan(Vec::new(), vec![data])
}

fn stale_card() -> MemTarget {
    let mut mem = MemTarget::default();
    mem.write_blocks(29, &vec![0xAAu8; 5 * BLOCK_SIZE]).unwrap();
    mem
}

fn produce(n: usize) -> impl Fn(&mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> + Send + Sync {
    move |out: &mut dyn FnMut(&[u8]) -> io::Result<()>| out(&vec![1u8; n])
}

#[test]
fn a_fill_that_stops_short_inside_its_last_block_is_refused() {
    let short = Sequential::new(3 * BLOCK_SIZE as u64 - 5, produce(3 * BLOCK_SIZE - 10));
    let r = write_until(
        &MemTarget::default(),
        &mut stale_card(),
        &fill_plan(Arc::new(short)),
        Phase::Data,
    );
    assert!(
        r.is_err(),
        "a fill 5 bytes short of its stream, inside its last block, was accepted"
    );
}

#[test]
fn a_fill_that_produces_more_than_its_stream_is_refused() {
    let long = Sequential::new(2 * BLOCK_SIZE as u64, produce(2 * BLOCK_SIZE + 1));
    let r = write_until(
        &MemTarget::default(),
        &mut stale_card(),
        &fill_plan(Arc::new(long)),
        Phase::Data,
    );
    assert!(r.is_err(), "a fill one byte longer than its stream was accepted");
}

#[test]
fn a_fill_that_leaves_blocks_of_its_extent_unwritten_is_refused() {
    let short = Sequential::new(10, |out: &mut dyn FnMut(&[u8]) -> io::Result<()>| out(&[1u8; 10]));
    let mut mem = stale_card();
    let r = write_until(
        &MemTarget::default(),
        &mut mem,
        &fill_plan(Arc::new(short)),
        Phase::Data,
    );
    assert!(
        r.is_err(),
        "a fill that wrote 1 of 3 blocks was accepted; block 31 still holds {:#x}",
        mem.blocks[&31][0]
    );

    struct Twice;
    impl Fill for Twice {
        fn fill(&self, window: &mut dyn BlockTarget) -> io::Result<()> {
            window.write_blocks(0, &[1u8; BLOCK_SIZE])?;
            window.write_blocks(0, &[1u8; BLOCK_SIZE])?;
            window.write_blocks(2, &[1u8; BLOCK_SIZE])
        }
    }
    let r = write_until(
        &MemTarget::default(),
        &mut stale_card(),
        &fill_plan(Arc::new(Twice)),
        Phase::Data,
    );
    assert!(r.is_err(), "three writes that miss block 1 were accepted");
}

#[test]
fn a_fill_writing_far_past_its_window_is_refused_without_wrapping() {
    struct Wild;
    impl Fill for Wild {
        fn fill(&self, window: &mut dyn BlockTarget) -> io::Result<()> {
            window.write_blocks(u64::MAX, &[7u8; BLOCK_SIZE])
        }
    }
    let mut mem = stale_card();
    let r = write_until(&MemTarget::default(), &mut mem, &fill_plan(Arc::new(Wild)), Phase::Data);
    assert!(r.is_err());
    assert_eq!(mem.blocks[&29][0], 0xAA, "the write landed before the extent");
}

fn nxsb(xid: u64, desc: Range<u64>, flags: u32) -> Vec<u8> {
    let mut nx = NxSuperblock::new_zeroed();
    nx.o = ObjPhys::new(1, xid, OBJ_PHYSICAL | TYPE_NX_SUPERBLOCK, 0);
    nx.magic = U32::new(NX_MAGIC);
    nx.block_size = U32::new(BLOCK_SIZE as u32);
    nx.block_count = U64::new(1000);
    nx.xp_desc_base = U64::new(desc.start);
    nx.xp_desc_blocks = U32::new((desc.end - desc.start) as u32 | flags);
    let mut block = vec![0u8; BLOCK_SIZE];
    put(&mut block, 0, &nx);
    seal(&mut block);
    block
}

fn areas(mem: &MemTarget) -> Vec<Range<u64>> {
    stale_descriptor_area(mem).unwrap().into_iter().collect()
}

#[test]
fn a_lagging_block_zero_still_leads_to_the_newest_area() {
    let mut mem = MemTarget::default();
    mem.write_blocks(0, &nxsb(5, 100..108, 0)).unwrap();
    mem.write_blocks(100, &nxsb(5, 100..108, 0)).unwrap();
    mem.write_blocks(101, &nxsb(6, 200..210, 0)).unwrap();
    mem.write_blocks(201, &nxsb(7, 200..210, 0)).unwrap();
    assert_eq!(areas(&mem), [100..108, 200..210]);

    let mut current = MemTarget::default();
    current.write_blocks(0, &nxsb(7, 200..210, 0)).unwrap();
    current.write_blocks(201, &nxsb(7, 200..210, 0)).unwrap();
    let once = areas(&current);
    assert_eq!((once.len(), &once[0]), (1, &(200..210)), "the area block 0 names, once");
    assert!(areas(&MemTarget::default()).is_empty());
}

#[test]
fn a_noncontiguous_descriptor_area_is_refused() {
    let mut mem = MemTarget::default();
    mem.write_blocks(0, &nxsb(5, 100..108, XP_NONCONTIGUOUS)).unwrap();
    assert!(stale_descriptor_area(&mem).is_err());
}

fn tagged_block(tag: u64) -> Box<[u8; BLOCK_SIZE]> {
    let mut blk = Box::new([0u8; BLOCK_SIZE]);
    for (i, chunk) in blk.chunks_exact_mut(8).enumerate() {
        chunk.copy_from_slice(&(tag.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ i as u64).to_le_bytes());
    }
    blk
}

fn rich_plan() -> (MemTarget, Plan) {
    let mut src = MemTarget::default();
    let mut copy = Bitmap::new(6000);
    // Six runs spanning 7 chunks (> 4 recycle buffers and > 3 channel depth), with the first exceeding 2048 blocks.
    let runs = [100..2200u64, 2300..2350, 2400..2450, 2500..2550, 2600..2650, 2700..2750];
    for r in runs {
        copy.set_range(r.clone());
        for p in r {
            let blk = tagged_block(p);
            src.write_blocks(p, &blk[..]).unwrap();
        }
    }
    let relocations = vec![
        Relocation {
            src: 100,
            dst: 3000,
            blocks: 20,
        },
        Relocation {
            src: 2130,
            dst: 3100,
            blocks: 40,
        },
        Relocation {
            src: 2610,
            dst: 3200,
            blocks: 20,
        },
    ];
    let byte_payload: Vec<u8> = (0..(4 * BLOCK_SIZE + 321)).map(|i| (i % 251) as u8).collect();
    let fill_bytes: Arc<[u8]> = Arc::from(
        (0..(5 * BLOCK_SIZE + 777))
            .map(|i| ((i * 7) % 253) as u8)
            .collect::<Vec<_>>(),
    );
    let fill_ref = Arc::clone(&fill_bytes);
    let seq_fill = Sequential::new(
        fill_bytes.len() as u64,
        move |out: &mut dyn FnMut(&[u8]) -> io::Result<()>| out(&fill_ref),
    );
    let new_data = vec![
        NewData {
            dst: 4000,
            blocks: 5,
            content: NewContent::Bytes {
                bytes: Arc::from(byte_payload),
                offset: 0,
            },
        },
        NewData {
            dst: 4100,
            blocks: 6,
            content: NewContent::Fill(Arc::new(seq_fill)),
        },
    ];
    let metadata = vec![
        (5000, tagged_block(5000)),
        (5001, tagged_block(5001)),
        (5005, tagged_block(5005)),
        (5006, tagged_block(5006)),
    ];
    let plan = Plan {
        target_blocks: 6000,
        xid: 9,
        desc_area: 10..12,
        data_area: 12..20,
        invalidate: vec![0..1, 10..12, 50..58],
        copy,
        relocations,
        new_data,
        metadata,
        checkpoint: Committed {
            ephemeral: vec![(12, tagged_block(12)), (13, tagged_block(13))],
            map: (10, tagged_block(10)),
            superblock: tagged_block(11),
            superblock_paddr: 11,
        },
        summary: Default::default(),
    };
    (src, plan)
}

#[derive(Default)]
struct TransferLog(Vec<(&'static str, u64, usize)>);

impl BlockTarget for TransferLog {
    fn write_blocks(&mut self, paddr: u64, data: &[u8]) -> io::Result<()> {
        self.0.push(("write", paddr, data.len()));
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.push(("flush", 0, 0));
        Ok(())
    }
}

#[test]
fn pipelined_write_matches_sequential_bit_for_bit_with_monotonic_progress() {
    let (src, plan) = rich_plan();

    let mut seq_target = MemTarget::default();
    let seq_stats = write(&src, &mut seq_target, &plan).unwrap();

    let events: Mutex<Vec<WriteProgress>> = Mutex::new(Vec::new());
    let mut pipe_target = MemTarget::default();
    let pipe_stats = write_with_progress(&src, &mut pipe_target, &plan, None, |ev| {
        events.lock().unwrap().push(ev);
    })
    .unwrap();

    assert!(
        pipe_target == seq_target,
        "pipelined write must match sequential bit-for-bit"
    );
    assert_eq!(pipe_stats.len(), seq_stats.len());
    for (p, s) in pipe_stats.iter().zip(&seq_stats) {
        assert_eq!((p.phase, p.writes, p.bytes), (s.phase, s.writes, s.bytes));
    }

    let events = events.into_inner().unwrap();
    assert!(!events.is_empty());
    let total = events[0].total_bytes;
    assert_eq!(total, seq_stats.iter().map(|s| s.bytes).sum::<u64>());
    let mut prev_phase = Phase::Invalidate;
    let mut prev_done = 0u64;
    for ev in &events {
        assert_eq!(ev.total_bytes, total);
        assert!(
            ev.phase >= prev_phase,
            "phase regressed: {prev_phase:?} -> {:?}",
            ev.phase
        );
        assert!(
            ev.done_bytes >= prev_done,
            "done_bytes regressed: {prev_done} -> {}",
            ev.done_bytes
        );
        assert!(ev.done_bytes <= ev.total_bytes);
        prev_phase = ev.phase;
        prev_done = ev.done_bytes;
    }
    let last = events.last().unwrap();
    assert_eq!(last.phase, Phase::BlockZero);
    assert_eq!(last.done_bytes, total);
    for phase in [
        Phase::Invalidate,
        Phase::Data,
        Phase::Metadata,
        Phase::Checkpoint,
        Phase::BlockZero,
    ] {
        assert!(
            events.iter().any(|e| e.phase == phase),
            "missing progress events for {phase:?}"
        );
    }

    let mut seq_log = TransferLog::default();
    let mut pipe_log = TransferLog::default();
    write(&src, &mut seq_log, &plan).unwrap();
    write_with_progress(&src, &mut pipe_log, &plan, None, |_| {}).unwrap();
    assert_eq!(
        pipe_log.0, seq_log.0,
        "pipelined write must preserve exact write and flush sequence"
    );
}

#[test]
fn pipelined_write_preserves_window_invariants() {
    let short = Sequential::new(3 * BLOCK_SIZE as u64 - 5, produce(3 * BLOCK_SIZE - 10));
    assert!(
        write_until_with_progress(
            &MemTarget::default(),
            &mut stale_card(),
            &fill_plan(Arc::new(short)),
            Phase::Data,
            None,
            |_| {},
        )
        .is_err()
    );

    struct Wild;
    impl Fill for Wild {
        fn fill(&self, window: &mut dyn BlockTarget) -> io::Result<()> {
            window.write_blocks(u64::MAX, &[7u8; BLOCK_SIZE])
        }
    }
    let mut mem = stale_card();
    assert!(
        write_until_with_progress(
            &MemTarget::default(),
            &mut mem,
            &fill_plan(Arc::new(Wild)),
            Phase::Data,
            None,
            |_| {},
        )
        .is_err()
    );
    assert_eq!(mem.blocks[&29][0], 0xAA);
}

#[test]
fn pipelined_write_honors_cancellation_and_errors_without_deadlock() {
    let (src, plan) = rich_plan();

    let pre = AtomicBool::new(true);
    let mut untouched = MemTarget::default();
    assert!(matches!(
        write_with_progress(&src, &mut untouched, &plan, Some(&pre), |_| {}),
        Err(WriteError::Cancelled)
    ));
    assert!(untouched.blocks.is_empty());

    let mid_data = AtomicBool::new(false);
    let err = write_with_progress(&src, &mut MemTarget::default(), &plan, Some(&mid_data), |ev| {
        if ev.phase == Phase::Data && ev.done_bytes >= 12 * BLOCK_SIZE as u64 {
            mid_data.store(true, Ordering::Release);
        }
    })
    .unwrap_err();
    assert!(matches!(err, WriteError::Cancelled), "expected Cancelled, got {err:?}");

    struct ChunkedFill;
    impl Fill for ChunkedFill {
        fn fill(&self, window: &mut dyn BlockTarget) -> io::Result<()> {
            for b in 0..3u64 {
                window.write_blocks(b, &[0x5Au8; BLOCK_SIZE])?;
            }
            Ok(())
        }
    }
    let mid_fill = AtomicBool::new(false);
    let err = write_until_with_progress(
        &MemTarget::default(),
        &mut stale_card(),
        &fill_plan(Arc::new(ChunkedFill)),
        Phase::Data,
        Some(&mid_fill),
        |ev| {
            if ev.phase == Phase::Data && ev.done_bytes >= 2 * BLOCK_SIZE as u64 {
                mid_fill.store(true, Ordering::Release);
            }
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, WriteError::Cancelled),
        "expected Cancelled during Fill, got {err:?}"
    );

    struct FailSrc {
        inner: MemTarget,
    }
    impl BlockSource for FailSrc {
        fn read_blocks(&self, paddr: u64, out: &mut [u8]) -> io::Result<()> {
            if paddr >= 2400 {
                return Err(io::Error::other("injected source read error"));
            }
            self.inner.read_blocks(paddr, out)
        }
    }
    let fail_src = FailSrc { inner: src.clone() };
    assert!(matches!(
        write_with_progress(&fail_src, &mut MemTarget::default(), &plan, None, |_| {}),
        Err(WriteError::Io(_))
    ));

    let mut cut_mem = MemTarget::default();
    let mut cut = CutTarget::new(&mut cut_mem, 5, false);
    assert!(matches!(
        write_with_progress(&src, &mut cut, &plan, None, |_| {}),
        Err(WriteError::Io(_))
    ));
}
