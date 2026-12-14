package org.hiram.phased.radio

import android.content.Context
import android.hardware.usb.UsbDevice
import org.hiram.phased.flash.UsbSerialPort
import org.hiram.phased.link.HiramProtocol
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Direct Android USB-OTG Ferrite/Hiram Link v1 client (`COBS + CRC-16/CCITT-FALSE`).
 * Connects straight to an RT-950 Pro over a USB-OTG programming cable (CH340/CP210x/FTDI/PL2303/CDC-ACM),
 * polls `UI (0x33)` readback into [HiramRadioState], executes the exact same JSON command schema as
 * [InternetRemoteClient], and streams live USB RX audio (`AUDIO 0x56` / `AUDIO_DATA 0x57`) into
 * [RemoteAudioPlayer] + local 384-bin FFT waterfall.
 */
class UsbHiramClient(
    private val context: Context,
    private val onUiText: (String, String) -> Unit,
    private val onAck: (Boolean, String) -> Unit,
    private val onWaterfallRow: (ByteArray, Int) -> Unit,
    private val onPcm12k: (ShortArray) -> Unit,
    private val onConnectionChanged: (Boolean, String) -> Unit,
) {
    private val running = AtomicBoolean(false)
    private val seq = AtomicInteger(1)
    private val cmdQueue = LinkedBlockingQueue<JSONObject>()
    private val voiceTxQueue = LinkedBlockingQueue<ByteArray>()
    private val ioLock = Any()

    @Volatile private var port: UsbSerialPort? = null
    @Volatile private var audioWanted = false
    @Volatile private var audioStreaming = false
    @Volatile private var fwBuild = ""
    @Volatile private var voiceTxActive = false
    private var workerThread: Thread? = null

    private val rxAccum = ByteArrayOutputStream(4096)
    private val pendingReplies = ArrayDeque<Pair<Int, ByteArray>>() // (msgType, payloadAfterSeq)
    private val pcmWfAccum = ShortArray(1024)
    private var pcmWfPos = 0

    fun connect(device: UsbDevice) {
        disconnect()
        running.set(true)
        workerThread = Thread({ runLoop(device) }, "hiram-usb-link").apply {
            isDaemon = true
            start()
        }
    }

    fun disconnect() {
        running.set(false)
        voiceTxActive = false
        voiceTxQueue.clear()
        cmdQueue.clear()
        try { port?.close() } catch (_: Exception) {}
        port = null
        workerThread = null
    }

    fun enqueueCommand(cmd: JSONObject) {
        if (!running.get()) return
        cmdQueue.offer(cmd)
    }

    fun enqueueVoiceTxUlaw(ulawChunk: ByteArray) {
        if (!running.get() || !voiceTxActive) return
        if (voiceTxQueue.size < 24) voiceTxQueue.offer(ulawChunk)
    }

    private fun runLoop(device: UsbDevice) {
        var p: UsbSerialPort? = null
        try {
            onConnectionChanged(false, "Opening USB serial…")
            p = UsbSerialPort.open(context, device, 115_200)
            port = p
            p.resetInputBuffer()
            rxAccum.reset()
            pendingReplies.clear()

            // HELLO handshake
            requestOk(p, FRAME_HELLO, HiramProtocol.HELLO_PAYLOAD, timeoutMs = 1500)
            fwBuild = try {
                val uiRadio = requestOk(p, FRAME_UI, byteArrayOf(4), timeoutMs = 1000)
                HiramProtocol.decodeFwBuildFromUiRadio(uiRadio, 0) ?: ""
            } catch (_: Exception) {
                ""
            }
            val label = "USB · ${device.productName ?: "RT-950 Pro"}" + if (fwBuild.isNotEmpty()) " ($fwBuild)" else ""
            onConnectionChanged(true, label)

            // Sync UTC immediately on USB attach
            try { syncClockUtc(p) } catch (_: Exception) {}

            var lastPollMs = 0L
            while (running.get()) {
                // 1. Drain any pending commands
                var cmd = cmdQueue.poll()
                while (cmd != null && running.get()) {
                    executeCmd(p, cmd)
                    cmd = cmdQueue.poll()
                }

                // 2. Drain voice TX µ-law chunks into firmware ring (`PHASED_IQ [13]`)
                if (voiceTxActive) {
                    var vc = voiceTxQueue.poll()
                    var sent = 0
                    while (vc != null && sent < 3 && running.get()) {
                        val pl = ByteArray(1 + vc.size)
                        pl[0] = 13
                        System.arraycopy(vc, 0, pl, 1, vc.size)
                        try { requestOk(p, FRAME_PHASED_IQ, pl, timeoutMs = 250) } catch (_: Exception) {}
                        sent++
                        vc = voiceTxQueue.poll()
                    }
                }

                // 3. Toggle USB RX audio stream if requested
                if (audioWanted != audioStreaming) {
                    try {
                        requestOk(p, FRAME_AUDIO, byteArrayOf(if (audioWanted) 1 else 0), timeoutMs = 400)
                        audioStreaming = audioWanted
                    } catch (_: Exception) {
                        audioStreaming = false
                    }
                }

                // 4. Pump incoming serial bytes (captures async AUDIO_DATA 0x57 packets!)
                pumpIncoming(p, timeoutMs = if (audioStreaming) 12 else 25)

                // 5. Poll UI readback every 350 ms
                val now = System.currentTimeMillis()
                if (now - lastPollMs >= 350L) {
                    lastPollMs = now
                    try {
                        val txt = fetchUiText(p)
                        if (txt.isNotEmpty()) onUiText(txt, fwBuild)
                    } catch (_: Exception) {
                        // Ignore transient single-frame timeouts
                    }
                }
            }
        } catch (e: Exception) {
            if (running.get()) {
                onConnectionChanged(false, "USB error: ${e.message ?: e.javaClass.simpleName}")
            }
        } finally {
            if (p != null && audioStreaming) {
                try { requestOk(p, FRAME_AUDIO, byteArrayOf(0), timeoutMs = 200) } catch (_: Exception) {}
            }
            audioStreaming = false
            voiceTxActive = false
            try { p?.close() } catch (_: Exception) {}
            port = null
            running.set(false)
            onConnectionChanged(false, "USB disconnected")
        }
    }

    private fun nextSeq(): Int = (seq.getAndIncrement() and 0xFF).let { if (it == 0) 1 else it }

    private fun pumpIncoming(p: UsbSerialPort, timeoutMs: Int) {
        val chunk = p.readAvailable(timeoutMs)
        if (chunk.isEmpty()) return
        for (b in chunk) {
            if (b == 0.toByte()) {
                if (rxAccum.size() > 0) {
                    val raw = rxAccum.toByteArray()
                    rxAccum.reset()
                    processWireFrame(raw)
                }
            } else {
                if (rxAccum.size() < 4096) rxAccum.write(b.toInt() and 0xFF) else rxAccum.reset()
            }
        }
    }

    private fun processWireFrame(encoded: ByteArray) {
        val dec = HiramProtocol.cobsDecode(encoded) ?: return
        if (dec.size < 4) return
        val bodyLen = dec.size - 2
        val crcGot = (dec[bodyLen].toInt() and 0xFF) or ((dec[bodyLen + 1].toInt() and 0xFF) shl 8)
        val crcExp = HiramProtocol.crc16Ccitt(dec, 0, bodyLen)
        if (crcGot != crcExp) return

        val msgType = dec[0].toInt() and 0xFF
        val payload = dec.copyOfRange(2, bodyLen)
        if (msgType == FRAME_AUDIO_DATA.toInt()) {
            handleUsbAudioPacket(payload)
        } else {
            pendingReplies.addLast(msgType to payload)
        }
    }

    private fun handleUsbAudioPacket(payload: ByteArray) {
        if (payload.size < 4) return
        // Ferrite AUDIO_DATA (0x57): 2-byte seq + audio bytes (12-bit packed or µ-law)
        val pcm = if (payload.size >= 5 && (payload[0].toInt() and 0xFF) == 0x02) {
            RemoteAudioPlayer.unpack12BitPcm(payload, 2, payload.size - 2)
        } else {
            val n = payload.size - 2
            ShortArray(n) { i -> RemoteAudioPlayer.ulawDecode16(payload[2 + i].toInt() and 0xFF) }
        }
        if (pcm.isEmpty()) return
        onPcm12k(pcm)

        // Feed 1024-sample local FFT waterfall buffer
        var idx = 0
        while (idx < pcm.size) {
            val take = minOf(pcm.size - idx, pcmWfAccum.size - pcmWfPos)
            System.arraycopy(pcm, idx, pcmWfAccum, pcmWfPos, take)
            pcmWfPos += take
            idx += take
            if (pcmWfPos >= pcmWfAccum.size) {
                val wfRow = RemoteAudioPlayer.computeWaterfallRow384(pcmWfAccum)
                onWaterfallRow(wfRow, 0)
                // 50% overlap shift
                System.arraycopy(pcmWfAccum, 512, pcmWfAccum, 0, 512)
                pcmWfPos = 512
            }
        }
    }

    private fun requestOk(p: UsbSerialPort, msg: Byte, payload: ByteArray, timeoutMs: Int = 800): ByteArray {
        synchronized(ioLock) {
            val wire = HiramProtocol.buildWireFrame(msg, nextSeq(), payload)
            p.write(wire, 1000)
            val expectType = (msg.toInt() and 0xFF) or 0x80
            val deadline = System.currentTimeMillis() + timeoutMs
            while (System.currentTimeMillis() < deadline && running.get()) {
                val it = pendingReplies.iterator()
                while (it.hasNext()) {
                    val (ty, pl) = it.next()
                    if (ty == expectType) {
                        it.remove()
                        if (pl.isEmpty()) throw IOException("Empty reply for 0x%02X".format(msg))
                        val status = pl[0].toInt() and 0xFF
                        if (status != 0) throw IOException("Radio rejected 0x%02X (status=$status)".format(msg))
                        return pl.copyOfRange(1, pl.size)
                    }
                }
                pumpIncoming(p, 15)
            }
            throw IOException("Timeout waiting for 0x%02X".format(msg))
        }
    }

    private fun fetchUiText(p: UsbSerialPort): String {
        val sb = StringBuilder(1024)
        var rest = requestOk(p, FRAME_UI, byteArrayOf(0), timeoutMs = 800)
        var guard = 0
        while (guard++ < 16) {
            if (rest.size > 1) {
                sb.append(String(rest, 1, rest.size - 1, Charsets.UTF_8))
            }
            if (rest.isEmpty() || rest[0].toInt() == 0) break
            rest = requestOk(p, FRAME_MORE, ByteArray(0), timeoutMs = 600)
        }
        return sb.toString()
    }

    private fun pressKey(p: UsbSerialPort, name: String, longPress: Boolean = false) {
        val code = KEY_CODES[name.uppercase()] ?: return
        val act = if (longPress) 3 else 2
        requestOk(p, FRAME_KEY, byteArrayOf(code.toByte(), act.toByte()), timeoutMs = 600)
        if (longPress) Thread.sleep(780)
    }

    private fun turnKnob(p: UsbSerialPort, steps: Int) {
        var rem = steps
        while (rem != 0) {
            val n = rem.coerceIn(-20, 20)
            requestOk(p, FRAME_KEY, byteArrayOf(0x81.toByte(), (n and 0xFF).toByte()), timeoutMs = 500)
            rem -= n
        }
    }

    private fun syncClockUtc(p: UsbSerialPort) {
        val unixSec = (System.currentTimeMillis() / 1000L).toInt()
        val pl = ByteBuffer.allocate(5).order(ByteOrder.LITTLE_ENDIAN)
            .put(1.toByte())
            .putInt(unixSec)
            .array()
        requestOk(p, FRAME_CLOCK, pl, timeoutMs = 600)
    }

    private fun executeCmd(p: UsbSerialPort, msg: JSONObject) {
        val cmd = msg.optString("cmd", "")
        try {
            when (cmd) {
                "audio_enable" -> {
                    audioWanted = msg.optBoolean("enabled", false)
                    onAck(true, if (audioWanted) "USB audio enabled" else "USB audio muted")
                }
                "halt_tx" -> {
                    voiceTxActive = false
                    voiceTxQueue.clear()
                    try { requestOk(p, FRAME_PHASED_IQ, byteArrayOf(9, 0), 300) } catch (_: Exception) {}
                    try { requestOk(p, FRAME_PHASED_IQ, byteArrayOf(13), 300) } catch (_: Exception) {}
                    try { requestOk(p, FRAME_PHASED_IQ, byteArrayOf(17, 6, 0), 300) } catch (_: Exception) {}
                    try { pressKey(p, "0") } catch (_: Exception) {}
                    onAck(true, "TX halted")
                }
                "switch_mode" -> {
                    val mode = msg.optString("mode", "hub").lowercase()
                    for (attempt in 0 until 5) {
                        val txt = fetchUiText(p)
                        val scr = txt.lineSequence().firstOrNull { it.isNotBlank() }
                            ?.trim()?.split(Regex("\\s+"))?.getOrNull(1)?.trim('"') ?: ""
                        if (scr == "HiramHub") break
                        pressKey(p, "BACK", longPress = scr == "Text")
                        Thread.sleep(160)
                    }
                    if (mode != "hub") {
                        val k = HUB_KEYS[mode]
                        if (k != null) {
                            pressKey(p, k)
                            onAck(true, "Opened ${mode.uppercase()} on radio")
                        } else {
                            onAck(false, "Unknown mode: $mode")
                        }
                    } else {
                        onAck(true, "Returned to HiramHub")
                    }
                }
                "set_band" -> {
                    val band = msg.optString("band", "")
                    val mode = msg.optString("mode", "").lowercase()
                    val list = when (mode) {
                        "ssb" -> HiramBands.SSB
                        "cw" -> HiramBands.CW
                        "js8call" -> HiramBands.JS8
                        "wspr" -> HiramBands.WSPR
                        "scatter" -> HiramBands.SCATTER
                        else -> HiramBands.FT8
                    }
                    val idx = list.indexOfFirst { it.name.equals(band, ignoreCase = true) }
                    if (idx >= 0) {
                        if (mode == "scatter") {
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(16, 1, idx.toByte()), 600)
                        } else {
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(18, idx.toByte()), 600)
                        }
                        onAck(true, "Tuned to $band")
                    } else {
                        onAck(false, "Unknown band $band")
                    }
                }
                "key", "tx_key" -> {
                    val spec = msg.optString("key", "")
                    val parts = spec.split(":", limit = 2)
                    pressKey(p, parts[0], longPress = parts.getOrNull(1) == "long")
                }
                "knob" -> {
                    turnKnob(p, msg.optInt("steps", 0))
                }
                "cw_send" -> {
                    val bytes = msg.optString("text", "").trim().uppercase()
                        .toByteArray(Charsets.US_ASCII).take(48).toByteArray()
                    requestOk(p, FRAME_CW_SEND, bytes, 600)
                    onAck(true, if (bytes.isEmpty()) "CW aborted" else "Keying CW: ${String(bytes)}")
                }
                "cw_macro" -> {
                    val slot = msg.optInt("slot", 1).coerceIn(1, 9)
                    pressKey(p, slot.toString())
                    onAck(true, "Triggered CW M$slot")
                }
                "ft8_set", "ft8_tx" -> {
                    when {
                        msg.has("tx_hz") -> {
                            val hz = ((msg.optInt("tx_hz", 900) + 25) / 50 * 50).coerceIn(400, 1900)
                            val pl = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN)
                                .put(14.toByte()).put(0.toByte()).putShort(hz.toShort()).array()
                            requestOk(p, FRAME_PHASED_IQ, pl, 600)
                            onAck(true, "FT8 TX → $hz Hz")
                        }
                        msg.optBoolean("dodge", false) -> {
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(14, 1), 600)
                            onAck(true, "FT8 QRM Dodge applied")
                        }
                        msg.has("parity") -> {
                            val par = if (msg.optInt("parity", 0) != 0) 1 else 0
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(14, 2, par.toByte()), 600)
                            onAck(true, "FT8 Cycle → ${if (par == 1) "ODD" else "EVEN"}")
                        }
                        msg.has("answer_idx") -> {
                            val idx = msg.optInt("answer_idx", 0).coerceIn(0, 7)
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(14, 4, idx.toByte()), 600)
                            onAck(true, "FT8 Answering row #${idx + 1}")
                        }
                        msg.has("free_text") -> {
                            val txt = msg.optString("free_text", "").trim().uppercase()
                                .toByteArray(Charsets.US_ASCII).take(13).toByteArray()
                            val pl = ByteArray(2 + txt.size)
                            pl[0] = 14; pl[1] = 3
                            System.arraycopy(txt, 0, pl, 2, txt.size)
                            requestOk(p, FRAME_PHASED_IQ, pl, 600)
                            onAck(true, "FT8 Free-Text armed")
                        }
                        msg.optBoolean("cq", false) -> {
                            pressKey(p, "1")
                            onAck(true, "FT8 Calling CQ")
                        }
                        msg.optBoolean("halt", false) -> {
                            pressKey(p, "0")
                            onAck(true, "FT8 TX Halted")
                        }
                        msg.optBoolean("monitor", false) -> pressKey(p, "SIDE1")
                        msg.optBoolean("self_cal", false) -> pressKey(p, "8")
                    }
                }
                "wspr_set", "wspr_beacon" -> {
                    when {
                        msg.has("tx_hz") -> {
                            val hz = ((msg.optInt("tx_hz", 1500) + 5) / 10 * 10).coerceIn(1420, 1580)
                            val pl = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN)
                                .put(15.toByte()).put(0.toByte()).putShort(hz.toShort()).array()
                            requestOk(p, FRAME_PHASED_IQ, pl, 600)
                            onAck(true, "WSPR TX → $hz Hz")
                        }
                        msg.optBoolean("dodge", false) -> {
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(15, 1), 600)
                            onAck(true, "WSPR Dodge QRM")
                        }
                        msg.has("duty") -> {
                            val idx = msg.optInt("duty", 1).coerceIn(0, 3)
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(15, 2, idx.toByte()), 600)
                            onAck(true, "WSPR Duty updated")
                        }
                        msg.has("dbm") -> {
                            val steps = listOf(20, 23, 27, 30, 33)
                            val v = msg.optInt("dbm", 27)
                            val idx = steps.indexOf(v).let { if (it >= 0) it else v.coerceIn(0, 4) }
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(15, 3, idx.toByte()), 600)
                            onAck(true, "WSPR Report → ${steps[idx]} dBm")
                        }
                        msg.has("beacon") -> {
                            val on = if (msg.optInt("beacon", 0) != 0) 1 else 0
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(15, 4, on.toByte()), 600)
                            onAck(true, if (on == 1) "WSPR Beacon ARMED" else "WSPR Beacon STOPPED")
                        }
                        msg.optBoolean("monitor", false) -> pressKey(p, "SIDE1")
                        msg.optBoolean("self_cal", false) -> pressKey(p, "8")
                    }
                }
                "wspr_drift" -> {
                    val drift = msg.optInt("drift_mhz_min", 0).coerceIn(-2000, 2000)
                    val pl = ByteBuffer.allocate(3).order(ByteOrder.LITTLE_ENDIAN)
                        .put(11.toByte()).putShort(drift.toShort()).array()
                    requestOk(p, FRAME_PHASED_IQ, pl, 600)
                    onAck(true, "WSPR drift → $drift mHz/min")
                }
                "scatter_set", "scatter_tx" -> {
                    when {
                        msg.has("sub") -> {
                            val idx = msg.optInt("sub", 0).coerceIn(0, 6)
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(16, 0, idx.toByte()), 600)
                            onAck(true, "Scatter → ${HiramBands.SCATTER_SUBS[idx]}")
                        }
                        msg.has("band_idx") -> {
                            val idx = msg.optInt("band_idx", 0).coerceIn(0, 6)
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(16, 1, idx.toByte()), 600)
                            onAck(true, "Scatter dial updated")
                        }
                        msg.has("odd") -> {
                            val odd = if (msg.optInt("odd", 0) != 0) 1 else 0
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(16, 2, odd.toByte()), 600)
                            onAck(true, "Scatter cycle → ${if (odd == 1) "ODD" else "EVEN"}")
                        }
                        msg.has("armed") -> {
                            val on = if (msg.optInt("armed", 0) != 0) 1 else 0
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(16, 3, on.toByte()), 600)
                            onAck(true, if (on == 1) "Scatter UTC CQ ARMED" else "Scatter stopped")
                        }
                        msg.optBoolean("clear", false) -> pressKey(p, "0")
                    }
                }
                "sat_set", "sat_ptt" -> {
                    when {
                        msg.has("open_pass") -> requestOk(p, FRAME_PHASED_IQ, byteArrayOf(17, 0, msg.optInt("open_pass", 0).toByte()), 600)
                        msg.has("tp") -> requestOk(p, FRAME_PHASED_IQ, byteArrayOf(17, 1, msg.optInt("tp", 0).toByte()), 600)
                        msg.has("trim_hz") -> {
                            val t10 = (msg.optInt("trim_hz", 0) / 10).coerceIn(-3000, 3000)
                            val pl = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN)
                                .put(17.toByte()).put(2.toByte()).putShort(t10.toShort()).array()
                            requestOk(p, FRAME_PHASED_IQ, pl, 600)
                        }
                        msg.has("ptt") -> {
                            val on = if (msg.optInt("ptt", 0) != 0) 1 else 0
                            requestOk(p, FRAME_PHASED_IQ, byteArrayOf(17, 6, on.toByte()), 600)
                            onAck(true, if (on == 1) "Sat Uplink KEYED" else "Sat Uplink OFF")
                        }
                    }
                }
                "rad950_pwr" -> {
                    val pwr = msg.optInt("power", 0).coerceIn(0, 2)
                    requestOk(p, FRAME_PHASED_IQ, byteArrayOf(20, pwr.toByte()), 600)
                    onAck(true, "TX Power → ${listOf("Low 1W", "Mid 2.5W", "High 5W")[pwr]}")
                }
                "rad950_bw" -> {
                    val bw = msg.optInt("bw", 1).coerceIn(0, 2)
                    requestOk(p, FRAME_PHASED_IQ, byteArrayOf(21, bw.toByte()), 600)
                    onAck(true, "RF Filter → ${listOf("2.2 kHz", "3.0 kHz", "4.0 kHz")[bw]}")
                }
                "clock_sync" -> {
                    syncClockUtc(p)
                    onAck(true, "USB UTC Clock synced")
                }
                "wwv_sync" -> {
                    val action = msg.optString("action", "start")
                    when (action) {
                        "stop" -> requestOk(p, FRAME_PHASED_IQ, byteArrayOf(19, 0), 600)
                        "freq_cal" -> requestOk(p, FRAME_PHASED_IQ, byteArrayOf(19, 2), 600)
                        else -> requestOk(p, FRAME_PHASED_IQ, byteArrayOf(19, 1, msg.optInt("preset", 0).toByte()), 600)
                    }
                    onAck(true, "WWV sync: $action")
                }
                "voice_tx_start" -> {
                    val freq = msg.optLong("freq_hz", 28_400_000L).toInt()
                    val lsb = if (msg.optString("sb", "USB").equals("LSB", ignoreCase = true)) 1 else 0
                    val cessb = if (msg.optBoolean("cessb", true)) 1 else 0
                    val pwr = msg.optInt("power", 0).coerceIn(0, 2)
                    val flea = msg.optBoolean("flea", false)
                    val pf = (pwr and 3) or (if (flea) 0x80 else 0)
                    val flagsLvl = if (cessb != 0) (0x40 or 4) else (0xC0 or 4)
                    requestOk(p, FRAME_PHASED_IQ, byteArrayOf(13), 400)
                    voiceTxQueue.clear()
                    val pkt = ByteBuffer.allocate(15).order(ByteOrder.LITTLE_ENDIAN)
                        .put(9.toByte()).put(6.toByte()).put(pf.toByte())
                        .putInt(freq).put(0.toByte()).putShort(30_000.toShort())
                        .put(lsb.toByte()).put(10.toByte()).put(8.toByte()).put(0.toByte()).put(flagsLvl.toByte())
                        .array()
                    requestOk(p, FRAME_PHASED_IQ, pkt, 600)
                    voiceTxActive = true
                    onAck(true, "USB Polar Voice TX ON")
                }
                "voice_tx_stop" -> {
                    voiceTxActive = false
                    voiceTxQueue.clear()
                    try { requestOk(p, FRAME_PHASED_IQ, byteArrayOf(9, 0), 400) } catch (_: Exception) {}
                    try { requestOk(p, FRAME_PHASED_IQ, byteArrayOf(13), 400) } catch (_: Exception) {}
                    onAck(true, "Polar Voice TX stopped")
                }
                "aux_tx" -> {
                    val modeName = msg.optString("mode", "msk144").lowercase()
                    val modeId = AUX_MODES[modeName] ?: 7
                    val freq = msg.optLong("freq", 50_260_000L).toInt()
                    val flea = msg.optBoolean("flea", true)
                    val pwr = if (flea) 0 else msg.optInt("power", 0).coerceIn(0, 2)
                    val pf = (pwr and 3) or (if (flea) 0x80 else 0)
                    val textBytes = msg.optString("text", "").uppercase().toByteArray(Charsets.US_ASCII).take(48).toByteArray()
                    val param = when (modeName) {
                        "iscat-b" -> 0x8000 or 600
                        "iscat-a" -> 300
                        "jt4g" -> 2
                        "jt4f" -> 1
                        "jt4a" -> 0
                        else -> msg.optInt("param", 0)
                    }
                    val offset = AUX_OFFSETS[modeName] ?: 1000
                    val m0 = when (modeId) { 0 -> 100; 7 -> 30; 8, 9 -> 20; else -> 10 }
                    val pkt = ByteBuffer.allocate(10 + textBytes.size).order(ByteOrder.LITTLE_ENDIAN)
                        .put(9.toByte()).put(modeId.toByte()).put(pf.toByte())
                        .putInt(freq + offset).put(m0.toByte()).putShort((param and 0xFFFF).toShort())
                        .put(textBytes).array()
                    requestOk(p, FRAME_PHASED_IQ, pkt, 600)
                    onAck(true, "TX ${modeName.uppercase()} fired")
                }
                "self_cal" -> {
                    pressKey(p, if (msg.optString("mode") == "ssb") "9" else "8")
                    onAck(true, "1.5 s PA-off Self-Cal started")
                }
            }
        } catch (e: Exception) {
            onAck(false, e.message ?: "USB command failed")
        }
    }

    companion object {
        private const val FRAME_HELLO: Byte = 0x01
        private const val FRAME_KEY: Byte = 0x30
        private const val FRAME_MORE: Byte = 0x32
        private const val FRAME_UI: Byte = 0x33
        private const val FRAME_CW_SEND: Byte = 0x38
        private const val FRAME_AUDIO: Byte = 0x56
        private const val FRAME_AUDIO_DATA: Byte = 0x57
        private const val FRAME_CLOCK: Byte = 0x63
        private const val FRAME_PHASED_IQ: Byte = 0x67

        private val HUB_KEYS = mapOf(
            "ssb" to "1", "cw" to "2", "ft8" to "3", "js8call" to "4",
            "wspr" to "5", "scatter" to "6", "digi" to "7", "iono" to "8",
            "sat" to "9", "rfi" to "VM",
        )

        private val AUX_MODES = mapOf(
            "bpsk31" to 0, "ft4" to 1, "fmhell" to 2, "rtty" to 3, "qrss" to 4,
            "polar-ssb" to 5, "polar-mic" to 6, "msk144" to 7, "iscat-a" to 8,
            "iscat-b" to 8, "jt4a" to 9, "jt4f" to 9, "jt4g" to 9, "hscw" to 10,
        )

        private val AUX_OFFSETS = mapOf(
            "polar-ssb" to 0, "polar-mic" to 0, "iscat-a" to 1012, "iscat-b" to 560,
            "jt4g" to 798, "jt4f" to 1034, "jt4a" to 1264, "hscw" to 800,
        )

        private val KEY_CODES = mapOf(
            "SIDE1" to 0, "PF1" to 0, "SIDE2" to 1, "PF2" to 1, "VM" to 2, "V/M" to 2,
            "SLOT" to 3, "ABC" to 3, "LEFT" to 4, "RIGHT" to 5, "MENU" to 6, "OK" to 6,
            "UP" to 7, "DOWN" to 8, "BACK" to 9, "EXIT" to 9,
            "1" to 10, "2" to 11, "3" to 12, "STAR" to 13, "*" to 13,
            "4" to 14, "5" to 15, "6" to 16, "0" to 17,
            "7" to 18, "8" to 19, "9" to 20, "HASH" to 21, "#" to 21,
        )
    }
}
