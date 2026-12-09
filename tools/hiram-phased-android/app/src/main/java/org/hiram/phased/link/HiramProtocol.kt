package org.hiram.phased.link

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Native Ferrite / Hiram Link v1 wire codec (`COBS + CRC-16/CCITT-FALSE`),
 * matching `crates/ferrite-core/src/phased.rs` and `tools/hiram-phased/src/link.rs` byte-for-byte.
 */
object HiramProtocol {
    const val FRAME_HELLO: Byte = 0x01
    const val FRAME_INFO: Byte = 0x02
    const val FRAME_BAUD: Byte = 0x20
    const val FRAME_UI: Byte = 0x33
    const val FRAME_EVENT: Byte = 0x51
    const val FRAME_PHASED_IQ: Byte = 0x67

    const val BLOCK_SAMPLES = 32
    const val HEADER_BYTES = 12
    const val PACKET_BYTES = HEADER_BYTES + BLOCK_SAMPLES * 2 // 76 bytes

    const val FLAG_AGC_FIXED = 1 shl 6
    const val FLAG_CLIPPED = 1 shl 7
    const val FLAG_MUTED = 1 shl 8
    const val FLAG_REF_LOCK = 1 shl 9
    const val FLAG_TX_BLANK = 1 shl 10
    const val FLAG_GPS_STAT = 1 shl 11

    val HELLO_PAYLOAD = byteArrayOf(
        1, 0, 0, 0, 0, 0, 0, 0, 0,
        'h'.code.toByte(), 'i'.code.toByte(), 'r'.code.toByte(), 'a'.code.toByte(), 'm'.code.toByte(),
    )

    fun crc16Ccitt(data: ByteArray, offset: Int = 0, len: Int = data.size - offset): Int {
        var crc = 0xFFFF
        for (i in offset until (offset + len)) {
            crc = crc xor ((data[i].toInt() and 0xFF) shl 8)
            repeat(8) {
                crc = if ((crc and 0x8000) != 0) ((crc shl 1) xor 0x1021) and 0xFFFF else (crc shl 1) and 0xFFFF
            }
        }
        return crc
    }

    fun cobsEncode(src: ByteArray): ByteArray {
        val out = ArrayList<Byte>(src.size + 4)
        var codeIdx = 0
        out.add(0)
        var code = 1
        for (b in src) {
            if (b == 0.toByte()) {
                out[codeIdx] = code.toByte()
                codeIdx = out.size
                out.add(0)
                code = 1
            } else {
                out.add(b)
                code++
                if (code == 0xFF) {
                    out[codeIdx] = code.toByte()
                    codeIdx = out.size
                    out.add(0)
                    code = 1
                }
            }
        }
        out[codeIdx] = code.toByte()
        return out.toByteArray()
    }

    fun cobsDecode(src: ByteArray): ByteArray? {
        val out = ArrayList<Byte>(src.size)
        var i = 0
        while (i < src.size) {
            val code = src[i].toInt() and 0xFF
            if (code == 0 || i + code > src.size) return null
            for (k in (i + 1) until (i + code)) out.add(src[k])
            i += code
            if (code < 0xFF && i < src.size) out.add(0)
        }
        return out.toByteArray()
    }

    fun buildWireFrame(msg: Byte, seq: Int, payload: ByteArray): ByteArray {
        val body = ByteArray(2 + payload.size)
        body[0] = msg
        body[1] = (seq and 0xFF).toByte()
        System.arraycopy(payload, 0, body, 2, payload.size)
        val crc = crc16Ccitt(body)
        val full = ByteArray(body.size + 2)
        System.arraycopy(body, 0, full, 0, body.size)
        full[body.size] = (crc and 0xFF).toByte()
        full[body.size + 1] = ((crc ushr 8) and 0xFF).toByte()
        val enc = cobsEncode(full)
        val wire = ByteArray(enc.size + 2)
        wire[0] = 0
        System.arraycopy(enc, 0, wire, 1, enc.size)
        wire[wire.size - 1] = 0
        return wire
    }

    fun buildHelloFrame(seq: Int): ByteArray = buildWireFrame(FRAME_HELLO, seq, HELLO_PAYLOAD)

    fun buildInfoFrame(seq: Int): ByteArray = buildWireFrame(FRAME_INFO, seq, ByteArray(0))

    fun buildUiRadioFrame(seq: Int): ByteArray = buildWireFrame(FRAME_UI, seq, byteArrayOf(4))

    /**
     * Extract the firmware git build ID (e.g. `8b154ff`) from a Ferrite Link `UI` (0x33, what=4)
     * reply body (after status byte: byte 0 is `more` flag, followed by ASCII `firmware version=... build=8b154ff ...`).
     */
    fun decodeFwBuildFromUiRadio(uiBody: ByteArray, offset: Int = 0): String? {
        if (uiBody.size - offset < 12) return null
        val text = String(uiBody, offset + 1, uiBody.size - offset - 1, Charsets.ISO_8859_1)
        val idx = text.indexOf("build=")
        if (idx < 0) return null
        val start = idx + 6
        var end = start
        while (end < text.length && !text[end].isWhitespace()) end++
        return text.substring(start, end).takeIf { it.isNotEmpty() }
    }

    private const val CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

    /**
     * Format 12-byte MCU UID into 20-char Crockford Base32 matching `ferrite_core::uid::text` bit-for-bit.
     */
    fun uidBytesToCrockford(uid12: ByteArray, offset: Int = 0): String {
        val sb = StringBuilder(20)
        for (i in 0 until 20) {
            val bit = 5 * i
            var v = 0
            for (k in 0 until 5) {
                val n = bit + k
                val on = n < 96 && ((uid12[offset + n / 8].toInt() and (0x80 ushr (n % 8))) != 0)
                v = (v shl 1) or if (on) 1 else 0
            }
            sb.append(CROCKFORD[v])
        }
        return sb.toString()
    }

    /**
     * Extract the 5-char short hardware ID (first Crockford group of the radio's About ID, e.g. `5MMQA`)
     * from a Ferrite Link `INFO` (0x02) reply body (after the status byte: 12-byte UID sits at `end - 14 .. end - 2`).
     */
    fun decodeShortRadioIdFromInfo(infoBody: ByteArray, offset: Int = 0): String? {
        val avail = infoBody.size - offset
        if (avail < 14) return null
        val uidOff = infoBody.size - 14
        var allZero = true
        for (i in 0 until 12) {
            if (infoBody[uidOff + i].toInt() != 0) {
                allZero = false
                break
            }
        }
        if (allZero) return null
        return uidBytesToCrockford(infoBody, uidOff).substring(0, 5)
    }

    fun buildBaudFrame(seq: Int, baud: Int = 115_200): ByteArray {
        val pl = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(baud).array()
        return buildWireFrame(FRAME_BAUD, seq, pl)
    }

    fun buildAtomicTuneStart(
        seq: Int,
        freqHz: Int,
        centerHz: Int,
        rateHz: Int,
        agc: Int = 18,
        mute: Boolean = true,
        bfp4: Boolean = (rateHz == 500),
    ): ByteArray {
        val buf = ByteBuffer.allocate(11).order(ByteOrder.LITTLE_ENDIAN)
        buf.put(2.toByte())
        buf.putInt(freqHz)
        buf.putShort(centerHz.toShort())
        buf.putShort(rateHz.toShort())
        buf.put(agc.toByte())
        val flags = (if (mute) 1 else 0) or (if (bfp4) 2 else 0)
        buf.put(flags.toByte())
        return buildWireFrame(FRAME_PHASED_IQ, seq, buf.array())
    }

    fun buildStopStream(seq: Int): ByteArray = buildWireFrame(FRAME_PHASED_IQ, seq, byteArrayOf(0))

    fun buildPushStatus(seq: Int, locked: Boolean, searching: Boolean, df01Hz: Int, snrDb: Int): ByteArray {
        val flags = (if (locked) 1 else 0) or (if (searching) 2 else 0)
        val buf = ByteBuffer.allocate(6).order(ByteOrder.LITTLE_ENDIAN)
        buf.put(3.toByte())
        buf.put(flags.toByte())
        buf.putShort(df01Hz.toShort())
        buf.put(snrDb.coerceIn(0, 99).toByte())
        buf.put(0.toByte())
        return buildWireFrame(FRAME_PHASED_IQ, seq, buf.array())
    }

    fun buildGetPnt(seq: Int): ByteArray = buildWireFrame(FRAME_PHASED_IQ, seq, byteArrayOf(4))

    fun decodeIqPacket(src: ByteArray, offset: Int = 0): IqPacket? {
        if (src.size - offset < PACKET_BYTES) return null
        val bb = ByteBuffer.wrap(src, offset, PACKET_BYTES).order(ByteOrder.LITTLE_ENDIAN)
        val seq = bb.short.toInt() and 0xFFFF
        val tUs = bb.int.toLong() and 0xFFFFFFFFL
        val centerHz = bb.short.toInt() and 0xFFFF
        val rateWord = bb.short.toInt() and 0xFFFF
        val flags = bb.short.toInt() and 0xFFFF
        if ((rateWord and 0x8000) != 0) {
            // 64-sample 4-bit Block-Floating-Point (BFP4) packet
            val scale = ((rateWord ushr 8) and 0x7F).coerceAtLeast(1)
            val rateHz = (rateWord and 0xFF) * 10
            val iqI = ByteArray(64)
            val iqQ = ByteArray(64)
            for (k in 0 until 64) {
                val b = bb.get().toInt() and 0xFF
                var qi = (b ushr 4) and 0x0F
                if (qi >= 8) qi -= 16
                var qq = b and 0x0F
                if (qq >= 8) qq -= 16
                val ri = ((qi * scale + if (qi >= 0) 3 else -3) / 7).coerceIn(-127, 127)
                val rq = ((qq * scale + if (qq >= 0) 3 else -3) / 7).coerceIn(-127, 127)
                iqI[k] = ri.toByte()
                iqQ[k] = rq.toByte()
            }
            return IqPacket(seq, tUs, centerHz, rateHz, flags, iqI, iqQ)
        }
        val iqI = ByteArray(BLOCK_SAMPLES)
        val iqQ = ByteArray(BLOCK_SAMPLES)
        for (k in 0 until BLOCK_SAMPLES) {
            iqI[k] = bb.get()
            iqQ[k] = bb.get()
        }
        return IqPacket(seq, tUs, centerHz, rateWord, flags, iqI, iqQ)
    }

    fun decodePhasedPntReply(pl: ByteArray, offset: Int = 0): NodeGpsFix? {
        if (pl.size - offset < 18) return null
        val bb = ByteBuffer.wrap(pl, offset, 18).order(ByteOrder.LITTLE_ENDIAN)
        val kind = bb.get().toInt() and 0xFF
        if (kind !in 2..4) return null
        val satsUsed = bb.get().toInt() and 0xFF
        val hdopX10 = bb.short.toInt() and 0xFFFF
        val latI = bb.int
        val lonI = bb.int
        val altDm = bb.int
        val ageS = bb.short.toInt() and 0xFFFF
        val lat = latI * 1e-7
        val lon = lonI * 1e-7
        if (lat !in -90.0..90.0 || lon !in -180.0..180.0 || (lat == 0.0 && lon == 0.0)) return null
        val altM = if (altDm != Int.MIN_VALUE) altDm * 0.1 else null
        return NodeGpsFix(kind, satsUsed, hdopX10, lat, lon, altM, ageS)
    }
}

data class IqPacket(
    val seq: Int,
    val tUs: Long,
    val centerHz: Int,
    val rateHz: Int,
    val flags: Int,
    val iqI: ByteArray,
    val iqQ: ByteArray,
) {
    val pntFix: Int get() = flags and 0x03
    val pntSats: Int get() = (flags ushr 2) and 0x0F
    val agcFixed: Boolean get() = (flags and HiramProtocol.FLAG_AGC_FIXED) != 0
    val clipped: Boolean get() = (flags and HiramProtocol.FLAG_CLIPPED) != 0
    val muted: Boolean get() = (flags and HiramProtocol.FLAG_MUTED) != 0
    val refLock: Boolean get() = (flags and HiramProtocol.FLAG_REF_LOCK) != 0
    val txBlank: Boolean get() = (flags and HiramProtocol.FLAG_TX_BLANK) != 0
    val battPct: Int get() = (((flags ushr 12) and 0x0F) * 100) / 15
}

data class NodeGpsFix(
    val kind: Int,
    val satsUsed: Int,
    val hdopX10: Int,
    val latDeg: Double,
    val lonDeg: Double,
    val altM: Double?,
    val ageS: Int,
)

/** Stateful streaming COBS/CRC-16 frame parser for one radio connection. */
class FrameAccumulator {
    private val buf = ArrayList<Byte>(2048)

    data class DecodedFrame(val msg: Byte, val seq: Int, val payload: ByteArray)

    fun feed(chunk: ByteArray, onFrame: (DecodedFrame) -> Unit) {
        for (b in chunk) {
            if (b == 0.toByte()) {
                if (buf.isNotEmpty()) {
                    val raw = ByteArray(buf.size) { buf[it] }
                    buf.clear()
                    val dec = HiramProtocol.cobsDecode(raw)
                    if (dec != null && dec.size >= 4) {
                        val bodyLen = dec.size - 2
                        val crcGot = (dec[bodyLen].toInt() and 0xFF) or ((dec[bodyLen + 1].toInt() and 0xFF) shl 8)
                        if (HiramProtocol.crc16Ccitt(dec, 0, bodyLen) == crcGot) {
                            val pl = dec.copyOfRange(2, bodyLen)
                            onFrame(DecodedFrame(dec[0], dec[1].toInt() and 0xFF, pl))
                        }
                    }
                }
            } else {
                buf.add(b)
                if (buf.size > 4096) buf.clear()
            }
        }
    }

    fun clear() = buf.clear()
}
