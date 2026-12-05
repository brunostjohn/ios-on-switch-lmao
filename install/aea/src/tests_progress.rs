// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::index::{Index, Segment};
use crate::pipeline::{MAX_BATCH_RAW_BYTES, MAX_BATCH_STORED_BYTES, batches};
use crate::tests::{KEY, SIZE, TEST_FCS_URL, TEST_PKCS8_PEM, encrypt, encrypt_with_wkms, member, mixed, sha256};
use crate::{
    Error, decrypt, decrypt_member_with_key_fetch_and_progress, decrypt_to_file_with_progress, decrypt_with_progress,
};

fn part_of(dest: &Path) -> PathBuf {
    let mut path = dest.as_os_str().to_owned();
    path.push(".part");
    PathBuf::from(path)
}

fn assert_monotonic(events: &[(u64, u64)], total: u64) {
    assert!(!events.is_empty(), "expected progress events");
    assert_eq!(events.first(), Some(&(0, total)));
    assert_eq!(events.last(), Some(&(total, total)));
    for pair in events.windows(2) {
        assert_eq!(pair[0].1, total);
        assert_eq!(pair[1].1, total);
        assert!(pair[1].0 > pair[0].0, "non-monotonic progress: {events:?}");
        assert!(pair[1].0 <= total, "progress exceeded total: {events:?}");
    }
}

#[test]
fn decrypt_with_progress_matches_decrypt_bit_for_bit_and_emits_monotonic_progress() {
    for options in [&[][..], &["-b", "16k"][..]] {
        let case = encrypt(mixed(SIZE), options);
        let digest = sha256(&case.input);

        let mut baseline = Vec::new();
        decrypt(File::open(&case.archive).unwrap(), &KEY, &mut baseline, &digest, |_| ()).unwrap();

        let cancel = AtomicBool::new(false);
        let events = Mutex::new(Vec::new());
        let mut parallel = Vec::new();
        let written = decrypt_with_progress(
            File::open(&case.archive).unwrap(),
            &KEY,
            &mut parallel,
            &digest,
            &cancel,
            |done, total| events.lock().unwrap().push((done, total)),
        )
        .unwrap();

        assert_eq!(written, SIZE as u64);
        assert!(parallel == baseline, "decrypt_with_progress diverged from decrypt");
        assert!(parallel == case.input);
        assert_monotonic(&events.into_inner().unwrap(), SIZE as u64);
    }

    let empty = encrypt(Vec::new(), &[]);
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let mut out = Vec::new();
    let written = decrypt_with_progress(
        File::open(&empty.archive).unwrap(),
        &KEY,
        &mut out,
        &sha256(&[]),
        &cancel,
        |done, total| events.lock().unwrap().push((done, total)),
    )
    .unwrap();
    assert_eq!(written, 0);
    assert!(out.is_empty());
    assert_monotonic(&events.into_inner().unwrap(), 0);
}

#[test]
fn decrypt_with_progress_pre_cancelled_writes_nothing() {
    let case = encrypt(mixed(SIZE), &["-b", "16k"]);
    let cancel = AtomicBool::new(true);
    let mut out = Vec::new();
    let err = decrypt_with_progress(
        File::open(&case.archive).unwrap(),
        &KEY,
        &mut out,
        &sha256(&case.input),
        &cancel,
        |_, _| panic!("cancelled decryption should not emit progress"),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(out.is_empty());
}

#[test]
fn decrypt_with_progress_mid_stream_cancel_stops_promptly() {
    let case = encrypt(mixed(SIZE), &["-b", "16k"]);
    let cancel = AtomicBool::new(false);
    let mut out = Vec::new();
    let err = decrypt_with_progress(
        File::open(&case.archive).unwrap(),
        &KEY,
        &mut out,
        &sha256(&case.input),
        &cancel,
        |done, _| {
            if done > 0 {
                cancel.store(true, Ordering::Release);
            }
        },
    )
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(out.len() < SIZE, "expected cancellation before full output");
}

#[test]
fn decrypt_member_with_key_fetch_and_progress_round_trips_and_cancels() {
    let case = encrypt_with_wkms(mixed(SIZE));
    let pins = member(&case, SIZE as u64);
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let mut out = Vec::new();
    let mut fetched = Vec::new();

    let written = decrypt_member_with_key_fetch_and_progress(
        File::open(&case.archive).unwrap(),
        &pins,
        |url| {
            fetched.push(url.to_owned());
            Ok(TEST_PKCS8_PEM.to_vec())
        },
        &mut out,
        &cancel,
        |done, total| events.lock().unwrap().push((done, total)),
    )
    .unwrap();

    assert_eq!(written, SIZE as u64);
    assert_eq!(fetched, vec![TEST_FCS_URL]);
    assert!(out == case.input);
    assert_monotonic(&events.into_inner().unwrap(), SIZE as u64);

    let pre_cancel = AtomicBool::new(true);
    let err = decrypt_member_with_key_fetch_and_progress(
        File::open(&case.archive).unwrap(),
        &pins,
        |_| panic!("pre-cancelled member decryption should not fetch key"),
        io::sink(),
        &pre_cancel,
        |_, _| {},
    )
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
}

#[test]
fn decrypt_to_file_with_progress_is_atomic_and_cleans_part_on_cancel() {
    let case = encrypt(mixed(SIZE), &["-b", "16k"]);
    let digest = sha256(&case.input);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("os.dmg");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());

    let written = decrypt_to_file_with_progress(&case.archive, &KEY, &dest, &digest, &cancel, |done, total| {
        events.lock().unwrap().push((done, total));
    })
    .unwrap();

    assert_eq!(written, SIZE as u64);
    assert!(fs::read(&dest).unwrap() == case.input);
    assert!(!part_of(&dest).exists());
    assert_monotonic(&events.into_inner().unwrap(), SIZE as u64);

    let aborted = dir.path().join("aborted.dmg");
    let cancel_mid = AtomicBool::new(false);
    let err = decrypt_to_file_with_progress(&case.archive, &KEY, &aborted, &digest, &cancel_mid, |done, _| {
        if done > 0 {
            cancel_mid.store(true, Ordering::Release);
        }
    })
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(!aborted.exists());
    assert!(!part_of(&aborted).exists());
}

#[test]
fn batches_cap_both_stored_and_raw_memory_window() {
    let segments: Vec<Segment> = (0..64)
        .map(|i| Segment {
            cluster: 0,
            index: i,
            offset: u64::from(i) * 128,
            stored_len: 128,
            raw_offset: u64::from(i) * (8 << 20),
            raw_len: 8 << 20,
            checksum: [0; 32],
            mac: [0; 32],
        })
        .collect();
    let index = Index::from_segments_for_test(segments);
    let ranges = batches(&index, 64);
    assert!(ranges.len() > 1, "highly compressible segments must split by raw size");
    for range in ranges {
        let stored_sum: u64 = index.segments()[range.clone()]
            .iter()
            .map(|s| u64::from(s.stored_len))
            .sum();
        let raw_sum: u64 = index.segments()[range].iter().map(|s| u64::from(s.raw_len)).sum();
        assert!(stored_sum <= MAX_BATCH_STORED_BYTES);
        assert!(raw_sum <= MAX_BATCH_RAW_BYTES);
    }
}
