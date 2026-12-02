//! Tool system - registry, specifications, and execution

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::error::{CoreResult, ToolError};

/// Tool specification for LLM function calling
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value, // JSON Schema
    pub returns: Option<serde_json::Value>,
    pub tags: Vec<String>,
    pub platform: Option<Vec<String>>, // e.g., ["android", "linux"]
}

/// Tool execution result
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ToolResult {
    pub success: bool,
    pub output: serde_json::Value,
    pub error: Option<String>,
    pub duration_ms: u64,
}

impl ToolResult {
    pub fn success(output: serde_json::Value) -> Self {
        Self {
            success: true,
            output,
            error: None,
            duration_ms: 0,
        }
    }

    pub fn error(error: String) -> Self {
        Self {
            success: false,
            output: serde_json::Value::Null,
            error: Some(error),
            duration_ms: 0,
        }
    }
}

/// Trait for implementing tools
#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    async fn execute(&self, args: serde_json::Value) -> CoreResult<ToolResult>;
}

/// Tool registry for managing available tools
#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        let name = tool.spec().name.clone();
        self.tools.insert(name, tool);
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.get(name)
    }

    pub fn list(&self) -> Vec<ToolSpec> {
        self.tools.values().map(|t| t.spec()).collect()
    }

    pub fn list_for_platform(&self, platform: &str) -> Vec<ToolSpec> {
        self.tools
            .values()
            .filter(|t| {
                t.spec()
                    .platform
                    .as_ref()
                    .map(|p| p.contains(&platform.to_string()))
                    .unwrap_or(true)
            })
            .map(|t| t.spec())
            .collect()
    }

    pub async fn execute(&self, name: &str, args: serde_json::Value) -> CoreResult<ToolResult> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| ToolError::NotFound(name.to_string()))?;

        let start = std::time::Instant::now();
        let mut result = tool.execute(args).await?;
        result.duration_ms = start.elapsed().as_millis() as u64;
        Ok(result)
    }
}

/// Built-in tool: Execute shell command
pub struct ShellTool {
    timeout: Duration,
}

impl ShellTool {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

#[async_trait]
impl Tool for ShellTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell".to_string(),
            description: "Execute a shell command".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "Command to execute"},
                    "args": {"type": "array", "items": {"type": "string"}, "description": "Arguments"},
                    "cwd": {"type": "string", "description": "Working directory"},
                    "timeout_ms": {"type": "number", "description": "Timeout in milliseconds"}
                },
                "required": ["command"]
            }),
            returns: Some(serde_json::json!({
                "type": "object",
                "properties": {
                    "stdout": {"type": "string"},
                    "stderr": {"type": "string"},
                    "exit_code": {"type": "number"}
                }
            })),
            tags: vec!["system".to_string(), "shell".to_string()],
            platform: Some(vec![
                "linux".to_string(),
                "macos".to_string(),
                "android".to_string(),
            ]),
        }
    }

    async fn execute(&self, args: serde_json::Value) -> CoreResult<ToolResult> {
        let command = args
            .get("command")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArgs("Missing 'command'".to_string()))?;

        let args_vec: Vec<String> = args
            .get("args")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let cwd = args
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(std::path::PathBuf::from);

        let timeout = args
            .get("timeout_ms")
            .and_then(|v| v.as_u64())
            .map(Duration::from_millis)
            .unwrap_or(self.timeout);

        let mut cmd = tokio::process::Command::new(command);
        cmd.args(&args_vec);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }

        let output = tokio::time::timeout(timeout, cmd.output())
            .await
            .map_err(|_| ToolError::Timeout("Command timed out".to_string()))?
            .map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;

        Ok(ToolResult::success(serde_json::json!({
            "stdout": String::from_utf8_lossy(&output.stdout),
            "stderr": String::from_utf8_lossy(&output.stderr),
            "exit_code": output.status.code().unwrap_or(-1)
        })))
    }
}

/// Built-in tool: Read file
pub struct ReadFileTool;

#[async_trait]
impl Tool for ReadFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_file".to_string(),
            description: "Read a file from the filesystem".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path"},
                    "offset": {"type": "number", "description": "Line offset"},
                    "limit": {"type": "number", "description": "Max lines to read"}
                },
                "required": ["path"]
            }),
            returns: Some(serde_json::json!({
                "type": "object",
                "properties": {
                    "content": {"type": "string"},
                    "lines": {"type": "number"}
                }
            })),
            tags: vec!["filesystem".to_string(), "read".to_string()],
            platform: None,
        }
    }

    async fn execute(&self, args: serde_json::Value) -> CoreResult<ToolResult> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArgs("Missing 'path'".to_string()))?;

        let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize);

        let content = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;

        let lines: Vec<&str> = content.lines().collect();
        let start = offset.min(lines.len());
        let end = limit
            .map(|l| (start + l).min(lines.len()))
            .unwrap_or(lines.len());
        let selected = lines[start..end].join("\n");

        Ok(ToolResult::success(serde_json::json!({
            "content": selected,
            "lines": end - start
        })))
    }
}

/// Built-in tool: Write file
pub struct WriteFileTool;

#[async_trait]
impl Tool for WriteFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write_file".to_string(),
            description: "Write content to a file".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path"},
                    "content": {"type": "string", "description": "Content to write"},
                    "create_dirs": {"type": "boolean", "description": "Create parent directories"}
                },
                "required": ["path", "content"]
            }),
            returns: Some(serde_json::json!({
                "type": "object",
                "properties": {
                    "bytes_written": {"type": "number"}
                }
            })),
            tags: vec!["filesystem".to_string(), "write".to_string()],
            platform: None,
        }
    }

    async fn execute(&self, args: serde_json::Value) -> CoreResult<ToolResult> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArgs("Missing 'path'".to_string()))?;

        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArgs("Missing 'content'".to_string()))?;

        let create_dirs = args
            .get("create_dirs")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if create_dirs && let Some(parent) = std::path::Path::new(path).parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;
        }

        let bytes = content.len();
        tokio::fs::write(path, content)
            .await
            .map_err(|e| ToolError::ExecutionFailed(e.to_string()))?;

        Ok(ToolResult::success(serde_json::json!({
            "bytes_written": bytes
        })))
    }
}

/// Create default tool registry with built-in tools
pub fn default_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Arc::new(ShellTool::new(Duration::from_secs(30))));
    registry.register(Arc::new(ReadFileTool));
    registry.register(Arc::new(WriteFileTool));
    registry
}
