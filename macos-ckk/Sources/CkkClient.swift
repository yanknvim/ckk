import Foundation
import Darwin

/// Thread-safe Unix domain socket JSON-lines client for `ckkd`.
/// Mirrors `fcitx5-ckk/src/ckk_client.cpp` with macOS-specific `SO_NOSIGPIPE` safety
/// and auto-spawn of bundled or PATH-installed `ckkd`.
final class CkkClient {
    static let shared = CkkClient()

    private let lock = NSLock()
    private var fd: Int32 = -1
    private var readBuffer = Data()
    private var lastSpawnAttempt: Date?
    private(set) var previewDebounceMs: UInt64 = 40
    private(set) var zenzAvailable: Bool = false
    private(set) var isConnected: Bool = false

    private let customSocketPath: String?
    private let autoSpawnEnabled: Bool

    init(socketPath: String? = nil, autoSpawn: Bool = true) {
        self.customSocketPath = socketPath
        self.autoSpawnEnabled = autoSpawn
    }

    deinit {
        lock.lock()
        disconnectLocked()
        lock.unlock()
    }

    static func defaultSocketPath() -> String {
        if let env = ProcessInfo.processInfo.environment["CKK_SOCKET"], !env.isEmpty {
            return env
        }
        if let xdg = ProcessInfo.processInfo.environment["XDG_RUNTIME_DIR"], !xdg.isEmpty {
            return (xdg as NSString).appendingPathComponent("ckkd.sock")
        }
        return "/tmp/ckk-\(geteuid())/ckkd.sock"
    }

    func socketPath() -> String {
        return customSocketPath ?? Self.defaultSocketPath()
    }

    /// Warm up connection & start ckkd asynchronously at IMKServer launch.
    func warmUpAsync() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            _ = self?.ping()
        }
    }

    func ping() -> CkkDaemonResponse? {
        return request(["op": "ping"])
    }

    func restartDaemon() {
        lock.lock()
        disconnectLocked()
        lastSpawnAttempt = nil
        lock.unlock()

        // Politely ask any running ckkd to exit (clean socket & learning save), then respawn.
        let killTask = Process()
        killTask.executableURL = URL(fileURLWithPath: "/usr/bin/pkill")
        killTask.arguments = ["-TERM", "-x", "ckkd"]
        try? killTask.run()
        killTask.waitUntilExit()

        Thread.sleep(forTimeInterval: 0.2)
        warmUpAsync()
    }

    func request(_ payload: [String: Any]) -> CkkDaemonResponse? {
        lock.lock()
        defer { lock.unlock() }

        if fd < 0 && !ensureConnectedLocked() {
            return nil
        }

        if let resp = sendAndReceiveLocked(payload) {
            return resp
        }

        // One quick reconnect retry if daemon restarted between requests.
        if ensureConnectedLocked() {
            return sendAndReceiveLocked(payload)
        }
        return nil
    }

    // MARK: - Private (caller holds `lock`)

    private func disconnectLocked() {
        if fd >= 0 {
            Darwin.close(fd)
            fd = -1
        }
        readBuffer.removeAll(keepingCapacity: true)
        isConnected = false
    }

    private func tryConnectLocked() -> Bool {
        disconnectLocked()

        let sock = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard sock >= 0 else { return false }

        // Prevent close-on-exec leak and SIGPIPE termination on macOS.
        _ = fcntl(sock, F_SETFD, FD_CLOEXEC)
        var noSigPipe: Int32 = 1
        setsockopt(sock, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        // Safety timeout so IME never freezes even if daemon hangs.
        var tv = timeval(tv_sec: 1, tv_usec: 500_000)
        setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        let path = socketPath()
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        let pathBytes = Array(path.utf8)
        guard pathBytes.count < maxLen else {
            Darwin.close(sock)
            return false
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in
            raw.copyBytes(from: pathBytes)
            raw[pathBytes.count] = 0
        }

        let addrLen = socklen_t(MemoryLayout<sockaddr_un>.size)
        let rc = withUnsafePointer(to: &addr) { ptr -> Int32 in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                Darwin.connect(sock, sockPtr, addrLen)
            }
        }

        guard rc == 0 else {
            Darwin.close(sock)
            return false
        }

        fd = sock
        isConnected = true
        return true
    }

    private func ensureConnectedLocked() -> Bool {
        if fd >= 0 {
            return true
        }
        if tryConnectLocked() {
            syncConfigLocked()
            return fd >= 0
        }
        guard autoSpawnEnabled else {
            return false
        }

        trySpawnDaemonLocked()
        for _ in 0..<15 {
            Thread.sleep(forTimeInterval: 0.05)
            if tryConnectLocked() {
                syncConfigLocked()
                return fd >= 0
            }
        }
        return false
    }

    private func syncConfigLocked() {
        guard let resp = sendAndReceiveLocked(["op": "ping"]), resp.ok else {
            return
        }
        if let debounce = resp.previewDebounceMs {
            previewDebounceMs = debounce
        }
        if let avail = resp.zenzAvailable {
            zenzAvailable = avail
        }
    }

    private func resolveDaemonBinary() -> URL? {
        let fm = FileManager.default
        if let envBin = ProcessInfo.processInfo.environment["CKKD_BIN"], !envBin.isEmpty,
           fm.isExecutableFile(atPath: envBin) {
            return URL(fileURLWithPath: envBin)
        }

        // 1. Bundled inside CKK.app/Contents/MacOS/ckkd
        let bundled = Bundle.main.bundleURL
            .appendingPathComponent("Contents/MacOS/ckkd")
        if fm.isExecutableFile(atPath: bundled.path) {
            return bundled
        }

        // 2. Common user & Homebrew installation locations
        let home = NSHomeDirectory()
        let candidates = [
            "\(home)/.local/bin/ckkd",
            "\(home)/.cargo/bin/ckkd",
            "/opt/homebrew/bin/ckkd",
            "/usr/local/bin/ckkd",
        ]
        for path in candidates where fm.isExecutableFile(atPath: path) {
            return URL(fileURLWithPath: path)
        }
        return nil
    }

    private func trySpawnDaemonLocked() {
        let now = Date()
        if let last = lastSpawnAttempt, now.timeIntervalSince(last) < 5.0 {
            return
        }
        lastSpawnAttempt = now

        guard let binURL = resolveDaemonBinary() else {
            NSLog("CKK: ckkd binary not found; running in pass-through fallback mode")
            return
        }

        let proc = Process()
        proc.executableURL = binURL
        proc.arguments = []

        // Keep standard environment plus Homebrew/user PATH so config & libraries resolve cleanly.
        var env = ProcessInfo.processInfo.environment
        let extraPath = "/opt/homebrew/bin:/usr/local/bin:\(NSHomeDirectory())/.local/bin:\(NSHomeDirectory())/.cargo/bin"
        if let currentPath = env["PATH"], !currentPath.isEmpty {
            env["PATH"] = "\(extraPath):\(currentPath)"
        } else {
            env["PATH"] = "\(extraPath):/usr/bin:/bin"
        }
        proc.environment = env

        let logDir = "\(NSHomeDirectory())/Library/Logs"
        try? FileManager.default.createDirectory(atPath: logDir, withIntermediateDirectories: true)
        let logPath = "\(logDir)/ckkd.log"
        if !FileManager.default.fileExists(atPath: logPath) {
            FileManager.default.createFile(atPath: logPath, contents: nil)
        }

        proc.standardInput = FileHandle.nullDevice
        if let logHandle = FileHandle(forWritingAtPath: logPath) {
            logHandle.seekToEndOfFile()
            proc.standardOutput = logHandle
            proc.standardError = logHandle
        } else {
            proc.standardOutput = FileHandle.nullDevice
            proc.standardError = FileHandle.nullDevice
        }

        do {
            try proc.run()
            NSLog("CKK: Spawned ckkd (%@) pid=%d", binURL.path, proc.processIdentifier)
        } catch {
            NSLog("CKK: Failed to spawn ckkd: %@", error.localizedDescription)
        }
    }

    private func sendAndReceiveLocked(_ payload: [String: Any]) -> CkkDaemonResponse? {
        guard fd >= 0 else { return nil }
        guard var data = try? JSONSerialization.data(withJSONObject: payload, options: []) else {
            return nil
        }
        data.append(0x0A) // '\n'

        // Write full payload
        let writeOK = data.withUnsafeBytes { rawBuf -> Bool in
            guard let base = rawBuf.baseAddress else { return false }
            var sent = 0
            while sent < rawBuf.count {
                let n = Darwin.send(fd, base.advanced(by: sent), rawBuf.count - sent, 0)
                if n < 0 {
                    if errno == EINTR { continue }
                    return false
                }
                if n == 0 {
                    return false
                }
                sent += n
            }
            return true
        }
        guard writeOK else {
            disconnectLocked()
            return nil
        }

        // Read until '\n'
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            if let nlIndex = readBuffer.firstIndex(of: 0x0A) {
                let lineData = readBuffer.subdata(in: 0..<nlIndex)
                readBuffer.removeSubrange(0...nlIndex)
                return try? JSONDecoder().decode(CkkDaemonResponse.self, from: lineData)
            }
            if readBuffer.count > 1024 * 1024 {
                disconnectLocked()
                return nil
            }
            let n = Darwin.recv(fd, &chunk, chunk.count, 0)
            if n < 0 {
                if errno == EINTR { continue }
                disconnectLocked()
                return nil
            }
            if n == 0 {
                disconnectLocked()
                return nil
            }
            readBuffer.append(contentsOf: chunk[0..<n])
        }
    }
}
