// SPDX-License-Identifier: GPL-3.0-or-later
pub mod cli;
pub mod commands;
pub mod describe;
pub mod envelope;
pub mod validate;
pub mod win_console;

use std::io::{self, IsTerminal, Write, stdin, stdout};
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use clap::error::ErrorKind;

pub use cli::{Cli, CliMode, GuardError, validate_non_interactive};
pub use commands::info::SKILL_MD;
pub use envelope::{
    EXIT_CANCELLED, EXIT_CONFLICT, EXIT_GENERAL, EXIT_NOT_FOUND, EXIT_OK, EXIT_PERMISSION, EXIT_TRANSIENT, EXIT_USAGE,
    OutputMode, SCHEMA_VERSION, VERSION,
};
pub use validate::parse_size_bytes;

use crate::cli::{clap_error_to_cli_error, explicit_json_requested, resolve_output_mode_from_raw};
use crate::commands::ExecContext;
use crate::envelope::{emit_error, emit_success, make_meta};

pub fn run_from_env() -> ExitCode {
    let raw_args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    win_console::init_stdio(&raw_args);
    let is_stdin_tty = stdin().is_terminal();
    let is_stdout_tty = stdout().is_terminal();
    let mut out = io::stdout();
    let mut err_out = io::stderr();
    let code = run_with_argv_io(raw_args, is_stdin_tty, is_stdout_tty, &mut out, &mut err_out);
    ExitCode::from(code)
}

pub fn run_with_argv_io(
    argv: Vec<String>,
    is_stdin_tty: bool,
    is_stdout_tty: bool,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> u8 {
    let started = Instant::now();
    let invoked_bin = argv
        .first()
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "switch-ios-installer".to_owned());

    match Cli::try_parse_from(&argv) {
        Ok(cli) => {
            let ctx = ExecContext::from_cli(&cli, argv, is_stdin_tty, is_stdout_tty, started);
            commands::dispatch(&cli, &ctx, out, err_out)
        }
        Err(err) => match err.kind() {
            ErrorKind::DisplayHelp => {
                let _ = write!(out, "{err}");
                let _ = out.flush();
                EXIT_OK
            }
            ErrorKind::DisplayVersion => {
                if explicit_json_requested(&argv) {
                    let dummy = ExecContext {
                        invoked_bin,
                        raw_args: argv,
                        output_mode: OutputMode::Json,
                        is_stdin_tty,
                        is_stdout_tty,
                        quiet: false,
                        no_color: true,
                        fields: Vec::new(),
                        limit: None,
                        dry_run: false,
                        verbose: false,
                        mock: false,
                        started,
                    };
                    if let Ok(payload) = commands::info::run_version(&dummy) {
                        let meta = make_meta("version", started, false, false, None, None);
                        return emit_success(out, OutputMode::Json, false, &[], payload, meta);
                    }
                }
                let _ = write!(out, "{err}");
                let _ = out.flush();
                EXIT_OK
            }
            _ => {
                let pre_mode = resolve_output_mode_from_raw(&argv, is_stdout_tty);
                if pre_mode == OutputMode::Json {
                    let cli_err = clap_error_to_cli_error(&err, &argv, &invoked_bin);
                    let meta = make_meta("cli", started, false, false, None, None);
                    emit_error(out, err_out, OutputMode::Json, cli_err, meta)
                } else {
                    let _ = write!(err_out, "{err}");
                    let _ = err_out.flush();
                    EXIT_USAGE
                }
            }
        },
    }
}
