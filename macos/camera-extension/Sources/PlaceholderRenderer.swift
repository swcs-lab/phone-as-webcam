import Foundation
import CoreGraphics
import CoreText
import CoreVideo

/// Draws the idle placeholder frame directly into an IOSurface-backed BGRA
/// pixel buffer: a dark background with centered text and a faint mirrored
/// copy of the text underneath.
enum PhoneAsWebcamPlaceholderRenderer {
    private static let backgroundColor = CGColor(red: 0.055, green: 0.065, blue: 0.085, alpha: 1.0)
    private static let textColor = CGColor(red: 0.92, green: 0.93, blue: 0.95, alpha: 1.0)
    private static let reflectedTextColor = CGColor(red: 0.92, green: 0.93, blue: 0.95, alpha: 0.22)
    private static let fontSize: CGFloat = 20.0

    static func draw(into pixelBuffer: CVPixelBuffer, text: String) {
        let lockStatus = CVPixelBufferLockBaseAddress(pixelBuffer, [])
        guard lockStatus == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, []) }

        guard let baseAddress = CVPixelBufferGetBaseAddress(pixelBuffer) else { return }
        let width = CVPixelBufferGetWidth(pixelBuffer)
        let height = CVPixelBufferGetHeight(pixelBuffer)
        let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
        guard width > 0, height > 0, bytesPerRow >= width * 4 else { return }

        // Device RGB + byteOrder32Little + premultipliedFirst lays out bytes as
        // B, G, R, A in memory, matching kCVPixelFormatType_32BGRA.
        let bitmapInfo = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
        guard let context = CGContext(
            data: baseAddress,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: bytesPerRow,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: bitmapInfo
        ) else { return }

        context.setFillColor(backgroundColor)
        context.fill(CGRect(x: 0, y: 0, width: CGFloat(width), height: CGFloat(height)))

        let font = CTFontCreateWithName("Courier-Bold" as CFString, fontSize, nil)
        let attributes: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): textColor,
        ]
        let attributed = NSAttributedString(string: text, attributes: attributes)
        let line = CTLineCreateWithAttributedString(attributed)

        var ascent: CGFloat = 0
        var descent: CGFloat = 0
        var leading: CGFloat = 0
        let textWidth = CGFloat(CTLineGetTypographicBounds(line, &ascent, &descent, &leading))
        let originX = (CGFloat(width) - textWidth) / 2.0
        let baselineY = (CGFloat(height) + ascent - descent) / 2.0

        context.textMatrix = CGAffineTransform.identity
        context.textPosition = CGPoint(x: originX, y: baselineY)
        CTLineDraw(line, context)

        // Mirrored copy underneath the main line (around a horizontal axis just
        // below the descenders).
        let axisY = baselineY - descent - 8.0
        context.saveGState()
        context.translateBy(x: 0.0, y: 2.0 * axisY)
        context.scaleBy(x: 1.0, y: -1.0)
        let reflectedAttributes: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): reflectedTextColor,
        ]
        let reflectedLine = CTLineCreateWithAttributedString(
            NSAttributedString(string: text, attributes: reflectedAttributes)
        )
        context.textPosition = CGPoint(x: originX, y: baselineY)
        CTLineDraw(reflectedLine, context)
        context.restoreGState()
    }
}
