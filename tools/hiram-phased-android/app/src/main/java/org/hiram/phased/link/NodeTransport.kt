package org.hiram.phased.link

import android.annotation.SuppressLint
import android.bluetooth.*
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.hardware.usb.UsbDevice
import android.os.Build
import org.hiram.phased.flash.SerialTransport
import org.hiram.phased.flash.UsbSerialChip
import org.hiram.phased.flash.UsbSerialPort
import java.io.InputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.security.SecureRandom
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

val UUID_FFE0: UUID = UUID.fromString("0000ffe0-0000-1000-8000-00805f9b34fb")
val UUID_FFE1: UUID = UUID.fromString("0000ffe1-0000-1000-8000-00805f9b34fb")
val UUID_FF31: UUID = UUID.fromString("0000ff31-0000-1000-8000-00805f9b34fb")
val UUID_CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")

data class ScannedBleRadio(
    val address: String,
    val name: String,
    val rssi: Int,
    val device: BluetoothDevice,
) {
    val quality: String get() = when {
        rssi >= -75 -> "GREAT"
        rssi >= -86 -> "OK"
        else -> "WEAK"
    }
}

/** Common interface for BLE and TCP Hiram RT-950 Pro nodes. */
interface RadioNodeLink {
    val label: String
    val radioId: String?
    val fwBuild: String?
    val address: String?
    val isReady: Boolean
    val statusText: String
    val rssiDbm: Int?
    val lastPacketMs: Long

    fun sendAtomicTuneStart(freqHz: Int, centerHz: Int, rateHz: Int, agc: Int = 10, mute: Boolean = true)
    fun sendStopStream()
    fun sendPushStatus(locked: Boolean, searching: Boolean, df01Hz: Int, snrDb: Int)
    fun sendGetPnt()
    fun ensureMaintained(nowMs: Long)
    fun drainPackets(): Pair<List<IqPacket>, NodeGpsFix?>
    fun close()
}

/**
 * Direct Android BluetoothGatt client for one RT-950 Pro BT513 node:
 * - Waits for GATT service discovery + CCCD 0x2902 notify ACK on FFE1
 * - Upgrades UART from 9600 -> 115,200 baud via LINK-15.1 FF31 unlock
 * - Caches last `0x67 [2]` atomic_tune_start frame & replays on reconnect
 */
@SuppressLint("MissingPermission")
class BleRadioNode(
    private val context: Context,
    private val device: BluetoothDevice,
    initialRssi: Int,
    private val serialExec: java.util.concurrent.ExecutorService,
) : RadioNodeLink {

    override val label: String = "ble:${device.address.takeLast(8)}"
    @Volatile override var radioId: String? = null
        private set
    @Volatile override var fwBuild: String? = null
        private set
    override val address: String = device.address
    @Volatile override var isReady: Boolean = false
        private set
    @Volatile override var statusText: String = "Idle"
        private set
    @Volatile override var rssiDbm: Int? = initialRssi
        private set
    @Volatile override var lastPacketMs: Long = 0L
        private set

    private var gatt: BluetoothGatt? = null
    private var ffe1: BluetoothGattCharacteristic? = null
    private var ff31: BluetoothGattCharacteristic? = null
    @Volatile private var fastBaud = false
    @Volatile private var closed = false
    @Volatile private var cachedTuneWire: ByteArray? = null
    private val reconnecting = AtomicBoolean(false)
    @Volatile private var nextRetryMs: Long = 0L
    @Volatile private var retryBackoffMs: Long = 2000L
    @Volatile private var lastRetuneKickMs: Long = 0L
    @Volatile private var readySinceMs: Long = 0L

    private val seqGen = AtomicInteger(1)
    private val acc = FrameAccumulator()
    private val iqQueue = ConcurrentLinkedQueue<IqPacket>()
    @Volatile private var latestGps: NodeGpsFix? = null

    private val handshakeLock = Any()
    private var handshakeRx = ByteArray(0)
    @Volatile private var pendingReplyType: Byte = 0
    @Volatile private var pendingReplySeq: Int = -1
    @Volatile private var pendingReplyResult: Pair<Int, ByteArray>? = null
    @Volatile private var replyLatch: CountDownLatch? = null
    @Volatile private var cccdLatch: CountDownLatch? = null
    @Volatile private var ff31Latch: CountDownLatch? = null
    @Volatile private var connectLatch: CountDownLatch? = null
    @Volatile private var servicesLatch: CountDownLatch? = null

    private val writeLock = Any()
    private val rng = SecureRandom()

    private fun nextSeq(): Int {
        val v = seqGen.getAndIncrement() and 0xFF
        return if (v == 0) 1 else v
    }

    /** Connect and run the full 9600 -> 115200 LINK-15.1 unlock handshake (call on serialized BLE executor!). */
    fun connectBlocking(isReconnect: Boolean = false): Boolean {
        if (closed) return false
        isReady = false
        fastBaud = false
        statusText = if (isReconnect) "Reconnecting..." else "Connecting..."
        disconnectGattOnly()

        connectLatch = CountDownLatch(1)
        servicesLatch = CountDownLatch(1)
        cccdLatch = CountDownLatch(1)

        gatt = device.connectGatt(context, false, gattCallback, BluetoothDevice.TRANSPORT_LE)
        if (connectLatch?.await(12, TimeUnit.SECONDS) != true || gatt == null) {
            statusText = "Connect timeout"
            disconnectGattOnly()
            return false
        }
        if (servicesLatch?.await(10, TimeUnit.SECONDS) != true || ffe1 == null) {
            statusText = "GATT discovery failed"
            disconnectGattOnly()
            return false
        }
        if (cccdLatch?.await(6, TimeUnit.SECONDS) != true) {
            statusText = "CCCD notify failed"
            disconnectGattOnly()
            return false
        }
        Thread.sleep(300)

        // HELLO @ 9600 (2 tries)
        var helloOk = false
        for (attempt in 1..2) {
            val res = askHandshakeFrame(HiramProtocol.FRAME_HELLO, HiramProtocol.HELLO_PAYLOAD, 4500)
            if (res != null && res.first == 0) {
                helloOk = true
                break
            }
            if (attempt == 1) Thread.sleep(350)
        }
        if (!helloOk) {
            statusText = "HELLO@9600 failed"
            disconnectGattOnly()
            return false
        }

        // Upgrade to 115,200 baud (LINK-15.1)
        val baudPl = byteArrayOf(0x00, 0xC2.toByte(), 0x01, 0x00)
        val bs = askHandshakeFrame(HiramProtocol.FRAME_BAUD, baudPl, 4000)
        if (bs != null && bs.first == 0 && ff31 != null) {
            Thread.sleep(180)
            synchronized(handshakeLock) { handshakeRx = ByteArray(0) }
            val unlock = ByteArray(20)
            unlock[0] = 0x3F; unlock[1] = 0x3F; unlock[2] = 0x3F; unlock[3] = 0x3F; unlock[4] = 0x02
            val tail = ByteArray(15)
            rng.nextBytes(tail)
            System.arraycopy(tail, 0, unlock, 5, 15)

            ff31Latch = CountDownLatch(1)
            writeChar(ff31!!, unlock, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT)
            ff31Latch?.await(2, TimeUnit.SECONDS)

            val tEnd = System.currentTimeMillis() + 1500
            var unlocked = false
            while (System.currentTimeMillis() < tEnd) {
                synchronized(handshakeLock) {
                    if (handshakeRx.size >= 20 &&
                        handshakeRx[0] == 0x21.toByte() && handshakeRx[1] == 0x21.toByte() &&
                        handshakeRx[2] == 0x21.toByte() && handshakeRx[3] == 0x21.toByte()
                    ) {
                        unlocked = true
                    }
                }
                if (unlocked) break
                Thread.sleep(60)
            }
            if (unlocked) {
                fastBaud = true
                acc.clear()
                for (i in 0 until 3) {
                    val h2 = askHandshakeFrame(HiramProtocol.FRAME_HELLO, HiramProtocol.HELLO_PAYLOAD, 3000)
                    if (h2 != null && h2.first == 0) break
                    Thread.sleep(250)
                }
            }
        }

        // Query INFO (0x02) once for the radio's 5-char Crockford hardware ID (matches Phased screen & About)
        if (radioId == null) {
            val infoRes = askHandshakeFrame(HiramProtocol.FRAME_INFO, ByteArray(0), 2500)
            if (infoRes != null && infoRes.first == 0) {
                HiramProtocol.decodeShortRadioIdFromInfo(infoRes.second)?.let { radioId = it }
            }
        }
        // Query UI(4) (0x33 [4]) once for the exact running firmware git build ID (e.g. 8b154ff)
        if (fwBuild == null) {
            val uiRes = askHandshakeFrame(HiramProtocol.FRAME_UI, byteArrayOf(4), 2500)
            if (uiRes != null && uiRes.first == 0) {
                HiramProtocol.decodeFwBuildFromUiRadio(uiRes.second)?.let { fwBuild = it }
            }
        }

        // Re-assert CONNECTION_PRIORITY_HIGH after handshake in case BT513 sent a slow PPCP (100-200 ms) L2CAP update
        gatt?.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH)

        isReady = true
        readySinceMs = System.currentTimeMillis()
        retryBackoffMs = 2000L
        nextRetryMs = 0L
        statusText = if (fastBaud) "BLE @115200" else "BLE @9600"

        // Replay cached 0x67 [2] atomic tune/stream on reconnect!
        cachedTuneWire?.let { wire ->
            Thread.sleep(100)
            writeBleBytes(wire)
            lastRetuneKickMs = System.currentTimeMillis()
            statusText = if (fastBaud) "BLE @115200 (resumed)" else "BLE @9600 (resumed)"
        }
        return true
    }

    override fun ensureMaintained(nowMs: Long) {
        if (closed) return
        if (!isReady) {
            if (nowMs >= nextRetryMs && reconnecting.compareAndSet(false, true)) {
                statusText = "Reconnecting..."
                serialExec.submit {
                    try {
                        if (!closed && !isReady) {
                            val ok = connectBlocking(isReconnect = true)
                            if (!ok && !closed) {
                                nextRetryMs = System.currentTimeMillis() + retryBackoffMs
                                retryBackoffMs = (retryBackoffMs * 2).coerceAtMost(10_000L)
                                statusText = "Offline (retrying)"
                            }
                        }
                    } finally {
                        reconnecting.set(false)
                    }
                }
            }
            return
        }
        // Connected: check for stalled IQ stream (e.g. radio rebooted or user backed out of Phased screen)
        val wire = cachedTuneWire ?: return
        val refMs = if (lastPacketMs > 0L) lastPacketMs else readySinceMs
        val silenceMs = nowMs - refMs
        if (silenceMs > 14_000L && reconnecting.compareAndSet(false, true)) {
            statusText = "Stream lost — reconnecting..."
            isReady = false
            serialExec.submit {
                try {
                    if (!closed) {
                        val ok = connectBlocking(isReconnect = true)
                        if (!ok && !closed) {
                            nextRetryMs = System.currentTimeMillis() + retryBackoffMs
                            retryBackoffMs = (retryBackoffMs * 2).coerceAtMost(10_000L)
                        }
                    }
                } finally {
                    reconnecting.set(false)
                }
            }
        } else if (silenceMs > 4_500L && nowMs - lastRetuneKickMs > 4_500L) {
            lastRetuneKickMs = nowMs
            statusText = "Resuming stream..."
            serialExec.submit {
                if (!closed && isReady) writeBleBytes(wire)
            }
        }
    }

    private fun writeChar(ch: BluetoothGattCharacteristic, data: ByteArray, writeType: Int) {
        val g = gatt ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            g.writeCharacteristic(ch, data, writeType)
        } else {
            @Suppress("DEPRECATION")
            ch.writeType = writeType
            @Suppress("DEPRECATION")
            ch.value = data
            @Suppress("DEPRECATION")
            g.writeCharacteristic(ch)
        }
    }

    private fun writeBleBytes(data: ByteArray) {
        val ch = ffe1 ?: return
        val paceMs = if (fastBaud) 5L else 25L
        synchronized(writeLock) {
            var off = 0
            while (off < data.size && !closed) {
                val end = minOf(off + 20, data.size)
                val chunk = data.copyOfRange(off, end)
                writeChar(ch, chunk, BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE)
                off = end
                Thread.sleep(paceMs)
            }
        }
    }

    private fun askHandshakeFrame(ty: Byte, payload: ByteArray, timeoutMs: Long): Pair<Int, ByteArray>? {
        val seq = nextSeq()
        val wire = HiramProtocol.buildWireFrame(ty, seq, payload)
        pendingReplyType = (ty.toInt() or 0x80).toByte()
        pendingReplySeq = seq
        pendingReplyResult = null
        val latch = CountDownLatch(1)
        replyLatch = latch
        writeBleBytes(wire)
        latch.await(timeoutMs, TimeUnit.MILLISECONDS)
        replyLatch = null
        return pendingReplyResult
    }

    private val gattCallback = object : BluetoothGattCallback() {
        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                g.requestConnectionPriority(BluetoothGatt.CONNECTION_PRIORITY_HIGH)
                connectLatch?.countDown()
                g.discoverServices()
            } else if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                isReady = false
                fastBaud = false
                connectLatch?.countDown()
                servicesLatch?.countDown()
                cccdLatch?.countDown()
                if (!closed) {
                    statusText = "Dropped — retrying..."
                    nextRetryMs = System.currentTimeMillis() + 1500L
                }
            }
        }

        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) {
            if (status == BluetoothGatt.GATT_SUCCESS) {
                for (svc in g.services) {
                    for (ch in svc.characteristics) {
                        if (ch.uuid == UUID_FFE1) ffe1 = ch
                        if (ch.uuid == UUID_FF31) ff31 = ch
                    }
                }
                val ch = ffe1
                if (ch != null) {
                    g.setCharacteristicNotification(ch, true)
                    val cccd = ch.getDescriptor(UUID_CCCD)
                    if (cccd != null) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            g.writeDescriptor(cccd, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
                        } else {
                            @Suppress("DEPRECATION")
                            cccd.value = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                            @Suppress("DEPRECATION")
                            g.writeDescriptor(cccd)
                        }
                    } else {
                        cccdLatch?.countDown()
                    }
                }
            }
            servicesLatch?.countDown()
        }

        override fun onDescriptorWrite(g: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
            if (descriptor.uuid == UUID_CCCD) {
                cccdLatch?.countDown()
            }
        }

        override fun onCharacteristicWrite(g: BluetoothGatt, characteristic: BluetoothGattCharacteristic, status: Int) {
            if (characteristic.uuid == UUID_FF31) {
                ff31Latch?.countDown()
            }
        }

        override fun onCharacteristicChanged(g: BluetoothGatt, ch: BluetoothGattCharacteristic, value: ByteArray) {
            handleNotifyBytes(value)
        }

        @Deprecated("Deprecated in API 33")
        override fun onCharacteristicChanged(g: BluetoothGatt, ch: BluetoothGattCharacteristic) {
            @Suppress("DEPRECATION")
            val value = ch.value ?: return
            handleNotifyBytes(value)
        }
    }

    private fun handleNotifyBytes(bytes: ByteArray) {
        if (!isReady) {
            synchronized(handshakeLock) {
                handshakeRx = handshakeRx + bytes
            }
        }
        acc.feed(bytes) { frame ->
            if (replyLatch != null && frame.msg == pendingReplyType && frame.seq == pendingReplySeq && frame.payload.isNotEmpty()) {
                val st = frame.payload[0].toInt() and 0xFF
                pendingReplyResult = st to frame.payload.copyOfRange(1, frame.payload.size)
                replyLatch?.countDown()
            } else if (frame.msg == HiramProtocol.FRAME_EVENT &&
                frame.payload.size >= 1 + HiramProtocol.PACKET_BYTES &&
                frame.payload[0] == HiramProtocol.FRAME_PHASED_IQ
            ) {
                HiramProtocol.decodeIqPacket(frame.payload, 1)?.let {
                    lastPacketMs = System.currentTimeMillis()
                    iqQueue.add(it)
                }
            } else if (frame.msg == (HiramProtocol.FRAME_PHASED_IQ.toInt() or 0x80).toByte() &&
                frame.payload.size >= 19 && frame.payload[0] == 0.toByte()
            ) {
                HiramProtocol.decodePhasedPntReply(frame.payload, 1)?.let { latestGps = it }
            }
        }
    }

    override fun sendAtomicTuneStart(freqHz: Int, centerHz: Int, rateHz: Int, agc: Int, mute: Boolean) {
        val wire = HiramProtocol.buildAtomicTuneStart(nextSeq(), freqHz, centerHz, rateHz, agc, mute)
        cachedTuneWire = wire
        if (isReady) serialExec.submit { writeBleBytes(wire) }
    }

    override fun sendStopStream() {
        cachedTuneWire = null
        val wire = HiramProtocol.buildStopStream(nextSeq())
        if (isReady) serialExec.submit { writeBleBytes(wire) }
    }

    override fun sendPushStatus(locked: Boolean, searching: Boolean, df01Hz: Int, snrDb: Int) {
        if (!isReady) return
        val wire = HiramProtocol.buildPushStatus(nextSeq(), locked, searching, df01Hz, snrDb)
        serialExec.submit { writeBleBytes(wire) }
    }

    override fun sendGetPnt() {
        if (!isReady) return
        val wire = HiramProtocol.buildGetPnt(nextSeq())
        serialExec.submit { writeBleBytes(wire) }
    }

    override fun drainPackets(): Pair<List<IqPacket>, NodeGpsFix?> {
        val out = ArrayList<IqPacket>()
        while (true) {
            val pkt = iqQueue.poll() ?: break
            out.add(pkt)
        }
        val gps = latestGps
        latestGps = null
        return out to gps
    }

    private fun disconnectGattOnly() {
        try {
            gatt?.disconnect()
            gatt?.close()
        } catch (_: Exception) {
        }
        gatt = null
        ffe1 = null
        ff31 = null
    }

    override fun close() {
        closed = true
        isReady = false
        cachedTuneWire = null
        disconnectGattOnly()
    }
}

/** TCP bridge node (`tcp:host:port`) — compatible with Wi-Fi HaLow UART-to-TCP bridges and `hiram_ble_bridge`. */
class TcpRadioNode(private val spec: String) : RadioNodeLink {
    override val label: String = spec
    @Volatile override var radioId: String? = null
        private set
    @Volatile override var fwBuild: String? = null
        private set
    override val address: String? = null
    @Volatile override var isReady: Boolean = false
        private set
    @Volatile override var statusText: String = "Connecting..."
        private set
    override val rssiDbm: Int? = null
    @Volatile override var lastPacketMs: Long = 0L
        private set
    @Volatile private var cachedTuneWire: ByteArray? = null
    private val reconnecting = AtomicBoolean(false)
    @Volatile private var nextRetryMs: Long = 0L

    private var socket: Socket? = null
    private var out: OutputStream? = null
    private val seqGen = AtomicInteger(1)
    private val acc = FrameAccumulator()
    private val iqQueue = ConcurrentLinkedQueue<IqPacket>()
    @Volatile private var latestGps: NodeGpsFix? = null
    private val closed = AtomicBoolean(false)
    private var readerThread: Thread? = null

    private fun nextSeq(): Int {
        val v = seqGen.getAndIncrement() and 0xFF
        return if (v == 0) 1 else v
    }

    fun connectBlocking(): Boolean {
        val raw = spec.removePrefix("tcp:").trim()
        val parts = raw.split(":")
        if (parts.size != 2) {
            statusText = "Bad tcp addr"
            return false
        }
        val host = parts[0]
        val port = parts[1].toIntOrNull() ?: return false
        return try {
            val s = Socket()
            s.tcpNoDelay = true
            s.connect(InetSocketAddress(host, port), 2500)
            s.soTimeout = 250
            socket = s
            out = s.getOutputStream()
            val inp: InputStream = s.getInputStream()
            isReady = true
            statusText = "TCP Connected"
            sendRaw(HiramProtocol.buildHelloFrame(nextSeq()))
            sendRaw(HiramProtocol.buildInfoFrame(nextSeq()))
            sendRaw(HiramProtocol.buildUiRadioFrame(nextSeq()))
            readerThread = Thread({
                val buf = ByteArray(2048)
                while (!closed.get()) {
                    try {
                        val n = inp.read(buf)
                        if (n < 0) break
                        if (n > 0) {
                            acc.feed(buf.copyOfRange(0, n)) { frame ->
                                if (frame.msg == HiramProtocol.FRAME_EVENT &&
                                    frame.payload.size >= 1 + HiramProtocol.PACKET_BYTES &&
                                    frame.payload[0] == HiramProtocol.FRAME_PHASED_IQ
                                ) {
                                    HiramProtocol.decodeIqPacket(frame.payload, 1)?.let {
                                        lastPacketMs = System.currentTimeMillis()
                                        iqQueue.add(it)
                                    }
                                } else if (frame.msg == (HiramProtocol.FRAME_PHASED_IQ.toInt() or 0x80).toByte() &&
                                    frame.payload.size >= 19 && frame.payload[0] == 0.toByte()
                                ) {
                                    HiramProtocol.decodePhasedPntReply(frame.payload, 1)?.let { latestGps = it }
                                } else if (frame.msg == (HiramProtocol.FRAME_INFO.toInt() or 0x80).toByte() &&
                                    frame.payload.size >= 15 && frame.payload[0] == 0.toByte()
                                ) {
                                    HiramProtocol.decodeShortRadioIdFromInfo(frame.payload, 1)?.let { radioId = it }
                                } else if (frame.msg == (HiramProtocol.FRAME_UI.toInt() or 0x80).toByte() &&
                                    frame.payload.size >= 13 && frame.payload[0] == 0.toByte()
                                ) {
                                    HiramProtocol.decodeFwBuildFromUiRadio(frame.payload, 1)?.let { fwBuild = it }
                                }
                            }
                        }
                    } catch (_: java.net.SocketTimeoutException) {
                    } catch (_: Exception) {
                        break
                    }
                }
                isReady = false
                if (!closed.get()) statusText = "TCP Disconnected"
            }, "TcpNode-$spec").apply { isDaemon = true; start() }
            true
        } catch (e: Exception) {
            statusText = "TCP err: ${e.message}"
            false
        }
    }

    @Synchronized
    private fun sendRaw(wire: ByteArray) {
        try {
            out?.write(wire)
            out?.flush()
        } catch (_: Exception) {
            isReady = false
        }
    }

    override fun sendAtomicTuneStart(freqHz: Int, centerHz: Int, rateHz: Int, agc: Int, mute: Boolean) {
        val wire = HiramProtocol.buildAtomicTuneStart(nextSeq(), freqHz, centerHz, rateHz, agc, mute)
        cachedTuneWire = wire
        if (isReady) sendRaw(wire)
    }

    override fun sendStopStream() {
        cachedTuneWire = null
        if (isReady) sendRaw(HiramProtocol.buildStopStream(nextSeq()))
    }

    override fun ensureMaintained(nowMs: Long) {
        if (closed.get() || isReady) return
        if (nowMs >= nextRetryMs && reconnecting.compareAndSet(false, true)) {
            statusText = "Reconnecting TCP..."
            Thread({
                try {
                    if (!closed.get() && !isReady) {
                        if (connectBlocking()) {
                            cachedTuneWire?.let { sendRaw(it) }
                        } else {
                            nextRetryMs = System.currentTimeMillis() + 4000L
                        }
                    }
                } finally {
                    reconnecting.set(false)
                }
            }, "TcpReconnect-$spec").apply { isDaemon = true; start() }
        }
    }

    override fun sendPushStatus(locked: Boolean, searching: Boolean, df01Hz: Int, snrDb: Int) {
        if (isReady) sendRaw(HiramProtocol.buildPushStatus(nextSeq(), locked, searching, df01Hz, snrDb))
    }

    override fun sendGetPnt() {
        if (isReady) sendRaw(HiramProtocol.buildGetPnt(nextSeq()))
    }

    override fun drainPackets(): Pair<List<IqPacket>, NodeGpsFix?> {
        val res = ArrayList<IqPacket>()
        while (true) {
            val pkt = iqQueue.poll() ?: break
            res.add(pkt)
        }
        val g = latestGps
        latestGps = null
        return res to g
    }

    override fun close() {
        closed.set(true)
        isReady = false
        try { socket?.close() } catch (_: Exception) {}
        socket = null
    }
}

/**
 * Direct Android USB-OTG serial client for one RT-950 Pro over a USB programming cable (or USB hub).
 * Reuses [UsbSerialPort] (CH340 / CP210x / FTDI / PL2303 / CDC-ACM @ 115200 8N1 with continuous
 * background bulk-IN reader) and streams full uncompressed 8-bit I/Q at up to 1000 sps.
 */
class UsbRadioNode(
    override val label: String,
    override val address: String?,
    private val openTransport: () -> SerialTransport,
) : RadioNodeLink {

    constructor(context: Context, device: UsbDevice, chip: UsbSerialChip) : this(
        label = "usb:${chip.displayName}#${device.deviceId}",
        address = device.deviceName,
        openTransport = { UsbSerialPort.open(context, device, 115_200) },
    )

    @Volatile override var radioId: String? = null
        private set
    @Volatile override var fwBuild: String? = null
        private set
    @Volatile override var isReady: Boolean = false
        private set
    @Volatile override var statusText: String = "Connecting USB..."
        private set
    override val rssiDbm: Int? = null
    @Volatile override var lastPacketMs: Long = 0L
        private set

    private var transport: SerialTransport? = null
    private val seqGen = AtomicInteger(1)
    private val acc = FrameAccumulator()
    private val iqQueue = ConcurrentLinkedQueue<IqPacket>()
    @Volatile private var latestGps: NodeGpsFix? = null
    @Volatile private var cachedTuneWire: ByteArray? = null
    private val reconnecting = AtomicBoolean(false)
    @Volatile private var nextRetryMs: Long = 0L
    @Volatile private var readySinceMs: Long = 0L
    @Volatile private var lastRetuneKickMs: Long = 0L
    private val closed = AtomicBoolean(false)
    private var readerThread: Thread? = null

    private fun nextSeq(): Int {
        val v = seqGen.getAndIncrement() and 0xFF
        return if (v == 0) 1 else v
    }

    private fun askSync(port: SerialTransport, msg: Byte, payload: ByteArray, timeoutMs: Long): Pair<Int, ByteArray>? {
        val seq = nextSeq()
        val wire = HiramProtocol.buildWireFrame(msg, seq, payload)
        port.write(wire, 1500)
        val want = (msg.toInt() or 0x80).toByte()
        var found: Pair<Int, ByteArray>? = null
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline && !closed.get() && found == null) {
            val chunk = port.readAvailable(30)
            if (chunk.isNotEmpty()) {
                acc.feed(chunk) { frame ->
                    if (frame.msg == want && frame.seq == seq && frame.payload.isNotEmpty()) {
                        val st = frame.payload[0].toInt() and 0xFF
                        found = st to frame.payload.copyOfRange(1, frame.payload.size)
                    }
                }
            }
        }
        return found
    }

    fun connectBlocking(): Boolean {
        if (closed.get()) return false
        isReady = false
        statusText = "Connecting USB..."
        try { transport?.close() } catch (_: Exception) {}
        transport = null
        acc.clear()

        val port = try {
            openTransport()
        } catch (e: Exception) {
            statusText = "USB open err: ${e.message}"
            return false
        }

        return try {
            port.resetInputBuffer()
            // Send Ctrl-C once to exit text console if active, then verify Ferrite Link HELLO @ 115200
            try { port.write(byteArrayOf(0x03), 300) } catch (_: Exception) {}
            Thread.sleep(30)
            port.resetInputBuffer()

            var helloOk = false
            for (attempt in 1..2) {
                val res = askSync(port, HiramProtocol.FRAME_HELLO, HiramProtocol.HELLO_PAYLOAD, 1200)
                if (res != null && res.first == 0) {
                    helloOk = true
                    break
                }
                if (attempt == 1) Thread.sleep(150)
            }
            if (!helloOk) {
                statusText = "No Ferrite HELLO on USB"
                try { port.close() } catch (_: Exception) {}
                return false
            }

            // Query 5-char Crockford hardware ID (INFO) and exact git build ID (UI 4)
            if (radioId == null) {
                val infoRes = askSync(port, HiramProtocol.FRAME_INFO, ByteArray(0), 1000)
                if (infoRes != null && infoRes.first == 0) {
                    HiramProtocol.decodeShortRadioIdFromInfo(infoRes.second)?.let { radioId = it }
                }
            }
            if (fwBuild == null) {
                val uiRes = askSync(port, HiramProtocol.FRAME_UI, byteArrayOf(4), 1000)
                if (uiRes != null && uiRes.first == 0) {
                    HiramProtocol.decodeFwBuildFromUiRadio(uiRes.second)?.let { fwBuild = it }
                }
            }

            transport = port
            isReady = true
            readySinceMs = System.currentTimeMillis()
            statusText = "USB @115200"

            readerThread = Thread({
                while (!closed.get() && transport === port) {
                    try {
                        val chunk = port.readAvailable(40)
                        if (chunk.isNotEmpty()) {
                            acc.feed(chunk) { frame ->
                                if (frame.msg == HiramProtocol.FRAME_EVENT &&
                                    frame.payload.size >= 1 + HiramProtocol.PACKET_BYTES &&
                                    frame.payload[0] == HiramProtocol.FRAME_PHASED_IQ
                                ) {
                                    HiramProtocol.decodeIqPacket(frame.payload, 1)?.let {
                                        lastPacketMs = System.currentTimeMillis()
                                        iqQueue.add(it)
                                    }
                                } else if (frame.msg == (HiramProtocol.FRAME_PHASED_IQ.toInt() or 0x80).toByte() &&
                                    frame.payload.size >= 19 && frame.payload[0] == 0.toByte()
                                ) {
                                    HiramProtocol.decodePhasedPntReply(frame.payload, 1)?.let { latestGps = it }
                                } else if (frame.msg == (HiramProtocol.FRAME_INFO.toInt() or 0x80).toByte() &&
                                    frame.payload.size >= 15 && frame.payload[0] == 0.toByte()
                                ) {
                                    HiramProtocol.decodeShortRadioIdFromInfo(frame.payload, 1)?.let { radioId = it }
                                } else if (frame.msg == (HiramProtocol.FRAME_UI.toInt() or 0x80).toByte() &&
                                    frame.payload.size >= 13 && frame.payload[0] == 0.toByte()
                                ) {
                                    HiramProtocol.decodeFwBuildFromUiRadio(frame.payload, 1)?.let { fwBuild = it }
                                }
                            }
                        }
                    } catch (_: Exception) {
                        break
                    }
                }
                if (transport === port) {
                    isReady = false
                    if (!closed.get()) statusText = "USB Disconnected"
                }
            }, "UsbNode-$label").apply { isDaemon = true; start() }

            true
        } catch (e: Exception) {
            statusText = "USB err: ${e.message}"
            try { port.close() } catch (_: Exception) {}
            false
        }
    }

    @Synchronized
    private fun sendRaw(wire: ByteArray) {
        val port = transport ?: return
        try {
            port.write(wire, 1500)
        } catch (_: Exception) {
            isReady = false
            if (!closed.get()) statusText = "USB write failed"
        }
    }

    override fun sendAtomicTuneStart(freqHz: Int, centerHz: Int, rateHz: Int, agc: Int, mute: Boolean) {
        // USB @ 115200 baud (11.5 KB/s) runs full uncompressed 8-bit I/Q cleanly up to 1000 sps!
        val wire = HiramProtocol.buildAtomicTuneStart(nextSeq(), freqHz, centerHz, rateHz, agc, mute, bfp4 = false)
        cachedTuneWire = wire
        if (isReady) sendRaw(wire)
    }

    override fun sendStopStream() {
        cachedTuneWire = null
        if (isReady) sendRaw(HiramProtocol.buildStopStream(nextSeq()))
    }

    override fun sendPushStatus(locked: Boolean, searching: Boolean, df01Hz: Int, snrDb: Int) {
        if (isReady) sendRaw(HiramProtocol.buildPushStatus(nextSeq(), locked, searching, df01Hz, snrDb))
    }

    override fun sendGetPnt() {
        if (isReady) sendRaw(HiramProtocol.buildGetPnt(nextSeq()))
    }

    override fun ensureMaintained(nowMs: Long) {
        if (closed.get()) return
        if (!isReady) {
            if (nowMs >= nextRetryMs && reconnecting.compareAndSet(false, true)) {
                statusText = "Reconnecting USB..."
                Thread({
                    try {
                        if (!closed.get() && !isReady) {
                            if (connectBlocking()) {
                                cachedTuneWire?.let { sendRaw(it) }
                            } else {
                                nextRetryMs = System.currentTimeMillis() + 3000L
                            }
                        }
                    } finally {
                        reconnecting.set(false)
                    }
                }, "UsbReconnect-$label").apply { isDaemon = true; start() }
            }
            return
        }
        val wire = cachedTuneWire ?: return
        val refMs = if (lastPacketMs > 0L) lastPacketMs else readySinceMs
        val silenceMs = nowMs - refMs
        if (silenceMs > 10_000L && reconnecting.compareAndSet(false, true)) {
            isReady = false
            statusText = "USB stalled — reconnecting..."
            Thread({
                try {
                    if (!closed.get()) {
                        if (connectBlocking()) {
                            cachedTuneWire?.let { sendRaw(it) }
                        } else {
                            nextRetryMs = System.currentTimeMillis() + 3000L
                        }
                    }
                } finally {
                    reconnecting.set(false)
                }
            }, "UsbRecover-$label").apply { isDaemon = true; start() }
        } else if (silenceMs > 4_000L && nowMs - lastRetuneKickMs > 4_000L) {
            lastRetuneKickMs = nowMs
            sendRaw(wire)
        }
    }

    override fun drainPackets(): Pair<List<IqPacket>, NodeGpsFix?> {
        val res = ArrayList<IqPacket>()
        while (true) {
            val pkt = iqQueue.poll() ?: break
            res.add(pkt)
        }
        val g = latestGps
        latestGps = null
        return res to g
    }

    override fun close() {
        closed.set(true)
        if (isReady) {
            try { sendRaw(HiramProtocol.buildStopStream(nextSeq())) } catch (_: Exception) {}
        }
        isReady = false
        val port = transport
        transport = null
        try { port?.close() } catch (_: Exception) {}
    }
}

/** Android BLE scanner for nearby Hiram RT-950 Pro radios (`walkie-talkie` / `0xFFE0`). */
@SuppressLint("MissingPermission")
class BleScannerHelper(private val context: Context) {
    private val found = ConcurrentHashMap<String, ScannedBleRadio>()
    private var scanning = false
    private var onUpdate: ((List<ScannedBleRadio>) -> Unit)? = null
    val serialBleExec = Executors.newSingleThreadExecutor { r ->
        Thread(r, "HiramBleSerial").apply { isDaemon = true }
    }

    private val callback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            val dev = result.device ?: return
            val name = dev.name ?: result.scanRecord?.deviceName ?: ""
            val uuids = result.scanRecord?.serviceUuids?.map { it.uuid } ?: emptyList()
            if (name.contains("walkie", ignoreCase = true) || uuids.contains(UUID_FFE0)) {
                val rssi = result.rssi
                val prev = found[dev.address]
                val bestRssi = if (prev != null) maxOf(prev.rssi, rssi) else rssi
                val bestName = name.ifEmpty { prev?.name ?: "RT-950 Pro" }
                found[dev.address] = ScannedBleRadio(dev.address, bestName, bestRssi, dev)
                onUpdate?.invoke(currentList())
            }
        }
    }

    fun currentList(): List<ScannedBleRadio> = found.values.sortedByDescending { it.rssi }

    fun startScan(onListChanged: (List<ScannedBleRadio>) -> Unit): Boolean {
        val mgr = context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager ?: return false
        val scanner = mgr.adapter?.bluetoothLeScanner ?: return false
        found.clear()
        onUpdate = onListChanged
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
            .build()
        scanner.startScan(null, settings, callback)
        scanning = true
        return true
    }

    fun stopScan() {
        if (!scanning) return
        val mgr = context.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager
        try {
            mgr?.adapter?.bluetoothLeScanner?.stopScan(callback)
        } catch (_: Exception) {
        }
        scanning = false
    }
}
