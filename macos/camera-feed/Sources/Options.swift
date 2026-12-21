import Foundation
import Darwin

struct Options {
    var shmName = "phone_as_webcam_nv12_v1"
    var deviceUID = "7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E50"
    var sinkStreamName = "PhoneAsWebcamVideoSink"
    var fps = 30
    var showHelp = false

    static let usage = """
    paw-camera-feed - push the Rust host's NV12 shared-memory frames into the
    P.A.W. Camera Extension sink stream as BGRA sample buffers.

    USAGE:
      paw-camera-feed [options]

    OPTIONS:
      --shm-name <name>      POSIX shared-memory name without the leading '/'
                             (default: phone_as_webcam_nv12_v1)
      --device-uid <uuid>    P.A.W. camera device UUID, matched case-insensitively
                             (default: 7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E50)
      --sink-stream <name>   Stream name to prefer as the sink
                             (default: PhoneAsWebcamVideoSink)
      --fps <n>              Output frame rate, 1...120 (default: 30)
      -h, --help             Show this help and exit

    The helper retries every 500 ms while the shared-memory mapping or the camera
    device is missing and exits cleanly on SIGINT/SIGTERM.
    """

    static func parse(_ arguments: [String]) -> Options {
        var options = Options()
        var index = 0
        while index < arguments.count {
            let argument = arguments[index]
            switch argument {
            case "--help", "-h":
                options.showHelp = true
            case "--shm-name":
                index += 1
                guard index < arguments.count else { fail("--shm-name requires a value") }
                options.shmName = arguments[index]
            case "--device-uid":
                index += 1
                guard index < arguments.count else { fail("--device-uid requires a value") }
                options.deviceUID = arguments[index]
            case "--sink-stream":
                index += 1
                guard index < arguments.count else { fail("--sink-stream requires a value") }
                options.sinkStreamName = arguments[index]
            case "--fps":
                index += 1
                guard index < arguments.count, let fps = Int(arguments[index]), fps >= 1, fps <= 120 else {
                    fail("--fps requires an integer in 1...120")
                }
                options.fps = fps
            default:
                fail("unknown argument '\(argument)'")
            }
            index += 1
        }
        return options
    }

    private static func fail(_ message: String) -> Never {
        logStderr("error: \(message)")
        logStderr("run 'paw-camera-feed --help' for usage")
        exit(2)
    }
}

/// POSIX shared-memory names always start with a single '/'. Accept a name
/// with or without the leading slash, validate it, and return the canonical
/// form ("/" + name).
func normalizePosixShmName(_ raw: String) -> String? {
    var name = raw
    while name.hasPrefix("/") {
        name.removeFirst()
    }
    guard !name.isEmpty, name.count <= 128 else { return nil }
    let allowed = Set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-.")
    guard name.allSatisfy({ allowed.contains($0) }), !name.hasSuffix(".") else { return nil }
    return "/" + name
}

func logStderr(_ message: String) {
    let line = "paw-camera-feed: \(message)\n"
    FileHandle.standardError.write(Data(line.utf8))
}
