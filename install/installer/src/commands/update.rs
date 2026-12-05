// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cli::UpdateArgs;
use crate::commands::ExecContext;
use crate::envelope::{CliError, EXIT_USAGE, SuccessPayload, VERSION};
use crate::validate::{format_command, validate_opt_path, validate_safe_path};

#[derive(Clone, Debug, Deserialize)]
struct ReleaseManifest {
    version: String,
    #[serde(default)]
    assets: BTreeMap<String, ManifestAsset>,
}

#[derive(Clone, Debug, Deserialize)]
struct ManifestAsset {
    name: String,
    url: String,
    sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpdateResult {
    pub action: String,
    pub dry_run: bool,
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub applied: bool,
    pub platform: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub sha256: Option<String>,
    pub target_path: Option<String>,
    pub note: Option<String>,
    pub next_commands: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Semver {
    major: u64,
    minor: u64,
    patch: u64,
    is_release: bool,
}

pub fn run_update(args: &UpdateArgs, ctx: &ExecContext) -> Result<SuccessPayload, CliError> {
    if !args.check && !args.apply {
        return Err(CliError::usage("`update` requires either `--check` or `--apply`")
            .with_hint("Updates are always explicit. Pass `--check` to inspect or `--apply` to install.")
            .with_next_commands(vec![
                format_command(&ctx.invoked_bin, &["update", "--check", "--json"]),
                format_command(&ctx.invoked_bin, &["update", "--apply", "--dry-run", "--json"]),
            ]));
    }
    validate_opt_path(args.manifest.as_deref(), "--manifest")
        .map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m).with_hint("Use a path without '..' segments."))?;

    let manifest = load_manifest(args, ctx)?;
    let platform = current_platform_key();
    let asset = find_platform_asset(&manifest, &platform);

    let current_sv = parse_semver(VERSION);
    let latest_sv = parse_semver(&manifest.version).ok_or_else(|| {
        CliError::general(
            "invalid_manifest",
            format!("manifest version {:?} is not valid semver", manifest.version),
        )
    })?;
    let update_available = current_sv.is_some_and(|cur| latest_sv > cur);
    let current_exe = std::env::current_exe().ok();

    if args.check {
        let mut next_commands = Vec::new();
        if update_available {
            if let Some(m) = args.manifest.as_deref() {
                let ms = m.display().to_string();
                next_commands.push(format_command(
                    &ctx.invoked_bin,
                    &["update", "--apply", "--manifest", &ms, "--dry-run", "--json"],
                ));
            } else {
                next_commands.push(format_command(
                    &ctx.invoked_bin,
                    &["update", "--apply", "--dry-run", "--json"],
                ));
            }
        }
        let result = UpdateResult {
            action: "check".to_owned(),
            dry_run: ctx.dry_run,
            current_version: VERSION.to_owned(),
            latest_version: manifest.version.clone(),
            update_available,
            applied: false,
            platform: platform.clone(),
            asset_name: asset.map(|a| a.name.clone()),
            asset_url: asset.map(|a| a.url.clone()),
            sha256: asset.map(|a| a.sha256.clone()),
            target_path: current_exe.as_ref().map(|p| p.display().to_string()),
            note: if update_available {
                Some(format!("Update available: {} -> {}", VERSION, manifest.version))
            } else {
                Some("Already at the latest version.".to_owned())
            },
            next_commands,
        };
        let human = if update_available {
            format!(
                "Update available: {} -> {} ({})",
                result.current_version,
                result.latest_version,
                result.asset_name.as_deref().unwrap_or(&platform)
            )
        } else {
            format!("Already up to date ({}).", result.current_version)
        };
        return Ok(
            SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human).with_quiet(
                if update_available {
                    manifest.version
                } else {
                    VERSION.to_owned()
                },
            ),
        );
    }

    // --apply path
    let target_exe = current_exe
        .ok_or_else(|| CliError::general("exe_path_unknown", "could not resolve current executable path"))?;

    if !update_available {
        let result = UpdateResult {
            action: "apply".to_owned(),
            dry_run: ctx.dry_run,
            current_version: VERSION.to_owned(),
            latest_version: manifest.version.clone(),
            update_available: false,
            applied: false,
            platform,
            asset_name: asset.map(|a| a.name.clone()),
            asset_url: asset.map(|a| a.url.clone()),
            sha256: asset.map(|a| a.sha256.clone()),
            target_path: Some(target_exe.display().to_string()),
            note: Some("Already up to date; no binary replaced.".to_owned()),
            next_commands: Vec::new(),
        };
        let human = format!("Already up to date ({VERSION}).");
        return Ok(
            SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human).with_quiet("unchanged"),
        );
    }

    let asset = asset.ok_or_else(|| {
        CliError::not_found(
            "asset_not_found",
            format!("release manifest does not include an asset for platform {platform:?}"),
        )
        .with_hint("Download the release manually for this OS/CPU.")
    })?;

    if !is_valid_sha256_hex(&asset.sha256) {
        return Err(CliError::general(
            "invalid_manifest",
            format!("manifest sha256 for {} is not a 64-character hex digest", asset.name),
        ));
    }

    let in_macos_app = target_exe.to_string_lossy().contains(".app/Contents/MacOS/");
    if in_macos_app && !ctx.dry_run {
        return Err(CliError::permission(
            "app_bundle_managed",
            "cannot atomically replace a binary inside a signed macOS .app bundle",
        )
        .with_hint(format!(
            "Download {} from {} and replace the .app bundle in Applications.",
            asset.name, asset.url
        )));
    }

    if ctx.dry_run {
        let note = if in_macos_app {
            "Executable is inside a macOS .app bundle; replace the .app bundle manually."
        } else {
            "Dry run: manifest verified; no download or replacement performed."
        };
        let result = UpdateResult {
            action: "apply".to_owned(),
            dry_run: true,
            current_version: VERSION.to_owned(),
            latest_version: manifest.version.clone(),
            update_available: true,
            applied: false,
            platform,
            asset_name: Some(asset.name.clone()),
            asset_url: Some(asset.url.clone()),
            sha256: Some(asset.sha256.clone()),
            target_path: Some(target_exe.display().to_string()),
            note: Some(note.to_owned()),
            next_commands: vec![format_command(&ctx.invoked_bin, &["update", "--apply", "--json"])],
        };
        let human = format!(
            "Dry run: would update {} -> {} from {} into {}",
            VERSION,
            manifest.version,
            asset.url,
            target_exe.display()
        );
        return Ok(SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human).with_quiet("dry_run"));
    }

    let parent = target_exe
        .parent()
        .ok_or_else(|| CliError::general("invalid_target", "executable path has no parent directory"))?;
    let staged = parent.join(format!(".switch-ios-installer.update.{}.tmp", std::process::id()));
    let actual_sha = download_and_hash_to_file(&asset.url, args.manifest.as_deref(), &staged)?;
    if !actual_sha.eq_ignore_ascii_case(&asset.sha256) {
        let _ = fs::remove_file(&staged);
        return Err(CliError::transient(
            "sha256_mismatch",
            format!(
                "downloaded {} SHA-256 mismatch: expected {}, got {actual_sha}",
                asset.name, asset.sha256
            ),
        )
        .with_hint("Retry `update --apply` or verify the release manifest."));
    }

    install_staged_binary(&staged, &target_exe)?;

    let result = UpdateResult {
        action: "apply".to_owned(),
        dry_run: false,
        current_version: VERSION.to_owned(),
        latest_version: manifest.version.clone(),
        update_available: true,
        applied: true,
        platform,
        asset_name: Some(asset.name.clone()),
        asset_url: Some(asset.url.clone()),
        sha256: Some(actual_sha),
        target_path: Some(target_exe.display().to_string()),
        note: Some(format!("Updated binary to {}.", manifest.version)),
        next_commands: vec![format_command(&ctx.invoked_bin, &["version", "--json"])],
    };
    let human = format!("Updated {} to {}.", target_exe.display(), manifest.version);
    Ok(SuccessPayload::new(serde_json::to_value(&result).unwrap_or_default(), human).with_quiet(manifest.version))
}

fn load_manifest(args: &UpdateArgs, ctx: &ExecContext) -> Result<ReleaseManifest, CliError> {
    let bytes = if let Some(path) = args.manifest.as_deref() {
        fs::read(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CliError::not_found("manifest_not_found", format!("manifest {} not found", path.display()))
                    .with_hint("Check the path passed to --manifest.")
            } else {
                CliError::general("manifest_read_failed", format!("read {}: {e}", path.display()))
            }
        })?
    } else {
        let url = args.release_url.clone().unwrap_or_else(|| {
            format!(
                "https://github.com/{}/releases/latest/download/release-manifest.json",
                switch_catalog::REPO
            )
        });
        let client = build_client()?;
        let resp = client
            .get(&url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| {
                CliError::transient("manifest_fetch_failed", format!("fetch {url}: {e}"))
                    .with_hint("Check network access or supply a local --manifest file.")
                    .with_next_commands(vec![format_command(&ctx.invoked_bin, &["doctor", "--json"])])
            })?;
        resp.bytes()
            .map(|b| b.to_vec())
            .map_err(|e| CliError::transient("manifest_fetch_failed", format!("read {url}: {e}")))?
    };

    serde_json::from_slice(&bytes).map_err(|e| {
        CliError::general(
            "invalid_manifest",
            format!("failed to parse release-manifest.json: {e}"),
        )
        .with_hint("Verify the manifest JSON schema (version and assets map).")
    })
}

fn download_and_hash_to_file(url: &str, local_manifest: Option<&Path>, dest: &Path) -> Result<String, CliError> {
    let mut hasher = Sha256::new();
    let mut out = File::create(dest).map_err(|e| {
        CliError::permission(
            "stage_write_failed",
            format!("cannot create staged update file {}: {e}", dest.display()),
        )
        .with_hint("Check write permissions on the installer binary directory.")
    })?;

    if let Some(file_path) = url.strip_prefix("file://") {
        if local_manifest.is_none() {
            let _ = fs::remove_file(dest);
            return Err(CliError::usage("file:// asset URLs are only permitted with --manifest"));
        }
        let src_path = Path::new(file_path);
        validate_safe_path(src_path, "asset.url").map_err(|m| CliError::new(EXIT_USAGE, "invalid_path", m))?;
        let mut src = File::open(src_path).map_err(|e| {
            let _ = fs::remove_file(dest);
            CliError::not_found("asset_not_found", format!("open {}: {e}", src_path.display()))
        })?;
        copy_and_hash(&mut src, &mut out, &mut hasher, dest)?;
    } else {
        let client = build_client()?;
        let mut resp = client.get(url).send().and_then(|r| r.error_for_status()).map_err(|e| {
            let _ = fs::remove_file(dest);
            CliError::transient("download_failed", format!("download {url}: {e}"))
        })?;
        copy_and_hash(&mut resp, &mut out, &mut hasher, dest)?;
    }

    out.sync_all().map_err(|e| {
        let _ = fs::remove_file(dest);
        CliError::general("stage_sync_failed", format!("sync {}: {e}", dest.display()))
    })?;
    Ok(hex::encode(hasher.finalize()))
}

fn copy_and_hash<R: Read>(src: &mut R, dst: &mut File, hasher: &mut Sha256, dest_path: &Path) -> Result<(), CliError> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = src.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(dest_path);
            CliError::transient("download_read_failed", e.to_string())
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(dest_path);
            CliError::general("stage_write_failed", e.to_string())
        })?;
    }
    Ok(())
}

fn install_staged_binary(staged: &Path, target: &Path) -> Result<(), CliError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged, fs::Permissions::from_mode(0o755)).map_err(|e| {
            let _ = fs::remove_file(staged);
            CliError::permission("chmod_failed", format!("chmod {}: {e}", staged.display()))
        })?;
        fs::rename(staged, target).map_err(|e| {
            let _ = fs::remove_file(staged);
            CliError::permission(
                "replace_failed",
                format!("atomic replace of {} failed: {e}", target.display()),
            )
            .with_hint("Ensure write permission on the directory containing the installer binary.")
        })?;
        Ok(())
    }
    #[cfg(windows)]
    {
        let backup = std::path::PathBuf::from(format!("{}.old", target.display()));
        let _ = fs::remove_file(&backup);
        fs::rename(target, &backup).map_err(|e| {
            let _ = fs::remove_file(staged);
            CliError::permission("replace_failed", format!("rename existing binary failed: {e}"))
        })?;
        if let Err(e) = fs::rename(staged, target) {
            let _ = fs::rename(&backup, target);
            let _ = fs::remove_file(staged);
            return Err(CliError::permission(
                "replace_failed",
                format!("install new binary failed: {e}"),
            ));
        }
        Ok(())
    }
}

fn build_client() -> Result<reqwest::blocking::Client, CliError> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .user_agent("switch-ios-installer")
        .build()
        .map_err(|e| CliError::general("http_client_failed", e.to_string()))
}

fn current_platform_key() -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{}-{arch}", std::env::consts::OS)
}

fn find_platform_asset<'a>(manifest: &'a ReleaseManifest, platform: &str) -> Option<&'a ManifestAsset> {
    manifest.assets.get(platform).or_else(|| {
        let alt = platform.replace("arm64", "aarch64");
        manifest.assets.get(&alt)
    })
}

fn parse_semver(raw: &str) -> Option<Semver> {
    let trimmed = raw.trim().trim_start_matches('v');
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Semver {
        major,
        minor,
        patch,
        is_release: pre.is_none(),
    })
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
