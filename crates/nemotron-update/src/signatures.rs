//! Ed25519 signature verification for update manifests.

use anyhow::{Context, Result};
use base64::{Engine as _, engine::general_purpose};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use pem::parse as pem_parse;
use ring::signature::ED25519;
use ring::signature::UnparsedPublicKey;

/// Public key wrapper for ed25519 verification
pub struct PublicKeyWrapper {
    verifying_key: VerifyingKey,
    ring_key: UnparsedPublicKey<Vec<u8>>,
}

impl PublicKeyWrapper {
    /// Create from PEM-encoded public key
    pub fn from_pem(pem_str: &str) -> Result<Self> {
        let pem = pem_parse(pem_str).context("Parse PEM")?;

        let key_bytes = pem.contents();
        if key_bytes.is_empty() {
            anyhow::bail!("Invalid PEM: empty contents");
        }

        // Check if this is a PKCS8 public key (has no headers means it's a basic key)
        // PEM header like "PUBLIC KEY" is accessed via headers

        // ed25519 SPKI prefix: 30 2a 30 05 06 03 2b 65 70 03 21 00 + 32 bytes key
        if key_bytes.len() < 44
            || key_bytes[0..12]
                != [
                    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
                ]
        {
            anyhow::bail!("Invalid ed25519 SPKI format");
        }

        let raw_key: [u8; 32] = key_bytes[12..44]
            .try_into()
            .context("Extract raw key bytes")?;
        let verifying_key = VerifyingKey::from_bytes(&raw_key).context("Create verifying key")?;

        let ring_key = UnparsedPublicKey::new(&ED25519, raw_key.to_vec());

        Ok(Self {
            verifying_key,
            ring_key,
        })
    }

    /// Verify a signature using ed25519-dalek
    pub fn verify(&self, message: &[u8], signature_b64: &str) -> Result<()> {
        let sig_bytes = general_purpose::STANDARD
            .decode(signature_b64)
            .context("Decode base64 signature")?;
        let signature = Signature::from_slice(&sig_bytes).context("Parse signature")?;

        self.verifying_key
            .verify(message, &signature)
            .context("Signature verification failed")?;

        Ok(())
    }

    /// Verify using ring (constant-time)
    pub fn verify_ring(&self, message: &[u8], signature_b64: &str) -> Result<()> {
        let sig_bytes = general_purpose::STANDARD
            .decode(signature_b64)
            .context("Decode base64 signature")?;
        self.ring_key
            .verify(message, &sig_bytes)
            .map_err(|e| anyhow::anyhow!("Ring signature verification failed: {:?}", e))?;

        Ok(())
    }
}

/// High-level signature verifier
pub struct SignatureVerifier {
    key: PublicKeyWrapper,
}

impl SignatureVerifier {
    pub fn new(pem_public_key: &str) -> Result<Self> {
        let key = PublicKeyWrapper::from_pem(pem_public_key)?;
        Ok(Self { key })
    }

    pub fn verify(&self, message: &[u8], signature_b64: &str) -> Result<()> {
        // Try ring first (constant-time), fall back to dalek
        self.key
            .verify_ring(message, signature_b64)
            .or_else(|_| self.key.verify(message, signature_b64))
    }
}

/// Generate a key pair for testing - uses simple ed25519 keypair (not PKCS8)
#[cfg(test)]
pub fn generate_keypair() -> (Vec<u8>, Vec<u8>) {
    use rand::rngs::OsRng;

    // ed25519-dalek 2.x uses SigningKey with from_bytes/from_keypair_bytes
    let mut csprng = OsRng;
    let signing_key = ed25519_dalek::SigningKey::generate(&mut csprng);
    let verifying_key = signing_key.verifying_key();

    // Encode public key bytes (raw 32 bytes)
    let public_bytes = verifying_key.to_bytes().to_vec();

    // Encode private key bytes (raw 32 bytes) + public key bytes = 64 bytes keypair
    let keypair_bytes = signing_key.to_keypair_bytes().to_vec();

    // Build SPKI for public key
    let spki_prefix: [u8; 12] = [
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    let mut spki_der = spki_prefix.to_vec();
    spki_der.extend_from_slice(&public_bytes);

    (keypair_bytes, spki_der)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::Signer;

    #[test]
    fn test_key_generation_and_verification() {
        let (keypair_bytes, spki_der) = generate_keypair();

        // Create PEM from SPKI
        let public_pem = pem::encode(&pem::Pem::new("PUBLIC KEY", spki_der));

        // Verify the public key can be used
        let verifier = SignatureVerifier::new(&public_pem).unwrap();

        let message = b"test message";

        // Create keypair from bytes and sign
        let signing_key =
            ed25519_dalek::SigningKey::from_keypair_bytes(&keypair_bytes.try_into().unwrap())
                .unwrap();

        let signature = signing_key.sign(message);
        let sig_b64 = general_purpose::STANDARD.encode(signature.to_bytes());

        verifier.verify(message, &sig_b64).unwrap();
    }
}
