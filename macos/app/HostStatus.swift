import Foundation

/// Latest status snapshot reported by the host on stdout as
/// `[status] {"phase":...}` lines while `--stdin-control` is active.
///
/// The host is expected to emit every key on every line (with JSON `null` for
/// absent values), so a present-but-null key clears the field and a missing
/// key leaves the previous value untouched. Unknown keys are ignored.
struct HostStatus: Equatable {
    var phase: String = "idle"
    var endpoint: String?
    var peer: String?
    var peerUID: String?
    var selected: String?
    var codec: String?
    var battery: Int?
    var mic: Bool?
    var audioAvailable: Bool?
    var error: String?
    var passcodeRequired: Bool?

    /// The prefix the host puts in front of each status JSON object.
    static let linePrefix = "[status] "

    /// Phases in which the phone session is up and control commands make sense.
    var isLive: Bool {
        phase == "connected" || phase == "streaming"
    }

    var codecDisplay: String? {
        guard let raw = codec?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        switch raw.lowercased() {
        case "h264", "h.264", "avc": return "H.264"
        case "hevc", "h265", "h.265": return "HEVC"
        default: return raw.uppercased()
        }
    }

    /// Apply one decoded `[status]` JSON object on top of this snapshot.
    mutating func apply(json: [String: Any]) {
        if let value = json["phase"] {
            if let text = Self.string(value), !text.isEmpty {
                phase = text.lowercased()
            }
        }
        if json.keys.contains("endpoint") { endpoint = Self.string(json["endpoint"]) }
        if json.keys.contains("peer") { peer = Self.string(json["peer"]) }
        if json.keys.contains("peer_uid") { peerUID = Self.string(json["peer_uid"]) }
        if json.keys.contains("selected") { selected = Self.string(json["selected"]) }
        if json.keys.contains("codec") { codec = Self.string(json["codec"]) }
        if json.keys.contains("battery") { battery = Self.int(json["battery"]) }
        if json.keys.contains("mic") { mic = Self.bool(json["mic"]) }
        if json.keys.contains("audio_available") { audioAvailable = Self.bool(json["audio_available"]) }
        if json.keys.contains("error") { error = Self.string(json["error"]) }
        if json.keys.contains("passcode_required") { passcodeRequired = Self.bool(json["passcode_required"]) }
    }

    /// Parse the JSON payload of a `[status] ` line. Returns nil when the line
    /// is not a well-formed status object (the caller can then log it instead).
    static func parseStatusLine(_ line: String) -> [String: Any]? {
        guard line.hasPrefix(linePrefix) else { return nil }
        let payload = String(line.dropFirst(linePrefix.count))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !payload.isEmpty, let data = payload.data(using: .utf8) else { return nil }
        guard let object = try? JSONSerialization.jsonObject(with: data, options: []),
              let json = object as? [String: Any] else { return nil }
        return json
    }

    // MARK: - Tolerant JSON value helpers

    private static func string(_ value: Any?) -> String? {
        guard let value = value, !(value is NSNull) else { return nil }
        if let text = value as? String { return text }
        return nil
    }

    private static func bool(_ value: Any?) -> Bool? {
        guard let value = value, !(value is NSNull) else { return nil }
        if let flag = value as? Bool { return flag }
        if let number = value as? NSNumber { return number.boolValue }
        if let text = value as? String {
            switch text.lowercased() {
            case "true", "1", "yes": return true
            case "false", "0", "no": return false
            default: return nil
            }
        }
        return nil
    }

    private static func int(_ value: Any?) -> Int? {
        guard let value = value, !(value is NSNull) else { return nil }
        if value is Bool { return nil }
        if let integer = value as? Int { return integer }
        if let number = value as? NSNumber { return number.intValue }
        if let double = value as? Double { return Int(double) }
        if let text = value as? String { return Int(text) }
        return nil
    }
}
