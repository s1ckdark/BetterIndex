use crate::config::Config;
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum IndexTier {
    Hot,
    #[default]
    Warm,
    Cold,
}

impl IndexTier {
    pub const ALL: [IndexTier; 3] = [IndexTier::Hot, IndexTier::Warm, IndexTier::Cold];

    pub fn as_str(&self) -> &'static str {
        match self {
            IndexTier::Hot => "hot",
            IndexTier::Warm => "warm",
            IndexTier::Cold => "cold",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hot" => Some(IndexTier::Hot),
            "warm" => Some(IndexTier::Warm),
            "cold" => Some(IndexTier::Cold),
            _ => None,
        }
    }

    /// Higher priority breaks ties when two tiers specify the exact same root path.
    pub fn priority(&self) -> u8 {
        match self {
            IndexTier::Hot => 3,
            IndexTier::Warm => 2,
            IndexTier::Cold => 1,
        }
    }

    /// Search ranking boost reflecting usage temperature.
    pub fn search_boost(&self) -> f64 {
        match self {
            IndexTier::Hot => 90.0,
            IndexTier::Warm => 30.0,
            IndexTier::Cold => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    /// Incremental scan checking mtime/size so only new/changed/deleted files are processed.
    #[default]
    Incremental,
    /// Periodic full re-validation scan across all entries in the tier.
    PeriodicFull,
}

impl SyncMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            SyncMode::Incremental => "incremental",
            SyncMode::PeriodicFull => "periodic_full",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    All,
    Name,
    Content,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    pub query: String,
    #[serde(default)]
    pub mode: SearchMode,
    #[serde(default)]
    pub tiers: Vec<IndexTier>,
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub modified_after: Option<i64>,
    #[serde(default)]
    pub modified_before: Option<i64>,
    #[serde(default)]
    pub directories_only: bool,
    #[serde(default)]
    pub files_only: bool,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default = "default_true")]
    pub include_snippets: bool,
}

fn default_limit() -> usize {
    30
}

fn default_true() -> bool {
    true
}

impl SearchQuery {
    pub fn simple(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            mode: SearchMode::All,
            tiers: Vec::new(),
            path_prefix: None,
            extensions: Vec::new(),
            modified_after: None,
            modified_before: None,
            directories_only: false,
            files_only: false,
            limit: default_limit(),
            include_snippets: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    pub parent_path: String,
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub is_dir: bool,
    pub tier: IndexTier,
    pub score: f64,
    /// Where the hit matched: "name", "path", "chosung", "content", or "name+content"
    pub match_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
    pub elapsed_ms: f64,
    pub total_indexed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Created,
    Modified,
    Deleted,
    Renamed,
}

impl ChangeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ChangeKind::Created => "created",
            ChangeKind::Modified => "modified",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Renamed => "renamed",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "created" => ChangeKind::Created,
            "modified" => ChangeKind::Modified,
            "deleted" => ChangeKind::Deleted,
            "renamed" => ChangeKind::Renamed,
            _ => ChangeKind::Modified,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeEvent {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub event_type: ChangeKind,
    pub tier: IndexTier,
    pub timestamp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub size: Option<i64>,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentChangesQuery {
    #[serde(default)]
    pub since_ts: Option<i64>,
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub tiers: Vec<IndexTier>,
    #[serde(default)]
    pub event_types: Vec<ChangeKind>,
    #[serde(default = "default_recent_limit")]
    pub limit: usize,
}

fn default_recent_limit() -> usize {
    50
}

fn default_preview_chars() -> usize {
    6000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInfo {
    pub path: String,
    pub name: String,
    pub parent_path: String,
    pub ext: String,
    pub size: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub is_dir: bool,
    pub tier: IndexTier,
    pub content_indexed: bool,
    pub exists_on_disk: bool,
    pub recent_changes: Vec<ChangeEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierStatus {
    pub tier: IndexTier,
    pub enabled: bool,
    pub indexing: bool,
    pub realtime_watch: bool,
    pub sync_mode: SyncMode,
    pub interval_secs: u64,
    pub index_content: bool,
    pub roots: Vec<String>,
    pub entries_count: u64,
    pub files_count: u64,
    pub content_indexed_count: u64,
    pub last_scan_at: Option<i64>,
    pub last_scan_duration_ms: Option<u64>,
    pub next_scan_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexStatus {
    pub daemon_running: bool,
    pub indexing: bool,
    pub total_entries: u64,
    pub total_files: u64,
    pub total_dirs: u64,
    pub content_indexed_files: u64,
    pub recent_changes_count: u64,
    pub db_size_bytes: u64,
    pub watched_roots: Vec<String>,
    pub tiers: Vec<TierStatus>,
    pub last_scan_completed_at: Option<i64>,
    pub last_scan_duration_ms: Option<u64>,
    pub current_scan_scanned: u64,
    pub socket_path: String,
    pub db_path: String,
    pub config_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum RpcRequest {
    Ping,
    Status,
    Search(SearchQuery),
    RecentChanges(RecentChangesQuery),
    GetFileInfo {
        path: String,
    },
    GetPreview {
        path: String,
        #[serde(default = "default_preview_chars")]
        max_chars: usize,
    },
    OpenFile {
        path: String,
        app: Option<String>,
    },
    RevealInFinder {
        path: String,
    },
    OpenInTerminal {
        path: String,
    },
    Reindex {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        tier: Option<IndexTier>,
        #[serde(default)]
        full: bool,
    },
    GetConfig,
    UpdateConfig(Config),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "ok", rename_all = "snake_case")]
pub enum RpcResponse {
    #[serde(rename = "true")]
    Success { result: serde_json::Value },
    #[serde(rename = "false")]
    Error { error: String },
}

impl RpcResponse {
    pub fn ok<T: Serialize>(value: T) -> Self {
        match serde_json::to_value(value) {
            Ok(v) => RpcResponse::Success { result: v },
            Err(e) => RpcResponse::Error {
                error: format!("Serialization error: {e}"),
            },
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        RpcResponse::Error { error: msg.into() }
    }
}
