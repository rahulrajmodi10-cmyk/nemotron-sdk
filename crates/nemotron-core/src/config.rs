//! Layered configuration file (`nemotron.toml`)
//!
//! The on-disk configuration is section based (see the bundled `nemotron.toml`).
//! `Config` mirrors that layout and can be converted into the runtime
//! [`AgentConfig`] used by the agent, plus the per-subsystem settings used by
//! the CLI and the IPC server.

use crate::agent::AgentConfig;
use crate::error::{CoreError, CoreResult};
use crate::memory::MemoryConfig;
use crate::planning::PlanningConfig;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// File names / locations searched when no `--config` is passed, in order.
pub const DEFAULT_CONFIG_PATHS: &[&str] = &[
    "./nemotron.toml",
    "~/.config/nemotron/config.toml",
    "/etc/nemotron/config.toml",
];

/// Expand a leading `~` to the current user's home directory.
pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest);
        }
    } else if path == "~"
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(path)
}

/// Full on-disk configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    pub agent: AgentSection,
    pub memory: MemoryConfig,
    pub planning: PlanningConfig,
    pub llm: LlmSection,
    pub update: UpdateSection,
    pub ipc: IpcSection,
    pub android: AndroidSection,
    pub server: ServerSection,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AgentSection {
    pub name: String,
    pub system_prompt: Option<String>,
}

impl Default for AgentSection {
    fn default() -> Self {
        Self {
            name: "nemotron-agent".to_string(),
            system_prompt: Some(
                "You are Nemotron, a helpful AI agent with access to tools for file \
                 operations, shell commands, planning, and memory."
                    .to_string(),
            ),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LlmSection {
    pub endpoint: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UpdateSection {
    pub server_url: String,
    pub channel: String,
    pub check_interval_hours: u64,
    pub auto_install: bool,
}

impl Default for UpdateSection {
    fn default() -> Self {
        Self {
            server_url: "https://updates.nemotron.dev".to_string(),
            channel: "stable".to_string(),
            check_interval_hours: 6,
            auto_install: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct IpcSection {
    /// `stdio`, `unix` or `tcp`.
    pub transport: String,
    pub socket_path: String,
    pub tcp_addr: String,
}

impl Default for IpcSection {
    fn default() -> Self {
        Self {
            transport: "stdio".to_string(),
            socket_path: "/tmp/nemotron.sock".to_string(),
            tcp_addr: "127.0.0.1:8080".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AndroidSection {
    pub use_shizuku: bool,
    pub shizuku_timeout_secs: u64,
}

impl Default for AndroidSection {
    fn default() -> Self {
        Self {
            use_shizuku: true,
            shizuku_timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ServerSection {
    pub bind_addr: String,
    pub release_dir: String,
    pub max_file_size_mb: u64,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:8080".to_string(),
            release_dir: "./releases".to_string(),
            max_file_size_mb: 100,
        }
    }
}

impl Config {
    /// Parse a configuration file.
    pub fn from_toml(raw: &str) -> CoreResult<Self> {
        toml::from_str(raw).map_err(|e| CoreError::Config(e.to_string()))
    }

    /// Load a specific configuration file.
    pub fn load(path: &Path) -> CoreResult<Self> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| CoreError::Config(format!("{}: {e}", path.display())))?;
        Self::from_toml(&raw)
    }

    /// Load the first existing default config, or return defaults.
    ///
    /// Returns the loaded config and the path it came from (if any).
    pub fn load_default() -> CoreResult<(Self, Option<PathBuf>)> {
        for candidate in DEFAULT_CONFIG_PATHS {
            let path = expand_tilde(candidate);
            if path.is_file() {
                return Ok((Self::load(&path)?, Some(path)));
            }
        }
        Ok((Self::default(), None))
    }

    /// Load `path` when given, otherwise search the default locations.
    pub fn load_or_default(path: Option<&Path>) -> CoreResult<(Self, Option<PathBuf>)> {
        match path {
            Some(p) => Ok((Self::load(p)?, Some(p.to_path_buf()))),
            None => Self::load_default(),
        }
    }

    /// Convert into the runtime agent configuration.
    pub fn into_agent_config(self) -> AgentConfig {
        AgentConfig {
            name: self.agent.name,
            memory: self.memory,
            planning: self.planning,
            llm_endpoint: self.llm.endpoint,
            llm_api_key: self.llm.api_key,
            llm_model: self.llm.model,
            system_prompt: self.agent.system_prompt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_config_parses() {
        let raw = include_str!("../../../nemotron.toml");
        let config = Config::from_toml(raw).expect("bundled nemotron.toml must parse");
        assert_eq!(config.agent.name, "nemotron-agent");
        assert_eq!(config.ipc.transport, "stdio");
        assert_eq!(config.update.channel, "stable");
        assert_eq!(config.planning.max_steps, 50);
        assert!(config.android.use_shizuku);
        assert_eq!(config.server.max_file_size_mb, 100);

        let agent = config.into_agent_config();
        assert_eq!(agent.name, "nemotron-agent");
        assert!(agent.system_prompt.is_some());
    }

    #[test]
    fn partial_config_uses_defaults() {
        let config = Config::from_toml("[llm]\nendpoint = \"http://localhost:1234/v1\"\n")
            .expect("partial config");
        assert_eq!(config.agent.name, "nemotron-agent");
        assert_eq!(
            config.llm.endpoint.as_deref(),
            Some("http://localhost:1234/v1")
        );
        assert_eq!(config.llm.model, None);
        assert_eq!(config.memory.max_entries, Some(10000));
    }

    #[test]
    fn empty_config_is_valid() {
        let config = Config::from_toml("").expect("empty config");
        assert_eq!(config.agent.name, "nemotron-agent");
        assert_eq!(config.ipc.tcp_addr, "127.0.0.1:8080");
    }

    #[test]
    fn tilde_expansion() {
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(expand_tilde("~/x"), Path::new(&home).join("x"));
        }
        assert_eq!(expand_tilde("/abs/path"), PathBuf::from("/abs/path"));
        assert_eq!(expand_tilde("rel/path"), PathBuf::from("rel/path"));
    }
}
