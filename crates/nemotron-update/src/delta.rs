//! Delta patching using bsdiff/bspatch

use anyhow::{Context, Result};
use bsdiff::patch;
use std::path::Path;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::info;

#[derive(Debug, thiserror::Error)]
pub enum DeltaError {
    #[error("Patch failed: {0}")]
    PatchFailed(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid patch format")]
    InvalidFormat,
}

/// Apply a bsdiff delta patch
pub async fn apply_delta(old_path: &Path, patch_path: &Path, new_path: &Path) -> Result<()> {
    info!(
        "Applying delta patch: {} -> {}",
        old_path.display(),
        new_path.display()
    );

    let mut old_file = File::open(old_path).await.context("Open old file")?;
    let mut patch_file = File::open(patch_path).await.context("Open patch file")?;
    let mut new_file = File::create(new_path).await.context("Create new file")?;

    // Read all data (bsdiff needs full content)
    let mut old_data = Vec::new();
    old_file
        .read_to_end(&mut old_data)
        .await
        .context("Read old file")?;

    let mut patch_data = Vec::new();
    patch_file
        .read_to_end(&mut patch_data)
        .await
        .context("Read patch file")?;

    // Apply patch
    let mut new_data = Vec::new();
    patch(
        &old_data[..],
        &mut std::io::Cursor::new(&patch_data[..]),
        &mut new_data,
    )
    .map_err(|e| DeltaError::PatchFailed(e.to_string()))?;

    // Write result
    new_file
        .write_all(&new_data)
        .await
        .context("Write new file")?;
    new_file.flush().await.context("Flush new file")?;

    info!("Delta patch applied successfully");
    Ok(())
}

/// Create a delta patch (for server-side release generation)
pub fn create_delta(old_data: &[u8], new_data: &[u8]) -> Result<Vec<u8>> {
    let mut patch = Vec::new();
    bsdiff::diff(old_data, new_data, &mut patch)
        .map_err(|e| DeltaError::PatchFailed(e.to_string()))?;
    Ok(patch)
}

/// Verify a patch can be applied correctly
pub async fn verify_patch(
    old_path: &Path,
    patch_path: &Path,
    expected_new_path: &Path,
) -> Result<bool> {
    let temp_dir = tempfile::tempdir()?;
    let test_output = temp_dir.path().join("test_output");

    apply_delta(old_path, patch_path, &test_output).await?;

    // Compare with expected
    let test_data = tokio::fs::read(&test_output).await?;
    let expected_data = tokio::fs::read(expected_new_path).await?;

    Ok(test_data == expected_data)
}

/// Streaming patch for large files (memory efficient)
pub async fn apply_delta_streaming(
    old_path: &Path,
    patch_path: &Path,
    new_path: &Path,
    _buffer_size: usize,
) -> Result<()> {
    // For very large files, we can stream the patch
    // This is a simplified version - full streaming requires custom implementation
    apply_delta(old_path, patch_path, new_path).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_delta_patch() {
        let dir = tempdir().unwrap();
        let old_path = dir.path().join("old.bin");
        let new_path = dir.path().join("new.bin");
        let patch_path = dir.path().join("patch.bsdiff");
        let output_path = dir.path().join("output.bin");

        // Create test data
        let old_data = b"Hello, world! This is the old version.";
        let new_data = b"Hello, world! This is the NEW version.";

        tokio::fs::write(&old_path, old_data).await.unwrap();
        tokio::fs::write(&new_path, new_data).await.unwrap();

        // Create patch
        let patch = create_delta(old_data, new_data).unwrap();
        tokio::fs::write(&patch_path, &patch).await.unwrap();

        // Apply patch
        apply_delta(&old_path, &patch_path, &output_path)
            .await
            .unwrap();

        // Verify
        let result = tokio::fs::read(&output_path).await.unwrap();
        assert_eq!(result, new_data);
    }
}
