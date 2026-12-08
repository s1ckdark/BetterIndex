import AppKit
import SwiftUI

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let appState = AppState()
    var launcherController: LauncherWindowController?

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Menu bar accessory app (no clutter in Dock)
        NSApp.setActivationPolicy(.accessory)
        launcherController = LauncherWindowController(appState: appState)
        appState.bootstrap()
    }

    func applicationWillTerminate(_ notification: Notification) {
        // Keep background daemon running if LaunchAgent is installed; otherwise stop managed child cleanly
        if !appState.launchAgentInstalled {
            appState.daemonManager.stopManagedDaemon()
        }
    }
}

@main
struct BetterIndexApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @Environment(\.openWindow) private var openWindow

    var body: some Scene {
        MenuBarExtra {
            MenuBarView(
                appState: delegate.appState,
                onOpenLauncher: {
                    delegate.launcherController?.show()
                },
                onOpenSettings: {
                    NSApp.activate(ignoringOtherApps: true)
                    openWindow(id: "settings")
                }
            )
        } label: {
            Image(systemName: delegate.appState.status?.indexing == true
                ? "arrow.triangle.2.circlepath"
                : "sparkle.magnifyingglass")
        }
        .menuBarExtraStyle(.window)

        Window(delegate.appState.l10n.settingsWindowTitle, id: "settings") {
            SettingsView(appState: delegate.appState)
        }
        .windowResizability(.contentSize)
    }
}
