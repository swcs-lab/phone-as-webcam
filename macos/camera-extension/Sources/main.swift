import Foundation
import CoreMediaIO
import Dispatch
import os.log

// Outpaw Camera Extension entry point.
//
// Registered as a CoreMediaIO system extension (`SYSX` bundle with a
// `CMIOExtension -> CMIOExtensionMachServiceName` entry in Info.plist).
// `CMIOExtensionProvider.startService(provider:)` hands control to the
// CoreMediaIO extension machinery; the run loop keeps the process alive.

// We handle SIGTERM ourselves so streams and timers are torn down cleanly.
// Per the CMIOExtensionProvider docs, a provider that calls ignoreSIGTERM()
// must exit from its own handler.
CMIOExtensionProvider.ignoreSIGTERM()

let providerSource = OutpawProviderSource()
CMIOExtensionProvider.startService(provider: providerSource.provider)

signal(SIGTERM, SIG_IGN)
signal(SIGINT, SIG_IGN)

let signalQueue = DispatchQueue(label: "dev.phoneaswebcam.camera-extension.signals")
var signalSources: [DispatchSourceSignal] = []
for signalNumber in [SIGTERM, SIGINT] {
    let signalSource = DispatchSource.makeSignalSource(signal: signalNumber, queue: signalQueue)
    signalSource.setEventHandler {
        log.info("received signal \(signalNumber); stopping Outpaw Camera Extension")
        providerSource.prepareForTermination()
        exit(0)
    }
    signalSource.resume()
    signalSources.append(signalSource)
}

CFRunLoopRun()
