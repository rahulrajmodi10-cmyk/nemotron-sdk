//! Fetch the latest release from a running update server and verify it with
//! the real [`UpdateClient`] code path.
//!
//! Usage:
//! `cargo run -p nemotron-update --example check_update -- \
//!   <server-url> <public-key-path> <current-version> [platform] [arch] [channel] [download-path]`

use nemotron_update::{UpdateClient, UpdateConfig};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let server_url = args.next().expect("server url");
    let public_key_path = args.next().expect("public key path");
    let current_version = args.next().unwrap_or_else(|| "0.0.1".to_string());
    let platform = args
        .next()
        .unwrap_or_else(|| std::env::consts::OS.to_string());
    let arch = args
        .next()
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());
    let channel = args.next().unwrap_or_else(|| "stable".to_string());
    let download_path = args.next().map(PathBuf::from);

    let public_key = std::fs::read_to_string(&public_key_path)?;
    let client = UpdateClient::new(UpdateConfig {
        server_url,
        current_version,
        channel,
        platform,
        arch,
        public_key,
        check_interval_hours: 6,
        auto_install: false,
    })?;

    match client.check_update().await? {
        Some(release) => {
            println!("verified update: {}", release.version);
            for asset in &release.assets {
                println!(
                    "asset: {} ({:?}) {} bytes",
                    asset.name, asset.kind, asset.size
                );
            }

            if let Some(path) = &download_path {
                let asset = client
                    .select_asset(&release)
                    .ok_or_else(|| anyhow::anyhow!("release has no downloadable asset"))?;
                client.download_asset(asset, path).await?;
                println!("downloaded: {} -> {}", asset.name, path.display());
            }
        }
        None => println!("no update available"),
    }

    Ok(())
}
