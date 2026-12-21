import Foundation

/// One peer parsed from `phone-as-webcam discover --seconds 2` output
/// (`format_peers` in `crates/host/src/discover.rs`).
struct DiscoveredPeer: Equatable {
    let uid: String
    let name: String
    /// Endpoint to type into the endpoint field: the address after `direct `
    /// or `adb ` in `session_target=`, with `ipv4`/`adb_port` as a fallback.
    let endpoint: String?
    let sessionTarget: String?
    let ipv4: String?
    let adbPort: String?

    var displayTitle: String {
        let title = name.isEmpty ? "Unnamed phone" : name
        if let endpoint = endpoint {
            return "\(title) — \(endpoint)"
        }
        return "\(title) (no route)"
    }
}

/// Incremental parser for the `[discover] ...` lines the host prints for
/// `discover`. Feed every stdout line in order; completed peers accumulate in
/// `peers`.
struct DiscoveryParser {
    private(set) var peers: [DiscoveredPeer] = []
    private(set) var sawNoPeers = false
    private var pending: (uid: String, name: String)?

    /// Consume one stdout line (with or without the `[discover] ` prefix).
    mutating func consume(_ rawLine: String) {
        guard let marker = rawLine.range(of: "[discover]") else { return }
        let rest = String(rawLine[marker.upperBound...]).trimmingCharacters(in: .whitespaces)
        guard !rest.isEmpty else { return }

        if rest.contains("no peers found") {
            flushPending()
            sawNoPeers = true
            return
        }
        // Peer header: "[1] uid=<32hex> name=\"...\" category=... sources=... flags=0x.."
        if rest.hasPrefix("["), rest.contains(" uid=") {
            handlePeerHeader(rest)
            return
        }
        // Continuation: "ipv4=... ipv6=... adb_port=... usb=... session_target=..."
        if rest.contains("session_target=") {
            handleTargetLine(rest)
        }
    }

    /// Finish parsing: any peer header that never received a continuation line
    /// is still reported (without an endpoint).
    mutating func finish() {
        flushPending()
    }

    // MARK: - Peer header

    private mutating func handlePeerHeader(_ line: String) {
        flushPending()
        guard let uidMarker = line.range(of: " uid=") else { return }
        let afterUID = line[uidMarker.upperBound...]
        let uid = String(afterUID.prefix { !$0.isWhitespace })
        guard !uid.isEmpty else { return }

        var name = "Phone"
        if let nameMarker = line.range(of: " name=") {
            let afterName = line[nameMarker.upperBound...]
            if afterName.first == "\"" {
                name = Self.parseQuotedName(String(afterName.dropFirst()))
            } else {
                let token = String(afterName.prefix { !$0.isWhitespace })
                if !token.isEmpty { name = token }
            }
        }
        pending = (uid: uid, name: name)
    }

    /// Decode a Rust `{:?}`-style quoted string (the text after the opening
    /// quote). Stops at the closing quote and understands `\\`, `\"`, `\n`,
    /// `\r`, `\t`, `\0` and `\u{HEX}` escapes.
    static func parseQuotedName(_ text: String) -> String {
        var result = ""
        var escaped = false
        var unicodeHex: String?

        for character in text {
            if var hex = unicodeHex {
                if hex.isEmpty && character == "{" { continue }
                if character == "}" {
                    if let value = UInt32(hex, radix: 16), let scalar = UnicodeScalar(value) {
                        result.unicodeScalars.append(scalar)
                    }
                    unicodeHex = nil
                } else {
                    hex.append(character)
                    unicodeHex = hex
                }
                continue
            }
            if escaped {
                escaped = false
                switch character {
                case "n": result.append("\n")
                case "r": result.append("\r")
                case "t": result.append("\t")
                case "0": result.append("\0")
                case "\\": result.append("\\")
                case "\"": result.append("\"")
                case "'": result.append("'")
                case "u": unicodeHex = ""
                default: result.append(character)
                }
                continue
            }
            if character == "\\" {
                escaped = true
                continue
            }
            if character == "\"" { break }
            result.append(character)
        }
        return result
    }

    // MARK: - Target / address line

    private mutating func handleTargetLine(_ line: String) {
        let ipv4 = Self.token(after: "ipv4=", in: line)
        let adbPort = Self.token(after: "adb_port=", in: line)

        var target: String?
        var endpoint: String?
        if let marker = line.range(of: "session_target=") {
            let raw = String(line[marker.upperBound...]).trimmingCharacters(in: .whitespaces)
            target = raw
            if raw.hasPrefix("direct ") {
                let value = String(raw.dropFirst("direct ".count)).trimmingCharacters(in: .whitespaces)
                if !value.isEmpty { endpoint = value }
            } else if raw.hasPrefix("adb ") {
                let value = String(raw.dropFirst("adb ".count)).trimmingCharacters(in: .whitespaces)
                if !value.isEmpty { endpoint = value }
            }
        }
        // Fallback when session_target is "none" or absent: ADB local forward
        // wins over the direct IPv4 address (phone listens on 4699 by default).
        if endpoint == nil {
            if let port = adbPort, !port.isEmpty, port != "none", port != "null" {
                endpoint = "127.0.0.1:\(port)"
            } else if let address = ipv4, !address.isEmpty, address != "none", address != "null" {
                endpoint = "\(address):4699"
            }
        }

        if let header = pending {
            peers.append(DiscoveredPeer(uid: header.uid,
                                        name: header.name,
                                        endpoint: endpoint,
                                        sessionTarget: target,
                                        ipv4: ipv4,
                                        adbPort: adbPort))
            pending = nil
        }
    }

    private mutating func flushPending() {
        guard let header = pending else { return }
        peers.append(DiscoveredPeer(uid: header.uid,
                                    name: header.name,
                                    endpoint: nil,
                                    sessionTarget: nil,
                                    ipv4: nil,
                                    adbPort: nil))
        pending = nil
    }

    private static func token(after key: String, in line: String) -> String? {
        guard let marker = line.range(of: key) else { return nil }
        let rest = line[marker.upperBound...]
        return String(rest.prefix { !$0.isWhitespace })
    }
}
