package org.hiram.phased

import org.hiram.phased.radio.HiramRadioState
import org.hiram.phased.radio.HiramStateParser
import org.hiram.phased.radio.MaidenheadGeo
import org.hiram.phased.radio.RemoteAudioPlayer
import org.hiram.phased.radio.Rfc6455WebSocket
import org.junit.Assert.*
import org.junit.Test
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin

class HiramRadioAndGridTest {

    @Test
    fun remoteUrlAndUuidParsing() {
        assertEquals(
            "https://hiramfirmware.org" to "abc12345-6789",
            HiramStateParser.parseRemoteUrlAndUuid("https://hiramfirmware.org/remote/abc12345-6789"),
        )
        assertEquals(
            "https://hiramfirmware.org" to "my-shack-uuid",
            HiramStateParser.parseRemoteUrlAndUuid("my-shack-uuid"),
        )
        assertEquals(
            "http://192.168.0.55:8787" to "test_session_1",
            HiramStateParser.parseRemoteUrlAndUuid("http://192.168.0.55:8787/remote/test_session_1"),
        )
        assertNull(HiramStateParser.parseRemoteUrlAndUuid("short"))
        assertNull(HiramStateParser.parseRemoteUrlAndUuid(""))
    }

    @Test
    fun rfc6455GoldenAcceptVector() {
        // RFC 6455 Section 1.3 golden key -> accept value
        assertEquals(
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
            Rfc6455WebSocket.computeAccept("dGhlIHNhbXBsZSBub25jZQ=="),
        )
    }

    @Test
    fun maidenheadBoundsDistanceAntimeridianAndMessageParsing() {
        assertTrue(MaidenheadGeo.isValidGrid("CM87"))
        assertTrue(MaidenheadGeo.isValidGrid("en61ab"))
        assertFalse(MaidenheadGeo.isValidGrid("RR73"))
        assertFalse(MaidenheadGeo.isValidGrid("ZZ99"))

        val cm87 = MaidenheadGeo.gridToBounds("CM87")!!
        val en61 = MaidenheadGeo.gridToBounds("EN61")!!
        val db = MaidenheadGeo.distBearing(cm87.centerLat, cm87.centerLon, en61.centerLat, en61.centerLon)
        assertTrue("Expected ~3100 km, got ${db.km}", db.km in 2950..3250)
        assertTrue("Expected ENE bearing, got ${db.az}", db.az in 60..80)

        // Trans-Pacific CM87 -> PM95 splits cleanly across ±180°
        val pm95 = MaidenheadGeo.gridToBounds("PM95")!!
        val segs = MaidenheadGeo.greatCircleSegments(cm87.centerLat, cm87.centerLon, pm95.centerLat, pm95.centerLon, 40)
        assertEquals(2, segs.size)
        for (seg in segs) {
            for (i in 1 until seg.size) {
                assertTrue(abs(seg[i].second - seg[i - 1].second) < 50.0)
            }
        }

        val m1 = MaidenheadGeo.parseGridMessage("CQ DX K2LAB EN61", "NQ6N")!!
        assertEquals("K2LAB", m1.call); assertEquals("EN61", m1.grid); assertTrue(m1.isCq)

        val m2 = MaidenheadGeo.parseGridMessage("CQ 260 W7GJ DN27 [DSP+]", "NQ6N")!!
        assertEquals("W7GJ", m2.call); assertEquals("DN27", m2.grid); assertTrue(m2.isCq)

        val m3 = MaidenheadGeo.parseGridMessage("NQ6N K2LAB RR73", "NQ6N")!!
        assertEquals("K2LAB", m3.call); assertEquals("", m3.grid); assertTrue(m3.isToMe); assertTrue(m3.isQsoDone)

        assertNull(MaidenheadGeo.parseGridMessage("CQ NQ6N CM87", "NQ6N"))
    }

    @Test
    fun parseFirmwareUiReadback() {
        val sample = """
            screen rad950.operate "RAD950" title="FT8"
            state frame=10 keyed=- mode=rad950
            bar call="WP2Z" clock=15:37 gps=lock
            rad950 rad950.operate utc=1 clk=gps ssb=1 call=WP2Z dial=2807400 pwr=1 bw=2 mon=0 saved=18 tx=0
            ft8 on=1 stage=cq hz=1050 rows=2 slot_ms=4200 tries=1 par=1 auto=1 peer="" txmsg="CQ WP2Z FN31"
            ft8_row 0 -11dB 1743Hz "CQ NQ6N CM87"
            ft8_row 1 -9dB 1612Hz "WP2Z NQ6N R-02"
        """.trimIndent()

        val st = HiramStateParser.parseUiReadback(sample, HiramRadioState())
        assertEquals("WP2Z", st.callsign)
        assertEquals(28_074_000L, st.freqHz)
        assertEquals("10m", st.band)
        assertTrue(st.txOk)
        assertEquals("cq", st.ft8.stage)
        assertEquals(1050, st.ft8.txHz)
        assertEquals(18, st.rad950.savedCount)
        assertEquals(2, st.ft8Rows.size)
        assertEquals("CQ NQ6N CM87", st.ft8Rows[0].text)
        assertEquals(-11, st.ft8Rows[0].snr)
    }

    @Test
    fun audioCodecsAndLocalWaterfallFft() {
        // µ-law round-trip linearity check
        for (sample in intArrayOf(-12000, -1500, 0, 1500, 12000)) {
            val u = RemoteAudioPlayer.ulawEncode16(sample).toInt() and 0xFF
            val dec = RemoteAudioPlayer.ulawDecode16(u).toInt()
            assertTrue("ulaw error too large for $sample -> $dec", abs(dec - sample) < 600)
        }
        // 12-bit packed PCM unpack (+1024 and -1024 -> +16384 and -16384)
        val s0 = 1024 and 0xFFF
        val s1 = (-1024) and 0xFFF
        val packed = byteArrayOf(
            (s0 and 0xFF).toByte(),
            (((s0 ushr 8) and 0x0F) or ((s1 and 0x0F) shl 4)).toByte(),
            ((s1 ushr 4) and 0xFF).toByte(),
        )
        val out = RemoteAudioPlayer.unpack12BitPcm(packed, 0, 3)
        assertEquals(2, out.size)
        assertEquals(16384, out[0].toInt())
        assertEquals(-16384, out[1].toInt())

        // 1500 Hz pure sine at 12 kHz -> waterfall peak near bin (1500-350)/(2600-350)*383 ≈ 196
        val pcm = ShortArray(1024) { i -> (sin(2.0 * PI * 1500.0 * i / 12000.0) * 20000.0).toInt().toShort() }
        val wf = RemoteAudioPlayer.computeWaterfallRow384(pcm)
        val pkIdx = wf.indices.maxBy { wf[it].toInt() and 0xFF }
        assertTrue("Expected 1500 Hz peak near bin 196, got $pkIdx", pkIdx in 188..204)
    }
}
