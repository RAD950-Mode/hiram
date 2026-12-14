package org.hiram.phased.radio

import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Internet Remote transport talking to `hiramfirmware.org/api/remote/<uuid>/(auth|client)`
 * using the exact same session UUID + 6-digit PIN relay protocol as the Web Remote.
 */
class InternetRemoteClient(
    private val onStateJson: (JSONObject) -> Unit,
    private val onAck: (Boolean, String) -> Unit,
    private val onWaterfallRow: (ByteArray, Int) -> Unit,
    private val onAudioFrame: (ByteArray) -> Unit,
    private val onConnectionChanged: (Boolean, String) -> Unit,
) {
    private val active = AtomicBoolean(false)
    @Volatile private var ws: Rfc6455WebSocket? = null
    @Volatile private var baseUrl: String = "https://hiramfirmware.org"
    @Volatile private var uuid: String = ""
    @Volatile private var pin: String = ""
    private var connectThread: Thread? = null

    fun connect(urlOrUuid: String, pinCode: String) {
        disconnect()
        val parsed = HiramStateParser.parseRemoteUrlAndUuid(urlOrUuid)
        if (parsed == null) {
            onConnectionChanged(false, "Invalid session URL or UUID")
            return
        }
        val cleanPin = pinCode.trim()
        if (cleanPin.length < 4) {
            onConnectionChanged(false, "Enter 6-digit session PIN")
            return
        }
        baseUrl = parsed.first.trimEnd('/')
        uuid = parsed.second
        pin = cleanPin
        active.set(true)

        connectThread = Thread({ authAndOpenSocket() }, "hiram-remote-auth").apply {
            isDaemon = true
            start()
        }
    }

    fun disconnect() {
        active.set(false)
        ws?.close()
        ws = null
        connectThread = null
    }

    fun sendCommand(cmd: JSONObject): Boolean {
        return ws?.sendText(cmd.toString()) ?: false
    }

    fun sendVoiceTxUlaw(ulawChunk: ByteArray): Boolean {
        val frame = ByteArray(1 + ulawChunk.size)
        frame[0] = 0x03
        System.arraycopy(ulawChunk, 0, frame, 1, ulawChunk.size)
        return ws?.sendBinary(frame) ?: false
    }

    private fun authAndOpenSocket() {
        var backoffMs = 1500L
        while (active.get()) {
            try {
                onConnectionChanged(false, "Authenticating with ${baseUrl.removePrefix("https://")}…")
                val token = postPinAuth(baseUrl, uuid, pin)
                if (!active.get()) return
                backoffMs = 1500L
                val wsScheme = if (baseUrl.startsWith("https://")) "wss://" else "ws://"
                val hostPart = baseUrl.removePrefix("https://").removePrefix("http://")
                val wsUrl = "$wsScheme$hostPart/api/remote/$uuid/client?token=${URLEncoder.encode(token, "UTF-8")}"

                val closedLatch = java.util.concurrent.CountDownLatch(1)
                var closeReason = "Disconnected"
                val sock = Rfc6455WebSocket(
                    url = wsUrl,
                    onOpen = {
                        onConnectionChanged(true, "Connected · $uuid")
                        ws?.sendText(JSONObject().put("cmd", "refresh").toString())
                    },
                    onText = { txt -> handleText(txt) },
                    onBinary = { bin -> handleBinary(bin) },
                    onClose = { reason ->
                        closeReason = reason
                        closedLatch.countDown()
                    },
                )
                ws = sock
                sock.connect()
                closedLatch.await()
                ws = null
                if (!active.get()) {
                    onConnectionChanged(false, "Disconnected")
                    return
                }
                onConnectionChanged(false, "$closeReason — reconnecting…")
            } catch (e: Exception) {
                if (!active.get()) return
                val msg = e.message ?: e.javaClass.simpleName
                onConnectionChanged(false, msg)
                // Stop retrying immediately on bad PIN / 401 / 404
                if (msg.contains("PIN", ignoreCase = true) || msg.contains("401") || msg.contains("403")) {
                    active.set(false)
                    return
                }
            }
            try {
                Thread.sleep(backoffMs)
            } catch (_: InterruptedException) {
                return
            }
            backoffMs = (backoffMs * 2).coerceAtMost(10_000L)
        }
    }

    private fun postPinAuth(base: String, sessionId: String, pinCode: String): String {
        val url = URL("$base/api/remote/$sessionId/auth")
        val conn = (url.openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = 10_000
            readTimeout = 10_000
            doOutput = true
            setRequestProperty("Content-Type", "application/json")
            setRequestProperty("User-Agent", "HiramAndroid/1.0")
        }
        try {
            val body = JSONObject().put("pin", pinCode).toString().toByteArray(Charsets.UTF_8)
            conn.outputStream.use { it.write(body) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val respText = stream?.bufferedReader()?.readText() ?: ""
            if (code !in 200..299) {
                val errMsg = try { JSONObject(respText).optString("error", "HTTP $code") } catch (_: Exception) { "HTTP $code" }
                throw IOException("Auth failed ($code): $errMsg")
            }
            val obj = JSONObject(respText)
            val token = obj.optString("token", "")
            if (token.isEmpty()) throw IOException("Server returned empty auth token")
            return token
        } finally {
            conn.disconnect()
        }
    }

    private fun handleText(txt: String) {
        try {
            val obj = JSONObject(txt)
            when (obj.optString("type", "")) {
                "state" -> onStateJson(obj)
                "ack" -> {
                    val ok = obj.optBoolean("ok", true)
                    val msg = obj.optString("message", obj.optString("error", ""))
                    if (msg.isNotEmpty()) onAck(ok, msg)
                }
                "station_offline" -> onConnectionChanged(true, "Relay linked · Waiting for station CLI…")
            }
        } catch (_: Exception) {
        }
    }

    private fun handleBinary(bin: ByteArray) {
        if (bin.isEmpty()) return
        when (bin[0].toInt() and 0xFF) {
            0x01 -> { // 384-bin waterfall row: [0x01, marker, 384 bytes]
                if (bin.size >= 386) {
                    val marker = bin[1].toInt() and 0xFF
                    onWaterfallRow(bin.copyOfRange(2, 386), marker)
                }
            }
            0x02 -> onAudioFrame(bin)
        }
    }
}
