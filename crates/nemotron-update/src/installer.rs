//! Installation logic - atomic binary replacement with rollback

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use tokio::fs;
use tokio::process::Command;
use tracing::{debug, info, warn};

#[derive(Debug, thiserror::Error)]
pub enum InstallationError {
    #[error("Binary not found: {0}")]
    BinaryNotFound(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Atomic replace failed: {0}")]
    AtomicReplaceFailed(String),

    #[error("Rollback failed: {0}")]
    RollbackFailed(String),

    #[error("Verification failed: {0}")]
    VerificationFailed(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Install an update with atomic replacement and rollback support
pub async fn install_update(
    current_binary: &Path,
    new_binary: &Path,
    backup_dir: &Path,
) -> Result<()> {
    info!(
        "Installing update: {} -> {}",
        current_binary.display(),
        new_binary.display()
    );

    // Verify new binary exists and is executable
    if !new_binary.exists() {
        return Err(InstallationError::BinaryNotFound(new_binary.display().to_string()).into());
    }

    // Create backup directory
    fs::create_dir_all(backup_dir)
        .await
        .context("Create backup dir")?;

    // Backup current binary
    let backup_path = backup_dir.join(format!(
        "nemotron.backup.{}",
        chrono::Utc::now().format("%Y%m%d_%H%M%S")
    ));

    fs::copy(current_binary, &backup_path)
        .await
        .context("Backup current binary")?;

    info!("Backed up current binary to {}", backup_path.display());

    // Make new binary executable
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(new_binary).await?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(new_binary, perms).await?;
    }

    // Verify new binary works (quick test)
    verify_binary(new_binary)
        .await
        .context("New binary verification failed")?;

    // Atomic replace: rename new -> current (atomic on same filesystem)
    #[cfg(unix)]
    {
        fs::rename(new_binary, current_binary)
            .await
            .context("Atomic replace failed")?;
    }

    #[cfg(windows)]
    {
        // Windows requires different approach - use MoveFileEx with MOVEFILE_REPLACE_EXISTING
        use std::os::windows::fs::FileExt;
        // This is simplified - real implementation needs MoveFileEx from kernel32
        fs::rename(new_binary, current_binary)
            .await
            .context("Atomic replace failed on Windows")?;
    }

    info!("Update installed successfully");

    // Clean up old backups (keep last 5)
    cleanup_backups(backup_dir, 5).await?;

    Ok(())
}

/// Rollback to previous version
pub async fn rollback(current_binary: &Path, backup_dir: &Path) -> Result<()> {
    warn!("Rolling back update");

    // Find latest backup
    let mut entries = fs::read_dir(backup_dir).await?;
    let mut latest_backup: Option<PathBuf> = None;
    let mut latest_time = std::time::SystemTime::UNIX_EPOCH;

    while let Some(entry) = entries.next_entry().await? {
        if let Ok(metadata) = entry.metadata().await
            && let Ok(modified) = metadata.modified()
            && modified > latest_time
        {
            latest_time = modified;
            latest_backup = Some(entry.path());
        }
    }

    let backup_path = latest_backup
        .ok_or_else(|| InstallationError::RollbackFailed("No backup found".to_string()))?;

    info!("Rolling back to {}", backup_path.display());

    // Verify backup
    verify_binary(&backup_path)
        .await
        .context("Backup verification failed")?;

    // Atomic restore
    #[cfg(unix)]
    {
        fs::rename(&backup_path, current_binary)
            .await
            .context("Rollback atomic replace failed")?;
    }

    #[cfg(windows)]
    {
        fs::rename(&backup_path, current_binary)
            .await
            .context("Rollback atomic replace failed on Windows")?;
    }

    info!("Rollback completed successfully");
    Ok(())
}

/// Verify binary runs correctly
async fn verify_binary(binary: &Path) -> Result<()> {
    debug!("Verifying binary: {}", binary.display());

    let output = Command::new(binary)
        .arg("--version")
        .output()
        .await
        .context("Failed to execute binary")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(InstallationError::VerificationFailed(format!(
            "Binary exited with code {:?}: {}",
            output.status.code(),
            stderr
        ))
        .into());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    debug!("Binary version output: {}", stdout.trim());

    Ok(())
}

/// Clean up old backups
async fn cleanup_backups(backup_dir: &Path, keep: usize) -> Result<()> {
    let mut entries = Vec::new();
    let mut dir = fs::read_dir(backup_dir).await?;
    while let Some(entry) = dir.next_entry().await? {
        entries.push(entry);
    }

    // Collect metadata for sorting (need to await each metadata call)
    let mut entries_with_time = Vec::new();
    for entry in entries {
        let modified = entry
            .metadata()
            .await
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        entries_with_time.push((entry, modified));
    }

    // Sort by modification time (newest first)
    entries_with_time.sort_by_key(|(_, modified)| *modified);
    entries_with_time.reverse();

    for (entry, _) in entries_with_time.into_iter().skip(keep) {
        if let Err(e) = fs::remove_file(entry.path()).await {
            warn!(
                "Failed to remove old backup {}: {}",
                entry.path().display(),
                e
            );
        }
    }

    Ok(())
}

/// Self-update helper for the CLI binary
pub struct SelfUpdater {
    current_exe: PathBuf,
    backup_dir: PathBuf,
}

impl SelfUpdater {
    pub fn new() -> Result<Self> {
        let current_exe = std::env::current_exe().context("Get current exe")?;
        let backup_dir = current_exe
            .parent()
            .unwrap_or(Path::new("."))
            .join(".nemotron")
            .join("backups");

        Ok(Self {
            current_exe,
            backup_dir,
        })
    }

    pub async fn update(&self, new_binary_path: &Path) -> Result<()> {
        install_update(&self.current_exe, new_binary_path, &self.backup_dir).await
    }

    pub async fn rollback(&self) -> Result<()> {
        rollback(&self.current_exe, &self.backup_dir).await
    }

    pub fn current_exe(&self) -> &Path {
        &self.current_exe
    }
}
