import AppKit
import SwiftUI

struct VisualEffectBackground: NSViewRepresentable {
    let material: NSVisualEffectView.Material
    let blendingMode: NSVisualEffectView.BlendingMode

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = material
        view.blendingMode = blendingMode
        view.state = .active
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {
        nsView.material = material
        nsView.blendingMode = blendingMode
    }
}

struct LauncherView: View {
    @ObservedObject var appState: AppState
    @FocusState private var searchFocused: Bool

    private var l10n: L10n { appState.l10n }

    var body: some View {
        ZStack {
            VisualEffectBackground(material: .hudWindow, blendingMode: .behindWindow)

            VStack(spacing: 0) {
                searchHeader
                Divider().opacity(0.4)
                modeBar
                Divider().opacity(0.3)
                resultsBody
                Divider().opacity(0.4)
                footerBar
            }

            if let toast = appState.toastMessage {
                VStack {
                    Spacer()
                    Text(toast)
                        .font(.system(size: 12, weight: .semibold))
                        .padding(.horizontal, 14)
                        .padding(.vertical, 7)
                        .background(.ultraThickMaterial, in: Capsule())
                        .overlay(Capsule().stroke(Color.primary.opacity(0.15), lineWidth: 1))
                        .shadow(radius: 8)
                        .padding(.bottom, 42)
                }
                .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
        }
        .frame(width: 780, height: 520)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .stroke(Color.primary.opacity(0.16), lineWidth: 1)
        )
        .onAppear {
            searchFocused = true
        }
        .onChange(of: appState.focusTrigger) { _, _ in
            searchFocused = true
        }
        .onChange(of: appState.query) { _, _ in
            appState.selectedIndex = 0
            appState.scheduleSearch()
        }
    }

    private var searchHeader: some View {
        HStack(spacing: 12) {
            Image(systemName: appState.mode == .recent ? "clock.arrow.circlepath" : "magnifyingglass")
                .font(.system(size: 20, weight: .medium))
                .foregroundStyle(.secondary)

            TextField(l10n.searchPlaceholder, text: $appState.query)
                .textFieldStyle(.plain)
                .font(.system(size: 20, weight: .regular))
                .focused($searchFocused)

            if !appState.query.isEmpty {
                Button {
                    appState.query = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }

            if appState.mode != .recent && appState.daemonConnected {
                Text(String(format: "%.1f ms", appState.elapsedMs))
                    .font(.system(size: 11, weight: .medium, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.primary.opacity(0.07), in: Capsule())
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    private var modeBar: some View {
        HStack(spacing: 6) {
            ForEach(SearchMode.allCases) { m in
                Button {
                    appState.setMode(m)
                } label: {
                    Text(l10n.searchModeLabel(m))
                        .font(.system(size: 11.5, weight: appState.mode == m ? .semibold : .regular))
                        .padding(.horizontal, 9)
                        .padding(.vertical, 4)
                        .background(
                            appState.mode == m
                                ? Color.accentColor.opacity(0.22)
                                : Color.clear,
                            in: Capsule()
                        )
                        .foregroundStyle(appState.mode == m ? Color.accentColor : Color.secondary)
                }
                .buttonStyle(.plain)
            }

            Divider().frame(height: 14).opacity(0.4).padding(.horizontal, 2)

            ForEach(TierFilter.allCases) { tf in
                let active = appState.tierFilter == tf
                let tint = tf.tier?.tintColor ?? Color.primary
                let title = tf == .all ? l10n.allLabel : tf.label
                Button {
                    appState.setTierFilter(tf)
                } label: {
                    HStack(spacing: 3) {
                        if let t = tf.tier {
                            Image(systemName: t.symbolName)
                                .font(.system(size: 9.5))
                        }
                        Text(title)
                            .font(.system(size: 11, weight: active ? .semibold : .regular))
                    }
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(
                        active ? tint.opacity(0.18) : Color.clear,
                        in: Capsule()
                    )
                    .foregroundStyle(active ? (tf.tier?.tintColor ?? Color.primary) : Color.secondary)
                }
                .buttonStyle(.plain)
            }

            Spacer()

            HStack(spacing: 5) {
                Circle()
                    .fill(statusDotColor)
                    .frame(width: 7, height: 7)
                Text(statusSummaryText)
                    .font(.system(size: 10.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
    }

    private var resultsBody: some View {
        HStack(spacing: 0) {
            Group {
                if !appState.daemonConnected {
                    disconnectedPlaceholder
                } else if appState.mode == .recent {
                    recentChangesList
                } else {
                    searchHitsList
                }
            }
            .frame(width: 455)

            Divider().opacity(0.3)

            inspectorPane
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var searchHitsList: some View {
        Group {
            if appState.hits.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 28))
                        .foregroundStyle(.tertiary)
                    Text(appState.query.isEmpty ? l10n.noRecentFiles : l10n.noSearchResults)
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 2) {
                            ForEach(Array(appState.hits.enumerated()), id: \.element.id) { idx, hit in
                                SearchHitRow(
                                    hit: hit,
                                    isSelected: idx == appState.selectedIndex,
                                    l10n: l10n
                                )
                                .id(idx)
                                .contentShape(Rectangle())
                                .onTapGesture {
                                    appState.selectRow(idx)
                                }
                                .onTapGesture(count: 2) {
                                    appState.openPath(hit.path)
                                }
                            }
                        }
                        .padding(8)
                    }
                    .onChange(of: appState.selectedIndex) { _, newIdx in
                        withAnimation(.easeOut(duration: 0.1)) {
                            proxy.scrollTo(newIdx, anchor: .center)
                        }
                    }
                }
            }
        }
    }

    private var recentChangesList: some View {
        let items = appState.filteredRecentEvents
        return Group {
            if items.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "waveform.path.ecg")
                        .font(.system(size: 28))
                        .foregroundStyle(.tertiary)
                    Text(l10n.noRealtimeEvents)
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(spacing: 2) {
                            ForEach(Array(items.enumerated()), id: \.element.id) { idx, ev in
                                ChangeEventRow(
                                    event: ev,
                                    isSelected: idx == appState.selectedIndex,
                                    l10n: l10n
                                )
                                .id(idx)
                                .contentShape(Rectangle())
                                .onTapGesture {
                                    appState.selectRow(idx)
                                }
                                .onTapGesture(count: 2) {
                                    appState.openPath(ev.path)
                                }
                            }
                        }
                        .padding(8)
                    }
                    .onChange(of: appState.selectedIndex) { _, newIdx in
                        withAnimation(.easeOut(duration: 0.1)) {
                            proxy.scrollTo(newIdx, anchor: .center)
                        }
                    }
                }
            }
        }
    }

    private var inspectorPane: some View {
        Group {
            if let path = appState.selectedPath {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 10) {
                        Image(nsImage: NSWorkspace.shared.icon(forFile: path))
                            .resizable()
                            .frame(width: 40, height: 40)

                        VStack(alignment: .leading, spacing: 2) {
                            Text((path as NSString).lastPathComponent)
                                .font(.system(size: 14, weight: .semibold))
                                .lineLimit(2)
                            Text(shortenedPath((path as NSString).deletingLastPathComponent))
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                        }
                    }

                    HStack(spacing: 6) {
                        ActionPill(title: l10n.actionOpen, icon: "arrow.up.forward.app", primary: true) {
                            appState.openPath(path)
                        }
                        ActionPill(title: l10n.actionFinder, icon: "folder", primary: false) {
                            appState.revealInFinder(path)
                        }
                        ActionPill(title: l10n.actionCopy, icon: "doc.on.doc", primary: false) {
                            appState.copyPath(path)
                        }
                        ActionPill(title: l10n.actionTerminal, icon: "terminal", primary: false) {
                            appState.openInTerminal(path)
                        }
                    }

                    Divider().opacity(0.3)

                    if let hit = appState.selectedHit {
                        VStack(alignment: .leading, spacing: 4) {
                            MetaRow(label: l10n.metaTier, value: hit.tier.label)
                            MetaRow(label: l10n.metaSize, value: hit.formattedSize(in: l10n))
                            MetaRow(label: l10n.metaModified, value: l10n.relativeTime(from: hit.modifiedDate))
                            MetaRow(label: l10n.metaMatch, value: l10n.matchBadge(hit.matchSource))
                            if !hit.ext.isEmpty {
                                MetaRow(label: l10n.metaType, value: ".\(hit.ext)")
                            }
                        }
                    } else if let ev = appState.selectedEvent {
                        VStack(alignment: .leading, spacing: 4) {
                            MetaRow(label: l10n.metaTier, value: ev.tier.label)
                            MetaRow(label: l10n.metaEvent, value: l10n.changeBadge(ev.eventType))
                            MetaRow(label: l10n.metaTime, value: l10n.relativeTime(from: ev.date))
                            if let old = ev.oldPath {
                                MetaRow(label: l10n.metaOldPath, value: shortenedPath(old))
                            }
                        }
                    }

                    if let text = appState.previewText, !text.isEmpty {
                        Divider().opacity(0.3)
                        Text(l10n.previewTitle)
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(.secondary)
                        ScrollView {
                            Text(text)
                                .font(.system(size: 11, design: .monospaced))
                                .foregroundStyle(.primary.opacity(0.85))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .textSelection(.enabled)
                        }
                        .padding(8)
                        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
                    } else {
                        Spacer()
                    }
                }
                .padding(14)
            } else {
                VStack(spacing: 8) {
                    Image(systemName: "sparkles")
                        .font(.system(size: 26))
                        .foregroundStyle(.tertiary)
                    Text(l10n.selectItemHint)
                        .multilineTextAlignment(.center)
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private var disconnectedPlaceholder: some View {
        VStack(spacing: 10) {
            Image(systemName: "bolt.slash.circle")
                .font(.system(size: 30))
                .foregroundStyle(.orange)
            Text(l10n.daemonOfflineTitle)
                .font(.system(size: 13, weight: .semibold))
            if let err = appState.errorMessage {
                Text(err)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 24)
            }
            Button(l10n.daemonReconnectButton) {
                appState.onLauncherOpened()
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var footerBar: some View {
        HStack(spacing: 14) {
            KeyHint(keys: "↵", label: l10n.hintOpen)
            KeyHint(keys: "⌘↵", label: l10n.hintFinder)
            KeyHint(keys: "⌘C", label: l10n.hintCopyPath)
            KeyHint(keys: "⌘T", label: l10n.hintTerminal)
            KeyHint(keys: "⌘Y", label: l10n.hintQuickLook)
            Spacer()
            KeyHint(keys: "Tab", label: l10n.hintSwitchMode)
            KeyHint(keys: "Esc", label: l10n.hintClose)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
    }

    private var statusDotColor: Color {
        if !appState.daemonConnected { return .red }
        if appState.status?.indexing == true { return .blue }
        return .green
    }

    private var statusSummaryText: String {
        guard appState.daemonConnected else { return l10n.daemonOfflineShort }
        if let st = appState.status {
            if st.indexing {
                return l10n.indexingCountSummary(st.currentScanScanned)
            }
            return l10n.indexedActiveSummary(st.totalEntries)
        }
        return l10n.connectedShort
    }

    private func shortenedPath(_ path: String) -> String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        if path.hasPrefix(home) {
            return "~" + path.dropFirst(home.count)
        }
        return path
    }
}

private struct SearchHitRow: View {
    let hit: SearchHit
    let isSelected: Bool
    let l10n: L10n

    var body: some View {
        HStack(spacing: 10) {
            Image(nsImage: NSWorkspace.shared.icon(forFile: hit.path))
                .resizable()
                .frame(width: 26, height: 26)

            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 5) {
                    Text(hit.name)
                        .font(.system(size: 13, weight: .medium))
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    Text(hit.tier.shortBadge)
                        .font(.system(size: 9, weight: .bold, design: .rounded))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(
                            isSelected ? Color.white.opacity(0.24) : hit.tier.tintColor.opacity(0.16),
                            in: Capsule()
                        )
                        .foregroundStyle(isSelected ? Color.white : hit.tier.tintColor)
                    Text(l10n.matchBadge(hit.matchSource))
                        .font(.system(size: 10, weight: .medium))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(
                            isSelected ? Color.white.opacity(0.2) : Color.primary.opacity(0.08),
                            in: Capsule()
                        )
                    Text(l10n.relativeTime(from: hit.modifiedDate))
                        .font(.system(size: 10))
                        .foregroundStyle(isSelected ? .white.opacity(0.85) : .secondary)
                }

                Text(hit.displayParentPath)
                    .font(.system(size: 11))
                    .foregroundStyle(isSelected ? .white.opacity(0.8) : .secondary)
                    .lineLimit(1)

                if let snippet = hit.snippet, !snippet.isEmpty {
                    Text(formattedSnippet(snippet))
                        .font(.system(size: 11))
                        .foregroundStyle(isSelected ? .white.opacity(0.92) : .secondary)
                        .lineLimit(2)
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(isSelected ? Color.accentColor : Color.clear)
        )
        .foregroundStyle(isSelected ? Color.white : Color.primary)
    }

    private func formattedSnippet(_ raw: String) -> AttributedString {
        var result = AttributedString()
        let parts = raw.components(separatedBy: "«")
        for (idx, part) in parts.enumerated() {
            if idx == 0 {
                result.append(AttributedString(part))
            } else {
                let sub = part.components(separatedBy: "»")
                if let highlighted = sub.first {
                    var attr = AttributedString(highlighted)
                    attr.font = .system(size: 11, weight: .bold)
                    result.append(attr)
                }
                if sub.count > 1 {
                    result.append(AttributedString(sub.dropFirst().joined(separator: "»")))
                }
            }
        }
        return result
    }
}

private struct ChangeEventRow: View {
    let event: ChangeEvent
    let isSelected: Bool
    let l10n: L10n

    private var badgeColor: Color {
        switch event.eventType {
        case "created": return .green
        case "modified": return .blue
        case "deleted": return .red
        case "renamed": return .orange
        default: return .gray
        }
    }

    var body: some View {
        HStack(spacing: 10) {
            Text(l10n.changeBadge(event.eventType))
                .font(.system(size: 10, weight: .bold))
                .foregroundStyle(.white)
                .padding(.horizontal, 6)
                .padding(.vertical, 3)
                .background(badgeColor, in: RoundedRectangle(cornerRadius: 5))

            VStack(alignment: .leading, spacing: 2) {
                HStack {
                    Text(event.name)
                        .font(.system(size: 13, weight: .medium))
                        .lineLimit(1)
                    Spacer()
                    Text(l10n.relativeTime(from: event.date))
                        .font(.system(size: 10))
                        .foregroundStyle(isSelected ? .white.opacity(0.85) : .secondary)
                }
                Text(event.displayPath)
                    .font(.system(size: 11))
                    .foregroundStyle(isSelected ? .white.opacity(0.8) : .secondary)
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(isSelected ? Color.accentColor : Color.clear)
        )
        .foregroundStyle(isSelected ? Color.white : Color.primary)
    }
}

private struct ActionPill: View {
    let title: String
    let icon: String
    let primary: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Image(systemName: icon)
                    .font(.system(size: 10, weight: .semibold))
                Text(title)
                    .font(.system(size: 11, weight: .medium))
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(
                primary ? Color.accentColor : Color.primary.opacity(0.08),
                in: RoundedRectangle(cornerRadius: 6)
            )
            .foregroundStyle(primary ? Color.white : Color.primary)
        }
        .buttonStyle(.plain)
    }
}

private struct MetaRow: View {
    let label: String
    let value: String

    var body: some View {
        HStack(alignment: .top) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .frame(width: 58, alignment: .leading)
            Text(value)
                .font(.system(size: 11, weight: .medium))
                .lineLimit(2)
        }
    }
}

private struct KeyHint: View {
    let keys: String
    let label: String

    var body: some View {
        HStack(spacing: 4) {
            Text(keys)
                .font(.system(size: 10, weight: .semibold, design: .monospaced))
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(Color.primary.opacity(0.09), in: RoundedRectangle(cornerRadius: 4))
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }
    }
}
