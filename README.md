# BetterIndex

**Spotlight-fast macOS & Ubuntu/Linux file indexer, real-time FSEvents/inotify tracker, ELK-style Hot/Warm/Cold tier scheduler, native Quick Launcher (SwiftUI on macOS / GTK4 + libadwaita on Ubuntu), and MCP (Model Context Protocol) server.**

macOS Spotlight처럼 로컬 파일을 초고속 인덱싱하고 실시간 변경 사항을 추적하며, **공용 Rust 백그라운드 인덱서 + OS 네이티브 퀵 런처(macOS SwiftUI / Ubuntu GTK4+libadwaita) + MCP 서버**를 하나로 통합해 AI 에이전트(Antigravity, Codex, Claude Code, Cursor, Claude Desktop)와 사용자가 밀리초 단위로 파일을 찾고, 문서 본문을 읽고, 바로 열거나 파일 관리자(Finder / Nautilus·Files)로 이동할 수 있는 크로스플랫폼 데스크톱 앱입니다.

---

## 주요 기능 (Features)

### 1. ELK 스타일 Hot / Warm / Cold 티어 인덱싱
디렉터리의 사용 빈도에 따라 실시간 감시 여부, 증분/주기 스캔 전략, 전문 검색(FTS5) 여부를 독립적으로 제어합니다.

| 티어 | 기본 용도 | 실시간 감시 (FSEvents / inotify) | 주기적 스캔 | 전문 검색 (FTS5) |
| --- | --- | :---: | --- | :---: |
| **Hot** | 핵심 작업 폴더 (`Desktop`, `Documents`, `Downloads`, `Projects` 등) | ON (`200ms`) | 증분 (`incremental`) / 5분 | ON (검색 랭킹 우선) |
| **Warm** | 일반 홈 폴더 (`~`, 하위 Hot/Cold 경로 자동 제외) | ON (`1000ms`, 토글 가능) | 증분 (`incremental`) / 30분 | ON |
| **Cold** | 아카이브·백업·외장 드라이브 (`Pictures`, `Movies`, `/Volumes/...`, `/mnt/...`) | OFF (리소스 부담 0) | 주기 전체 (`periodic_full`) / 24시간 | OFF (메타데이터 전용, 토글 가능) |

- **최장 경로 우선(Longest-Prefix) 라우팅**: `~`를 Warm으로 두고 하위 `~/Documents`를 Hot, `~/Documents/Archive`를 Cold로 설정해도 중복 인덱싱이나 상호 오삭제 없이 정확히 분리됩니다.
- **Linux `inotify` 제외 경로 최적화**: Linux에서는 `node_modules`, `.git`, `.cache`, `snap` 및 비실시간 Cold 서브트리에 아예 `inotify` watch를 등록하지 않아 `max_user_watches` 소모를 최소화하며, 새로 생성되는 하위 폴더는 자동으로 실시간 watch에 편입됩니다.
- **macOS iCloud 클라우드 전용 파일(`SF_DATALESS`) 보호**: iCloud Drive 스텁 파일을 읽으며 원치 않는 다운로드를 유발하지 않고 메타데이터만 안전하게 인덱싱합니다.

### 2. 초고속 검색 + 문서 텍스트 추출기 (PDF · Office · 한글 HWPX)
- **SQLite WAL + FTS5 + B-tree 범위 인덱스**: 읽기/쓰기 연결 분리 WAL로 인덱싱 중에도 검색 지연 최소화
- **한글 검색 최적화**: macOS NFD 유니코드를 NFC로 자동 정규화하고 **한글 초성 검색**(`ㅂㄱㅅ` → `보고서.md`) 지원
- **내장 문서 본문 추출기**:
  - **PDF** (`.pdf`): macOS 네이티브 `PDFKit.framework` / Ubuntu `poppler-utils`(`pdftotext`, 한글 CIDFont 안정 추출) + 순수 Rust 폴백
  - **Microsoft Office**: `.docx` (본문·머리글/바닥글·각주), `.xlsx` (시트명·공유 문자열·셀 값), `.pptx` (슬라이드·발표자 노트)
  - **한글 HWPX** (`.hwpx`): KS X 6101 OWPML `Contents/section*.xml` 본문·표 추출
  - **기타**: `.odt`, `.ods`, `.odp`, `.rtf` 및 주요 코드·마크다운·텍스트·설정 파일

### 3. OS 네이티브 메뉴바/트레이 & Spotlight 스타일 퀵 런처
- **macOS (`app/` — SwiftUI)**: `MenuBarExtra` + 플로팅 `NSPanel` + Carbon 커스텀 글로벌 단축키(`⌥Space`) + Quick Look(`⌘Y`)
- **Ubuntu/Linux (`linux-app/` — GTK4 + libadwaita)**: StatusNotifierItem/AppIndicator 시스템 트레이 + 플로팅 `AdwWindow` + 단일 인스턴스 `--toggle` IPC(Wayland & X11 완벽 지원) + GNOME `gsettings` 커스텀 단축키 레코더(`Alt+Space`) + `systemd --user` & XDG Autostart
- **실시간 다국어 지원**: **시스템 자동 / 한국어 / English / 日本語** 앱 재시작 없이 즉시 전환
- **한글 IME 안전 키보드 내비게이션**:
  - macOS: `↵` 열기 · `⌘↵` Finder 이동 · `⌘C` 경로 복사 · `⌘T` 터미널 · `⌘Y` Quick Look · `Tab` 모드 전환 · `Esc` 닫기
  - Ubuntu: `↵` 열기 · `Ctrl+↵` 파일 관리자(Nautilus/Dolphin)에서 선택 · `Ctrl+Shift+C`(또는 `Ctrl+C`) 경로 복사 · `Ctrl+T` 터미널 · `Tab` 모드 전환 · `Esc` 닫기
- **실시간 문서 미리보기**: 퀵 런처에서 PDF/DOCX/XLSX/PPTX/HWPX 선택 시 우측 패널에 추출 본문 즉시 표시

### 4. 내장 MCP 서버 (`betterindex mcp`)
단일 백그라운드 데몬(`betterindex.sock`)을 모든 AI 클라이언트가 공유하므로 여러 MCP 클라이언트를 동시에 연결해도 중복 인덱싱이 발생하지 않습니다.

| MCP Tool | 설명 |
| --- | --- |
| `search_files` | 파일명·경로·한글 초성·문서/코드 전문(FTS5) 검색 (`tiers`, 확장자, 경로, 수정시간 필터 지원) |
| `get_document_text` | PDF·DOCX·XLSX·PPTX·HWPX·ODF·RTF·텍스트 본문 추출 (FTS 인덱스 캐시 우선, Cold 티어도 온디맨드 추출) |
| `recent_changes` | FSEvents(macOS) / inotify(Linux) 실시간 파일 생성/수정/이동/삭제 이력 조회 |
| `get_file_info` | 특정 파일의 티어(hot/warm/cold), 메타데이터, 인덱싱 상태, 최근 변경 이력 조회 |
| `open_file` | OS 기본 앱 또는 지정 앱(`Cursor`, `code`, `Preview`, `evince` 등)으로 파일 바로 열기 |
| `reveal_in_finder` | Finder(`open -R`) 또는 Linux 파일 관리자(D-Bus `FileManager1.ShowItems` — Nautilus/Dolphin/Nemo)에서 파일 선택 상태로 열기 |
| `open_in_terminal` | 해당 폴더(또는 파일의 상위 폴더)에서 터미널 열기 (`Terminal.app` / `gnome-terminal`·`ptyxis`·`$TERMINAL`) |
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
├── core/                         # 크로스플랫폼 Rust 코어 단일 바이너리 (betterindex)
│   ├── build.rs                  # macOS 전용 PDFKit.framework 네이티브 브리지 빌드
│   ├── native/pdf_extract.m      # macOS Objective-C ARC PDFKit 텍스트 추출기
│   ├── src/
│   │   ├── config.rs             # Hot/Warm/Cold 티어 설정 & Longest-Prefix TierRouter
│   │   ├── db.rs                 # SQLite WAL + FTS5 (trigram 파일명 + unicode61 본문) + B-tree 범위 스캔
│   │   ├── extract.rs            # PDF (PDFKit / Poppler pdftotext) · DOCX · XLSX · PPTX · HWPX · ODF · RTF
│   │   ├── indexer.rs            # 병렬 스캐너 + 증분 갱신 + SF_DATALESS 보호 + 고아/삭제 정리
│   │   ├── watcher.rs            # macOS FSEvents / Linux 제외-인지 inotify 실시간 감시 + 변경 이력
│   │   ├── daemon.rs             # 단일 인스턴스 락(daemon.lock) + 티어 스케줄러 + UDS IPC + SIGTERM 처리
│   │   ├── mcp.rs                # MCP stdio JSON-RPC 2.0 서버 (9개 도구 + 2개 리소스)
│   │   ├── actions.rs            # macOS open / Linux xdg-open · D-Bus FileManager1 · 터미널 액션
│   │   └── main.rs               # CLI (daemon, mcp, search, recent, status, reindex, install-agent, ...)
│   └── tests/                    # 티어 라우팅, 실시간 감시, MCP, 문서 추출 통합 테스트
├── app/                          # macOS SwiftUI 네이티브 앱 (BetterIndexApp)
├── linux-app/                    # Ubuntu/Linux GTK4 + libadwaita 네이티브 앱 (betterindex-app)
│   ├── assets/                   # .desktop 엔트리 & SVG 아이콘
│   └── src/
│       ├── main.rs               # AdwApplication 단일 인스턴스 (--toggle/--settings/--recent/--background)
│       ├── launcher.rs           # Spotlight형 플로팅 런처 + 실시간 문서 미리보기 + IME 안전 내비게이션
│       ├── settings.rs           # 4탭 설정 UI (티어 · 제외/FTS · MCP · GNOME 단축키/언어/systemd)
│       ├── tray.rs               # StatusNotifierItem / Ubuntu AppIndicator 시스템 트레이
│       ├── shortcut.rs           # GNOME gsettings 커스텀 글로벌 단축키 레코더 (Wayland/X11 지원)
│       ├── ipc_client.rs         # UDS 데몬 통신 + systemd --user / XDG Autostart 관리
│       ├── ui_prefs.rs           # ~/.config/betterindex/ui.toml 저장
│       └── l10n.rs               # 시스템 자동 / 한국어 / English / 日本語 실시간 로컬라이제이션
├── scripts/
│   ├── build-app.sh              # macOS Release 빌드 → dist/BetterIndex.app 번들링 & 서명
│   ├── build-linux.sh            # Ubuntu/Linux Release 빌드 → dist/linux/ 스테이징
│   ├── install-linux.sh          # Ubuntu 로컬 설치 (~/.local/bin, .desktop, systemd, Alt+Space 단축키)
│   └── package-deb.sh            # Ubuntu/Debian .deb 패키지 생성 (dist/betterindex_0.1.0_<arch>.deb)
└── Makefile
```

---

## 빠른 시작 (Quick Start)

### macOS (14.0+, Apple Silicon / Intel)

**요구 사항**: Rust toolchain (`cargo`), Xcode Command Line Tools (`swift`, `clang`)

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

### Ubuntu / Linux (Ubuntu 24.04 LTS+ 권장, GNOME Wayland & X11 지원)

**1. 시스템 의존성 설치**

```bash
sudo apt update
sudo apt install -y \
  build-essential pkg-config \
  libgtk-4-dev libadwaita-1-dev libdbus-1-dev \
  poppler-utils xdg-utils desktop-file-utils
```

*(Rust가 없다면 `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh` 로 설치하세요.)*

**2. 빌드 및 원클릭 설치 (`~/.local/bin`, `systemd --user`, GNOME `Alt+Space` 단축키 자동 등록)**

```bash
git clone https://github.com/s1ckdark/BetterIndex.git
cd BetterIndex

# 테스트 실행 (core + linux-app)
make test

# 릴리스 빌드 및 설치 (바이너리 + .desktop + 아이콘 + systemd --user + Alt+Space)
make install

# 시스템 트레이 백그라운드 실행 (로그인 시 자동 실행됨)
~/.local/bin/betterindex-app --background &
```

**또는 `.deb` 패키지로 빌드 & 설치**

```bash
make linux-deb
sudo apt install ./dist/betterindex_0.1.0_$(dpkg --print-architecture).deb
systemctl --user enable --now betterindex.service
betterindex-app --background &
```

**Ubuntu 참고 사항**
- **Wayland 글로벌 단축키**: Wayland는 보안상 앱의 전역 키 가로채기를 제한하므로, BetterIndex는 GNOME 커스텀 단축키(`Alt+Space` → `betterindex-app --toggle`)를 등록해 단일 인스턴스 D-Bus 신호로 10ms 이내에 런처를 토글합니다. KDE/XFCE/Sway/Hyprland에서는 데스크톱 단축키 설정에 `betterindex-app --toggle`을 연결하면 동일하게 동작합니다.
- **대규모 홈 폴더 `inotify` 한도**: 매우 많은 폴더를 Warm/Hot 실시간 감시할 때 로그에 `inotify watch limit reached`가 보이면 아래 명령으로 한도를 늘릴 수 있습니다:
  ```bash
  echo "fs.inotify.max_user_watches=524288" | sudo tee /etc/sysctl.d/99-betterindex.conf
  sudo sysctl --system
  ```
- **Ubuntu 서버 / WSL2 (헤드리스)**: GUI 없이 코어 CLI·데몬·MCP 서버만 빌드해 사용할 수도 있습니다:
  ```bash
  cd core && cargo build --release
  install -m 0755 target/release/betterindex ~/.local/bin/betterindex
  betterindex install-agent
  ```

---

## MCP 클라이언트 연결 방법

`make mcp-config` 실행 또는 앱(메뉴바 / 트레이 / 설정의 **MCP 연동** 탭)에서 **설정 JSON 복사**를 클릭하면 현재 OS의 바이너리 경로가 반영된 JSON을 바로 얻을 수 있습니다.

### Codex CLI
```bash
# macOS
codex mcp add betterindex -- /Applications/BetterIndex.app/Contents/MacOS/betterindex mcp

# Ubuntu / Linux
codex mcp add betterindex -- "$HOME/.local/bin/betterindex" mcp
```

### Claude Code
```bash
# macOS
claude mcp add --scope user betterindex -- /Applications/BetterIndex.app/Contents/MacOS/betterindex mcp

# Ubuntu / Linux
claude mcp add --scope user betterindex -- "$HOME/.local/bin/betterindex" mcp
```

### Antigravity (`~/.gemini/config/mcp_config.json`) · Cursor (`~/.cursor/mcp.json`) · Claude Desktop
```json
{
  "mcpServers": {
    "betterindex": {
      "command": "/home/<user>/.local/bin/betterindex",
      "args": ["mcp"]
    }
  }
}
```
*(macOS에서는 `"/Applications/BetterIndex.app/Contents/MacOS/betterindex"` 경로 사용)*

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
betterindex open ~/Documents/report.pdf --app code
```

---

## 데이터 저장 위치 및 보안

- **설정 파일**: `~/.config/betterindex/config.toml` (GUI 환경설정: `~/.config/betterindex/ui.toml`)
- **데이터 디렉터리**:
  - macOS: `~/Library/Application Support/BetterIndex/` (`index.db`, `betterindex.sock`, `daemon.lock`, `daemon.log`)
  - Ubuntu/Linux: `~/.local/share/BetterIndex/` (`index.db`, `betterindex.sock`, `daemon.lock`, `daemon.log`)
- **로컬 전용 보안**: 모든 인덱스 데이터는 로컬 SQLite에만 저장되며 외부로 전송되지 않습니다. Unix Domain Socket은 소유자 전용(`0600`) 권한으로 생성되고, `daemon.lock` OS 파일 락으로 단일 데몬 실행을 보장합니다.

## License

MIT License — see [LICENSE](LICENSE).
