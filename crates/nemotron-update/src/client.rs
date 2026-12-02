//! Update client - fetches and verifies releases

use crate::signatures::SignatureVerifier;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use hex;
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::fs;
use tracing::{debug, info};

/// Update configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    pub server_url: String,
    pub current_version: String,
    pub channel: String, // "stable", "beta", "nightly"
    pub platform: String,
    pub arch: String,
    pub public_key: String, // PEM-encoded ed25519 public key
    pub check_interval_hours: u64,
    pub auto_install: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            server_url: "https://updates.nemotron.dev".to_string(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            channel: "stable".to_string(),
            platform: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            public_key: include_str!("../../../keys/update_public.pem").to_string(),
            check_interval_hours: 6,
            auto_install: false,
        }
    }
}

/// Release information from server
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub channel: String,
    pub platform: String,
    pub arch: String,
    pub release_notes: String,
    pub published_at: DateTime<Utc>,
    pub assets: Vec<ReleaseAsset>,
    pub signature: String,     // Base64-encoded signature of the manifest
    pub manifest_hash: String, // SHA256 of the manifest JSON
}

impl ReleaseInfo {
    /// Canonical bytes covered by the manifest signature.
    ///
    /// The signature and its own hash cannot be part of the signed payload, so
    /// both fields are cleared before serialization. Server and client must use
    /// this exact function or verification will always fail.
    pub fn signing_payload(&self) -> anyhow::Result<Vec<u8>> {
        let mut unsigned = self.clone();
        unsigned.signature.clear();
        unsigned.manifest_hash.clear();
        Ok(serde_json::to_vec(&unsigned)?)
    }
}

/// Release asset (binary, delta patch, etc.)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub kind: AssetKind,
    pub size: u64,
    pub sha256: String,
    pub url: String,
    pub delta_from: Option<String>, // Version this delta applies from
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Binary,
    DeltaPatch,
    FullArchive,
    Signature,
}

/// Update client
pub struct UpdateClient {
    config: UpdateConfig,
    http: Client,
    verifier: SignatureVerifier,
}

impl UpdateClient {
    pub fn new(config: UpdateConfig) -> Result<Self> {
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()?;

        let verifier = SignatureVerifier::new(&config.public_key)?;

        Ok(Self {
            config,
            http,
            verifier,
        })
    }

    /// Check for updates
    pub async fn check_update(&self) -> Result<Option<ReleaseInfo>> {
        let url = format!(
            "{}/api/v1/releases/latest?channel={}&platform={}&arch={}",
            self.config.server_url, self.config.channel, self.config.platform, self.config.arch
        );

        debug!("Checking for updates at {}", url);

        let response = self.http.get(&url).send().await?;

        if response.status() == 404 {
            return Ok(None);
        }

        let release: ReleaseInfo = response.json().await?;

        // Verify signature over the canonical payload (signature fields cleared).
        let manifest_json = release.signing_payload().context("Serialize release")?;
        self.verifier
            .verify(&manifest_json, &release.signature)
            .context("Signature verification failed")?;

        // Verify manifest hash
        let mut hasher = Sha256::new();
        hasher.update(&manifest_json);
        let hash = hasher.finalize();
        let hash_hex = hex::encode(hash);
        if hash_hex != release.manifest_hash {
            anyhow::bail!("Manifest hash mismatch");
        }

        // Check if newer than current
        let current = Version::parse(&self.config.current_version)?;
        let latest = Version::parse(&release.version)?;

        if latest <= current {
            info!("Already at latest version: {}", current);
            return Ok(None);
        }

        info!("Update available: {} -> {}", current, latest);
        Ok(Some(release))
    }

    /// Download and verify an asset
    pub async fn download_asset(&self, asset: &ReleaseAsset, dest: &PathBuf) -> Result<()> {
        let url = resolve_asset_url(&self.config.server_url, &asset.url);
        info!("Downloading {} from {}", asset.name, url);

        let response = self.http.get(&url).send().await?;
        let response = response.error_for_status()?;
        let bytes = response.bytes().await?;

        // Verify SHA256
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let hash = hasher.finalize();
        let hash_hex = hex::encode(hash);
        if hash_hex != asset.sha256 {
            anyhow::bail!(
                "Asset SHA256 mismatch: expected {}, got {}",
                asset.sha256,
                hash_hex
            );
        }

        // Write to destination
        fs::write(dest, &bytes).await.context("Write asset")?;

        Ok(())
    }

    /// Get the best asset for updating (prefers delta patch)
    pub fn select_asset<'a>(&'a self, release: &'a ReleaseInfo) -> Option<&'a ReleaseAsset> {
        // First try delta patch from current version
        if let Some(delta) = release.assets.iter().find(|a| {
            a.kind == AssetKind::DeltaPatch
                && a.delta_from
                    .as_ref()
                    .map(|v| v == &self.config.current_version)
                    .unwrap_or(false)
        }) {
            return Some(delta);
        }

        // Fall back to full binary
        release.assets.iter().find(|a| a.kind == AssetKind::Binary)
    }
}

/// Background update checker
pub struct UpdateChecker {
    client: UpdateClient,
    state_path: PathBuf,
}

impl UpdateChecker {
    pub fn new(client: UpdateClient, state_path: PathBuf) -> Self {
        Self { client, state_path }
    }

    pub async fn run_periodic(&self) -> Result<()> {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(
            self.client.config.check_interval_hours * 3600,
        ));

        loop {
            interval.tick().await;

            if let Ok(Some(release)) = self.client.check_update().await {
                // Save update notification - clone fields we need
                let version = release.version.clone();
                let channel = release.channel.clone();
                let release_notes = release.release_notes.clone();
                let published_at = release.published_at;

                let notification = UpdateNotification {
                    version,
                    channel,
                    release_notes,
                    published_at,
                    auto_install: self.client.config.auto_install,
                };

                let json = serde_json::to_string_pretty(&notification)?;
                fs::write(&self.state_path, json).await?;

                if self.client.config.auto_install {
                    // Trigger install (would need installer integration)
                    info!("Auto-install enabled, would install {}", release.version);
                }
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UpdateNotification {
    pub version: String,
    pub channel: String,
    pub release_notes: String,
    pub published_at: DateTime<Utc>,
    pub auto_install: bool,
}

/// Asset URLs from the server are usually server-relative. Resolve them
/// against the configured base URL so `UpdateClient::download_asset` works
/// without callers having to rewrite manifests.
fn resolve_asset_url(server_url: &str, asset_url: &str) -> String {
    if asset_url.starts_with("http://") || asset_url.starts_with("https://") {
        return asset_url.to_string();
    }

    let base = server_url.trim_end_matches('/');
    let path = asset_url.trim_start_matches('/');
    format!("{base}/{path}")
}

#[cfg(test)]
mod tests {
    use super::resolve_asset_url;

    #[test]
    fn resolves_relative_and_absolute_asset_urls() {
        assert_eq!(
            resolve_asset_url("http://127.0.0.1:8080/", "/api/v1/releases/1/assets/a"),
            "http://127.0.0.1:8080/api/v1/releases/1/assets/a"
        );
        assert_eq!(
            resolve_asset_url("https://updates.example.com", "api/v1/a"),
            "https://updates.example.com/api/v1/a"
        );
        assert_eq!(
            resolve_asset_url("https://ignored.example.com", "https://cdn.example.com/a"),
            "https://cdn.example.com/a"
        );
    }
}
