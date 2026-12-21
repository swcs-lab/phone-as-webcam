import Foundation
import CoreMedia
import CoreVideo

/// Creates IOSurface-backed BGRA CVPixelBuffers and wraps them in CMSampleBuffers
/// stamped with the host clock. Format descriptions and buffer pools are cached
/// per frame geometry on the calling (main) thread.
final class FrameFactory {
    private struct Entry {
        let formatDescription: CMFormatDescription
        let pool: CVPixelBufferPool
    }

    private var entries: [String: Entry] = [:]

    private static func key(width: Int, height: Int) -> String {
        "\(width)x\(height)"
    }

    private func entry(width: Int, height: Int) -> Entry? {
        let cacheKey = FrameFactory.key(width: width, height: height)
        if let existing = entries[cacheKey] {
            return existing
        }

        var description: CMFormatDescription?
        let descriptionStatus = CMVideoFormatDescriptionCreate(
            allocator: kCFAllocatorDefault,
            codecType: kCVPixelFormatType_32BGRA,
            width: Int32(width),
            height: Int32(height),
            extensions: nil,
            formatDescriptionOut: &description
        )
        guard descriptionStatus == noErr, let formatDescription = description else {
            return nil
        }

        let ioSurfaceProperties: [String: Any] = [:]
        let attributes: [String: Any] = [
            kCVPixelBufferWidthKey as String: width,
            kCVPixelBufferHeightKey as String: height,
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey as String: ioSurfaceProperties,
            kCVPixelBufferCGImageCompatibilityKey as String: true,
        ]
        var pool: CVPixelBufferPool?
        let poolStatus = CVPixelBufferPoolCreate(kCFAllocatorDefault, nil, attributes as CFDictionary, &pool)
        guard poolStatus == kCVReturnSuccess, let bufferPool = pool else {
            return nil
        }

        let newEntry = Entry(formatDescription: formatDescription, pool: bufferPool)
        entries[cacheKey] = newEntry
        return newEntry
    }

    /// Converts one NV12 frame to BGRA into a pooled IOSurface-backed pixel
    /// buffer and returns it wrapped in a host-clock-stamped sample buffer.
    func makeSampleBuffer(nv12: [UInt8], width: Int, height: Int, fps: Int) -> CMSampleBuffer? {
        guard width > 0, height > 0, width % 2 == 0, height % 2 == 0,
              nv12.count >= width * height * 3 / 2,
              let entry = entry(width: width, height: height) else {
            return nil
        }

        var pixelBuffer: CVPixelBuffer?
        let createStatus = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, entry.pool, &pixelBuffer)
        guard createStatus == kCVReturnSuccess, let buffer = pixelBuffer else {
            return nil
        }

        guard CVPixelBufferLockBaseAddress(buffer, []) == kCVReturnSuccess else { return nil }
        let bufferWidth = CVPixelBufferGetWidth(buffer)
        let bufferHeight = CVPixelBufferGetHeight(buffer)
        let rowBytes = CVPixelBufferGetBytesPerRow(buffer)
        guard bufferWidth == width, bufferHeight == height, rowBytes >= width * 4,
              let baseAddress = CVPixelBufferGetBaseAddress(buffer) else {
            CVPixelBufferUnlockBaseAddress(buffer, [])
            return nil
        }
        Nv12ToBgra.convert(
            nv12: nv12,
            width: width,
            height: height,
            destination: baseAddress.assumingMemoryBound(to: UInt8.self),
            destinationRowBytes: rowBytes
        )
        CVPixelBufferUnlockBaseAddress(buffer, [])

        let hostTime = CMClockGetTime(CMClockGetHostTimeClock())
        var timing = CMSampleTimingInfo(
            duration: CMTime(value: 1, timescale: Int32(max(1, fps))),
            presentationTimeStamp: hostTime,
            decodeTimeStamp: .invalid
        )
        var sampleBuffer: CMSampleBuffer?
        let sampleStatus = CMSampleBufferCreateForImageBuffer(
            allocator: kCFAllocatorDefault,
            imageBuffer: buffer,
            dataReady: true,
            makeDataReadyCallback: nil,
            refcon: nil,
            formatDescription: entry.formatDescription,
            sampleTiming: &timing,
            sampleBufferOut: &sampleBuffer
        )
        guard sampleStatus == noErr else { return nil }
        return sampleBuffer
    }
}
