//! Planning system - plan creation, execution, and monitoring

use crate::error::{CoreResult, PlanningError};
use crate::tool::{ToolRegistry, ToolResult};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Plan configuration
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PlanningConfig {
    pub max_steps: usize,
    pub max_retries: usize,
    pub timeout_secs: u64,
}

impl Default for PlanningConfig {
    fn default() -> Self {
        Self {
            max_steps: 50,
            max_retries: 3,
            timeout_secs: 300,
        }
    }
}

/// A single step in a plan
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PlanStep {
    pub id: String,
    pub tool: String,
    pub args: serde_json::Value,
    pub description: String,
    pub depends_on: Vec<String>,
    pub retry_count: usize,
    pub status: StepStatus,
    pub result: Option<ToolResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Skipped,
}

/// Full plan with multiple steps
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Plan {
    pub id: String,
    pub goal: String,
    pub steps: Vec<PlanStep>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub status: PlanStatus,
    pub context: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Created,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl Plan {
    pub fn new(goal: String) -> Self {
        Self {
            id: Uuid::now_v7().to_string(),
            goal,
            steps: Vec::new(),
            created_at: chrono::Utc::now(),
            status: PlanStatus::Created,
            context: HashMap::new(),
        }
    }

    pub fn add_step(
        &mut self,
        tool: String,
        args: serde_json::Value,
        description: String,
        depends_on: Vec<String>,
    ) -> String {
        let id = Uuid::now_v7().to_string();
        self.steps.push(PlanStep {
            id: id.clone(),
            tool,
            args,
            description,
            depends_on,
            retry_count: 0,
            status: StepStatus::Pending,
            result: None,
        });
        id
    }

    pub fn get_ready_steps(&self) -> Vec<&PlanStep> {
        let completed: std::collections::HashSet<_> = self
            .steps
            .iter()
            .filter(|s| s.status == StepStatus::Completed)
            .map(|s| s.id.clone())
            .collect();

        self.steps
            .iter()
            .filter(|s| {
                s.status == StepStatus::Pending
                    && s.depends_on.iter().all(|d| completed.contains(d))
            })
            .collect()
    }

    pub fn get_step_mut(&mut self, id: &str) -> Option<&mut PlanStep> {
        self.steps.iter_mut().find(|s| s.id == id)
    }

    pub fn is_complete(&self) -> bool {
        self.steps
            .iter()
            .all(|s| s.status == StepStatus::Completed || s.status == StepStatus::Skipped)
    }

    pub fn has_failed(&self) -> bool {
        self.steps.iter().any(|s| s.status == StepStatus::Failed)
    }
}

/// Planner trait for generating plans
#[async_trait::async_trait]
pub trait Planner: Send + Sync {
    async fn create_plan(
        &self,
        goal: &str,
        context: &HashMap<String, serde_json::Value>,
        tools: &ToolRegistry,
    ) -> CoreResult<Plan>;
    async fn refine_plan(&self, plan: &mut Plan, tools: &ToolRegistry) -> CoreResult<()>;
}

// ---------------------------------------------------------------------------
// LLM planner
// ---------------------------------------------------------------------------

const PLANNER_SYSTEM_PROMPT: &str = "You are the planning component of an autonomous agent SDK. \
You break a goal into the smallest number of concrete tool calls that achieve it. \
Reply with a single JSON object and nothing else.";

/// One step as returned by the model.
#[derive(Debug, Clone, Deserialize)]
struct LlmStepSpec {
    tool: String,
    #[serde(default)]
    args: serde_json::Value,
    #[serde(default)]
    description: String,
    /// Indices (into this same array) of steps that must run before this one.
    #[serde(default)]
    depends_on: Vec<usize>,
}

#[derive(Debug, Deserialize)]
struct LlmPlanResponse {
    #[serde(default)]
    steps: Vec<LlmStepSpec>,
}

/// Planner backed by any OpenAI-compatible `/chat/completions` endpoint
/// (NVIDIA API, OpenAI, Ollama, vLLM, llama.cpp server, ...).
pub struct LlmPlanner {
    client: reqwest::Client,
    api_endpoint: String,
    api_key: String,
    model: String,
    max_steps: usize,
}

impl LlmPlanner {
    pub fn new(api_endpoint: String, api_key: String, model: String) -> Self {
        Self::with_limits(api_endpoint, api_key, model, PlanningConfig::default())
    }

    pub fn with_limits(
        api_endpoint: String,
        api_key: String,
        model: String,
        config: PlanningConfig,
    ) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs.max(1)))
            .build()
            .unwrap_or_default();

        Self {
            client,
            api_endpoint,
            api_key,
            model,
            max_steps: config.max_steps.max(1),
        }
    }

    fn completions_url(&self) -> String {
        let base = self.api_endpoint.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    fn build_prompt(
        &self,
        goal: &str,
        tools: &ToolRegistry,
        context: &HashMap<String, serde_json::Value>,
    ) -> String {
        let tool_specs = tools.list();
        let tools_json = serde_json::to_string_pretty(&tool_specs).unwrap_or_default();
        let context_json = serde_json::to_string_pretty(context).unwrap_or_default();

        format!(
            r#"Create a step-by-step plan to achieve the goal.

GOAL:
{goal}

AVAILABLE TOOLS (name, description, JSON-Schema parameters):
{tools_json}

CONTEXT:
{context_json}

Rules:
- Only use tools from the list above.
- "args" must be a JSON object matching that tool's parameters.
- "depends_on" is a list of 0-based indices of earlier steps that must complete first.
- Use at most {max_steps} steps. Prefer fewer steps. Do not invent step ids.

Reply with exactly this JSON shape:
{{"steps":[{{"tool":"shell","args":{{"command":"echo","args":["hi"]}},"description":"say hi","depends_on":[]}}]}}"#,
            goal = goal,
            tools_json = tools_json,
            context_json = context_json,
            max_steps = self.max_steps,
        )
    }

    /// Send a prompt to the model and return its text answer.
    async fn complete(&self, prompt: &str) -> CoreResult<String> {
        let body = serde_json::json!({
            "model": self.model,
            "temperature": 0.1,
            "stream": false,
            "messages": [
                {"role": "system", "content": PLANNER_SYSTEM_PROMPT},
                {"role": "user", "content": prompt},
            ],
        });

        let mut request = self.client.post(self.completions_url()).json(&body);
        if !self.api_key.is_empty() {
            request = request.bearer_auth(&self.api_key);
        }

        let response = request
            .send()
            .await
            .map_err(|e| PlanningError::UnavailableWith(e.to_string()))?;

        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| PlanningError::UnavailableWith(e.to_string()))?;

        if !status.is_success() {
            return Err(PlanningError::UnavailableWith(format!("HTTP {status}: {text}")).into());
        }

        let value: serde_json::Value = serde_json::from_str(&text)?;
        extract_message_content(&value).ok_or_else(|| {
            PlanningError::UnavailableWith("response had no assistant content".to_string()).into()
        })
    }

    fn plan_from_response(
        &self,
        goal: &str,
        raw: &str,
        context: &HashMap<String, serde_json::Value>,
        tools: &ToolRegistry,
    ) -> CoreResult<Plan> {
        let json = extract_json_object(raw).ok_or_else(|| {
            PlanningError::InvalidPlan("model reply contained no JSON object".to_string())
        })?;
        let parsed: LlmPlanResponse = serde_json::from_str(&json)
            .map_err(|e| PlanningError::InvalidPlan(format!("invalid plan JSON: {e}")))?;

        if parsed.steps.is_empty() {
            return Err(
                PlanningError::InvalidPlan("model returned an empty plan".to_string()).into(),
            );
        }

        let mut plan = Plan::new(goal.to_string());
        plan.context = context.clone();

        let mut ids: Vec<Option<String>> = Vec::with_capacity(parsed.steps.len());
        for (index, spec) in parsed.steps.iter().take(self.max_steps).enumerate() {
            if tools.get(&spec.tool).is_none() {
                ids.push(None);
                tracing::warn!(tool = %spec.tool, "planner produced unknown tool; step skipped");
                continue;
            }

            let depends_on = spec
                .depends_on
                .iter()
                .filter(|d| **d < index)
                .filter_map(|d| ids.get(*d).cloned().flatten())
                .collect::<Vec<_>>();

            let description = if spec.description.is_empty() {
                format!("{} step {}", spec.tool, index + 1)
            } else {
                spec.description.clone()
            };

            let id = plan.add_step(
                spec.tool.clone(),
                spec.args.clone(),
                description,
                depends_on,
            );
            ids.push(Some(id));
        }

        if plan.steps.is_empty() {
            return Err(PlanningError::InvalidPlan(
                "plan contained no steps using an available tool".to_string(),
            )
            .into());
        }

        Ok(plan)
    }
}

#[async_trait::async_trait]
impl Planner for LlmPlanner {
    async fn create_plan(
        &self,
        goal: &str,
        context: &HashMap<String, serde_json::Value>,
        tools: &ToolRegistry,
    ) -> CoreResult<Plan> {
        let prompt = self.build_prompt(goal, tools, context);
        let first = self.complete(&prompt).await;

        let raw = match first {
            Ok(raw) => raw,
            // A transport-level failure is not worth retrying with a repair prompt.
            Err(e) => return Err(e),
        };

        match self.plan_from_response(goal, &raw, context, tools) {
            Ok(plan) => Ok(plan),
            Err(first_error) => {
                tracing::warn!(%first_error, "planner reply was invalid; retrying with a repair prompt");
                let repair = format!(
                    "{prompt}\n\nYour previous reply was rejected: {error}\nReply again with JSON only.",
                    error = first_error
                );
                let raw = self.complete(&repair).await?;
                self.plan_from_response(goal, &raw, context, tools)
            }
        }
    }

    /// Re-plan the steps that have not completed yet.
    async fn refine_plan(&self, plan: &mut Plan, tools: &ToolRegistry) -> CoreResult<()> {
        if plan.is_complete() {
            return Ok(());
        }

        let finished: Vec<String> = plan
            .steps
            .iter()
            .filter(|s| matches!(s.status, StepStatus::Completed | StepStatus::Skipped))
            .map(|s| format!("- {}: {}", s.tool, s.description))
            .collect();

        let mut context = plan.context.clone();
        context.insert(
            "completed_steps".to_string(),
            serde_json::Value::String(finished.join("\n")),
        );

        let goal = format!(
            "{}\n\nAlready completed:\n{}",
            plan.goal,
            if finished.is_empty() {
                "(none)".to_string()
            } else {
                finished.join("\n")
            }
        );

        let replanned = self.create_plan(&goal, &context, tools).await?;

        let mut replaced = 0usize;
        for new_step in replanned.steps {
            if let Some(slot) = plan
                .steps
                .iter_mut()
                .find(|s| matches!(s.status, StepStatus::Pending | StepStatus::Failed))
            {
                let id = slot.id.clone();
                *slot = PlanStep { id, ..new_step };
                replaced += 1;
            } else {
                plan.steps.push(new_step);
            }
        }

        if replaced == 0
            && plan
                .steps
                .iter()
                .all(|s| !matches!(s.status, StepStatus::Pending))
        {
            return Err(PlanningError::InvalidPlan("nothing left to refine".to_string()).into());
        }

        Ok(())
    }
}

/// Deterministic planner used when no LLM endpoint is configured.
///
/// It accepts a literal single-step goal such as
/// `{"tool":"shell","args":{"command":"ls","args":["-la"]}}` and otherwise
/// reports that an LLM must be configured, instead of silently faking work.
pub struct DirectPlanner;

#[async_trait::async_trait]
impl Planner for DirectPlanner {
    async fn create_plan(
        &self,
        goal: &str,
        context: &HashMap<String, serde_json::Value>,
        tools: &ToolRegistry,
    ) -> CoreResult<Plan> {
        let json = extract_json_object(goal).ok_or_else(|| {
            PlanningError::UnavailableWith(
                "no LLM configured: set [llm] endpoint and model in nemotron.toml, \
             or pass a single-step goal as JSON {\"tool\":..,\"args\":{..}}"
                    .to_string(),
            )
        })?;

        let spec: LlmStepSpec = serde_json::from_str(&json)
            .map_err(|e| PlanningError::InvalidPlan(format!("invalid goal JSON: {e}")))?;

        if tools.get(&spec.tool).is_none() {
            return Err(PlanningError::InvalidPlan(format!("unknown tool: {}", spec.tool)).into());
        }

        let description = if spec.description.is_empty() {
            format!("{} step", spec.tool)
        } else {
            spec.description
        };

        let mut plan = Plan::new(goal.to_string());
        plan.context = context.clone();
        plan.add_step(spec.tool, spec.args, description, Vec::new());
        Ok(plan)
    }

    async fn refine_plan(&self, _plan: &mut Plan, _tools: &ToolRegistry) -> CoreResult<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Response helpers
// ---------------------------------------------------------------------------

/// Pull the assistant text out of an OpenAI-compatible chat completion response.
pub fn extract_message_content(value: &serde_json::Value) -> Option<String> {
    // OpenAI / NVIDIA / Ollama chat shape
    if let Some(content) = value
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
    {
        return Some(content.to_string());
    }

    // Ollama /generate shape
    if let Some(content) = value.get("response").and_then(|c| c.as_str()) {
        return Some(content.to_string());
    }

    None
}

/// Find the outermost JSON object in a model reply, tolerating ``` fences and
/// leading prose.
pub fn extract_json_object(raw: &str) -> Option<String> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end <= start {
        return None;
    }
    Some(raw[start..=end].to_string())
}

// ---------------------------------------------------------------------------
// Plan executor
// ---------------------------------------------------------------------------

/// Plan executor
pub struct PlanExecutor {
    config: PlanningConfig,
    tools: Arc<ToolRegistry>,
}

impl PlanExecutor {
    pub fn new(config: PlanningConfig, tools: Arc<ToolRegistry>) -> Self {
        Self { config, tools }
    }

    pub async fn execute(&self, plan: &mut Plan) -> CoreResult<()> {
        plan.status = PlanStatus::Running;

        let max_iterations = self.config.max_steps;
        let mut iterations = 0;

        while !plan.is_complete() && !plan.has_failed() && iterations < max_iterations {
            // Get ready step IDs first (to avoid borrow checker issues)
            let ready_ids: Vec<String> = plan
                .get_ready_steps()
                .iter()
                .map(|s| s.id.clone())
                .collect();

            if ready_ids.is_empty() {
                // Check for deadlock
                let pending: Vec<_> = plan
                    .steps
                    .iter()
                    .filter(|s| s.status == StepStatus::Pending)
                    .collect();
                if !pending.is_empty() {
                    return Err(PlanningError::InvalidPlan(
                        "Circular dependency or deadlock detected".to_string(),
                    )
                    .into());
                }
                break;
            }

            // Execute ready steps
            for step_id in ready_ids {
                if let Some(step_mut) = plan.get_step_mut(&step_id) {
                    step_mut.status = StepStatus::Running;
                }

                let result = self.execute_step(plan, &step_id).await;

                if let Some(step_mut) = plan.get_step_mut(&step_id) {
                    match result {
                        Ok(r) => {
                            step_mut.status = StepStatus::Completed;
                            step_mut.result = Some(r);
                        }
                        Err(e) => {
                            step_mut.retry_count += 1;
                            if step_mut.retry_count >= self.config.max_retries {
                                step_mut.status = StepStatus::Failed;
                                step_mut.result = Some(ToolResult::error(e.to_string()));
                            } else {
                                step_mut.status = StepStatus::Pending; // Retry
                            }
                        }
                    }
                }
            }

            iterations += 1;
        }

        if plan.has_failed() {
            plan.status = PlanStatus::Failed;
            Err(PlanningError::StepFailed("Plan has failed steps".to_string()).into())
        } else if plan.is_complete() {
            plan.status = PlanStatus::Completed;
            Ok(())
        } else {
            plan.status = PlanStatus::Failed;
            Err(PlanningError::InvalidPlan("Max iterations exceeded".to_string()).into())
        }
    }

    async fn execute_step(&self, plan: &Plan, step_id: &str) -> CoreResult<ToolResult> {
        let step = plan
            .steps
            .iter()
            .find(|s| s.id == step_id)
            .ok_or_else(|| PlanningError::InvalidPlan("Step not found".to_string()))?;

        // Substitute context variables in args
        let args = self.substitute_context(&step.args, &plan.context)?;
        let tool = step.tool.clone();

        let timeout = Duration::from_secs(self.config.timeout_secs.max(1));
        match tokio::time::timeout(timeout, self.tools.execute(&tool, args)).await {
            Ok(result) => result,
            Err(_) => Err(crate::error::ToolError::Timeout(format!(
                "tool '{tool}' exceeded {}s",
                timeout.as_secs()
            ))
            .into()),
        }
    }

    fn substitute_context(
        &self,
        value: &serde_json::Value,
        context: &HashMap<String, serde_json::Value>,
    ) -> CoreResult<serde_json::Value> {
        match value {
            serde_json::Value::String(s) => {
                // Simple {{key}} substitution
                let mut result = s.clone();
                for (k, v) in context {
                    let placeholder = format!("{{{{{}}}}}", k);
                    if result.contains(&placeholder) {
                        result = result.replace(&placeholder, &v.to_string());
                    }
                }
                Ok(serde_json::Value::String(result))
            }
            serde_json::Value::Object(obj) => {
                let mut new_obj = serde_json::Map::new();
                for (k, v) in obj {
                    new_obj.insert(k.clone(), self.substitute_context(v, context)?);
                }
                Ok(serde_json::Value::Object(new_obj))
            }
            serde_json::Value::Array(arr) => {
                let new_arr: CoreResult<Vec<_>> = arr
                    .iter()
                    .map(|v| self.substitute_context(v, context))
                    .collect();
                Ok(serde_json::Value::Array(new_arr?))
            }
            other => Ok(other.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::default_registry;

    #[test]
    fn extracts_json_from_fenced_reply() {
        let raw = "Sure! Here is the plan:\n```json\n{\"steps\": [{\"tool\": \"shell\"}]}\n```\n";
        let json = extract_json_object(raw).expect("json");
        assert_eq!(json, "{\"steps\": [{\"tool\": \"shell\"}]}");
        assert!(extract_json_object("no json here").is_none());
    }

    #[test]
    fn reads_openai_and_ollama_shapes() {
        let openai = serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "{\"steps\":[]}"}}]
        });
        assert_eq!(
            extract_message_content(&openai).as_deref(),
            Some("{\"steps\":[]}")
        );

        let ollama = serde_json::json!({"response": "hi"});
        assert_eq!(extract_message_content(&ollama).as_deref(), Some("hi"));

        assert!(extract_message_content(&serde_json::json!({})).is_none());
    }

    #[test]
    fn parses_plan_and_maps_dependencies() {
        let planner = LlmPlanner::with_limits(
            "http://localhost:1/v1".into(),
            String::new(),
            "test".into(),
            PlanningConfig::default(),
        );
        let tools = default_registry();
        let raw = r#"{"steps":[
            {"tool":"shell","args":{"command":"echo","args":["a"]},"description":"first"},
            {"tool":"shell","args":{"command":"echo","args":["b"]},"description":"second","depends_on":[0]},
            {"tool":"nope","args":{}},
            {"tool":"read_file","args":{"path":"/etc/hostname"},"depends_on":[0,2,9]}
        ]}"#;

        let plan = planner
            .plan_from_response("test goal", raw, &HashMap::new(), &tools)
            .expect("plan");

        assert_eq!(plan.steps.len(), 3, "unknown tool step must be dropped");
        assert_eq!(plan.steps[0].depends_on.len(), 0);
        assert_eq!(plan.steps[1].depends_on, vec![plan.steps[0].id.clone()]);
        // index 2 was skipped, index 9 is out of range
        assert_eq!(plan.steps[2].depends_on, vec![plan.steps[0].id.clone()]);
        assert_eq!(plan.goal, "test goal");
    }

    #[test]
    fn rejects_plan_without_usable_steps() {
        let planner = LlmPlanner::with_limits(
            "http://x/v1".into(),
            String::new(),
            "m".into(),
            PlanningConfig::default(),
        );
        let tools = default_registry();
        let err = planner
            .plan_from_response(
                "g",
                r#"{"steps":[{"tool":"ghost"}]}"#,
                &HashMap::new(),
                &tools,
            )
            .unwrap_err();
        assert!(err.to_string().contains("no steps"));
    }

    #[test]
    fn respects_max_steps() {
        let planner = LlmPlanner::with_limits(
            "http://x/v1".into(),
            String::new(),
            "m".into(),
            PlanningConfig {
                max_steps: 2,
                ..Default::default()
            },
        );
        let steps: Vec<_> = (0..5)
            .map(|_| serde_json::json!({"tool":"shell","args":{"command":"true"}}))
            .collect();
        let raw = serde_json::json!({"steps": steps}).to_string();
        let plan = planner
            .plan_from_response("g", &raw, &HashMap::new(), &default_registry())
            .unwrap();
        assert_eq!(plan.steps.len(), 2);
    }

    #[tokio::test]
    async fn direct_planner_accepts_single_step_json() {
        let tools = default_registry();
        let goal = r#"{"tool":"shell","args":{"command":"echo","args":["hi"]}}"#;
        let plan = DirectPlanner
            .create_plan(goal, &HashMap::new(), &tools)
            .await
            .expect("plan");
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].tool, "shell");
    }

    #[tokio::test]
    async fn direct_planner_explains_missing_llm() {
        let err = DirectPlanner
            .create_plan("do something vague", &HashMap::new(), &default_registry())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("no LLM configured"));
    }

    #[tokio::test]
    async fn executor_enforces_timeout() {
        let mut tools = ToolRegistry::new();
        struct Slow;
        #[async_trait::async_trait]
        impl crate::tool::Tool for Slow {
            fn spec(&self) -> crate::tool::ToolSpec {
                crate::tool::ToolSpec {
                    name: "slow".into(),
                    description: "sleeps".into(),
                    parameters: serde_json::json!({"type": "object"}),
                    returns: None,
                    tags: vec![],
                    platform: None,
                }
            }
            async fn execute(&self, _args: serde_json::Value) -> CoreResult<ToolResult> {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(ToolResult::success(serde_json::Value::Null))
            }
        }
        tools.register(Arc::new(Slow));

        let executor = PlanExecutor::new(
            PlanningConfig {
                timeout_secs: 1,
                max_retries: 1,
                ..Default::default()
            },
            Arc::new(tools),
        );

        let mut plan = Plan::new("slow goal".into());
        plan.add_step("slow".into(), serde_json::json!({}), "slow".into(), vec![]);

        let err = executor.execute(&mut plan).await.unwrap_err();
        assert!(
            err.to_string().contains("failed")
                || err.to_string().contains("Timeout")
                || err.to_string().contains("failed steps")
        );
    }
}
