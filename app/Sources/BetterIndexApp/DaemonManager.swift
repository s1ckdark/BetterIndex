import Foundation

@MainActor
final class DaemonManager {
    private var managedProcess: Process?

    /// Locate the `betterindex` Rust CLI/daemon binary across bundle, repo, and PATH locations.
    func locateBinary() -> URL? {
        let fm = FileManager.default
        var candidates: [URL] = []

        // 1. Inside .app bundle (Contents/MacOS/betterindex or Contents/Resources/betterindex)
        if let bundleExec = Bundle.main.executableURL {
            candidates.append(bundleExec.deletingLastPathComponent().appendingPathComponent("betterindex"))
        }
        if let resURL = Bundle.main.resourceURL {
            candidates.append(resURL.appendingPathComponent("betterindex"))
        }

        // 2. Relative to SwiftPM build directory (development workflow)
        if let execURL = Bundle.main.executableURL {
            var dir = execURL.deletingLastPathComponent()
            for _ in 0..<6 {
                candidates.append(dir.appendingPathComponent("core/target/release/betterindex"))
                candidates.append(dir.appendingPathComponent("core/target/debug/betterindex"))
                dir = dir.deletingLastPathComponent()
            }
        }

        // 3. Standard user/homebrew install locations
        let home = fm.homeDirectoryForCurrentUser
        candidates.append(home.appendingPathComponent(".local/bin/betterindex"))
        candidates.append(URL(fileURLWithPath: "/usr/local/bin/betterindex"))
        candidates.append(URL(fileURLWithPath: "/opt/homebrew/bin/betterindex"))

        return candidates.first { fm.isExecutableFile(atPath: $0.path) }
    }

    func ensureDaemonRunning(client: DaemonClient) async -> Bool {
        if await client.ping() {
            return true
        }
        guard startManagedDaemon() else {
            return false
        }
        // Wait up to 4 seconds for the Unix socket to come online
        for _ in 0..<20 {
            try? await Task.sleep(nanoseconds: 200_000_000)
            if await client.ping() {
                return true
            }
        }
        return false
    }

    @discardableResult
    func startManagedDaemon() -> Bool {
        if let proc = managedProcess, proc.isRunning {
            return true
        }
        guard let bin = locateBinary() else {
            return false
        }

        let proc = Process()
        proc.executableURL = bin
        proc.arguments = ["daemon"]

        let logDir = FileManager.default
            .urls(for: .applicationSupportDirectory, in: .userDomainMask)
            .first!
            .appendingPathComponent("BetterIndex")
        try? FileManager.default.createDirectory(at: logDir, withIntermediateDirectories: true)
        let logFile = logDir.appendingPathComponent("daemon.log")
        if !FileManager.default.fileExists(atPath: logFile.path) {
            FileManager.default.createFile(atPath: logFile.path, contents: nil)
        }
        if let handle = try? FileHandle(forWritingTo: logFile) {
            handle.seekToEndOfFile()
            proc.standardOutput = handle
            proc.standardError = handle
        }

        do {
            try proc.run()
            managedProcess = proc
            return true
        } catch {
            return false
        }
    }

    func stopManagedDaemon() {
        if let proc = managedProcess, proc.isRunning {
            proc.terminate()
        }
        managedProcess = nil
    }

    func isLaunchAgentInstalled() -> Bool {
        let plist = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/LaunchAgents/com.betterindex.daemon.plist")
        return FileManager.default.fileExists(atPath: plist.path)
    }

    func setLaunchAgent(enabled: Bool) -> String {
        guard let bin = locateBinary() else {
            return "betterindex 바이너리를 찾을 수 없습니다."
        }
        let proc = Process()
        proc.executableURL = bin
        proc.arguments = [enabled ? "install-agent" : "uninstall-agent"]
        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = pipe
        do {
            try proc.run()
            proc.waitUntilExit()
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            return String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "완료"
        } catch {
            return "실패: \(error.localizedDescription)"
        }
    }

    func mcpConfigJSON() -> String {
        let binPath = locateBinary()?.path ?? "/Applications/BetterIndex.app/Contents/MacOS/betterindex"
        return """
        {
          "mcpServers": {
            "betterindex": {
              "command": "\(binPath)",
              "args": ["mcp"]
            }
          }
        }
        """
    }
}
