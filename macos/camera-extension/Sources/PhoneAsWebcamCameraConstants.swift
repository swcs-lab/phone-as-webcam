import Foundation
import CoreMedia
import CoreMediaIO
import CoreVideo
import os.log

/// Unified logging handle. Extension logs are written as the
/// `_cmiodalassistants` role user; read them with `sudo log show ...`.
let log = Logger(subsystem: "dev.phoneaswebcam.camera-extension", category: "camera-extension")

/// Clean-room P.A.W. identifiers shared with the Rust host, the macOS app and
/// the `paw-camera-feed` helper. Keep these in sync with `NOTES.md` and with
/// the host-side defaults.
enum PhoneAsWebcamIdentifiers {
    static let appBundleID = "dev.phoneaswebcam.app"
    static let extensionBundleID = "dev.phoneaswebcam.camera-extension"

    /// Default Mach service name. Release builds substitute a team prefix
    /// (`$PAW_TEAM_ID.dev.phoneaswebcam.camera`) in `Info.plist`; the value must
    /// be byte-identical to the extension's app-group entitlement.
    static let defaultMachServiceName = "dev.phoneaswebcam.camera"

    /// App-group / preferences suite shared with the main app.
    static let defaultsSuiteName = "dev.phoneaswebcam.shared"
    static let cameraCountKey = "cameraCount"

    static let manufacturer = "P.A.W."
    static let sourceStreamName = "PhoneAsWebcamVideoSource"
    static let sinkStreamName = "PhoneAsWebcamVideoSink"

    static let deviceNames = [
        "P.A.W. Camera",
        "P.A.W. Camera #2",
        "P.A.W. Camera #3",
        "P.A.W. Camera #4",
    ]

    /// Device UUIDs. These exact values are also the defaults used by the
    /// Rust host and by `paw-camera-feed --device-uid`.
    static let deviceUUIDs = [
        "7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E50",
        "7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E51",
        "7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E52",
        "7E57A001-0A7B-4C5D-9E8F-1A2B3C4D5E53",
    ]

    /// Stable stream UUIDs (source and sink) for each device. They only need
    /// to be unique and constant across launches.
    static let sourceStreamUUIDs = [
        "7E57A101-0A7B-4C5D-9E8F-1A2B3C4D5E50",
        "7E57A101-0A7B-4C5D-9E8F-1A2B3C4D5E51",
        "7E57A101-0A7B-4C5D-9E8F-1A2B3C4D5E52",
        "7E57A101-0A7B-4C5D-9E8F-1A2B3C4D5E53",
    ]

    static let sinkStreamUUIDs = [
        "7E57A201-0A7B-4C5D-9E8F-1A2B3C4D5E50",
        "7E57A201-0A7B-4C5D-9E8F-1A2B3C4D5E51",
        "7E57A201-0A7B-4C5D-9E8F-1A2B3C4D5E52",
        "7E57A201-0A7B-4C5D-9E8F-1A2B3C4D5E53",
    ]
}

/// Custom properties bridged to the legacy CoreMediaIO C property interface.
/// CMIOExtension spells custom property names `4cc_<selector>_<scope>_<element>`.
enum PhoneAsWebcamCustomProperties {
    /// Device property (NSNumber): requested camera count, clamped to 1...4.
    static let cameraCount = CMIOExtensionProperty(rawValue: "4cc_coun_glob_0000")
    /// Sink stream property (float NSNumber): current frame rate (1 / duration).
    static let sinkRate = CMIOExtensionProperty(rawValue: "4cc_rate_glob_0000")
    /// Sink stream property (bool NSNumber): whether the sink stream is running.
    static let sinkRunning = CMIOExtensionProperty(rawValue: "4cc_runn_glob_0000")
}

struct PhoneAsWebcamVideoFormat {
    let width: Int32
    let height: Int32
}

enum PhoneAsWebcamVideo {
    /// Advertised formats, in the exact order used for the active format index.
    static let formats: [PhoneAsWebcamVideoFormat] = [
        PhoneAsWebcamVideoFormat(width: 1280, height: 720),
        PhoneAsWebcamVideoFormat(width: 640, height: 360),
        PhoneAsWebcamVideoFormat(width: 640, height: 480),
        PhoneAsWebcamVideoFormat(width: 1920, height: 1080),
        PhoneAsWebcamVideoFormat(width: 3840, height: 2160),
        PhoneAsWebcamVideoFormat(width: 720, height: 1280),
        PhoneAsWebcamVideoFormat(width: 1080, height: 1920),
    ]

    static let pixelFormat: OSType = kCVPixelFormatType_32BGRA
    static let formatIndexRange: ClosedRange<Int> = 0...(formats.count - 1)

    static let maxFrameDuration = CMTime(value: 1, timescale: 30)
    static let minFrameDuration = CMTime(value: 1, timescale: 60)
    static let validFrameDurations: [CMTime] = [
        CMTime(value: 1, timescale: 30),
        CMTime(value: 1, timescale: 60),
    ]
    static let defaultFormatIndex = 0
    static let defaultFrameDuration = CMTime(value: 1, timescale: 30)

    static let placeholderText = "Please start phone-as-webcam"
    static let placeholderFrameIntervalNs: UInt64 = 33_333_333

    /// If no sink frame arrived for this long while the source is streaming, the
    /// placeholder timer resumes emitting frames.
    static let sinkFrameFreshnessNs: UInt64 = 500_000_000

    /// Sink buffer queue depth advertised to producers.
    static let sinkQueueDepth = 4

    /// Re-arm delays after an empty / failed sink consume call.
    static let moreBuffersRetryMs = 1
    static let emptyConsumeRetryMs = 10

    /// Aux allocation threshold for every format's IOSurface-backed BGRA pool.
    static let bufferPoolAllocationThreshold = 5
}
