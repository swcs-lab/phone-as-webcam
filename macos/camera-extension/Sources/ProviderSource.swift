import Foundation
import CoreMediaIO
import os.log

final class OutpawProviderSource: NSObject, CMIOExtensionProviderSource {
    private(set) var provider: CMIOExtensionProvider!
    private(set) var deviceSources: [OutpawDeviceSource] = []
    let cameraCount: Int

    override init() {
        let requestedCount = OutpawProviderSource.readCameraCount()
        self.cameraCount = requestedCount
        super.init()

        self.provider = CMIOExtensionProvider(source: self, clientQueue: nil)
        for index in 0..<requestedCount {
            guard let deviceSource = OutpawDeviceSource(index: index, cameraCount: requestedCount) else {
                log.error("failed to create Outpaw device source \(index)")
                continue
            }
            do {
                try provider.addDevice(deviceSource.device)
                deviceSources.append(deviceSource)
            } catch {
                log.error("failed to add Outpaw device \(index): \(error.localizedDescription)")
            }
        }
        log.info("Outpaw Camera Extension ready: \(self.deviceSources.count) device(s), requested \(requestedCount)")
    }

    /// Reads `cameraCount` from the shared preferences suite, falling back to
    /// the standard defaults, defaulting to 1 and clamping to 1...4.
    static func readCameraCount() -> Int {
        var count = 0
        if let sharedDefaults = UserDefaults(suiteName: OutpawIdentifiers.defaultsSuiteName) {
            count = sharedDefaults.integer(forKey: OutpawIdentifiers.cameraCountKey)
        }
        if count == 0 {
            count = UserDefaults.standard.integer(forKey: OutpawIdentifiers.cameraCountKey)
        }
        if count == 0 {
            count = 1
        }
        return max(1, min(OutpawIdentifiers.deviceNames.count, count))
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
            providerProperties.name = "Outpaw Camera"
        }
        if properties.contains(.providerManufacturer) {
            providerProperties.manufacturer = OutpawIdentifiers.manufacturer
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
