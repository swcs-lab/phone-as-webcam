import CoreGraphics
import Darwin
import Foundation

/// Read-only view of the host's triple-buffered NV12 shared-memory preview
/// mapping.
///
/// The layout and lock-free reader protocol mirror `ShmFrameReader` in
/// `crates/sinks/src/shm.rs`:
///
/// ```text
/// offset  size  field
/// 0       4     magic = 0x49524E46 ("IRNF")
/// 4       4     version = 1
/// 8       4     width (even)
/// 12      4     height (even)
/// 16      4     pixel_format (0 = NV12 tightly packed)
/// 20      4     slot_count (= 3)
/// 24      4     slot_size  (= width*height*3/2)
/// 28      4     slot_stride (slot_size rounded up to 64)
/// 32      4     slots_offset (= 64)
/// 36      4     reserved
/// 40      4     state: (middle << 2) | reader_slot
/// 44      4     reserved
/// 48..60 4x3    slot_seq[0..2] (0 = never published)
/// 60      4     reserved
/// 64      ...   slot[0..2], each slot_stride bytes
/// ```
///
/// The state word is only ever read or compare-exchanged through the C atomic
/// helpers in `paw_atomic.h`. The reader owns its local `readSlot`; every poll
/// swaps the shared middle slot with the local read slot, then copies that
/// slot when its sequence number (loaded with acquire ordering) is newer than
/// the last copied one.
///
/// The app opens the *preview* mapping (`/phone_as_webcam_preview_v1`) that
/// the host publishes while `--stdin-control` is active. The primary camera
/// mapping (`/phone_as_webcam_nv12_v1`) is reserved for the camera-feeder
/// helper (`paw-camera-feed`), which is its single reader.
final class ShmFrameSource {
    /// POSIX shared-memory name of the host's preview mapping.
    static let defaultMappingName = "/phone_as_webcam_preview_v1"

    private static let headerSize = 64
    private static let magic: UInt32 = 0x4952_4E46 // "IRNF" little-endian
    private static let version: UInt32 = 1
    private static let pixelFormatNV12: UInt32 = 0
    private static let slotCount: Int = 3
    private static let maxDimension: UInt32 = 8192

    private static let offMagic = 0
    private static let offVersion = 4
    private static let offWidth = 8
    private static let offHeight = 12
    private static let offPixelFormat = 16
    private static let offSlotCount = 20
    private static let offSlotSize = 24
    private static let offSlotStride = 28
    private static let offSlotsOffset = 32
    private static let offState = 40
    private static let offSlotSeqBase = 48

    private let mappingName: String

    private var base: UnsafeMutableRawPointer?
    private var mapLength: Int = 0
    private var mappedIdentity: (dev: dev_t, ino: ino_t)?

    private(set) var width: Int = 0
    private(set) var height: Int = 0
    private(set) var slotSize: Int = 0
    private(set) var slotStride: Int = 0
    private(set) var slotsOffset: Int = 0
    private var readSlot: UInt32 = 0
    private var lastSeq: UInt32 = 0

    init(mappingName: String = ShmFrameSource.defaultMappingName) {
        self.mappingName = mappingName
    }

    deinit {
        detach()
    }

    /// True while a validated mapping is attached.
    var isAttached: Bool { base != nil }

    // MARK: - Attach / detach

    /// Try to open, validate and map the shared-memory object. Returns true
    /// when a mapping is attached afterwards. Safe to call repeatedly; it is a
    /// no-op while already attached.
    @discardableResult
    func attachIfNeeded() -> Bool {
        if base != nil { return true }
        guard let fd = Self.openMapping(name: mappingName) else { return false }
        defer { Darwin.close(fd) }

        var st = stat()
        guard fstat(fd, &st) == 0 else { return false }
        guard st.st_size >= off_t(Self.headerSize) else { return false }
        let length = Int(st.st_size)

        guard let mapped = mmap(nil, length, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0),
              mapped != MAP_FAILED else { return false }
        let pointer = UnsafeMutableRawPointer(mapped)

        guard validateHeader(base: pointer, length: length) else {
            _ = munmap(pointer, length)
            return false
        }

        base = pointer
        mapLength = length
        mappedIdentity = (st.st_dev, st.st_ino)
        return true
    }

    /// Unmap the shared-memory object and forget all per-mapping reader state.
    func detach() {
        if let pointer = base {
            _ = munmap(pointer, mapLength)
        }
        base = nil
        mapLength = 0
        mappedIdentity = nil
        width = 0
        height = 0
        slotSize = 0
        slotStride = 0
        slotsOffset = 0
        readSlot = 0
        lastSeq = 0
    }

    /// True when the attached mapping is still the object registered under the
    /// mapping name. Returns false when the host unlinked it on exit or a
    /// restarted host created a fresh mapping under the same name; the caller
    /// should then `detach()` (and may attach again on a later poll).
    func isStillCurrent() -> Bool {
        guard base != nil, let identity = mappedIdentity else { return false }
        guard let fd = Self.openMapping(name: mappingName) else { return false }
        defer { Darwin.close(fd) }
        var st = stat()
        guard fstat(fd, &st) == 0 else { return false }
        return st.st_dev == identity.dev && st.st_ino == identity.ino
    }

    private static func openMapping(name: String) -> Int32? {
        let fd = name.withCString { shm_open($0, O_RDWR, 0) }
        return fd >= 0 ? fd : nil
    }

    // MARK: - Header validation

    private func validateHeader(base: UnsafeMutableRawPointer, length: Int) -> Bool {
        // Magic is published last by the writer with release ordering.
        guard Self.loadAcquire(base, Self.offMagic) == Self.magic else { return false }
        guard Self.loadRelaxed(base, Self.offVersion) == Self.version else { return false }

        let w = Self.loadRelaxed(base, Self.offWidth)
        let h = Self.loadRelaxed(base, Self.offHeight)
        guard w > 0, h > 0, w % 2 == 0, h % 2 == 0,
              w <= Self.maxDimension, h <= Self.maxDimension else { return false }
        guard Self.loadRelaxed(base, Self.offPixelFormat) == Self.pixelFormatNV12 else { return false }
        guard Int(Self.loadRelaxed(base, Self.offSlotCount)) == Self.slotCount else { return false }

        // Expected layout for this geometry (same arithmetic as ShmLayout::nv12).
        let pixels = UInt64(w) * UInt64(h)
        let expectedSlotSize = pixels + pixels / 2
        let expectedSlotStride = (expectedSlotSize + 63) & ~UInt64(63)
        guard expectedSlotSize <= UInt64(UInt32.max), expectedSlotStride <= UInt64(UInt32.max) else {
            return false
        }
        let headerSlotSize = UInt64(Self.loadRelaxed(base, Self.offSlotSize))
        let headerSlotStride = UInt64(Self.loadRelaxed(base, Self.offSlotStride))
        let headerSlotsOffset = Self.loadRelaxed(base, Self.offSlotsOffset)
        guard headerSlotSize == expectedSlotSize,
              headerSlotStride == expectedSlotStride,
              Int(headerSlotsOffset) == Self.headerSize else { return false }

        // Never read slots before the state word has been validated.
        let state = Self.loadAcquire(base, Self.offState)
        guard Self.isValidState(state) else { return false }

        // All three slots must lie completely inside the mapping.
        let required = UInt64(headerSlotsOffset) + expectedSlotStride * UInt64(Self.slotCount)
        guard required <= UInt64(length), required <= UInt64(Int.max) else { return false }

        width = Int(w)
        height = Int(h)
        slotSize = Int(expectedSlotSize)
        slotStride = Int(expectedSlotStride)
        slotsOffset = Int(headerSlotsOffset)
        readSlot = state & 0x3
        lastSeq = 0
        return true
    }

    private static func isValidState(_ state: UInt32) -> Bool {
        if (state & ~UInt32(0xF)) != 0 { return false }
        let middle = (state >> 2) & 0x3
        let reader = state & 0x3
        return middle < UInt32(slotCount) && reader < UInt32(slotCount) && middle != reader
    }

    private static func loadAcquire(_ base: UnsafeMutableRawPointer, _ offset: Int) -> UInt32 {
        let pointer = UnsafeRawPointer(base).advanced(by: offset).assumingMemoryBound(to: UInt32.self)
        return paw_atomic_load_u32(pointer)
    }

    private static func loadRelaxed(_ base: UnsafeMutableRawPointer, _ offset: Int) -> UInt32 {
        let pointer = UnsafeRawPointer(base).advanced(by: offset).assumingMemoryBound(to: UInt32.self)
        return paw_atomic_load_u32_relaxed(pointer)
    }

    private static func seqIsNewer(_ seq: UInt32, than last: UInt32) -> Bool {
        if seq == 0 { return false }
        if last == 0 { return true }
        let diff = seq &- last
        return diff != 0 && diff < 0x8000_0000
    }

    // MARK: - Reading

    /// Poll the triple buffer. Copies the newest complete NV12 frame (tightly
    /// packed, `width * height * 3 / 2` bytes) into `buffer` and returns its
    /// metadata, or returns nil when no newer frame is available, no mapping
    /// is attached, or the shared state is corrupt.
    func readLatest(into buffer: inout [UInt8]) -> (seq: UInt32, width: Int, height: Int)? {
        guard let base = base, mapLength >= Self.headerSize, slotSize > 0 else { return nil }

        let statePointer = UnsafeMutableRawPointer(base)
            .advanced(by: Self.offState)
            .assumingMemoryBound(to: UInt32.self)

        // Swap the shared middle slot with our local read slot (CAS loop).
        var newReadSlot: UInt32 = 0
        var swapped = false
        for _ in 0..<64 {
            let state = paw_atomic_load_u32(UnsafePointer(statePointer))
            guard Self.isValidState(state) else { return nil }
            let middle = (state >> 2) & 0x3
            let reader = state & 0x3
            guard reader == readSlot else { return nil }
            // New middle = old reader slot; new reader slot = old middle.
            let desired = (reader << 2) | middle
            var expected = state
            if paw_atomic_cas_u32(statePointer, &expected, desired) != 0 {
                newReadSlot = middle
                swapped = true
                break
            }
        }
        guard swapped else { return nil }
        readSlot = newReadSlot

        // Acquire the sequence number of the slot we now exclusively own.
        let seqPointer = UnsafeRawPointer(base)
            .advanced(by: Self.offSlotSeqBase + Int(newReadSlot) * MemoryLayout<UInt32>.size)
            .assumingMemoryBound(to: UInt32.self)
        let seq = paw_atomic_load_u32(seqPointer)
        guard Self.seqIsNewer(seq, than: lastSeq) else { return nil }

        let offset = slotsOffset + Int(newReadSlot) * slotStride
        // Re-check bounds against the mapping length before copying anything.
        guard offset >= slotsOffset, slotSize <= mapLength, offset <= mapLength - slotSize else {
            return nil
        }
        let source = UnsafeRawPointer(base).advanced(by: offset)
        if buffer.count != slotSize {
            buffer = [UInt8](repeating: 0, count: slotSize)
        }
        buffer.withUnsafeMutableBytes { raw in
            if let destination = raw.baseAddress {
                _ = memcpy(destination, source, slotSize)
            }
        }
        lastSeq = seq
        return (seq, width, height)
    }
}

/// NV12 -> BGRA conversion and CGImage creation for the preview.
enum FrameImage {
    /// Convert tightly packed NV12 into packed BGRA8 using the C helper in
    /// `paw_nv12.h`. `bgra` is resized to `width * height * 4` when needed.
    static func convert(nv12: [UInt8], width: Int, height: Int, into bgra: inout [UInt8]) {
        guard width > 0, height > 0, width % 2 == 0, height % 2 == 0 else { return }
        let pixels = width * height
        let needed = pixels * 4
        guard nv12.count >= pixels + pixels / 2 else { return }
        if bgra.count != needed {
            bgra = [UInt8](repeating: 0, count: needed)
        }
        nv12.withUnsafeBufferPointer { source in
            bgra.withUnsafeMutableBufferPointer { destination in
                guard let sourceBase = source.baseAddress,
                      let destinationBase = destination.baseAddress else { return }
                paw_nv12_to_bgra(sourceBase,
                                 sourceBase.advanced(by: pixels),
                                 destinationBase,
                                 Int32(width),
                                 Int32(height))
            }
        }
    }

    /// Wrap packed BGRA8 bytes in a CGImage. The image retains its own copy of
    /// the pixel data, so the caller may reuse `bgra` immediately.
    static func makeImage(bgra: [UInt8], width: Int, height: Int) -> CGImage? {
        guard width > 0, height > 0, bgra.count >= width * height * 4 else { return nil }
        let data = Data(bgra)
        guard let provider = CGDataProvider(data: data as CFData) else { return nil }
        let bitmapInfo = CGBitmapInfo(
            rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        )
        return CGImage(width: width,
                       height: height,
                       bitsPerComponent: 8,
                       bitsPerPixel: 32,
                       bytesPerRow: width * 4,
                       space: CGColorSpaceCreateDeviceRGB(),
                       bitmapInfo: bitmapInfo,
                       provider: provider,
                       decode: nil,
                       shouldInterpolate: false,
                       intent: .defaultIntent)
    }
}
