//! Nemotron IPC - Cross-process communication for agent embedding

pub mod client;
pub mod protocol;
pub mod server;
pub mod transport;

pub use client::{ClientConfig, IpcClient};
pub use protocol::{ErrorCode, JsonRpcMessage, Notification, Request, Response};
pub use server::{IpcServer, ServerConfig};
pub use transport::{StdioTransport, TcpTransport, Transport, TransportType, UnixTransport};
