use crate::actions;
use crate::config::{Config, expand_tilde};
use crate::db::IndexDb;
use crate::indexer::{ScanProgress, scan_all_tiers, scan_specific_path, scan_tier};
use crate::ipc::{RpcHandler, run_ipc_server};
use crate::models::{IndexStatus, IndexTier, RpcRequest, RpcResponse, TierStatus};
use crate::watcher::{FsWatcherHandle, start_watcher};
use anyhow::Result;
use chrono::Utc;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::{error, info};

struct DaemonState {
    db: Arc<Mutex<IndexDb>>,
    read_db: Mutex<IndexDb>,
    config: Mutex<Config>,
    config_path: PathBuf,
    progress: ScanProgress,
    startup_scan_active: AtomicBool,
    watcher: Mutex<Option<FsWatcherHandle>>,
}

impl DaemonState {
    fn current_config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    fn restart_watcher(&self) -> Result<()> {
        let mut guard = self.watcher.lock().unwrap();
        if let Some(old) = guard.take() {
            old.stop();
        }
        let cfg = self.current_config();
        let handle = start_watcher(Arc::clone(&self.db), cfg)?;
        *guard = Some(handle);
        Ok(())
    }

    fn trigger_tier_scan(self: &Arc<Self>, tier: IndexTier, force_full: bool) -> bool {
        let flag = self.progress.tier_flag(tier);
        if flag
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        let state = Arc::clone(self);
        std::thread::spawn(move || {
            let cfg = state.current_config();
            if let Err(e) = scan_tier(&state.db, &cfg, tier, force_full, &state.progress) {
                error!("Tier [{}] scan failed: {e}", tier.as_str());
            }
        });
        true
    }

    fn trigger_all_tiers_scan(self: &Arc<Self>, force_full: bool, respect_cold_schedule: bool) -> bool {
        if self.progress.is_any_indexing()
            || self
                .startup_scan_active
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return false;
        }
        let state = Arc::clone(self);
        std::thread::spawn(move || {
            let cfg = state.current_config();
            let now = Utc::now().timestamp();
            state.progress.scanned_count.store(0, Ordering::SeqCst);

            for tier in IndexTier::ALL {
                let tc = cfg.tiers.get(tier);
                if respect_cold_schedule && tier == IndexTier::Cold && tc.enabled {
                    let last = state
                        .read_db
                        .lock()
                        .unwrap()
                        .tier_last_scan_at(IndexTier::Cold)
                        .ok()
                        .flatten();
                    if let Some(ts) = last {
                        if tc.interval_secs == 0 || (now - ts) < tc.interval_secs as i64 {
                            info!(
                                "Skipping Cold tier startup scan (last scanned {}s ago; interval={}s)",
                                now - ts,
                                tc.interval_secs
                            );
                            continue;
                        }
                    }
                }
                if let Err(e) = scan_tier(&state.db, &cfg, tier, force_full, &state.progress) {
                    error!("Tier [{}] scan failed: {e}", tier.as_str());
                }
            }
            state.startup_scan_active.store(false, Ordering::SeqCst);
        });
        true
    }

    fn trigger_path_scan(self: &Arc<Self>, path: PathBuf, force_full: bool) -> bool {
        let cfg = self.current_config();
        let expanded = expand_tilde(&path);
        let tier = cfg.tier_router().tier_for_path(&expanded).unwrap_or(IndexTier::Warm);
        let flag = self.progress.tier_flag(tier);
        if flag
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        let state = Arc::clone(self);
        std::thread::spawn(move || {
            if let Err(e) = scan_specific_path(&state.db, &cfg, &expanded, force_full, &state.progress) {
                error!("Path scan failed for {}: {e}", expanded.display());
            }
        });
        true
    }

    fn status(&self) -> Result<IndexStatus> {
        let cfg = self.current_config();
        let now = Utc::now().timestamp();
        let (stats, tier_statuses) = {
            let guard = self.read_db.lock().unwrap();
            let stats = guard.stats()?;
            let mut tiers = Vec::with_capacity(3);
            for tier in IndexTier::ALL {
                let tc = cfg.tiers.get(tier);
                let ts = guard.tier_stats(tier)?;
                let next_scan_at = if tc.enabled && tc.interval_secs > 0 {
                    Some(ts.last_scan_at.unwrap_or(now) + tc.interval_secs as i64)
                } else {
                    None
                };
                tiers.push(TierStatus {
                    tier,
                    enabled: tc.enabled,
                    indexing: self.progress.is_tier_indexing(tier),
                    realtime_watch: tc.realtime_watch,
                    sync_mode: tc.sync_mode,
                    interval_secs: tc.interval_secs,
                    index_content: cfg.content_enabled_for_tier(tier),
                    roots: cfg
                        .resolved_roots_for_tier(tier)
                        .into_iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect(),
                    entries_count: ts.entries_count,
                    files_count: ts.files_count,
                    content_indexed_count: ts.content_indexed_count,
                    last_scan_at: ts.last_scan_at,
                    last_scan_duration_ms: ts.last_scan_duration_ms,
                    next_scan_at,
                });
            }
            (stats, tiers)
        };

        Ok(IndexStatus {
            daemon_running: true,
            indexing: self.progress.is_any_indexing()
                || self.startup_scan_active.load(Ordering::Relaxed),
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
            tiers: tier_statuses,
            last_scan_completed_at: stats.last_scan_completed_at,
            last_scan_duration_ms: stats.last_scan_duration_ms,
            current_scan_scanned: self.progress.scanned_count.load(Ordering::Relaxed),
            socket_path: cfg.socket_path().to_string_lossy().to_string(),
            db_path: cfg.db_path().to_string_lossy().to_string(),
            config_path: self.config_path.to_string_lossy().to_string(),
        })
    }

    fn handle_rpc(self: &Arc<Self>, req: RpcRequest) -> RpcResponse {
        match req {
            RpcRequest::Ping => RpcResponse::ok(json!({ "pong": true })),
            RpcRequest::Status => match self.status() {
                Ok(st) => RpcResponse::ok(st),
                Err(e) => RpcResponse::err(e.to_string()),
            },
            RpcRequest::Search(q) => {
                let guard = self.read_db.lock().unwrap();
                match guard.search(&q) {
                    Ok(res) => RpcResponse::ok(res),
                    Err(e) => RpcResponse::err(e.to_string()),
                }
            }
            RpcRequest::RecentChanges(q) => {
                let guard = self.read_db.lock().unwrap();
                match guard.recent_changes(&q) {
                    Ok(events) => RpcResponse::ok(events),
                    Err(e) => RpcResponse::err(e.to_string()),
                }
            }
            RpcRequest::GetFileInfo { path } => {
                let guard = self.read_db.lock().unwrap();
                match guard.get_file_info(&path) {
                    Ok(Some(info)) => RpcResponse::ok(info),
                    Ok(None) => RpcResponse::err(format!("File not found in index: {path}")),
                    Err(e) => RpcResponse::err(e.to_string()),
                }
            }
            RpcRequest::GetPreview { path, max_chars } => {
                let guard = self.read_db.lock().unwrap();
                match guard.get_text_preview(&path, max_chars) {
                    Ok(preview) => RpcResponse::ok(json!({ "preview": preview })),
                    Err(e) => RpcResponse::err(e.to_string()),
                }
            }
            RpcRequest::OpenFile { path, app } => match actions::open_file(&path, app.as_deref()) {
                Ok(resolved) => RpcResponse::ok(json!({ "opened": resolved })),
                Err(e) => RpcResponse::err(e.to_string()),
            },
            RpcRequest::RevealInFinder { path } => match actions::reveal_in_finder(&path) {
                Ok(resolved) => RpcResponse::ok(json!({ "revealed": resolved })),
                Err(e) => RpcResponse::err(e.to_string()),
            },
            RpcRequest::OpenInTerminal { path } => match actions::open_in_terminal(&path) {
                Ok(resolved) => RpcResponse::ok(json!({ "opened_terminal": resolved })),
                Err(e) => RpcResponse::err(e.to_string()),
            },
            RpcRequest::Reindex { path, tier, full } => {
                let started = if let Some(p) = path {
                    self.trigger_path_scan(PathBuf::from(p), full)
                } else if let Some(t) = tier {
                    self.trigger_tier_scan(t, full)
                } else {
                    self.trigger_all_tiers_scan(full, false)
                };
                RpcResponse::ok(json!({
                    "started": started,
                    "tier": tier.map(|t| t.as_str()),
                    "full": full,
                    "message": if started { "Indexing started" } else { "Indexing already in progress" }
                }))
            }
            RpcRequest::GetConfig => RpcResponse::ok(self.current_config()),
            RpcRequest::UpdateConfig(new_cfg) => {
                if let Err(e) = new_cfg.save(Some(&self.config_path)) {
                    return RpcResponse::err(format!("Failed to save config: {e}"));
                }
                *self.config.lock().unwrap() = new_cfg;
                if let Err(e) = self.restart_watcher() {
                    return RpcResponse::err(format!(
                        "Saved config, but failed to reload watcher: {e}"
                    ));
                }
                let state = Arc::clone(self);
                std::thread::spawn(move || {
                    let cfg = state.current_config();
                    if let Err(e) = scan_all_tiers(&state.db, &cfg, false, &state.progress) {
                        error!("Post-config-update scan failed: {e}");
                    }
                });
                RpcResponse::ok(json!({ "updated": true }))
            }
        }
    }
}

/// Periodic background scheduler checking each tier's `interval_secs` and running
/// incremental (Hot/Warm) or periodic full (Cold) sweeps automatically.
async fn run_tier_scheduler(state: Arc<DaemonState>) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    // Skip immediate first tick (startup scan already handles initial indexing)
    interval.tick().await;

    loop {
        interval.tick().await;
        if state.startup_scan_active.load(Ordering::Relaxed) {
            continue;
        }
        let cfg = state.current_config();
        let now = Utc::now().timestamp();

        for tier in IndexTier::ALL {
            let tc = cfg.tiers.get(tier);
            if !tc.enabled || tc.interval_secs == 0 {
                continue;
            }
            if cfg.resolved_roots_for_tier(tier).is_empty() {
                continue;
            }
            if state.progress.is_tier_indexing(tier) {
                continue;
            }

            let last_scan = {
                let guard = state.read_db.lock().unwrap();
                guard.tier_last_scan_at(tier).ok().flatten()
            };

            let is_due = match last_scan {
                Some(ts) => (now - ts) >= tc.interval_secs as i64,
                None => true,
            };

            if is_due {
                info!(
                    "Scheduled periodic scan triggered for tier [{}] (mode={}, interval={}s)",
                    tier.as_str(),
                    tc.sync_mode.as_str(),
                    tc.interval_secs
                );
                state.trigger_tier_scan(tier, false);
            }
        }
    }
}

pub async fn run_daemon(config_path: Option<&Path>, skip_initial_scan: bool) -> Result<()> {
    let resolved_cfg_path = config_path
        .map(PathBuf::from)
        .unwrap_or_else(Config::default_config_path);
    let cfg = Config::load_or_create(Some(&resolved_cfg_path))?;
    let data_dir = cfg.ensure_data_dir()?;

    // OS-enforced single-instance exclusive lock (prevents dual daemons & SQLite lock contention)
    let lock_path = data_dir.join("daemon.lock");
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    if lock_file.try_lock().is_err() {
        anyhow::bail!(
            "Another BetterIndex daemon already holds {}",
            lock_path.display()
        );
    }

    let db_path = cfg.db_path();
    let socket_path = cfg.socket_path();
    let pid_path = cfg.pid_path();

    let db = Arc::new(Mutex::new(IndexDb::open(&db_path)?));
    let read_db = Mutex::new(IndexDb::open_readonly(&db_path)?);
    let state = Arc::new(DaemonState {
        db,
        read_db,
        config: Mutex::new(cfg.clone()),
        config_path: resolved_cfg_path,
        progress: ScanProgress::default(),
        startup_scan_active: AtomicBool::new(false),
        watcher: Mutex::new(None),
    });

    let _ = std::fs::write(&pid_path, std::process::id().to_string());

    // Start FSEvents real-time watcher for realtime-enabled tiers (Hot/Warm)
    state.restart_watcher()?;

    // Initial scan: Hot -> Warm -> Cold (respecting Cold's periodic schedule if already fresh)
    if !skip_initial_scan {
        state.trigger_all_tiers_scan(false, true);
    }

    // Spawn periodic ELK-style tier scheduler
    let scheduler_handle = tokio::spawn(run_tier_scheduler(Arc::clone(&state)));

    info!(
        "BetterIndex daemon listening on {}",
        socket_path.display()
    );

    let state_for_rpc = Arc::clone(&state);
    let handler: RpcHandler = Arc::new(move |req| state_for_rpc.handle_rpc(req));

    let server_socket = socket_path.clone();
    let server_future = run_ipc_server(server_socket, handler);

    let res = tokio::select! {
        res = server_future => {
            scheduler_handle.abort();
            cleanup_runtime_files(&socket_path, &pid_path);
            res
        }
        _ = wait_for_shutdown_signal() => {
            info!("Received shutdown signal, cleaning up...");
            scheduler_handle.abort();
            if let Some(w) = state.watcher.lock().unwrap().take() {
                w.stop();
            }
            cleanup_runtime_files(&socket_path, &pid_path);
            Ok(())
        }
    };
    drop(lock_file);
    res
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn cleanup_runtime_files(socket_path: &Path, pid_path: &Path) {
    let _ = std::fs::remove_file(socket_path);
    let _ = std::fs::remove_file(pid_path);
}
