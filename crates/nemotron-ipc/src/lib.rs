//! Nemotron IPC - Cross-process communication for agent embedding

pub mod client;
pub mod protocol;
pub mod server;
pub mod transport;

pub use client::{ClientConfig, IpcClient};
pub use protocol::{ErrorCode, JsonRpcMessage, Notification, Request, Response};
pub use server::{IpcServer, ServerConfig};
#[cfg(unix)]
pub use transport::UnixTransport;
pub use transport::{StdioTransport, TcpTransport, Transport, TransportType};
