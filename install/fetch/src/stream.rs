// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::SeekFrom;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use reqwest::{Client, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::error::{Error, Result, http, io_at};
use crate::parallel::{
    DEFAULT_MAX_RETRIES, DEFAULT_RETRY_BASE_DELAY, ParallelOptions, WRITE_BUF_CAP, fetch_span_parallel,
};
use crate::progress::{
    PartGuard, ProgressTracker, backoff_delay, check_cancelled, is_retryable_error, send_get_with_retry,
    send_range_with_retry, sleep_cancelable, with_cancel,
};
use crate::range;
use crate::state::Paths;

/// Downloads a full file at `url` to `dest` via an atomic `.part` file. When `expected_len` is given, large files
/// automatically use [`fetch_span_parallel`].
pub async fn fetch_file_with_progress(
    client: &Client,
    url: &Url,
    dest: &Path,
    expected_len: Option<u64>,
    expected_sha256: Option<[u8; 32]>,
    cancel: &AtomicBool,
    on_bytes: impl Fn(u64, u64) + Send + Sync,
) -> Result<u64> {
    if let Some(len) = expected_len {
        fetch_span_parallel(client, url, (0, len), dest, expected_sha256, cancel, on_bytes).await?;
        return Ok(len);
    }

    check_cancelled(cancel)?;
    let paths = Paths::new(dest);
    let mut guard = PartGuard::new(&paths.part);

    let mut attempt = 0usize;
    let mut high_water = 0u64;
    let mut started_emit = false;
    let written = loop {
        check_cancelled(cancel)?;
        let res: Result<u64> = async {
            let mut resp =
                send_get_with_retry(client, url, DEFAULT_MAX_RETRIES, DEFAULT_RETRY_BASE_DELAY, cancel).await?;
            let declared = resp.content_length();
            if !started_emit {
                started_emit = true;
                on_bytes(0, declared.unwrap_or(0));
            }
            let mut file = File::create(&paths.part).await.map_err(io_at(&paths.part))?;
            let mut hasher = expected_sha256.map(|_| Sha256::new());
            let mut buf = Vec::with_capacity(WRITE_BUF_CAP);
            let mut done = 0u64;
            while let Some(chunk) = with_cancel(cancel, resp.chunk()).await?.map_err(http(url))? {
                if let Some(limit) = declared
                    && done.saturating_add(chunk.len() as u64) > limit
                {
                    return Err(Error::BodyLength {
                        url: url.to_string(),
                        got: done + chunk.len() as u64,
                        expected: limit,
                    });
                }
                if let Some(h) = hasher.as_mut() {
                    h.update(&chunk);
                }
                buf.extend_from_slice(&chunk);
                if buf.len() >= WRITE_BUF_CAP {
                    file.write_all(&buf).await.map_err(io_at(&paths.part))?;
                    buf.clear();
                }
                done += chunk.len() as u64;
                if done > high_water {
                    high_water = done;
                    on_bytes(high_water, declared.unwrap_or(high_water));
                }
            }
            if !buf.is_empty() {
                file.write_all(&buf).await.map_err(io_at(&paths.part))?;
            }
            if let Some(limit) = declared
                && done != limit
            {
                return Err(Error::BodyLength {
                    url: url.to_string(),
                    got: done,
                    expected: limit,
                });
            }
            file.flush().await.map_err(io_at(&paths.part))?;
            file.sync_data().await.map_err(io_at(&paths.part))?;
            drop(file);
            if let (Some(expected), Some(h)) = (expected_sha256, hasher) {
                let got: [u8; 32] = h.finalize().into();
                if got != expected {
                    return Err(Error::HashMismatch {
                        path: dest.to_owned(),
                        got: hex::encode(got),
                        expected: hex::encode(expected),
                    });
                }
            }
            Ok(done)
        }
        .await;

        match res {
            Ok(done) => break done,
            Err(err) if attempt < DEFAULT_MAX_RETRIES && is_retryable_error(&err) => {
                attempt += 1;
                sleep_cancelable(backoff_delay(DEFAULT_RETRY_BASE_DELAY, attempt), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    };

    check_cancelled(cancel)?;
    tokio::fs::rename(&paths.part, dest).await.map_err(io_at(dest))?;
    guard.disarm();
    if written > high_water || !started_emit {
        on_bytes(written, written);
    }
    Ok(written)
}

/// Fetches `url` into memory with retries, cancellation, and monotonic byte progress.
pub async fn fetch_bytes(
    client: &Client,
    url: &Url,
    cancel: &AtomicBool,
    on_bytes: impl Fn(u64, u64) + Send + Sync,
) -> Result<Vec<u8>> {
    check_cancelled(cancel)?;
    let mut attempt = 0usize;
    let mut high_water = 0u64;
    let mut started_emit = false;
    loop {
        check_cancelled(cancel)?;
        let res: Result<Vec<u8>> = async {
            let mut resp =
                send_get_with_retry(client, url, DEFAULT_MAX_RETRIES, DEFAULT_RETRY_BASE_DELAY, cancel).await?;
            let declared = resp.content_length();
            if !started_emit {
                started_emit = true;
                on_bytes(0, declared.unwrap_or(0));
            }
            let mut out = Vec::with_capacity(declared.map_or(0, |n| n.min(16 << 20) as usize));
            while let Some(chunk) = with_cancel(cancel, resp.chunk()).await?.map_err(http(url))? {
                if let Some(limit) = declared
                    && (out.len() as u64).saturating_add(chunk.len() as u64) > limit
                {
                    return Err(Error::BodyLength {
                        url: url.to_string(),
                        got: out.len() as u64 + chunk.len() as u64,
                        expected: limit,
                    });
                }
                out.extend_from_slice(&chunk);
                let done = out.len() as u64;
                if done > high_water {
                    high_water = done;
                    on_bytes(high_water, declared.unwrap_or(high_water));
                }
            }
            if let Some(limit) = declared
                && out.len() as u64 != limit
            {
                return Err(Error::BodyLength {
                    url: url.to_string(),
                    got: out.len() as u64,
                    expected: limit,
                });
            }
            Ok(out)
        }
        .await;

        match res {
            Ok(out) => {
                let len = out.len() as u64;
                if len > high_water || !started_emit {
                    on_bytes(len, len);
                }
                return Ok(out);
            }
            Err(err) if attempt < DEFAULT_MAX_RETRIES && is_retryable_error(&err) => {
                attempt += 1;
                sleep_cancelable(backoff_delay(DEFAULT_RETRY_BASE_DELAY, attempt), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_single_stream<F>(
    client: &Client,
    url: &Url,
    offset: u64,
    len: u64,
    part_path: &Path,
    dest: &Path,
    expected_sha256: Option<[u8; 32]>,
    options: ParallelOptions,
    cancel: &AtomicBool,
    tracker: &ProgressTracker<'_, F>,
) -> Result<()>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let mut file = OpenOptions::new()
        .write(true)
        .open(part_path)
        .await
        .map_err(io_at(part_path))?;
    let mut hasher = expected_sha256.map(|_| Sha256::new());
    let mut done = 0u64;
    let mut attempt = 0usize;
    let mut buf = Vec::with_capacity(WRITE_BUF_CAP);

    while done < len {
        check_cancelled(cancel)?;
        let first = offset + done;
        let last = offset + len - 1;
        let mut resp = send_range_with_retry(
            client,
            url,
            first,
            last,
            options.max_retries,
            options.retry_base_delay,
            cancel,
        )
        .await?;
        match resp.status() {
            StatusCode::OK => {
                drop(file);
                return download_fallback_200(
                    client,
                    url,
                    offset,
                    len,
                    Some(resp),
                    part_path,
                    dest,
                    expected_sha256,
                    options,
                    cancel,
                    tracker,
                )
                .await;
            }
            StatusCode::NOT_IMPLEMENTED => {
                drop(file);
                return download_fallback_200(
                    client,
                    url,
                    offset,
                    len,
                    None,
                    part_path,
                    dest,
                    expected_sha256,
                    options,
                    cancel,
                    tracker,
                )
                .await;
            }
            StatusCode::PARTIAL_CONTENT => {
                range::check(url, resp.status(), resp.headers(), first, last)?;
            }
            status => {
                return Err(Error::Status {
                    url: url.to_string(),
                    status: status.as_u16(),
                });
            }
        }

        file.seek(SeekFrom::Start(done)).await.map_err(io_at(part_path))?;
        let stream_res: Result<()> = loop {
            match with_cancel(cancel, resp.chunk()).await? {
                Ok(Some(bytes)) => {
                    let n = bytes.len() as u64;
                    if n > len - done {
                        break Err(Error::BodyLength {
                            url: url.to_string(),
                            got: done + n,
                            expected: len,
                        });
                    }
                    if let Some(h) = hasher.as_mut() {
                        h.update(&bytes);
                    }
                    buf.extend_from_slice(&bytes);
                    if buf.len() >= WRITE_BUF_CAP {
                        file.write_all(&buf).await.map_err(io_at(part_path))?;
                        buf.clear();
                    }
                    done += n;
                    tracker.set_at_least(done);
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
            Ok(()) if done == len => break,
            Ok(()) => Error::BodyLength {
                url: url.to_string(),
                got: done,
                expected: len,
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

    file.flush().await.map_err(io_at(part_path))?;
    file.sync_data().await.map_err(io_at(part_path))?;
    drop(file);
    if let (Some(expected), Some(h)) = (expected_sha256, hasher) {
        let got: [u8; 32] = h.finalize().into();
        if got != expected {
            return Err(Error::HashMismatch {
                path: dest.to_owned(),
                got: hex::encode(got),
                expected: hex::encode(expected),
            });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_fallback_200<F>(
    client: &Client,
    url: &Url,
    offset: u64,
    len: u64,
    mut initial: Option<Response>,
    part_path: &Path,
    dest: &Path,
    expected_sha256: Option<[u8; 32]>,
    options: ParallelOptions,
    cancel: &AtomicBool,
    tracker: &ProgressTracker<'_, F>,
) -> Result<()>
where
    F: Fn(u64, u64) + Send + Sync,
{
    let mut attempt = 0usize;
    loop {
        check_cancelled(cancel)?;
        let res: Result<()> = async {
            let mut resp = match initial.take() {
                Some(resp) => resp,
                None => send_get_with_retry(client, url, options.max_retries, options.retry_base_delay, cancel).await?,
            };
            if let Some(cl) = resp.content_length()
                && cl < offset.saturating_add(len)
            {
                return Err(Error::BodyLength {
                    url: url.to_string(),
                    got: cl,
                    expected: offset.saturating_add(len),
                });
            }
            let mut file = OpenOptions::new()
                .write(true)
                .open(part_path)
                .await
                .map_err(io_at(part_path))?;
            file.seek(SeekFrom::Start(0)).await.map_err(io_at(part_path))?;
            let mut hasher = expected_sha256.map(|_| Sha256::new());
            let mut buf = Vec::with_capacity(WRITE_BUF_CAP);
            let mut skipped = 0u64;
            let mut written = 0u64;
            while written < len {
                let Some(chunk) = with_cancel(cancel, resp.chunk()).await?.map_err(http(url))? else {
                    break;
                };
                let mut slice = &chunk[..];
                if skipped < offset {
                    let skip = (offset - skipped).min(slice.len() as u64) as usize;
                    skipped += skip as u64;
                    slice = &slice[skip..];
                }
                if !slice.is_empty() {
                    let take = ((len - written) as usize).min(slice.len());
                    let piece = &slice[..take];
                    if let Some(h) = hasher.as_mut() {
                        h.update(piece);
                    }
                    buf.extend_from_slice(piece);
                    if buf.len() >= WRITE_BUF_CAP {
                        file.write_all(&buf).await.map_err(io_at(part_path))?;
                        buf.clear();
                    }
                    written += take as u64;
                    tracker.set_at_least(written);
                }
            }
            if !buf.is_empty() {
                file.write_all(&buf).await.map_err(io_at(part_path))?;
            }
            if written < len {
                return Err(Error::BodyLength {
                    url: url.to_string(),
                    got: written,
                    expected: len,
                });
            }
            file.flush().await.map_err(io_at(part_path))?;
            file.sync_data().await.map_err(io_at(part_path))?;
            drop(file);
            if let (Some(expected), Some(h)) = (expected_sha256, hasher) {
                let got: [u8; 32] = h.finalize().into();
                if got != expected {
                    return Err(Error::HashMismatch {
                        path: dest.to_owned(),
                        got: hex::encode(got),
                        expected: hex::encode(expected),
                    });
                }
            }
            Ok(())
        }
        .await;

        match res {
            Ok(()) => return Ok(()),
            Err(err) if attempt < options.max_retries && is_retryable_error(&err) => {
                attempt += 1;
                sleep_cancelable(backoff_delay(options.retry_base_delay, attempt), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}
