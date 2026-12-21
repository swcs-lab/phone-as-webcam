import Foundation
import CoreMediaIO
import os.log

final class PhoneAsWebcamProviderSource: NSObject, CMIOExtensionProviderSource {
    private(set) var provider: CMIOExtensionProvider!
    private(set) var deviceSources: [PhoneAsWebcamDeviceSource] = []
    let cameraCount: Int

    override init() {
        let requestedCount = PhoneAsWebcamProviderSource.readCameraCount()
        self.cameraCount = requestedCount
        super.init()

        self.provider = CMIOExtensionProvider(source: self, clientQueue: nil)
        for index in 0..<requestedCount {
            guard let deviceSource = PhoneAsWebcamDeviceSource(index: index, cameraCount: requestedCount) else {
                log.error("failed to create P.A.W. device source \(index)")
                continue
            }
            do {
                try provider.addDevice(deviceSource.device)
                deviceSources.append(deviceSource)
            } catch {
                log.error("failed to add P.A.W. device \(index): \(error.localizedDescription)")
            }
        }
        log.info("P.A.W. Camera Extension ready: \(self.deviceSources.count) device(s), requested \(requestedCount)")
    }

    /// Reads `cameraCount` from the shared preferences suite, falling back to
    /// the standard defaults, defaulting to 1 and clamping to 1...4.
    static func readCameraCount() -> Int {
        var count = 0
        if let sharedDefaults = UserDefaults(suiteName: PhoneAsWebcamIdentifiers.defaultsSuiteName) {
            count = sharedDefaults.integer(forKey: PhoneAsWebcamIdentifiers.cameraCountKey)
        }
        if count == 0 {
            count = UserDefaults.standard.integer(forKey: PhoneAsWebcamIdentifiers.cameraCountKey)
        }
        if count == 0 {
            count = 1
        }
        return max(1, min(PhoneAsWebcamIdentifiers.deviceNames.count, count))
    }

    // MARK: CMIOExtensionProviderSource

    func connect(to client: CMIOExtensionClient) throws {
        log.info("client connected pid \(client.pid)")
    }

    func disconnect(from client: CMIOExtensionClient) {
        log.info("client disconnected pid \(client.pid)")
    }

    var availableProperties: Set<CMIOExtensionProperty> {
        [.providerName, .providerManufacturer]
    }

    func providerProperties(forProperties properties: Set<CMIOExtensionProperty>) throws -> CMIOExtensionProviderProperties {
        let providerProperties = CMIOExtensionProviderProperties(dictionary: [:])
        if properties.contains(.providerName) {
            providerProperties.name = "P.A.W. Camera"
        }
        if properties.contains(.providerManufacturer) {
            providerProperties.manufacturer = PhoneAsWebcamIdentifiers.manufacturer
        }
        return providerProperties
    }

    func setProviderProperties(_ providerProperties: CMIOExtensionProviderProperties) throws {
        // No settable provider properties.
    }

    // MARK: Termination

    func prepareForTermination() {
        for deviceSource in deviceSources {
            deviceSource.prepareForTermination()
        }
    }
}
