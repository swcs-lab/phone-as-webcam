import Foundation
import CoreMedia
import Darwin

/// Thread-safe stop flag set from the SIGINT/SIGTERM dispatch sources.
final class StopFlag {
    private let lock = NSLock()
    private var stopped = false

    var isSet: Bool {
        lock.lock()
        defer { lock.unlock() }
        return stopped
    }

    func requestStop() {
        lock.lock()
        stopped = true
        lock.unlock()
    }
}

func installSignalHandlers(_ flag: StopFlag) -> [DispatchSourceSignal] {
    var sources: [DispatchSourceSignal] = []
    let queue = DispatchQueue(label: "paw-camera-feed.signals")
    for signalNumber in [SIGINT, SIGTERM] {
        signal(signalNumber, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: signalNumber, queue: queue)
        source.setEventHandler {
            flag.requestStop()
        }
        source.resume()
        sources.append(source)
    }
    return sources
}

func logStateIfChanged(_ message: String, slot: inout String) {
    if message != slot {
        slot = message
        logStderr(message)
    }
}

// paw-camera-feed: read NV12 frames from the Rust host's POSIX shared memory,
// convert them to BGRA and push them into the Outpaw camera extension's sink
// stream through the CoreMediaIO client API.

let options = Options.parse(Array(CommandLine.arguments.dropFirst()))
if options.showHelp {
    print(Options.usage)
    exit(0)
}

guard let posixShmName = normalizePosixShmName(options.shmName) else {
    logStderr("error: invalid --shm-name '\(options.shmName)' (use 1-128 ASCII chars: letters, digits, '_', '-', '.'; not ending with '.')")
    exit(2)
}

let stopFlag = StopFlag()
let signalSources = installSignalHandlers(stopFlag)
_ = signalSources

let reader = SharedFrameReader(posixName: posixShmName)
let cmio = CMIOClient(targetUID: options.deviceUID, preferredSinkName: options.sinkStreamName)
let frameFactory = FrameFactory()

let framePeriodNs: UInt64 = 1_000_000_000 / UInt64(max(1, options.fps))

var loggedShmState = ""
var loggedCMIOState = ""
var loggedStreamSummary = ""
var nextShmAttemptNs: UInt64 = 0
var nextCMIOAttemptNs: UInt64 = 0
var nextMappingCheckNs: UInt64 = 0
var nextDeviceCheckNs: UInt64 = 0
var nextFrameDueNs: UInt64 = 0
var pendingFrame: (width: Int, height: Int, data: [UInt8])?
var framesSent: UInt64 = 0
var queueFullDrops: UInt64 = 0
var consecutiveFailures = 0

while !stopFlag.isSet {
    let now = DispatchTime.now().uptimeNanoseconds

    // 1. Shared memory: open when missing, and detect unlink/recreate while open
    //    (a restarted host creates a fresh POSIX shm object under the same name).
    if !reader.isOpen {
        if now >= nextShmAttemptNs {
            nextShmAttemptNs = now + 500_000_000
            do {
                try reader.open()
                logStateIfChanged("attached to shm \(posixShmName) (\(reader.width)x\(reader.height))", slot: &loggedShmState)
                nextMappingCheckNs = now + 1_000_000_000
            } catch {
                logStateIfChanged("waiting for shm \(posixShmName): \(error)", slot: &loggedShmState)
            }
        }
    } else if now >= nextMappingCheckNs {
        nextMappingCheckNs = now + 1_000_000_000
        if !reader.mappingStillCurrent() {
            logStderr("shm \(posixShmName) was replaced; reopening")
            reader.closeMapping()
        }
    }

    // 2. CMIO device and sink stream: attach (or re-attach) while missing.
    if !cmio.isAttached {
        pendingFrame = nil
        if now >= nextCMIOAttemptNs {
            nextCMIOAttemptNs = now + 500_000_000
            if cmio.start() {
                let message = "attached to device \(options.deviceUID) via sink stream '\(cmio.selectedStreamName)' [\(cmio.streamSummary)]"
                loggedCMIOState = message
                loggedStreamSummary = cmio.streamSummary
                logStderr(message)
                nextFrameDueNs = now
                nextDeviceCheckNs = now + 1_000_000_000
                consecutiveFailures = 0
            } else {
                let message = "waiting for camera device \(options.deviceUID): \(cmio.lastStartFailure)"
                if message != loggedCMIOState || cmio.streamSummary != loggedStreamSummary {
                    loggedCMIOState = message
                    loggedStreamSummary = cmio.streamSummary
                    logStderr(message)
                    if !cmio.streamSummary.isEmpty {
                        logStderr("stream candidates: \(cmio.streamSummary)")
                    }
                }
            }
        }
    } else if now >= nextDeviceCheckNs {
        nextDeviceCheckNs = now + 1_000_000_000
        let currentDevice = CMIOClient.findDevice(uid: options.deviceUID)
        if currentDevice == nil || currentDevice != cmio.deviceID {
            logStderr("camera device changed or disappeared; reattaching")
            cmio.stop()
            loggedCMIOState = ""
            pendingFrame = nil
            nextCMIOAttemptNs = 0
        }
    }

    // 3. Poll the shared memory only when no frame is pending, so we always move
    //    straight to the newest published frame.
    if cmio.isAttached, reader.isOpen, pendingFrame == nil,
       let frame = reader.readLatest() {
        pendingFrame = (width: frame.0.width, height: frame.0.height, data: frame.1)
    }

    // 4. Convert and enqueue the pending frame when the next output slot is due.
    if cmio.isAttached, let frame = pendingFrame, now >= nextFrameDueNs {
        pendingFrame = nil
        if let sampleBuffer = frameFactory.makeSampleBuffer(
            nv12: frame.data,
            width: frame.width,
            height: frame.height,
            fps: options.fps
        ) {
            switch cmio.enqueue(sampleBuffer) {
            case .enqueued:
                framesSent += 1
                consecutiveFailures = 0
                if framesSent == 1 || framesSent % 300 == 0 {
                    logStderr("pushing \(frame.width)x\(frame.height) BGRA at \(options.fps) fps (sent=\(framesSent), queueFullDrops=\(queueFullDrops))")
                }
            case .queueFull:
                queueFullDrops += 1
                consecutiveFailures += 1
                if consecutiveFailures == 1 || consecutiveFailures % 90 == 0 {
                    logStderr("sink queue full; dropping latest frame (queueFullDrops=\(queueFullDrops))")
                }
            case .failed:
                consecutiveFailures += 1
                if consecutiveFailures == 1 || consecutiveFailures % 30 == 0 {
                    logStderr("sink enqueue failed; reattaching")
                }
                cmio.stop()
                loggedCMIOState = ""
                nextCMIOAttemptNs = 0
            }
        } else {
            consecutiveFailures += 1
            if consecutiveFailures == 1 || consecutiveFailures % 120 == 0 {
                logStderr("failed to build BGRA sample buffer for \(frame.width)x\(frame.height)")
            }
        }
        nextFrameDueNs = now + framePeriodNs
    }

    // 5. Sleep briefly: fast polling while streaming, slower while waiting.
    let sleepMicroseconds: useconds_t
    if !reader.isOpen || !cmio.isAttached {
        sleepMicroseconds = 25_000
    } else if pendingFrame != nil {
        sleepMicroseconds = 2_000
    } else {
        sleepMicroseconds = 4_000
    }
    usleep(sleepMicroseconds)
}

cmio.stop()
reader.closeMapping()
logStderr("exiting (sent=\(framesSent), queueFullDrops=\(queueFullDrops))")
