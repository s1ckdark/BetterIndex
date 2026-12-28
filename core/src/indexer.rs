use crate::config::{Config, TierRouter, expand_tilde};
use crate::db::{ExistingFileMeta, IndexDb, UpsertRecord};
use crate::extract::{classify_document, extract_document_text};
use crate::models::{IndexTier, SyncMode};
use crate::security::is_sensitive_path;
use anyhow::Result;
use chrono::Utc;
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use std::collections::HashSet;
use std::fs;
#[cfg(target_os = "macos")]
use std::os::macos::fs::MetadataExt as MacosMetadataExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tracing::{debug, info, warn};

/// Fast path/directory exclusion matcher combining user patterns with unconditional exclusion of
/// sensitive paths and BetterIndex's own data.
#[derive(Clone)]
pub struct ExclusionMatcher {
    exact_names: Vec<String>,
    glob_set: GlobSet,
    /// Own data directories, plus roots that are symlinks to a sensitive or own-data location.
    forbidden_trees: Vec<PathBuf>,
}

impl ExclusionMatcher {
    pub fn from_config(cfg: &Config) -> Self {
        Self::with_extra_roots(cfg, &[])
    }

    /// Like `from_config`, also covering ad-hoc scan roots that are not part of the configuration.
    pub fn with_extra_roots(cfg: &Config, extra_roots: &[PathBuf]) -> Self {
        let mut exact_names = Vec::new();
        let mut builder = GlobSetBuilder::new();

        for raw in &cfg.exclude_patterns {
            let pat = raw.trim();
            if pat.is_empty() {
                continue;
            }
            if !pat.contains('*') && !pat.contains('?') && !pat.contains('/') && !pat.contains('[')
            {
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
        let canonical_data_dir = fs::canonicalize(&data_dir).unwrap_or_else(|_| data_dir.clone());
        let mut forbidden_trees = vec![data_dir.clone()];
        if canonical_data_dir != data_dir {
            forbidden_trees.push(canonical_data_dir.clone());
        }

        // Walks do not follow links, so a root is the only place where a path can hide its target.
        let configured_roots = IndexTier::ALL
            .into_iter()
            .flat_map(|t| &cfg.tiers.get(t).roots)
            .chain(&cfg.roots)
            .chain(extra_roots);
        for root in configured_roots {
            let root = expand_tilde(root);
            let Ok(canon) = fs::canonicalize(&root) else {
                continue;
            };
            if canon == root {
                continue;
            }
            if is_sensitive_path(&canon) || canon.starts_with(&canonical_data_dir) {
                forbidden_trees.push(root);
            } else if let Ok(rel) = canonical_data_dir.strip_prefix(&canon) {
                forbidden_trees.push(root.join(rel));
            }
        }

        Self {
            exact_names,
            glob_set,
            forbidden_trees,
        }
    }

    /// Exclusions that hold whatever the configuration says, even for an explicit root: sensitive
    /// paths and our own SQLite DB / socket / logs (which would cause watcher feedback loops).
    pub fn is_forbidden(&self, path: &Path) -> bool {
        self.forbidden_trees.iter().any(|d| path.starts_with(d)) || is_sensitive_path(path)
    }

    /// Whether a user glob matches `path` as a whole, ignoring its individual components.
    pub(crate) fn matches_glob(&self, path: &Path) -> bool {
        self.glob_set.is_match(path)
    }

    pub fn is_excluded(&self, path: &Path) -> bool {
        if self.is_forbidden(path) {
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

        self.matches_glob(path)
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
    /// Entries this scan did not write, including those already written by a newer generation.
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
    if is_sensitive_path(path) {
        return None; // before anything is read
    }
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
            let scan_gen = db_guard.begin_tier_scan(tier)?;
            db_guard.prune_orphaned_tier_entries(tier, &roots, scan_gen)? as u64
        };
        return Ok(ScanSummary {
            pruned,
            duration_ms: started.elapsed().as_millis() as u64,
            ..Default::default()
        });
    }

    let use_full_validation = force_full || tier_cfg.sync_mode == SyncMode::PeriodicFull;
    let router = Arc::new(cfg.tier_router());
    let (scan_gen, summary) = scan_roots_for_tier(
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
        db_guard.prune_orphaned_tier_entries(tier, &roots, scan_gen)? as u64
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
    let (_, summary) = scan_roots_for_tier(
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

/// Path a walk error refers to, if known.
fn walk_error_path(err: &ignore::Error) -> Option<&Path> {
    match err {
        ignore::Error::WithPath { path, .. } => Some(path),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
            walk_error_path(err)
        }
        _ => None,
    }
}

/// Whether `path`, found under `root`, is at or below a more specific root in `roots`.
fn has_nested_root(path: &Path, root: &Path, roots: &HashSet<&Path>) -> bool {
    path.ancestors()
        .take_while(|a| *a != root)
        .any(|a| roots.contains(a))
}

/// Begin a new scan generation for `tier` and scan `roots` with it, returning both.
fn scan_roots_for_tier(
    db: &Arc<Mutex<IndexDb>>,
    cfg: &Config,
    roots: &[PathBuf],
    tier: IndexTier,
    router: Option<Arc<TierRouter>>,
    force_full: bool,
    progress: &ScanProgress,
) -> Result<(i64, ScanSummary)> {
    let started = Instant::now();
    let scan_gen = db.lock().unwrap().begin_tier_scan(tier)?;
    let matcher = Arc::new(ExclusionMatcher::with_extra_roots(cfg, roots));
    let explicit_roots: HashSet<&Path> = roots.iter().map(PathBuf::as_path).collect();
    let mut unreadable: HashSet<PathBuf> = HashSet::new();

    let mut total_scanned = 0u64;
    let mut total_updated = 0u64;
    let mut total_unchanged = 0u64;
    let mut total_pruned = 0u64;

    for root in roots {
        if matcher.is_forbidden(root) {
            warn!("Skipping protected root: {}", root.display());
            total_pruned += db.lock().unwrap().delete_path_tree(root)? as u64;
            continue;
        }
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
            /// Record to write plus the ID it had in the snapshot, if any.
            Upsert(UpsertRecord, Option<i64>),
            Unchanged(i64),
            /// Subtree that could not be read, so its missing entries prove nothing.
            Unreadable(PathBuf),
        }

        let (tx, rx) = std::sync::mpsc::sync_channel::<WorkItem>(2048);

        let db_writer = Arc::clone(db);
        let writer_handle = std::thread::spawn(move || -> Result<_> {
            let mut seen: HashSet<i64> = HashSet::new();
            let mut upserts = Vec::with_capacity(1000);
            let mut failed = Vec::new();
            let mut updated_cnt = 0u64;
            let mut unchanged_cnt = 0u64;
            let mut skipped_cnt = 0u64;

            let mut flush = |batch: &mut Vec<UpsertRecord>| -> Result<()> {
                let mut guard = db_writer.lock().unwrap();
                let written = guard.upsert_batch_counted(batch, Some(scan_gen))?;
                updated_cnt += written as u64;
                skipped_cnt += (batch.len() - written) as u64;
                batch.clear();
                Ok(())
            };

            for item in rx {
                match item {
                    WorkItem::Upsert(rec, prev_id) => {
                        seen.extend(prev_id);
                        upserts.push(rec);
                        if upserts.len() >= 1000 {
                            flush(&mut upserts)?;
                        }
                    }
                    WorkItem::Unchanged(id) => {
                        seen.insert(id);
                        unchanged_cnt += 1;
                    }
                    WorkItem::Unreadable(path) => failed.push(path),
                }
            }

            if !upserts.is_empty() {
                flush(&mut upserts)?;
            }

            Ok((updated_cnt, unchanged_cnt + skipped_cnt, seen, failed))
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

            // A failed send means the writer stopped on an error, which is returned after the walk.
            let send = move |item| match tx.send(item) {
                Ok(()) => ignore::WalkState::Continue,
                Err(_) => ignore::WalkState::Quit,
            };

            Box::new(move |entry_res| {
                let entry = match entry_res {
                    Ok(entry) => entry,
                    Err(err) => {
                        debug!("Walk error under {}: {err}", root.display());
                        let path = walk_error_path(&err).unwrap_or(root);
                        return send(WorkItem::Unreadable(path.to_path_buf()));
                    }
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
                            let needs_content_clear =
                                !eligible_for_content && prev_meta.content_indexed;
                            let needs_text_extraction =
                                eligible_for_content && prev_meta.content_mtime != mtime;

                            if tier_matches
                                && prev_meta.mtime == mtime
                                && prev_meta.size == size
                                && !needs_content_clear
                                && !needs_text_extraction
                            {
                                counter.fetch_add(1, Ordering::Relaxed);
                                return send(WorkItem::Unchanged(prev_meta.id));
                            }
                        }
                    }
                }

                if let Some(record) = build_record_from_path(path, &cfg, tier, prev, force_full) {
                    counter.fetch_add(1, Ordering::Relaxed);
                    return send(WorkItem::Upsert(record, prev.map(|m| m.id)));
                }
                // Symlinks are skipped on purpose; any other failure to stat is not a deletion.
                match fs::symlink_metadata(path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        send(WorkItem::Unreadable(path.to_path_buf()))
                    }
                    _ => ignore::WalkState::Continue,
                }
            })
        });

        drop(tx);
        let (updated_cnt, unchanged_cnt, seen, failed) = writer_handle
            .join()
            .expect("Indexer writer thread panicked")?;

        if !failed.is_empty() {
            warn!(
                "{} unreadable path(s) under {}; keeping their indexed entries",
                failed.len(),
                root.display()
            );
            unreadable.extend(failed);
        }

        // Entries of a more specific root are left to that root's own scan: this walk may exclude it.
        let candidates: Vec<(i64, i64)> = existing_map
            .iter()
            .filter(|(path, meta)| {
                meta.tier == tier
                    && meta.scan_gen < scan_gen
                    && !seen.contains(&meta.id)
                    && !has_nested_root(Path::new(path), root, &explicit_roots)
                    && (unreadable.is_empty()
                        || !Path::new(path).ancestors().any(|a| unreadable.contains(a)))
            })
            .map(|(_, meta)| (meta.id, meta.scan_gen))
            .collect();
        let pruned = db
            .lock()
            .unwrap()
            .prune_unseen(&candidates, tier, scan_gen)? as u64;

        total_updated += updated_cnt;
        total_unchanged += unchanged_cnt;
        total_scanned += updated_cnt + unchanged_cnt;
        total_pruned += pruned;
    }

    let summary = ScanSummary {
        scanned: total_scanned,
        updated: total_updated,
        unchanged: total_unchanged,
        pruned: total_pruned,
        duration_ms: started.elapsed().as_millis() as u64,
    };
    Ok((scan_gen, summary))
}
