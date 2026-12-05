// SPDX-License-Identifier: GPL-3.0-or-later
use std::future::Future;
use std::io::SeekFrom;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use reqwest::{Client, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::error::{Error, Result, http, io_at};
use crate::progress::{
    PartGuard, ProgressTracker, backoff_delay, check_cancelled, is_retryable_error, run_concurrent,
    send_range_with_retry, sleep_cancelable, with_cancel,
};
use crate::range;
use crate::state::Paths;
use crate::stream::{download_fallback_200, download_single_stream};

pub const DEFAULT_CONCURRENCY: usize = 6;
pub const DEFAULT_CHUNK_SIZE: u64 = 16 << 20;
pub const DEFAULT_MIN_PARALLEL_LEN: u64 = 32 << 20;
pub const DEFAULT_MAX_RETRIES: usize = 4;
pub const DEFAULT_RETRY_BASE_DELAY: Duration = Duration::from_millis(250);

pub(crate) const WRITE_BUF_CAP: usize = 512 << 10;
const HASH_BUF_CAP: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParallelOptions {
    pub concurrency: usize,
    pub chunk_size: u64,
    pub min_parallel_len: u64,
    pub max_retries: usize,
    pub retry_base_delay: Duration,
}

impl Default for ParallelOptions {
    fn default() -> Self {
        Self {
            concurrency: DEFAULT_CONCURRENCY,
            chunk_size: DEFAULT_CHUNK_SIZE,
            min_parallel_len: DEFAULT_MIN_PARALLEL_LEN,
            max_retries: DEFAULT_MAX_RETRIES,
            retry_base_delay: DEFAULT_RETRY_BASE_DELAY,
        }
    }
}

/// Downloads `(offset, len)` of `url` into `dest` via an atomic `.part` file, using concurrent HTTP `Range` chunks for
/// large spans and falling back to a single stream when the span is small or the server answers `200 OK`.
pub async fn fetch_span_parallel(
    client: &Client,
    url: &Url,
    span: (u64, u64),
    dest: &Path,
    expected_sha256: Option<[u8; 32]>,
    cancel: &AtomicBool,
    on_bytes: impl Fn(u64, u64) + Send + Sync,
) -> Result<()> {
    fetch_span_parallel_with(
        client,
        url,
        span,
        dest,
        expected_sha256,
        cancel,
        ParallelOptions::default(),
        on_bytes,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn fetch_span_parallel_with(
    client: &Client,
    url: &Url,
    span: (u64, u64),
    dest: &Path,
    expected_sha256: Option<[u8; 32]>,
    cancel: &AtomicBool,
    options: ParallelOptions,
    on_bytes: impl Fn(u64, u64) + Send + Sync,
) -> Result<()> {
    let (offset, len) = span;
    check_cancelled(cancel)?;
    if len > 0 && offset.checked_add(len - 1).is_none() {
        return Err(Error::BodyLength {
            url: url.to_string(),
            got: 0,
            expected: len,
        });
    }

    let paths = Paths::new(dest);
    let mut guard = PartGuard::new(&paths.part);
    let tracker = ProgressTracker::new(len, &on_bytes);
    tracker.start();

    if len == 0 {
        let part = File::create(&paths.part).await.map_err(io_at(&paths.part))?;
        part.sync_data().await.map_err(io_at(&paths.part))?;
        drop(part);
        if let Some(expected) = expected_sha256 {
            let got: [u8; 32] = Sha256::digest([]).into();
            if got != expected {
                return Err(Error::HashMismatch {
                    path: dest.to_owned(),
                    got: hex::encode(got),
                    expected: hex::encode(expected),
                });
            }
        }
        check_cancelled(cancel)?;
        tokio::fs::rename(&paths.part, dest).await.map_err(io_at(dest))?;
        guard.disarm();
        tracker.finish();
        return Ok(());
    }

    let part = File::create(&paths.part).await.map_err(io_at(&paths.part))?;
    part.set_len(len).await.map_err(io_at(&paths.part))?;
    drop(part);

    let chunk_size = options.chunk_size.max(1);
    let use_parallel = options.concurrency > 1 && len >= options.min_parallel_len && len > chunk_size;

    if use_parallel {
        let mut chunks = Vec::new();
        let mut rel = 0u64;
        while rel < len {
            let chunk_len = chunk_size.min(len - rel);
            chunks.push((rel, chunk_len));
            rel += chunk_len;
        }
        let (c0_rel, c0_len) = chunks[0];
        let c0_first = offset + c0_rel;
        let c0_last = c0_first + c0_len - 1;
        let probe = send_range_with_retry(
            client,
            url,
            c0_first,
            c0_last,
            options.max_retries,
            options.retry_base_delay,
            cancel,
        )
        .await?;
        match probe.status() {
            StatusCode::OK => {
                download_fallback_200(
                    client,
                    url,
                    offset,
                    len,
                    Some(probe),
                    &paths.part,
                    dest,
                    expected_sha256,
                    options,
                    cancel,
                    &tracker,
                )
                .await?;
            }
            StatusCode::NOT_IMPLEMENTED => {
                download_fallback_200(
                    client,
                    url,
                    offset,
                    len,
                    None,
                    &paths.part,
                    dest,
                    expected_sha256,
                    options,
                    cancel,
                    &tracker,
                )
                .await?;
            }
            StatusCode::PARTIAL_CONTENT => {
                range::check(url, probe.status(), probe.headers(), c0_first, c0_last)?;
                download_chunks_parallel(
                    client,
                    url,
                    offset,
                    &chunks,
                    probe,
                    &paths.part,
                    options,
                    cancel,
                    &tracker,
                )
                .await?;
                let part = OpenOptions::new()
                    .write(true)
                    .open(&paths.part)
                    .await
                    .map_err(io_at(&paths.part))?;
                part.sync_data().await.map_err(io_at(&paths.part))?;
                drop(part);
                if let Some(expected) = expected_sha256 {
                    verify_part_sha256(&paths.part, dest, &expected, cancel).await?;
                }
            }
            status => {
                return Err(Error::Status {
                    url: url.to_string(),
                    status: status.as_u16(),
                });
            }
        }
    } else {
        download_single_stream(
            client,
            url,
            offset,
            len,
            &paths.part,
            dest,
            expected_sha256,
            options,
            cancel,
            &tracker,
        )
        .await?;
    }

    check_cancelled(cancel)?;
    tokio::fs::rename(&paths.part, dest).await.map_err(io_at(dest))?;
    guard.disarm();
    tracker.finish();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn download_chunks_parallel<F>(
    client: &Client,
    url: &Url,
    span_offset: u64,
    chunks: &[(u64, u64)],
    first_resp: Response,
    part_path: &Path,
    options: ParallelOptions,
    cancel: &AtomicBool,
    tracker: &ProgressTracker<'_, F>,
) -> Result<()>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let worker_count = options.concurrency.min(chunks.len());
    let next_chunk = AtomicUsize::new(1);
    let mut initial = Some(first_resp);
    let mut workers: Vec<Pin<Box<dyn Future<Output = Result<()>> + Send + '_>>> = Vec::with_capacity(worker_count);

    for _ in 0..worker_count {
        let mut first_for_worker = initial.take();
        let next_ref = &next_chunk;
        workers.push(Box::pin(async move {
            let mut file = OpenOptions::new()
                .write(true)
                .open(part_path)
                .await
                .map_err(io_at(part_path))?;
            if let Some(resp) = first_for_worker.take() {
                let (rel, chunk_len) = chunks[0];
                fetch_chunk_resumable(
                    client,
                    url,
                    span_offset,
                    rel,
                    chunk_len,
                    Some(resp),
                    &mut file,
                    part_path,
                    options,
                    cancel,
                    tracker,
                )
                .await?;
            }
            loop {
                check_cancelled(cancel)?;
                let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                let Some(&(rel, chunk_len)) = chunks.get(idx) else {
                    break;
                };
                fetch_chunk_resumable(
                    client,
                    url,
                    span_offset,
                    rel,
                    chunk_len,
                    None,
                    &mut file,
                    part_path,
                    options,
                    cancel,
                    tracker,
                )
                .await?;
            }
            file.flush().await.map_err(io_at(part_path))?;
            Ok(())
        }));
    }

    run_concurrent(workers).await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_chunk_resumable<F>(
    client: &Client,
    url: &Url,
    span_offset: u64,
    rel_offset: u64,
    chunk_len: u64,
    mut preopened: Option<Response>,
    file: &mut File,
    part_path: &Path,
    options: ParallelOptions,
    cancel: &AtomicBool,
    tracker: &ProgressTracker<'_, F>,
) -> Result<()>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let mut chunk_done = 0u64;
    let mut attempt = 0usize;
    let mut buf = Vec::with_capacity(WRITE_BUF_CAP);

    while chunk_done < chunk_len {
        check_cancelled(cancel)?;
        let first = span_offset + rel_offset + chunk_done;
        let last = span_offset + rel_offset + chunk_len - 1;
        let mut resp = match preopened.take() {
            Some(resp) => resp,
            None => {
                let resp = send_range_with_retry(
                    client,
                    url,
                    first,
                    last,
                    options.max_retries,
                    options.retry_base_delay,
                    cancel,
                )
                .await?;
                range::check(url, resp.status(), resp.headers(), first, last)?;
                resp
            }
        };
        file.seek(SeekFrom::Start(rel_offset + chunk_done))
            .await
            .map_err(io_at(part_path))?;

        let stream_res: Result<()> = loop {
            match with_cancel(cancel, resp.chunk()).await? {
                Ok(Some(bytes)) => {
                    let n = bytes.len() as u64;
                    if n > chunk_len - chunk_done {
                        break Err(Error::BodyLength {
                            url: url.to_string(),
                            got: chunk_done + n,
                            expected: chunk_len,
                        });
                    }
                    buf.extend_from_slice(&bytes);
                    if buf.len() >= WRITE_BUF_CAP {
                        file.write_all(&buf).await.map_err(io_at(part_path))?;
                        buf.clear();
                    }
                    chunk_done += n;
                    tracker.add(n);
                }
                Ok(None) => break Ok(()),
                Err(source) => break Err(http(url)(source)),
            }
        };

        if !buf.is_empty() {
            file.write_all(&buf).await.map_err(io_at(part_path))?;
            buf.clear();
        }

        let err = match stream_res {
            Ok(()) if chunk_done == chunk_len => return Ok(()),
            Ok(()) => Error::BodyLength {
                url: url.to_string(),
                got: chunk_done,
                expected: chunk_len,
            },
            Err(err) => err,
        };

        if attempt < options.max_retries && is_retryable_error(&err) {
            attempt += 1;
            sleep_cancelable(backoff_delay(options.retry_base_delay, attempt), cancel).await?;
        } else {
            return Err(err);
        }
    }

    Ok(())
}

async fn verify_part_sha256(part_path: &Path, dest: &Path, expected: &[u8; 32], cancel: &AtomicBool) -> Result<()> {
    let mut file = File::open(part_path).await.map_err(io_at(part_path))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_BUF_CAP];
    loop {
        check_cancelled(cancel)?;
        let n = file.read(&mut buf).await.map_err(io_at(part_path))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let got: [u8; 32] = hasher.finalize().into();
    if &got != expected {
        return Err(Error::HashMismatch {
            path: dest.to_owned(),
            got: hex::encode(got),
            expected: hex::encode(expected),
        });
    }
    Ok(())
}
