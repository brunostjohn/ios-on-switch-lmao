// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use switch_engine::{default_cache_dir, load_catalog};
use switch_ipc::{IPC_PROTOCOL_VERSION, list_sessions};
use switch_session::{GIB, format_bytes};

use crate::cli::DoctorArgs;
use crate::commands::{ExecContext, display_available};
use crate::envelope::{CliError, EXIT_GENERAL, EXIT_OK, SuccessPayload, VERSION};
use crate::validate::{format_command, validate_opt_path};

pub const SKILL_MD: &str = include_str!("../../SKILL.md");

const RECOMMENDED_CACHE_BYTES: u64 = 24 * GIB;

#[derive(Clone, Debug, Serialize)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub status: &'static str,
    pub detail: String,
    pub hint: Option<String>,
}

pub fn run_version(ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    let platform = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let mock_compiled = cfg!(feature = "mock");
    let elevated = switch_disk::is_elevated();

    let data = json!({
        "version": VERSION,
        "protocol_version": IPC_PROTOCOL_VERSION,
        "platform": platform,
        "arch": arch,
        "mock_compiled": mock_compiled,
        "elevated": elevated,
    });
    let human = format!(
        "switch-ios-installer {VERSION} ({platform}/{arch}, ipc v{IPC_PROTOCOL_VERSION}, elevated={elevated}, mock_compiled={mock_compiled})"
    );
    let _ = ctx;
    Ok(SuccessPayload::new(data, human).with_quiet(VERSION))
}

pub fn run_skill() -> Result<SuccessPayload, CliError> {
    let data = json!({
        "name": "switch-ios-installer",
        "version": VERSION,
        "content": SKILL_MD,
    });
    Ok(SuccessPayload::new(data, SKILL_MD).with_quiet(SKILL_MD))
}

pub fn run_doctor(args: &DoctorArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    args.catalog.validate_paths().map_err(CliError::invalid_path)?;
    validate_opt_path(args.cache_dir.as_deref(), "--cache-dir").map_err(CliError::invalid_path)?;

    let mut checks = Vec::new();
    let platform = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let elevated = switch_disk::is_elevated();
    let gui_available = display_available();

    checks.push(DoctorCheck {
        id: "host",
        status: "ok",
        detail: format!("{platform}/{arch}, installer {VERSION}, ipc v{IPC_PROTOCOL_VERSION}"),
        hint: None,
    });

    let cache_dir = args.cache_dir.clone().unwrap_or_else(default_cache_dir);
    let available_bytes = switch_disk::available_space(&cache_dir).ok();
    let total_bytes = switch_disk::total_space(&cache_dir).ok();
    match available_bytes {
        Some(avail) if avail >= RECOMMENDED_CACHE_BYTES => checks.push(DoctorCheck {
            id: "cache_space",
            status: "ok",
            detail: format!("{} free at {}", format_bytes(avail), cache_dir.display()),
            hint: None,
        }),
        Some(avail) => checks.push(DoctorCheck {
            id: "cache_space",
            status: "warn",
            detail: format!(
                "{} free at {} (recommended >= {})",
                format_bytes(avail),
                cache_dir.display(),
                format_bytes(RECOMMENDED_CACHE_BYTES)
            ),
            hint: Some(format!(
                "Free disk space or pass --cache-dir on a larger volume (at least {} recommended).",
                format_bytes(RECOMMENDED_CACHE_BYTES)
            )),
        }),
        None => checks.push(DoctorCheck {
            id: "cache_space",
            status: "warn",
            detail: format!("could not query free space for {}", cache_dir.display()),
            hint: Some("Verify --cache-dir permissions and mount state.".to_owned()),
        }),
    }

    if cfg!(windows) && !elevated {
        checks.push(DoctorCheck {
            id: "elevation",
            status: "warn",
            detail: "running without Administrator privileges".to_owned(),
            hint: Some(
                "Read-only checks and --image targets work as standard user; writing a physical microSD card requires an elevated Administrator terminal or GUI UAC prompt."
                    .to_owned(),
            ),
        });
    } else {
        let detail = if elevated {
            "running with elevated privileges".to_owned()
        } else {
            "standard user (OS helper elevates raw disk opens on demand)".to_owned()
        };
        checks.push(DoctorCheck {
            id: "elevation",
            status: "ok",
            detail,
            hint: None,
        });
    }

    checks.push(DoctorCheck {
        id: "display",
        status: "ok",
        detail: if gui_available {
            "desktop GUI available".to_owned()
        } else {
            "headless environment (use TUI or CLI subcommands with --json)".to_owned()
        },
        hint: None,
    });

    let catalog_check = check_catalog(args);
    checks.push(catalog_check);

    let sessions = list_sessions(ctx.mock).unwrap_or_default();
    let session_ids: Vec<String> = sessions.iter().map(|s| s.session_id.clone()).collect();
    checks.push(DoctorCheck {
        id: "sessions",
        status: "ok",
        detail: format!("{} active local session(s)", sessions.len()),
        hint: None,
    });

    let has_fail = checks.iter().any(|c| c.status == "fail");
    let has_warn = checks.iter().any(|c| c.status == "warn");
    let overall = if has_fail {
        "fail"
    } else if has_warn {
        "warn"
    } else {
        "ok"
    };

    let mut next_commands = vec![
        format_command(&ctx.invoked_bin, &["cards", "list", "--json"]),
        format_command(&ctx.invoked_bin, &["builds", "list", "--json"]),
    ];
    if let Some(first_session) = session_ids.first() {
        next_commands.push(format_command(
            &ctx.invoked_bin,
            &["session", "status", "--session", first_session, "--json"],
        ));
    }

    let mut human = format!("Doctor status: {overall}\n");
    for check in &checks {
        human.push_str(&format!("  [{:<4}] {:<12} {}\n", check.status, check.id, check.detail));
        if let Some(hint) = &check.hint {
            human.push_str(&format!("         hint: {hint}\n"));
        }
    }

    let data = json!({
        "status": overall,
        "platform": platform,
        "arch": arch,
        "version": VERSION,
        "elevated": elevated,
        "gui_available": gui_available,
        "cache_path": cache_dir.display().to_string(),
        "cache_available_bytes": available_bytes,
        "cache_total_bytes": total_bytes,
        "active_sessions": session_ids,
        "checks": checks,
        "next_commands": next_commands,
    });
    let exit_code = if has_fail { EXIT_GENERAL } else { EXIT_OK };
    Ok(SuccessPayload::new(data, human)
        .with_quiet(overall)
        .with_exit_code(exit_code))
}

fn check_catalog(args: &DoctorArgs) -> DoctorCheck {
    if let Some(path) = args.catalog.catalog.as_deref() {
        return match load_catalog(Some(path), None, None) {
            Ok(cat) => DoctorCheck {
                id: "catalog",
                status: "ok",
                detail: format!(
                    "local catalog {} valid (release {}, {} build(s))",
                    path.display(),
                    cat.release,
                    cat.builds.len()
                ),
                hint: None,
            },
            Err(err) => DoctorCheck {
                id: "catalog",
                status: "fail",
                detail: format!("local catalog {} failed: {err}", path.display()),
                hint: Some("Check the catalog file path and JSON format.".to_owned()),
            },
        };
    }

    if args.offline {
        return DoctorCheck {
            id: "catalog",
            status: "ok",
            detail: "remote catalog check skipped (--offline)".to_owned(),
            hint: None,
        };
    }

    let url = args
        .catalog
        .catalog_url
        .clone()
        .unwrap_or_else(|| switch_catalog::catalog_url(args.catalog.release_tag.as_deref()));
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(5))
        .user_agent("switch-ios-installer")
        .build();
    let Ok(client) = client else {
        return DoctorCheck {
            id: "catalog",
            status: "warn",
            detail: "could not initialize HTTP client for catalog check".to_owned(),
            hint: Some("Pass --catalog <path> for offline operation.".to_owned()),
        };
    };
    match client.head(&url).send() {
        Ok(resp) if resp.status().is_success() || resp.status().is_redirection() => DoctorCheck {
            id: "catalog",
            status: "ok",
            detail: format!("reachable at {url}"),
            hint: None,
        },
        Ok(resp) => DoctorCheck {
            id: "catalog",
            status: "warn",
            detail: format!("catalog URL returned HTTP {}", resp.status().as_u16()),
            hint: Some("Verify network access, --release-tag, or pass --catalog <path> for offline use.".to_owned()),
        },
        Err(err) => DoctorCheck {
            id: "catalog",
            status: "warn",
            detail: format!("catalog unreachable ({err})"),
            hint: Some("Offline environments can pass --catalog <path> and --assets-dir <dir>.".to_owned()),
        },
    }
}
