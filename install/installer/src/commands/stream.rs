// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::Write;

use serde_json::json;
use switch_session::BackendRunEvent;

pub fn emit_stream_event(ev: &BackendRunEvent, out: &mut dyn Write) {
    let val = match ev {
        BackendRunEvent::SetStages(stages) => json!({ "event": "stages", "stages": stages }),
        BackendRunEvent::StageStarted { stage_id, irreversible } => {
            json!({ "event": "stage_started", "stage_id": stage_id, "irreversible": irreversible })
        }
        BackendRunEvent::StageProgress {
            stage_id,
            done,
            total,
            unit,
            rate_per_sec,
            eta_secs,
            substage,
            detail,
            elapsed_ms,
        } => json!({
            "event": "stage_progress",
            "stage_id": stage_id,
            "done": done,
            "total": total,
            "unit": unit,
            "rate_per_sec": rate_per_sec,
            "eta_secs": eta_secs,
            "substage": substage,
            "detail": detail,
            "elapsed_ms": elapsed_ms,
        }),
        BackendRunEvent::StageFinished {
            stage_id,
            status,
            elapsed_ms,
        } => json!({
            "event": "stage_finished",
            "stage_id": stage_id,
            "status": status,
            "elapsed_ms": elapsed_ms,
        }),
        BackendRunEvent::SetIrreversible(flag) => json!({ "event": "irreversible", "value": flag }),
        BackendRunEvent::Log {
            level,
            stage_id,
            message,
        } => json!({
            "event": "log",
            "level": level,
            "stage_id": stage_id,
            "message": message,
        }),
        BackendRunEvent::Finished(outcome) => json!({ "event": "finished", "outcome": outcome }),
    };
    let _ = serde_json::to_writer(&mut *out, &val);
    let _ = writeln!(out);
    let _ = out.flush();
}

pub fn emit_human_progress(ev: &BackendRunEvent, err_out: &mut dyn Write) {
    match ev {
        BackendRunEvent::StageStarted { stage_id, irreversible } => {
            if *irreversible {
                let _ = writeln!(err_out, "==> {stage_id} (writing to target)");
            } else {
                let _ = writeln!(err_out, "==> {stage_id}");
            }
        }
        BackendRunEvent::StageFinished {
            stage_id,
            status,
            elapsed_ms,
        } => {
            let _ = writeln!(err_out, "<== {stage_id}: {status:?} ({elapsed_ms} ms)");
        }
        BackendRunEvent::SetIrreversible(true) => {
            let _ = writeln!(err_out, "*** Card writes started (irreversible)");
        }
        BackendRunEvent::Log { message, .. } => {
            let _ = writeln!(err_out, "    {message}");
        }
        _ => {}
    }
    let _ = err_out.flush();
}
