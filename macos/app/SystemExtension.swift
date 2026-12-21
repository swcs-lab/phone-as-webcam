import Foundation
import SystemExtensions

/// Requests activation of the bundled CoreMediaIO camera system extension.
///
/// macOS only allows this from a signed app carrying
/// `com.apple.developer.system-extension.install`; when the app is unsigned or
/// the entitlement is missing, the request fails harmlessly and the CLI,
/// preview and HAL microphone keep working.
final class SystemExtensionActivator: NSObject, OSSystemExtensionRequestDelegate {
    static let shared = SystemExtensionActivator()

    private let extensionBundleID = "dev.phoneaswebcam.camera-extension"
    private var requestInFlight = false

    func activateBundledExtensionIfPresent() {
        guard !requestInFlight else { return }
        let bundled = Bundle.main.bundleURL
            .appendingPathComponent("Contents")
            .appendingPathComponent("Library")
            .appendingPathComponent("SystemExtensions")
            .appendingPathComponent("\(extensionBundleID).systemextension")
        guard FileManager.default.fileExists(atPath: bundled.path) else {
            NSLog("[Outpaw] no bundled camera extension found at %@", bundled.path)
            return
        }
        requestInFlight = true
        let request = OSSystemExtensionRequest.activationRequest(
            forExtensionWithIdentifier: extensionBundleID,
            queue: .main
        )
        request.delegate = self
        OSSystemExtensionManager.shared.submitRequest(request)
    }

    func request(
        _ request: OSSystemExtensionRequest,
        actionForReplacingExtension existing: OSSystemExtensionProperties,
        withExtension ext: OSSystemExtensionProperties
    ) -> OSSystemExtensionRequest.ReplacementAction {
        .replace
    }

    func requestNeedsUserApproval(_ request: OSSystemExtensionRequest) {
        NSLog("[Outpaw] camera extension needs approval in System Settings > Privacy & Security")
    }

    func request(
        _ request: OSSystemExtensionRequest,
        didFinishWithResult result: OSSystemExtensionRequest.Result
    ) {
        requestInFlight = false
        NSLog("[Outpaw] camera extension activation finished with result %@", String(describing: result))
    }

    func request(_ request: OSSystemExtensionRequest, didFailWithError error: Error) {
        requestInFlight = false
        NSLog("[Outpaw] camera extension activation failed: %@", error.localizedDescription)
    }
}
