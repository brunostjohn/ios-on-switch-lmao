// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving cluster data: long reads and writes through one page-aligned buffer, timed for the report.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use switch_card::{Device, SECTOR};

use crate::cache::MAX_REQUEST;
use crate::error::{Error, Result};

const ALIGN: usize = 4096;
const ALIGN_SECTORS: u64 = (ALIGN / SECTOR) as u64;

pub struct Copier {
    buf: Vec<u8>,
    pub bytes: u64,
    pub time: Duration,
}

impl Default for Copier {
    fn default() -> Self {
        Copier {
            buf: vec![0; MAX_REQUEST as usize * SECTOR + ALIGN],
            bytes: 0,
            time: Duration::ZERO,
        }
    }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

impl Copier {
    /// Copies each (source LBA, destination LBA, sectors), then makes the copies durable. Sources never overlap a
    /// destination: one lies past the cut, the other below it.
    #[allow(dead_code)]
    pub fn copy<D: Device>(&mut self, dev: &mut D, ops: &[(u64, u64, u64)]) -> Result<()> {
        self.copy_with_progress(dev, ops, None, |_| {})
    }

    /// Coalesces contiguous destination runs and contiguous source runs up to `MAX_REQUEST` sectors per I/O,
    /// reporting cumulative copied bytes live before issuing the durability barrier.
    pub fn copy_with_progress<D: Device>(
        &mut self,
        dev: &mut D,
        ops: &[(u64, u64, u64)],
        cancel: Option<&AtomicBool>,
        mut on_progress: impl FnMut(u64),
    ) -> Result<()> {
        check_cancel(cancel)?;
        let mut merged: Vec<(u64, u64, u64)> = ops.iter().copied().filter(|&(_, _, n)| n > 0).collect();
        if merged.is_empty() {
            return Ok(());
        }
        let started = Instant::now();
        let skip = self.buf.as_ptr().align_offset(ALIGN);

        merged.sort_unstable_by_key(|&(src, dst, _)| (dst, src));
        let mut compact: Vec<(u64, u64, u64)> = Vec::with_capacity(merged.len());
        for (src, dst, n) in merged {
            match compact.last_mut() {
                Some((s, d, len)) if *s + *len == src && *d + *len == dst => *len += n,
                _ => compact.push((src, dst, n)),
            }
        }

        let mut dst_batches: Vec<Vec<(u64, u64, u64)>> = Vec::new();
        let mut cur_dst_end = 0u64;
        let mut cur_sectors = 0u64;
        for (mut src, mut dst, mut sectors) in compact {
            while sectors > 0 {
                let can_append = !dst_batches.is_empty()
                    && dst == cur_dst_end
                    && cur_sectors < MAX_REQUEST
                    && cur_sectors.is_multiple_of(ALIGN_SECTORS);
                if can_append {
                    let take = sectors.min(MAX_REQUEST - cur_sectors);
                    dst_batches.last_mut().unwrap().push((src, dst, take));
                    src += take;
                    dst += take;
                    sectors -= take;
                    cur_dst_end += take;
                    cur_sectors += take;
                } else {
                    let take = sectors.min(MAX_REQUEST);
                    dst_batches.push(vec![(src, dst, take)]);
                    src += take;
                    dst += take;
                    sectors -= take;
                    cur_dst_end = dst;
                    cur_sectors = take;
                }
            }
        }

        let mut multi_dst = Vec::new();
        let mut singles = Vec::new();
        for batch in dst_batches {
            if batch.len() > 1 {
                multi_dst.push(batch);
            } else if let Some(op) = batch.into_iter().next() {
                singles.push(op);
            }
        }

        singles.sort_unstable_by_key(|&(src, dst, _)| (src, dst));
        let mut src_batches: Vec<Vec<(u64, u64, u64)>> = Vec::new();
        let mut cur_src_end = 0u64;
        let mut cur_src_sectors = 0u64;
        for (mut src, mut dst, mut sectors) in singles {
            while sectors > 0 {
                let can_append = !src_batches.is_empty()
                    && src == cur_src_end
                    && cur_src_sectors < MAX_REQUEST
                    && cur_src_sectors.is_multiple_of(ALIGN_SECTORS);
                if can_append {
                    let take = sectors.min(MAX_REQUEST - cur_src_sectors);
                    src_batches.last_mut().unwrap().push((src, dst, take));
                    src += take;
                    dst += take;
                    sectors -= take;
                    cur_src_end += take;
                    cur_src_sectors += take;
                } else {
                    let take = sectors.min(MAX_REQUEST);
                    src_batches.push(vec![(src, dst, take)]);
                    src += take;
                    dst += take;
                    sectors -= take;
                    cur_src_end = src;
                    cur_src_sectors = take;
                }
            }
        }

        for batch in multi_dst {
            check_cancel(cancel)?;
            let dst_base = batch[0].1;
            let mut off_sectors = 0u64;
            for (src, _, n) in batch {
                check_cancel(cancel)?;
                let start = skip + off_sectors as usize * SECTOR;
                let end = start + n as usize * SECTOR;
                dev.read_sectors(src, &mut self.buf[start..end])?;
                off_sectors += n;
            }
            check_cancel(cancel)?;
            let total_bytes = off_sectors as usize * SECTOR;
            dev.write_sectors(dst_base, &self.buf[skip..skip + total_bytes])?;
            self.bytes += total_bytes as u64;
            on_progress(self.bytes);
        }

        for batch in src_batches {
            check_cancel(cancel)?;
            let src_base = batch[0].0;
            let total_sectors: u64 = batch.iter().map(|&(_, _, n)| n).sum();
            let total_bytes = total_sectors as usize * SECTOR;
            dev.read_sectors(src_base, &mut self.buf[skip..skip + total_bytes])?;
            let mut off_sectors = 0u64;
            for (_, dst, n) in batch {
                check_cancel(cancel)?;
                let start = skip + off_sectors as usize * SECTOR;
                let end = start + n as usize * SECTOR;
                dev.write_sectors(dst, &self.buf[start..end])?;
                off_sectors += n;
                self.bytes += n * SECTOR as u64;
                on_progress(self.bytes);
            }
        }

        dev.barrier()?;
        self.time += started.elapsed();
        Ok(())
    }

    /// Bytes a second over every copy so far, barriers included.
    pub fn throughput(&self) -> f64 {
        let secs = self.time.as_secs_f64();
        if secs > 0.0 { self.bytes as f64 / secs } else { 0.0 }
    }
}
