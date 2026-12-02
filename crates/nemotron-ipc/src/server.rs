//! IPC Server implementation

use crate::protocol::*;
use crate::transport::{Transport, TransportType};
use anyhow::{Context, Result};
use nemotron_core::{Agent, AgentConfig, ToolRegistry};
use serde_json::Value;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

/// Server configuration
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub transport: TransportType,
    pub agent_config: AgentConfig,
    pub max_concurrent_requests: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            transport: TransportType::Stdio,
            agent_config: AgentConfig::default(),
            max_concurrent_requests: 10,
        }
    }
}

/// IPC Server
pub struct IpcServer {
    config: ServerConfig,
    agent: Arc<Agent>,
    tools: Arc<ToolRegistry>,
    shutdown: CancellationToken,
}

impl IpcServer {
    pub fn new(config: ServerConfig) -> Result<Self> {
        let agent = Arc::new(Agent::new(config.agent_config.clone())?);
        let tools = Arc::new(nemotron_core::tool::default_registry());

        Ok(Self {
            config,
            agent,
            tools,
            shutdown: CancellationToken::new(),
        })
    }

    /// Handle that can be cloned and used to stop the server from another task.
    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    pub async fn run(&mut self) -> Result<()> {
        let shutdown = self.shutdown.clone();

        info!("IPC server listening on {:?}", self.config.transport);
        let mut transport = self.config.transport.accept().await?;
        info!("IPC server started on {:?}", self.config.transport);

        loop {
            tokio::select! {
                _ = shutdown.cancelled() => {
                    info!("Shutdown signal received");
                    break;
                }
                msg = transport.receive() => {
                    match msg {
                        Ok(Some(data)) => {
                            if let Err(e) = self.handle_message(&data, &mut *transport).await {
                                error!("Error handling message: {}", e);
                            }
                        }
                        Ok(None) => {
                            info!("Client disconnected");
                            break;
                        }
                        Err(e) => {
                            error!("Transport error: {}", e);
                            break;
                        }
                    }
                }
            }
        }

        transport.close().await?;
        info!("IPC server stopped");
        Ok(())
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.shutdown.cancel();
        Ok(())
    }

    async fn handle_message(&self, data: &[u8], transport: &mut dyn Transport) -> Result<()> {
        let message: JsonRpcMessage =
            serde_json::from_slice(data).context("Parse JSON-RPC message")?;

        match message {
            JsonRpcMessage::Request(req) => {
                let response = self.handle_request(req).await;
                let response_bytes = serde_json::to_vec(&response)?;
                transport.send(&response_bytes).await?;
            }
            JsonRpcMessage::Notification(notif) => {
                self.handle_notification(notif).await?;
            }
            JsonRpcMessage::Response(_) => {
                // Responses are for client, ignore
            }
        }

        Ok(())
    }

    async fn handle_request(&self, request: Request) -> Response {
        match request {
            Request::Call(call) => self.handle_call(call).await,
            Request::Notification(_) => Response::Error(ErrorResponse {
                jsonrpc: "2.0".to_string(),
                error: RpcError::new(
                    ErrorCode::InvalidRequest,
                    "Notifications cannot have ID".to_string(),
                ),
                id: RequestId::Null,
            }),
        }
    }

    async fn handle_call(&self, call: CallRequest) -> Response {
        let result = match call.method.as_str() {
            methods::INITIALIZE => self.handle_initialize(call.params).await,
            methods::AGENT_RUN => self.handle_agent_run(call.params).await,
            methods::AGENT_STEP => self.handle_agent_step(call.params).await,
            methods::AGENT_STATE => self.handle_agent_state().await,
            methods::AGENT_TOOLS => self.handle_agent_tools().await,
            methods::TOOL_EXECUTE => self.handle_tool_execute(call.params).await,
            methods::TOOL_LIST => self.handle_tool_list().await,
            methods::MEMORY_GET => self.handle_memory_get(call.params).await,
            methods::MEMORY_SET => self.handle_memory_set(call.params).await,
            methods::MEMORY_LIST => self.handle_memory_list(call.params).await,
            methods::PLAN_CREATE => self.handle_plan_create(call.params).await,
            methods::PLAN_EXECUTE => self.handle_plan_execute(call.params).await,
            methods::PLAN_STATUS => self.handle_plan_status().await,
            methods::UPDATE_CHECK => self.handle_update_check().await,
            methods::UPDATE_INSTALL => self.handle_update_install(call.params).await,
            methods::UPDATE_STATUS => self.handle_update_status().await,
            _ => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("Method not found: {}", call.method),
            )),
        };

        match result {
            Ok(value) => Response::Success(SuccessResponse {
                jsonrpc: "2.0".to_string(),
                result: value,
                id: call.id,
            }),
            Err(e) => Response::Error(ErrorResponse {
                jsonrpc: "2.0".to_string(),
                error: e,
                id: call.id,
            }),
        }
    }

    async fn handle_notification(&self, _notification: Notification) -> Result<()> {
        // Handle notifications (progress, logs, etc.)
        Ok(())
    }

    // Method handlers
    async fn handle_initialize(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let _params: InitializeParams = serde_json::from_value(params.unwrap_or_default())
            .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;

        Ok(serde_json::to_value(InitializeResult {
            server_info: ServerInfo {
                name: "nemotron-sdk".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            capabilities: ServerCapabilities {
                tools: Some(true),
                memory: Some(true),
                planning: Some(true),
                streaming: Some(false),
                updates: Some(true),
            },
        })?)
    }

    async fn handle_agent_run(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let goal = params
            .as_ref()
            .and_then(|v| v.get("goal"))
            .and_then(|g| g.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'goal' parameter".to_string(),
                )
            })?;

        let result = self
            .agent
            .run(goal)
            .await
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        Ok(result)
    }

    async fn handle_agent_step(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let tool = params
            .as_ref()
            .and_then(|v| v.get("tool"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'tool' parameter".to_string(),
                )
            })?;

        let args = params
            .as_ref()
            .and_then(|v| v.get("args").cloned())
            .unwrap_or(serde_json::Value::Null);

        let result = self
            .agent
            .run_step(tool, args)
            .await
            .map_err(|e| RpcError::new(ErrorCode::ToolExecutionFailed, e.to_string()))?;

        Ok(serde_json::to_value(result)?)
    }

    async fn handle_agent_state(&self) -> Result<Value, RpcError> {
        let state = self.agent.get_state().await;
        Ok(serde_json::to_value(state)?)
    }

    async fn handle_agent_tools(&self) -> Result<Value, RpcError> {
        let tools = self.agent.get_tools().await;
        Ok(serde_json::to_value(tools)?)
    }

    async fn handle_tool_execute(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let tool = params
            .as_ref()
            .and_then(|v| v.get("tool"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'tool' parameter".to_string(),
                )
            })?;

        let args = params
            .as_ref()
            .and_then(|v| v.get("args").cloned())
            .unwrap_or(serde_json::Value::Null);

        let result = self
            .tools
            .execute(tool, args)
            .await
            .map_err(|e| RpcError::new(ErrorCode::ToolExecutionFailed, e.to_string()))?;

        Ok(serde_json::to_value(result)?)
    }

    async fn handle_tool_list(&self) -> Result<Value, RpcError> {
        let tools = self.tools.list();
        Ok(serde_json::to_value(tools)?)
    }

    async fn handle_memory_get(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let key = params
            .as_ref()
            .and_then(|v| v.get("key"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'key' parameter".to_string(),
                )
            })?;

        let memory = self.agent.get_memory().await;
        let entry = memory
            .get_fact(key)
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        Ok(serde_json::to_value(entry)?)
    }

    async fn handle_memory_set(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let key = params
            .as_ref()
            .and_then(|v| v.get("key"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'key' parameter".to_string(),
                )
            })?;

        let value = params
            .as_ref()
            .and_then(|v| v.get("value"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'value' parameter".to_string(),
                )
            })?;

        let confidence = params
            .as_ref()
            .and_then(|v| v.get("confidence"))
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0) as f32;

        let source = params
            .as_ref()
            .and_then(|v| v.get("source"))
            .and_then(|v| v.as_str())
            .unwrap_or("ipc");

        self.agent
            .add_fact(key, value, confidence, source)
            .await
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        Ok(serde_json::json!({"success": true}))
    }

    async fn handle_memory_list(&self, _params: Option<Value>) -> Result<Value, RpcError> {
        let memory = self.agent.get_memory().await;
        let facts = memory
            .list_facts()
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        Ok(serde_json::to_value(facts)?)
    }

    async fn handle_plan_create(&self, params: Option<Value>) -> Result<Value, RpcError> {
        let goal = params
            .as_ref()
            .and_then(|v| v.get("goal"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "Missing 'goal' parameter".to_string(),
                )
            })?;

        let context = params
            .as_ref()
            .and_then(|v| v.get("context"))
            .and_then(|v| v.as_object())
            .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();

        let plan = self
            .agent
            .planner()
            .create_plan(goal, &context, &self.agent.tools())
            .await
            .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))?;

        Ok(serde_json::to_value(plan)?)
    }

    async fn handle_plan_execute(&self, _params: Option<Value>) -> Result<Value, RpcError> {
        // This would need a plan ID to execute a specific plan
        Err(RpcError::new(
            ErrorCode::InternalError,
            "Plan execution via IPC not yet implemented".to_string(),
        ))
    }

    async fn handle_plan_status(&self) -> Result<Value, RpcError> {
        let plan = self.agent.current_plan().await;
        Ok(serde_json::to_value(plan)?)
    }

    async fn handle_update_check(&self) -> Result<Value, RpcError> {
        // Would integrate with nemotron-update
        Ok(serde_json::json!({"update_available": false}))
    }

    async fn handle_update_install(&self, _params: Option<Value>) -> Result<Value, RpcError> {
        Err(RpcError::new(
            ErrorCode::InternalError,
            "Update install via IPC not yet implemented".to_string(),
        ))
    }

    async fn handle_update_status(&self) -> Result<Value, RpcError> {
        Ok(serde_json::json!({"status": "idle"}))
    }
}
