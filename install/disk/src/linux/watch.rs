// SPDX-License-Identifier: GPL-3.0-or-later
use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::thread::{self, JoinHandle};

use crate::WatchEvent;
use crate::error::{Error, Result};
use crate::parse::uevent::parse_uevent;

type EventCallback = Box<dyn Fn(WatchEvent) + Send + Sync>;

pub(crate) struct Watcher {
    wake_write: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn watch(on_event: EventCallback) -> Result<Watcher> {
    let sock_fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    };
    if sock_fd < 0 {
        return Err(Error::io("open netlink uevent socket", io::Error::last_os_error()));
    }
    let sock = unsafe { OwnedFd::from_raw_fd(sock_fd) };

    let mut addr: libc::sockaddr_nl = unsafe { zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_groups = 1;
    let bound = unsafe {
        libc::bind(
            sock.as_raw_fd(),
            (&raw const addr).cast::<libc::sockaddr>(),
            size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    if bound < 0 {
        return Err(Error::io("bind netlink uevent socket", io::Error::last_os_error()));
    }

    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } < 0 {
        return Err(Error::io("create watcher wakeup pipe", io::Error::last_os_error()));
    }
    let wake_read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let wake_write = unsafe { OwnedFd::from_raw_fd(fds[1]) };

    let thread = thread::Builder::new()
        .name("switch-disk-watch".to_owned())
        .spawn(move || run_loop(sock, wake_read, on_event))
        .map_err(|e| Error::io("spawn disk watcher thread", e))?;

    Ok(Watcher {
        wake_write: Some(wake_write),
        thread: Some(thread),
    })
}

fn run_loop(sock: OwnedFd, wake_read: OwnedFd, on_event: EventCallback) {
    let mut buf = [0u8; 8192];
    let mut pollfds = [
        libc::pollfd {
            fd: sock.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];

    loop {
        let ready = unsafe { libc::poll(pollfds.as_mut_ptr(), pollfds.len() as libc::nfds_t, -1) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if pollfds[1].revents != 0 {
            break;
        }
        if (pollfds[0].revents & libc::POLLIN) != 0 {
            loop {
                let n = unsafe { libc::recv(sock.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
                if n <= 0 {
                    break;
                }
                if let Some(event) = parse_uevent(&buf[..n as usize]) {
                    on_event(event);
                }
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(fd) = self.wake_write.take() {
            let byte = 1u8;
            unsafe {
                libc::write(fd.as_raw_fd(), (&raw const byte).cast(), 1);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
