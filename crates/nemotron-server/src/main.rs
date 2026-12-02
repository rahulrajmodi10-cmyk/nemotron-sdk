//! Nemotron Update Server - Serves signed releases

use anyhow::Context;
use axum::{
    Router,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Json, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose};
use ed25519_dalek::{Signature, Signer, SigningKey, pkcs8::DecodePrivateKey};
use nemotron_update::{AssetKind, ReleaseAsset, ReleaseInfo};
use pem::parse as pem_parse;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio_stream::StreamExt;
use tracing::{error, info, warn};
use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
    config: ServerConfig,
    release_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct ServerConfig {
    bind_addr: String,
    release_dir: String,
    public_key: String,
    /// Path to a PEM public key; loaded into `public_key` on startup.
    public_key_file: Option<String>,
    private_key: String, // For signing releases
    /// Path to a PEM PKCS#8 private key; loaded into `private_key` on startup.
    private_key_file: Option<String>,
    /// Shared secret required by all write endpoints (`x-admin-token` header).
    admin_token: String,
    max_file_size: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:8080".to_string(),
            release_dir: "./releases".to_string(),
            public_key: String::new(),
            public_key_file: None,
            private_key: String::new(),
            private_key_file: None,
            admin_token: std::env::var("NEMOTRON_ADMIN_TOKEN").unwrap_or_default(),
            max_file_size: 100 * 1024 * 1024, // 100MB
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct CreateReleaseRequest {
    version: String,
    channel: String,
    platform: String,
    arch: String,
    release_notes: String,
    assets: Vec<CreateAssetRequest>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CreateAssetRequest {
    name: String,
    kind: AssetKind,
    delta_from: Option<String>,
}

#[derive(Debug, Serialize)]
struct ReleaseListResponse {
    releases: Vec<ReleaseSummary>,
}

#[derive(Debug, Serialize)]
struct ReleaseSummary {
    version: String,
    channel: String,
    platform: String,
    arch: String,
    published_at: chrono::DateTime<chrono::Utc>,
    asset_count: usize,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new("info"))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = load_config().await?;
    if config.admin_token.is_empty() {
        warn!(
            "no admin token configured (set NEMOTRON_ADMIN_TOKEN or `admin_token` in server.toml); \
             all write endpoints are disabled"
        );
    }
    if config.private_key.is_empty() {
        warn!("no signing key configured; releases cannot be created or signed");
    }

    let release_dir = PathBuf::from(&config.release_dir);
    fs::create_dir_all(&release_dir).await?;

    let options = SqliteConnectOptions::from_str(&format!(
        "sqlite:{}",
        release_dir.join("releases.db").display()
    ))?
    .create_if_missing(true)
    .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(10)
        .connect_with(options)
        .await?;

    // Run migrations
    sqlx::migrate!("./migrations").run(&pool).await?;

    let state = Arc::new(AppState {
        pool,
        config: config.clone(),
        release_dir,
    });

    let admin = middleware::from_fn_with_state(state.clone(), require_admin);

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/v1/releases/latest", get(get_latest_release))
        .route(
            "/api/v1/releases",
            get(list_releases).post(post(create_release).layer(admin.clone())),
        )
        .route("/api/v1/releases/:version", get(get_release))
        .route(
            "/api/v1/releases/:version/assets/:asset_name",
            get(download_asset).post(post(upload_asset).layer(admin.clone())),
        )
        .route("/api/v1/admin/sign", post(sign_release).layer(admin))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&config.bind_addr).await?;
    info!("Update server listening on {}", config.bind_addr);

    axum::serve(listener, app).await?;
    Ok(())
}

async fn load_config() -> anyhow::Result<ServerConfig> {
    // Try to load from file, env, or use defaults
    let config_path =
        std::env::var("NEMOTRON_SERVER_CONFIG").unwrap_or_else(|_| "server.toml".to_string());

    let mut config: ServerConfig = if tokio::fs::try_exists(&config_path).await.unwrap_or(false) {
        let content = tokio::fs::read_to_string(&config_path).await?;
        toml::from_str(&content)?
    } else {
        ServerConfig::default()
    };

    if config.private_key.trim().is_empty()
        && let Some(path) = config.private_key_file.as_deref()
    {
        config.private_key = tokio::fs::read_to_string(path)
            .await
            .with_context(|| format!("read private key from {path}"))?;
    }
    if config.public_key.trim().is_empty()
        && let Some(path) = config.public_key_file.as_deref()
    {
        config.public_key = tokio::fs::read_to_string(path)
            .await
            .with_context(|| format!("read public key from {path}"))?;
    }

    Ok(config)
}

async fn health() -> &'static str {
    "OK"
}

// ---------------------------------------------------------------------------
// Admin authentication
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum AuthFailure {
    NotConfigured,
    Unauthorized,
}

impl IntoResponse for AuthFailure {
    fn into_response(self) -> axum::response::Response {
        match self {
            AuthFailure::NotConfigured => (
                StatusCode::SERVICE_UNAVAILABLE,
                "admin token not configured; write endpoints are disabled",
            )
                .into_response(),
            AuthFailure::Unauthorized => {
                (StatusCode::UNAUTHORIZED, "invalid admin token").into_response()
            }
        }
    }
}

/// Constant-time check of the `x-admin-token` header.
fn verify_admin(headers: &HeaderMap, expected: &str) -> Result<(), AuthFailure> {
    if expected.is_empty() {
        return Err(AuthFailure::NotConfigured);
    }

    let provided = headers
        .get("x-admin-token")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();

    if ct_eq(provided.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(AuthFailure::Unauthorized)
    }
}

/// Constant-time byte comparison. Only the contents are secret, not the length.
fn ct_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Middleware so auth runs before request-body extraction (not after).
async fn require_admin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    match verify_admin(&headers, &state.config.admin_token) {
        Ok(()) => next.run(request).await,
        Err(failure) => failure.into_response(),
    }
}

/// Reject path components that could escape the release directory.
fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains('/')
        && !value.contains('\\')
        && FsPath::new(value)
            .file_name()
            .and_then(|name| name.to_str())
            == Some(value)
}

// ---------------------------------------------------------------------------
// Read handlers
// ---------------------------------------------------------------------------

async fn get_latest_release(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let channel = params
        .get("channel")
        .cloned()
        .unwrap_or_else(|| "stable".to_string());
    let platform = params
        .get("platform")
        .cloned()
        .unwrap_or_else(|| std::env::consts::OS.to_string());
    let arch = params
        .get("arch")
        .cloned()
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());

    match find_latest_release(&state.pool, &channel, &platform, &arch).await {
        Ok(Some(release)) => Json(release).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "No release found").into_response(),
        Err(e) => {
            error!("Error finding release: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, "Internal error").into_response()
        }
    }
}

async fn list_releases(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match list_all_releases(&state.pool).await {
        Ok(releases) => Json(ReleaseListResponse { releases }).into_response(),
        Err(e) => {
            error!("Error listing releases: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, "Internal error").into_response()
        }
    }
}

async fn get_release(
    State(state): State<Arc<AppState>>,
    Path(version): Path<String>,
) -> impl IntoResponse {
    if !safe_component(&version) {
        return (StatusCode::BAD_REQUEST, "Invalid version").into_response();
    }

    match get_release_by_version(&state.pool, &version).await {
        Ok(Some(release)) => Json(release).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "Release not found").into_response(),
        Err(e) => {
            error!("Error getting release: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, "Internal error").into_response()
        }
    }
}

async fn download_asset(
    State(state): State<Arc<AppState>>,
    Path((version, asset_name)): Path<(String, String)>,
) -> impl IntoResponse {
    if !safe_component(&version) || !safe_component(&asset_name) {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    }

    let asset_path = state.release_dir.join(&version).join(&asset_name);

    if !asset_path.is_file() {
        return (StatusCode::NOT_FOUND, "Asset not found").into_response();
    }

    // Stream file
    let file = match tokio::fs::File::open(&asset_path).await {
        Ok(f) => f,
        Err(_) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, "Failed to open file").into_response();
        }
    };

    let stream = tokio_util::io::ReaderStream::new(file);
    let body = Body::from_stream(stream);

    let disposition = format!("attachment; filename=\"{}\"", asset_name);

    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                disposition.as_str(),
            ),
        ],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Admin handlers
// ---------------------------------------------------------------------------

async fn create_release(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateReleaseRequest>,
) -> impl IntoResponse {
    if let Err(failure) = verify_admin(&headers, &state.config.admin_token) {
        return failure.into_response();
    }
    if state.config.private_key.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "signing key not configured",
        )
            .into_response();
    }

    // Validate version format
    if semver::Version::parse(&req.version).is_err() {
        return (StatusCode::BAD_REQUEST, "Invalid version format").into_response();
    }

    // Check if release exists
    match get_release_by_version(&state.pool, &req.version).await {
        Ok(Some(_)) => return (StatusCode::CONFLICT, "Release already exists").into_response(),
        Ok(None) => {}
        Err(e) => {
            error!("Error checking release: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    }

    // Create release directory
    let release_dir = state.release_dir.join(&req.version);
    if let Err(e) = fs::create_dir_all(&release_dir).await {
        error!("Error creating release dir: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, "Filesystem error").into_response();
    }

    // Create asset placeholders (actual files uploaded separately)
    let mut assets = Vec::new();
    for asset_req in req.assets {
        if !safe_component(&asset_req.name) {
            return (StatusCode::BAD_REQUEST, "Invalid asset name").into_response();
        }

        assets.push(ReleaseAsset {
            name: asset_req.name.clone(),
            kind: asset_req.kind,
            size: 0, // Will be updated on upload
            sha256: String::new(),
            url: format!("/api/v1/releases/{}/assets/{}", req.version, asset_req.name),
            delta_from: asset_req.delta_from,
        });
    }

    let release = ReleaseInfo {
        version: req.version.clone(),
        channel: req.channel.clone(),
        platform: req.platform.clone(),
        arch: req.arch.clone(),
        release_notes: req.release_notes.clone(),
        published_at: chrono::Utc::now(),
        assets,
        signature: String::new(), // Will be filled after signing
        manifest_hash: String::new(),
    };

    let signed_release = match sign_release_info(&release, &state.config.private_key) {
        Ok(release) => release,
        Err(e) => {
            error!("Error signing release: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "Signing error").into_response();
        }
    };

    if let Err(e) = store_release(&state.pool, &signed_release).await {
        error!("Error storing release: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
    }

    info!("Created release: {}", req.version);
    Json(signed_release).into_response()
}

async fn sign_release(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SignReleaseRequest>,
) -> impl IntoResponse {
    if let Err(failure) = verify_admin(&headers, &state.config.admin_token) {
        return failure.into_response();
    }
    if state.config.private_key.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "signing key not configured",
        )
            .into_response();
    }

    // Admin endpoint to sign a release manifest
    let release = match get_release_by_version(&state.pool, &req.version).await {
        Ok(Some(r)) => r,
        Ok(None) => return (StatusCode::NOT_FOUND, "Release not found").into_response(),
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response(),
    };

    let signed_release = match sign_release_info(&release, &state.config.private_key) {
        Ok(release) => release,
        Err(e) => {
            error!("Error signing release: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "Signing error").into_response();
        }
    };

    if let Err(e) = store_release(&state.pool, &signed_release).await {
        error!("Error storing release: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
    }

    Json(signed_release).into_response()
}

/// Stream an asset upload to disk, then update its hash/size and re-sign the release.
async fn upload_asset(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((version, asset_name)): Path<(String, String)>,
    body: Body,
) -> impl IntoResponse {
    if let Err(failure) = verify_admin(&headers, &state.config.admin_token) {
        return failure.into_response();
    }
    if state.config.private_key.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "signing key not configured",
        )
            .into_response();
    }
    if !safe_component(&version) || !safe_component(&asset_name) {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    }

    let mut release = match get_release_by_version(&state.pool, &version).await {
        Ok(Some(r)) => r,
        Ok(None) => return (StatusCode::NOT_FOUND, "Release not found").into_response(),
        Err(e) => {
            error!("Error loading release: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
        }
    };

    if !release.assets.iter().any(|asset| asset.name == asset_name) {
        return (StatusCode::NOT_FOUND, "Asset not declared in release").into_response();
    }

    let dir = state.release_dir.join(&version);
    if let Err(e) = fs::create_dir_all(&dir).await {
        error!("Error creating release dir: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, "Filesystem error").into_response();
    }

    let final_path = dir.join(&asset_name);
    let temp_path = dir.join(format!(".{asset_name}.part"));

    let mut file = match fs::File::create(&temp_path).await {
        Ok(file) => file,
        Err(e) => {
            error!("Error creating upload file: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "Filesystem error").into_response();
        }
    };

    let mut hasher = Sha256::new();
    let mut written: u64 = 0;
    let mut stream = body.into_data_stream();

    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => {
                let _ = fs::remove_file(&temp_path).await;
                return (StatusCode::BAD_REQUEST, format!("Upload failed: {e}")).into_response();
            }
        };

        written += chunk.len() as u64;
        if written > state.config.max_file_size {
            drop(file);
            let _ = fs::remove_file(&temp_path).await;
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("Asset exceeds {} bytes", state.config.max_file_size),
            )
                .into_response();
        }

        hasher.update(&chunk);
        if let Err(e) = file.write_all(&chunk).await {
            error!("Error writing upload: {}", e);
            let _ = fs::remove_file(&temp_path).await;
            return (StatusCode::INTERNAL_SERVER_ERROR, "Filesystem error").into_response();
        }
    }

    if let Err(e) = file.flush().await {
        error!("Error flushing upload: {}", e);
        let _ = fs::remove_file(&temp_path).await;
        return (StatusCode::INTERNAL_SERVER_ERROR, "Filesystem error").into_response();
    }
    drop(file);

    if let Err(e) = fs::rename(&temp_path, &final_path).await {
        error!("Error finalizing upload: {}", e);
        let _ = fs::remove_file(&temp_path).await;
        return (StatusCode::INTERNAL_SERVER_ERROR, "Filesystem error").into_response();
    }

    let sha256 = hex::encode(hasher.finalize());
    if let Some(asset) = release
        .assets
        .iter_mut()
        .find(|asset| asset.name == asset_name)
    {
        asset.size = written;
        asset.sha256 = sha256;
    }

    let signed_release = match sign_release_info(&release, &state.config.private_key) {
        Ok(release) => release,
        Err(e) => {
            error!("Error re-signing release: {}", e);
            return (StatusCode::INTERNAL_SERVER_ERROR, "Signing error").into_response();
        }
    };

    if let Err(e) = store_release(&state.pool, &signed_release).await {
        error!("Error storing release: {}", e);
        return (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response();
    }

    info!("Uploaded asset {} for {}", asset_name, version);
    Json(signed_release).into_response()
}

#[derive(Deserialize)]
struct SignReleaseRequest {
    version: String,
}

// ---------------------------------------------------------------------------
// Database operations
// ---------------------------------------------------------------------------

async fn find_latest_release(
    pool: &SqlitePool,
    channel: &str,
    platform: &str,
    arch: &str,
) -> anyhow::Result<Option<ReleaseInfo>> {
    let row = sqlx::query(
        r#"
        SELECT * FROM releases
        WHERE channel = ? AND platform = ? AND arch = ?
        ORDER BY published_at DESC
        LIMIT 1
        "#,
    )
    .bind(channel)
    .bind(platform)
    .bind(arch)
    .fetch_optional(pool)
    .await?;

    match row {
        Some(row) => Ok(Some(release_from_row(row)?)),
        None => Ok(None),
    }
}

async fn list_all_releases(pool: &SqlitePool) -> anyhow::Result<Vec<ReleaseSummary>> {
    let rows = sqlx::query(
        r#"
        SELECT version, channel, platform, arch, published_at,
               (SELECT COUNT(*) FROM assets WHERE release_version = releases.version) as asset_count
        FROM releases
        ORDER BY published_at DESC
        "#,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| ReleaseSummary {
            version: r.get("version"),
            channel: r.get("channel"),
            platform: r.get("platform"),
            arch: r.get("arch"),
            published_at: r.get("published_at"),
            asset_count: r.get::<i64, _>("asset_count") as usize,
        })
        .collect())
}

async fn get_release_by_version(
    pool: &SqlitePool,
    version: &str,
) -> anyhow::Result<Option<ReleaseInfo>> {
    let row = sqlx::query("SELECT * FROM releases WHERE version = ?")
        .bind(version)
        .fetch_optional(pool)
        .await?;

    match row {
        Some(row) => Ok(Some(release_from_row(row)?)),
        None => Ok(None),
    }
}

async fn store_release(pool: &SqlitePool, release: &ReleaseInfo) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;

    let assets_json = serde_json::to_string(&release.assets)?;

    // Upsert: `sign_release` / `upload_asset` re-store an existing release.
    sqlx::query(
        r#"
        INSERT INTO releases
            (version, channel, platform, arch, release_notes, published_at, signature, manifest_hash, assets_json)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(version) DO UPDATE SET
            channel = excluded.channel,
            platform = excluded.platform,
            arch = excluded.arch,
            release_notes = excluded.release_notes,
            published_at = excluded.published_at,
            signature = excluded.signature,
            manifest_hash = excluded.manifest_hash,
            assets_json = excluded.assets_json
        "#,
    )
    .bind(&release.version)
    .bind(&release.channel)
    .bind(&release.platform)
    .bind(&release.arch)
    .bind(&release.release_notes)
    .bind(release.published_at)
    .bind(&release.signature)
    .bind(&release.manifest_hash)
    .bind(&assets_json)
    .execute(&mut *tx)
    .await?;

    // Replace the asset rows so uploads cannot leave duplicates behind.
    sqlx::query("DELETE FROM assets WHERE release_version = ?")
        .bind(&release.version)
        .execute(&mut *tx)
        .await?;

    for asset in &release.assets {
        sqlx::query(
            r#"
            INSERT INTO assets (release_version, name, kind, size, sha256, url, delta_from)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&release.version)
        .bind(&asset.name)
        .bind(serde_json::to_string(&asset.kind)?)
        .bind(asset.size as i64)
        .bind(&asset.sha256)
        .bind(&asset.url)
        .bind(&asset.delta_from)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

fn release_from_row(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<ReleaseInfo> {
    let assets_json: String = row.get("assets_json");
    let assets: Vec<ReleaseAsset> = serde_json::from_str(&assets_json).with_context(|| {
        format!(
            "parse assets_json for release {}",
            row.get::<String, _>("version")
        )
    })?;

    Ok(ReleaseInfo {
        version: row.get("version"),
        channel: row.get("channel"),
        platform: row.get("platform"),
        arch: row.get("arch"),
        release_notes: row.get("release_notes"),
        published_at: row.get("published_at"),
        assets,
        signature: row.get("signature"),
        manifest_hash: row.get("manifest_hash"),
    })
}

// ---------------------------------------------------------------------------
// Signing
// ---------------------------------------------------------------------------

/// Sign `release` and fill in `signature` + `manifest_hash`.
///
/// Both halves (server and [`nemotron_update::UpdateClient`]) sign the same
/// canonical payload via [`ReleaseInfo::signing_payload`].
fn sign_release_info(release: &ReleaseInfo, private_key_pem: &str) -> anyhow::Result<ReleaseInfo> {
    let manifest_json = release.signing_payload()?;
    let signature = sign_data(&manifest_json, private_key_pem)?;
    let manifest_hash = hex::encode(Sha256::digest(&manifest_json));

    let mut signed = release.clone();
    signed.signature = general_purpose::STANDARD.encode(signature);
    signed.manifest_hash = manifest_hash;
    Ok(signed)
}

fn sign_data(data: &[u8], private_key_pem: &str) -> anyhow::Result<Vec<u8>> {
    // Parse PEM to get DER bytes
    let pem = pem_parse(private_key_pem).context("Parse PEM private key")?;
    let signing_key =
        SigningKey::from_pkcs8_der(pem.contents()).context("Create signing key from PKCS8 DER")?;
    let signature: Signature = signing_key.sign(data);
    Ok(signature.to_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use ed25519_dalek::Verifier;
    use ed25519_dalek::pkcs8::EncodePrivateKey;

    fn sample_release() -> ReleaseInfo {
        ReleaseInfo {
            version: "1.2.3".to_string(),
            channel: "stable".to_string(),
            platform: "linux".to_string(),
            arch: "x86_64".to_string(),
            release_notes: "notes".to_string(),
            published_at: chrono::Utc::now(),
            assets: vec![ReleaseAsset {
                name: "nemotron".to_string(),
                kind: AssetKind::Binary,
                size: 42,
                sha256: "deadbeef".to_string(),
                url: "/api/v1/releases/1.2.3/assets/nemotron".to_string(),
                delta_from: None,
            }],
            signature: String::new(),
            manifest_hash: String::new(),
        }
    }

    #[test]
    fn admin_auth_is_constant_time_and_disabled_without_token() {
        let mut headers = HeaderMap::new();
        assert!(matches!(
            verify_admin(&headers, "secret"),
            Err(AuthFailure::Unauthorized)
        ));

        headers.insert("x-admin-token", HeaderValue::from_static("secret"));
        assert!(verify_admin(&headers, "secret").is_ok());

        headers.insert("x-admin-token", HeaderValue::from_static("wrong"));
        assert!(matches!(
            verify_admin(&headers, "secret"),
            Err(AuthFailure::Unauthorized)
        ));

        // No configured token => write endpoints are disabled, not open.
        assert!(matches!(
            verify_admin(&headers, ""),
            Err(AuthFailure::NotConfigured)
        ));
    }

    #[test]
    fn rejects_path_traversal_components() {
        assert!(safe_component("nemotron-1.0.0"));
        assert!(!safe_component(""));
        assert!(!safe_component("."));
        assert!(!safe_component(".."));
        assert!(!safe_component("../etc/passwd"));
        assert!(!safe_component("a/b"));
        assert!(!safe_component("a\\b"));
    }

    #[test]
    fn signing_payload_ignores_signature_fields() {
        let mut release = sample_release();
        release.signature = "SIGNATURE-PLACEHOLDER".to_string();
        release.manifest_hash = "HASH-PLACEHOLDER".to_string();
        let first = release.signing_payload().expect("payload");

        release.signature = "different".to_string();
        release.manifest_hash = "also-different".to_string();
        let second = release.signing_payload().expect("payload");

        assert_eq!(first, second);
        let text = String::from_utf8(first).expect("utf8");
        assert!(!text.contains("SIGNATURE-PLACEHOLDER"));
        assert!(!text.contains("HASH-PLACEHOLDER"));
    }

    #[test]
    fn sign_data_roundtrips() {
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let der = signing_key.to_pkcs8_der().expect("encode der");
        let pem = pem::encode(&pem::Pem::new("PRIVATE KEY", der.as_bytes().to_vec()));

        let release = sample_release();
        let signed = sign_release_info(&release, &pem).expect("sign");

        let payload = signed.signing_payload().expect("payload");
        let signature = general_purpose::STANDARD
            .decode(&signed.signature)
            .expect("base64");
        let signature = Signature::from_slice(&signature).expect("signature");

        signing_key
            .verifying_key()
            .verify(&payload, &signature)
            .expect("verify");

        assert_eq!(signed.manifest_hash, hex::encode(Sha256::digest(&payload)));
        // The original release must not be mutated.
        assert!(release.signature.is_empty());
    }
}
