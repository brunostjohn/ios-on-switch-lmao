// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::PathBuf;

use clap::Args;
use switch_engine::LocalInputs;
use switch_session::LocalOverrides;

use crate::validate::validate_opt_path;

#[derive(Clone, Debug, Default, Args)]
pub struct CatalogArgs {
    /// Release tag for remote catalog.json (defaults to latest release).
    #[arg(long)]
    pub release_tag: Option<String>,
    /// Override remote catalog.json URL.
    #[arg(long)]
    pub catalog_url: Option<String>,
    /// Local catalog.json file override (offline mode).
    #[arg(long)]
    pub catalog: Option<PathBuf>,
}

impl CatalogArgs {
    pub fn validate_paths(&self) -> Result<(), String> {
        validate_opt_path(self.catalog.as_deref(), "--catalog")
    }
}

#[derive(Clone, Debug, Default, Args)]
pub struct LocalOverrideArgs {
    /// Release tag for remote catalog.json (defaults to latest release).
    #[arg(long)]
    pub release_tag: Option<String>,
    /// Override remote catalog.json URL.
    #[arg(long)]
    pub catalog_url: Option<String>,
    /// Local catalog.json file override (offline mode).
    #[arg(long)]
    pub catalog: Option<PathBuf>,
    /// Local directory containing downloaded release assets.
    #[arg(long)]
    pub assets_dir: Option<PathBuf>,
    /// Local boot asset tar override.
    #[arg(long)]
    pub boot_tar: Option<PathBuf>,
    /// Local prebuilt boot files directory override.
    #[arg(long)]
    pub boot_files_dir: Option<PathBuf>,
    /// Local IPSW zip file override.
    #[arg(long)]
    pub ipsw: Option<PathBuf>,
    /// Local OS APFS/UDIF image override.
    #[arg(long)]
    pub os_dmg: Option<PathBuf>,
    /// Local SystemOS cryptex image override.
    #[arg(long)]
    pub system_cryptex: Option<PathBuf>,
    /// Local AppOS cryptex image override.
    #[arg(long)]
    pub app_cryptex: Option<PathBuf>,
    /// Local overlay tree directory or .tar archive merged into Switch/overlay.
    #[arg(long)]
    pub overlay_dir: Option<PathBuf>,
    /// Optional built-in Installer app pin manifest (installer-bundle.json).
    #[arg(long)]
    pub overlay_builtin_pin: Option<PathBuf>,
    /// Optional Installer migration seed pin manifest (installer-seed.json).
    #[arg(long)]
    pub overlay_seed_pin: Option<PathBuf>,
    /// Local rootless bootstrap package directory or payload .tar archive.
    #[arg(long)]
    pub bootstrap_dir: Option<PathBuf>,
    /// Optional GPU bundle directory, gpu.stage manifest, or .tar archive merged onto Data.
    #[arg(long)]
    pub gpu_dir: Option<PathBuf>,
    /// Optional shader seed tree directory or .tar archive merged onto Data.
    #[arg(long)]
    pub shader_seed_dir: Option<PathBuf>,
    /// Optional checked byte-edit table for arm64e pretranslation.
    #[arg(long)]
    pub pretranslate_edits: Option<PathBuf>,
    /// Optional translator version string recorded in pretranslation manifests.
    #[arg(long)]
    pub translator_version: Option<String>,
    /// Optional precomputed OS pretranslation delta directory.
    #[arg(long)]
    pub pretranslated_os_dir: Option<PathBuf>,
    /// Optional precomputed SystemOS cryptex pretranslation delta directory.
    #[arg(long)]
    pub pretranslated_system_cryptex_dir: Option<PathBuf>,
    /// Optional precomputed AppOS cryptex pretranslation delta directory.
    #[arg(long)]
    pub pretranslated_app_cryptex_dir: Option<PathBuf>,
    /// Override cache/work directory.
    #[arg(long)]
    pub cache_dir: Option<PathBuf>,
    /// Override run log file path.
    #[arg(long)]
    pub log_file: Option<PathBuf>,
}

impl LocalOverrideArgs {
    pub fn validate_paths(&self) -> Result<(), String> {
        let checks: [(&str, Option<&std::path::Path>); 20] = [
            ("--catalog", self.catalog.as_deref()),
            ("--assets-dir", self.assets_dir.as_deref()),
            ("--boot-tar", self.boot_tar.as_deref()),
            ("--boot-files-dir", self.boot_files_dir.as_deref()),
            ("--ipsw", self.ipsw.as_deref()),
            ("--os-dmg", self.os_dmg.as_deref()),
            ("--system-cryptex", self.system_cryptex.as_deref()),
            ("--app-cryptex", self.app_cryptex.as_deref()),
            ("--overlay-dir", self.overlay_dir.as_deref()),
            ("--overlay-builtin-pin", self.overlay_builtin_pin.as_deref()),
            ("--overlay-seed-pin", self.overlay_seed_pin.as_deref()),
            ("--bootstrap-dir", self.bootstrap_dir.as_deref()),
            ("--gpu-dir", self.gpu_dir.as_deref()),
            ("--shader-seed-dir", self.shader_seed_dir.as_deref()),
            ("--pretranslate-edits", self.pretranslate_edits.as_deref()),
            ("--pretranslated-os-dir", self.pretranslated_os_dir.as_deref()),
            (
                "--pretranslated-system-cryptex-dir",
                self.pretranslated_system_cryptex_dir.as_deref(),
            ),
            (
                "--pretranslated-app-cryptex-dir",
                self.pretranslated_app_cryptex_dir.as_deref(),
            ),
            ("--cache-dir", self.cache_dir.as_deref()),
            ("--log-file", self.log_file.as_deref()),
        ];
        for (flag, path) in checks {
            validate_opt_path(path, flag)?;
        }
        Ok(())
    }

    pub fn has_any_set(&self) -> bool {
        self.release_tag.is_some()
            || self.catalog_url.is_some()
            || self.catalog.is_some()
            || self.assets_dir.is_some()
            || self.boot_tar.is_some()
            || self.boot_files_dir.is_some()
            || self.ipsw.is_some()
            || self.os_dmg.is_some()
            || self.system_cryptex.is_some()
            || self.app_cryptex.is_some()
            || self.overlay_dir.is_some()
            || self.overlay_builtin_pin.is_some()
            || self.overlay_seed_pin.is_some()
            || self.bootstrap_dir.is_some()
            || self.gpu_dir.is_some()
            || self.shader_seed_dir.is_some()
            || self.pretranslate_edits.is_some()
            || self.translator_version.is_some()
            || self.pretranslated_os_dir.is_some()
            || self.pretranslated_system_cryptex_dir.is_some()
            || self.pretranslated_app_cryptex_dir.is_some()
            || self.cache_dir.is_some()
            || self.log_file.is_some()
    }

    pub fn to_local_overrides(&self) -> LocalOverrides {
        LocalOverrides {
            catalog_path: self.catalog.clone(),
            catalog_url: self.catalog_url.clone(),
            release_tag: self.release_tag.clone(),
            assets_dir: self.assets_dir.clone(),
            boot_tar: self.boot_tar.clone(),
            boot_files_dir: self.boot_files_dir.clone(),
            ipsw_path: self.ipsw.clone(),
            os_dmg: self.os_dmg.clone(),
            system_cryptex: self.system_cryptex.clone(),
            app_cryptex: self.app_cryptex.clone(),
            overlay_dir: self.overlay_dir.clone(),
            overlay_builtin_pin: self.overlay_builtin_pin.clone(),
            overlay_seed_pin: self.overlay_seed_pin.clone(),
            bootstrap_dir: self.bootstrap_dir.clone(),
            gpu_dir: self.gpu_dir.clone(),
            shader_seed_dir: self.shader_seed_dir.clone(),
            pretranslate_edits: self.pretranslate_edits.clone(),
            translator_version: self.translator_version.clone(),
            pretranslated_os_dir: self.pretranslated_os_dir.clone(),
            pretranslated_system_cryptex_dir: self.pretranslated_system_cryptex_dir.clone(),
            pretranslated_app_cryptex_dir: self.pretranslated_app_cryptex_dir.clone(),
            work_dir: self.cache_dir.clone(),
            log_path: self.log_file.clone(),
        }
    }

    pub fn to_engine_local(&self) -> LocalInputs {
        LocalInputs {
            catalog_path: self.catalog.clone(),
            catalog_url: self.catalog_url.clone(),
            release_tag: self.release_tag.clone(),
            assets_dir: self.assets_dir.clone(),
            boot_tar: self.boot_tar.clone(),
            boot_files_dir: self.boot_files_dir.clone(),
            ipsw_path: self.ipsw.clone(),
            os_dmg: self.os_dmg.clone(),
            system_cryptex: self.system_cryptex.clone(),
            app_cryptex: self.app_cryptex.clone(),
            overlay_dir: self.overlay_dir.clone(),
            overlay_builtin_pin: self.overlay_builtin_pin.clone(),
            overlay_seed_pin: self.overlay_seed_pin.clone(),
            bootstrap_dir: self.bootstrap_dir.clone(),
            gpu_dir: self.gpu_dir.clone(),
            shader_seed_dir: self.shader_seed_dir.clone(),
            pretranslate_edits: self.pretranslate_edits.clone(),
            translator_version: self.translator_version.clone(),
            pretranslated_os_dir: self.pretranslated_os_dir.clone(),
            pretranslated_system_cryptex_dir: self.pretranslated_system_cryptex_dir.clone(),
            pretranslated_app_cryptex_dir: self.pretranslated_app_cryptex_dir.clone(),
        }
    }
}
