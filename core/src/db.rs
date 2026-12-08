use crate::config::expand_tilde;
use crate::models::{
    ChangeEvent, ChangeKind, FileInfo, IndexTier, RecentChangesQuery, SearchHit, SearchMode,
    SearchQuery, SearchResponse,
};
use crate::text::{
    build_trigram_fts_query, build_unicode61_fts_query, extract_chosung, is_chosung_query,
    normalize_nfc, normalize_search, tokenize_query,
};
use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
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
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create DB directory {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open SQLite DB at {}", path.display()))?;
        let db = Self {
            conn,
            path: path.to_path_buf(),
        };
        db.configure_pragmas()?;
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_readonly(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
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

    fn ensure_column(&self, table: &str, column: &str, definition: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA table_info({table})"))?;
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

    pub fn next_scan_gen(&self) -> Result<i64> {
        let current: i64 = self
            .get_meta("scan_gen")?
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let next = current + 1;
        self.set_meta("scan_gen", &next.to_string())?;
        Ok(next)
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

    pub fn load_existing_map_for_prefix(&self, root: &Path) -> Result<HashMap<String, ExistingFileMeta>> {
        let root_str = root.to_string_lossy().to_string();
        let prefix = if root_str.ends_with('/') {
            format!("{root_str}%")
        } else {
            format!("{root_str}/%")
        };

        let mut stmt = self.conn.prepare(
            "SELECT id, path, mtime, size, tier, content_indexed, content_mtime
             FROM files
             WHERE path = ?1 OR path LIKE ?2",
        )?;

        let mut map = HashMap::new();
        let rows = stmt.query_map(params![root_str, prefix], |row| {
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
                },
            ))
        })?;

        for row in rows {
            let (path, meta) = row?;
            map.insert(path, meta);
        }
        Ok(map)
    }

    /// Touch scan_gen for unchanged files in a single transaction so stale pruning preserves them.
    pub fn mark_scan_gen_batch(&mut self, ids: &[i64], scan_gen: i64) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("UPDATE files SET scan_gen = ?1 WHERE id = ?2")?;
            for &id in ids {
                stmt.execute(params![scan_gen, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Upsert a batch of file metadata + tier + optional content inside a single SQLite transaction.
    pub fn upsert_batch(&mut self, records: &[UpsertRecord], scan_gen: Option<i64>) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut select_id = tx.prepare_cached("SELECT id FROM files WHERE path = ?1")?;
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
                    scan_gen = COALESCE(?16, scan_gen)
                 WHERE id = ?1",
            )?;
            let mut del_files_fts = tx.prepare_cached("DELETE FROM files_fts WHERE rowid = ?1")?;
            let mut ins_files_fts = tx.prepare_cached(
                "INSERT INTO files_fts (rowid, name_nfc, path_nfc) VALUES (?1, ?2, ?3)",
            )?;
            let mut del_contents_fts =
                tx.prepare_cached("DELETE FROM contents_fts WHERE rowid = ?1")?;
            let mut ins_contents_fts = tx.prepare_cached(
                "INSERT INTO contents_fts (rowid, content) VALUES (?1, ?2)",
            )?;

            for rec in records {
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

                let existing_id: Option<i64> = select_id
                    .query_row(params![&rec.path], |r| r.get(0))
                    .optional()?;

                let file_id = if let Some(id) = existing_id {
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
                        scan_gen,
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
                        scan_gen.unwrap_or(0),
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
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Delete a file or entire directory subtree from the index.
    pub fn delete_path_tree(&mut self, path: &Path) -> Result<usize> {
        let path_str = path.to_string_lossy().to_string();
        let prefix = if path_str.ends_with('/') {
            format!("{path_str}%")
        } else {
            format!("{path_str}/%")
        };

        let tx = self.conn.transaction()?;
        let ids: Vec<i64> = {
            let mut stmt =
                tx.prepare("SELECT id FROM files WHERE path = ?1 OR path LIKE ?2")?;
            let rows = stmt.query_map(params![&path_str, &prefix], |r| r.get(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        delete_ids_in_tx(&tx, &ids)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Remove stale entries belonging to `tier` under `root` whose `scan_gen` is older than `current_gen`.
    /// Scoped by `tier` so nested Hot/Cold roots inside a Warm parent root are never pruned by Warm!
    pub fn prune_stale_under_root(
        &mut self,
        root: &Path,
        current_gen: i64,
        tier: IndexTier,
    ) -> Result<usize> {
        let root_str = root.to_string_lossy().to_string();
        let prefix = if root_str.ends_with('/') {
            format!("{root_str}%")
        } else {
            format!("{root_str}/%")
        };

        let tx = self.conn.transaction()?;
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM files
                 WHERE (path = ?1 OR path LIKE ?2) AND tier = ?3 AND scan_gen < ?4",
            )?;
            let rows = stmt.query_map(
                params![&root_str, &prefix, tier.as_str(), current_gen],
                |r| r.get(0),
            )?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        delete_ids_in_tx(&tx, &ids)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Remove entries tagged with `tier` whose path is no longer under any active root of that tier.
    pub fn prune_orphaned_tier_entries(
        &mut self,
        tier: IndexTier,
        active_roots: &[PathBuf],
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT id, path FROM files WHERE tier = ?1")?;
            let rows = stmt.query_map(params![tier.as_str()], |r| {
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

        let fetch_limit =
            if prefix_norm.is_some() || !query.event_types.is_empty() || !query.tiers.is_empty() {
                (limit * 6).min(3000)
            } else {
                limit
            };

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
            events.push(ev);
            if events.len() >= limit as usize {
                break;
            }
        }

        Ok(events)
    }

    pub fn get_file_info(&self, path: &str) -> Result<Option<FileInfo>> {
        let expanded = expand_tilde(Path::new(path));
        let path_str = expanded.to_string_lossy().to_string();
        let path_nfc_lower = normalize_search(&path_str);

        let row = self
            .conn
            .query_row(
                "SELECT path, name, parent_path, ext, size, mtime, ctime, is_dir, tier, content_indexed
                 FROM files
                 WHERE path = ?1 OR path_nfc_lower = ?2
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

        let mut stmt = self.conn.prepare(
            "SELECT id, path, name, event_type, tier, timestamp, old_path, size, is_dir
             FROM change_events
             WHERE path = ?1 OR path_nfc_lower = ?2
             ORDER BY timestamp DESC, id DESC
             LIMIT 10",
        )?;
        let recent_changes = stmt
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
            .collect::<std::result::Result<Vec<_>, _>>()?;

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
        let expanded = expand_tilde(Path::new(path));
        let path_str = expanded.to_string_lossy().to_string();
        let path_nfc_lower = normalize_search(&path_str);

        let content: Option<String> = self
            .conn
            .query_row(
                "SELECT c.content
                 FROM files f
                 JOIN contents_fts c ON c.rowid = f.id
                 WHERE f.path = ?1 OR f.path_nfc_lower = ?2
                 LIMIT 1",
                params![&path_str, &path_nfc_lower],
                |r| r.get(0),
            )
            .optional()?;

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
        let (entries_count, files_count, content_indexed_count): (u64, u64, u64) = self
            .conn
            .query_row(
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
        let (total_entries, total_dirs, content_indexed_files): (u64, u64, u64) = self
            .conn
            .query_row(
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
        let recent_changes_count: u64 = self
            .conn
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
        let started = Instant::now();
        let now = Utc::now().timestamp();
        let limit = req.limit.clamp(1, 200);
        let total_indexed: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))?
            as u64;

        let filter = CompiledFilter::from_query(req);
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
            let candidates = self.fetch_name_candidates(trimmed, &norm_full, &tokens, chosung_only)?;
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

struct CompiledFilter {
    tiers: Vec<IndexTier>,
    path_prefix_lower: Option<String>,
    extensions: Vec<String>,
    modified_after: Option<i64>,
    modified_before: Option<i64>,
    directories_only: bool,
    files_only: bool,
}

impl CompiledFilter {
    fn from_query(q: &SearchQuery) -> Self {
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
        true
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
    Some((score + recency + depth_bonus + tier_boost - len_penalty, source))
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
                    content: Some("pub fn handle_mcp_request() { /* spotlight indexer */ }".to_string()),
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
        assert!(res_content.hits[0].snippet.as_deref().unwrap().contains("매출"));

        // English content search
        let res_eng = db.search(&SearchQuery::simple("spotlight")).unwrap();
        assert_eq!(res_eng.hits.len(), 1);
        assert_eq!(res_eng.hits[0].name, "mcp.rs");
    }
}
