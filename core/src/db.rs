use crate::config::expand_tilde;
use crate::models::{
    ChangeEvent, ChangeKind, FileInfo, IndexTier, RecentChangesQuery, SearchHit, SearchMode,
    SearchQuery, SearchResponse,
};
use crate::private_fs;
use crate::security::{SENSITIVE_RULES_VERSION, is_sensitive_path};
use crate::text::{
    build_trigram_fts_query, build_unicode61_fts_query, extract_chosung, is_chosung_query,
    normalize_nfc, normalize_search, tokenize_query,
};
use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct UpsertRecord {
    pub path: String,
    pub name: String,
    pub parent_path: String,
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub is_dir: bool,
    pub tier: IndexTier,
    pub content: Option<String>,
    pub content_attempted: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ExistingFileMeta {
    pub id: i64,
    pub mtime: i64,
    pub size: i64,
    pub tier: IndexTier,
    pub content_indexed: bool,
    pub content_mtime: i64,
    pub scan_gen: i64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TierDbStats {
    pub entries_count: u64,
    pub files_count: u64,
    pub content_indexed_count: u64,
    pub last_scan_at: Option<i64>,
    pub last_scan_duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DbStats {
    pub total_entries: u64,
    pub total_files: u64,
    pub total_dirs: u64,
    pub content_indexed_files: u64,
    pub recent_changes_count: u64,
    pub db_size_bytes: u64,
    pub last_scan_completed_at: Option<i64>,
    pub last_scan_duration_ms: Option<u64>,
}

pub struct IndexDb {
    conn: Connection,
    path: PathBuf,
}

impl IndexDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            private_fs::ensure_private_dir(parent)
                .with_context(|| format!("Failed to create DB directory {}", parent.display()))?;
        }
        private_fs::prepare_db_files(path)?;
        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open SQLite DB at {}", path.display()))?;
        let mut db = Self {
            conn,
            path: path.to_path_buf(),
        };
        db.configure_pragmas()?;
        db.init_schema()?;
        db.purge_sensitive_rows()?;
        Ok(db)
    }

    pub fn open_readonly(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("Failed to open SQLite DB read-only at {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
        })
    }

    fn configure_pragmas(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -32000;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;
            ",
        )?;
        Ok(())
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS files (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                path_nfc_lower TEXT NOT NULL,
                name TEXT NOT NULL,
                name_nfc_lower TEXT NOT NULL,
                name_chosung TEXT NOT NULL,
                parent_path TEXT NOT NULL,
                ext TEXT NOT NULL,
                size INTEGER NOT NULL,
                mtime INTEGER NOT NULL,
                ctime INTEGER NOT NULL,
                is_dir INTEGER NOT NULL,
                tier TEXT NOT NULL DEFAULT 'warm',
                content_indexed INTEGER NOT NULL DEFAULT 0,
                content_mtime INTEGER NOT NULL DEFAULT 0,
                scan_gen INTEGER NOT NULL DEFAULT 0
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS files_fts USING fts5(
                name_nfc,
                path_nfc,
                tokenize='trigram case_sensitive 0'
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS contents_fts USING fts5(
                content,
                tokenize='unicode61'
            );

            CREATE TABLE IF NOT EXISTS change_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL,
                path_nfc_lower TEXT NOT NULL,
                name TEXT NOT NULL,
                event_type TEXT NOT NULL,
                tier TEXT NOT NULL DEFAULT 'warm',
                timestamp INTEGER NOT NULL,
                old_path TEXT,
                size INTEGER,
                is_dir INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        // Idempotent migrations for databases created prior to Hot/Warm/Cold tiering
        self.ensure_column("files", "tier", "TEXT NOT NULL DEFAULT 'warm'")?;
        self.ensure_column("change_events", "tier", "TEXT NOT NULL DEFAULT 'warm'")?;

        self.conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_files_name_lower ON files(name_nfc_lower);
            CREATE INDEX IF NOT EXISTS idx_files_chosung ON files(name_chosung);
            CREATE INDEX IF NOT EXISTS idx_files_ext ON files(ext);
            CREATE INDEX IF NOT EXISTS idx_files_mtime ON files(mtime DESC);
            CREATE INDEX IF NOT EXISTS idx_files_parent ON files(parent_path);
            CREATE INDEX IF NOT EXISTS idx_files_path_lower ON files(path_nfc_lower);
            CREATE INDEX IF NOT EXISTS idx_files_scan_gen ON files(scan_gen);
            CREATE INDEX IF NOT EXISTS idx_files_tier ON files(tier);
            CREATE INDEX IF NOT EXISTS idx_files_tier_stats ON files(tier, is_dir, content_indexed);

            CREATE INDEX IF NOT EXISTS idx_change_events_ts ON change_events(timestamp DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_change_events_path ON change_events(path_nfc_lower);
            CREATE INDEX IF NOT EXISTS idx_change_events_tier ON change_events(tier);
            ",
        )?;
        Ok(())
    }

    /// Remove rows written before the current sensitive-path rules existed. Runs once per rule version
    /// and reads paths only; files on disk are never touched.
    fn purge_sensitive_rows(&mut self) -> Result<()> {
        const KEY: &str = "sensitive_rules_version";
        let is_current = |conn: &Connection| -> Result<bool> {
            let version: Option<String> = conn
                .query_row("SELECT value FROM meta WHERE key = ?1", [KEY], |r| r.get(0))
                .optional()?;
            Ok(version
                .and_then(|v| v.parse::<i64>().ok())
                .is_some_and(|v| v >= SENSITIVE_RULES_VERSION))
        };
        if is_current(&self.conn)? {
            return Ok(());
        }

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if is_current(&tx)? {
            return Ok(()); // another writer got here first
        }
        let sensitive_ids = |sql: &str| -> Result<Vec<i64>> {
            let mut stmt = tx.prepare(sql)?;
            let mut rows = stmt.query([])?;
            let mut ids = Vec::new();
            while let Some(row) = rows.next()? {
                let path: String = row.get(1)?;
                let old_path: Option<String> = row.get(2)?;
                if is_sensitive_event(&path, old_path.as_deref()) {
                    ids.push(row.get(0)?);
                }
            }
            Ok(ids)
        };
        let file_ids = sensitive_ids("SELECT id, path, NULL FROM files")?;
        delete_ids_in_tx(&tx, &file_ids)?;
        let event_ids = sensitive_ids("SELECT id, path, old_path FROM change_events")?;
        {
            let mut del_event = tx.prepare("DELETE FROM change_events WHERE id = ?1")?;
            for id in event_ids {
                del_event.execute([id])?;
            }
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![KEY, SENSITIVE_RULES_VERSION.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn ensure_column(&self, table: &str, column: &str, definition: &str) -> Result<()> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let exists = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .any(|name| name == column);
        if !exists {
            self.conn.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
        Ok(())
    }

    /// Allocate a new global generation and record it as the latest scan started for `tier`.
    pub fn begin_tier_scan(&mut self, tier: IndexTier) -> Result<i64> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let scan_gen = allocate_scan_gen(&tx)?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![tier_scan_gen_key(tier), scan_gen.to_string()],
        )?;
        tx.commit()?;
        Ok(scan_gen)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(Into::into)
    }

    pub fn set_tier_scan_meta(
        &self,
        tier: IndexTier,
        completed_at: i64,
        duration_ms: u64,
    ) -> Result<()> {
        let t = tier.as_str();
        self.set_meta(&format!("tier_last_scan_at:{t}"), &completed_at.to_string())?;
        self.set_meta(&format!("tier_last_scan_ms:{t}"), &duration_ms.to_string())?;
        self.set_meta("last_scan_completed_at", &completed_at.to_string())?;
        self.set_meta("last_scan_duration_ms", &duration_ms.to_string())?;
        Ok(())
    }

    pub fn tier_last_scan_at(&self, tier: IndexTier) -> Result<Option<i64>> {
        let key = format!("tier_last_scan_at:{}", tier.as_str());
        Ok(self.get_meta(&key)?.and_then(|s| s.parse::<i64>().ok()))
    }

    pub fn load_existing_map_for_prefix(
        &self,
        root: &Path,
    ) -> Result<HashMap<String, ExistingFileMeta>> {
        if root.as_os_str().is_empty() {
            return Ok(HashMap::new());
        }
        let (exact, lower, upper) = subtree_bounds(root);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, path, mtime, size, tier, content_indexed, content_mtime, scan_gen
             FROM files
             WHERE {SUBTREE_WHERE}"
        ))?;

        let mut map = HashMap::new();
        let rows = stmt.query_map(params![exact, lower, upper], |row| {
            let tier_str: String = row.get(4)?;
            Ok((
                row.get::<_, String>(1)?,
                ExistingFileMeta {
                    id: row.get(0)?,
                    mtime: row.get(2)?,
                    size: row.get(3)?,
                    tier: IndexTier::from_str(&tier_str).unwrap_or(IndexTier::Warm),
                    content_indexed: row.get::<_, i64>(5)? != 0,
                    content_mtime: row.get(6)?,
                    scan_gen: row.get(7)?,
                },
            ))
        })?;

        for row in rows {
            let (path, meta) = row?;
            map.insert(path, meta);
        }
        Ok(map)
    }

    /// Upsert a batch of file metadata + tier + optional content inside a single SQLite transaction.
    ///
    /// `None` (real-time watcher) stamps the batch with a fresh global generation. Rows already
    /// written by a newer generation are left untouched, so a slow scan cannot overwrite them.
    pub fn upsert_batch(&mut self, records: &[UpsertRecord], scan_gen: Option<i64>) -> Result<()> {
        self.upsert_batch_counted(records, scan_gen).map(|_| ())
    }

    /// `upsert_batch` returning how many records were written, i.e. not skipped as outdated or sensitive.
    pub(crate) fn upsert_batch_counted(
        &mut self,
        records: &[UpsertRecord],
        scan_gen: Option<i64>,
    ) -> Result<usize> {
        if records.is_empty() {
            return Ok(0);
        }
        let mut written = 0;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let write_gen = match scan_gen {
            Some(g) => g,
            None => allocate_scan_gen(&tx)?,
        };
        {
            let mut select_existing =
                tx.prepare_cached("SELECT id, scan_gen FROM files WHERE path = ?1")?;
            let mut insert_file = tx.prepare_cached(
                "INSERT INTO files (
                    path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                    parent_path, ext, size, mtime, ctime, is_dir, tier,
                    content_indexed, content_mtime, scan_gen
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            let mut update_file = tx.prepare_cached(
                "UPDATE files SET
                    path_nfc_lower = ?2,
                    name = ?3,
                    name_nfc_lower = ?4,
                    name_chosung = ?5,
                    parent_path = ?6,
                    ext = ?7,
                    size = ?8,
                    mtime = ?9,
                    ctime = ?10,
                    is_dir = ?11,
                    tier = ?12,
                    content_indexed = CASE WHEN ?13 = 1 THEN ?14 ELSE content_indexed END,
                    content_mtime = CASE WHEN ?13 = 1 THEN ?15 ELSE content_mtime END,
                    scan_gen = ?16
                 WHERE id = ?1",
            )?;
            let mut del_files_fts = tx.prepare_cached("DELETE FROM files_fts WHERE rowid = ?1")?;
            let mut ins_files_fts = tx.prepare_cached(
                "INSERT INTO files_fts (rowid, name_nfc, path_nfc) VALUES (?1, ?2, ?3)",
            )?;
            let mut del_contents_fts =
                tx.prepare_cached("DELETE FROM contents_fts WHERE rowid = ?1")?;
            let mut ins_contents_fts =
                tx.prepare_cached("INSERT INTO contents_fts (rowid, content) VALUES (?1, ?2)")?;

            for rec in records {
                if is_sensitive_path(Path::new(&rec.path)) {
                    continue;
                }
                let existing: Option<(i64, i64)> = select_existing
                    .query_row(params![&rec.path], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                if existing.is_some_and(|(_, row_gen)| row_gen > write_gen) {
                    continue;
                }

                let path_nfc = normalize_nfc(&rec.path);
                let path_nfc_lower = path_nfc.to_lowercase();
                let name_nfc = normalize_nfc(&rec.name);
                let name_nfc_lower = name_nfc.to_lowercase();
                let name_chosung = extract_chosung(&name_nfc);
                // Index the immediate parent directory context (last 2 components) in trigram FTS
                // instead of repeating long home/root prefixes for every file (~4x smaller & faster).
                let parent_tail_nfc = compact_path_tail(&path_nfc, 3);
                let is_dir_int = if rec.is_dir { 1i64 } else { 0i64 };
                let has_content_int = if rec.content.is_some() { 1i64 } else { 0i64 };
                let content_mtime = if rec.content_attempted { rec.mtime } else { 0 };
                let tier_str = rec.tier.as_str();

                let file_id = if let Some((id, _)) = existing {
                    update_file.execute(params![
                        id,
                        &path_nfc_lower,
                        &rec.name,
                        &name_nfc_lower,
                        &name_chosung,
                        &rec.parent_path,
                        &rec.ext,
                        rec.size,
                        rec.mtime,
                        rec.ctime,
                        is_dir_int,
                        tier_str,
                        if rec.content_attempted { 1i64 } else { 0i64 },
                        has_content_int,
                        content_mtime,
                        write_gen,
                    ])?;
                    del_files_fts.execute(params![id])?;
                    ins_files_fts.execute(params![id, &name_nfc, &parent_tail_nfc])?;
                    id
                } else {
                    insert_file.execute(params![
                        &rec.path,
                        &path_nfc_lower,
                        &rec.name,
                        &name_nfc_lower,
                        &name_chosung,
                        &rec.parent_path,
                        &rec.ext,
                        rec.size,
                        rec.mtime,
                        rec.ctime,
                        is_dir_int,
                        tier_str,
                        has_content_int,
                        content_mtime,
                        write_gen,
                    ])?;
                    let id = tx.last_insert_rowid();
                    ins_files_fts.execute(params![id, &name_nfc, &parent_tail_nfc])?;
                    id
                };

                if rec.content_attempted {
                    del_contents_fts.execute(params![file_id])?;
                    if let Some(ref text) = rec.content {
                        if !text.is_empty() {
                            ins_contents_fts.execute(params![file_id, text])?;
                        }
                    }
                }
                written += 1;
            }
        }
        tx.commit()?;
        Ok(written)
    }

    /// Delete a file or entire directory subtree from the index. An empty path matches nothing.
    pub fn delete_path_tree(&mut self, path: &Path) -> Result<usize> {
        if path.as_os_str().is_empty() {
            return Ok(0);
        }
        let (exact, lower, upper) = subtree_bounds(path);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare(&format!("SELECT id FROM files WHERE {SUBTREE_WHERE}"))?;
            let rows = stmt.query_map(params![exact, lower, upper], |r| r.get(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        delete_ids_in_tx(&tx, &ids)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Remove snapshot entries (`(id, snapshot scan_gen)`) that a completed `tier` scan did not see.
    ///
    /// Each candidate is re-validated inside the transaction: rows re-tiered, rewritten or recreated
    /// since the snapshot are kept. Nothing is pruned once a newer scan of the same tier has started,
    /// because that scan does not write to the unchanged rows it has seen.
    ///
    /// Candidate IDs must be unique, as they are when taken from one snapshot; a repeated ID would be
    /// counted twice.
    pub(crate) fn prune_unseen(
        &mut self,
        candidates: &[(i64, i64)],
        tier: IndexTier,
        scan_gen: i64,
    ) -> Result<usize> {
        if candidates.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if newer_tier_scan_started(&tx, tier, scan_gen)? {
            return Ok(0);
        }
        let mut ids = Vec::with_capacity(candidates.len());
        {
            let mut stmt = tx.prepare(
                "SELECT 1 FROM files
                 WHERE id = ?1 AND tier = ?2 AND scan_gen = ?3 AND scan_gen < ?4",
            )?;
            for &(id, snapshot_gen) in candidates {
                if stmt.exists(params![id, tier.as_str(), snapshot_gen, scan_gen])? {
                    ids.push(id);
                }
            }
        }

        delete_ids_in_tx(&tx, &ids)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Remove entries tagged with `tier` whose path is no longer under any active root of that tier.
    /// Like `prune_unseen`, this never removes rows newer than `scan_gen`.
    pub fn prune_orphaned_tier_entries(
        &mut self,
        tier: IndexTier,
        active_roots: &[PathBuf],
        scan_gen: i64,
    ) -> Result<usize> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if newer_tier_scan_started(&tx, tier, scan_gen)? {
            return Ok(0);
        }
        let ids: Vec<i64> = {
            let mut stmt =
                tx.prepare("SELECT id, path FROM files WHERE tier = ?1 AND scan_gen < ?2")?;
            let rows = stmt.query_map(params![tier.as_str(), scan_gen], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut stale = Vec::new();
            for row in rows {
                let (id, p) = row?;
                let path = Path::new(&p);
                let still_covered = active_roots.iter().any(|r| path.starts_with(r));
                if !still_covered {
                    stale.push(id);
                }
            }
            stale
        };

        delete_ids_in_tx(&tx, &ids)?;
        tx.commit()?;
        Ok(ids.len())
    }

    pub fn record_change_event(
        &self,
        path: &str,
        event_type: ChangeKind,
        tier: IndexTier,
        old_path: Option<&str>,
        size: Option<i64>,
        is_dir: bool,
        max_keep: usize,
    ) -> Result<()> {
        if is_sensitive_path(Path::new(path)) {
            return Ok(());
        }
        let old_path = old_path.filter(|p| !is_sensitive_path(Path::new(p)));
        let name = Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_string();
        let path_nfc_lower = normalize_search(path);
        let now = Utc::now().timestamp();

        self.conn.execute(
            "INSERT INTO change_events (path, path_nfc_lower, name, event_type, tier, timestamp, old_path, size, is_dir)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                path,
                &path_nfc_lower,
                &name,
                event_type.as_str(),
                tier.as_str(),
                now,
                old_path,
                size,
                if is_dir { 1i64 } else { 0i64 }
            ],
        )?;

        if max_keep > 0 {
            let count: i64 =
                self.conn
                    .query_row("SELECT COUNT(*) FROM change_events", [], |r| r.get(0))?;
            if count as usize > max_keep + 500 {
                let to_delete = count - max_keep as i64;
                self.conn.execute(
                    "DELETE FROM change_events WHERE id IN (
                        SELECT id FROM change_events ORDER BY id ASC LIMIT ?1
                    )",
                    params![to_delete],
                )?;
            }
        }

        Ok(())
    }

    pub fn recent_changes(&self, query: &RecentChangesQuery) -> Result<Vec<ChangeEvent>> {
        self.recent_changes_filtered(query, &|_| true)
    }

    /// `recent_changes` limited to paths accepted by `allow`; a rejected rename source is left out.
    pub fn recent_changes_filtered(
        &self,
        query: &RecentChangesQuery,
        allow: &dyn Fn(&Path) -> bool,
    ) -> Result<Vec<ChangeEvent>> {
        let limit = query.limit.clamp(1, 500) as i64;
        let since_ts = query.since_ts.unwrap_or(0);
        let prefix_norm = query
            .path_prefix
            .as_deref()
            .map(|p| normalize_search(&expand_tilde(Path::new(p)).to_string_lossy()));

        let mut stmt = self.conn.prepare(
            "SELECT id, path, name, event_type, tier, timestamp, old_path, size, is_dir, path_nfc_lower
             FROM change_events
             WHERE timestamp >= ?1
             ORDER BY timestamp DESC, id DESC
             LIMIT ?2",
        )?;

        // Rows are read lazily and only until `limit` events pass, so hidden ones cannot use it up.
        let fetch_limit = 3000i64;

        let rows = stmt.query_map(params![since_ts, fetch_limit], |row| {
            let tier_str: String = row.get(4)?;
            Ok((
                ChangeEvent {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    name: row.get(2)?,
                    event_type: ChangeKind::from_str(&row.get::<_, String>(3)?),
                    tier: IndexTier::from_str(&tier_str).unwrap_or(IndexTier::Warm),
                    timestamp: row.get(5)?,
                    old_path: row.get(6)?,
                    size: row.get(7)?,
                    is_dir: row.get::<_, i64>(8)? != 0,
                },
                row.get::<_, String>(9)?,
            ))
        })?;

        let mut events = Vec::new();
        for item in rows {
            let (ev, path_lower) = item?;
            if let Some(ref pref) = prefix_norm {
                if !path_lower.starts_with(pref) {
                    continue;
                }
            }
            if !query.tiers.is_empty() && !query.tiers.contains(&ev.tier) {
                continue;
            }
            if !query.event_types.is_empty() && !query.event_types.contains(&ev.event_type) {
                continue;
            }
            let Some(ev) = visible_event(ev, allow) else {
                continue;
            };
            events.push(ev);
            if events.len() >= limit as usize {
                break;
            }
        }

        Ok(events)
    }

    pub fn get_file_info(&self, path: &str) -> Result<Option<FileInfo>> {
        self.get_file_info_filtered(path, &|_| true)
    }

    /// `get_file_info` limited to paths accepted by `allow`, including those in the event history.
    pub fn get_file_info_filtered(
        &self,
        path: &str,
        allow: &dyn Fn(&Path) -> bool,
    ) -> Result<Option<FileInfo>> {
        let expanded = expand_tilde(Path::new(path));
        let path_str = expanded.to_string_lossy().to_string();
        let path_nfc_lower = normalize_search(&path_str);

        let row = self
            .conn
            .query_row(
                "SELECT path, name, parent_path, ext, size, mtime, ctime, is_dir, tier, content_indexed
                 FROM files
                 WHERE path = ?1 OR path_nfc_lower = ?2
                 ORDER BY path = ?1 DESC
                 LIMIT 1",
                params![&path_str, &path_nfc_lower],
                |r| {
                    let tier_str: String = r.get(8)?;
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)? != 0,
                        IndexTier::from_str(&tier_str).unwrap_or(IndexTier::Warm),
                        r.get::<_, i64>(9)? != 0,
                    ))
                },
            )
            .optional()?;

        let Some((p, name, parent_path, ext, size, mtime, ctime, is_dir, tier, content_indexed)) =
            row
        else {
            return Ok(None);
        };
        // The case-insensitive lookup may have found a different path than the requested one.
        if !is_visible(&p, allow) {
            return Ok(None);
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, path, name, event_type, tier, timestamp, old_path, size, is_dir
             FROM change_events
             WHERE path = ?1 OR path_nfc_lower = ?2
             ORDER BY timestamp DESC, id DESC
             LIMIT 100",
        )?;
        let recent_changes: Vec<ChangeEvent> = stmt
            .query_map(params![&p, &path_nfc_lower], |r| {
                let tier_str: String = r.get(4)?;
                Ok(ChangeEvent {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    name: r.get(2)?,
                    event_type: ChangeKind::from_str(&r.get::<_, String>(3)?),
                    tier: IndexTier::from_str(&tier_str).unwrap_or(IndexTier::Warm),
                    timestamp: r.get(5)?,
                    old_path: r.get(6)?,
                    size: r.get(7)?,
                    is_dir: r.get::<_, i64>(8)? != 0,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|ev| visible_event(ev, allow))
            .take(10)
            .collect();

        Ok(Some(FileInfo {
            exists_on_disk: Path::new(&p).exists(),
            path: p,
            name,
            parent_path,
            ext,
            size,
            mtime,
            ctime,
            is_dir,
            tier,
            content_indexed,
            recent_changes,
        }))
    }

    /// Return a fast preview excerpt from the indexed FTS5 content (works for PDF/DOCX/XLSX/PPTX/HWPX/text).
    pub fn get_text_preview(&self, path: &str, max_chars: usize) -> Result<Option<String>> {
        self.get_text_preview_filtered(path, max_chars, &|_| true)
    }

    /// `get_text_preview` limited to paths accepted by `allow`.
    pub fn get_text_preview_filtered(
        &self,
        path: &str,
        max_chars: usize,
        allow: &dyn Fn(&Path) -> bool,
    ) -> Result<Option<String>> {
        let expanded = expand_tilde(Path::new(path));
        let path_str = expanded.to_string_lossy().to_string();
        let path_nfc_lower = normalize_search(&path_str);

        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT f.path, c.content
                 FROM files f
                 JOIN contents_fts c ON c.rowid = f.id
                 WHERE f.path = ?1 OR f.path_nfc_lower = ?2
                 ORDER BY f.path = ?1 DESC
                 LIMIT 1",
                params![&path_str, &path_nfc_lower],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let content = row
            .filter(|(found, _)| is_visible(found, allow))
            .map(|(_, content)| content);

        Ok(content.map(|s| {
            let cap = max_chars.clamp(256, 32_000);
            if s.chars().count() <= cap {
                s
            } else {
                let mut truncated: String = s.chars().take(cap).collect();
                truncated.push_str("\n…");
                truncated
            }
        }))
    }

    pub fn tier_stats(&self, tier: IndexTier) -> Result<TierDbStats> {
        let t = tier.as_str();
        let (entries_count, files_count, content_indexed_count): (u64, u64, u64) =
            self.conn.query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN is_dir = 0 THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(content_indexed), 0)
                 FROM files
                 WHERE tier = ?1",
                params![t],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)? as u64,
                    ))
                },
            )?;
        let last_scan_at = self
            .get_meta(&format!("tier_last_scan_at:{t}"))?
            .and_then(|s| s.parse::<i64>().ok());
        let last_scan_duration_ms = self
            .get_meta(&format!("tier_last_scan_ms:{t}"))?
            .and_then(|s| s.parse::<u64>().ok());

        Ok(TierDbStats {
            entries_count,
            files_count,
            content_indexed_count,
            last_scan_at,
            last_scan_duration_ms,
        })
    }

    pub fn stats(&self) -> Result<DbStats> {
        let (total_entries, total_dirs, content_indexed_files): (u64, u64, u64) =
            self.conn.query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(is_dir), 0),
                        COALESCE(SUM(content_indexed), 0)
                 FROM files",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)? as u64,
                    ))
                },
            )?;
        let total_files = total_entries.saturating_sub(total_dirs);
        let recent_changes_count: u64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM change_events", [], |r| {
                    r.get::<_, i64>(0)
                })? as u64;

        let db_size_bytes = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        let last_scan_completed_at = self
            .get_meta("last_scan_completed_at")?
            .and_then(|s| s.parse::<i64>().ok());
        let last_scan_duration_ms = self
            .get_meta("last_scan_duration_ms")?
            .and_then(|s| s.parse::<u64>().ok());

        Ok(DbStats {
            total_entries,
            total_files,
            total_dirs,
            content_indexed_files,
            recent_changes_count,
            db_size_bytes,
            last_scan_completed_at,
            last_scan_duration_ms,
        })
    }

    pub fn search(&self, req: &SearchQuery) -> Result<SearchResponse> {
        self.search_filtered(req, &|_| true)
    }

    /// `search` limited to paths accepted by `allow`.
    pub fn search_filtered(
        &self,
        req: &SearchQuery,
        allow: &dyn Fn(&Path) -> bool,
    ) -> Result<SearchResponse> {
        let started = Instant::now();
        let now = Utc::now().timestamp();
        let limit = req.limit.clamp(1, 200);
        let total_indexed: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))?
            as u64;

        let filter = CompiledFilter::from_query(req, allow);
        let trimmed = req.query.trim();

        // Empty query returns recently modified entries matching filters
        if trimmed.is_empty() {
            let mut stmt = self.conn.prepare(
                "SELECT id, path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                        parent_path, ext, size, mtime, is_dir, tier
                 FROM files
                 ORDER BY mtime DESC
                 LIMIT 600",
            )?;
            let mut hits = Vec::new();
            let rows = stmt.query_map([], map_file_row)?;
            for row in rows {
                let f = row?;
                if !filter.matches(&f) {
                    continue;
                }
                hits.push(SearchHit {
                    path: f.path,
                    name: f.name,
                    parent_path: f.parent_path,
                    ext: f.ext,
                    size: f.size,
                    mtime: f.mtime,
                    is_dir: f.is_dir,
                    tier: f.tier,
                    score: recency_boost(now, f.mtime) + f.tier.search_boost(),
                    match_source: "recent".to_string(),
                    snippet: None,
                });
                if hits.len() >= limit {
                    break;
                }
            }
            return Ok(SearchResponse {
                hits,
                elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                total_indexed,
            });
        }

        let norm_full = normalize_search(trimmed);
        let tokens = tokenize_query(trimmed);
        let chosung_only = is_chosung_query(trimmed);

        let mut merged: HashMap<i64, SearchHit> = HashMap::new();

        // 1) Name / Path / Chosung search
        if matches!(req.mode, SearchMode::All | SearchMode::Name) {
            let candidates =
                self.fetch_name_candidates(trimmed, &norm_full, &tokens, chosung_only)?;
            for f in candidates {
                if !filter.matches(&f) {
                    continue;
                }
                if let Some((score, source)) =
                    score_name_match(&f, &norm_full, &tokens, chosung_only, now)
                {
                    merged.insert(
                        f.id,
                        SearchHit {
                            path: f.path,
                            name: f.name,
                            parent_path: f.parent_path,
                            ext: f.ext,
                            size: f.size,
                            mtime: f.mtime,
                            is_dir: f.is_dir,
                            tier: f.tier,
                            score,
                            match_source: source.to_string(),
                            snippet: None,
                        },
                    );
                }
            }
        }

        // 2) Full-text content search (FTS5 unicode61)
        if matches!(req.mode, SearchMode::All | SearchMode::Content) && !chosung_only {
            if let Some(fts_q) = build_unicode61_fts_query(trimmed) {
                let mut stmt = self.conn.prepare(
                    "SELECT f.id, f.path, f.path_nfc_lower, f.name, f.name_nfc_lower, f.name_chosung,
                            f.parent_path, f.ext, f.size, f.mtime, f.is_dir, f.tier,
                            bm25(contents_fts) AS rank,
                            snippet(contents_fts, 0, '«', '»', '…', 20) AS snip
                     FROM contents_fts
                     JOIN files f ON f.id = contents_fts.rowid
                     WHERE contents_fts MATCH ?1
                     ORDER BY rank
                     LIMIT 300",
                )?;

                let rows = stmt.query_map(params![&fts_q], |row| {
                    let f = map_file_row(row)?;
                    let bm25_rank: f64 = row.get(12)?;
                    let snippet: String = row.get(13)?;
                    Ok((f, bm25_rank, snippet))
                });

                if let Ok(iter) = rows {
                    for item in iter.flatten() {
                        let (f, bm25_rank, snippet) = item;
                        if !filter.matches(&f) {
                            continue;
                        }
                        let content_score = (220.0 + (-bm25_rank).clamp(0.0, 40.0) * 8.0)
                            + recency_boost(now, f.mtime)
                            + f.tier.search_boost();
                        let clean_snippet = if req.include_snippets {
                            Some(clean_snippet_text(&snippet))
                        } else {
                            None
                        };

                        if let Some(existing) = merged.get_mut(&f.id) {
                            existing.score += 180.0 + (-bm25_rank).clamp(0.0, 25.0) * 4.0;
                            existing.match_source = "name+content".to_string();
                            existing.snippet = clean_snippet;
                        } else {
                            merged.insert(
                                f.id,
                                SearchHit {
                                    path: f.path,
                                    name: f.name,
                                    parent_path: f.parent_path,
                                    ext: f.ext,
                                    size: f.size,
                                    mtime: f.mtime,
                                    is_dir: f.is_dir,
                                    tier: f.tier,
                                    score: content_score,
                                    match_source: "content".to_string(),
                                    snippet: clean_snippet,
                                },
                            );
                        }
                    }
                }
            }
        }

        let mut hits: Vec<SearchHit> = merged.into_values().collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.mtime.cmp(&a.mtime))
        });
        hits.truncate(limit);

        Ok(SearchResponse {
            hits,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            total_indexed,
        })
    }

    fn fetch_name_candidates(
        &self,
        raw_query: &str,
        norm_full: &str,
        tokens: &[String],
        chosung_only: bool,
    ) -> Result<Vec<FileRow>> {
        let mut by_id: HashMap<i64, FileRow> = HashMap::new();

        if chosung_only {
            let compact: String = raw_query.chars().filter(|c| !c.is_whitespace()).collect();
            // Fast B-tree prefix range lookup on idx_files_chosung first
            if let Some(upper) = prefix_upper_bound(&compact) {
                let mut stmt = self.conn.prepare(
                    "SELECT id, path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                            parent_path, ext, size, mtime, is_dir, tier
                     FROM files
                     WHERE name_chosung >= ?1 AND name_chosung < ?2
                     LIMIT 250",
                )?;
                let rows = stmt.query_map(params![&compact, &upper], map_file_row)?;
                for r in rows {
                    let f = r?;
                    by_id.insert(f.id, f);
                }
            }
            if by_id.len() < 40 {
                let sub_pat = format!("%{}%", escape_like(&compact));
                let mut stmt = self.conn.prepare(
                    "SELECT id, path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                            parent_path, ext, size, mtime, is_dir, tier
                     FROM files
                     WHERE name_chosung LIKE ?1 ESCAPE '\\'
                     LIMIT 200",
                )?;
                let rows = stmt.query_map(params![&sub_pat], map_file_row)?;
                for r in rows {
                    let f = r?;
                    by_id.insert(f.id, f);
                }
            }
            return Ok(by_id.into_values().collect());
        }

        // True B-tree index range scan on idx_files_name_lower (O(log N), ~0.1ms even on 100k+ files)
        if let Some(first_tok) = tokens.first() {
            if let Some(upper) = prefix_upper_bound(first_tok) {
                let mut stmt = self.conn.prepare(
                    "SELECT id, path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                            parent_path, ext, size, mtime, is_dir, tier
                     FROM files
                     WHERE name_nfc_lower >= ?1 AND name_nfc_lower < ?2
                     LIMIT 250",
                )?;
                let rows = stmt.query_map(params![first_tok, &upper], map_file_row)?;
                for r in rows {
                    let f = r?;
                    by_id.insert(f.id, f);
                }
            }
        }

        if let Some(trigram_q) = build_trigram_fts_query(tokens) {
            let mut stmt = self.conn.prepare(
                "SELECT f.id, f.path, f.path_nfc_lower, f.name, f.name_nfc_lower, f.name_chosung,
                        f.parent_path, f.ext, f.size, f.mtime, f.is_dir, f.tier
                 FROM files_fts
                 JOIN files f ON f.id = files_fts.rowid
                 WHERE files_fts MATCH ?1
                 LIMIT 450",
            )?;
            if let Ok(rows) = stmt.query_map(params![&trigram_q], map_file_row) {
                for r in rows.flatten() {
                    by_id.insert(r.id, r);
                }
            }
        } else {
            let primary = tokens.first().map(String::as_str).unwrap_or(norm_full);
            let sub_pat = format!("%{}%", escape_like(primary));
            let mut stmt = self.conn.prepare(
                "SELECT id, path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                        parent_path, ext, size, mtime, is_dir, tier
                 FROM files
                 WHERE name_nfc_lower LIKE ?1 ESCAPE '\\' OR path_nfc_lower LIKE ?1 ESCAPE '\\'
                 ORDER BY mtime DESC
                 LIMIT 300",
            )?;
            let rows = stmt.query_map(params![&sub_pat], map_file_row)?;
            for r in rows {
                let f = r?;
                by_id.insert(f.id, f);
            }
        }

        Ok(by_id.into_values().collect())
    }
}

/// Literal subtree match on the unique `path` index; parameters come from `subtree_bounds`.
const SUBTREE_WHERE: &str = "path = ?1 OR (path >= ?2 AND path < ?3)";

/// `(exact root, inclusive lower, exclusive upper)` for `SUBTREE_WHERE`, ignoring trailing slashes.
/// Callers must reject an empty path first, since it would be treated like "/".
fn subtree_bounds(root: &Path) -> (String, String, String) {
    let raw = root.to_string_lossy();
    let trimmed = raw.trim_end_matches('/');
    let exact = if trimmed.is_empty() { "/" } else { trimmed };
    // '0' is the code point right after '/', so this bounds every path starting with "{trimmed}/".
    (
        exact.to_string(),
        format!("{trimmed}/"),
        format!("{trimmed}0"),
    )
}

fn tier_scan_gen_key(tier: IndexTier) -> String {
    format!("tier_scan_gen:{}", tier.as_str())
}

/// Increment and return the global generation counter. Call inside a write transaction.
fn allocate_scan_gen(tx: &rusqlite::Transaction<'_>) -> Result<i64> {
    tx.query_row(
        "INSERT INTO meta (key, value) VALUES ('scan_gen', '1')
         ON CONFLICT(key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)
         RETURNING CAST(value AS INTEGER)",
        [],
        |r| r.get(0),
    )
    .map_err(Into::into)
}

fn newer_tier_scan_started(
    tx: &rusqlite::Transaction<'_>,
    tier: IndexTier,
    scan_gen: i64,
) -> Result<bool> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key = ?1 AND CAST(value AS INTEGER) > ?2)",
        params![tier_scan_gen_key(tier), scan_gen],
        |r| r.get(0),
    )
    .map_err(Into::into)
}

fn delete_ids_in_tx(tx: &rusqlite::Transaction<'_>, ids: &[i64]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut del_files_fts = tx.prepare_cached("DELETE FROM files_fts WHERE rowid = ?1")?;
    let mut del_contents_fts = tx.prepare_cached("DELETE FROM contents_fts WHERE rowid = ?1")?;
    let mut del_file = tx.prepare_cached("DELETE FROM files WHERE id = ?1")?;
    for &id in ids {
        del_files_fts.execute(params![id])?;
        del_contents_fts.execute(params![id])?;
        del_file.execute(params![id])?;
    }
    Ok(())
}

/// Sensitive rows stay hidden even in a database that no writer has cleaned up yet.
fn is_visible(path: &str, allow: &dyn Fn(&Path) -> bool) -> bool {
    let path = Path::new(path);
    !is_sensitive_path(path) && allow(path)
}

fn is_sensitive_event(path: &str, old_path: Option<&str>) -> bool {
    is_sensitive_path(Path::new(path)) || old_path.is_some_and(|p| is_sensitive_path(Path::new(p)))
}

fn visible_event(mut ev: ChangeEvent, allow: &dyn Fn(&Path) -> bool) -> Option<ChangeEvent> {
    if is_sensitive_event(&ev.path, ev.old_path.as_deref()) || !allow(Path::new(&ev.path)) {
        return None;
    }
    ev.old_path.take_if(|old| !allow(Path::new(old)));
    Some(ev)
}

struct FileRow {
    id: i64,
    path: String,
    path_nfc_lower: String,
    name: String,
    name_nfc_lower: String,
    name_chosung: String,
    parent_path: String,
    ext: String,
    size: i64,
    mtime: i64,
    is_dir: bool,
    tier: IndexTier,
}

fn map_file_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileRow> {
    let tier_str: String = row.get(11)?;
    Ok(FileRow {
        id: row.get(0)?,
        path: row.get(1)?,
        path_nfc_lower: row.get(2)?,
        name: row.get(3)?,
        name_nfc_lower: row.get(4)?,
        name_chosung: row.get(5)?,
        parent_path: row.get(6)?,
        ext: row.get(7)?,
        size: row.get(8)?,
        mtime: row.get(9)?,
        is_dir: row.get::<_, i64>(10)? != 0,
        tier: IndexTier::from_str(&tier_str).unwrap_or(IndexTier::Warm),
    })
}

struct CompiledFilter<'a> {
    allow: &'a dyn Fn(&Path) -> bool,
    tiers: Vec<IndexTier>,
    path_prefix_lower: Option<String>,
    extensions: Vec<String>,
    modified_after: Option<i64>,
    modified_before: Option<i64>,
    directories_only: bool,
    files_only: bool,
}

impl<'a> CompiledFilter<'a> {
    fn from_query(q: &SearchQuery, allow: &'a dyn Fn(&Path) -> bool) -> Self {
        let path_prefix_lower = q.path_prefix.as_deref().and_then(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(normalize_search(
                    &expand_tilde(Path::new(trimmed)).to_string_lossy(),
                ))
            }
        });
        let extensions = q
            .extensions
            .iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        Self {
            allow,
            tiers: q.tiers.clone(),
            path_prefix_lower,
            extensions,
            modified_after: q.modified_after,
            modified_before: q.modified_before,
            directories_only: q.directories_only,
            files_only: q.files_only,
        }
    }

    fn matches(&self, f: &FileRow) -> bool {
        if !self.tiers.is_empty() && !self.tiers.contains(&f.tier) {
            return false;
        }
        if self.directories_only && !f.is_dir {
            return false;
        }
        if self.files_only && f.is_dir {
            return false;
        }
        if let Some(ref pref) = self.path_prefix_lower {
            if !f.path_nfc_lower.starts_with(pref) {
                return false;
            }
        }
        if !self.extensions.is_empty() && !self.extensions.iter().any(|e| e == &f.ext) {
            return false;
        }
        if let Some(after) = self.modified_after {
            if f.mtime < after {
                return false;
            }
        }
        if let Some(before) = self.modified_before {
            if f.mtime > before {
                return false;
            }
        }
        is_visible(&f.path, self.allow)
    }
}

fn score_name_match(
    f: &FileRow,
    norm_full: &str,
    tokens: &[String],
    chosung_only: bool,
    now: i64,
) -> Option<(f64, &'static str)> {
    let depth_bonus = (20i32 - f.path.matches('/').count() as i32).max(0) as f64;
    let recency = recency_boost(now, f.mtime);
    let tier_boost = f.tier.search_boost();

    if chosung_only {
        let compact: String = norm_full.chars().filter(|c| !c.is_whitespace()).collect();
        if f.name_chosung.starts_with(&compact) {
            return Some((650.0 + recency + depth_bonus + tier_boost, "chosung"));
        }
        if f.name_chosung.contains(&compact) {
            return Some((380.0 + recency + depth_bonus + tier_boost, "chosung"));
        }
        return None;
    }

    let stem = f
        .name_nfc_lower
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(&f.name_nfc_lower);

    let all_in_name = tokens.iter().all(|t| f.name_nfc_lower.contains(t));
    let all_in_path = tokens.iter().all(|t| f.path_nfc_lower.contains(t));

    if !all_in_path {
        return None;
    }

    let mut score = 0.0;
    let source;

    if f.name_nfc_lower == norm_full || stem == norm_full {
        score += 1200.0;
        source = "name";
    } else if f.name_nfc_lower.starts_with(norm_full) {
        score += 820.0;
        source = "name";
    } else if all_in_name {
        score += 520.0;
        if f.name_nfc_lower.contains(norm_full) {
            score += 140.0;
        }
        source = "name";
    } else {
        score += 200.0;
        if let Some(first) = tokens.first() {
            if f.name_nfc_lower.contains(first) {
                score += 100.0;
            }
        }
        source = "path";
    }

    let len_penalty = (f.name_nfc_lower.chars().count() as f64 * 0.6).min(40.0);
    Some((
        score + recency + depth_bonus + tier_boost - len_penalty,
        source,
    ))
}

fn recency_boost(now: i64, mtime: i64) -> f64 {
    let age = (now - mtime).max(0);
    if age < 3_600 {
        90.0
    } else if age < 86_400 {
        55.0
    } else if age < 7 * 86_400 {
        25.0
    } else if age < 30 * 86_400 {
        10.0
    } else {
        0.0
    }
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Compute exclusive UTF-8 upper bound for B-tree prefix range query (`col >= prefix AND col < upper`).
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let mut next_u32 = (last as u32).saturating_add(1);
        // Skip UTF-16 surrogate range
        if (0xD800..=0xDFFF).contains(&next_u32) {
            next_u32 = 0xE000;
        }
        if let Some(next_ch) = char::from_u32(next_u32) {
            chars.push(next_ch);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

fn clean_snippet_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Keep the last `max_components` path segments (e.g. `BetterIndex/src/main.rs`) for compact trigram FTS.
fn compact_path_tail(path: &str, max_components: usize) -> String {
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() <= max_components {
        return parts.join("/");
    }
    parts[parts.len() - max_components..].join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use unicode_normalization::UnicodeNormalization;

    #[test]
    fn search_supports_hangul_nfd_chosung_content_and_tier_ranking() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let mut db = IndexDb::open(&db_path).unwrap();

        let nfd_name: String = "월간보고서.md".nfd().collect();
        let now = Utc::now().timestamp();
        db.upsert_batch(
            &[
                UpsertRecord {
                    path: format!("/Users/alice/Documents/{nfd_name}"),
                    name: nfd_name,
                    parent_path: "/Users/alice/Documents".to_string(),
                    ext: "md".to_string(),
                    size: 120,
                    mtime: now,
                    ctime: now,
                    is_dir: false,
                    tier: IndexTier::Hot,
                    content: Some("이번 분기 프로젝트 매출 요약 및 핵심 지표".to_string()),
                    content_attempted: true,
                },
                UpsertRecord {
                    path: "/Users/alice/Archives/월간보고서_구버전.md".to_string(),
                    name: "월간보고서_구버전.md".to_string(),
                    parent_path: "/Users/alice/Archives".to_string(),
                    ext: "md".to_string(),
                    size: 120,
                    mtime: now,
                    ctime: now,
                    is_dir: false,
                    tier: IndexTier::Cold,
                    content: None,
                    content_attempted: true,
                },
                UpsertRecord {
                    path: "/Users/alice/Projects/BetterIndex/src/mcp.rs".to_string(),
                    name: "mcp.rs".to_string(),
                    parent_path: "/Users/alice/Projects/BetterIndex/src".to_string(),
                    ext: "rs".to_string(),
                    size: 4000,
                    mtime: now - 100,
                    ctime: now - 100,
                    is_dir: false,
                    tier: IndexTier::Warm,
                    content: Some(
                        "pub fn handle_mcp_request() { /* spotlight indexer */ }".to_string(),
                    ),
                    content_attempted: true,
                },
            ],
            Some(1),
        )
        .unwrap();

        // NFC query matches both, with Hot ranked above Cold
        let res = db.search(&SearchQuery::simple("보고서")).unwrap();
        assert_eq!(res.hits.len(), 2);
        assert_eq!(res.hits[0].tier, IndexTier::Hot);
        assert_eq!(res.hits[1].tier, IndexTier::Cold);

        // Tier filtering restricts strictly to Cold
        let mut cold_q = SearchQuery::simple("보고서");
        cold_q.tiers = vec![IndexTier::Cold];
        let cold_res = db.search(&cold_q).unwrap();
        assert_eq!(cold_res.hits.len(), 1);
        assert_eq!(cold_res.hits[0].tier, IndexTier::Cold);

        // Korean chosung search
        let res_cho = db.search(&SearchQuery::simple("ㅇㄱㅂㄱㅅ")).unwrap();
        assert_eq!(res_cho.hits.len(), 2);
        assert_eq!(res_cho.hits[0].match_source, "chosung");

        // Full-text Korean content search
        let res_content = db.search(&SearchQuery::simple("매출")).unwrap();
        assert_eq!(res_content.hits.len(), 1);
        assert_eq!(res_content.hits[0].match_source, "content");
        assert!(
            res_content.hits[0]
                .snippet
                .as_deref()
                .unwrap()
                .contains("매출")
        );

        // English content search
        let res_eng = db.search(&SearchQuery::simple("spotlight")).unwrap();
        assert_eq!(res_eng.hits.len(), 1);
        assert_eq!(res_eng.hits[0].name, "mcp.rs");
    }

    fn record(path: &str, tier: IndexTier, content: &str) -> UpsertRecord {
        let p = Path::new(path);
        UpsertRecord {
            path: path.to_string(),
            name: p
                .file_name()
                .unwrap_or(p.as_os_str())
                .to_string_lossy()
                .to_string(),
            parent_path: String::new(),
            ext: "txt".to_string(),
            size: content.len() as i64,
            mtime: 1,
            ctime: 1,
            is_dir: false,
            tier,
            content: Some(content.to_string()),
            content_attempted: true,
        }
    }

    fn subtree_paths(db: &IndexDb, root: &str) -> Vec<String> {
        let map = db.load_existing_map_for_prefix(Path::new(root)).unwrap();
        let mut paths: Vec<String> = map.into_keys().collect();
        paths.sort();
        paths
    }

    fn snapshot(db: &IndexDb, path: &str) -> (i64, i64) {
        let meta = db.load_existing_map_for_prefix(Path::new(path)).unwrap()[path];
        (meta.id, meta.scan_gen)
    }

    /// (files, files_fts, contents_fts) row counts.
    fn row_counts(db: &IndexDb) -> (i64, i64, i64) {
        db.conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM files), (SELECT COUNT(*) FROM files_fts),
                        (SELECT COUNT(*) FROM contents_fts)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    }

    fn content_hits(db: &IndexDb, token: &str) -> usize {
        db.search(&SearchQuery::simple(token)).unwrap().hits.len()
    }

    #[test]
    fn subtree_lookup_and_delete_are_literal_and_indexed() {
        let dir = tempdir().unwrap();
        let mut db = IndexDb::open(&dir.path().join("test.db")).unwrap();
        let nfd: String = "/한글".nfd().collect();
        let paths = [
            "/",
            "/a_b",
            "/a_b/x",
            "/a_b/\u{10FFFF}",
            "/a_b-2/x",
            "/a_b.txt",
            "/a_b0",
            "/aXb/x",
            "/A_B/x",
            "/p%q/x",
            "/pZZq/x",
            "/한글/x",
            "/한글2/x",
        ];
        let mut records: Vec<_> = paths
            .iter()
            .map(|p| record(p, IndexTier::Warm, "body"))
            .collect();
        records.push(record(&format!("{nfd}/x"), IndexTier::Warm, "body"));
        db.upsert_batch(&records, None).unwrap();

        let expected = ["/a_b", "/a_b/x", "/a_b/\u{10FFFF}"];
        assert_eq!(subtree_paths(&db, "/a_b"), expected);
        assert_eq!(subtree_paths(&db, "/a_b/"), expected);
        assert_eq!(subtree_paths(&db, "/p%q"), ["/p%q/x"]);
        assert_eq!(subtree_paths(&db, "/한글"), ["/한글/x"]);
        assert_eq!(subtree_paths(&db, "/").len(), records.len());

        let plan: Vec<String> = db
            .conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT id FROM files WHERE {SUBTREE_WHERE}"
            ))
            .unwrap()
            .query_map(params!["/a", "/a/", "/a0"], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            !plan.iter().any(|step| step.starts_with("SCAN")),
            "{plan:?}"
        );

        assert_eq!(db.delete_path_tree(Path::new("/a_b/")).unwrap(), 3);
        assert_eq!(db.delete_path_tree(Path::new("/p%q")).unwrap(), 1);
        assert_eq!(db.delete_path_tree(Path::new("/한글")).unwrap(), 1);
        assert_eq!(row_counts(&db), (9, 9, 9));
        assert_eq!(subtree_paths(&db, "/aXb"), ["/aXb/x"]);
        assert_eq!(subtree_paths(&db, "/A_B"), ["/A_B/x"]);
        assert_eq!(subtree_paths(&db, &nfd).len(), 1);

        // An empty path is not the root directory.
        assert!(subtree_paths(&db, "").is_empty());
        assert_eq!(db.delete_path_tree(Path::new("")).unwrap(), 0);
        assert_eq!(row_counts(&db), (9, 9, 9));

        assert_eq!(db.delete_path_tree(Path::new("/")).unwrap(), 9);
        assert_eq!(row_counts(&db), (0, 0, 0));
    }

    #[test]
    fn older_scan_cannot_overwrite_or_prune_watcher_rows() {
        let dir = tempdir().unwrap();
        let mut db = IndexDb::open(&dir.path().join("test.db")).unwrap();
        let tier = IndexTier::Warm;
        db.upsert_batch(
            &[
                record("/r/edited", tier, "original"),
                record("/r/recreated", tier, "original"),
                record("/r/gone", tier, "original"),
            ],
            None,
        )
        .unwrap();

        let scan = db.begin_tier_scan(tier).unwrap();
        let candidates = ["/r/edited", "/r/recreated", "/r/gone"].map(|p| snapshot(&db, p));

        db.delete_path_tree(Path::new("/r/recreated")).unwrap();
        db.upsert_batch(
            &[
                record("/r/edited", tier, "watchertoken"),
                record("/r/recreated", tier, "watchertoken"),
            ],
            None,
        )
        .unwrap();
        let edited = snapshot(&db, "/r/edited");
        assert!(edited.1 > scan);
        assert_eq!(
            edited.1,
            snapshot(&db, "/r/recreated").1,
            "one generation per batch"
        );

        // The slow scan flushes what it read before the watcher event, then prunes.
        let slow_flush = [
            record("/r/edited", IndexTier::Hot, "staletoken"),
            record("/r/new", tier, "newtoken"),
        ];
        let written = db.upsert_batch_counted(&slow_flush, Some(scan)).unwrap();
        assert_eq!(written, 1, "only the row without a newer generation");
        assert_eq!(content_hits(&db, "staletoken"), 0);
        assert_eq!(content_hits(&db, "watchertoken"), 2);
        assert_eq!(db.get_file_info("/r/edited").unwrap().unwrap().tier, tier);

        assert_eq!(db.prune_unseen(&candidates, tier, scan).unwrap(), 1);
        let kept = ["/r/edited", "/r/new", "/r/recreated"];
        assert_eq!(subtree_paths(&db, "/r"), kept);
        assert_eq!(db.prune_orphaned_tier_entries(tier, &[], scan).unwrap(), 0);
        assert_eq!(row_counts(&db), (3, 3, 3));
    }

    #[test]
    fn overlapping_scans_block_prune_only_within_the_same_tier() {
        let dir = tempdir().unwrap();
        let mut db = IndexDb::open(&dir.path().join("test.db")).unwrap();
        let tier = IndexTier::Warm;
        db.upsert_batch(
            &[
                record("/r/a", tier, "body"),
                record("/r/moved", tier, "body"),
            ],
            None,
        )
        .unwrap();
        let candidates = ["/r/a", "/r/moved"].map(|p| snapshot(&db, p));

        let older = db.begin_tier_scan(tier).unwrap();
        let newer = db.begin_tier_scan(tier).unwrap();
        // The newer scan sees both rows unchanged and therefore writes nothing.
        assert_eq!(db.prune_unseen(&candidates, tier, older).unwrap(), 0);
        assert_eq!(db.prune_orphaned_tier_entries(tier, &[], older).unwrap(), 0);

        // A later Hot scan takes over one row but must not block the Warm prune of the other.
        let hot = db.begin_tier_scan(IndexTier::Hot).unwrap();
        db.upsert_batch(&[record("/r/moved", IndexTier::Hot, "body")], Some(hot))
            .unwrap();
        assert_eq!(db.prune_unseen(&candidates, tier, newer).unwrap(), 1);
        assert_eq!(subtree_paths(&db, "/r"), ["/r/moved"]);
        assert_eq!(row_counts(&db), (1, 1, 1));
    }
}
