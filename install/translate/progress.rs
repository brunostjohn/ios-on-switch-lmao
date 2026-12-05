// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::Error;
use crate::role::Role;

const DEFAULT_SCAN_THROTTLE: Duration = Duration::from_millis(50);
const DEFAULT_ITEM_THROTTLE: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateStage {
    Walk,
    Macho,
    CacheMap,
    CachePlan,
    CacheApply,
    Finalize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslateProgress {
    pub role: Role,
    pub stage: TranslateStage,
    pub done: u64,
    pub total: Option<u64>,
    pub detail: String,
}

pub(crate) fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

pub(crate) fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), Error> {
    if is_cancelled(cancel) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

struct GateState {
    last_done: Option<u64>,
    last_emit: Option<Instant>,
}

impl GateState {
    fn new() -> Self {
        Self {
            last_done: None,
            last_emit: None,
        }
    }
}

fn elapsed_ms(since: Instant, now: Instant) -> u64 {
    now.saturating_duration_since(since).as_millis().min(u64::MAX as u128) as u64
}

pub(crate) struct ParScanProgress<'a, P: ?Sized> {
    role: Role,
    stage: TranslateStage,
    total: u64,
    done: AtomicU64,
    translated: AtomicU64,
    started: Instant,
    min_interval_ms: u64,
    next_emit_ms: AtomicU64,
    gate: Mutex<GateState>,
    on_progress: &'a P,
}

impl<'a, P: Fn(TranslateProgress) + Sync + ?Sized> ParScanProgress<'a, P> {
    pub(crate) fn new(role: Role, stage: TranslateStage, total: u64, on_progress: &'a P) -> Self {
        Self::create(role, stage, total, DEFAULT_SCAN_THROTTLE, on_progress)
    }

    #[cfg(test)]
    pub(crate) fn with_throttle(
        role: Role,
        stage: TranslateStage,
        total: u64,
        throttle: Duration,
        on_progress: &'a P,
    ) -> Self {
        Self::create(role, stage, total, throttle, on_progress)
    }

    fn create(role: Role, stage: TranslateStage, total: u64, throttle: Duration, on_progress: &'a P) -> Self {
        Self {
            role,
            stage,
            total,
            done: AtomicU64::new(0),
            translated: AtomicU64::new(0),
            started: Instant::now(),
            min_interval_ms: throttle.as_millis().min(u64::MAX as u128) as u64,
            next_emit_ms: AtomicU64::new(0),
            gate: Mutex::new(GateState::new()),
            on_progress,
        }
    }

    pub(crate) fn emit_initial(&self) {
        let mut gate = self.gate.lock().unwrap_or_else(|p| p.into_inner());
        if gate.last_done.is_some() {
            return;
        }
        let now = Instant::now();
        gate.last_done = Some(0);
        gate.last_emit = Some(now);
        self.next_emit_ms.store(
            elapsed_ms(self.started, now).saturating_add(self.min_interval_ms),
            Ordering::Relaxed,
        );
        (self.on_progress)(TranslateProgress {
            role: self.role,
            stage: self.stage,
            done: 0,
            total: Some(self.total),
            detail: format!("0/{} files", self.total),
        });
    }

    pub(crate) fn record(&self, was_translated: bool) {
        if was_translated {
            self.translated.fetch_add(1, Ordering::Relaxed);
        }
        // Release pairs with Acquire in `emit` so completed `translated` increments are visible at `done == total`.
        let done = self.done.fetch_add(1, Ordering::Release) + 1;
        let force = done >= self.total;
        if !force && self.min_interval_ms > 0 {
            let now_ms = elapsed_ms(self.started, Instant::now());
            if now_ms < self.next_emit_ms.load(Ordering::Relaxed) {
                return;
            }
        }
        self.emit(force);
    }

    pub(crate) fn finish(&self) {
        self.emit(true);
    }

    fn emit(&self, force: bool) {
        let mut gate = if force {
            self.gate.lock().unwrap_or_else(|p| p.into_inner())
        } else {
            match self.gate.try_lock() {
                Ok(g) => g,
                Err(_) => return,
            }
        };
        let current_done = self.done.load(Ordering::Acquire).min(self.total);
        if gate.last_done.is_some_and(|prev| current_done <= prev) {
            return;
        }
        let now = Instant::now();
        if !force
            && self.min_interval_ms > 0
            && gate
                .last_emit
                .is_some_and(|prev| elapsed_ms(prev, now) < self.min_interval_ms)
        {
            return;
        }
        let current_translated = self.translated.load(Ordering::Relaxed).min(current_done);
        gate.last_done = Some(current_done);
        gate.last_emit = Some(now);
        if self.min_interval_ms > 0 {
            self.next_emit_ms.store(
                elapsed_ms(self.started, now).saturating_add(self.min_interval_ms),
                Ordering::Relaxed,
            );
        }
        // Hold `gate` across `on_progress` so observers always receive strictly increasing `done` counts.
        (self.on_progress)(TranslateProgress {
            role: self.role,
            stage: self.stage,
            done: current_done,
            total: Some(self.total),
            detail: format!("{current_done}/{} files ({current_translated} translated)", self.total),
        });
    }
}

pub(crate) struct ParItemProgress<'a, P: ?Sized> {
    role: Role,
    stage: TranslateStage,
    total: u64,
    done: AtomicU64,
    started: Instant,
    min_interval_ms: u64,
    next_emit_ms: AtomicU64,
    gate: Mutex<GateState>,
    on_progress: &'a P,
}

impl<'a, P: Fn(TranslateProgress) + Sync + ?Sized> ParItemProgress<'a, P> {
    pub(crate) fn new(role: Role, stage: TranslateStage, total: u64, on_progress: &'a P) -> Self {
        Self::create(role, stage, total, DEFAULT_ITEM_THROTTLE, on_progress)
    }

    #[cfg(test)]
    pub(crate) fn with_throttle(
        role: Role,
        stage: TranslateStage,
        total: u64,
        throttle: Duration,
        on_progress: &'a P,
    ) -> Self {
        Self::create(role, stage, total, throttle, on_progress)
    }

    fn create(role: Role, stage: TranslateStage, total: u64, throttle: Duration, on_progress: &'a P) -> Self {
        Self {
            role,
            stage,
            total,
            done: AtomicU64::new(0),
            started: Instant::now(),
            min_interval_ms: throttle.as_millis().min(u64::MAX as u128) as u64,
            next_emit_ms: AtomicU64::new(0),
            gate: Mutex::new(GateState::new()),
            on_progress,
        }
    }

    pub(crate) fn emit_initial(&self, detail: &str) {
        let mut gate = self.gate.lock().unwrap_or_else(|p| p.into_inner());
        if gate.last_done.is_some() {
            return;
        }
        let now = Instant::now();
        gate.last_done = Some(0);
        gate.last_emit = Some(now);
        self.next_emit_ms.store(
            elapsed_ms(self.started, now).saturating_add(self.min_interval_ms),
            Ordering::Relaxed,
        );
        (self.on_progress)(TranslateProgress {
            role: self.role,
            stage: self.stage,
            done: 0,
            total: Some(self.total),
            detail: detail.to_owned(),
        });
    }

    pub(crate) fn record(&self, detail: &str) {
        let done = self.done.fetch_add(1, Ordering::AcqRel) + 1;
        let force = done >= self.total;
        if !force && self.min_interval_ms > 0 {
            let now_ms = elapsed_ms(self.started, Instant::now());
            if now_ms < self.next_emit_ms.load(Ordering::Relaxed) {
                return;
            }
        }
        let mut gate = if force {
            self.gate.lock().unwrap_or_else(|p| p.into_inner())
        } else {
            match self.gate.try_lock() {
                Ok(g) => g,
                Err(_) => return,
            }
        };
        let current_done = self.done.load(Ordering::Acquire).min(self.total);
        if gate.last_done.is_some_and(|prev| current_done <= prev) {
            return;
        }
        let now = Instant::now();
        if !force
            && self.min_interval_ms > 0
            && gate
                .last_emit
                .is_some_and(|prev| elapsed_ms(prev, now) < self.min_interval_ms)
        {
            return;
        }
        gate.last_done = Some(current_done);
        gate.last_emit = Some(now);
        if self.min_interval_ms > 0 {
            self.next_emit_ms.store(
                elapsed_ms(self.started, now).saturating_add(self.min_interval_ms),
                Ordering::Relaxed,
            );
        }
        (self.on_progress)(TranslateProgress {
            role: self.role,
            stage: self.stage,
            done: current_done,
            total: Some(self.total),
            detail: detail.to_owned(),
        });
    }
}
