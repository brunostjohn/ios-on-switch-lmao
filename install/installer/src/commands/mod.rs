// SPDX-License-Identifier: GPL-3.0-or-later
pub mod discovery;
pub mod info;
pub mod plan_exec;
pub mod plan_resolve;
pub mod session;
pub mod session_watch;
pub mod stream;
pub mod ui;
pub mod update;
pub mod worker;

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use switch_session::{InstallerBackend, LocalOverrides};
use switch_session_live::LiveBackend;

use crate::cli::{BuildsCommand, CardsCommand, Cli, Command, SessionCliCommand, resolve_output_mode};
use crate::describe::run_describe;
use crate::envelope::{CliError, OutputMode, SuccessPayload, emit_error, emit_success, make_meta};
use crate::validate::format_command;

pub struct ExecContext {
    pub invoked_bin: String,
    pub raw_args: Vec<String>,
    pub output_mode: OutputMode,
    pub is_stdin_tty: bool,
    pub is_stdout_tty: bool,
    pub quiet: bool,
    pub no_color: bool,
    pub fields: Vec<String>,
    pub limit: Option<usize>,
    pub dry_run: bool,
    pub verbose: bool,
    pub mock: bool,
    pub started: Instant,
}

impl ExecContext {
    pub fn from_cli(
        cli: &Cli,
        raw_args: Vec<String>,
        is_stdin_tty: bool,
        is_stdout_tty: bool,
        started: Instant,
    ) -> Self {
        let invoked_bin = raw_args
            .first()
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "switch-ios-installer".to_owned());
        let output_mode = resolve_output_mode(&cli.global, is_stdout_tty);
        Self {
            invoked_bin,
            raw_args,
            output_mode,
            is_stdin_tty,
            is_stdout_tty,
            quiet: cli.global.quiet,
            no_color: cli.global.no_color,
            fields: cli.global.fields.clone(),
            limit: cli.global.limit,
            dry_run: cli.global.dry_run,
            verbose: cli.global.verbose,
            mock: cli.global.mock,
            started,
        }
    }

    pub fn emit_result(
        &self,
        command_name: &str,
        result: Result<SuccessPayload, CliError>,
        out: &mut dyn Write,
        err_out: &mut dyn Write,
    ) -> u8 {
        match result {
            Ok(payload) => {
                let meta = make_meta(
                    command_name,
                    self.started,
                    self.dry_run,
                    self.mock,
                    payload.session_id.clone(),
                    payload.revision,
                );
                emit_success(out, self.output_mode, self.quiet, &self.fields, payload, meta)
            }
            Err(err) => {
                let meta = make_meta(
                    command_name,
                    self.started,
                    self.dry_run,
                    self.mock,
                    err.session_id.clone(),
                    err.revision,
                );
                emit_error(out, err_out, self.output_mode, err, meta)
            }
        }
    }
}

pub fn check_mock_support(ctx: &ExecContext) -> Result<(), CliError> {
    if !ctx.mock {
        return Ok(());
    }
    #[cfg(feature = "mock")]
    {
        Ok(())
    }
    #[cfg(not(feature = "mock"))]
    {
        Err(
            CliError::usage("--mock is only available in development builds compiled with mock support")
                .with_hint("Rebuild with `--//install/installer:mock=true` or remove `--mock` to use the live backend.")
                .with_next_commands(vec![format_command(&ctx.invoked_bin, &["version", "--json"])]),
        )
    }
}

pub fn build_backend(
    ctx: &ExecContext,
    local: LocalOverrides,
    image: Option<PathBuf>,
) -> Result<Arc<dyn InstallerBackend>, CliError> {
    check_mock_support(ctx)?;
    #[cfg(feature = "mock")]
    if ctx.mock {
        return Ok(Arc::new(switch_session::MockBackend::new(
            switch_session::DemoScenario::Standard,
        )));
    }
    let backend = match image {
        Some(path) => LiveBackend::with_image(path, local),
        None => LiveBackend::new(local),
    };
    Ok(Arc::new(backend))
}

pub fn display_available() -> bool {
    if std::env::var_os("SWITCH_INSTALLER_HEADLESS").is_some_and(|v| v == "1") {
        return false;
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        true
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var("DISPLAY").is_ok_and(|v| !v.is_empty())
            || std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.is_empty())
    }
}

pub fn dispatch(cli: &Cli, ctx: &ExecContext, out: &mut dyn Write, err_out: &mut dyn Write) -> u8 {
    if let Err(err) = check_mock_support(ctx) {
        return ctx.emit_result("cli", Err(err), out, err_out);
    }

    if cli.command.is_some() && (cli.legacy.has_action_flags() || cli.legacy.no_gui) {
        let err = CliError::usage("top-level legacy flags cannot be combined with a subcommand")
            .with_hint("Pass flags after the subcommand instead of before it.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["describe", "--json"])]);
        return ctx.emit_result("cli", Err(err), out, err_out);
    }

    match &cli.command {
        Some(Command::Version) => ctx.emit_result("version", info::run_version(ctx), out, err_out),
        Some(Command::Describe(args)) => {
            ctx.emit_result("describe", run_describe(args, &ctx.invoked_bin), out, err_out)
        }
        Some(Command::Doctor(args)) => ctx.emit_result("doctor", info::run_doctor(args, ctx), out, err_out),
        Some(Command::Cards { action }) => match action {
            CardsCommand::List { image } => ctx.emit_result(
                "cards list",
                discovery::run_cards_list(image.as_deref(), ctx),
                out,
                err_out,
            ),
            CardsCommand::Inspect { target } => {
                ctx.emit_result("cards inspect", discovery::run_cards_inspect(target, ctx), out, err_out)
            }
        },
        Some(Command::Builds { action }) => match action {
            BuildsCommand::List(args) => {
                ctx.emit_result("builds list", discovery::run_builds_list(args, ctx), out, err_out)
            }
        },
        Some(Command::Plan(args)) => ctx.emit_result("plan", plan_exec::run_plan(args, ctx), out, err_out),
        Some(Command::Install(args)) => plan_exec::run_install(args, ctx, out, err_out),
        Some(Command::Partition(args)) => plan_exec::run_partition(args, ctx, out, err_out),
        Some(Command::Resume(args)) => plan_exec::run_resume(args, ctx, out, err_out),
        Some(Command::Verify(args)) => ctx.emit_result("verify", discovery::run_verify(args, ctx), out, err_out),
        Some(Command::Status(args)) => ctx.emit_result(
            "status",
            session::run_session_status(args.session.as_deref(), ctx),
            out,
            err_out,
        ),
        Some(Command::Wait(args)) => session_watch::run_wait(args, ctx, out, err_out),
        Some(Command::Gui(args)) => ui::run_gui_cmd(args, ctx, out, err_out),
        Some(Command::Tui(args)) => ui::run_tui_cmd(args, ctx, out, err_out),
        Some(Command::Session { action }) => match action {
            SessionCliCommand::List { include_mock } => ctx.emit_result(
                "session list",
                session::run_session_list(*include_mock, ctx),
                out,
                err_out,
            ),
            SessionCliCommand::Status { session: id } => ctx.emit_result(
                "session status",
                session::run_session_status(id.as_deref(), ctx),
                out,
                err_out,
            ),
            SessionCliCommand::Set(args) => {
                ctx.emit_result("session set", session::run_session_set(args, ctx), out, err_out)
            }
            SessionCliCommand::Start(args) => {
                ctx.emit_result("session start", session::run_session_start(args, ctx), out, err_out)
            }
            SessionCliCommand::Cancel {
                session: id,
                expected_revision,
            } => ctx.emit_result(
                "session cancel",
                session::run_session_cancel(id.as_deref(), *expected_revision, ctx),
                out,
                err_out,
            ),
            SessionCliCommand::Watch {
                session: id,
                from_log_seq,
                until_done,
            } => session_watch::run_session_watch(id.as_deref(), *from_log_seq, *until_done, ctx, out, err_out),
        },
        Some(Command::Skill) => ctx.emit_result("skill", info::run_skill(), out, err_out),
        Some(Command::Update(args)) => ctx.emit_result("update", update::run_update(args, ctx), out, err_out),
        Some(Command::RunWorker(args)) => plan_exec::run_background_worker(args, ctx, err_out),
        None => {
            if cli.legacy.list_cards {
                ctx.emit_result(
                    "cards list",
                    discovery::run_cards_list(cli.legacy.image.as_deref(), ctx),
                    out,
                    err_out,
                )
            } else if cli.legacy.list_builds {
                let catalog_args = crate::cli::CatalogArgs {
                    release_tag: cli.legacy.local.release_tag.clone(),
                    catalog_url: cli.legacy.local.catalog_url.clone(),
                    catalog: cli.legacy.local.catalog.clone(),
                };
                ctx.emit_result(
                    "builds list",
                    discovery::run_builds_list(&catalog_args, ctx),
                    out,
                    err_out,
                )
            } else if cli.legacy.has_action_flags() {
                plan_exec::run_legacy(cli, ctx, out, err_out)
            } else {
                ui::run_zero_arg(cli, ctx, out, err_out)
            }
        }
    }
}
