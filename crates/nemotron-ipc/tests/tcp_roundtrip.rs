//! End-to-end IPC test over a real TCP socket.
//!
//! Starts an [`IpcServer`] on an ephemeral port, connects a real
//! [`IpcClient`], and exercises the JSON-RPC handshake, tool listing, agent
//! state, and tool execution.

use nemotron_core::{AgentConfig, MemoryConfig};
use nemotron_ipc::{ClientConfig, IpcClient, IpcServer, ServerConfig, TransportType};
use std::time::Duration;

fn test_agent_config() -> AgentConfig {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let memory_path =
        std::env::temp_dir().join(format!("nemotron-ipc-test-{}-{nanos}", std::process::id()));

    AgentConfig {
        memory: MemoryConfig {
            path: memory_path.to_string_lossy().to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn connect_with_retry(config: ClientConfig) -> IpcClient {
    let mut last_error = None;
    for _ in 0..100 {
        match IpcClient::connect(config.clone()).await {
            Ok(client) => return client,
            Err(error) => {
                last_error = Some(error);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }
    panic!("client could not connect: {last_error:?}");
}

#[tokio::test]
async fn tcp_client_server_roundtrip() {
    // Reserve an ephemeral port, then let the server bind it.
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind probe");
    let addr = probe.local_addr().expect("addr").to_string();
    drop(probe);

    let mut server = IpcServer::new(ServerConfig {
        transport: TransportType::Tcp(addr.clone()),
        agent_config: test_agent_config(),
        ..Default::default()
    })
    .expect("server");

    let shutdown = server.shutdown_token();
    let server_task = tokio::spawn(async move { server.run().await });

    let client = connect_with_retry(ClientConfig {
        transport: TransportType::Tcp(addr),
        request_timeout: Duration::from_secs(5),
    })
    .await;

    // Tool list is a JSON array of tool specs.
    let tools = client.list_all_tools().await.expect("list tools");
    let tools = tools.as_array().expect("tool array");
    assert!(tools.len() >= 3, "expected built-in tools, got {tools:?}");
    assert!(
        tools
            .iter()
            .any(|tool| tool.get("name").and_then(|n| n.as_str()) == Some("shell")),
        "shell tool missing: {tools:?}"
    );

    // Agent starts idle.
    let state = client.get_agent_state().await.expect("state");
    assert_eq!(state.as_str(), Some("idle"), "state: {state:?}");

    // Execute a real tool over the wire.
    let result = client
        .execute_tool(
            "shell",
            serde_json::json!({"command": "echo", "args": ["ipc-ok"]}),
        )
        .await
        .expect("execute tool");
    assert_eq!(result.get("success").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        result
            .get("output")
            .and_then(|o| o.get("stdout"))
            .and_then(|s| s.as_str()),
        Some("ipc-ok\n")
    );

    // Unknown methods surface a JSON-RPC error, not a hang or panic.
    let error = client.run_agent("this needs an LLM and must fail").await;
    assert!(error.is_err(), "unexpected success without an LLM");

    shutdown.cancel();
    let stopped = tokio::time::timeout(Duration::from_secs(5), server_task).await;
    assert!(stopped.is_ok(), "server did not stop after shutdown");
    assert!(stopped.unwrap().expect("join").is_ok());
}
