package org.hiram.phased.flash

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
import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Abstraction over a byte-oriented serial port so [RadioFlasher] can run identically on
 * real Android USB-OTG serial cables and on deterministic unit-test mocks.
 */
interface SerialTransport : Closeable {
    fun write(data: ByteArray, timeoutMs: Int = 2000)
    fun readAvailable(timeoutMs: Int = 20): ByteArray
    fun resetInputBuffer()
}

enum class UsbSerialChip(val displayName: String) {
    CH340("CH340/CH341"),
    CP210X("CP210x"),
    FTDI("FTDI"),
    PL2303("PL2303"),
    CDC_ACM("USB CDC-ACM"),
}

data class DetectedSerialDevice(
    val device: UsbDevice,
    val chip: UsbSerialChip,
    val hasPermission: Boolean,
) {
    val label: String
        get() {
            val prod = device.productName?.takeIf { it.isNotBlank() } ?: chip.displayName
            return "$prod (${chip.displayName} %04X:%04X)".format(device.vendorId, device.productId)
        }
}

/**
 * Zero-dependency Android USB Host (`UsbManager`) serial port driver supporting the five
 * USB-UART bridge families used in RT-950 Pro programming cables (CH340, CP210x, FTDI,
 * PL2303, CDC-ACM) at 115200 8N1. Explicitly ignores HackRF One (0x1D50:0x6089).
 */
class UsbSerialPort private constructor(
    private val conn: UsbDeviceConnection,
    private val iface: UsbInterface,
    private val epIn: UsbEndpoint,
    private val epOut: UsbEndpoint,
    private val chip: UsbSerialChip,
    private val maxPacketIn: Int,
) : SerialTransport {

    companion object {
        const val ACTION_USB_PERMISSION = "org.hiram.phased.FLASH_USB_PERMISSION"

        private const val HACKRF_VID = 0x1D50
        private const val HACKRF_PID = 0x6089

        private const val VID_WCH = 0x1A86
        private const val VID_SILABS = 0x10C4
        private const val VID_FTDI = 0x0403
        private const val VID_PROLIFIC = 0x067B

        fun classifyDevice(dev: UsbDevice): UsbSerialChip? {
            if (dev.vendorId == HACKRF_VID && dev.productId == HACKRF_PID) return null
            return when (dev.vendorId) {
                VID_WCH -> when (dev.productId) {
                    0x7523, 0x5523, 0x7522, 0x5512, 0x7584 -> UsbSerialChip.CH340
                    else -> null
                }
                VID_SILABS -> when (dev.productId) {
                    0xEA60, 0xEA61, 0xEA63, 0xEA70, 0xEA71 -> UsbSerialChip.CP210X
                    else -> null
                }
                VID_FTDI -> when (dev.productId) {
                    0x6001, 0x6010, 0x6011, 0x6014, 0x6015 -> UsbSerialChip.FTDI
                    else -> null
                }
                VID_PROLIFIC -> when (dev.productId) {
                    0x2303, 0x23A3, 0x23B3, 0x23C3, 0x23D3, 0x23E3, 0x23F3 -> UsbSerialChip.PL2303
                    else -> null
                }
                else -> {
                    var hasComm = false
                    var hasData = false
                    for (i in 0 until dev.interfaceCount) {
                        val cls = dev.getInterface(i).interfaceClass
                        if (cls == UsbConstants.USB_CLASS_COMM) hasComm = true
                        if (cls == UsbConstants.USB_CLASS_CDC_DATA) hasData = true
                    }
                    if (hasComm && hasData) UsbSerialChip.CDC_ACM else null
                }
            }
        }

        fun findDevices(context: Context): List<DetectedSerialDevice> {
            val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return emptyList()
            val out = ArrayList<DetectedSerialDevice>()
            for (dev in mgr.deviceList.values) {
                val chip = classifyDevice(dev) ?: continue
                out.add(DetectedSerialDevice(dev, chip, mgr.hasPermission(dev)))
            }
            return out.sortedBy { it.device.deviceName }
        }

        fun requestPermission(context: Context, device: UsbDevice) {
            val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager ?: return
            val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE
            } else {
                PendingIntent.FLAG_UPDATE_CURRENT
            }
            val pi = PendingIntent.getBroadcast(
                context,
                device.deviceId,
                Intent(ACTION_USB_PERMISSION).setPackage(context.packageName),
                flags,
            )
            mgr.requestPermission(device, pi)
        }

        fun open(context: Context, device: UsbDevice, baudRate: Int = 115_200): UsbSerialPort {
            val chip = classifyDevice(device)
                ?: throw IOException("Unsupported USB device %04X:%04X".format(device.vendorId, device.productId))
            val mgr = context.getSystemService(Context.USB_SERVICE) as? UsbManager
                ?: throw IOException("USB service unavailable")
            if (!mgr.hasPermission(device)) {
                throw IOException("USB permission not granted for ${device.deviceName}")
            }
            val conn = mgr.openDevice(device) ?: throw IOException("Failed to open USB device ${device.deviceName}")

            var dataIface: UsbInterface? = null
            var ctrlIface: UsbInterface? = null
            var epIn: UsbEndpoint? = null
            var epOut: UsbEndpoint? = null

            for (i in 0 until device.interfaceCount) {
                val intf = device.getInterface(i)
                if (chip == UsbSerialChip.CDC_ACM && intf.interfaceClass == UsbConstants.USB_CLASS_COMM) {
                    ctrlIface = intf
                }
                var candIn: UsbEndpoint? = null
                var candOut: UsbEndpoint? = null
                for (e in 0 until intf.endpointCount) {
                    val ep = intf.getEndpoint(e)
                    if (ep.type == UsbConstants.USB_ENDPOINT_XFER_BULK) {
                        if (ep.direction == UsbConstants.USB_DIR_IN && candIn == null) candIn = ep
                        if (ep.direction == UsbConstants.USB_DIR_OUT && candOut == null) candOut = ep
                    }
                }
                if (candIn != null && candOut != null) {
                    dataIface = intf
                    epIn = candIn
                    epOut = candOut
                    break
                }
            }

            if (dataIface == null || epIn == null || epOut == null) {
                conn.close()
                throw IOException("No bulk IN/OUT endpoints on ${chip.displayName}")
            }
            if (ctrlIface != null && ctrlIface != dataIface) {
                conn.claimInterface(ctrlIface, true)
            }
            if (!conn.claimInterface(dataIface, true)) {
                conn.close()
                throw IOException("Failed to claim USB interface on ${chip.displayName}")
            }

            try {
                configureChip(conn, chip, ctrlIface?.id ?: dataIface.id, baudRate)
            } catch (e: Exception) {
                conn.releaseInterface(dataIface)
                conn.close()
                throw IOException("Failed to configure ${chip.displayName} at $baudRate baud: ${e.message}", e)
            }

            val pktIn = epIn.maxPacketSize.coerceIn(16, 512)
            return UsbSerialPort(conn, dataIface, epIn, epOut, chip, pktIn)
        }

        private fun configureChip(conn: UsbDeviceConnection, chip: UsbSerialChip, ifaceIndex: Int, baudRate: Int) {
            when (chip) {
                UsbSerialChip.CH340 -> configureCh340(conn, baudRate)
                UsbSerialChip.CP210X -> configureCp210x(conn, ifaceIndex, baudRate)
                UsbSerialChip.FTDI -> configureFtdi(conn, ifaceIndex, baudRate)
                UsbSerialChip.PL2303 -> configurePl2303(conn, baudRate)
                UsbSerialChip.CDC_ACM -> configureCdcAcm(conn, ifaceIndex, baudRate)
            }
        }

        private fun configureCh340(conn: UsbDeviceConnection, baudRate: Int) {
            val reqOut = 0x40
            // Init + 8N1 LCR (0xC3 = RX_EN | TX_EN | CS8)
            conn.controlTransfer(reqOut, 0xA1, 0, 0, null, 0, 500)
            conn.controlTransfer(reqOut, 0x9A, 0x2518, 0x00C3, null, 0, 500)
            // Linux ch341_get_divisor() formula
            var factor = 1_532_620_800L / baudRate.toLong()
            var divisor = 3
            while (factor > 0xFFF0L && divisor > 0) {
                factor = factor shr 3
                divisor--
            }
            factor = 0x10000L - factor
            val reg1312 = (((factor and 0xFF00L) or divisor.toLong() or 0x80L).toInt()) and 0xFFFF
            val reg0F2C = (factor and 0x00FFL).toInt() and 0xFFFF
            val r1 = conn.controlTransfer(reqOut, 0x9A, 0x1312, reg1312, null, 0, 500)
            val r2 = conn.controlTransfer(reqOut, 0x9A, 0x0F2C, reg0F2C, null, 0, 500)
            if (r1 < 0 || r2 < 0) throw IOException("CH340 baud setup failed ($r1, $r2)")
            // Modem control: DTR/RTS inactive (active-low bits 5 & 6)
            conn.controlTransfer(reqOut, 0xA4, 0x00FF, 0, null, 0, 500)
            try { Thread.sleep(20) } catch (_: InterruptedException) {}
        }

        private fun configureCp210x(conn: UsbDeviceConnection, iface: Int, baudRate: Int) {
            val reqOut = 0x41
            if (conn.controlTransfer(reqOut, 0x00, 0x0001, iface, null, 0, 500) < 0) {
                throw IOException("CP210x IFC_ENABLE failed")
            }
            val baud = byteArrayOf(
                (baudRate and 0xFF).toByte(),
                ((baudRate ushr 8) and 0xFF).toByte(),
                ((baudRate ushr 16) and 0xFF).toByte(),
                ((baudRate ushr 24) and 0xFF).toByte(),
            )
            if (conn.controlTransfer(reqOut, 0x1E, 0, iface, baud, 4, 500) < 0) {
                throw IOException("CP210x SET_BAUDRATE failed")
            }
            // 8N1: bits 11..8 = 8 data bits, parity=0, 1 stop bit
            conn.controlTransfer(reqOut, 0x03, 0x0800, iface, null, 0, 500)
            // DTR=1, RTS=1
            conn.controlTransfer(reqOut, 0x07, 0x0303, iface, null, 0, 500)
        }

        private fun configureFtdi(conn: UsbDeviceConnection, iface: Int, baudRate: Int) {
            val reqOut = 0x40
            val idx = iface + 1
            conn.controlTransfer(reqOut, 0x00, 0x0000, idx, null, 0, 500) // Reset SIO
            conn.controlTransfer(reqOut, 0x00, 0x0001, idx, null, 0, 500) // Purge RX
            conn.controlTransfer(reqOut, 0x00, 0x0002, idx, null, 0, 500) // Purge TX
            // 8N1
            conn.controlTransfer(reqOut, 0x04, 0x0008, idx, null, 0, 500)
            // Baud divisor: base 3 MHz (115200 -> 26 = 0x001A)
            val divisor = (3_000_000 + baudRate / 2) / baudRate
            if (conn.controlTransfer(reqOut, 0x03, divisor and 0x3FFF, idx, null, 0, 500) < 0) {
                throw IOException("FTDI SET_BAUD_RATE failed")
            }
            conn.controlTransfer(reqOut, 0x01, 0x0303, idx, null, 0, 500) // DTR/RTS
        }

        private fun configurePl2303(conn: UsbDeviceConnection, baudRate: Int) {
            val lineCoding = byteArrayOf(
                (baudRate and 0xFF).toByte(),
                ((baudRate ushr 8) and 0xFF).toByte(),
                ((baudRate ushr 16) and 0xFF).toByte(),
                ((baudRate ushr 24) and 0xFF).toByte(),
                0x00, // 1 stop bit
                0x00, // no parity
                0x08, // 8 data bits
            )
            // Standard CDC line coding + control line state (works across legacy, HX, and HXN/GC)
            val r = conn.controlTransfer(0x21, 0x20, 0, 0, lineCoding, 7, 500)
            if (r < 0) throw IOException("PL2303 SET_LINE_CODING failed ($r)")
            conn.controlTransfer(0x21, 0x22, 0x0003, 0, null, 0, 500)
            // Clear upstream/downstream FIFOs on legacy/HX (safe no-op if NACKed on HXN)
            conn.controlTransfer(0x40, 0x01, 0x0008, 0, null, 0, 200)
            conn.controlTransfer(0x40, 0x01, 0x0009, 0, null, 0, 200)
        }

        private fun configureCdcAcm(conn: UsbDeviceConnection, ctrlIface: Int, baudRate: Int) {
            val lineCoding = byteArrayOf(
                (baudRate and 0xFF).toByte(),
                ((baudRate ushr 8) and 0xFF).toByte(),
                ((baudRate ushr 16) and 0xFF).toByte(),
                ((baudRate ushr 24) and 0xFF).toByte(),
                0x00,
                0x00,
                0x08,
            )
            conn.controlTransfer(0x21, 0x20, 0, ctrlIface, lineCoding, 7, 500)
            conn.controlTransfer(0x21, 0x22, 0x0003, ctrlIface, null, 0, 500)
        }
    }

    private val closed = AtomicBoolean(false)
    private val rxLock = Object()
    private val rxQueue = ByteArrayOutputStream(1024)
    private val rxThread: Thread = Thread({
        // Dedicated continuous bulk-IN reader using exact wMaxPacketSize (32 B on CH340).
        // Avoids short-timeout bulkTransfer URB cancellations that drop in-flight 9-byte ACKs on Android xHCI.
        val raw = ByteArray(maxPacketIn.coerceIn(16, 512))
        while (!closed.get()) {
            val n = try {
                conn.bulkTransfer(epIn, raw, raw.size, 250)
            } catch (_: Exception) {
                if (closed.get()) break
                -1
            }
            if (n > 0) {
                synchronized(rxLock) {
                    if (chip != UsbSerialChip.FTDI) {
                        rxQueue.write(raw, 0, n)
                    } else {
                        // FTDI prepends 2 modem-status bytes to every maxPacketIn-sized USB packet
                        var pos = 0
                        val pkt = maxPacketIn.coerceAtLeast(64)
                        while (pos < n) {
                            val end = (pos + pkt).coerceAtMost(n)
                            if (end - pos > 2) rxQueue.write(raw, pos + 2, end - pos - 2)
                            pos = end
                        }
                    }
                    // Cap unbounded growth if caller stops reading
                    if (rxQueue.size() > 65536) {
                        val cur = rxQueue.toByteArray()
                        rxQueue.reset()
                        rxQueue.write(cur, cur.size - 16384, 16384)
                    }
                    rxLock.notifyAll()
                }
            }
        }
    }, "HiramUsbSerialRx").apply {
        isDaemon = true
        start()
    }

    override fun write(data: ByteArray, timeoutMs: Int) {
        val maxOut = epOut.maxPacketSize.coerceIn(16, 512)
        var off = 0
        var zeroTries = 0
        while (off < data.size) {
            val chunkLen = (data.size - off).coerceAtMost(maxOut)
            val chunk = if (off == 0 && chunkLen == data.size) data else data.copyOfRange(off, off + chunkLen)
            val n = conn.bulkTransfer(epOut, chunk, chunk.size, timeoutMs)
            if (n < 0) throw IOException("USB serial write failed at offset $off/${data.size}")
            if (n == 0) {
                if (++zeroTries > 5) throw IOException("USB serial write stalled at offset $off/${data.size}")
                try { Thread.sleep(5) } catch (_: InterruptedException) {}
                continue
            }
            zeroTries = 0
            off += n
        }
    }

    override fun readAvailable(timeoutMs: Int): ByteArray {
        val deadline = System.currentTimeMillis() + timeoutMs.coerceAtLeast(1)
        synchronized(rxLock) {
            while (rxQueue.size() == 0 && !closed.get()) {
                val rem = deadline - System.currentTimeMillis()
                if (rem <= 0L) break
                try {
                    rxLock.wait(rem)
                } catch (_: InterruptedException) {
                    break
                }
            }
            if (rxQueue.size() == 0) return ByteArray(0)
            val out = rxQueue.toByteArray()
            rxQueue.reset()
            return out
        }
    }

    override fun resetInputBuffer() {
        if (chip == UsbSerialChip.FTDI) {
            conn.controlTransfer(0x40, 0x00, 0x0001, iface.id + 1, null, 0, 200)
        }
        synchronized(rxLock) {
            rxQueue.reset()
        }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        synchronized(rxLock) { rxLock.notifyAll() }
        try { conn.releaseInterface(iface) } catch (_: Exception) {}
        try { conn.close() } catch (_: Exception) {}
        try { rxThread.join(350) } catch (_: InterruptedException) {}
    }
}
