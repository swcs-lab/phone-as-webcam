import AppKit
import CoreGraphics
import QuartzCore

/// Brand palette values used by the UI (see brand/guidelines.md).
enum PhoneAsWebcamTheme {
    /// Signal #FF4F1F - accent for live/streaming states and small marks only.
    static let signal = NSColor(srgbRed: 1.0, green: 79.0 / 255.0, blue: 31.0 / 255.0, alpha: 1.0)
    /// Ink #111111 - preview letterbox background in both appearances.
    static let ink = NSColor(srgbRed: 17.0 / 255.0, green: 17.0 / 255.0, blue: 17.0 / 255.0, alpha: 1.0)
}

/// Aspect-fit preview surface. Draws the latest decoded frame centered and
/// letterboxed inside the view bounds; draws only the background when there is
/// no frame ("No signal" is a label overlaid by the app delegate).
final class PreviewView: NSView {
    var frameImage: CGImage? {
        didSet { needsDisplay = true }
    }

    override var isOpaque: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        context.setFillColor(PhoneAsWebcamTheme.ink.cgColor)
        context.fill(bounds)

        guard let image = frameImage, image.width > 0, image.height > 0,
              bounds.width > 0, bounds.height > 0 else { return }

        let imageWidth = CGFloat(image.width)
        let imageHeight = CGFloat(image.height)
        let scale = min(bounds.width / imageWidth, bounds.height / imageHeight)
        let drawSize = CGSize(width: imageWidth * scale, height: imageHeight * scale)
        let drawRect = CGRect(x: bounds.midX - drawSize.width / 2.0,
                              y: bounds.midY - drawSize.height / 2.0,
                              width: drawSize.width,
                              height: drawSize.height)
        context.interpolationQuality = .medium
        context.draw(image, in: drawRect)
    }
}

/// Small round status indicator that resolves its colour at draw time so it
/// follows light/dark appearance changes.
final class PhaseDotView: NSView {
    var dotColor: NSColor = .tertiaryLabelColor {
        didSet { needsDisplay = true }
    }

    override var intrinsicContentSize: NSSize { NSSize(width: 12, height: 12) }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let diameter = min(bounds.width, bounds.height)
        let rect = NSRect(x: bounds.midX - diameter / 2.0,
                          y: bounds.midY - diameter / 2.0,
                          width: diameter,
                          height: diameter)
        dotColor.setFill()
        NSBezierPath(ovalIn: rect).fill()
    }
}

/// Rounded panel behind the status labels. Uses ordinary NSView drawing so
/// dynamic system colours resolve against the current appearance.
final class StatusPanelView: NSView {
    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let rect = bounds.insetBy(dx: 0.5, dy: 0.5)
        guard rect.width > 0, rect.height > 0 else { return }
        let path = NSBezierPath(roundedRect: rect, xRadius: 8, yRadius: 8)
        NSColor.controlBackgroundColor.setFill()
        path.fill()
        NSColor.separatorColor.setStroke()
        path.lineWidth = 1.0
        path.stroke()
    }
}
