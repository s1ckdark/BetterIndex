use crate::l10n::{TierFilter, UiSearchMode};
use anyhow::{Context, Result, bail};
use betterindex::config::Config;
use betterindex::models::{
    ChangeEvent, IndexStatus, IndexTier, RecentChangesQuery, RpcRequest, RpcResponse, SearchMode,
    SearchQuery, SearchResponse,
};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone)]
pub struct DaemonClient {
    socket_path: PathBuf,
}

impl DaemonClient {
    pub fn new() -> Self {
        let socket_path = Config::load_or_create(None)
            .map(|c| c.socket_path())
            .unwrap_or_else(|_| {
                dirs::data_local_dir()
                    .unwrap_or_else(|| {
                        dirs::home_dir()
                            .unwrap_or_else(|| PathBuf::from("."))
                            .join(".local")
                            .join("share")
                    })
                    .join("BetterIndex")
                    .join("betterindex.sock")
            });
        Self { socket_path }
    }

    pub fn ping(&self) -> bool {
        self.call_raw(&RpcRequest::Ping).is_ok()
    }

    pub fn call_raw(&self, req: &RpcRequest) -> Result<serde_json::Value> {
        let mut stream = UnixStream::connect(&self.socket_path).with_context(|| {
            format!(
                "Failed to connect to BetterIndex daemon at {}",
                self.socket_path.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

        let mut payload = serde_json::to_string(req)?;
        payload.push('\n');
        stream.write_all(payload.as_bytes())?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            bail!("Daemon closed IPC socket without response");
        }

        let resp: RpcResponse =
            serde_json::from_str(line.trim()).context("Failed to decode daemon response")?;
        match resp {
            RpcResponse::Success { result } => Ok(result),
            RpcResponse::Error { error } => bail!("{error}"),
        }
    }

    pub fn call<T: DeserializeOwned>(&self, req: &RpcRequest) -> Result<T> {
        let val = self.call_raw(req)?;
        serde_json::from_value(val).context("Failed to deserialize RPC payload")
    }

    pub fn status(&self) -> Result<IndexStatus> {
        self.call(&RpcRequest::Status)
    }

    pub fn search(
        &self,
        query: &str,
        mode: UiSearchMode,
        tier_filter: TierFilter,
        limit: usize,
    ) -> Result<SearchResponse> {
        let core_mode = match mode {
            UiSearchMode::Name => SearchMode::Name,
            UiSearchMode::Content => SearchMode::Content,
            _ => SearchMode::All,
        };
        let tiers = tier_filter.to_tier().into_iter().collect();
        self.call(&RpcRequest::Search(SearchQuery {
            query: query.to_string(),
            mode: core_mode,
            tiers,
            path_prefix: None,
            extensions: Vec::new(),
            modified_after: None,
            modified_before: None,
            directories_only: false,
            files_only: false,
            limit,
            include_snippets: true,
        }))
    }

    pub fn recent_changes(
        &self,
        limit: usize,
        tier_filter: TierFilter,
    ) -> Result<Vec<ChangeEvent>> {
        let tiers = tier_filter.to_tier().into_iter().collect();
        self.call(&RpcRequest::RecentChanges(RecentChangesQuery {
            since_ts: None,
            path_prefix: None,
            tiers,
            event_types: Vec::new(),
            limit,
        }))
    }

    pub fn get_preview(&self, path: &str, max_chars: usize) -> Option<String> {
        let ext = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let is_rich = matches!(
            ext.as_str(),
            "pdf" | "docx" | "xlsx" | "pptx" | "hwpx" | "odt" | "ods" | "odp" | "rtf"
        );

        if is_rich {
            if let Ok(val) = self.call_raw(&RpcRequest::GetPreview {
                path: path.to_string(),
                max_chars,
            }) {
                if let Some(text) = val.get("preview").and_then(|v| v.as_str()) {
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
        }

        // Fast direct read for local plain-text / code files
        let p = Path::new(path);
        let meta = fs::metadata(p).ok()?;
        if meta.is_dir() {
            return None;
        }
        let f = File::open(p).ok()?;
        let mut buf = Vec::with_capacity(6144);
        f.take(6144).read_to_end(&mut buf).ok()?;
        if buf.is_empty() || buf.contains(&0) {
            return None;
        }
        String::from_utf8(buf).ok()
    }

    pub fn get_config(&self) -> Result<Config> {
        self.call(&RpcRequest::GetConfig)
    }

    pub fn update_config(&self, cfg: Config) -> Result<()> {
        let _ = self.call_raw(&RpcRequest::UpdateConfig(cfg))?;
        Ok(())
    }

    pub fn reindex(&self, tier: Option<IndexTier>, full: bool) -> Result<()> {
        let _ = self.call_raw(&RpcRequest::Reindex {
            path: None,
            tier,
            full,
        })?;
        Ok(())
    }

    /// Ensure the background `betterindex daemon` is running (starting it if needed).
    pub fn ensure_daemon_running(&self) -> bool {
        if self.ping() {
            return true;
        }

        // Prefer systemd --user if installed
        if is_systemd_service_installed() {
            let _ = Command::new("systemctl")
                .args(["--user", "start", "betterindex.service"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        } else if let Some(bin) = resolve_betterindex_binary() {
            let _ = Command::new(bin)
                .arg("daemon")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }

        for _ in 0..25 {
            std::thread::sleep(Duration::from_millis(120));
            if self.ping() {
                return true;
            }
        }
        false
    }
}

/// Locate the sibling or installed `betterindex` core CLI binary.
pub fn resolve_betterindex_binary() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("betterindex");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    let mut candidates = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local/bin/betterindex"));
    }
    candidates.push(PathBuf::from("/usr/local/bin/betterindex"));
    candidates.push(PathBuf::from("/usr/bin/betterindex"));

    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }

    // Fallback: look up on PATH
    if let Ok(out) = Command::new("which").arg("betterindex").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }

    None
}

pub fn mcp_config_json() -> String {
    let bin = resolve_betterindex_binary()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "betterindex".to_string());
    let snippet = json!({
        "mcpServers": {
            "betterindex": {
                "command": bin,
                "args": ["mcp"]
            }
        }
    });
    serde_json::to_string_pretty(&snippet).unwrap_or_default()
}

pub fn systemd_unit_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        })
        .join("systemd")
        .join("user")
        .join("betterindex.service")
}

pub fn is_systemd_service_installed() -> bool {
    systemd_unit_path().exists()
        || Path::new("/usr/lib/systemd/user/betterindex.service").exists()
}

pub fn set_systemd_service(enabled: bool) -> String {
    let Some(bin) = resolve_betterindex_binary() else {
        return "Could not locate betterindex binary".to_string();
    };
    let subcmd = if enabled {
        "install-agent"
    } else {
        "uninstall-agent"
    };
    match Command::new(bin).arg(subcmd).output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !stdout.is_empty() {
                stdout
            } else if !stderr.is_empty() {
                stderr
            } else if enabled {
                "systemd --user service enabled".to_string()
            } else {
                "systemd --user service disabled".to_string()
            }
        }
        Err(e) => format!("Failed to update systemd service: {e}"),
    }
}

pub fn autostart_desktop_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        })
        .join("autostart")
        .join("com.betterindex.app.desktop")
}

pub fn is_desktop_autostart_enabled() -> bool {
    autostart_desktop_path().exists()
}

pub fn set_desktop_autostart(enabled: bool) -> Result<()> {
    let path = autostart_desktop_path();
    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "betterindex-app".to_string());
        let escaped_exe = if exe.contains(' ') {
            format!("\"{exe}\"")
        } else {
            exe
        };
        let content = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=BetterIndex\n\
             Comment=Spotlight-fast tiered file indexer & quick launcher\n\
             Exec={escaped_exe} --background\n\
             Icon=com.betterindex.app\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n"
        );
        fs::write(&path, content)?;
    } else if path.exists() {
        fs::remove_file(&path)?;
    }
    Ok(())
}
