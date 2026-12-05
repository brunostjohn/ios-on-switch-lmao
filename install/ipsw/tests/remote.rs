// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use sha2::{Digest, Sha256};
use switch_catalog::{Aea, Digest as Pin};
use switch_fetch::{ParallelOptions, Url, http_client};
use switch_ipsw::{
    Error, Member, extract_member_with_options, extract_members_parallel_with_options, extract_with_progress,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServerMode {
    Normal,
    IgnoreRange,
    Status(u16),
    SlowChunks { chunk: usize, delay: Duration },
}

#[derive(Default)]
struct Shared {
    data: Vec<u8>,
    mode: Option<ServerMode>,
    queued: VecDeque<ServerMode>,
    requests: usize,
}

struct ZipServer {
    port: u16,
    shared: Arc<Mutex<Shared>>,
}

impl ZipServer {
    fn start(zip_bytes: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Mutex::new(Shared {
            data: zip_bytes,
            ..Shared::default()
        }));
        let state = shared.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = state.clone();
                thread::spawn(move || serve(stream, &state));
            }
        });
        Self { port, shared }
    }

    fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/build.ipsw", self.port)).unwrap()
    }

    fn set_mode(&self, mode: ServerMode) {
        self.shared.lock().unwrap().mode = Some(mode);
    }

    fn queue_modes(&self, modes: impl IntoIterator<Item = ServerMode>) {
        self.shared.lock().unwrap().queued.extend(modes);
    }

    fn requests(&self) -> usize {
        self.shared.lock().unwrap().requests
    }
}

fn parse_range(value: &str) -> Option<(u64, Option<u64>)> {
    let (first, last) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    Some((
        first.parse().ok()?,
        if last.is_empty() {
            None
        } else {
            Some(last.parse().ok()?)
        },
    ))
}

fn serve(mut stream: TcpStream, shared: &Mutex<Shared>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("range")
        {
            range = parse_range(value);
        }
    }
    let (data, mode) = {
        let mut guard = shared.lock().unwrap();
        guard.requests += 1;
        let mode = guard.queued.pop_front().or(guard.mode).unwrap_or(ServerMode::Normal);
        (guard.data.clone(), mode)
    };
    if let ServerMode::Status(code) = mode {
        let _ = stream
            .write_all(format!("HTTP/1.1 {code} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
        return;
    }
    let total = data.len() as u64;
    let mut head = String::new();
    let (first, last) = match range {
        Some((first, last)) if mode != ServerMode::IgnoreRange => {
            let last = last.unwrap_or(total - 1).min(total - 1);
            head.push_str("HTTP/1.1 206 Partial Content\r\n");
            head.push_str(&format!("Content-Range: bytes {first}-{last}/{total}\r\n"));
            (first, last)
        }
        _ => {
            head.push_str("HTTP/1.1 200 OK\r\n");
            (0, total - 1)
        }
    };
    let slice = &data[first as usize..=last as usize];
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", slice.len()));
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    if let ServerMode::SlowChunks { chunk, delay } = mode {
        for piece in slice.chunks(chunk.max(1)) {
            if stream.write_all(piece).is_err() || stream.flush().is_err() {
                return;
            }
            thread::sleep(delay);
        }
        return;
    }
    let _ = stream.write_all(slice).and_then(|()| stream.flush());
}

struct ZipEntrySpec<'a> {
    name: &'a str,
    data: &'a [u8],
    deflated: bool,
    aea: Option<Aea>,
}

struct SyntheticZip {
    bytes: Vec<u8>,
    members: Vec<Member>,
}

fn build_synthetic_zip(entries: &[ZipEntrySpec<'_>]) -> SyntheticZip {
    let mut zip = Vec::new();
    let mut central = Vec::new();
    let mut members = Vec::new();

    for entry in entries {
        let crc = crc32fast::hash(entry.data);
        let stored = if entry.deflated {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(entry.data).unwrap();
            enc.finish().unwrap()
        } else {
            entry.data.to_vec()
        };
        let method: u16 = if entry.deflated { 8 } else { 0 };
        let local_header_offset = zip.len() as u32;
        let name_bytes = entry.name.as_bytes();

        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&method.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(entry.data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(name_bytes);

        let data_offset = zip.len() as u64;
        zip.extend_from_slice(&stored);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        central.extend_from_slice(&(entry.data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&local_header_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        let stored_sha: [u8; 32] = Sha256::digest(&stored).into();
        let content_sha: [u8; 32] = Sha256::digest(entry.data).into();
        members.push(Member {
            member: entry.name.to_owned(),
            component: "Test".into(),
            offset: data_offset,
            stored_size: stored.len() as u64,
            size: entry.data.len() as u64,
            sha256: Pin(stored_sha),
            content_sha256: Pin(content_sha),
            deflated: entry.deflated,
            manifest_digest: Pin([0; 48]),
            aea: entry.aea.clone(),
            container: None,
            im4p: None,
        });
    }

    let cd_offset = zip.len() as u32;
    let cd_size = central.len() as u32;
    zip.extend_from_slice(&central);

    zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    zip.extend_from_slice(&cd_size.to_le_bytes());
    zip.extend_from_slice(&cd_offset.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());

    SyntheticZip { bytes: zip, members }
}

fn payload(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            if i % 3 == 0 { (x >> 56) as u8 } else { (i / 2048) as u8 }
        })
        .collect()
}

fn part_of(dest: &Path) -> PathBuf {
    let mut p = dest.as_os_str().to_owned();
    p.push(".part");
    PathBuf::from(p)
}

fn test_options() -> ParallelOptions {
    ParallelOptions {
        concurrency: 4,
        chunk_size: 64 << 10,
        min_parallel_len: 128 << 10,
        max_retries: 3,
        retry_base_delay: Duration::from_millis(5),
    }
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
fn local_extract_with_progress_tracks_monotonic_bytes_and_cancels() {
    let data = payload(5 << 20, 77);
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&data).unwrap();
    let stored = enc.finish().unwrap();

    let member = Member {
        member: "kernelcache.release".into(),
        component: "KernelCache".into(),
        offset: 0,
        stored_size: stored.len() as u64,
        size: data.len() as u64,
        sha256: Pin(Sha256::digest(&stored).into()),
        content_sha256: Pin(Sha256::digest(&data).into()),
        deflated: true,
        manifest_digest: Pin([0; 48]),
        aea: None,
        container: None,
        im4p: None,
    };

    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let mut out = Vec::new();
    let written = extract_with_progress(&stored[..], &member, &mut out, &cancel, |done, total| {
        events.lock().unwrap().push((done, total));
    })
    .unwrap();
    assert_eq!(out, data);
    assert_eq!(written.len, data.len() as u64);
    assert_monotonic(&events.into_inner().unwrap(), data.len() as u64);

    let cancel_mid = AtomicBool::new(false);
    let mut partial = Vec::new();
    let err = extract_with_progress(&stored[..], &member, &mut partial, &cancel_mid, |done, _| {
        if done > 0 {
            cancel_mid.store(true, Ordering::Release);
        }
    })
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
}

#[tokio::test]
async fn remote_stored_and_deflated_members_extract_byte_exact_with_monotonic_progress() {
    let dmg = payload(320_000, 1);
    let aea = payload(260_000, 2);
    let kernel = payload(600_000, 3);
    let zip = build_synthetic_zip(&[
        ZipEntrySpec {
            name: "090-11111-001.dmg",
            data: &dmg,
            deflated: false,
            aea: None,
        },
        ZipEntrySpec {
            name: "090-22222-001.dmg.aea",
            data: &aea,
            deflated: false,
            aea: Some(Aea { raw_size: 999_999 }),
        },
        ZipEntrySpec {
            name: "kernelcache.release.ipad",
            data: &kernel,
            deflated: true,
            aea: None,
        },
    ]);

    let server = ZipServer::start(zip.bytes);
    let client = http_client().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);

    let dmg_dest = dir.path().join("os.dmg");
    let dmg_events = Mutex::new(Vec::new());
    let reqs_before = server.requests();
    let w_dmg = extract_member_with_options(
        &client,
        &server.url(),
        &zip.members[0],
        &dmg_dest,
        &cancel,
        test_options(),
        |d, t| dmg_events.lock().unwrap().push((d, t)),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(&dmg_dest).unwrap(), dmg);
    assert_eq!(w_dmg.len, dmg.len() as u64);
    assert!(!part_of(&dmg_dest).exists());
    assert!(server.requests() - reqs_before > 1, "expected multi-range fetch");
    assert_monotonic(&dmg_events.into_inner().unwrap(), dmg.len() as u64);

    let aea_dest = dir.path().join("os.dmg.aea");
    let aea_events = Mutex::new(Vec::new());
    extract_member_with_options(
        &client,
        &server.url(),
        &zip.members[1],
        &aea_dest,
        &cancel,
        test_options(),
        |d, t| aea_events.lock().unwrap().push((d, t)),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(&aea_dest).unwrap(), aea);
    assert_monotonic(&aea_events.into_inner().unwrap(), aea.len() as u64);

    server.queue_modes([ServerMode::Status(503)]);
    let kernel_dest = dir.path().join("kernelcache");
    let kernel_events = Mutex::new(Vec::new());
    let w_kernel = extract_member_with_options(
        &client,
        &server.url(),
        &zip.members[2],
        &kernel_dest,
        &cancel,
        test_options(),
        |d, t| kernel_events.lock().unwrap().push((d, t)),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(&kernel_dest).unwrap(), kernel);
    assert_eq!(w_kernel.len, kernel.len() as u64);
    assert!(!part_of(&kernel_dest).exists());
    assert_monotonic(&kernel_events.into_inner().unwrap(), kernel.len() as u64);
}

#[tokio::test]
async fn remote_deflated_falls_back_on_200_ok_ignoring_range() {
    let prefix = payload(100_000, 11);
    let kernel = payload(350_000, 12);
    let zip = build_synthetic_zip(&[
        ZipEntrySpec {
            name: "prefix.bin",
            data: &prefix,
            deflated: false,
            aea: None,
        },
        ZipEntrySpec {
            name: "kernelcache.release.ipad",
            data: &kernel,
            deflated: true,
            aea: None,
        },
    ]);

    let server = ZipServer::start(zip.bytes);
    server.set_mode(ServerMode::IgnoreRange);
    let client = http_client().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("kernel.out");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());

    extract_member_with_options(
        &client,
        &server.url(),
        &zip.members[1],
        &dest,
        &cancel,
        test_options(),
        |d, t| events.lock().unwrap().push((d, t)),
    )
    .await
    .unwrap();

    assert_eq!(fs::read(&dest).unwrap(), kernel);
    assert!(!part_of(&dest).exists());
    assert_monotonic(&events.into_inner().unwrap(), kernel.len() as u64);
}

#[tokio::test]
async fn remote_extract_members_parallel_and_cancellation() {
    let dmg = payload(260_000, 21);
    let dt = payload(180_000, 22);
    let tc = payload(220_000, 23);
    let zip = build_synthetic_zip(&[
        ZipEntrySpec {
            name: "os.dmg",
            data: &dmg,
            deflated: false,
            aea: None,
        },
        ZipEntrySpec {
            name: "Firmware/all_flash/DeviceTree.im4p",
            data: &dt,
            deflated: true,
            aea: None,
        },
        ZipEntrySpec {
            name: "Firmware/trustcache.im4p",
            data: &tc,
            deflated: true,
            aea: None,
        },
    ]);

    let server = ZipServer::start(zip.bytes);
    let client = http_client().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let p0 = dir.path().join("os.dmg");
    let p1 = dir.path().join("dt.im4p");
    let p2 = dir.path().join("tc.im4p");
    let cancel = AtomicBool::new(false);
    let events = Mutex::new(Vec::new());
    let total = (dmg.len() + dt.len() + tc.len()) as u64;

    let written = extract_members_parallel_with_options(
        &client,
        &server.url(),
        &[
            (&zip.members[0], p0.as_path()),
            (&zip.members[1], p1.as_path()),
            (&zip.members[2], p2.as_path()),
        ],
        3,
        &cancel,
        test_options(),
        |d, t| events.lock().unwrap().push((d, t)),
    )
    .await
    .unwrap();

    assert_eq!(written.len(), 3);
    assert_eq!(fs::read(&p0).unwrap(), dmg);
    assert_eq!(fs::read(&p1).unwrap(), dt);
    assert_eq!(fs::read(&p2).unwrap(), tc);
    assert_monotonic(&events.into_inner().unwrap(), total);

    server.set_mode(ServerMode::SlowChunks {
        chunk: 4 << 10,
        delay: Duration::from_millis(10),
    });
    let cancel_dest = dir.path().join("cancelled_deflate.bin");
    let cancel_flag = AtomicBool::new(false);
    let err = extract_member_with_options(
        &client,
        &server.url(),
        &zip.members[2],
        &cancel_dest,
        &cancel_flag,
        test_options(),
        |d, _| {
            if d > 0 {
                cancel_flag.store(true, Ordering::Release);
            }
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(!cancel_dest.exists());
    assert!(!part_of(&cancel_dest).exists());
}
