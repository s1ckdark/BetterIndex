#[cfg(target_os = "macos")]
use anyhow::Context;
use anyhow::Result;
use betterindex::actions;
use betterindex::config::{Config, expand_tilde};
use betterindex::daemon::run_daemon;
use betterindex::db::IndexDb;
use betterindex::indexer::{ScanProgress, scan_all_tiers, scan_specific_path, scan_tier};
use betterindex::ipc::IpcClient;
use betterindex::mcp::McpServer;
use betterindex::models::{
    ChangeEvent, ChangeKind, IndexStatus, IndexTier, RecentChangesQuery, RpcRequest, SearchMode,
    SearchQuery, SearchResponse, TierStatus,
};
use betterindex::private_fs;
use betterindex::security::AccessPolicy;
use chrono::{DateTime, Local, Utc};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "betterindex",
    version,
    about = "Spotlight-fast macOS & Linux Hot/Warm/Cold file indexer, real-time change tracker, and MCP server"
)]
struct Cli {
    /// Custom config file path (defaults to ~/.config/betterindex/config.toml)
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliSearchMode {
    All,
    Name,
    Content,
}

impl From<CliSearchMode> for SearchMode {
    fn from(m: CliSearchMode) -> Self {
        match m {
            CliSearchMode::All => SearchMode::All,
            CliSearchMode::Name => SearchMode::Name,
            CliSearchMode::Content => SearchMode::Content,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliTier {
    Hot,
    Warm,
    Cold,
}

impl From<CliTier> for IndexTier {
    fn from(t: CliTier) -> Self {
        match t {
            CliTier::Hot => IndexTier::Hot,
            CliTier::Warm => IndexTier::Warm,
            CliTier::Cold => IndexTier::Cold,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Run the background indexing + real-time watcher + tier scheduler + Unix socket daemon
    Daemon {
        /// Skip initial scan on startup (only watch real-time events and periodic schedule)
        #[arg(long)]
        skip_initial_scan: bool,
    },
    /// Run the MCP server over stdio (for Claude Desktop, Cursor, Antigravity, etc.)
    Mcp,
    /// Search indexed files and contents
    Search {
        /// Query text (filename, path, Korean chosung, or content)
        #[arg(default_value = "")]
        query: String,
        #[arg(short, long, value_enum, default_value = "all")]
        mode: CliSearchMode,
        /// Filter by tier (repeatable: --tier hot --tier warm)
        #[arg(short, long, value_enum)]
        tier: Vec<CliTier>,
        #[arg(short, long)]
        path: Option<String>,
        #[arg(short, long)]
        ext: Vec<String>,
        #[arg(short, long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show recent real-time file change events
    Recent {
        /// Look back N minutes
        #[arg(short, long)]
        minutes: Option<i64>,
        #[arg(short, long, value_enum)]
        tier: Vec<CliTier>,
        #[arg(short, long)]
        path: Option<String>,
        #[arg(short, long, default_value_t = 30)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show daemon, Hot/Warm/Cold tiers, and index status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Run an immediate scan/reindex (by path, by tier, or all tiers)
    Reindex {
        /// Optional specific directory to reindex
        path: Option<PathBuf>,
        /// Reindex a specific tier only (hot, warm, cold)
        #[arg(short, long, value_enum)]
        tier: Option<CliTier>,
        /// Force a full re-validation scan instead of incremental diff
        #[arg(long)]
        full: bool,
    },
    /// Open a file with the OS default application (or a specified app)
    Open {
        path: String,
        #[arg(short, long)]
        app: Option<String>,
    },
    /// Reveal and select a file or folder in the file manager (Finder / Nautilus / Dolphin)
    Reveal { path: String },
    /// Open Terminal at a folder (or parent folder of a file)
    Terminal { path: String },
    /// Print ready-to-paste MCP client configuration JSON
    McpConfig,
    /// Install a login background service (macOS LaunchAgent / Linux systemd --user)
    InstallAgent,
    /// Remove the login background service (macOS LaunchAgent / Linux systemd --user)
    UninstallAgent,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // Always log to stderr so MCP stdio stdout stays 100% clean JSON-RPC
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cfg_path = cli.config.as_deref();

    match cli.command {
        Commands::Daemon { skip_initial_scan } => {
            run_daemon(cfg_path, skip_initial_scan).await?;
        }
        Commands::Mcp => {
            let server = McpServer::new(cfg_path)?;
            server.run_stdio().await?;
        }
        Commands::Search {
            query,
            mode,
            tier,
            path,
            ext,
            limit,
            json: as_json,
        } => {
            let cfg = Config::load_or_create(cfg_path)?;
            let ipc = IpcClient::new(cfg.socket_path());
            let req = SearchQuery {
                query,
                mode: mode.into(),
                tiers: tier.into_iter().map(IndexTier::from).collect(),
                path_prefix: path,
                extensions: ext,
                modified_after: None,
                modified_before: None,
                directories_only: false,
                files_only: false,
                limit,
                include_snippets: true,
            };

            let resp: SearchResponse = match ipc.call(&RpcRequest::Search(req.clone())).await {
                Ok(r) => r,
                Err(_) => {
                    let db = IndexDb::open_readonly(&cfg.db_path())?;
                    let policy = AccessPolicy::from_config(&cfg);
                    db.search_filtered(&req, &|p| policy.allows_indexed(p))?
                }
            };

            if as_json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
            } else {
                println!(
                    "Found {} results in {:.2}ms (index: {} entries)",
                    resp.hits.len(),
                    resp.elapsed_ms,
                    resp.total_indexed
                );
                for (i, hit) in resp.hits.iter().enumerate() {
                    let kind = if hit.is_dir { "DIR " } else { "FILE" };
                    println!(
                        "{:>2}. [{:<4}|{}|{}] {}  ({})",
                        i + 1,
                        hit.tier.as_str().to_uppercase(),
                        kind,
                        hit.match_source,
                        hit.path,
                        format_timestamp(hit.mtime)
                    );
                    if let Some(ref snip) = hit.snippet {
                        println!("    └─ {snip}");
                    }
                }
            }
        }
        Commands::Recent {
            minutes,
            tier,
            path,
            limit,
            json: as_json,
        } => {
            let cfg = Config::load_or_create(cfg_path)?;
            let ipc = IpcClient::new(cfg.socket_path());
            let q = RecentChangesQuery {
                since_ts: minutes.map(|m| Utc::now().timestamp() - m * 60),
                path_prefix: path,
                tiers: tier.into_iter().map(IndexTier::from).collect(),
                event_types: Vec::<ChangeKind>::new(),
                limit,
            };

            let events: Vec<ChangeEvent> =
                match ipc.call(&RpcRequest::RecentChanges(q.clone())).await {
                    Ok(ev) => ev,
                    Err(_) => {
                        let db = IndexDb::open_readonly(&cfg.db_path())?;
                        let policy = AccessPolicy::from_config(&cfg);
                        db.recent_changes_filtered(&q, &|p| policy.allows_indexed(p))?
                    }
                };

            if as_json {
                println!("{}", serde_json::to_string_pretty(&events)?);
            } else if events.is_empty() {
                println!("No recent file changes recorded.");
            } else {
                for ev in events {
                    println!(
                        "[{}] [{:<4}] {:<8} {}",
                        format_timestamp(ev.timestamp),
                        ev.tier.as_str().to_uppercase(),
                        ev.event_type.as_str().to_uppercase(),
                        ev.path
                    );
                }
            }
        }
        Commands::Status { json: as_json } => {
            let cfg = Config::load_or_create(cfg_path)?;
            let ipc = IpcClient::new(cfg.socket_path());
            let status: IndexStatus = match ipc.call(&RpcRequest::Status).await {
                Ok(st) => st,
                Err(_) => {
                    let db_path = cfg.db_path();
                    let (stats, tiers) = if db_path.exists() {
                        let db = IndexDb::open_readonly(&db_path)?;
                        let st = db.stats()?;
                        let mut ts_list = Vec::new();
                        for t in IndexTier::ALL {
                            let tc = cfg.tiers.get(t);
                            let ts = db.tier_stats(t)?;
                            ts_list.push(TierStatus {
                                tier: t,
                                enabled: tc.enabled,
                                indexing: false,
                                realtime_watch: tc.realtime_watch,
                                sync_mode: tc.sync_mode,
                                interval_secs: tc.interval_secs,
                                index_content: cfg.content_enabled_for_tier(t),
                                roots: cfg
                                    .resolved_roots_for_tier(t)
                                    .into_iter()
                                    .map(|p| p.to_string_lossy().to_string())
                                    .collect(),
                                entries_count: ts.entries_count,
                                files_count: ts.files_count,
                                content_indexed_count: ts.content_indexed_count,
                                last_scan_at: ts.last_scan_at,
                                last_scan_duration_ms: ts.last_scan_duration_ms,
                                next_scan_at: None,
                            });
                        }
                        (st, ts_list)
                    } else {
                        (Default::default(), Vec::new())
                    };
                    IndexStatus {
                        daemon_running: false,
                        indexing: false,
                        total_entries: stats.total_entries,
                        total_files: stats.total_files,
                        total_dirs: stats.total_dirs,
                        content_indexed_files: stats.content_indexed_files,
                        recent_changes_count: stats.recent_changes_count,
                        db_size_bytes: stats.db_size_bytes,
                        watched_roots: cfg
                            .resolved_roots()
                            .into_iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect(),
                        tiers,
                        last_scan_completed_at: stats.last_scan_completed_at,
                        last_scan_duration_ms: stats.last_scan_duration_ms,
                        current_scan_scanned: 0,
                        socket_path: cfg.socket_path().to_string_lossy().to_string(),
                        db_path: db_path.to_string_lossy().to_string(),
                        config_path: cfg_path
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_else(|| {
                                Config::default_config_path().to_string_lossy().to_string()
                            }),
                    }
                }
            };

            if as_json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "Daemon:   {}",
                    if status.daemon_running {
                        "running"
                    } else {
                        "stopped"
                    }
                );
                println!("Indexing: {}", status.indexing);
                println!(
                    "Entries:  {} ({} files, {} dirs, {} full-text indexed)",
                    status.total_entries,
                    status.total_files,
                    status.total_dirs,
                    status.content_indexed_files
                );
                println!("Changes:  {} events logged", status.recent_changes_count);
                println!(
                    "DB Size:  {:.2} MB ({})",
                    status.db_size_bytes as f64 / (1024.0 * 1024.0),
                    status.db_path
                );
                if !status.tiers.is_empty() {
                    println!("\nTiers (ELK Hot/Warm/Cold):");
                    for t in &status.tiers {
                        let sched = if t.interval_secs == 0 {
                            "manual".to_string()
                        } else if t.interval_secs >= 3600 {
                            format!("{}h", t.interval_secs / 3600)
                        } else {
                            format!("{}m", (t.interval_secs / 60).max(1))
                        };
                        println!(
                            "  - {:<4} | {:<8} | watch={:<3} | mode={:<13} | every={:<6} | fts={:<3} | entries={} | roots={}",
                            t.tier.as_str().to_uppercase(),
                            if t.enabled { "enabled" } else { "disabled" },
                            if t.realtime_watch { "on" } else { "off" },
                            t.sync_mode.as_str(),
                            sched,
                            if t.index_content { "on" } else { "off" },
                            t.entries_count,
                            if t.roots.is_empty() {
                                "(none)".to_string()
                            } else {
                                t.roots.join(", ")
                            }
                        );
                    }
                }
            }
        }
        Commands::Reindex { path, tier, full } => {
            let cfg = Config::load_or_create(cfg_path)?;
            let ipc = IpcClient::new(cfg.socket_path());
            let tier_opt = tier.map(IndexTier::from);
            // A relative path means the caller's directory, not the daemon's.
            let path = path
                .map(|p| std::path::absolute(expand_tilde(&p)))
                .transpose()?;
            if ipc.ping().await {
                let res = ipc
                    .call_raw(&RpcRequest::Reindex {
                        path: path.map(|p| p.to_string_lossy().to_string()),
                        tier: tier_opt,
                        full,
                    })
                    .await?;
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                cfg.ensure_data_dir()?;
                let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path())?));
                let progress = ScanProgress::default();
                let summary = if let Some(p) = path {
                    let target = AccessPolicy::from_config(&cfg).authorize(&p.to_string_lossy())?;
                    scan_specific_path(&db, &cfg, &target, full, &progress)?
                } else if let Some(t) = tier_opt {
                    scan_tier(&db, &cfg, t, full, &progress)?
                } else {
                    scan_all_tiers(&db, &cfg, full, &progress)?
                };
                println!(
                    "Indexed {} entries ({} updated, {} unchanged, {} pruned) in {}ms",
                    summary.scanned,
                    summary.updated,
                    summary.unchanged,
                    summary.pruned,
                    summary.duration_ms
                );
            }
        }
        Commands::Open { path, app } => {
            let resolved = actions::open_file(&path, app.as_deref())?;
            println!("Opened: {resolved}");
        }
        Commands::Reveal { path } => {
            let resolved = actions::reveal_in_finder(&path)?;
            #[cfg(target_os = "macos")]
            println!("Revealed in Finder: {resolved}");
            #[cfg(not(target_os = "macos"))]
            println!("Revealed in file manager: {resolved}");
        }
        Commands::Terminal { path } => {
            let resolved = actions::open_in_terminal(&path)?;
            println!("Opened Terminal at: {resolved}");
        }
        Commands::McpConfig => {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| "betterindex".to_string());
            let snippet = json!({
                "mcpServers": {
                    "betterindex": {
                        "command": exe,
                        "args": ["mcp"]
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&snippet)?);
        }
        Commands::InstallAgent => {
            install_launch_agent()?;
        }
        Commands::UninstallAgent => {
            uninstall_launch_agent()?;
        }
    }

    Ok(())
}

fn format_timestamp(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| ts.to_string())
}

#[cfg(target_os = "macos")]
fn launch_agent_plist_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("Could not resolve home directory")?;
    Ok(home
        .join("Library")
        .join("LaunchAgents")
        .join("com.betterindex.daemon.plist"))
}

#[cfg(target_os = "macos")]
fn install_launch_agent() -> Result<()> {
    let plist_path = launch_agent_plist_path()?;
    if let Some(parent) = plist_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let exe = std::env::current_exe()?.to_string_lossy().to_string();
    let cfg = Config::load_or_create(None)?;
    let log_dir = cfg.ensure_data_dir()?;
    let log_path = log_dir.join("daemon.log");
    private_fs::open_private_file(&log_path)?; // launchd would create it world-readable
    let log_path = log_path.to_string_lossy().to_string();

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.betterindex.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>daemon</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{log_path}</string>
    <key>StandardErrorPath</key>
    <string>{log_path}</string>
</dict>
</plist>
"#
    );

    std::fs::write(&plist_path, plist)?;
    let _ = std::process::Command::new("launchctl")
        .args(["unload", &plist_path.to_string_lossy()])
        .output();
    let out = std::process::Command::new("launchctl")
        .args(["load", "-w", &plist_path.to_string_lossy()])
        .output()?;

    if out.status.success() {
        println!("Installed & started LaunchAgent: {}", plist_path.display());
    } else {
        println!(
            "Wrote LaunchAgent plist at {}, launchctl output: {}",
            plist_path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn uninstall_launch_agent() -> Result<()> {
    let plist_path = launch_agent_plist_path()?;
    if plist_path.exists() {
        let _ = std::process::Command::new("launchctl")
            .args(["unload", "-w", &plist_path.to_string_lossy()])
            .output();
        std::fs::remove_file(&plist_path)?;
        println!("Removed LaunchAgent: {}", plist_path.display());
    } else {
        println!("LaunchAgent not installed.");
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn systemd_user_unit_path() -> Result<PathBuf> {
    let base = dirs::config_dir().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
    });
    Ok(base
        .join("systemd")
        .join("user")
        .join("betterindex.service"))
}

#[cfg(not(target_os = "macos"))]
fn install_launch_agent() -> Result<()> {
    let unit_path = systemd_user_unit_path()?;
    if let Some(parent) = unit_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let exe = std::env::current_exe()?.to_string_lossy().to_string();
    let cfg = Config::load_or_create(None)?;
    let log_dir = cfg.ensure_data_dir()?;
    let log_path = log_dir.join("daemon.log");
    private_fs::open_private_file(&log_path)?; // systemd would create it world-readable
    let log_path = log_path.to_string_lossy().to_string();

    let escaped_exe = if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe
    };

    let unit = format!(
        r#"[Unit]
Description=BetterIndex Tiered File Indexer & MCP Daemon
After=default.target

[Service]
Type=simple
ExecStart={escaped_exe} daemon
Restart=on-failure
RestartSec=3
StandardOutput=append:{log_path}
StandardError=append:{log_path}

[Install]
WantedBy=default.target
"#
    );

    std::fs::write(&unit_path, unit)?;

    let reload = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .output();
    let enable = std::process::Command::new("systemctl")
        .args(["--user", "enable", "--now", "betterindex.service"])
        .output();

    match (reload, enable) {
        (Ok(_), Ok(out)) if out.status.success() => {
            println!(
                "Installed & started systemd user service: {}",
                unit_path.display()
            );
        }
        (_, Ok(out)) => {
            println!(
                "Wrote systemd user unit at {}, systemctl output: {}",
                unit_path.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        _ => {
            println!(
                "Wrote systemd user unit at {} (systemctl --user not active in current session).",
                unit_path.display()
            );
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn uninstall_launch_agent() -> Result<()> {
    let unit_path = systemd_user_unit_path()?;
    if unit_path.exists() {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "disable", "--now", "betterindex.service"])
            .output();
        std::fs::remove_file(&unit_path)?;
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
        println!("Removed systemd user service: {}", unit_path.display());
    } else {
        println!("systemd user service not installed.");
    }
    Ok(())
}
