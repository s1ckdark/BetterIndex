//! Security regressions. Everything lives in temporary directories, secrets are made-up markers, and
//! desktop actions are only sent to a recording mock or refused before they run.

use betterindex::config::Config;
use betterindex::daemon::run_daemon;
use betterindex::db::{IndexDb, UpsertRecord};
use betterindex::indexer::{ScanProgress, scan_all_tiers, scan_specific_path};
use betterindex::ipc::{IpcClient, run_ipc_server};
use betterindex::mcp::McpServer;
use betterindex::models::{
    ChangeKind, IndexTier, RecentChangesQuery, RpcRequest, RpcResponse, SearchQuery,
};
use betterindex::private_fs;
use betterindex::security::{ACCESS_DENIED, AccessPolicy};
use betterindex::watcher::start_watcher;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::{TempDir, tempdir};

const MARKER: &str = "fakesecretmarker";

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn config(data_dir: &Path, hot: &[&Path], cold: &[&Path]) -> Config {
    let mut cfg = Config {
        data_dir: Some(data_dir.to_path_buf()),
        exclude_patterns: Vec::new(),
        ..Default::default()
    };
    let own = |roots: &[&Path]| roots.iter().map(|p| p.to_path_buf()).collect();
    cfg.tiers.hot.roots = own(hot);
    cfg.tiers.warm.roots = Vec::new();
    cfg.tiers.cold.roots = own(cold);
    cfg
}

fn open_db(cfg: &Config) -> Arc<Mutex<IndexDb>> {
    Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()))
}

fn all_events() -> RecentChangesQuery {
    RecentChangesQuery {
        since_ts: None,
        path_prefix: None,
        tiers: Vec::new(),
        event_types: Vec::new(),
        limit: 100,
    }
}

fn indexed_paths(db_path: &Path) -> Vec<String> {
    let conn = Connection::open(db_path).unwrap();
    let mut stmt = conn
        .prepare("SELECT path FROM files ORDER BY path")
        .unwrap();
    let rows = stmt.query_map([], |r| r.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn record(path: &str, content: &str) -> UpsertRecord {
    let p = Path::new(path);
    UpsertRecord {
        path: path.to_string(),
        name: p.file_name().unwrap().to_string_lossy().to_string(),
        parent_path: p.parent().unwrap().to_string_lossy().to_string(),
        ext: "txt".to_string(),
        size: 1,
        mtime: 1,
        ctime: 1,
        is_dir: false,
        tier: IndexTier::Hot,
        content: Some(content.to_string()),
        content_attempted: true,
    }
}

#[test]
fn sensitive_files_are_never_indexed_even_without_configured_exclusions() {
    let ws = tempdir().unwrap();
    let data = tempdir().unwrap();
    let root = ws.path();
    for name in [
        ".env",
        ".ENV.local",
        "prod.env",
        "Credentials.json",
        "server.PEM",
        ".ssh/config",
        "sub/.aws/notes.txt",
    ] {
        write(&root.join(name), MARKER);
    }
    for name in [".env.example", "package.json", "한글 문서.md"] {
        write(&root.join(name), "ordinarytoken");
    }

    let linked = root.join("linked"); // a root that hides a protected directory behind a link
    symlink(root.join(".ssh"), &linked).unwrap();
    let ssh = root.join(".ssh");
    let cfg = config(data.path(), &[root, &linked], &[&ssh]);
    let db = open_db(&cfg);
    let progress = ScanProgress::default();
    scan_all_tiers(&db, &cfg, true, &progress).unwrap();
    for direct in [&ssh, &linked, &root.join(".env"), &root.join("sub/.aws")] {
        scan_specific_path(&db, &cfg, direct, true, &progress).unwrap();
    }

    let paths = indexed_paths(&cfg.db_path());
    let names: Vec<_> = paths
        .iter()
        .map(|p| p.strip_prefix(root.to_str().unwrap()).unwrap())
        .collect();
    assert_eq!(names.len(), 5, "{names:?}"); // root, three ordinary files, sub/
    let guard = db.lock().unwrap();
    assert!(
        guard
            .search(&SearchQuery::simple(MARKER))
            .unwrap()
            .hits
            .is_empty()
    );
    for query in ["env.example", "package.json", "한글 문서"] {
        let hits = guard.search(&SearchQuery::simple(query)).unwrap().hits;
        assert_eq!(hits.len(), 1, "{query}");
    }
}

#[test]
fn db_layer_rejects_sensitive_writes_and_rename_sources() {
    let data = tempdir().unwrap();
    let mut db = IndexDb::open(&data.path().join("index.db")).unwrap();
    db.upsert_batch(&[record("/w/.env", MARKER), record("/w/a.txt", "ok")], None)
        .unwrap();
    let hot = IndexTier::Hot;
    db.record_change_event("/w/.env", ChangeKind::Created, hot, None, None, false, 10)
        .unwrap();
    db.record_change_event(
        "/w/a.txt",
        ChangeKind::Renamed,
        hot,
        Some("/w/id_rsa"),
        None,
        false,
        10,
    )
    .unwrap();
    db.record_change_event(
        "/w/gone.txt",
        ChangeKind::Deleted,
        hot,
        None,
        None,
        false,
        10,
    )
    .unwrap();

    assert_eq!(indexed_paths(&data.path().join("index.db")), ["/w/a.txt"]);
    let events = db.recent_changes(&all_events()).unwrap();
    let seen: Vec<_> = events
        .iter()
        .map(|e| (e.path.as_str(), e.old_path.as_deref()))
        .collect();
    assert_eq!(seen, [("/w/gone.txt", None), ("/w/a.txt", None)]);
}

/// Add rows the way a version without the sensitive-path rules stored them.
fn seed_legacy_db(db_path: &Path, secret: &Path, normal: &Path) {
    drop(IndexDb::open(db_path).unwrap());
    let conn = Connection::open(db_path).unwrap();
    conn.execute("DELETE FROM meta WHERE key = 'sensitive_rules_version'", [])
        .unwrap();
    for (id, path) in [(1, secret), (2, normal)] {
        let text = path.to_string_lossy();
        let name = path.file_name().unwrap().to_string_lossy();
        conn.execute(
            "INSERT INTO files (id, path, path_nfc_lower, name, name_nfc_lower, name_chosung,
                parent_path, ext, size, mtime, ctime, is_dir, tier, content_indexed)
             VALUES (?1, ?2, ?3, ?4, ?5, '', '', '', 1, 1, 1, 0, 'hot', 1)",
            params![id, text, text.to_lowercase(), name, name.to_lowercase()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO files_fts (rowid, name_nfc, path_nfc) VALUES (?1, ?2, ?3)",
            params![id, name, text],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO contents_fts (rowid, content) VALUES (?1, ?2)",
            params![id, format!("{MARKER} shared body")],
        )
        .unwrap();
    }
    for (path, old) in [
        (secret, None),
        (normal, Some(secret)),
        (normal, None),
        (normal, Some(normal)),
    ] {
        let text = path.to_string_lossy();
        conn.execute(
            "INSERT INTO change_events (path, path_nfc_lower, name, event_type, timestamp, old_path)
             VALUES (?1, ?2, 'n', 'renamed', 1, ?3)",
            params![text, text.to_lowercase(), old.map(|p| p.to_string_lossy())],
        )
        .unwrap();
    }
}

#[test]
fn legacy_rows_are_hidden_read_only_and_purged_once_by_a_writer() {
    let ws = tempdir().unwrap();
    let data = tempdir().unwrap();
    let secret = ws.path().join(".env.local");
    let normal = ws.path().join("notes.txt");
    write(&secret, MARKER);
    write(&normal, "ordinary");
    let db_path = data.path().join("index.db");
    seed_legacy_db(&db_path, &secret, &normal);
    let normal_str = normal.to_str().unwrap();
    let secret_str = secret.to_str().unwrap();

    let assert_only_normal = |db: &IndexDb| {
        for query in ["", MARKER, "env", "local", "notes"] {
            let hits = db.search(&SearchQuery::simple(query)).unwrap().hits;
            assert!(
                hits.iter().all(|h| h.path == normal_str),
                "{query}: {hits:?}"
            );
        }
        assert_eq!(
            db.search(&SearchQuery::simple(MARKER)).unwrap().hits.len(),
            1
        );
        for spelling in [secret_str.to_string(), secret_str.to_uppercase()] {
            assert!(db.get_file_info(&spelling).unwrap().is_none());
            assert!(db.get_text_preview(&spelling, 500).unwrap().is_none());
        }
        assert!(db.get_text_preview(normal_str, 500).unwrap().is_some());
        let info = db.get_file_info(normal_str).unwrap().unwrap();
        for events in [
            info.recent_changes,
            db.recent_changes(&all_events()).unwrap(),
        ] {
            assert_eq!(events.len(), 2);
            assert!(
                !serde_json::to_string(&events)
                    .unwrap()
                    .contains(".env.local")
            );
        }
        // Hidden events do not use up the requested number of results.
        let one = RecentChangesQuery {
            limit: 1,
            ..all_events()
        };
        assert_eq!(db.recent_changes(&one).unwrap().len(), 1);
    };

    let probe = Connection::open(&db_path).unwrap();
    assert_only_normal(&IndexDb::open_readonly(&db_path).unwrap());
    assert_eq!(
        (count(&probe, "files"), count(&probe, "change_events")),
        (2, 4)
    );

    let counts =
        || ["files", "files_fts", "contents_fts", "change_events"].map(|t| count(&probe, t));
    let writer = IndexDb::open(&db_path).unwrap();
    assert_eq!(counts(), [1, 1, 1, 2]);
    assert_only_normal(&writer);
    let fts_hits = |table: &str, q: &str| -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table} WHERE {table} MATCH ?1");
        probe.query_row(&sql, [q], |r| r.get(0)).unwrap()
    };
    assert_eq!(fts_hits("files_fts", "\"env.local\""), 0);
    assert_eq!(fts_hits("contents_fts", MARKER), 1);
    drop(writer);

    // The purge is tied to the version marker: it does not scan again on later opens.
    probe
        .execute(
            "INSERT INTO change_events (path, path_nfc_lower, name, event_type, timestamp)
             VALUES ('/w/.env', '/w/.env', '.env', 'created', 1)",
            [],
        )
        .unwrap();
    drop(IndexDb::open(&db_path).unwrap());
    assert_eq!(counts(), [1, 1, 1, 3]);

    assert_eq!(fs::read_to_string(&secret).unwrap(), MARKER);
    assert_eq!(fs::read_to_string(&normal).unwrap(), "ordinary");
}

#[test]
fn watcher_ignores_sensitive_files() {
    let ws = tempdir().unwrap();
    let data = tempdir().unwrap();
    let mut cfg = config(data.path(), &[ws.path()], &[]);
    cfg.tiers.hot.debounce_ms = 100;
    let db = open_db(&cfg);
    let watcher = start_watcher(Arc::clone(&db), cfg.clone()).unwrap();
    std::thread::sleep(Duration::from_millis(300));

    write(&ws.path().join(".env"), MARKER);
    fs::rename(ws.path().join(".env"), ws.path().join("renamed.txt")).unwrap();
    write(&ws.path().join("id_rsa"), MARKER);
    write(&ws.path().join("last.txt"), "lasttoken");
    let mut found = false;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        let guard = db.lock().unwrap();
        if !guard
            .search(&SearchQuery::simple("lasttoken"))
            .unwrap()
            .hits
            .is_empty()
        {
            found = true;
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(400));
    watcher.stop();
    assert!(found, "ordinary files must still be watched");

    let conn = Connection::open(cfg.db_path()).unwrap();
    for sql in [
        "SELECT COUNT(*) FROM files WHERE name IN ('.env', 'id_rsa')",
        "SELECT COUNT(*) FROM change_events WHERE name IN ('.env', 'id_rsa')
            OR old_path LIKE '%.env'",
    ] {
        let n: i64 = conn.query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "{sql}");
    }
}

#[test]
fn policy_resolves_links_spellings_exclusions_and_deleted_paths() {
    let ws = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let root = ws.path().join("root");
    let data = root.join("appdata");
    fs::create_dir_all(&data).unwrap();
    write(&data.join("daemon.log"), "log");
    write(&root.join("a.txt"), "a");
    write(&root.join("cold/c.txt"), "c");
    write(&root.join("skipme/x.txt"), "x");
    write(&root.join("tool/cache/deep/x.txt"), "x");
    write(&root.join(".env"), MARKER);
    write(&outside.path().join("o.txt"), "o");
    write(&ws.path().join("root-sibling/s.txt"), "s");
    symlink(outside.path(), root.join("out")).unwrap();
    symlink(root.join(".env"), root.join("innocent.txt")).unwrap();
    symlink(root.join("skipme"), root.join("alias")).unwrap();
    symlink(outside.path().join("nothing"), root.join("dangling")).unwrap();
    symlink(root.join("a.txt"), root.join("inner-link")).unwrap();
    let root_link = ws.path().join("root-link");
    symlink(&root, &root_link).unwrap();

    let mut cfg = config(&data, &[&root], &[&root.join("cold")]);
    cfg.exclude_patterns = vec!["skipme".into(), "tool/cache".into()];
    let policy = AccessPolicy::from_config(&cfg);
    let join = |rel: &str| format!("{}/{rel}", root.display());

    for rel in [
        "out/o.txt",
        "innocent.txt",
        "alias/x.txt",
        "dangling",
        "skipme/x.txt",
        "skipme/../a.txt",
        "tool/cache/deep/x.txt",
        ".env",
        ".ENV",
        ".env ",
        "appdata/daemon.log",
        "../root-sibling/s.txt",
        "gone/../../root-sibling/s.txt",
    ] {
        for result in [
            policy.authorize(&join(rel)),
            policy.authorize_indexed(&join(rel)),
        ] {
            assert_eq!(result.unwrap_err().to_string(), ACCESS_DENIED, "{rel}");
        }
        assert!(policy.authorize_action(&join(rel)).is_err(), "{rel}");
    }
    let sibling = ws.path().join("root-sibling/s.txt");
    for raw in ["a.txt", "", "/", sibling.to_str().unwrap()] {
        assert!(policy.authorize(raw).is_err(), "{raw}");
    }

    let a = root.join("a.txt");
    let canonical = fs::canonicalize(&a).unwrap(); // /private/var/... on macOS
    let via_link = root_link.join("a.txt");
    for raw in [
        join("a.txt"),
        join("cold/../a.txt"),
        join("inner-link"),
        canonical.to_string_lossy().to_string(),
        via_link.to_string_lossy().to_string(),
    ] {
        assert_eq!(policy.authorize(&raw).unwrap(), a, "{raw}");
    }
    let cold = join("cold/c.txt");
    assert_eq!(policy.authorize(&cold).unwrap(), Path::new(&cold));
    assert_eq!(policy.authorize_terminal(&cold).unwrap(), join("cold"));

    // Deleted files stay addressable in the index, but not for anything that needs the file.
    let gone = join("old/gone.txt");
    assert!(policy.authorize(&gone).is_err());
    assert_eq!(policy.authorize_indexed(&gone).unwrap(), Path::new(&gone));
    assert!(policy.allows_indexed(Path::new(&gone)));
    assert!(policy.allows_indexed(&canonical));
    for hidden in [
        "tool/cache/deep/x.txt",
        "skipme/x.txt",
        "appdata/index.db",
        "../o",
    ] {
        assert!(!policy.allows_indexed(Path::new(&join(hidden))), "{hidden}");
    }

    // A disabled tier no longer grants access.
    let mut disabled = cfg.clone();
    disabled.tiers.hot.enabled = false;
    let policy = AccessPolicy::from_config(&disabled);
    assert!(policy.authorize(&join("a.txt")).is_err());
    assert!(policy.authorize(&cold).is_ok());

    // A root given through a link keeps its configured spelling.
    let policy = AccessPolicy::from_config(&config(&data, &[&root_link], &[]));
    assert_eq!(policy.authorize(&join("a.txt")).unwrap(), via_link);
    assert!(!policy.allows_indexed(&root_link.join("appdata/index.db")));

    // `~` expands to the home directory; nothing is read here.
    let home = dirs::home_dir().unwrap();
    let mut home_cfg = config(&data, &[Path::new("~")], &[]);
    home_cfg.exclude_patterns.clear();
    let policy = AccessPolicy::from_config(&home_cfg);
    assert!(policy.allows_indexed(&home.join("some-document.txt")));
    assert!(!policy.allows_indexed(&home.join(".ssh/known_hosts")));
}

struct McpFixture {
    _ws: TempDir,
    root: PathBuf,
    cfg: Config,
    cfg_path: PathBuf,
    mcp: McpServer,
}

impl McpFixture {
    fn new() -> Self {
        let ws = tempdir().unwrap();
        let root = ws.path().join("root");
        let data = ws.path().join("data");
        write(&root.join("hot/note.md"), "hottoken body");
        write(&root.join("hot/skipme/x.md"), "hottoken excluded");
        write(&root.join("hot/.env"), MARKER);
        write(&root.join("cold/old.md"), "coldtoken body");
        write(&ws.path().join("outside.md"), "outsidetoken");
        symlink(ws.path().join("outside.md"), root.join("hot/link.md")).unwrap();
        symlink(root.join("hot/.env"), root.join("hot/safe.txt")).unwrap();

        let mut cfg = config(&data, &[&root.join("hot")], &[&root.join("cold")]);
        cfg.exclude_patterns = vec!["skipme".into()];
        let cfg_path = ws.path().join("conf/config.toml");
        cfg.save(Some(&cfg_path)).unwrap();
        let db = open_db(&cfg);
        scan_all_tiers(&db, &cfg, false, &ScanProgress::default()).unwrap();
        let mcp = McpServer::new(Some(&cfg_path)).unwrap();
        Self {
            _ws: ws,
            root,
            cfg,
            cfg_path,
            mcp,
        }
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root.display())
    }

    /// Tool result as `Ok(payload)`, or `Err(text)` for tool errors.
    async fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        let req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": args }
        });
        let resp = self.mcp.handle_line(&req.to_string()).await.unwrap();
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        if resp["result"]["isError"] == true {
            Err(text.to_string())
        } else {
            Ok(serde_json::from_str(text).unwrap())
        }
    }

    async fn assert_denied_paths(&self) {
        for tool in [
            "get_document_text",
            "get_file_info",
            "open_file",
            "reveal_in_finder",
            "open_in_terminal",
            "reindex_path",
        ] {
            for rel in [
                "hot/.env",
                "hot/safe.txt",
                "hot/link.md",
                "hot/skipme/x.md",
                "hot/../../outside.md",
                "../outside.md",
                "../does-not-exist.md",
                "../data/index.db",
            ] {
                let err = self
                    .call(tool, json!({ "path": self.path(rel) }))
                    .await
                    .unwrap_err();
                assert_eq!(err, format!("Error: {ACCESS_DENIED}"), "{tool} {rel}");
            }
        }
    }
}

#[tokio::test]
async fn mcp_without_daemon_only_serves_paths_in_scope() {
    let fx = McpFixture::new();
    fx.assert_denied_paths().await;

    for (rel, token) in [("hot/note.md", "hottoken"), ("cold/old.md", "coldtoken")] {
        let args = json!({ "path": fx.path(rel) });
        let text = fx.call("get_document_text", args.clone()).await.unwrap();
        assert_eq!(text["source"], "on_demand");
        assert!(text["text"].as_str().unwrap().contains(token));
        let info = fx.call("get_file_info", args).await.unwrap();
        assert_eq!(info["path"], fx.path(rel));
    }

    {
        let db = IndexDb::open(&fx.cfg.db_path()).unwrap();
        let event = |path: &str, old: Option<&str>, kind| {
            db.record_change_event(path, kind, IndexTier::Hot, old, None, false, 0)
                .unwrap();
        };
        event(&fx.path("hot/deleted.md"), None, ChangeKind::Deleted);
        event(&fx.path("../elsewhere.md"), None, ChangeKind::Created);
        event("/unrelated/private.md", None, ChangeKind::Created);
        event(
            &fx.path("hot/note.md"),
            Some("/unrelated/private.md"),
            ChangeKind::Renamed,
        );
    }
    let resource = r#"{"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":"betterindex://recent-changes"}}"#;
    let resource = fx.mcp.handle_line(resource).await.unwrap();
    let resource: Value =
        serde_json::from_str(resource["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    for out in [
        fx.call("recent_changes", json!({})).await.unwrap(),
        resource,
    ] {
        let events = out["events"].as_array().unwrap();
        assert_eq!(events.len(), 2, "{out}");
        assert_eq!(events[0]["path"], fx.path("hot/note.md"));
        assert!(events[0].get("old_path").is_none());
        assert_eq!(events[1]["event_type"], "deleted");
    }

    // Narrowing the configuration applies to the running server, before any rescan.
    let mut narrowed = fx.cfg.clone();
    narrowed.tiers.hot.roots.clear();
    narrowed.save(Some(&fx.cfg_path)).unwrap();
    let note = json!({ "path": fx.path("hot/note.md") });
    assert!(fx.call("get_document_text", note.clone()).await.is_err());
    assert!(fx.call("get_file_info", note).await.is_err());
    let search = fx
        .call("search_files", json!({ "query": "note" }))
        .await
        .unwrap();
    assert!(search["hits"].as_array().unwrap().is_empty());
    let search = fx
        .call("search_files", json!({ "query": "old.md" }))
        .await
        .unwrap();
    assert_eq!(search["hits"].as_array().unwrap().len(), 1);

    // An unusable configuration must not fall back to broader defaults.
    fs::write(&fx.cfg_path, "not = [valid").unwrap();
    assert!(
        fx.call("search_files", json!({ "query": "old" }))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn mcp_authorizes_before_ipc_and_filters_daemon_results() {
    let fx = McpFixture::new();
    let requests: Arc<Mutex<Vec<RpcRequest>>> = Arc::default();
    let log = Arc::clone(&requests);
    let note = fx.path("hot/note.md");
    let note_for_daemon = note.clone();
    // A daemon without any of the protections: it answers everything with out-of-scope data mixed in.
    let server = tokio::spawn(run_ipc_server(
        fx.cfg.socket_path(),
        Arc::new(move |req| {
            let note = &note_for_daemon;
            let event = |path: &str, old: Option<&str>| {
                json!({ "id": 1, "path": path, "name": "n", "event_type": "renamed", "tier": "hot",
                        "timestamp": 1, "old_path": old, "size": 1, "is_dir": false })
            };
            let hit = |path: &str| {
                json!({ "path": path, "name": "n", "parent_path": "", "ext": "", "size": 1, "mtime": 1,
                        "is_dir": false, "tier": "hot", "score": 1.0, "match_source": "name",
                        "snippet": MARKER })
            };
            let events = json!([
                event(note, Some("/w/.env")),
                event("/w/.env", None),
                event("/unrelated/a.md", Some(note))
            ]);
            let resp = match &req {
                RpcRequest::Ping => json!({}),
                RpcRequest::Search(_) => json!({
                    "hits": [hit(note), hit("/w/.env"), hit("/unrelated/a.md")],
                    "elapsed_ms": 0.1, "total_indexed": 3
                }),
                RpcRequest::RecentChanges(_) => events,
                RpcRequest::GetFileInfo { path } => json!({
                    "path": path, "name": "n", "parent_path": "", "ext": "", "size": 1, "mtime": 1,
                    "ctime": 1, "is_dir": false, "tier": "hot", "content_indexed": true,
                    "exists_on_disk": true, "recent_changes": events
                }),
                RpcRequest::GetPreview { .. } => json!({ "preview": "cached" }),
                _ => json!({ "accepted": true }),
            };
            log.lock().unwrap().push(req);
            RpcResponse::ok(resp)
        }),
    ));
    let client = IpcClient::new(fx.cfg.socket_path());
    for _ in 0..80 {
        if client.ping().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(client.ping().await);
    assert_eq!(mode(&fx.cfg.socket_path()), 0o600);

    requests.lock().unwrap().clear();
    fx.assert_denied_paths().await;
    assert!(
        requests.lock().unwrap().is_empty(),
        "nothing may reach the daemon"
    );

    let search = fx
        .call("search_files", json!({ "query": "n" }))
        .await
        .unwrap();
    assert_eq!(search["hits"].as_array().unwrap().len(), 1);
    assert_eq!(search["hits"][0]["path"], note);
    let info = fx
        .call("get_file_info", json!({ "path": note }))
        .await
        .unwrap();
    let recent = fx.call("recent_changes", json!({})).await.unwrap();
    for events in [&info["recent_changes"], &recent["events"]] {
        assert_eq!(events.as_array().unwrap().len(), 1);
        assert_eq!(events[0]["path"], note);
        assert!(events[0].get("old_path").is_none());
    }
    let text = fx
        .call("get_document_text", json!({ "path": note }))
        .await
        .unwrap();
    assert_eq!(
        (&text["source"], &text["text"]),
        (&json!("index"), &json!("cached"))
    );

    // Allowed actions reach the (mock) daemon with the authorized path; nothing is opened here.
    requests.lock().unwrap().clear();
    let dotted = fx.path("hot/../hot/note.md");
    for tool in [
        "open_file",
        "reveal_in_finder",
        "open_in_terminal",
        "reindex_path",
    ] {
        fx.call(tool, json!({ "path": dotted })).await.unwrap();
    }
    fx.call("reindex_path", json!({ "tier": "cold" }))
        .await
        .unwrap();
    fx.call("reindex_path", json!({})).await.unwrap();
    let sent = serde_json::to_value(&*requests.lock().unwrap()).unwrap();
    let paths: Vec<_> = (0..6).map(|i| sent[i]["params"]["path"].clone()).collect();
    let hot = fx.path("hot");
    assert_eq!(
        paths,
        [
            json!(note),
            json!(note),
            json!(hot),
            json!(note),
            Value::Null,
            Value::Null
        ]
    );
    server.abort();
}

#[tokio::test]
async fn daemon_refusal_is_not_bypassed_by_the_local_fallback() {
    let fx = McpFixture::new();
    let server = tokio::spawn(run_ipc_server(
        fx.cfg.socket_path(),
        Arc::new(|req| match req {
            RpcRequest::Ping => RpcResponse::ok(json!({})),
            _ => RpcResponse::err(ACCESS_DENIED),
        }),
    ));
    let client = IpcClient::new(fx.cfg.socket_path());
    for _ in 0..80 {
        if client.ping().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(client.ping().await);
    // Checked with the read-only tools first, so a regression fails before any action could run.
    for tool in ["get_document_text", "get_file_info", "reindex_path"] {
        let err = fx
            .call(tool, json!({ "path": fx.path("hot/note.md") }))
            .await
            .unwrap_err();
        assert_eq!(err, format!("Error: {ACCESS_DENIED}"), "{tool}");
    }
    server.abort();
}

#[test]
fn state_files_are_private_and_relaxed_modes_are_corrected() {
    let ws = tempdir().unwrap();
    chmod(ws.path(), 0o755);
    let data = ws.path().join("shared/BetterIndex");
    let cfg = config(&data, &[], &[]);
    let db_path = cfg.db_path();
    let side = |suffix: &str| data.join(format!("index.db{suffix}"));

    let db = IndexDb::open(&db_path).unwrap();
    assert_eq!(mode(&data), 0o700);
    for suffix in ["", "-wal", "-shm"] {
        assert_eq!(mode(&side(suffix)), 0o600, "{suffix}");
        chmod(&side(suffix), 0o644);
    }
    chmod(&data, 0o755);
    let second = IndexDb::open(&db_path).unwrap();
    assert_eq!(mode(&data), 0o700);
    for suffix in ["", "-wal", "-shm"] {
        assert_eq!(mode(&side(suffix)), 0o600, "{suffix}");
    }
    drop((db, second));

    let cfg_path = ws.path().join("conf/config.toml");
    cfg.save(Some(&cfg_path)).unwrap();
    assert_eq!(
        (mode(&cfg_path), mode(cfg_path.parent().unwrap())),
        (0o600, 0o700)
    );
    chmod(&cfg_path, 0o644);
    chmod(cfg_path.parent().unwrap(), 0o755);
    Config::load_or_create(Some(&cfg_path)).unwrap();
    assert_eq!(mode(&cfg_path), 0o600);
    chmod(&cfg_path, 0o644);
    cfg.save(Some(&cfg_path)).unwrap();
    assert_eq!(mode(&cfg_path), 0o600);
    assert_eq!(
        mode(cfg_path.parent().unwrap()),
        0o755,
        "an existing parent keeps its mode"
    );
    assert_eq!(
        fs::read_dir(cfg_path.parent().unwrap()).unwrap().count(),
        1,
        "no temp files"
    );

    for name in ["daemon.pid", "daemon.lock", "daemon.log"] {
        let path = data.join(name);
        write(&path, "previous");
        chmod(&path, 0o666);
        private_fs::open_private_file(&path).unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), "previous");
    }
    private_fs::write_private_file(&data.join("daemon.pid"), b"1").unwrap();
    assert_eq!(fs::read_to_string(data.join("daemon.pid")).unwrap(), "1");
    assert_eq!(mode(ws.path()), 0o755);
}

#[test]
fn shared_directories_and_links_are_left_alone() {
    let ws = tempdir().unwrap();
    let shared = ws.path().join("shared");
    fs::create_dir(&shared).unwrap();
    chmod(&shared, 0o777);
    for _ in 0..2 {
        drop(IndexDb::open(&shared.join("index.db")).unwrap());
        assert_eq!(mode(&shared), 0o777);
    }
    assert_eq!(mode(&shared.join("index.db")), 0o600);

    // A linked data directory keeps working without its target being changed.
    let target = ws.path().join("target/BetterIndex");
    fs::create_dir_all(&target).unwrap();
    chmod(&target, 0o755);
    let link = ws.path().join("BetterIndex");
    symlink(&target, &link).unwrap();
    let cfg = config(&link.join(""), &[], &[]);
    cfg.ensure_data_dir().unwrap();
    drop(IndexDb::open(&cfg.db_path()).unwrap());
    assert_eq!(mode(&target), 0o755);

    let victim = ws.path().join("victim.txt");
    write(&victim, "untouched");
    chmod(&victim, 0o644);
    let linked = ws.path().join("linked");
    symlink(&victim, &linked).unwrap();
    assert!(private_fs::open_private_file(&linked).is_err());
    assert!(private_fs::write_private_file(&linked, b"x").is_err());
    assert!(cfg.save(Some(&linked)).is_err());
    assert!(IndexDb::open(&linked).is_err());
    private_fs::tighten_existing_file(&linked).unwrap();
    assert_eq!(
        (mode(&victim), fs::read_to_string(&victim).unwrap().as_str()),
        (0o644, "untouched")
    );

    let dangling = ws.path().join("dangling");
    symlink(ws.path().join("must-not-appear"), &dangling).unwrap();
    assert!(private_fs::open_private_file(&dangling).is_err());
    assert!(IndexDb::open(&dangling).is_err());
    assert!(!ws.path().join("must-not-appear").exists());

    // A linked ~/.config style parent stays usable and keeps its mode.
    let real_parent = ws.path().join("dotfiles");
    fs::create_dir(&real_parent).unwrap();
    chmod(&real_parent, 0o755);
    symlink(&real_parent, ws.path().join(".config")).unwrap();
    let cfg_path = ws.path().join(".config/betterindex/config.toml");
    cfg.save(Some(&cfg_path)).unwrap();
    Config::load(&cfg_path).unwrap();
    assert_eq!((mode(&real_parent), mode(&cfg_path)), (0o755, 0o600));
}

#[tokio::test]
async fn ipc_server_replaces_only_a_stale_socket() {
    let ws = tempdir().unwrap();
    let handler = || Arc::new(|_| RpcResponse::ok(json!({})));
    let file = ws.path().join("file.sock");
    write(&file, "untouched");
    assert!(run_ipc_server(file.clone(), handler()).await.is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "untouched");

    let stale = ws.path().join("stale.sock");
    drop(UnixListener::bind(&stale).unwrap());
    let server = tokio::spawn(run_ipc_server(stale.clone(), handler()));
    let client = IpcClient::new(stale.clone());
    for _ in 0..80 {
        if client.ping().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(client.ping().await);
    assert_eq!(mode(&stale), 0o600);
    server.abort();
}

/// A synthetic installation for the real daemon: temporary data, root, config and home directory.
struct DaemonFixture {
    ws: TempDir,
    cfg: Config,
    cfg_path: PathBuf,
}

/// Kills the daemon if a test fails halfway.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Daemon {
    fn wait(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the daemon did not exit");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn terminate(&mut self) -> ExitStatus {
        let pid = self.0.id().to_string();
        let sent = Command::new("/bin/kill").args(["-TERM", &pid]).status();
        assert!(sent.unwrap().success());
        self.wait()
    }
}

impl DaemonFixture {
    fn new() -> Self {
        let ws = tempdir().unwrap();
        let root = ws.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::create_dir(ws.path().join("home")).unwrap();
        let cfg = config(&ws.path().join("data"), &[&root], &[]);
        cfg.ensure_data_dir().unwrap();
        let cfg_path = ws.path().join("conf/config.toml");
        cfg.save(Some(&cfg_path)).unwrap();
        Self { ws, cfg, cfg_path }
    }

    fn start(&self) -> Daemon {
        let child = Command::new(env!("CARGO_BIN_EXE_betterindex"))
            .env_clear()
            .env("HOME", self.ws.path().join("home"))
            .arg("--config")
            .arg(&self.cfg_path)
            .args(["daemon", "--skip-initial-scan"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Daemon(child)
    }

    async fn wait_until_ready(&self) {
        let client = IpcClient::new(self.cfg.socket_path());
        for _ in 0..200 {
            if client.ping().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the daemon did not come up");
    }
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[test]
fn daemon_startup_conflicts_leave_foreign_objects_in_place() {
    let fx = DaemonFixture::new();
    let (socket, pid) = (fx.cfg.socket_path(), fx.cfg.pid_path());
    let victim = fx.ws.path().join("victim.txt");
    write(&victim, "untouched");

    write(&socket, "untouched");
    assert!(!fx.start().wait().success());
    assert_eq!(fs::read_to_string(&socket).unwrap(), "untouched");
    assert!(!exists(&pid), "the PID file written by the failed instance");
    fs::remove_file(&socket).unwrap();

    symlink(&victim, &socket).unwrap();
    symlink(&victim, &pid).unwrap();
    assert!(!fx.start().wait().success());
    for link in [&socket, &pid] {
        assert_eq!(fs::read_link(link).unwrap(), victim);
        fs::remove_file(link).unwrap();
    }
    fs::hard_link(&victim, &pid).unwrap();

    // Somebody else's listener that never answers is still in use.
    let listener = UnixListener::bind(&socket).unwrap();
    assert!(!fx.start().wait().success());
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_ok(), "the probe of the daemon");
    assert!(std::os::unix::net::UnixStream::connect(&socket).is_ok());
    assert!(exists(&pid));
    assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
}

#[tokio::test]
async fn daemon_removes_exactly_its_own_runtime_files() {
    let fx = DaemonFixture::new();
    let (socket, pid) = (fx.cfg.socket_path(), fx.cfg.pid_path());

    // Leftovers of a crashed instance are taken over and removed on a regular exit.
    drop(UnixListener::bind(&socket).unwrap());
    write(&pid, "99999");
    let mut daemon = fx.start();
    fx.wait_until_ready().await;
    assert_eq!(fs::read_to_string(&pid).unwrap(), daemon.0.id().to_string());

    // A second instance fails without disturbing the first one.
    assert!(!fx.start().wait().success());
    fx.wait_until_ready().await;
    assert!(exists(&pid));
    assert!(daemon.terminate().success());
    assert!(!exists(&socket) && !exists(&pid));

    // Objects that replaced the daemon's own while it was running survive its exit.
    let mut daemon = fx.start();
    fx.wait_until_ready().await;
    fs::remove_file(&socket).unwrap();
    fs::remove_file(&pid).unwrap();
    let _other = UnixListener::bind(&socket).unwrap();
    write(&pid, "replacement");
    assert!(daemon.terminate().success());
    assert!(std::os::unix::net::UnixStream::connect(&socket).is_ok());
    assert_eq!(fs::read_to_string(&pid).unwrap(), "replacement");
    fs::remove_file(&socket).unwrap();

    // Cancelling the daemon future cleans up as well.
    tokio::select! {
        res = run_daemon(Some(&fx.cfg_path), true) => panic!("daemon ended early: {res:?}"),
        () = async {
            fx.wait_until_ready().await;
            assert!(exists(&socket) && exists(&pid));
        } => {}
    }
    assert!(!exists(&socket) && !exists(&pid));
}

#[tokio::test]
async fn failed_daemon_actions_are_not_repeated_locally() {
    for refuse in [true, false] {
        for tool in ["open_file", "reveal_in_finder", "open_in_terminal"] {
            let fx = McpFixture::new();
            let listener = UnixListener::bind(fx.cfg.socket_path()).unwrap();
            let hot = fx.root.join("hot");
            // The target is gone before the reply, so that even a regression could not open anything:
            // a local attempt would be refused with ACCESS_DENIED instead of the expected error.
            let daemon = std::thread::spawn(move || {
                use std::io::{BufRead, BufReader, Write};
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                fs::remove_dir_all(hot).unwrap();
                if refuse {
                    let reply = serde_json::to_string(&RpcResponse::err("boom")).unwrap();
                    writeln!(stream, "{reply}").unwrap();
                }
            });
            let args = json!({ "path": fx.path("hot/note.md") });
            let err = fx.call(tool, args).await.unwrap_err();
            daemon.join().unwrap();
            let expected = if refuse {
                "Error: boom"
            } else {
                "Error: Daemon closed IPC connection without response"
            };
            assert_eq!(err, expected, "{tool}");
        }
    }
}

#[test]
fn hard_links_are_not_written_through_and_config_saves_do_not_collide() {
    let ws = tempdir().unwrap();
    let victim = ws.path().join("victim.txt");
    let linked = ws.path().join("linked");
    write(&victim, "untouched");
    chmod(&victim, 0o644);
    fs::hard_link(&victim, &linked).unwrap();
    assert!(private_fs::open_private_file(&linked).is_err());
    assert!(private_fs::write_private_file(&linked, b"x").is_err());
    assert!(IndexDb::open(&linked).is_err());
    private_fs::tighten_existing_file(&linked).unwrap();
    assert_eq!(mode(&victim), 0o644);

    // Replacing the name is safe: the other name keeps the old file.
    private_fs::replace_private_file(&linked, b"new").unwrap();
    assert_eq!(fs::read_to_string(&linked).unwrap(), "new");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
    assert_eq!((mode(&linked), mode(&victim)), (0o600, 0o644));

    let conf = ws.path().join("conf");
    fs::create_dir(&conf).unwrap();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                for _ in 0..20 {
                    private_fs::replace_private_file(&conf.join("config.toml"), b"whole").unwrap();
                }
            });
        }
    });
    assert_eq!(fs::read_dir(&conf).unwrap().count(), 1);
}
