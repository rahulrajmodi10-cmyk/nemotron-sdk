//! Agent - Main agent runtime combining tools, memory, and planning

use crate::error::CoreResult;
use crate::memory::{Memory, MemoryConfig, MemoryEntry};
use crate::planning::{DirectPlanner, LlmPlanner, Plan, PlanExecutor, Planner, PlanningConfig};
use crate::tool::{ToolRegistry, ToolResult, default_registry};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Agent configuration
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AgentConfig {
    pub name: String,
    pub memory: MemoryConfig,
    pub planning: PlanningConfig,
    pub llm_endpoint: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub system_prompt: Option<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            name: "nemotron-agent".to_string(),
            memory: MemoryConfig::default(),
            planning: PlanningConfig::default(),
            llm_endpoint: None,
            llm_api_key: None,
            llm_model: None,
            system_prompt: None,
        }
    }
}

/// Agent state
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Planning,
    Executing,
    WaitingForInput,
    Error(String),
}

/// Main agent struct
pub struct Agent {
    config: AgentConfig,
    state: Arc<RwLock<AgentState>>,
    memory: Arc<Memory>,
    tools: Arc<ToolRegistry>,
    planner: Arc<dyn Planner>,
    executor: Arc<PlanExecutor>,
    current_plan: Arc<RwLock<Option<Plan>>>,
    context: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

impl Agent {
    pub fn new(config: AgentConfig) -> CoreResult<Self> {
        let memory = Arc::new(Memory::new(config.memory.clone())?);
        let tools = Arc::new(default_registry());

        // An endpoint + model is enough; local servers (Ollama, vLLM, ...)
        // usually do not need an API key.
        let planner: Arc<dyn Planner> = match (&config.llm_endpoint, &config.llm_model) {
            (Some(endpoint), Some(model)) => Arc::new(LlmPlanner::with_limits(
                endpoint.clone(),
                config.llm_api_key.clone().unwrap_or_default(),
                model.clone(),
                config.planning.clone(),
            )),
            _ => Arc::new(DirectPlanner),
        };

        let executor = Arc::new(PlanExecutor::new(config.planning.clone(), tools.clone()));

        Ok(Self {
            config,
            state: Arc::new(RwLock::new(AgentState::Idle)),
            memory,
            tools,
            planner,
            executor,
            current_plan: Arc::new(RwLock::new(None)),
            context: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    pub async fn run(&self, goal: &str) -> CoreResult<serde_json::Value> {
        *self.state.write().await = AgentState::Planning;

        // Load relevant context from memory
        let context = self.build_context().await?;

        // Create plan
        let mut plan = self
            .planner
            .create_plan(goal, &context, &self.tools)
            .await?;
        *self.current_plan.write().await = Some(plan.clone());

        // Execute plan
        *self.state.write().await = AgentState::Executing;
        let result = self.executor.execute(&mut plan).await;

        // Store result in memory
        let plan_id = plan.id.clone();
        self.memory.store_task(MemoryEntry::Task {
            id: plan_id,
            description: goal.to_string(),
            status: format!("{:?}", plan.status),
            result: Some(serde_json::to_value(&plan)?),
        })?;

        *self.state.write().await = AgentState::Idle;
        // Keep the plan around on success so callers can inspect it, but expose
        // it through `current_plan()`; on failure it stays for diagnostics.
        *self.current_plan.write().await = Some(plan.clone());

        result.map(|_| serde_json::to_value(&plan).unwrap_or_default())
    }

    /// Effective agent configuration.
    pub fn config(&self) -> &AgentConfig {
        &self.config
    }

    /// Get planner reference
    pub fn planner(&self) -> Arc<dyn Planner> {
        self.planner.clone()
    }

    /// Get current plan
    pub async fn current_plan(&self) -> Option<Plan> {
        self.current_plan.read().await.clone()
    }

    /// Get memory reference
    pub fn memory(&self) -> Arc<Memory> {
        self.memory.clone()
    }

    /// Get tools reference
    pub fn tools(&self) -> Arc<ToolRegistry> {
        self.tools.clone()
    }

    pub async fn run_step(&self, tool: &str, args: serde_json::Value) -> CoreResult<ToolResult> {
        let result = self.tools.execute(tool, args).await?;
        Ok(result)
    }

    pub async fn get_state(&self) -> AgentState {
        self.state.read().await.clone()
    }

    pub async fn get_tools(&self) -> Vec<crate::tool::ToolSpec> {
        self.tools.list()
    }

    pub async fn get_memory(&self) -> Arc<Memory> {
        self.memory.clone()
    }

    pub async fn set_context(&self, key: String, value: serde_json::Value) {
        self.context.write().await.insert(key, value);
    }

    pub async fn get_context(&self, key: &str) -> Option<serde_json::Value> {
        self.context.read().await.get(key).cloned()
    }

    async fn build_context(&self) -> CoreResult<HashMap<String, serde_json::Value>> {
        let mut ctx = self.context.read().await.clone();

        // Add recent conversations
        let conversations = self.memory.get_recent_conversations(10)?;
        ctx.insert(
            "recent_conversations".to_string(),
            serde_json::to_value(conversations)?,
        );

        // Add known facts
        let facts = self.memory.list_facts()?;
        ctx.insert("facts".to_string(), serde_json::to_value(facts)?);

        // Add skills
        let skills = self.memory.list_skills()?;
        ctx.insert("skills".to_string(), serde_json::to_value(skills)?);

        Ok(ctx)
    }

    pub async fn add_fact(
        &self,
        key: &str,
        value: &str,
        confidence: f32,
        source: &str,
    ) -> CoreResult<()> {
        self.memory.store_fact(key, value, confidence, source)
    }

    pub async fn learn_skill(
        &self,
        name: &str,
        description: &str,
        code: &str,
        language: &str,
    ) -> CoreResult<()> {
        self.memory.store_skill(name, description, code, language)
    }

    pub async fn add_observation(&self, sensor: &str, data: serde_json::Value) -> CoreResult<()> {
        self.memory.add_observation(sensor, data)
    }
}
