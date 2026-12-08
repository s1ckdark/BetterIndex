use crate::ui_prefs::{AppLanguage, ResolvedLanguage};
use betterindex::models::{ChangeKind, IndexTier, SyncMode};
use chrono::{DateTime, Local, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiSearchMode {
    All,
    Name,
    Content,
    Recent,
}

impl UiSearchMode {
    pub fn next(self) -> Self {
        match self {
            UiSearchMode::All => UiSearchMode::Name,
            UiSearchMode::Name => UiSearchMode::Content,
            UiSearchMode::Content => UiSearchMode::Recent,
            UiSearchMode::Recent => UiSearchMode::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierFilter {
    All,
    Hot,
    Warm,
    Cold,
}

impl TierFilter {
    pub fn to_tier(self) -> Option<IndexTier> {
        match self {
            TierFilter::All => None,
            TierFilter::Hot => Some(IndexTier::Hot),
            TierFilter::Warm => Some(IndexTier::Warm),
            TierFilter::Cold => Some(IndexTier::Cold),
        }
    }

    pub fn from_tier(tier: IndexTier) -> Self {
        match tier {
            IndexTier::Hot => TierFilter::Hot,
            IndexTier::Warm => TierFilter::Warm,
            IndexTier::Cold => TierFilter::Cold,
        }
    }
}

pub fn tier_label(tier: IndexTier) -> &'static str {
    match tier {
        IndexTier::Hot => "Hot",
        IndexTier::Warm => "Warm",
        IndexTier::Cold => "Cold",
    }
}

pub fn tier_short_badge(tier: IndexTier) -> &'static str {
    match tier {
        IndexTier::Hot => "HOT",
        IndexTier::Warm => "WARM",
        IndexTier::Cold => "COLD",
    }
}

pub fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn shorten_home(path: &str) -> String {
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy();
        if let Some(rest) = path.strip_prefix(home_str.as_ref()) {
            if rest.is_empty() {
                return "~".to_string();
            }
            if rest.starts_with('/') {
                return format!("~{rest}");
            }
        }
    }
    path.to_string()
}

#[derive(Debug, Clone, Copy)]
pub struct L10n {
    pub lang: ResolvedLanguage,
}

impl L10n {
    pub fn from_pref(pref: AppLanguage) -> Self {
        Self {
            lang: pref.resolve(),
        }
    }

    fn t(&self, ko: &'static str, en: &'static str, ja: &'static str) -> &'static str {
        match self.lang {
            ResolvedLanguage::Ko => ko,
            ResolvedLanguage::En => en,
            ResolvedLanguage::Ja => ja,
        }
    }

    // General & Language
    pub fn lang_display_name(&self, lang: AppLanguage) -> &'static str {
        match lang {
            AppLanguage::System => self.t(
                "시스템 설정 따름 (자동)",
                "Follow System (Auto)",
                "システム設定に従う (自動)",
            ),
            AppLanguage::Ko => "한국어 (Korean)",
            AppLanguage::En => "English",
            AppLanguage::Ja => "日本語 (Japanese)",
        }
    }

    pub fn settings_window_title(&self) -> &'static str {
        self.t("BetterIndex 설정", "BetterIndex Settings", "BetterIndex 設定")
    }

    pub fn folder_label(&self) -> &'static str {
        self.t("폴더", "Folder", "フォルダ")
    }

    pub fn all_label(&self) -> &'static str {
        self.t("전체", "All", "すべて")
    }

    pub fn manual_label(&self) -> &'static str {
        self.t("수동", "Manual", "手動")
    }

    pub fn disabled_label(&self) -> &'static str {
        self.t("비활성", "Disabled", "無効")
    }

    pub fn search_mode_label(&self, mode: UiSearchMode) -> &'static str {
        match mode {
            UiSearchMode::All => self.t("전체", "All", "すべて"),
            UiSearchMode::Name => self.t("파일명", "Name", "ファイル名"),
            UiSearchMode::Content => self.t("내용(FTS)", "Content", "本文(FTS)"),
            UiSearchMode::Recent => self.t("최근 변경", "Recent", "最近の変更"),
        }
    }

    pub fn match_badge(&self, source: &str) -> &'static str {
        match source {
            "name+content" => self.t("이름+내용", "Name+Text", "名前+本文"),
            "content" => self.t("내용", "Text", "本文"),
            "chosung" => self.t("초성", "Initial", "初声"),
            "path" => self.t("경로", "Path", "パス"),
            "recent" => self.t("최근", "Recent", "最近"),
            _ => self.t("이름", "Name", "名前"),
        }
    }

    pub fn change_badge(&self, kind: ChangeKind) -> &'static str {
        match kind {
            ChangeKind::Created => self.t("생성", "New", "作成"),
            ChangeKind::Modified => self.t("수정", "Mod", "更新"),
            ChangeKind::Deleted => self.t("삭제", "Del", "削除"),
            ChangeKind::Renamed => self.t("이동", "Move", "移動"),
        }
    }

    pub fn sync_mode_label(&self, mode: SyncMode) -> &'static str {
        match mode {
            SyncMode::Incremental => self.t(
                "증분 인덱싱 (변경분만 갱신)",
                "Incremental (changed files only)",
                "増分インデックス (変更分のみ)",
            ),
            SyncMode::PeriodicFull => self.t(
                "주기 전체 스캔 (아카이브 재검증)",
                "Periodic Full (archive re-validation)",
                "定期フルスキャン (アーカイブ再検証)",
            ),
        }
    }

    pub fn tier_role_summary(&self, tier: IndexTier) -> &'static str {
        match tier {
            IndexTier::Hot => self.t(
                "자주 수정되는 핵심 작업 폴더 — 실시간 inotify + 짧은 주기 증분 인덱싱 + 전문 검색(FTS5)",
                "Active working folders — Real-time inotify + frequent incremental sync + full-text FTS5",
                "頻繁に編集する作業フォルダ — リアルタイム inotify + 高頻度増分 + 全文検索(FTS5)",
            ),
            IndexTier::Warm => self.t(
                "일반 문서·프로젝트 폴더 — 실시간/증분 인덱싱 + 주기적 증분 동기화",
                "General documents & projects — Real-time/incremental indexing + periodic incremental sync",
                "一般ドキュメント・プロジェクト — リアルタイム/増分インデックス + 定期増分同期",
            ),
            IndexTier::Cold => self.t(
                "아카이브·백업·외장 드라이브 — inotify 부담 없이 주기적 스캔(기본 메타데이터 중심)",
                "Archives, backups & external drives — Periodic scans without inotify overhead (metadata-first)",
                "アーカイブ・外部ドライブ — inotify 負荷なしで定期スキャン (メタデータ中心)",
            ),
        }
    }

    // Launcher View
    pub fn search_placeholder(&self) -> &'static str {
        self.t(
            "파일명, 초성(ㅂㄱㅅ), 또는 문서/코드 내용 검색...",
            "Search filenames, paths, or document/code content...",
            "ファイル名、パス、または文書・コード本文を検索...",
        )
    }

    pub fn no_recent_files(&self) -> &'static str {
        self.t(
            "최근 수정된 파일이 없습니다",
            "No recently modified files",
            "最近変更されたファイルはありません",
        )
    }

    pub fn no_search_results(&self) -> &'static str {
        self.t("검색 결과가 없습니다", "No matching results", "検索結果がありません")
    }

    pub fn no_realtime_events(&self) -> &'static str {
        self.t(
            "기록된 실시간 파일 변경 이벤트가 없습니다",
            "No real-time file changes recorded yet",
            "リアルタイム変更履歴はまだありません",
        )
    }

    pub fn action_open(&self) -> &'static str {
        self.t("열기", "Open", "開く")
    }

    pub fn action_files(&self) -> &'static str {
        self.t("파일 관리자", "Files", "ファイル")
    }

    pub fn action_copy(&self) -> &'static str {
        self.t("복사", "Copy", "コピー")
    }

    pub fn action_terminal(&self) -> &'static str {
        self.t("터미널", "Terminal", "ターミナル")
    }

    pub fn meta_tier(&self) -> &'static str {
        self.t("티어", "Tier", "ティア")
    }

    pub fn meta_size(&self) -> &'static str {
        self.t("크기", "Size", "サイズ")
    }

    pub fn meta_modified(&self) -> &'static str {
        self.t("수정일", "Modified", "更新日")
    }

    pub fn meta_match(&self) -> &'static str {
        self.t("매칭", "Match", "一致")
    }

    pub fn meta_type(&self) -> &'static str {
        self.t("유형", "Type", "種類")
    }

    pub fn meta_event(&self) -> &'static str {
        self.t("이벤트", "Event", "イベント")
    }

    pub fn meta_time(&self) -> &'static str {
        self.t("시각", "Time", "時刻")
    }

    pub fn meta_old_path(&self) -> &'static str {
        self.t("이전 경로", "From", "移動元")
    }

    pub fn preview_title(&self) -> &'static str {
        self.t("미리보기", "Preview", "プレビュー")
    }

    pub fn select_item_hint(&self) -> &'static str {
        self.t(
            "항목을 선택하면 미리보기와\n빠른 실행 도구가 표시됩니다",
            "Select an item to preview\nand run quick actions",
            "項目を選択するとプレビューと\nクイックアクションが表示されます",
        )
    }

    pub fn daemon_offline_title(&self) -> &'static str {
        self.t(
            "BetterIndex 데몬에 연결되지 않음",
            "Not connected to BetterIndex daemon",
            "BetterIndex デーモンに未接続",
        )
    }

    pub fn daemon_reconnect_button(&self) -> &'static str {
        self.t(
            "데몬 시작 및 다시 연결",
            "Start Daemon & Reconnect",
            "デーモンを起動して再接続",
        )
    }

    pub fn daemon_offline_short(&self) -> &'static str {
        self.t("데몬 오프라인", "Daemon offline", "オフライン")
    }

    pub fn connected_short(&self) -> &'static str {
        self.t("연결됨", "Connected", "接続済み")
    }

    pub fn indexing_count_summary(&self, count: u64) -> String {
        let c = format_number(count);
        match self.lang {
            ResolvedLanguage::Ko => format!("인덱싱 중 ({c}개 스캔됨)..."),
            ResolvedLanguage::En => format!("Indexing ({c} scanned)..."),
            ResolvedLanguage::Ja => format!("インデックス中 ({c}件)..."),
        }
    }

    pub fn indexed_active_summary(&self, count: u64) -> String {
        let c = format_number(count);
        match self.lang {
            ResolvedLanguage::Ko => format!("{c}개 인덱싱됨 · inotify 활성"),
            ResolvedLanguage::En => format!("{c} indexed · inotify live"),
            ResolvedLanguage::Ja => format!("{c}件インデックス済み · inotify稼働"),
        }
    }

    // Footer hints
    pub fn hint_open(&self) -> &'static str {
        self.t("열기", "Open", "開く")
    }

    pub fn hint_files(&self) -> &'static str {
        self.t("위치 열기", "Reveal", "フォルダ表示")
    }

    pub fn hint_copy_path(&self) -> &'static str {
        self.t("경로 복사", "Copy Path", "パスをコピー")
    }

    pub fn hint_terminal(&self) -> &'static str {
        self.t("터미널", "Terminal", "ターミナル")
    }

    pub fn hint_switch_mode(&self) -> &'static str {
        self.t("모드 전환", "Mode", "モード切替")
    }

    pub fn hint_close(&self) -> &'static str {
        self.t("닫기", "Close", "閉じる")
    }

    // Tray menu
    pub fn menu_quick_search(&self) -> &'static str {
        self.t("빠른 검색 열기", "Open Quick Search", "クイック検索を開く")
    }

    pub fn menu_recent_changes(&self) -> &'static str {
        self.t("최근 실시간 변경", "Recent Live Changes", "最近のリアルタイム変更")
    }

    pub fn menu_no_recent(&self) -> &'static str {
        self.t(
            "감지된 변경 내역이 아직 없습니다",
            "No changes detected yet",
            "検出された変更はまだありません",
        )
    }

    pub fn menu_reindex_all(&self) -> &'static str {
        self.t(
            "전체 티어 지금 다시 인덱싱",
            "Reindex All Tiers Now",
            "すべてのティアを再インデックス",
        )
    }

    pub fn menu_copy_mcp(&self) -> &'static str {
        self.t(
            "MCP 설정 JSON 복사",
            "Copy MCP Config JSON",
            "MCP設定JSONをコピー",
        )
    }

    pub fn menu_open_settings(&self) -> &'static str {
        self.t(
            "티어·단축키·언어 및 MCP 설정...",
            "Settings, Shortcuts & MCP...",
            "ティア・ショートカット・言語・MCP設定...",
        )
    }

    pub fn menu_quit(&self) -> &'static str {
        self.t("BetterIndex 종료", "Quit BetterIndex", "BetterIndex を終了")
    }

    pub fn menu_tiers_submenu(&self) -> &'static str {
        self.t("티어별 검색", "Search by Tier", "ティア別検索")
    }

    // Settings Tabs
    pub fn tab_tiers(&self) -> &'static str {
        self.t("티어 (Hot/Warm/Cold)", "Tiers", "ティア")
    }

    pub fn tab_exclusions(&self) -> &'static str {
        self.t("제외 & 전문 검색", "Exclusions & FTS", "除外 & 全文検索")
    }

    pub fn tab_mcp(&self) -> &'static str {
        self.t("MCP 연동", "MCP Setup", "MCP 連携")
    }

    pub fn tab_general(&self) -> &'static str {
        self.t("단축키 · 언어 · 데몬", "Shortcuts & General", "ショートカット・一般")
    }

    // Tiers tab
    pub fn tiers_header(&self) -> &'static str {
        self.t(
            "ELK 스타일 티어별 인덱싱 정책",
            "ELK-Style Tier Indexing Policies",
            "ELKスタイル ティア別インデックス設定",
        )
    }

    pub fn enable_tier_toggle(&self, tier: IndexTier) -> String {
        let name = tier_label(tier);
        match self.lang {
            ResolvedLanguage::Ko => format!("{name} 티어 활성화"),
            ResolvedLanguage::En => format!("Enable {name} tier"),
            ResolvedLanguage::Ja => format!("{name} ティアを有効にする"),
        }
    }

    pub fn tier_roots_header(&self, tier: IndexTier) -> String {
        let name = tier_label(tier);
        match self.lang {
            ResolvedLanguage::Ko => {
                format!("{name} 대상 경로 (하위 경로가 더 구체적인 티어가 우선 적용)")
            }
            ResolvedLanguage::En => {
                format!("{name} roots (more specific nested paths take precedence)")
            }
            ResolvedLanguage::Ja => {
                format!("{name} 対象パス (より具体的なサブパスのティアが優先)")
            }
        }
    }

    pub fn add_folder_button(&self) -> &'static str {
        self.t("폴더 추가...", "Add Folder...", "フォルダを追加...")
    }

    pub fn empty_roots_hint(&self) -> &'static str {
        self.t(
            "지정된 폴더가 없습니다. '폴더 추가...'로 경로를 추가하세요.",
            "No folders configured. Click 'Add Folder...' to add a path.",
            "フォルダが指定されていません。「フォルダを追加...」で追加してください。",
        )
    }

    pub fn policy_group_title(&self) -> &'static str {
        self.t("수집 및 주기 옵션", "Collection & Schedule Options", "収集・スケジュール設定")
    }

    pub fn realtime_watch_toggle(&self) -> &'static str {
        self.t(
            "실시간 파일 변경 감시 (Linux inotify)",
            "Real-time file watching (Linux inotify)",
            "リアルタイム変更監視 (Linux inotify)",
        )
    }

    pub fn sync_mode_field(&self) -> &'static str {
        self.t("주기적 인덱싱 방식", "Periodic Sync Mode", "定期インデックス方式")
    }

    pub fn interval_field(&self) -> &'static str {
        self.t("주기적 인덱싱 간격", "Periodic Interval", "定期スキャン間隔")
    }

    pub fn tier_fts_toggle(&self) -> &'static str {
        self.t(
            "이 티어에서 텍스트·코드·문서 전문 검색(FTS5) 인덱싱",
            "Enable full-text FTS5 indexing (text/code/PDF/Office/HWPX)",
            "このティアで全文検索(FTS5)を有効にする",
        )
    }

    pub fn tier_live_stats(&self, entries: u64, fts: u64) -> String {
        let e = format_number(entries);
        let f = format_number(fts);
        match self.lang {
            ResolvedLanguage::Ko => format!("현재 항목: {e}개 (FTS {f}개)"),
            ResolvedLanguage::En => format!("Entries: {e} (FTS {f})"),
            ResolvedLanguage::Ja => format!("項目数: {e}件 (FTS {f}件)"),
        }
    }

    pub fn last_scan_label(&self, rel: &str) -> String {
        match self.lang {
            ResolvedLanguage::Ko => format!("마지막 스캔: {rel}"),
            ResolvedLanguage::En => format!("Last scan: {rel}"),
            ResolvedLanguage::Ja => format!("最終スキャン: {rel}"),
        }
    }

    pub fn reindex_tier_now_button(&self, tier: IndexTier) -> String {
        let name = tier_label(tier);
        match self.lang {
            ResolvedLanguage::Ko => format!("{name} 티어 지금 인덱싱"),
            ResolvedLanguage::En => format!("Index {name} Now"),
            ResolvedLanguage::Ja => format!("{name} を今すぐインデックス"),
        }
    }

    pub fn save_apply_all_button(&self) -> &'static str {
        self.t("전체 설정 저장 및 적용", "Save & Apply All", "すべて保存して適用")
    }

    // Exclusions tab
    pub fn exclusions_header(&self) -> &'static str {
        self.t(
            "전역 전문 검색(FTS5) 및 제외 규칙",
            "Global Full-Text (FTS5) & Exclusion Rules",
            "グローバル全文検索(FTS5)と除外ルール",
        )
    }

    pub fn global_fts_toggle(&self) -> &'static str {
        self.t(
            "전역 텍스트·코드·문서(PDF/DOCX/XLSX/PPTX/HWPX) 전문 검색 활성화",
            "Enable global full-text indexing (Code, Text, PDF, DOCX, XLSX, PPTX, HWPX)",
            "グローバル全文検索を有効化 (コード・テキスト・PDF・Office・HWPX)",
        )
    }

    pub fn max_text_size_label(&self) -> &'static str {
        self.t(
            "텍스트·코드 최대 크기 / 추출 상한",
            "Max text/code & extracted cap",
            "テキスト最大サイズ / 抽出上限",
        )
    }

    pub fn max_doc_size_label(&self) -> &'static str {
        self.t(
            "문서(PDF/DOCX/XLSX/HWPX) 최대 크기",
            "Max document size (PDF/Office/HWPX)",
            "文書(PDF/Office/HWPX)最大サイズ",
        )
    }

    pub fn exclude_patterns_label(&self) -> &'static str {
        self.t(
            "전역 제외 패턴 (한 줄에 하나씩 — 디렉터리명 또는 glob 패턴)",
            "Global exclude patterns (one per line — folder name or glob)",
            "グローバル除外パターン (1行に1つ — フォルダ名またはglob)",
        )
    }

    pub fn save_reindex_button(&self) -> &'static str {
        self.t("저장 및 재인덱싱", "Save & Reindex", "保存して再インデックス")
    }

    // MCP tab
    pub fn mcp_header(&self) -> &'static str {
        self.t(
            "MCP (Model Context Protocol) 연결 설정",
            "MCP (Model Context Protocol) Setup",
            "MCP (Model Context Protocol) 連携設定",
        )
    }

    pub fn mcp_description(&self) -> &'static str {
        self.t(
            "아래 JSON을 Antigravity, Codex, Claude Code, Cursor, Claude Desktop 등의 MCP 설정에 붙여넣으면 AI가 Hot/Warm/Cold 인덱스로 파일을 즉시 검색하고 문서를 읽거나 파일 관리자로 이동할 수 있습니다.",
            "Paste this JSON into Antigravity, Codex, Claude Code, Cursor, or Claude Desktop MCP config to let AI search across Hot/Warm/Cold tiers, extract PDF/Office/HWPX text, and open/reveal files instantly.",
            "以下のJSONをAntigravity・Codex・Claude Code・Cursor・Claude Desktop等のMCP設定に貼り付けると、AIが瞬時にファイル検索・本文抽出・フォルダ表示を行えます。",
        )
    }

    pub fn copy_json_button(&self) -> &'static str {
        self.t("설정 JSON 복사", "Copy Config JSON", "設定JSONをコピー")
    }

    pub fn copied_feedback(&self) -> &'static str {
        self.t("클립보드에 복사되었습니다!", "Copied to clipboard!", "クリップボードにコピーしました!")
    }

    pub fn mcp_tools_header(&self) -> &'static str {
        self.t("제공되는 MCP 도구 (9개)", "Available MCP Tools (9)", "提供されるMCPツール (9個)")
    }

    pub fn mcp_tool_desc(&self, name: &str) -> &'static str {
        match name {
            "search_files" => self.t(
                "티어·초성·문서 전문(FTS) 검색",
                "Tiered name & FTS document search",
                "ティア・全文(FTS)検索",
            ),
            "get_document_text" => self.t(
                "PDF/DOCX/XLSX/HWPX 본문 추출",
                "Extract PDF/DOCX/XLSX/HWPX text",
                "PDF/Office/HWPX本文抽出",
            ),
            "recent_changes" => self.t(
                "inotify 실시간 변경 이력",
                "Real-time inotify change log",
                "リアルタイム変更履歴",
            ),
            "open_file" => self.t(
                "기본/지정 앱으로 파일 열기",
                "Open file with default/chosen app",
                "既定/指定アプリで開く",
            ),
            "reveal_in_finder" => self.t(
                "파일 관리자에서 해당 경로 바로가기",
                "Reveal & select file in Files",
                "ファイルマネージャーで表示",
            ),
            "open_in_terminal" => self.t(
                "터미널에서 폴더 열기",
                "Open folder in Terminal",
                "ターミナルで開く",
            ),
            "get_file_info" => self.t(
                "티어·메타데이터·변경 이력",
                "Tier, metadata & change history",
                "ティア・メタデータ・履歴",
            ),
            "index_status" => self.t(
                "Hot/Warm/Cold 스케줄·통계",
                "Hot/Warm/Cold schedules & stats",
                "ティア別スケジュール・統計",
            ),
            "reindex_path" => self.t(
                "특정 경로 또는 티어 즉시 재스캔",
                "Reindex path or specific tier",
                "パス/ティア即時再スキャン",
            ),
            _ => "",
        }
    }

    // General / Shortcut / Language / Daemon tab
    pub fn shortcut_section_header(&self) -> &'static str {
        self.t(
            "글로벌 퀵 런처 단축키 (GNOME / Wayland·X11)",
            "Global Quick Launcher Shortcut (GNOME / Wayland·X11)",
            "グローバル クイックランチャー ショートカット (GNOME)",
        )
    }

    pub fn shortcut_click_hint(&self) -> &'static str {
        self.t(
            "아래 버튼을 누른 뒤 원하는 키 조합(Alt/Ctrl/Super 포함)을 누르면 GNOME 커스텀 단축키(`betterindex-app --toggle`)가 자동 등록됩니다.",
            "Click below and press your desired key combination (with Alt/Ctrl/Super) to register the GNOME shortcut (`betterindex-app --toggle`).",
            "下のボタンをクリックして希望のキー組み合わせ(Alt/Ctrl/Super含む)を押すと、GNOMEショートカットが自動登録されます。",
        )
    }

    pub fn shortcut_recording_prompt(&self) -> &'static str {
        self.t(
            "단축키 입력 대기 중... (Esc 취소)",
            "Press shortcut keys... (Esc to cancel)",
            "キー入力待機中... (Escでキャンセル)",
        )
    }

    pub fn shortcut_change_button(&self) -> &'static str {
        self.t("직접 지정", "Record", "変更")
    }

    pub fn shortcut_reset_button(&self) -> &'static str {
        self.t("기본값 (Alt+Space)", "Reset (Alt+Space)", "既定に戻す (Alt+Space)")
    }

    pub fn shortcut_presets_label(&self) -> &'static str {
        self.t("빠른 프리셋:", "Quick presets:", "プリセット:")
    }

    pub fn shortcut_modifier_required(&self) -> &'static str {
        self.t(
            "Alt, Ctrl, Super 중 하나 이상의 보조 키(또는 F1~F12)를 함께 눌러주세요.",
            "Include at least one modifier key (Alt, Ctrl, Super) or a Function key (F1–F12).",
            "Alt・Ctrl・Super のいずれか(またはF1〜F12)を含めてください。",
        )
    }

    pub fn shortcut_saved(&self, combo: &str) -> String {
        match self.lang {
            ResolvedLanguage::Ko => format!("GNOME 단축키가 {combo} 로 등록되었습니다."),
            ResolvedLanguage::En => format!("GNOME shortcut updated to {combo}."),
            ResolvedLanguage::Ja => format!("GNOME ショートカットを {combo} に設定しました。"),
        }
    }

    pub fn shortcut_non_gnome_hint(&self, combo: &str) -> String {
        match self.lang {
            ResolvedLanguage::Ko => format!(
                "{combo} 저장됨 (GNOME 외부 환경에서는 데스크톱 단축키에 `betterindex-app --toggle`을 연결하세요)"
            ),
            ResolvedLanguage::En => format!(
                "Saved {combo} (outside GNOME, bind `betterindex-app --toggle` in your desktop shortcut settings)"
            ),
            ResolvedLanguage::Ja => format!(
                "{combo} を保存しました (GNOME以外では `betterindex-app --toggle` をデスクトップ設定に登録してください)"
            ),
        }
    }

    pub fn language_section_header(&self) -> &'static str {
        self.t("언어 설정 (Language)", "Language", "言語設定 (Language)")
    }

    pub fn language_picker_label(&self) -> &'static str {
        self.t("표시 언어", "Display Language", "表示言語")
    }

    pub fn daemon_section_header(&self) -> &'static str {
        self.t(
            "백그라운드 데몬 & 자동 실행 (systemd --user)",
            "Background Daemon & Autostart (systemd --user)",
            "バックグラウンドデーモン & 自動起動 (systemd --user)",
        )
    }

    pub fn systemd_toggle(&self) -> &'static str {
        self.t(
            "Ubuntu 로그인 시 백그라운드 인덱서 자동 실행 (systemd --user)",
            "Start background indexer automatically at login (systemd --user)",
            "ログイン時にバックグラウンドインデクサを自動起動 (systemd --user)",
        )
    }

    pub fn desktop_autostart_toggle(&self) -> &'static str {
        self.t(
            "Ubuntu 로그인 시 트레이 & 퀵 런처 앱 자동 실행 (XDG Autostart)",
            "Start tray & quick launcher app at login (XDG Autostart)",
            "ログイン時にトレイ＆ランチャーアプリを自動起動 (XDG Autostart)",
        )
    }

    pub fn daemon_info_box(&self) -> &'static str {
        self.t("현재 데몬 정보", "Current Daemon Status", "デーモン情報")
    }

    pub fn info_status(&self) -> &'static str {
        self.t("상태", "Status", "状態")
    }

    pub fn info_running(&self) -> &'static str {
        self.t("실행 중 (연결됨)", "Running (connected)", "実行中 (接続済み)")
    }

    pub fn info_stopped(&self) -> &'static str {
        self.t("중지됨", "Stopped", "停止中")
    }

    pub fn info_db(&self) -> &'static str {
        self.t("인덱스 DB", "Index DB", "インデックスDB")
    }

    pub fn info_socket(&self) -> &'static str {
        self.t("IPC 소켓", "IPC Socket", "IPCソケット")
    }

    pub fn info_config(&self) -> &'static str {
        self.t("설정 파일", "Config", "設定ファイル")
    }

    pub fn info_totals(&self) -> &'static str {
        self.t("총 항목", "Totals", "合計")
    }

    pub fn info_totals_detail(&self, entries: u64, files: u64, dirs: u64, fts: u64) -> String {
        let e = format_number(entries);
        let f = format_number(files);
        let d = format_number(dirs);
        let t = format_number(fts);
        match self.lang {
            ResolvedLanguage::Ko => format!("{e}개 (파일 {f} / 폴더 {d} / FTS {t})"),
            ResolvedLanguage::En => format!("{e} ({f} files / {d} dirs / {t} FTS)"),
            ResolvedLanguage::Ja => format!("{e}件 (ファイル {f} / フォルダ {d} / FTS {t})"),
        }
    }

    pub fn reindex_all_button(&self) -> &'static str {
        self.t("전체 티어 지금 재인덱싱", "Reindex All Tiers Now", "全ティアを再インデックス")
    }

    pub fn open_data_folder_button(&self) -> &'static str {
        self.t(
            "데이터 폴더 열기",
            "Open Data Folder",
            "データフォルダを開く",
        )
    }

    // Toasts & Messages
    pub fn toast_path_copied(&self) -> &'static str {
        self.t("경로 복사됨", "Path copied", "パスをコピーしました")
    }

    pub fn toast_mcp_copied(&self) -> &'static str {
        self.t(
            "MCP 설정 JSON 복사됨",
            "MCP config JSON copied",
            "MCP設定JSONをコピーしました",
        )
    }

    pub fn toast_file_missing(&self) -> &'static str {
        self.t(
            "파일이 디스크에 존재하지 않습니다",
            "File no longer exists on disk",
            "ファイルがディスク上に存在しません",
        )
    }

    pub fn toast_reindex_all_started(&self) -> &'static str {
        self.t(
            "전체 티어 재인덱싱 시작",
            "Started full tier reindex",
            "全ティアの再インデックスを開始",
        )
    }

    pub fn toast_reindex_tier_started(&self, tier: IndexTier) -> String {
        let name = tier_label(tier);
        match self.lang {
            ResolvedLanguage::Ko => format!("{name} 티어 재인덱싱 시작"),
            ResolvedLanguage::En => format!("Started {name} tier reindex"),
            ResolvedLanguage::Ja => format!("{name} ティアの再インデックスを開始"),
        }
    }

    pub fn save_success_msg(&self) -> &'static str {
        self.t(
            "저장 완료! Hot/Warm/Cold 감시 및 스케줄을 적용했습니다.",
            "Saved! Applied Hot/Warm/Cold watches & schedules.",
            "保存完了! Hot/Warm/Cold設定を適用しました。",
        )
    }

    pub fn save_failed_msg(&self, err: &str) -> String {
        match self.lang {
            ResolvedLanguage::Ko => format!("저장 실패: {err}"),
            ResolvedLanguage::En => format!("Save failed: {err}"),
            ResolvedLanguage::Ja => format!("保存失敗: {err}"),
        }
    }

    // Interval presets & relative time
    pub fn interval_preset_label(&self, secs: u64) -> String {
        match secs {
            0 => self.t("수동 (주기 스캔 끔)", "Manual (no scheduled scan)", "手動 (定期スキャンなし)").to_string(),
            300 => self.t("5분마다", "Every 5 minutes", "5分ごと").to_string(),
            900 => self.t("15분마다", "Every 15 minutes", "15分ごと").to_string(),
            1800 => self.t("30분마다", "Every 30 minutes", "30分ごと").to_string(),
            3600 => self.t("1시간마다", "Every 1 hour", "1時間ごと").to_string(),
            21600 => self.t("6시간마다", "Every 6 hours", "6時間ごと").to_string(),
            43200 => self.t("12시간마다", "Every 12 hours", "12時間ごと").to_string(),
            86400 => self.t("24시간(매일)", "Every 24 hours (Daily)", "24時間 (毎日)").to_string(),
            604800 => self.t("7일(매주)", "Every 7 days (Weekly)", "7日 (毎週)").to_string(),
            other => {
                let short = self.format_interval_short(other);
                match self.lang {
                    ResolvedLanguage::Ko => format!("사용자 지정 ({short})"),
                    ResolvedLanguage::En => format!("Custom ({short})"),
                    ResolvedLanguage::Ja => format!("カスタム ({short})"),
                }
            }
        }
    }

    pub fn format_interval_short(&self, secs: u64) -> String {
        if secs == 0 {
            return self.manual_label().to_string();
        }
        if secs >= 86400 && secs % 86400 == 0 {
            let d = secs / 86400;
            return match self.lang {
                ResolvedLanguage::Ko => format!("{d}일"),
                ResolvedLanguage::En => format!("{d}d"),
                ResolvedLanguage::Ja => format!("{d}日"),
            };
        }
        if secs >= 3600 && secs % 3600 == 0 {
            let h = secs / 3600;
            return match self.lang {
                ResolvedLanguage::Ko => format!("{h}시간"),
                ResolvedLanguage::En => format!("{h}h"),
                ResolvedLanguage::Ja => format!("{h}時間"),
            };
        }
        let m = (secs / 60).max(1);
        match self.lang {
            ResolvedLanguage::Ko => format!("{m}분"),
            ResolvedLanguage::En => format!("{m}m"),
            ResolvedLanguage::Ja => format!("{m}分"),
        }
    }

    pub fn relative_time(&self, ts: i64) -> String {
        let now = Utc::now().timestamp();
        let diff = (now - ts).max(0);
        if diff < 5 {
            return self.t("방금 전", "just now", "たった今").to_string();
        }
        if diff < 60 {
            return match self.lang {
                ResolvedLanguage::Ko => format!("{diff}초 전"),
                ResolvedLanguage::En => format!("{diff}s ago"),
                ResolvedLanguage::Ja => format!("{diff}秒前"),
            };
        }
        if diff < 3600 {
            let m = diff / 60;
            return match self.lang {
                ResolvedLanguage::Ko => format!("{m}분 전"),
                ResolvedLanguage::En => format!("{m}m ago"),
                ResolvedLanguage::Ja => format!("{m}分前"),
            };
        }
        if diff < 86400 {
            let h = diff / 3600;
            return match self.lang {
                ResolvedLanguage::Ko => format!("{h}시간 전"),
                ResolvedLanguage::En => format!("{h}h ago"),
                ResolvedLanguage::Ja => format!("{h}時間前"),
            };
        }
        if diff < 86400 * 30 {
            let d = diff / 86400;
            return match self.lang {
                ResolvedLanguage::Ko => format!("{d}일 전"),
                ResolvedLanguage::En => format!("{d}d ago"),
                ResolvedLanguage::Ja => format!("{d}日前"),
            };
        }
        DateTime::<Utc>::from_timestamp(ts, 0)
            .map(|dt| dt.with_timezone(&Local).format("%Y.%m.%d").to_string())
            .unwrap_or_else(|| ts.to_string())
    }
}

pub const INTERVAL_PRESETS: [u64; 9] = [
    0, 300, 900, 1800, 3600, 21600, 43200, 86400, 604800,
];
