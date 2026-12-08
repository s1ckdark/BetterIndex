import Foundation
import SwiftUI

enum IndexTier: String, Codable, CaseIterable, Identifiable, Hashable, Sendable {
    case hot
    case warm
    case cold

    var id: String { rawValue }

    var label: String {
        switch self {
        case .hot: return "Hot"
        case .warm: return "Warm"
        case .cold: return "Cold"
        }
    }

    var shortBadge: String {
        rawValue.uppercased()
    }

    var symbolName: String {
        switch self {
        case .hot: return "flame.fill"
        case .warm: return "sun.max.fill"
        case .cold: return "snowflake"
        }
    }

    var tintColor: Color {
        switch self {
        case .hot: return .orange
        case .warm: return .blue
        case .cold: return .cyan
        }
    }

    var roleSummary: String {
        switch self {
        case .hot:
            return "자주 수정되는 핵심 작업 폴더 — 실시간 FSEvents + 짧은 주기 증분 인덱싱 + 전문 검색(FTS5)"
        case .warm:
            return "일반 문서·프로젝트 폴더 — 실시간/증분 인덱싱 + 주기적 증분 동기화"
        case .cold:
            return "아카이브·백업·외장 드라이브 — FSEvents 부담 없이 주기적 스캔(기본 메타데이터 중심)"
        }
    }
}

enum TierFilter: String, CaseIterable, Identifiable, Hashable {
    case all
    case hot
    case warm
    case cold

    var id: String { rawValue }

    var label: String {
        switch self {
        case .all: return "전체"
        case .hot: return "Hot"
        case .warm: return "Warm"
        case .cold: return "Cold"
        }
    }

    var tier: IndexTier? {
        switch self {
        case .all: return nil
        case .hot: return .hot
        case .warm: return .warm
        case .cold: return .cold
        }
    }
}

enum SyncMode: String, Codable, CaseIterable, Identifiable, Sendable {
    case incremental
    case periodicFull = "periodic_full"

    var id: String { rawValue }

    var label: String {
        switch self {
        case .incremental: return "증분 인덱싱 (변경분만 갱신)"
        case .periodicFull: return "주기 전체 스캔 (아카이브 재검증)"
        }
    }

    var shortLabel: String {
        switch self {
        case .incremental: return "증분"
        case .periodicFull: return "주기전체"
        }
    }
}

enum SearchMode: String, Codable, CaseIterable, Identifiable, Sendable {
    case all
    case name
    case content
    case recent

    var id: String { rawValue }

    var label: String {
        switch self {
        case .all: return "전체"
        case .name: return "파일명"
        case .content: return "내용(FTS)"
        case .recent: return "최근 변경"
        }
    }

    var rpcMode: String {
        switch self {
        case .all, .recent: return "all"
        case .name: return "name"
        case .content: return "content"
        }
    }
}

struct SearchHit: Codable, Identifiable, Hashable, Sendable {
    let path: String
    let name: String
    let parentPath: String
    let ext: String
    let size: Int64
    let mtime: Int64
    let isDir: Bool
    let tier: IndexTier
    let score: Double
    let matchSource: String
    let snippet: String?

    var id: String { path }

    enum CodingKeys: String, CodingKey {
        case path, name, ext, size, mtime, tier, score, snippet
        case parentPath = "parent_path"
        case isDir = "is_dir"
        case matchSource = "match_source"
    }

    var modifiedDate: Date {
        Date(timeIntervalSince1970: TimeInterval(mtime))
    }

    var displayParentPath: String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        if parentPath.hasPrefix(home) {
            return "~" + parentPath.dropFirst(home.count)
        }
        return parentPath
    }

    func formattedSize(in l10n: L10n) -> String {
        if isDir { return l10n.folderLabel }
        return ByteCountFormatter.string(fromByteCount: size, countStyle: .file)
    }

    var matchBadge: String {
        switch matchSource {
        case "name+content": return "이름+내용"
        case "content": return "내용"
        case "chosung": return "초성"
        case "path": return "경로"
        case "recent": return "최근"
        default: return "이름"
        }
    }
}

struct SearchResponse: Codable, Sendable {
    let hits: [SearchHit]
    let elapsedMs: Double
    let totalIndexed: UInt64

    enum CodingKeys: String, CodingKey {
        case hits
        case elapsedMs = "elapsed_ms"
        case totalIndexed = "total_indexed"
    }
}

struct ChangeEvent: Codable, Identifiable, Hashable, Sendable {
    let id: Int64
    let path: String
    let name: String
    let eventType: String
    let tier: IndexTier
    let timestamp: Int64
    let oldPath: String?
    let size: Int64?
    let isDir: Bool

    enum CodingKeys: String, CodingKey {
        case id, path, name, tier, timestamp, size
        case eventType = "event_type"
        case oldPath = "old_path"
        case isDir = "is_dir"
    }

    var date: Date {
        Date(timeIntervalSince1970: TimeInterval(timestamp))
    }

    var displayPath: String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        if path.hasPrefix(home) {
            return "~" + path.dropFirst(home.count)
        }
        return path
    }

    var badgeLabel: String {
        switch eventType {
        case "created": return "생성"
        case "modified": return "수정"
        case "deleted": return "삭제"
        case "renamed": return "이동"
        default: return eventType
        }
    }
}

struct TierStatus: Codable, Identifiable, Sendable {
    let tier: IndexTier
    let enabled: Bool
    let indexing: Bool
    let realtimeWatch: Bool
    let syncMode: SyncMode
    let intervalSecs: UInt64
    let indexContent: Bool
    let roots: [String]
    let entriesCount: UInt64
    let filesCount: UInt64
    let contentIndexedCount: UInt64
    let lastScanAt: Int64?
    let lastScanDurationMs: UInt64?
    let nextScanAt: Int64?

    var id: String { tier.rawValue }

    enum CodingKeys: String, CodingKey {
        case tier, enabled, indexing, roots
        case realtimeWatch = "realtime_watch"
        case syncMode = "sync_mode"
        case intervalSecs = "interval_secs"
        case indexContent = "index_content"
        case entriesCount = "entries_count"
        case filesCount = "files_count"
        case contentIndexedCount = "content_indexed_count"
        case lastScanAt = "last_scan_at"
        case lastScanDurationMs = "last_scan_duration_ms"
        case nextScanAt = "next_scan_at"
    }

    func scheduleBadge(in l10n: L10n) -> String {
        var parts: [String] = []
        if realtimeWatch {
            parts.append(l10n.realtimeLabel)
        }
        if intervalSecs > 0 {
            parts.append("\(l10n.syncModeShort(syncMode)) \(l10n.formatIntervalShort(intervalSecs))")
        } else if !realtimeWatch {
            parts.append(l10n.manualLabel)
        }
        return parts.joined(separator: "·")
    }
}

struct IndexStatus: Codable, Sendable {
    let daemonRunning: Bool
    let indexing: Bool
    let totalEntries: UInt64
    let totalFiles: UInt64
    let totalDirs: UInt64
    let contentIndexedFiles: UInt64
    let recentChangesCount: UInt64
    let dbSizeBytes: UInt64
    let watchedRoots: [String]
    let tiers: [TierStatus]
    let lastScanCompletedAt: Int64?
    let lastScanDurationMs: UInt64?
    let currentScanScanned: UInt64
    let socketPath: String
    let dbPath: String
    let configPath: String

    enum CodingKeys: String, CodingKey {
        case indexing, tiers
        case daemonRunning = "daemon_running"
        case totalEntries = "total_entries"
        case totalFiles = "total_files"
        case totalDirs = "total_dirs"
        case contentIndexedFiles = "content_indexed_files"
        case recentChangesCount = "recent_changes_count"
        case dbSizeBytes = "db_size_bytes"
        case watchedRoots = "watched_roots"
        case lastScanCompletedAt = "last_scan_completed_at"
        case lastScanDurationMs = "last_scan_duration_ms"
        case currentScanScanned = "current_scan_scanned"
        case socketPath = "socket_path"
        case dbPath = "db_path"
        case configPath = "config_path"
    }

    var formattedDbSize: String {
        ByteCountFormatter.string(fromByteCount: Int64(dbSizeBytes), countStyle: .file)
    }
}

struct TierConfig: Codable, Equatable, Sendable {
    var enabled: Bool
    var roots: [String]
    var realtimeWatch: Bool
    var syncMode: SyncMode
    var intervalSecs: UInt64
    var indexContent: Bool
    var maxContentBytes: UInt64?
    var debounceMs: UInt64

    enum CodingKeys: String, CodingKey {
        case enabled, roots
        case realtimeWatch = "realtime_watch"
        case syncMode = "sync_mode"
        case intervalSecs = "interval_secs"
        case indexContent = "index_content"
        case maxContentBytes = "max_content_bytes"
        case debounceMs = "debounce_ms"
    }
}

struct TiersConfig: Codable, Equatable, Sendable {
    var hot: TierConfig
    var warm: TierConfig
    var cold: TierConfig

    subscript(tier: IndexTier) -> TierConfig {
        get {
            switch tier {
            case .hot: return hot
            case .warm: return warm
            case .cold: return cold
            }
        }
        set {
            switch tier {
            case .hot: hot = newValue
            case .warm: warm = newValue
            case .cold: cold = newValue
            }
        }
    }
}

struct BetterIndexConfig: Codable, Equatable, Sendable {
    var roots: [String]?
    var tiers: TiersConfig
    var excludePatterns: [String]
    var indexContent: Bool
    var maxContentBytes: UInt64
    var maxDocumentBytes: UInt64?
    var maxChangeEvents: Int
    var watcherDebounceMs: UInt64
    var dataDir: String?

    enum CodingKeys: String, CodingKey {
        case roots, tiers
        case excludePatterns = "exclude_patterns"
        case indexContent = "index_content"
        case maxContentBytes = "max_content_bytes"
        case maxDocumentBytes = "max_document_bytes"
        case maxChangeEvents = "max_change_events"
        case watcherDebounceMs = "watcher_debounce_ms"
        case dataDir = "data_dir"
    }
}

struct IntervalOption: Identifiable, Hashable {
    let secs: UInt64
    var id: UInt64 { secs }

    static let presets: [IntervalOption] = [
        IntervalOption(secs: 0),
        IntervalOption(secs: 300),
        IntervalOption(secs: 900),
        IntervalOption(secs: 1800),
        IntervalOption(secs: 3600),
        IntervalOption(secs: 21600),
        IntervalOption(secs: 43200),
        IntervalOption(secs: 86400),
        IntervalOption(secs: 604800)
    ]
}
