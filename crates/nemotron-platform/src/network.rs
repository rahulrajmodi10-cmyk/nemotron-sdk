//! Network abstraction

use anyhow::Result;
use async_trait::async_trait;
use reqwest::Client;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("Connection failed: {0}")]
    ConnectionFailed(String),

    #[error("Timeout: {0}")]
    Timeout(String),

    #[error("HTTP error: {0}")]
    HttpError(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Platform network operations
#[async_trait]
pub trait PlatformNetwork: Send + Sync {
    async fn get(
        &self,
        url: &str,
        headers: Option<HashMap<String, String>>,
    ) -> Result<String, NetworkError>;
    async fn post(
        &self,
        url: &str,
        body: &[u8],
        headers: Option<HashMap<String, String>>,
    ) -> Result<String, NetworkError>;
    async fn download(&self, url: &str, dest: &std::path::Path) -> Result<u64, NetworkError>; // Returns bytes downloaded
}

/// Default implementation using reqwest
#[derive(Default)]
pub struct DefaultNetwork {
    client: Client,
}

impl DefaultNetwork {
    pub fn new() -> Result<Self, NetworkError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| NetworkError::ConnectionFailed(e.to_string()))?;
        Ok(Self { client })
    }
}

#[async_trait]
impl PlatformNetwork for DefaultNetwork {
    async fn get(
        &self,
        url: &str,
        headers: Option<HashMap<String, String>>,
    ) -> Result<String, NetworkError> {
        let mut req = self.client.get(url);
        if let Some(h) = headers {
            for (k, v) in h {
                req = req.header(k, v);
            }
        }
        let resp = req
            .send()
            .await
            .map_err(|e| NetworkError::ConnectionFailed(e.to_string()))?;
        resp.text()
            .await
            .map_err(|e| NetworkError::HttpError(e.to_string()))
    }

    async fn post(
        &self,
        url: &str,
        body: &[u8],
        headers: Option<HashMap<String, String>>,
    ) -> Result<String, NetworkError> {
        let mut req = self.client.post(url).body(body.to_vec());
        if let Some(h) = headers {
            for (k, v) in h {
                req = req.header(k, v);
            }
        }
        let resp = req
            .send()
            .await
            .map_err(|e| NetworkError::ConnectionFailed(e.to_string()))?;
        resp.text()
            .await
            .map_err(|e| NetworkError::HttpError(e.to_string()))
    }

    async fn download(&self, url: &str, dest: &std::path::Path) -> Result<u64, NetworkError> {
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| NetworkError::ConnectionFailed(e.to_string()))?;

        let _total_size = resp.content_length().unwrap_or(0);
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| NetworkError::HttpError(e.to_string()))?;

        use tokio::fs::File;
        use tokio::io::AsyncWriteExt;

        let mut file = File::create(dest).await.map_err(NetworkError::Io)?;
        file.write_all(&bytes).await.map_err(NetworkError::Io)?;
        file.flush().await.map_err(NetworkError::Io)?;
        Ok(bytes.len() as u64)
    }
}

/// Get platform-appropriate network handler
pub fn platform_network() -> Result<Box<dyn PlatformNetwork>, NetworkError> {
    Ok(Box::new(DefaultNetwork::new()?))
}
