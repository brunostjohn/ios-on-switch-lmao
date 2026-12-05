// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::{EngineError, Result};
use crate::paths::RunLog;

const EMIT_INTERVAL: Duration = Duration::from_millis(75);
const EMA_TAU_SECS: f64 = 2.0;

#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_arc(flag: Arc<AtomicBool>) -> Self {
        Self { flag }
    }

    pub fn into_arc(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.flag)
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressUnit {
    Bytes,
    Items,
    Shaders,
    Clusters,
    Blocks,
    Percent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineStep {
    pub id: String,
    pub label: String,
}

impl EngineStep {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Done,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    SetSteps(Vec<EngineStep>),
    StepStarted {
        step_id: String,
        irreversible: bool,
    },
    StepProgress {
        step_id: String,
        unit: ProgressUnit,
        done: u64,
        total: Option<u64>,
        rate_per_sec: Option<f64>,
        eta_secs: Option<u64>,
        substage: Option<String>,
        detail: Option<String>,
    },
    StepFinished {
        step_id: String,
        outcome: StepOutcome,
        elapsed: Duration,
    },
    SetIrreversible(bool),
    Log(String),
}

pub trait ProgressSink: Send {
    fn emit(&mut self, event: EngineEvent);
}

#[derive(Default)]
pub struct NoopSink;

impl ProgressSink for NoopSink {
    fn emit(&mut self, _event: EngineEvent) {}
}

impl<F> ProgressSink for F
where
    F: FnMut(EngineEvent) + Send,
{
    fn emit(&mut self, event: EngineEvent) {
        self(event);
    }
}

struct EmaRate {
    unit: ProgressUnit,
    substage: Option<String>,
    last_time: Instant,
    last_done: u64,
    ema_rate: Option<f64>,
}

impl EmaRate {
    fn new(now: Instant, unit: ProgressUnit, substage: Option<String>, done: u64) -> Self {
        Self {
            unit,
            substage,
            last_time: now,
            last_done: done,
            ema_rate: None,
        }
    }

    fn update(&mut self, now: Instant, unit: ProgressUnit, substage: Option<&str>, done: u64) -> Option<f64> {
        let substage_changed = self.substage.as_deref() != substage;
        if self.unit != unit || substage_changed || done < self.last_done {
            *self = Self::new(now, unit, substage.map(str::to_owned), done);
            return None;
        }
        let dt = now.duration_since(self.last_time).as_secs_f64();
        if dt >= 0.05 {
            let delta = done.saturating_sub(self.last_done) as f64;
            let inst = delta / dt;
            let alpha = 1.0 - (-dt / EMA_TAU_SECS).exp();
            self.ema_rate = Some(match self.ema_rate {
                Some(prev) => prev + alpha * (inst - prev),
                None => inst,
            });
            self.last_time = now;
            self.last_done = done;
        }
        self.ema_rate
    }
}

pub struct EngineProgress<'a> {
    sink: &'a mut dyn ProgressSink,
    log: Option<RunLog>,
    cancel: CancelToken,
    irreversible: bool,
    active_step: Option<(String, Instant)>,
    last_emit: Instant,
    rate: Option<EmaRate>,
}

impl<'a> EngineProgress<'a> {
    pub fn new(sink: &'a mut dyn ProgressSink, log: Option<RunLog>, cancel: CancelToken) -> Self {
        Self {
            sink,
            log,
            cancel,
            irreversible: false,
            active_step: None,
            last_emit: Instant::now(),
            rate: None,
        }
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    /// Returns a cancel flag that stays false once irreversible card writes have started.
    pub fn active_cancel_arc(&self) -> Arc<AtomicBool> {
        if self.irreversible {
            Arc::new(AtomicBool::new(false))
        } else {
            self.cancel.into_arc()
        }
    }

    pub fn is_irreversible(&self) -> bool {
        self.irreversible
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.log.as_ref().map(|l| l.path().to_path_buf())
    }

    pub fn active_step_id(&self) -> Option<&str> {
        self.active_step.as_ref().map(|(id, _)| id.as_str())
    }

    /// Cancels only before irreversible card writes begin; once writing starts, finishing safely takes precedence.
    pub fn check_cancel(&self) -> Result<()> {
        if !self.irreversible && self.cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        Ok(())
    }

    pub fn set_steps(&mut self, steps: Vec<EngineStep>) {
        self.sink.emit(EngineEvent::SetSteps(steps));
    }

    pub fn set_irreversible(&mut self, flag: bool) {
        self.irreversible = flag;
        if flag {
            self.write_log("card writes started (irreversible)");
        }
        self.sink.emit(EngineEvent::SetIrreversible(flag));
    }

    pub fn log(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.write_log(&msg);
        self.sink.emit(EngineEvent::Log(msg));
    }

    pub fn reset_rate(&mut self) {
        self.rate = None;
    }

    pub fn start_step(&mut self, step_id: &str, irreversible: bool) -> Result<()> {
        self.check_cancel()?;
        if irreversible {
            self.irreversible = true;
        }
        let now = Instant::now();
        self.active_step = Some((step_id.to_owned(), now));
        self.last_emit = now.checked_sub(EMIT_INTERVAL).unwrap_or(now);
        self.rate = None;
        self.write_log(&format!("step start: {step_id} (irreversible={irreversible})"));
        self.sink.emit(EngineEvent::StepStarted {
            step_id: step_id.to_owned(),
            irreversible,
        });
        Ok(())
    }

    pub fn step_progress(
        &mut self,
        step_id: &str,
        done_bytes: u64,
        total_bytes: Option<u64>,
        detail: Option<String>,
        force: bool,
    ) {
        self.step_progress_rich(
            step_id,
            ProgressUnit::Bytes,
            done_bytes,
            total_bytes,
            None,
            detail,
            force,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_progress_rich(
        &mut self,
        step_id: &str,
        unit: ProgressUnit,
        done: u64,
        total: Option<u64>,
        substage: Option<String>,
        detail: Option<String>,
        force: bool,
    ) {
        let now = Instant::now();
        if !force && now.duration_since(self.last_emit) < EMIT_INTERVAL {
            return;
        }
        let rate_per_sec = match self.rate.as_mut() {
            Some(tracker) => tracker.update(now, unit, substage.as_deref(), done),
            None => {
                self.rate = Some(EmaRate::new(now, unit, substage.clone(), done));
                None
            }
        };
        let eta_secs = match (total, rate_per_sec) {
            (Some(t), _) if done >= t => Some(0),
            (Some(t), Some(r)) if r > 0.0 => Some(((t - done) as f64 / r).ceil() as u64),
            _ => None,
        };
        self.last_emit = now;
        self.sink.emit(EngineEvent::StepProgress {
            step_id: step_id.to_owned(),
            unit,
            done,
            total,
            rate_per_sec,
            eta_secs,
            substage,
            detail,
        });
    }

    pub fn finish_step(&mut self, step_id: &str, outcome: StepOutcome) {
        let elapsed = self
            .active_step
            .take()
            .filter(|(id, _)| id == step_id)
            .map_or(Duration::ZERO, |(_, t)| t.elapsed());
        self.rate = None;
        self.write_log(&format!("step finish: {step_id} ({outcome:?}, {:.2?})", elapsed));
        self.sink.emit(EngineEvent::StepFinished {
            step_id: step_id.to_owned(),
            outcome,
            elapsed,
        });
    }

    pub fn fail_active_step(&mut self) {
        if let Some((id, started)) = self.active_step.take() {
            let elapsed = started.elapsed();
            self.rate = None;
            self.write_log(&format!("step failed: {id} ({elapsed:.2?})"));
            self.sink.emit(EngineEvent::StepFinished {
                step_id: id,
                outcome: StepOutcome::Failed,
                elapsed,
            });
        }
    }

    fn write_log(&mut self, msg: &str) {
        if let Some(log) = &mut self.log {
            log.write_line(msg);
        }
    }
}

/// Lock-free gate for multi-threaded workers forwarding progress into `EngineProgress`.
/// Hot callers perform a single relaxed atomic timestamp check and only lock the mutex every ~75 ms or on forced edges.
pub struct ThrottledProgress<'a, 'p> {
    progress: Mutex<&'a mut EngineProgress<'p>>,
    started: Instant,
    last_emit_ms: AtomicU64,
}

impl<'a, 'p> ThrottledProgress<'a, 'p> {
    pub fn new(progress: &'a mut EngineProgress<'p>) -> Self {
        Self {
            progress: Mutex::new(progress),
            started: Instant::now(),
            last_emit_ms: AtomicU64::new(0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit(
        &self,
        step_id: &str,
        unit: ProgressUnit,
        done: u64,
        total: Option<u64>,
        substage: Option<String>,
        detail: Option<String>,
        force: bool,
    ) {
        let now_ms = self.started.elapsed().as_millis() as u64;
        if !force {
            let prev = self.last_emit_ms.load(Ordering::Relaxed);
            if prev != 0 && now_ms.saturating_sub(prev) < EMIT_INTERVAL.as_millis() as u64 {
                return;
            }
            if self
                .last_emit_ms
                .compare_exchange(prev, now_ms.max(1), Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
            {
                return;
            }
        } else {
            self.last_emit_ms.store(now_ms.max(1), Ordering::Relaxed);
        }
        if let Ok(mut guard) = self.progress.lock() {
            guard.step_progress_rich(step_id, unit, done, total, substage, detail, force);
        }
    }

    pub fn log(&self, msg: impl Into<String>) {
        if let Ok(mut guard) = self.progress.lock() {
            guard.log(msg);
        }
    }
}
