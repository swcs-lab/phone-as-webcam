import AppKit
import Foundation
import QuartzCore

/// Main window controller and app delegate for phone-as-webcam.
///
/// Thin native front-end over the bundled Rust host binary:
/// - starts `phone-as-webcam --connect ... --stdin-control` for a session,
/// - parses `[status] {...}` lines from stdout into the status panel,
/// - reads decoded NV12 preview frames from the host's preview shared-memory
///   mapping (`/phone_as_webcam_preview_v1`) at ~30 Hz,
/// - forwards control buttons as `button <id> <value>` stdin commands,
/// - runs `phone-as-webcam discover --seconds 2` for the Scan button.
final class AppDelegate: NSObject, NSApplicationDelegate {
    // MARK: - Tunables

    private static let frameInterval: TimeInterval = 1.0 / 30.0
    private static let attachRetryInterval: TimeInterval = 0.5
    private static let livenessCheckInterval: TimeInterval = 1.0
    private static let staleFrameTimeout: TimeInterval = 1.5
    private static let maxLogLines = 500

    // MARK: - Model state

    private let host = HostProcess()
    private let shm = ShmFrameSource()
    private var status = HostStatus()
    private var scanParser = DiscoveryParser()
    private var peers: [DiscoveredPeer] = []
    /// A session child is running (or stopping and still exiting).
    private var sessionActive = false
    /// The user asked to disconnect; waiting for the child to exit.
    private var isStopping = false
    /// A discovery child is running.
    private var scanning = false

    // MARK: - Frame polling state

    private var frameTimer: Timer?
    private var nv12Buffer: [UInt8] = []
    private var bgraBuffer: [UInt8] = []
    private var nextAttachAttempt: TimeInterval = 0
    private var nextLivenessCheck: TimeInterval = 0
    private var lastFrameAt: TimeInterval = 0

    // MARK: - Log state

    private var logLines: [String] = []
    private var pendingLogLines: [String] = []
    private var logFlushScheduled = false

    // MARK: - Views

    private var window: NSWindow?
    private let endpointField = NSTextField(frame: .zero)
    private let passcodeField = NSSecureTextField(frame: .zero)
    private let codecPopup = NSPopUpButton(frame: .zero, pullsDown: false)
    private let peersPopup = NSPopUpButton(frame: .zero, pullsDown: false)
    private let scanButton = NSButton(title: "Scan", target: nil, action: nil)
    private let connectButton = NSButton(title: "Connect", target: nil, action: nil)
    private let phaseDot = PhaseDotView(frame: NSRect(x: 0, y: 0, width: 12, height: 12))
    private let primaryLabel = NSTextField(labelWithString: "")
    private let detailLabel = NSTextField(labelWithString: "")
    private let errorLabel = NSTextField(labelWithString: "")
    private let previewView = PreviewView(frame: .zero)
    private let noSignalLabel = NSTextField(labelWithString: "No signal")
    private let micButton = NSButton(title: "Mic", target: nil, action: nil)
    private let flashButton = NSButton(title: "Flash", target: nil, action: nil)
    private let flipButton = NSButton(title: "Flip", target: nil, action: nil)
    private let nextCameraButton = NSButton(title: "Next camera", target: nil, action: nil)
    private let shutdownButton = NSButton(title: "Shut down", target: nil, action: nil)
    private var controlButtons: [NSButton] = []
    private let logTextView = NSTextView(frame: NSRect(x: 0, y: 0, width: 800, height: 132))
    private let logScroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 800, height: 132))

    // MARK: - NSApplicationDelegate

    func applicationDidFinishLaunching(_ notification: Notification) {
        paw_nv12_tables_init()
        buildMenu()
        buildWindow()
        wireHost()
        refreshUI()
        startFrameTimer()
        SystemExtensionActivator.shared.activateBundledExtensionIfPresent()
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
        true
    }

    func applicationWillTerminate(_ notification: Notification) {
        frameTimer?.invalidate()
        frameTimer = nil
        // Never leave an orphaned host process behind.
        host.shutdownForAppExit()
        shm.detach()
    }

    // MARK: - Menu

    private func buildMenu() {
        let appName = "phone-as-webcam"
        let mainMenu = NSMenu()

        let appItem = NSMenuItem()
        let appMenu = NSMenu(title: appName)
        addMenuItem(appMenu, title: "About \(appName)", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), key: "")
        appMenu.addItem(NSMenuItem.separator())
        addMenuItem(appMenu, title: "Hide \(appName)", action: #selector(NSApplication.hide(_:)), key: "h")
        addMenuItem(appMenu, title: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), key: "h", modifiers: [.command, .option])
        addMenuItem(appMenu, title: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), key: "")
        appMenu.addItem(NSMenuItem.separator())
        addMenuItem(appMenu, title: "Quit \(appName)", action: #selector(NSApplication.terminate(_:)), key: "q")
        appItem.submenu = appMenu
        mainMenu.addItem(appItem)

        // Edit menu so Copy/Paste/Select All work in the endpoint, passcode
        // and log text views.
        let editItem = NSMenuItem()
        let editMenu = NSMenu(title: "Edit")
        addMenuItem(editMenu, title: "Cut", action: #selector(NSText.cut(_:)), key: "x")
        addMenuItem(editMenu, title: "Copy", action: #selector(NSText.copy(_:)), key: "c")
        addMenuItem(editMenu, title: "Paste", action: #selector(NSText.paste(_:)), key: "v")
        addMenuItem(editMenu, title: "Select All", action: #selector(NSText.selectAll(_:)), key: "a")
        editItem.submenu = editMenu
        mainMenu.addItem(editItem)

        NSApp.mainMenu = mainMenu
    }

    private func addMenuItem(_ menu: NSMenu, title: String, action: Selector?, key: String, modifiers: NSEvent.ModifierFlags = [.command]) {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
        item.keyEquivalentModifierMask = modifiers
        menu.addItem(item)
    }

    // MARK: - Layout helpers

    private func makeLabel(_ text: String, font: NSFont, color: NSColor = .labelColor) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = font
        label.textColor = color
        label.lineBreakMode = .byTruncatingTail
        label.usesSingleLineMode = true
        label.translatesAutoresizingMaskIntoConstraints = false
        return label
    }

    private func makeEyebrow(_ text: String) -> NSTextField {
        let label = makeLabel(text, font: .monospacedSystemFont(ofSize: 10.5, weight: .medium), color: .secondaryLabelColor)
        label.widthAnchor.constraint(equalToConstant: 132).isActive = true
        return label
    }

    private func makeRow(_ views: [NSView], spacing: CGFloat = 8) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = spacing
        stack.distribution = .fill
        stack.translatesAutoresizingMaskIntoConstraints = false
        return stack
    }

    // MARK: - Window construction

    private func buildWindow() {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 720),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable],
                              backing: .buffered,
                              defer: false)
        window.title = "phone-as-webcam"
        window.minSize = NSSize(width: 900, height: 660)
        window.isReleasedWhenClosed = false
        window.tabbingMode = .disallowed
        self.window = window

        guard let contentView = window.contentView else { return }

        // ---- Header
        let titleLabel = makeLabel("phone-as-webcam", font: .systemFont(ofSize: 22, weight: .bold))
        let taglineLabel = makeLabel("Nothing in between.", font: .systemFont(ofSize: 13, weight: .medium), color: .secondaryLabelColor)
        let headerRow = makeRow([titleLabel, taglineLabel], spacing: 10)

        // ---- Connection row
        endpointField.placeholderString = "192.168.1.8:4699"
        endpointField.font = .systemFont(ofSize: 13)
        endpointField.controlSize = .regular
        endpointField.translatesAutoresizingMaskIntoConstraints = false
        endpointField.setContentHuggingPriority(NSLayoutConstraint.Priority(200), for: .horizontal)
        endpointField.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(500), for: .horizontal)
        endpointField.toolTip = "Phone address and port (host:port). Use Scan to find phones on the local network."
        endpointField.widthAnchor.constraint(greaterThanOrEqualToConstant: 180).isActive = true

        scanButton.target = self
        scanButton.action = #selector(scanClicked(_:))
        scanButton.bezelStyle = .rounded
        scanButton.translatesAutoresizingMaskIntoConstraints = false
        scanButton.toolTip = "Discover phones on the local network and over USB/ADB"
        let scanWidth = scanButton.widthAnchor.constraint(equalToConstant: 96)
        scanWidth.priority = NSLayoutConstraint.Priority(750)
        scanWidth.isActive = true
        scanButton.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(500), for: .horizontal)

        peersPopup.autoenablesItems = false
        peersPopup.addItems(withTitles: ["Scan for phones"])
        peersPopup.target = self
        peersPopup.action = #selector(peerSelected(_:))
        peersPopup.isEnabled = false
        peersPopup.translatesAutoresizingMaskIntoConstraints = false
        peersPopup.toolTip = "Phones found by the last scan; choosing one fills the endpoint"
        let peersWidth = peersPopup.widthAnchor.constraint(equalToConstant: 190)
        peersWidth.priority = NSLayoutConstraint.Priority(750)
        peersWidth.isActive = true
        peersPopup.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(500), for: .horizontal)

        passcodeField.placeholderString = "Passcode (optional)"
        passcodeField.font = .systemFont(ofSize: 13)
        passcodeField.translatesAutoresizingMaskIntoConstraints = false
        passcodeField.toolTip = "Passcode for phones that require one (optional)"
        let passcodeWidth = passcodeField.widthAnchor.constraint(equalToConstant: 136)
        passcodeWidth.priority = NSLayoutConstraint.Priority(750)
        passcodeWidth.isActive = true
        passcodeField.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(500), for: .horizontal)

        codecPopup.addItems(withTitles: ["H.264", "HEVC"])
        codecPopup.selectItem(at: 0)
        codecPopup.translatesAutoresizingMaskIntoConstraints = false
        codecPopup.toolTip = "Video codec requested from the phone (chosen before connecting)"
        let codecWidth = codecPopup.widthAnchor.constraint(equalToConstant: 92)
        codecWidth.priority = NSLayoutConstraint.Priority(750)
        codecWidth.isActive = true
        codecPopup.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(500), for: .horizontal)

        connectButton.target = self
        connectButton.action = #selector(connectClicked(_:))
        connectButton.bezelStyle = .rounded
        connectButton.translatesAutoresizingMaskIntoConstraints = false
        connectButton.keyEquivalent = "\r"
        connectButton.keyEquivalentModifierMask = []
        connectButton.toolTip = "Connect to the phone, or disconnect the current session"
        let connectWidth = connectButton.widthAnchor.constraint(equalToConstant: 112)
        connectWidth.priority = NSLayoutConstraint.Priority(999)
        connectWidth.isActive = true
        connectButton.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(500), for: .horizontal)

        let connectionRow = makeRow([endpointField, scanButton, peersPopup, passcodeField, codecPopup, connectButton], spacing: 8)

        // ---- Status panel
        primaryLabel.font = .systemFont(ofSize: 15, weight: .semibold)
        primaryLabel.textColor = .labelColor
        primaryLabel.lineBreakMode = .byTruncatingTail
        primaryLabel.usesSingleLineMode = true
        primaryLabel.translatesAutoresizingMaskIntoConstraints = false

        detailLabel.font = .systemFont(ofSize: 12, weight: .regular)
        detailLabel.textColor = .secondaryLabelColor
        detailLabel.lineBreakMode = .byTruncatingTail
        detailLabel.usesSingleLineMode = true
        detailLabel.translatesAutoresizingMaskIntoConstraints = false

        errorLabel.font = .systemFont(ofSize: 12, weight: .medium)
        errorLabel.textColor = .systemRed
        errorLabel.lineBreakMode = .byTruncatingTail
        errorLabel.usesSingleLineMode = true
        errorLabel.translatesAutoresizingMaskIntoConstraints = false
        errorLabel.isHidden = true

        let primaryRow = makeRow([phaseDot, primaryLabel], spacing: 8)
        let statusStack = NSStackView(views: [primaryRow, detailLabel, errorLabel])
        statusStack.orientation = .vertical
        statusStack.alignment = .leading
        statusStack.spacing = 4
        statusStack.translatesAutoresizingMaskIntoConstraints = false
        // Stretch every line to the panel width so long text truncates at the
        // panel edge instead of drawing past it.
        for line in [primaryRow, detailLabel, errorLabel] as [NSView] {
            line.widthAnchor.constraint(equalTo: statusStack.widthAnchor).isActive = true
        }

        let statusPanel = StatusPanelView(frame: .zero)
        statusPanel.translatesAutoresizingMaskIntoConstraints = false
        statusPanel.addSubview(statusStack)
        NSLayoutConstraint.activate([
            statusStack.leadingAnchor.constraint(equalTo: statusPanel.leadingAnchor, constant: 14),
            statusStack.trailingAnchor.constraint(equalTo: statusPanel.trailingAnchor, constant: -14),
            statusStack.topAnchor.constraint(equalTo: statusPanel.topAnchor, constant: 10),
            statusStack.bottomAnchor.constraint(equalTo: statusPanel.bottomAnchor, constant: -10),
        ])

        // ---- Preview
        previewView.translatesAutoresizingMaskIntoConstraints = false
        previewView.wantsLayer = true
        previewView.layer?.cornerRadius = 10
        previewView.layer?.masksToBounds = true
        previewView.layer?.backgroundColor = PhoneAsWebcamTheme.ink.cgColor

        noSignalLabel.font = .systemFont(ofSize: 15, weight: .medium)
        noSignalLabel.textColor = NSColor(calibratedWhite: 0.65, alpha: 1.0)
        noSignalLabel.alignment = .center
        noSignalLabel.translatesAutoresizingMaskIntoConstraints = false
        previewView.addSubview(noSignalLabel)

        let previewMinHeight = previewView.heightAnchor.constraint(greaterThanOrEqualToConstant: 240)
        let previewMaxHeight = previewView.heightAnchor.constraint(lessThanOrEqualToConstant: 620)
        previewMaxHeight.priority = NSLayoutConstraint.Priority(750)
        NSLayoutConstraint.activate([
            noSignalLabel.centerXAnchor.constraint(equalTo: previewView.centerXAnchor),
            noSignalLabel.centerYAnchor.constraint(equalTo: previewView.centerYAnchor),
            previewMinHeight,
            previewMaxHeight,
        ])
        previewView.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .vertical)
        previewView.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(250), for: .vertical)

        // ---- Phone controls row
        let controlsEyebrow = makeEyebrow("PHONE CONTROLS")
        configureControlButton(micButton, action: #selector(micClicked(_:)), toolTip: "Toggle the phone microphone")
        configureControlButton(flashButton, action: #selector(flashClicked(_:)), toolTip: "Toggle the phone flash/torch")
        configureControlButton(flipButton, action: #selector(flipClicked(_:)), toolTip: "Mirror/flip the camera image")
        configureControlButton(nextCameraButton, action: #selector(nextCameraClicked(_:)), toolTip: "Switch to the phone's next camera")
        configureControlButton(shutdownButton, action: #selector(shutdownClicked(_:)), toolTip: "Ask the phone app to shut down its sender")
        controlButtons = [micButton, flashButton, flipButton, nextCameraButton, shutdownButton]
        let controlsRow = makeRow([controlsEyebrow, micButton, flashButton, flipButton, nextCameraButton, shutdownButton], spacing: 8)

        // ---- Host log
        let logEyebrow = makeEyebrow("HOST LOG")
        let logHint = makeLabel("stdout + stderr", font: .systemFont(ofSize: 11), color: .tertiaryLabelColor)
        let logHeaderRow = makeRow([logEyebrow, logHint], spacing: 8)

        configureLogView()
        let logHeight = logScroll.heightAnchor.constraint(equalToConstant: 132)
        logHeight.isActive = true

        // ---- Root stack
        let rows: [NSView] = [headerRow, connectionRow, statusPanel, previewView, controlsRow, logHeaderRow, logScroll]
        let rootStack = NSStackView(views: rows)
        rootStack.orientation = .vertical
        rootStack.alignment = .leading
        rootStack.spacing = 10
        rootStack.distribution = .fill
        rootStack.translatesAutoresizingMaskIntoConstraints = false
        contentView.addSubview(rootStack)

        NSLayoutConstraint.activate([
            rootStack.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
            rootStack.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16),
            rootStack.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 16),
        ])
        // Priority 999: if the window is ever shorter than the content needs
        // (preview minimum + fixed rows), the bottom pin yields silently
        // instead of producing an unsatisfiable-constraints conflict.
        let rootBottom = rootStack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -16)
        rootBottom.priority = NSLayoutConstraint.Priority(999)
        rootBottom.isActive = true

        for row in rows {
            row.widthAnchor.constraint(equalTo: rootStack.widthAnchor).isActive = true
        }

        window.center()
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(endpointField)
    }

    private func configureControlButton(_ button: NSButton, action: Selector, toolTip: String) {
        button.target = self
        button.action = action
        button.bezelStyle = .rounded
        button.translatesAutoresizingMaskIntoConstraints = false
        button.toolTip = toolTip
        button.isEnabled = false
    }

    private func configureLogView() {
        logScroll.translatesAutoresizingMaskIntoConstraints = false
        logScroll.hasVerticalScroller = true
        logScroll.hasHorizontalScroller = false
        logScroll.autohidesScrollers = true
        logScroll.borderType = .bezelBorder
        logScroll.drawsBackground = true
        logScroll.backgroundColor = .textBackgroundColor

        logTextView.isEditable = false
        logTextView.isSelectable = true
        logTextView.isRichText = false
        logTextView.importsGraphics = false
        logTextView.usesFontPanel = false
        logTextView.allowsUndo = false
        logTextView.drawsBackground = true
        logTextView.backgroundColor = .textBackgroundColor
        logTextView.textColor = .labelColor
        logTextView.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
        logTextView.textContainerInset = NSSize(width: 4, height: 6)
        logTextView.minSize = NSSize(width: 0, height: 0)
        logTextView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        logTextView.isVerticallyResizable = true
        logTextView.isHorizontallyResizable = false
        logTextView.autoresizingMask = [.width]
        logTextView.textContainer?.widthTracksTextView = true
        logTextView.textContainer?.containerSize = NSSize(width: 800, height: CGFloat.greatestFiniteMagnitude)
        logTextView.string = ""

        logScroll.documentView = logTextView
    }

    // MARK: - Host wiring

    private func wireHost() {
        host.onStatus = { [weak self] json in
            guard let self = self, self.sessionActive else { return }
            self.status.apply(json: json)
            self.refreshUI()
        }
        host.onLine = { [weak self] line in
            guard let self = self else { return }
            self.appendLogLine(line)
            if self.scanning {
                self.scanParser.consume(line)
            }
        }
        host.onExit = { [weak self] mode, code, normal in
            self?.handleHostExit(mode: mode, code: code, normal: normal)
        }
    }

    // MARK: - Frame polling

    private func startFrameTimer() {
        frameTimer?.invalidate()
        let timer = Timer(timeInterval: Self.frameInterval, repeats: true) { [weak self] _ in
            self?.pollFrames()
        }
        RunLoop.main.add(timer, forMode: .common)
        frameTimer = timer
    }

    /// One ~30 Hz tick: attach to the preview mapping (retrying every 0.5 s
    /// while it is absent), verify it is still the current mapping once a
    /// second, and copy/convert the newest frame when one was published.
    private func pollFrames() {
        let now = ProcessInfo.processInfo.systemUptime

        if !shm.isAttached {
            if now >= nextAttachAttempt {
                nextAttachAttempt = now + Self.attachRetryInterval
                _ = shm.attachIfNeeded()
            }
            return
        }

        if now >= nextLivenessCheck {
            nextLivenessCheck = now + Self.livenessCheckInterval
            if !shm.isStillCurrent() {
                // Host unlinked the preview mapping on exit, or a restarted
                // host replaced it. Drop the old mapping and retry attaching.
                resetPreview()
                return
            }
        }

        if let frame = shm.readLatest(into: &nv12Buffer) {
            lastFrameAt = now
            FrameImage.convert(nv12: nv12Buffer, width: frame.width, height: frame.height, into: &bgraBuffer)
            if let image = FrameImage.makeImage(bgra: bgraBuffer, width: frame.width, height: frame.height) {
                previewView.frameImage = image
                noSignalLabel.isHidden = true
            }
        } else if lastFrameAt > 0, now - lastFrameAt > Self.staleFrameTimeout, previewView.frameImage != nil {
            // The publisher went quiet (session ended or stalled): do not keep
            // showing a stale frame.
            previewView.frameImage = nil
            noSignalLabel.isHidden = false
        }
    }

    private func resetPreview() {
        shm.detach()
        nv12Buffer.removeAll(keepingCapacity: false)
        bgraBuffer.removeAll(keepingCapacity: false)
        nextAttachAttempt = 0
        nextLivenessCheck = 0
        lastFrameAt = 0
        previewView.frameImage = nil
        noSignalLabel.isHidden = false
    }

    // MARK: - Status rendering

    private func refreshUI() {
        let phase = status.phase
        let live = sessionActive && !isStopping && status.isLive
        let sessionBusy = sessionActive || isStopping

        // Connection controls
        endpointField.isEnabled = !sessionBusy && !scanning
        passcodeField.isEnabled = !sessionBusy && !scanning
        codecPopup.isEnabled = !sessionBusy
        scanButton.isEnabled = !sessionBusy && !scanning
        scanButton.title = scanning ? "Scanning…" : "Scan"
        peersPopup.isEnabled = !peers.isEmpty && !sessionBusy && !scanning

        connectButton.title = sessionActive ? (isStopping ? "Stopping…" : "Disconnect") : "Connect"
        connectButton.isEnabled = !isStopping
        connectButton.keyEquivalent = sessionActive ? "" : "\r"
        connectButton.keyEquivalentModifierMask = []

        for button in controlButtons {
            button.isEnabled = live
        }

        // Status panel
        let title: String
        if isStopping {
            title = "Disconnecting…"
        } else {
            switch phase {
            case "idle":
                title = "Idle"
            case "connecting":
                if let endpoint = status.endpoint, !endpoint.isEmpty {
                    title = "Connecting to \(endpoint)…"
                } else {
                    title = "Connecting…"
                }
            case "connected":
                title = status.peer.map { "Connected · \($0)" } ?? "Connected"
            case "streaming":
                title = status.peer.map { "Streaming · \($0)" } ?? "Streaming"
            case "ended":
                title = "Session ended"
            case "error":
                title = "Error"
            default:
                title = phase.prefix(1).uppercased() + String(phase.dropFirst())
            }
        }
        primaryLabel.stringValue = title
        detailLabel.stringValue = detailText(for: phase)

        if let error = status.error, !error.isEmpty {
            errorLabel.stringValue = "Error: \(error)"
            errorLabel.isHidden = false
        } else if phase == "error", !isStopping {
            errorLabel.stringValue = "Error: the host reported a failure."
            errorLabel.isHidden = false
        } else {
            errorLabel.stringValue = ""
            errorLabel.isHidden = true
        }
        phaseDot.dotColor = dotColor(for: phase)
    }

    private func detailText(for phase: String) -> String {
        if phase == "idle" && !scanning {
            return "Enter the phone's address or scan the local network."
        }
        var pieces: [String] = []
        if let selected = status.selected, !selected.isEmpty {
            pieces.append("Format \(selected)")
        }
        if let codec = status.codecDisplay {
            pieces.append("Codec \(codec)")
        }
        if let battery = status.battery {
            pieces.append("Battery \(battery)%")
        }
        if let mic = status.mic {
            pieces.append(mic ? "Mic on" : "Mic off")
        }
        if let audio = status.audioAvailable {
            pieces.append(audio ? "Phone audio available" : "Phone audio unavailable")
        }
        if status.passcodeRequired == true {
            pieces.append("Passcode required")
        }
        if let uid = status.peerUID, !uid.isEmpty {
            pieces.append("UID \(uid.prefix(8))…")
        }
        if pieces.isEmpty {
            return phase == "error" ? "The host could not complete the session." : "No session details yet."
        }
        return pieces.joined(separator: " · ")
    }

    private func dotColor(for phase: String) -> NSColor {
        if isStopping { return .systemGray }
        switch phase {
        case "connecting": return .systemOrange
        case "connected", "streaming": return PhoneAsWebcamTheme.signal
        case "error": return .systemRed
        default: return .tertiaryLabelColor
        }
    }

    // MARK: - Session actions

    @objc private func connectClicked(_ sender: Any?) {
        if sessionActive {
            if isStopping {
                // Second click while the host is still exiting: escalate.
                host.terminateNow()
            } else {
                disconnect()
            }
            return
        }
        guard !scanning, !host.isBusy else { return }

        let endpoint = endpointField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !endpoint.isEmpty else {
            NSSound.beep()
            var failure = HostStatus()
            failure.phase = "error"
            failure.error = "Enter the phone's address (for example 192.168.1.8:4699) or scan for phones."
            status = failure
            refreshUI()
            return
        }
        let passcode = passcodeField.stringValue
        let codec = codecPopup.indexOfSelectedItem == 1 ? 2 : 1
        beginSession(endpoint: endpoint, passcode: passcode.isEmpty ? nil : passcode, codec: codec)
    }

    private func beginSession(endpoint: String, passcode: String?, codec: Int) {
        guard let binary = HostProcess.locateHostBinary() else {
            showMissingHostError()
            return
        }
        resetPreview()

        var starting = HostStatus()
        starting.phase = "connecting"
        starting.endpoint = endpoint
        status = starting
        sessionActive = true
        isStopping = false

        let arguments = HostProcess.sessionArguments(endpoint: endpoint, passcode: passcode, codec: codec)
        if let error = host.start(mode: .session, arguments: arguments) {
            sessionActive = false
            var failure = HostStatus()
            failure.phase = "error"
            failure.error = "Could not start the host: \(error)"
            status = failure
            appendLogLine("[app] failed to start \(binary.path): \(error)")
        } else {
            // Never write the passcode itself into the visible log.
            let redacted = HostProcess.sessionArguments(endpoint: endpoint,
                                                        passcode: passcode == nil ? nil : "••••",
                                                        codec: codec)
            appendLogLine("[app] $ \(binary.lastPathComponent) \(redacted.joined(separator: " "))")
        }
        refreshUI()
    }

    private func disconnect() {
        guard sessionActive, !isStopping else { return }
        isStopping = true
        appendLogLine("[app] → stop")
        host.stop()
        refreshUI()
    }

    private func showMissingHostError() {
        var failure = HostStatus()
        failure.phase = "error"
        failure.error = "Host binary not found. Expected it at Contents/MacOS/phone-as-webcam or Contents/Resources/phone-as-webcam inside phone-as-webcam.app."
        status = failure
        appendLogLine("[app] host binary not found (looked for Contents/MacOS/phone-as-webcam, Contents/Resources/phone-as-webcam, and $PAW_HOST_BIN)")
        refreshUI()
    }

    // MARK: - Discovery actions

    @objc private func scanClicked(_ sender: Any?) {
        guard !sessionActive, !isStopping, !scanning, !host.isBusy else { return }
        guard HostProcess.locateHostBinary() != nil else {
            showMissingHostError()
            return
        }
        scanParser = DiscoveryParser()
        peers = []
        scanning = true
        updatePeersPopup()
        appendLogLine("[app] $ phone-as-webcam \(HostProcess.scanArguments.joined(separator: " "))")
        refreshUI()

        if let error = host.start(mode: .scan, arguments: HostProcess.scanArguments) {
            scanning = false
            updatePeersPopup()
            var failure = HostStatus()
            failure.phase = "error"
            failure.error = "Could not start discovery: \(error)"
            status = failure
            appendLogLine("[app] scan failed to start: \(error)")
            refreshUI()
        }
    }

    @objc private func peerSelected(_ sender: NSPopUpButton) {
        let index = sender.indexOfSelectedItem
        guard index >= 1, index - 1 < peers.count else { return }
        guard let endpoint = peers[index - 1].endpoint else { return }
        endpointField.stringValue = endpoint
        window?.makeFirstResponder(endpointField)
    }

    private func updatePeersPopup() {
        peersPopup.removeAllItems()
        if scanning {
            peersPopup.addItems(withTitles: ["Scanning…"])
            peersPopup.isEnabled = false
            return
        }
        if peers.isEmpty {
            peersPopup.addItems(withTitles: ["Scan for phones"])
            peersPopup.isEnabled = false
            return
        }
        peersPopup.addItems(withTitles: ["Select a phone (\(peers.count))"])
        for peer in peers {
            peersPopup.addItems(withTitles: [peer.displayTitle])
            let index = peersPopup.numberOfItems - 1
            if peer.endpoint == nil {
                // Phones without a direct or ADB route cannot fill the endpoint.
                peersPopup.item(at: index)?.isEnabled = false
            }
        }
        peersPopup.selectItem(at: 0)
        peersPopup.isEnabled = !sessionActive && !scanning
    }

    // MARK: - Phone control actions

    @objc private func micClicked(_ sender: Any?) {
        sendControl("button 10 0", label: "mic toggle")
    }

    @objc private func flashClicked(_ sender: Any?) {
        sendControl("button 2 0", label: "flash")
    }

    @objc private func flipClicked(_ sender: Any?) {
        sendControl("button 3 0", label: "flip")
    }

    @objc private func nextCameraClicked(_ sender: Any?) {
        sendControl("button 5 0", label: "next camera")
    }

    @objc private func shutdownClicked(_ sender: Any?) {
        sendControl("button 11 2", label: "shut down phone app")
    }

    private func sendControl(_ command: String, label: String) {
        guard sessionActive, !isStopping, status.isLive else { return }
        appendLogLine("[app] → \(command)  (\(label))")
        host.send(command)
    }

    // MARK: - Host exit

    private func handleHostExit(mode: HostRunMode, code: Int32, normal: Bool) {
        switch mode {
        case .session:
            let wasStopping = isStopping
            sessionActive = false
            isStopping = false
            resetPreview()

            let clean = normal && code == 0
            var finalStatus = status
            if clean || wasStopping {
                finalStatus.phase = "ended"
                if wasStopping && !clean {
                    finalStatus.error = nil
                }
            } else {
                finalStatus.phase = "error"
                if finalStatus.error == nil || finalStatus.error?.isEmpty == true {
                    finalStatus.error = normal
                        ? "Host exited with code \(code)."
                        : "Host was terminated by signal \(code)."
                }
            }
            status = finalStatus

            if normal {
                appendLogLine("[app] host exited with code \(code)")
            } else {
                appendLogLine("[app] host terminated by signal \(code)")
            }
            refreshUI()

        case .scan:
            scanning = false
            scanParser.finish()
            peers = scanParser.peers
            updatePeersPopup()
            if peers.isEmpty {
                if normal && (code == 0 || scanParser.sawNoPeers) {
                    appendLogLine("[app] scan finished: no phones found")
                } else {
                    let detail = normal ? "exit code \(code)" : "signal \(code)"
                    appendLogLine("[app] scan finished with an error (\(detail))")
                }
            } else {
                appendLogLine("[app] scan finished: \(peers.count) phone(s) found")
            }
            refreshUI()
        }
    }

    // MARK: - Log handling

    /// Queue a line for the log view. Batches lines that arrive in the same
    /// run-loop turn into one text update and keeps only the newest 500 lines.
    private func appendLogLine(_ line: String) {
        pendingLogLines.append(line)
        if !logFlushScheduled {
            logFlushScheduled = true
            DispatchQueue.main.async { [weak self] in self?.flushLog() }
        }
    }

    private func flushLog() {
        logFlushScheduled = false
        guard !pendingLogLines.isEmpty else { return }

        let stickToBottom = isLogAtBottom()
        logLines.append(contentsOf: pendingLogLines)
        pendingLogLines.removeAll(keepingCapacity: true)
        if logLines.count > Self.maxLogLines {
            logLines.removeFirst(logLines.count - Self.maxLogLines)
        }
        logTextView.string = logLines.joined(separator: "\n")
        if stickToBottom {
            scrollLogToBottom()
        }
    }

    private func isLogAtBottom() -> Bool {
        guard let scrollView = logTextView.enclosingScrollView else { return true }
        let visible = scrollView.contentView.bounds
        let documentHeight = logTextView.bounds.height
        if documentHeight <= visible.height + 4 { return true }
        return visible.maxY >= documentHeight - 24
    }

    private func scrollLogToBottom() {
        let length = (logTextView.string as NSString).length
        logTextView.scrollRangeToVisible(NSRange(location: length, length: 0))
    }
}
