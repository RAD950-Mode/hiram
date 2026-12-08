package org.hiram.phased.beacon

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import android.os.Build
import android.util.Log
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Pure-Kotlin Android USB-C OTG driver for Great Scott Gadgets **HackRF One**
 * (`VID 0x1D50 / PID 0x6089`, zero root, zero NDK).
 *
 * Uses the exact `libhackrf` USB vendor control opcodes to emit a flea-power
 * unmodulated CW reference carrier (`-a 0` amp OFF, configurable TX VGA `0..47 dB`,
 * `2.0 MS/s`, constant IQ `[+127, 0]`) for coherent phased-array phase locking.
 */
class HackRfBeacon(private val context: Context) {

    companion object {
        const val ACTION_USB_PERMISSION = "org.hiram.phased.HACKRF_USB_PERMISSION"
        const val VID_HACKRF = 0x1D50
        const val PID_HACKRF_ONE = 0x6089

        private const val REQ_OUT = UsbConstants.USB_DIR_OUT or UsbConstants.USB_TYPE_VENDOR or 0x00 // 0x40
        private const val REQ_IN = UsbConstants.USB_DIR_IN or UsbConstants.USB_TYPE_VENDOR or 0x00   // 0xC0

        private const val VR_SET_TRANSCEIVER_MODE = 1
        private const val VR_SAMPLE_RATE_SET = 6
        private const val VR_BASEBAND_FILTER_BW = 7
        private const val VR_BOARD_ID_READ = 14
        private const val VR_SET_FREQ = 16
        private const val VR_AMP_ENABLE = 17
        private const val VR_SET_TXVGA_GAIN = 21

        private const val MODE_OFF = 0
        private const val MODE_TRANSMIT = 2
    }

    @Volatile var status: String = "HackRF: Not detected"
        private set
    @Volatile var enabled: Boolean = false
    @Volatile var vgaDb: Int = 8
    @Volatile var currentFreqHz: Long = 0L
        private set
    @Volatile var currentVgaDb: Int = -1
        private set
    @Volatile var txTrimHz: Long = 0L
    @Volatile var txMbps: Float = 0f
        private set
    @Volatile var isTransmitting: Boolean = false
        private set

    private val running = AtomicBoolean(false)
    private var txThread: Thread? = null
    private var usbConn: UsbDeviceConnection? = null
    private var usbIntf: UsbInterface? = null
    private var bulkOut: UsbEndpoint? = null

    fun findDevice(): UsbDevice? {
        val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return null
        return mgr.deviceList.values.firstOrNull {
            it.vendorId == VID_HACKRF && it.productId == PID_HACKRF_ONE
        }
    }

    fun hasPermission(): Boolean {
        val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return false
        val dev = findDevice() ?: return false
        return mgr.hasPermission(dev)
    }

    fun requestPermission(): Boolean {
        val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return false
        val dev = findDevice() ?: run {
            status = "HackRF: Plug into USB-C OTG"
            return false
        }
        if (mgr.hasPermission(dev)) {
            status = "HackRF: Ready (USB permission granted)"
            return true
        }
        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
        val pi = PendingIntent.getBroadcast(context, 0, Intent(ACTION_USB_PERMISSION), flags)
        mgr.requestPermission(dev, pi)
        status = "HackRF: Waiting for USB permission..."
        return false
    }

    @Synchronized
    fun sync(targetFreqHz: Long) {
        if (!enabled) {
            if (running.get()) stop()
            val dev = findDevice()
            status = when {
                dev == null -> "HackRF: Not connected"
                !hasPermission() -> "HackRF: Detected (tap Grant USB)"
                else -> "HackRF: Standby (Off)"
            }
            return
        }
        val effFreqHz = targetFreqHz + txTrimHz
        val clampedVga = vgaDb.coerceIn(0, 47)
        if (!running.get() || !isTransmitting || currentFreqHz != effFreqHz || currentVgaDb != clampedVga) {
            startOrRetune(effFreqHz)
        }
    }

    @Synchronized
    fun startOrRetune(freqHz: Long): Boolean {
        val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return false
        val dev = findDevice() ?: run {
            status = "HackRF: Not connected"
            return false
        }
        if (!mgr.hasPermission(dev)) {
            requestPermission()
            return false
        }
        val clampedVga = vgaDb.coerceIn(0, 47)

        // Fast retune / gain update if already streaming
        val connExisting = usbConn
        if (running.get() && connExisting != null) {
            val fOk = if (currentFreqHz != freqHz) sendSetFreq(connExisting, freqHz) else true
            val gOk = if (currentVgaDb != clampedVga) sendTxVga(connExisting, clampedVga) else true
            if (fOk && gOk) {
                currentFreqHz = freqHz
                currentVgaDb = clampedVga
                status = "HackRF TX %.6f MHz (VGA %d dB)".format(freqHz / 1e6, clampedVga)
                return true
            }
            stop()
        }

        stop()
        val conn = mgr.openDevice(dev) ?: run {
            status = "HackRF: Failed to open USB"
            return false
        }
        val intf = dev.getInterface(0)
        if (!conn.claimInterface(intf, true)) {
            conn.close()
            status = "HackRF: Failed to claim interface"
            return false
        }
        var outEp: UsbEndpoint? = null
        for (i in 0 until intf.endpointCount) {
            val ep = intf.getEndpoint(i)
            if (ep.type == UsbConstants.USB_ENDPOINT_XFER_BULK && ep.direction == UsbConstants.USB_DIR_OUT) {
                outEp = ep
                break
            }
        }
        if (outEp == null) {
            conn.releaseInterface(intf)
            conn.close()
            status = "HackRF: Bulk OUT endpoint missing"
            return false
        }

        // Read board ID sanity check
        val idBuf = ByteArray(1)
        val idN = conn.controlTransfer(REQ_IN, VR_BOARD_ID_READ, 0, 0, idBuf, 1, 500)
        if (idN < 1) {
            conn.releaseInterface(intf)
            conn.close()
            status = "HackRF: Board ID read failed"
            return false
        }

        // Configure 2.0 MS/s, 1.75 MHz LPF, AMP OFF (-a 0), TX VGA, center frequency, TRANSMIT mode
        val ok = sendSampleRate(conn, 2_000_000, 1) &&
            sendBasebandBw(conn, 1_750_000) &&
            sendAmpEnable(conn, false) &&
            sendTxVga(conn, clampedVga) &&
            sendSetFreq(conn, freqHz) &&
            sendTransceiverMode(conn, MODE_TRANSMIT)

        if (!ok) {
            sendTransceiverMode(conn, MODE_OFF)
            conn.releaseInterface(intf)
            conn.close()
            status = "HackRF: Control setup failed"
            return false
        }

        usbConn = conn
        usbIntf = intf
        bulkOut = outEp
        currentFreqHz = freqHz
        currentVgaDb = clampedVga
        running.set(true)
        isTransmitting = true
        txMbps = 0f

        Log.i("HiramPhased", "HackRF TX started: freq=$freqHz Hz vga=$clampedVga dB")

        // Pipelined 4 x 64 KB asynchronous UsbRequest ring (~65 ms total buffering @ 2.0 MS/s)
        // prevents USB-OTG TX FIFO underruns that otherwise smear the CW reference carrier.
        txThread = Thread({
            val bufSize = 65536
            val numReqs = 4
            val reqs = Array(numReqs) { android.hardware.usb.UsbRequest() }
            val bufs = Array(numReqs) {
                ByteBuffer.allocateDirect(bufSize).apply {
                    for (i in 0 until bufSize step 2) {
                        put(127.toByte())
                        put(0.toByte())
                    }
                    flip()
                }
            }
            var bytesWin = 0L
            var winStartMs = System.currentTimeMillis()
            var inited = true
            for (i in 0 until numReqs) {
                if (!reqs[i].initialize(conn, outEp)) {
                    inited = false
                    break
                }
                reqs[i].clientData = i
            }
            if (inited) {
                try {
                    for (i in 0 until numReqs) {
                        bufs[i].clear()
                        reqs[i].queue(bufs[i])
                    }
                    var emptyWaits = 0
                    while (running.get()) {
                        val done = conn.requestWait(500)
                        if (done == null) {
                            emptyWaits++
                            if (emptyWaits >= 3 && running.get()) {
                                Log.w("HiramPhased", "HackRF UsbRequest timed out 3x — marking stalled")
                                status = "HackRF: USB TX stalled (retrying)"
                                break
                            }
                            continue
                        }
                        emptyWaits = 0
                        val idx = (done.clientData as? Int) ?: continue
                        bytesWin += bufSize
                        val nowMs = System.currentTimeMillis()
                        if (nowMs - winStartMs >= 1000L) {
                            txMbps = (bytesWin.toFloat() / ((nowMs - winStartMs).coerceAtLeast(1L) * 1000f))
                            bytesWin = 0L
                            winStartMs = nowMs
                        }
                        if (!running.get()) break
                        bufs[idx].clear()
                        done.queue(bufs[idx])
                    }
                } catch (e: Exception) {
                    Log.w("HiramPhased", "HackRF UsbRequest exception: ${e.message}")
                    if (running.get()) status = "HackRF: USB TX stalled (retrying)"
                } finally {
                    for (r in reqs) {
                        try { r.cancel() } catch (_: Exception) {}
                        try { r.close() } catch (_: Exception) {}
                    }
                }
            } else {
                // Fallback to 64 KB synchronous bulkTransfer if UsbRequest init fails
                val iqBuf = ByteArray(bufSize) { idx -> if ((idx and 1) == 0) 127.toByte() else 0.toByte() }
                while (running.get()) {
                    val n = conn.bulkTransfer(outEp, iqBuf, iqBuf.size, 500)
                    if (n < 0 && running.get()) {
                        status = "HackRF: USB TX stalled (retrying)"
                        break
                    }
                    if (n > 0) {
                        bytesWin += n
                        val nowMs = System.currentTimeMillis()
                        if (nowMs - winStartMs >= 1000L) {
                            txMbps = (bytesWin.toFloat() / ((nowMs - winStartMs).coerceAtLeast(1L) * 1000f))
                            bytesWin = 0L
                            winStartMs = nowMs
                        }
                    }
                }
            }
            isTransmitting = false
            txMbps = 0f
        }, "HackRfBeaconTx").apply {
            priority = Thread.MAX_PRIORITY
            isDaemon = true
            start()
        }

        status = "HackRF TX %.6f MHz (VGA %d dB)".format(freqHz / 1e6, clampedVga)
        return true
    }

    @Synchronized
    fun stop() {
        running.set(false)
        isTransmitting = false
        txMbps = 0f
        txThread?.join(600)
        txThread = null
        usbConn?.let { c ->
            try { sendTransceiverMode(c, MODE_OFF) } catch (_: Exception) {}
            usbIntf?.let { try { c.releaseInterface(it) } catch (_: Exception) {} }
            try { c.close() } catch (_: Exception) {}
        }
        usbConn = null
        usbIntf = null
        bulkOut = null
        currentFreqHz = 0L
        currentVgaDb = -1
    }

    private fun sendTransceiverMode(conn: UsbDeviceConnection, mode: Int): Boolean =
        conn.controlTransfer(REQ_OUT, VR_SET_TRANSCEIVER_MODE, mode, 0, null, 0, 500) >= 0

    private fun sendSampleRate(conn: UsbDeviceConnection, freqHz: Int, divider: Int): Boolean {
        val pl = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putInt(freqHz).putInt(divider).array()
        return conn.controlTransfer(REQ_OUT, VR_SAMPLE_RATE_SET, 0, 0, pl, 8, 500) == 8
    }

    private fun sendBasebandBw(conn: UsbDeviceConnection, bwHz: Int): Boolean {
        val wVal = bwHz and 0xFFFF
        val wIdx = (bwHz ushr 16) and 0xFFFF
        return conn.controlTransfer(REQ_OUT, VR_BASEBAND_FILTER_BW, wVal, wIdx, null, 0, 500) >= 0
    }

    private fun sendAmpEnable(conn: UsbDeviceConnection, on: Boolean): Boolean =
        conn.controlTransfer(REQ_OUT, VR_AMP_ENABLE, if (on) 1 else 0, 0, null, 0, 500) >= 0

    private fun sendTxVga(conn: UsbDeviceConnection, gainDb: Int): Boolean {
        val ret = ByteArray(1)
        val n = conn.controlTransfer(REQ_IN, VR_SET_TXVGA_GAIN, 0, gainDb.coerceIn(0, 47), ret, 1, 500)
        return n == 1 && ret[0].toInt() != 0
    }

    private fun sendSetFreq(conn: UsbDeviceConnection, freqHz: Long): Boolean {
        val mhz = (freqHz / 1_000_000L).toInt()
        val hz = (freqHz % 1_000_000L).toInt()
        val pl = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putInt(mhz).putInt(hz).array()
        return conn.controlTransfer(REQ_OUT, VR_SET_FREQ, 0, 0, pl, 8, 500) == 8
    }
}
