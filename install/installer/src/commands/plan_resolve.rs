// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::{Path, PathBuf};

use serde_json::json;
use switch_catalog::Catalog;
use switch_engine::{default_cache_dir, load_catalog};
use switch_session::{
    ALIGN_BYTES, BuildOption, CardOption, InstallPlan, LocalOverrides, Mode as SessionMode, SizeConstraints,
    build_plan_from_selection, format_bytes, format_gib,
};
use switch_session_live::{catalog_to_build_options, probe_image_card};

use crate::cli::LocalOverrideArgs;
use crate::commands::discovery::{find_card_matching, map_catalog_error};
use crate::commands::{ExecContext, build_backend};
use crate::envelope::CliError;
use crate::validate::{closest_match, format_command, validate_opt_path, validate_safe_path};

pub struct ExecutionSpec {
    pub command_name: &'static str,
    pub mode: SessionMode,
    pub card_selector: Option<String>,
    pub image_path: Option<PathBuf>,
    pub build_id: Option<String>,
    pub ios_size: Option<u64>,
    pub partition: Option<u32>,
    pub resume: bool,
    pub confirm_device: Option<String>,
    pub plan_hash: Option<String>,
    pub yes: bool,
    pub no_eject: bool,
    pub force_unmount: bool,
    pub stream: bool,
    pub wait: bool,
    pub legacy_image_no_confirm: bool,
    pub local: LocalOverrideArgs,
}

pub struct ResolvedPlan {
    pub card: CardOption,
    pub build: Option<BuildOption>,
    pub catalog: Option<Catalog>,
    pub plan: InstallPlan,
}

pub fn resolve_plan(spec: &ExecutionSpec, ctx: &ExecContext) -> Result<ResolvedPlan, CliError> {
    spec.local.validate_paths().map_err(CliError::invalid_path)?;
    validate_opt_path(spec.image_path.as_deref(), "--image").map_err(CliError::invalid_path)?;
    if let Some(sel) = spec.card_selector.as_deref() {
        validate_safe_path(Path::new(sel), "--card").map_err(CliError::invalid_path)?;
    }

    if spec.card_selector.is_none() && spec.image_path.is_none() {
        return Err(CliError::usage("target required: pass --card <id> or --image <path>")
            .with_hint("List connected cards first with `cards list --json`, or pass a local disk image via `--image`.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["cards", "list", "--json"])]));
    }

    if let Some(bytes) = spec.ios_size
        && (bytes == 0 || !bytes.is_multiple_of(ALIGN_BYTES))
    {
        return Err(
            CliError::usage(format!("iOS partition size {bytes} bytes is not aligned to 16 MiB"))
                .with_hint("Pass a multiple of 16 MiB, such as 32G, 48G, or 64G."),
        );
    }

    let card = resolve_card(spec, ctx)?;
    let (catalog, build) = resolve_build(spec, ctx)?;

    let cache_dir = spec.local.cache_dir.clone().unwrap_or_else(default_cache_dir);
    let host_avail = if ctx.mock {
        build_backend(ctx, LocalOverrides::default(), None)?
            .probe_host_space()
            .available_bytes
    } else {
        switch_disk::available_space(&cache_dir).ok()
    };

    let effective_ios_size = if spec.mode.needs_size() && !spec.resume {
        spec.ios_size
            .or_else(|| card.size_constraints.as_ref().map(SizeConstraints::default_size))
    } else {
        None
    };

    let mut plan = build_plan_from_selection(
        spec.mode,
        &card,
        build.as_ref(),
        effective_ios_size,
        spec.partition,
        spec.resume,
        host_avail,
    );
    if let Some(reason) = &card.unusable_reason {
        plan.warnings.push(reason.clone());
    }
    if let Some(journal) = &card.pending_journal
        && !spec.resume
    {
        plan.warnings.push(format!(
            "Card has an interrupted partition journal ({}: {}). Resume before installing.",
            journal.stage, journal.detail
        ));
    }

    Ok(ResolvedPlan {
        card,
        build,
        catalog,
        plan,
    })
}

fn resolve_card(spec: &ExecutionSpec, ctx: &ExecContext) -> Result<CardOption, CliError> {
    if let Some(path) = spec.image_path.as_deref() {
        if !path.is_file() {
            return Err(CliError::not_found(
                "image_not_found",
                format!("disk image {} does not exist", path.display()),
            )
            .with_hint("Check the path passed to --image."));
        }
        return probe_image_card(path, 0)
            .map_err(|e| CliError::general("probe_failed", format!("failed to probe {}: {e}", path.display())));
    }
    let selector = spec.card_selector.as_deref().unwrap_or("");
    let backend = build_backend(ctx, LocalOverrides::default(), None)?;
    let cards = backend
        .list_cards()
        .map_err(|e| CliError::general("card_discovery_failed", e.to_string()))?;
    find_card_matching(&cards, selector).cloned().ok_or_else(|| {
        let ids: Vec<String> = cards.iter().map(|c| c.id.clone()).collect();
        let suggestion = closest_match(selector, &ids).map(str::to_owned);
        let mut next = Vec::new();
        if let Some(s) = &suggestion {
            next.push(format_command(&ctx.invoked_bin, &["plan", "--card", s, "--json"]));
        }
        next.push(format_command(&ctx.invoked_bin, &["cards", "list", "--json"]));
        let hint = match &suggestion {
            Some(s) => format!("Card {selector:?} not found. Did you mean {s:?}?"),
            None if ids.is_empty() => "No removable microSD cards were detected.".to_owned(),
            None => format!("Available cards: {}", ids.join(", ")),
        };
        CliError::not_found("card_not_found", format!("removable card {selector:?} not found"))
            .with_hint(hint)
            .with_context(json!({
                "selector": selector,
                "did_you_mean": suggestion,
                "available_cards": ids,
            }))
            .with_next_commands(next)
    })
}

fn resolve_build(spec: &ExecutionSpec, ctx: &ExecContext) -> Result<(Option<Catalog>, Option<BuildOption>), CliError> {
    if !spec.mode.needs_build() || spec.resume {
        return Ok((None, None));
    }
    let (catalog, builds) = if ctx.mock {
        let backend = build_backend(ctx, LocalOverrides::default(), None)?;
        let builds = backend
            .list_builds()
            .map_err(|e| CliError::general("catalog_error", e.to_string()))?;
        (None, builds)
    } else {
        let cat = load_catalog(
            spec.local.catalog.as_deref(),
            spec.local.catalog_url.as_deref(),
            spec.local.release_tag.as_deref(),
        )
        .map_err(|e| map_catalog_error(&e, ctx))?;
        let builds = catalog_to_build_options(&cat);
        (Some(cat), builds)
    };

    let chosen = match spec.build_id.as_deref() {
        Some(wanted) => {
            let found = builds
                .iter()
                .find(|b| b.id.eq_ignore_ascii_case(wanted))
                .cloned()
                .ok_or_else(|| {
                    let ids: Vec<String> = builds.iter().map(|b| b.id.clone()).collect();
                    let suggestion = closest_match(wanted, &ids).map(str::to_owned);
                    let hint = match &suggestion {
                        Some(s) => format!("Build {wanted:?} not found. Did you mean {s:?}?"),
                        None => format!("Available builds: {}", ids.join(", ")),
                    };
                    CliError::not_found("build_not_found", format!("build {wanted:?} not found in catalog"))
                        .with_hint(hint)
                        .with_context(json!({
                            "build": wanted,
                            "did_you_mean": suggestion,
                            "available_builds": ids,
                        }))
                        .with_next_commands(vec![format_command(&ctx.invoked_bin, &["builds", "list", "--json"])])
                })?;
            if let Some(reason) = &found.unsupported_reason {
                let supported: Vec<String> = builds
                    .iter()
                    .filter(|b| b.is_supported())
                    .map(|b| b.id.clone())
                    .collect();
                return Err(CliError::usage(format!("build {} is unsupported: {reason}", found.id))
                    .with_hint("Select a supported build from `builds list --json` or update the installer.")
                    .with_context(json!({
                        "build": found.id,
                        "reason": reason,
                        "supported_builds": supported,
                    }))
                    .with_next_commands(vec![format_command(&ctx.invoked_bin, &["builds", "list", "--json"])]));
            }
            found
        }
        None => builds.iter().find(|b| b.is_supported()).cloned().ok_or_else(|| {
            CliError::not_found("no_supported_build", "no supported build found in catalog")
                .with_hint("Update the installer or pass a compatible --catalog file.")
        })?,
    };
    Ok((catalog, Some(chosen)))
}

pub fn infer_mode_for_target(card: Option<&str>, image: Option<&Path>, ctx: &ExecContext) -> SessionMode {
    if let Some(path) = image
        && path.is_file()
        && let Ok(c) = probe_image_card(path, 0)
        && c.slot.has_slot()
    {
        return SessionMode::Install;
    }
    if let Some(sel) = card
        && let Ok(backend) = build_backend(ctx, LocalOverrides::default(), None)
        && let Ok(cards) = backend.list_cards()
        && let Some(found) = find_card_matching(&cards, sel)
        && found.slot.has_slot()
    {
        return SessionMode::Install;
    }
    SessionMode::PartitionAndInstall
}

pub fn build_concrete_execute_command(
    spec: &ExecutionSpec,
    resolved: &ResolvedPlan,
    ctx: &ExecContext,
    dry_run: bool,
) -> String {
    let subcmd = if resolved.plan.resume_journal {
        "resume"
    } else if resolved.plan.mode == SessionMode::Partition {
        "partition"
    } else {
        "install"
    };
    let mut parts: Vec<String> = vec![subcmd.to_owned()];
    if subcmd == "install" && resolved.plan.mode == SessionMode::PartitionAndInstall {
        parts.push("--mode".to_owned());
        parts.push("partition-and-install".to_owned());
    }
    if resolved.card.is_image_file {
        parts.push("--image".to_owned());
        parts.push(resolved.card.device_path.clone());
    } else {
        parts.push("--card".to_owned());
        parts.push(resolved.card.id.clone());
    }
    if let Some(build_id) = &resolved.plan.build_id {
        parts.push("--build".to_owned());
        parts.push(build_id.clone());
    }
    if let Some(size) = resolved.plan.ios_size_bytes {
        parts.push("--ios-size".to_owned());
        parts.push(size.to_string());
    }
    if let Some(cat) = spec.local.catalog.as_deref() {
        parts.push("--catalog".to_owned());
        parts.push(cat.display().to_string());
    }
    parts.push("--plan-hash".to_owned());
    parts.push(resolved.plan.plan_hash.clone());
    if dry_run {
        parts.push("--dry-run".to_owned());
    } else {
        parts.push("--confirm-device".to_owned());
        parts.push(resolved.card.id.clone());
        parts.push("--yes".to_owned());
    }
    if ctx.mock {
        parts.push("--mock".to_owned());
    }
    parts.push("--json".to_owned());
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    format_command(&ctx.invoked_bin, &refs)
}

pub fn build_concrete_resume_command(spec: &ExecutionSpec, resolved: &ResolvedPlan, ctx: &ExecContext) -> String {
    let mut parts = vec!["resume".to_owned()];
    if resolved.card.is_image_file {
        parts.push("--image".to_owned());
        parts.push(resolved.card.device_path.clone());
    } else {
        parts.push("--card".to_owned());
        parts.push(resolved.card.id.clone());
    }
    parts.push("--confirm-device".to_owned());
    parts.push(resolved.card.id.clone());
    parts.push("--yes".to_owned());
    if let Some(cache) = spec.local.cache_dir.as_deref() {
        parts.push("--cache-dir".to_owned());
        parts.push(cache.display().to_string());
    }
    parts.push("--json".to_owned());
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    format_command(&ctx.invoked_bin, &refs)
}

pub fn format_plan_human(plan: &InstallPlan, card: &CardOption, build: Option<&BuildOption>, dry_run: bool) -> String {
    let mut lines = Vec::new();
    let header = if dry_run { "Dry run" } else { "Plan" };
    lines.push(format!("{header}: {} (hash {})", plan.mode.cli_name(), plan.plan_hash));
    lines.push(format!(
        "Target: {} ({}, {})",
        card.id,
        card.name,
        format_bytes(card.capacity_bytes)
    ));
    lines.push(format!("Layout: {}", card.layout_summary));
    lines.push(format!("Slot: {}", card.slot.label()));
    if let Some(b) = build {
        lines.push(format!(
            "Build: {} ({}, {}, min partition {})",
            b.id,
            b.label,
            b.product,
            format_gib(b.min_partition_bytes)
        ));
    }
    if let Some(size) = plan.ios_size_bytes {
        lines.push(format!("iOS partition size: {}", format_gib(size)));
    }
    if let Some(j) = &card.pending_journal {
        lines.push(format!("Pending journal: {} ({})", j.stage, j.detail));
    }
    for warn in &plan.warnings {
        lines.push(format!("Warning: {warn}"));
    }
    if dry_run {
        lines.push("No writes performed (--dry-run).".to_owned());
    }
    lines.join("\n")
}

pub fn check_write_gates(spec: &ExecutionSpec, resolved: &ResolvedPlan, ctx: &ExecContext) -> Result<(), CliError> {
    let need_confirm = !(spec.legacy_image_no_confirm && resolved.card.is_image_file);
    if need_confirm {
        let exec_cmd = build_concrete_execute_command(spec, resolved, ctx, false);
        if !spec.yes || spec.confirm_device.is_none() {
            return Err(CliError::permission(
                "confirmation_required",
                format!(
                    "refusing destructive write to {} without --confirm-device {} and --yes",
                    resolved.card.id, resolved.card.id
                ),
            )
            .with_hint("Pass both `--confirm-device <token>` and `--yes` (plus `--plan-hash` from `plan`) to proceed.")
            .with_context(json!({
                "card_id": resolved.card.id,
                "device_path": resolved.card.device_path,
                "plan_hash": resolved.plan.plan_hash,
            }))
            .with_next_commands(vec![exec_cmd]));
        }
        let got = spec.confirm_device.as_deref().unwrap_or("");
        if !resolved.card.matches_confirm(got) {
            return Err(CliError::permission(
                "confirmation_mismatch",
                format!(
                    "confirmation token {got:?} does not match target card token {:?}",
                    resolved.card.id
                ),
            )
            .with_hint("Pass the exact target card token shown in `cards list` or `plan`.")
            .with_context(json!({
                "got": got,
                "expected": resolved.card.id,
                "plan_hash": resolved.plan.plan_hash,
            }))
            .with_next_commands(vec![exec_cmd]));
        }
    }

    if let Some(reason) = &resolved.card.unusable_reason {
        return Err(CliError::conflict("card_unusable", reason.clone())
            .with_hint("Inspect the card layout or select another card.")
            .with_next_commands(vec![format_command(&ctx.invoked_bin, &["cards", "list", "--json"])]));
    }
    if !resolved.card.has_hekate && !resolved.card.is_image_file {
        return Err(
            CliError::permission("hekate_not_found", "hekate was not found on the selected microSD card")
                .with_hint("Install hekate onto the microSD card first before installing iPadOS.")
                .with_next_commands(vec![format_command(
                    &ctx.invoked_bin,
                    &["cards", "inspect", &resolved.card.id, "--json"],
                )]),
        );
    }
    if let Some(avail) = resolved.plan.host_available_bytes
        && resolved.plan.host_required_bytes > 0
        && avail < resolved.plan.host_required_bytes
    {
        return Err(CliError::conflict(
            "insufficient_host_space",
            format!(
                "host cache volume has {} free, but {} is required",
                format_bytes(avail),
                format_bytes(resolved.plan.host_required_bytes)
            ),
        )
        .with_hint("Free space on the host volume or pass `--cache-dir` pointing to a volume with more free space.")
        .with_next_commands(vec![format_command(&ctx.invoked_bin, &["doctor", "--json"])]));
    }
    Ok(())
}
