//! Filesystem abstraction

use anyhow::Result;
use async_trait::async_trait;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use tokio::fs;

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Platform filesystem operations
#[async_trait]
pub trait PlatformFs: Send + Sync {
    async fn read(&self, path: &Path) -> Result<Vec<u8>, FsError>;
    async fn write(&self, path: &Path, data: &[u8]) -> Result<(), FsError>;
    async fn read_to_string(&self, path: &Path) -> Result<String, FsError>;
    async fn append(&self, path: &Path, data: &[u8]) -> Result<(), FsError>;
    async fn exists(&self, path: &Path) -> Result<bool, FsError>;
    async fn is_file(&self, path: &Path) -> Result<bool, FsError>;
    async fn is_dir(&self, path: &Path) -> Result<bool, FsError>;
    async fn create_dir_all(&self, path: &Path) -> Result<(), FsError>;
    async fn remove(&self, path: &Path) -> Result<(), FsError>;
    async fn copy(&self, from: &Path, to: &Path) -> Result<(), FsError>;
    async fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError>;
    async fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, FsError>;
    async fn metadata(&self, path: &Path) -> Result<Metadata, FsError>;
}

/// Default implementation using tokio::fs
#[derive(Default)]
pub struct DefaultFs;

#[async_trait]
impl PlatformFs for DefaultFs {
    async fn read(&self, path: &Path) -> Result<Vec<u8>, FsError> {
        fs::read(path).await.map_err(FsError::Io)
    }

    async fn write(&self, path: &Path, data: &[u8]) -> Result<(), FsError> {
        fs::write(path, data).await.map_err(FsError::Io)
    }

    async fn read_to_string(&self, path: &Path) -> Result<String, FsError> {
        fs::read_to_string(path).await.map_err(FsError::Io)
    }

    async fn append(&self, path: &Path, data: &[u8]) -> Result<(), FsError> {
        use tokio::io::AsyncWriteExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await
            .map_err(FsError::Io)?;
        file.write_all(data).await.map_err(FsError::Io)?;
        file.flush().await.map_err(FsError::Io)?;
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, FsError> {
        Ok(fs::try_exists(path).await.map_err(FsError::Io)?)
    }

    async fn is_file(&self, path: &Path) -> Result<bool, FsError> {
        let meta = fs::metadata(path).await.map_err(FsError::Io)?;
        Ok(meta.is_file())
    }

    async fn is_dir(&self, path: &Path) -> Result<bool, FsError> {
        let meta = fs::metadata(path).await.map_err(FsError::Io)?;
        Ok(meta.is_dir())
    }

    async fn create_dir_all(&self, path: &Path) -> Result<(), FsError> {
        fs::create_dir_all(path).await.map_err(FsError::Io)
    }

    async fn remove(&self, path: &Path) -> Result<(), FsError> {
        if self.is_dir(path).await? {
            fs::remove_dir_all(path).await.map_err(FsError::Io)
        } else {
            fs::remove_file(path).await.map_err(FsError::Io)
        }
    }

    async fn copy(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        fs::copy(from, to).await.map_err(FsError::Io)?;
        Ok(())
    }

    async fn rename(&self, from: &Path, to: &Path) -> Result<(), FsError> {
        fs::rename(from, to).await.map_err(FsError::Io)
    }

    async fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, FsError> {
        let mut entries = fs::read_dir(path).await.map_err(FsError::Io)?;
        let mut result = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(FsError::Io)? {
            result.push(entry.path());
        }
        Ok(result)
    }

    async fn metadata(&self, path: &Path) -> Result<Metadata, FsError> {
        fs::metadata(path).await.map_err(FsError::Io)
    }
}

/// Get platform-appropriate filesystem
pub fn platform_fs() -> Box<dyn PlatformFs> {
    Box::new(DefaultFs)
}
