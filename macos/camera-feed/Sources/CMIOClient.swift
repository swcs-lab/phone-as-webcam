import Foundation
import CoreMedia
import CoreMediaIO

/// Legacy CoreMediaIO C-API client for the P.A.W. camera extension's sink
/// stream. Finds the device by UID, selects the sink stream, obtains its buffer
/// queue with `CMIOStreamCopyBufferQueue`, starts it with `CMIODeviceStartStream`
/// and enqueues host-clock-stamped CMSampleBuffers into the CMSimpleQueue.
final class CMIOClient {
    struct StreamInfo {
        let id: CMIOObjectID
        let name: String
        let direction: UInt32?
        let isVideo: Bool
    }

    enum EnqueueResult {
        case enqueued
        case queueFull
        case failed
    }

    private static let queueFullStatus: OSStatus = -12773 // kCMSimpleQueueError_QueueIsFull

    let targetUID: String
    let preferredSinkName: String

    private(set) var deviceID: CMIOObjectID = 0
    private(set) var sinkStreamID: CMIOObjectID = 0
    private(set) var selectedStreamName = ""
    private(set) var lastStartFailure = ""
    private(set) var streamSummary = ""
    private var sinkQueue: CMSimpleQueue?

    init(targetUID: String, preferredSinkName: String) {
        self.targetUID = targetUID
        self.preferredSinkName = preferredSinkName
    }

    deinit {
        stop()
    }

    var isAttached: Bool {
        sinkQueue != nil && deviceID != 0 && sinkStreamID != 0
    }

    // MARK: Attach / detach

    /// Finds the device and sink stream, copies the buffer queue and starts the
    /// sink stream. Returns false (with `lastStartFailure` set) when anything is
    /// missing or fails; the caller retries later.
    @discardableResult
    func start() -> Bool {
        stop()
        lastStartFailure = ""
        streamSummary = ""

        guard let device = CMIOClient.findDevice(uid: targetUID) else {
            lastStartFailure = "device \(targetUID) not found"
            return false
        }
        let candidates = CMIOClient.streamCandidates(of: device)
        streamSummary = CMIOClient.describe(candidates)
        guard let sink = CMIOClient.chooseSinkStream(from: candidates, preferredName: preferredSinkName) else {
            lastStartFailure = "device \(targetUID) exposes no streams"
            return false
        }

        var queueRef: Unmanaged<CMSimpleQueue>?
        // Must pass a non-nil queue-altered callback: with a nil proc,
        // CMIOStreamCopyBufferQueue returns noErr but leaves the queue nil.
        let alteredProc: CMIODeviceStreamQueueAlteredProc = { _, _, _ in }
        let copyStatus = CMIOStreamCopyBufferQueue(sink.id, alteredProc, nil, &queueRef)
        guard copyStatus == noErr, let queueUnmanaged = queueRef else {
            lastStartFailure = "CMIOStreamCopyBufferQueue failed (OSStatus \(copyStatus))"
            return false
        }
        let queue = queueUnmanaged.takeRetainedValue()

        let startStatus = CMIODeviceStartStream(device, sink.id)
        guard startStatus == noErr else {
            lastStartFailure = "CMIODeviceStartStream failed (OSStatus \(startStatus)) on stream '\(sink.name)'"
            return false
        }

        deviceID = device
        sinkStreamID = sink.id
        selectedStreamName = sink.name
        sinkQueue = queue
        return true
    }

    func stop() {
        if deviceID != 0, sinkStreamID != 0 {
            _ = CMIODeviceStopStream(deviceID, sinkStreamID)
        }
        sinkQueue = nil
        deviceID = 0
        sinkStreamID = 0
        selectedStreamName = ""
    }

    // MARK: Frames

    /// Enqueues one sample buffer without blocking. A full queue drops the frame.
    func enqueue(_ sampleBuffer: CMSampleBuffer) -> EnqueueResult {
        guard let queue = sinkQueue else { return .failed }
        guard CMSimpleQueueGetCount(queue) < CMSimpleQueueGetCapacity(queue) else {
            return .queueFull
        }
        // CMSimpleQueueEnqueue takes ownership of a +1 reference; CoreMediaIO
        // releases it after handing the buffer to the extension.
        let retained = Unmanaged.passRetained(sampleBuffer).toOpaque()
        let status = CMSimpleQueueEnqueue(queue, element: retained)
        if status != noErr {
            // The queue did not take ownership; drop our extra reference.
            Unmanaged<CMSampleBuffer>.fromOpaque(retained).release()
            return status == CMIOClient.queueFullStatus ? .queueFull : .failed
        }
        return .enqueued
    }

    // MARK: Discovery

    static func findDevice(uid: String) -> CMIOObjectID? {
        let devices = idArray(CMIOObjectID(kCMIOObjectSystemObject), kCMIOHardwarePropertyDevices)
        for device in devices {
            if let value = stringProperty(device, kCMIODevicePropertyDeviceUID),
               value.caseInsensitiveCompare(uid) == .orderedSame {
                return device
            }
        }
        return nil
    }

    static func streamCandidates(of device: CMIOObjectID) -> [StreamInfo] {
        let streams = idArray(device, kCMIODevicePropertyStreams)
        var result: [StreamInfo] = []
        for stream in streams {
            let name = stringProperty(stream, kCMIOObjectPropertyName) ?? ""
            let direction = uint32Property(stream, kCMIOStreamPropertyDirection)
            var isVideo = false
            if let format = formatDescription(of: stream) {
                isVideo = CMFormatDescriptionGetMediaType(format) == kCMMediaType_Video
            }
            result.append(StreamInfo(id: stream, name: name, direction: direction, isVideo: isVideo))
        }
        return result
    }

    /// Picks the sink (host -> extension) stream.
    ///
    /// CoreMediaIO's client-visible `kCMIOStreamPropertyDirection` is relative to
    /// the host, not the `CMIOExtensionStream.Direction` raw value: a source
    /// stream (extension -> camera apps) reports 1 ("input") and a sink stream
    /// (host -> extension) reports 0 ("output"), matching the CMIOHardwareStream
    /// header comment ("0 means output stream, 1 means input stream"). Select by
    /// the registered stream name first, then fall back to direction 0 on video
    /// streams, and only then to any remaining stream.
    static func chooseSinkStream(from candidates: [StreamInfo], preferredName: String) -> StreamInfo? {
        if let exact = candidates.first(where: { $0.name == preferredName }) {
            return exact
        }
        if let named = candidates.first(where: { $0.name.lowercased().contains("sink") }) {
            return named
        }
        if let outputVideo = candidates.first(where: { $0.isVideo && $0.direction == 0 }) {
            return outputVideo
        }
        if let output = candidates.first(where: { $0.direction == 0 }) {
            return output
        }
        if let video = candidates.first(where: { $0.isVideo }) {
            return video
        }
        return candidates.last
    }

    static func describe(_ candidates: [StreamInfo]) -> String {
        candidates.map { candidate in
            let direction = candidate.direction.map(String.init) ?? "?"
            return "'\(candidate.name)'(id=\(candidate.id),dir=\(direction),video=\(candidate.isVideo))"
        }.joined(separator: ", ")
    }

    // MARK: CMIO property helpers

    private static func propertyAddress(_ selector: Int) -> CMIOObjectPropertyAddress {
        CMIOObjectPropertyAddress(
            mSelector: CMIOObjectPropertySelector(selector),
            mScope: CMIOObjectPropertyScope(kCMIOObjectPropertyScopeGlobal),
            mElement: CMIOObjectPropertyElement(kCMIOObjectPropertyElementMain)
        )
    }

    private static func idArray(_ object: CMIOObjectID, _ selector: Int) -> [CMIOObjectID] {
        var address = propertyAddress(selector)
        var dataSize: UInt32 = 0
        guard CMIOObjectGetPropertyDataSize(object, &address, 0, nil, &dataSize) == noErr, dataSize > 0 else {
            return []
        }
        let capacity = Int(dataSize) / MemoryLayout<CMIOObjectID>.size
        guard capacity > 0 else { return [] }
        var ids = [CMIOObjectID](repeating: 0, count: capacity)
        var dataUsed: UInt32 = 0
        let status = ids.withUnsafeMutableBufferPointer { buffer in
            CMIOObjectGetPropertyData(object, &address, 0, nil, dataSize, &dataUsed, buffer.baseAddress!)
        }
        guard status == noErr else { return [] }
        let usedCount = min(capacity, Int(dataUsed) / MemoryLayout<CMIOObjectID>.size)
        return Array(ids.prefix(usedCount))
    }

    private static func stringProperty(_ object: CMIOObjectID, _ selector: Int) -> String? {
        var address = propertyAddress(selector)
        var dataSize: UInt32 = 0
        guard CMIOObjectGetPropertyDataSize(object, &address, 0, nil, &dataSize) == noErr,
              dataSize >= UInt32(MemoryLayout<Unmanaged<CFString>?>.size) else {
            return nil
        }
        var dataUsed: UInt32 = 0
        var value: Unmanaged<CFString>?
        let status = withUnsafeMutablePointer(to: &value) { pointer in
            CMIOObjectGetPropertyData(object, &address, 0, nil, dataSize, &dataUsed, pointer)
        }
        guard status == noErr, let value = value else { return nil }
        return value.takeRetainedValue() as String
    }

    private static func uint32Property(_ object: CMIOObjectID, _ selector: Int) -> UInt32? {
        var address = propertyAddress(selector)
        var value: UInt32 = 0
        var dataUsed: UInt32 = 0
        let status = CMIOObjectGetPropertyData(
            object,
            &address,
            0,
            nil,
            UInt32(MemoryLayout<UInt32>.size),
            &dataUsed,
            &value
        )
        return status == noErr ? value : nil
    }

    private static func formatDescription(of stream: CMIOObjectID) -> CMFormatDescription? {
        var address = propertyAddress(kCMIOStreamPropertyFormatDescription)
        var dataUsed: UInt32 = 0
        var value: Unmanaged<CMFormatDescription>?
        let status = withUnsafeMutablePointer(to: &value) { pointer in
            CMIOObjectGetPropertyData(
                stream,
                &address,
                0,
                nil,
                UInt32(MemoryLayout<Unmanaged<CMFormatDescription>?>.size),
                &dataUsed,
                pointer
            )
        }
        guard status == noErr, let format = value else { return nil }
        return format.takeRetainedValue()
    }
}
