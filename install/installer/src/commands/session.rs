// SPDX-License-Identifier: GPL-3.0-or-later
use serde_json::json;
use switch_ipc::{IpcClient, SessionInfo, list_sessions};
use switch_session::{
    HardmodStatus, Mode as SessionMode, RunOutcome, SessionCommand, SessionSnapshot, SwitchModel, WizardStep,
};

use crate::cli::{SessionSetArgs, SessionStartArgs};
use crate::commands::ExecContext;
use crate::commands::session_watch::{allow_mock_session, map_ipc_error};
use crate::envelope::{CliError, SuccessPayload};
use crate::validate::format_command;

pub fn run_session_list(include_mock: bool, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    let all =
        list_sessions(include_mock || ctx.mock).map_err(|e| CliError::general("ipc_list_failed", e.to_string()))?;
    let total = all.len();
    let sessions: Vec<SessionInfo> = match ctx.limit {
        Some(limit) => all.into_iter().take(limit).collect(),
        None => all,
    };
    let returned = sessions.len();
    let truncated = returned < total;

    let mut next_commands = Vec::new();
    if let Some(first) = sessions.first() {
        next_commands.push(format_command(
            &ctx.invoked_bin,
            &["session", "status", "--session", &first.session_id, "--json"],
        ));
        next_commands.push(format_command(
            &ctx.invoked_bin,
            &["session", "watch", "--session", &first.session_id, "--until-done"],
        ));
    } else {
        next_commands.push(format_command(&ctx.invoked_bin, &["gui"]));
        next_commands.push(format_command(&ctx.invoked_bin, &["tui"]));
    }

    let human = if sessions.is_empty() {
        "No active installer sessions found.".to_owned()
    } else {
        sessions
            .iter()
            .map(|s| {
                format!(
                    "{}\tpid={}\t{}\tmock={}\t{}",
                    s.session_id, s.pid, s.transport, s.mock, s.endpoint
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let quiet = sessions
        .iter()
        .map(|s| s.session_id.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let data = json!({
        "sessions": sessions,
        "total": total,
        "returned": returned,
        "truncated": truncated,
        "limit": ctx.limit,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human).with_quiet(quiet))
}

pub fn run_session_status(session_id: Option<&str>, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    let allow_mock = allow_mock_session(session_id, ctx);
    let (mut client, _) =
        IpcClient::connect(session_id, allow_mock, "cli").map_err(|e| map_ipc_error(e, session_id, ctx))?;
    let sid = client.info().session_id.clone();
    let snap = client.status().map_err(|e| map_ipc_error(e, Some(&sid), ctx))?;
    let rev = snap.revision;

    let next_commands = next_commands_for_snapshot(&snap, ctx);
    let human = format_snapshot_human(&snap);
    let data = json!({
        "session_id": sid,
        "revision": rev,
        "snapshot": snap,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human)
        .with_quiet(format!("{sid}:{rev}"))
        .with_session(Some(sid), Some(rev)))
}

pub fn run_session_set(args: &SessionSetArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    let commands = build_set_commands(args, ctx)?;
    let allow_mock = allow_mock_session(args.session.as_deref(), ctx);
    let (mut client, initial) = IpcClient::connect(args.session.as_deref(), allow_mock, "cli")
        .map_err(|e| map_ipc_error(e, args.session.as_deref(), ctx))?;
    let sid = client.info().session_id.clone();

    let mut expected = args.expected_revision;
    let mut snap = initial;
    for cmd in commands {
        snap = client
            .dispatch(expected, cmd)
            .map_err(|e| map_ipc_error(e, Some(&sid), ctx))?;
        expected = Some(snap.revision);
    }

    let rev = snap.revision;
    let next_commands = next_commands_for_snapshot(&snap, ctx);
    let human = format_snapshot_human(&snap);
    let data = json!({
        "session_id": sid,
        "revision": rev,
        "snapshot": snap,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human)
        .with_quiet(rev.to_string())
        .with_session(Some(sid), Some(rev)))
}

pub fn run_session_start(args: &SessionStartArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    let allow_mock = allow_mock_session(args.session.as_deref(), ctx);
    let (mut client, initial) = IpcClient::connect(args.session.as_deref(), allow_mock, "cli")
        .map_err(|e| map_ipc_error(e, args.session.as_deref(), ctx))?;
    let sid = client.info().session_id.clone();

    if ctx.dry_run {
        return validate_session_start_dry_run(&sid, initial, args, ctx);
    }

    let snap = client
        .dispatch(
            args.expected_revision,
            SessionCommand::StartInstall {
                confirm_token: args.confirm_device.clone(),
                plan_hash: args.plan_hash.clone(),
                no_eject: args.no_eject.then_some(true),
                force_unmount: args.force_unmount.then_some(true),
            },
        )
        .map_err(|e| map_ipc_error(e, Some(&sid), ctx))?;

    let rev = snap.revision;
    let next_commands = vec![
        format_command(
            &ctx.invoked_bin,
            &["session", "watch", "--session", &sid, "--until-done"],
        ),
        format_command(&ctx.invoked_bin, &["wait", "--session", &sid, "--json"]),
    ];
    let human = format!("Started installation in session {sid} (revision {rev}).");
    let data = json!({
        "dry_run": false,
        "started": true,
        "session_id": sid,
        "revision": rev,
        "plan": snap.plan,
        "snapshot": snap,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human)
        .with_quiet(rev.to_string())
        .with_session(Some(sid), Some(rev)))
}

pub fn run_session_cancel(
    session_id: Option<&str>,
    expected_revision: Option<u64>,
    ctx: &ExecContext,
) -> Result<SuccessPayload, CliError> {
    let allow_mock = allow_mock_session(session_id, ctx);
    let (mut client, _) =
        IpcClient::connect(session_id, allow_mock, "cli").map_err(|e| map_ipc_error(e, session_id, ctx))?;
    let sid = client.info().session_id.clone();
    let snap = client
        .dispatch(expected_revision, SessionCommand::CancelInstall)
        .map_err(|e| map_ipc_error(e, Some(&sid), ctx))?;
    let rev = snap.revision;
    let human = format!("Cancellation requested for session {sid} (revision {rev}).");
    let data = json!({
        "session_id": sid,
        "revision": rev,
        "snapshot": snap,
    });
    Ok(SuccessPayload::new(data, human)
        .with_quiet("cancelled")
        .with_session(Some(sid), Some(rev)))
}

fn validate_session_start_dry_run(
    sid: &str,
    initial: SessionSnapshot,
    args: &SessionStartArgs,
    ctx: &ExecContext,
) -> Result<SuccessPayload, CliError> {
    if let Some(exp) = args.expected_revision
        && initial.revision != exp
    {
        return Err(CliError::conflict(
            "revision_conflict",
            format!("stale revision: expected {exp}, current is {}", initial.revision),
        )
        .with_retryable(true)
        .with_hint("Read the latest session snapshot and retry with its current revision.")
        .with_context(json!({
            "session_id": sid,
            "expected_revision": exp,
            "current_revision": initial.revision,
        }))
        .with_next_commands(vec![format_command(
            &ctx.invoked_bin,
            &["session", "status", "--session", sid, "--json"],
        )])
        .with_session(Some(sid.to_owned()), Some(initial.revision)));
    }
    let card = initial.selected_card().ok_or_else(|| {
        CliError::conflict("invalid_transition", "no target card selected in session").with_next_commands(vec![
            format_command(&ctx.invoked_bin, &["session", "status", "--session", sid, "--json"]),
        ])
    })?;
    if !card.is_image_file && !card.matches_confirm(&args.confirm_device) {
        return Err(CliError::permission(
            "confirmation_mismatch",
            format!(
                "confirmation token {:?} does not match target card {:?}",
                args.confirm_device, card.id
            ),
        )
        .with_hint("Pass the exact card id shown in `session status`.")
        .with_context(json!({ "expected": card.id, "got": args.confirm_device }))
        .with_session(Some(sid.to_owned()), Some(initial.revision)));
    }
    let plan = initial.plan.clone();
    if let Some(expected_hash) = args.plan_hash.as_deref()
        && plan.as_ref().is_none_or(|p| p.plan_hash != expected_hash)
    {
        let actual = plan.as_ref().map(|p| p.plan_hash.as_str()).unwrap_or("");
        return Err(CliError::conflict(
            "plan_drift",
            format!("plan_hash mismatch: expected {expected_hash}, current plan is {actual}"),
        )
        .with_context(json!({
            "expected_plan_hash": expected_hash,
            "actual_plan_hash": actual,
            "plan": plan,
        }))
        .with_next_commands(vec![format_command(
            &ctx.invoked_bin,
            &["session", "status", "--session", sid, "--json"],
        )])
        .with_session(Some(sid.to_owned()), Some(initial.revision)));
    }
    let rev = initial.revision;
    let next_commands = next_commands_for_snapshot(&initial, ctx);
    let human = format!("Dry run valid for session {sid} (revision {rev}). No install started.");
    let data = json!({
        "dry_run": true,
        "started": false,
        "session_id": sid,
        "revision": rev,
        "plan": plan,
        "snapshot": initial,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human)
        .with_quiet("dry_run")
        .with_session(Some(sid.to_owned()), Some(rev)))
}

fn build_set_commands(args: &SessionSetArgs, ctx: &ExecContext) -> Result<Vec<SessionCommand>, CliError> {
    let mut cmds = Vec::new();
    if let Some(scenario) = args.scenario {
        #[cfg(feature = "mock")]
        {
            cmds.push(SessionCommand::SetScenario {
                scenario: scenario.into(),
            });
        }
        #[cfg(not(feature = "mock"))]
        {
            let _ = scenario;
            return Err(CliError::usage(
                "--scenario is only available in development builds compiled with mock support",
            )
            .with_hint("Rebuild with `--//install/installer:mock=true` to switch mock demo scenarios."));
        }
    }
    if args.restart {
        cmds.push(SessionCommand::Restart);
    }
    if args.refresh {
        cmds.push(SessionCommand::RefreshCards);
        cmds.push(SessionCommand::RefreshBuilds);
        cmds.push(SessionCommand::RefreshHostSpace);
    }
    if args.dismiss_rejection {
        cmds.push(SessionCommand::DismissRejection);
    }
    if let Some(model) = args.model {
        cmds.push(SessionCommand::SelectModel {
            model: SwitchModel::from(model),
        });
    }
    if let Some(hardmod) = args.hardmod {
        cmds.push(SessionCommand::SelectHardmod {
            status: HardmodStatus::from(hardmod),
        });
    }
    if let Some(card_id) = &args.card {
        cmds.push(SessionCommand::SelectCard {
            card_id: card_id.clone(),
        });
    }
    if let Some(card_id) = &args.resume_card {
        cmds.push(SessionCommand::ChooseResumeJournal {
            card_id: card_id.clone(),
        });
    }
    if let Some(mode) = args.mode {
        cmds.push(SessionCommand::SelectMode {
            mode: SessionMode::from(mode),
        });
    }
    if let Some(build_id) = &args.build {
        cmds.push(SessionCommand::SelectBuild {
            build_id: build_id.clone(),
        });
    }
    if let Some(bytes) = args.ios_size {
        cmds.push(SessionCommand::SetIosSize { bytes });
    }
    if let Some(text) = &args.confirm_device {
        cmds.push(SessionCommand::SetConfirmText { text: text.clone() });
    }
    if let Some(step) = args.step {
        cmds.push(SessionCommand::JumpToStep {
            step: WizardStep::from(step),
        });
    }
    if args.prev {
        cmds.push(SessionCommand::PrevStep);
    }
    if args.next {
        cmds.push(SessionCommand::NextStep);
    }
    if cmds.is_empty() {
        return Err(CliError::usage("no mutations specified for `session set`")
            .with_hint(
                "Pass at least one flag such as --model, --hardmod, --card, --mode, --build, --ios-size, --step, --next, --prev, --refresh, or --restart.",
            )
            .with_next_commands(vec![format_command(
                &ctx.invoked_bin,
                &["describe", "session", "set", "--json"],
            )]));
    }
    Ok(cmds)
}

fn next_commands_for_snapshot(snap: &SessionSnapshot, ctx: &ExecContext) -> Vec<String> {
    let sid = snap.session_id.as_str();
    let rev = snap.revision.to_string();
    let mut cmds = Vec::new();
    if let Some(run) = &snap.run
        && matches!(run.outcome, RunOutcome::Running)
    {
        cmds.push(format_command(&ctx.invoked_bin, &["wait", "--session", sid, "--json"]));
        cmds.push(format_command(
            &ctx.invoked_bin,
            &["session", "watch", "--session", sid, "--until-done"],
        ));
        return cmds;
    }
    if let (Some(card), Some(plan)) = (snap.selected_card(), snap.plan.as_ref()) {
        cmds.push(format_command(
            &ctx.invoked_bin,
            &[
                "session",
                "start",
                "--session",
                sid,
                "--confirm-device",
                &card.id,
                "--plan-hash",
                &plan.plan_hash,
                "--expected-revision",
                &rev,
                "--dry-run",
                "--json",
            ],
        ));
    }
    cmds.push(format_command(
        &ctx.invoked_bin,
        &["session", "status", "--session", sid, "--json"],
    ));
    cmds
}

fn format_snapshot_human(snap: &SessionSnapshot) -> String {
    let mut lines = vec![format!(
        "Session {} (rev {}, pid {}, step {:?}, clients={})",
        snap.session_id, snap.revision, snap.pid, snap.step, snap.connected_clients
    )];
    if let Some(card) = snap.selected_card() {
        lines.push(format!("Card: {} ({})", card.id, card.name));
    }
    if let Some(build) = snap.selected_build() {
        lines.push(format!("Build: {} ({})", build.id, build.label));
    }
    lines.push(format!("Mode: {}", snap.mode.cli_name()));
    if let Some(plan) = &snap.plan {
        lines.push(format!("Plan hash: {}", plan.plan_hash));
    }
    if let Some(run) = &snap.run {
        lines.push(format!("Run outcome: {:?}", run.outcome));
    }
    lines.join("\n")
}
