//! JSON-RPC 2.0 protocol for IPC

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JSON-RPC 2.0 Request
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Request {
    Call(CallRequest),
    Notification(NotificationRequest),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallRequest {
    pub jsonrpc: String,
    pub method: String,
    pub params: Option<Value>,
    pub id: RequestId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationRequest {
    pub jsonrpc: String,
    pub method: String,
    pub params: Option<Value>,
}

/// JSON-RPC 2.0 Response
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Response {
    Success(SuccessResponse),
    Error(ErrorResponse),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuccessResponse {
    pub jsonrpc: String,
    pub result: Value,
    pub id: RequestId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub jsonrpc: String,
    pub error: RpcError,
    pub id: RequestId,
}

/// JSON-RPC 2.0 Notification (no response expected)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    pub jsonrpc: String,
    pub method: String,
    pub params: Option<Value>,
}

/// Request ID can be string, number, or null
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
#[derive(Default)]
pub enum RequestId {
    String(String),
    Number(i64),
    #[default]
    Null,
}

/// RPC Error codes
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[repr(i32)]
pub enum ErrorCode {
    ParseError = -32700,
    InvalidRequest = -32600,
    MethodNotFound = -32601,
    InvalidParams = -32602,
    InternalError = -32603,
    // Custom error codes
    ToolNotFound = -32000,
    ToolExecutionFailed = -32001,
    AgentBusy = -32002,
    AuthenticationRequired = -32003,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: ErrorCode, message: String) -> Self {
        Self {
            code: code as i32,
            message,
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

impl From<serde_json::Error> for RpcError {
    fn from(e: serde_json::Error) -> Self {
        RpcError {
            code: ErrorCode::ParseError as i32,
            message: e.to_string(),
            data: None,
        }
    }
}

/// Any JSON-RPC message
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcMessage {
    Request(Request),
    Response(Response),
    Notification(Notification),
}

/// Standard methods
pub mod methods {
    pub const INITIALIZE: &str = "initialize";
    pub const SHUTDOWN: &str = "shutdown";
    pub const PING: &str = "ping";

    // Agent methods
    pub const AGENT_RUN: &str = "agent/run";
    pub const AGENT_STEP: &str = "agent/step";
    pub const AGENT_STATE: &str = "agent/state";
    pub const AGENT_TOOLS: &str = "agent/tools";

    // Tool methods
    pub const TOOL_EXECUTE: &str = "tool/execute";
    pub const TOOL_LIST: &str = "tool/list";

    // Memory methods
    pub const MEMORY_GET: &str = "memory/get";
    pub const MEMORY_SET: &str = "memory/set";
    pub const MEMORY_LIST: &str = "memory/list";

    // Planning methods
    pub const PLAN_CREATE: &str = "plan/create";
    pub const PLAN_EXECUTE: &str = "plan/execute";
    pub const PLAN_STATUS: &str = "plan/status";

    // Update methods
    pub const UPDATE_CHECK: &str = "update/check";
    pub const UPDATE_INSTALL: &str = "update/install";
    pub const UPDATE_STATUS: &str = "update/status";

    // Notifications
    pub const NOTIF_PROGRESS: &str = "progress";
    pub const NOTIF_LOG: &str = "log";
    pub const NOTIF_STATE_CHANGE: &str = "state_change";
}

/// Initialize request/response
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitializeParams {
    pub client_info: ClientInfo,
    pub capabilities: ClientCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ClientCapabilities {
    pub tools: Option<bool>,
    pub memory: Option<bool>,
    pub planning: Option<bool>,
    pub streaming: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitializeResult {
    pub server_info: ServerInfo,
    pub capabilities: ServerCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServerCapabilities {
    pub tools: Option<bool>,
    pub memory: Option<bool>,
    pub planning: Option<bool>,
    pub streaming: Option<bool>,
    pub updates: Option<bool>,
}

/// Progress notification
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressParams {
    pub token: String,
    pub progress: f32,
    pub message: Option<String>,
}

/// Log notification
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogParams {
    pub level: String,
    pub message: String,
    pub timestamp: String,
}
