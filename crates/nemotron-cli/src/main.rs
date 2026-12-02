//! Nemotron CLI - Self-updating agent binary

use clap::{CommandFactory, Parser, Subcommand};
use nemotron_core::{Agent, Config};
use nemotron_ipc::{IpcServer, ServerConfig, TransportType};
use nemotron_update::{SelfUpdater, UpdateClient, UpdateConfig};
use std::path::PathBuf;
use tokio::signal;
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Parser)]
#[command(name = "nemotron")]
#[command(about = "Nemotron SDK - Self-updating AI Agent", long_about = None)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    /// Enable debug logging
    #[arg(short, long, global = true)]
    debug: bool,

    /// Config file path
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the agent with a goal
    Run {
        /// Goal for the agent
        goal: String,

        /// Run in server mode (IPC)
        #[arg(short, long)]
        server: bool,

        /// Transport type for server mode (defaults to config)
        #[arg(long, value_enum)]
        transport: Option<TransportArg>,
    },

    /// Start IPC server
    Serve {
        /// Transport type (defaults to config)
        #[arg(long, value_enum)]
        transport: Option<TransportArg>,

        /// Unix socket path (for unix transport)
        #[arg(long)]
        socket: Option<String>,

        /// TCP address (for tcp transport)
        #[arg(long)]
        tcp: Option<String>,
    },

    /// Check for updates
    Update {
        /// Only check, do not prompt (default behaviour)
        #[arg(long)]
        check: bool,

        /// Install update if available
        #[arg(short, long)]
        install: bool,

        /// Force check even if recently checked
        #[arg(short, long)]
        force: bool,

        /// Rollback to previous version
        #[arg(long)]
        rollback: bool,
    },

    /// Manage tools
    Tool {
        #[command(subcommand)]
        action: ToolAction,
    },

    /// Manage memory
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },

    /// Print the effective configuration
    Config,

    /// Generate shell completions
    Completion {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },

    /// Show version info
    Version,
}

#[derive(Subcommand)]
enum ToolAction {
    /// List available tools
    List,
    /// Execute a tool
    Exec {
        name: String,
        #[arg(long)]
        args: Option<String>,
    },
}

#[derive(Subcommand)]
enum MemoryAction {
    /// Get a fact
    Get { key: String },
    /// Set a fact
    Set { key: String, value: String },
    /// List all facts
    List,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum TransportArg {
    Stdio,
    Unix,
    Tcp,
}

impl TransportArg {
    fn resolve(self, socket: Option<String>, tcp: Option<String>) -> TransportType {
        match self {
            TransportArg::Stdio => TransportType::Stdio,
            TransportArg::Unix => {
                TransportType::Unix(socket.unwrap_or_else(|| "/tmp/nemotron.sock".to_string()))
            }
            TransportArg::Tcp => {
                TransportType::Tcp(tcp.unwrap_or_else(|| "127.0.0.1:8080".to_string()))
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing(cli.debug);

    match cli.command {
        // Commands that must work even with a broken/missing config.
        Commands::Version => print_version(),
        Commands::Completion { shell } => generate_completions(shell),
        Commands::Config => print_config(cli.config)?,

        Commands::Run {
            goal,
            server,
            transport,
        } => {
            let (config, _) = Config::load_or_default(cli.config.as_deref())?;
            let transport = resolve_transport(transport, &config, None, None);
            if server {
                serve_forever(config.into_agent_config(), transport).await?;
            } else {
                run_agent(config.into_agent_config(), &goal).await?;
            }
        }

        Commands::Serve {
            transport,
            socket,
            tcp,
        } => {
            let (config, _) = Config::load_or_default(cli.config.as_deref())?;
            let transport = resolve_transport(transport, &config, socket, tcp);
            serve_forever(config.into_agent_config(), transport).await?;
        }

        Commands::Update {
            check,
            install,
            force,
            rollback,
        } => {
            let (config, _) = Config::load_or_default(cli.config.as_deref())?;
            handle_update(&config, check, install, force, rollback).await?;
        }

        Commands::Tool { action } => {
            let (config, _) = Config::load_or_default(cli.config.as_deref())?;
            handle_tool(config.into_agent_config(), action).await?;
        }

        Commands::Memory { action } => {
            let (config, _) = Config::load_or_default(cli.config.as_deref())?;
            handle_memory(config.into_agent_config(), action).await?;
        }
    }

    Ok(())
}

fn init_tracing(debug: bool) {
    let filter = if debug { "debug" } else { "info" };
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(filter))
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .init();
}

/// Pick the transport from CLI flags, falling back to `[ipc]` config.
fn resolve_transport(
    arg: Option<TransportArg>,
    config: &Config,
    socket: Option<String>,
    tcp: Option<String>,
) -> TransportType {
    let socket = socket.or_else(|| Some(config.ipc.socket_path.clone()));
    let tcp = tcp.or_else(|| Some(config.ipc.tcp_addr.clone()));

    match arg {
        Some(arg) => arg.resolve(socket, tcp),
        None => match config.ipc.transport.to_ascii_lowercase().as_str() {
            "unix" => {
                TransportType::Unix(socket.unwrap_or_else(|| "/tmp/nemotron.sock".to_string()))
            }
            "tcp" => TransportType::Tcp(tcp.unwrap_or_else(|| "127.0.0.1:8080".to_string())),
            _ => TransportType::Stdio,
        },
    }
}

fn print_config(path: Option<PathBuf>) -> anyhow::Result<()> {
    let (config, source) = Config::load_or_default(path.as_deref())?;
    match &source {
        Some(p) => eprintln!("# source: {}", p.display()),
        None => eprintln!("# source: built-in defaults"),
    }
    println!("{}", toml::to_string_pretty(&config)?);
    Ok(())
}

async fn run_agent(config: nemotron_core::AgentConfig, goal: &str) -> anyhow::Result<()> {
    info!("Starting agent with goal: {}", goal);

    let agent = Agent::new(config)?;
    match agent.run(goal).await {
        Ok(result) => println!("{}", serde_json::to_string_pretty(&result)?),
        Err(err) => {
            // Show what was attempted; the plan is the most useful diagnostic.
            if let Some(plan) = agent.current_plan().await {
                eprintln!("{}", serde_json::to_string_pretty(&plan)?);
            }
            return Err(err.into());
        }
    }
    Ok(())
}

/// Run an IPC server until Ctrl-C (or a programmatic shutdown signal).
async fn serve_forever(
    config: nemotron_core::AgentConfig,
    transport: TransportType,
) -> anyhow::Result<()> {
    info!("Starting IPC server on {:?}", transport);

    let mut server = IpcServer::new(ServerConfig {
        transport,
        agent_config: config,
        ..Default::default()
    })?;

    let shutdown = server.shutdown_token();
    tokio::spawn(async move {
        signal::ctrl_c().await.ok();
        shutdown.cancel();
    });

    server.run().await
}

async fn handle_update(
    config: &Config,
    _check: bool,
    install: bool,
    force: bool,
    rollback: bool,
) -> anyhow::Result<()> {
    let updater = SelfUpdater::new()?;

    if rollback {
        info!("Rolling back to previous version");
        updater.rollback().await?;
        println!("Rollback complete");
        return Ok(());
    }

    let update_config = UpdateConfig {
        server_url: config.update.server_url.clone(),
        channel: config.update.channel.clone(),
        check_interval_hours: config.update.check_interval_hours,
        auto_install: config.update.auto_install,
        ..Default::default()
    };

    let client = UpdateClient::new(update_config)?;

    if force || install {
        info!("Checking for updates...");
    }

    match client.check_update().await? {
        Some(release) => {
            info!("Update available: {}", release.version);
            println!(
                "Update available: {} -> {}",
                env!("CARGO_PKG_VERSION"),
                release.version
            );
            println!("Release notes: {}", release.release_notes);

            if install && let Some(asset) = client.select_asset(&release) {
                info!("Downloading {}", asset.name);
                let temp_dir = tempfile::tempdir()?;
                let asset_path = temp_dir.path().join(&asset.name);
                client.download_asset(asset, &asset_path).await?;

                // If delta patch, apply it to the running binary first.
                let final_binary = if asset.kind == nemotron_update::AssetKind::DeltaPatch {
                    let current_exe = updater.current_exe();
                    let output_path = temp_dir.path().join("nemotron_new");
                    nemotron_update::apply_delta(current_exe, &asset_path, &output_path).await?;
                    output_path
                } else {
                    asset_path
                };

                info!("Installing update");
                updater.update(&final_binary).await?;
                println!("Update installed successfully! Restart to apply.");
            }
        }
        None => {
            println!("Already at latest version: {}", env!("CARGO_PKG_VERSION"));
        }
    }

    Ok(())
}

async fn handle_tool(config: nemotron_core::AgentConfig, action: ToolAction) -> anyhow::Result<()> {
    let agent = Agent::new(config)?;

    match action {
        ToolAction::List => {
            for tool in agent.get_tools().await {
                println!("{}: {}", tool.name, tool.description);
            }
        }
        ToolAction::Exec { name, args } => {
            let args_value = args
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default();
            let result = agent.run_step(&name, args_value).await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
    }

    Ok(())
}

async fn handle_memory(
    config: nemotron_core::AgentConfig,
    action: MemoryAction,
) -> anyhow::Result<()> {
    let agent = Agent::new(config)?;
    let memory = agent.get_memory().await;

    match action {
        MemoryAction::Get { key } => {
            if let Some(entry) = memory.get_fact(&key)? {
                println!("{}", serde_json::to_string_pretty(&entry)?);
            } else {
                println!("Fact not found: {}", key);
            }
        }
        MemoryAction::Set { key, value } => {
            agent.add_fact(&key, &value, 1.0, "cli").await?;
            println!("Fact stored: {} = {}", key, value);
        }
        MemoryAction::List => {
            for fact in memory.list_facts()? {
                println!("{}", serde_json::to_string_pretty(&fact)?);
            }
        }
    }

    Ok(())
}

fn generate_completions(shell: clap_complete::Shell) {
    let mut cmd = Cli::command();
    clap_complete::generate(shell, &mut cmd, "nemotron", &mut std::io::stdout());
}

fn print_version() {
    println!("nemotron {}", env!("CARGO_PKG_VERSION"));
    println!(
        "Build: {}",
        option_env!("VERGEN_BUILD_TIMESTAMP").unwrap_or("dev (no build metadata)")
    );
    println!(
        "Target: {} / {}",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
}
