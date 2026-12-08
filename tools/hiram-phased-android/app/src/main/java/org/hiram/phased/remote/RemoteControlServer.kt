package org.hiram.phased.remote

import android.content.Context
import android.util.Log
import org.hiram.phased.dsp.*
import org.hiram.phased.engine.ArrayEngine
import org.hiram.phased.engine.ArraySnapshot
import org.hiram.phased.flash.FfwPackage
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.OutputStream
import java.net.Inet4Address
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.nio.charset.StandardCharsets
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.round

/**
 * Self-hosted embedded HTTP + JSON + Server-Sent Events (SSE) remote control head server.
 *
 * Runs directly on the Android device (zero external dependencies) and exposes:
 *  - `GET /`                  -> self-contained Web Control Head (`assets/remote/index.html`)
 *  - `GET /app.css`, `/app.js`-> static stylesheet & script (strict CSP, zero inline scripts)
 *  - `GET /api/state`         -> full live JSON snapshot (`?compact=1` omits spectrum/pattern arrays)
 *  - `GET /api/stream`        -> 4 Hz SSE stream of live JSON snapshots
 *  - `GET /api/events`        -> recent timestamped operational log events
 *  - `POST /api/cmd`          -> JSON remote control command dispatch
 */
class RemoteControlServer(
    private val context: Context,
    private val engine: ArrayEngine,
    val port: Int = DEFAULT_PORT,
    private val onRemoteStateChanged: () -> Unit = {},
    private val onBleScan: () -> Unit = {},
    private val onBleConnectAll: () -> Unit = {},
    private val onBleDisconnect: () -> Unit = {},
    private val onTcpConnect: (List<String>) -> Unit = {},
    private val onFirmwareUploaded: (FfwPackage) -> Unit = {},
) {
    data class RemoteEndpoint(
        val tag: String,
        val url: String,
        val scope: String,
        val priority: Int,
    )

    companion object {
        const val DEFAULT_PORT = 8765

        private fun isTailscaleCgnat(addr: Inet4Address): Boolean {
            val b = addr.address
            val b0 = b[0].toInt() and 0xFF
            val b1 = b[1].toInt() and 0xFF
            return b0 == 100 && b1 in 64..127
        }

        fun enumerateEndpoints(port: Int): List<RemoteEndpoint> {
            val out = ArrayList<RemoteEndpoint>()
            try {
                val ifaces = NetworkInterface.getNetworkInterfaces() ?: return emptyList()
                while (ifaces.hasMoreElements()) {
                    val nif = ifaces.nextElement()
                    if (!nif.isUp || nif.isLoopback) continue
                    val ifName = (nif.name ?: "").lowercase(Locale.US)
                    val addrs = nif.inetAddresses
                    while (addrs.hasMoreElements()) {
                        val addr = addrs.nextElement()
                        if (addr is Inet4Address && !addr.isLoopbackAddress) {
                            val ip = addr.hostAddress ?: continue
                            val url = "http://$ip:$port"
                            val ep = when {
                                isTailscaleCgnat(addr) && (ifName.startsWith("tun") || ifName.startsWith("tailscale") || ifName.startsWith("wg")) ->
                                    RemoteEndpoint("Tailscale", url, "tailnet", 0)
                                ifName.startsWith("rndis") || ifName.startsWith("usb") ->
                                    RemoteEndpoint("USB Tether", url, "tethered PC", 2)
                                ifName.startsWith("ap") || ifName.startsWith("swlan") ->
                                    RemoteEndpoint("Hotspot AP", url, "hotspot clients", 2)
                                ifName.startsWith("rmnet") || ifName.startsWith("ccmni") || ifName.startsWith("pdp") ->
                                    RemoteEndpoint("Cellular", url, "carrier NAT", 4)
                                ifName.startsWith("wlan") || ifName.startsWith("eth") -> {
                                    val isHotspotSubnet = ip.startsWith("172.20.10.") || ip.startsWith("192.168.43.") || ip.startsWith("192.168.49.")
                                    if (isHotspotSubnet) RemoteEndpoint("Hotspot", url, "same hotspot", 1)
                                    else RemoteEndpoint("Wi-Fi", url, "same LAN", 1)
                                }
                                isTailscaleCgnat(addr) ->
                                    RemoteEndpoint("Tailscale", url, "tailnet", 0)
                                else ->
                                    RemoteEndpoint(ifName.ifEmpty { "LAN" }, url, "local", 3)
                            }
                            out.add(ep)
                        }
                    }
                }
            } catch (_: Exception) {
            }
            return out.sortedWith(compareBy({ it.priority }, { it.url })).distinctBy { it.url }
        }

        fun enumerateLocalUrls(port: Int): List<String> = enumerateEndpoints(port).map { it.url }

        private fun esc(s: String): String {
            val sb = StringBuilder(s.length + 4)
            sb.append('"')
            for (ch in s) {
                when (ch) {
                    '"' -> sb.append("\\\"")
                    '\\' -> sb.append("\\\\")
                    '\n' -> sb.append("\\n")
                    '\r' -> sb.append("\\r")
                    '\t' -> sb.append("\\t")
                    else -> if (ch.code < 0x20) sb.append("\\u%04x".format(Locale.US, ch.code)) else sb.append(ch)
                }
            }
            sb.append('"')
            return sb.toString()
        }

        private fun num(v: Double, dec: Int = 2): String =
            if (v.isFinite()) "%.${dec}f".format(Locale.US, v) else "0"

        private fun floatArr(a: FloatArray, dec: Int = 1): String {
            val sb = StringBuilder(a.size * 6 + 2)
            sb.append('[')
            for (i in a.indices) {
                if (i > 0) sb.append(',')
                val v = a[i]
                sb.append(if (v.isFinite()) "%.${dec}f".format(Locale.US, v) else "0")
            }
            sb.append(']')
            return sb.toString()
        }

        /** Deterministic, compact pure-Kotlin JSON serializer for `ArraySnapshot`. */
        fun snapshotToJson(s: ArraySnapshot, compact: Boolean = false): String {
            val sb = StringBuilder(if (compact) 1536 else 6144)
            sb.append('{')
            sb.append("\"tsMs\":").append(System.currentTimeMillis())
            sb.append(",\"isLive\":").append(s.isLive)
            sb.append(",\"freqHz\":").append(s.freqHz)
            sb.append(",\"centerHz\":").append(s.centerHz)
            sb.append(",\"rateHz\":").append(s.rateHz)
            sb.append(",\"agcLevel\":").append(s.agcLevel)
            sb.append(",\"mode\":").append(esc(s.mode.name))
            sb.append(",\"modeLabel\":").append(esc(s.mode.label))
            sb.append(",\"polarMode\":").append(esc(s.polarMode.name))
            sb.append(",\"mrcTarget\":").append(esc(s.mrcTarget.name))
            sb.append(",\"layout\":").append(esc(s.layout.name))
            sb.append(",\"mode3d\":").append(s.mode3d)
            sb.append(",\"steerAzDeg\":").append(num(s.steerAzDeg, 1))
            sb.append(",\"steerElDeg\":").append(num(s.steerElDeg, 1))
            sb.append(",\"nullAzDeg\":").append(num(s.nullAzDeg, 1))
            sb.append(",\"nullElDeg\":").append(num(s.nullElDeg, 1))
            sb.append(",\"manualPhaseDeg\":").append(num(s.manualPhaseDeg, 1))
            sb.append(",\"manualGainDb\":").append(num(s.manualGainDb, 1))
            sb.append(",\"spacingM\":").append(num(s.spacingM, 1))
            sb.append(",\"effectiveSpacingM\":").append(num(s.effectiveSpacingM, 2))
            sb.append(",\"effectiveDzM\":").append(num(s.effectiveDzM, 2))
            sb.append(",\"cwOffsetHz\":").append(num(s.cwOffsetHz, 1))
            sb.append(",\"cwPitchHz\":").append(num(s.cwPitchHz, 0))
            sb.append(",\"refTrack\":").append(s.refTrack)
            sb.append(",\"refOffsetHz\":").append(num(s.refOffsetHz, 1))
            sb.append(",\"refLocked\":").append(s.refLocked)
            sb.append(",\"calSnrDb\":").append(num(s.calSnrDb, 1))
            sb.append(",\"calDfHz0\":").append(num(s.calDfHz0, 2))
            sb.append(",\"hasStaticCal\":").append(s.hasStaticCal)
            sb.append(",\"floorDeltaDb\":").append(num(s.floorDeltaDb.toDouble(), 2))
            sb.append(",\"audioMuted\":").append(s.audioMuted)
            sb.append(",\"expectedFwBuild\":").append(esc(s.expectedFwBuild))

            sb.append(",\"sigAz\":")
            when (val sa = s.sigAz) {
                is SignalAzimuth.Unambiguous -> sb.append("{\"type\":\"unambiguous\",\"deg\":").append(num(sa.deg.toDouble(), 1)).append('}')
                is SignalAzimuth.MirrorPair -> sb.append("{\"type\":\"mirror\",\"deg1\":").append(num(sa.deg1.toDouble(), 1)).append(",\"deg2\":").append(num(sa.deg2.toDouble(), 1)).append('}')
                null -> sb.append("null")
            }

            sb.append(",\"beacon\":{")
            sb.append("\"status\":").append(esc(s.beaconStatus))
            sb.append(",\"health\":").append(esc(s.beaconHealth.name))
            sb.append(",\"enabled\":").append(s.beaconEnabled)
            sb.append(",\"freqHz\":").append(s.beaconFreqHz)
            sb.append(",\"vgaDb\":").append(s.beaconVgaDb)
            sb.append(",\"txMbps\":").append(num(s.beaconTxMbps.toDouble(), 2))
            sb.append(",\"trimHz\":").append(s.beaconTrimHz)
            sb.append(",\"ppm\":").append(num(s.beaconPpm, 2))
            sb.append(",\"hunting\":").append(s.beaconHunting)
            sb.append(",\"huntStatus\":").append(esc(s.huntStatus))
            sb.append('}')

            sb.append(",\"nodes\":[")
            for (i in s.nodes.indices) {
                if (i > 0) sb.append(',')
                val n = s.nodes[i]
                val xyz = s.elementsXyz.getOrNull(i) ?: Vec3(0.0, 0.0, 0.0)
                val df = s.calDfHz.getOrElse(i) { 0.0 }
                val ph = s.calPhaseDeg.getOrElse(i) { 0.0 }
                val snr = s.calSnrPerNode.getOrElse(i) { 0.0 }
                sb.append('{')
                sb.append("\"idx\":").append(i)
                sb.append(",\"label\":").append(esc(n.label))
                sb.append(",\"radioId\":").append(esc(n.radioId))
                sb.append(",\"fwBuild\":").append(esc(n.fwBuild))
                sb.append(",\"status\":").append(esc(n.status))
                sb.append(",\"health\":").append(esc(n.health.name))
                sb.append(",\"rssiDbm\":").append(n.rssiDbm?.toString() ?: "null")
                sb.append(",\"packets\":").append(n.packets)
                sb.append(",\"drops\":").append(n.drops)
                sb.append(",\"rms\":").append(num(n.rms.toDouble(), 3))
                sb.append(",\"clipped\":").append(n.clipped)
                sb.append(",\"clipCount\":").append(n.clipCount)
                sb.append(",\"battPct\":").append(n.battPct)
                sb.append(",\"noiseSense\":").append(n.noiseSense)
                sb.append(",\"pntFix\":").append(n.pntFix)
                sb.append(",\"pntSats\":").append(n.pntSats)
                sb.append(",\"hdopX10\":").append(n.hdopX10)
                sb.append(",\"gpsAltM\":").append(n.gpsAltM?.let { num(it, 1) } ?: "null")
                sb.append(",\"xM\":").append(num(xyz.x, 2))
                sb.append(",\"yM\":").append(num(xyz.y, 2))
                sb.append(",\"zM\":").append(num(xyz.z, 2))
                sb.append(",\"calDfHz\":").append(num(df, 2))
                sb.append(",\"calPhaseDeg\":").append(num(ph, 1))
                sb.append(",\"calSnrDb\":").append(num(snr, 1))
                sb.append('}')
            }
            sb.append(']')

            sb.append(",\"remoteUrls\":[")
            for (i in s.remoteUrls.indices) {
                if (i > 0) sb.append(',')
                sb.append(esc(s.remoteUrls[i]))
            }
            sb.append(']')

            if (!compact) {
                sb.append(",\"specRefDb\":").append(floatArr(s.specRefDb, 1))
                sb.append(",\"specCombDb\":").append(floatArr(s.specCombDb, 1))
                sb.append(",\"patternDb\":").append(floatArr(s.patternDb, 1))
                sb.append(",\"rdfNorm\":").append(floatArr(s.rdfNorm, 2))
                sb.append(",\"elPatternDb\":").append(floatArr(s.elPatternDb, 1))
                sb.append(",\"elRdfNorm\":").append(floatArr(s.elRdfNorm, 2))
            }
            sb.append('}')
            return sb.toString()
        }

        fun eventsToJson(events: List<Pair<Long, String>>): String {
            val sb = StringBuilder(events.size * 64 + 16)
            sb.append("{\"events\":[")
            for (i in events.indices) {
                if (i > 0) sb.append(',')
                val (ts, msg) = events[i]
                sb.append("{\"tsMs\":").append(ts).append(",\"text\":").append(esc(msg)).append('}')
            }
            sb.append("]}")
            return sb.toString()
        }
    }

    private val running = AtomicBoolean(false)
    private var serverSocket: ServerSocket? = null
    private var acceptThread: Thread? = null
    private val pool = Executors.newCachedThreadPool { r ->
        Thread(r, "HiramRemoteClient").apply { isDaemon = true }
    }

    @Volatile var isRunning: Boolean = false
        private set

    fun getLocalUrls(): List<String> = if (isRunning) enumerateLocalUrls(port) else emptyList()

    fun getEndpoints(): List<RemoteEndpoint> = if (isRunning) enumerateEndpoints(port) else emptyList()

    @Synchronized
    fun start(): Boolean {
        if (running.get()) return true
        return try {
            val ss = ServerSocket(port)
            ss.reuseAddress = true
            serverSocket = ss
            running.set(true)
            isRunning = true
            acceptThread = Thread({
                engine.recordEvent("Remote Control Head listening on port $port")
                while (running.get()) {
                    try {
                        val sock = ss.accept()
                        pool.execute { handleClient(sock) }
                    } catch (_: Exception) {
                        if (!running.get()) break
                    }
                }
            }, "HiramRemoteAccept").apply {
                isDaemon = true
                start()
            }
            true
        } catch (e: Exception) {
            Log.w("HiramPhased", "Remote server failed to bind port $port: ${e.message}")
            running.set(false)
            isRunning = false
            false
        }
    }

    @Synchronized
    fun stop() {
        running.set(false)
        isRunning = false
        try { serverSocket?.close() } catch (_: Exception) {}
        serverSocket = null
        acceptThread = null
    }

    private fun handleClient(sock: Socket) {
        try {
            sock.soTimeout = 10_000
            val inp = BufferedInputStream(sock.getInputStream())
            val out = sock.getOutputStream()

            val reqLine = readLineAscii(inp) ?: return
            val parts = reqLine.split(' ')
            if (parts.size < 2) {
                sendText(out, 400, "Bad Request", "text/plain; charset=utf-8", "Bad Request")
                return
            }
            val method = parts[0].uppercase(Locale.US)
            val fullTarget = parts[1]
            val qIdx = fullTarget.indexOf('?')
            val path = if (qIdx >= 0) fullTarget.substring(0, qIdx) else fullTarget
            val query = if (qIdx >= 0) fullTarget.substring(qIdx + 1) else ""

            val maxBody = if (method == "POST" && path == "/api/firmware") 4 * 1024 * 1024 else 65536
            var contentLength = 0
            while (true) {
                val hdr = readLineAscii(inp) ?: break
                if (hdr.isEmpty()) break
                val colon = hdr.indexOf(':')
                if (colon > 0) {
                    val k = hdr.substring(0, colon).trim().lowercase(Locale.US)
                    val v = hdr.substring(colon + 1).trim()
                    if (k == "content-length") {
                        contentLength = v.toIntOrNull()?.coerceIn(0, maxBody) ?: 0
                    }
                }
            }

            val bodyBytes = if (contentLength > 0) {
                val buf = ByteArray(contentLength)
                var got = 0
                while (got < contentLength) {
                    val n = inp.read(buf, got, contentLength - got)
                    if (n <= 0) break
                    got += n
                }
                buf.copyOf(got)
            } else {
                ByteArray(0)
            }

            when {
                method == "GET" && (path == "/" || path == "/index.html") -> {
                    val html = readAssetBytes("remote/index.html")
                    if (html != null) {
                        sendBytes(
                            out, 200, "OK", "text/html; charset=utf-8", html,
                            extraHeaders = listOf(
                                "Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
                            )
                        )
                    } else {
                        sendText(out, 404, "Not Found", "text/plain; charset=utf-8", "Web UI asset missing")
                    }
                }
                method == "GET" && path == "/app.css" -> {
                    val css = readAssetBytes("remote/app.css")
                    if (css != null) sendBytes(out, 200, "OK", "text/css; charset=utf-8", css)
                    else sendText(out, 404, "Not Found", "text/plain; charset=utf-8", "Not Found")
                }
                method == "GET" && path == "/app.js" -> {
                    val js = readAssetBytes("remote/app.js")
                    if (js != null) sendBytes(out, 200, "OK", "application/javascript; charset=utf-8", js)
                    else sendText(out, 404, "Not Found", "text/plain; charset=utf-8", "Not Found")
                }
                method == "GET" && path == "/api/state" -> {
                    val compact = query.contains("compact=1")
                    val json = snapshotToJson(engine.snapshot, compact = compact)
                    sendText(out, 200, "OK", "application/json; charset=utf-8", json)
                }
                method == "GET" && path == "/api/events" -> {
                    val json = eventsToJson(engine.getEventsSnapshot())
                    sendText(out, 200, "OK", "application/json; charset=utf-8", json)
                }
                method == "GET" && path == "/api/stream" -> {
                    serveSse(sock, out)
                }
                method == "POST" && path == "/api/cmd" -> {
                    val bodyStr = String(bodyBytes, StandardCharsets.UTF_8)
                    val resp = handleCommand(bodyStr)
                    sendText(out, 200, "OK", "application/json; charset=utf-8", resp)
                }
                method == "POST" && path == "/api/firmware" -> {
                    val (code, status, resp) = handleFirmwareUpload(bodyBytes)
                    sendText(out, code, status, "application/json; charset=utf-8", resp)
                }
                else -> {
                    sendText(out, 404, "Not Found", "application/json; charset=utf-8", "{\"ok\":false,\"error\":\"not found\"}")
                }
            }
        } catch (_: Exception) {
            // Client disconnected or timed out
        } finally {
            try { sock.close() } catch (_: Exception) {}
        }
    }

    private fun writeChunk(out: OutputStream, text: String) {
        val bytes = text.toByteArray(StandardCharsets.UTF_8)
        val prefix = "${Integer.toHexString(bytes.size)}\r\n".toByteArray(StandardCharsets.US_ASCII)
        out.write(prefix)
        out.write(bytes)
        out.write("\r\n".toByteArray(StandardCharsets.US_ASCII))
        out.flush()
    }

    private fun serveSse(sock: Socket, out: OutputStream) {
        sock.soTimeout = 0
        try { sock.tcpNoDelay = true } catch (_: Exception) {}
        val hdr = buildString {
            append("HTTP/1.1 200 OK\r\n")
            append("Content-Type: text/event-stream; charset=utf-8\r\n")
            append("Transfer-Encoding: chunked\r\n")
            append("Cache-Control: no-cache, no-store\r\n")
            append("Connection: keep-alive\r\n")
            append("X-Accel-Buffering: no\r\n")
            append("X-Content-Type-Options: nosniff\r\n")
            append("X-Frame-Options: DENY\r\n")
            append("Cross-Origin-Resource-Policy: same-origin\r\n")
            append("\r\n")
        }
        out.write(hdr.toByteArray(StandardCharsets.US_ASCII))
        out.flush()
        writeChunk(out, ": connected\n\n")

        while (running.get() && !sock.isClosed) {
            val payload = "event: state\ndata: ${snapshotToJson(engine.snapshot, compact = false)}\n\n"
            writeChunk(out, payload)
            Thread.sleep(250)
        }
    }

    private fun handleFirmwareUpload(raw: ByteArray): Triple<Int, String, String> {
        if (raw.isEmpty()) {
            return Triple(400, "Bad Request", "{\"ok\":false,\"error\":\"empty .ffw body\"}")
        }
        return try {
            val pkg = FfwPackage.parseAndValidate(raw, "uploaded.ffw")
            val dir = File(context.filesDir, "firmware").apply { mkdirs() }
            File(dir, "uploaded.ffw").writeBytes(raw)
            engine.recordEvent("Firmware uploaded: ${pkg.summaryLine}")
            onFirmwareUploaded(pkg)
            Triple(
                200,
                "OK",
                "{\"ok\":true,\"version\":${esc(pkg.version)},\"build\":${esc(pkg.build)},\"kind\":${esc(pkg.kind)},\"blocks\":${pkg.mcuBlocks},\"parts\":${pkg.spiParts.size},\"summary\":${esc(pkg.summaryLine)}}",
            )
        } catch (e: FfwPackage.Companion.ValidationException) {
            Triple(400, "Bad Request", "{\"ok\":false,\"error\":${esc(e.message ?: "invalid .ffw")}}")
        } catch (e: Exception) {
            Triple(500, "Internal Server Error", "{\"ok\":false,\"error\":${esc(e.message ?: "upload error")}}")
        }
    }

    private fun handleCommand(bodyStr: String): String {
        val obj = try {
            JSONObject(bodyStr)
        } catch (e: Exception) {
            return "{\"ok\":false,\"error\":${esc("invalid JSON: ${e.message}")}}"
        }
        val cmd = obj.optString("cmd", "").trim().lowercase(Locale.US)
        if (cmd.isEmpty()) return "{\"ok\":false,\"error\":\"missing cmd\"}"

        var msg = "ok"
        when (cmd) {
            "tune" -> {
                val hz = when {
                    obj.has("freq_hz") -> obj.optInt("freq_hz", engine.freqHz)
                    obj.has("freq_khz") -> round(obj.optDouble("freq_khz", engine.freqHz / 1000.0) * 1000.0).toInt()
                    else -> return "{\"ok\":false,\"error\":\"need freq_hz or freq_khz\"}"
                }
                engine.setFrequency(hz)
                msg = "tuned ${hz / 1000.0} kHz"
                engine.recordEvent("Remote: $msg")
            }
            "step_khz" -> {
                val delta = obj.optInt("delta", 0)
                engine.setFrequency(engine.freqHz + delta * 1000)
                msg = "stepped ${if (delta >= 0) "+$delta" else "$delta"} kHz -> ${engine.freqHz / 1000.0} kHz"
                engine.recordEvent("Remote: $msg")
            }
            "rate" -> {
                val r = obj.optInt("rate_hz", 250)
                engine.setSampleRate(r)
                msg = "rate ${engine.rateHz} sps"
                engine.recordEvent("Remote: $msg")
            }
            "agc" -> {
                val lvl = obj.optInt("level", 10)
                engine.setAgc(lvl)
                msg = "RF attenuation ${engine.agcLevel}/10"
                engine.recordEvent("Remote: $msg")
            }
            "mode" -> {
                val name = obj.optString("mode", "")
                val m = CombineMode.values().firstOrNull { it.name.equals(name, ignoreCase = true) }
                    ?: return "{\"ok\":false,\"error\":\"unknown mode\"}"
                engine.updateDsp { mode = m }
                msg = "mode ${m.label}"
                engine.recordEvent("Remote: $msg")
            }
            "polar_mode" -> {
                val name = obj.optString("mode", "")
                val pm = PolarMode.values().firstOrNull { it.name.equals(name, ignoreCase = true) }
                    ?: return "{\"ok\":false,\"error\":\"unknown polar_mode\"}"
                engine.updateDsp { polarMode = pm }
                msg = "polarMode ${pm.name}"
            }
            "steer" -> {
                val az = obj.optDouble("az_deg", Double.NaN)
                val el = obj.optDouble("el_deg", Double.NaN)
                engine.updateDsp {
                    if (!az.isNaN()) steerAzDeg = ((az % 360.0) + 360.0) % 360.0
                    if (!el.isNaN()) steerElDeg = el.coerceIn(0.0, 90.0)
                }
                msg = "steer az=${"%.0f".format(Locale.US, engine.dsp.steerAzDeg)} el=${"%.0f".format(Locale.US, engine.dsp.steerElDeg)}"
            }
            "null_dir" -> {
                val az = obj.optDouble("az_deg", Double.NaN)
                val el = obj.optDouble("el_deg", Double.NaN)
                engine.updateDsp {
                    if (!az.isNaN()) nullAzDeg = ((az % 360.0) + 360.0) % 360.0
                    if (!el.isNaN()) nullElDeg = el.coerceIn(0.0, 90.0)
                }
                msg = "null az=${"%.0f".format(Locale.US, engine.dsp.nullAzDeg)}"
            }
            "cw_offset" -> {
                val hz = obj.optDouble("hz", 35.0)
                val half = engine.rateHz * 0.48
                engine.updateDsp { cwOffsetHz = hz.coerceIn(-half, half) }
                msg = "cwOffset ${"%.1f".format(Locale.US, engine.dsp.cwOffsetHz)} Hz"
            }
            "cw_pitch" -> {
                val hz = obj.optDouble("hz", 700.0).coerceIn(300.0, 1200.0)
                engine.updateDsp { cwPitchHz = hz }
                msg = "cwPitch ${"%.0f".format(Locale.US, engine.dsp.cwPitchHz)} Hz"
            }
            "mrc_target" -> {
                val name = obj.optString("target", "")
                val mt = MrcTarget.values().firstOrNull { it.name.equals(name, ignoreCase = true) }
                    ?: return "{\"ok\":false,\"error\":\"unknown mrc_target (Cursor|Azimuth)\"}"
                engine.updateDsp { mrcTarget = mt }
                msg = "mrcTarget ${mt.label}"
                engine.recordEvent("Remote: $msg")
            }
            "manual" -> {
                val ph = obj.optDouble("phase_deg", Double.NaN)
                val gd = obj.optDouble("gain_db", Double.NaN)
                engine.updateDsp {
                    if (!ph.isNaN()) manualPhaseDeg = ph.coerceIn(-180.0, 180.0)
                    if (!gd.isNaN()) manualGainDb = gd.coerceIn(-20.0, 20.0)
                }
                msg = "manual phase=${"%.0f".format(Locale.US, engine.dsp.manualPhaseDeg)}° gain=${"%.1f".format(Locale.US, engine.dsp.manualGainDb)} dB"
            }
            "node_z" -> {
                val idx = obj.optInt("index", -1)
                if (idx !in 0..7) return "{\"ok\":false,\"error\":\"index must be 0..7\"}"
                val zVal = if (obj.isNull("z_m") || !obj.has("z_m")) null else obj.optDouble("z_m", Double.NaN).takeIf { !it.isNaN() }
                engine.setNodeZOverride(idx, zVal)
                msg = if (zVal == null) "R${idx + 1} Z -> GPS" else "R${idx + 1} Z -> ${"%.1f".format(Locale.US, zVal)} m"
                engine.recordEvent("Remote: $msg")
            }
            "tcp_connect" -> {
                val arr = obj.optJSONArray("specs")
                val specs = ArrayList<String>()
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        arr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let { specs.add(it) }
                    }
                } else {
                    val raw = obj.optString("spec", "").trim()
                    if (raw.isNotEmpty()) specs.addAll(raw.split(Regex("[\\s,]+")).filter { it.isNotEmpty() })
                }
                if (specs.isEmpty()) return "{\"ok\":false,\"error\":\"missing specs\"}"
                onTcpConnect(specs)
                msg = "connecting ${specs.size} TCP node(s)"
                engine.recordEvent("Remote: $msg")
            }
            "ref_track" -> {
                val on = obj.optBoolean("enabled", true)
                engine.updateDsp { refTrack = on }
                msg = "refTrack=$on"
                engine.recordEvent("Remote: $msg")
            }
            "ref_offset" -> {
                val hz = obj.optDouble("hz", -60.0)
                val half = engine.rateHz * 0.44
                engine.updateDsp {
                    refOffsetHz = hz.coerceIn(-half, half)
                    resetRefHistory()
                }
                msg = "refOffset ${"%.1f".format(Locale.US, engine.dsp.refOffsetHz)} Hz"
                engine.recordEvent("Remote: $msg")
            }
            "beacon" -> {
                if (obj.has("enabled")) {
                    val on = obj.optBoolean("enabled", false)
                    engine.beacon.enabled = on
                    if (on) engine.updateDsp { refTrack = true }
                }
                if (obj.has("vga_db")) {
                    engine.beacon.vgaDb = obj.optInt("vga_db", 8).coerceIn(0, 47)
                }
                if (obj.has("trim_hz")) {
                    val t = obj.optLong("trim_hz", 0L)
                    engine.beacon.txTrimHz = t
                    val ppm = t.toDouble() * 1e6 / engine.freqHz.toDouble()
                    engine.beaconPpm = ppm
                    engine.onBeaconPpmSaved?.invoke(ppm)
                }
                engine.syncBeacon()
                msg = "beacon enabled=${engine.beacon.enabled} vga=${engine.beacon.vgaDb}dB trim=${engine.beacon.txTrimHz}Hz"
                engine.recordEvent("Remote: $msg")
            }
            "auto_find" -> {
                engine.startBeaconAutoFind()
                msg = "auto-find beacon started"
                engine.recordEvent("Remote: $msg")
            }
            "center_beacon" -> {
                val df = engine.snapshot.calDfHz0
                val adj = round(df).toLong()
                engine.beacon.txTrimHz -= adj
                val ppm = engine.beacon.txTrimHz.toDouble() * 1e6 / engine.freqHz.toDouble()
                engine.beaconPpm = ppm
                engine.onBeaconPpmSaved?.invoke(ppm)
                engine.syncBeacon()
                engine.updateDsp { resetRefHistory() }
                msg = "centered beacon (${"%+d".format(-adj)} Hz -> trim=${engine.beacon.txTrimHz} Hz)"
                engine.recordEvent("Remote: $msg")
            }
            "reset_beacon_trim" -> {
                engine.beacon.txTrimHz = 0L
                engine.beaconPpm = 0.0
                engine.onBeaconPpmSaved?.invoke(0.0)
                engine.syncBeacon()
                msg = "beacon trim reset"
                engine.recordEvent("Remote: $msg")
            }
            "cal_center" -> {
                engine.calibrateCenter()
                msg = "calibrated phase at center"
                engine.recordEvent("Remote: $msg")
            }
            "clear_cal" -> {
                engine.clearCal()
                msg = "cleared static cal"
                engine.recordEvent("Remote: $msg")
            }
            "layout" -> {
                if (obj.has("layout")) {
                    val lName = obj.optString("layout", "")
                    ArrayLayout.values().firstOrNull { it.name.equals(lName, ignoreCase = true) }?.let { lay ->
                        engine.updateDsp { layout = lay }
                    }
                }
                if (obj.has("spacing_m")) {
                    val sp = obj.optDouble("spacing_m", 14.0).coerceIn(1.0, 60.0)
                    engine.updateDsp { spacingM = sp }
                }
                if (obj.has("mode_3d")) {
                    val m3 = obj.optBoolean("mode_3d", false)
                    engine.updateDsp { mode3d = m3 }
                }
                msg = "layout=${engine.dsp.layout.name} spacing=${engine.dsp.spacingM}m 3d=${engine.dsp.mode3d}"
                engine.recordEvent("Remote: $msg")
            }
            "noise_sense" -> {
                val idx = obj.optInt("index", -1)
                if (idx !in 1..7) return "{\"ok\":false,\"error\":\"index must be 1..7\"}"
                engine.toggleNoiseSense(idx)
                msg = "toggled noise-sense on R${idx + 1}"
                engine.recordEvent("Remote: $msg")
            }
            "audio" -> {
                val muted = obj.optBoolean("muted", true)
                engine.audio.muted = muted
                engine.updateDsp {}
                msg = if (muted) "audio muted" else "audio unmuted"
            }
            "ble_scan" -> {
                onBleScan()
                msg = "BLE scan started"
                engine.recordEvent("Remote: $msg")
            }
            "ble_connect_all" -> {
                onBleConnectAll()
                msg = "BLE connect triggered"
                engine.recordEvent("Remote: $msg")
            }
            "ble_disconnect" -> {
                onBleDisconnect()
                msg = "BLE disconnect + forget triggered"
                engine.recordEvent("Remote: $msg")
            }
            "sim" -> {
                val n = obj.optInt("n", 5).coerceIn(2, 8)
                engine.setSimMode(n)
                msg = "simulator $n radios"
                engine.recordEvent("Remote: $msg")
            }
            else -> return "{\"ok\":false,\"error\":${esc("unknown cmd: $cmd")}}"
        }

        onRemoteStateChanged()
        return "{\"ok\":true,\"message\":${esc(msg)}}"
    }

    private fun readAssetBytes(assetPath: String): ByteArray? = try {
        context.assets.open(assetPath).use { it.readBytes() }
    } catch (_: Exception) {
        null
    }

    private fun readLineAscii(inp: BufferedInputStream): String? {
        val baos = ByteArrayOutputStream(128)
        while (true) {
            val b = inp.read()
            if (b == -1) return if (baos.size() == 0) null else baos.toString("US-ASCII")
            if (b == '\n'.code) break
            if (b != '\r'.code) baos.write(b)
            if (baos.size() > 8192) break
        }
        return baos.toString("US-ASCII")
    }

    private fun sendText(out: OutputStream, code: Int, reason: String, contentType: String, body: String) {
        sendBytes(out, code, reason, contentType, body.toByteArray(StandardCharsets.UTF_8))
    }

    private fun sendBytes(
        out: OutputStream,
        code: Int,
        reason: String,
        contentType: String,
        body: ByteArray,
        extraHeaders: List<String> = emptyList(),
    ) {
        val hdr = buildString {
            append("HTTP/1.1 ").append(code).append(' ').append(reason).append("\r\n")
            append("Content-Type: ").append(contentType).append("\r\n")
            append("Content-Length: ").append(body.size).append("\r\n")
            append("Cache-Control: no-cache, no-store\r\n")
            append("Connection: close\r\n")
            append("X-Content-Type-Options: nosniff\r\n")
            append("X-Frame-Options: DENY\r\n")
            append("Referrer-Policy: no-referrer\r\n")
            append("Cross-Origin-Resource-Policy: same-origin\r\n")
            append("Permissions-Policy: camera=(), geolocation=(), microphone=()\r\n")
            for (h in extraHeaders) append(h).append("\r\n")
            append("\r\n")
        }
        out.write(hdr.toByteArray(StandardCharsets.US_ASCII))
        out.write(body)
        out.flush()
    }
}
