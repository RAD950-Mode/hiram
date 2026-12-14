package org.hiram.phased.radio

import android.util.Base64
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URI
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/**
 * Lightweight, zero-dependency RFC 6455 WebSocket client (supports both `wss://` with TLS SNI
 * and `ws://`, text + binary frames, client masking, and ping/pong keepalive).
 */
class Rfc6455WebSocket(
    private val url: String,
    private val onOpen: () -> Unit,
    private val onText: (String) -> Unit,
    private val onBinary: (ByteArray) -> Unit,
    private val onClose: (String) -> Unit,
) {
    private val running = AtomicBoolean(false)
    private val writeLock = Any()
    @Volatile private var socket: Socket? = null
    @Volatile private var out: OutputStream? = null
    private var readerThread: Thread? = null
    private val rng = SecureRandom()

    fun connect() {
        if (!running.compareAndSet(false, true)) return
        readerThread = Thread({ runLoop() }, "hiram-ws").apply {
            isDaemon = true
            start()
        }
    }

    fun close() {
        if (!running.getAndSet(false)) return
        try { sendFrame(0x08, ByteArray(0)) } catch (_: Exception) {}
        try { socket?.close() } catch (_: Exception) {}
        socket = null
        out = null
    }

    fun sendText(text: String): Boolean = sendFrame(0x01, text.toByteArray(Charsets.UTF_8))

    fun sendBinary(data: ByteArray): Boolean = sendFrame(0x02, data)

    private fun sendFrame(opcode: Int, payload: ByteArray): Boolean {
        val os = out ?: return false
        val mask = ByteArray(4)
        rng.nextBytes(mask)
        val len = payload.size
        val hdr = ByteArrayOutputStream(14)
        hdr.write(0x80 or (opcode and 0x0F))
        when {
            len < 126 -> hdr.write(0x80 or len)
            len <= 0xFFFF -> {
                hdr.write(0x80 or 126)
                hdr.write((len ushr 8) and 0xFF)
                hdr.write(len and 0xFF)
            }
            else -> {
                hdr.write(0x80 or 127)
                for (shift in 56 downTo 0 step 8) {
                    hdr.write(((len.toLong() ushr shift) and 0xFFL).toInt())
                }
            }
        }
        hdr.write(mask)
        val masked = ByteArray(len)
        for (i in 0 until len) {
            masked[i] = (payload[i].toInt() xor mask[i and 3].toInt()).toByte()
        }
        return try {
            synchronized(writeLock) {
                os.write(hdr.toByteArray())
                os.write(masked)
                os.flush()
            }
            true
        } catch (_: Exception) {
            false
        }
    }

    private fun runLoop() {
        var reason = "Closed"
        try {
            val uri = URI(url)
            val isTls = uri.scheme.equals("wss", ignoreCase = true) || uri.scheme.equals("https", ignoreCase = true)
            val host = uri.host ?: throw IOException("Invalid WebSocket URL")
            val port = if (uri.port > 0) uri.port else if (isTls) 443 else 80
            val path = (uri.rawPath?.ifEmpty { "/" } ?: "/") + (uri.rawQuery?.let { "?$it" } ?: "")

            val sock: Socket = if (isTls) {
                val raw = Socket()
                raw.connect(InetSocketAddress(host, port), 10_000)
                val ssl = (SSLSocketFactory.getDefault() as SSLSocketFactory)
                    .createSocket(raw, host, port, true) as SSLSocket
                val params = ssl.sslParameters
                params.serverNames = listOf(SNIHostName(host))
                ssl.sslParameters = params
                ssl.startHandshake()
                ssl
            } else {
                Socket().apply { connect(InetSocketAddress(host, port), 10_000) }
            }
            sock.tcpNoDelay = true
            sock.soTimeout = 45_000
            socket = sock
            val bis = BufferedInputStream(sock.getInputStream(), 16_384)
            val os = sock.getOutputStream()
            out = os

            val keyBytes = ByteArray(16)
            rng.nextBytes(keyBytes)
            val wsKey = Base64.encodeToString(keyBytes, Base64.NO_WRAP)
            val hostHdr = if ((isTls && port == 443) || (!isTls && port == 80)) host else "$host:$port"
            val req = buildString {
                append("GET ").append(path).append(" HTTP/1.1\r\n")
                append("Host: ").append(hostHdr).append("\r\n")
                append("Upgrade: websocket\r\n")
                append("Connection: Upgrade\r\n")
                append("Sec-WebSocket-Key: ").append(wsKey).append("\r\n")
                append("Sec-WebSocket-Version: 13\r\n")
                append("User-Agent: HiramAndroid/1.0\r\n\r\n")
            }
            os.write(req.toByteArray(Charsets.US_ASCII))
            os.flush()

            val statusLine = readHttpLine(bis) ?: throw IOException("Empty WebSocket handshake response")
            if (!statusLine.contains(" 101 ")) {
                throw IOException("WebSocket upgrade failed: $statusLine")
            }
            var acceptHdr = ""
            while (true) {
                val h = readHttpLine(bis) ?: break
                if (h.isEmpty()) break
                val colon = h.indexOf(':')
                if (colon > 0 && h.substring(0, colon).trim().equals("Sec-WebSocket-Accept", ignoreCase = true)) {
                    acceptHdr = h.substring(colon + 1).trim()
                }
            }
            val expected = computeAccept(wsKey)
            if (acceptHdr.isNotEmpty() && acceptHdr != expected) {
                throw IOException("Invalid Sec-WebSocket-Accept")
            }

            onOpen()

            var fragOpcode = 0
            val fragBuf = ByteArrayOutputStream()
            while (running.get()) {
                val b0 = bis.read()
                if (b0 < 0) break
                val b1 = bis.read()
                if (b1 < 0) break
                val fin = (b0 and 0x80) != 0
                val op = b0 and 0x0F
                val masked = (b1 and 0x80) != 0
                var len = (b1 and 0x7F).toLong()
                if (len == 126L) {
                    val hi = readExactByte(bis)
                    val lo = readExactByte(bis)
                    len = ((hi shl 8) or lo).toLong()
                } else if (len == 127L) {
                    len = 0L
                    repeat(8) {
                        len = (len shl 8) or readExactByte(bis).toLong()
                    }
                }
                if (len < 0 || len > 4_000_000L) throw IOException("Frame too large: $len")
                val maskKey = if (masked) readExact(bis, 4) else null
                val body = readExact(bis, len.toInt())
                if (maskKey != null) {
                    for (i in body.indices) {
                        body[i] = (body[i].toInt() xor maskKey[i and 3].toInt()).toByte()
                    }
                }

                when (op) {
                    0x08 -> { // Close
                        reason = "Server closed connection"
                        break
                    }
                    0x09 -> { // Ping -> Pong
                        sendFrame(0x0A, body)
                    }
                    0x0A -> { // Pong
                    }
                    0x00 -> { // Continuation
                        fragBuf.write(body)
                        if (fin) {
                            dispatchMessage(fragOpcode, fragBuf.toByteArray())
                            fragBuf.reset()
                            fragOpcode = 0
                        }
                    }
                    0x01, 0x02 -> {
                        if (fin) {
                            dispatchMessage(op, body)
                        } else {
                            fragOpcode = op
                            fragBuf.reset()
                            fragBuf.write(body)
                        }
                    }
                }
            }
        } catch (e: Exception) {
            if (running.get()) {
                reason = e.message ?: e.javaClass.simpleName
            }
        } finally {
            running.set(false)
            try { socket?.close() } catch (_: Exception) {}
            socket = null
            out = null
            onClose(reason)
        }
    }

    private fun dispatchMessage(opcode: Int, body: ByteArray) {
        if (opcode == 0x01) {
            onText(String(body, Charsets.UTF_8))
        } else if (opcode == 0x02) {
            onBinary(body)
        }
    }

    companion object {
        fun computeAccept(wsKey: String): String {
            val sha1 = MessageDigest.getInstance("SHA-1")
                .digest((wsKey + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray(Charsets.US_ASCII))
            return java.util.Base64.getEncoder().encodeToString(sha1)
        }

        private fun readHttpLine(ins: InputStream): String? {
            val baos = ByteArrayOutputStream(128)
            var prev = -1
            while (true) {
                val b = ins.read()
                if (b < 0) return if (baos.size() == 0) null else baos.toString("ISO-8859-1")
                if (b == '\n'.code) {
                    val bytes = baos.toByteArray()
                    val end = if (bytes.isNotEmpty() && prev == '\r'.code) bytes.size - 1 else bytes.size
                    return String(bytes, 0, end, Charsets.ISO_8859_1)
                }
                baos.write(b)
                prev = b
            }
        }

        private fun readExactByte(ins: InputStream): Int {
            val b = ins.read()
            if (b < 0) throw EOFException("EOF in WebSocket frame")
            return b
        }

        private fun readExact(ins: InputStream, n: Int): ByteArray {
            val buf = ByteArray(n)
            var off = 0
            while (off < n) {
                val r = ins.read(buf, off, n - off)
                if (r < 0) throw EOFException("EOF in WebSocket body")
                off += r
            }
            return buf
        }
    }
}
