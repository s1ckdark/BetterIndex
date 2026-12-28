use betterindex::config::Config;
use betterindex::db::IndexDb;
use betterindex::indexer::{ScanProgress, scan_all_tiers, scan_tier};
use betterindex::ipc::{IpcClient, run_ipc_server};
use betterindex::mcp::McpServer;
use betterindex::models::{
    IndexTier, RecentChangesQuery, RpcRequest, RpcResponse, SearchQuery, SyncMode,
};
use betterindex::watcher::start_watcher;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::tempdir;

#[test]
fn tiered_indexer_routes_hot_warm_cold_incremental_and_periodic() {
    let workspace = tempdir().unwrap();
    let data_dir = tempdir().unwrap();

    // Nested directory structure:
    // workspace/           -> Warm (incremental + FTS)
    // workspace/active/    -> Hot  (realtime + incremental + FTS)
    // workspace/archive/   -> Cold (periodic_full, metadata-only, no FTS)
    // workspace/node_modules/ -> Excluded globally
    let hot_dir = workspace.path().join("active");
    let cold_dir = workspace.path().join("archive");
    let excluded_nm = workspace.path().join("node_modules/pkg");
    fs::create_dir_all(&hot_dir).unwrap();
    fs::create_dir_all(&cold_dir).unwrap();
    fs::create_dir_all(&excluded_nm).unwrap();

    let hot_file = hot_dir.join("engine.rs");
    let warm_file = workspace.path().join("프로젝트_계획서.md");
    let cold_file = cold_dir.join("2022_아카이브_백업.txt");
    let ignored_file = excluded_nm.join("secret.js");

    fs::write(
        &hot_file,
        "pub fn fast_spotlight_search() { /* hot_only_token */ }",
    )
    .unwrap();
    fs::write(
        &warm_file,
        "# BetterIndex 계획서\n실시간 파일 변경 추적 및 MCP 연동 설계",
    )
    .unwrap();
    fs::write(&cold_file, "cold_secret_content_should_not_be_fts_indexed").unwrap();
    fs::write(&ignored_file, "should_not_be_indexed_token").unwrap();

    let mut cfg = Config::default();
    cfg.data_dir = Some(data_dir.path().to_path_buf());
    cfg.tiers.hot.roots = vec![hot_dir.clone()];
    cfg.tiers.hot.sync_mode = SyncMode::Incremental;
    cfg.tiers.hot.index_content = true;

    cfg.tiers.warm.roots = vec![workspace.path().to_path_buf()];
    cfg.tiers.warm.sync_mode = SyncMode::Incremental;
    cfg.tiers.warm.index_content = true;

    cfg.tiers.cold.roots = vec![cold_dir.clone()];
    cfg.tiers.cold.sync_mode = SyncMode::PeriodicFull;
    cfg.tiers.cold.index_content = false;
    cfg.tiers.cold.realtime_watch = false;

    let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()));
    let summary = scan_all_tiers(&db, &cfg, false, &ScanProgress::default()).unwrap();
    assert!(summary.scanned >= 4);

    {
        let guard = db.lock().unwrap();

        // Excluded node_modules must not appear
        let nm_res = guard
            .search(&SearchQuery::simple("should_not_be_indexed_token"))
            .unwrap();
        assert!(nm_res.hits.is_empty());

        // Hot file has Hot tier and FTS content indexed
        let hot_res = guard
            .search(&SearchQuery::simple("hot_only_token"))
            .unwrap();
        assert_eq!(hot_res.hits.len(), 1);
        assert_eq!(hot_res.hits[0].tier, IndexTier::Hot);

        // Warm file has Warm tier, Hangul name + chosung + content work
        let warm_res = guard.search(&SearchQuery::simple("계획서")).unwrap();
        assert_eq!(warm_res.hits.len(), 1);
        assert_eq!(warm_res.hits[0].tier, IndexTier::Warm);

        let ko_chosung = guard.search(&SearchQuery::simple("ㅍㄹㅈㅌ")).unwrap();
        assert_eq!(ko_chosung.hits.len(), 1);

        // Cold file is indexed by filename (metadata), tagged Cold, and NOT FTS content indexed
        let cold_name = guard.search(&SearchQuery::simple("아카이브")).unwrap();
        assert_eq!(cold_name.hits.len(), 1);
        assert_eq!(cold_name.hits[0].tier, IndexTier::Cold);

        let cold_content = guard
            .search(&SearchQuery::simple(
                "cold_secret_content_should_not_be_fts_indexed",
            ))
            .unwrap();
        assert!(cold_content.hits.is_empty());

        // Tier filter restricts strictly to Cold
        let mut q = SearchQuery::simple("");
        q.tiers = vec![IndexTier::Cold];
        q.files_only = true;
        let only_cold = guard.search(&q).unwrap();
        assert_eq!(only_cold.hits.len(), 1);
        assert_eq!(only_cold.hits[0].name, "2022_아카이브_백업.txt");
    }

    // Re-running Hot incremental scan when nothing changed -> 0 updated, unchanged > 0
    let hot_inc = scan_tier(&db, &cfg, IndexTier::Hot, false, &ScanProgress::default()).unwrap();
    assert_eq!(hot_inc.updated, 0);
    assert!(hot_inc.unchanged >= 2); // hot_dir + hot_file

    // Re-running Warm incremental scan must NOT prune Hot or Cold entries!
    let warm_inc = scan_tier(&db, &cfg, IndexTier::Warm, false, &ScanProgress::default()).unwrap();
    assert_eq!(warm_inc.pruned, 0);

    // Re-running Cold periodic_full scan re-validates Cold entries
    let cold_periodic =
        scan_tier(&db, &cfg, IndexTier::Cold, false, &ScanProgress::default()).unwrap();
    assert!(cold_periodic.updated >= 2); // cold_dir + cold_file

    // Delete Hot file and run Hot incremental scan -> pruned cleanly
    fs::remove_file(&hot_file).unwrap();
    let after_del = scan_tier(&db, &cfg, IndexTier::Hot, false, &ScanProgress::default()).unwrap();
    assert_eq!(after_del.pruned, 1);

    let guard = db.lock().unwrap();
    assert!(
        guard
            .search(&SearchQuery::simple("engine.rs"))
            .unwrap()
            .hits
            .is_empty()
    );
    // Cold & Warm files remain intact
    assert_eq!(
        guard
            .search(&SearchQuery::simple("아카이브"))
            .unwrap()
            .hits
            .len(),
        1
    );
    assert_eq!(
        guard
            .search(&SearchQuery::simple("계획서"))
            .unwrap()
            .hits
            .len(),
        1
    );
}

#[test]
fn incremental_scan_skips_unchanged_writes_and_prunes_only_after_complete_walks() {
    let workspace = tempdir().unwrap();
    let data_dir = tempdir().unwrap();
    let hot_dir = workspace.path().join("active");
    let locked_dir = workspace.path().join("locked");
    fs::create_dir_all(&hot_dir).unwrap();
    fs::create_dir_all(&locked_dir).unwrap();
    fs::write(hot_dir.join("hot.md"), "hottoken").unwrap();
    fs::write(locked_dir.join("kept.md"), "lockedtoken").unwrap();
    for name in ["stay.md", "gone1.md", "gone2.md"] {
        fs::write(workspace.path().join(name), format!("{name} warmtoken")).unwrap();
    }

    let mut cfg = Config {
        data_dir: Some(data_dir.path().to_path_buf()),
        ..Default::default()
    };
    cfg.tiers.hot.roots = vec![hot_dir.clone()];
    // Overlapping roots of one tier: the nested root is scanned first, then again by its parent.
    cfg.tiers.warm.roots = vec![locked_dir.clone(), workspace.path().to_path_buf()];
    cfg.tiers.cold.roots = Vec::new();

    let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()));
    let progress = ScanProgress::default();
    let hits = |q: &str| {
        let res = db.lock().unwrap().search(&SearchQuery::simple(q)).unwrap();
        res.hits.len()
    };
    scan_all_tiers(&db, &cfg, false, &progress).unwrap();

    let probe = rusqlite::Connection::open(cfg.db_path()).unwrap();
    probe
        .execute_batch(
            "CREATE TABLE write_log (op TEXT);
             CREATE TRIGGER log_ins AFTER INSERT ON files BEGIN INSERT INTO write_log VALUES ('I'); END;
             CREATE TRIGGER log_upd AFTER UPDATE ON files BEGIN INSERT INTO write_log VALUES ('U'); END;
             CREATE TRIGGER log_del AFTER DELETE ON files BEGIN INSERT INTO write_log VALUES ('D'); END;",
        )
        .unwrap();
    let writes = || -> i64 {
        probe
            .query_row("SELECT COUNT(*) FROM write_log", [], |r| r.get(0))
            .unwrap()
    };

    // Nothing changed: no row is written, while counts, stats and search stay the same.
    let before = db.lock().unwrap().tier_stats(IndexTier::Warm).unwrap();
    let idle = scan_tier(&db, &cfg, IndexTier::Warm, false, &progress).unwrap();
    assert_eq!((idle.updated, idle.pruned), (0, 0));
    assert_eq!((idle.scanned, idle.unchanged), (8, 8)); // 2 under locked/, then 6 from the parent
    assert_eq!(writes(), 0);
    let after = db.lock().unwrap().tier_stats(IndexTier::Warm).unwrap();
    assert_eq!(after.entries_count, before.entries_count);
    assert_eq!(after.content_indexed_count, before.content_indexed_count);
    assert_eq!(hits("warmtoken"), 3);

    // A forced full scan still rewrites every entry.
    let full = scan_tier(&db, &cfg, IndexTier::Warm, true, &progress).unwrap();
    assert_eq!((full.updated, full.unchanged), (8, 0));

    // A row written by a newer generation is scanned but not counted as updated.
    let set_stay_gen = |scan_gen: i64| {
        let sql = "UPDATE files SET scan_gen = ?1 WHERE name = 'stay.md'";
        assert_eq!(probe.execute(sql, [scan_gen]).unwrap(), 1);
    };
    set_stay_gen(i64::MAX);
    let outdated = scan_tier(&db, &cfg, IndexTier::Warm, true, &progress).unwrap();
    assert_eq!((outdated.scanned, outdated.updated), (8, 7));
    assert_eq!((outdated.unchanged, outdated.pruned), (1, 0));
    set_stay_gen(0);

    // An unreadable directory keeps its entries; a real deletion elsewhere is still pruned.
    // Root can bypass mode 000: the directory is then scanned normally, so the assertions below
    // still hold but do not exercise the unreadable case.
    fs::remove_file(workspace.path().join("gone1.md")).unwrap();
    fs::remove_file(hot_dir.join("hot.md")).unwrap(); // owned by Hot, so Warm must not touch it
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let partial = scan_tier(&db, &cfg, IndexTier::Warm, false, &progress);
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(partial.unwrap().pruned, 1);
    assert_eq!(hits("lockedtoken"), 1);
    assert_eq!(hits("hottoken"), 1);
    assert_eq!(hits("warmtoken"), 2);

    // A writer failure aborts the scan before anything is pruned.
    probe
        .execute_batch(
            "CREATE TRIGGER fail_ins BEFORE INSERT ON files BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .unwrap();
    fs::remove_file(workspace.path().join("gone2.md")).unwrap();
    fs::write(workspace.path().join("new.md"), "newtoken").unwrap();
    assert!(scan_tier(&db, &cfg, IndexTier::Warm, false, &progress).is_err());
    assert_eq!(hits("warmtoken"), 2);

    // Deletions are pruned once each, including one below the nested root.
    probe.execute_batch("DROP TRIGGER fail_ins;").unwrap();
    fs::remove_file(locked_dir.join("kept.md")).unwrap();
    let healed = scan_tier(&db, &cfg, IndexTier::Warm, false, &progress).unwrap();
    assert_eq!(healed.pruned, 2);
    assert_eq!(hits("lockedtoken"), 0);
    assert_eq!((hits("warmtoken"), hits("newtoken")), (1, 1));
}

#[test]
fn excluded_nested_root_survives_scan_of_its_parent_root() {
    let workspace = tempdir().unwrap();
    let other = tempdir().unwrap();
    let nested = workspace.path().join("node_modules");
    fs::create_dir_all(&nested).unwrap();
    fs::write(other.path().join("other.md"), "othertoken").unwrap();

    // The parent walk excludes node_modules, so only the nested root sees that directory's row. The
    // parent must leave it alone whether it is scanned before or after the nested root.
    let child_first = vec![
        nested,
        other.path().to_path_buf(),
        workspace.path().to_path_buf(),
    ];
    let parent_first: Vec<_> = child_first.iter().rev().cloned().collect();
    for roots in [child_first, parent_first] {
        let data_dir = tempdir().unwrap();
        let mut cfg = Config {
            data_dir: Some(data_dir.path().to_path_buf()),
            ..Default::default()
        };
        cfg.tiers.hot.roots = Vec::new();
        cfg.tiers.warm.roots = roots.clone();
        cfg.tiers.cold.roots = Vec::new();

        let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()));
        let progress = ScanProgress::default();
        let probe = rusqlite::Connection::open(cfg.db_path()).unwrap();
        let nested_id = || -> i64 {
            let sql = "SELECT id FROM files WHERE name = 'node_modules'";
            probe.query_row(sql, [], |r| r.get(0)).unwrap()
        };

        scan_tier(&db, &cfg, IndexTier::Warm, false, &progress).unwrap();
        let first_id = nested_id();
        let idle = scan_tier(&db, &cfg, IndexTier::Warm, false, &progress).unwrap();
        assert_eq!((idle.updated, idle.pruned), (0, 0), "roots: {roots:?}");
        assert_eq!((idle.scanned, idle.unchanged), (4, 4)); // node_modules, other + file, workspace
        assert_eq!(nested_id(), first_id);
    }
}

#[test]
fn fsevents_watcher_watches_hot_realtime_and_skips_cold_non_realtime() {
    let workspace = tempdir().unwrap();
    let data_dir = tempdir().unwrap();

    let hot_dir = workspace.path().join("hot_zone");
    let cold_dir = workspace.path().join("cold_zone");
    fs::create_dir_all(&hot_dir).unwrap();
    fs::create_dir_all(&cold_dir).unwrap();

    let mut cfg = Config::default();
    cfg.data_dir = Some(data_dir.path().to_path_buf());
    cfg.tiers.hot.roots = vec![hot_dir.clone()];
    cfg.tiers.hot.realtime_watch = true;
    cfg.tiers.hot.debounce_ms = 120;

    cfg.tiers.warm.roots = vec![workspace.path().to_path_buf()];
    cfg.tiers.warm.realtime_watch = true;
    cfg.tiers.warm.debounce_ms = 150;

    cfg.tiers.cold.roots = vec![cold_dir.clone()];
    cfg.tiers.cold.realtime_watch = false;

    let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()));
    let watcher = start_watcher(Arc::clone(&db), cfg.clone()).unwrap();

    std::thread::sleep(Duration::from_millis(300));

    // Create a file in Hot -> should be indexed immediately via FSEvents
    let live_file = hot_dir.join("실시간_메모.txt");
    fs::write(&live_file, "초기 내용: 실시간 인덱싱 테스트").unwrap();

    // Create a file in nested Cold (realtime_watch = false) -> should NOT be auto-indexed by FSEvents
    let cold_file = cold_dir.join("cold_unwatched_file.txt");
    fs::write(&cold_file, "cold content").unwrap();

    let mut found_hot = false;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(120));
        let guard = db.lock().unwrap();
        let res = guard.search(&SearchQuery::simple("실시간_메모")).unwrap();
        if !res.hits.is_empty() {
            assert_eq!(res.hits[0].tier, IndexTier::Hot);
            found_hot = true;
            break;
        }
    }
    assert!(
        found_hot,
        "FSEvents did not index newly created Hot file in time"
    );

    // Cold file must remain unindexed until Cold periodic scan runs
    {
        let guard = db.lock().unwrap();
        let cold_res = guard
            .search(&SearchQuery::simple("cold_unwatched_file"))
            .unwrap();
        assert!(
            cold_res.hits.is_empty(),
            "Cold file should not be indexed by real-time FSEvents when realtime_watch=false"
        );
    }

    // Triggering Cold periodic scan picks up the Cold file cleanly
    scan_tier(&db, &cfg, IndexTier::Cold, false, &ScanProgress::default()).unwrap();
    {
        let guard = db.lock().unwrap();
        let cold_res = guard
            .search(&SearchQuery::simple("cold_unwatched_file"))
            .unwrap();
        assert_eq!(cold_res.hits.len(), 1);
        assert_eq!(cold_res.hits[0].tier, IndexTier::Cold);
    }

    // Modify & delete Hot file
    fs::write(&live_file, "수정된 내용: 고유키워드_fsevents_updated_999").unwrap();
    let mut found_modified = false;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(120));
        let guard = db.lock().unwrap();
        let res = guard
            .search(&SearchQuery::simple("고유키워드_fsevents_updated_999"))
            .unwrap();
        if !res.hits.is_empty() {
            found_modified = true;
            break;
        }
    }
    assert!(
        found_modified,
        "FSEvents did not re-index modified Hot file content"
    );

    fs::remove_file(&live_file).unwrap();
    let mut deleted = false;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(120));
        let guard = db.lock().unwrap();
        let res = guard.search(&SearchQuery::simple("실시간_메모")).unwrap();
        if res.hits.is_empty() {
            deleted = true;
            break;
        }
    }
    assert!(
        deleted,
        "FSEvents did not remove deleted Hot file from index"
    );

    // Create a brand-new nested directory inside Hot AFTER watcher started -> must also be watched in real time
    // (critical on Linux inotify where new directories require dynamic watch registration)
    let nested_dir = hot_dir.join("new_sub");
    fs::create_dir_all(&nested_dir).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let nested_file = nested_dir.join("동적_하위폴더.txt");
    fs::write(
        &nested_file,
        "동적 하위 폴더 실시간 감시 키워드_nested_live_777",
    )
    .unwrap();

    let mut found_nested = false;
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(120));
        let guard = db.lock().unwrap();
        let res = guard
            .search(&SearchQuery::simple("키워드_nested_live_777"))
            .unwrap();
        if !res.hits.is_empty() {
            assert_eq!(res.hits[0].tier, IndexTier::Hot);
            found_nested = true;
            break;
        }
    }
    assert!(
        found_nested,
        "Watcher did not dynamically watch newly created Hot subdirectory in time"
    );

    let events = db
        .lock()
        .unwrap()
        .recent_changes(&RecentChangesQuery {
            since_ts: None,
            path_prefix: None,
            tiers: vec![IndexTier::Hot],
            event_types: Vec::new(),
            limit: 20,
        })
        .unwrap();
    assert!(
        !events.is_empty(),
        "Expected Hot tier change_events to be recorded"
    );

    watcher.stop();
}

#[tokio::test]
async fn mcp_protocol_tier_filters_and_uds_ipc_end_to_end() {
    let workspace = tempdir().unwrap();
    let data_dir = tempdir().unwrap();

    let hot_dir = workspace.path().join("hot");
    let cold_dir = workspace.path().join("cold");
    fs::create_dir_all(&hot_dir).unwrap();
    fs::create_dir_all(&cold_dir).unwrap();

    let note_path = hot_dir.join("architecture_notes.md");
    let old_path = cold_dir.join("legacy_notes.md");
    fs::write(
        &note_path,
        "# BetterIndex MCP Architecture\nFast Spotlight-like indexing over SQLite FTS5.",
    )
    .unwrap();
    fs::write(&old_path, "legacy archive").unwrap();

    let mut cfg = Config::default();
    cfg.data_dir = Some(data_dir.path().to_path_buf());
    cfg.tiers.hot.roots = vec![hot_dir];
    cfg.tiers.warm.roots = Vec::new();
    cfg.tiers.cold.roots = vec![cold_dir];
    let cfg_path = data_dir.path().join("config.toml");
    cfg.save(Some(&cfg_path)).unwrap();

    let db = Arc::new(Mutex::new(IndexDb::open(&cfg.db_path()).unwrap()));
    scan_all_tiers(&db, &cfg, false, &ScanProgress::default()).unwrap();

    let sock_path = cfg.socket_path();
    let db_rpc = Arc::clone(&db);
    let server_task = tokio::spawn(run_ipc_server(
        sock_path.clone(),
        Arc::new(move |req| match req {
            RpcRequest::Ping => RpcResponse::ok(json!({ "pong": true })),
            RpcRequest::Search(q) => {
                let guard = db_rpc.lock().unwrap();
                match guard.search(&q) {
                    Ok(r) => RpcResponse::ok(r),
                    Err(e) => RpcResponse::err(e.to_string()),
                }
            }
            RpcRequest::GetFileInfo { path } => {
                let guard = db_rpc.lock().unwrap();
                match guard.get_file_info(&path) {
                    Ok(Some(info)) => RpcResponse::ok(info),
                    Ok(None) => RpcResponse::err("not found"),
                    Err(e) => RpcResponse::err(e.to_string()),
                }
            }
            _ => RpcResponse::err("unsupported in mock"),
        }),
    ));

    let client = IpcClient::new(sock_path.clone());
    for _ in 0..20 {
        if client.ping().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(client.ping().await);

    let mcp = McpServer::new(Some(&cfg_path)).unwrap();

    // 1. initialize
    let init_resp = mcp
        .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
        .await
        .unwrap();
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "betterindex");

    // 2. tools/call -> search_files filtered to cold tier
    let cold_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "search_files",
            "arguments": {
                "query": "notes",
                "tiers": ["cold"]
            }
        }
    });
    let cold_resp = mcp.handle_line(&cold_req.to_string()).await.unwrap();
    assert_eq!(cold_resp["result"]["isError"], false);
    let parsed: Value =
        serde_json::from_str(cold_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["hits"].as_array().unwrap().len(), 1);
    assert_eq!(parsed["hits"][0]["name"], "legacy_notes.md");
    assert_eq!(parsed["hits"][0]["tier"], "cold");

    // 3. tools/call -> search_files filtered to hot tier + FTS5
    let hot_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "search_files",
            "arguments": {
                "query": "FTS5",
                "tiers": ["hot"]
            }
        }
    });
    let hot_resp = mcp.handle_line(&hot_req.to_string()).await.unwrap();
    let hot_parsed: Value =
        serde_json::from_str(hot_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(hot_parsed["hits"].as_array().unwrap().len(), 1);
    assert_eq!(hot_parsed["hits"][0]["tier"], "hot");

    // 4. get_file_info includes tier
    let info_req = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "get_file_info",
            "arguments": { "path": note_path.to_string_lossy() }
        }
    });
    let info_resp = mcp.handle_line(&info_req.to_string()).await.unwrap();
    let info_parsed: Value =
        serde_json::from_str(info_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info_parsed["tier"], "hot");

    server_task.abort();
}
