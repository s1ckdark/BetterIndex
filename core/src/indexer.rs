use crate::config::{Config, TierRouter};
use crate::db::{ExistingFileMeta, IndexDb, UpsertRecord};
use crate::extract::{classify_document, extract_document_text};
use crate::models::{IndexTier, SyncMode};
use anyhow::Result;
use chrono::Utc;
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use std::fs;
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "macos")]
use std::os::macos::fs::MetadataExt as MacosMetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tracing::{debug, info, warn};

/// Fast path/directory exclusion matcher combining user patterns and unconditional self-data exclusion.
#[derive(Clone)]
pub struct ExclusionMatcher {
    exact_names: Vec<String>,
    glob_set: GlobSet,
    data_dirs: Vec<PathBuf>,
}

impl ExclusionMatcher {
    pub fn from_config(cfg: &Config) -> Self {
        let mut exact_names = Vec::new();
        let mut builder = GlobSetBuilder::new();

        for raw in &cfg.exclude_patterns {
            let pat = raw.trim();
            if pat.is_empty() {
                continue;
            }
            if !pat.contains('*') && !pat.contains('?') && !pat.contains('/') && !pat.contains('[') {
                exact_names.push(pat.to_string());
            } else {
                if let Ok(g) = Glob::new(pat) {
                    builder.add(g);
                }
                if let Ok(g) = Glob::new(&format!("**/{pat}")) {
                    builder.add(g);
                }
            }
        }

        let glob_set = builder
            .build()
            .unwrap_or_else(|_| GlobSetBuilder::new().build().unwrap());

        let data_dir = cfg.resolved_data_dir();
        let mut data_dirs = vec![data_dir.clone()];
        if let Ok(canon) = fs::canonicalize(&data_dir) {
            if canon != data_dir {
                data_dirs.push(canon);
            }
        }

        Self {
            exact_names,
            glob_set,
            data_dirs,
        }
    }

    pub fn is_excluded(&self, path: &Path) -> bool {
        // Never index our own SQLite DB / socket / logs to prevent infinite watcher feedback loops
        if self.data_dirs.iter().any(|d| path.starts_with(d)) {
            return true;
        }

        for comp in path.components() {
            if let Some(name) = comp.as_os_str().to_str() {
                if self.exact_names.iter().any(|e| e == name) {
                    return true;
                }
                if self.glob_set.is_match(name) {
                    return true;
                }
            }
        }

        self.glob_set.is_match(path)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanProgress {
    pub hot_indexing: Arc<AtomicBool>,
    pub warm_indexing: Arc<AtomicBool>,
    pub cold_indexing: Arc<AtomicBool>,
    pub scanned_count: Arc<AtomicU64>,
}

impl ScanProgress {
    pub fn tier_flag(&self, tier: IndexTier) -> &Arc<AtomicBool> {
        match tier {
            IndexTier::Hot => &self.hot_indexing,
            IndexTier::Warm => &self.warm_indexing,
            IndexTier::Cold => &self.cold_indexing,
        }
    }

    pub fn is_tier_indexing(&self, tier: IndexTier) -> bool {
        self.tier_flag(tier).load(Ordering::Relaxed)
    }

    pub fn is_any_indexing(&self) -> bool {
        self.hot_indexing.load(Ordering::Relaxed)
            || self.warm_indexing.load(Ordering::Relaxed)
            || self.cold_indexing.load(Ordering::Relaxed)
    }
}

struct FlagResetGuard(Arc<AtomicBool>);
impl Drop for FlagResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanSummary {
    pub scanned: u64,
    pub updated: u64,
    pub unchanged: u64,
    pub pruned: u64,
    pub duration_ms: u64,
}

/// macOS BSD `SF_DATALESS` flag (`<sys/stat.h>`): cloud-evicted (iCloud Drive) file stub.
/// Reading its contents would block and trigger a network download from iCloud.
#[cfg(target_os = "macos")]
const SF_DATALESS: u32 = 0x4000_0000;

fn is_dataless_cloud_file(meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        (meta.st_flags() & SF_DATALESS) != 0
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = meta;
        false
    }
}

/// Build an `UpsertRecord` from an existing filesystem path respecting tier content policies.
pub fn build_record_from_path(
    path: &Path,
    cfg: &Config,
    tier: IndexTier,
    existing: Option<&ExistingFileMeta>,
    force_full: bool,
) -> Option<UpsertRecord> {
    let meta = fs::symlink_metadata(path).ok()?;
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        return None;
    }

    let is_dir = file_type.is_dir();
    let is_dataless = !is_dir && is_dataless_cloud_file(&meta);
    let size = if is_dir { 0 } else { meta.len() as i64 };
    let mtime = meta.mtime();
    let ctime = meta.ctime();

    let path_str = path.to_string_lossy().to_string();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from)
        .unwrap_or_else(|| path_str.clone());
    let parent_path = path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default()
    };

    let max_text_bytes = cfg.max_content_bytes_for_tier(tier) as usize;

    let mut content = None;
    let mut content_attempted = false;

    let doc_kind = if !is_dir && !is_dataless {
        classify_document(path)
    } else {
        None
    };

    if let Some(kind) = doc_kind.filter(|&k| cfg.is_eligible_for_content(tier, k, size as u64)) {
        let already_up_to_date = !force_full
            && existing
                .map(|e| e.content_indexed && e.content_mtime == mtime && e.size == size)
                .unwrap_or(false);

        if !already_up_to_date {
            content_attempted = true;
            content = extract_document_text(path, kind, max_text_bytes);
        }
    } else if !is_dir && existing.map(|e| e.content_indexed).unwrap_or(false) {
        // Content indexing was turned off on this tier, file became cloud-evicted, or grew above cap
        content_attempted = true;
        content = None;
    }

    Some(UpsertRecord {
        path: path_str,
        name,
        parent_path,
        ext,
        size,
        mtime,
        ctime,
        is_dir,
        tier,
        content,
        content_attempted,
    })
}

/// Scan a single ELK-style tier (`Hot`, `Warm`, or `Cold`), respecting longest-prefix tier ownership.
///
/// - When `force_full` is `false` and `tier_cfg.sync_mode == SyncMode::Incremental`, unchanged files
///   are skipped in O(1) via mtime/size comparison (fast incremental sweep for Hot & Warm).
/// - When `force_full` is `true` or `tier_cfg.sync_mode == SyncMode::PeriodicFull`, entries are
///   re-validated thoroughly (periodic full refresh for Cold or explicit `--full`).
pub fn scan_tier(
    db: &Arc<Mutex<IndexDb>>,
    cfg: &Config,
    tier: IndexTier,
    force_full: bool,
    progress: &ScanProgress,
) -> Result<ScanSummary> {
    let flag = Arc::clone(progress.tier_flag(tier));
    flag.store(true, Ordering::SeqCst);
    let _guard = FlagResetGuard(flag);

    let started = Instant::now();
    let tier_cfg = cfg.tiers.get(tier);
    let roots = cfg.resolved_roots_for_tier(tier);

    // If tier is disabled or has no active roots, clean up orphaned entries for this tier
    if !tier_cfg.enabled || roots.is_empty() {
        let pruned = {
            let mut db_guard = db.lock().unwrap();
            db_guard.prune_orphaned_tier_entries(tier, &roots)? as u64
        };
        return Ok(ScanSummary {
            pruned,
            duration_ms: started.elapsed().as_millis() as u64,
            ..Default::default()
        });
    }

    let use_full_validation = force_full || tier_cfg.sync_mode == SyncMode::PeriodicFull;
    let router = Arc::new(cfg.tier_router());
    let summary = scan_roots_for_tier(
        db,
        cfg,
        &roots,
        tier,
        Some(router),
        use_full_validation,
        progress,
    )?;

    // Prune entries previously tagged for this tier outside its current active roots
    let extra_pruned = {
        let mut db_guard = db.lock().unwrap();
        db_guard.prune_orphaned_tier_entries(tier, &roots)? as u64
    };

    let duration_ms = started.elapsed().as_millis() as u64;
    {
        let db_guard = db.lock().unwrap();
        db_guard.set_tier_scan_meta(tier, Utc::now().timestamp(), duration_ms)?;
    }

    info!(
        "Tier [{}] scan ({}) finished in {}ms: scanned={}, updated={}, unchanged={}, pruned={}",
        tier.as_str(),
        if use_full_validation {
            "full"
        } else {
            "incremental"
        },
        duration_ms,
        summary.scanned,
        summary.updated,
        summary.unchanged,
        summary.pruned + extra_pruned
    );

    Ok(ScanSummary {
        scanned: summary.scanned,
        updated: summary.updated,
        unchanged: summary.unchanged,
        pruned: summary.pruned + extra_pruned,
        duration_ms,
    })
}

/// Scan all enabled tiers in priority order: Hot -> Warm -> Cold.
pub fn scan_all_tiers(
    db: &Arc<Mutex<IndexDb>>,
    cfg: &Config,
    force_full: bool,
    progress: &ScanProgress,
) -> Result<ScanSummary> {
    let started = Instant::now();
    progress.scanned_count.store(0, Ordering::SeqCst);

    let mut agg = ScanSummary::default();
    for tier in IndexTier::ALL {
        let s = scan_tier(db, cfg, tier, force_full, progress)?;
        agg.scanned += s.scanned;
        agg.updated += s.updated;
        agg.unchanged += s.unchanged;
        agg.pruned += s.pruned;
    }
    agg.duration_ms = started.elapsed().as_millis() as u64;
    Ok(agg)
}

/// Scan a specific ad-hoc path (assigning it to its routed tier, or Warm if outside configured roots).
pub fn scan_specific_path(
    db: &Arc<Mutex<IndexDb>>,
    cfg: &Config,
    path: &Path,
    force_full: bool,
    progress: &ScanProgress,
) -> Result<ScanSummary> {
    let router = cfg.tier_router();
    let tier = router.tier_for_path(path).unwrap_or(IndexTier::Warm);
    let flag = Arc::clone(progress.tier_flag(tier));
    flag.store(true, Ordering::SeqCst);
    let _guard = FlagResetGuard(flag);

    let started = Instant::now();
    let summary = scan_roots_for_tier(
        db,
        cfg,
        &[path.to_path_buf()],
        tier,
        None,
        force_full,
        progress,
    )?;

    let duration_ms = started.elapsed().as_millis() as u64;
    {
        let db_guard = db.lock().unwrap();
        db_guard.set_tier_scan_meta(tier, Utc::now().timestamp(), duration_ms)?;
    }

    Ok(ScanSummary {
        duration_ms,
        ..summary
    })
}

fn scan_roots_for_tier(
    db: &Arc<Mutex<IndexDb>>,
    cfg: &Config,
    roots: &[PathBuf],
    tier: IndexTier,
    router: Option<Arc<TierRouter>>,
    force_full: bool,
    progress: &ScanProgress,
) -> Result<ScanSummary> {
    let started = Instant::now();
    let matcher = Arc::new(ExclusionMatcher::from_config(cfg));
    let scan_gen = {
        let guard = db.lock().unwrap();
        guard.next_scan_gen()?
    };

    let mut total_scanned = 0u64;
    let mut total_updated = 0u64;
    let mut total_unchanged = 0u64;
    let mut total_pruned = 0u64;

    for root in roots {
        if !root.exists() {
            warn!("Skipping non-existent root: {}", root.display());
            continue;
        }
        debug!("Scanning [{}] root: {}", tier.as_str(), root.display());

        let existing_map = Arc::new({
            let guard = db.lock().unwrap();
            guard.load_existing_map_for_prefix(root)?
        });

        enum WorkItem {
            Upsert(UpsertRecord),
            Unchanged(i64),
        }

        let (tx, rx) = std::sync::mpsc::sync_channel::<WorkItem>(2048);

        let db_writer = Arc::clone(db);
        let writer_handle = std::thread::spawn(move || -> Result<(u64, u64)> {
            let mut upserts = Vec::with_capacity(1000);
            let mut unchanged_ids = Vec::with_capacity(2000);
            let mut updated_cnt = 0u64;
            let mut unchanged_cnt = 0u64;

            for item in rx {
                match item {
                    WorkItem::Upsert(rec) => {
                        upserts.push(rec);
                        if upserts.len() >= 1000 {
                            let mut guard = db_writer.lock().unwrap();
                            guard.upsert_batch(&upserts, Some(scan_gen))?;
                            updated_cnt += upserts.len() as u64;
                            upserts.clear();
                        }
                    }
                    WorkItem::Unchanged(id) => {
                        unchanged_ids.push(id);
                        if unchanged_ids.len() >= 2000 {
                            let mut guard = db_writer.lock().unwrap();
                            guard.mark_scan_gen_batch(&unchanged_ids, scan_gen)?;
                            unchanged_cnt += unchanged_ids.len() as u64;
                            unchanged_ids.clear();
                        }
                    }
                }
            }

            if !upserts.is_empty() {
                let mut guard = db_writer.lock().unwrap();
                guard.upsert_batch(&upserts, Some(scan_gen))?;
                updated_cnt += upserts.len() as u64;
            }
            if !unchanged_ids.is_empty() {
                let mut guard = db_writer.lock().unwrap();
                guard.mark_scan_gen_batch(&unchanged_ids, scan_gen)?;
                unchanged_cnt += unchanged_ids.len() as u64;
            }

            Ok((updated_cnt, unchanged_cnt))
        });

        let matcher_filter = Arc::clone(&matcher);
        let router_filter = router.clone();
        let root_clone = root.clone();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 6))
            .unwrap_or(4);

        let mut builder = WalkBuilder::new(root);
        builder
            .hidden(false)
            .git_ignore(false)
            .git_global(false)
            .git_exclude(false)
            .ignore(false)
            .parents(false)
            .follow_links(false)
            .threads(threads)
            .filter_entry(move |entry| {
                let p = entry.path();
                if p == root_clone.as_path() {
                    return true;
                }
                if matcher_filter.is_excluded(p) {
                    return false;
                }
                if let Some(ref r) = router_filter {
                    if !r.belongs_to_tier(p, tier) {
                        return false;
                    }
                }
                true
            });

        let cfg_arc = Arc::new(cfg.clone());
        let progress_counter = Arc::clone(&progress.scanned_count);

        builder.build_parallel().run(|| {
            let tx = tx.clone();
            let existing = Arc::clone(&existing_map);
            let cfg = Arc::clone(&cfg_arc);
            let counter = Arc::clone(&progress_counter);

            Box::new(move |entry_res| {
                let Ok(entry) = entry_res else {
                    return ignore::WalkState::Continue;
                };
                let path = entry.path();
                let path_str = path.to_string_lossy();
                let prev = existing.get(path_str.as_ref());

                if !force_full {
                    if let Some(prev_meta) = prev {
                        if let Ok(meta) = fs::symlink_metadata(path) {
                            let is_dir = meta.file_type().is_dir();
                            let is_dataless = !is_dir && is_dataless_cloud_file(&meta);
                            let size = if is_dir { 0 } else { meta.len() as i64 };
                            let mtime = meta.mtime();
                            let tier_matches = prev_meta.tier == tier;
                            let doc_kind = if !is_dir && !is_dataless {
                                classify_document(path)
                            } else {
                                None
                            };
                            let eligible_for_content = doc_kind
                                .map(|k| cfg.is_eligible_for_content(tier, k, size as u64))
                                .unwrap_or(false);
                            // If extraction was already attempted at this mtime (even if a scanned PDF had no text),
                            // avoid re-extracting on incremental sweeps until the file changes.
                            let needs_content_clear = !eligible_for_content && prev_meta.content_indexed;
                            let needs_text_extraction = eligible_for_content
                                && prev_meta.content_mtime != mtime;

                            if tier_matches
                                && prev_meta.mtime == mtime
                                && prev_meta.size == size
                                && !needs_content_clear
                                && !needs_text_extraction
                            {
                                counter.fetch_add(1, Ordering::Relaxed);
                                let _ = tx.send(WorkItem::Unchanged(prev_meta.id));
                                return ignore::WalkState::Continue;
                            }
                        }
                    }
                }

                if let Some(record) = build_record_from_path(path, &cfg, tier, prev, force_full) {
                    counter.fetch_add(1, Ordering::Relaxed);
                    let _ = tx.send(WorkItem::Upsert(record));
                }
                ignore::WalkState::Continue
            })
        });

        drop(tx);
        let (updated_cnt, unchanged_cnt) = writer_handle
            .join()
            .expect("Indexer writer thread panicked")?;

        let pruned = {
            let mut guard = db.lock().unwrap();
            guard.prune_stale_under_root(root, scan_gen, tier)? as u64
        };

        total_updated += updated_cnt;
        total_unchanged += unchanged_cnt;
        total_scanned += updated_cnt + unchanged_cnt;
        total_pruned += pruned;
    }

    Ok(ScanSummary {
        scanned: total_scanned,
        updated: total_updated,
        unchanged: total_unchanged,
        pruned: total_pruned,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}
