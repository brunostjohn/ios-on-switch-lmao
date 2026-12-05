// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use switch_catalog::Digest;
use switch_fetch::{
    Asset, Error, ParallelOptions, fetch_bytes, fetch_file_with_progress, fetch_release_with_progress,
    fetch_span_parallel, fetch_span_parallel_with, http_client,
};

use crate::server::{Mode, Server, noise, sha256};

fn part_of(dest: &Path) -> PathBuf {
    let mut path = dest.as_os_str().to_owned();
    path.push(".part");
    PathBuf::from(path)
}

fn fast_parallel_options() -> ParallelOptions {
    ParallelOptions {
        concurrency: 4,
        chunk_size: 64 << 10,
        min_parallel_len: 128 << 10,
        max_retries: 4,
        retry_base_delay: Duration::from_millis(5),
    }
}

fn assert_monotonic(events: &[(u64, u64)], expected_total: u64) {
    assert!(!events.is_empty(), "expected at least one progress event");
    assert_eq!(events.first(), Some(&(0, expected_total)));
    assert_eq!(events.last(), Some(&(expected_total, expected_total)));
    for pair in events.windows(2) {
        let (d0, t0) = pair[0];
        let (d1, t1) = pair[1];
        assert_eq!(t0, expected_total);
        assert_eq!(t1, expected_total);
        assert!(d1 > d0, "progress was not strictly monotonic: {events:?}");
        assert!(d1 <= expected_total, "progress exceeded total: {events:?}");
    }
}

#[tokio::test]
async fn parallel_multi_range_matches_bytes_sha_and_monotonic_progress() {
    let data = noise(700_000, 101);
    let offset = 13_579u64;
    let span_len = 512_000u64;
    let expected = &data[offset as usize..(offset + span_len) as usize];
    let digest = sha256(expected);

    let server = Server::start(&[("ipsw", &data)]);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("os.dmg");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let client = http_client().unwrap();

    fetch_span_parallel_with(
        &client,
        &server.url("ipsw"),
        (offset, span_len),
        &dest,
        Some(digest),
        &cancel,
        fast_parallel_options(),
        |done, total| events.lock().unwrap().push((done, total)),
    )
    .await
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), expected);
    assert!(!part_of(&dest).exists());
    let expected_chunks = span_len.div_ceil(64 << 10) as usize;
    assert_eq!(server.requests().len(), expected_chunks);
    assert_monotonic(&events.into_inner().unwrap(), span_len);
}

#[tokio::test]
async fn small_span_uses_single_stream_with_shared_client() {
    let data = noise(250_000, 102);
    let offset = 2_048u64;
    let span_len = 150_000u64;
    let expected = &data[offset as usize..(offset + span_len) as usize];

    let server = Server::start(&[("member", &data)]);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("small.bin");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let client = http_client().unwrap();

    fetch_span_parallel(
        &client,
        &server.url("member"),
        (offset, span_len),
        &dest,
        Some(sha256(expected)),
        &cancel,
        |done, total| events.lock().unwrap().push((done, total)),
    )
    .await
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), expected);
    assert!(!part_of(&dest).exists());
    assert_eq!(server.requests().len(), 1);
    assert_monotonic(&events.into_inner().unwrap(), span_len);
}

#[tokio::test]
async fn falls_back_when_server_returns_200_ignoring_range() {
    let data = noise(400_000, 103);
    let offset = 4_096u64;
    let span_len = 260_000u64;
    let expected = &data[offset as usize..(offset + span_len) as usize];

    let server = Server::start(&[("file", &data)]);
    server.set_mode(Mode::IgnoreRange);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("fallback.bin");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let client = http_client().unwrap();

    fetch_span_parallel_with(
        &client,
        &server.url("file"),
        (offset, span_len),
        &dest,
        Some(sha256(expected)),
        &cancel,
        fast_parallel_options(),
        |done, total| events.lock().unwrap().push((done, total)),
    )
    .await
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), expected);
    assert!(!part_of(&dest).exists());
    assert_eq!(server.requests().len(), 1);
    assert_monotonic(&events.into_inner().unwrap(), span_len);
}

#[tokio::test]
async fn falls_back_when_server_refuses_range_with_501() {
    let data = noise(300_000, 104);
    let offset = 1_000u64;
    let span_len = 200_000u64;
    let expected = &data[offset as usize..(offset + span_len) as usize];

    let server = Server::start(&[("file", &data)]);
    server.set_mode(Mode::RefuseRange501);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("fallback501.bin");
    let cancel = AtomicBool::new(false);
    let client = http_client().unwrap();

    fetch_span_parallel_with(
        &client,
        &server.url("file"),
        (offset, span_len),
        &dest,
        Some(sha256(expected)),
        &cancel,
        fast_parallel_options(),
        |_, _| {},
    )
    .await
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), expected);
    assert!(!part_of(&dest).exists());
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn retries_transient_503_and_mid_chunk_drop() {
    let data = noise(400_000, 105);
    let offset = 512u64;
    let span_len = 300_000u64;
    let expected = &data[offset as usize..(offset + span_len) as usize];

    let server = Server::start(&[("flaky", &data)]);
    server.queue_modes([
        Mode::Status(503),
        Mode::Normal,
        Mode::CutAfter(10_000),
        Mode::Status(503),
        Mode::CloseAfter(8_000),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("retried.bin");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let client = http_client().unwrap();

    fetch_span_parallel_with(
        &client,
        &server.url("flaky"),
        (offset, span_len),
        &dest,
        Some(sha256(expected)),
        &cancel,
        fast_parallel_options(),
        |done, total| events.lock().unwrap().push((done, total)),
    )
    .await
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), expected);
    assert!(!part_of(&dest).exists());
    assert!(server.requests().len() > span_len.div_ceil(64 << 10) as usize);
    assert_monotonic(&events.into_inner().unwrap(), span_len);
}

#[tokio::test]
async fn pre_cancelled_returns_cancelled_and_leaves_no_part_file() {
    let data = noise(300_000, 106);
    let server = Server::start(&[("file", &data)]);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("cancelled.bin");
    let cancel = AtomicBool::new(true);
    let client = http_client().unwrap();

    let err = fetch_span_parallel_with(
        &client,
        &server.url("file"),
        (0, data.len() as u64),
        &dest,
        None,
        &cancel,
        fast_parallel_options(),
        |_, _| {},
    )
    .await
    .unwrap_err();

    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(server.requests().is_empty());
    assert!(!dest.exists());
    assert!(!part_of(&dest).exists());
}

#[tokio::test]
async fn mid_stream_cancel_returns_cancelled_and_removes_part_file() {
    let data = noise(400_000, 107);
    let server = Server::start(&[("slow", &data)]);
    server.set_mode(Mode::SlowChunks {
        chunk: 8 << 10,
        delay: Duration::from_millis(10),
    });
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("aborted.bin");
    let cancel = AtomicBool::new(false);
    let client = http_client().unwrap();

    let err = fetch_span_parallel_with(
        &client,
        &server.url("slow"),
        (0, data.len() as u64),
        &dest,
        None,
        &cancel,
        fast_parallel_options(),
        |done, _| {
            if done > 0 {
                cancel.store(true, Ordering::Release);
            }
        },
    )
    .await
    .unwrap_err();

    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(!dest.exists());
    assert!(!part_of(&dest).exists());
}

#[tokio::test]
async fn parallel_hash_mismatch_removes_part_file() {
    let data = noise(300_000, 108);
    let mut wrong = sha256(&data);
    wrong[0] ^= 0xff;

    let server = Server::start(&[("file", &data)]);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("bad.bin");
    let cancel = AtomicBool::new(false);
    let client = http_client().unwrap();

    let err = fetch_span_parallel_with(
        &client,
        &server.url("file"),
        (0, data.len() as u64),
        &dest,
        Some(wrong),
        &cancel,
        fast_parallel_options(),
        |_, _| {},
    )
    .await
    .unwrap_err();

    assert!(matches!(err, Error::HashMismatch { .. }), "{err}");
    assert!(!dest.exists());
    assert!(!part_of(&dest).exists());
}

#[tokio::test]
async fn fetch_bytes_file_and_release_share_one_client() {
    let boot = noise(80_000, 109);
    let overlay = noise(45_000, 110);
    let sums = format!(
        "{}  boot.tar\n{}  overlay.tar\n",
        hex::encode(sha256(&boot)),
        hex::encode(sha256(&overlay)),
    );
    let server = Server::start(&[
        ("r/SHA256SUMS", sums.as_bytes()),
        ("r/boot.tar", &boot),
        ("r/overlay.tar", &overlay),
    ]);
    let client = http_client().unwrap();
    let cancel = AtomicBool::new(false);

    let got_sums = fetch_bytes(&client, &server.url("r/SHA256SUMS"), &cancel, |_, _| {})
        .await
        .unwrap();
    assert_eq!(got_sums, sums.as_bytes());

    let dir = tempfile::tempdir().unwrap();
    let single_dest = dir.path().join("boot-unknown-len.tar");
    let written = fetch_file_with_progress(
        &client,
        &server.url("r/boot.tar"),
        &single_dest,
        None,
        Some(sha256(&boot)),
        &cancel,
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(written, boot.len() as u64);
    assert_eq!(fs::read(&single_dest).unwrap(), boot);
    assert!(!part_of(&single_dest).exists());

    let rel_dir = dir.path().join("release");
    fs::create_dir_all(&rel_dir).unwrap();
    let assets = [
        Asset {
            name: "boot.tar".into(),
            size: boot.len() as u64,
            sha256: Digest(sha256(&boot)),
        },
        Asset {
            name: "overlay.tar".into(),
            size: overlay.len() as u64,
            sha256: Digest(sha256(&overlay)),
        },
    ];
    fetch_release_with_progress(&client, &server.url("r/"), &assets, &rel_dir, &cancel, |_, _, _| {})
        .await
        .unwrap();
    assert_eq!(fs::read(rel_dir.join("boot.tar")).unwrap(), boot);
    assert_eq!(fs::read(rel_dir.join("overlay.tar")).unwrap(), overlay);
}
