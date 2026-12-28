use crate::actions;
use crate::config::Config;
use crate::db::IndexDb;
use crate::extract::{classify_document, extract_document_text};
use crate::ipc::{IpcClient, is_daemon_unreachable};
use crate::models::{
    ChangeEvent, ChangeKind, FileInfo, IndexStatus, IndexTier, RecentChangesQuery, RpcRequest,
    SearchMode, SearchQuery, SearchResponse, TierStatus,
};
use crate::security::{AccessPolicy, is_access_denied};
use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing::{debug, warn};

const SERVER_NAME: &str = "betterindex";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

pub struct McpServer {
    config_path: PathBuf,
}

/// Active configuration of one request. The config file is read again each time, so a scope that was
/// narrowed while this server is running applies immediately.
struct RequestScope {
    cfg: Config,
    policy: AccessPolicy,
    ipc: IpcClient,
}

impl McpServer {
    pub fn new(config_path: Option<&Path>) -> Result<Self> {
        let resolved_cfg_path = config_path
            .map(PathBuf::from)
            .unwrap_or_else(Config::default_config_path);
        Config::load_or_create(Some(&resolved_cfg_path))?;
        Ok(Self {
            config_path: resolved_cfg_path,
        })
    }

    fn scope(&self) -> Result<RequestScope> {
        let cfg = Config::load(&self.config_path).map_err(|e| {
            warn!("Rejecting MCP request, config is unusable: {e:#}");
            anyhow::anyhow!("BetterIndex configuration is missing or invalid")
        })?;
        Ok(RequestScope {
            policy: AccessPolicy::from_config(&cfg),
            ipc: IpcClient::new(cfg.socket_path()),
            cfg,
        })
    }

    pub async fn run_stdio(&self) -> Result<()> {
        let stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        let mut reader = BufReader::new(stdin);
        let mut line = String::new();

        loop {
            line.clear();
            let bytes = reader.read_line(&mut line).await?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some(resp) = self.handle_line(trimmed).await {
                let mut encoded = serde_json::to_string(&resp)?;
                encoded.push('\n');
                stdout.write_all(encoded.as_bytes()).await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }

    pub async fn handle_line(&self, raw: &str) -> Option<Value> {
        let req: JsonRpcRequest = match serde_json::from_str(raw) {
            Ok(r) => r,
            Err(e) => {
                warn!("Invalid JSON-RPC message on MCP stdin: {e}");
                return Some(
                    serde_json::to_value(JsonRpcResponse::err(
                        Value::Null,
                        -32700,
                        format!("Parse error: {e}"),
                    ))
                    .unwrap(),
                );
            }
        };

        let id = match req.id {
            Some(id) => id,
            None => {
                debug!("Received MCP notification: {}", req.method);
                return None;
            }
        };

        let response = match req.method.as_str() {
            "initialize" => self.handle_initialize(id, &req.params),
            "ping" => JsonRpcResponse::ok(id, json!({})),
            "tools/list" => JsonRpcResponse::ok(id, json!({ "tools": tool_definitions() })),
            "tools/call" => self.handle_tool_call(id, &req.params).await,
            "resources/list" => {
                JsonRpcResponse::ok(id, json!({ "resources": resource_definitions() }))
            }
            "resources/read" => self.handle_resource_read(id, &req.params).await,
            other => JsonRpcResponse::err(id, -32601, format!("Method not found: {other}")),
        };

        Some(serde_json::to_value(response).unwrap())
    }

    fn handle_initialize(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let requested_version = params
            .get("protocolVersion")
            .and_then(|v| v.as_str())
            .unwrap_or("2024-11-05");
        let protocol_version =
            if requested_version.starts_with("2025-") || requested_version.starts_with("2024-") {
                requested_version
            } else {
                "2024-11-05"
            };

        JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": protocol_version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                },
                "instructions": if cfg!(target_os = "macos") {
                    "BetterIndex provides Spotlight-speed tiered file indexing (ELK-style hot/warm/cold tiers with real-time FSEvents + periodic incremental/full schedules), Korean chosung & full-text FTS5 search across code, plain text, PDF, DOCX, XLSX, PPTX, HWPX, ODF, and RTF documents, real-time change tracking, and direct macOS actions to open files or reveal them in Finder."
                } else {
                    "BetterIndex provides Spotlight-speed tiered file indexing (ELK-style hot/warm/cold tiers with real-time inotify + periodic incremental/full schedules), Korean chosung & full-text FTS5 search across code, plain text, PDF, DOCX, XLSX, PPTX, HWPX, ODF, and RTF documents, real-time change tracking, and direct desktop actions to open files, reveal them in the file manager, or open a terminal."
                }
            }),
        )
    }

    async fn handle_tool_call(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(|v| v.as_str()) else {
            return JsonRpcResponse::err(id, -32602, "Missing tool 'name'");
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let outcome = match name {
            "search_files" => self.tool_search_files(&args).await,
            "recent_changes" => self.tool_recent_changes(&args).await,
            "get_file_info" => self.tool_get_file_info(&args).await,
            "get_document_text" => self.tool_get_document_text(&args).await,
            "open_file" => self.tool_open_file(&args).await,
            "reveal_in_finder" => self.tool_reveal_in_finder(&args).await,
            "open_in_terminal" => self.tool_open_in_terminal(&args).await,
            "index_status" => self.tool_index_status().await,
            "reindex_path" => self.tool_reindex_path(&args).await,
            unknown => Err(anyhow::anyhow!("Unknown tool: {unknown}")),
        };

        match outcome {
            Ok(payload) => JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
                    }],
                    "isError": false
                }),
            ),
            Err(err) => JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{
                        "type": "text",
                        "text": format!("Error: {err}")
                    }],
                    "isError": true
                }),
            ),
        }
    }

    async fn handle_resource_read(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(uri) = params.get("uri").and_then(|v| v.as_str()) else {
            return JsonRpcResponse::err(id, -32602, "Missing resource 'uri'");
        };

        let result = match uri {
            "betterindex://status" => self.tool_index_status().await,
            "betterindex://recent-changes" => {
                self.tool_recent_changes(&json!({ "limit": 50 })).await
            }
            _ => return JsonRpcResponse::err(id, -32002, format!("Unknown resource URI: {uri}")),
        };

        match result {
            Ok(val) => JsonRpcResponse::ok(
                id,
                json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                    }]
                }),
            ),
            Err(e) => JsonRpcResponse::err(id, -32603, e.to_string()),
        }
    }

    async fn tool_search_files(&self, args: &Value) -> Result<Value> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mode = match args.get("mode").and_then(|v| v.as_str()).unwrap_or("all") {
            "name" => SearchMode::Name,
            "content" => SearchMode::Content,
            _ => SearchMode::All,
        };
        let tiers = parse_tiers_arg(args.get("tiers"));
        let path_prefix = args
            .get("path_prefix")
            .and_then(|v| v.as_str())
            .map(String::from);
        let extensions = args
            .get("extensions")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let modified_after = args
            .get("modified_after_minutes")
            .and_then(|v| v.as_i64())
            .map(|mins| Utc::now().timestamp() - mins * 60);
        let directories_only = args
            .get("directories_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let files_only = args
            .get("files_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(20)
            .clamp(1, 100) as usize;
        let include_snippets = args
            .get("include_snippets")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let search_q = SearchQuery {
            query,
            mode,
            tiers,
            path_prefix,
            extensions,
            modified_after,
            modified_before: None,
            directories_only,
            files_only,
            limit,
            include_snippets,
        };

        let scope = self.scope()?;
        if let Ok(resp) = scope
            .ipc
            .call::<SearchResponse>(&RpcRequest::Search(search_q.clone()))
            .await
        {
            return Ok(serde_json::to_value(scope.policy.filter_search(resp))?);
        }

        let db = IndexDb::open_readonly(&scope.cfg.db_path())?;
        let resp = db.search_filtered(&search_q, &|p| scope.policy.allows_indexed(p))?;
        Ok(serde_json::to_value(resp)?)
    }

    async fn tool_recent_changes(&self, args: &Value) -> Result<Value> {
        let since_ts = args
            .get("since_minutes")
            .and_then(|v| v.as_i64())
            .map(|mins| Utc::now().timestamp() - mins * 60);
        let path_prefix = args
            .get("path_prefix")
            .and_then(|v| v.as_str())
            .map(String::from);
        let tiers = parse_tiers_arg(args.get("tiers"));
        let event_types = args
            .get("event_types")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(ChangeKind::from_str))
                    .collect()
            })
            .unwrap_or_default();
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(30)
            .clamp(1, 200) as usize;

        let q = RecentChangesQuery {
            since_ts,
            path_prefix,
            tiers,
            event_types,
            limit,
        };

        let scope = self.scope()?;
        if let Ok(events) = scope
            .ipc
            .call::<Vec<ChangeEvent>>(&RpcRequest::RecentChanges(q.clone()))
            .await
        {
            return Ok(json!({ "events": scope.policy.filter_events(events) }));
        }

        let db = IndexDb::open_readonly(&scope.cfg.db_path())?;
        let events = db.recent_changes_filtered(&q, &|p| scope.policy.allows_indexed(p))?;
        Ok(json!({ "events": events }))
    }

    async fn tool_get_file_info(&self, args: &Value) -> Result<Value> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'path'"))?
            .to_string();

        let scope = self.scope()?;
        let target = scope.policy.authorize_indexed(&path)?;
        let request = RpcRequest::GetFileInfo {
            path: target.to_string_lossy().to_string(),
        };
        let info = match scope.ipc.call::<FileInfo>(&request).await {
            Ok(info) => scope.policy.filter_file_info(info),
            Err(e) if is_access_denied(&e) => return Err(e),
            Err(_) => {
                let scope = self.scope()?;
                let target = scope.policy.authorize_indexed(&path)?;
                let db = IndexDb::open_readonly(&scope.cfg.db_path())?;
                db.get_file_info_filtered(&target.to_string_lossy(), &|p| {
                    scope.policy.allows_indexed(p)
                })?
            }
        };
        match info {
            Some(info) => Ok(serde_json::to_value(info)?),
            None => anyhow::bail!("File not found in index: {path}"),
        }
    }

    async fn tool_get_document_text(&self, args: &Value) -> Result<Value> {
        let path_raw = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'path'"))?
            .to_string();
        let max_chars = args
            .get("max_chars")
            .and_then(|v| v.as_u64())
            .unwrap_or(16_000)
            .clamp(256, 64_000) as usize;

        // 1. Try fast indexed FTS preview via daemon IPC
        let scope = self.scope()?;
        let target = scope.policy.authorize_indexed(&path_raw)?;
        let preview = scope
            .ipc
            .call_raw(&RpcRequest::GetPreview {
                path: target.to_string_lossy().to_string(),
                max_chars,
            })
            .await;
        match preview {
            Ok(val) => {
                if let Some(text) = val
                    .get("preview")
                    .and_then(|v| v.as_str())
                    .filter(|t| !t.is_empty())
                {
                    return Ok(json!({
                        "path": target.to_string_lossy(),
                        "source": "index",
                        "text": text
                    }));
                }
            }
            Err(e) if is_access_denied(&e) => return Err(e),
            Err(_) => {}
        }

        // 2. Fallback: extract directly on-demand (works for Cold tier or unindexed PDF/DOCX/XLSX/PPTX/HWPX)
        if !target.exists() {
            anyhow::bail!("File does not exist: {}", target.display());
        }
        let expanded = self.scope()?.policy.authorize(&path_raw)?;
        let kind = classify_document(&expanded).ok_or_else(|| {
            anyhow::anyhow!(
                "Unsupported document type for text extraction: {}",
                expanded.display()
            )
        })?;
        let text = extract_document_text(&expanded, kind, max_chars * 4).ok_or_else(|| {
            anyhow::anyhow!("No extractable text found in {}", expanded.display())
        })?;
        let clipped: String = if text.chars().count() > max_chars {
            let mut s: String = text.chars().take(max_chars).collect();
            s.push_str("\n…");
            s
        } else {
            text
        };

        Ok(json!({
            "path": expanded.to_string_lossy(),
            "source": "on_demand",
            "text": clipped
        }))
    }

    async fn tool_open_file(&self, args: &Value) -> Result<Value> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'path'"))?
            .to_string();
        let app = args.get("app").and_then(|v| v.as_str()).map(String::from);

        let scope = self.scope()?;
        let target = scope.policy.authorize_action(&path)?;
        let request = RpcRequest::OpenFile {
            path: target,
            app: app.clone(),
        };
        run_action(&scope.ipc, &request, || {
            let target = self.scope()?.policy.authorize_action(&path)?;
            let opened = actions::open_file(&target, app.as_deref())?;
            Ok(json!({ "opened": opened }))
        })
        .await
    }

    async fn tool_reveal_in_finder(&self, args: &Value) -> Result<Value> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'path'"))?
            .to_string();

        let scope = self.scope()?;
        let target = scope.policy.authorize_action(&path)?;
        let request = RpcRequest::RevealInFinder { path: target };
        run_action(&scope.ipc, &request, || {
            let target = self.scope()?.policy.authorize_action(&path)?;
            let revealed = actions::reveal_in_finder(&target)?;
            Ok(json!({ "revealed": revealed }))
        })
        .await
    }

    async fn tool_open_in_terminal(&self, args: &Value) -> Result<Value> {
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing required parameter 'path'"))?
            .to_string();

        let scope = self.scope()?;
        let target = scope.policy.authorize_terminal(&path)?;
        let request = RpcRequest::OpenInTerminal { path: target };
        run_action(&scope.ipc, &request, || {
            let target = self.scope()?.policy.authorize_terminal(&path)?;
            let opened_terminal = actions::open_in_terminal(&target)?;
            Ok(json!({ "opened_terminal": opened_terminal }))
        })
        .await
    }

    async fn tool_index_status(&self) -> Result<Value> {
        let RequestScope { cfg, ipc, .. } = self.scope()?;
        if let Ok(val) = ipc.call_raw(&RpcRequest::Status).await {
            return Ok(val);
        }

        let db_path = cfg.db_path();
        if db_path.exists() {
            let db = IndexDb::open_readonly(&db_path)?;
            let stats = db.stats()?;
            let mut tiers = Vec::with_capacity(3);
            for tier in IndexTier::ALL {
                let tc = cfg.tiers.get(tier);
                let ts = db.tier_stats(tier)?;
                tiers.push(TierStatus {
                    tier,
                    enabled: tc.enabled,
                    indexing: false,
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
                    next_scan_at: None,
                });
            }
            let status = IndexStatus {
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
                config_path: self.config_path.to_string_lossy().to_string(),
            };
            return Ok(serde_json::to_value(status)?);
        }

        Ok(json!({
            "daemon_running": false,
            "message": if cfg!(target_os = "macos") {
                "BetterIndex daemon is not running and index database has not been created yet. Run `betterindex daemon` or open BetterIndex.app."
            } else {
                "BetterIndex daemon is not running and index database has not been created yet. Run `betterindex daemon` or start BetterIndex."
            }
        }))
    }

    async fn tool_reindex_path(&self, args: &Value) -> Result<Value> {
        let path = args.get("path").and_then(|v| v.as_str()).map(String::from);
        let tier = args
            .get("tier")
            .and_then(|v| v.as_str())
            .and_then(IndexTier::from_str);
        let full = args.get("full").and_then(|v| v.as_bool()).unwrap_or(false);
        let scope = self.scope()?;
        let path = path
            .map(|raw| scope.policy.authorize(&raw))
            .transpose()?
            .map(|p| p.to_string_lossy().to_string());
        scope
            .ipc
            .call_raw(&RpcRequest::Reindex { path, tier, full })
            .await
    }
}

/// Have the daemon perform a desktop action. `local` runs only if no daemon was there to receive the
/// request: after any other failure the action may already have happened and must not be repeated.
async fn run_action(
    ipc: &IpcClient,
    request: &RpcRequest,
    local: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    match ipc.call_raw(request).await {
        Err(e) if is_daemon_unreachable(&e) => local(),
        outcome => outcome,
    }
}

fn parse_tiers_arg(val: Option<&Value>) -> Vec<IndexTier> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().and_then(IndexTier::from_str))
                .collect()
        })
        .unwrap_or_default()
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "search_files",
            "description": "Ultra-fast Spotlight-like search over indexed local files across Hot / Warm / Cold tiers. Matches filenames, paths, Korean chosung (초성), and full-text content of code, Markdown/text, PDF, DOCX, XLSX, PPTX, HWPX, ODF, and RTF documents.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query (filename fragment, path words, Korean chosung like 'ㅂㄱㅅ', or file content keywords). Empty returns recently modified files."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["all", "name", "content"],
                        "default": "all",
                        "description": "Search scope: 'all' (filename + content), 'name' (filename/path only), or 'content' (full-text content only)."
                    },
                    "tiers": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["hot", "warm", "cold"]
                        },
                        "description": "Optional ELK-style tier filter (e.g. ['hot'], ['hot', 'warm'], or ['cold']). Omit to search all tiers."
                    },
                    "path_prefix": {
                        "type": "string",
                        "description": "Restrict results to paths under this directory (supports '~', e.g. '~/iWorks')."
                    },
                    "extensions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Filter by file extensions without leading dot (e.g. ['rs', 'swift', 'md'])."
                    },
                    "modified_after_minutes": {
                        "type": "integer",
                        "description": "Only include files modified within the last N minutes."
                    },
                    "directories_only": {
                        "type": "boolean",
                        "default": false
                    },
                    "files_only": {
                        "type": "boolean",
                        "default": false
                    },
                    "limit": {
                        "type": "integer",
                        "default": 20,
                        "minimum": 1,
                        "maximum": 100
                    },
                    "include_snippets": {
                        "type": "boolean",
                        "default": true,
                        "description": "Include highlighted content snippets when full-text matches occur."
                    }
                },
                "required": ["query"]
            }
        },
        {
            "name": "recent_changes",
            "description": if cfg!(target_os = "macos") {
                "List real-time file system changes (created, modified, renamed, deleted) tracked by macOS FSEvents across Hot/Warm tiers."
            } else {
                "List real-time file system changes (created, modified, renamed, deleted) tracked by Linux inotify across Hot/Warm tiers."
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_minutes": {
                        "type": "integer",
                        "description": "Return changes from the last N minutes (omit for all recent events)."
                    },
                    "path_prefix": {
                        "type": "string",
                        "description": "Filter events under this directory prefix (supports '~')."
                    },
                    "tiers": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["hot", "warm", "cold"]
                        },
                        "description": "Filter change events by tier."
                    },
                    "event_types": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["created", "modified", "deleted", "renamed"]
                        },
                        "description": "Filter by change event types."
                    },
                    "limit": {
                        "type": "integer",
                        "default": 30,
                        "minimum": 1,
                        "maximum": 200
                    }
                }
            }
        },
        {
            "name": "get_file_info",
            "description": "Get indexed metadata, tier assignment (hot/warm/cold), size, timestamps, content-index status, and recent FSEvents history for a specific file or directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Absolute or '~'-prefixed path to the file or folder."
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "get_document_text",
            "description": "Extract and return readable UTF-8 plain text from PDF, DOCX, XLSX, PPTX, HWPX (한글), ODT/ODS/ODP, RTF, or code/text files. Uses the FTS index first (<1ms) and falls back to on-demand extraction (including Cold tier files).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Absolute or '~'-prefixed path to the document."
                    },
                    "max_chars": {
                        "type": "integer",
                        "default": 16000,
                        "minimum": 256,
                        "maximum": 64000,
                        "description": "Maximum number of characters to return."
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "open_file",
            "description": "Open a file or folder directly with the OS default app or a specified application.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path to the file or directory to open."
                    },
                    "app": {
                        "type": "string",
                        "description": if cfg!(target_os = "macos") {
                            "Optional macOS application name (e.g. 'Cursor', 'Visual Studio Code', 'Preview', 'Finder')."
                        } else {
                            "Optional Linux command or .desktop app ID (e.g. 'code', 'cursor', 'evince', 'libreoffice')."
                        }
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "reveal_in_finder",
            "description": if cfg!(target_os = "macos") {
                "Jump straight to a file or folder's location by opening Finder and highlighting it (`open -R`)."
            } else {
                "Jump straight to a file or folder's location by opening the file manager (Nautilus/Dolphin/Nemo) and highlighting it."
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path to the file or folder to reveal in the file manager."
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "open_in_terminal",
            "description": "Open a terminal window at the target folder (or the parent folder if a file path is provided).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path to a directory or file whose parent directory should open in Terminal."
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "index_status",
            "description": "Get BetterIndex daemon status, Hot/Warm/Cold tier breakdown (roots, schedules, incremental/periodic mode, next scan time), total indexed counts, and active scan progress.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "reindex_path",
            "description": "Trigger an immediate background incremental or full re-index of a specific directory, a specific tier ('hot', 'warm', or 'cold'), or all configured tiers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Optional directory path to re-index."
                    },
                    "tier": {
                        "type": "string",
                        "enum": ["hot", "warm", "cold"],
                        "description": "Optional tier to re-index ('hot', 'warm', or 'cold'). Ignored if 'path' is provided."
                    },
                    "full": {
                        "type": "boolean",
                        "default": false,
                        "description": "Set true to force a full re-validation scan instead of fast incremental diff."
                    }
                }
            }
        }
    ])
}

fn resource_definitions() -> Value {
    json!([
        {
            "uri": "betterindex://status",
            "name": "BetterIndex Live Status",
            "description": "Current daemon status, Hot/Warm/Cold tier schedules, indexed counts, and watched directories",
            "mimeType": "application/json"
        },
        {
            "uri": "betterindex://recent-changes",
            "name": "Recent File Changes",
            "description": "Latest real-time filesystem events captured by macOS FSEvents",
            "mimeType": "application/json"
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use tempfile::tempdir;

    /// The local action is a counter, so nothing is ever opened.
    async fn local_runs(socket: &Path) -> (usize, Result<Value>) {
        let request = RpcRequest::RevealInFinder {
            path: "/synthetic".to_string(),
        };
        let mut runs = 0;
        let outcome = run_action(&IpcClient::new(socket.to_path_buf()), &request, || {
            runs += 1;
            Ok(json!("local"))
        })
        .await;
        (runs, outcome)
    }

    #[tokio::test]
    async fn actions_run_locally_only_if_the_daemon_was_never_reached() {
        let ws = tempdir().unwrap();
        let socket = ws.path().join("d.sock");
        let (runs, outcome) = local_runs(&socket).await;
        assert_eq!((runs, outcome.unwrap()), (1, json!("local")), "no socket");
        drop(UnixListener::bind(&socket).unwrap());
        let (runs, outcome) = local_runs(&socket).await;
        assert_eq!((runs, outcome.unwrap()), (1, json!("local")), "refused");

        // Error response, connection closed without a response, garbage
        let replies = ["{\"ok\":\"false\",\"error\":\"boom\"}\n", "", "garbage\n"];
        for reply in replies {
            std::fs::remove_file(&socket).unwrap();
            let listener = UnixListener::bind(&socket).unwrap();
            let daemon = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                stream.write_all(reply.as_bytes()).unwrap();
                line
            });
            let (runs, outcome) = local_runs(&socket).await;
            assert!(daemon.join().unwrap().contains("/synthetic"));
            assert_eq!(runs, 0, "{reply:?}");
            assert!(outcome.is_err(), "{reply:?}");
        }
    }
}
