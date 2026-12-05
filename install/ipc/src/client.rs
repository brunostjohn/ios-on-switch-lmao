// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::BufReader;

use switch_session::{SessionCommand, SessionEvent, SessionSnapshot};

use crate::protocol::{IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, SessionInfo};
use crate::transport::{
    IpcError, Result, Stream, connect_endpoint, list_sessions, read_frame, split_stream, write_frame,
};

pub struct IpcClient {
    info: SessionInfo,
    reader: BufReader<Stream>,
    writer: Stream,
}

impl IpcClient {
    pub fn connect(session_id: Option<&str>, allow_mock: bool, client_name: &str) -> Result<(Self, SessionSnapshot)> {
        let sessions = list_sessions(allow_mock)?;
        let target = match session_id {
            Some(id) => sessions
                .into_iter()
                .find(|s| s.session_id == id)
                .ok_or_else(|| IpcError::SessionNotFound(id.to_owned()))?,
            None => sessions.into_iter().next().ok_or(IpcError::NoSession)?,
        };
        Self::connect_info(target, client_name)
    }

    pub fn connect_info(info: SessionInfo, client_name: &str) -> Result<(Self, SessionSnapshot)> {
        let stream = connect_endpoint(&info.endpoint)?;
        let (mut reader, mut writer) = split_stream(stream)?;
        write_frame(
            &mut writer,
            &IpcRequest::Hello {
                client_name: client_name.to_owned(),
                protocol_version: IPC_PROTOCOL_VERSION,
            },
        )?;
        match read_frame::<_, IpcResponse>(&mut reader)? {
            Some(IpcResponse::Welcome { session, snapshot }) => Ok((
                Self {
                    info: session,
                    reader,
                    writer,
                },
                *snapshot,
            )),
            Some(IpcResponse::Error {
                code,
                message,
                retryable,
                current_revision,
            }) => Err(IpcError::Remote {
                code,
                message,
                retryable,
                current_revision,
            }),
            other => Err(IpcError::Protocol(format!("unexpected hello response: {other:?}"))),
        }
    }

    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    pub fn status(&mut self) -> Result<SessionSnapshot> {
        write_frame(&mut self.writer, &IpcRequest::GetStatus)?;
        match read_frame::<_, IpcResponse>(&mut self.reader)? {
            Some(IpcResponse::Status { snapshot }) => Ok(*snapshot),
            Some(IpcResponse::Error {
                code,
                message,
                retryable,
                current_revision,
            }) => Err(IpcError::Remote {
                code,
                message,
                retryable,
                current_revision,
            }),
            other => Err(IpcError::Protocol(format!("unexpected status response: {other:?}"))),
        }
    }

    pub fn dispatch(&mut self, expected_revision: Option<u64>, command: SessionCommand) -> Result<SessionSnapshot> {
        write_frame(
            &mut self.writer,
            &IpcRequest::Dispatch {
                expected_revision,
                command,
            },
        )?;
        match read_frame::<_, IpcResponse>(&mut self.reader)? {
            Some(IpcResponse::Ok { snapshot }) => Ok(*snapshot),
            Some(IpcResponse::Error {
                code,
                message,
                retryable,
                current_revision,
            }) => Err(IpcError::Remote {
                code,
                message,
                retryable,
                current_revision,
            }),
            other => Err(IpcError::Protocol(format!("unexpected dispatch response: {other:?}"))),
        }
    }

    pub fn subscribe(&mut self, from_log_seq: u64) -> Result<()> {
        write_frame(&mut self.writer, &IpcRequest::Subscribe { from_log_seq })
    }

    pub fn next_event(&mut self) -> Result<Option<SessionEvent>> {
        match read_frame::<_, IpcResponse>(&mut self.reader)? {
            Some(IpcResponse::Event { event }) => Ok(Some(*event)),
            Some(IpcResponse::Error {
                code,
                message,
                retryable,
                current_revision,
            }) => Err(IpcError::Remote {
                code,
                message,
                retryable,
                current_revision,
            }),
            None => Ok(None),
            other => Err(IpcError::Protocol(format!("unexpected stream frame: {other:?}"))),
        }
    }
}
