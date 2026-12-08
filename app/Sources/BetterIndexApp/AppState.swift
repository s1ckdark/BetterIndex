import AppKit
import Combine
import Foundation
import SwiftUI

@MainActor
final class AppState: ObservableObject {
    @Published var query: String = ""
    @Published var mode: SearchMode = .all
    @Published var tierFilter: TierFilter = .all
    @Published var hits: [SearchHit] = []
    @Published var recentEvents: [ChangeEvent] = []
    @Published var selectedIndex: Int = 0
    @Published var elapsedMs: Double = 0
    @Published var totalIndexed: UInt64 = 0
    @Published var status: IndexStatus?
    @Published var config: BetterIndexConfig?
    @Published var daemonConnected: Bool = false
    @Published var errorMessage: String?
    @Published var toastMessage: String?
    @Published var previewText: String?
    @Published var shortcut: HotKeyShortcut = .defaultOptionSpace
    @Published var language: AppLanguage = .system
    @Published var launchAgentInstalled: Bool = false
    @Published var focusTrigger: UUID = UUID()

    var l10n: L10n {
        L10n(lang: language.resolved)
    }

    let client = DaemonClient()
    let daemonManager = DaemonManager()
    let hotKeyManager = HotKeyManager()

    private var searchTask: Task<Void, Never>?
    private var previewTask: Task<Void, Never>?
    private var pollTask: Task<Void, Never>?
    private var toastTask: Task<Void, Never>?

    var onDismissLauncher: (() -> Void)?
    var onToggleLauncher: (() -> Void)?

    private static let customHotKeyDefaultsKey = "BetterIndexCustomHotKey"
    private static let legacyHotKeyDefaultsKey = "BetterIndexHotKeyPreset"
    private static let languageDefaultsKey = "BetterIndexLanguage"

    init() {
        if let rawLang = UserDefaults.standard.string(forKey: Self.languageDefaultsKey),
           let savedLang = AppLanguage(rawValue: rawLang) {
            self.language = savedLang
        }

        if let data = UserDefaults.standard.data(forKey: Self.customHotKeyDefaultsKey),
           let decoded = try? JSONDecoder().decode(HotKeyShortcut.self, from: data) {
            self.shortcut = decoded
        } else if let legacy = UserDefaults.standard.string(forKey: Self.legacyHotKeyDefaultsKey) {
            switch legacy {
            case "cmd_shift_space": self.shortcut = .cmdShiftSpace
            case "control_space": self.shortcut = .controlSpace
            default: self.shortcut = .defaultOptionSpace
            }
        }
        self.launchAgentInstalled = daemonManager.isLaunchAgentInstalled()
    }

    func bootstrap() {
        _ = registerHotKey(shortcut)

        Task {
            let connected = await daemonManager.ensureDaemonRunning(client: client)
            self.daemonConnected = connected
            if connected {
                await refreshStatus()
                await refreshRecentEvents()
                await loadConfig()
                await performSearchNow()
            } else {
                self.errorMessage = l10n.daemonStartError
            }
            startPolling()
        }
    }

    func setLanguage(_ newLang: AppLanguage) {
        language = newLang
        UserDefaults.standard.set(newLang.rawValue, forKey: Self.languageDefaultsKey)
    }

    func pauseHotKeyForRecording() {
        hotKeyManager.unregister()
    }

    func resumeHotKeyAfterRecording() {
        _ = registerHotKey(shortcut)
    }

    @discardableResult
    func updateShortcut(_ newShortcut: HotKeyShortcut) -> Bool {
        let ok = registerHotKey(newShortcut)
        if ok {
            shortcut = newShortcut
            if let encoded = try? JSONEncoder().encode(newShortcut) {
                UserDefaults.standard.set(encoded, forKey: Self.customHotKeyDefaultsKey)
            }
            return true
        } else {
            // Re-register previous valid shortcut if macOS rejected the new combo
            _ = registerHotKey(shortcut)
            return false
        }
    }

    @discardableResult
    private func registerHotKey(_ sc: HotKeyShortcut) -> Bool {
        hotKeyManager.register(shortcut: sc) { [weak self] in
            Task { @MainActor in
                self?.onToggleLauncher?()
            }
        }
    }

    private func startPolling() {
        pollTask?.cancel()
        pollTask = Task {
            while !Task.isCancelled {
                let intervalNs: UInt64 = (status?.indexing == true) ? 2_000_000_000 : 10_000_000_000
                try? await Task.sleep(nanoseconds: intervalNs)
                await refreshStatus()
                await refreshRecentEvents(limit: 15)
            }
        }
    }

    func onLauncherOpened() {
        focusTrigger = UUID()
        Task {
            if !daemonConnected {
                daemonConnected = await daemonManager.ensureDaemonRunning(client: client)
            }
            await refreshStatus()
            if mode == .recent {
                await refreshRecentEvents(limit: 50)
            } else {
                await performSearchNow()
            }
        }
    }

    func scheduleSearch() {
        searchTask?.cancel()
        if mode == .recent {
            searchTask = Task {
                try? await Task.sleep(nanoseconds: 50_000_000)
                guard !Task.isCancelled else { return }
                await refreshRecentEvents(limit: 80)
            }
            return
        }

        searchTask = Task {
            try? await Task.sleep(nanoseconds: 55_000_000)
            guard !Task.isCancelled else { return }
            await performSearchNow()
        }
    }

    func setMode(_ newMode: SearchMode) {
        mode = newMode
        selectedIndex = 0
        scheduleSearch()
    }

    func setTierFilter(_ filter: TierFilter) {
        tierFilter = filter
        selectedIndex = 0
        scheduleSearch()
    }

    func cycleMode() {
        let all = SearchMode.allCases
        if let idx = all.firstIndex(of: mode) {
            let next = all[(idx + 1) % all.count]
            setMode(next)
        }
    }

    func performSearchNow() async {
        do {
            let resp = try await client.search(query: query, mode: mode, tierFilter: tierFilter, limit: 50)
            self.hits = resp.hits
            self.elapsedMs = resp.elapsedMs
            self.totalIndexed = resp.totalIndexed
            self.daemonConnected = true
            self.errorMessage = nil
            if selectedIndex >= hits.count {
                selectedIndex = max(0, hits.count - 1)
            }
            loadPreviewForSelection()
        } catch {
            self.daemonConnected = false
            self.errorMessage = error.localizedDescription
        }
    }

    func refreshStatus() async {
        do {
            let st = try await client.status()
            self.status = st
            self.totalIndexed = st.totalEntries
            self.daemonConnected = true
            self.errorMessage = nil
        } catch {
            self.daemonConnected = false
        }
    }

    func refreshRecentEvents(limit: Int = 50) async {
        do {
            let events = try await client.recentChanges(limit: limit, tierFilter: tierFilter)
            self.recentEvents = events
            self.daemonConnected = true
            if mode == .recent {
                let count = filteredRecentEvents.count
                if selectedIndex >= count {
                    selectedIndex = max(0, count - 1)
                }
                loadPreviewForSelection()
            }
        } catch {
            // Keep last known events if daemon momentarily busy
        }
    }

    var filteredRecentEvents: [ChangeEvent] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return recentEvents }
        return recentEvents.filter {
            $0.name.lowercased().contains(q) || $0.path.lowercased().contains(q)
        }
    }

    var activeItemCount: Int {
        mode == .recent ? filteredRecentEvents.count : hits.count
    }

    var selectedPath: String? {
        if mode == .recent {
            let items = filteredRecentEvents
            guard selectedIndex >= 0, selectedIndex < items.count else { return nil }
            return items[selectedIndex].path
        } else {
            guard selectedIndex >= 0, selectedIndex < hits.count else { return nil }
            return hits[selectedIndex].path
        }
    }

    var selectedHit: SearchHit? {
        guard mode != .recent, selectedIndex >= 0, selectedIndex < hits.count else { return nil }
        return hits[selectedIndex]
    }

    var selectedEvent: ChangeEvent? {
        guard mode == .recent else { return nil }
        let items = filteredRecentEvents
        guard selectedIndex >= 0, selectedIndex < items.count else { return nil }
        return items[selectedIndex]
    }

    func moveSelection(delta: Int) {
        let count = activeItemCount
        guard count > 0 else { return }
        selectedIndex = (selectedIndex + delta + count) % count
        loadPreviewForSelection()
        if let path = selectedPath {
            QuickLookController.shared.updateIfVisible(path: path)
        }
    }

    func selectRow(_ index: Int) {
        let count = activeItemCount
        guard index >= 0, index < count else { return }
        selectedIndex = index
        loadPreviewForSelection()
    }

    func loadPreviewForSelection() {
        previewTask?.cancel()
        guard let path = selectedPath else {
            previewText = nil
            return
        }

        previewTask = Task {
            let ext = (path as NSString).pathExtension.lowercased()
            let isRichDoc = ["pdf", "docx", "xlsx", "pptx", "hwpx", "odt", "ods", "odp", "rtf"].contains(ext)

            if isRichDoc {
                if let indexedPreview = try? await client.getPreview(path: path, maxChars: 4000),
                   !indexedPreview.isEmpty {
                    guard !Task.isCancelled else { return }
                    self.previewText = indexedPreview
                    return
                }
            }

            let preview = await Task.detached(priority: .utility) { () -> String? in
                var isDir: ObjCBool = false
                guard FileManager.default.fileExists(atPath: path, isDirectory: &isDir),
                      !isDir.boolValue else {
                    return nil
                }
                // Avoid triggering iCloud Drive downloads for cloud-evicted (SF_DATALESS) files
                var st = stat()
                if lstat(path, &st) == 0 && (st.st_flags & UInt32(SF_DATALESS)) != 0 {
                    return "__ICLOUD_STUB__"
                }
                guard let handle = FileHandle(forReadingAtPath: path) else { return nil }
                defer { try? handle.close() }
                let data = try? handle.read(upToCount: 6144)
                guard let data, !data.isEmpty, !data.contains(0) else { return nil }
                return String(data: data, encoding: .utf8)
            }.value

            guard !Task.isCancelled else { return }
            self.previewText = (preview == "__ICLOUD_STUB__") ? self.l10n.iCloudStubPreview : preview
        }
    }

    // MARK: - Native macOS File Actions

    func openPath(_ path: String) {
        let url = URL(fileURLWithPath: path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            showToast(l10n.toastFileMissing)
            return
        }
        NSWorkspace.shared.open(url)
        onDismissLauncher?()
    }

    func openSelected() {
        guard let path = selectedPath else { return }
        openPath(path)
    }

    func revealInFinder(_ path: String) {
        let url = URL(fileURLWithPath: path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            showToast(l10n.toastFileMissing)
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([url])
        onDismissLauncher?()
    }

    func revealSelectedInFinder() {
        guard let path = selectedPath else { return }
        revealInFinder(path)
    }

    func copyPath(_ path: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(path, forType: .string)
        showToast(l10n.toastPathCopied)
    }

    func copySelectedPath() {
        guard let path = selectedPath else { return }
        copyPath(path)
    }

    func openInTerminal(_ path: String) {
        let url = URL(fileURLWithPath: path)
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) else {
            showToast(l10n.toastPathMissing)
            return
        }
        let folder = isDir.boolValue ? url : url.deletingLastPathComponent()
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        proc.arguments = ["-a", "Terminal", folder.path]
        try? proc.run()
        onDismissLauncher?()
    }

    func openSelectedInTerminal() {
        guard let path = selectedPath else { return }
        openInTerminal(path)
    }

    func toggleQuickLookSelected() {
        guard let path = selectedPath else { return }
        QuickLookController.shared.toggle(path: path)
    }

    func triggerReindex(tier: IndexTier? = nil, full: Bool = false) {
        Task {
            do {
                try await client.reindex(tier: tier, full: full)
                if let tier {
                    showToast(l10n.toastReindexTierStarted(tier.label))
                } else {
                    showToast(l10n.toastReindexAllStarted)
                }
                await refreshStatus()
            } catch {
                showToast(l10n.toastReindexFailed(error.localizedDescription))
            }
        }
    }

    func copyMcpConfig() {
        let json = daemonManager.mcpConfigJSON()
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(json, forType: .string)
        showToast(l10n.toastMcpCopied)
    }

    func loadConfig() async {
        if let cfg = try? await client.getConfig() {
            self.config = cfg
        }
    }

    func saveConfig(_ newConfig: BetterIndexConfig) async -> String? {
        do {
            try await client.updateConfig(newConfig)
            self.config = newConfig
            await refreshStatus()
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    func toggleLaunchAgent(_ enabled: Bool) -> String {
        let msg = daemonManager.setLaunchAgent(enabled: enabled)
        launchAgentInstalled = daemonManager.isLaunchAgentInstalled()
        return msg
    }

    func showToast(_ message: String) {
        toastTask?.cancel()
        toastMessage = message
        toastTask = Task {
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            guard !Task.isCancelled else { return }
            toastMessage = nil
        }
    }
}
