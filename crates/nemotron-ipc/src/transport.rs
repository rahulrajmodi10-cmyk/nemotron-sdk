//! Transport layer for IPC

use anyhow::{Context, Result};
use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

/// Transport trait for different communication channels
#[async_trait]
pub trait Transport: Send + Sync {
    async fn send(&mut self, data: &[u8]) -> Result<()>;
    async fn receive(&mut self) -> Result<Option<Vec<u8>>>;
    async fn close(&mut self) -> Result<()>;
}

/// Stdio transport (for CLI embedding)
pub struct StdioTransport {
    reader: BufReader<tokio::io::Stdin>,
    writer: BufWriter<tokio::io::Stdout>,
}

impl StdioTransport {
    pub fn new(stdin: tokio::io::Stdin, stdout: tokio::io::Stdout) -> Self {
        Self {
            reader: BufReader::new(stdin),
            writer: BufWriter::new(stdout),
        }
    }
}

#[async_trait]
impl Transport for StdioTransport {
    async fn send(&mut self, data: &[u8]) -> Result<()> {
        // Length-prefixed framing
        let len = (data.len() as u32).to_be_bytes();
        self.writer.write_all(&len).await.context("Write length")?;
        self.writer.write_all(data).await.context("Write data")?;
        self.writer.flush().await.context("Flush")?;
        Ok(())
    }

    async fn receive(&mut self) -> Result<Option<Vec<u8>>> {
        let mut len_bytes = [0u8; 4];
        let n = self.reader.read_exact(&mut len_bytes).await?;
        if n == 0 {
            return Ok(None);
        }

        let len = u32::from_be_bytes(len_bytes) as usize;
        if len > 10_000_000 {
            anyhow::bail!("Message too large: {} bytes", len);
        }

        let mut buf = vec![0u8; len];
        self.reader
            .read_exact(&mut buf)
            .await
            .context("Read message")?;
        Ok(Some(buf))
    }

    async fn close(&mut self) -> Result<()> {
        self.writer.flush().await?;
        Ok(())
    }
}

/// Unix domain socket transport
#[cfg(unix)]
pub struct UnixTransport {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: BufWriter<tokio::net::unix::OwnedWriteHalf>,
}

#[cfg(unix)]
impl UnixTransport {
    pub async fn connect(path: &str) -> Result<Self> {
        let stream = UnixStream::connect(path)
            .await
            .context("Connect to unix socket")?;
        let (reader, writer) = stream.into_split();
        Ok(Self {
            reader: BufReader::new(reader),
            writer: BufWriter::new(writer),
        })
    }

    pub async fn listen(path: &str) -> Result<UnixListener> {
        // Remove existing socket
        let _ = tokio::fs::remove_file(path).await;
        UnixListener::bind(path).context("Bind unix socket")
    }

    pub async fn accept(listener: &UnixListener) -> Result<Self> {
        let (stream, _) = listener.accept().await.context("Accept unix connection")?;
        let (reader, writer) = stream.into_split();
        Ok(Self {
            reader: BufReader::new(reader),
            writer: BufWriter::new(writer),
        })
    }
}

#[async_trait]
#[cfg(unix)]
impl Transport for UnixTransport {
    async fn send(&mut self, data: &[u8]) -> Result<()> {
        let len = (data.len() as u32).to_be_bytes();
        self.writer.write_all(&len).await.context("Write length")?;
        self.writer.write_all(data).await.context("Write data")?;
        self.writer.flush().await.context("Flush")?;
        Ok(())
    }

    async fn receive(&mut self) -> Result<Option<Vec<u8>>> {
        let mut len_bytes = [0u8; 4];
        let n = self.reader.read_exact(&mut len_bytes).await?;
        if n == 0 {
            return Ok(None);
        }

        let len = u32::from_be_bytes(len_bytes) as usize;
        if len > 10_000_000 {
            anyhow::bail!("Message too large: {} bytes", len);
        }

        let mut buf = vec![0u8; len];
        self.reader
            .read_exact(&mut buf)
            .await
            .context("Read message")?;
        Ok(Some(buf))
    }

    async fn close(&mut self) -> Result<()> {
        self.writer.flush().await?;
        Ok(())
    }
}

/// TCP transport
pub struct TcpTransport {
    reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: BufWriter<tokio::net::tcp::OwnedWriteHalf>,
}

impl TcpTransport {
    pub async fn connect(addr: &str) -> Result<Self> {
        let stream = TcpStream::connect(addr).await.context("Connect to TCP")?;
        stream.set_nodelay(true)?;
        let (reader, writer) = stream.into_split();
        Ok(Self {
            reader: BufReader::new(reader),
            writer: BufWriter::new(writer),
        })
    }

    pub async fn listen(addr: &str) -> Result<TcpListener> {
        TcpListener::bind(addr).await.context("Bind TCP listener")
    }

    pub async fn accept(listener: &TcpListener) -> Result<Self> {
        let (stream, _) = listener.accept().await.context("Accept TCP connection")?;
        stream.set_nodelay(true)?;
        let (reader, writer) = stream.into_split();
        Ok(Self {
            reader: BufReader::new(reader),
            writer: BufWriter::new(writer),
        })
    }
}

#[async_trait]
impl Transport for TcpTransport {
    async fn send(&mut self, data: &[u8]) -> Result<()> {
        let len = (data.len() as u32).to_be_bytes();
        self.writer.write_all(&len).await.context("Write length")?;
        self.writer.write_all(data).await.context("Write data")?;
        self.writer.flush().await.context("Flush")?;
        Ok(())
    }

    async fn receive(&mut self) -> Result<Option<Vec<u8>>> {
        let mut len_bytes = [0u8; 4];
        let n = self.reader.read_exact(&mut len_bytes).await?;
        if n == 0 {
            return Ok(None);
        }

        let len = u32::from_be_bytes(len_bytes) as usize;
        if len > 10_000_000 {
            anyhow::bail!("Message too large: {} bytes", len);
        }

        let mut buf = vec![0u8; len];
        self.reader
            .read_exact(&mut buf)
            .await
            .context("Read message")?;
        Ok(Some(buf))
    }

    async fn close(&mut self) -> Result<()> {
        self.writer.flush().await?;
        Ok(())
    }
}

/// Transport factory
#[derive(Clone, Debug)]
pub enum TransportType {
    Stdio,
    Unix(String), // socket path
    Tcp(String),  // host:port
}

impl TransportType {
    pub async fn connect(&self) -> Result<Box<dyn Transport>> {
        match self {
            TransportType::Stdio => {
                use tokio::io::{stdin, stdout};
                let reader = BufReader::new(stdin());
                let writer = BufWriter::new(stdout());
                Ok(Box::new(StdioTransport { reader, writer }))
            }
            TransportType::Unix(path) => Self::connect_unix(path).await,
            TransportType::Tcp(addr) => Ok(Box::new(TcpTransport::connect(addr).await?)),
        }
    }

    /// Server-side counterpart to [`connect`](Self::connect).
    ///
    /// TCP and Unix transports bind a listener and accept a single client;
    /// stdio simply attaches to the process streams.
    pub async fn accept(&self) -> Result<Box<dyn Transport>> {
        match self {
            TransportType::Stdio => self.connect().await,
            TransportType::Unix(path) => Self::accept_unix(path).await,
            TransportType::Tcp(addr) => {
                let listener = TcpTransport::listen(addr).await?;
                Ok(Box::new(TcpTransport::accept(&listener).await?))
            }
        }
    }

    #[cfg(unix)]
    async fn connect_unix(path: &str) -> Result<Box<dyn Transport>> {
        Ok(Box::new(UnixTransport::connect(path).await?))
    }

    #[cfg(not(unix))]
    async fn connect_unix(_path: &str) -> Result<Box<dyn Transport>> {
        anyhow::bail!("unix socket transport is not available on this platform")
    }

    #[cfg(unix)]
    async fn accept_unix(path: &str) -> Result<Box<dyn Transport>> {
        let listener = UnixTransport::listen(path).await?;
        Ok(Box::new(UnixTransport::accept(&listener).await?))
    }

    #[cfg(not(unix))]
    async fn accept_unix(_path: &str) -> Result<Box<dyn Transport>> {
        anyhow::bail!("unix socket transport is not available on this platform")
    }
}
