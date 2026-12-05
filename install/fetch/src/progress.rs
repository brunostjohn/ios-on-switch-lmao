// SPDX-License-Identifier: GPL-3.0-or-later
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use reqwest::header::RANGE;
use reqwest::{Client, Response, StatusCode, Url};

use crate::error::{Error, Result, http};
use crate::range;

const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
const EMIT_INTERVAL_MS: u64 = 50;
const MIN_EMIT_STEP: u64 = 16 << 10;
const MAX_EMIT_STEP: u64 = 4 << 20;
const MAX_RETRY_DELAY: Duration = Duration::from_secs(10);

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

fn is_retryable_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

fn is_retryable_reqwest(err: &reqwest::Error) -> bool {
    if let Some(status) = err.status() {
        return is_retryable_status(status);
    }
    err.is_timeout() || err.is_connect() || err.is_body() || err.is_decode() || err.is_request()
}

pub(crate) fn is_retryable_error(err: &Error) -> bool {
    match err {
        Error::Status { status, .. } => StatusCode::from_u16(*status).is_ok_and(is_retryable_status),
        Error::Http { source, .. } => is_retryable_reqwest(source),
        Error::Body { .. } => true,
        Error::BodyLength { got, expected, .. } => got < expected,
        _ => false,
    }
}

pub(crate) fn backoff_delay(base: Duration, attempt: usize) -> Duration {
    let shift = attempt.saturating_sub(1).min(5) as u32;
    base.saturating_mul(1u32 << shift).min(MAX_RETRY_DELAY)
}

pub(crate) async fn send_range_with_retry(
    client: &Client,
    url: &Url,
    first: u64,
    last: u64,
    max_retries: usize,
    retry_base_delay: Duration,
    cancel: &AtomicBool,
) -> Result<Response> {
    let range_value = range::header(first, last);
    let mut attempt = 0usize;
    loop {
        check_cancelled(cancel)?;
        let send = client.get(url.clone()).header(RANGE, &range_value).send();
        let outcome = match with_cancel(cancel, send).await? {
            Ok(resp) => {
                let status = resp.status();
                if is_retryable_status(status) {
                    Err(Error::Status {
                        url: url.to_string(),
                        status: status.as_u16(),
                    })
                } else if matches!(
                    status,
                    StatusCode::PARTIAL_CONTENT | StatusCode::OK | StatusCode::NOT_IMPLEMENTED
                ) {
                    Ok(resp)
                } else {
                    return Err(Error::Status {
                        url: url.to_string(),
                        status: status.as_u16(),
                    });
                }
            }
            Err(source) => Err(http(url)(source)),
        };
        match outcome {
            Ok(resp) => return Ok(resp),
            Err(err) if attempt < max_retries && is_retryable_error(&err) => {
                attempt += 1;
                sleep_cancelable(backoff_delay(retry_base_delay, attempt), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}

pub(crate) async fn send_get_with_retry(
    client: &Client,
    url: &Url,
    max_retries: usize,
    retry_base_delay: Duration,
    cancel: &AtomicBool,
) -> Result<Response> {
    let mut attempt = 0usize;
    loop {
        check_cancelled(cancel)?;
        let send = client.get(url.clone()).send();
        let outcome = match with_cancel(cancel, send).await? {
            Ok(resp) => {
                let status = resp.status();
                if is_retryable_status(status) {
                    Err(Error::Status {
                        url: url.to_string(),
                        status: status.as_u16(),
                    })
                } else if status.is_success() {
                    Ok(resp)
                } else {
                    return Err(Error::Status {
                        url: url.to_string(),
                        status: status.as_u16(),
                    });
                }
            }
            Err(source) => Err(http(url)(source)),
        };
        match outcome {
            Ok(resp) => return Ok(resp),
            Err(err) if attempt < max_retries && is_retryable_error(&err) => {
                attempt += 1;
                sleep_cancelable(backoff_delay(retry_base_delay, attempt), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Lock-free byte accumulator with throttled, strictly monotonic callback delivery.
pub(crate) struct ProgressTracker<'a, F> {
    total: u64,
    step_bytes: u64,
    done: AtomicU64,
    last_emit_bytes: AtomicU64,
    last_emit_ms: AtomicU64,
    started: Instant,
    // Serializes callback invocation so out-of-order scheduling across workers cannot report a lower value.
    emit_gate: Mutex<Option<u64>>,
    on_bytes: &'a F,
}

impl<'a, F> ProgressTracker<'a, F>
where
    F: Fn(u64, u64) + Send + Sync,
{
    pub(crate) fn new(total: u64, on_bytes: &'a F) -> Self {
        Self {
            total,
            step_bytes: (total / 16).clamp(MIN_EMIT_STEP, MAX_EMIT_STEP),
            done: AtomicU64::new(0),
            last_emit_bytes: AtomicU64::new(0),
            last_emit_ms: AtomicU64::new(0),
            started: Instant::now(),
            emit_gate: Mutex::new(None),
            on_bytes,
        }
    }

    pub(crate) fn start(&self) {
        let mut gate = self.emit_gate.lock().unwrap_or_else(|e| e.into_inner());
        if gate.is_none() {
            *gate = Some(0);
            (self.on_bytes)(0, self.total);
        }
    }

    pub(crate) fn add(&self, delta: u64) {
        if delta == 0 {
            return;
        }
        let cur = self
            .done
            .fetch_add(delta, Ordering::Relaxed)
            .saturating_add(delta)
            .min(self.total);
        self.maybe_emit(cur);
    }

    pub(crate) fn set_at_least(&self, pos: u64) {
        let clamped = pos.min(self.total);
        let prev = self.done.fetch_max(clamped, Ordering::Relaxed);
        let cur = prev.max(clamped);
        if cur > prev {
            self.maybe_emit(cur);
        }
    }

    pub(crate) fn finish(&self) {
        let mut gate = self.emit_gate.lock().unwrap_or_else(|e| e.into_inner());
        self.done.store(self.total, Ordering::Relaxed);
        if gate.is_none_or(|emitted| self.total > emitted) {
            *gate = Some(self.total);
            self.last_emit_bytes.store(self.total, Ordering::Relaxed);
            (self.on_bytes)(self.total, self.total);
        }
    }

    fn maybe_emit(&self, cur: u64) {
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
            (self.on_bytes)(latest, self.total);
        }
    }
}

/// Polls a bounded set of non-`'static` worker futures concurrently, dropping all remaining futures on the first error.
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

/// Removes the temporary `.part` file on drop unless disarmed after atomic rename.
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
