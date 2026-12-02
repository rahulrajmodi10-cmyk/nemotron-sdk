//! Process abstraction

use anyhow::Result;
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::Path;
use tokio::process::Command as TokioCommand;

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("Process not found: {0}")]
    NotFound(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Process failed: {0}")]
    Failed(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Process output
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
}

/// Platform process operations
#[async_trait]
pub trait PlatformProcess: Send + Sync {
    async fn execute(
        &self,
        command: &str,
        args: &[&str],
        env: Option<HashMap<String, String>>,
        cwd: Option<&Path>,
    ) -> Result<ProcessOutput, ProcessError>;

    async fn spawn_detached(
        &self,
        command: &str,
        args: &[&str],
        env: Option<HashMap<String, String>>,
        cwd: Option<&Path>,
    ) -> Result<u32, ProcessError>; // Returns PID

    async fn kill(&self, pid: u32) -> Result<(), ProcessError>;

    async fn is_running(&self, pid: u32) -> Result<bool, ProcessError>;
}

/// Default implementation using tokio::process
#[derive(Default)]
pub struct DefaultProcess;

#[async_trait]
impl PlatformProcess for DefaultProcess {
    async fn execute(
        &self,
        command: &str,
        args: &[&str],
        env: Option<HashMap<String, String>>,
        cwd: Option<&Path>,
    ) -> Result<ProcessOutput, ProcessError> {
        let mut cmd = TokioCommand::new(command);
        cmd.args(args);

        if let Some(env_vars) = env {
            for (k, v) in env_vars {
                cmd.env(k, v);
            }
        }

        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }

        let output = cmd.output().await.map_err(ProcessError::Io)?;

        Ok(ProcessOutput {
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
            exit_code: output.status.code(),
        })
    }

    async fn spawn_detached(
        &self,
        command: &str,
        args: &[&str],
        env: Option<HashMap<String, String>>,
        cwd: Option<&Path>,
    ) -> Result<u32, ProcessError> {
        let mut cmd = TokioCommand::new(command);
        cmd.args(args);

        if let Some(env_vars) = env {
            for (k, v) in env_vars {
                cmd.env(k, v);
            }
        }

        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }

        // Detach from parent
        #[cfg(unix)]
        {
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }

        let child = cmd.spawn().map_err(ProcessError::Io)?;
        let pid = child
            .id()
            .ok_or_else(|| ProcessError::Failed("Failed to get PID".to_string()))?;

        // Don't wait - detach
        std::mem::forget(child);

        Ok(pid)
    }

    async fn kill(&self, pid: u32) -> Result<(), ProcessError> {
        #[cfg(unix)]
        {
            use std::process::Command;
            Command::new("kill")
                .arg("-9")
                .arg(pid.to_string())
                .output()
                .map_err(ProcessError::Io)?;
        }

        #[cfg(windows)]
        {
            use std::process::Command;
            Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .output()
                .map_err(ProcessError::Io)?;
        }

        Ok(())
    }

    async fn is_running(&self, pid: u32) -> Result<bool, ProcessError> {
        #[cfg(unix)]
        {
            use std::process::Command;
            let output = Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .output()
                .map_err(ProcessError::Io)?;
            Ok(output.status.success())
        }

        #[cfg(windows)]
        {
            use std::process::Command;
            let output = Command::new("tasklist")
                .args(["/FI", &format!("PID eq {}", pid)])
                .output()
                .map_err(ProcessError::Io)?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            Ok(stdout.contains(&pid.to_string()))
        }
    }
}

/// Get platform-appropriate process handler
pub fn platform_process() -> Box<dyn PlatformProcess> {
    Box::new(DefaultProcess)
}

impl From<&str> for ProcessError {
    fn from(s: &str) -> Self {
        ProcessError::Failed(s.to_string())
    }
}
