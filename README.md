# BetterIndex

**Spotlight-fast macOS file indexer, real-time FSEvents tracker, ELK-style Hot/Warm/Cold tier scheduler, SwiftUI quick launcher, and MCP (Model Context Protocol) server.**

macOS Spotlight처럼 로컬 파일을 초고속 인덱싱하고 실시간 변경 사항을 추적하며, **Rust 백그라운드 인덱서 + SwiftUI 네이티브 퀵 런처 + MCP 서버**를 하나로 통합해 AI 에이전트(Antigravity, Codex, Claude Code, Cursor, Claude Desktop)와 사용자가 밀리초 단위로 파일을 찾고, 문서 본문을 읽고, 바로 열거나 Finder로 이동할 수 있는 macOS 앱입니다.

---

## 주요 기능 (Features)

### 1. ELK 스타일 Hot / Warm / Cold 티어 인덱싱
디렉터리의 사용 빈도에 따라 실시간 감시 여부, 증분/주기 스캔 전략, 전문 검색(FTS5) 여부를 독립적으로 제어합니다.

| 티어 | 기본 용도 | 실시간 감시 (FSEvents) | 주기적 스캔 | 전문 검색 (FTS5) |
| --- | --- | :---: | --- | :---: |
| **Hot** | 핵심 작업 폴더 (`Desktop`, `Documents`, `Downloads`, `Projects` 등) | ON (`200ms`) | 증분 (`incremental`) / 5분 | ON (검색 랭킹 우선) |
| **Warm** | 일반 홈 폴더 (`~`, 하위 Hot/Cold 경로 자동 제외) | ON (`1000ms`, 토글 가능) | 증분 (`incremental`) / 30분 | ON |
| **Cold** | 아카이브·백업·외장 드라이브 (`Pictures`, `Movies`, `/Volumes/...`) | OFF (리소스 부담 0) | 주기 전체 (`periodic_full`) / 24시간 | OFF (메타데이터 전용, 토글 가능) |

- **최장 경로 우선(Longest-Prefix) 라우팅**: `~`를 Warm으로 두고 하위 `~/Documents`를 Hot, `~/Documents/Archive`를 Cold로 설정해도 중복 인덱싱이나 상호 오삭제 없이 정확히 분리됩니다.
- **iCloud 클라우드 전용 파일(`SF_DATALESS`) 보호**: iCloud Drive 스텁 파일을 읽으며 원치 않는 다운로드를 유발하지 않고 메타데이터만 안전하게 인덱싱합니다.

### 2. 초고속 검색 + 문서 텍스트 추출기 (PDF · Office · 한글 HWPX)
- **SQLite WAL + FTS5 + B-tree 범위 인덱스**: 읽기/쓰기 연결 분리 WAL로 인덱싱 중에도 검색 지연 최소화
- **한글 검색 최적화**: macOS 파일시스템의 NFD 유니코드를 NFC로 자동 정규화하고 **한글 초성 검색**(`ㅂㄱㅅ` → `보고서.md`) 지원
- **내장 문서 본문 추출기** (외부 CLI 의존성 없음):
  - **PDF** (`.pdf`): macOS 네이티브 `PDFKit.framework`(CoreGraphics) 직접 링크 — 한글 CIDFont·한글 내보내기 PDF 안정 추출
  - **Microsoft Office**: `.docx` (본문·머리글/바닥글·각주), `.xlsx` (시트명·공유 문자열·셀 값), `.pptx` (슬라이드·발표자 노트)
  - **한글 HWPX** (`.hwpx`): KS X 6101 OWPML `Contents/section*.xml` 본문·표 추출
  - **기타**: `.odt`, `.ods`, `.odp`, `.rtf` 및 주요 코드·마크다운·텍스트·설정 파일

### 3. SwiftUI 네이티브 메뉴바 & Spotlight 스타일 퀵 런처
- **커스텀 글로벌 단축키 직접 지정**: 기본 `⌥Space`, 설정 창에서 원하는 키 조합(`⌘`/`⌥`/`⌃` 또는 `F1`~`F12`)을 직접 녹화해 즉시 변경 (Carbon HotKey — 손쉬운 사용 권한 불필요)
- **실시간 다국어 지원**: **시스템 자동 / 한국어 / English / 日本語** 앱 재시작 없이 즉시 전환
- **한글 IME 안전 키보드 내비게이션**:
  - `↵` 파일 열기 · `⌘↵` Finder에서 해당 경로 바로가기 · `⌘C` 경로 복사 · `⌘T` 터미널 열기 · `⌘Y` Quick Look 미리보기 · `Tab` 모드 전환(전체 / 파일명 / 내용 / 최근 변경) · `Esc` 닫기
- **실시간 문서 미리보기**: 퀵 런처에서 PDF/DOCX/XLSX/PPTX/HWPX 선택 시 우측 패널에 추출 본문 즉시 표시

### 4. 내장 MCP 서버 (`betterindex mcp`)
단일 백그라운드 데몬(`betterindex.sock`)을 모든 AI 클라이언트가 공유하므로 여러 MCP 클라이언트를 동시에 연결해도 중복 인덱싱이 발생하지 않습니다.

| MCP Tool | 설명 |
| --- | --- |
| `search_files` | 파일명·경로·한글 초성·문서/코드 전문(FTS5) 검색 (`tiers`, 확장자, 경로, 수정시간 필터 지원) |
| `get_document_text` | PDF·DOCX·XLSX·PPTX·HWPX·ODF·RTF·텍스트 본문 추출 (FTS 인덱스 캐시 우선, Cold 티어도 온디맨드 추출) |
| `recent_changes` | macOS FSEvents 실시간 파일 생성/수정/이동/삭제 이력 조회 (`tiers`, `since_minutes` 필터 지원) |
| `get_file_info` | 특정 파일의 티어(hot/warm/cold), 메타데이터, 인덱싱 상태, 최근 변경 이력 조회 |
| `open_file` | macOS 기본 앱 또는 지정 앱(`Cursor`, `Visual Studio Code`, `Preview` 등)으로 파일 바로 열기 |
| `reveal_in_finder` | Finder를 열고 해당 파일/폴더 위치로 바로 이동 및 선택 (`open -R`) |
| `open_in_terminal` | 해당 폴더(또는 파일의 상위 폴더)에서 Terminal.app 열기 |
| `index_status` | 데몬 실행 여부 및 Hot/Warm/Cold 티어별 항목 수·스케줄·다음 스캔 시각 확인 |
| `reindex_path` | 특정 폴더, 특정 티어(`hot`/`warm`/`cold`), 또는 전체 티어 즉시 증분/전체 재인덱싱 |

---

## 실측 벤치마크 (Apple Silicon macOS, 실제 파일 83,395개 기준)

| 측정 항목 | 결과 | 비고 |
| --- | ---: | --- |
| 초기 전체 인덱싱 (83,395개 항목) | **3.92초** | **21,267 entries/sec** (Hot 376ms · Warm 79,834개 2.79s · Cold 128ms) |
| 증분 재인덱싱 (Hot 2,837개 / Warm 79,834개) | **64 ms / 856 ms** | `mtime`/`size` 비교로 미변경 파일·문서 재파싱 스킵 |
| 파일명 검색 (`~/Documents` 79,834개 대상) | **0.74 ms ~ 2.06 ms** | macOS `mdfind` 대비 **61~75배**, `find` 대비 **1,233~3,862배** 빠름 |
| MCP `search_files` (stdio 영속 파이프 P50) | **0.46 ms ~ 0.64 ms** | 파일명 0.64 ms / FTS5 전문 0.46 ms |
| MCP `get_document_text` (PDF/DOCX/XLSX/PPTX) | **0.11 ms ~ 0.25 ms** | 인덱스 캐시 기준 |
| 실시간 FSEvents 반영 지연 (Hot `debounce=200ms`) | **~226 ms** | 디바운스 제외 실질 처리 **~26 ms** (Cold 티어는 실시간 이벤트 0건 무시) |

---

## 아키텍처 (Architecture)

```text
BetterIndex/
├── core/                         # Rust 코어 단일 바이너리 (betterindex)
│   ├── build.rs                  # macOS PDFKit.framework 네이티브 브리지 빌드
│   ├── native/pdf_extract.m      # Objective-C ARC PDFKit 텍스트 추출기
│   ├── src/
│   │   ├── config.rs             # Hot/Warm/Cold 티어 설정 & Longest-Prefix TierRouter
│   │   ├── db.rs                 # SQLite WAL + FTS5 (trigram 파일명 + unicode61 본문) + B-tree 범위 스캔
│   │   ├── extract.rs            # PDF / DOCX / XLSX / PPTX / HWPX / ODF / RTF 텍스트 추출기
│   │   ├── indexer.rs            # 병렬 스캐너 + 증분 갱신 + SF_DATALESS 보호 + 고아/삭제 정리
│   │   ├── watcher.rs            # macOS FSEvents 티어별 실시간 감시 + 변경 이력 기록
│   │   ├── daemon.rs             # 단일 인스턴스 락(daemon.lock) + 주기 티어 스케줄러 + UDS IPC
│   │   ├── mcp.rs                # MCP stdio JSON-RPC 2.0 서버 (9개 도구 + 2개 리소스)
│   │   ├── actions.rs            # 안전한 macOS 열기 / Finder 이동 / 터미널 열기
│   │   └── main.rs               # CLI (daemon, mcp, search, recent, status, reindex, open, reveal, ...)
│   └── tests/                    # 티어 라우팅, 실시간 FSEvents, MCP, 문서 추출 통합 테스트
├── app/                          # macOS SwiftUI 네이티브 앱 (BetterIndexApp)
│   └── Sources/BetterIndexApp/
│       ├── BetterIndexApp.swift  # MenuBarExtra + Settings 씬
│       ├── AppState.swift        # 검색·미리보기·언어·커스텀 단축키 상태 관리
│       ├── DaemonClient.swift    # POSIX Unix Domain Socket 직접 통신
│       ├── HotKeyManager.swift   # Carbon 커스텀 글로벌 단축키 등록/해제
│       ├── LauncherPanel.swift   # Spotlight형 플로팅 NSPanel + 한글 IME 안전 키보드 처리
│       ├── LauncherView.swift    # 실시간 검색·티어 필터·문서 미리보기 UI
│       ├── MenuBarView.swift     # 메뉴바 Hot/Warm/Cold 현황 및 최근 변경 피드
│       ├── SettingsView.swift    # 티어 정책·제외 규칙·단축키 레코더·언어셋·MCP 설정 UI
│       └── Localization.swift    # 시스템 자동 / 한국어 / English / 日本語 실시간 로컬라이제이션
├── scripts/build-app.sh          # Release 빌드 → dist/BetterIndex.app 번들링 & 서명
└── Makefile
```

---

## 빠른 시작 (Quick Start)

### 요구 사항
- macOS 14.0+ (Apple Silicon / Intel)
- Rust toolchain (`cargo`), Xcode Command Line Tools (`swift`, `clang`)

### 1. 빌드 및 설치

```bash
git clone https://github.com/s1ckdark/BetterIndex.git
cd BetterIndex

# 테스트 실행
make test

# 릴리스 빌드 & dist/BetterIndex.app 생성
make app

# /Applications/BetterIndex.app 설치 + ~/.local/bin/betterindex 심볼릭 링크 생성
make install

# 로그인 시 백그라운드 인덱서 데몬 자동 실행 등록 (LaunchAgent)
~/.local/bin/betterindex install-agent

# 메뉴바 앱 실행 (기본 단축키: ⌥Space)
open /Applications/BetterIndex.app
```

> **macOS 권한 안내**: `Desktop`, `Documents`, `Downloads` 및 외장 드라이브를 팝업 없이 인덱싱하려면 **시스템 설정 → 개인정보 보호 및 보안 → 전체 디스크 접근 권한**에 `/Applications/BetterIndex.app`을 추가하는 것을 권장합니다.

---

## MCP 클라이언트 연결 방법

### Codex CLI
```bash
codex mcp add betterindex -- /Applications/BetterIndex.app/Contents/MacOS/betterindex mcp
```

### Claude Code
```bash
claude mcp add --scope user betterindex -- /Applications/BetterIndex.app/Contents/MacOS/betterindex mcp
```

### Antigravity (`~/.gemini/config/mcp_config.json`) · Cursor (`~/.cursor/mcp.json`) · Claude Desktop (`claude_desktop_config.json`)
```json
{
  "mcpServers": {
    "betterindex": {
      "command": "/Applications/BetterIndex.app/Contents/MacOS/betterindex",
      "args": ["mcp"]
    }
  }
}
```

또는 `make mcp-config` 실행 / 앱 메뉴바에서 **MCP 설정 JSON 복사**를 클릭하면 현재 바이너리 경로가 반영된 JSON을 바로 얻을 수 있습니다.

---

## CLI 사용 예시

```bash
betterindex status
betterindex search "계획서"
betterindex search "ㅂㄱㅅ" --tier hot
betterindex search "손해배상" --mode content --ext hwpx --ext pdf
betterindex recent --minutes 30 --tier hot
betterindex reindex --tier hot
betterindex reindex --tier cold --full
betterindex reveal ~/Documents/report.pdf
betterindex open ~/Documents/report.pdf --app Preview
```

---

## 설정 파일 (`~/.config/betterindex/config.toml`)

```toml
index_content = true
max_content_bytes = 524288       # 일반 텍스트/코드 상한 및 문서당 추출 텍스트 상한 (512 KB)
max_document_bytes = 26214400    # PDF/DOCX/XLSX/PPTX/HWPX 원본 파일 최대 크기 (25 MB)
max_change_events = 50000

[tiers.hot]
enabled = true
roots = ["~/Desktop", "~/Documents", "~/Downloads", "~/Projects"]
realtime_watch = true
sync_mode = "incremental"
interval_secs = 300              # 5분마다 증분 동기화
index_content = true
debounce_ms = 200

[tiers.warm]
enabled = true
roots = ["~"]
realtime_watch = true
sync_mode = "incremental"
interval_secs = 1800             # 30분마다 증분 동기화
index_content = true
debounce_ms = 1000

[tiers.cold]
enabled = true
roots = ["~/Pictures", "~/Movies", "~/Music", "/Volumes/Backup"]
realtime_watch = false           # FSEvents 비활성화
sync_mode = "periodic_full"
interval_secs = 86400            # 24시간마다 주기 스캔
index_content = false            # 메타데이터 전용
debounce_ms = 2000
```

## 데이터 저장 위치 및 보안

- **설정 파일**: `~/.config/betterindex/config.toml`
- **데이터 디렉터리**: `~/Library/Application Support/BetterIndex/` (`index.db`, `betterindex.sock`, `daemon.lock`, `daemon.log`)
- **로컬 전용 보안**: 모든 인덱스 데이터는 로컬 SQLite에만 저장되며 외부로 전송되지 않습니다. Unix Domain Socket은 소유자 전용(`0600`) 권한으로 생성되고, `daemon.lock` OS 파일 락으로 단일 데몬 실행을 보장합니다.

## License

MIT License — see [LICENSE](LICENSE).
