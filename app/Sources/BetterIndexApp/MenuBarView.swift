import AppKit
import SwiftUI

struct MenuBarView: View {
    @ObservedObject var appState: AppState
    let onOpenLauncher: () -> Void
    let onOpenSettings: () -> Void

    private var l10n: L10n { appState.l10n }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Image(systemName: "sparkle.magnifyingglass")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                VStack(alignment: .leading, spacing: 1) {
                    Text("BetterIndex")
                        .font(.system(size: 13, weight: .bold))
                    Text(statusLine)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Circle()
                    .fill(statusColor)
                    .frame(width: 8, height: 8)
            }

            Button {
                appState.setTierFilter(.all)
                onOpenLauncher()
            } label: {
                HStack {
                    Image(systemName: "magnifyingglass")
                    Text(l10n.menuQuickSearch)
                        .font(.system(size: 12, weight: .semibold))
                    Spacer()
                    Text(appState.shortcut.displayString)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .background(Color.accentColor.opacity(0.14), in: RoundedRectangle(cornerRadius: 8))
            }
            .buttonStyle(.plain)

            if let st = appState.status, !st.tiers.isEmpty {
                HStack(spacing: 6) {
                    ForEach(st.tiers) { tierSt in
                        TierTile(status: tierSt, l10n: l10n) {
                            let tf = TierFilter(rawValue: tierSt.tier.rawValue) ?? .all
                            appState.setTierFilter(tf)
                            appState.setMode(.all)
                            onOpenLauncher()
                        } onReindex: {
                            appState.triggerReindex(tier: tierSt.tier)
                        }
                    }
                }
                HStack {
                    Text(l10n.menuTotalsLine(entries: st.totalEntries, fts: st.contentIndexedFiles))
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text("DB \(st.formattedDbSize)")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }

            Divider()

            HStack {
                Text(l10n.menuRecentChanges)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Button(l10n.menuViewAll) {
                    appState.setTierFilter(.all)
                    appState.setMode(.recent)
                    onOpenLauncher()
                }
                .buttonStyle(.plain)
                .font(.system(size: 11))
                .foregroundStyle(Color.accentColor)
            }

            if appState.recentEvents.isEmpty {
                Text(l10n.menuNoRecent)
                    .font(.system(size: 11))
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 4)
            } else {
                VStack(spacing: 4) {
                    ForEach(appState.recentEvents.prefix(5)) { ev in
                        HStack(spacing: 6) {
                            Text(l10n.changeBadge(ev.eventType))
                                .font(.system(size: 9, weight: .bold))
                                .padding(.horizontal, 5)
                                .padding(.vertical, 1)
                                .background(eventColor(ev.eventType).opacity(0.18), in: Capsule())
                                .foregroundStyle(eventColor(ev.eventType))

                            Text(ev.name)
                                .font(.system(size: 11, weight: .medium))
                                .lineLimit(1)
                            Spacer()
                            Text(ev.tier.shortBadge)
                                .font(.system(size: 8.5, weight: .bold))
                                .foregroundStyle(ev.tier.tintColor)
                            Text(l10n.relativeTime(from: ev.date))
                                .font(.system(size: 10))
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 3)
                        .padding(.horizontal, 6)
                        .contentShape(Rectangle())
                        .onTapGesture {
                            appState.revealInFinder(ev.path)
                        }
                        .help(l10n.menuRevealTooltip(ev.path))
                    }
                }
            }

            Divider()

            VStack(spacing: 2) {
                MenuActionRow(icon: "arrow.clockwise", title: l10n.menuReindexAll) {
                    appState.triggerReindex()
                }
                MenuActionRow(icon: "doc.on.clipboard", title: l10n.menuCopyMcp) {
                    appState.copyMcpConfig()
                }
                MenuActionRow(icon: "slider.horizontal.3", title: l10n.menuOpenSettings) {
                    onOpenSettings()
                }
                Divider().padding(.vertical, 4)
                MenuActionRow(icon: "power", title: l10n.menuQuit) {
                    NSApp.terminate(nil)
                }
            }

            if let toast = appState.toastMessage {
                Text(toast)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(Color.accentColor)
                    .frame(maxWidth: .infinity, alignment: .center)
            }
        }
        .padding(12)
        .frame(width: 342)
        .onAppear {
            Task {
                await appState.refreshStatus()
                await appState.refreshRecentEvents(limit: 10)
            }
        }
    }

    private var statusColor: Color {
        if !appState.daemonConnected { return .red }
        if appState.status?.indexing == true { return .blue }
        return .green
    }

    private var statusLine: String {
        guard appState.daemonConnected else { return l10n.menuDaemonDisconnected }
        if let st = appState.status, st.indexing {
            return l10n.menuIndexingProgress(st.currentScanScanned)
        }
        return l10n.menuSchedulerActive
    }

    private func eventColor(_ kind: String) -> Color {
        switch kind {
        case "created": return .green
        case "modified": return .blue
        case "deleted": return .red
        case "renamed": return .orange
        default: return .secondary
        }
    }
}

private struct TierTile: View {
    let status: TierStatus
    let l10n: L10n
    let onSelect: () -> Void
    let onReindex: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
                Image(systemName: status.tier.symbolName)
                    .font(.system(size: 10))
                    .foregroundStyle(status.enabled ? status.tier.tintColor : .secondary)
                Text(status.tier.label)
                    .font(.system(size: 11, weight: .bold))
                Spacer()
                Button(action: onReindex) {
                    Image(systemName: status.indexing ? "arrow.triangle.2.circlepath" : "arrow.clockwise")
                        .font(.system(size: 9.5))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .help(l10n.menuReindexTierTooltip(status.tier.label))
            }

            Text(status.enabled ? status.entriesCount.formatted() : l10n.disabledLabel)
                .font(.system(size: 12.5, weight: .semibold, design: .rounded))
                .foregroundStyle(status.enabled ? .primary : .tertiary)

            Text(status.enabled ? status.scheduleBadge(in: l10n) : l10n.offLabel)
                .font(.system(size: 9))
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 7)
        .padding(.vertical, 6)
        .background(
            status.tier.tintColor.opacity(status.enabled ? 0.09 : 0.03),
            in: RoundedRectangle(cornerRadius: 8)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 8)
                .stroke(status.tier.tintColor.opacity(status.enabled ? 0.22 : 0.08), lineWidth: 1)
        )
        .contentShape(Rectangle())
        .onTapGesture(perform: onSelect)
        .help(l10n.menuFilterTierTooltip(status.tier.label))
    }
}

private struct MenuActionRow: View {
    let icon: String
    let title: String
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: icon)
                    .frame(width: 16)
                    .foregroundStyle(.secondary)
                Text(title)
                    .font(.system(size: 12))
                Spacer()
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(
                hovering ? Color.primary.opacity(0.08) : Color.clear,
                in: RoundedRectangle(cornerRadius: 6)
            )
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}
