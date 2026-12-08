package org.hiram.phased.flash

import org.hiram.phased.link.HiramProtocol
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.zip.CRC32

/**
 * Progress snapshot reported by [RadioFlasher] while flashing an RT-950 Pro over USB-OTG serial.
 */
data class FlashProgress(
    val stage: String,
    val percent: Int, // 0..100
    val detail: String,
    val running: Boolean = true,
    val success: Boolean? = null,
)

/**
 * Pure-Kotlin port of `tools/flash.py` + `tools/ffw.py::write_parts`.
 *
 * 1. Sends a clean Ferrite Link `KEY BACK` (to exit Phased IQ streaming if open), then
 *    `REBOOT` (0x21) + `\r\nreboot\r\n` and floods bootloader `CMD_PROBE` (0x42) frames
 *    (plus stock `PROGRAMBT9000U`/`UPDATE` fallback at 1.5 s) while waiting up to 30 s for
 *    the stock RT-950 Pro bootloader's 200 ms boot window.
 * 2. Flashes `firmware.btf` in 1024-byte blocks (`CMD_HELLO`, `CMD_MODEL`, `CMD_COUNT`,
 *    `CMD_DATA` with 3 retries, `CMD_END`).
 * 3. Reconnects over Ferrite Link v1 on the same cable and writes every verified SPI part
 *    (UPD-24 safety-checked again immediately prior to erase/program), verifies each part's
 *    CRC-32 readback, and stamps layout 3 so the radio reboots cleanly.
 */
class RadioFlasher(
    private val sleepMs: (Long) -> Unit = { Thread.sleep(it) },
    private val nowMs: () -> Long = { System.currentTimeMillis() },
) {
    companion object {
        const val CMD_HELLO = 0x0A
        const val CMD_MODEL = 0x02
        const val CMD_COUNT = 0x04
        const val CMD_DATA = 0x03
        const val CMD_END = 0x45
        const val CMD_PROBE = 0x42
        const val ACK = 0x06

        private const val LINK_HELLO: Byte = 0x01
        private const val LINK_AUTH: Byte = 0x04
        private const val LINK_REBOOT: Byte = 0x21
        private const val LINK_KEY: Byte = 0x30
        private const val LINK_DATA_READ: Byte = 0x61
        private const val LINK_DATA_WRITE: Byte = 0x62
        private const val LINK_STATUS_OK = 0
        private const val LINK_STATUS_BUSY = 7
        private const val PROGRAM_MAX = 64
        private const val LAYOUT_MOVING = 255
        private const val MARK_MAGIC = 0x564D5246L
        private const val MIGRATE_MARK_LO = 0x00E000
        private const val MIGRATE_MARK_HI = 0x00F000

        private val BOOT_RESULTS = mapOf(
            0x06 to "ok",
            0xE1 to "bad frame or length",
            0xE2 to "block out of order or too far",
            0xE3 to "flash write failed",
            0xE5 to "command not valid now",
            0xE6 to "model tag rejected",
        )

        /** CRC-16/XMODEM (init 0x0000, poly 0x1021) used by the stock RT-950 Pro bootloader. */
        fun crc16Xmodem(data: ByteArray, offset: Int = 0, len: Int = data.size - offset): Int {
            var c = 0
            for (i in offset until (offset + len)) {
                c = c xor ((data[i].toInt() and 0xFF) shl 8)
                repeat(8) {
                    c = if ((c and 0x8000) != 0) ((c shl 1) xor 0x1021) and 0xFFFF else (c shl 1) and 0xFFFF
                }
            }
            return c
        }

        fun buildBootFrame(cmd: Int, seq: Int = 0, data: ByteArray = ByteArray(0)): ByteArray {
            val body = ByteArray(5 + data.size)
            body[0] = (cmd and 0xFF).toByte()
            body[1] = ((seq ushr 8) and 0xFF).toByte()
            body[2] = (seq and 0xFF).toByte()
            body[3] = ((data.size ushr 8) and 0xFF).toByte()
            body[4] = (data.size and 0xFF).toByte()
            System.arraycopy(data, 0, body, 5, data.size)
            val crc = crc16Xmodem(body)
            val out = ByteArray(body.size + 4)
            out[0] = 0xAA.toByte()
            System.arraycopy(body, 0, out, 1, body.size)
            out[1 + body.size] = ((crc ushr 8) and 0xFF).toByte()
            out[2 + body.size] = (crc and 0xFF).toByte()
            out[3 + body.size] = 0x55.toByte()
            return out
        }

        fun buildFerriteRebootFrame(): ByteArray =
            HiramProtocol.buildWireFrame(LINK_REBOOT, 1, ByteArray(0))

        fun buildBackKeyFrame(): ByteArray =
            HiramProtocol.buildWireFrame(LINK_KEY, 1, byteArrayOf(9, 2)) // BACK=9, KEY_SHORT=2

        fun parseHelloLayouts(helloPayload: ByteArray): Pair<Int, Int> {
            if (helloPayload.size < 4) return 0 to 0
            val verLen = helloPayload[3].toInt() and 0xFF
            val off = 4 + verLen
            if (helloPayload.size < off + 4) return 0 to 0
            val thisLayout = helloPayload[off + 2].toInt() and 0xFF
            val foundLayout = helloPayload[off + 3].toInt() and 0xFF
            return thisLayout to foundLayout
        }
    }

    /**
     * Flash MCU + SPI parts (or SPI parts only when [partsOnly] is true) on an open [SerialTransport].
     */
    fun flash(
        port: SerialTransport,
        pkg: FfwPackage,
        partsOnly: Boolean = false,
        pin: String? = null,
        waitBootloaderMs: Long = 30_000L,
        cancelled: AtomicBoolean = AtomicBoolean(false),
        onLog: (String) -> Unit = {},
        onProgress: (FlashProgress) -> Unit = {},
    ) {
        onLog("Package verified: ${pkg.summaryLine}")
        if (!partsOnly) {
            flashMcu(port, pkg, waitBootloaderMs, cancelled, onLog, onProgress)
        }
        if (pkg.spiParts.isNotEmpty()) {
            if (cancelled.get()) throw IOException("Cancelled before SPI parts write")
            writeSpiParts(port, pkg, pin, partsOnly, cancelled, onLog, onProgress)
        }
        onProgress(FlashProgress("Complete", 100, "Radio flashed and restarting (${pkg.build})", running = false, success = true))
        onLog("DONE: ${pkg.version} build ${pkg.build} installed cleanly.")
    }

    private fun readBootReply(port: SerialTransport, timeoutMs: Long): Pair<Int, Int>? {
        val buf = ByteArrayOutputStream()
        val end = nowMs() + timeoutMs
        while (nowMs() < end) {
            val rem = (end - nowMs()).coerceIn(1L, 50L).toInt()
            val chunk = port.readAvailable(rem)
            if (chunk.isNotEmpty()) {
                buf.write(chunk)
                val arr = buf.toByteArray()
                var pos = 0
                while (arr.size - pos >= 9) {
                    val aa = indexOfByte(arr, 0xAA.toByte(), pos)
                    if (aa < 0) {
                        pos = arr.size
                        break
                    }
                    pos = aa
                    if (arr.size - pos < 9) break
                    if (arr[pos + 8] == 0x55.toByte()) {
                        val gotCrc = ((arr[pos + 6].toInt() and 0xFF) shl 8) or (arr[pos + 7].toInt() and 0xFF)
                        val expCrc = crc16Xmodem(arr, pos + 1, 5)
                        if (gotCrc == expCrc) {
                            return (arr[pos + 1].toInt() and 0xFF) to (arr[pos + 3].toInt() and 0xFF)
                        }
                    }
                    pos++
                }
                buf.reset()
                if (pos < arr.size) {
                    buf.write(arr, pos, arr.size - pos)
                }
            }
        }
        return null
    }

    private fun bootCommand(
        port: SerialTransport,
        cmd: Int,
        seq: Int = 0,
        data: ByteArray = ByteArray(0),
        timeoutMs: Long = 2000L,
        tries: Int = 4,
        onLog: ((String) -> Unit)? = null,
    ): Int? {
        val pkt = buildBootFrame(cmd, seq, data)
        var prevTimedOut = false
        repeat(tries) { attempt ->
            if (attempt > 0) sleepMs(40)
            port.resetInputBuffer()
            port.write(pkt)
            val r = readBootReply(port, timeoutMs)
            if (r == null) {
                prevTimedOut = true
                onLog?.invoke("Bootloader timeout on cmd 0x%02X seq=$seq (attempt ${attempt + 1}/$tries)".format(Locale.US, cmd))
                return@repeat
            }
            if (r.first == cmd) {
                if (r.second == 0xE1) {
                    prevTimedOut = false
                    onLog?.invoke("Bootloader CRC/frame retry on cmd 0x%02X seq=$seq (attempt ${attempt + 1}/$tries)".format(Locale.US, cmd))
                    return@repeat
                }
                // If attempt 0 timed out because the 9-byte ACK was lost on USB-serial, the bootloader
                // already wrote block `seq` and advanced expected_seq to `seq + 1`, so resending `seq`
                // returns 0xE2 ("block out of order"). Continuing to `seq + 1` immediately verifies sync!
                if (cmd == CMD_DATA && attempt > 0 && prevTimedOut && r.second == 0xE2) {
                    onLog?.invoke("MCU block $seq ACK was lost (radio already advanced to ${seq + 1}) — continuing")
                    return ACK
                }
                return r.second
            }
            prevTimedOut = false
        }
        return null
    }

    private fun enterBootloader(
        port: SerialTransport,
        waitMs: Long,
        cancelled: AtomicBoolean,
        onLog: (String) -> Unit,
        onProgress: (FlashProgress) -> Unit,
    ): Boolean {
        val probe = buildBootFrame(CMD_PROBE)
        port.resetInputBuffer()
        // Exit Phased RX screen first (prevents active IQ streaming from delaying soft-reboot)
        try {
            port.write(buildBackKeyFrame())
            sleepMs(80)
        } catch (_: Exception) {}
        port.write(buildFerriteRebootFrame())
        sleepMs(100)
        port.write("\r\nreboot\r\n".toByteArray(StandardCharsets.US_ASCII))

        val t0 = nowMs()
        var nudgedStock = false
        onLog("Waiting up to ${waitMs / 1000}s for bootloader (power-cycle radio if it doesn't auto-reboot)...")
        onProgress(FlashProgress("Bootloader", 2, "Waiting for RT-950 bootloader (power-cycle if needed)..."))

        while (nowMs() - t0 < waitMs) {
            if (cancelled.get()) throw IOException("Flash cancelled while waiting for bootloader")
            val elapsed = nowMs() - t0
            if (!nudgedStock && elapsed > 1500L) {
                nudgedStock = true
                onLog("Trying stock PROGRAMBT9000U nudge...")
                port.write("PROGRAMBT9000U".toByteArray(StandardCharsets.US_ASCII))
                sleepMs(300)
                val rx = port.readAvailable(30)
                if (rx.any { (it.toInt() and 0xFF) == ACK }) {
                    port.write("UPDATE".toByteArray(StandardCharsets.US_ASCII))
                    sleepMs(100)
                }
            }
            port.write(probe)
            val r = readBootReply(port, 12)
            if (r != null && r.first == CMD_PROBE) {
                sleepMs(100)
                port.resetInputBuffer()
                return true
            }
        }
        return false
    }

    private fun flashMcu(
        port: SerialTransport,
        pkg: FfwPackage,
        waitMs: Long,
        cancelled: AtomicBoolean,
        onLog: (String) -> Unit,
        onProgress: (FlashProgress) -> Unit,
    ) {
        if (!enterBootloader(port, waitMs, cancelled, onLog, onProgress)) {
            throw IOException("No answer from RT-950 bootloader. Hold the bottom two side buttons while powering on, then retry.")
        }
        onLog("Bootloader answered! Starting MCU handshake...")
        onProgress(FlashProgress("MCU Handshake", 5, "Bootloader answered — sending model & block count"))

        val data = pkg.firmwareBtf
        val blockCount = (data.size + FfwPackage.BLOCK - 1) / FfwPackage.BLOCK
        val modelSlice = data.copyOfRange(FfwPackage.MODEL_OFF, FfwPackage.MODEL_OFF + 32)
        val announced = (blockCount - 1).coerceAtLeast(1)
        val countBytes = byteArrayOf(((announced ushr 8) and 0xFF).toByte(), (announced and 0xFF).toByte())

        val handshake = listOf(
            Triple(CMD_HELLO, 0, ByteArray(0)),
            Triple(CMD_MODEL, 0, modelSlice),
            Triple(CMD_COUNT, 0, countBytes),
        )
        for ((cmd, seq, payload) in handshake) {
            val r = bootCommand(port, cmd, seq, payload)
            if (r != ACK) {
                val reason = r?.let { BOOT_RESULTS[it] ?: "0x%02X".format(Locale.US, it) } ?: "no reply"
                throw IOException("Bootloader command 0x%02X failed: $reason".format(Locale.US, cmd))
            }
        }

        val t0 = nowMs()
        val mcuWeight = if (pkg.spiParts.isEmpty()) 95 else 75
        onLog("Flashing $blockCount MCU blocks (${data.size / 1024} KB)...")

        for (seq in 0 until blockCount) {
            if (cancelled.get()) {
                throw IOException("Cancelled at block $seq/$blockCount (radio stays in bootloader — run Flash again)")
            }
            val start = seq * FfwPackage.BLOCK
            val blk = ByteArray(FfwPackage.BLOCK) // zero-padded, matching tools/flash.py
            val copyLen = (data.size - start).coerceAtMost(FfwPackage.BLOCK)
            System.arraycopy(data, start, blk, 0, copyLen)

            val r = bootCommand(port, CMD_DATA, seq, blk, timeoutMs = 3000L, tries = 3, onLog = onLog)
            if (r != ACK) {
                val reason = r?.let { BOOT_RESULTS[it] ?: "0x%02X".format(Locale.US, it) } ?: "no reply"
                throw IOException("MCU block $seq/$blockCount failed ($reason); radio stays in bootloader — run Flash again")
            }
            if (seq % 10 == 0 || seq == blockCount - 1) {
                val frac = (seq + 1).toDouble() / blockCount.toDouble()
                val pct = (5 + (frac * mcuWeight)).toInt().coerceIn(5, 5 + mcuWeight)
                val sec = ((nowMs() - t0) / 1000L).toInt()
                onProgress(
                    FlashProgress(
                        "Flashing MCU",
                        pct,
                        "Block ${seq + 1}/$blockCount (${(frac * 100).toInt()}%) · ${sec}s",
                    )
                )
            }
        }

        val endR = bootCommand(port, CMD_END)
        val elapsedS = ((nowMs() - t0) / 1000L).toInt()
        onLog("MCU flashed in ${elapsedS}s" + if (endR == ACK) "; radio restarting..." else " (no ACK to END; check radio)")
    }

    // ---- Ferrite Link v1 client over USB-serial for SPI parts (UPD-21 / LINK-59..62) ----

    private inner class SerialLinkClient(private val port: SerialTransport) {
        private var seq = 0
        private val rxBuf = ByteArrayOutputStream()
        private var lastSendMs = 0L

        fun claimCable() {
            port.write(byteArrayOf(0x03)) // Ctrl-C closes terminal if open
            sleepMs(300)
            port.resetInputBuffer()
            rxBuf.reset()
            port.write(byteArrayOf(0x00)) // give cable to Link
            lastSendMs = nowMs()
        }

        fun ask(ty: Byte, payload: ByteArray = ByteArray(0), timeoutMs: Long = 4000L, tries: Int = 3): Pair<Int, ByteArray> {
            val wantType = (ty.toInt() and 0xFF) or 0x80
            var lastErr: IOException? = null
            repeat(tries.coerceAtLeast(1)) { attempt ->
                if (attempt > 0) {
                    sleepMs(50)
                    port.resetInputBuffer()
                    rxBuf.reset()
                }
                seq = (seq + 1) and 0xFF
                val mySeq = seq
                val wire = HiramProtocol.buildWireFrame(ty, mySeq, payload)
                port.write(wire)
                lastSendMs = nowMs()

                val deadline = nowMs() + timeoutMs
                while (nowMs() < deadline) {
                    val rem = (deadline - nowMs()).coerceIn(1L, 30L).toInt()
                    val chunk = port.readAvailable(rem)
                    if (chunk.isNotEmpty()) {
                        rxBuf.write(chunk)
                        while (true) {
                            val arr = rxBuf.toByteArray()
                            val zeroIdx = indexOfByte(arr, 0, 0)
                            if (zeroIdx < 0) break
                            val rawFrame = arr.copyOfRange(0, zeroIdx)
                            rxBuf.reset()
                            if (zeroIdx + 1 < arr.size) {
                                rxBuf.write(arr, zeroIdx + 1, arr.size - (zeroIdx + 1))
                            }
                            if (rawFrame.isEmpty()) continue
                            val dec = HiramProtocol.cobsDecode(rawFrame) ?: continue
                            if (dec.size < 5) continue
                            val bodyLen = dec.size - 2
                            val gotCrc = (dec[bodyLen].toInt() and 0xFF) or ((dec[bodyLen + 1].toInt() and 0xFF) shl 8)
                            if (gotCrc != HiramProtocol.crc16Ccitt(dec, 0, bodyLen)) continue
                            val rxTy = dec[0].toInt() and 0xFF
                            val rxSeq = dec[1].toInt() and 0xFF
                            if (rxTy == wantType && rxSeq == mySeq) {
                                val status = dec[2].toInt() and 0xFF
                                val rest = if (bodyLen > 3) dec.copyOfRange(3, bodyLen) else ByteArray(0)
                                return status to rest
                            }
                        }
                    }
                }
                lastErr = IOException("Timeout waiting for Ferrite Link reply to 0x%02X".format(Locale.US, ty.toInt() and 0xFF))
            }
            throw lastErr ?: IOException("Ferrite Link request failed")
        }
    }

    private fun writeSpiParts(
        port: SerialTransport,
        pkg: FfwPackage,
        pin: String?,
        partsOnly: Boolean,
        cancelled: AtomicBoolean,
        onLog: (String) -> Unit,
        onProgress: (FlashProgress) -> Unit,
    ) {
        // Re-verify UPD-24 safety on every SPI part right before touching flash
        for (part in pkg.spiParts) {
            val why = FfwPackage.spiTargetProblem(part.name, part.addr, part.data.size, part.data.size)
            if (why != null) throw IOException("Refused SPI part: $why")
        }

        val basePct = if (partsOnly) 5 else 80
        onProgress(FlashProgress("Waiting for Radio", basePct, "Waiting for Ferrite Link after reboot..."))
        onLog("Waiting for Ferrite to start over USB cable to write ${pkg.spiParts.size} SPI parts...")
        if (!partsOnly) {
            sleepMs(1500)
        }

        val link = SerialLinkClient(port)
        val helloPayload = byteArrayOf(
            1, 0, 0, 0, 0, 0, 0, 0, 0, // protocol=1, flags=0 (no LZ), reserved
            'h'.code.toByte(), 'i'.code.toByte(), 'r'.code.toByte(), 'a'.code.toByte(), 'm'.code.toByte(),
            '-'.code.toByte(), 'a'.code.toByte(), 'p'.code.toByte(), 'p'.code.toByte(),
        )

        val connectDeadline = nowMs() + 45_000L
        var helloResp: ByteArray? = null
        while (nowMs() < connectDeadline) {
            if (cancelled.get()) throw IOException("Cancelled while waiting for radio reboot")
            try {
                link.claimCable()
                val (st, rest) = link.ask(LINK_HELLO, helloPayload, timeoutMs = 2000L, tries = 1)
                if (st == LINK_STATUS_OK && rest.size >= 4) {
                    val proto = rest[0].toInt() and 0xFF
                    if (proto != 1) {
                        throw IOException("Radio speaks link protocol $proto (expected 1)")
                    }
                    helloResp = rest
                    break
                }
            } catch (e: IOException) {
                if (e.message?.startsWith("Radio speaks link protocol") == true) throw e
            }
            sleepMs(1500)
        }
        val hello = helloResp
            ?: throw IOException("No answer from Ferrite over cable after 45s. Once booted, run SPI Parts Only.")

        if (hello[2].toInt() == 0) {
            val cleanPin = pin?.trim().orEmpty()
            if (cleanPin.isEmpty()) {
                throw IOException("Radio has a PIN lock — enter the PIN and run SPI Parts Only.")
            }
            val (ast, _) = link.ask(LINK_AUTH, cleanPin.toByteArray(StandardCharsets.US_ASCII))
            if (ast != LINK_STATUS_OK) {
                throw IOException("Radio rejected PIN (status $ast)")
            }
        }

        val (thisLayout, foundRaw) = parseHelloLayouts(hello)
        var foundLayout = foundRaw
        if (thisLayout == FfwPackage.LAYOUT && foundLayout == LAYOUT_MOVING) {
            val mf = readMarkFrom(link)
            if (mf == FfwPackage.LAYOUT) {
                onLog("Radio reported half-moved layout 255 from layout 3 (interrupted parts); resuming parts write.")
                foundLayout = FfwPackage.LAYOUT
            }
        }
        if (thisLayout != FfwPackage.LAYOUT || foundLayout != FfwPackage.LAYOUT) {
            throw IOException(
                "Radio firmware layout=$thisLayout, flash layout=$foundLayout (expected 3/3). Complete layout migration in Ferrite Console first."
            )
        }

        fun goBusy(ty: Byte, payload: ByteArray, busyTimeoutMs: Long = 15_000L): ByteArray {
            val end = nowMs() + busyTimeoutMs
            while (true) {
                val (st, rest) = link.ask(ty, payload)
                if (st == LINK_STATUS_OK) return rest
                if (st != LINK_STATUS_BUSY || nowMs() > end) {
                    throw IOException("Radio answered status $st to 0x%02X; run SPI Parts Only to retry".format(Locale.US, ty.toInt() and 0xFF))
                }
                sleepMs(20)
            }
        }

        val totalBytes = pkg.spiParts.sumOf { it.data.size }.coerceAtLeast(1)
        var writtenBytes = 0
        val spiWeight = 99 - basePct

        pkg.spiParts.forEachIndexed { idx, part ->
            if (cancelled.get()) throw IOException("Cancelled before SPI part ${part.name}")
            val k = idx + 1
            onLog("Writing SPI part $k/${pkg.spiParts.size}: ${part.name} (${part.data.size} B @ 0x%06X)...".format(Locale.US, part.addr))
            // UPD-16.2: "Part k of N" progress on the radio screen
            try {
                link.ask(LINK_DATA_WRITE, byteArrayOf(3, k.toByte(), pkg.spiParts.size.toByte()), timeoutMs = 1500L)
            } catch (_: Exception) {}

            // Erase 4 KB sectors
            var sec = part.addr
            while (sec < part.addr + part.data.size) {
                val p = ByteBuffer.allocate(5).order(ByteOrder.LITTLE_ENDIAN)
                    .put(0.toByte()).putInt(sec).array()
                goBusy(LINK_DATA_WRITE, p)
                sec += FfwPackage.SECTOR
            }

            // Program 64-byte chunks (skip all-0xFF erased chunks)
            var off = 0
            while (off < part.data.size) {
                if (cancelled.get()) throw IOException("Cancelled during ${part.name} (run SPI Parts Only to finish)")
                val chunkLen = (part.data.size - off).coerceAtMost(PROGRAM_MAX)
                var allFf = true
                for (i in 0 until chunkLen) {
                    if ((part.data[off + i].toInt() and 0xFF) != 0xFF) {
                        allFf = false
                        break
                    }
                }
                if (!allFf) {
                    val p = ByteBuffer.allocate(5 + chunkLen).order(ByteOrder.LITTLE_ENDIAN)
                        .put(1.toByte()).putInt(part.addr + off)
                    p.put(part.data, off, chunkLen)
                    goBusy(LINK_DATA_WRITE, p.array())
                }
                off += chunkLen
                writtenBytes += chunkLen
                if (off % (PROGRAM_MAX * 16) == 0 || off >= part.data.size) {
                    val pct = (basePct + (writtenBytes.toDouble() / totalBytes.toDouble() * spiWeight)).toInt().coerceIn(basePct, 98)
                    onProgress(FlashProgress("Writing SPI Parts", pct, "Part $k/${pkg.spiParts.size}: ${part.name} ($off/${part.data.size} B)"))
                }
            }

            // CRC-32 readback verification
            val crcReq = ByteBuffer.allocate(9).order(ByteOrder.LITTLE_ENDIAN)
                .put(1.toByte()).putInt(part.addr).putInt(part.data.size).array()
            val crcAns = goBusy(LINK_DATA_READ, crcReq)
            if (crcAns.size < 4) throw IOException("${part.name}: short CRC reply")
            val gotCrc = ByteBuffer.wrap(crcAns, 0, 4).order(ByteOrder.LITTLE_ENDIAN).int.toLong() and 0xFFFFFFFFL
            val expCrc = part.crc32
            if (gotCrc != expCrc) {
                throw IOException("${part.name}: CRC mismatch (radio 0x%08X != expected 0x%08X)".format(Locale.US, gotCrc, expCrc))
            }
            onLog("  ${part.name}: ${part.data.size} B verified (CRC 0x%08X)".format(Locale.US, gotCrc))
        }

        // Stamp layout 3 -> radio restarts with its new parts
        onProgress(FlashProgress("Stamping Layout", 99, "Stamping layout ${FfwPackage.LAYOUT} — radio restarting..."))
        val stamp = ByteBuffer.allocate(3).order(ByteOrder.LITTLE_ENDIAN)
            .put(2.toByte()).putShort(FfwPackage.LAYOUT.toShort()).array()
        goBusy(LINK_DATA_WRITE, stamp)
        onLog("Layout ${FfwPackage.LAYOUT} stamped; radio restarting with new SPI parts!")
    }

    private fun readMarkFrom(link: SerialLinkClient): Int? {
        var at = MIGRATE_MARK_LO
        while (at < MIGRATE_MARK_HI) {
            val len = (MIGRATE_MARK_HI - at).coerceAtMost(224)
            val req = ByteBuffer.allocate(6).order(ByteOrder.LITTLE_ENDIAN)
                .put(0.toByte()).putInt(at).put(len.toByte()).array()
            val (st, b) = link.ask(LINK_DATA_READ, req)
            if (st != LINK_STATUS_OK) return null
            var o = 0
            while (o + 16 <= b.size) {
                var allFf = true
                for (i in 0 until 16) if ((b[o + i].toInt() and 0xFF) != 0xFF) { allFf = false; break }
                if (allFf) return null
                val bb = ByteBuffer.wrap(b, o, 16).order(ByteOrder.LITTLE_ENDIAN)
                val magic = bb.int.toLong() and 0xFFFFFFFFL
                val frm = bb.short.toInt() and 0xFFFF
                val storedCrc = ByteBuffer.wrap(b, o + 12, 4).order(ByteOrder.LITTLE_ENDIAN).int.toLong() and 0xFFFFFFFFL
                val calcCrc = CRC32().apply { update(b, o, 12) }.value
                if (magic == MARK_MAGIC && storedCrc == calcCrc) return frm
                o += 16
            }
            at += 224
        }
        return null
    }

    private fun indexOfByte(arr: ByteArray, needle: Byte, from: Int): Int {
        for (i in from until arr.size) if (arr[i] == needle) return i
        return -1
    }
}
