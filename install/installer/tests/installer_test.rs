// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::Parser;
use serde_json::Value;
use switch_card::{APFS_TYPE, BASIC_DATA_TYPE, ENTRY_BYTES, Entry, SECTOR};
use switch_catalog::Catalog;
use switch_disk::{Bus, Disk, Partition};
use switch_installer_lib::{
    Cli, CliMode, EXIT_CONFLICT, EXIT_NOT_FOUND, EXIT_OK, EXIT_PERMISSION, EXIT_USAGE, GuardError, SKILL_MD,
    parse_size_bytes, run_with_argv_io, validate_non_interactive,
};
use switch_ipc::IpcServer;
use switch_session::{
    BackendError, BackendRunEvent, BuildOption, CardOption, GIB, HostSpaceInfo, InstallerBackend, InstallerController,
    LocalOverrides, RelocationEstimate, RunOutcome, RunStartRequest, SizeConstraints, SlotStatus,
    compute_card_fingerprint, disk_confirm_token,
};
use switch_session_live::{catalog_to_build_options, probe_disk_card, probe_image_card};
use tempfile::TempDir;

const MIB: u64 = 1024 * 1024;

fn invoke(argv: &[&str]) -> (u8, String, String) {
    invoke_tty(argv, false, false)
}

fn invoke_tty(argv: &[&str], stdin_tty: bool, stdout_tty: bool) -> (u8, String, String) {
    let args: Vec<String> = argv.iter().map(|s| (*s).to_owned()).collect();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run_with_argv_io(args, stdin_tty, stdout_tty, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).expect("stdout utf-8"),
        String::from_utf8(err).expect("stderr utf-8"),
    )
}

fn invoke_json(argv: &[&str]) -> (u8, Value, String) {
    let (code, stdout, stderr) = invoke(argv);
    let parsed: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("expected JSON envelope on stdout ({e}), got:\nstdout={stdout}\nstderr={stderr}"));
    (code, parsed, stderr)
}

fn sample_catalog_json() -> Value {
    let dummy32 = "00".repeat(32);
    let dummy48 = "00".repeat(48);
    let disk_m = |size: u64| {
        serde_json::json!({
            "member": "disk.dmg", "component": "OS", "offset": 0, "stored_size": size, "size": size,
            "sha256": dummy32, "content_sha256": dummy32, "deflated": false, "manifest_digest": dummy48,
            "aea": null, "container": { "format": "raw", "size": size, "sha256": dummy32 }, "im4p": null
        })
    };
    let im4p_m = |fourcc: &str| {
        serde_json::json!({
            "member": "im4p", "component": "Kernel", "offset": 0, "stored_size": 1024, "size": 1024,
            "sha256": dummy32, "content_sha256": dummy32, "deflated": false, "manifest_digest": dummy48,
            "aea": null, "container": null, "im4p": { "fourcc": fourcc, "payload_size": 512, "payload_sha256": dummy32 }
        })
    };
    let members = serde_json::json!({
        "os": disk_m(5 * GIB),
        "system_cryptex": disk_m(3 * GIB),
        "app_cryptex": disk_m(200 * MIB),
        "kernelcache": im4p_m("krnl"),
        "device_tree": im4p_m("dtre"),
        "static_trust_cache": im4p_m("trst"),
        "system_cryptex_trust_cache": im4p_m("rtsc"),
        "app_cryptex_trust_cache": im4p_m("trst"),
    });
    let volumes = serde_json::json!({
        "os_volume_uuid": "11111111-2222-4333-8444-555555555555",
        "system_cryptex_uuid": "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE",
        "system_cryptex_image": "/private/preboot/Switch-Staging/sys.dmg",
        "app_cryptex_uuid": "22222222-3333-4444-8555-666666666666",
        "app_cryptex_image": "/private/preboot/Switch-Staging/app.dmg",
    });
    serde_json::json!({
        "format": 1,
        "release": "v0.3.0",
        "builds": [
            {
                "build": "24B119",
                "version": "27.2",
                "ios": 27,
                "xnu": "12377.121.6",
                "product": "iPad12,1",
                "device_class": "j120ap",
                "ipsw": { "url": "https://example.invalid/24B119.ipsw", "size": 9 * GIB },
                "steps": { "prelink": "fileset", "boot_manifest_hash": "sha384" },
                "members": members,
                "volumes": volumes,
                "derived": {
                    "kernel_virt_base": "0xfffffe0007004000",
                    "quartzcore_metallib_sha256": dummy32,
                    "launchd_catalog_sha256": null,
                    "launchd_catalog_signature_sha256": null,
                    "pretranslated": {}
                },
                "assets": { "boot": { "name": "boot-24B119.tar", "size": 32 * MIB, "sha256": dummy32 } }
            },
            {
                "build": "25A999",
                "version": "28.0",
                "ios": 28,
                "xnu": "13000.0.0",
                "product": "iPad14,1",
                "device_class": "j999ap",
                "ipsw": { "url": "https://example.invalid/25A999.ipsw", "size": 10 * GIB },
                "steps": { "prelink": "fileset_v2", "future_step": "v3" },
                "members": members,
                "volumes": volumes,
                "derived": {
                    "kernel_virt_base": "0xfffffe0007004000",
                    "quartzcore_metallib_sha256": dummy32,
                    "launchd_catalog_sha256": null,
                    "launchd_catalog_signature_sha256": null,
                    "pretranslated": {}
                },
                "assets": {}
            }
        ]
    })
}

fn sample_catalog_with_supported_and_unsupported() -> Catalog {
    Catalog::parse(&serde_json::to_vec(&sample_catalog_json()).unwrap()).unwrap()
}

fn sample_disk(path: &str, model: &str) -> Disk {
    Disk {
        id: format!("id:{path}"),
        path: PathBuf::from(path),
        size: 256 * GIB,
        logical_sector: 512,
        physical_sector: 512,
        removable: true,
        internal: false,
        system: false,
        read_only: false,
        model: model.to_owned(),
        bus: Bus::Usb,
        partitions: vec![
            Partition {
                path: PathBuf::from(format!("{path}s1")),
                number: 1,
                offset: 16 * MIB,
                size: 180 * GIB,
                name: "hos_data".to_owned(),
                kind: "Microsoft Basic Data".to_owned(),
                volumes: Vec::new(),
            },
            Partition {
                path: PathBuf::from(format!("{path}s2")),
                number: 2,
                offset: 180 * GIB + 16 * MIB,
                size: 64 * GIB,
                name: "iOS".to_owned(),
                kind: "Apple_APFS".to_owned(),
                volumes: Vec::new(),
            },
        ],
        volumes: Vec::new(),
    }
}

#[test]
fn cli_parsing_and_size_units() {
    let cli = Cli::try_parse_from([
        "switch-ios-installer",
        "--mode",
        "partition+install",
        "--build",
        "24B119",
        "--image",
        "/tmp/card.img",
        "--ios-size",
        "64G",
        "--yes",
        "--no-eject",
    ])
    .unwrap();
    assert_eq!(cli.legacy.mode, Some(CliMode::PartitionAndInstall));
    assert_eq!(cli.legacy.build.as_deref(), Some("24B119"));
    assert_eq!(cli.legacy.ios_size, Some(64 * GIB));
    assert!(cli.legacy.yes);
    assert!(cli.legacy.no_eject);
    assert!(!cli.should_use_tui(true));

    assert_eq!(parse_size_bytes("64G").unwrap(), 64 * GIB);
    assert_eq!(parse_size_bytes("64GiB").unwrap(), 64 * GIB);
    assert_eq!(parse_size_bytes("48.5G").unwrap(), 48 * GIB + 512 * MIB);
    assert_eq!(parse_size_bytes("16384M").unwrap(), 16 * GIB);
    assert_eq!(parse_size_bytes("33554432").unwrap(), 32 * MIB);
    assert!(parse_size_bytes("").is_err());
    assert!(parse_size_bytes("-4G").is_err());
}

#[test]
fn non_interactive_destructive_guards() {
    let missing_mode = Cli::try_parse_from(["switch-ios-installer", "--card", "disk4", "--yes"]).unwrap();
    assert_eq!(
        validate_non_interactive(&missing_mode, Some("disk4"), true),
        Err(GuardError::MissingMode)
    );

    let missing_target = Cli::try_parse_from(["switch-ios-installer", "--mode", "install", "--yes"]).unwrap();
    assert_eq!(
        validate_non_interactive(&missing_target, None, true),
        Err(GuardError::MissingTarget)
    );

    let no_yes = Cli::try_parse_from(["switch-ios-installer", "--mode", "install", "--card", "disk4"]).unwrap();
    assert!(matches!(
        validate_non_interactive(&no_yes, Some("disk4"), true),
        Err(GuardError::MissingConfirmation { .. })
    ));

    let no_confirm =
        Cli::try_parse_from(["switch-ios-installer", "--mode", "install", "--card", "disk4", "--yes"]).unwrap();
    assert!(matches!(
        validate_non_interactive(&no_confirm, Some("disk4"), true),
        Err(GuardError::MissingConfirmation { .. })
    ));

    let wrong_confirm = Cli::try_parse_from([
        "switch-ios-installer",
        "--mode",
        "install",
        "--card",
        "disk4",
        "--yes",
        "--confirm",
        "disk5",
    ])
    .unwrap();
    assert!(matches!(
        validate_non_interactive(&wrong_confirm, Some("disk4"), true),
        Err(GuardError::ConfirmMismatch { .. })
    ));

    let ok_real_card = Cli::try_parse_from([
        "switch-ios-installer",
        "--mode",
        "install",
        "--card",
        "disk4",
        "--yes",
        "--confirm",
        "disk4",
    ])
    .unwrap();
    assert_eq!(
        validate_non_interactive(&ok_real_card, Some("disk4"), true),
        Ok(switch_engine::Mode::Install)
    );

    let ok_image = Cli::try_parse_from([
        "switch-ios-installer",
        "--mode",
        "partition+install",
        "--image",
        "/tmp/test.img",
        "--ios-size",
        "32G",
    ])
    .unwrap();
    assert_eq!(
        validate_non_interactive(&ok_image, None, true),
        Ok(switch_engine::Mode::PartitionAndInstall)
    );

    let bad_align = Cli::try_parse_from([
        "switch-ios-installer",
        "--mode",
        "partition",
        "--image",
        "/tmp/test.img",
        "--ios-size",
        "100M",
    ])
    .unwrap();
    assert!(matches!(
        validate_non_interactive(&bad_align, None, true),
        Err(GuardError::UnalignedSize(_))
    ));
}

#[test]
fn build_options_dim_unsupported_catalog_records_with_reason() {
    let catalog = sample_catalog_with_supported_and_unsupported();
    let options = catalog_to_build_options(&catalog);
    assert_eq!(options.len(), 2);

    assert_eq!(options[0].id, "24B119");
    assert!(options[0].is_supported());
    assert!(options[0].min_partition_bytes >= 16 * GIB);

    assert_eq!(options[1].id, "25A999");
    assert!(!options[1].is_supported());
    let reason = options[1].unsupported_reason.as_deref().unwrap();
    assert!(reason.contains("fileset_v2") || reason.contains("future_step"));
}

#[test]
fn card_option_mapping_confirm_tokens_and_slots() {
    assert_eq!(disk_confirm_token(Path::new("/dev/disk4")), "disk4");
    assert_eq!(disk_confirm_token(Path::new("/dev/sdb")), "sdb");
    assert_eq!(disk_confirm_token(Path::new(r"\\.\PhysicalDrive2")), "PhysicalDrive2");

    let disk = sample_disk("/dev/disk4", "SanDisk 256GB");
    let card = probe_disk_card(&disk);
    assert_eq!(card.id, "disk4");
    assert!(matches!(
        card.slot,
        SlotStatus::ExistingIos { size_bytes, .. } if size_bytes == 64 * GIB
    ));
    assert!(card.size_constraints.is_some());

    let tmp = TempDir::new().unwrap();
    let img = tmp.path().join("mycard.img");
    write_minimal_gpt_image(&img, 400_000);
    let img_card = probe_image_card(&img, 0).unwrap();
    assert_eq!(img_card.id, "mycard.img");
    assert!(img_card.is_image_file);
    assert!(matches!(img_card.slot, SlotStatus::ExistingIos { .. }));
}

#[test]
fn describe_json_introspects_commands_and_exit_codes() {
    let (code, env, stderr) = invoke_json(&["/opt/switch/switch-ios-installer", "describe", "--json"]);
    assert_eq!(code, EXIT_OK);
    assert!(stderr.is_empty());
    assert_eq!(env["ok"], true);
    assert_eq!(env["meta"]["schema_version"], 1);
    assert_eq!(env["data"]["binary"], "/opt/switch/switch-ios-installer");
    assert_eq!(env["data"]["exit_codes"].as_array().unwrap().len(), 8);

    let names: Vec<&str> = env["data"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    for expected in [
        "version",
        "describe",
        "doctor",
        "cards",
        "builds",
        "plan",
        "install",
        "partition",
        "resume",
        "verify",
        "status",
        "wait",
        "gui",
        "tui",
        "session",
        "skill",
        "update",
    ] {
        assert!(names.contains(&expected), "describe missing command {expected}");
    }
    assert!(
        !names.contains(&"__run-worker"),
        "hidden worker must not leak into describe"
    );

    let (code2, env2, _) = invoke_json(&["switch-ios-installer", "describe", "install", "--json"]);
    assert_eq!(code2, EXIT_OK);
    assert_eq!(env2["data"]["command"]["risk"], "write_disk");
    assert_eq!(env2["data"]["command"]["supports_dry_run"], true);

    let (code3, env3, _) = invoke_json(&["switch-ios-installer", "describe", "instal", "--json"]);
    assert_eq!(code3, EXIT_NOT_FOUND);
    assert_eq!(env3["error"]["code"], "command_not_found");
    assert_eq!(env3["error"]["context"]["did_you_mean"], "install");
}

#[test]
fn pre_parse_json_usage_errors_return_exit_2_and_did_you_mean() {
    let (code, env, stderr) = invoke_json(&["/usr/local/bin/switch-ios-installer", "cardss", "--json"]);
    assert_eq!(code, EXIT_USAGE);
    assert!(stderr.is_empty());
    assert_eq!(env["ok"], false);
    assert!(env["data"].is_null());
    assert_eq!(env["error"]["code"], "usage_error");
    assert_eq!(env["error"]["context"]["did_you_mean"], "cards");
    let next = env["error"]["next_commands"].as_array().unwrap();
    assert!(
        next.iter()
            .any(|c| c.as_str().unwrap().starts_with("/usr/local/bin/switch-ios-installer"))
    );

    let (code2, env2, stderr2) = invoke_json(&["switch-ios-installer", "cards", "list", "--limt", "5", "--json"]);
    assert_eq!(code2, EXIT_USAGE);
    assert!(stderr2.is_empty());
    assert_eq!(env2["error"]["code"], "usage_error");
    assert_eq!(env2["error"]["context"]["did_you_mean"], "--limit");

    let (code3, env3, _) = invoke_json(&["switch-ios-installer", "version", "--ios-size", "64G", "--json"]);
    assert_eq!(code3, EXIT_USAGE);
    assert_eq!(env3["error"]["code"], "usage_error");

    let (code4, env4, _) = invoke_json(&["/opt/bin/switch-ios-installer", "--json"]);
    assert_eq!(code4, EXIT_USAGE);
    assert_eq!(env4["error"]["code"], "usage_error");
    assert!(
        env4["error"]["next_commands"][0]
            .as_str()
            .unwrap()
            .starts_with("/opt/bin/switch-ios-installer")
    );

    let (help_code, help_out, _) = invoke(&["switch-ios-installer", "--help"]);
    assert_eq!(help_code, EXIT_OK);
    assert!(help_out.contains("switch-ios-installer"));

    let (ver_code, ver_out, _) = invoke(&["switch-ios-installer", "--version"]);
    assert_eq!(ver_code, EXIT_OK);
    assert!(ver_out.contains("0.1.0"));
}

#[test]
fn fields_projection_and_limit_control_output_size() {
    let tmp = TempDir::new().unwrap();
    let cat_path = tmp.path().join("catalog.json");
    fs::write(&cat_path, serde_json::to_vec(&sample_catalog_json()).unwrap()).unwrap();

    let (code, env, stderr) = invoke_json(&[
        "switch-ios-installer",
        "builds",
        "list",
        "--catalog",
        cat_path.to_str().unwrap(),
        "--limit",
        "1",
        "--fields",
        "id,label",
        "--json",
    ]);
    assert_eq!(code, EXIT_OK);
    assert!(stderr.is_empty());
    assert_eq!(env["data"]["total"], 2);
    assert_eq!(env["data"]["returned"], 1);
    assert_eq!(env["data"]["truncated"], true);

    let builds = env["data"]["builds"].as_array().unwrap();
    assert_eq!(builds.len(), 1);
    let obj = builds[0].as_object().unwrap();
    assert_eq!(obj.len(), 2);
    assert_eq!(obj["id"], "24B119");
    assert_eq!(obj["label"], "iPadOS 27.2");
}

#[test]
fn path_traversal_rejected_with_exit_2() {
    let (c1, e1, _) = invoke_json(&[
        "switch-ios-installer",
        "cards",
        "list",
        "--image",
        "../etc/passwd",
        "--json",
    ]);
    assert_eq!(c1, EXIT_USAGE);
    assert_eq!(e1["error"]["code"], "invalid_path");

    let (c2, e2, _) = invoke_json(&[
        "switch-ios-installer",
        "plan",
        "--image",
        "/tmp/../secret.img",
        "--json",
    ]);
    assert_eq!(c2, EXIT_USAGE);
    assert_eq!(e2["error"]["code"], "invalid_path");

    let (c3, e3, _) = invoke_json(&[
        "switch-ios-installer",
        "doctor",
        "--offline",
        "--catalog",
        "../../etc/hosts",
        "--json",
    ]);
    assert_eq!(c3, EXIT_USAGE);
    assert_eq!(e3["error"]["code"], "invalid_path");
}

#[test]
fn plan_dry_run_plan_hash_drift_and_confirmation_gates() {
    let tmp = TempDir::new().unwrap();
    let img = tmp.path().join("dryrun.img");
    write_minimal_gpt_image(&img, 400_000);
    let before = fs::read(&img).unwrap();

    let cat_path = tmp.path().join("catalog.json");
    fs::write(&cat_path, serde_json::to_vec(&sample_catalog_json()).unwrap()).unwrap();
    let img_str = img.to_str().unwrap();
    let cat_str = cat_path.to_str().unwrap();

    let (plan_code, plan_env, _) = invoke_json(&[
        "/abs/switch-ios-installer",
        "plan",
        "--mode",
        "install",
        "--image",
        img_str,
        "--build",
        "24B119",
        "--catalog",
        cat_str,
        "--json",
    ]);
    assert_eq!(plan_code, EXIT_OK);
    let plan_hash = plan_env["data"]["plan"]["plan_hash"].as_str().unwrap().to_owned();
    assert_eq!(plan_hash.len(), 12);
    let plan_next = plan_env["data"]["next_commands"].as_array().unwrap();
    assert!(
        plan_next
            .iter()
            .any(|c| c.as_str().unwrap().contains("--confirm-device dryrun.img"))
    );
    assert!(
        plan_next
            .iter()
            .all(|c| c.as_str().unwrap().starts_with("/abs/switch-ios-installer "))
    );

    let (drift_code, drift_env, _) = invoke_json(&[
        "switch-ios-installer",
        "install",
        "--mode",
        "install",
        "--image",
        img_str,
        "--build",
        "24B119",
        "--catalog",
        cat_str,
        "--plan-hash",
        "000000000000",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(drift_code, EXIT_CONFLICT);
    assert_eq!(drift_env["error"]["code"], "plan_drift");
    assert_eq!(drift_env["error"]["context"]["actual_plan_hash"], plan_hash);

    let (gate_code, gate_env, _) = invoke_json(&[
        "switch-ios-installer",
        "install",
        "--mode",
        "install",
        "--image",
        img_str,
        "--build",
        "24B119",
        "--catalog",
        cat_str,
        "--plan-hash",
        &plan_hash,
        "--json",
    ]);
    assert_eq!(gate_code, EXIT_PERMISSION);
    assert_eq!(gate_env["error"]["code"], "confirmation_required");

    let (mismatch_code, mismatch_env, _) = invoke_json(&[
        "switch-ios-installer",
        "install",
        "--mode",
        "install",
        "--image",
        img_str,
        "--build",
        "24B119",
        "--catalog",
        cat_str,
        "--plan-hash",
        &plan_hash,
        "--confirm-device",
        "other.img",
        "--yes",
        "--json",
    ]);
    assert_eq!(mismatch_code, EXIT_PERMISSION);
    assert_eq!(mismatch_env["error"]["code"], "confirmation_mismatch");

    let (dry_code, dry_env, _) = invoke_json(&[
        "switch-ios-installer",
        "install",
        "--mode",
        "install",
        "--image",
        img_str,
        "--build",
        "24B119",
        "--catalog",
        cat_str,
        "--plan-hash",
        &plan_hash,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(dry_code, EXIT_OK);
    assert_eq!(dry_env["meta"]["dry_run"], true);
    assert_eq!(dry_env["data"]["status"], "dry_run");
    assert_eq!(fs::read(&img).unwrap(), before, "dry-run must not modify image");

    // Legacy CI flag compatibility (including zero-filled 64 MiB smoke image).
    let (list_code, list_out, _) = invoke(&["switch-ios-installer", "--catalog", cat_str, "--list-builds"]);
    assert_eq!(list_code, EXIT_OK);
    assert!(list_out.contains("24B119"));

    let zero_img = tmp.path().join("smoke-zero.img");
    let f = File::create(&zero_img).unwrap();
    f.set_len(64 * MIB).unwrap();
    let (legacy_code, legacy_env, _) = invoke_json(&[
        "switch-ios-installer",
        "--mode",
        "partition+install",
        "--build",
        "24B119",
        "--image",
        zero_img.to_str().unwrap(),
        "--dry-run",
        "--catalog",
        cat_str,
        "--no-tui",
    ]);
    assert_eq!(legacy_code, EXIT_OK);
    assert_eq!(legacy_env["ok"], true);
    assert_eq!(legacy_env["meta"]["dry_run"], true);
}

#[test]
fn skill_version_and_offline_doctor_work() {
    let (v_code, v_env, _) = invoke_json(&["switch-ios-installer", "version", "--json"]);
    assert_eq!(v_code, EXIT_OK);
    assert_eq!(v_env["data"]["version"], "0.1.0");
    assert_eq!(v_env["data"]["protocol_version"], 1);

    let (s_code, s_env, _) = invoke_json(&["switch-ios-installer", "skill", "--json"]);
    assert_eq!(s_code, EXIT_OK);
    let content = s_env["data"]["content"].as_str().unwrap();
    assert_eq!(content, SKILL_MD);
    assert!(content.contains("name: switch-ios-installer"));
    assert!(!content.to_ascii_lowercase().contains(concat!("io", "switch")));
    assert!(!content.contains('\u{2014}'));

    let tmp = TempDir::new().unwrap();
    let cat_path = tmp.path().join("catalog.json");
    fs::write(&cat_path, serde_json::to_vec(&sample_catalog_json()).unwrap()).unwrap();
    let (d_code, d_env, _) = invoke_json(&[
        "switch-ios-installer",
        "doctor",
        "--offline",
        "--catalog",
        cat_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(d_code, EXIT_OK);
    assert!(d_env["data"]["checks"].as_array().unwrap().len() >= 5);
}

#[test]
fn update_check_and_dry_run_apply_with_local_manifest() {
    let tmp = TempDir::new().unwrap();
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    let platform = format!("{}-{arch}", std::env::consts::OS);
    let sha = "a".repeat(64);
    let manifest_path = tmp.path().join("release-manifest.json");
    let manifest = serde_json::json!({
        "version": "9.9.9",
        "assets": {
            platform.clone(): {
                "name": format!("ios-on-switch-lmao-9.9.9-installer-{platform}"),
                "url": "https://example.invalid/installer",
                "sha256": sha,
            }
        }
    });
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let (c_code, c_env, _) = invoke_json(&[
        "switch-ios-installer",
        "update",
        "--check",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(c_code, EXIT_OK);
    assert_eq!(c_env["data"]["update_available"], true);
    assert_eq!(c_env["data"]["latest_version"], "9.9.9");

    let (a_code, a_env, _) = invoke_json(&[
        "switch-ios-installer",
        "update",
        "--apply",
        "--manifest",
        manifest_path.to_str().unwrap(),
        "--dry-run",
        "--json",
    ]);
    assert_eq!(a_code, EXIT_OK);
    assert_eq!(a_env["data"]["dry_run"], true);
    assert_eq!(a_env["data"]["applied"], false);

    let older_path = tmp.path().join("older-manifest.json");
    fs::write(
        &older_path,
        serde_json::to_vec(&serde_json::json!({ "version": "0.0.1", "assets": {} })).unwrap(),
    )
    .unwrap();
    let (o_code, o_env, _) = invoke_json(&[
        "switch-ios-installer",
        "update",
        "--check",
        "--manifest",
        older_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(o_code, EXIT_OK);
    assert_eq!(o_env["data"]["update_available"], false);
}

struct IpcTestBackend;

impl InstallerBackend for IpcTestBackend {
    fn list_cards(&self) -> Result<Vec<CardOption>, BackendError> {
        let layout = "200 GiB FAT32";
        Ok(vec![CardOption {
            id: "disk4".to_owned(),
            device_path: "/dev/disk4".to_owned(),
            name: "Test Card".to_owned(),
            capacity_bytes: 256 * GIB,
            scheme: "GPT".to_owned(),
            layout_summary: layout.to_owned(),
            card_fingerprint: compute_card_fingerprint("test-4", "/dev/disk4", 256 * GIB, layout),
            has_hekate: true,
            mount_point: None,
            confirm_case_sensitive: false,
            is_image_file: false,
            slot: SlotStatus::ExistingIos {
                size_bytes: 64 * GIB,
                partition_index: 2,
            },
            pending_journal: None,
            size_constraints: Some(SizeConstraints {
                min_bytes: 16 * GIB,
                max_bytes: 128 * GIB,
                default_bytes: Some(64 * GIB),
                total_card_bytes: 256 * GIB,
                fat_total_bytes: 200 * GIB,
                fat_used_bytes: 20 * GIB,
                other_partitions_bytes: 56 * GIB,
                relocate_estimate: RelocationEstimate::Proportional,
            }),
            unusable_reason: None,
        }])
    }

    fn list_builds(&self) -> Result<Vec<BuildOption>, BackendError> {
        Ok(vec![BuildOption {
            id: "24B119".to_owned(),
            label: "iPadOS 27.2".to_owned(),
            product: "iPad12,1".to_owned(),
            release_tag: "v0.1.0".to_owned(),
            download_summary: "~7.8 GiB".to_owned(),
            min_partition_bytes: 16 * GIB,
            host_workspace_bytes: 24 * GIB,
            pretranslate: true,
            unsupported_reason: None,
        }])
    }

    fn probe_host_space(&self) -> HostSpaceInfo {
        HostSpaceInfo {
            cache_path: "/tmp".to_owned(),
            available_bytes: Some(100 * GIB),
            total_bytes: Some(500 * GIB),
        }
    }

    fn start_run(
        &self,
        _req: RunStartRequest,
        _cancel: Arc<AtomicBool>,
        on_event: Box<dyn Fn(BackendRunEvent) + Send + Sync>,
    ) -> Result<(), BackendError> {
        on_event(BackendRunEvent::Finished(RunOutcome::Done {
            ejected: true,
            preserved_note: "preserved".to_owned(),
            next_steps: vec![],
            log_path: None,
        }));
        Ok(())
    }
}

#[test]
fn live_ipc_session_list_status_set_conflict_start_and_watch() {
    let dir = TempDir::new().unwrap();
    // Isolated runtime directory for this test.
    unsafe {
        std::env::set_var("SWITCH_INSTALLER_RUNTIME_DIR", dir.path());
    }

    let ctrl = InstallerController::new(
        Arc::new(IpcTestBackend),
        "s-cli-test",
        "0.1.0",
        LocalOverrides::default(),
    );
    let server = IpcServer::bind(Arc::clone(&ctrl)).expect("bind ipc server");
    let sid = server.info().session_id.clone();

    let (l_code, l_env, _) = invoke_json(&["switch-ios-installer", "session", "list", "--json"]);
    assert_eq!(l_code, EXIT_OK);
    assert_eq!(l_env["data"]["total"], 1);
    assert_eq!(l_env["data"]["sessions"][0]["session_id"], sid);

    let (st_code, st_env, _) = invoke_json(&["switch-ios-installer", "session", "status", "--session", &sid, "--json"]);
    assert_eq!(st_code, EXIT_OK);
    let rev = st_env["data"]["revision"].as_u64().unwrap();
    let plan_hash = st_env["data"]["snapshot"]["plan"]["plan_hash"]
        .as_str()
        .unwrap()
        .to_owned();

    let (set_code, set_env, _) = invoke_json(&[
        "switch-ios-installer",
        "session",
        "set",
        "--session",
        &sid,
        "--model",
        "oled",
        "--hardmod",
        "yes",
        "--json",
    ]);
    assert_eq!(set_code, EXIT_OK);
    assert_eq!(set_env["data"]["snapshot"]["selected_model"], "oled");
    assert_eq!(set_env["data"]["snapshot"]["hardmod"], "yes");
    let new_rev = set_env["data"]["revision"].as_u64().unwrap();
    assert!(new_rev > rev);

    // Stale revision must be rejected with EXIT_CONFLICT (5).
    let (conf_code, conf_env, _) = invoke_json(&[
        "switch-ios-installer",
        "session",
        "set",
        "--session",
        &sid,
        "--expected-revision",
        "0",
        "--mode",
        "install",
        "--json",
    ]);
    assert_eq!(conf_code, EXIT_CONFLICT);
    assert_eq!(conf_env["error"]["code"], "revision_conflict");
    assert_eq!(conf_env["error"]["retryable"], true);
    assert!(conf_env["error"]["context"]["current_revision"].as_u64().unwrap() >= new_rev);

    // Dry-run session start validates plan hash without starting.
    let (drift_code, drift_env, _) = invoke_json(&[
        "switch-ios-installer",
        "session",
        "start",
        "--session",
        &sid,
        "--confirm-device",
        "disk4",
        "--plan-hash",
        "000000000000",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(drift_code, EXIT_CONFLICT);
    assert_eq!(drift_env["error"]["code"], "plan_drift");

    let (ds_code, ds_env, _) = invoke_json(&[
        "switch-ios-installer",
        "session",
        "start",
        "--session",
        &sid,
        "--confirm-device",
        "disk4",
        "--plan-hash",
        &plan_hash,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(ds_code, EXIT_OK);
    assert_eq!(ds_env["data"]["dry_run"], true);
    assert_eq!(ds_env["data"]["started"], false);

    // Real session start completes through TestBackend; watch --until-done and wait return EXIT_OK.
    let (start_code, start_env, _) = invoke_json(&[
        "switch-ios-installer",
        "session",
        "start",
        "--session",
        &sid,
        "--confirm-device",
        "disk4",
        "--plan-hash",
        &plan_hash,
        "--json",
    ]);
    assert_eq!(start_code, EXIT_OK);
    assert_eq!(start_env["data"]["started"], true);

    let (w_code, w_out, w_err) = invoke(&[
        "switch-ios-installer",
        "session",
        "watch",
        "--session",
        &sid,
        "--until-done",
    ]);
    assert_eq!(w_code, EXIT_OK);
    assert!(w_err.is_empty());
    let first_line = w_out.lines().next().expect("at least one NDJSON event");
    let first_ev: Value = serde_json::from_str(first_line).expect("valid NDJSON line");
    assert_eq!(first_ev["event"], "snapshot");

    let (wait_code, wait_env, _) = invoke_json(&["switch-ios-installer", "wait", "--session", &sid, "--json"]);
    assert_eq!(wait_code, EXIT_OK);
    assert_eq!(wait_env["data"]["is_terminal"], true);
    assert_eq!(wait_env["data"]["final_state"], "done");

    drop(server);
    unsafe {
        std::env::remove_var("SWITCH_INSTALLER_RUNTIME_DIR");
    }
}

fn write_minimal_gpt_image(path: &Path, total_sectors: u64) {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .unwrap();
    file.set_len(total_sectors * SECTOR as u64).unwrap();

    let mut fat = Entry([0; ENTRY_BYTES]);
    fat.0[16..32].copy_from_slice(&[1; 16]);
    fat.0[32..40].copy_from_slice(&32_768u64.to_le_bytes());
    fat.0[40..48].copy_from_slice(&200_000u64.to_le_bytes());
    fat = fat.retyped(BASIC_DATA_TYPE, "hos_data");

    let mut ios = Entry([0; ENTRY_BYTES]);
    ios.0[16..32].copy_from_slice(&[2; 16]);
    ios.0[32..40].copy_from_slice(&200_001u64.to_le_bytes());
    ios.0[40..48].copy_from_slice(&350_000u64.to_le_bytes());
    ios = ios.retyped(APFS_TYPE, "iOS");

    let mut mbr = [0u8; SECTOR];
    mbr[450] = 0x0c;
    mbr[454..458].copy_from_slice(&32_768u32.to_le_bytes());
    mbr[458..462].copy_from_slice(&(200_000 - 32_768 + 1u32).to_le_bytes());
    mbr[466] = 0xee;
    mbr[470..474].copy_from_slice(&1u32.to_le_bytes());
    mbr[474..478].copy_from_slice(&((total_sectors - 1) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;
    file.write_all(&mbr).unwrap();

    let mut array = vec![0u8; 32 * SECTOR];
    array[..ENTRY_BYTES].copy_from_slice(&fat.0);
    array[ENTRY_BYTES..2 * ENTRY_BYTES].copy_from_slice(&ios.0);
    let crc = crc32fast::hash(&array);

    let hdr = |self_lba: u64, alt_lba: u64, entry_lba: u64| {
        let mut h = [0u8; SECTOR];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        h[24..32].copy_from_slice(&self_lba.to_le_bytes());
        h[32..40].copy_from_slice(&alt_lba.to_le_bytes());
        h[40..48].copy_from_slice(&34u64.to_le_bytes());
        h[48..56].copy_from_slice(&(total_sectors - 34).to_le_bytes());
        h[56..72].copy_from_slice(b"DryRunCardTest01");
        h[72..80].copy_from_slice(&entry_lba.to_le_bytes());
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&crc.to_le_bytes());
        let hc = crc32fast::hash(&h[..92]);
        h[16..20].copy_from_slice(&hc.to_le_bytes());
        h
    };

    file.seek(SeekFrom::Start(SECTOR as u64)).unwrap();
    file.write_all(&hdr(1, total_sectors - 1, 2)).unwrap();
    file.write_all(&array).unwrap();
    file.seek(SeekFrom::Start((total_sectors - 33) * SECTOR as u64))
        .unwrap();
    file.write_all(&array).unwrap();
    file.write_all(&hdr(total_sectors - 1, 1, total_sectors - 33)).unwrap();
    file.sync_data().unwrap();
}
