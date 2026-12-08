use crate::models::{RpcRequest, RpcResponse};
use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tracing::{debug, warn};

pub type RpcHandler = Arc<dyn Fn(RpcRequest) -> RpcResponse + Send + Sync>;

pub async fn run_ipc_server(socket_path: PathBuf, handler: RpcHandler) -> Result<()> {
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if socket_path.exists() {
        // Check if an active daemon is already listening on this socket
        if IpcClient::new(socket_path.clone()).ping().await {
            bail!(
                "Another BetterIndex daemon is already running on {}",
                socket_path.display()
            );
        }
        let _ = std::fs::remove_file(&socket_path);
    }

    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("Failed to bind Unix socket at {}", socket_path.display()))?;

    // Restrict socket access to current user only
    if let Err(e) = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600)) {
        warn!("Could not chmod socket: {e}");
    }

    loop {
        let (stream, _) = listener.accept().await?;
        let handler = Arc::clone(&handler);
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, handler).await {
                debug!("IPC client connection closed: {e}");
            }
        });
    }
}

async fn handle_connection(stream: UnixStream, handler: RpcHandler) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<RpcRequest>(trimmed) {
            Ok(req) => {
                let handler = Arc::clone(&handler);
                tokio::task::spawn_blocking(move || handler(req))
                    .await
                    .unwrap_or_else(|e| RpcResponse::err(format!("Handler task failed: {e}")))
            }
            Err(e) => RpcResponse::err(format!("Invalid RPC request JSON: {e}")),
        };

        let mut payload = serde_json::to_string(&response)?;
        payload.push('\n');
        write_half.write_all(payload.as_bytes()).await?;
        write_half.flush().await?;
    }

    Ok(())
}

#[derive(Clone)]
pub struct IpcClient {
    socket_path: PathBuf,
}

impl IpcClient {
    pub fn new(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn ping(&self) -> bool {
        self.call_raw(&RpcRequest::Ping).await.is_ok()
    }

    pub async fn call_raw(&self, req: &RpcRequest) -> Result<serde_json::Value> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .with_context(|| {
                format!(
                    "Failed to connect to daemon socket at {}",
                    self.socket_path.display()
                )
            })?;

        let (read_half, mut write_half) = stream.into_split();
        let mut line = serde_json::to_string(req)?;
        line.push('\n');
        write_half.write_all(line.as_bytes()).await?;
        write_half.flush().await?;

        let mut reader = BufReader::new(read_half);
        let mut resp_line = String::new();
        let n = reader.read_line(&mut resp_line).await?;
        if n == 0 {
            bail!("Daemon closed IPC connection without response");
        }

        let resp: RpcResponse = serde_json::from_str(resp_line.trim())
            .context("Failed to parse daemon RPC response")?;
        match resp {
            RpcResponse::Success { result } => Ok(result),
            RpcResponse::Error { error } => bail!("{error}"),
        }
    }

    pub async fn call<T: DeserializeOwned>(&self, req: &RpcRequest) -> Result<T> {
        let val = self.call_raw(req).await?;
        serde_json::from_value(val).context("Failed to decode RPC result payload")
    }
}
