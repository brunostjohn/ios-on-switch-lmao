// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use switch_ipc::{IpcClient, IpcServer};
use switch_session::InstallerController;

use crate::cli::{Cli, OutputChoice, UiLaunchArgs};
use crate::commands::session_watch::{allow_mock_session, map_ipc_error};
use crate::commands::{ExecContext, build_backend, display_available};
use crate::envelope::{CliError, EXIT_GENERAL, EXIT_OK, EXIT_USAGE, OutputMode, VERSION};
use crate::validate::{format_command, validate_opt_path};

pub fn run_zero_arg(cli: &Cli, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    let json_requested = cli.global.json || cli.global.output == OutputChoice::Json;
    let wants_gui = display_available() && !json_requested && !cli.legacy.no_gui;
    if wants_gui {
        let launch = UiLaunchArgs {
            attach: None,
            image: None,
            no_eject: false,
            force_unmount: false,
            local: Default::default(),
        };
        return run_gui_cmd(&launch, ctx, out, err_out);
    }

    if ctx.is_stdin_tty && ctx.is_stdout_tty && !json_requested {
        let launch = UiLaunchArgs {
            attach: None,
            image: None,
            no_eject: false,
            force_unmount: false,
            local: Default::default(),
        };
        return run_tui_cmd(&launch, ctx, out, err_out);
    }

    let err = CliError::new(
        EXIT_USAGE,
        "usage_error",
        "no subcommand specified in non-interactive or JSON mode",
    )
    .with_hint("Specify a subcommand such as `doctor`, `cards list`, `builds list`, `plan`, or `describe`.")
    .with_next_commands(vec![
        format_command(&ctx.invoked_bin, &["describe", "--json"]),
        format_command(&ctx.invoked_bin, &["doctor", "--json"]),
        format_command(&ctx.invoked_bin, &["cards", "list", "--json"]),
        format_command(&ctx.invoked_bin, &["builds", "list", "--json"]),
    ]);
    ctx.emit_result("cli", Err(err), out, err_out)
}

pub fn run_gui_cmd(args: &UiLaunchArgs, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    if !display_available() {
        let err = CliError::new(
            EXIT_USAGE,
            "display_unavailable",
            "desktop GUI requires an active graphical display",
        )
        .with_hint("Use `tui` in an interactive terminal or run CLI subcommands with `--json`.")
        .with_next_commands(vec![
            format_command(&ctx.invoked_bin, &["tui"]),
            format_command(&ctx.invoked_bin, &["describe", "--json"]),
        ]);
        return ctx.emit_result("gui", Err(err), out, err_out);
    }

    if let Some(target_session) = &args.attach {
        let allow_mock = allow_mock_session(target_session.as_deref(), ctx);
        let (client, snapshot) = match IpcClient::connect(target_session.as_deref(), allow_mock, "gui") {
            Ok(pair) => pair,
            Err(e) => {
                return ctx.emit_result(
                    "gui",
                    Err(map_ipc_error(e, target_session.as_deref(), ctx)),
                    out,
                    err_out,
                );
            }
        };
        if ctx.verbose {
            let _ = writeln!(err_out, "attached GUI to session {}", client.info().session_id);
        }
        switch_ui::run_gui_attached(client, snapshot);
        return EXIT_OK;
    }

    let (controller, server) = match create_controller_with_ipc(args, ctx, err_out) {
        Ok(pair) => pair,
        Err(err) => return ctx.emit_result("gui", Err(err), out, err_out),
    };
    let info = server.as_ref().map(|s| s.info().clone());
    if ctx.verbose
        && let Some(i) = &info
    {
        let _ = writeln!(err_out, "GUI IPC session {} ({})", i.session_id, i.endpoint);
    }
    switch_ui::run_gui(controller, info);
    drop(server);
    EXIT_OK
}

pub fn run_tui_cmd(args: &UiLaunchArgs, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    if !ctx.is_stdin_tty || !ctx.is_stdout_tty || ctx.output_mode == OutputMode::Json {
        let err = CliError::new(
            EXIT_USAGE,
            "not_a_tty",
            "interactive TUI requires both stdin and stdout to be a terminal without --json",
        )
        .with_hint("Run non-interactive CLI subcommands with `--json` instead.")
        .with_next_commands(vec![
            format_command(&ctx.invoked_bin, &["describe", "--json"]),
            format_command(&ctx.invoked_bin, &["cards", "list", "--json"]),
        ]);
        return ctx.emit_result("tui", Err(err), out, err_out);
    }

    if let Some(target_session) = &args.attach {
        let allow_mock = allow_mock_session(target_session.as_deref(), ctx);
        let (client, snapshot) = match IpcClient::connect(target_session.as_deref(), allow_mock, "tui") {
            Ok(pair) => pair,
            Err(e) => {
                return ctx.emit_result(
                    "tui",
                    Err(map_ipc_error(e, target_session.as_deref(), ctx)),
                    out,
                    err_out,
                );
            }
        };
        return match switch_tui::run_tui_attached(client, snapshot) {
            Ok(true) => EXIT_OK,
            Ok(false) => EXIT_GENERAL,
            Err(err) => ctx.emit_result(
                "tui",
                Err(CliError::general("tui_error", err.to_string())),
                out,
                err_out,
            ),
        };
    }

    let (controller, server) = match create_controller_with_ipc(args, ctx, err_out) {
        Ok(pair) => pair,
        Err(err) => return ctx.emit_result("tui", Err(err), out, err_out),
    };
    let info = server.as_ref().map(|s| s.info().clone());
    let res = switch_tui::run_tui_controller(controller, info);
    drop(server);
    match res {
        Ok(true) => EXIT_OK,
        Ok(false) => EXIT_GENERAL,
        Err(err) => ctx.emit_result(
            "tui",
            Err(CliError::general("tui_error", err.to_string())),
            out,
            err_out,
        ),
    }
}

fn create_controller_with_ipc(
    args: &UiLaunchArgs,
    ctx: &ExecContext,
    err_out: &mut dyn Write,
) -> Result<(std::sync::Arc<InstallerController>, Option<IpcServer>), CliError> {
    args.local
        .validate_paths()
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Use paths without '..' segments."))?;
    validate_opt_path(args.image.as_deref(), "--image")
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Use paths without '..' segments."))?;

    let local = args.local.to_local_overrides();
    let backend = build_backend(ctx, local.clone(), args.image.clone())?;
    let session_id = new_session_id(ctx.mock);
    let controller = InstallerController::new(backend, session_id, VERSION, local.clone());
    controller.set_local_overrides(local, args.no_eject, args.force_unmount);

    let server = match IpcServer::bind(controller.clone()) {
        Ok(s) => Some(s),
        Err(e) => {
            if ctx.verbose {
                let _ = writeln!(err_out, "warning: could not bind local IPC session: {e}");
            }
            None
        }
    };
    Ok((controller, server))
}

fn new_session_id(mock: bool) -> String {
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
