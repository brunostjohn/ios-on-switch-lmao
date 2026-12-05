// SPDX-License-Identifier: GPL-3.0-or-later
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_RANGE, HeaderMap, RANGE};
use reqwest::{Client, Response, StatusCode, Url};

use crate::error::{Error, Result};

const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
const EMIT_INTERVAL_MS: u64 = 50;
pub(crate) const MIN_EMIT_STEP: u64 = 16 << 10;
pub(crate) const MAX_EMIT_STEP: u64 = 4 << 20;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(10);

pub(crate) fn map_fetch_error(err: switch_fetch::Error) -> Error {
    match err {
        switch_fetch::Error::Cancelled => Error::Cancelled,
        other => Error::Fetch(other),
    }
}

pub(crate) fn check_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

async fn wait_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Acquire) {
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    }
}

pub(crate) async fn with_cancel<F, T>(cancel: &AtomicBool, fut: F) -> Result<T>
where
    F: Future<Output = T>,
{
    check_cancelled(cancel)?;
    tokio::select! {
        biased;
        () = wait_cancelled(cancel) => Err(Error::Cancelled),
        value = fut => Ok(value),
    }
}

pub(crate) async fn sleep_cancelable(duration: Duration, cancel: &AtomicBool) -> Result<()> {
    with_cancel(cancel, tokio::time::sleep(duration)).await
}

pub(crate) fn is_retryable(err: &Error) -> bool {
    let retry_status = |s: u16| matches!(s, 408 | 429 | 500 | 502 | 503 | 504);
    match err {
        Error::Fetch(switch_fetch::Error::Status { status, .. }) => retry_status(*status),
        Error::Fetch(switch_fetch::Error::Http { source, .. }) => {
            if let Some(status) = source.status() {
                return retry_status(status.as_u16());
            }
            source.is_timeout() || source.is_connect() || source.is_body() || source.is_decode() || source.is_request()
        }
        Error::Fetch(switch_fetch::Error::Body { .. }) => true,
        Error::Fetch(switch_fetch::Error::BodyLength { got, expected, .. }) => got < expected,
        _ => false,
    }
}

pub(crate) fn backoff_delay(base: Duration, attempt: usize) -> Duration {
    let shift = attempt.saturating_sub(1).min(5) as u32;
    base.saturating_mul(1u32 << shift).min(MAX_RETRY_DELAY)
}

pub(crate) fn emit_monotonic<P>(
    on_progress: &P,
    last_emitted: &mut Option<u64>,
    last_emit_at: &mut Instant,
    done: u64,
    total: u64,
    step_bytes: u64,
    force: bool,
) where
    P: Fn(u64, u64) + Send + Sync,
{
    let shown = done.min(total);
    let advances = last_emitted.is_none_or(|prev| shown > prev);
    if !advances {
        return;
    }
    let due = force
        || last_emitted.is_none()
        || shown >= last_emitted.unwrap_or(0).saturating_add(step_bytes)
        || last_emit_at.elapsed() >= Duration::from_millis(EMIT_INTERVAL_MS);
    if due {
        *last_emitted = Some(shown);
        *last_emit_at = Instant::now();
        on_progress(shown, total);
    }
}

pub(crate) struct AggregateProgress<'a, P> {
    total: u64,
    step_bytes: u64,
    per_member: Vec<AtomicU64>,
    done: AtomicU64,
    last_emit_bytes: AtomicU64,
    last_emit_ms: AtomicU64,
    started: Instant,
    emit_gate: Mutex<Option<u64>>,
    on_progress: &'a P,
}

impl<'a, P> AggregateProgress<'a, P>
where
    P: Fn(u64, u64) + Send + Sync,
{
    pub(crate) fn new(count: usize, total: u64, on_progress: &'a P) -> Self {
        let mut per_member = Vec::with_capacity(count);
        for _ in 0..count {
            per_member.push(AtomicU64::new(0));
        }
        Self {
            total,
            step_bytes: (total / 16).clamp(MIN_EMIT_STEP, MAX_EMIT_STEP),
            per_member,
            done: AtomicU64::new(0),
            last_emit_bytes: AtomicU64::new(0),
            last_emit_ms: AtomicU64::new(0),
            started: Instant::now(),
            emit_gate: Mutex::new(None),
            on_progress,
        }
    }

    pub(crate) fn start(&self) {
        let mut gate = self.emit_gate.lock().unwrap_or_else(|e| e.into_inner());
        if gate.is_none() {
            *gate = Some(0);
            (self.on_progress)(0, self.total);
        }
    }

    pub(crate) fn update(&self, idx: usize, member_done: u64) {
        let prev = self.per_member[idx].fetch_max(member_done, Ordering::Relaxed);
        if member_done <= prev {
            return;
        }
        let delta = member_done - prev;
        let cur = self
            .done
            .fetch_add(delta, Ordering::Relaxed)
            .saturating_add(delta)
            .min(self.total);
        let now_ms = self.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let prev_bytes = self.last_emit_bytes.load(Ordering::Relaxed);
        let prev_ms = self.last_emit_ms.load(Ordering::Relaxed);
        let due = cur >= prev_bytes.saturating_add(self.step_bytes)
            || (cur > prev_bytes && now_ms.saturating_sub(prev_ms) >= EMIT_INTERVAL_MS);
        if !due {
            return;
        }
        let Ok(mut gate) = self.emit_gate.try_lock() else {
            return;
        };
        let latest = self.done.load(Ordering::Relaxed).min(self.total);
        if gate.is_none_or(|emitted| latest > emitted) {
            *gate = Some(latest);
            self.last_emit_bytes.store(latest, Ordering::Relaxed);
            self.last_emit_ms.store(now_ms, Ordering::Relaxed);
            (self.on_progress)(latest, self.total);
        }
    }

    pub(crate) fn finish(&self) {
        let mut gate = self.emit_gate.lock().unwrap_or_else(|e| e.into_inner());
        self.done.store(self.total, Ordering::Relaxed);
        if gate.is_none_or(|emitted| self.total > emitted) {
            *gate = Some(self.total);
            self.last_emit_bytes.store(self.total, Ordering::Relaxed);
            (self.on_progress)(self.total, self.total);
        }
    }
}

pub(crate) async fn run_concurrent<'a>(futs: Vec<Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>>) -> Result<()> {
    let mut slots: Vec<Option<Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>>> =
        futs.into_iter().map(Some).collect();
    let mut remaining = slots.len();
    if remaining == 0 {
        return Ok(());
    }
    std::future::poll_fn(move |cx: &mut Context<'_>| {
        let mut failed = None;
        for slot in &mut slots {
            let Some(fut) = slot.as_mut() else {
                continue;
            };
            match fut.as_mut().poll(cx) {
                Poll::Pending => {}
                Poll::Ready(Ok(())) => {
                    *slot = None;
                    remaining -= 1;
                }
                Poll::Ready(Err(err)) => {
                    failed = Some(err);
                    break;
                }
            }
        }
        if let Some(err) = failed {
            slots.clear();
            return Poll::Ready(Err(err));
        }
        if remaining == 0 {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    })
    .await
}

pub(crate) async fn send_range_or_fallback(
    client: &Client,
    url: &Url,
    first: u64,
    last: u64,
    cancel: &AtomicBool,
) -> Result<(Response, bool)> {
    let range_header = format!("bytes={first}-{last}");
    let resp = with_cancel(cancel, client.get(url.clone()).header(RANGE, range_header).send())
        .await?
        .map_err(|source| {
            Error::Fetch(switch_fetch::Error::Http {
                url: url.to_string(),
                source,
            })
        })?;
    match resp.status() {
        StatusCode::PARTIAL_CONTENT => {
            verify_content_range(url, resp.headers(), first, last)?;
            Ok((resp, true))
        }
        StatusCode::OK => Ok((resp, false)),
        StatusCode::NOT_IMPLEMENTED => {
            let full = with_cancel(cancel, client.get(url.clone()).send())
                .await?
                .map_err(|source| {
                    Error::Fetch(switch_fetch::Error::Http {
                        url: url.to_string(),
                        source,
                    })
                })?;
            if full.status() == StatusCode::OK {
                Ok((full, false))
            } else {
                Err(Error::Fetch(switch_fetch::Error::Status {
                    url: url.to_string(),
                    status: full.status().as_u16(),
                }))
            }
        }
        status => Err(Error::Fetch(switch_fetch::Error::Status {
            url: url.to_string(),
            status: status.as_u16(),
        })),
    }
}

fn verify_content_range(url: &Url, headers: &HeaderMap, first: u64, last: u64) -> Result<()> {
    let raw = headers.get(CONTENT_RANGE).and_then(|v| v.to_str().ok());
    let matched = raw.and_then(|value| {
        let (span, _) = value.strip_prefix("bytes ")?.split_once('/')?;
        let (a, b) = span.split_once('-')?;
        Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))
    });
    match matched {
        Some((a, b)) if a == first && b == last => Ok(()),
        _ => Err(Error::Fetch(switch_fetch::Error::ContentRange {
            url: url.to_string(),
            got: raw.map(str::to_owned),
            first,
            last,
        })),
    }
}

pub(crate) fn part_path_of(dest: &Path) -> PathBuf {
    let mut path = dest.as_os_str().to_owned();
    path.push(".part");
    PathBuf::from(path)
}

pub(crate) struct PartGuard<'a> {
    path: &'a Path,
    active: bool,
}

impl<'a> PartGuard<'a> {
    pub(crate) fn new(path: &'a Path) -> Self {
        Self { path, active: true }
    }

    pub(crate) fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for PartGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = std::fs::remove_file(self.path);
        }
    }
}
