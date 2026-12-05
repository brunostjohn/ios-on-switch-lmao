// SPDX-License-Identifier: GPL-3.0-or-later
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use flate2::{Decompress, FlushDecompress, Status};
use reqwest::{Client, Url};
use sha2::{Digest, Sha256};
use switch_catalog::Member;
use switch_fetch::{ParallelOptions, fetch_span_parallel_with};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

use crate::error::{Error, Result};
use crate::pipe::Written;
use crate::remote_util::{
    AggregateProgress, MAX_EMIT_STEP, MIN_EMIT_STEP, PartGuard, backoff_delay, check_cancelled, emit_monotonic,
    is_retryable, map_fetch_error, part_path_of, run_concurrent, send_range_or_fallback, sleep_cancelable, with_cancel,
};

const DEFLATE_OUT_BUF: usize = 256 << 10;
const WRITE_BUF_CAP: usize = 512 << 10;

/// Extracts one IPSW member from `ipsw_url` into `dest` using a shared HTTP/2 `client`.
///
/// Uncompressed (`Stored`, method 0) DMG and AEA members delegate to [`switch_fetch::fetch_span_parallel`]; `Deflate`
/// members stream directly through `flate2` into an atomic `.part` file.
pub async fn extract_member_with_progress<P>(
    client: &Client,
    ipsw_url: &Url,
    member: &Member,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: P,
) -> Result<Written>
where
    P: Fn(u64, u64) + Send + Sync,
{
    extract_member_with_options(
        client,
        ipsw_url,
        member,
        dest,
        cancel,
        ParallelOptions::default(),
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn extract_member_with_options<P>(
    client: &Client,
    ipsw_url: &Url,
    member: &Member,
    dest: &Path,
    cancel: &AtomicBool,
    options: ParallelOptions,
    on_progress: P,
) -> Result<Written>
where
    P: Fn(u64, u64) + Send + Sync,
{
    check_cancelled(cancel)?;
    if !member.deflated {
        if member.stored_size != member.size {
            return Err(Error::Stored {
                member: member.member.clone(),
                got: member.stored_size,
                expected: member.size,
            });
        }
        fetch_span_parallel_with(
            client,
            ipsw_url,
            (member.offset, member.stored_size),
            dest,
            Some(member.sha256.0),
            cancel,
            options,
            on_progress,
        )
        .await
        .map_err(map_fetch_error)?;
        if member.aea.is_none() && member.sha256 != member.content_sha256 {
            let _ = tokio::fs::remove_file(dest).await;
            return Err(Error::Content {
                member: member.member.clone(),
                got_len: member.size,
                got: member.sha256.to_string(),
                expected_len: member.size,
                expected: member.content_sha256.to_string(),
            });
        }
        return Ok(Written {
            len: member.size,
            sha256: member.sha256.0,
        });
    }

    extract_deflated_remote(client, ipsw_url, member, dest, cancel, options, on_progress).await
}

/// Extracts multiple members from the same remote IPSW concurrently over a single shared HTTP/2 `client`.
pub async fn extract_members_parallel<P>(
    client: &Client,
    ipsw_url: &Url,
    members: &[(&Member, &Path)],
    max_concurrent: usize,
    cancel: &AtomicBool,
    on_progress: P,
) -> Result<Vec<Written>>
where
    P: Fn(u64, u64) + Send + Sync,
{
    extract_members_parallel_with_options(
        client,
        ipsw_url,
        members,
        max_concurrent,
        cancel,
        ParallelOptions::default(),
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn extract_members_parallel_with_options<P>(
    client: &Client,
    ipsw_url: &Url,
    members: &[(&Member, &Path)],
    max_concurrent: usize,
    cancel: &AtomicBool,
    options: ParallelOptions,
    on_progress: P,
) -> Result<Vec<Written>>
where
    P: Fn(u64, u64) + Send + Sync,
{
    check_cancelled(cancel)?;
    if members.is_empty() {
        on_progress(0, 0);
        return Ok(Vec::new());
    }

    let total_bytes: u64 = members.iter().map(|(m, _)| m.size).sum();
    let agg = AggregateProgress::new(members.len(), total_bytes, &on_progress);
    agg.start();

    let next_idx = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Written>>> = Mutex::new(vec![None; members.len()]);
    let worker_count = max_concurrent.max(1).min(members.len());
    let mut workers: Vec<Pin<Box<dyn Future<Output = Result<()>> + Send + '_>>> = Vec::with_capacity(worker_count);

    for _ in 0..worker_count {
        let next_ref = &next_idx;
        let results_ref = &results;
        let agg_ref = &agg;
        workers.push(Box::pin(async move {
            loop {
                check_cancelled(cancel)?;
                let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                let Some(&(member, dest)) = members.get(idx) else {
                    break;
                };
                let written =
                    extract_member_with_options(client, ipsw_url, member, dest, cancel, options, |done, _| {
                        agg_ref.update(idx, done)
                    })
                    .await?;
                results_ref.lock().unwrap_or_else(|e| e.into_inner())[idx] = Some(written);
            }
            Ok(())
        }));
    }

    run_concurrent(workers).await?;
    agg.finish();
    let finished = results
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .map(|slot| slot.expect("every member slot is populated on success"))
        .collect();
    Ok(finished)
}

#[allow(clippy::too_many_arguments)]
async fn extract_deflated_remote<P>(
    client: &Client,
    ipsw_url: &Url,
    member: &Member,
    dest: &Path,
    cancel: &AtomicBool,
    options: ParallelOptions,
    on_progress: P,
) -> Result<Written>
where
    P: Fn(u64, u64) + Send + Sync,
{
    check_cancelled(cancel)?;
    if member.aea.is_some() {
        return Err(Error::Encrypted(member.member.clone()));
    }
    if member.stored_size == 0 {
        return Err(Error::Deflate {
            member: member.member.clone(),
            problem: "ends early".into(),
        });
    }
    let Some(last) = member.offset.checked_add(member.stored_size - 1) else {
        return Err(Error::Stored {
            member: member.member.clone(),
            got: 0,
            expected: member.stored_size,
        });
    };

    let part_path = part_path_of(dest);
    let mut guard = PartGuard::new(&part_path);
    let step_bytes = (member.size / 16).clamp(MIN_EMIT_STEP, MAX_EMIT_STEP);
    let mut last_emitted: Option<u64> = None;
    let mut last_emit_at = Instant::now();
    emit_monotonic(
        &on_progress,
        &mut last_emitted,
        &mut last_emit_at,
        0,
        member.size,
        step_bytes,
        true,
    );

    let mut attempt = 0usize;
    let written = loop {
        check_cancelled(cancel)?;
        let res = stream_deflated_attempt(
            client,
            ipsw_url,
            member,
            last,
            &part_path,
            dest,
            cancel,
            &on_progress,
            &mut last_emitted,
            &mut last_emit_at,
            step_bytes,
        )
        .await;
        match res {
            Ok(written) => break written,
            Err(err) if attempt < options.max_retries && is_retryable(&err) => {
                attempt += 1;
                sleep_cancelable(backoff_delay(options.retry_base_delay, attempt), cancel).await?;
            }
            Err(Error::Fetch(switch_fetch::Error::BodyLength { got, .. })) => {
                return Err(Error::Stored {
                    member: member.member.clone(),
                    got,
                    expected: member.stored_size,
                });
            }
            Err(err) => return Err(err),
        }
    };

    check_cancelled(cancel)?;
    tokio::fs::rename(&part_path, dest).await.map_err(Error::Write)?;
    guard.disarm();
    emit_monotonic(
        &on_progress,
        &mut last_emitted,
        &mut last_emit_at,
        member.size,
        member.size,
        step_bytes,
        true,
    );
    Ok(written)
}

#[allow(clippy::too_many_arguments)]
async fn stream_deflated_attempt<P>(
    client: &Client,
    ipsw_url: &Url,
    member: &Member,
    last: u64,
    part_path: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &P,
    last_emitted: &mut Option<u64>,
    last_emit_at: &mut Instant,
    step_bytes: u64,
) -> Result<Written>
where
    P: Fn(u64, u64) + Send + Sync,
{
    let (mut resp, is_partial) = send_range_or_fallback(client, ipsw_url, member.offset, last, cancel).await?;
    let mut skip_left = if is_partial { 0 } else { member.offset };
    if !is_partial
        && let Some(cl) = resp.content_length()
        && cl < member.offset.saturating_add(member.stored_size)
    {
        return Err(Error::Fetch(switch_fetch::Error::BodyLength {
            url: ipsw_url.to_string(),
            got: cl,
            expected: member.offset.saturating_add(member.stored_size),
        }));
    }

    let mut file = File::create(part_path).await.map_err(Error::Write)?;
    let mut stored_hasher = Sha256::new();
    let mut content_hasher = Sha256::new();
    let mut inflater = Decompress::new(false);
    let mut out_buf = vec![0u8; DEFLATE_OUT_BUF];
    let mut write_buf = Vec::with_capacity(WRITE_BUF_CAP);
    let mut stored_consumed = 0u64;
    let mut out_done = 0u64;
    let mut stream_ended = false;

    let bad = |problem: &str| Error::Deflate {
        member: member.member.clone(),
        problem: problem.to_owned(),
    };

    while let Some(chunk) = with_cancel(cancel, resp.chunk()).await?.map_err(|source| {
        Error::Fetch(switch_fetch::Error::Http {
            url: ipsw_url.to_string(),
            source,
        })
    })? {
        let mut slice = &chunk[..];
        if skip_left > 0 {
            let skip = skip_left.min(slice.len() as u64) as usize;
            skip_left -= skip as u64;
            slice = &slice[skip..];
        }
        if slice.is_empty() {
            continue;
        }
        if is_partial {
            if slice.len() as u64 > member.stored_size - stored_consumed {
                return Err(Error::Stored {
                    member: member.member.clone(),
                    got: stored_consumed + slice.len() as u64,
                    expected: member.stored_size,
                });
            }
        } else {
            let take = ((member.stored_size - stored_consumed) as usize).min(slice.len());
            slice = &slice[..take];
        }

        stored_hasher.update(slice);
        stored_consumed += slice.len() as u64;

        let mut pos = 0usize;
        while pos < slice.len() {
            check_cancelled(cancel)?;
            if stream_ended {
                return Err(bad("is followed by more bytes"));
            }
            let in_before = inflater.total_in();
            let out_before = inflater.total_out();
            let status = inflater
                .decompress(&slice[pos..], &mut out_buf, FlushDecompress::None)
                .map_err(|e| bad(&e.to_string()))?;
            let used = (inflater.total_in() - in_before) as usize;
            let made = (inflater.total_out() - out_before) as usize;
            pos += used;
            if made > 0 {
                content_hasher.update(&out_buf[..made]);
                write_buf.extend_from_slice(&out_buf[..made]);
                if write_buf.len() >= WRITE_BUF_CAP {
                    file.write_all(&write_buf).await.map_err(Error::Write)?;
                    write_buf.clear();
                }
                out_done += made as u64;
                emit_monotonic(
                    on_progress,
                    last_emitted,
                    last_emit_at,
                    out_done.min(member.size),
                    member.size,
                    step_bytes,
                    false,
                );
            }
            if status == Status::StreamEnd {
                stream_ended = true;
                if pos < slice.len() {
                    return Err(bad("is followed by more bytes"));
                }
            } else if used == 0 && made == 0 {
                return Err(bad("makes no progress"));
            }
        }

        if !is_partial && stored_consumed == member.stored_size {
            break;
        }
    }

    if stored_consumed != member.stored_size {
        return Err(Error::Fetch(switch_fetch::Error::BodyLength {
            url: ipsw_url.to_string(),
            got: stored_consumed,
            expected: member.stored_size,
        }));
    }

    while !stream_ended {
        check_cancelled(cancel)?;
        let out_before = inflater.total_out();
        let status = inflater
            .decompress(&[], &mut out_buf, FlushDecompress::None)
            .map_err(|e| bad(&e.to_string()))?;
        let made = (inflater.total_out() - out_before) as usize;
        if made > 0 {
            content_hasher.update(&out_buf[..made]);
            write_buf.extend_from_slice(&out_buf[..made]);
            if write_buf.len() >= WRITE_BUF_CAP {
                file.write_all(&write_buf).await.map_err(Error::Write)?;
                write_buf.clear();
            }
            out_done += made as u64;
            emit_monotonic(
                on_progress,
                last_emitted,
                last_emit_at,
                out_done.min(member.size),
                member.size,
                step_bytes,
                false,
            );
        }
        if status == Status::StreamEnd {
            stream_ended = true;
        } else if made == 0 {
            return Err(bad("ends early"));
        }
    }

    if !write_buf.is_empty() {
        file.write_all(&write_buf).await.map_err(Error::Write)?;
    }
    file.flush().await.map_err(Error::Write)?;
    file.sync_data().await.map_err(Error::Write)?;
    drop(file);

    let stored_digest: [u8; 32] = stored_hasher.finalize().into();
    if stored_digest != member.sha256.0 {
        return Err(Error::Fetch(switch_fetch::Error::HashMismatch {
            path: dest.to_owned(),
            got: hex::encode(stored_digest),
            expected: member.sha256.to_string(),
        }));
    }

    let content_digest: [u8; 32] = content_hasher.finalize().into();
    if out_done != member.size || content_digest != member.content_sha256.0 {
        return Err(Error::Content {
            member: member.member.clone(),
            got_len: out_done,
            got: hex::encode(content_digest),
            expected_len: member.size,
            expected: member.content_sha256.to_string(),
        });
    }

    Ok(Written {
        len: out_done,
        sha256: content_digest,
    })
}
