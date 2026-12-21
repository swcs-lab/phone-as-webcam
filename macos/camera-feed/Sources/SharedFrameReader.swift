import Foundation
import Darwin

struct ShmError: Error, CustomStringConvertible {
    let message: String
    var description: String { message }
}

/// Reader for the Rust host's triple-buffered NV12 POSIX shared memory
/// (`crates/sinks/src/shm.rs`). Header state and slot sequences are only ever
/// accessed through the C `__atomic` helpers in `paw_atomic.h`, and every
/// header value is validated against the mapped length before any slot byte is
/// read.
final class SharedFrameReader {
    struct FrameInfo {
        let width: Int
        let height: Int
        let seq: UInt32
    }

    private struct Layout {
        let width: Int
        let height: Int
        let slotSize: Int
        let slotStride: Int
        let slotsOffset: Int
        let initialReadSlot: UInt32
    }

    private static let headerSize = 64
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

    private static let magicValue: UInt32 = 0x4952_4E46
    private static let formatVersion: UInt32 = 1
    private static let nv12PixelFormat: UInt32 = 0
    private static let slotCount: UInt32 = 3
    private static let maxDimension: UInt32 = 8192

    let posixName: String

    private var fd: Int32 = -1
    private var base: UnsafeMutableRawPointer?
    private var mapLength = 0
    private var mapDevice: dev_t = 0
    private var mapInode: ino_t = 0
    private var layout: Layout?
    private var readSlot: UInt32 = 0
    private var lastSeq: UInt32 = 0
    private var poisoned = false
    private var scratch: [UInt8] = []

    init(posixName: String) {
        self.posixName = posixName
    }

    deinit {
        closeMapping()
    }

    var isOpen: Bool { base != nil }
    var width: Int { layout?.width ?? 0 }
    var height: Int { layout?.height ?? 0 }

    // MARK: Open / close

    func open() throws {
        closeMapping()

        let openedFd = posixName.withCString { shm_open($0, O_RDWR, 0) }
        guard openedFd >= 0 else {
            throw ShmError(message: "shm_open(\(posixName)) failed: \(String(cString: strerror(errno)))")
        }
        var info = stat()
        guard fstat(openedFd, &info) == 0 else {
            let errorNumber = errno
            _ = close(openedFd)
            throw ShmError(message: "fstat(\(posixName)) failed: \(String(cString: strerror(errorNumber)))")
        }
        let length = Int(info.st_size)
        guard length >= SharedFrameReader.headerSize else {
            _ = close(openedFd)
            throw ShmError(message: "mapping '\(posixName)' is too small (\(length) bytes)")
        }

        let mapped = mmap(nil, length, PROT_READ | PROT_WRITE, MAP_SHARED, openedFd, 0)
        guard let rawBase = mapped, rawBase != MAP_FAILED else {
            let errorNumber = errno
            _ = close(openedFd)
            throw ShmError(message: "mmap(\(posixName)) failed: \(String(cString: strerror(errorNumber)))")
        }

        do {
            let validated = try SharedFrameReader.validate(base: rawBase, length: length)
            self.fd = openedFd
            self.base = rawBase
            self.mapLength = length
            self.mapDevice = info.st_dev
            self.mapInode = info.st_ino
            self.layout = validated
            self.readSlot = validated.initialReadSlot
            self.lastSeq = 0
            self.poisoned = false
        } catch {
            _ = munmap(rawBase, length)
            _ = close(openedFd)
            throw error
        }
    }

    func closeMapping() {
        if let base = base, mapLength > 0 {
            _ = munmap(base, mapLength)
        }
        base = nil
        layout = nil
        mapLength = 0
        mapDevice = 0
        mapInode = 0
        if fd >= 0 {
            _ = close(fd)
            fd = -1
        }
        readSlot = 0
        lastSeq = 0
        poisoned = false
    }

    /// Returns false when the POSIX shm object behind `posixName` has been
    /// unlinked/recreated (for example after a host restart), so the caller can
    /// close and reopen the mapping.
    func mappingStillCurrent() -> Bool {
        guard isOpen else { return false }
        let probeFd = posixName.withCString { shm_open($0, O_RDWR, 0) }
        guard probeFd >= 0 else { return false }
        defer { _ = close(probeFd) }
        var info = stat()
        guard fstat(probeFd, &info) == 0 else { return false }
        return info.st_dev == mapDevice && info.st_ino == mapInode
    }

    // MARK: Reading

    /// Triple-buffer reader step: atomically swap the shared middle slot with
    /// our local read slot, then copy that slot only if its sequence number is
    /// newer than the last one returned.
    func readLatest() -> (FrameInfo, [UInt8])? {
        guard let base = base, let layout = layout, !poisoned else { return nil }

        var slot: UInt32 = 0
        while true {
            let state = paw_atomic_load_u32(base, SharedFrameReader.offState)
            guard SharedFrameReader.isValidState(state) else {
                poisoned = true
                return nil
            }
            let middle = (state >> 2) & 0x3
            let reader = state & 0x3
            guard reader == readSlot else {
                poisoned = true
                return nil
            }
            // New middle = old reader slot; new reader slot = old middle.
            let desired = (reader << 2) | middle
            if paw_atomic_cas_u32(base, SharedFrameReader.offState, state, desired) != 0 {
                readSlot = middle
                slot = middle
                break
            }
        }

        let seqOffset = SharedFrameReader.offSlotSeqBase + Int(slot) * MemoryLayout<UInt32>.size
        let seq = paw_atomic_load_acquire_u32(base, seqOffset)
        guard SharedFrameReader.isSeqNewer(seq, lastSeq) else { return nil }

        let offset = layout.slotsOffset + Int(slot) * layout.slotStride
        guard offset >= 0, offset <= mapLength, layout.slotSize <= mapLength - offset else {
            poisoned = true
            return nil
        }
        scratch.removeAll(keepingCapacity: true)
        scratch.append(contentsOf: UnsafeBufferPointer(
            start: base.advanced(by: offset).assumingMemoryBound(to: UInt8.self),
            count: layout.slotSize
        ))
        lastSeq = seq
        return (
            FrameInfo(width: layout.width, height: layout.height, seq: seq),
            scratch
        )
    }

    // MARK: Validation

    private static func isValidState(_ state: UInt32) -> Bool {
        guard (state & ~UInt32(0xF)) == 0 else { return false }
        let middle = (state >> 2) & 0x3
        let reader = state & 0x3
        return middle < slotCount && reader < slotCount && middle != reader
    }

    private static func isSeqNewer(_ seq: UInt32, _ last: UInt32) -> Bool {
        if seq == 0 { return false }
        if last == 0 { return true }
        let difference = seq &- last
        return difference != 0 && difference < 0x8000_0000
    }

    private static func validate(base: UnsafeMutableRawPointer, length: Int) throws -> Layout {
        let magic = paw_atomic_load_u32(base, offMagic)
        guard magic == magicValue else {
            throw ShmError(message: String(format: "invalid shared memory magic 0x%08x (expected 0x%08x)", magic, magicValue))
        }
        let version = paw_atomic_load_u32(base, offVersion)
        guard version == formatVersion else {
            throw ShmError(message: "unsupported shared memory version \(version) (expected \(formatVersion))")
        }
        let width = paw_atomic_load_u32(base, offWidth)
        let height = paw_atomic_load_u32(base, offHeight)
        let pixelFormat = paw_atomic_load_u32(base, offPixelFormat)
        guard pixelFormat == nv12PixelFormat else {
            throw ShmError(message: "unsupported pixel format \(pixelFormat) (expected NV12=0)")
        }
        let slots = paw_atomic_load_u32(base, offSlotCount)
        guard slots == slotCount else {
            throw ShmError(message: "unsupported slot count \(slots) (expected \(slotCount))")
        }
        guard width > 0, height > 0, width <= maxDimension, height <= maxDimension,
              width % 2 == 0, height % 2 == 0 else {
            throw ShmError(message: "invalid NV12 dimensions \(width)x\(height)")
        }

        let pixels = UInt64(width) * UInt64(height)
        let expectedSlotSize = pixels + pixels / 2
        let expectedSlotStride = (expectedSlotSize + 63) & ~UInt64(63)
        let expectedSlotsOffset = UInt64(headerSize)
        let totalSize = expectedSlotsOffset + expectedSlotStride * UInt64(slotCount)

        let headerSlotSize = UInt64(paw_atomic_load_u32(base, offSlotSize))
        let headerSlotStride = UInt64(paw_atomic_load_u32(base, offSlotStride))
        let headerSlotsOffset = UInt64(paw_atomic_load_u32(base, offSlotsOffset))
        guard headerSlotSize == expectedSlotSize,
              headerSlotStride == expectedSlotStride,
              headerSlotsOffset == expectedSlotsOffset else {
            throw ShmError(message: "shared memory header layout does not match NV12 geometry")
        }
        guard totalSize <= UInt64(length),
              expectedSlotSize <= UInt64(Int.max),
              expectedSlotStride <= UInt64(Int.max) else {
            throw ShmError(message: "mapping is \(length) bytes, expected at least \(totalSize)")
        }

        let state = paw_atomic_load_u32(base, offState)
        guard isValidState(state) else {
            throw ShmError(message: String(format: "corrupt triple-buffer state 0x%08x", state))
        }

        return Layout(
            width: Int(width),
            height: Int(height),
            slotSize: Int(expectedSlotSize),
            slotStride: Int(expectedSlotStride),
            slotsOffset: Int(expectedSlotsOffset),
            initialReadSlot: state & 0x3
        )
    }
}
