//! Core error types

use thiserror::Error;

#[derive(Error, Debug)]
pub enum CoreError {
    #[error("Tool error: {0}")]
    Tool(#[from] ToolError),

    #[error("Memory error: {0}")]
    Memory(#[from] MemoryError),

    #[error("Planning error: {0}")]
    Planning(#[from] PlanningError),

    #[error("Agent error: {0}")]
    Agent(String),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Configuration error: {0}")]
    Config(String),
}

#[derive(Error, Debug)]
pub enum ToolError {
    #[error("Tool not found: {0}")]
    NotFound(String),

    #[error("Tool execution failed: {0}")]
    ExecutionFailed(String),

    #[error("Invalid arguments: {0}")]
    InvalidArgs(String),

    #[error("Timeout: {0}")]
    Timeout(String),
}

#[derive(Error, Debug)]
pub enum MemoryError {
    #[error("Storage error: {0}")]
    Storage(String),

    #[error("Entry not found: {0}")]
    NotFound(String),

    #[error("Serialization error: {0}")]
    Serialization(String),
}

#[derive(Error, Debug)]
pub enum PlanningError {
    #[error("Planner unavailable")]
    Unavailable,

    #[error("Planner unavailable: {0}")]
    UnavailableWith(String),

    #[error("Invalid plan: {0}")]
    InvalidPlan(String),

    #[error("Step failed: {0}")]
    StepFailed(String),
}

pub type CoreResult<T> = Result<T, CoreError>;

impl From<&str> for CoreError {
    fn from(s: &str) -> Self {
        CoreError::Agent(s.to_string())
    }
}

impl From<&str> for ToolError {
    fn from(s: &str) -> Self {
        ToolError::ExecutionFailed(s.to_string())
    }
}

impl From<&str> for MemoryError {
    fn from(s: &str) -> Self {
        MemoryError::Storage(s.to_string())
    }
}

impl From<&str> for PlanningError {
    fn from(s: &str) -> Self {
        PlanningError::InvalidPlan(s.to_string())
    }
}
