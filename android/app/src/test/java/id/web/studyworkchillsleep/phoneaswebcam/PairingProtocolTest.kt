package id.web.studyworkchillsleep.phoneaswebcam

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class PairingProtocolTest {
    private val qr =
        "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000"

    @Test
    fun parsesValidPairingOffer() {
        val offer = PairingProtocol.parseOffer(qr)
        assertNotNull(offer)
        offer!!
        assertEquals("192.168.1.25", offer.host)
        assertEquals(51234, offer.port)
        assertEquals("00112233445566778899aabbccddeeff", offer.tokenHex)
        assertEquals(1800000000L, offer.expiresUnix)
        // Case-insensitive token hex is accepted and preserved for the request.
        val upper = PairingProtocol.parseOffer(qr.replace("aabbccddeeff", "AABBCCDDEEFF"))
        assertNotNull(upper)
        assertEquals("PAWPAIR/1 00112233445566778899AABBCCDDEEFF\n", PairingProtocol.requestLine(upper!!))
    }

    @Test
    fun rejectsMalformedPairingOffers() {
        val bad = listOf(
            "",
            "paw-pair:2:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.1.25:0:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:0",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000:extra",
            "paw-pair:1:0.0.0.0:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:224.0.0.1:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:999.1.1.1:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.01.25:51234:00112233445566778899aabbccddeeff:1800000000",
            "paw-pair:1:192.168.1.25:51234:001122:1800000000",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeZZ:1800000000",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000 ",
            "paw-pair:1:192.168.1.25:51234:00112233445566778899aabbccddeeff:1800000000\n",
        )
        for (text in bad) {
            assertNull("expected rejection for $text", PairingProtocol.parseOffer(text))
        }
        assertNull(PairingProtocol.parseOffer("x".repeat(PairingProtocol.MAX_QR_LEN + 1)))
    }

    @Test
    fun parsesReplies() {
        assertEquals(PairingProtocol.Reply.Ok, PairingProtocol.parseReply("OK\n"))
        assertEquals(PairingProtocol.Reply.Ok, PairingProtocol.parseReply("OK\r\n"))
        assertEquals(
            PairingProtocol.Reply.Rejected("expired"),
            PairingProtocol.parseReply("ERR expired\n"),
        )
        assertNull(PairingProtocol.parseReply(""))
        assertNull(PairingProtocol.parseReply("WAT\n"))
        assertNull(PairingProtocol.parseReply("ERR \n"))
        assertNull(PairingProtocol.parseReply("ERR bad code\n"))
        assertNull(PairingProtocol.parseReply("OK"))
        assertNull(PairingProtocol.parseReply("OK\n\r\n"))
        assertNull(PairingProtocol.parseReply("ERR token"))
        assertNull(PairingProtocol.parseReply("OK\n".repeat(60)))
        val offer = PairingProtocol.parseOffer(qr)!!
        assert(!offer.toString().contains(offer.tokenHex))
    }
}
