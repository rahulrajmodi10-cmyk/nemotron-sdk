//! Generate an Ed25519 keypair for signing update manifests.
//!
//! Usage: `cargo run -p nemotron-update --example genkey -- [--force] <out-dir>`
//!
//! Writes `update_private.pem` (PKCS#8, keep secret) and `update_public.pem`
//! (SPKI, embed in clients) into `<out-dir>`. Existing keys are never
//! overwritten unless `--force` is given.

use ed25519_dalek::SigningKey;
use ed25519_dalek::pkcs8::EncodePrivateKey;
use ring::rand::{SecureRandom, SystemRandom};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let mut out_dir = ".".to_string();
    let mut force = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--force" | "-f" => force = true,
            "--help" | "-h" => {
                println!("Usage: genkey [--force] <out-dir>");
                return Ok(());
            }
            other if other.starts_with('-') => anyhow::bail!("unknown option: {other}"),
            other => out_dir = other.to_string(),
        }
    }

    let mut seed = [0u8; 32];
    SystemRandom::new()
        .fill(&mut seed)
        .map_err(|_| anyhow::anyhow!("failed to read system randomness"))?;

    let signing_key = SigningKey::from_bytes(&seed);
    let private_der = signing_key.to_pkcs8_der()?;
    let private_pem = pem::encode(&pem::Pem::new(
        "PRIVATE KEY",
        private_der.as_bytes().to_vec(),
    ));

    // Ed25519 SPKI prefix from RFC 8410.
    const SPKI_PREFIX: [u8; 12] = [
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    let mut spki = SPKI_PREFIX.to_vec();
    spki.extend_from_slice(&signing_key.verifying_key().to_bytes());
    let public_pem = pem::encode(&pem::Pem::new("PUBLIC KEY", spki));

    std::fs::create_dir_all(&out_dir)?;
    let private_path = Path::new(&out_dir).join("update_private.pem");
    let public_path = Path::new(&out_dir).join("update_public.pem");

    if private_path.exists() && !force {
        anyhow::bail!(
            "{} already exists; pass --force to overwrite it",
            private_path.display()
        );
    }

    std::fs::write(&private_path, private_pem)?;
    set_mode(&private_path, 0o600)?;
    std::fs::write(&public_path, public_pem)?;
    set_mode(&public_path, 0o644)?;

    println!("wrote {}", private_path.display());
    println!("wrote {}", public_path.display());
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}
