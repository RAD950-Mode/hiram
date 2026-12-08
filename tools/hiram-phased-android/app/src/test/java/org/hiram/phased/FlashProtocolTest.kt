package org.hiram.phased

import org.hiram.phased.flash.*
import org.hiram.phased.link.HiramProtocol
import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.zip.CRC32
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class FlashProtocolTest {

    @Test
    fun bootloaderCrc16XmodemAndFrameMatchFlashPy() {
        // Empty CMD_PROBE (0x42): body = [42, 00, 00, 00, 00]
        val probe = RadioFlasher.buildBootFrame(RadioFlasher.CMD_PROBE)
        assertEquals(9, probe.size)
        assertEquals(0xAA.toByte(), probe[0])
        assertEquals(0x42.toByte(), probe[1])
        assertEquals(0x55.toByte(), probe[8])
        val bodyCrc = RadioFlasher.crc16Xmodem(probe, 1, 5)
        val wireCrc = ((probe[6].toInt() and 0xFF) shl 8) or (probe[7].toInt() and 0xFF)
        assertEquals(bodyCrc, wireCrc)

        // Known CRC16-XMODEM vector: "123456789" -> 0x31C3
        assertEquals(0x31C3, RadioFlasher.crc16Xmodem("123456789".toByteArray()))
    }

    @Test
    fun upd24RefusesForbiddenSpiTargets() {
        // Calibration (0x00F000)
        assertNotNull(FfwPackage.spiTargetProblem("cal.bin", 0x00F000, 4096, 4096))
        // Update area (0x300000)
        assertNotNull(FfwPackage.spiTargetProblem("upd.bin", 0x300000, 4096, 4096))
        // Layout header (0x000000)
        assertNotNull(FfwPackage.spiTargetProblem("hdr.bin", 0x000000, 4096, 4096))
        // Migration mark (0x00E000)
        assertNotNull(FfwPackage.spiTargetProblem("mig.bin", 0x00E000, 4096, 4096))
        // Unaligned inside allowed region
        assertNotNull(FfwPackage.spiTargetProblem("text.bin", 0x090100, 1024, 4096))
        // Outside layout 3 allowed regions
        assertNotNull(FfwPackage.spiTargetProblem("bad.bin", 0x100000, 4096, 4096))
        // Valid layout 3 regions
        assertNull(FfwPackage.spiTargetProblem("spi/text-en.bin", 0x090000, 26000, 65536))
        assertNull(FfwPackage.spiTargetProblem("spi/term-vt.bin", 0x248000, 20000, 32768))
    }

    @Test
    fun btfKeyedUnpackAndCheckImageMatchBtfPy() {
        val img = ByteArray(4096) { 0x55 }
        val bb = ByteBuffer.wrap(img, 0, 8).order(ByteOrder.LITTLE_ENDIAN)
        bb.putInt(0x20018000)
        bb.putInt((FfwPackage.APP_BASE + 0x201).toInt())
        System.arraycopy(FfwPackage.MODEL_TAG, 0, img, FfwPackage.MODEL_OFF, FfwPackage.MODEL_TAG.size)
        System.arraycopy(FfwPackage.MODEL_TAG, 0, img, FfwPackage.MODEL_OFF_BOOT, FfwPackage.MODEL_TAG.size)

        val key = byteArrayOf(
            0x01, 0x23, 0x45, 0x67, 0x89.toByte(), 0xAB.toByte(), 0xCD.toByte(), 0xEF.toByte(),
            0xFE.toByte(), 0xDC.toByte(), 0xBA.toByte(), 0x98.toByte(), 0x76, 0x54, 0x32, 0x10,
        )
        val rawBtf = ByteArray(img.size + FfwPackage.BLOCK)
        System.arraycopy(img, 0, rawBtf, 0, FfwPackage.KEY_OFF)
        System.arraycopy(key, 0, rawBtf, FfwPackage.KEY_OFF, 16)
        System.arraycopy(img, FfwPackage.KEY_OFF, rawBtf, FfwPackage.ENC_START, img.size - FfwPackage.KEY_OFF)

        val encrypted = FfwPackage.cryptBtf(rawBtf, key)
        val unpacked = FfwPackage.unpackBtf(encrypted)
        assertArrayEquals(img, unpacked)
        assertEquals(emptyList<String>(), FfwPackage.checkImage(unpacked))
    }

    @Test
    fun validatesRealFerriteTxFfwIfPresent() {
        val ffw = File("../../../target/ferrite-tx.ffw")
        assertTrue("Expected built target/ferrite-tx.ffw at ${ffw.canonicalPath}", ffw.isFile)
        val pkg = FfwPackage.parseAndValidate(ffw.readBytes(), ffw.name)
        assertEquals("RT-950", pkg.model)
        assertEquals(3, pkg.layout)
        assertTrue(pkg.mcuBlocks >= 900)
        assertEquals(4, pkg.spiParts.size)
    }

    @Test
    fun refusesTamperedFfwAndEndToEndMockFlashSucceeds() {
        // Build a valid synthetic 3-block .ffw with 1 SPI part
        val img = ByteArray(2048) { 0x33 }
        ByteBuffer.wrap(img, 0, 8).order(ByteOrder.LITTLE_ENDIAN)
            .putInt(0x20018000)
            .putInt((FfwPackage.APP_BASE + 0x201).toInt())
        System.arraycopy(FfwPackage.MODEL_TAG, 0, img, FfwPackage.MODEL_OFF, FfwPackage.MODEL_TAG.size)
        System.arraycopy(FfwPackage.MODEL_TAG, 0, img, FfwPackage.MODEL_OFF_BOOT, FfwPackage.MODEL_TAG.size)

        val btf = ByteArray(img.size + FfwPackage.BLOCK)
        System.arraycopy(img, 0, btf, 0, FfwPackage.KEY_OFF)
        // Zero key block at 0x400..0x7FF
        System.arraycopy(img, FfwPackage.KEY_OFF, btf, FfwPackage.ENC_START, img.size - FfwPackage.KEY_OFF)

        val partBody = ByteArray(96) { i -> if (i < 64) (i and 0xFF).toByte() else 0xFF.toByte() }
        val partBodyCrc = CRC32().apply { update(partBody) }.value
        val part = ByteArray(32 + partBody.size)
        val hdr = ByteBuffer.wrap(part, 0, 32).order(ByteOrder.LITTLE_ENDIAN)
        hdr.put("FTXT".toByteArray())
        hdr.putShort(1) // format
        hdr.putShort(0) // reserved
        val buildBytes = ByteArray(16)
        "test123".toByteArray().copyInto(buildBytes)
        hdr.put(buildBytes)
        hdr.putInt(partBody.size)
        hdr.putInt(partBodyCrc.toInt())
        System.arraycopy(partBody, 0, part, 32, partBody.size)

        val manifestJson = """
            {
              "format": "ferrite-update-1",
              "build": "test123",
              "version": "0.9.8",
              "model": "RT-950",
              "kind": "tx",
              "layout": 3,
              "files": [
                {"file": "firmware.btf", "target": "mcu", "size": ${btf.size}, "sha256": "${FfwPackage.sha256Hex(btf)}", "max": ${FfwPackage.BTF_MAX}},
                {"file": "spi/text-en.bin", "target": "spi", "addr": 589824, "max": 65536, "size": ${part.size}, "sha256": "${FfwPackage.sha256Hex(part)}"}
              ]
            }
        """.trimIndent().toByteArray()

        fun packZip(mBytes: ByteArray, btfBytes: ByteArray, partBytes: ByteArray): ByteArray {
            val out = ByteArrayOutputStream()
            ZipOutputStream(out).use { z ->
                z.setMethod(ZipOutputStream.STORED)
                fun addStored(name: String, data: ByteArray) {
                    val e = ZipEntry(name).apply {
                        method = ZipEntry.STORED
                        size = data.size.toLong()
                        compressedSize = data.size.toLong()
                        crc = CRC32().apply { update(data) }.value
                    }
                    z.putNextEntry(e)
                    z.write(data)
                    z.closeEntry()
                }
                addStored("manifest.json", mBytes)
                addStored("firmware.btf", btfBytes)
                addStored("spi/text-en.bin", partBytes)
            }
            return out.toByteArray()
        }

        val goodFfw = packZip(manifestJson, btf, part)
        val pkg = FfwPackage.parseAndValidate(goodFfw, "synthetic.ffw")
        assertEquals(3, pkg.mcuBlocks)
        assertEquals(1, pkg.spiParts.size)

        // Tamper 1 byte in firmware.btf -> must refuse
        val badBtf = btf.copyOf().also { it[0] = (it[0].toInt() xor 1).toByte() }
        try {
            FfwPackage.parseAndValidate(packZip(manifestJson, badBtf, part), "tampered.ffw")
            fail("Expected tampered .ffw to be refused")
        } catch (_: FfwPackage.Companion.ValidationException) {
            // expected
        }

        // Mock RT-950 bootloader + Ferrite Link v1 radio
        var time = 0L
        val mock = MockRt950Transport(expectedPartAddr = 0x090000, expectedPartLen = part.size) { time += it }
        val flasher = RadioFlasher(sleepMs = { time += it }, nowMs = { time })
        flasher.flash(mock, pkg)

        assertEquals(3, mock.flashedBlocks.size)
        assertTrue(mock.endSeen)
        assertTrue(mock.erasedSectors.contains(0x090000))
        assertTrue(mock.layoutStamped == 3)
        assertArrayEquals(part, mock.spiMem.copyOfRange(0, part.size))
    }

    private class MockRt950Transport(
        private val expectedPartAddr: Int,
        private val expectedPartLen: Int,
        private val advanceTime: (Long) -> Unit = {},
    ) : SerialTransport {
        private val rxQueue = ArrayDeque<ByteArray>()
        private var inLinkMode = false
        private var retriedBlock1 = false
        private var droppedAckBlock2 = false
        private var nextExpectedSeq = 0
        val flashedBlocks = LinkedHashMap<Int, ByteArray>()
        var endSeen = false
        val erasedSectors = HashSet<Int>()
        val spiMem = ByteArray(4096) { 0xFF.toByte() }
        var layoutStamped: Int? = null
        private val linkRxAcc = ByteArrayOutputStream()

        private fun bootReply(cmd: Int, result: Int): ByteArray {
            val body = byteArrayOf(cmd.toByte(), 0, result.toByte(), 0, 0)
            val crc = RadioFlasher.crc16Xmodem(body)
            return byteArrayOf(
                0xAA.toByte(), body[0], body[1], body[2], body[3], body[4],
                ((crc ushr 8) and 0xFF).toByte(), (crc and 0xFF).toByte(), 0x55.toByte(),
            )
        }

        private fun linkReply(reqTy: Int, seq: Int, status: Int, rest: ByteArray = ByteArray(0)): ByteArray {
            val pl = ByteArray(1 + rest.size)
            pl[0] = status.toByte()
            System.arraycopy(rest, 0, pl, 1, rest.size)
            return HiramProtocol.buildWireFrame((reqTy or 0x80).toByte(), seq, pl)
        }

        override fun write(data: ByteArray, timeoutMs: Int) {
            if (!inLinkMode) {
                if (data.size >= 9 && data[0] == 0xAA.toByte() && data[data.size - 1] == 0x55.toByte()) {
                    val cmd = data[1].toInt() and 0xFF
                    val seq = ((data[2].toInt() and 0xFF) shl 8) or (data[3].toInt() and 0xFF)
                    val len = ((data[4].toInt() and 0xFF) shl 8) or (data[5].toInt() and 0xFF)
                    when (cmd) {
                        RadioFlasher.CMD_PROBE, RadioFlasher.CMD_HELLO, RadioFlasher.CMD_MODEL, RadioFlasher.CMD_COUNT -> {
                            rxQueue.addLast(bootReply(cmd, RadioFlasher.ACK))
                        }
                        RadioFlasher.CMD_DATA -> {
                            if (seq == 1 && !retriedBlock1) {
                                retriedBlock1 = true
                                rxQueue.addLast(bootReply(cmd, 0xE1)) // force CRC retry!
                            } else if (seq != nextExpectedSeq) {
                                rxQueue.addLast(bootReply(cmd, 0xE2)) // exact RT-950 bootloader behavior!
                            } else {
                                flashedBlocks[seq] = data.copyOfRange(6, 6 + len)
                                nextExpectedSeq = seq + 1
                                if (seq == 2 && !droppedAckBlock2) {
                                    // Simulate lost 9-byte ACK on USB: radio wrote block 2 & advanced to 3,
                                    // so retry of block 2 receives 0xE2 and must recover cleanly!
                                    droppedAckBlock2 = true
                                } else {
                                    rxQueue.addLast(bootReply(cmd, RadioFlasher.ACK))
                                }
                            }
                        }
                        RadioFlasher.CMD_END -> {
                            endSeen = true
                            inLinkMode = true
                            rxQueue.addLast(bootReply(cmd, RadioFlasher.ACK))
                        }
                    }
                }
                return
            }

            // Ferrite Link v1 COBS frames
            linkRxAcc.write(data)
            while (true) {
                val arr = linkRxAcc.toByteArray()
                val z = arr.indexOf(0.toByte())
                if (z < 0) break
                val raw = arr.copyOfRange(0, z)
                linkRxAcc.reset()
                if (z + 1 < arr.size) linkRxAcc.write(arr, z + 1, arr.size - (z + 1))
                if (raw.isEmpty()) continue
                val dec = HiramProtocol.cobsDecode(raw) ?: continue
                if (dec.size < 4) continue
                val ty = dec[0].toInt() and 0xFF
                val seq = dec[1].toInt() and 0xFF
                val pl = dec.copyOfRange(2, dec.size - 2)
                when (ty) {
                    0x01 -> { // HELLO
                        val ver = "0.9.8".toByteArray()
                        val ans = ByteArray(4 + ver.size + 4)
                        ans[0] = 1 // protocol
                        ans[1] = 0
                        ans[2] = 1 // authorised (no PIN)
                        ans[3] = ver.size.toByte()
                        System.arraycopy(ver, 0, ans, 4, ver.size)
                        ans[4 + ver.size + 0] = 0 // build
                        ans[4 + ver.size + 1] = 0 // caps
                        ans[4 + ver.size + 2] = 3 // this layout
                        ans[4 + ver.size + 3] = 3 // found layout
                        rxQueue.addLast(linkReply(ty, seq, 0, ans))
                    }
                    0x62 -> { // DATA_WRITE
                        val sub = pl[0].toInt() and 0xFF
                        when (sub) {
                            0 -> {
                                val sec = ByteBuffer.wrap(pl, 1, 4).order(ByteOrder.LITTLE_ENDIAN).int
                                erasedSectors.add(sec)
                                if (sec == expectedPartAddr) spiMem.fill(0xFF.toByte())
                                rxQueue.addLast(linkReply(ty, seq, 0))
                            }
                            1 -> {
                                val addr = ByteBuffer.wrap(pl, 1, 4).order(ByteOrder.LITTLE_ENDIAN).int
                                val off = addr - expectedPartAddr
                                System.arraycopy(pl, 5, spiMem, off, pl.size - 5)
                                rxQueue.addLast(linkReply(ty, seq, 0))
                            }
                            2 -> {
                                layoutStamped = ByteBuffer.wrap(pl, 1, 2).order(ByteOrder.LITTLE_ENDIAN).short.toInt() and 0xFFFF
                                rxQueue.addLast(linkReply(ty, seq, 0))
                            }
                            3 -> rxQueue.addLast(linkReply(ty, seq, 0))
                        }
                    }
                    0x61 -> { // DATA_READ
                        val sub = pl[0].toInt() and 0xFF
                        if (sub == 1) {
                            val addr = ByteBuffer.wrap(pl, 1, 4).order(ByteOrder.LITTLE_ENDIAN).int
                            val len = ByteBuffer.wrap(pl, 5, 4).order(ByteOrder.LITTLE_ENDIAN).int
                            assertEquals(expectedPartAddr, addr)
                            assertEquals(expectedPartLen, len)
                            val crc = CRC32().apply { update(spiMem, 0, len) }.value
                            val ans = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(crc.toInt()).array()
                            rxQueue.addLast(linkReply(ty, seq, 0, ans))
                        }
                    }
                }
            }
        }

        override fun readAvailable(timeoutMs: Int): ByteArray {
            if (rxQueue.isEmpty()) {
                advanceTime(timeoutMs.coerceAtLeast(1).toLong())
                return ByteArray(0)
            }
            return rxQueue.removeFirst()
        }

        override fun resetInputBuffer() {
            rxQueue.clear()
        }

        override fun close() {}
    }
}
