import Darwin
import Foundation

enum DaemonClientError: LocalizedError {
    case socketCreateFailed
    case socketPathTooLong
    case connectFailed(Int32)
    case writeFailed
    case readFailed
    case invalidResponse
    case rpcError(String)

    var errorDescription: String? {
        switch self {
        case .socketCreateFailed:
            return "Unix 소켓 생성에 실패했습니다."
        case .socketPathTooLong:
            return "소켓 경로가 너무 깁니다."
        case .connectFailed(let code):
            return "BetterIndex 데몬에 연결할 수 없습니다 (errno=\(code))."
        case .writeFailed:
            return "데몬으로 요청을 전송하지 못했습니다."
        case .readFailed:
            return "데몬 응답을 읽지 못했습니다."
        case .invalidResponse:
            return "데몬 응답 JSON 형식이 올바르지 않습니다."
        case .rpcError(let msg):
            return msg
        }
    }
}

private struct RpcEnvelope<T: Decodable>: Decodable {
    let ok: String
    let result: T?
    let error: String?
}

private struct ReindexResult: Decodable {
    let started: Bool
    let message: String
}

private struct PreviewResult: Decodable {
    let preview: String?
}

final class DaemonClient: Sendable {
    let socketPath: String

    init(socketPath: String? = nil) {
        if let custom = socketPath {
            self.socketPath = custom
        } else if let envDir = ProcessInfo.processInfo.environment["BETTERINDEX_DATA_DIR"] {
            self.socketPath = (envDir as NSString).appendingPathComponent("betterindex.sock")
        } else {
            let appSupport = FileManager.default
                .urls(for: .applicationSupportDirectory, in: .userDomainMask)
                .first!
            self.socketPath = appSupport
                .appendingPathComponent("BetterIndex")
                .appendingPathComponent("betterindex.sock")
                .path
        }
    }

    func ping() async -> Bool {
        do {
            let _: [String: Bool] = try await send(method: "ping", params: nil)
            return true
        } catch {
            return false
        }
    }

    func status() async throws -> IndexStatus {
        try await send(method: "status", params: nil)
    }

    func search(
        query: String,
        mode: SearchMode,
        tierFilter: TierFilter = .all,
        limit: Int = 40
    ) async throws -> SearchResponse {
        var params: [String: Any] = [
            "query": query,
            "mode": mode.rpcMode,
            "limit": limit,
            "include_snippets": true
        ]
        if let t = tierFilter.tier {
            params["tiers"] = [t.rawValue]
        }
        return try await send(method: "search", params: params)
    }

    func recentChanges(
        limit: Int = 50,
        sinceMinutes: Int? = nil,
        tierFilter: TierFilter = .all
    ) async throws -> [ChangeEvent] {
        var params: [String: Any] = ["limit": limit]
        if let mins = sinceMinutes {
            params["since_ts"] = Int(Date().timeIntervalSince1970) - mins * 60
        }
        if let t = tierFilter.tier {
            params["tiers"] = [t.rawValue]
        }
        return try await send(method: "recent_changes", params: params)
    }

    func getPreview(path: String, maxChars: Int = 4000) async throws -> String? {
        let params: [String: Any] = ["path": path, "max_chars": maxChars]
        let res: PreviewResult = try await send(method: "get_preview", params: params)
        return res.preview
    }

    func reindex(path: String? = nil, tier: IndexTier? = nil, full: Bool = false) async throws {
        var params: [String: Any] = ["full": full]
        if let path {
            params["path"] = path
        }
        if let tier {
            params["tier"] = tier.rawValue
        }
        let _: ReindexResult = try await send(method: "reindex", params: params)
    }

    func getConfig() async throws -> BetterIndexConfig {
        try await send(method: "get_config", params: nil)
    }

    func updateConfig(_ config: BetterIndexConfig) async throws {
        let data = try JSONEncoder().encode(config)
        let obj = try JSONSerialization.jsonObject(with: data)
        let _: [String: Bool] = try await send(method: "update_config", params: obj)
    }

    private func send<T: Decodable>(method: String, params: Any?) async throws -> T {
        var payload: [String: Any] = ["method": method]
        if let params {
            payload["params"] = params
        }
        let reqData = try JSONSerialization.data(withJSONObject: payload)
        let path = self.socketPath

        let rawResponse = try await Task.detached(priority: .userInitiated) {
            try Self.performUnixSocketCall(socketPath: path, requestLine: reqData)
        }.value

        let decoder = JSONDecoder()
        let envelope = try decoder.decode(RpcEnvelope<T>.self, from: rawResponse)
        if envelope.ok == "true", let result = envelope.result {
            return result
        }
        throw DaemonClientError.rpcError(envelope.error ?? "알 수 없는 데몬 오류")
    }

    private static func performUnixSocketCall(socketPath: String, requestLine: Data) throws -> Data {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw DaemonClientError.socketCreateFailed
        }
        defer { Darwin.close(fd) }

        // Prevent SIGPIPE crashes if daemon restarts mid-call
        var noSigPipe: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        // 4s socket timeouts
        var timeout = timeval(tv_sec: 4, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        let pathBytes = Array(socketPath.utf8CString)
        guard pathBytes.count <= maxLen else {
            throw DaemonClientError.socketPathTooLong
        }

        withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
            ptr.withMemoryRebound(to: CChar.self, capacity: maxLen) { cPtr in
                for i in 0..<pathBytes.count {
                    cPtr[i] = pathBytes[i]
                }
            }
        }

        let connectResult = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                Darwin.connect(fd, sockPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connectResult == 0 else {
            throw DaemonClientError.connectFailed(errno)
        }

        var outgoing = requestLine
        outgoing.append(0x0A) // '\n'

        let written: Bool = outgoing.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return false }
            var total = 0
            while total < outgoing.count {
                let n = Darwin.write(fd, base.advanced(by: total), outgoing.count - total)
                if n <= 0 { return false }
                total += n
            }
            return true
        }
        guard written else {
            throw DaemonClientError.writeFailed
        }

        var responseData = Data()
        var chunk = [UInt8](repeating: 0, count: 16384)
        while true {
            let n = Darwin.read(fd, &chunk, chunk.count)
            if n < 0 {
                throw DaemonClientError.readFailed
            }
            if n == 0 {
                break
            }
            if let newlineIdx = chunk[0..<n].firstIndex(of: 0x0A) {
                responseData.append(contentsOf: chunk[0..<newlineIdx])
                break
            }
            responseData.append(contentsOf: chunk[0..<n])
        }

        guard !responseData.isEmpty else {
            throw DaemonClientError.invalidResponse
        }
        return responseData
    }
}
