package xyz.tether.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class PairingRequestTest {
    @Test
    fun decodedPairingLinkPreservesHostNameAndRelayToken() {
        val request = PairingRequest.parse(
            " tether://pair?relay=wss%3A%2F%2Frelay.example.com%3A8443&host_id=mac-xxxx&" +
                "code=A7K9P2&name=MacBook+Pro+%C2%B7+%E5%B7%A5%E4%BD%9C%E5%AE%A4&access=a%2Bb%3D ",
        )
        assertEquals("wss://relay.example.com:8443", request.relay)
        assertEquals("mac-xxxx", request.hostId)
        assertEquals("A7K9P2", request.code)
        assertEquals("MacBook Pro · 工作室", request.name)
        assertEquals("a+b=", request.access)
    }

    @Test
    fun manualPairingAcceptsLocalDevelopmentRelay() {
        val request = PairingRequest.manual(" Ws://127.0.0.1:8765/ ", " mac_dev-1 ", "10AZ29Q8")
        assertEquals("ws://127.0.0.1:8765", request.relay)
        assertEquals("mac_dev-1", request.hostId)
        assertEquals("10AZ29Q8", request.code)
        assertNull(request.name)
        assertNull(request.access)
    }

    @Test
    fun rejectsAmbiguousOrInvalidPairingLinks() {
        val query = "relay=wss%3A%2F%2Frelay.example.com&host_id=mac-dev&code=A7K9P2"
        val invalidLinks = listOf(
            "https://pair?$query",
            "tether://other?$query",
            "tether://pair/extra?$query",
            "tether://pair?$query#fragment",
            "tether://pair?$query&%68ost_id=another-mac",
            "tether://pair?$query&name=%ZZ",
            "tether://pair?host_id=mac-dev&code=A7K9P2",
            "tether://pair?relay=wss%3A%2F%2Frelay.example.com&code=A7K9P2",
            "tether://pair?relay=wss%3A%2F%2Frelay.example.com&host_id=mac-dev",
            "tether://pair?${query.replace("mac-dev", "m!c")}",
            "tether://pair?${query.replace("A7K9P2", "7K9")}",
        )
        invalidLinks.forEach { link ->
            assertThrows(IllegalArgumentException::class.java) { PairingRequest.parse(link) }
        }
        listOf(
            "https://relay.example.com",
            "wss://user@relay.example.com",
            "wss://relay.example.com/ws/host",
            "wss://relay.example.com:65536",
            "wss://relay.example.com?host_id=bad",
        ).forEach { relay ->
            assertThrows(IllegalArgumentException::class.java) { PairingRequest.manual(relay, "mac-dev", "A7K9P2") }
        }
    }
}
