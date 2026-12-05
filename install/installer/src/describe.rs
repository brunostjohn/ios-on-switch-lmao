// SPDX-License-Identifier: GPL-3.0-or-later
use clap::{ArgAction, CommandFactory};
use serde::Serialize;
use serde_json::json;
use switch_ipc::IPC_PROTOCOL_VERSION;

use crate::cli::{Cli, DescribeArgs};
use crate::envelope::{
    CliError, EXIT_CANCELLED, EXIT_CONFLICT, EXIT_GENERAL, EXIT_NOT_FOUND, EXIT_OK, EXIT_PERMISSION, EXIT_TRANSIENT,
    EXIT_USAGE, SCHEMA_VERSION, SuccessPayload, VERSION,
};
use crate::validate::{closest_match, format_command};

#[derive(Clone, Debug, Serialize)]
pub struct ArgSchema {
    pub id: String,
    pub long: Option<String>,
    pub short: Option<char>,
    pub positional: bool,
    pub required: bool,
    pub global: bool,
    pub takes_value: bool,
    pub value_names: Vec<String>,
    pub possible_values: Vec<String>,
    pub help: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandSchema {
    pub name: String,
    pub path: String,
    pub about: String,
    pub risk: &'static str,
    pub supports_dry_run: bool,
    pub args: Vec<ArgSchema>,
    pub subcommands: Vec<CommandSchema>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExitCodeEntry {
    pub code: u8,
    pub name: &'static str,
    pub meaning: &'static str,
}

pub fn run_describe(args: &DescribeArgs, invoked_bin: &str) -> Result<SuccessPayload, CliError> {
    let root = Cli::command();
    let global_flags = collect_args(&root, true);
    let exit_codes = exit_code_table();

    if args.command.is_empty() {
        let subcommands: Vec<CommandSchema> = root
            .get_subcommands()
            .filter(|sc| !sc.is_hide_set())
            .map(|sc| build_command_schema(sc, sc.get_name()))
            .collect();
        let human = format_human_overview(&subcommands, &global_flags, &exit_codes);
        let data = json!({
            "binary": invoked_bin,
            "version": VERSION,
            "schema_version": SCHEMA_VERSION,
            "protocol_version": IPC_PROTOCOL_VERSION,
            "envelope": {
                "success_keys": ["ok", "data", "error", "meta"],
                "error_keys": ["code", "message", "hint", "retryable", "context", "next_commands"],
            },
            "exit_codes": exit_codes,
            "global_flags": global_flags,
            "commands": subcommands,
        });
        return Ok(SuccessPayload::new(data, human));
    }

    let mut cur = &root;
    let mut matched = Vec::new();
    for segment in &args.command {
        let candidates: Vec<String> = cur
            .get_subcommands()
            .filter(|sc| !sc.is_hide_set())
            .map(|sc| sc.get_name().to_owned())
            .collect();
        let Some(next) = cur
            .get_subcommands()
            .find(|sc| !sc.is_hide_set() && sc.get_name().eq_ignore_ascii_case(segment))
        else {
            let suggestion = closest_match(segment, &candidates).map(str::to_owned);
            let mut next_cmds = Vec::new();
            if let Some(s) = &suggestion {
                let mut parts = vec!["describe"];
                parts.extend(matched.iter().map(String::as_str));
                parts.push(s.as_str());
                parts.push("--json");
                next_cmds.push(format_command(invoked_bin, &parts));
            }
            next_cmds.push(format_command(invoked_bin, &["describe", "--json"]));
            let hint = match &suggestion {
                Some(s) => format!("Did you mean '{s}'?"),
                None => "List all commands with `describe --json`.".to_owned(),
            };
            return Err(CliError::not_found(
                "command_not_found",
                format!("unknown command path '{}'", args.command.join(" ")),
            )
            .with_hint(hint)
            .with_context(json!({
                "unknown": segment,
                "did_you_mean": suggestion,
                "valid_commands": candidates,
            }))
            .with_next_commands(next_cmds));
        };
        matched.push(next.get_name().to_owned());
        cur = next;
    }

    let path = matched.join(" ");
    let schema = build_command_schema(cur, &path);
    let human = format_human_command(&schema);
    let data = json!({
        "binary": invoked_bin,
        "version": VERSION,
        "schema_version": SCHEMA_VERSION,
        "protocol_version": IPC_PROTOCOL_VERSION,
        "exit_codes": exit_codes,
        "global_flags": global_flags,
        "command": schema,
    });
    Ok(SuccessPayload::new(data, human))
}

fn build_command_schema(cmd: &clap::Command, path: &str) -> CommandSchema {
    let subcommands: Vec<CommandSchema> = cmd
        .get_subcommands()
        .filter(|sc| !sc.is_hide_set())
        .map(|sc| {
            let child_path = format!("{path} {}", sc.get_name());
            build_command_schema(sc, &child_path)
        })
        .collect();
    let args = collect_args(cmd, false);
    CommandSchema {
        name: cmd.get_name().to_owned(),
        path: path.to_owned(),
        about: cmd.get_about().map(ToString::to_string).unwrap_or_default(),
        risk: classify_risk(path),
        supports_dry_run: matches!(path, "install" | "partition" | "resume" | "session start" | "update"),
        args,
        subcommands,
    }
}

fn collect_args(cmd: &clap::Command, only_global: bool) -> Vec<ArgSchema> {
    let mut out = Vec::new();
    for arg in cmd.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        let id = arg.get_id().as_str();
        if id == "help" || id == "version" {
            continue;
        }
        if only_global && !arg.is_global_set() {
            continue;
        }
        if !only_global && arg.is_global_set() {
            continue;
        }
        let takes_value = !matches!(
            arg.get_action(),
            ArgAction::SetTrue | ArgAction::SetFalse | ArgAction::Count | ArgAction::Help | ArgAction::Version
        );
        let value_names = arg
            .get_value_names()
            .map(|names| names.iter().map(|n| n.as_str().to_owned()).collect())
            .unwrap_or_default();
        let possible_values = arg
            .get_possible_values()
            .into_iter()
            .filter(|pv| !pv.is_hide_set())
            .map(|pv| pv.get_name().to_owned())
            .collect();
        out.push(ArgSchema {
            id: id.to_owned(),
            long: arg.get_long().map(str::to_owned),
            short: arg.get_short(),
            positional: arg.is_positional(),
            required: arg.is_required_set(),
            global: arg.is_global_set(),
            takes_value,
            value_names,
            possible_values,
            help: arg.get_help().map(ToString::to_string).unwrap_or_default(),
        });
    }
    out
}

fn classify_risk(path: &str) -> &'static str {
    match path {
        "install" | "partition" | "resume" | "session start" => "write_disk",
        "session set" | "session cancel" => "write_session",
        "update" => "self_update",
        "gui" | "tui" => "interactive",
        _ => "read",
    }
}

pub fn exit_code_table() -> Vec<ExitCodeEntry> {
    vec![
        ExitCodeEntry {
            code: EXIT_OK,
            name: "ok",
            meaning: "Success",
        },
        ExitCodeEntry {
            code: EXIT_GENERAL,
            name: "general_error",
            meaning: "General or unexpected runtime failure",
        },
        ExitCodeEntry {
            code: EXIT_USAGE,
            name: "usage_error",
            meaning: "Invalid arguments, unknown flag/command, or unsafe path",
        },
        ExitCodeEntry {
            code: EXIT_NOT_FOUND,
            name: "not_found",
            meaning: "Target card, build, session, or file not found",
        },
        ExitCodeEntry {
            code: EXIT_PERMISSION,
            name: "permission_or_gate",
            meaning: "Missing confirmation, elevation required, or safety gate refusal",
        },
        ExitCodeEntry {
            code: EXIT_CONFLICT,
            name: "conflict",
            meaning: "plan_hash drift, revision conflict, pending journal, or invalid state",
        },
        ExitCodeEntry {
            code: EXIT_TRANSIENT,
            name: "transient_error",
            meaning: "Retryable network, timeout, or transient I/O failure",
        },
        ExitCodeEntry {
            code: EXIT_CANCELLED,
            name: "cancelled",
            meaning: "Operation cancelled before completion",
        },
    ]
}

fn format_human_overview(
    commands: &[CommandSchema],
    global_flags: &[ArgSchema],
    exit_codes: &[ExitCodeEntry],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "switch-ios-installer {VERSION} (schema v{SCHEMA_VERSION}, IPC v{IPC_PROTOCOL_VERSION})\n\nCommands:\n"
    ));
    for cmd in commands {
        out.push_str(&format!("  {:<16} [{}] {}\n", cmd.path, cmd.risk, cmd.about));
        for sub in &cmd.subcommands {
            out.push_str(&format!("  {:<16} [{}] {}\n", sub.path, sub.risk, sub.about));
        }
    }
    out.push_str("\nGlobal flags:\n");
    for arg in global_flags {
        if let Some(long) = &arg.long {
            out.push_str(&format!("  --{:<14} {}\n", long, arg.help));
        }
    }
    out.push_str("\nExit codes:\n");
    for ec in exit_codes {
        out.push_str(&format!("  {}  {:<20} {}\n", ec.code, ec.name, ec.meaning));
    }
    out
}

fn format_human_command(cmd: &CommandSchema) -> String {
    let mut out = format!("{} [risk: {}]\n", cmd.path, cmd.risk);
    if !cmd.about.is_empty() {
        out.push_str(&format!("{}\n", cmd.about));
    }
    if !cmd.args.is_empty() {
        out.push_str("\nArguments:\n");
        for arg in &cmd.args {
            let name = match &arg.long {
                Some(l) => format!("--{l}"),
                None => arg.id.clone(),
            };
            let vals = if arg.possible_values.is_empty() {
                String::new()
            } else {
                format!(" [{}]", arg.possible_values.join("|"))
            };
            out.push_str(&format!("  {:<24} {}{}\n", name, arg.help, vals));
        }
    }
    if !cmd.subcommands.is_empty() {
        out.push_str("\nSubcommands:\n");
        for sub in &cmd.subcommands {
            out.push_str(&format!("  {:<24} [{}] {}\n", sub.path, sub.risk, sub.about));
        }
    }
    out
}
