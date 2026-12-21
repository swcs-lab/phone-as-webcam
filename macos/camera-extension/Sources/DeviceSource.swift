import Foundation
import Accelerate
import CoreMedia
import CoreMediaIO
import CoreVideo
import IOKit.audio
import os.log

/// One P.A.W. virtual camera device with a source stream (extension -> camera
/// apps) and a sink stream (feeder -> extension).
///
/// All mutable state is confined to the private serial `queue`. Methods called
/// by CoreMediaIO from arbitrary threads hop onto it with `queue.sync`, and all
/// stream sends, timers and consume re-arming happen on it, so stream state and
/// the relay are serialized without locks.
final class PhoneAsWebcamDeviceSource: NSObject, CMIOExtensionDeviceSource {
    private(set) var device: CMIOExtensionDevice!
    let index: Int
    let localizedName: String
    let cameraCount: Int

    private let queue: DispatchQueue
    private let formatDescriptions: [CMFormatDescription]
    private let bufferPools: [CVPixelBufferPool?]
    private let streamFormats: [CMIOExtensionStreamFormat]
    private let bufferAuxAttributes: CFDictionary
    private var sourceStream: PhoneAsWebcamSourceStream!
    private var sinkStream: PhoneAsWebcamSinkStream!

    // MARK: State confined to `queue`

    private var sourceFormatIndex = PhoneAsWebcamVideo.defaultFormatIndex
    private var sourceFrameDuration = PhoneAsWebcamVideo.defaultFrameDuration
    private var sinkFormatIndex = PhoneAsWebcamVideo.defaultFormatIndex
    private var sinkFrameDuration = PhoneAsWebcamVideo.defaultFrameDuration
    private var cameraCountPropertyValue: Int
    private var sourceClientCount = 0
    private var sinkStarted = false
    private var consumeGeneration: UInt64 = 0
    private var placeholderTimer: DispatchSourceTimer?
    private var lastSinkHostTimeNs: UInt64 = 0
    private var receivedFrames: UInt64 = 0
    private var forwardedFrames: UInt64 = 0
    private var scaledFrames: UInt64 = 0
    private var droppedFrames: UInt64 = 0
    private var lastPoolErrorLogNs: UInt64 = 0
    private var lastConsumeErrorLogNs: UInt64 = 0
    private var lastScaleErrorLogNs: UInt64 = 0

    // MARK: Init

    init?(index: Int, cameraCount: Int) {
        guard PhoneAsWebcamIdentifiers.deviceUUIDs.indices.contains(index),
              let deviceUUID = UUID(uuidString: PhoneAsWebcamIdentifiers.deviceUUIDs[index]),
              let sourceUUID = UUID(uuidString: PhoneAsWebcamIdentifiers.sourceStreamUUIDs[index]),
              let sinkUUID = UUID(uuidString: PhoneAsWebcamIdentifiers.sinkStreamUUIDs[index]) else {
            return nil
        }

        var descriptions: [CMFormatDescription] = []
        var pools: [CVPixelBufferPool?] = []
        var formats: [CMIOExtensionStreamFormat] = []
        for format in PhoneAsWebcamVideo.formats {
            guard let description = PhoneAsWebcamDeviceSource.makeFormatDescription(width: format.width, height: format.height) else {
                log.error("device \(index): failed to create format description \(format.width)x\(format.height)")
                return nil
            }
            let pool = PhoneAsWebcamDeviceSource.makeBufferPool(width: format.width, height: format.height)
            if pool == nil {
                log.error("device \(index): failed to create buffer pool \(format.width)x\(format.height)")
            }
            descriptions.append(description)
            pools.append(pool)
            formats.append(CMIOExtensionStreamFormat(
                formatDescription: description,
                maxFrameDuration: PhoneAsWebcamVideo.maxFrameDuration,
                minFrameDuration: PhoneAsWebcamVideo.minFrameDuration,
                validFrameDurations: PhoneAsWebcamVideo.validFrameDurations
            ))
        }

        self.index = index
        self.localizedName = PhoneAsWebcamIdentifiers.deviceNames[min(index, PhoneAsWebcamIdentifiers.deviceNames.count - 1)]
        self.cameraCount = cameraCount
        self.cameraCountPropertyValue = cameraCount
        self.queue = DispatchQueue(
            label: "dev.phoneaswebcam.camera-extension.device.\(index)",
            qos: .userInteractive
        )
        self.formatDescriptions = descriptions
        self.bufferPools = pools
        self.streamFormats = formats
        let auxAttributes: [String: Any] = [
            kCVPixelBufferPoolAllocationThresholdKey as String: PhoneAsWebcamVideo.bufferPoolAllocationThreshold,
        ]
        self.bufferAuxAttributes = auxAttributes as CFDictionary
        super.init()

        self.device = CMIOExtensionDevice(
            localizedName: localizedName,
            deviceID: deviceUUID,
            legacyDeviceID: deviceUUID.uuidString,
            source: self
        )
        self.sourceStream = PhoneAsWebcamSourceStream(
            deviceSource: self,
            streamID: sourceUUID,
            formats: formats,
            queue: queue
        )
        self.sinkStream = PhoneAsWebcamSinkStream(
            deviceSource: self,
            streamID: sinkUUID,
            formats: formats,
            queue: queue
        )

        do {
            try device.addStream(sourceStream.stream)
            try device.addStream(sinkStream.stream)
        } catch {
            log.error("device \(index): addStream failed: \(error.localizedDescription)")
            return nil
        }
    }

    // MARK: Format / pool helpers

    private static func makeFormatDescription(width: Int32, height: Int32) -> CMFormatDescription? {
        var description: CMFormatDescription?
        let status = CMVideoFormatDescriptionCreate(
            allocator: kCFAllocatorDefault,
            codecType: PhoneAsWebcamVideo.pixelFormat,
            width: width,
            height: height,
            extensions: nil,
            formatDescriptionOut: &description
        )
        guard status == noErr else { return nil }
        return description
    }

    private static func makeBufferPool(width: Int32, height: Int32) -> CVPixelBufferPool? {
        let ioSurfaceProperties: [String: Any] = [:]
        let attributes: [String: Any] = [
            kCVPixelBufferWidthKey as String: Int(width),
            kCVPixelBufferHeightKey as String: Int(height),
            kCVPixelBufferPixelFormatTypeKey as String: PhoneAsWebcamVideo.pixelFormat,
            kCVPixelBufferIOSurfacePropertiesKey as String: ioSurfaceProperties,
        ]
        var pool: CVPixelBufferPool?
        let status = CVPixelBufferPoolCreate(kCFAllocatorDefault, nil, attributes as CFDictionary, &pool)
        guard status == kCVReturnSuccess else { return nil }
        return pool
    }

    private static func hostTimeNanoseconds() -> UInt64 {
        let now = CMClockGetTime(CMClockGetHostTimeClock())
        let seconds = CMTimeGetSeconds(now)
        guard seconds.isFinite, seconds > 0 else { return 0 }
        return UInt64(seconds * 1_000_000_000.0)
    }

    private static func isSupportedFrameDuration(_ duration: CMTime) -> Bool {
        guard duration.isValid, !duration.isIndefinite else { return false }
        let seconds = CMTimeGetSeconds(duration)
        guard seconds.isFinite else { return false }
        return seconds >= (1.0 / 60.0) * 0.999 && seconds <= (1.0 / 30.0) * 1.001
    }

    // MARK: Device source

    var availableProperties: Set<CMIOExtensionProperty> {
        [.deviceTransportType, .deviceModel, PhoneAsWebcamCustomProperties.cameraCount]
    }

    func deviceProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionDeviceProperties {
        let deviceProperties = CMIOExtensionDeviceProperties(dictionary: [:])
        if properties.contains(.deviceTransportType) {
            deviceProperties.transportType = kIOAudioDeviceTransportTypeVirtual
        }
        if properties.contains(.deviceModel) {
            deviceProperties.model = localizedName
        }
        if properties.contains(PhoneAsWebcamCustomProperties.cameraCount) {
            let count = queue.sync { cameraCountPropertyValue }
            deviceProperties.setPropertyState(
                CMIOExtensionPropertyState(value: NSNumber(value: count)),
                forProperty: PhoneAsWebcamCustomProperties.cameraCount
            )
        }
        return deviceProperties
    }

    func setDeviceProperties(_ deviceProperties: CMIOExtensionDeviceProperties) throws {
        if let state = deviceProperties.propertiesDictionary[PhoneAsWebcamCustomProperties.cameraCount],
           let number = state.value as? NSNumber {
            let clamped = max(1, min(PhoneAsWebcamIdentifiers.deviceNames.count, number.intValue))
            queue.sync {
                cameraCountPropertyValue = clamped
            }
        }
    }

    // MARK: Stream property accessors (called on `queue` via queue.sync)

    func sourceStreamStateLocked() -> (activeFormatIndex: Int, frameDuration: CMTime) {
        (sourceFormatIndex, sourceFrameDuration)
    }

    func sinkStreamStateLocked() -> (activeFormatIndex: Int, frameDuration: CMTime, sinkStarted: Bool) {
        (sinkFormatIndex, sinkFrameDuration, sinkStarted)
    }

    func setSourceStreamPropertiesLocked(activeFormatIndex: Int?, frameDuration: CMTime?) {
        if let activeFormatIndex, PhoneAsWebcamVideo.formatIndexRange.contains(activeFormatIndex) {
            sourceFormatIndex = activeFormatIndex
        }
        if let frameDuration, PhoneAsWebcamDeviceSource.isSupportedFrameDuration(frameDuration) {
            sourceFrameDuration = frameDuration
        }
    }

    func setSinkStreamPropertiesLocked(activeFormatIndex: Int?, frameDuration: CMTime?) {
        if let activeFormatIndex, PhoneAsWebcamVideo.formatIndexRange.contains(activeFormatIndex) {
            sinkFormatIndex = activeFormatIndex
        }
        if let frameDuration, PhoneAsWebcamDeviceSource.isSupportedFrameDuration(frameDuration) {
            sinkFrameDuration = frameDuration
        }
    }

    // MARK: Source stream lifecycle / placeholder timer

    func sourceStreamStartedLocked() {
        sourceClientCount += 1
        if sourceClientCount == 1 {
            startPlaceholderTimerLocked()
        }
    }

    func sourceStreamStoppedLocked() {
        if sourceClientCount > 0 {
            sourceClientCount -= 1
        }
        if sourceClientCount == 0 {
            stopPlaceholderTimerLocked()
        }
    }

    private func startPlaceholderTimerLocked() {
        guard placeholderTimer == nil else { return }
        let timer = DispatchSource.makeTimerSource(flags: [.strict], queue: queue)
        timer.schedule(
            deadline: .now(),
            repeating: .nanoseconds(Int(PhoneAsWebcamVideo.placeholderFrameIntervalNs)),
            leeway: .milliseconds(1)
        )
        timer.setEventHandler { [weak self] in
            self?.placeholderTickLocked()
        }
        placeholderTimer = timer
        timer.resume()
    }

    private func stopPlaceholderTimerLocked() {
        placeholderTimer?.cancel()
        placeholderTimer = nil
    }

    private func placeholderTickLocked() {
        guard sourceClientCount > 0, let sourceStream = sourceStream, sourceStream.stream != nil else { return }
        let now = PhoneAsWebcamDeviceSource.hostTimeNanoseconds()
        if sinkStarted, lastSinkHostTimeNs != 0, now >= lastSinkHostTimeNs,
           now - lastSinkHostTimeNs < PhoneAsWebcamVideo.sinkFrameFreshnessNs {
            // Live sink frames are flowing; they are forwarded on arrival.
            return
        }

        let formatIndex = sourceFormatIndex
        guard bufferPools.indices.contains(formatIndex), let pool = bufferPools[formatIndex] else { return }
        var pixelBuffer: CVPixelBuffer?
        let status = CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(
            kCFAllocatorDefault,
            pool,
            bufferAuxAttributes,
            &pixelBuffer
        )
        guard status == kCVReturnSuccess, let buffer = pixelBuffer else {
            if status != kCVReturnWouldExceedAllocationThreshold {
                logPoolErrorThrottledLocked("placeholder buffer pool exhausted or failed (status \(status))")
            }
            return
        }

        PhoneAsWebcamPlaceholderRenderer.draw(into: buffer, text: PhoneAsWebcamVideo.placeholderText)
        sendPixelBufferLocked(buffer, formatIndex: formatIndex, hostTimeNs: now, on: sourceStream.stream)
    }

    // MARK: Sink stream lifecycle / consume loop

    func sinkStreamStartedLocked(client: CMIOExtensionClient) {
        sinkStarted = true
        consumeGeneration &+= 1
        let generation = consumeGeneration
        armConsumeLocked(client: client, generation: generation)
    }

    func sinkStreamStoppedLocked() {
        sinkStarted = false
        consumeGeneration &+= 1
        lastSinkHostTimeNs = 0
    }

    private func armConsumeLocked(client: CMIOExtensionClient, generation: UInt64) {
        guard sinkStarted, generation == consumeGeneration, let sink = sinkStream else { return }
        sink.stream.consumeSampleBuffer(from: client) { [weak self] sampleBuffer, sequenceNumber, discontinuity, hasMoreSampleBuffers, error in
            guard let self else { return }
            self.queue.async {
                self.handleConsumedSampleBufferLocked(
                    sampleBuffer,
                    sequenceNumber: sequenceNumber,
                    discontinuity: discontinuity,
                    hasMoreSampleBuffers: hasMoreSampleBuffers,
                    error: error,
                    client: client,
                    generation: generation
                )
            }
        }
    }

    private func handleConsumedSampleBufferLocked(
        _ sampleBuffer: CMSampleBuffer?,
        sequenceNumber: UInt64,
        discontinuity: CMIOExtensionStream.DiscontinuityFlags,
        hasMoreSampleBuffers: Bool,
        error: Error?,
        client: CMIOExtensionClient,
        generation: UInt64
    ) {
        guard sinkStarted, generation == consumeGeneration else { return }

        if let sampleBuffer {
            relaySinkSampleBufferLocked(
                sampleBuffer,
                sequenceNumber: sequenceNumber
            )
            armConsumeLocked(client: client, generation: generation)
            return
        }

        if let error {
            logConsumeErrorThrottledLocked("sink consume failed: \(error.localizedDescription)")
        }
        // Empty result (or error): pause briefly before re-arming instead of spinning.
        let delayMs = hasMoreSampleBuffers ? PhoneAsWebcamVideo.moreBuffersRetryMs : PhoneAsWebcamVideo.emptyConsumeRetryMs
        queue.asyncAfter(deadline: .now() + .milliseconds(delayMs)) { [weak self] in
            guard let self else { return }
            self.armConsumeLocked(client: client, generation: generation)
        }
    }

    private func relaySinkSampleBufferLocked(
        _ sampleBuffer: CMSampleBuffer,
        sequenceNumber: UInt64
    ) {
        let now = PhoneAsWebcamDeviceSource.hostTimeNanoseconds()
        lastSinkHostTimeNs = now
        receivedFrames &+= 1
        guard let sink = sinkStream else { return }

        if sourceClientCount > 0, let source = sourceStream?.stream {
            if let imageBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) {
                let sourceWidth = CVPixelBufferGetWidth(imageBuffer)
                let sourceHeight = CVPixelBufferGetHeight(imageBuffer)
                let sourcePixelFormat = CVPixelBufferGetPixelFormatType(imageBuffer)
                let targetIndex = sourceFormatIndex
                let target = PhoneAsWebcamVideo.formats[targetIndex]

                if sourceWidth == Int(target.width),
                   sourceHeight == Int(target.height),
                   sourcePixelFormat == PhoneAsWebcamVideo.pixelFormat {
                    // Same geometry and pixel format: pass the sample buffer through unchanged.
                    source.send(sampleBuffer, discontinuity: [], hostTimeInNanoseconds: now)
                    forwardedFrames &+= 1
                } else if let converted = makeScaledSampleBufferLocked(
                    from: imageBuffer,
                    sourceWidth: sourceWidth,
                    sourceHeight: sourceHeight,
                    sourcePixelFormat: sourcePixelFormat,
                    targetIndex: targetIndex,
                    hostTimeNs: now
                ) {
                    source.send(converted, discontinuity: [], hostTimeInNanoseconds: now)
                    scaledFrames &+= 1
                } else {
                    droppedFrames &+= 1
                    logScaleErrorThrottledLocked(
                        "unable to scale sink frame \(sourceWidth)x\(sourceHeight) (format \(sourcePixelFormat)) to \(target.width)x\(target.height)"
                    )
                }
            } else {
                droppedFrames &+= 1
                logScaleErrorThrottledLocked("sink sample buffer carries no image buffer")
            }
        }

        // Always acknowledge the producer's buffer so its queue drains, even when
        // no camera app is currently reading the source stream.
        sink.stream.notifyScheduledOutputChanged(
            CMIOExtensionScheduledOutput(sequenceNumber: sequenceNumber, hostTimeInNanoseconds: now)
        )

        if receivedFrames == 1 || receivedFrames % 300 == 0 {
            log.info("device \(self.index): sink frames=\(self.receivedFrames) forwarded=\(self.forwardedFrames) scaled=\(self.scaledFrames) dropped=\(self.droppedFrames)")
        }
    }

    // MARK: Pixel conversion (aspect-fill scale into the active source format)

    private func makeScaledSampleBufferLocked(
        from source: CVPixelBuffer,
        sourceWidth: Int,
        sourceHeight: Int,
        sourcePixelFormat: OSType,
        targetIndex: Int,
        hostTimeNs: UInt64
    ) -> CMSampleBuffer? {
        // vImage only handles the BGRA input contract here; anything else is dropped.
        guard sourcePixelFormat == PhoneAsWebcamVideo.pixelFormat,
              sourceWidth > 0, sourceHeight > 0,
              PhoneAsWebcamVideo.formats.indices.contains(targetIndex),
              bufferPools.indices.contains(targetIndex),
              let pool = bufferPools[targetIndex] else { return nil }

        let target = PhoneAsWebcamVideo.formats[targetIndex]
        let destWidth = Int(target.width)
        let destHeight = Int(target.height)

        var destination: CVPixelBuffer?
        let poolStatus = CVPixelBufferPoolCreatePixelBufferWithAuxAttributes(
            kCFAllocatorDefault,
            pool,
            bufferAuxAttributes,
            &destination
        )
        guard poolStatus == kCVReturnSuccess, let destBuffer = destination else {
            if poolStatus != kCVReturnWouldExceedAllocationThreshold {
                logScaleErrorThrottledLocked("scaled-frame buffer pool unavailable (status \(poolStatus))")
            }
            return nil
        }

        let readLock = CVPixelBufferLockBaseAddress(source, .readOnly)
        guard readLock == kCVReturnSuccess else { return nil }
        let writeLock = CVPixelBufferLockBaseAddress(destBuffer, [])
        guard writeLock == kCVReturnSuccess else {
            CVPixelBufferUnlockBaseAddress(source, .readOnly)
            return nil
        }

        var didScale = false
        if let sourceBase = CVPixelBufferGetBaseAddress(source),
           let destBase = CVPixelBufferGetBaseAddress(destBuffer) {
            let sourceRowBytes = CVPixelBufferGetBytesPerRow(source)
            let destRowBytes = CVPixelBufferGetBytesPerRow(destBuffer)
            if sourceRowBytes >= sourceWidth * 4, destRowBytes >= destWidth * 4 {
                // Aspect-fill: pick the largest centered source rectangle with the
                // destination aspect ratio, then scale it to the full destination.
                let scale = max(CGFloat(destWidth) / CGFloat(sourceWidth), CGFloat(destHeight) / CGFloat(sourceHeight))
                let cropWidth = max(1, min(sourceWidth, Int((CGFloat(destWidth) / scale).rounded())))
                let cropHeight = max(1, min(sourceHeight, Int((CGFloat(destHeight) / scale).rounded())))
                let cropX = (sourceWidth - cropWidth) / 2
                let cropY = (sourceHeight - cropHeight) / 2

                var sourceVImage = vImage_Buffer(
                    data: sourceBase.advanced(by: cropY * sourceRowBytes + cropX * 4),
                    height: vImagePixelCount(cropHeight),
                    width: vImagePixelCount(cropWidth),
                    rowBytes: sourceRowBytes
                )
                var destVImage = vImage_Buffer(
                    data: destBase,
                    height: vImagePixelCount(destHeight),
                    width: vImagePixelCount(destWidth),
                    rowBytes: destRowBytes
                )
                // vImage ignores channel order for scaling, so BGRA works with the
                // ARGB8888 variant. A nil temp buffer lets vImage manage scratch memory.
                let scaleError = vImageScale_ARGB8888(
                    &sourceVImage,
                    &destVImage,
                    nil,
                    vImage_Flags(kvImageNoFlags)
                )
                if scaleError == kvImageNoError {
                    didScale = true
                } else {
                    logScaleErrorThrottledLocked("vImageScale_ARGB8888 failed (error \(scaleError))")
                }
            }
        }

        // Unlock before wrapping the destination buffer in a sample buffer.
        CVPixelBufferUnlockBaseAddress(destBuffer, [])
        CVPixelBufferUnlockBaseAddress(source, .readOnly)
        guard didScale else { return nil }

        return makeSampleBufferLocked(
            pixelBuffer: destBuffer,
            formatDescription: formatDescriptions[targetIndex],
            duration: sourceFrameDuration,
            hostTimeNs: hostTimeNs
        )
    }

    // MARK: Sample buffer creation / send

    private func makeSampleBufferLocked(
        pixelBuffer: CVPixelBuffer,
        formatDescription: CMFormatDescription,
        duration: CMTime,
        hostTimeNs: UInt64
    ) -> CMSampleBuffer? {
        let presentationTime = CMTime(value: Int64(clamping: hostTimeNs), timescale: 1_000_000_000)
        var timing = CMSampleTimingInfo(
            duration: duration,
            presentationTimeStamp: presentationTime,
            decodeTimeStamp: .invalid
        )
        var sampleBuffer: CMSampleBuffer?
        let status = CMSampleBufferCreateForImageBuffer(
            allocator: kCFAllocatorDefault,
            imageBuffer: pixelBuffer,
            dataReady: true,
            makeDataReadyCallback: nil,
            refcon: nil,
            formatDescription: formatDescription,
            sampleTiming: &timing,
            sampleBufferOut: &sampleBuffer
        )
        guard status == noErr else {
            logScaleErrorThrottledLocked("CMSampleBufferCreateForImageBuffer failed (status \(status))")
            return nil
        }
        return sampleBuffer
    }

    private func sendPixelBufferLocked(
        _ pixelBuffer: CVPixelBuffer,
        formatIndex: Int,
        hostTimeNs: UInt64,
        on stream: CMIOExtensionStream
    ) {
        guard formatDescriptions.indices.contains(formatIndex) else { return }
        guard let sampleBuffer = makeSampleBufferLocked(
            pixelBuffer: pixelBuffer,
            formatDescription: formatDescriptions[formatIndex],
            duration: sourceFrameDuration,
            hostTimeNs: hostTimeNs
        ) else { return }
        stream.send(sampleBuffer, discontinuity: [], hostTimeInNanoseconds: hostTimeNs)
    }

    // MARK: Throttled logging

    private func logPoolErrorThrottledLocked(_ message: String) {
        let now = PhoneAsWebcamDeviceSource.hostTimeNanoseconds()
        if now >= lastPoolErrorLogNs, now - lastPoolErrorLogNs < 2_000_000_000 { return }
        lastPoolErrorLogNs = now
        log.error("device \(self.index): \(message)")
    }

    private func logConsumeErrorThrottledLocked(_ message: String) {
        let now = PhoneAsWebcamDeviceSource.hostTimeNanoseconds()
        if now >= lastConsumeErrorLogNs, now - lastConsumeErrorLogNs < 2_000_000_000 { return }
        lastConsumeErrorLogNs = now
        log.error("device \(self.index): \(message)")
    }

    private func logScaleErrorThrottledLocked(_ message: String) {
        let now = PhoneAsWebcamDeviceSource.hostTimeNanoseconds()
        if now >= lastScaleErrorLogNs, now - lastScaleErrorLogNs < 2_000_000_000 { return }
        lastScaleErrorLogNs = now
        log.error("device \(self.index): \(message)")
    }

    // MARK: Termination

    /// Stops timers and invalidates any in-flight consume loop before exit.
    func prepareForTermination() {
        queue.sync {
            stopPlaceholderTimerLocked()
            sourceClientCount = 0
            sinkStarted = false
            consumeGeneration &+= 1
        }
    }
}
