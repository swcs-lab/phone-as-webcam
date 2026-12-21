import Foundation

/// Tightly packed NV12 (BT.601 limited range) to packed BGRA conversion.
///
/// The host publishes NV12 frames as `width * height` Y bytes followed by
/// `width * height / 2` interleaved U/V bytes (`width / 2` pairs per row, so
/// every chroma row is `width` bytes). Output rows are written with the
/// destination pixel buffer's own bytes-per-row stride.
enum Nv12ToBgra {
    static func convert(
        nv12: [UInt8],
        width: Int,
        height: Int,
        destination: UnsafeMutablePointer<UInt8>,
        destinationRowBytes: Int
    ) {
        guard width > 0, height > 0, width % 2 == 0, height % 2 == 0 else { return }
        let yPlaneSize = width * height
        guard nv12.count >= yPlaneSize + yPlaneSize / 2, destinationRowBytes >= width * 4 else { return }

        nv12.withUnsafeBufferPointer { source in
            guard let yBase = source.baseAddress else { return }
            let uvBase = yBase.advanced(by: yPlaneSize)
            let uvRowStride = width
            for row in 0..<height {
                let yRow = yBase.advanced(by: row * width)
                let uvRow = uvBase.advanced(by: (row >> 1) * uvRowStride)
                let destRow = destination.advanced(by: row * destinationRowBytes)
                var x = 0
                while x < width {
                    let u = Int(uvRow[x]) - 128
                    let v = Int(uvRow[x + 1]) - 128
                    let uTerm = 100 * u
                    let vTerm = 409 * v
                    let rTerm = vTerm
                    let gTerm = -uTerm - 208 * v
                    let bTerm = 516 * u

                    // Pixel (row, x): Y sample at even x, same chroma pair.
                    let c0 = max(0, Int(yRow[x]) - 16)
                    let r0 = clamp((298 * c0 + rTerm + 128) >> 8)
                    let g0 = clamp((298 * c0 + gTerm + 128) >> 8)
                    let b0 = clamp((298 * c0 + bTerm + 128) >> 8)
                    let p0 = destRow.advanced(by: x * 4)
                    p0[0] = UInt8(b0)
                    p0[1] = UInt8(g0)
                    p0[2] = UInt8(r0)
                    p0[3] = 255

                    // Pixel (row, x + 1): Y sample at odd x, same chroma pair.
                    let c1 = max(0, Int(yRow[x + 1]) - 16)
                    let r1 = clamp((298 * c1 + rTerm + 128) >> 8)
                    let g1 = clamp((298 * c1 + gTerm + 128) >> 8)
                    let b1 = clamp((298 * c1 + bTerm + 128) >> 8)
                    let p1 = p0.advanced(by: 4)
                    p1[0] = UInt8(b1)
                    p1[1] = UInt8(g1)
                    p1[2] = UInt8(r1)
                    p1[3] = 255

                    x += 2
                }
            }
        }
    }

    @inline(__always)
    private static func clamp(_ value: Int) -> Int {
        if value < 0 { return 0 }
        if value > 255 { return 255 }
        return value
    }
}
