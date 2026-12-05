// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

use serde::Serialize;
use serde_json::json;
use switch_session::{
    BackendRunEvent, InstallPlan, InstallerBackend, Mode as SessionMode, RunOutcome, RunStartRequest,
};

use crate::cli::{Cli, InstallArgs, LocalOverrideArgs, PartitionArgs, PlanArgs, ResumeArgs};
use crate::commands::plan_resolve::{
    ExecutionSpec, ResolvedPlan, build_concrete_execute_command, build_concrete_resume_command, check_write_gates,
    format_plan_human, infer_mode_for_target, resolve_plan,
};
use crate::commands::stream::{emit_human_progress, emit_stream_event};
use crate::commands::{ExecContext, build_backend};
use crate::envelope::{
    CliError, EXIT_CANCELLED, EXIT_GENERAL, OutputMode, SuccessPayload, emit_error, emit_success, make_meta,
};
use crate::validate::format_command;

#[derive(Clone, Debug, Serialize)]
pub struct ExecutionResult {
    pub status: String,
    pub dry_run: bool,
    pub mode: SessionMode,
    pub card_id: String,
    pub device_path: String,
    pub build_id: Option<String>,
    pub plan_hash: String,
    pub plan: InstallPlan,
    pub session_id: Option<String>,
    pub pid: Option<u32>,
    pub ejected: Option<bool>,
    pub resumed_journal: bool,
    pub partition_index: Option<u32>,
    pub partition_bytes: Option<u64>,
    pub preserved_note: Option<String>,
    pub log_path: Option<String>,
    pub next_commands: Vec<String>,
}

pub fn run_plan(args: &PlanArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    let inferred_mode = if let Some(m) = args.mode {
        SessionMode::from(m)
    } else if args.resume {
        SessionMode::Partition
    } else if args.ios_size.is_some() {
        SessionMode::PartitionAndInstall
    } else {
        infer_mode_for_target(args.card.as_deref(), args.image.as_deref(), ctx)
    };

    let spec = ExecutionSpec {
        command_name: "plan",
        mode: inferred_mode,
        card_selector: args.card.clone(),
        image_path: args.image.clone(),
        build_id: args.build.clone(),
        ios_size: args.ios_size,
        partition: args.partition,
        resume: args.resume,
        confirm_device: None,
        plan_hash: None,
        yes: false,
        no_eject: false,
        force_unmount: false,
        stream: false,
        wait: true,
        legacy_image_no_confirm: false,
        local: args.local.clone(),
    };

    let resolved = resolve_plan(&spec, ctx)?;
    let exec_cmd = build_concrete_execute_command(&spec, &resolved, ctx, false);
    let dry_cmd = build_concrete_execute_command(&spec, &resolved, ctx, true);
    let next_commands = vec![dry_cmd, exec_cmd];

    let human = format_plan_human(&resolved.plan, &resolved.card, resolved.build.as_ref(), false);
    let data = json!({
        "plan": resolved.plan,
        "card": resolved.card,
        "build": resolved.build,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human).with_quiet(resolved.plan.plan_hash))
}

pub fn run_install(args: &InstallArgs, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let mode = match args.mode {
        Some(m) => SessionMode::from(m),
        None if args.ios_size.is_some() => SessionMode::PartitionAndInstall,
        None => SessionMode::Install,
    };
    let spec = ExecutionSpec {
        command_name: "install",
        mode,
        card_selector: args.card.clone(),
        image_path: args.image.clone(),
        build_id: args.build.clone(),
        ios_size: args.ios_size,
        partition: args.partition,
        resume: args.resume,
        confirm_device: args.confirm_device.clone(),
        plan_hash: args.plan_hash.clone(),
        yes: args.yes,
        no_eject: args.no_eject,
        force_unmount: args.force_unmount,
        stream: args.stream,
        wait: args.wait,
        legacy_image_no_confirm: false,
        local: args.local.clone(),
    };
    execute_spec(&spec, ctx, out, err_out)
}

pub fn run_partition(args: &PartitionArgs, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let local = LocalOverrideArgs {
        cache_dir: args.cache_dir.clone(),
        log_file: args.log_file.clone(),
        ..LocalOverrideArgs::default()
    };
    let spec = ExecutionSpec {
        command_name: "partition",
        mode: SessionMode::Partition,
        card_selector: args.card.clone(),
        image_path: args.image.clone(),
        build_id: None,
        ios_size: args.ios_size,
        partition: None,
        resume: args.resume,
        confirm_device: args.confirm_device.clone(),
        plan_hash: args.plan_hash.clone(),
        yes: args.yes,
        no_eject: args.no_eject,
        force_unmount: args.force_unmount,
        stream: args.stream,
        wait: args.wait,
        legacy_image_no_confirm: false,
        local,
    };
    execute_spec(&spec, ctx, out, err_out)
}

pub fn run_resume(args: &ResumeArgs, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let local = LocalOverrideArgs {
        cache_dir: args.cache_dir.clone(),
        log_file: args.log_file.clone(),
        ..LocalOverrideArgs::default()
    };
    let spec = ExecutionSpec {
        command_name: "resume",
        mode: SessionMode::Partition,
        card_selector: args.card.clone(),
        image_path: args.image.clone(),
        build_id: None,
        ios_size: None,
        partition: None,
        resume: true,
        confirm_device: args.confirm_device.clone(),
        plan_hash: args.plan_hash.clone(),
        yes: args.yes,
        no_eject: args.no_eject,
        force_unmount: args.force_unmount,
        stream: args.stream,
        wait: args.wait,
        legacy_image_no_confirm: false,
        local,
    };
    execute_spec(&spec, ctx, out, err_out)
}

pub fn run_legacy(cli: &Cli, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let Some(mode) = cli.legacy.mode else {
        let err = CliError::usage("non-interactive mode requires --mode <install|partition|partition-and-install>")
            .with_hint("Use a subcommand like `plan`, `install`, or `partition`, or pass `--mode`.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["describe", "--json"])]);
        return ctx.emit_result("cli", Err(err), out, err_out);
    };
    let spec = ExecutionSpec {
        command_name: "install",
        mode: SessionMode::from(mode),
        card_selector: cli.legacy.card.clone(),
        image_path: cli.legacy.image.clone(),
        build_id: cli.legacy.build.clone(),
        ios_size: cli.legacy.ios_size,
        partition: cli.legacy.partition,
        resume: cli.legacy.resume,
        confirm_device: cli.legacy.confirm.clone(),
        plan_hash: None,
        yes: cli.legacy.yes,
        no_eject: cli.legacy.no_eject,
        force_unmount: cli.legacy.force_unmount,
        stream: false,
        wait: true,
        legacy_image_no_confirm: true,
        local: cli.legacy.local.clone(),
    };
    execute_spec(&spec, ctx, out, err_out)
}

pub fn run_background_worker(args: &crate::cli::WorkerArgs, ctx: &ExecContext, err_out: &mut dyn Write) -> u8 {
    crate::commands::worker::run_worker(args, ctx, err_out)
}

fn execute_spec(spec: &ExecutionSpec, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let resolved = match resolve_plan(spec, ctx) {
        Ok(r) => r,
        Err(err) => return ctx.emit_result(spec.command_name, Err(err), out, err_out),
    };

    if resolved.card.pending_journal.is_some() && !spec.resume && !ctx.dry_run {
        let resume_cmd = build_concrete_resume_command(spec, &resolved, ctx);
        let err = CliError::conflict(
            "pending_journal",
            format!(
                "target {} has an interrupted partition journal; resume it before installing",
                resolved.card.id
            ),
        )
        .with_hint("Run `resume` to finish the interrupted partition journal safely.")
        .with_context(json!({
            "card_id": resolved.card.id,
            "pending_journal": resolved.card.pending_journal,
        }))
        .with_next_commands(vec![resume_cmd]);
        return ctx.emit_result(spec.command_name, Err(err), out, err_out);
    }

    if let Some(expected_hash) = spec.plan_hash.as_deref()
        && expected_hash != resolved.plan.plan_hash
    {
        let refreshed_cmd = build_concrete_execute_command(spec, &resolved, ctx, false);
        let err = CliError::conflict(
            "plan_drift",
            format!(
                "plan_hash mismatch: expected {expected_hash}, current plan is {}",
                resolved.plan.plan_hash
            ),
        )
        .with_hint("The target card layout or build parameters changed since `plan`. Review the fresh plan below and re-run with the updated --plan-hash.")
        .with_context(json!({
            "expected_plan_hash": expected_hash,
            "actual_plan_hash": resolved.plan.plan_hash,
            "plan": resolved.plan,
        }))
        .with_next_commands(vec![refreshed_cmd]);
        return ctx.emit_result(spec.command_name, Err(err), out, err_out);
    }

    if ctx.dry_run {
        let exec_cmd = build_concrete_execute_command(spec, &resolved, ctx, false);
        let result = ExecutionResult {
            status: "dry_run".to_owned(),
            dry_run: true,
            mode: resolved.plan.mode,
            card_id: resolved.plan.card_id.clone(),
            device_path: resolved.plan.device_path.clone(),
            build_id: resolved.plan.build_id.clone(),
            plan_hash: resolved.plan.plan_hash.clone(),
            plan: resolved.plan.clone(),
            session_id: None,
            pid: None,
            ejected: None,
            resumed_journal: resolved.plan.resume_journal,
            partition_index: resolved.plan.partition_index,
            partition_bytes: resolved.plan.ios_size_bytes,
            preserved_note: None,
            log_path: None,
            next_commands: vec![exec_cmd],
        };
        let human = format_plan_human(&resolved.plan, &resolved.card, resolved.build.as_ref(), true);
        let payload =
            SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human).with_quiet(result.plan_hash);
        return ctx.emit_result(spec.command_name, Ok(payload), out, err_out);
    }

    if let Err(err) = check_write_gates(spec, &resolved, ctx) {
        return ctx.emit_result(spec.command_name, Err(err), out, err_out);
    }

    if cfg!(windows) && !resolved.card.is_image_file && !ctx.mock && !switch_disk::is_elevated() {
        if ctx.output_mode == OutputMode::Json || !ctx.is_stdout_tty {
            let err = CliError::permission(
                "elevation_required",
                "writing to a physical microSD card on Windows requires Administrator privileges",
            )
            .with_hint(
                "Re-run from an elevated Administrator terminal, target a local --image file, or launch the desktop GUI.",
            )
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["gui"])]);
            return ctx.emit_result(spec.command_name, Err(err), out, err_out);
        }
        match crate::win_console::relaunch_elevated_if_needed(&ctx.raw_args[1..]) {
            Ok(Some(code)) => return code as u8,
            Ok(None) => {}
            Err(msg) => {
                let err = CliError::permission("elevation_required", msg)
                    .with_hint("Run from an elevated Administrator terminal to write to a physical disk.");
                return ctx.emit_result(spec.command_name, Err(err), out, err_out);
            }
        }
    }

    if !spec.wait {
        return crate::commands::worker::spawn_detached_worker(spec, &resolved, ctx, out, err_out);
    }

    run_blocking(spec, resolved, ctx, out, err_out)
}

fn run_blocking(
    spec: &ExecutionSpec,
    resolved: ResolvedPlan,
    ctx: &ExecContext,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> u8 {
    let local = spec.local.to_local_overrides();
    let backend: Arc<dyn InstallerBackend> = if ctx.mock {
        match build_backend(ctx, local.clone(), spec.image_path.clone()) {
            Ok(b) => b,
            Err(err) => return ctx.emit_result(spec.command_name, Err(err), out, err_out),
        }
    } else if let Some(img) = spec.image_path.clone() {
        Arc::new(switch_session_live::LiveBackend::with_image(img, local.clone()))
    } else if let Some(cat) = resolved.catalog {
        Arc::new(switch_session_live::LiveBackend::with_catalog(cat, local.clone()))
    } else {
        Arc::new(switch_session_live::LiveBackend::new(local.clone()))
    };

    let (tx, rx) = mpsc::channel::<BackendRunEvent>();
    let req = RunStartRequest {
        plan: resolved.plan.clone(),
        confirm_token: spec.confirm_device.clone().unwrap_or_else(|| resolved.card.id.clone()),
        local,
        no_eject: spec.no_eject,
        force_unmount: spec.force_unmount,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    if let Err(err) = backend.start_run(
        req,
        cancel,
        Box::new(move |ev| {
            let _ = tx.send(ev);
        }),
    ) {
        return ctx.emit_result(
            spec.command_name,
            Err(CliError::general("start_failed", err.to_string())),
            out,
            err_out,
        );
    }

    let mut final_outcome: Option<RunOutcome> = None;
    for ev in rx {
        if spec.stream {
            emit_stream_event(&ev, out);
        } else if ctx.output_mode == OutputMode::Human && !ctx.quiet {
            emit_human_progress(&ev, err_out);
        }
        if let BackendRunEvent::Finished(outcome) = ev {
            final_outcome = Some(outcome);
            break;
        }
    }

    let verify_target = if resolved.card.is_image_file {
        resolved.card.device_path.as_str()
    } else {
        resolved.card.id.as_str()
    };
    let meta = make_meta(spec.command_name, ctx.started, false, ctx.mock, None, None);

    match final_outcome {
        Some(RunOutcome::Done {
            ejected,
            preserved_note,
            next_steps: _,
            log_path,
        }) => {
            let mut next_commands = Vec::new();
            if !ejected && resolved.plan.mode.needs_build() {
                next_commands.push(format_command(&ctx.invoked_bin, &["verify", verify_target, "--json"]));
            }
            let result = ExecutionResult {
                status: "completed".to_owned(),
                dry_run: false,
                mode: resolved.plan.mode,
                card_id: resolved.plan.card_id.clone(),
                device_path: resolved.plan.device_path.clone(),
                build_id: resolved.plan.build_id.clone(),
                plan_hash: resolved.plan.plan_hash.clone(),
                plan: resolved.plan.clone(),
                session_id: None,
                pid: Some(std::process::id()),
                ejected: Some(ejected),
                resumed_journal: resolved.plan.resume_journal,
                partition_index: resolved.plan.partition_index,
                partition_bytes: resolved.plan.ios_size_bytes,
                preserved_note: Some(preserved_note.clone()),
                log_path,
                next_commands,
            };
            let human = format!(
                "Completed {} on {} (ejected={ejected}). {preserved_note}",
                result.mode.cli_name(),
                result.card_id
            );
            let payload =
                SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human).with_quiet(result.status);
            emit_success(out, ctx.output_mode, ctx.quiet, &ctx.fields, payload, meta)
        }
        Some(RunOutcome::Cancelled { message, log_path }) => {
            let err = CliError::cancelled(message).with_context(json!({ "log_path": log_path }));
            emit_error(out, err_out, ctx.output_mode, err, meta);
            EXIT_CANCELLED
        }
        Some(RunOutcome::Failed {
            title,
            message,
            failed_stage,
            card_state,
            log_path,
        }) => {
            let err = CliError::general("run_failed", format!("{title}: {message}"))
                .with_hint(card_state.clone())
                .with_context(json!({
                    "failed_stage": failed_stage,
                    "card_state": card_state,
                    "log_path": log_path,
                }));
            emit_error(out, err_out, ctx.output_mode, err, meta);
            EXIT_GENERAL
        }
        _ => {
            let err = CliError::general("run_aborted", "worker exited without reporting a terminal outcome");
            emit_error(out, err_out, ctx.output_mode, err, meta);
            EXIT_GENERAL
        }
    }
}
