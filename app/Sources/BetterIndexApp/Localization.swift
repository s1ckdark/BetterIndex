import Foundation

enum AppLanguage: String, Codable, CaseIterable, Identifiable, Sendable {
    case system
    case ko
    case en
    case ja

    var id: String { rawValue }

    var resolved: ResolvedLanguage {
        switch self {
        case .ko: return .ko
        case .en: return .en
        case .ja: return .ja
        case .system:
            let preferred = Locale.preferredLanguages.first?.lowercased() ?? "en"
            if preferred.hasPrefix("ko") { return .ko }
            if preferred.hasPrefix("ja") { return .ja }
            return .en
        }
    }

    func displayName(in l10n: L10n) -> String {
        switch self {
        case .system: return l10n.langSystem
        case .ko: return "한국어 (Korean)"
        case .en: return "English"
        case .ja: return "日本語 (Japanese)"
        }
    }
}

enum ResolvedLanguage: String, Sendable {
    case ko
    case en
    case ja
}

struct L10n: Sendable {
    let lang: ResolvedLanguage

    private func t(_ ko: String, _ en: String, _ ja: String) -> String {
        switch lang {
        case .ko: return ko
        case .en: return en
        case .ja: return ja
        }
    }

    // MARK: - General & Language
    var langSystem: String { t("시스템 설정 따름 (자동)", "Follow System (Auto)", "システム設定に従う (自動)") }
    var settingsWindowTitle: String { t("BetterIndex 설정", "BetterIndex Settings", "BetterIndex 設定") }
    var folderLabel: String { t("폴더", "Folder", "フォルダ") }
    var allLabel: String { t("전체", "All", "すべて") }
    var manualLabel: String { t("수동", "Manual", "手動") }
    var realtimeLabel: String { t("실시간", "Live", "リアルタイム") }
    var disabledLabel: String { t("비활성", "Disabled", "無効") }
    var offLabel: String { t("꺼짐", "Off", "オフ") }
    var doneLabel: String { t("완료", "Done", "完了") }

    // MARK: - Search Modes & Badges
    func searchModeLabel(_ mode: SearchMode) -> String {
        switch mode {
        case .all: return t("전체", "All", "すべて")
        case .name: return t("파일명", "Name", "ファイル名")
        case .content: return t("내용(FTS)", "Content", "本文(FTS)")
        case .recent: return t("최근 변경", "Recent", "最近の変更")
        }
    }

    func matchBadge(_ source: String) -> String {
        switch source {
        case "name+content": return t("이름+내용", "Name+Text", "名前+本文")
        case "content": return t("내용", "Text", "本文")
        case "chosung": return t("초성", "Initial", "初声")
        case "path": return t("경로", "Path", "パス")
        case "recent": return t("최근", "Recent", "最近")
        default: return t("이름", "Name", "名前")
        }
    }

    func changeBadge(_ eventType: String) -> String {
        switch eventType {
        case "created": return t("생성", "New", "作成")
        case "modified": return t("수정", "Mod", "更新")
        case "deleted": return t("삭제", "Del", "削除")
        case "renamed": return t("이동", "Move", "移動")
        default: return eventType
        }
    }

    func syncModeLabel(_ mode: SyncMode) -> String {
        switch mode {
        case .incremental: return t("증분 인덱싱 (변경분만 갱신)", "Incremental (changed files only)", "増分インデックス (変更分のみ)")
        case .periodicFull: return t("주기 전체 스캔 (아카이브 재검증)", "Periodic Full (archive re-validation)", "定期フルスキャン (アーカイブ再検証)")
        }
    }

    func syncModeShort(_ mode: SyncMode) -> String {
        switch mode {
        case .incremental: return t("증분", "Inc", "増分")
        case .periodicFull: return t("주기전체", "Full", "定期")
        }
    }

    func tierRoleSummary(_ tier: IndexTier) -> String {
        switch tier {
        case .hot:
            return t(
                "자주 수정되는 핵심 작업 폴더 — 실시간 FSEvents + 짧은 주기 증분 인덱싱 + 전문 검색(FTS5)",
                "Active working folders — Real-time FSEvents + frequent incremental sync + full-text FTS5",
                "頻繁に編集する作業フォルダ — リアルタイム FSEvents + 高頻度増分 + 全文検索(FTS5)"
            )
        case .warm:
            return t(
                "일반 문서·프로젝트 폴더 — 실시간/증분 인덱싱 + 주기적 증분 동기화",
                "General documents & projects — Real-time/incremental indexing + periodic incremental sync",
                "一般ドキュメント・プロジェクト — リアルタイム/増分インデックス + 定期増分同期"
            )
        case .cold:
            return t(
                "아카이브·백업·외장 드라이브 — FSEvents 부담 없이 주기적 스캔(기본 메타데이터 중심)",
                "Archives, backups & external drives — Periodic scans without FSEvents overhead (metadata-first)",
                "アーカイブ・外部ドライブ — FSEvents 負荷なしで定期スキャン (メタデータ中心)"
            )
        }
    }

    // MARK: - Launcher View
    var searchPlaceholder: String {
        t(
            "파일명, 초성(ㅂㄱㅅ), 또는 문서/코드 내용 검색...",
            "Search filenames, paths, or document/code content...",
            "ファイル名、パス、または文書・コード本文を検索..."
        )
    }
    var noRecentFiles: String { t("최근 수정된 파일이 없습니다", "No recently modified files", "最近変更されたファイルはありません") }
    var noSearchResults: String { t("검색 결과가 없습니다", "No matching results", "検索結果がありません") }
    var noRealtimeEvents: String { t("기록된 실시간 파일 변경 이벤트가 없습니다", "No real-time file changes recorded yet", "リアルタイム変更履歴はまだありません") }
    var actionOpen: String { t("열기", "Open", "開く") }
    var actionFinder: String { t("Finder", "Finder", "Finder") }
    var actionCopy: String { t("복사", "Copy", "コピー") }
    var actionTerminal: String { t("터미널", "Terminal", "ターミナル") }
    var metaTier: String { t("티어", "Tier", "ティア") }
    var metaSize: String { t("크기", "Size", "サイズ") }
    var metaModified: String { t("수정일", "Modified", "更新日") }
    var metaMatch: String { t("매칭", "Match", "一致") }
    var metaType: String { t("유형", "Type", "種類") }
    var metaEvent: String { t("이벤트", "Event", "イベント") }
    var metaTime: String { t("시각", "Time", "時刻") }
    var metaOldPath: String { t("이전 경로", "From", "移動元") }
    var previewTitle: String { t("미리보기", "Preview", "プレビュー") }
    var selectItemHint: String {
        t(
            "항목을 선택하면 미리보기와\n빠른 실행 도구가 표시됩니다",
            "Select an item to preview\nand run quick actions",
            "項目を選択するとプレビューと\nクイックアクションが表示されます"
        )
    }
    var daemonOfflineTitle: String { t("BetterIndex 데몬에 연결되지 않음", "Not connected to BetterIndex daemon", "BetterIndex デーモンに未接続") }
    var daemonReconnectButton: String { t("데몬 시작 및 다시 연결", "Start Daemon & Reconnect", "デーモンを起動して再接続") }
    var daemonOfflineShort: String { t("데몬 오프라인", "Daemon offline", "オフライン") }
    var connectedShort: String { t("연결됨", "Connected", "接続済み") }
    func indexingCountSummary(_ count: UInt64) -> String {
        t(
            "인덱싱 중 (\(count.formatted())개 스캔됨)...",
            "Indexing (\(count.formatted()) scanned)...",
            "インデックス中 (\(count.formatted())件)..."
        )
    }
    func indexedActiveSummary(_ count: UInt64) -> String {
        t(
            "\(count.formatted())개 인덱싱됨 · FSEvents 활성",
            "\(count.formatted()) indexed · FSEvents live",
            "\(count.formatted())件インデックス済み · FSEvents稼働"
        )
    }

    // Footer hints
    var hintOpen: String { t("열기", "Open", "開く") }
    var hintFinder: String { t("Finder 이동", "Reveal", "Finderで表示") }
    var hintCopyPath: String { t("경로 복사", "Copy Path", "パスをコピー") }
    var hintTerminal: String { t("터미널", "Terminal", "ターミナル") }
    var hintQuickLook: String { t("Quick Look", "Quick Look", "クイックルック") }
    var hintSwitchMode: String { t("모드 전환", "Mode", "モード切替") }
    var hintClose: String { t("닫기", "Close", "閉じる") }

    // MARK: - Menu Bar View
    var menuQuickSearch: String { t("빠른 검색 열기", "Open Quick Search", "クイック検索を開く") }
    var menuRecentChanges: String { t("최근 실시간 변경", "Recent Live Changes", "最近のリアルタイム変更") }
    var menuViewAll: String { t("전체 보기", "View All", "すべて表示") }
    var menuNoRecent: String { t("감지된 변경 내역이 아직 없습니다.", "No changes detected yet.", "検出された変更はまだありません。") }
    var menuReindexAll: String { t("전체 티어 지금 다시 인덱싱", "Reindex All Tiers Now", "すべてのティアを再インデックス") }
    var menuCopyMcp: String { t("MCP 설정 JSON 복사", "Copy MCP Config JSON", "MCP設定JSONをコピー") }
    var menuOpenSettings: String { t("티어·단축키·언어 및 MCP 설정...", "Settings, Shortcuts & MCP...", "ティア・ショートカット・言語・MCP設定...") }
    var menuQuit: String { t("BetterIndex 종료", "Quit BetterIndex", "BetterIndex を終了") }
    var menuDaemonDisconnected: String { t("데몬 연결 끊김", "Daemon disconnected", "デーモン切断") }
    var menuSchedulerActive: String { t("Hot/Warm/Cold 스케줄러 활성", "Hot/Warm/Cold scheduler active", "Hot/Warm/Cold スケジューラ稼働中") }
    func menuIndexingProgress(_ count: UInt64) -> String {
        t("인덱싱 중 (\(count.formatted())개)...", "Indexing (\(count.formatted()))...", "インデックス中 (\(count.formatted())件)...")
    }
    func menuTotalsLine(entries: UInt64, fts: UInt64) -> String {
        t(
            "전체 \(entries.formatted())개 · 전문(FTS) \(fts.formatted())개",
            "Total \(entries.formatted()) · FTS \(fts.formatted())",
            "合計 \(entries.formatted())件 · 全文(FTS) \(fts.formatted())件"
        )
    }
    func menuRevealTooltip(_ path: String) -> String {
        t("\(path) — 클릭하여 Finder에서 보기", "\(path) — Click to reveal in Finder", "\(path) — クリックしてFinderで表示")
    }
    func menuReindexTierTooltip(_ tier: String) -> String {
        t("\(tier) 티어만 즉시 재인덱싱", "Reindex \(tier) tier now", "\(tier) ティアのみ今すぐ再インデックス")
    }
    func menuFilterTierTooltip(_ tier: String) -> String {
        t("\(tier) 티어만 필터링하여 검색", "Search only \(tier) tier", "\(tier) ティアのみ検索")
    }

    // MARK: - Settings Tabs
    var tabTiers: String { t("티어 (Hot/Warm/Cold)", "Tiers (Hot/Warm/Cold)", "ティア (Hot/Warm/Cold)") }
    var tabExclusions: String { t("제외 & 전문 검색", "Exclusions & FTS", "除外 & 全文検索") }
    var tabMcp: String { t("MCP 연동", "MCP Setup", "MCP 連携") }
    var tabGeneral: String { t("단축키 · 언어 · 데몬", "Shortcuts & General", "ショートカット・言語・デーモン") }

    // Tiers tab
    var tiersHeader: String { t("ELK 스타일 티어별 인덱싱 정책", "ELK-Style Tier Indexing Policies", "ELKスタイル ティア別インデックス設定") }
    func enableTierToggle(_ tier: String) -> String { t("\(tier) 티어 활성화", "Enable \(tier) tier", "\(tier) ティアを有効にする") }
    func tierRootsHeader(_ tier: String) -> String {
        t(
            "\(tier) 대상 경로 (하위 경로가 더 구체적인 티어가 우선 적용)",
            "\(tier) roots (more specific nested paths take precedence)",
            "\(tier) 対象パス (より具体的なサブパスのティアが優先)"
        )
    }
    var addFolderButton: String { t("폴더 추가...", "Add Folder...", "フォルダを追加...") }
    func addToTierPrompt(_ tier: String) -> String { t("\(tier)에 추가", "Add to \(tier)", "\(tier)に追加") }
    var emptyRootsHint: String {
        t(
            "지정된 폴더가 없습니다. '폴더 추가...'로 경로를 추가하세요.",
            "No folders configured. Click 'Add Folder...' to add a path.",
            "フォルダが指定されていません。「フォルダを追加...」で追加してください。"
        )
    }
    var policyGroupTitle: String { t("수집 및 주기 옵션", "Collection & Schedule Options", "収集・スケジュール設定") }
    var realtimeWatchToggle: String { t("실시간 파일 변경 감시 (macOS FSEvents)", "Real-time file watching (macOS FSEvents)", "リアルタイム変更監視 (macOS FSEvents)") }
    var syncModeField: String { t("주기적 인덱싱 방식:", "Periodic Sync Mode:", "定期インデックス方式:") }
    var intervalField: String { t("주기적 인덱싱 간격:", "Periodic Interval:", "定期スキャン間隔:") }
    var tierFtsToggle: String { t("이 티어에서 텍스트·코드·문서 전문 검색(FTS5) 인덱싱", "Enable full-text FTS5 indexing (text/code/PDF/Office/HWPX)", "このティアで全文検索(FTS5)を有効にする") }
    func tierLiveStats(entries: UInt64, fts: UInt64) -> String {
        t(
            "현재 항목: \(entries.formatted())개 (FTS \(fts.formatted())개)",
            "Entries: \(entries.formatted()) (FTS \(fts.formatted()))",
            "項目数: \(entries.formatted())件 (FTS \(fts.formatted())件)"
        )
    }
    func lastScanLabel(_ rel: String) -> String { t("마지막 스캔: \(rel)", "Last scan: \(rel)", "最終スキャン: \(rel)") }
    var loadingConfig: String { t("데몬 설정을 불러오는 중...", "Loading daemon configuration...", "設定を読み込み中...") }
    func reindexTierNowButton(_ tier: String) -> String { t("\(tier) 티어 지금 인덱싱", "Index \(tier) Now", "\(tier) を今すぐインデックス") }
    var saveApplyAllButton: String { t("전체 설정 저장 및 적용", "Save & Apply All", "すべて保存して適用") }

    // Exclusions tab
    var exclusionsHeader: String { t("전역 전문 검색(FTS5) 및 제외 규칙", "Global Full-Text (FTS5) & Exclusion Rules", "グローバル全文検索(FTS5)と除外ルール") }
    var globalFtsToggle: String {
        t(
            "전역 텍스트·코드·문서(PDF/DOCX/XLSX/PPTX/HWPX) 전문 검색 활성화",
            "Enable global full-text indexing (Code, Text, PDF, DOCX, XLSX, PPTX, HWPX)",
            "グローバル全文検索を有効化 (コード・テキスト・PDF・Office・HWPX)"
        )
    }
    var maxTextSizeLabel: String { t("텍스트·코드 최대 크기 / 추출 상한:", "Max text/code & extracted cap:", "テキスト最大サイズ / 抽出上限:") }
    var maxDocSizeLabel: String { t("문서(PDF/DOCX/XLSX/HWPX) 최대 크기:", "Max document size (PDF/Office/HWPX):", "文書(PDF/Office/HWPX)最大サイズ:") }
    var excludePatternsLabel: String { t("전역 제외 패턴 (한 줄에 하나씩 — 디렉터리명 또는 glob 패턴)", "Global exclude patterns (one per line — folder name or glob)", "グローバル除外パターン (1行に1つ — フォルダ名またはglob)") }
    var saveReindexButton: String { t("저장 및 재인덱싱", "Save & Reindex", "保存して再インデックス") }

    // MCP tab
    var mcpHeader: String { t("MCP (Model Context Protocol) 연결 설정", "MCP (Model Context Protocol) Setup", "MCP (Model Context Protocol) 連携設定") }
    var mcpDescription: String {
        t(
            "아래 JSON을 Antigravity, Codex, Claude Code, Cursor, Claude Desktop 등의 MCP 설정에 붙여넣으면 AI가 Hot/Warm/Cold 인덱스로 파일을 즉시 검색하고 문서를 읽거나 Finder로 이동할 수 있습니다.",
            "Paste this JSON into Antigravity, Codex, Claude Code, Cursor, or Claude Desktop MCP config to let AI search across Hot/Warm/Cold tiers, extract PDF/Office/HWPX text, and open/reveal files instantly.",
            "以下のJSONをAntigravity・Codex・Claude Code・Cursor・Claude Desktop等のMCP設定に貼り付けると、AIが瞬時にファイル検索・本文抽出・Finder移動を行えます。"
        )
    }
    var copyJsonButton: String { t("설정 JSON 복사", "Copy Config JSON", "設定JSONをコピー") }
    var copiedFeedback: String { t("클립보드에 복사되었습니다!", "Copied to clipboard!", "クリップボードにコピーしました!") }
    var mcpToolsHeader: String { t("제공되는 MCP 도구 (9개)", "Available MCP Tools (9)", "提供されるMCPツール (9個)") }
    func mcpToolDesc(_ name: String) -> String {
        switch name {
        case "search_files": return t("티어·초성·문서 전문(FTS) 검색", "Tiered name & FTS document search", "ティア・全文(FTS)検索")
        case "get_document_text": return t("PDF/DOCX/XLSX/HWPX 본문 추출", "Extract PDF/DOCX/XLSX/HWPX text", "PDF/Office/HWPX本文抽出")
        case "recent_changes": return t("FSEvents 실시간 변경 이력", "Real-time FSEvents change log", "リアルタイム変更履歴")
        case "open_file": return t("기본/지정 앱으로 파일 열기", "Open file with default/chosen app", "既定/指定アプリで開く")
        case "reveal_in_finder": return t("Finder에서 해당 경로 바로가기", "Reveal & select file in Finder", "Finderでパスを表示")
        case "open_in_terminal": return t("터미널에서 폴더 열기", "Open folder in Terminal.app", "ターミナルで開く")
        case "get_file_info": return t("티어·메타데이터·변경 이력", "Tier, metadata & change history", "ティア・メタデータ・履歴")
        case "index_status": return t("Hot/Warm/Cold 스케줄·통계", "Hot/Warm/Cold schedules & stats", "ティア別スケジュール・統計")
        case "reindex_path": return t("특정 경로 또는 티어 즉시 재스캔", "Reindex path or specific tier", "パス/ティア即時再スキャン")
        default: return ""
        }
    }

    // General / Shortcut / Language / Daemon tab
    var shortcutSectionHeader: String { t("글로벌 퀵 런처 단축키", "Global Quick Launcher Shortcut", "グローバル クイックランチャー ショートカット") }
    var shortcutClickHint: String { t("아래 상자를 클릭한 뒤 원하는 키 조합(⌘/⌥/⌃ 포함)을 누르세요.", "Click the box below and press your desired key combination (with ⌘/⌥/⌃).", "下のボックスをクリックして、希望のキー組み合わせ(⌘/⌥/⌃含む)を押してください。") }
    var shortcutRecordingPrompt: String { t("단축키 입력 대기 중... (Esc 취소)", "Press shortcut keys... (Esc to cancel)", "キー入力待機中... (Escでキャンセル)") }
    var shortcutChangeButton: String { t("직접 지정", "Record", "変更") }
    var shortcutResetButton: String { t("기본값 (⌥Space)", "Reset (⌥Space)", "既定に戻す (⌥Space)") }
    var shortcutModifierRequired: String { t("⌘, ⌥, ⌃ 중 하나 이상의 보조 키(또는 F1~F12)를 함께 눌러주세요.", "Include at least one modifier key (⌘, ⌥, ⌃) or a Function key (F1–F12).", "⌘・⌥・⌃ のいずれか(またはF1〜F12)を含めてください。") }
    var shortcutRegisterFailed: String { t("이 단축키는 macOS 또는 다른 앱에서 이미 사용 중입니다.", "This shortcut is already reserved by macOS or another app.", "このショートカットは他のアプリまたはmacOSで使用中です。") }
    func shortcutSaved(_ combo: String) -> String { t("단축키가 \(combo) 로 설정되었습니다.", "Shortcut updated to \(combo).", "ショートカットを \(combo) に設定しました。") }
    var shortcutPresetsLabel: String { t("빠른 프리셋:", "Quick presets:", "プリセット:") }

    var languageSectionHeader: String { t("언어 설정 (Language)", "Language", "言語設定 (Language)") }
    var languagePickerLabel: String { t("표시 언어:", "Display Language:", "表示言語:") }

    var daemonSectionHeader: String { t("백그라운드 데몬 & LaunchAgent", "Background Daemon & LaunchAgent", "バックグラウンドデーモン & LaunchAgent") }
    var launchAgentToggle: String { t("macOS 로그인 시 백그라운드 인덱서 자동 실행 (LaunchAgent)", "Start background indexer automatically at login (LaunchAgent)", "macOSログイン時に自動起動 (LaunchAgent)") }
    var daemonInfoBox: String { t("현재 데몬 정보", "Current Daemon Status", "デーモン情報") }
    var infoStatus: String { t("상태", "Status", "状態") }
    var infoRunning: String { t("실행 중 (연결됨)", "Running (connected)", "実行中 (接続済み)") }
    var infoStopped: String { t("중지됨", "Stopped", "停止中") }
    var infoDb: String { t("인덱스 DB", "Index DB", "インデックスDB") }
    var infoSocket: String { t("IPC 소켓", "IPC Socket", "IPCソケット") }
    var infoConfig: String { t("설정 파일", "Config", "設定ファイル") }
    var infoTotals: String { t("총 항목", "Totals", "合計") }
    func infoTotalsDetail(entries: UInt64, files: UInt64, dirs: UInt64, fts: UInt64) -> String {
        t(
            "\(entries.formatted())개 (파일 \(files.formatted()) / 폴더 \(dirs.formatted()) / FTS \(fts.formatted()))",
            "\(entries.formatted()) (\(files.formatted()) files / \(dirs.formatted()) dirs / \(fts.formatted()) FTS)",
            "\(entries.formatted())件 (ファイル \(files.formatted()) / フォルダ \(dirs.formatted()) / FTS \(fts.formatted()))"
        )
    }
    var reindexAllButton: String { t("전체 티어 지금 재인덱싱", "Reindex All Tiers Now", "全ティアを再インデックス") }
    var openDataFolderButton: String { t("데이터 폴더 Finder로 열기", "Open Data Folder in Finder", "データフォルダをFinderで開く") }

    // Toasts & Messages
    var toastPathCopied: String { t("경로 복사됨", "Path copied", "パスをコピーしました") }
    var toastMcpCopied: String { t("MCP 설정 JSON 복사됨", "MCP config JSON copied", "MCP設定JSONをコピーしました") }
    var toastFileMissing: String { t("파일이 디스크에 존재하지 않습니다", "File no longer exists on disk", "ファイルがディスク上に存在しません") }
    var toastPathMissing: String { t("경로가 존재하지 않습니다", "Path does not exist", "パスが存在しません") }
    var toastReindexAllStarted: String { t("전체 티어 재인덱싱 시작", "Started full tier reindex", "全ティアの再インデックスを開始") }
    func toastReindexTierStarted(_ tier: String) -> String { t("\(tier) 티어 재인덱싱 시작", "Started \(tier) tier reindex", "\(tier) ティアの再インデックスを開始") }
    func toastReindexFailed(_ err: String) -> String { t("재인덱싱 요청 실패: \(err)", "Reindex failed: \(err)", "再インデックス失敗: \(err)") }
    var daemonStartError: String { t("데몬을 시작하지 못했습니다. betterindex 바이너리 경로를 확인하세요.", "Failed to start daemon. Check betterindex binary path.", "デーモンの起動に失敗しました。betterindex バイナリを確認してください。") }
    var iCloudStubPreview: String { t("[iCloud 클라우드 전용 파일 — 열기(↵)를 누르면 다운로드됩니다]", "[iCloud cloud-only file — press Enter (↵) to download and open]", "[iCloudクラウド専用ファイル — Enter(↵)でダウンロードして開きます]") }
    var saveSuccessMsg: String { t("저장 완료! Hot/Warm/Cold 감시 및 스케줄을 적용했습니다.", "Saved! Applied Hot/Warm/Cold watches & schedules.", "保存完了! Hot/Warm/Cold設定を適用しました。") }
    func saveFailedMsg(_ err: String) -> String { t("저장 실패: \(err)", "Save failed: \(err)", "保存失敗: \(err)") }

    // Intervals & Relative Time
    func intervalPresetLabel(_ secs: UInt64) -> String {
        switch secs {
        case 0: return t("수동 (주기 스캔 끔)", "Manual (no scheduled scan)", "手動 (定期スキャンなし)")
        case 300: return t("5분마다", "Every 5 minutes", "5分ごと")
        case 900: return t("15분마다", "Every 15 minutes", "15分ごと")
        case 1800: return t("30분마다", "Every 30 minutes", "30分ごと")
        case 3600: return t("1시간마다", "Every 1 hour", "1時間ごと")
        case 21600: return t("6시간마다", "Every 6 hours", "6時間ごと")
        case 43200: return t("12시간마다", "Every 12 hours", "12時間ごと")
        case 86400: return t("24시간(매일)", "Every 24 hours (Daily)", "24時間 (毎日)")
        case 604800: return t("7일(매주)", "Every 7 days (Weekly)", "7日 (毎週)")
        default: return t("사용자 지정 (\(formatIntervalShort(secs)))", "Custom (\(formatIntervalShort(secs)))", "カスタム (\(formatIntervalShort(secs)))")
        }
    }

    func formatIntervalShort(_ secs: UInt64) -> String {
        if secs == 0 { return manualLabel }
        if secs >= 86400 && secs % 86400 == 0 {
            let d = secs / 86400
            return t("\(d)일", "\(d)d", "\(d)日")
        }
        if secs >= 3600 && secs % 3600 == 0 {
            let h = secs / 3600
            return t("\(h)시간", "\(h)h", "\(h)時間")
        }
        let m = max(1, secs / 60)
        return t("\(m)분", "\(m)m", "\(m)分")
    }

    func relativeTime(from date: Date) -> String {
        let diff = Int(Date().timeIntervalSince(date))
        if diff < 5 { return t("방금 전", "just now", "たった今") }
        if diff < 60 { return t("\(diff)초 전", "\(diff)s ago", "\(diff)秒前") }
        if diff < 3600 { return t("\(diff / 60)분 전", "\(diff / 60)m ago", "\(diff / 60)分前") }
        if diff < 86400 { return t("\(diff / 3600)시간 전", "\(diff / 3600)h ago", "\(diff / 3600)時間前") }
        if diff < 86400 * 30 { return t("\(diff / 86400)일 전", "\(diff / 86400)d ago", "\(diff / 86400)日前") }
        let fmt = DateFormatter()
        fmt.dateFormat = "yyyy.MM.dd"
        return fmt.string(from: date)
    }
}
