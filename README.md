# BetterIndex

<img src="linux-app/assets/com.betterindex.app.svg" width="96" height="96" alt="BetterIndex" align="right">

**macOS와 Linux에서 파일 이름, 한글 초성, 문서 본문을 검색하는 로컬 파일 인덱서입니다.**

`보고서.md`는 `ㅂㄱㅅ`으로, 파일 이름이 기억나지 않는 계약서는 본문에 있는 `손해배상`으로 찾을 수 있습니다. 퀵 런처, CLI, MCP 클라이언트가 하나의 Rust 인덱서와 SQLite 색인을 공유합니다.

**[다운로드](https://github.com/s1ckdark/BetterIndex/releases/latest) · [설치](#설치) · [검색과 단축키](#검색과-단축키) · [색인 설정](#색인-설정) · [MCP 연결](#mcp-연결) · [보안과 업데이트](#보안과-업데이트) · [성능 측정](#성능-측정)**

## 설치

### 릴리스 파일로 설치

[GitHub Releases](https://github.com/s1ckdark/BetterIndex/releases/latest)에서 운영체제에 맞는 파일을 받으세요. 기존 사용자는 먼저 [업데이트 절차](#이전-버전에서-업데이트)를 확인하세요.

| 환경 | 파일 | 설치 방법 |
|---|---|---|
| macOS 14 이상 · Apple Silicon / Intel | `BetterIndex-0.1.0-macOS-universal.dmg` | 디스크 이미지를 열고 BetterIndex를 응용 프로그램 폴더로 복사 |
| Debian 계열 Linux · x86-64 | `betterindex_0.1.0_amd64.deb` | 아래 명령으로 패키지 설치 |
| Debian 계열 Linux · ARM64 | `betterindex_0.1.0_arm64.deb` | 아래 명령으로 패키지 설치 |

macOS 앱은 임시 서명되어 있고 Apple 공증을 받지 않아 Gatekeeper가 실행을 차단할 수 있습니다. DMG에서 복사한 경우 CLI는 `/Applications/BetterIndex.app/Contents/MacOS/betterindex`에 있습니다. 아래의 `~/.local/bin` 링크는 소스에서 `make install`을 실행할 때 생성됩니다.

Linux에서는 다운로드한 파일이 있는 디렉터리에서 실행하세요.

```bash
sudo apt install ./betterindex_0.1.0_$(dpkg --print-architecture).deb
systemctl --user enable --now betterindex.service
betterindex-app --background &
```

같은 릴리스의 `SHA256SUMS.txt`와 파일 해시를 비교하려면 macOS에서 `shasum -a 256 *.dmg`, Linux에서 `sha256sum *.deb`를 실행하세요.

### 소스에서 빌드

Rust와 Cargo가 필요합니다. 이 저장소는 Rust 1.92로 빌드와 테스트를 확인했습니다.

```bash
git clone https://github.com/s1ckdark/BetterIndex.git
cd BetterIndex
```

### macOS 14 이상

Swift와 Clang을 사용할 수 있는 Xcode 또는 Command Line Tools가 필요합니다.

```bash
make test
make app
open dist/BetterIndex.app
```

`make app`은 [앱 아이콘](app/Resources/AppIcon.icns), 메뉴 막대 앱, CLI를 하나의 번들로 만들고 로컬 임시 서명(ad hoc)을 적용합니다. 서명에 실패하면 빌드가 중단됩니다. 이 절차에는 Developer ID 서명과 공증이 포함되지 않습니다.

응용 프로그램 폴더에 설치하려면 테스트로 실행한 앱을 종료하고 다음 명령을 실행하세요. **`make install`은 기존 `/Applications/BetterIndex.app`을 교체**하고 `~/.local/bin/betterindex`를 새 번들에 연결합니다.

```bash
make install
~/.local/bin/betterindex install-agent
open /Applications/BetterIndex.app
~/.local/bin/betterindex status
```

`install-agent`는 로그인 시 인덱서를 실행하는 LaunchAgent를 등록합니다. 앱에서 접근해야 하는 폴더에만 macOS 파일 접근 권한을 허용하세요.

### Ubuntu / Linux

GTK 4.10 이상과 libadwaita 1.4 이상이 필요합니다. Ubuntu 24.04 LTS에서 사용할 패키지는 다음과 같습니다.

```bash
sudo apt update
sudo apt install -y build-essential pkg-config libgtk-4-dev libadwaita-1-dev \
  libdbus-1-dev poppler-utils xdg-utils desktop-file-utils
make test
make install
~/.local/bin/betterindex-app --background &
~/.local/bin/betterindex status
```

사용자 설치는 `~/.local/bin`에 두 실행 파일을 복사하고 데스크톱 항목, 아이콘, 자동 시작 항목과 systemd 사용자 서비스를 설정합니다. GNOME에서는 `Alt+Space` 등록을 시도합니다. 다른 데스크톱 환경에서는 원하는 단축키에 `betterindex-app --toggle`을 연결하세요.

<details>
<summary>Debian 패키지 또는 GUI 없는 환경에서 설치</summary>

사용자 설치 대신 `.deb` 패키지를 사용하려면 저장소 루트에서 실행합니다.

```bash
make linux-deb
sudo apt install ./dist/betterindex_0.1.0_$(dpkg --print-architecture).deb
systemctl --user enable --now betterindex.service
betterindex-app --background &
```

CLI와 MCP 서버만 필요하면 Rust 코어만 빌드할 수 있습니다. Linux에서 PDF 본문을 추출하려면 `poppler-utils`도 설치하세요.

```bash
cargo build --release --locked --manifest-path core/Cargo.toml
mkdir -p ~/.local/bin
install -m 0755 core/target/release/betterindex ~/.local/bin/betterindex
~/.local/bin/betterindex install-agent
```

</details>

## 검색과 단축키

기본 단축키는 macOS에서 `⌥Space`, GNOME에서 `Alt+Space`입니다. 검색 결과에서 문서 본문을 미리 보고 파일을 열거나 해당 폴더로 이동할 수 있습니다. 앱 언어는 한국어, 영어, 일본어 또는 시스템 설정을 따르도록 선택할 수 있습니다.

| 동작 | macOS | Linux |
|---|---|---|
| 열기 | Enter | Enter |
| Finder 또는 파일 관리자에서 표시 | ⌘Enter | Ctrl+Enter |
| 경로 복사 | ⌘C | Ctrl+Shift+C 또는 Ctrl+C |
| 터미널 열기 | ⌘T | Ctrl+T |
| Quick Look | ⌘Y | — |
| 검색 모드 전환 / 닫기 | Tab / Esc | Tab / Esc |

### CLI

`~/.local/bin`이 `PATH`에 있으면 다음 예제를 그대로 사용할 수 있습니다. 처음 실행한 뒤에는 `status`에서 색인 진행 상태와 등록 폴더를 확인하세요.

```bash
betterindex status
betterindex search "계획서"
betterindex search "ㅂㄱㅅ" --mode name --tier hot
betterindex search "손해배상" --mode content --ext hwpx --ext pdf
betterindex search "회의록" --limit 10 --json
betterindex recent --minutes 30 --tier hot
betterindex reindex --tier hot
betterindex reindex --tier cold --full
betterindex reveal ~/Documents/report.pdf
betterindex open ~/Documents/report.pdf
```

**본문 검색 지원 형식**은 PDF, Office(`.docx`, `.xlsx`, `.pptx`), 한글 HWPX, OpenDocument(`.odt`, `.ods`, `.odp`), RTF와 일반 텍스트·코드입니다. macOS는 PDFKit, Linux는 `pdftotext`를 사용합니다. 파일명은 유니코드 정규화를 거쳐 macOS의 분해형 한글도 검색할 수 있습니다.

## 색인 설정

설정 파일은 `~/.config/betterindex/config.toml`입니다. 폴더마다 변경 감시, 정기 스캔, 본문 색인 여부를 독립적으로 선택할 수 있습니다. 기본 Warm 범위에는 홈 폴더가 포함되므로 필요한 폴더와 제외 규칙을 확인하세요.

| 등급 | 기본 대상 | 실시간 감시 | 정기 스캔 | 본문 색인 |
|---|---|---|---|---|
| Hot | 존재하는 주요 작업 폴더 | 켜짐 · 200ms | 5분마다 증분 | 켜짐 |
| Warm | 홈 폴더 | 켜짐 · 1초 | 30분마다 증분 | 켜짐 |
| Cold | 직접 등록한 보관 폴더 | 꺼짐 | 24시간마다 전체 | 꺼짐 |

- **폴더가 겹치면** 가장 구체적인 경로가 우선합니다. 예를 들어 `~`가 Warm, `~/Documents`가 Hot, `~/Documents/Archive`가 Cold라면 보관 폴더에는 Cold 정책이 적용됩니다.
- **증분 스캔**은 바뀌지 않은 파일 행을 다시 쓰지 않습니다. 실시간 변경과 스캔이 겹치면 최신 기록을 보호하고, 읽지 못한 폴더의 항목은 다음 정상 스캔까지 보존합니다.
- **경로 비교**에서 `%`와 `_`는 파일명 그대로 처리합니다. 예를 들어 `plans_2026`을 다시 스캔해도 `plansX2026`의 항목을 지우지 않습니다.
- macOS는 FSEvents를 사용하며, iCloud에만 있는 파일은 정기 스캔에서 본문을 내려받지 않습니다. Linux는 inotify를 사용하며 제외 폴더를 감시 대상에서 뺍니다.

## MCP 연결

앱의 **MCP 연동** 화면 또는 저장소 루트에서 `make mcp-config`를 실행해 설정을 확인하세요. 아래에서 설치 방식에 맞게 실행 파일을 정한 뒤 사용하는 클라이언트의 등록 명령만 실행합니다.

```bash
# macOS 앱
BIN=/Applications/BetterIndex.app/Contents/MacOS/betterindex
# Linux 사용자 설치는 BIN="$HOME/.local/bin/betterindex"
# Linux 패키지 설치는 BIN=/usr/bin/betterindex

# Codex CLI
codex mcp add betterindex -- "$BIN" mcp

# Claude Code
claude mcp add --scope user betterindex -- "$BIN" mcp
```

JSON 설정을 쓰는 클라이언트에서는 `command`에 실행 파일의 절대 경로를 넣습니다. macOS 설치 예시는 다음과 같습니다.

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

Linux 사용자 설치 경로는 `~/.local/bin/betterindex`, 패키지 설치 경로는 `/usr/bin/betterindex`입니다. JSON에서는 `~`를 실제 홈 디렉터리 경로로 바꿔 주세요.

| 도구 | 기능 |
|---|---|
| `search_files` | 파일명·경로·초성·본문 검색과 등급·확장자·수정 시각 필터 |
| `get_document_text` | 색인된 본문을 우선 반환하고 허용된 문서는 필요할 때 직접 추출 |
| `recent_changes` | 최근 생성·수정·이동·삭제 이력 조회 |
| `get_file_info` | 파일 정보, 등급, 색인 상태와 최근 변경 이력 조회 |
| `open_file` | 기본 앱 또는 지정한 앱으로 파일 열기 |
| `reveal_in_finder` | Finder 또는 Linux 파일 관리자에서 항목 표시 |
| `open_in_terminal` | 허용된 폴더에서 터미널 열기 |
| `index_status` | 데몬 상태, 등급별 항목 수와 스캔 일정 조회 |
| `reindex_path` | 허용된 경로, 특정 등급 또는 전체 재색인 요청 |

상태와 변경 이력은 `betterindex://status`, `betterindex://recent-changes` 리소스로도 조회할 수 있습니다.

## 보안과 업데이트

**색인은 로컬 SQLite에 저장됩니다.** MCP 도구가 반환한 경로·검색 결과·문서 본문은 호출한 클라이언트에 전달됩니다. 사용할 클라이언트와 도구 승인 설정을 확인하세요. 특히 Cold에서 본문 색인을 꺼도 허용된 문서는 `get_document_text`로 직접 읽을 수 있습니다. 읽기까지 제한할 폴더는 색인 범위에서 제거하거나 제외 규칙에 추가하세요.

### 민감 경로 보호

사용자가 저장한 `exclude_patterns`와 별개로 아래 이름을 경로 요소 단위로 검사합니다. ASCII 대소문자를 구분하지 않으며 하위 항목에도 적용합니다.

| 종류 | 기본 차단 대상 |
|---|---|
| 환경 파일 | `.env`, `.env.*`, `*.env`. 단, `.env.example`, `.env.sample`, `.env.template`은 강제 제외의 예외입니다. |
| 인증 설정 | `auth.json`, `credentials.json`, `service-account.json`, `application_default_credentials.json`, `.netrc`, `.npmrc`, `.pypirc`, `.git-credentials` |
| 개인 키·인증서 | `id_rsa`, `id_ed25519`, `id_dsa`, `id_ecdsa`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.kdbx`, `*.jks` |
| 자격증명 폴더 | `.ssh`, `.aws`, `.gnupg`, `.kube` |

`.key` 확장자를 쓰는 Keynote 문서도 제외됩니다. 이 규칙은 파일 이름을 기준으로 하므로 예제 파일이나 다른 이름의 복사본에 비밀값을 저장하지 마세요.

MCP와 데몬은 경로를 지정한 요청에 대해 활성 폴더 범위와 제외 규칙을 확인합니다. CLI의 `reindex <경로>`에도 같은 제한이 적용됩니다. 데스크톱 동작은 데몬이 이미 요청을 받은 뒤 오류가 발생해도 로컬에서 다시 실행하지 않습니다.

### 저장 위치와 권한

| 항목 | 위치 |
|---|---|
| macOS 데이터 | `~/Library/Application Support/BetterIndex/` |
| Linux 데이터 | `~/.local/share/BetterIndex/` (기본값) |
| 인덱서 설정 | `~/.config/betterindex/config.toml` |

전용 데이터 폴더는 `0700`, DB와 보조 파일, 로그, PID, 잠금 파일, 설정 파일, 유닉스 소켓은 `0600` 권한으로 보호합니다. 기존 공유 폴더의 권한은 유지합니다. 데몬은 소켓에 연결한 사용자의 ID를 확인하고 종료할 때 자신이 만든 소켓과 PID 파일만 정리합니다.

### 이전 버전에서 업데이트

1. 사용 중인 앱과 BetterIndex MCP 연결을 종료하고, 기존과 같은 설치 방식으로 새 버전을 설치하세요.
2. 인덱서를 다시 시작하세요. macOS에서 LaunchAgent가 등록된 경우 `launchctl kill SIGTERM "gui/$(id -u)/com.betterindex.daemon"`을 실행하면 `KeepAlive`가 새 프로세스를 시작합니다. Linux 사용자 서비스는 `systemctl --user restart betterindex.service`로 다시 시작합니다.
3. 앱을 열고 `betterindex status`에서 데몬 상태를 확인한 뒤 MCP 클라이언트를 다시 연결하세요. 기존 연결을 유지하면 이전 버전의 MCP 서버가 계속 실행될 수 있습니다.

새 버전이 처음으로 DB를 쓰기 모드로 열 때 민감한 파일의 메타데이터, 파일명·본문 검색 행, 관련 변경 이력을 한 번 정리합니다. **원본 파일은 그대로 유지됩니다.** 이 과정은 논리 삭제이므로 DB의 빈 페이지, WAL, 백업이나 스냅샷에 과거 내용이 남을 수 있습니다.

## 성능 측정

Apple Silicon Mac에서 12개 폴더에 파일 24,002개를 두고, 같은 초기 DB의 사본을 사용해 변경 없는 Hot 등급 스캔을 비교했습니다. 각 릴리스 빌드를 한 번씩 예열한 뒤 실행 순서를 번갈아 바꿔 6회씩 측정했습니다.

| 항목 | 증분 스캔 최적화 빌드 | 보안 정책 적용 빌드 |
|---|---:|---:|
| 증분 스캔 중앙값 | 141ms | 142ms |
| 갱신한 파일 행 | 0건 | 0건 |
| 정리한 파일 행 | 0건 | 0건 |

두 빌드의 파일 정보와 파일명·본문 검색 행이 일치했습니다. 이 측정은 민감 파일이 없는 합성 데이터의 반복 스캔을 대상으로 합니다. 초기 색인이나 업데이트 직후의 일회성 정리 시간은 포함하지 않습니다.

## 개발 및 검증

```bash
cargo test --locked --manifest-path core/Cargo.toml
cargo test --release --locked --manifest-path core/Cargo.toml
cargo clippy --locked --manifest-path core/Cargo.toml --all-targets
```

| 구성 요소 | 주요 코드 |
|---|---|
| 경로 정책과 상태 파일 | [security.rs](core/src/security.rs), [private_fs.rs](core/src/private_fs.rs) |
| 색인과 검색 | [indexer.rs](core/src/indexer.rs), [watcher.rs](core/src/watcher.rs), [db.rs](core/src/db.rs), [extract.rs](core/src/extract.rs) |
| 데몬과 클라이언트 통신 | [daemon.rs](core/src/daemon.rs), [ipc.rs](core/src/ipc.rs), [mcp.rs](core/src/mcp.rs) |
| 네이티브 앱 | [macOS SwiftUI](app/Sources/BetterIndexApp), [Linux GTK4](linux-app/src) |
| 회귀 테스트 | [보안](core/tests/security_test.rs), [색인·감시](core/tests/integration_test.rs), [문서 추출](core/tests/document_extraction_test.rs) |

## License

[MIT License](LICENSE)
