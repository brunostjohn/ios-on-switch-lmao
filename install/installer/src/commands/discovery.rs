// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;

use serde_json::json;
use switch_engine::load_catalog;
use switch_session::{BuildOption, CardOption, LocalOverrides, format_bytes};
use switch_session_live::{catalog_to_build_options, probe_image_card, verify_card_or_image};

use crate::cli::{CatalogArgs, VerifyArgs};
use crate::commands::{ExecContext, build_backend};
use crate::envelope::{CliError, EXIT_USAGE, SuccessPayload};
use crate::validate::{closest_match, format_command, validate_opt_path, validate_safe_path};

pub fn run_cards_list(image: Option<&Path>, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    validate_opt_path(image, "--image")
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Pass a path without '..' segments."))?;

    let backend = build_backend(ctx, LocalOverrides::default(), image.map(Path::to_path_buf))?;
    let all_cards = backend
        .list_cards()
        .map_err(|e| CliError::general("card_discovery_failed", e.to_string()))?;

    let total = all_cards.len();
    let cards: Vec<CardOption> = match ctx.limit {
        Some(limit) => all_cards.into_iter().take(limit).collect(),
        None => all_cards,
    };
    let returned = cards.len();
    let truncated = returned < total;

    let mut next_commands = Vec::new();
    if let Some(first) = cards.first() {
        let inspect_target = if first.is_image_file {
            first.device_path.as_str()
        } else {
            first.id.as_str()
        };
        next_commands.push(format_command(
            &ctx.invoked_bin,
            &["cards", "inspect", inspect_target, "--json"],
        ));
        if first.is_image_file {
            next_commands.push(format_command(
                &ctx.invoked_bin,
                &["plan", "--image", &first.device_path, "--json"],
            ));
        } else {
            next_commands.push(format_command(
                &ctx.invoked_bin,
                &["plan", "--card", &first.id, "--json"],
            ));
        }
    }

    let human = format_cards_human(&cards);
    let quiet = cards.iter().map(|c| c.id.as_str()).collect::<Vec<_>>().join("\n");
    let data = json!({
        "cards": cards,
        "total": total,
        "returned": returned,
        "truncated": truncated,
        "limit": ctx.limit,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human).with_quiet(quiet))
}

pub fn run_cards_inspect(target: &str, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    validate_safe_path(Path::new(target), "target")
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Pass a card id or safe file path."))?;

    let path = Path::new(target);
    let card = if !ctx.mock && path.is_file() {
        probe_image_card(path, 0)
            .map_err(|e| CliError::general("probe_failed", format!("failed to inspect image {target:?}: {e}")))?
    } else {
        let backend = build_backend(ctx, LocalOverrides::default(), None)?;
        let cards = backend
            .list_cards()
            .map_err(|e| CliError::general("card_discovery_failed", e.to_string()))?;
        find_card_matching(&cards, target).cloned().ok_or_else(|| {
            let ids: Vec<String> = cards.iter().map(|c| c.id.clone()).collect();
            let suggestion = closest_match(target, &ids).map(str::to_owned);
            let mut next = Vec::new();
            if let Some(s) = &suggestion {
                next.push(format_command(&ctx.invoked_bin, &["cards", "inspect", s, "--json"]));
            }
            next.push(format_command(&ctx.invoked_bin, &["cards", "list", "--json"]));
            let hint = match &suggestion {
                Some(s) => format!("Card {target:?} not found. Did you mean {s:?}?"),
                None if ids.is_empty() => {
                    "No removable microSD cards were detected. Insert a card or pass a local disk image path."
                        .to_owned()
                }
                None => format!("Available cards: {}", ids.join(", ")),
            };
            CliError::not_found("card_not_found", format!("card or image {target:?} not found"))
                .with_hint(hint)
                .with_context(json!({
                    "target": target,
                    "did_you_mean": suggestion,
                    "available_cards": ids,
                }))
                .with_next_commands(next)
        })?
    };

    let mut next_commands = Vec::new();
    let target_flag = if card.is_image_file { "--image" } else { "--card" };
    let target_val = if card.is_image_file {
        card.device_path.as_str()
    } else {
        card.id.as_str()
    };
    if card.pending_journal.is_some() {
        next_commands.push(format_command(
            &ctx.invoked_bin,
            &["plan", target_flag, target_val, "--resume", "--json"],
        ));
    } else {
        next_commands.push(format_command(
            &ctx.invoked_bin,
            &["plan", target_flag, target_val, "--json"],
        ));
    }
    if card.slot.has_slot() {
        next_commands.push(format_command(&ctx.invoked_bin, &["verify", target_val, "--json"]));
    }

    let human = format_card_detail_human(&card);
    let data = json!({
        "card": card,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human).with_quiet(card.id.clone()))
}

pub fn run_builds_list(args: &CatalogArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    args.validate_paths()
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Pass a path without '..' segments."))?;

    let (release, all_builds): (Option<String>, Vec<BuildOption>) = if ctx.mock {
        let backend = build_backend(ctx, LocalOverrides::default(), None)?;
        let builds = backend
            .list_builds()
            .map_err(|e| CliError::general("catalog_failed", e.to_string()))?;
        let rel = builds.first().map(|b| b.release_tag.clone());
        (rel, builds)
    } else {
        let cat = load_catalog(
            args.catalog.as_deref(),
            args.catalog_url.as_deref(),
            args.release_tag.as_deref(),
        )
        .map_err(|e| map_catalog_error(&e, ctx))?;
        let rel = Some(cat.release.clone());
        let builds = catalog_to_build_options(&cat);
        (rel, builds)
    };

    let total = all_builds.len();
    let builds: Vec<BuildOption> = match ctx.limit {
        Some(limit) => all_builds.into_iter().take(limit).collect(),
        None => all_builds,
    };
    let returned = builds.len();
    let truncated = returned < total;

    let mut next_commands = Vec::new();
    if let Some(first_ok) = builds.iter().find(|b| b.is_supported()) {
        next_commands.push(format_command(&ctx.invoked_bin, &["cards", "list", "--json"]));
        if let Some(cat_path) = args.catalog.as_deref() {
            let cat_str = cat_path.to_string_lossy();
            next_commands.push(format_command(
                &ctx.invoked_bin,
                &["plan", "--build", &first_ok.id, "--catalog", &cat_str, "--json"],
            ));
        }
    }

    let human = format_builds_human(release.as_deref(), &builds);
    let quiet = builds.iter().map(|b| b.id.as_str()).collect::<Vec<_>>().join("\n");
    let data = json!({
        "release": release,
        "builds": builds,
        "total": total,
        "returned": returned,
        "truncated": truncated,
        "limit": ctx.limit,
        "next_commands": next_commands,
    });
    Ok(SuccessPayload::new(data, human).with_quiet(quiet))
}

pub fn run_verify(args: &VerifyArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    validate_safe_path(Path::new(&args.target), "target")
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Pass a card id or safe file path."))?;

    let report = verify_card_or_image(Path::new(&args.target), args.image).map_err(|e| {
        let msg = e.to_string();
        if msg.contains("not found") {
            CliError::not_found("target_not_found", msg)
                .with_hint("Run `cards list --json` to see available removable cards, or pass a valid disk image path.")
                .with_next_commands(vec![format_command(&ctx.invoked_bin, &["cards", "list", "--json"])])
        } else if msg.contains("pending journal") || msg.contains("interrupted partition journal") {
            let flag = if args.image || Path::new(&args.target).is_file() {
                "--image"
            } else {
                "--card"
            };
            CliError::conflict("pending_journal", msg)
                .with_hint("Resume the interrupted partition journal before verifying.")
                .with_next_commands(vec![format_command(
                    &ctx.invoked_bin,
                    &["plan", flag, &args.target, "--resume", "--json"],
                )])
        } else {
            CliError::general("verify_failed", msg)
                .with_hint("Inspect the card layout to check whether an iOS APFS partition is present.")
                .with_next_commands(vec![format_command(
                    &ctx.invoked_bin,
                    &["cards", "inspect", &args.target, "--json"],
                )])
        }
    })?;

    let human = format!(
        "Verified {}: GPT partition #{} ({}), {} APFS volume(s) [data={}, preboot={}], overlay={}, bootstrap={}, gpu_stage={}",
        args.target,
        report.partition_index,
        format_bytes(report.partition_bytes),
        report.volume_count,
        report.data_volume_name,
        report.preboot_volume_name,
        report.has_overlay,
        report.has_bootstrap,
        report.has_gpu_stage
    );
    let data = json!({
        "ok": true,
        "target": args.target,
        "partition_index": report.partition_index,
        "partition_bytes": report.partition_bytes,
        "boot_volume_sectors": report.boot_volume_sectors,
        "volume_count": report.volume_count,
        "data_volume_name": report.data_volume_name,
        "preboot_volume_name": report.preboot_volume_name,
        "has_overlay": report.has_overlay,
        "has_bootstrap": report.has_bootstrap,
        "has_gpu_stage": report.has_gpu_stage,
    });
    Ok(SuccessPayload::new(data, human).with_quiet("ok"))
}

pub fn find_card_matching<'a>(cards: &'a [CardOption], selector: &str) -> Option<&'a CardOption> {
    cards
        .iter()
        .find(|c| c.id == selector || c.device_path == selector)
        .or_else(|| cards.iter().find(|c| c.id.eq_ignore_ascii_case(selector)))
}

pub fn map_catalog_error(err: &switch_engine::EngineError, ctx: &ExecContext) -> CliError {
    match err {
        switch_engine::EngineError::Http(msg) => CliError::transient("catalog_fetch_failed", msg.clone())
            .with_hint("Check network connectivity or supply a local catalog via --catalog <path>.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["doctor", "--json"])]),
        switch_engine::EngineError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
            CliError::not_found("catalog_not_found", err.to_string()).with_hint("Check the path passed to --catalog.")
        }
        other => CliError::general("catalog_error", other.to_string())
            .with_hint("Verify the catalog JSON format or update the installer."),
    }
}

fn format_cards_human(cards: &[CardOption]) -> String {
    if cards.is_empty() {
        return "No removable microSD cards found.".to_owned();
    }
    let mut out = String::new();
    for card in cards {
        let hekate = if card.has_hekate { "hekate" } else { "no-hekate" };
        out.push_str(&format!(
            "{}\t{}\t{}\t[{}]\t[{}]\t{}\n",
            card.id,
            card.name,
            format_bytes(card.capacity_bytes),
            card.slot.label(),
            hekate,
            card.layout_summary
        ));
    }
    out
}

fn format_card_detail_human(card: &CardOption) -> String {
    let mut lines = vec![
        format!("Card: {} ({})", card.id, card.name),
        format!("Device: {}", card.device_path),
        format!("Capacity: {}", format_bytes(card.capacity_bytes)),
        format!("Scheme: {}", card.scheme),
        format!("Layout: {}", card.layout_summary),
        format!("Slot: {}", card.slot.label()),
        format!("Hekate: {}", if card.has_hekate { "yes" } else { "no" }),
        format!("Fingerprint: {}", card.card_fingerprint),
    ];
    if let Some(mp) = &card.mount_point {
        lines.push(format!("Mount point: {mp}"));
    }
    if let Some(j) = &card.pending_journal {
        lines.push(format!("Pending journal: {} ({})", j.stage, j.detail));
    }
    if let Some(reason) = &card.unusable_reason {
        lines.push(format!("Unusable: {reason}"));
    }
    lines.join("\n")
}

fn format_builds_human(release: Option<&str>, builds: &[BuildOption]) -> String {
    let mut out = String::new();
    if let Some(rel) = release {
        out.push_str(&format!("Release: {rel}\n"));
    }
    for build in builds {
        match &build.unsupported_reason {
            None => out.push_str(&format!(
                "{}  {}  [{}]  {}\n",
                build.id, build.label, build.product, build.download_summary
            )),
            Some(reason) => out.push_str(&format!("{}  {}  [UNSUPPORTED: {reason}]\n", build.id, build.label)),
        }
    }
    out
}
