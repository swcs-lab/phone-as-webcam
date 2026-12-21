import Foundation
import CoreMedia
import CoreMediaIO
import os.log

/// Source stream (`PhoneAsWebcamVideoSource`, direction `.source`): extension -> camera apps.
/// Camera apps read frames the device source sends with `stream.send(...)`.
final class PhoneAsWebcamSourceStream: NSObject, CMIOExtensionStreamSource {
    private(set) var stream: CMIOExtensionStream!
    private unowned let deviceSource: PhoneAsWebcamDeviceSource
    private let streamFormats: [CMIOExtensionStreamFormat]
    private let queue: DispatchQueue

    init(deviceSource: PhoneAsWebcamDeviceSource, streamID: UUID, formats: [CMIOExtensionStreamFormat], queue: DispatchQueue) {
        self.deviceSource = deviceSource
        self.streamFormats = formats
        self.queue = queue
        super.init()
        self.stream = CMIOExtensionStream(
            localizedName: PhoneAsWebcamIdentifiers.sourceStreamName,
            streamID: streamID,
            direction: .source,
            clockType: .hostTime,
            source: self
        )
    }

    var formats: [CMIOExtensionStreamFormat] { streamFormats }

    var availableProperties: Set<CMIOExtensionProperty> {
        [.streamActiveFormatIndex, .streamFrameDuration]
    }

    func streamProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionStreamProperties {
        queue.sync {
            let state = deviceSource.sourceStreamStateLocked()
            let streamProperties = CMIOExtensionStreamProperties(dictionary: [:])
            if properties.contains(.streamActiveFormatIndex) {
                streamProperties.activeFormatIndex = state.activeFormatIndex
            }
            if properties.contains(.streamFrameDuration) {
                streamProperties.frameDuration = state.frameDuration
            }
            return streamProperties
        }
    }

    func setStreamProperties(_ streamProperties: CMIOExtensionStreamProperties) throws {
        let activeFormatIndex = streamProperties.activeFormatIndex
        let frameDuration = streamProperties.frameDuration
        queue.sync {
            deviceSource.setSourceStreamPropertiesLocked(
                activeFormatIndex: activeFormatIndex,
                frameDuration: frameDuration
            )
        }
    }

    func authorizedToStartStream(for client: CMIOExtensionClient) -> Bool {
        true
    }

    func startStream() throws {
        queue.sync {
            deviceSource.sourceStreamStartedLocked()
        }
    }

    func stopStream() throws {
        queue.sync {
            deviceSource.sourceStreamStoppedLocked()
        }
    }
}

/// Sink stream (`PhoneAsWebcamVideoSink`, direction `.sink`): feeder client -> extension.
/// A producer client enqueues sample buffers into the sink's `CMSimpleQueue`; the
/// device source pulls them with `consumeSampleBuffer(from:completionHandler:)`.
final class PhoneAsWebcamSinkStream: NSObject, CMIOExtensionStreamSource {
    private(set) var stream: CMIOExtensionStream!
    private unowned let deviceSource: PhoneAsWebcamDeviceSource
    private let streamFormats: [CMIOExtensionStreamFormat]
    private let queue: DispatchQueue
    /// The client that was authorized to start the sink; guarded by `queue`.
    private var authorizedClient: CMIOExtensionClient?

    init(deviceSource: PhoneAsWebcamDeviceSource, streamID: UUID, formats: [CMIOExtensionStreamFormat], queue: DispatchQueue) {
        self.deviceSource = deviceSource
        self.streamFormats = formats
        self.queue = queue
        super.init()
        self.stream = CMIOExtensionStream(
            localizedName: PhoneAsWebcamIdentifiers.sinkStreamName,
            streamID: streamID,
            direction: .sink,
            clockType: .hostTime,
            source: self
        )
    }

    var formats: [CMIOExtensionStreamFormat] { streamFormats }

    var availableProperties: Set<CMIOExtensionProperty> {
        [
            .streamActiveFormatIndex,
            .streamFrameDuration,
            .streamSinkBufferQueueSize,
            .streamSinkBuffersRequiredForStartup,
            .streamSinkBufferUnderrunCount,
            .streamSinkEndOfData,
            PhoneAsWebcamCustomProperties.sinkRate,
            PhoneAsWebcamCustomProperties.sinkRunning,
        ]
    }

    func streamProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionStreamProperties {
        queue.sync {
            let state = deviceSource.sinkStreamStateLocked()
            let streamProperties = CMIOExtensionStreamProperties(dictionary: [:])
            if properties.contains(.streamActiveFormatIndex) {
                streamProperties.activeFormatIndex = state.activeFormatIndex
            }
            if properties.contains(.streamFrameDuration) {
                streamProperties.frameDuration = state.frameDuration
            }
            if properties.contains(.streamSinkBufferQueueSize) {
                streamProperties.sinkBufferQueueSize = PhoneAsWebcamVideo.sinkQueueDepth
            }
            if properties.contains(.streamSinkBuffersRequiredForStartup) {
                streamProperties.sinkBuffersRequiredForStartup = 1
            }
            if properties.contains(PhoneAsWebcamCustomProperties.sinkRate) {
                let seconds = CMTimeGetSeconds(state.frameDuration)
                let rate = (seconds.isFinite && seconds > 0) ? Float(1.0 / seconds) : 30.0
                streamProperties.setPropertyState(
                    CMIOExtensionPropertyState(value: NSNumber(value: rate)),
                    forProperty: PhoneAsWebcamCustomProperties.sinkRate
                )
            }
            if properties.contains(PhoneAsWebcamCustomProperties.sinkRunning) {
                streamProperties.setPropertyState(
                    CMIOExtensionPropertyState(value: NSNumber(value: state.sinkStarted)),
                    forProperty: PhoneAsWebcamCustomProperties.sinkRunning
                )
            }
            return streamProperties
        }
    }

    func setStreamProperties(_ streamProperties: CMIOExtensionStreamProperties) throws {
        let activeFormatIndex = streamProperties.activeFormatIndex
        let frameDuration = streamProperties.frameDuration
        queue.sync {
            deviceSource.setSinkStreamPropertiesLocked(
                activeFormatIndex: activeFormatIndex,
                frameDuration: frameDuration
            )
        }
    }

    func authorizedToStartStream(for client: CMIOExtensionClient) -> Bool {
        queue.sync {
            authorizedClient = client
        }
        return true
    }

    func startStream() throws {
        queue.sync {
            guard let client = authorizedClient else {
                log.error("sink startStream without an authorized client")
                return
            }
            deviceSource.sinkStreamStartedLocked(client: client)
        }
    }

    func stopStream() throws {
        queue.sync {
            deviceSource.sinkStreamStoppedLocked()
            authorizedClient = nil
        }
    }
}
