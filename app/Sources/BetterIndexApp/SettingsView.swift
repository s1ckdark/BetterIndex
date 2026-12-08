import AppKit
import SwiftUI

struct SettingsView: View {
    @ObservedObject var appState: AppState

    @State private var selectedTier: IndexTier = .hot
    @State private var editableTiers: TiersConfig?
    @State private var excludeText: String = ""
    @State private var globalIndexContent: Bool = true
    @State private var maxContentKB: Double = 512
    @State private var maxDocumentMB: Double = 25
    @State private var saveFeedback: String?
    @State private var agentFeedback: String?
    @State private var mcpCopyFeedback: String?
    @State private var shortcutFeedback: String?
    @State private var shortcutFeedbackIsError: Bool = false

    private var l10n: L10n { appState.l10n }

    var body: some View {
        TabView {
            tiersTab
                .tabItem { Label(l10n.tabTiers, systemImage: "flame") }

            exclusionsTab
                .tabItem { Label(l10n.tabExclusions, systemImage: "line.3.horizontal.decrease.circle") }

            mcpTab
                .tabItem { Label(l10n.tabMcp, systemImage: "network") }

            generalAndDaemonTab
                .tabItem { Label(l10n.tabGeneral, systemImage: "keyboard") }
        }
        .padding(16)
        .frame(width: 670, height: 575)
        .onAppear {
            Task {
                await appState.loadConfig()
                await appState.refreshStatus()
                syncFromAppState()
            }
        }
    }

    private func syncFromAppState() {
        guard let cfg = appState.config else { return }
        editableTiers = cfg.tiers
        excludeText = cfg.excludePatterns.joined(separator: "\n")
        globalIndexContent = cfg.indexContent
        maxContentKB = Double(cfg.maxContentBytes / 1024)
        maxDocumentMB = Double((cfg.maxDocumentBytes ?? 26_214_400) / (1024 * 1024))
    }

    private var tiersTab: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(l10n.tiersHeader)
                    .font(.headline)
                Spacer()
                Picker("", selection: $selectedTier) {
                    ForEach(IndexTier.allCases) { tier in
                        Label(tier.label, systemImage: tier.symbolName).tag(tier)
                    }
                }
                .labelsHidden()
                .pickerStyle(.segmented)
                .frame(width: 260)
            }

            HStack(spacing: 8) {
                Image(systemName: selectedTier.symbolName)
                    .foregroundStyle(selectedTier.tintColor)
                Text(l10n.tierRoleSummary(selectedTier))
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                Spacer()
            }
            .padding(9)
            .background(selectedTier.tintColor.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))

            if let tiers = editableTiers {
                let tierCfg = tiers[selectedTier]

                Toggle(l10n.enableTierToggle(selectedTier.label), isOn: bindingForTier(\.enabled))
                    .font(.system(size: 12.5, weight: .semibold))

                HStack {
                    Text(l10n.tierRootsHeader(selectedTier.label))
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button(l10n.addFolderButton) {
                        pickFolder(for: selectedTier)
                    }
                    .controlSize(.small)
                }

                List {
                    if tierCfg.roots.isEmpty {
                        Text(l10n.emptyRootsHint)
                            .font(.system(size: 11.5))
                            .foregroundStyle(.tertiary)
                    } else {
                        ForEach(tierCfg.roots, id: \.self) { root in
                            HStack {
                                Image(systemName: "folder.fill")
                                    .foregroundStyle(selectedTier.tintColor)
                                Text(root)
                                    .font(.system(size: 12, design: .monospaced))
                                Spacer()
                                Button {
                                    removeRoot(root, from: selectedTier)
                                } label: {
                                    Image(systemName: "minus.circle.fill")
                                        .foregroundStyle(.red.opacity(0.8))
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                .frame(height: 125)
                .clipShape(RoundedRectangle(cornerRadius: 8))

                GroupBox(l10n.policyGroupTitle) {
                    VStack(alignment: .leading, spacing: 9) {
                        Toggle(l10n.realtimeWatchToggle, isOn: bindingForTier(\.realtimeWatch))
                            .font(.system(size: 12))

                        HStack {
                            Text(l10n.syncModeField)
                                .font(.system(size: 12))
                                .frame(width: 145, alignment: .leading)
                            Picker("", selection: bindingForTier(\.syncMode)) {
                                ForEach(SyncMode.allCases) { m in
                                    Text(l10n.syncModeLabel(m)).tag(m)
                                }
                            }
                            .labelsHidden()
                        }

                        HStack {
                            Text(l10n.intervalField)
                                .font(.system(size: 12))
                                .frame(width: 145, alignment: .leading)
                            Picker("", selection: bindingForTier(\.intervalSecs)) {
                                ForEach(IntervalOption.presets) { opt in
                                    Text(l10n.intervalPresetLabel(opt.secs)).tag(opt.secs)
                                }
                                if !IntervalOption.presets.contains(where: { $0.secs == tierCfg.intervalSecs }) {
                                    Text(l10n.intervalPresetLabel(tierCfg.intervalSecs))
                                        .tag(tierCfg.intervalSecs)
                                }
                            }
                            .labelsHidden()
                        }

                        Toggle(l10n.tierFtsToggle, isOn: bindingForTier(\.indexContent))
                            .font(.system(size: 12))
                    }
                    .padding(4)
                }

                if let st = appState.status?.tiers.first(where: { $0.tier == selectedTier }) {
                    HStack(spacing: 14) {
                        Text(l10n.tierLiveStats(entries: st.entriesCount, fts: st.contentIndexedCount))
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                        if let last = st.lastScanAt {
                            Text(l10n.lastScanLabel(l10n.relativeTime(from: Date(timeIntervalSince1970: TimeInterval(last)))))
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                }
            } else {
                ProgressView(l10n.loadingConfig)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }

            HStack {
                Button(l10n.reindexTierNowButton(selectedTier.label)) {
                    appState.triggerReindex(
                        tier: selectedTier,
                        full: editableTiers?[selectedTier].syncMode == .periodicFull
                    )
                }
                if let msg = saveFeedback {
                    Text(msg)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer()
                Button(l10n.saveApplyAllButton) {
                    saveAllSettings()
                }
                .buttonStyle(.borderedProminent)
            }
        }
    }

    private var exclusionsTab: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(l10n.exclusionsHeader)
                .font(.headline)

            Toggle(l10n.globalFtsToggle, isOn: $globalIndexContent)

            if globalIndexContent {
                HStack {
                    Text(l10n.maxTextSizeLabel)
                        .font(.system(size: 12))
                        .frame(width: 230, alignment: .leading)
                    Slider(value: $maxContentKB, in: 64...4096, step: 64)
                    Text("\(Int(maxContentKB)) KB")
                        .font(.system(size: 12, design: .monospaced))
                        .frame(width: 68, alignment: .trailing)
                }
                HStack {
                    Text(l10n.maxDocSizeLabel)
                        .font(.system(size: 12))
                        .frame(width: 230, alignment: .leading)
                    Slider(value: $maxDocumentMB, in: 5...100, step: 5)
                    Text("\(Int(maxDocumentMB)) MB")
                        .font(.system(size: 12, design: .monospaced))
                        .frame(width: 68, alignment: .trailing)
                }
            }

            Text(l10n.excludePatternsLabel)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.secondary)

            TextEditor(text: $excludeText)
                .font(.system(size: 11.5, design: .monospaced))
                .frame(maxHeight: .infinity)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.15)))

            HStack {
                if let msg = saveFeedback {
                    Text(msg)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button(l10n.saveReindexButton) {
                    saveAllSettings()
                }
                .buttonStyle(.borderedProminent)
            }
        }
    }

    private var mcpTab: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(l10n.mcpHeader)
                .font(.headline)

            Text(l10n.mcpDescription)
                .font(.system(size: 12))
                .foregroundStyle(.secondary)

            let snippet = appState.daemonManager.mcpConfigJSON()
            ScrollView {
                Text(snippet)
                    .font(.system(size: 11.5, design: .monospaced))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .textSelection(.enabled)
                    .padding(10)
            }
            .frame(height: 140)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8))

            HStack {
                Button(l10n.copyJsonButton) {
                    appState.copyMcpConfig()
                    mcpCopyFeedback = l10n.copiedFeedback
                }
                .buttonStyle(.borderedProminent)

                if let msg = mcpCopyFeedback {
                    Text(msg)
                        .font(.system(size: 11))
                        .foregroundStyle(.green)
                }
                Spacer()
            }

            Divider()

            Text(l10n.mcpToolsHeader)
                .font(.system(size: 12, weight: .semibold))

            let toolNames = [
                "search_files", "get_document_text", "recent_changes",
                "open_file", "reveal_in_finder", "open_in_terminal",
                "get_file_info", "index_status", "reindex_path"
            ]
            LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], alignment: .leading, spacing: 6) {
                ForEach(toolNames, id: \.self) { name in
                    McpToolChip(name: name, desc: l10n.mcpToolDesc(name))
                }
            }
            Spacer()
        }
    }

    private var generalAndDaemonTab: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                // 1. Custom Global Shortcut Recorder
                VStack(alignment: .leading, spacing: 8) {
                    Text(l10n.shortcutSectionHeader)
                        .font(.headline)

                    Text(l10n.shortcutClickHint)
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)

                    ShortcutRecorderRow(
                        appState: appState,
                        feedback: $shortcutFeedback,
                        isError: $shortcutFeedbackIsError
                    )

                    HStack(spacing: 6) {
                        Text(l10n.shortcutPresetsLabel)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                        ForEach(HotKeyShortcut.quickPresets, id: \.self) { preset in
                            Button(preset.displayString) {
                                applyShortcut(preset)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .tint(appState.shortcut == preset ? .accentColor : .secondary)
                        }
                    }

                    if let msg = shortcutFeedback {
                        Text(msg)
                            .font(.system(size: 11))
                            .foregroundStyle(shortcutFeedbackIsError ? .orange : .green)
                    }
                }

                Divider()

                // 2. Language Selection
                VStack(alignment: .leading, spacing: 8) {
                    Text(l10n.languageSectionHeader)
                        .font(.headline)

                    HStack {
                        Text(l10n.languagePickerLabel)
                            .font(.system(size: 12))
                            .frame(width: 120, alignment: .leading)
                        Picker("", selection: Binding(
                            get: { appState.language },
                            set: { appState.setLanguage($0) }
                        )) {
                            ForEach(AppLanguage.allCases) { lang in
                                Text(lang.displayName(in: l10n)).tag(lang)
                            }
                        }
                        .labelsHidden()
                        .frame(width: 240)
                        Spacer()
                    }
                }

                Divider()

                // 3. Background Daemon & LaunchAgent
                VStack(alignment: .leading, spacing: 10) {
                    Text(l10n.daemonSectionHeader)
                        .font(.headline)

                    Toggle(l10n.launchAgentToggle, isOn: Binding(
                        get: { appState.launchAgentInstalled },
                        set: { enabled in
                            agentFeedback = appState.toggleLaunchAgent(enabled)
                        }
                    ))

                    if let fb = agentFeedback {
                        Text(fb)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                    }

                    if let st = appState.status {
                        GroupBox(l10n.daemonInfoBox) {
                            VStack(alignment: .leading, spacing: 6) {
                                InfoLine(label: l10n.infoStatus, value: st.daemonRunning ? l10n.infoRunning : l10n.infoStopped)
                                InfoLine(label: l10n.infoDb, value: "\(st.dbPath) (\(st.formattedDbSize))")
                                InfoLine(label: l10n.infoSocket, value: st.socketPath)
                                InfoLine(label: l10n.infoConfig, value: st.configPath)
                                InfoLine(
                                    label: l10n.infoTotals,
                                    value: l10n.infoTotalsDetail(
                                        entries: st.totalEntries,
                                        files: st.totalFiles,
                                        dirs: st.totalDirs,
                                        fts: st.contentIndexedFiles
                                    )
                                )
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(4)
                        }

                        HStack {
                            Button(l10n.reindexAllButton) {
                                appState.triggerReindex()
                            }
                            Button(l10n.openDataFolderButton) {
                                let dir = (st.dbPath as NSString).deletingLastPathComponent
                                NSWorkspace.shared.open(URL(fileURLWithPath: dir))
                            }
                        }
                    }
                }
            }
            .padding(.trailing, 4)
        }
    }

    private func applyShortcut(_ sc: HotKeyShortcut) {
        if appState.updateShortcut(sc) {
            shortcutFeedback = l10n.shortcutSaved(sc.displayString)
            shortcutFeedbackIsError = false
        } else {
            shortcutFeedback = l10n.shortcutRegisterFailed
            shortcutFeedbackIsError = true
        }
    }

    private func bindingForTier<Value>(_ keyPath: WritableKeyPath<TierConfig, Value>) -> Binding<Value> {
        Binding(
            get: {
                editableTiers![selectedTier][keyPath: keyPath]
            },
            set: { newValue in
                editableTiers?[selectedTier][keyPath: keyPath] = newValue
            }
        )
    }

    private func pickFolder(for tier: IndexTier) {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = l10n.addToTierPrompt(tier.label)
        if panel.runModal() == .OK, let url = panel.url {
            if editableTiers?[tier].roots.contains(url.path) == false {
                editableTiers?[tier].roots.append(url.path)
            }
        }
    }

    private func removeRoot(_ path: String, from tier: IndexTier) {
        editableTiers?[tier].roots.removeAll { $0 == path }
    }

    private func saveAllSettings() {
        guard var cfg = appState.config, let tiers = editableTiers else { return }
        cfg.tiers = tiers
        cfg.roots = nil
        cfg.excludePatterns = excludeText
            .components(separatedBy: .newlines)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        cfg.indexContent = globalIndexContent
        cfg.maxContentBytes = UInt64(maxContentKB) * 1024
        cfg.maxDocumentBytes = UInt64(maxDocumentMB) * 1024 * 1024

        Task {
            if let err = await appState.saveConfig(cfg) {
                saveFeedback = l10n.saveFailedMsg(err)
            } else {
                saveFeedback = l10n.saveSuccessMsg
            }
        }
    }
}

private struct ShortcutRecorderRow: View {
    @ObservedObject var appState: AppState
    @Binding var feedback: String?
    @Binding var isError: Bool

    @State private var isRecording = false
    @State private var monitor: Any?

    private var l10n: L10n { appState.l10n }

    var body: some View {
        HStack(spacing: 10) {
            Button {
                if isRecording {
                    stopRecording(restoreHotKey: true)
                } else {
                    startRecording()
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: isRecording ? "record.circle.fill" : "keyboard")
                        .foregroundStyle(isRecording ? .red : .accentColor)
                    Text(isRecording ? l10n.shortcutRecordingPrompt : appState.shortcut.displayString)
                        .font(.system(size: 13, weight: .semibold, design: isRecording ? .default : .monospaced))
                        .foregroundStyle(isRecording ? Color.accentColor : Color.primary)
                }
                .frame(minWidth: 230)
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(
                    isRecording ? Color.accentColor.opacity(0.14) : Color.primary.opacity(0.06),
                    in: RoundedRectangle(cornerRadius: 8)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8)
                        .stroke(isRecording ? Color.accentColor : Color.primary.opacity(0.18), lineWidth: isRecording ? 1.5 : 1)
                )
            }
            .buttonStyle(.plain)

            Button(isRecording ? l10n.hintClose : l10n.shortcutChangeButton) {
                if isRecording {
                    stopRecording(restoreHotKey: true)
                } else {
                    startRecording()
                }
            }
            .controlSize(.small)

            Button(l10n.shortcutResetButton) {
                stopRecording(restoreHotKey: false)
                if appState.updateShortcut(.defaultOptionSpace) {
                    feedback = l10n.shortcutSaved(HotKeyShortcut.defaultOptionSpace.displayString)
                    isError = false
                }
            }
            .controlSize(.small)
        }
        .onDisappear {
            stopRecording(restoreHotKey: true)
        }
    }

    private func startRecording() {
        stopRecording(restoreHotKey: false)
        isRecording = true
        feedback = nil
        isError = false
        appState.pauseHotKeyForRecording()

        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            // Escape cancels recording cleanly
            if event.keyCode == 53 && event.modifierFlags.intersection(.deviceIndependentFlagsMask).isEmpty {
                stopRecording(restoreHotKey: true)
                return nil
            }

            guard let captured = HotKeyShortcut(event: event) else {
                feedback = l10n.shortcutModifierRequired
                isError = true
                return nil
            }

            stopRecording(restoreHotKey: false)
            if appState.updateShortcut(captured) {
                feedback = l10n.shortcutSaved(captured.displayString)
                isError = false
            } else {
                feedback = l10n.shortcutRegisterFailed
                isError = true
            }
            return nil
        }
    }

    private func stopRecording(restoreHotKey: Bool) {
        if let m = monitor {
            NSEvent.removeMonitor(m)
            monitor = nil
        }
        if isRecording {
            isRecording = false
            if restoreHotKey {
                appState.resumeHotKeyAfterRecording()
            }
        }
    }
}

private struct McpToolChip: View {
    let name: String
    let desc: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(name)
                .font(.system(size: 11, weight: .semibold, design: .monospaced))
                .foregroundStyle(Color.accentColor)
            Text(desc)
                .font(.system(size: 10.5))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(7)
        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 6))
    }
}

private struct InfoLine: View {
    let label: String
    let value: String

    var body: some View {
        HStack(alignment: .top) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .frame(width: 78, alignment: .leading)
            Text(value)
                .font(.system(size: 11, design: .monospaced))
                .textSelection(.enabled)
        }
    }
}
