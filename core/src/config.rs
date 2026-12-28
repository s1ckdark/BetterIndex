use crate::models::{IndexTier, SyncMode};
use crate::private_fs;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierConfig {
    /// Whether indexing/watching is enabled for this tier.
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// Directories belonging to this tier (longest-prefix routing resolves overlaps).
    #[serde(default)]
    pub roots: Vec<PathBuf>,

    /// Whether real-time filesystem watching (macOS FSEvents / Linux inotify) is enabled for this tier.
    #[serde(default)]
    pub realtime_watch: bool,

    /// Periodic scan mode: `incremental` (Hot/Warm default) or `periodic_full` (Cold default).
    #[serde(default)]
    pub sync_mode: SyncMode,

    /// Periodic indexing interval in seconds (`0` disables scheduled sweeps, manual/realtime only).
    #[serde(default)]
    pub interval_secs: u64,

    /// Whether full-text content indexing (FTS5) is enabled for files in this tier.
    #[serde(default = "default_true")]
    pub index_content: bool,

    /// Optional per-tier max content size override in bytes (falls back to global `max_content_bytes`).
    #[serde(default)]
    pub max_content_bytes: Option<u64>,

    /// FSEvents debounce window in milliseconds for this tier.
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TiersConfig {
    #[serde(default = "default_hot_tier")]
    pub hot: TierConfig,
    #[serde(default = "default_warm_tier")]
    pub warm: TierConfig,
    #[serde(default = "default_cold_tier")]
    pub cold: TierConfig,
}

impl Default for TiersConfig {
    fn default() -> Self {
        Self {
            hot: default_hot_tier(),
            warm: default_warm_tier(),
            cold: default_cold_tier(),
        }
    }
}

impl TiersConfig {
    pub fn get(&self, tier: IndexTier) -> &TierConfig {
        match tier {
            IndexTier::Hot => &self.hot,
            IndexTier::Warm => &self.warm,
            IndexTier::Cold => &self.cold,
        }
    }

    pub fn get_mut(&mut self, tier: IndexTier) -> &mut TierConfig {
        match tier {
            IndexTier::Hot => &mut self.hot,
            IndexTier::Warm => &mut self.warm,
            IndexTier::Cold => &mut self.cold,
        }
    }
}

fn default_hot_tier() -> TierConfig {
    let mut roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        for candidate in [
            "Desktop",
            "Documents",
            "Downloads",
            "iWorks",
            "Projects",
            "Developer",
            "Workspace",
        ] {
            let p = home.join(candidate);
            if p.exists() {
                roots.push(p);
            }
        }
    }

    TierConfig {
        enabled: true,
        roots,
        realtime_watch: true,
        sync_mode: SyncMode::Incremental,
        interval_secs: 300, // 5-minute incremental reconciliation + instant FSEvents
        index_content: true,
        max_content_bytes: None,
        debounce_ms: 200,
    }
}

fn default_warm_tier() -> TierConfig {
    let mut roots = Vec::new();
    if let Some(home) = dirs::home_dir() {
        roots.push(home);
    }

    TierConfig {
        enabled: true,
        roots,
        realtime_watch: true,
        sync_mode: SyncMode::Incremental,
        interval_secs: 1_800, // 30-minute incremental sweep
        index_content: true,
        max_content_bytes: None,
        debounce_ms: 1_000,
    }
}

fn default_cold_tier() -> TierConfig {
    TierConfig {
        enabled: true,
        roots: Vec::new(),
        realtime_watch: false,
        sync_mode: SyncMode::PeriodicFull,
        interval_secs: 86_400, // 24-hour periodic archive scan (no FSEvents overhead)
        index_content: false,  // Metadata-only by default for huge archive folders
        max_content_bytes: Some(256 * 1024),
        debounce_ms: 2_000,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Legacy flat roots field (kept for backward compatibility; prefer `[tiers]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<PathBuf>,

    /// ELK-style Hot / Warm / Cold tiered indexing policies.
    #[serde(default)]
    pub tiers: TiersConfig,

    /// Directory names or glob patterns to exclude globally across all tiers.
    #[serde(default = "default_exclude_patterns")]
    pub exclude_patterns: Vec<String>,

    /// Global full-text content indexing switch (must also be enabled on the tier).
    #[serde(default = "default_true")]
    pub index_content: bool,

    /// Default maximum file size (in bytes) eligible for plain text/code content indexing
    /// (also serves as the cap on extracted UTF-8 text stored in SQLite FTS5 per document).
    #[serde(default = "default_max_content_bytes")]
    pub max_content_bytes: u64,

    /// Maximum on-disk file size (in bytes) eligible for rich document extraction
    /// (`.pdf`, `.docx`, `.xlsx`, `.pptx`, `.hwpx`, `.odt`, `.ods`, `.odp`, `.rtf`).
    #[serde(default = "default_max_document_bytes")]
    pub max_document_bytes: u64,

    /// Maximum number of change events to keep in SQLite history.
    #[serde(default = "default_max_change_events")]
    pub max_change_events: usize,

    /// Global fallback debounce window (milliseconds) for batching FSEvents updates.
    #[serde(default = "default_debounce_ms")]
    pub watcher_debounce_ms: u64,

    /// Custom data directory override (DB, Unix socket, PID).
    /// Defaults to ~/Library/Application Support/BetterIndex (macOS) or ~/.local/share/BetterIndex (Linux).
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
}

fn default_true() -> bool {
    true
}

fn default_max_content_bytes() -> u64 {
    512 * 1024 // 512 KB
}

fn default_max_document_bytes() -> u64 {
    25 * 1024 * 1024 // 25 MB for rich containers (PDF/DOCX/XLSX/PPTX/HWPX)
}

fn default_max_change_events() -> usize {
    50_000
}

fn default_debounce_ms() -> u64 {
    250
}

impl Default for Config {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            tiers: TiersConfig::default(),
            exclude_patterns: default_exclude_patterns(),
            index_content: true,
            max_content_bytes: default_max_content_bytes(),
            max_document_bytes: default_max_document_bytes(),
            max_change_events: default_max_change_events(),
            watcher_debounce_ms: default_debounce_ms(),
            data_dir: None,
        }
    }
}

pub fn default_exclude_patterns() -> Vec<String> {
    [
        // macOS system & noisy user library folders
        "Library",
        ".Trash",
        ".Spotlight-V100",
        ".fseventsd",
        ".DocumentRevisions-V100",
        ".TemporaryItems",
        ".DS_Store",
        "Applications",
        // Version control & caches
        ".git",
        ".hg",
        ".svn",
        ".cache",
        ".caches",
        ".local",
        ".tmp",
        // Language toolchains & package managers
        "node_modules",
        ".npm",
        ".pnpm-store",
        ".yarn",
        ".bun",
        ".nvm",
        ".asdf",
        ".cargo",
        ".rustup",
        ".pyenv",
        ".rbenv",
        ".go",
        ".gradle",
        ".m2",
        ".cocoapods",
        "Pods",
        "__pycache__",
        ".venv",
        "venv",
        ".tox",
        ".pytest_cache",
        ".mypy_cache",
        // Build outputs
        "target",
        ".build",
        "DerivedData",
        ".next",
        ".nuxt",
        ".turbo",
        "dist",
        "build",
        ".parcel-cache",
        // IDE & agent internal caches
        ".gemini",
        ".codex",
        ".claude",
        ".cursor",
        ".vscode/extensions",
        // macOS bundles that contain thousands of internal files
        "*.app",
        "*.framework",
        "*.xcarchive",
        "*.xcodeproj/xcuserdata",
        "*.xcodeproj/project.xcworkspace/xcuserdata",
        "*.photoslibrary",
        "*.musiclibrary",
        // Linux desktop, Snap/Flatpak, browser & virtual filesystem noise
        "snap",
        ".var",
        ".flatpak",
        ".steam",
        ".wine",
        ".mozilla",
        ".thunderbird",
        ".gvfs",
        "gvfs",
        "lost+found",
        ".Trash-*",
        "*.AppImage",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

impl Config {
    /// Default config file path: `~/.config/betterindex/config.toml`
    pub fn default_config_path() -> PathBuf {
        if let Ok(custom) = std::env::var("BETTERINDEX_CONFIG") {
            return PathBuf::from(custom);
        }
        let base = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("betterindex");
        base.join("config.toml")
    }

    /// Data directory for index.db, betterindex.sock, daemon.pid, logs.
    pub fn resolved_data_dir(&self) -> PathBuf {
        if let Some(ref custom) = self.data_dir {
            return expand_tilde(custom);
        }
        if let Ok(env_dir) = std::env::var("BETTERINDEX_DATA_DIR") {
            return PathBuf::from(env_dir);
        }
        dirs::data_local_dir()
            .unwrap_or_else(|| {
                let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
                #[cfg(target_os = "macos")]
                {
                    home.join("Library").join("Application Support")
                }
                #[cfg(not(target_os = "macos"))]
                {
                    home.join(".local").join("share")
                }
            })
            .join("BetterIndex")
    }

    pub fn db_path(&self) -> PathBuf {
        self.resolved_data_dir().join("index.db")
    }

    pub fn socket_path(&self) -> PathBuf {
        self.resolved_data_dir().join("betterindex.sock")
    }

    pub fn pid_path(&self) -> PathBuf {
        self.resolved_data_dir().join("daemon.pid")
    }

    /// Build a longest-prefix TierRouter from the active configuration.
    pub fn tier_router(&self) -> TierRouter {
        TierRouter::from_config(self)
    }

    /// Effective content indexing setting for a given tier.
    pub fn content_enabled_for_tier(&self, tier: IndexTier) -> bool {
        self.index_content && self.tiers.get(tier).index_content
    }

    /// Effective max plain-text size (and max extracted FTS text size) in bytes for a given tier.
    pub fn max_content_bytes_for_tier(&self, tier: IndexTier) -> u64 {
        self.tiers
            .get(tier)
            .max_content_bytes
            .unwrap_or(self.max_content_bytes)
    }

    /// Check whether a classified file is eligible for content extraction in `tier`.
    pub fn is_eligible_for_content(
        &self,
        tier: IndexTier,
        kind: crate::extract::DocumentKind,
        file_size: u64,
    ) -> bool {
        if !self.content_enabled_for_tier(tier) {
            return false;
        }
        if kind.is_rich_document() {
            file_size <= self.max_document_bytes
        } else {
            file_size <= self.max_content_bytes_for_tier(tier)
        }
    }

    /// All resolved existing root directories across all enabled tiers (deduplicated).
    pub fn resolved_roots(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for tier in IndexTier::ALL {
            let tc = self.tiers.get(tier);
            if !tc.enabled {
                continue;
            }
            for r in &tc.roots {
                let expanded = expand_tilde(r);
                if expanded.exists() && !out.contains(&expanded) {
                    out.push(expanded);
                }
            }
        }
        // Legacy fallback if someone programmatically constructed Config with only `roots` set
        if out.is_empty() && !self.roots.is_empty() {
            for r in &self.roots {
                let expanded = expand_tilde(r);
                if expanded.exists() && !out.contains(&expanded) {
                    out.push(expanded);
                }
            }
        }
        out
    }

    /// Resolved existing root directories for a single tier.
    pub fn resolved_roots_for_tier(&self, tier: IndexTier) -> Vec<PathBuf> {
        let tc = self.tiers.get(tier);
        if !tc.enabled {
            return Vec::new();
        }
        let mut out = Vec::new();
        for r in &tc.roots {
            let expanded = expand_tilde(r);
            if expanded.exists() && !out.contains(&expanded) {
                out.push(expanded);
            }
        }
        out
    }

    pub fn load_or_create(path: Option<&Path>) -> Result<Self> {
        let config_path = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_config_path);

        if config_path.exists() {
            Self::load(&config_path)
        } else {
            let cfg = Config::default();
            cfg.save(Some(&config_path))?;
            Ok(cfg)
        }
    }

    /// Load an existing config file, restricting it to its owner when it is a regular file of ours.
    pub fn load(config_path: &Path) -> Result<Self> {
        if let Err(e) = private_fs::tighten_existing_file(config_path) {
            tracing::warn!("Could not restrict config permissions: {e}");
        }
        let raw = fs::read_to_string(config_path)
            .with_context(|| format!("Failed to read config at {}", config_path.display()))?;
        let has_tiers_section = raw.contains("[tiers");
        let mut cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("Failed to parse config at {}", config_path.display()))?;

        // Migrate legacy v0.1 flat `roots` into tiers if `[tiers]` was absent
        if !has_tiers_section && !cfg.roots.is_empty() {
            cfg.tiers.hot.roots.clear();
            cfg.tiers.warm.roots = cfg.roots.clone();
            cfg.tiers.cold.roots.clear();
            cfg.roots.clear();
        }
        Ok(cfg)
    }

    pub fn save(&self, path: Option<&Path>) -> Result<()> {
        let config_path = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_config_path);

        if let Some(parent) = config_path.parent() {
            private_fs::ensure_private_dir(parent)
                .with_context(|| format!("Failed to create config dir {}", parent.display()))?;
        }
        let rendered = toml::to_string_pretty(self).context("Failed to serialize config")?;
        private_fs::replace_private_file(&config_path, rendered.as_bytes())
            .with_context(|| format!("Failed to write config at {}", config_path.display()))?;
        Ok(())
    }

    pub fn ensure_data_dir(&self) -> Result<PathBuf> {
        let dir = self.resolved_data_dir();
        private_fs::ensure_private_dir(&dir)
            .with_context(|| format!("Failed to create data dir {}", dir.display()))?;
        Ok(dir)
    }
}

/// Resolves which ELK-style tier (Hot / Warm / Cold) owns any given filesystem path
/// using longest-prefix matching (with `Hot > Warm > Cold` tie-breaking).
#[derive(Debug, Clone)]
pub struct TierRouter {
    /// Sorted descending by component depth, then path string length, then tier priority.
    entries: Vec<(IndexTier, PathBuf)>,
}

impl TierRouter {
    pub fn from_config(cfg: &Config) -> Self {
        let mut entries: Vec<(IndexTier, PathBuf)> = Vec::new();
        fn push_root(entries: &mut Vec<(IndexTier, PathBuf)>, tier: IndexTier, raw: &Path) {
            let expanded = expand_tilde(raw);
            if let Ok(canon) = fs::canonicalize(&expanded) {
                if canon != expanded {
                    entries.push((tier, canon));
                }
            }
            entries.push((tier, expanded));
        }

        for tier in IndexTier::ALL {
            let tc = cfg.tiers.get(tier);
            if !tc.enabled {
                continue;
            }
            for root in &tc.roots {
                push_root(&mut entries, tier, root);
            }
        }

        // Legacy fallback if tiers have no roots configured at all but legacy `roots` is non-empty
        if entries.is_empty() && !cfg.roots.is_empty() {
            for root in &cfg.roots {
                push_root(&mut entries, IndexTier::Warm, root);
            }
        }

        entries.sort_by(|(t_a, p_a), (t_b, p_b)| {
            let depth_a = p_a.components().count();
            let depth_b = p_b.components().count();
            depth_b
                .cmp(&depth_a)
                .then_with(|| p_b.as_os_str().len().cmp(&p_a.as_os_str().len()))
                .then_with(|| t_b.priority().cmp(&t_a.priority()))
        });

        Self { entries }
    }

    /// Return the owning tier for `path`, or `None` if outside all enabled tier roots.
    pub fn tier_for_path(&self, path: &Path) -> Option<IndexTier> {
        for (tier, root) in &self.entries {
            if path.starts_with(root) {
                return Some(*tier);
            }
        }
        None
    }

    /// Check whether `path` is owned by `expected` (not overridden by a deeper root of another tier).
    pub fn belongs_to_tier(&self, path: &Path, expected: IndexTier) -> bool {
        self.tier_for_path(path) == Some(expected)
    }

    /// All enabled roots where `realtime_watch = true`.
    pub fn realtime_watch_roots(cfg: &Config) -> Vec<(IndexTier, PathBuf)> {
        let mut out = Vec::new();
        for tier in IndexTier::ALL {
            let tc = cfg.tiers.get(tier);
            if !tc.enabled || !tc.realtime_watch {
                continue;
            }
            for r in cfg.resolved_roots_for_tier(tier) {
                if !out.iter().any(|(_, existing)| existing == &r) {
                    out.push((tier, r));
                }
            }
        }
        out
    }
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s == "~" {
        return dirs::home_dir().unwrap_or_else(|| path.to_path_buf());
    }
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_prefix_tier_routing_resolves_nested_hot_warm_cold() {
        let mut cfg = Config::default();
        cfg.tiers.warm.roots = vec![PathBuf::from("/Users/alice")];
        cfg.tiers.hot.roots = vec![PathBuf::from("/Users/alice/Projects")];
        cfg.tiers.cold.roots = vec![
            PathBuf::from("/Users/alice/Projects/archive"),
            PathBuf::from("/Volumes/Backup"),
        ];

        let router = cfg.tier_router();
        assert_eq!(
            router.tier_for_path(Path::new("/Users/alice/notes.txt")),
            Some(IndexTier::Warm)
        );
        assert_eq!(
            router.tier_for_path(Path::new("/Users/alice/Projects/BetterIndex/src/main.rs")),
            Some(IndexTier::Hot)
        );
        assert_eq!(
            router.tier_for_path(Path::new("/Users/alice/Projects/archive/2020.zip")),
            Some(IndexTier::Cold)
        );
        assert_eq!(
            router.tier_for_path(Path::new("/Volumes/Backup/photos/a.jpg")),
            Some(IndexTier::Cold)
        );
        assert_eq!(router.tier_for_path(Path::new("/tmp/other")), None);
    }
}
