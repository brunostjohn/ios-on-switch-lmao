// SPDX-License-Identifier: GPL-3.0-or-later
pub mod asset;
pub mod error;
pub mod ffi;
mod fsutil;
pub mod pipeline;
pub mod smoke;
mod stages;

pub use asset::{
    EXPECTED_SPLIT_BUCKETS, MANIFEST_FORMAT, SeedAppLibrary, SeedAssetFile, SeedAssetManifest, SeedBucketCounts,
    UnpackedSeedAsset, is_seed_asset_tar, parse_stack_key_hex, read_bundle_stack_key, read_seed_asset_manifest,
    unpack_seed_asset,
};
pub use error::{Result, SeedError};
pub use pipeline::{
    QC_REL_PATH, SeedInputs, SeedOptions, SeedOutput, StagedSeedFile, WORKER_STACK_BYTES, build_seed,
    build_seed_in_pool, build_seed_thread_pool,
};
pub use smoke::{SeedSmokeEntry, SeedSmokeReport, run_seed_repro_smoke};
pub use switch_seed_plan::Depth;

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::path::Path;

    use sha2::{Digest, Sha256};

    use super::*;

    fn append_tar(tar: &mut tar::Builder<File>, name: &str, data: &[u8]) {
        let mut h = tar::Header::new_ustar();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_uid(0);
        h.set_gid(0);
        h.set_mtime(0);
        h.set_cksum();
        tar.append_data(&mut h, name, data).unwrap();
    }

    fn write_test_seed_tar(path: &Path, build: &str, stack: &str, qc_sha: &str) {
        let mut files = Vec::new();
        let mut entries: Vec<(String, Vec<u8>)> = vec![
            ("raw/own.metallib".into(), b"MTLB-dummy".to_vec()),
            ("raw/context.log".into(), b"init\n".to_vec()),
            ("raw/draw_context.txt".into(), b"".to_vec()),
            ("raw/corpus.log".into(), b"".to_vec()),
            ("split/corpus-report.txt".into(), b"".to_vec()),
        ];
        for i in 0..EXPECTED_SPLIT_BUCKETS {
            entries.push((format!("split/bucket{i}.log"), Vec::new()));
        }
        for (p, data) in &entries {
            files.push(SeedAssetFile {
                path: p.clone(),
                sha256: hex::encode(Sha256::digest(data)),
                size: data.len() as u64,
            });
        }
        let manifest = SeedAssetManifest {
            format: MANIFEST_FORMAT,
            build: build.to_owned(),
            kind: build.to_owned(),
            stack_key: stack.to_owned(),
            quartzcore_metallib_sha256: qc_sha.to_owned(),
            bucket_counts: SeedBucketCounts {
                lines: vec![0; EXPECTED_SPLIT_BUCKETS],
                split: EXPECTED_SPLIT_BUCKETS,
            },
            embedded: Vec::new(),
            app_libraries: Vec::new(),
            files,
        };
        let m_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
        let file = File::create(path).unwrap();
        let mut tar = tar::Builder::new(file);
        append_tar(&mut tar, "manifest.json", &m_bytes);
        for (p, data) in &entries {
            append_tar(&mut tar, p, data);
        }
        tar.finish().unwrap();
    }

    #[test]
    fn seed_asset_tar_unpacks_and_checks_stack_and_qc() {
        let tmp = tempfile::tempdir().unwrap();
        let tar_path = tmp.path().join("seed.tar");
        let qc = "aa".repeat(32);
        let stack = "0123456789abcdef";
        write_test_seed_tar(&tar_path, "24B119", stack, &qc);

        assert!(is_seed_asset_tar(&tar_path).unwrap());

        let unpacked = unpack_seed_asset(&tar_path, "24B119", &qc, Some(stack), &tmp.path().join("u1")).unwrap();
        assert_eq!(unpacked.split_buckets.len(), EXPECTED_SPLIT_BUCKETS);
        assert_eq!(unpacked.manifest.stack_key, stack);

        let err = unpack_seed_asset(
            &tar_path,
            "24B119",
            &qc,
            Some("fedcba9876543210"),
            &tmp.path().join("u2"),
        )
        .unwrap_err();
        assert!(matches!(err, SeedError::StackKeyMismatch { .. }));

        let err = unpack_seed_asset(&tar_path, "21H461", &qc, Some(stack), &tmp.path().join("u3")).unwrap_err();
        assert!(matches!(err, SeedError::BuildMismatch { .. }));
    }

    #[test]
    fn read_bundle_stack_key_parses_plist() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>SwitchShaderStack</key><string>4e5d877fb70856dd</string></dict></plist>"#;
        assert_eq!(read_bundle_stack_key(xml).unwrap().as_deref(), Some("4e5d877fb70856dd"));
    }

    #[test]
    fn runtime_init_links_mesa_and_translate() {
        let _guard = ffi::init_runtime(16 * 1024 * 1024);
        assert!(ffi::alloc_scope() > 0);
    }

    #[test]
    fn rejects_windows_unsafe_paths_undeclared_entries_and_embedded_escapes() {
        for bad in [
            "C:foo",
            "C:/foo",
            "foo:stream",
            "raw/CON",
            "raw/NUL.txt",
            "raw/COM1",
            "raw/LPT9.log",
            "raw/trailing.",
            "raw/trailing ",
            "raw\\back",
            "raw/../escape",
            "/leading",
        ] {
            assert!(asset::check_rel_path(bad).is_err(), "expected {bad:?} to be rejected");
        }

        let tmp = tempfile::tempdir().unwrap();
        let qc = "aa".repeat(32);
        let stack = "0123456789abcdef";

        // Undeclared extra tar entry must be refused.
        let extra_tar = tmp.path().join("extra.tar");
        write_test_seed_tar(&extra_tar, "24B119", stack, &qc);
        let mut orig_entries = Vec::new();
        {
            let mut ar = tar::Archive::new(File::open(&extra_tar).unwrap());
            for e in ar.entries().unwrap() {
                let mut e = e.unwrap();
                let name = e.path().unwrap().to_str().unwrap().to_owned();
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut e, &mut data).unwrap();
                orig_entries.push((name, data));
            }
        }
        {
            let file = File::create(&extra_tar).unwrap();
            let mut tar = tar::Builder::new(file);
            for (name, data) in &orig_entries {
                append_tar(&mut tar, name, data);
            }
            append_tar(&mut tar, "raw/undeclared.bin", b"sneaky");
            tar.finish().unwrap();
        }
        let err = unpack_seed_asset(&extra_tar, "24B119", &qc, Some(stack), &tmp.path().join("u_extra")).unwrap_err();
        assert!(matches!(err, SeedError::Asset(_)));

        // Mismatched manifest.kind must be refused.
        let bad_kind_tar = tmp.path().join("bad_kind.tar");
        {
            let file = File::create(&bad_kind_tar).unwrap();
            let mut tar = tar::Builder::new(file);
            for (name, data) in &orig_entries {
                if name == "manifest.json" {
                    let mut m: SeedAssetManifest = serde_json::from_slice(data).unwrap();
                    m.kind = "21H461".to_owned();
                    append_tar(&mut tar, name, &serde_json::to_vec(&m).unwrap());
                } else {
                    append_tar(&mut tar, name, data);
                }
            }
            tar.finish().unwrap();
        }
        let err = unpack_seed_asset(&bad_kind_tar, "24B119", &qc, Some(stack), &tmp.path().join("u_kind")).unwrap_err();
        assert!(matches!(err, SeedError::Asset(_)));

        // Unreferenced or escaping manifest.embedded entry must be refused.
        let bad_emb_tar = tmp.path().join("bad_emb.tar");
        {
            let file = File::create(&bad_emb_tar).unwrap();
            let mut tar = tar::Builder::new(file);
            for (name, data) in &orig_entries {
                if name == "manifest.json" {
                    let mut m: SeedAssetManifest = serde_json::from_slice(data).unwrap();
                    m.embedded.push(SeedAssetFile {
                        path: "../outside.metallib".to_owned(),
                        sha256: "bb".repeat(32),
                        size: 4,
                    });
                    append_tar(&mut tar, name, &serde_json::to_vec(&m).unwrap());
                } else {
                    append_tar(&mut tar, name, data);
                }
            }
            tar.finish().unwrap();
        }
        let err = unpack_seed_asset(&bad_emb_tar, "24B119", &qc, Some(stack), &tmp.path().join("u_emb")).unwrap_err();
        assert!(matches!(err, SeedError::Asset(_)));

        // Zero native_buckets must fail cleanly before work starts.
        let dummy = tmp.path().join("dummy");
        std::fs::write(&dummy, b"").unwrap();
        let inputs = SeedInputs {
            build: "24B119",
            qc_sha256: &qc,
            seed_tar: &dummy,
            seed_tar_sha256: &qc,
            os_container: &dummy,
            system_cryptex: &dummy,
            app_cryptex: &dummy,
            os_sha256: None,
            system_cryptex_sha256: None,
            app_cryptex_sha256: None,
            bundle_stack_key: Some(stack),
            work_dir: tmp.path(),
        };
        let opts = SeedOptions {
            native_buckets: 0,
            ..SeedOptions::default()
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        assert!(build_seed(&inputs, &opts, &cancel, |_, _, _, _| {}).is_err());
    }

    #[test]
    fn app_libraries_unpack_dedup_and_reject_invalid() {
        let tmp = tempfile::tempdir().unwrap();
        let qc = "aa".repeat(32);
        let stack = "0123456789abcdef";
        let app_bytes = b"MTLB-app-dummy";
        let app_sha = hex::encode(Sha256::digest(app_bytes));
        let app_rel = format!("raw/apps/{app_sha}.metallib");

        let make_tar = |name: &str, app_libs: Vec<SeedAppLibrary>, include_blob: bool| {
            let mut entries: Vec<(String, Vec<u8>)> = vec![
                ("raw/own.metallib".into(), b"MTLB-dummy".to_vec()),
                ("raw/context.log".into(), b"init\n".to_vec()),
                ("raw/draw_context.txt".into(), b"".to_vec()),
                ("raw/corpus.log".into(), b"".to_vec()),
                ("split/corpus-report.txt".into(), b"".to_vec()),
            ];
            for i in 0..EXPECTED_SPLIT_BUCKETS {
                entries.push((format!("split/bucket{i}.log"), Vec::new()));
            }
            if include_blob {
                entries.push((app_rel.clone(), app_bytes.to_vec()));
            }
            let files = entries
                .iter()
                .map(|(p, data)| SeedAssetFile {
                    path: p.clone(),
                    sha256: hex::encode(Sha256::digest(data)),
                    size: data.len() as u64,
                })
                .collect();
            let manifest = SeedAssetManifest {
                format: MANIFEST_FORMAT,
                build: "24B119".to_owned(),
                kind: "24B119".to_owned(),
                stack_key: stack.to_owned(),
                quartzcore_metallib_sha256: qc.clone(),
                bucket_counts: SeedBucketCounts {
                    lines: vec![0; EXPECTED_SPLIT_BUCKETS],
                    split: EXPECTED_SPLIT_BUCKETS,
                },
                embedded: Vec::new(),
                app_libraries: app_libs,
                files,
            };
            let tar_path = tmp.path().join(name);
            let file = File::create(&tar_path).unwrap();
            let mut tar = tar::Builder::new(file);
            append_tar(&mut tar, "manifest.json", &serde_json::to_vec(&manifest).unwrap());
            for (p, data) in &entries {
                append_tar(&mut tar, p, data);
            }
            tar.finish().unwrap();
            tar_path
        };

        let ok_tar = make_tar(
            "ok_apps.tar",
            vec![
                SeedAppLibrary {
                    guest_path: "Applications/SwitchHWTest.app/default.metallib".to_owned(),
                    path: app_rel.clone(),
                    sha256: app_sha.clone(),
                    size: app_bytes.len() as u64,
                },
                SeedAppLibrary {
                    guest_path: "Applications/SwitchHWTest27e.app/default.metallib".to_owned(),
                    path: app_rel.clone(),
                    sha256: app_sha.clone(),
                    size: app_bytes.len() as u64,
                },
            ],
            true,
        );
        let unpacked = unpack_seed_asset(&ok_tar, "24B119", &qc, Some(stack), &tmp.path().join("u_ok")).unwrap();
        assert_eq!(unpacked.app_libraries.len(), 2);
        assert_eq!(
            unpacked.app_libraries[0].0,
            "Applications/SwitchHWTest.app/default.metallib"
        );
        assert_eq!(
            unpacked.app_libraries[1].0,
            "Applications/SwitchHWTest27e.app/default.metallib"
        );
        assert_eq!(unpacked.app_libraries[0].1, unpacked.app_libraries[1].1);
        assert_eq!(std::fs::read(&unpacked.app_libraries[0].1).unwrap(), app_bytes);

        let bad_cases = [
            (
                "escape.tar",
                vec![SeedAppLibrary {
                    guest_path: "Applications/../escape.metallib".to_owned(),
                    path: app_rel.clone(),
                    sha256: app_sha.clone(),
                    size: app_bytes.len() as u64,
                }],
                true,
            ),
            (
                "non_app.tar",
                vec![SeedAppLibrary {
                    guest_path: "System/Library/foo.metallib".to_owned(),
                    path: app_rel.clone(),
                    sha256: app_sha.clone(),
                    size: app_bytes.len() as u64,
                }],
                true,
            ),
            (
                "bad_path.tar",
                vec![SeedAppLibrary {
                    guest_path: "Applications/SwitchHWTest.app/default.metallib".to_owned(),
                    path: "raw/own.metallib".to_owned(),
                    sha256: app_sha.clone(),
                    size: app_bytes.len() as u64,
                }],
                true,
            ),
            (
                "missing_file.tar",
                vec![SeedAppLibrary {
                    guest_path: "Applications/SwitchHWTest.app/default.metallib".to_owned(),
                    path: app_rel.clone(),
                    sha256: app_sha.clone(),
                    size: app_bytes.len() as u64,
                }],
                false,
            ),
            (
                "case_dup.tar",
                vec![
                    SeedAppLibrary {
                        guest_path: "Applications/SwitchHWTest.app/default.metallib".to_owned(),
                        path: app_rel.clone(),
                        sha256: app_sha.clone(),
                        size: app_bytes.len() as u64,
                    },
                    SeedAppLibrary {
                        guest_path: "Applications/switchhwtest.app/default.metallib".to_owned(),
                        path: app_rel.clone(),
                        sha256: app_sha.clone(),
                        size: app_bytes.len() as u64,
                    },
                ],
                true,
            ),
        ];
        for (idx, (name, libs, include_blob)) in bad_cases.into_iter().enumerate() {
            let bad_tar = make_tar(name, libs, include_blob);
            let err = unpack_seed_asset(
                &bad_tar,
                "24B119",
                &qc,
                Some(stack),
                &tmp.path().join(format!("u_bad_{idx}")),
            )
            .unwrap_err();
            assert!(matches!(err, SeedError::Asset(_)), "expected error for {name}");
        }
    }

    fn build_fake_mtlb(fn_name: &str) -> Vec<u8> {
        use switch_seed_crawl::{HEADER_LEN, MTLB_MAGIC};

        let mut entry = Vec::new();
        entry.extend_from_slice(b"NAME");
        entry.extend_from_slice(&((fn_name.len() + 1) as u16).to_le_bytes());
        entry.extend_from_slice(fn_name.as_bytes());
        entry.push(0);
        entry.extend_from_slice(b"TYPE");
        entry.extend_from_slice(&1u16.to_le_bytes());
        entry.push(2);
        entry.extend_from_slice(b"ENDT");

        let mut listing = Vec::new();
        listing.extend_from_slice(&1u32.to_le_bytes());
        listing.extend_from_slice(&((4 + entry.len()) as u32).to_le_bytes());
        listing.extend_from_slice(&entry);

        let total = HEADER_LEN + listing.len();
        let mut out = vec![0u8; HEADER_LEN];
        out[..4].copy_from_slice(MTLB_MAGIC);
        out[0x10..0x18].copy_from_slice(&(total as u64).to_le_bytes());
        out[0x18..0x20].copy_from_slice(&(HEADER_LEN as u64).to_le_bytes());
        out[0x20..0x28].copy_from_slice(&(listing.len() as u64).to_le_bytes());
        out.extend_from_slice(&listing);
        out
    }

    fn wrap_embedded_binary(mtlbs: &[&[u8]]) -> Vec<u8> {
        let mut bin = vec![0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0x00, 0x00, 0x01];
        bin.extend_from_slice(&[0u8; 24]);
        for m in mtlbs {
            bin.extend_from_slice(m);
            bin.extend_from_slice(&[0u8; 16]);
        }
        bin
    }

    fn write_rel(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
    }

    #[test]
    fn parallel_crawl_and_merge_matches_sequential_crawler() {
        use std::sync::Mutex;
        use std::sync::atomic::AtomicBool;

        use switch_seed_crawl::{CrawlError, Crawler};

        let tmp = tempfile::tempdir().unwrap();
        let img0 = tmp.path().join("img0_os");
        let img1 = tmp.path().join("img1_sys");
        let img2 = tmp.path().join("img2_app");

        let shared_os = build_fake_mtlb("shared_from_os");
        let shared_sys = build_fake_mtlb("shared_from_sys");
        let sys_v1 = build_fake_mtlb("sys_app_v1");
        let app_v2 = build_fake_mtlb("sys_app_v2");
        let os_only = build_fake_mtlb("os_only_fn");
        let app_only = build_fake_mtlb("app_only_fn");

        let emb_shared = build_fake_mtlb("emb_shared_fn");
        let emb_os = build_fake_mtlb("emb_os_fn");
        let emb_sys = build_fake_mtlb("emb_sys_fn");
        let emb_app = build_fake_mtlb("emb_app_fn");

        write_rel(&img0, "System/Library/Shared.framework/default.metallib", &shared_os);
        write_rel(&img0, "System/Library/OsOnly.framework/default.metallib", &os_only);
        write_rel(&img0, "usr/lib/os_bin", &wrap_embedded_binary(&[&emb_shared, &emb_os]));

        write_rel(&img1, "System/Library/Shared.framework/default.metallib", &shared_sys);
        write_rel(&img1, "System/Library/SysApp.framework/default.metallib", &sys_v1);
        write_rel(
            &img1,
            "usr/lib/sys_bin",
            &wrap_embedded_binary(&[&emb_shared, &emb_sys]),
        );

        write_rel(&img2, "System/Library/SysApp.framework/default.metallib", &app_v2);
        write_rel(&img2, "Applications/Demo.app/default.metallib", &app_only);
        write_rel(
            &img2,
            "usr/lib/app_bin",
            &wrap_embedded_binary(&[&emb_shared, &emb_app]),
        );

        let seq_dir = tmp.path().join("seq_out");
        let mut seq = Crawler::new(&seq_dir).unwrap();
        seq.crawl_directory(&img0).unwrap();
        seq.crawl_directory(&img1).unwrap();
        seq.crawl_directory(&img2).unwrap();

        let par_dir = tmp.path().join("par_out");
        let pool = build_seed_thread_pool(Some(4)).unwrap();
        let cancel = AtomicBool::new(false);
        let progress = Mutex::new(Vec::<(String, usize, usize, String)>::new());
        let images = [
            ("OS container", img0.as_path()),
            ("SystemOS cryptex", img1.as_path()),
            ("AppOS cryptex", img2.as_path()),
        ];
        pipeline::crawl_and_merge_with(
            &pool,
            &par_dir,
            &images,
            &cancel,
            |crawler, path, _| crawler.crawl_directory(path),
            &|stage, done, total, detail| {
                progress
                    .lock()
                    .unwrap()
                    .push((stage.to_owned(), done, total, detail.to_owned()));
            },
        )
        .unwrap();

        assert!(!par_dir.join(".parts").exists());
        let seq_inv = fsutil::collect_inventory_in_pool(&pool, &seq_dir).unwrap();
        let par_inv = fsutil::collect_inventory_in_pool(&pool, &par_dir).unwrap();
        assert_eq!(par_inv, seq_inv);

        assert_eq!(
            std::fs::read(par_dir.join("root/System/Library/Shared.framework/default.metallib")).unwrap(),
            shared_sys
        );
        assert_eq!(
            std::fs::read(par_dir.join("root/System/Library/SysApp.framework/default.metallib")).unwrap(),
            app_v2
        );
        let data_entries: Vec<_> = std::fs::read_dir(par_dir.join("data")).unwrap().collect();
        assert_eq!(data_entries.len(), 4);

        let events = progress.into_inner().unwrap();
        let dones: Vec<usize> = events.iter().map(|e| e.1).collect();
        assert_eq!(dones, vec![0, 1, 2, 3]);
        assert!(events.iter().all(|e| e.0 == "crawl" && e.2 == 3));
        assert!(events[1..].iter().all(|e| e.3.contains("4 libraries")));

        let col0 = tmp.path().join("col0");
        let col1 = tmp.path().join("col1");
        let col2 = tmp.path().join("col2");
        write_rel(&col0, "System/Library/CaseTest.framework/default.metallib", &shared_os);
        write_rel(&col1, "System/Library/casetest.framework/default.metallib", &shared_sys);
        std::fs::create_dir_all(&col2).unwrap();

        let seq_col_dir = tmp.path().join("seq_col");
        let mut seq_col = Crawler::new(&seq_col_dir).unwrap();
        seq_col.crawl_directory(&col0).unwrap();
        let seq_err = seq_col.crawl_directory(&col1).unwrap_err();
        assert!(matches!(seq_err, CrawlError::Invalid(ref m) if m.contains("case-colliding")));

        let par_col_dir = tmp.path().join("par_col");
        let col_images = [
            ("OS container", col0.as_path()),
            ("SystemOS cryptex", col1.as_path()),
            ("AppOS cryptex", col2.as_path()),
        ];
        let par_err = pipeline::crawl_and_merge_with(
            &pool,
            &par_col_dir,
            &col_images,
            &cancel,
            |crawler, path, _| crawler.crawl_directory(path),
            &|_, _, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(par_err, SeedError::Crawl(CrawlError::Invalid(ref m)) if m.contains("case-colliding")));
    }

    #[test]
    fn collect_staged_files_is_deterministic_in_pool() {
        use switch_seed_plan::merge::PACK_REL_DIR;
        use switch_seed_plan::{EntrySource, IDENTITY_BYTES, SeedPackEntry, write_seed_pack};

        let tmp = tempfile::tempdir().unwrap();
        let pack_bin = tmp.path().join("pack.bin");
        std::fs::write(&pack_bin, b"pipeline-pack-bytes").unwrap();

        let native_dir = tmp.path().join("native");
        let rec_dir = native_dir.join("rec-0123456789abcdef");
        let mut entries = Vec::new();
        for i in 0u8..12 {
            let mut name = [0u8; 8];
            name[0] = i.wrapping_mul(19);
            name[7] = i;
            entries.push(SeedPackEntry {
                name: name.to_vec(),
                tier: if i < 8 { 0 } else { 1 },
                source: EntrySource::Bytes(vec![i; 64]),
            });
        }
        write_seed_pack(&rec_dir, 8, &[0x42u8; IDENTITY_BYTES], entries, 64).unwrap();
        std::fs::write(rec_dir.join("untracked.txt"), b"ignore").unwrap();
        std::fs::write(native_dir.join(".native.stamp.json"), b"{}").unwrap();
        write_rel(&native_dir, "other/ignored.bin", b"ignore");

        let observed = switch_seed_plan::observed_packs(&rec_dir.join("index")).unwrap();
        assert!(observed >= 2);
        assert!(rec_dir.join(format!("packs/{observed:03}")).is_file());

        let pool1 = build_seed_thread_pool(Some(1)).unwrap();
        let pool4 = build_seed_thread_pool(Some(4)).unwrap();
        let staged1 = pipeline::collect_staged_files(&pool1, &pack_bin, Some(&native_dir)).unwrap();
        let staged4 = pipeline::collect_staged_files(&pool4, &pack_bin, Some(&native_dir)).unwrap();
        assert_eq!(staged1, staged4);
        assert!(staged1.windows(2).all(|w| w[0].rel_path < w[1].rel_path));

        let mut expected_rels = vec![
            format!("{PACK_REL_DIR}/pack.bin"),
            format!("{PACK_REL_DIR}/native/rec-0123456789abcdef/index"),
        ];
        for i in 0..observed {
            expected_rels.push(format!("{PACK_REL_DIR}/native/rec-0123456789abcdef/packs/{i:03}"));
        }
        expected_rels.sort();
        let got_rels: Vec<String> = staged1.iter().map(|f| f.rel_path.clone()).collect();
        assert_eq!(got_rels, expected_rels);
    }

    #[test]
    fn populate_store_data_links_parallel_creates_links_and_rejects_bad_sha() {
        use std::collections::BTreeMap;

        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("src");
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let mut store = BTreeMap::new();
        let mut expected = BTreeMap::new();
        for i in 0usize..16 {
            let payload = format!("metallib-payload-{i:02}").into_bytes();
            let sha = hex::encode(Sha256::digest(&payload));
            let src_path = src_dir.join(format!("lib_{i:02}.metallib"));
            std::fs::write(&src_path, &payload).unwrap();
            if i == 0 {
                std::fs::write(data_dir.join(format!("{sha}.metallib")), &payload).unwrap();
            } else if i == 1 {
                std::fs::write(data_dir.join(format!("{sha}.metallib")), b"corrupt").unwrap();
            }
            store.insert(sha.clone(), src_path.to_string_lossy().into_owned());
            expected.insert(sha, payload);
        }

        let store_json = tmp.path().join("store.json");
        std::fs::write(&store_json, serde_json::to_vec(&store).unwrap()).unwrap();

        let pool = build_seed_thread_pool(Some(4)).unwrap();
        stages::populate_store_data_links(&pool, &store_json, &data_dir).unwrap();
        for (sha, want) in &expected {
            assert_eq!(std::fs::read(data_dir.join(format!("{sha}.metallib"))).unwrap(), *want);
        }

        let mut bad_store = store;
        bad_store.insert("NOT_A_VALID_SHA".to_owned(), src_dir.to_string_lossy().into_owned());
        let bad_json = tmp.path().join("bad_store.json");
        std::fs::write(&bad_json, serde_json::to_vec(&bad_store).unwrap()).unwrap();
        let untouched = tmp.path().join("never_created");
        let err = stages::populate_store_data_links(&pool, &bad_json, &untouched).unwrap_err();
        assert!(matches!(err, SeedError::Asset(_)));
        assert!(!untouched.exists());
    }

    #[test]
    fn inventory_collect_and_verify_are_deterministic_above_parallel_threshold() {
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("tree");
        for i in 0usize..20 {
            write_rel(
                &tree,
                &format!("dir_{:02}/sub/file_{i:02}.bin", i % 4),
                format!("inventory-content-{i}").as_bytes(),
            );
        }

        let pool1 = build_seed_thread_pool(Some(1)).unwrap();
        let pool4 = build_seed_thread_pool(Some(4)).unwrap();
        let inv1 = fsutil::collect_inventory_in_pool(&pool1, &tree).unwrap();
        let inv4 = fsutil::collect_inventory_in_pool(&pool4, &tree).unwrap();
        let inv_direct = fsutil::collect_inventory(&tree).unwrap();
        assert_eq!(inv1.len(), 20);
        assert_eq!(inv1, inv4);
        assert_eq!(inv1, inv_direct);
        assert!(fsutil::verify_inventory_in_pool(&pool4, &tree, &inv4));

        let victim = tree.join("dir_01/sub/file_05.bin");
        let orig = std::fs::read(&victim).unwrap();
        let mut bad = orig.clone();
        bad[0] ^= 0xff;
        std::fs::write(&victim, &bad).unwrap();
        assert!(!fsutil::verify_inventory_in_pool(&pool4, &tree, &inv4));

        std::fs::remove_file(&victim).unwrap();
        assert!(!fsutil::verify_inventory_in_pool(&pool4, &tree, &inv4));
        std::fs::write(&victim, &orig).unwrap();
        assert!(fsutil::verify_inventory_in_pool(&pool4, &tree, &inv4));

        let small = tmp.path().join("small");
        for i in 0..3 {
            write_rel(&small, &format!("f{i}.bin"), format!("small-{i}").as_bytes());
        }
        let small_inv = fsutil::collect_inventory_in_pool(&pool4, &small).unwrap();
        assert_eq!(small_inv.len(), 3);
        assert!(fsutil::verify_inventory_in_pool(&pool4, &small, &small_inv));
    }

    #[test]
    fn wire_format_constants_match_driver_headers() {
        assert_eq!(switch_seed_plan::CACHE_ENTRY_FORMAT, ffi::driver_entry_format());
        assert_eq!(switch_seed_link::packfile::VERSION, ffi::driver_pack_version());
        assert_eq!(
            switch_seed_plan::restamp::PACK_PIPELINE_BYTES,
            ffi::driver_pack_pipeline_bytes()
        );
        assert_eq!(
            switch_seed_link::records::PACK_PIPELINE_BYTES,
            ffi::driver_pack_pipeline_bytes()
        );
        assert_eq!(
            switch_seed_plan::restamp::PACK_SPLIT_BYTES,
            ffi::driver_pack_split_bytes()
        );
        assert_eq!(
            switch_seed_link::packfile::PACK_SPLIT_BYTES,
            ffi::driver_pack_split_bytes()
        );
        assert_eq!(
            switch_seed_link::records::PACK_SPLIT_BYTES,
            ffi::driver_pack_split_bytes()
        );
    }
}
