package id.web.studyworkchillsleep.phoneaswebcam

import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.charset.StandardCharsets

/**
 * Local QR pairing protocol (FR-005), separate from the TCP 4699 session.
 *
 * QR payload: `paw-pair:1:<host-ipv4>:<port>:<32-hex-token>:<expires-unix-secs>`
 * Request:    `PAWPAIR/1 <32-hex-token>\n`
 * Reply:      `OK\n` or `ERR <code>\n`
 *
 * Tokens and QR payloads must never be logged. Pairing only authenticates the
 * connection hand-off; the normal `0x17` session passcode gate is unchanged.
 */
object PairingProtocol {
    const val QR_PREFIX = "paw-pair:1:"
    const val REQUEST_PREFIX = "PAWPAIR/1 "
    const val OK_REPLY = "OK"
    const val ERROR_PREFIX = "ERR "
    const val MAX_QR_LEN = 128
    const val MAX_LINE_LEN = 96

    data class Offer(
        val host: String,
        val port: Int,
        val tokenHex: String,
        val expiresUnix: Long,
    ) {
        // Never expose the pairing token through logs/crash reports.
        override fun toString(): String =
            "Offer(host=$host, port=$port, token=<redacted>, expiresUnix=$expiresUnix)"
    }

    sealed class Reply {
        object Ok : Reply()
        data class Rejected(val code: String) : Reply()
    }

    sealed class SendResult {
        object Ok : SendResult()
        data class Rejected(val code: String) : SendResult()
        data class Failed(val message: String) : SendResult()
    }

    fun parseOffer(text: String): Offer? {
        if (text.length > MAX_QR_LEN || text.any { it.code > 127 || it.isWhitespace() }) return null
        if (!text.startsWith(QR_PREFIX)) return null
        val fields = text.substring(QR_PREFIX.length).split(':')
        if (fields.size != 4) return null
        val host = fields[0]
        if (!isIpv4(host)) return null
        if (host == "0.0.0.0" || host == "255.255.255.255") return null
        val octets = host.split('.').map { it.toIntOrNull() ?: return null }
        if (octets[0] in 224..239) return null // multicast
        val port = fields[1].toIntOrNull() ?: return null
        if (port !in 1..65535) return null
        val token = fields[2]
        if (token.length != 32 || !token.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) return null
        val expiresText = fields[3]
        if (expiresText.isEmpty() || expiresText.length > 20 || !expiresText.all { it.isDigit() }) return null
        val expires = expiresText.toLongOrNull() ?: return null
        if (expires <= 0L) return null
        return Offer(host, port, token, expires)
    }

    private fun isIpv4(host: String): Boolean {
        val parts = host.split('.')
        if (parts.size != 4) return false
        return parts.all { part ->
            part.isNotEmpty() && part.length <= 3 &&
                !(part.length > 1 && part.startsWith('0')) &&
                part.all { it in '0'..'9' } &&
                part.toIntOrNull()?.let { it in 0..255 } == true
        }
    }

    fun requestLine(offer: Offer): String = "$REQUEST_PREFIX${offer.tokenHex}\n"

    fun parseReply(line: String): Reply? {
        if (line.length > MAX_LINE_LEN || line.any { it.code > 127 }) return null
        if (!line.endsWith("\n")) return null
        val body = if (line.endsWith("\r\n")) {
            line.substring(0, line.length - 2)
        } else {
            line.substring(0, line.length - 1)
        }
        if (body == OK_REPLY) return Reply.Ok
        if (!body.startsWith(ERROR_PREFIX)) return null
        val code = body.substring(ERROR_PREFIX.length)
        if (code.isEmpty() || code.length > 24) return null
        if (!code.all { it in '0'..'9' || it in 'a'..'z' || it in 'A'..'Z' || it == '_' || it == '-' }) return null
        return Reply.Rejected(code)
    }

    /** Sends the pairing request to the desktop host and parses its reply. */
    fun send(offer: Offer, timeoutMs: Int = 4000): SendResult {
        return try {
            Socket().use { socket ->
                socket.connect(InetSocketAddress(offer.host, offer.port), timeoutMs)
                socket.soTimeout = timeoutMs
                socket.tcpNoDelay = true
                val out = socket.getOutputStream()
                out.write(requestLine(offer).toByteArray(StandardCharsets.US_ASCII))
                out.flush()
                val reader = BufferedReader(InputStreamReader(socket.getInputStream(), StandardCharsets.US_ASCII))
                val line = readBoundedLine(reader) ?: return SendResult.Failed("empty pairing reply")
                when (val reply = parseReply(line)) {
                    is Reply.Ok -> SendResult.Ok
                    is Reply.Rejected -> SendResult.Rejected(reply.code)
                    null -> SendResult.Failed("malformed pairing reply")
                }
            }
        } catch (t: Throwable) {
            SendResult.Failed(t.javaClass.simpleName)
        }
    }

    private fun readBoundedLine(reader: BufferedReader): String? {
        val builder = StringBuilder()
        while (builder.length <= MAX_LINE_LEN) {
            val value = reader.read()
            if (value < 0) break
            builder.append(value.toChar())
            if (value == '\n'.code) break
        }
        return if (builder.isEmpty()) null else builder.toString()
    }
}
