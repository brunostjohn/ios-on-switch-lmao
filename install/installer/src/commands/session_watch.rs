// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::Write;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use switch_ipc::{IpcClient, IpcError};
use switch_session::{RunOutcome, SessionEvent, SessionSnapshot};

use crate::cli::WaitArgs;
use crate::commands::ExecContext;
use crate::envelope::{
    CliError, EXIT_CANCELLED, EXIT_CONFLICT, EXIT_GENERAL, EXIT_OK, EXIT_PERMISSION, OutputMode, SuccessPayload,
    emit_error, emit_success, make_meta,
};
use crate::validate::format_command;

pub fn allow_mock_session(session_id: Option<&str>, ctx: &ExecContext) -> bool {
    ctx.mock || session_id.is_some_and(|s| s.starts_with("dev-"))
}

pub fn run_session_watch(
    session_id: Option<&str>,
    from_log_seq: u64,
    until_done: bool,
    ctx: &ExecContext,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> u8 {
    let allow_mock = allow_mock_session(session_id, ctx);
    let (mut client, _) = match IpcClient::connect(session_id, allow_mock, "cli-watch") {
        Ok(pair) => pair,
        Err(e) => return ctx.emit_result("session watch", Err(map_ipc_error(e, session_id, ctx)), out, err_out),
    };
    let sid = client.info().session_id.clone();
    if let Err(e) = client.subscribe(from_log_seq) {
        return ctx.emit_result("session watch", Err(map_ipc_error(e, Some(&sid), ctx)), out, err_out);
    }

    loop {
        match client.next_event() {
            Ok(Some(ev)) => {
                if ctx.output_mode == OutputMode::Human {
                    write_human_session_event(&ev, out);
                } else {
                    let _ = serde_json::to_writer(&mut *out, &ev);
                    let _ = writeln!(out);
                    let _ = out.flush();
                }
                if until_done && let Some(code) = terminal_code_from_event(&ev) {
                    return code;
                }
            }
            Ok(None) => return EXIT_OK,
            Err(e) => {
                return ctx.emit_result("session watch", Err(map_ipc_error(e, Some(&sid), ctx)), out, err_out);
            }
        }
    }
}

pub fn run_wait(args: &WaitArgs, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let allow_mock = allow_mock_session(args.session.as_deref(), ctx);
    let (mut client, initial) = match IpcClient::connect(args.session.as_deref(), allow_mock, "cli-wait") {
        Ok(pair) => pair,
        Err(e) => {
            return ctx.emit_result(
                "wait",
                Err(map_ipc_error(e, args.session.as_deref(), ctx)),
                out,
                err_out,
            );
        }
    };
    let sid = client.info().session_id.clone();

    if let Some(code) = terminal_code_from_snapshot(&initial) {
        return emit_wait_terminal(&sid, initial, code, ctx, out, err_out);
    }

    if let Err(e) = client.subscribe(0) {
        return ctx.emit_result("wait", Err(map_ipc_error(e, Some(&sid), ctx)), out, err_out);
    }

    let (tx, rx) = mpsc::channel::<Result<Option<SessionEvent>, IpcError>>();
    thread::spawn(move || {
        loop {
            match client.next_event() {
                Ok(Some(ev)) => {
                    if tx.send(Ok(Some(ev))).is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = tx.send(Ok(None));
                    break;
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });

    let deadline = args.timeout.map(|secs| Instant::now() + Duration::from_secs(secs));
    let mut last_snapshot = initial;

    loop {
        let received = match deadline {
            Some(dl) => {
                let Some(rem) = dl.checked_duration_since(Instant::now()) else {
                    return emit_wait_timeout(&sid, &last_snapshot, args.timeout.unwrap_or(0), ctx, out, err_out);
                };
                match rx.recv_timeout(rem) {
                    Ok(msg) => msg,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        return emit_wait_timeout(&sid, &last_snapshot, args.timeout.unwrap_or(0), ctx, out, err_out);
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => Ok(None),
                }
            }
            None => match rx.recv() {
                Ok(msg) => msg,
                Err(_) => Ok(None),
            },
        };

        match received {
            Ok(Some(ev)) => {
                if args.stream {
                    let _ = serde_json::to_writer(&mut *out, &ev);
                    let _ = writeln!(out);
                    let _ = out.flush();
                }
                match &ev {
                    SessionEvent::Snapshot { snapshot } | SessionEvent::StateChanged { snapshot, .. } => {
                        last_snapshot = (**snapshot).clone();
                        if let Some(code) = terminal_code_from_snapshot(&last_snapshot) {
                            return emit_wait_terminal(&sid, last_snapshot, code, ctx, out, err_out);
                        }
                    }
                    _ => {}
                }
            }
            Ok(None) => {
                if let Some(code) = terminal_code_from_snapshot(&last_snapshot) {
                    return emit_wait_terminal(&sid, last_snapshot, code, ctx, out, err_out);
                }
                let err = CliError::transient(
                    "session_disconnected",
                    format!("session {sid} disconnected before reaching a terminal state"),
                )
                .with_session(Some(sid), Some(last_snapshot.revision));
                return ctx.emit_result("wait", Err(err), out, err_out);
            }
            Err(e) => {
                return ctx.emit_result("wait", Err(map_ipc_error(e, Some(&sid), ctx)), out, err_out);
            }
        }
    }
}

pub fn map_ipc_error(err: IpcError, session_id: Option<&str>, ctx: &ExecContext) -> CliError {
    match err {
        IpcError::NoSession => CliError::not_found("session_not_found", "no active installer session found")
            .with_hint("Start the GUI or TUI first, or pass --include-mock when listing dev sessions.")
            .with_next_commands(vec![
                format_command(&ctx.invoked_bin, &["session", "list", "--json"]),
                format_command(&ctx.invoked_bin, &["gui"]),
            ]),
        IpcError::SessionNotFound(id) => CliError::not_found("session_not_found", format!("session {id:?} not found"))
            .with_hint("Run `session list --json` to find active session IDs.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["session", "list", "--json"])]),
        IpcError::Remote {
            code,
            message,
            retryable,
            current_revision,
        } => {
            let (exit_code, mapped_code, hint) = match code.as_str() {
                "revision_conflict" => (
                    EXIT_CONFLICT,
                    "revision_conflict",
                    "The session state changed concurrently. Read `session status` and retry with the new revision.",
                ),
                "plan_hash_mismatch" => (
                    EXIT_CONFLICT,
                    "plan_drift",
                    "The session plan changed. Read `session status` to get the fresh plan_hash.",
                ),
                "confirmation_mismatch" => (
                    EXIT_PERMISSION,
                    "confirmation_mismatch",
                    "Pass the exact target card id via --confirm-device.",
                ),
                "irreversible_cancel" => (
                    EXIT_CONFLICT,
                    "irreversible_cancel",
                    "Card writes have already started and cannot be safely cancelled.",
                ),
                "invalid_transition" => (
                    EXIT_CONFLICT,
                    "invalid_transition",
                    "Inspect the current session step and selections with `session status`.",
                ),
                _ => (EXIT_GENERAL, code.as_str(), ""),
            };
            let next = match session_id {
                Some(sid) => vec![format_command(
                    &ctx.invoked_bin,
                    &["session", "status", "--session", sid, "--json"],
                )],
                None => vec![format_command(&ctx.invoked_bin, &["session", "status", "--json"])],
            };
            CliError::new(exit_code, mapped_code, message)
                .with_retryable(retryable)
                .with_hint(hint)
                .with_context(json!({
                    "session_id": session_id,
                    "current_revision": current_revision,
                }))
                .with_next_commands(next)
                .with_session(session_id.map(str::to_owned), current_revision)
        }
        IpcError::Io(io_err) => CliError::transient("ipc_io_error", io_err.to_string())
            .with_hint("Check whether the session process is still running with `session list --json`.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["session", "list", "--json"])]),
        IpcError::Protocol(msg) => CliError::general("ipc_protocol_error", msg),
    }
}

fn emit_wait_terminal(
    sid: &str,
    snapshot: SessionSnapshot,
    code: u8,
    ctx: &ExecContext,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> u8 {
    let rev = snapshot.revision;
    let outcome = snapshot.run.as_ref().map(|r| r.outcome.clone());
    let final_state = match &outcome {
        Some(RunOutcome::Done { .. }) => "done",
        Some(RunOutcome::Cancelled { .. }) => "cancelled",
        Some(RunOutcome::Failed { .. }) => "failed",
        _ => "unknown",
    };
    let meta = make_meta(
        "wait",
        ctx.started,
        ctx.dry_run,
        ctx.mock,
        Some(sid.to_owned()),
        Some(rev),
    );
    if code == EXIT_OK {
        let data = json!({
            "session_id": sid,
            "revision": rev,
            "is_terminal": true,
            "final_state": final_state,
            "outcome": outcome,
            "snapshot": snapshot,
        });
        let human = format!("Session {sid} finished ({final_state}).");
        let payload = SuccessPayload::new(data, human)
            .with_quiet(final_state)
            .with_session(Some(sid.to_owned()), Some(rev));
        emit_success(out, ctx.output_mode, ctx.quiet, &ctx.fields, payload, meta)
    } else if code == EXIT_CANCELLED {
        let msg = match &outcome {
            Some(RunOutcome::Cancelled { message, .. }) => message.clone(),
            _ => "session run was cancelled".to_owned(),
        };
        let err = CliError::cancelled(msg)
            .with_context(json!({ "is_terminal": true, "final_state": final_state, "outcome": outcome }))
            .with_session(Some(sid.to_owned()), Some(rev));
        emit_error(out, err_out, ctx.output_mode, err, meta)
    } else {
        let (msg, hint) = match &outcome {
            Some(RunOutcome::Failed {
                title,
                message,
                card_state,
                ..
            }) => (format!("{title}: {message}"), card_state.clone()),
            _ => ("session run failed".to_owned(), String::new()),
        };
        let err = CliError::general("run_failed", msg)
            .with_hint(hint)
            .with_context(json!({ "is_terminal": true, "final_state": final_state, "outcome": outcome }))
            .with_session(Some(sid.to_owned()), Some(rev));
        emit_error(out, err_out, ctx.output_mode, err, meta)
    }
}

fn emit_wait_timeout(
    sid: &str,
    snapshot: &SessionSnapshot,
    timeout_secs: u64,
    ctx: &ExecContext,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> u8 {
    let err = CliError::transient(
        "timeout",
        format!("timed out after {timeout_secs}s waiting for session {sid}"),
    )
    .with_hint("The session is still running. Re-run `wait` or stream live progress with `session watch`.")
    .with_context(json!({
        "session_id": sid,
        "is_terminal": false,
        "revision": snapshot.revision,
        "step": snapshot.step,
    }))
    .with_next_commands(vec![
        format_command(&ctx.invoked_bin, &["wait", "--session", sid, "--json"]),
        format_command(&ctx.invoked_bin, &["status", "--session", sid, "--json"]),
    ])
    .with_session(Some(sid.to_owned()), Some(snapshot.revision));
    let meta = make_meta(
        "wait",
        ctx.started,
        ctx.dry_run,
        ctx.mock,
        Some(sid.to_owned()),
        Some(snapshot.revision),
    );
    emit_error(out, err_out, ctx.output_mode, err, meta)
}

fn terminal_code_from_event(ev: &SessionEvent) -> Option<u8> {
    match ev {
        SessionEvent::Snapshot { snapshot } | SessionEvent::StateChanged { snapshot, .. } => {
            terminal_code_from_snapshot(snapshot)
        }
        _ => None,
    }
}

fn terminal_code_from_snapshot(snap: &SessionSnapshot) -> Option<u8> {
    let run = snap.run.as_ref()?;
    match run.outcome {
        RunOutcome::Running => None,
        RunOutcome::Done { .. } => Some(EXIT_OK),
        RunOutcome::Cancelled { .. } => Some(EXIT_CANCELLED),
        RunOutcome::Failed { .. } => Some(EXIT_GENERAL),
    }
}

fn write_human_session_event(ev: &SessionEvent, out: &mut dyn Write) {
    match ev {
        SessionEvent::Snapshot { snapshot } => {
            let _ = writeln!(out, "[snapshot rev={}] step={:?}", snapshot.revision, snapshot.step);
        }
        SessionEvent::StateChanged { revision, step, .. } => {
            let _ = writeln!(out, "[state rev={revision}] step={step:?}");
        }
        SessionEvent::RunProgress {
            stage_id,
            done,
            total,
            detail,
            ..
        } => {
            let d = detail.as_deref().unwrap_or("");
            match total {
                Some(t) if *t > 0 => {
                    let pct = (*done as f64 / *t as f64 * 100.0).min(100.0);
                    let _ = writeln!(out, "[progress {stage_id}] {pct:5.1}% ({done}/{t}) {d}");
                }
                _ => {
                    let _ = writeln!(out, "[progress {stage_id}] {done} {d}");
                }
            }
        }
        SessionEvent::LogAppended { entry, .. } => {
            let _ = writeln!(out, "[log #{}] {}", entry.seq, entry.message);
        }
        SessionEvent::ClientsChanged {
            revision,
            connected_clients,
        } => {
            let _ = writeln!(out, "[clients rev={revision}] connected={connected_clients}");
        }
    }
    let _ = out.flush();
}
