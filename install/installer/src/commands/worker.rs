// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::Write;
use std::process::{Command as ProcessCommand, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use switch_ipc::{IpcServer, list_sessions};
use switch_session::{InstallerController, Mode as SessionMode, RunOutcome, SessionCommand, SessionEvent};

use crate::cli::WorkerArgs;
use crate::commands::plan_exec::ExecutionResult;
use crate::commands::plan_resolve::{ExecutionSpec, ResolvedPlan};
use crate::commands::{ExecContext, build_backend};
use crate::envelope::{CliError, EXIT_CANCELLED, EXIT_GENERAL, EXIT_OK, SuccessPayload, VERSION};
use crate::validate::format_command;

pub fn spawn_detached_worker(
    spec: &ExecutionSpec,
    resolved: &ResolvedPlan,
    ctx: &ExecContext,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> u8 {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            return ctx.emit_result(
                spec.command_name,
                Err(CliError::general("spawn_failed", format!("resolve current_exe: {e}"))),
                out,
                err_out,
            );
        }
    };

    let session_id = next_session_id(ctx.mock);
    let mut cmd = ProcessCommand::new(exe);
    cmd.arg("__run-worker")
        .arg("--session-id")
        .arg(&session_id)
        .arg("--mode")
        .arg(resolved.plan.mode.cli_name())
        .arg("--confirm-device")
        .arg(spec.confirm_device.as_deref().unwrap_or(&resolved.card.id));
    if ctx.mock {
        cmd.arg("--mock");
    }
    if resolved.card.is_image_file {
        cmd.arg("--image").arg(&resolved.card.device_path);
    } else {
        cmd.arg("--card").arg(&resolved.card.id);
    }
    if let Some(build_id) = &resolved.plan.build_id {
        cmd.arg("--build").arg(build_id);
    }
    if let Some(size) = resolved.plan.ios_size_bytes {
        cmd.arg("--ios-size").arg(size.to_string());
    }
    if let Some(part) = resolved.plan.partition_index {
        cmd.arg("--partition").arg(part.to_string());
    }
    if resolved.plan.resume_journal {
        cmd.arg("--resume");
    }
    cmd.arg("--plan-hash").arg(&resolved.plan.plan_hash);
    if spec.no_eject {
        cmd.arg("--no-eject");
    }
    if spec.force_unmount {
        cmd.arg("--force-unmount");
    }
    append_local_override_args(&mut cmd, &spec.local);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return ctx.emit_result(
                spec.command_name,
                Err(CliError::general(
                    "spawn_failed",
                    format!("failed to spawn detached installer worker: {e}"),
                )),
                out,
                err_out,
            );
        }
    };
    let pid = child.id();

    // Wait briefly until the child's IPC session is registered (or the child exits early).
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ready = false;
    while Instant::now() < deadline {
        if list_sessions(ctx.mock)
            .unwrap_or_default()
            .iter()
            .any(|s| s.session_id == session_id)
        {
            ready = true;
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return ctx.emit_result(
                spec.command_name,
                Err(CliError::general(
                    "worker_exited_early",
                    format!("background worker exited early with status {status}"),
                )),
                out,
                err_out,
            );
        }
        thread::sleep(Duration::from_millis(25));
    }

    let next_commands = vec![
        format_command(&ctx.invoked_bin, &["status", "--session", &session_id, "--json"]),
        format_command(&ctx.invoked_bin, &["wait", "--session", &session_id, "--json"]),
        format_command(
            &ctx.invoked_bin,
            &["session", "watch", "--session", &session_id, "--until-done"],
        ),
    ];
    let result = ExecutionResult {
        status: if ready { "started" } else { "starting" }.to_owned(),
        dry_run: false,
        mode: resolved.plan.mode,
        card_id: resolved.plan.card_id.clone(),
        device_path: resolved.plan.device_path.clone(),
        build_id: resolved.plan.build_id.clone(),
        plan_hash: resolved.plan.plan_hash.clone(),
        plan: resolved.plan.clone(),
        session_id: Some(session_id.clone()),
        pid: Some(pid),
        ejected: None,
        resumed_journal: resolved.plan.resume_journal,
        partition_index: resolved.plan.partition_index,
        partition_bytes: resolved.plan.ios_size_bytes,
        preserved_note: None,
        log_path: None,
        next_commands,
    };
    let human = format!(
        "Started detached session {session_id} (pid {pid}, plan_hash {}).",
        result.plan_hash
    );
    let payload = SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human)
        .with_quiet(session_id.clone())
        .with_session(Some(session_id), Some(1));
    ctx.emit_result(spec.command_name, Ok(payload), out, err_out)
}

pub fn run_worker(args: &WorkerArgs, ctx: &ExecContext, err_out: &mut dyn Write) -> u8 {
    let local = args.local.to_local_overrides();
    let backend = match build_backend(ctx, local.clone(), args.image.clone()) {
        Ok(b) => b,
        Err(e) => {
            let _ = writeln!(err_out, "worker backend error: {}", e.message);
            return e.exit_code;
        }
    };
    let controller = InstallerController::new(backend, &args.session_id, VERSION, local.clone());
    controller.set_local_overrides(local, args.no_eject, args.force_unmount);

    let _server = match IpcServer::bind(controller.clone()) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(err_out, "worker ipc bind failed: {e}");
            return EXIT_GENERAL;
        }
    };

    if let Some(card) = args.card.as_deref()
        && let Err(e) = controller.dispatch(
            None,
            SessionCommand::SelectCard {
                card_id: card.to_owned(),
            },
        )
    {
        let _ = writeln!(err_out, "worker select card failed: {e}");
        return EXIT_GENERAL;
    }

    if args.resume {
        let card_id = controller
            .snapshot()
            .selected_card_id
            .unwrap_or_else(|| args.confirm_device.clone());
        let _ = controller.dispatch(None, SessionCommand::ChooseResumeJournal { card_id });
    } else {
        let _ = controller.dispatch(
            None,
            SessionCommand::SelectMode {
                mode: SessionMode::from(args.mode),
            },
        );
        if let Some(build_id) = &args.build {
            let _ = controller.dispatch(
                None,
                SessionCommand::SelectBuild {
                    build_id: build_id.clone(),
                },
            );
        }
        if let Some(bytes) = args.ios_size {
            let _ = controller.dispatch(None, SessionCommand::SetIosSize { bytes });
        }
    }

    let sub = controller.subscribe(None);
    if let Err(e) = controller.dispatch(
        None,
        SessionCommand::StartInstall {
            confirm_token: args.confirm_device.clone(),
            plan_hash: args.plan_hash.clone(),
            no_eject: Some(args.no_eject),
            force_unmount: Some(args.force_unmount),
        },
    ) {
        let _ = writeln!(err_out, "worker start failed: {e}");
        return EXIT_GENERAL;
    }

    let mut exit_code = EXIT_OK;
    for ev in sub.receiver().iter() {
        if let SessionEvent::StateChanged { snapshot, .. } = ev
            && let Some(run) = snapshot.run
        {
            match run.outcome {
                RunOutcome::Running => {}
                RunOutcome::Done { .. } => {
                    exit_code = EXIT_OK;
                    break;
                }
                RunOutcome::Cancelled { .. } => {
                    exit_code = EXIT_CANCELLED;
                    break;
                }
                RunOutcome::Failed { .. } => {
                    exit_code = EXIT_GENERAL;
                    break;
                }
            }
        }
    }

    let linger_ms: u64 = std::env::var("SWITCH_INSTALLER_WORKER_LINGER_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000);
    if linger_ms > 0 {
        thread::sleep(Duration::from_millis(linger_ms));
    }
    exit_code
}

fn next_session_id(mock: bool) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pid = std::process::id();
    if mock {
        format!("dev-{pid}-{ts:x}")
    } else {
        format!("s-{pid}-{ts:x}")
    }
}

fn append_local_override_args(cmd: &mut ProcessCommand, local: &crate::cli::LocalOverrideArgs) {
    let path_flags: [(&str, Option<&std::path::Path>); 20] = [
        ("--catalog", local.catalog.as_deref()),
        ("--assets-dir", local.assets_dir.as_deref()),
        ("--boot-tar", local.boot_tar.as_deref()),
        ("--boot-files-dir", local.boot_files_dir.as_deref()),
        ("--ipsw", local.ipsw.as_deref()),
        ("--os-dmg", local.os_dmg.as_deref()),
        ("--system-cryptex", local.system_cryptex.as_deref()),
        ("--app-cryptex", local.app_cryptex.as_deref()),
        ("--overlay-dir", local.overlay_dir.as_deref()),
        ("--overlay-builtin-pin", local.overlay_builtin_pin.as_deref()),
        ("--overlay-seed-pin", local.overlay_seed_pin.as_deref()),
        ("--bootstrap-dir", local.bootstrap_dir.as_deref()),
        ("--gpu-dir", local.gpu_dir.as_deref()),
        ("--shader-seed-dir", local.shader_seed_dir.as_deref()),
        ("--pretranslate-edits", local.pretranslate_edits.as_deref()),
        ("--pretranslated-os-dir", local.pretranslated_os_dir.as_deref()),
        (
            "--pretranslated-system-cryptex-dir",
            local.pretranslated_system_cryptex_dir.as_deref(),
        ),
        (
            "--pretranslated-app-cryptex-dir",
            local.pretranslated_app_cryptex_dir.as_deref(),
        ),
        ("--cache-dir", local.cache_dir.as_deref()),
        ("--log-file", local.log_file.as_deref()),
    ];
    for (flag, val) in path_flags {
        if let Some(p) = val {
            cmd.arg(flag).arg(p);
        }
    }
    if let Some(v) = &local.release_tag {
        cmd.arg("--release-tag").arg(v);
    }
    if let Some(v) = &local.catalog_url {
        cmd.arg("--catalog-url").arg(v);
    }
    if let Some(v) = &local.translator_version {
        cmd.arg("--translator-version").arg(v);
    }
}
