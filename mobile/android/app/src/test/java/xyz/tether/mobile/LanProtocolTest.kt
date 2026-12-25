package xyz.tether.mobile

import java.net.InetAddress
import java.security.KeyStore
import java.security.MessageDigest
import java.security.cert.CertificateException
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.*
import org.junit.Test

class LanProtocolTest {
    private val info = HostInfo("mac-test", "工作室")
    private val manual = SavedHost("wss://old.example", info.hostId, "old", "token", info)
    private val fp = "ab".repeat(32)

    @Test fun legacyKeysPreferSelectedAndKeepConflictingCredentialsAcrossSaves() {
        val old = """[{"relay":"wss://a","hostId":"mac-test","access":null,"deviceToken":"a",
            "hostInfo":{"host_id":"mac-test","host_name":"first"}},
            {"relay":"wss://b","hostId":"mac-test","access":"secret","deviceToken":"b",
            "hostInfo":{"host_id":"mac-test","host_name":"selected"}}]"""
        val records = WireJson.decodeFromString<List<SavedHost>>(old)
        val host = migrateHosts(records + records[1].copy(relay = "wss://c"), "wss://b/mac-test").single()
        assertEquals("mac-test", host.key)
        assertEquals("selected", host.hostInfo.hostName)
        assertEquals("secret", host.access)
        assertEquals("a", host.legacyCopies.single().deviceToken)
        assertEquals(RelayConfigSource.MANUAL, host.relaySource)
        val decoded = WireJson.decodeFromString<List<SavedHost>>(WireJson.encodeToString(listOf(host)))
        assertEquals(host, migrateHosts(decoded, host.key).single())
        assertEquals(host.key, "wss://a/mac-test".stableHostId())
        assertEquals(host.key, host.key.stableHostId())
        assertFalse(host.toString().contains("secret"))
    }

    @Test fun syncRequiresTrustedLinkAndValidSecureRootAndNeverCreatesAPin() {
        val auth = WireJson.decodeFromString<AppFrame.Ok>("""{"host_info":{"host_id":"mac-test","host_name":"M"},
            "snapshot":{},"latest_seq":1,"cert_fingerprint":"$fp",
            "relay_config":{"relay_url":"wss://new.example/","relay_access_token":null}}""")
        val synced = manual.syncRelay(auth.relayConfig, true)
        assertEquals("wss://new.example", synced.relay)
        assertEquals(RelayConfigSource.SYNCED, synced.relaySource)
        assertNull(synced.access)
        assertNull(synced.lanCertFingerprint)
        val pinned = manual.copy(lanCertFingerprint = "cd".repeat(32))
        assertEquals(pinned.lanCertFingerprint, pinned.syncRelay(auth.relayConfig, true).lanCertFingerprint)
        assertEquals(manual, manual.syncRelay(auth.relayConfig, false))
        for (config in listOf(null, JsonNull,
            WireJson.parseToJsonElement("""{"relay_url":"ws://bad","relay_access_token":"bad"}"""),
            WireJson.parseToJsonElement("""{"relay_url":"wss://bad/path","relay_access_token":"bad"}"""),
            WireJson.parseToJsonElement("""{"relay_url":"wss://bad","relay_access_token":12}"""))) {
            assertEquals(manual, manual.syncRelay(config, true))
        }
        val token = WireJson.parseToJsonElement("""{"relay_url":"wss://b","relay_access_token":"rotated"}""")
        val updated = synced.syncRelay(token, true)
        assertEquals("rotated", updated.access)
        val clear = WireJson.parseToJsonElement("""{"cleared":true}""")
        assertEquals(manual, manual.syncRelay(clear, true))
        assertEquals(updated, updated.syncRelay(clear, false))
        assertNull(updated.syncRelay(clear, true).relay)
        assertNull(updated.syncRelay(clear, true).access)
    }

    @Test fun sasMatchesMacLeadingZeroVectorAndBothInitiatorsUseSameEnvelope() {
        assertEquals("091-301", lanSas(fp, "mac-test", "pixel", "0".repeat(31) + "3"))
        val nonce = lanNonce()
        assertTrue(nonce.matches(Regex("[0-9a-f]{32}")))
        for (origin in listOf("phone", "host")) {
            val frame = RelayFrame.Forward(AppFrame.LanRequest("pixel", "手机", nonce, origin))
            val json = WireJson.parseToJsonElement(WireJson.encodeToString<RelayFrame>(frame)).jsonObject
            assertEquals(WireJson.parseToJsonElement("""{"type":"relay.forward","payload":{
                "type":"auth.lan_request","device_id":"pixel","device_name":"手机",
                "nonce":"$nonce","initiated_by":"$origin"}}"""), json)
        }
        val pending = WireJson.decodeFromString<AppFrame>("""{"type":"auth.lan_pending","request_id":"x","expires_in_sec":60}""")
        assertEquals(AppFrame.LanPending("x", 60), pending)
        val paired = WireJson.decodeFromString<AppFrame>("""{"type":"auth.paired","device_id":"d","device_token":"token",
            "host_info":{"host_name":"Mac","host_id":"mac-test"},"cert_fingerprint":"$fp","relay_config":{"cleared":true}}""")
        assertEquals(fp, (paired as AppFrame.Paired).certFingerprint)
        assertNotNull(paired.relayConfig)
    }

    @Test fun lanPairingRequiresExplicitFullFingerprintMatchingTls() {
        val paired = AppFrame.Paired("device", "token", info, fp)
        paired.verifyLanPairing("device", info.hostId, fp)
        for (reply in listOf(null, "", fp.take(16), fp.uppercase(), fp.dropLast(1) + "0")) {
            assertThrows(IllegalStateException::class.java) {
                paired.copy(certFingerprint = reply).verifyLanPairing("device", info.hostId, fp)
            }
        }
    }

    @Test fun tlsChecksLeafDerAndNeverDowngradesPinToMatchingPrefix() {
        val managers = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm()).apply {
            init(null as KeyStore?)
        }
        val cert = managers.trustManagers.filterIsInstance<X509TrustManager>().first().acceptedIssuers.first()
        val der = cert.encoded
        val hash = MessageDigest.getInstance("SHA-256").digest(der).joinToString("") { "%02x".format(it) }
        val first = LanTls(null, hash.take(16))
        first.checkServerTrusted(arrayOf(cert), "RSA")
        assertEquals(hash, first.fingerprint)
        val changed = hash.dropLast(1) + if (hash.last() == '0') "1" else "0"
        val pinned = LanTls(changed, hash.take(16))
        assertThrows(CertificateException::class.java) { pinned.checkServerTrusted(arrayOf(cert), "RSA") }
        assertTrue(pinned.mismatch)
        assertNull(pinned.fingerprint)
        val exact = LanTls(hash)
        exact.checkServerTrusted(arrayOf(cert), "RSA")
        der[0] = (der[0].toInt() xor 1).toByte()
        assertFalse(exact.verifyDer(der))
        assertFalse(LanTls(null, hash.take(16)).verifyDer(der))
    }

    @Test fun phoneNamesEndOnUtf8CodePointBoundaries() {
        assertEquals("中".repeat(21), phoneTxtName("中".repeat(22)))
        assertEquals("a".repeat(64), phoneTxtName("a".repeat(65)))
        assertEquals("中".repeat(20) + "🙂", phoneTxtName("中".repeat(20) + "🙂x"))
        assertEquals("a".repeat(61), phoneTxtName("a".repeat(61) + "🙂"))
    }

    @Test fun frameLimitUsesUtf8IncludingEnvelope() {
        val text = "🙂".repeat(2 * 1024 * 1024)
        assertTrue(text.fitsFrame())
        assertFalse((text + "a").fitsFrame())
        assertFalse("中".repeat(3 * 1024 * 1024).fitsFrame())
    }

    @Test fun inviteUsesSocketPeerAndRejectsInvalidRouteLengthAndPublicFields() {
        val peer = InetAddress.getByName("192.168.1.15")
        val body = """{"v":1,"host_id":"mac-test","host_name":"工作室","lan_port":443,"ip":"192.168.1.99",
            "cert_fp_prefix":"0123456789abcdef","os_version":"15","tether_version":"1"}"""
        fun parse(value: String, length: Int = value.encodeToByteArray().size, method: String = "POST"): LanMac {
            val input = "$method /tether/lan-invite HTTP/1.1\r\nContent-Length: $length\r\n\r\n$value"
            return readLanInvite(input.byteInputStream(), peer)
        }
        assertEquals(LanAddress("192.168.1.15", 443), parse(body).address)
        assertEquals("工作室", parse(body + " ".repeat(8192 - body.encodeToByteArray().size)).info.hostName)
        assertThrows(IllegalArgumentException::class.java) { parse(body, 8193) }
        assertThrows(IllegalArgumentException::class.java) { parse(body, method = "GET") }
        assertThrows(IllegalArgumentException::class.java) { parse(body.replace("443", "65536")) }
        assertThrows(IllegalArgumentException::class.java) { parse(body.replace("abcdef", "ABCDEF")) }
        assertThrows(IllegalArgumentException::class.java) { parse(body, 8192) }
        val ipv6 = InetAddress.getByName("fd00::2")
        assertEquals(peer, lanAddress(listOf(ipv6, peer)))
        assertEquals(ipv6, lanAddress(listOf(InetAddress.getByName("fe80::1"), ipv6)))
        assertNull(lanAddress(listOf("127.0.0.1","169.254.0.1","::","ff02::1").map(InetAddress::getByName)))
    }
}
