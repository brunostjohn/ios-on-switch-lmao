// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows `/SUBSYSTEM:WINDOWS` stdio attachment and on-demand UAC elevation helpers.

#[cfg(windows)]
pub fn init_stdio(raw_args: &[String]) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType,
        OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    fn existing_handle(std_id: STD_HANDLE) -> Option<HANDLE> {
        // SAFETY: GetStdHandle and GetFileType have no memory preconditions.
        let handle = unsafe { GetStdHandle(std_id) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let ftype = unsafe { GetFileType(handle) };
        matches!(ftype, FILE_TYPE_PIPE | FILE_TYPE_DISK | FILE_TYPE_CHAR).then_some(handle)
    }

    fn bind_console_stream(std_id: STD_HANDLE, device: &str) {
        if existing_handle(std_id).is_some() {
            return;
        }
        let wide: Vec<u16> = OsStr::new(device).encode_wide().chain(Some(0)).collect();
        // SAFETY: NUL-terminated console device name, shared read/write handle kept for process lifetime.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null_mut(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            unsafe {
                SetStdHandle(std_id, handle);
            }
        }
    }

    let orig_in = existing_handle(STD_INPUT_HANDLE);
    let orig_out = existing_handle(STD_OUTPUT_HANDLE);
    let orig_err = existing_handle(STD_ERROR_HANDLE);

    // Preserve already-redirected stdout/stderr pipes or files without touching console handles.
    if orig_out.is_some() && orig_err.is_some() {
        return;
    }

    let headless = std::env::var_os("SWITCH_INSTALLER_HEADLESS").as_deref() == Some(OsStr::new("1"));
    if raw_args.len() <= 1 && !headless {
        return;
    }

    // SAFETY: Attaches to an existing parent console only; never allocates a new console window.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
        return;
    }

    // Restore any pre-existing redirected handles so partial redirection stays intact.
    unsafe {
        if let Some(h) = orig_in {
            SetStdHandle(STD_INPUT_HANDLE, h);
        }
        if let Some(h) = orig_out {
            SetStdHandle(STD_OUTPUT_HANDLE, h);
        }
        if let Some(h) = orig_err {
            SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }

    if orig_in.is_none() {
        bind_console_stream(STD_INPUT_HANDLE, "CONIN$");
    }
    if orig_out.is_none() {
        bind_console_stream(STD_OUTPUT_HANDLE, "CONOUT$");
    }
    if orig_err.is_none() {
        bind_console_stream(STD_ERROR_HANDLE, "CONOUT$");
    }
}

#[cfg(not(windows))]
pub fn init_stdio(_raw_args: &[String]) {}

/// Relaunches the current binary via UAC `"runas"` on Windows when not already elevated.
/// `args` must contain only the command arguments (excluding argv[0]).
#[cfg(windows)]
pub fn relaunch_elevated_if_needed(args: &[String]) -> Result<Option<i32>, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    if switch_disk::is_elevated() {
        return Ok(None);
    }

    let exe = std::env::current_exe().map_err(|e| format!("resolve executable path: {e}"))?;
    let params = join_windows_args(args);
    let verb: Vec<u16> = OsStr::new("runas").encode_wide().chain(Some(0)).collect();
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let wide_params: Vec<u16> = OsStr::new(&params).encode_wide().chain(Some(0)).collect();

    // SAFETY: All wide strings are NUL-terminated and live across the synchronous ShellExecuteW call.
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            if params.is_empty() {
                null()
            } else {
                wide_params.as_ptr()
            },
            null(),
            SW_SHOWNORMAL,
        )
    };
    if (rc as isize) <= 32 {
        return Err("Windows UAC elevation was cancelled or failed.".to_owned());
    }
    Ok(Some(0))
}

#[cfg(not(windows))]
pub fn relaunch_elevated_if_needed(_args: &[String]) -> Result<Option<i32>, String> {
    Ok(None)
}

#[cfg(any(windows, test))]
pub(crate) fn join_windows_args(args: &[String]) -> String {
    args.iter().map(|a| quote_windows_arg(a)).collect::<Vec<_>>().join(" ")
}

#[cfg(any(windows, test))]
fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}
