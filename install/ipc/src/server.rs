// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use switch_session::InstallerController;

use crate::protocol::{IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, SessionInfo};
use crate::transport::{
    Result, Stream, connect_endpoint, generate_session_id, read_frame, sessions_dir, split_stream, write_frame,
    write_metadata,
};

pub struct IpcServer {
    info: SessionInfo,
    metadata_file: PathBuf,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<thread::JoinHandle<()>>,
}

impl IpcServer {
    pub fn bind(controller: Arc<InstallerController>) -> Result<Self> {
        let snap = controller.snapshot();
        let dir = sessions_dir(snap.mock)?;
        let session_id = if snap.session_id.is_empty() {
            generate_session_id(snap.mock)
        } else {
            snap.session_id.clone()
        };
        let created_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let shutdown = Arc::new(AtomicBool::new(false));
        let active_clients = Arc::new(AtomicUsize::new(0));

        #[cfg(unix)]
        let (info, accept_thread) = {
            let sock_path = crate::transport::unix_socket_path(&dir, &session_id)?;
            let _ = fs::remove_file(&sock_path);
            let listener = std::os::unix::net::UnixListener::bind(&sock_path)?;
            crate::transport::set_private_file_permissions(&sock_path)?;
            let endpoint = sock_path.to_string_lossy().into_owned();
            let info = SessionInfo {
                session_id: session_id.clone(),
                pid: snap.pid,
                version: snap.version.clone(),
                transport: "unix".to_owned(),
                endpoint,
                mock: snap.mock,
                created_at_ms,
            };
            let info_bg = info.clone();
            let shutdown_bg = Arc::clone(&shutdown);
            let clients_bg = Arc::clone(&active_clients);
            let handle = thread::spawn(move || {
                for incoming in listener.incoming() {
                    if shutdown_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = incoming else {
                        continue;
                    };
                    spawn_client_handler(
                        stream,
                        Arc::clone(&controller),
                        info_bg.clone(),
                        Arc::clone(&clients_bg),
                    );
                }
            });
            (info, handle)
        };

        #[cfg(windows)]
        let (info, accept_thread) = {
            use crate::transport::win_pipe;
            let endpoint = win_pipe::pipe_name(&session_id);
            let first_handle = win_pipe::create_instance(&endpoint, true)?;
            let info = SessionInfo {
                session_id: session_id.clone(),
                pid: snap.pid,
                version: snap.version.clone(),
                transport: "named_pipe".to_owned(),
                endpoint: endpoint.clone(),
                mock: snap.mock,
                created_at_ms,
            };
            let info_bg = info.clone();
            let shutdown_bg = Arc::clone(&shutdown);
            let clients_bg = Arc::clone(&active_clients);
            let first_usize = first_handle as usize;
            let handle = thread::spawn(move || {
                let mut pending = first_usize as std::os::windows::io::RawHandle;
                loop {
                    let stream = match win_pipe::accept_instance(pending) {
                        Ok(s) => s,
                        Err(_) => break,
                    };
                    if shutdown_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    spawn_client_handler(
                        stream,
                        Arc::clone(&controller),
                        info_bg.clone(),
                        Arc::clone(&clients_bg),
                    );
                    pending = match win_pipe::create_instance(&endpoint, false) {
                        Ok(h) => h,
                        Err(_) => break,
                    };
                }
            });
            (info, handle)
        };

        let metadata_file = write_metadata(&dir, &info)?;
        Ok(Self {
            info,
            metadata_file,
            shutdown,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn info(&self) -> &SessionInfo {
        &self.info
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = connect_endpoint(&self.info.endpoint);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.metadata_file);
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&self.info.endpoint);
        }
    }
}

fn spawn_client_handler(
    stream: Stream,
    controller: Arc<InstallerController>,
    info: SessionInfo,
    active_clients: Arc<AtomicUsize>,
) {
    let count = active_clients.fetch_add(1, Ordering::SeqCst) + 1;
    controller.set_connected_clients(count);
    thread::spawn(move || {
        let _ = handle_client(stream, &controller, &info);
        let remaining = active_clients.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
        controller.set_connected_clients(remaining);
    });
}

fn handle_client(stream: Stream, controller: &Arc<InstallerController>, info: &SessionInfo) -> Result<()> {
    let (mut reader, mut writer) = split_stream(stream)?;
    while let Some(req) = read_frame::<_, IpcRequest>(&mut reader)? {
        match req {
            IpcRequest::Hello { protocol_version, .. } => {
                if protocol_version != IPC_PROTOCOL_VERSION {
                    write_frame(
                        &mut writer,
                        &IpcResponse::Error {
                            code: "protocol_mismatch".to_owned(),
                            message: format!(
                                "protocol version {protocol_version} unsupported; server speaks {IPC_PROTOCOL_VERSION}"
                            ),
                            retryable: false,
                            current_revision: Some(controller.snapshot().revision),
                        },
                    )?;
                    return Ok(());
                }
                write_frame(
                    &mut writer,
                    &IpcResponse::Welcome {
                        session: info.clone(),
                        snapshot: Box::new(controller.snapshot()),
                    },
                )?;
            }
            IpcRequest::GetStatus => {
                write_frame(
                    &mut writer,
                    &IpcResponse::Status {
                        snapshot: Box::new(controller.snapshot()),
                    },
                )?;
            }
            IpcRequest::Dispatch {
                expected_revision,
                command,
            } => match controller.dispatch(expected_revision, command) {
                Ok(snapshot) => {
                    write_frame(
                        &mut writer,
                        &IpcResponse::Ok {
                            snapshot: Box::new(snapshot),
                        },
                    )?;
                }
                Err(err) => {
                    write_frame(
                        &mut writer,
                        &IpcResponse::Error {
                            code: err.code().to_owned(),
                            message: err.to_string(),
                            retryable: err.retryable(),
                            current_revision: err.current_revision(),
                        },
                    )?;
                }
            },
            IpcRequest::Subscribe { from_log_seq } => {
                let sub = controller.subscribe(None);
                let snap = controller.snapshot();
                write_frame(
                    &mut writer,
                    &IpcResponse::Event {
                        event: Box::new(switch_session::SessionEvent::Snapshot {
                            snapshot: Box::new(snap.clone()),
                        }),
                    },
                )?;
                if from_log_seq > 0
                    && let Some(run) = &snap.run
                {
                    for entry in run.logs.iter().filter(|l| l.seq >= from_log_seq) {
                        write_frame(
                            &mut writer,
                            &IpcResponse::Event {
                                event: Box::new(switch_session::SessionEvent::LogAppended {
                                    revision: snap.revision,
                                    entry: entry.clone(),
                                }),
                            },
                        )?;
                    }
                }
                for event in sub.receiver().iter() {
                    if write_frame(&mut writer, &IpcResponse::Event { event: Box::new(event) }).is_err() {
                        break;
                    }
                }
                return Ok(());
            }
        }
    }
    Ok(())
}
