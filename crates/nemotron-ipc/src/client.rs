//! IPC Client for connecting to agent server

use crate::protocol::*;
use crate::transport::{Transport, TransportType};
use anyhow::{Context, Result};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;

/// Client configuration
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub transport: TransportType,
    pub request_timeout: std::time::Duration,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            transport: TransportType::Stdio,
            request_timeout: std::time::Duration::from_secs(30),
        }
    }
}

/// IPC Client
pub struct IpcClient {
    config: ClientConfig,
    transport: Arc<Mutex<Box<dyn Transport>>>,
    request_id: Arc<Mutex<i64>>,
}

impl IpcClient {
    pub async fn connect(config: ClientConfig) -> Result<Self> {
        let transport = config.transport.connect().await?;
        info!("Connected to IPC server via {:?}", config.transport);

        // Send initialize request
        let client = Self {
            config,
            transport: Arc::new(Mutex::new(transport)),
            request_id: Arc::new(Mutex::new(1)),
        };

        client.initialize().await?;
        Ok(client)
    }

    async fn next_id(&self) -> i64 {
        let mut id = self.request_id.lock().await;
        *id += 1;
        *id
    }

    async fn send_request(&self, method: &str, params: Option<Value>) -> Result<Value> {
        let id = self.next_id().await;
        let request = CallRequest {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
            id: RequestId::Number(id),
        };

        let request_bytes = serde_json::to_vec(&Request::Call(request))?;

        let mut transport = self.transport.lock().await;
        transport.send(&request_bytes).await?;

        // Wait for response with timeout
        let response_data = tokio::time::timeout(self.config.request_timeout, transport.receive())
            .await
            .context("Request timeout")?
            .context("Connection closed")?;

        let response: Response = serde_json::from_slice(response_data.as_ref().unwrap())?;

        match response {
            Response::Success(success) => Ok(success.result),
            Response::Error(error) => {
                anyhow::bail!("RPC error {}: {}", error.error.code, error.error.message)
            }
        }
    }

    /// Send a JSON-RPC notification (no response expected).
    pub async fn send_notification(&self, method: &str, params: Option<Value>) -> Result<()> {
        let notification = Notification {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
        };

        let notification_bytes = serde_json::to_vec(&JsonRpcMessage::Notification(notification))?;
        let mut transport = self.transport.lock().await;
        transport.send(&notification_bytes).await?;
        Ok(())
    }

    async fn initialize(&self) -> Result<()> {
        let params = InitializeParams {
            client_info: ClientInfo {
                name: "nemotron-cli".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            capabilities: ClientCapabilities::default(),
        };

        let _result: InitializeResult = serde_json::from_value(
            self.send_request(methods::INITIALIZE, Some(serde_json::to_value(params)?))
                .await?,
        )?;

        Ok(())
    }

    // Agent methods
    pub async fn run_agent(&self, goal: &str) -> Result<Value> {
        self.send_request(methods::AGENT_RUN, Some(serde_json::json!({"goal": goal})))
            .await
    }

    pub async fn step_agent(&self, tool: &str, args: Value) -> Result<Value> {
        self.send_request(
            methods::AGENT_STEP,
            Some(serde_json::json!({"tool": tool, "args": args})),
        )
        .await
    }

    pub async fn get_agent_state(&self) -> Result<Value> {
        self.send_request(methods::AGENT_STATE, None).await
    }

    pub async fn list_tools(&self) -> Result<Value> {
        self.send_request(methods::AGENT_TOOLS, None).await
    }

    // Tool methods
    pub async fn execute_tool(&self, tool: &str, args: Value) -> Result<Value> {
        self.send_request(
            methods::TOOL_EXECUTE,
            Some(serde_json::json!({"tool": tool, "args": args})),
        )
        .await
    }

    pub async fn list_all_tools(&self) -> Result<Value> {
        self.send_request(methods::TOOL_LIST, None).await
    }

    // Memory methods
    pub async fn memory_get(&self, key: &str) -> Result<Value> {
        self.send_request(methods::MEMORY_GET, Some(serde_json::json!({"key": key})))
            .await
    }

    pub async fn memory_set(
        &self,
        key: &str,
        value: &str,
        confidence: f32,
        source: &str,
    ) -> Result<Value> {
        self.send_request(
            methods::MEMORY_SET,
            Some(serde_json::json!({
                "key": key,
                "value": value,
                "confidence": confidence,
                "source": source
            })),
        )
        .await
    }

    pub async fn memory_list(&self, prefix: Option<&str>) -> Result<Value> {
        let mut params = serde_json::json!({});
        if let Some(p) = prefix {
            params["prefix"] = serde_json::json!(p);
        }
        self.send_request(methods::MEMORY_LIST, Some(params)).await
    }

    // Planning methods
    pub async fn create_plan(&self, goal: &str, context: Value) -> Result<Value> {
        self.send_request(
            methods::PLAN_CREATE,
            Some(serde_json::json!({"goal": goal, "context": context})),
        )
        .await
    }

    pub async fn get_plan_status(&self) -> Result<Value> {
        self.send_request(methods::PLAN_STATUS, None).await
    }

    // Update methods
    pub async fn check_updates(&self) -> Result<Value> {
        self.send_request(methods::UPDATE_CHECK, None).await
    }

    pub async fn install_update(&self, version: &str) -> Result<Value> {
        self.send_request(
            methods::UPDATE_INSTALL,
            Some(serde_json::json!({"version": version})),
        )
        .await
    }

    pub async fn update_status(&self) -> Result<Value> {
        self.send_request(methods::UPDATE_STATUS, None).await
    }

    pub async fn close(&self) -> Result<()> {
        let mut transport = self.transport.lock().await;
        transport.close().await
    }
}
