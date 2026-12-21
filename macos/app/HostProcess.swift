import Foundation

enum HostRunMode: Equatable {
    case session
    case scan
}

/// Reads one child-process pipe on a background queue, splits it into lines,
/// and delivers each line (then an end-of-stream notification) on the main
/// queue. Because lines and the end notification are enqueued from the same
/// serial queue, the main queue always sees every line before the end.
private final class PipeLineReader {
    private let handle: FileHandle
    private let queue: DispatchQueue
    private let onLine: (String) -> Void
    private let onEnd: () -> Void
    private var buffer = Data()
    private var finished = false

    /// Upper bound for an unterminated line; host output lines are far shorter.
    private static let maxBufferedBytes = 1 << 20

    init(label: String, handle: FileHandle, onLine: @escaping (String) -> Void, onEnd: @escaping () -> Void) {
        self.handle = handle
        self.queue = DispatchQueue(label: label)
        self.onLine = onLine
        self.onEnd = onEnd
    }

    func start() {
        handle.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            if data.isEmpty {
                // EOF: the child (and anything that inherited the pipe) closed it.
                handle.readabilityHandler = nil
                self?.queue.async { self?.finish() }
                return
            }
            self?.queue.async { self?.ingest(data) }
        }
    }

    func stop() {
        handle.readabilityHandler = nil
    }

    private func ingest(_ data: Data) {
        buffer.append(data)
        drainCompleteLines()
        if buffer.count > Self.maxBufferedBytes {
            let line = String(decoding: buffer, as: UTF8.self)
            buffer.removeAll(keepingCapacity: false)
            emit(line)
        }
    }

    private func finish() {
        guard !finished else { return }
        finished = true
        drainCompleteLines()
        if !buffer.isEmpty {
            let line = String(decoding: buffer, as: UTF8.self)
            buffer.removeAll(keepingCapacity: false)
            emit(line)
        }
        let callback = onEnd
        DispatchQueue.main.async {
            callback()
        }
    }

    private func drainCompleteLines() {
        while let newline = buffer.firstIndex(of: 0x0A) {
            let lineData = buffer[buffer.startIndex..<newline]
            buffer.removeSubrange(buffer.startIndex...newline)
            emit(String(decoding: lineData, as: UTF8.self))
        }
    }

    private func emit(_ rawLine: String) {
        var line = rawLine
        while line.hasSuffix("\r") { line.removeLast() }
        onLine(line)
    }
}

/// Runs the bundled Rust host binary (`phone-as-webcam`) as a child process and
/// multiplexes its piped stdin/stdout/stderr.
///
/// Two modes share the same binary:
/// - `.session`: `--connect ... --stdin-control` (long-running webcam session)
/// - `.scan`: `discover --seconds 2` (short discovery run)
///
/// Only one child may run at a time. All callbacks are delivered on the main
/// queue; `onExit` fires only after all stdout/stderr lines have been
/// delivered.
final class HostProcess {
    /// Primary camera mapping owned by the camera-feeder helper; passed to the
    /// host as `--shm-name` and never opened by this app.
    static let cameraShmName = "phone_as_webcam_nv12_v1"
    /// Secondary preview mapping the host publishes while `--stdin-control` is
    /// active; this is the mapping the app's preview reads.
    static let previewShmName = "phone_as_webcam_preview_v1"

    static let scanArguments: [String] = ["discover", "--seconds", "2"]

    /// Decoded JSON object from each `[status] {...}` line (main queue).
    var onStatus: (([String: Any]) -> Void)?
    /// Every other stdout/stderr line, status lines that failed to parse
    /// included (main queue).
    var onLine: ((String) -> Void)?
    /// Child exited after all of its output was delivered (main queue).
    /// Parameters: mode, exit code (or signal number when `normal == false`),
    /// whether the process exited normally.
    var onExit: ((HostRunMode, Int32, Bool) -> Void)?

    private(set) var mode: HostRunMode?
    private var process: Process?
    private var stdinHandle: FileHandle?
    private var readers: [PipeLineReader] = []

    private var openStreams = 0
    private var exitedInfo: (mode: HostRunMode, code: Int32, normal: Bool)?
    private var exitDelivered = false
    private var exitFallback: DispatchWorkItem?
    private var terminateWorkItem: DispatchWorkItem?
    private var killWorkItem: DispatchWorkItem?

    /// True while a child process is alive.
    var isRunning: Bool { process?.isRunning ?? false }

    /// True from launch until the child's exit has been delivered (covers the
    /// brief window between process exit and pipe drain).
    var isBusy: Bool { process != nil }

    // MARK: - Binary and argument lookup

    /// Locate the bundled host binary: `$OUTPAW_HOST_BIN` (for development),
    /// then `Contents/MacOS/phone-as-webcam`, then
    /// `Contents/Resources/phone-as-webcam`.
    static func locateHostBinary() -> URL? {
        let fileManager = FileManager.default
        var candidates: [URL] = []
        if let override = ProcessInfo.processInfo.environment["OUTPAW_HOST_BIN"], !override.isEmpty {
            candidates.append(URL(fileURLWithPath: override))
        }
        if let executableDirectory = Bundle.main.executableURL?.deletingLastPathComponent() {
            candidates.append(executableDirectory.appendingPathComponent("phone-as-webcam"))
        }
        if let resourceDirectory = Bundle.main.resourceURL {
            candidates.append(resourceDirectory.appendingPathComponent("phone-as-webcam"))
        }
        for candidate in candidates where fileManager.isExecutableFile(atPath: candidate.path) {
            return candidate
        }
        return nil
    }

    /// Host CLI arguments for a webcam session. `codec` is 1 (H.264) or 2 (HEVC).
    static func sessionArguments(endpoint: String, passcode: String?, codec: Int) -> [String] {
        var arguments = [
            "--connect", endpoint,
            "--seconds", "0",
            "--audio-output", "default",
            "--video-sink", "shm",
            "--shm-name", cameraShmName,
            "--stdin-control",
            "--codec", codec == 2 ? "2" : "1",
        ]
        if let passcode = passcode, !passcode.isEmpty {
            arguments += ["--passcode", passcode]
        }
        return arguments
    }

    // MARK: - Launch

    /// Launch the host binary. Returns nil on success or a human-readable error
    /// message when nothing could be started.
    @discardableResult
    func start(mode: HostRunMode, arguments: [String]) -> String? {
        guard process == nil else { return "a host process is already running" }
        guard let binary = Self.locateHostBinary() else {
            return "host binary not found (expected Contents/MacOS/phone-as-webcam or Contents/Resources/phone-as-webcam, or set OUTPAW_HOST_BIN)"
        }

        let proc = Process()
        proc.executableURL = binary
        proc.arguments = arguments

        let stdinPipe = Pipe()
        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        proc.standardInput = stdinPipe
        proc.standardOutput = stdoutPipe
        proc.standardError = stderrPipe

        self.mode = mode
        self.process = proc
        self.stdinHandle = stdinPipe.fileHandleForWriting
        self.exitedInfo = nil
        self.exitDelivered = false
        self.openStreams = 2

        let stdoutReader = PipeLineReader(
            label: "dev.phoneaswebcam.host.stdout",
            handle: stdoutPipe.fileHandleForReading,
            onLine: { [weak self] line in self?.handleStdoutLine(line) },
            onEnd: { [weak self] in self?.streamDidEnd() }
        )
        let stderrReader = PipeLineReader(
            label: "dev.phoneaswebcam.host.stderr",
            handle: stderrPipe.fileHandleForReading,
            onLine: { [weak self] line in self?.handleStderrLine(line) },
            onEnd: { [weak self] in self?.streamDidEnd() }
        )
        self.readers = [stdoutReader, stderrReader]

        proc.terminationHandler = { [weak self] finished in
            let code = finished.terminationStatus
            let normal = finished.terminationReason == .exit
            DispatchQueue.main.async {
                self?.processDidExit(code: code, normal: normal)
            }
        }

        do {
            try proc.run()
        } catch {
            self.process = nil
            self.mode = nil
            self.stdinHandle = nil
            self.readers = []
            self.exitedInfo = nil
            self.exitDelivered = false
            self.openStreams = 0
            return error.localizedDescription
        }

        stdoutReader.start()
        stderrReader.start()
        return nil
    }

    // MARK: - Commands

    /// Write one command line to the child's stdin.
    func send(_ command: String) {
        guard let proc = process, proc.isRunning, let handle = stdinHandle else { return }
        let data = Data((command + "\n").utf8)
        // SIGPIPE is ignored for the whole app (see main.swift), so a closed
        // pipe surfaces as a thrown error instead of killing the app.
        do {
            try handle.write(contentsOf: data)
        } catch {
            // The child exited between the check and the write; the exit
            // handler updates the UI.
        }
    }

    /// Ask the running child to exit. A session gets `stop\n` on stdin and a
    /// ~2 s grace period, then SIGTERM, then SIGKILL; discovery is terminated
    /// directly.
    func stop() {
        guard let proc = process, proc.isRunning else { return }
        if mode == .session {
            send("stop")
            scheduleTerminateAndKill(for: proc, graceSeconds: 2.0)
        } else {
            proc.terminate()
            scheduleKill(for: proc, graceSeconds: 1.0)
        }
    }

    /// Immediate SIGTERM, used when the user asks again while stopping.
    func terminateNow() {
        guard let proc = process, proc.isRunning else { return }
        terminateWorkItem?.cancel()
        terminateWorkItem = nil
        proc.terminate()
        scheduleKill(for: proc, graceSeconds: 1.0)
    }

    /// Best-effort synchronous cleanup for app termination. Sends `stop` to a
    /// session, waits briefly, escalates to SIGTERM/SIGKILL, and never leaves
    /// an orphaned host behind.
    func shutdownForAppExit() {
        terminateWorkItem?.cancel()
        terminateWorkItem = nil
        killWorkItem?.cancel()
        killWorkItem = nil
        exitFallback?.cancel()
        exitFallback = nil

        if let proc = process, proc.isRunning {
            if mode == .session {
                send("stop")
                waitForExit(proc, seconds: 0.3)
            }
            if proc.isRunning {
                proc.terminate()
                waitForExit(proc, seconds: 0.3)
            }
            if proc.isRunning {
                kill(proc.processIdentifier, SIGKILL)
            }
        }
        for reader in readers { reader.stop() }
        readers = []
        try? stdinHandle?.close()
        stdinHandle = nil
        process = nil
        mode = nil
        exitDelivered = true
    }

    private func waitForExit(_ proc: Process, seconds: TimeInterval) {
        var waited = 0.0
        while proc.isRunning && waited < seconds {
            Thread.sleep(forTimeInterval: 0.02)
            waited += 0.02
        }
    }

    private func scheduleTerminateAndKill(for proc: Process, graceSeconds: TimeInterval) {
        let item = DispatchWorkItem { [weak self, weak proc] in
            guard let self = self, let proc = proc, self.process === proc, proc.isRunning else { return }
            self.terminateWorkItem = nil
            proc.terminate()
            self.scheduleKill(for: proc, graceSeconds: 1.0)
        }
        terminateWorkItem?.cancel()
        terminateWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + graceSeconds, execute: item)
    }

    private func scheduleKill(for proc: Process, graceSeconds: TimeInterval) {
        let item = DispatchWorkItem { [weak self, weak proc] in
            guard let self = self, let proc = proc, self.process === proc, proc.isRunning else { return }
            self.killWorkItem = nil
            kill(proc.processIdentifier, SIGKILL)
        }
        killWorkItem?.cancel()
        killWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + graceSeconds, execute: item)
    }

    // MARK: - Exit coordination

    private func processDidExit(code: Int32, normal: Bool) {
        guard process != nil, let mode = mode else { return }
        exitedInfo = (mode: mode, code: code, normal: normal)
        // Pipes reach EOF as soon as the child exits. If something inherited
        // the write ends and keeps them open, stop waiting after a second.
        let fallback = DispatchWorkItem { [weak self] in self?.deliverExitIfReady(force: true) }
        exitFallback?.cancel()
        exitFallback = fallback
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0, execute: fallback)
        deliverExitIfReady(force: false)
    }

    private func streamDidEnd() {
        if openStreams > 0 { openStreams -= 1 }
        deliverExitIfReady(force: false)
    }

    private func deliverExitIfReady(force: Bool) {
        guard !exitDelivered, let info = exitedInfo else { return }
        if !force && openStreams > 0 { return }

        exitDelivered = true
        exitFallback?.cancel()
        exitFallback = nil
        terminateWorkItem?.cancel()
        terminateWorkItem = nil
        killWorkItem?.cancel()
        killWorkItem = nil
        for reader in readers { reader.stop() }
        readers = []
        try? stdinHandle?.close()
        stdinHandle = nil
        process = nil
        mode = nil
        exitedInfo = nil

        onExit?(info.mode, info.code, info.normal)
    }

    // MARK: - Output handling

    private func handleStdoutLine(_ line: String) {
        if line.hasPrefix(HostStatus.linePrefix) {
            if let json = HostStatus.parseStatusLine(line) {
                DispatchQueue.main.async { [weak self] in self?.onStatus?(json) }
                return
            }
            // Malformed status line: fall through and show it in the log.
        }
        DispatchQueue.main.async { [weak self] in self?.onLine?(line) }
    }

    private func handleStderrLine(_ line: String) {
        DispatchQueue.main.async { [weak self] in self?.onLine?(line) }
    }
}
