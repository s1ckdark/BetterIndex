use crate::config::{Config, TierRouter};
use crate::db::IndexDb;
use crate::indexer::{ExclusionMatcher, build_record_from_path};
use crate::models::{ChangeKind, IndexTier};
use anyhow::Result;
use ignore::WalkBuilder;
use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

#[derive(Debug, Clone)]
struct PendingEvent {
    kind: ChangeKind,
    tier: IndexTier,
    old_path: Option<PathBuf>,
}

pub struct FsWatcherHandle {
    watcher: Arc<Mutex<Option<RecommendedWatcher>>>,
    stop_tx: mpsc::Sender<()>,
}

impl FsWatcherHandle {
    pub fn stop(self) {
        let _ = self.stop_tx.send(());
        if let Ok(mut guard) = self.watcher.lock() {
            let _ = guard.take();
        }
    }
}

/// Register watches for a root directory.
/// - On macOS (`FSEvents`), a single recursive kernel stream is registered per root.
/// - On Linux (`inotify`), we walk the tree skipping excluded directories (`.cache`, `node_modules`,
///   `.git`, `snap`, etc.) and non-realtime Cold subtrees so we don't exhaust `fs.inotify.max_user_watches`.
#[cfg(not(target_os = "macos"))]
fn watch_filtered_tree(
    watcher: &mut RecommendedWatcher,
    root: &Path,
    cfg: &Config,
    matcher: &ExclusionMatcher,
    router: &TierRouter,
) -> (usize, bool) {
    let mut watched_dirs = 0usize;
    let mut hit_watch_limit = false;

    let matcher_clone = matcher.clone();
    let router_clone = router.clone();
    let cfg_tiers = cfg.tiers.clone();
    let root_buf = root.to_path_buf();

    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false)
        .parents(false)
        .follow_links(false)
        .filter_entry(move |e| {
            let p = e.path();
            if p == root_buf.as_path() {
                return true;
            }
            if !e.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                return false;
            }
            if matcher_clone.is_excluded(p) {
                return false;
            }
            match router_clone.tier_for_path(p) {
                Some(tier) => {
                    let tc = cfg_tiers.get(tier);
                    tc.enabled && tc.realtime_watch
                }
                None => false,
            }
        })
        .build();

    for entry in walker.flatten() {
        let p = entry.path();
        if !entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
            continue;
        }
        match watcher.watch(p, RecursiveMode::NonRecursive) {
            Ok(()) => {
                watched_dirs += 1;
            }
            Err(err) => {
                let msg = err.to_string();
                let is_limit = matches!(err.kind, notify::ErrorKind::MaxFilesWatch)
                    || msg.contains("No space left on device")
                    || msg.contains("os error 28");
                if is_limit {
                    hit_watch_limit = true;
                    warn!(
                        "Linux inotify watch limit reached after {} directories (at {}). \
                         Increase with: sudo sysctl -w fs.inotify.max_user_watches=524288",
                        watched_dirs,
                        p.display()
                    );
                    break;
                }
                debug!("Skipped inotify watch on {}: {err}", p.display());
            }
        }
    }

    (watched_dirs, hit_watch_limit)
}

/// Start real-time filesystem watching (macOS FSEvents / Linux inotify) strictly for tiers with
/// `realtime_watch = true`. Events inside nested Cold (or non-realtime) directories are ignored
/// automatically via `TierRouter`.
pub fn start_watcher(db: Arc<Mutex<IndexDb>>, cfg: Config) -> Result<FsWatcherHandle> {
    let (ev_tx, ev_rx) = mpsc::channel::<notify::Result<Event>>();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();

    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = ev_tx.send(res);
    })?;

    let matcher_init = ExclusionMatcher::from_config(&cfg);
    let router_init = cfg.tier_router();
    let realtime_roots = TierRouter::realtime_watch_roots(&cfg);

    for (tier, root) in &realtime_roots {
        if matcher_init.is_forbidden(root) {
            warn!("Not watching protected root: {}", root.display());
            continue;
        }
        #[cfg(target_os = "macos")]
        {
            if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
                warn!(
                    "Failed to watch [{}] root {}: {e}",
                    tier.as_str(),
                    root.display()
                );
            } else {
                info!(
                    "Watching [{}] root via FSEvents: {}",
                    tier.as_str(),
                    root.display()
                );
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            let (count, hit_limit) =
                watch_filtered_tree(&mut watcher, root, &cfg, &matcher_init, &router_init);
            if count > 0 {
                info!(
                    "Watching [{}] root via inotify ({} dirs{}): {}",
                    tier.as_str(),
                    count,
                    if hit_limit {
                        ", watch limit reached"
                    } else {
                        ""
                    },
                    root.display()
                );
            } else {
                warn!(
                    "No directories watched for [{}] root {}",
                    tier.as_str(),
                    root.display()
                );
            }
            if hit_limit {
                break;
            }
        }
    }

    #[cfg(target_os = "macos")]
    let _ = (matcher_init, router_init);

    let watcher_arc = Arc::new(Mutex::new(Some(watcher)));
    let watcher_for_thread = Arc::clone(&watcher_arc);

    // Per-tier debounce windows so Hot updates feel instantaneous while Warm batches smoothly
    let hot_debounce = Duration::from_millis(cfg.tiers.hot.debounce_ms.clamp(50, 5000));
    let warm_debounce = Duration::from_millis(cfg.tiers.warm.debounce_ms.clamp(50, 10000));
    let cold_debounce = Duration::from_millis(cfg.tiers.cold.debounce_ms.clamp(50, 10000));

    std::thread::spawn(move || {
        let matcher = ExclusionMatcher::from_config(&cfg);
        let router = cfg.tier_router();

        let mut pending_by_tier: [HashMap<PathBuf, PendingEvent>; 3] =
            [HashMap::new(), HashMap::new(), HashMap::new()];
        let mut first_event_at: [Option<Instant>; 3] = [None, None, None];
        let debounces = [hot_debounce, warm_debounce, cold_debounce];

        loop {
            if stop_rx.try_recv().is_ok() {
                info!("Filesystem watcher stopping");
                break;
            }

            let any_pending = first_event_at.iter().any(|t| t.is_some());
            let timeout = if any_pending {
                Duration::from_millis(40)
            } else {
                Duration::from_millis(250)
            };

            match ev_rx.recv_timeout(timeout) {
                Ok(Ok(event)) => {
                    #[cfg(not(target_os = "macos"))]
                    register_new_linux_dirs(&event, &watcher_for_thread, &cfg, &matcher, &router);

                    ingest_notify_event(
                        event,
                        &cfg,
                        &matcher,
                        &router,
                        &mut pending_by_tier,
                        &mut first_event_at,
                    );
                }
                Ok(Err(err)) => {
                    warn!("Filesystem watch error: {err}");
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            for idx in 0..3 {
                if let Some(started) = first_event_at[idx] {
                    if started.elapsed() >= debounces[idx] || pending_by_tier[idx].len() >= 500 {
                        flush_pending(&db, &cfg, &matcher, &router, &mut pending_by_tier[idx]);
                        first_event_at[idx] = None;
                    }
                }
            }
        }

        #[cfg(target_os = "macos")]
        let _ = watcher_for_thread;
    });

    Ok(FsWatcherHandle {
        watcher: watcher_arc,
        stop_tx,
    })
}

/// On Linux (`inotify`), newly created or renamed directories need explicit watch registration
/// since we register `NonRecursive` watches to avoid consuming descriptors on excluded trees.
#[cfg(not(target_os = "macos"))]
fn register_new_linux_dirs(
    event: &Event,
    watcher_arc: &Arc<Mutex<Option<RecommendedWatcher>>>,
    cfg: &Config,
    matcher: &ExclusionMatcher,
    router: &TierRouter,
) {
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
    ) {
        return;
    }

    for path in &event.paths {
        if path.is_dir() && resolve_realtime_tier(path, cfg, matcher, router).is_some() {
            if let Ok(mut guard) = watcher_arc.lock() {
                if let Some(ref mut w) = *guard {
                    let _ = watch_filtered_tree(w, path, cfg, matcher, router);
                }
            }
        }
    }
}

fn tier_slot(tier: IndexTier) -> usize {
    match tier {
        IndexTier::Hot => 0,
        IndexTier::Warm => 1,
        IndexTier::Cold => 2,
    }
}

fn resolve_realtime_tier(
    path: &Path,
    cfg: &Config,
    matcher: &ExclusionMatcher,
    router: &TierRouter,
) -> Option<IndexTier> {
    if matcher.is_excluded(path) {
        return None;
    }
    let tier = router.tier_for_path(path)?;
    let tc = cfg.tiers.get(tier);
    if !tc.enabled || !tc.realtime_watch {
        return None;
    }
    Some(tier)
}

fn queue_event(
    path: PathBuf,
    kind: ChangeKind,
    old_path: Option<PathBuf>,
    tier: IndexTier,
    pending_by_tier: &mut [HashMap<PathBuf, PendingEvent>; 3],
    first_event_at: &mut [Option<Instant>; 3],
) {
    let slot = tier_slot(tier);
    let map = &mut pending_by_tier[slot];
    match kind {
        ChangeKind::Modified => {
            map.entry(path)
                .and_modify(|e| {
                    if e.kind == ChangeKind::Deleted {
                        e.kind = ChangeKind::Modified;
                    }
                })
                .or_insert(PendingEvent {
                    kind: ChangeKind::Modified,
                    tier,
                    old_path,
                });
        }
        _ => {
            map.insert(
                path,
                PendingEvent {
                    kind,
                    tier,
                    old_path,
                },
            );
        }
    }
    if first_event_at[slot].is_none() {
        first_event_at[slot] = Some(Instant::now());
    }
}

fn ingest_notify_event(
    event: Event,
    cfg: &Config,
    matcher: &ExclusionMatcher,
    router: &TierRouter,
    pending_by_tier: &mut [HashMap<PathBuf, PendingEvent>; 3],
    first_event_at: &mut [Option<Instant>; 3],
) {
    match event.kind {
        EventKind::Create(_) => {
            for path in event.paths {
                if let Some(tier) = resolve_realtime_tier(&path, cfg, matcher, router) {
                    queue_event(
                        path,
                        ChangeKind::Created,
                        None,
                        tier,
                        pending_by_tier,
                        first_event_at,
                    );
                }
            }
        }
        EventKind::Remove(_) => {
            for path in event.paths {
                if let Some(tier) = resolve_realtime_tier(&path, cfg, matcher, router) {
                    queue_event(
                        path,
                        ChangeKind::Deleted,
                        None,
                        tier,
                        pending_by_tier,
                        first_event_at,
                    );
                }
            }
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if event.paths.len() >= 2 => {
            let from = event.paths[0].clone();
            let to = event.paths[1].clone();
            if let Some(tier) = resolve_realtime_tier(&from, cfg, matcher, router) {
                queue_event(
                    from.clone(),
                    ChangeKind::Deleted,
                    None,
                    tier,
                    pending_by_tier,
                    first_event_at,
                );
            }
            if let Some(tier) = resolve_realtime_tier(&to, cfg, matcher, router) {
                // Neither the name nor the location of a protected source may reach the history.
                let old_path = (!matcher.is_forbidden(&from)).then_some(from);
                queue_event(
                    to,
                    ChangeKind::Renamed,
                    old_path,
                    tier,
                    pending_by_tier,
                    first_event_at,
                );
            }
        }
        EventKind::Modify(ModifyKind::Name(_)) => {
            for path in event.paths {
                if let Some(tier) = resolve_realtime_tier(&path, cfg, matcher, router) {
                    let kind = if path.exists() {
                        ChangeKind::Renamed
                    } else {
                        ChangeKind::Deleted
                    };
                    queue_event(path, kind, None, tier, pending_by_tier, first_event_at);
                }
            }
        }
        EventKind::Modify(_) => {
            for path in event.paths {
                if let Some(tier) = resolve_realtime_tier(&path, cfg, matcher, router) {
                    queue_event(
                        path,
                        ChangeKind::Modified,
                        None,
                        tier,
                        pending_by_tier,
                        first_event_at,
                    );
                }
            }
        }
        _ => {}
    }
}

fn flush_pending(
    db: &Arc<Mutex<IndexDb>>,
    cfg: &Config,
    matcher: &ExclusionMatcher,
    router: &TierRouter,
    pending: &mut HashMap<PathBuf, PendingEvent>,
) {
    if pending.is_empty() {
        return;
    }

    let drained: Vec<(PathBuf, PendingEvent)> = pending.drain().collect();
    let mut upserts = Vec::new();
    let mut deletes = Vec::new();
    let mut change_logs: Vec<(
        String,
        ChangeKind,
        IndexTier,
        Option<String>,
        Option<i64>,
        bool,
    )> = Vec::new();

    for (path, ev) in drained {
        if matcher.is_excluded(&path) {
            continue;
        }
        let path_str = path.to_string_lossy().to_string();
        let old_str = ev
            .old_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string());

        if !path.exists() {
            deletes.push(path);
            change_logs.push((path_str, ChangeKind::Deleted, ev.tier, old_str, None, false));
            continue;
        }

        if let Some(record) = build_record_from_path(&path, cfg, ev.tier, None, false) {
            let is_dir = record.is_dir;
            let size = Some(record.size);
            let event_kind = ev.kind;
            let tier = ev.tier;
            upserts.push(record);
            change_logs.push((path_str, event_kind, tier, old_str, size, is_dir));

            if is_dir && matches!(event_kind, ChangeKind::Created | ChangeKind::Renamed) {
                collect_subtree_records(&path, cfg, tier, matcher, router, &mut upserts);
            }
        }
    }

    let mut guard = db.lock().unwrap();
    for del_path in deletes {
        if let Err(e) = guard.delete_path_tree(&del_path) {
            warn!("Failed to delete {} from index: {e}", del_path.display());
        }
    }
    if !upserts.is_empty() {
        let count = upserts.len();
        if let Err(e) = guard.upsert_batch(&upserts, None) {
            warn!("Failed to upsert {count} real-time records: {e}");
        } else {
            debug!("Real-time indexed {count} changed entries");
        }
    }
    for (p, kind, tier, old, size, is_dir) in change_logs {
        if let Err(e) = guard.record_change_event(
            &p,
            kind,
            tier,
            old.as_deref(),
            size,
            is_dir,
            cfg.max_change_events,
        ) {
            warn!("Failed to record change event for {p}: {e}");
        }
    }
}

fn collect_subtree_records(
    dir: &Path,
    cfg: &Config,
    tier: IndexTier,
    matcher: &ExclusionMatcher,
    router: &TierRouter,
    out: &mut Vec<crate::db::UpsertRecord>,
) {
    let matcher_clone = matcher.clone();
    let router_clone = router.clone();
    let dir_clone = dir.to_path_buf();
    let walker = WalkBuilder::new(dir)
        .hidden(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false)
        .parents(false)
        .follow_links(false)
        .filter_entry(move |e| {
            let p = e.path();
            if p == dir_clone.as_path() {
                return true;
            }
            !matcher_clone.is_excluded(p) && router_clone.belongs_to_tier(p, tier)
        })
        .build();

    for entry in walker.flatten() {
        if entry.path() == dir {
            continue;
        }
        if let Some(rec) = build_record_from_path(entry.path(), cfg, tier, None, false) {
            out.push(rec);
        }
    }
}
