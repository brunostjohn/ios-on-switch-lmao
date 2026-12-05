// SPDX-License-Identifier: GPL-3.0-or-later
pub mod client;
pub mod protocol;
pub mod server;
pub mod transport;

pub use client::IpcClient;
pub use protocol::{IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, MAX_FRAME_BYTES, SessionInfo};
pub use server::IpcServer;
pub use transport::{IpcError, list_sessions, sessions_dir};
