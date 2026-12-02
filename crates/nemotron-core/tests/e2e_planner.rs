//! End-to-end test: real HTTP planner call -> plan -> executor -> tools.
//!
//! A tiny in-process HTTP/1.1 server mimics an OpenAI-compatible
//! `/chat/completions` endpoint, so no network or API key is needed.

use nemotron_core::{
    Config, LlmPlanner,
    planning::{PlanExecutor, Planner},
    tool::default_registry,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const PLAN_JSON: &str = r#"{"steps":[
    {"tool":"shell","args":{"command":"sh","args":["-c","echo e2e-ok > {OUT}"]},"description":"write","depends_on":[]},
    {"tool":"read_file","args":{"path":"{OUT}"},"description":"read","depends_on":[0]}
]}"#;

/// Spawn a one-shot OpenAI-compatible server. Returns the base URL.
async fn spawn_fake_llm(plan: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    tokio::spawn(async move {
        // Serve a single request, then stop.
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];

            // Read headers.
            loop {
                let n = socket.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }

            let headers = String::from_utf8_lossy(&buf).to_string();
            let content_length: usize = headers
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().ok())
                        .flatten()
                })
                .unwrap_or(0);

            let header_end = buf
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| p + 4)
                .unwrap_or(buf.len());
            while buf.len() < header_end + content_length {
                let n = socket.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }

            let body = serde_json::json!({
                "id": "chatcmpl-test",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": plan},
                    "finish_reason": "stop"
                }]
            })
            .to_string();

            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.flush().await;
        }
    });

    format!("http://{addr}/v1")
}

#[tokio::test]
async fn planner_to_executor_roundtrip() {
    let out = std::env::temp_dir().join(format!("nemotron-e2e-{}.txt", std::process::id()));
    let plan = PLAN_JSON.replace("{OUT}", &out.display().to_string());

    let endpoint = spawn_fake_llm(plan).await;
    let planner = LlmPlanner::new(endpoint, String::new(), "fake-model".to_string());
    let tools = default_registry();

    let mut plan = planner
        .create_plan("write then read", &HashMap::new(), &tools)
        .await
        .expect("plan");

    assert_eq!(plan.steps.len(), 2);
    assert_eq!(plan.steps[0].tool, "shell");
    assert_eq!(plan.steps[1].tool, "read_file");
    assert_eq!(plan.steps[1].depends_on, vec![plan.steps[0].id.clone()]);

    let executor = PlanExecutor::new(
        nemotron_core::planning::PlanningConfig::default(),
        Arc::new(tools),
    );
    executor.execute(&mut plan).await.expect("execute");

    assert!(plan.is_complete());
    let second = &plan.steps[1].result.as_ref().expect("result");
    assert!(second.success);
    assert_eq!(
        second.output.get("content").and_then(|v| v.as_str()),
        Some("e2e-ok")
    );

    let _ = std::fs::remove_file(&out);
}

#[tokio::test]
async fn planner_repairs_invalid_reply() {
    // Endpoint answers twice: garbage first, then a valid plan.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let plan = r#"{"steps":[{"tool":"shell","args":{"command":"true"}}]}"#.to_string();

    tokio::spawn(async move {
        for reply in ["not json at all", plan.as_str()] {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let body = serde_json::json!({
                "choices": [{"message": {"role": "assistant", "content": reply}}]
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });

    let planner = LlmPlanner::new(format!("http://{addr}/v1"), String::new(), "fake".into());
    let plan = planner
        .create_plan("do it", &HashMap::new(), &default_registry())
        .await
        .expect("repaired plan");
    assert_eq!(plan.steps.len(), 1);
}

#[test]
fn cli_config_roundtrip() {
    let raw = include_str!("../../../nemotron.toml");
    let config = Config::from_toml(raw).expect("parse");
    let agent = config.into_agent_config();
    assert!(agent.llm_endpoint.is_none());
    assert_eq!(agent.name, "nemotron-agent");
}
