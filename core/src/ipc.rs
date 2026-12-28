use crate::models::{RpcRequest, RpcResponse};
use crate::private_fs::{self, RuntimeFileGuard};
use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tracing::debug;

pub type RpcHandler = Arc<dyn Fn(RpcRequest) -> RpcResponse + Send + Sync>;

pub async fn run_ipc_server(socket_path: PathBuf, handler: RpcHandler) -> Result<()> {
    if let Some(parent) = socket_path.parent() {
        private_fs::ensure_private_dir(parent)?;
    }

    if let Some(existing) = private_fs::own_socket(&socket_path)? {
        // Only a socket nobody listens on is stale; a busy or foreign listener is still in use
        match UnixStream::connect(&socket_path).await {
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
                private_fs::remove_if_same(&socket_path, &existing)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("Cannot tell whether {} is in use", socket_path.display())
                });
            }
            Ok(_) => bail!(
                "Another BetterIndex daemon is already running on {}",
                socket_path.display()
            ),
        }
    }

    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("Failed to bind Unix socket at {}", socket_path.display()))?;

    let bound = private_fs::own_socket(&socket_path)?
        .with_context(|| format!("Socket {} disappeared", socket_path.display()))?;
    // Declared after the listener, so the path is cleaned up while the socket is still open
    let _socket_guard = RuntimeFileGuard::new(&socket_path, bound.clone());

    // Restrict socket access to current user only
    private_fs::restrict_socket(&socket_path, &bound)?;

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

/// Refuse peers of other users, whatever the socket file's permissions allow.
fn require_peer(stream: &UnixStream, uid: u32) -> Result<()> {
    let peer = stream
        .peer_cred()
        .context("Failed to read peer credentials")?;
    if peer.uid() != uid {
        bail!("Rejected IPC peer with uid {}", peer.uid());
    }
    Ok(())
}

async fn handle_connection(stream: UnixStream, handler: RpcHandler) -> Result<()> {
    require_peer(&stream, private_fs::current_uid())?;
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

/// Error context for a request that was never sent, because nothing listens on the socket.
#[derive(Debug)]
struct DaemonUnreachable(PathBuf);

impl fmt::Display for DaemonUnreachable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Failed to connect to daemon socket at {}",
            self.0.display()
        )
    }
}

/// Whether a request failed because no daemon was there to receive it. Any other failure leaves open
/// whether the daemon has acted on the request.
pub fn is_daemon_unreachable(err: &anyhow::Error) -> bool {
    err.is::<DaemonUnreachable>()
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
        let stream = UnixStream::connect(&self.socket_path).await.map_err(|e| {
            let context = DaemonUnreachable(self.socket_path.clone());
            match e.kind() {
                ErrorKind::NotFound | ErrorKind::ConnectionRefused => {
                    anyhow::Error::new(e).context(context)
                }
                _ => anyhow::Error::new(e).context(context.to_string()),
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn peers_of_other_users_are_refused() {
        let (a, _b) = UnixStream::pair().unwrap();
        let uid = private_fs::current_uid();
        assert!(require_peer(&a, uid).is_ok());
        assert!(require_peer(&a, uid.wrapping_add(1)).is_err());
    }
}
