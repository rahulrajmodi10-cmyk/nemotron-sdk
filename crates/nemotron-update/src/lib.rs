//! Nemotron Update - Self-update with delta patches and signature verification

pub mod client;
pub mod delta;
pub mod installer;
pub mod signatures;

/// Backwards-compatible alias used by earlier CLI code/docs.
pub use client::AssetKind as ReleaseAssetKind;
pub use client::{AssetKind, ReleaseAsset, ReleaseInfo, UpdateClient, UpdateConfig};
pub use delta::{DeltaError, apply_delta, create_delta};
pub use installer::{InstallationError, SelfUpdater, install_update, rollback};
pub use signatures::SignatureVerifier;
