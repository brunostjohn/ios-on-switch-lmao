// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};
use switch_session::{SessionCommand, SessionEvent, SessionSnapshot};

pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub pid: u32,
    pub version: String,
    pub transport: String,
    pub endpoint: String,
    pub mock: bool,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Hello {
        client_name: String,
        protocol_version: u32,
    },
    GetStatus,
    Dispatch {
        expected_revision: Option<u64>,
        command: SessionCommand,
    },
    Subscribe {
        from_log_seq: u64,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcResponse {
    Welcome {
        session: SessionInfo,
        snapshot: Box<SessionSnapshot>,
    },
    Status {
        snapshot: Box<SessionSnapshot>,
    },
    Ok {
        snapshot: Box<SessionSnapshot>,
    },
    Error {
        code: String,
        message: String,
        retryable: bool,
        current_revision: Option<u64>,
    },
    Event {
        event: Box<SessionEvent>,
    },
}
