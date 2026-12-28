import Darwin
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
        if let handle = Self.openPrivateLog(in: logDir) {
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

    /// Open `daemon.log` for appending as an owner-only file (0600) in an owner-only directory (0700).
    /// Symlinks, files with further hard links and files or directories of other users are neither
    /// written to nor changed; logging is skipped then.
    private static func openPrivateLog(in dir: URL) -> FileHandle? {
        try? FileManager.default.createDirectory(
            at: dir.deletingLastPathComponent(), withIntermediateDirectories: true)
        mkdir(dir.path, 0o700)
        let dirFd = open(dir.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard dirFd >= 0 else { return nil }
        defer { close(dirFd) }
        guard restrictToOwner(dirFd, type: S_IFDIR, mode: 0o700) else { return nil }

        let flags = O_WRONLY | O_APPEND | O_CREAT | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC
        let fd = openat(dirFd, "daemon.log", flags, 0o600) // relative to the directory just checked
        guard fd >= 0 else { return nil }
        guard restrictToOwner(fd, type: S_IFREG, mode: 0o600) else {
            close(fd)
            return nil
        }
        return FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    }

    private static func restrictToOwner(_ fd: Int32, type: mode_t, mode: mode_t) -> Bool {
        var st = stat()
        guard fstat(fd, &st) == 0, st.st_mode & S_IFMT == type, st.st_uid == geteuid(),
            type == S_IFDIR || st.st_nlink == 1
        else {
            return false
        }
        return st.st_mode & 0o777 & ~mode == 0 || fchmod(fd, mode) == 0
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
