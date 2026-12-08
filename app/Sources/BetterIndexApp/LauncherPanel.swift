import AppKit
import SwiftUI

final class FloatingPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

@MainActor
final class LauncherWindowController: NSObject, NSWindowDelegate {
    private var panel: FloatingPanel?
    private var keyMonitor: Any?
    private let appState: AppState

    init(appState: AppState) {
        self.appState = appState
        super.init()
        appState.onDismissLauncher = { [weak self] in
            self?.hide()
        }
        appState.onToggleLauncher = { [weak self] in
            self?.toggle()
        }
    }

    func toggle() {
        if let panel, panel.isVisible {
            hide()
        } else {
            show()
        }
    }

    func show() {
        if panel == nil {
            createPanel()
        }
        guard let panel else { return }

        positionOnActiveScreen(panel)
        NSApp.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
        installKeyMonitor()
        appState.onLauncherOpened()
    }

    func hide() {
        removeKeyMonitor()
        QuickLookController.shared.close()
        panel?.orderOut(nil)
    }

    private func createPanel() {
        let width: CGFloat = 780
        let height: CGFloat = 520

        let p = FloatingPanel(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.nonactivatingPanel, .titled, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        p.titleVisibility = .hidden
        p.titlebarAppearsTransparent = true
        p.standardWindowButton(.closeButton)?.isHidden = true
        p.standardWindowButton(.miniaturizeButton)?.isHidden = true
        p.standardWindowButton(.zoomButton)?.isHidden = true
        p.isOpaque = false
        p.backgroundColor = .clear
        p.hasShadow = true
        p.level = .floating
        p.isMovableByWindowBackground = true
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
        p.delegate = self

        let rootView = LauncherView(appState: appState)
        let hosting = NSHostingView(rootView: rootView)
        hosting.frame = NSRect(x: 0, y: 0, width: width, height: height)
        hosting.wantsLayer = true
        hosting.layer?.cornerRadius = 16
        hosting.layer?.masksToBounds = true

        p.contentView = hosting
        self.panel = p
    }

    private func positionOnActiveScreen(_ panel: NSPanel) {
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) }
            ?? NSScreen.main
            ?? NSScreen.screens.first
        guard let visible = screen?.visibleFrame else { return }

        let size = panel.frame.size
        let x = visible.midX - size.width / 2
        let y = visible.maxY - size.height - max(80, visible.height * 0.14)
        panel.setFrameOrigin(NSPoint(x: x, y: max(visible.minY + 24, y)))
    }

    private func installKeyMonitor() {
        removeKeyMonitor()
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, let panel = self.panel, panel.isVisible, panel.isKeyWindow else {
                return event
            }

            // Respect Korean/CJK IME active composition (marked text) so we don't swallow Enter/Esc mid-syllable
            if let textView = panel.firstResponder as? NSTextView, textView.hasMarkedText() {
                return event
            }

            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)

            switch event.keyCode {
            case 53: // Escape
                if QuickLookController.shared.isVisible {
                    QuickLookController.shared.close()
                } else {
                    self.hide()
                }
                return nil
            case 126: // Up arrow
                self.appState.moveSelection(delta: -1)
                return nil
            case 125: // Down arrow
                self.appState.moveSelection(delta: 1)
                return nil
            case 48: // Tab
                self.appState.cycleMode()
                return nil
            case 36, 76: // Return / Numpad Enter
                if flags.contains(.command) {
                    self.appState.revealSelectedInFinder()
                } else {
                    self.appState.openSelected()
                }
                return nil
            default:
                if flags == .command {
                    switch event.charactersIgnoringModifiers?.lowercased() {
                    case "c":
                        // Only intercept Cmd+C when no text is selected in the search input
                        if let tv = panel.firstResponder as? NSTextView, tv.selectedRange().length > 0 {
                            return event
                        }
                        self.appState.copySelectedPath()
                        return nil
                    case "t":
                        self.appState.openSelectedInTerminal()
                        return nil
                    case "y":
                        self.appState.toggleQuickLookSelected()
                        return nil
                    case "r":
                        self.appState.triggerReindex()
                        return nil
                    default:
                        break
                    }
                }
                return event
            }
        }
    }

    private func removeKeyMonitor() {
        if let monitor = keyMonitor {
            NSEvent.removeMonitor(monitor)
            keyMonitor = nil
        }
    }

    func windowDidResignKey(_ notification: Notification) {
        if !QuickLookController.shared.isVisible {
            hide()
        }
    }
}
