package org.hiram.phased

import org.hiram.phased.dsp.*
import org.hiram.phased.flash.SerialTransport
import org.hiram.phased.link.FrameAccumulator
import org.hiram.phased.link.HiramProtocol
import org.hiram.phased.link.UsbRadioNode
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.PI
import kotlin.math.abs

class PhasedDspAndProtocolTest {

    @Test
    fun mode3dOffPreserves2dParity() {
        val dsp = PhasedDsp(4)
        dsp.freqHz = 7_050_000.0
        dsp.zOverrideM = arrayOf(0.0, 18.3, 0.0, 18.3)
        dsp.mode3d = false
        val a0 = dsp.steeringVec(45.0, 0.0)
        val a35 = dsp.steeringVec(45.0, 35.0)
        for (k in 0 until 4) {
            assertTrue(abs(a0[k].re - a35[k].re) < 1e-12 && abs(a0[k].im - a35[k].im) < 1e-12)
        }
        assertEquals(0.0, dsp.effectiveDzM(), 1e-12)
    }

    @Test
    fun mode3dMvdrRejectsSameAzimuthGroundwaveAndSlantCalConverges() {
        val dsp = PhasedDsp(4)
        dsp.freqHz = 7_050_000.0
        dsp.spacingM = 20.0
        dsp.mode3d = true
        dsp.mode = CombineMode.SteerNull
        dsp.steerAzDeg = 45.0
        dsp.steerElDeg = 15.0
        dsp.zOverrideM = arrayOf(0.0, 18.3, 0.0, 18.3)

        val aDx = dsp.steeringVec(45.0, 15.0)
        val aGnd = dsp.steeringVec(45.0, 0.0)
        val phDiff = abs((aDx[1] * aGnd[1].conj()).arg())
        assertTrue("roof node must separate 15° DX from 0° groundwave ($phDiff)", phDiff > 0.5)

        repeat(6) {
            val blk = dsp.genSimBlock(128, 1000.0)
            dsp.processBlock(blk, 1000.0, 24_000)
        }
        assertTrue(
            "expected >12 dB rejection between 15° DX (${dsp.elPatternDb[3]}) and 0° QRM (${dsp.elPatternDb[0]})",
            dsp.elPatternDb[3] - dsp.elPatternDb[0] > 12f
        )

        dsp.clearStaticCal()
        val xyz = dsp.elementsXyz()
        val calPt = Vec3(15.0, 0.0, 0.0)
        val lambda = 299_792_458.0 / dsp.freqHz
        val d0 = PhasedDsp.slantDist(xyz[0], calPt)
        for (k in 0 until 4) {
            val dk = PhasedDsp.slantDist(xyz[k], calPt)
            dsp.nbR0k[k] = C64.fromPolar(1.0, 2.0 * PI * (dk - d0) / lambda)
        }
        dsp.calibrateKnownXyz(calPt.x, calPt.y, calPt.z)
        assertTrue("slant cal residual should be ~0 (${dsp.staticCalRad[1]})", abs(dsp.staticCalRad[1]) < 1e-6)
    }

    @Test
    fun decodes3d2dAndNofixPnt() {
        fun pack(kind: Int, sats: Int, hdop: Int, latE7: Int, lonE7: Int, altDm: Int, age: Int): ByteArray {
            return ByteBuffer.allocate(18).order(ByteOrder.LITTLE_ENDIAN)
                .put(kind.toByte())
                .put(sats.toByte())
                .putShort(hdop.toShort())
                .putInt(latE7)
                .putInt(lonE7)
                .putInt(altDm)
                .putShort(age.toShort())
                .array()
        }

        val fix3d = HiramProtocol.decodePhasedPntReply(pack(3, 9, 11, 418781136, -876297982, 1824, 1))
        assertNotNull(fix3d)
        assertEquals(3, fix3d!!.kind)
        assertEquals(9, fix3d.satsUsed)
        assertEquals(182.4, fix3d.altM!!, 1e-6)

        val fix2d = HiramProtocol.decodePhasedPntReply(pack(2, 4, 24, 418781136, -876297982, Int.MIN_VALUE, 3))
        assertNotNull(fix2d)
        assertNull(fix2d!!.altM)

        assertNull(HiramProtocol.decodePhasedPntReply(pack(0, 0, 0, 0, 0, Int.MIN_VALUE, 65535)))
    }

    @Test
    fun cobsAndCrc16RoundTrip() {
        val wire = HiramProtocol.buildAtomicTuneStart(seq = 7, freqHz = 14_030_000, centerHz = 1200, rateHz = 250)
        val acc = FrameAccumulator()
        var got: FrameAccumulator.DecodedFrame? = null
        acc.feed(wire) { got = it }
        assertNotNull(got)
        assertEquals(HiramProtocol.FRAME_PHASED_IQ, got!!.msg)
        assertEquals(7, got!!.seq)
        assertEquals(11, got!!.payload.size)
        assertEquals(2.toByte(), got!!.payload[0])
    }

    @Test
    fun refTrackLocksAt250SpsWithSmallCrystalOffset() {
        val dsp = PhasedDsp(4)
        dsp.refTrack = true
        dsp.refOffsetHz = -60.0
        // Simulate 4 phase-continuous radios at 250 sps (32-sample blocks) with +10 Hz offset (-50 Hz actual)
        val n = 32
        val fs = 250.0
        for (b in 0 until 8) {
            val blk = List(4) { k ->
                List(n) { i ->
                    val t = (b * n + i) / fs
                    C64.fromPolar(0.25, 2.0 * PI * -50.0 * t + 0.6 * k) + C64.fromPolar(0.01, 2.0 * PI * 35.0 * t)
                }
            }
            dsp.processBlock(blk, fs, 24_000)
        }
        assertTrue("expected refLocked=true at 250 sps (snr=${dsp.calSnrDb})", dsp.refLocked)
        assertTrue("expected calSnrDb >= 15 dB (${dsp.calSnrDb})", dsp.calSnrDb >= 15.0)
        assertTrue("expected calDfHz[0] ~+10 Hz (${dsp.calDfHz[0]})", abs(dsp.calDfHz[0] - 10.0) < 1.0)
        // Verify rolling 128-sample phase origin aligns radio 1 to radio 0 within < 0.05 rad
        assertTrue("expected calPhaseRad[1] ~+0.6 rad (${dsp.calPhaseRad[1]})", abs(dsp.calPhaseRad[1] - 0.6) < 0.05)
    }

    @Test
    fun refTrackLocksSingleRadioAndDivergentSi4732Crystals() {
        // 1. Single radio with +60 Hz crystal offset during wide-search Auto-Find sweep
        val dsp1 = PhasedDsp(1)
        dsp1.refTrack = true
        dsp1.refWideSearch = true
        dsp1.refOffsetHz = -60.0
        val n = 32
        val fs = 250.0
        for (b in 0 until 8) {
            val blk1 = listOf(List(n) { i -> C64.fromPolar(0.25, 2.0 * PI * 0.0 * ((b * n + i) / fs)) })
            dsp1.processBlock(blk1, fs, 24_000)
        }
        assertTrue("single radio must achieve refLocked (snr=${dsp1.calSnrDb})", dsp1.refLocked)
        assertTrue("measured df0 should be ~+60 Hz (got ${dsp1.calDfHz[0]})", abs(dsp1.calDfHz[0] - 60.0) < 2.0)

        // 2. Two radios whose SI4732 crystals differ by 40 Hz from each other (-80 Hz vs -40 Hz, both within ±45 Hz of -60 Hz)
        val dsp2 = PhasedDsp(2)
        dsp2.refTrack = true
        dsp2.refOffsetHz = -60.0
        val freqs = doubleArrayOf(-80.0, -40.0)
        for (b in 0 until 8) {
            val blk2 = List(2) { k ->
                List(n) { i ->
                    val t = (b * n + i) / fs
                    C64.fromPolar(0.25, 2.0 * PI * freqs[k] * t + 0.9 * k)
                }
            }
            dsp2.processBlock(blk2, fs, 24_000)
        }
        assertTrue("divergent crystals must still lock (snr=${dsp2.calSnrDb})", dsp2.refLocked)
        assertTrue("df0 ~-20 Hz (${dsp2.calDfHz[0]})", abs(dsp2.calDfHz[0] - (-20.0)) < 1.5)
        assertTrue("df1 ~+20 Hz (${dsp2.calDfHz[1]})", abs(dsp2.calDfHz[1] - 20.0) < 1.5)
        assertTrue("per-node SNR populated for both nodes", dsp2.calSnrPerNode[0] > 10.0 && dsp2.calSnrPerNode[1] > 10.0)
    }

    @Test
    fun remoteSnapshotSerializesPerNodeTelemetryAndCompactMode() {
        val snap = org.hiram.phased.engine.ArraySnapshot(
            isLive = true,
            freqHz = 14_030_000,
            centerHz = 1200,
            rateHz = 250,
            agcLevel = 10,
            mode = CombineMode.SteerNull,
            polarMode = PolarMode.Beam,
            mrcTarget = MrcTarget.Cursor,
            layout = ArrayLayout.Polygon,
            mode3d = false,
            steerAzDeg = 45.0,
            steerElDeg = 15.0,
            nullAzDeg = 155.0,
            nullElDeg = 0.0,
            manualPhaseDeg = 0.0,
            manualGainDb = 0.0,
            spacingM = 14.0,
            cwOffsetHz = 35.0,
            cwPitchHz = 700.0,
            refTrack = true,
            refOffsetHz = -60.0,
            refLocked = true,
            calSnrDb = 23.4,
            calDfHz0 = -2.5,
            calDfHz = doubleArrayOf(-2.5, 11.0),
            calPhaseDeg = doubleArrayOf(0.0, 34.5),
            calSnrPerNode = doubleArrayOf(24.1, 23.4),
            hasStaticCal = false,
            floorDeltaDb = -4.2f,
            sigAz = SignalAzimuth.Unambiguous(120f),
            patternDb = FloatArray(72) { -3f },
            rdfNorm = FloatArray(72) { 0.5f },
            elPatternDb = FloatArray(19) { -2f },
            elRdfNorm = FloatArray(19) { 0.4f },
            specRefDb = FloatArray(256) { -50f },
            specCombDb = FloatArray(256) { -54f },
            elementsXyz = listOf(Vec3(0.0, 0.0, 0.0), Vec3(14.0, 0.0, 0.0)),
            effectiveSpacingM = 14.0,
            effectiveDzM = 0.0,
            nodes = listOf(
                org.hiram.phased.engine.NodeTelemetry("ble:6B:08:E8", radioId = "0YGMJ", fwBuild = "8b154ff", status = "Streaming", rssiDbm = -72, packets = 100, rms = 0.35f),
                org.hiram.phased.engine.NodeTelemetry("ble:11:22:33", radioId = "5MMQA", fwBuild = "e8bc3a9", status = "Streaming", rssiDbm = -68, packets = 99, rms = 0.31f),
            ),
            beaconStatus = "HackRF TX 14.031812 MHz (VGA 8 dB)",
            beaconHealth = org.hiram.phased.engine.LinkHealth.ONLINE,
            beaconEnabled = true,
            beaconFreqHz = 14_031_812L,
            beaconVgaDb = 8,
            beaconTxMbps = 4.01f,
            beaconTrimHz = 672L,
            beaconPpm = 47.9,
            beaconHunting = false,
            huntStatus = "LOCKED!",
            audioMuted = true,
            expectedFwBuild = "8b154ff",
            remoteUrls = listOf("http://192.168.0.167:8765"),
        )
        val fullJson = org.hiram.phased.remote.RemoteControlServer.snapshotToJson(snap, compact = false)
        assertTrue(fullJson.contains("\"calPhaseDeg\":34.5"))
        assertTrue(fullJson.contains("\"calDfHz\":11.00"))
        assertTrue(fullJson.contains("\"specCombDb\":["))
        assertTrue(fullJson.contains("\"expectedFwBuild\":\"8b154ff\""))
        assertTrue(fullJson.contains("\"fwBuild\":\"8b154ff\""))
        assertTrue(fullJson.contains("\"fwBuild\":\"e8bc3a9\""))
        assertTrue(fullJson.contains("\"http://192.168.0.167:8765\""))

        val compactJson = org.hiram.phased.remote.RemoteControlServer.snapshotToJson(snap, compact = true)
        assertTrue(compactJson.contains("\"refLocked\":true"))
        assertFalse(compactJson.contains("\"specCombDb\""))
    }

    @Test
    fun uidCrockfordMatchesFirmwareUidText() {
        // Exact vector from crates/ferrite-app/src/tests/radio_activity.rs:
        // [0x3F2A_91C0, 0x7D44_0E18, 0xA2B6_5C93] -> "R28JM FRR1S 27V4T WPTH0"
        val uid12 = byteArrayOf(
            0xC0.toByte(), 0x91.toByte(), 0x2A, 0x3F,
            0x18, 0x0E, 0x44, 0x7D,
            0x93.toByte(), 0x5C, 0xB6.toByte(), 0xA2.toByte(),
        )
        assertEquals("R28JMFRR1S27V4TWPTH0", HiramProtocol.uidBytesToCrockford(uid12))
        // INFO body: arbitrary prefix + 12-byte UID + 2-byte layout tail
        val infoBody = ByteArray(20)
        System.arraycopy(uid12, 0, infoBody, infoBody.size - 14, 12)
        assertEquals("R28JM", HiramProtocol.decodeShortRadioIdFromInfo(infoBody))
        assertNull(HiramProtocol.decodeShortRadioIdFromInfo(ByteArray(20)))
    }

    @Test
    fun decodesFwBuildFromUiRadioReply() {
        val text = "firmware version=v0.9.8 build=8b154ff official=0 tx=1 bench=0 dry=0\nradio uid=0YGMJ"
        // Body after status byte: [more_flag, ascii...]
        val body = byteArrayOf(0) + text.toByteArray(Charsets.US_ASCII)
        assertEquals("8b154ff", HiramProtocol.decodeFwBuildFromUiRadio(body))

        // With more_flag=1 and status byte prefix (offset=1, as in TcpRadioNode)
        val fullReply = byteArrayOf(0, 1) + text.toByteArray(Charsets.US_ASCII)
        assertEquals("8b154ff", HiramProtocol.decodeFwBuildFromUiRadio(fullReply, offset = 1))

        // Missing build= token or truncated body returns null
        val noBuild = byteArrayOf(0) + "radio uid=0YGMJ".toByteArray(Charsets.US_ASCII)
        assertNull(HiramProtocol.decodeFwBuildFromUiRadio(noBuild))
        assertNull(HiramProtocol.decodeFwBuildFromUiRadio(byteArrayOf(0, 1, 2)))

        // Frame builder round-trip
        val wire = HiramProtocol.buildUiRadioFrame(seq = 3)
        val acc = FrameAccumulator()
        var got: FrameAccumulator.DecodedFrame? = null
        acc.feed(wire) { got = it }
        assertNotNull(got)
        assertEquals(HiramProtocol.FRAME_UI, got!!.msg)
        assertEquals(3, got!!.seq)
        assertEquals(1, got!!.payload.size)
        assertEquals(4.toByte(), got!!.payload[0])
    }

    @Test
    fun decodes64SampleBfp4IqPacket() {
        val raw = ByteArray(HiramProtocol.PACKET_BYTES)
        val bb = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
        bb.putShort(42) // seq
        bb.putInt(999_000) // t_us
        bb.putShort(1200) // center_hz
        // BFP4 flag (0x8000) | scale=70 << 8 | rate=500/10=50
        bb.putShort((0x8000 or (70 shl 8) or 50).toShort())
        bb.putShort(HiramProtocol.FLAG_AGC_FIXED.toShort())
        // Pack 64 samples: alternating (+7, -7) and (-3, +4)
        for (k in 0 until 64) {
            val qi = if (k % 2 == 0) 7 else -3
            val qq = if (k % 2 == 0) -7 else 4
            bb.put((((qi and 0x0F) shl 4) or (qq and 0x0F)).toByte())
        }
        val pkt = HiramProtocol.decodeIqPacket(raw)
        assertNotNull(pkt)
        assertEquals(42, pkt!!.seq)
        assertEquals(500, pkt.rateHz)
        assertEquals(64, pkt.iqI.size)
        assertEquals(70.toByte(), pkt.iqI[0])
        assertEquals((-70).toByte(), pkt.iqQ[0])
        assertEquals((-30).toByte(), pkt.iqI[1])
        assertEquals(40.toByte(), pkt.iqQ[1])

        // Verify buildAtomicTuneStart enables BFP4 (flag bit 1) by default at >=250 sps
        for (rate in listOf(250, 500)) {
            val acc = FrameAccumulator()
            var frame: FrameAccumulator.DecodedFrame? = null
            acc.feed(HiramProtocol.buildAtomicTuneStart(1, 14_030_000, 1200, rate)) { frame = it }
            assertNotNull(frame)
            assertEquals("rate=$rate should set mute|bfp4 (0x03)", 3, frame!!.payload[10].toInt() and 0xFF)
        }
        val accOff = FrameAccumulator()
        var frameOff: FrameAccumulator.DecodedFrame? = null
        accOff.feed(HiramProtocol.buildAtomicTuneStart(2, 14_030_000, 1200, 250, bfp4 = false)) { frameOff = it }
        assertEquals(1, frameOff!!.payload[10].toInt() and 0xFF)
    }

    @Test
    fun usbRadioNodeHandshakeAndUncompressed1000SpsStream() {
        val uid12 = byteArrayOf(
            0xC0.toByte(), 0x91.toByte(), 0x2A, 0x3F,
            0x18, 0x0E, 0x44, 0x7D,
            0x93.toByte(), 0x5C, 0xB6.toByte(), 0xA2.toByte(),
        )
        val infoBody = ByteArray(20)
        System.arraycopy(uid12, 0, infoBody, infoBody.size - 14, 12)
        val uiText = "firmware version=v0.9.8 build=3984ae0 official=0 tx=1"
        val uiBody = byteArrayOf(0) + uiText.toByteArray(Charsets.US_ASCII)

        val rxQueue = java.util.concurrent.LinkedBlockingQueue<ByteArray>()
        val txAcc = FrameAccumulator()
        var lastTuneFlags = -1
        var lastTuneRate = -1

        val mockPort = object : SerialTransport {
            override fun write(data: ByteArray, timeoutMs: Int) {
                txAcc.feed(data) { f ->
                    when (f.msg) {
                        HiramProtocol.FRAME_HELLO -> {
                            rxQueue.put(HiramProtocol.buildWireFrame((f.msg.toInt() or 0x80).toByte(), f.seq, byteArrayOf(0, 1)))
                        }
                        HiramProtocol.FRAME_INFO -> {
                            rxQueue.put(HiramProtocol.buildWireFrame((f.msg.toInt() or 0x80).toByte(), f.seq, byteArrayOf(0) + infoBody))
                        }
                        HiramProtocol.FRAME_UI -> {
                            rxQueue.put(HiramProtocol.buildWireFrame((f.msg.toInt() or 0x80).toByte(), f.seq, byteArrayOf(0) + uiBody))
                        }
                        HiramProtocol.FRAME_PHASED_IQ -> {
                            if (f.payload.size == 11 && f.payload[0] == 2.toByte()) {
                                lastTuneRate = (f.payload[7].toInt() and 0xFF) or ((f.payload[8].toInt() and 0xFF) shl 8)
                                lastTuneFlags = f.payload[10].toInt() and 0xFF
                                // Emit one 32-sample uncompressed 8-bit IQ event packet
                                val iqRaw = ByteArray(HiramProtocol.PACKET_BYTES)
                                val bb = ByteBuffer.wrap(iqRaw).order(ByteOrder.LITTLE_ENDIAN)
                                bb.putShort(7) // seq
                                bb.putInt(123_456) // t_us
                                bb.putShort(1200) // center
                                bb.putShort(1000) // rate (uncompressed 8-bit)
                                bb.putShort(HiramProtocol.FLAG_AGC_FIXED.toShort())
                                bb.put(42); bb.put((-19).toByte())
                                rxQueue.put(HiramProtocol.buildWireFrame(HiramProtocol.FRAME_EVENT, 1, byteArrayOf(HiramProtocol.FRAME_PHASED_IQ) + iqRaw))
                            }
                        }
                    }
                }
            }

            override fun readAvailable(timeoutMs: Int): ByteArray {
                return rxQueue.poll(timeoutMs.toLong().coerceAtLeast(1L), java.util.concurrent.TimeUnit.MILLISECONDS)
                    ?: ByteArray(0)
            }

            override fun resetInputBuffer() {
                rxQueue.clear()
            }

            override fun close() {}
        }

        val node = UsbRadioNode("usb:CH340#1", "/dev/bus/usb/001/002") { mockPort }
        assertTrue("UsbRadioNode should complete HELLO/INFO/UI handshake", node.connectBlocking())
        assertEquals("R28JM", node.radioId)
        assertEquals("3984ae0", node.fwBuild)
        assertTrue(node.isReady)

        node.sendAtomicTuneStart(14_030_000, 1200, 1000, agc = 10, mute = true)
        assertEquals(1000, lastTuneRate)
        assertEquals("USB serial must keep bfp4=false (mute-only flags=1)", 1, lastTuneFlags)

        var gotPkts = emptyList<org.hiram.phased.link.IqPacket>()
        val waitEnd = System.currentTimeMillis() + 1000
        while (System.currentTimeMillis() < waitEnd && gotPkts.isEmpty()) {
            gotPkts = node.drainPackets().first
            if (gotPkts.isEmpty()) Thread.sleep(15)
        }
        assertEquals(1, gotPkts.size)
        assertEquals(1000, gotPkts[0].rateHz)
        assertEquals(32, gotPkts[0].iqI.size)
        assertEquals(42.toByte(), gotPkts[0].iqI[0])
        assertEquals((-19).toByte(), gotPkts[0].iqQ[0])
        node.close()
    }
}
