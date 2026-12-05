// SPDX-License-Identifier: GPL-3.0-or-later
use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::protocol::{MAX_FRAME_BYTES, SessionInfo};

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("IPC protocol error: {0}")]
    Protocol(String),
    #[error("no active installer session found")]
    NoSession,
    #[error("session {0:?} not found")]
    SessionNotFound(String),
    #[error("remote error ({code}): {message}")]
    Remote {
        code: String,
        message: String,
        retryable: bool,
        current_revision: Option<u64>,
    },
}

pub type Result<T> = std::result::Result<T, IpcError>;

pub fn sessions_dir(mock: bool) -> Result<PathBuf> {
    let base = if let Some(override_dir) = env::var_os("SWITCH_INSTALLER_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        PathBuf::from(override_dir).join("sessions")
    } else {
        default_sessions_base()
    };
    let dir = if mock { base.join("dev") } else { base };
    create_private_dir(&dir)?;
    Ok(dir)
}

fn default_sessions_base() -> PathBuf {
    #[cfg(unix)]
    {
        if let Some(xdg) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("switch-ios").join("sessions");
        }
        let uid = unsafe { libc::geteuid() };
        PathBuf::from(format!("/tmp/switch-ios-{uid}")).join("sessions")
    }
    #[cfg(windows)]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local).join("switch-ios").join("sessions");
        }
        env::temp_dir().join("switch-ios").join("sessions")
    }
}

/// Ensures the Unix domain socket path stays safely below macOS `sun_path` (104 bytes) even when
/// `SWITCH_INSTALLER_RUNTIME_DIR` or `TMPDIR` is deeply nested.
#[cfg(unix)]
pub(crate) fn unix_socket_path(dir: &Path, session_id: &str) -> Result<PathBuf> {
    const MAX_SUN_PATH_BYTES: usize = 96;
    let direct = dir.join(format!("{session_id}.sock"));
    if direct.as_os_str().len() <= MAX_SUN_PATH_BYTES {
        return Ok(direct);
    }
    let uid = unsafe { libc::geteuid() };
    let short_dir = PathBuf::from(format!("/tmp/sw-{uid}"));
    create_private_dir(&short_dir)?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in direct.to_string_lossy().as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(short_dir.join(format!("s-{hash:016x}.sock")))
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        fs::create_dir_all(dir)
    }
}

pub fn set_private_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
}

pub fn metadata_path(dir: &Path, session_id: &str) -> PathBuf {
    dir.join(format!("{session_id}.json"))
}

pub fn write_metadata(dir: &Path, info: &SessionInfo) -> Result<PathBuf> {
    let path = metadata_path(dir, &info.session_id);
    let tmp = dir.join(format!(".{}.json.tmp", info.session_id));
    let bytes = serde_json::to_vec_pretty(info).map_err(|e| IpcError::Protocol(e.to_string()))?;
    fs::write(&tmp, &bytes)?;
    let _ = set_private_file_permissions(&tmp);
    fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn generate_session_id(mock: bool) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pid = std::process::id();
    if mock {
        format!("dev-{pid}-{ts:x}")
    } else {
        format!("s-{pid}-{ts:x}")
    }
}

pub fn list_sessions(include_mock: bool) -> Result<Vec<SessionInfo>> {
    let mut found = Vec::new();
    collect_live_sessions(false, &mut found)?;
    if include_mock {
        collect_live_sessions(true, &mut found)?;
    }
    found.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    Ok(found)
}

fn collect_live_sessions(mock: bool, out: &mut Vec<SessionInfo>) -> Result<()> {
    let dir = sessions_dir(mock)?;
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(info) = serde_json::from_slice::<SessionInfo>(&bytes) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if process_alive(info.pid) {
            out.push(info);
        } else {
            let _ = fs::remove_file(&path);
            #[cfg(unix)]
            {
                let _ = fs::remove_file(&info.endpoint);
            }
        }
    }
    Ok(())
}

pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE as u32;
            CloseHandle(handle);
            ok
        }
    }
}

pub fn write_frame<W: Write, T: serde::Serialize>(writer: &mut W, msg: &T) -> Result<()> {
    let mut line = serde_json::to_vec(msg).map_err(|e| IpcError::Protocol(e.to_string()))?;
    if line.len() > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol("outbound frame exceeds size limit".into()));
    }
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: BufRead, T: serde::de::DeserializeOwned>(reader: &mut R) -> Result<Option<T>> {
    let mut buf = Vec::new();
    let mut limited = reader.take((MAX_FRAME_BYTES + 1) as u64);
    let n = limited.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > MAX_FRAME_BYTES {
        return Err(IpcError::Protocol("inbound frame exceeds size limit".into()));
    }
    while buf.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
        buf.pop();
    }
    if buf.is_empty() {
        return Ok(None);
    }
    let val = serde_json::from_slice(&buf).map_err(|e| IpcError::Protocol(e.to_string()))?;
    Ok(Some(val))
}

#[cfg(unix)]
pub type Stream = std::os::unix::net::UnixStream;

#[cfg(windows)]
pub type Stream = std::fs::File;

pub fn connect_endpoint(endpoint: &str) -> Result<Stream> {
    #[cfg(unix)]
    {
        Ok(std::os::unix::net::UnixStream::connect(endpoint)?)
    }
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        Ok(OpenOptions::new().read(true).write(true).open(endpoint)?)
    }
}

pub fn split_stream(stream: Stream) -> Result<(BufReader<Stream>, Stream)> {
    let writer = stream.try_clone()?;
    Ok((BufReader::new(stream), writer))
}

#[cfg(windows)]
pub(crate) mod win_pipe {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    pub fn pipe_name(session_id: &str) -> String {
        format!(r"\\.\pipe\switch-ios-installer-{session_id}")
    }

    pub fn create_instance(name: &str, first: bool) -> io::Result<RawHandle> {
        let wide_name: Vec<u16> = OsStr::new(name).encode_wide().chain(std::iter::once(0)).collect();
        // Owner-only DACL: grant Generic All strictly to the creating user.
        let sddl: Vec<u16> = OsStr::new("D:(A;;GA;;;OW)")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let handle = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                open_mode,
                pipe_mode,
                255,
                64 * 1024,
                64 * 1024,
                0,
                &mut sa,
            )
        };
        unsafe {
            LocalFree(sd);
        }
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(handle as RawHandle)
    }

    pub fn accept_instance(handle: RawHandle) -> io::Result<File> {
        let ok = unsafe { ConnectNamedPipe(handle as _, ptr::null_mut()) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_CONNECTED {
                unsafe {
                    CloseHandle(handle as _);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }
        Ok(unsafe { File::from_raw_handle(handle) })
    }
}
