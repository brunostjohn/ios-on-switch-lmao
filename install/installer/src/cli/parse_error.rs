// SPDX-License-Identifier: GPL-3.0-or-later
use clap::CommandFactory;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use serde_json::json;

use crate::cli::Cli;
use crate::envelope::{CliError, EXIT_USAGE};
use crate::validate::{closest_match, format_command};

pub fn clap_error_to_cli_error(err: &clap::Error, argv: &[String], invoked_bin: &str) -> CliError {
    let mut root = Cli::command();
    // Propagate global flags onto subcommands so valid_options and closest_match include them.
    root.build();
    let (active_cmd, cmd_path) = resolve_active_command(&root, argv);

    let invalid = err
        .get(ContextKind::InvalidArg)
        .or_else(|| err.get(ContextKind::InvalidSubcommand))
        .or_else(|| err.get(ContextKind::InvalidValue))
        .and_then(extract_first_context_string);

    let mut valid_options: Vec<String> = Vec::new();
    match err.kind() {
        ErrorKind::InvalidSubcommand => {
            for sc in active_cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
                valid_options.push(sc.get_name().to_owned());
            }
        }
        ErrorKind::InvalidValue => {
            if let Some(ContextValue::Strings(vals)) = err.get(ContextKind::ValidValue) {
                valid_options.extend(vals.iter().cloned());
            }
        }
        _ => {
            if let Some(ContextValue::Strings(vals)) = err.get(ContextKind::ValidSubcommand) {
                valid_options.extend(vals.iter().cloned());
            }
            for sc in active_cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
                let name = sc.get_name().to_owned();
                if !valid_options.contains(&name) {
                    valid_options.push(name);
                }
            }
            for arg in active_cmd.get_arguments().filter(|a| !a.is_hide_set()) {
                if let Some(long) = arg.get_long() {
                    let flag = format!("--{long}");
                    if !valid_options.contains(&flag) {
                        valid_options.push(flag);
                    }
                }
            }
        }
    }

    let clap_suggestion = err
        .get(ContextKind::SuggestedArg)
        .or_else(|| err.get(ContextKind::SuggestedSubcommand))
        .or_else(|| err.get(ContextKind::SuggestedValue))
        .and_then(extract_first_context_string)
        .filter(|s| !s.is_empty());

    let did_you_mean = clap_suggestion.or_else(|| {
        invalid
            .as_deref()
            .and_then(|bad| closest_match(bad, &valid_options))
            .map(str::to_owned)
    });

    let first_line = err
        .to_string()
        .lines()
        .next()
        .unwrap_or("invalid command arguments")
        .trim_start_matches("error:")
        .trim()
        .to_owned();

    let hint = match &did_you_mean {
        Some(s) => format!("Did you mean '{s}'? Run `describe --json` to inspect valid subcommands and flags."),
        None => "Run `describe --json` to inspect valid subcommands and flags.".to_owned(),
    };

    let mut next_commands = Vec::new();
    if let Some(suggestion) = &did_you_mean {
        if cmd_path.is_empty() && !suggestion.starts_with('-') {
            next_commands.push(format_command(invoked_bin, &[suggestion.as_str(), "--help"]));
        } else if !cmd_path.is_empty() {
            let mut parts: Vec<&str> = cmd_path.iter().map(String::as_str).collect();
            parts.push("--help");
            next_commands.push(format_command(invoked_bin, &parts));
        }
    }
    if cmd_path.is_empty() {
        next_commands.push(format_command(invoked_bin, &["describe", "--json"]));
    } else {
        let mut desc_args = vec!["describe"];
        desc_args.extend(cmd_path.iter().map(String::as_str));
        desc_args.push("--json");
        next_commands.push(format_command(invoked_bin, &desc_args));
    }

    CliError::new(EXIT_USAGE, "usage_error", first_line)
        .with_hint(hint)
        .with_context(json!({
            "kind": format!("{:?}", err.kind()),
            "command": cmd_path.join(" "),
            "invalid": invalid,
            "did_you_mean": did_you_mean,
            "valid_options": valid_options,
        }))
        .with_next_commands(next_commands)
}

fn extract_first_context_string(val: &ContextValue) -> Option<String> {
    match val {
        ContextValue::String(s) => Some(s.clone()),
        ContextValue::Strings(v) => v.first().cloned(),
        ContextValue::StyledStr(s) => Some(s.to_string()),
        ContextValue::StyledStrs(v) => v.first().map(ToString::to_string),
        _ => None,
    }
}

fn resolve_active_command<'a>(root: &'a clap::Command, argv: &[String]) -> (&'a clap::Command, Vec<String>) {
    let mut cur = root;
    let mut path = Vec::new();
    for token in argv.iter().skip(1) {
        if token.starts_with('-') {
            continue;
        }
        if let Some(next) = cur
            .get_subcommands()
            .find(|sc| !sc.is_hide_set() && sc.get_name() == token)
        {
            path.push(next.get_name().to_owned());
            cur = next;
        } else {
            break;
        }
    }
    (cur, path)
}
