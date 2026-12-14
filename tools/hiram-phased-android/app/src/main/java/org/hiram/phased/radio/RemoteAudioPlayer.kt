package org.hiram.phased.radio

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/**
 * Native Android 12 kHz mono PCM16 audio player for Hiram USB & Internet Remote RX audio
 * (decodes both 12-bit packed PCM frames and G.711 µ-law frames), plus 6 kHz µ-law microphone
 * capture for SSB Polar Voice PTT (`VOICE_TX_FRAME_TYPE = 0x03`) and lightweight local
 * 384-bin FFT waterfall computation for direct USB-OTG sessions.
 */
class RemoteAudioPlayer {
    @Volatile var enabled: Boolean = false
        set(value) {
            field = value
            if (!value) {
                try { track?.pause(); track?.flush() } catch (_: Exception) {}
            } else {
                ensureTrack()
                try { track?.play() } catch (_: Exception) {}
            }
        }

    private var track: AudioTrack? = null
    private val trackLock = Any()
    private val micRunning = AtomicBoolean(false)
    private var micThread: Thread? = null

    private fun ensureTrack() {
        synchronized(trackLock) {
            if (track != null) return
            val sr = 12_000
            val minBuf = AudioTrack.getMinBufferSize(
                sr,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(2400)
            track = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build()
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(sr)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build()
                )
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(minBuf * 2)
                .build()
        }
    }

    /** Decode a binary `0x02` audio frame from Internet Remote (`hiram_remote.py` format) and play it. */
    fun pushRemoteAudioFrame(frame: ByteArray) {
        if (frame.size < 4 || frame[0].toInt() != 0x02) return
        val fmt = frame[1].toInt() and 0xFF
        val pcm: ShortArray = when (fmt) {
            // Format 2: 12-bit packed linear PCM (3 bytes = 2 signed 12-bit samples @ 12 kHz)
            2 -> unpack12BitPcm(frame, 4, frame.size - 4)
            // Format 1 / 0: 8-bit G.711 µ-law @ 12 kHz (or 6 kHz upsampled x2)
            else -> {
                val srCode = frame[2].toInt() and 0xFF
                val count = frame.size - 4
                if (srCode == 6) {
                    ShortArray(count * 2).also { out ->
                        for (i in 0 until count) {
                            val s = ulawDecode16(frame[4 + i].toInt() and 0xFF)
                            out[2 * i] = s
                            out[2 * i + 1] = s
                        }
                    }
                } else {
                    ShortArray(count) { i -> ulawDecode16(frame[4 + i].toInt() and 0xFF) }
                }
            }
        }
        pushPcm12k(pcm)
    }

    fun pushPcm12k(pcm: ShortArray) {
        if (!enabled || pcm.isEmpty()) return
        ensureTrack()
        synchronized(trackLock) {
            val t = track ?: return
            if (t.playState != AudioTrack.PLAYSTATE_PLAYING) {
                try { t.play() } catch (_: Exception) {}
            }
            try {
                t.write(pcm, 0, pcm.size, AudioTrack.WRITE_NON_BLOCKING)
            } catch (_: Exception) {}
        }
    }

    /**
     * Start capturing microphone audio at 12 kHz (decimated 2:1 to 6 kHz G.711 µ-law, 200-byte chunks = 33 ms)
     * for SSB Polar Voice PTT over USB-OTG or Internet Remote.
     */
    @SuppressLint("MissingPermission")
    fun startMicTx(onUlawChunk: (ByteArray) -> Unit): Boolean {
        if (!micRunning.compareAndSet(false, true)) return true
        val sr = 12_000
        val minBuf = AudioRecord.getMinBufferSize(
            sr,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        ).coerceAtLeast(2400)
        val rec = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                sr,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                minBuf * 2,
            )
        } catch (_: Exception) {
            micRunning.set(false)
            return false
        }
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            rec.release()
            micRunning.set(false)
            return false
        }
        micThread = Thread({
            val pcmBuf = ShortArray(400) // 400 @ 12 kHz -> 200 @ 6 kHz (33.3 ms)
            val ulaw = ByteArray(200)
            try {
                rec.startRecording()
                while (micRunning.get()) {
                    val n = rec.read(pcmBuf, 0, pcmBuf.size)
                    if (n >= 2) {
                        val outN = min(ulaw.size, n / 2)
                        for (i in 0 until outN) {
                            val avg = ((pcmBuf[2 * i].toInt() + pcmBuf[2 * i + 1].toInt()) / 2)
                            ulaw[i] = ulawEncode16(avg)
                        }
                        onUlawChunk(if (outN == ulaw.size) ulaw.copyOf() else ulaw.copyOf(outN))
                    }
                }
            } catch (_: Exception) {
            } finally {
                try { rec.stop() } catch (_: Exception) {}
                try { rec.release() } catch (_: Exception) {}
                micRunning.set(false)
            }
        }, "hiram-mic-tx").apply {
            isDaemon = true
            start()
        }
        return true
    }

    fun stopMicTx() {
        micRunning.set(false)
        micThread = null
    }

    fun release() {
        stopMicTx()
        synchronized(trackLock) {
            try { track?.stop(); track?.release() } catch (_: Exception) {}
            track = null
        }
    }

    companion object {
        fun unpack12BitPcm(src: ByteArray, offset: Int, len: Int): ShortArray {
            val pairs = len / 3
            val out = ShortArray(pairs * 2)
            var p = offset
            var o = 0
            for (k in 0 until pairs) {
                val b0 = src[p++].toInt() and 0xFF
                val b1 = src[p++].toInt() and 0xFF
                val b2 = src[p++].toInt() and 0xFF
                var s0 = b0 or ((b1 and 0x0F) shl 8)
                var s1 = ((b1 ushr 4) and 0x0F) or (b2 shl 4)
                if ((s0 and 0x800) != 0) s0 -= 4096
                if ((s1 and 0x800) != 0) s1 -= 4096
                out[o++] = (s0 shl 4).coerceIn(-32768, 32767).toShort()
                out[o++] = (s1 shl 4).coerceIn(-32768, 32767).toShort()
            }
            return out
        }

        fun ulawDecode16(u: Int): Short {
            val x = u.inv() and 0xFF
            val sign = x and 0x80
            val exp = (x ushr 4) and 0x07
            val mant = x and 0x0F
            var mag = ((mant shl 3) + 0x84) shl exp
            mag -= 0x84
            return (if (sign != 0) -mag else mag).coerceIn(-32768, 32767).toShort()
        }

        fun ulawEncode16(sample: Int): Byte {
            var s = sample.coerceIn(-32768, 32767)
            var sign = 0
            if (s < 0) {
                sign = 0x80
                s = -s
            }
            if (s > 32635) s = 32635
            s += 0x84
            var exp = 7
            var mask = 0x4000
            while (exp > 0 && (s and mask) == 0) {
                exp--
                mask = mask ushr 1
            }
            val mant = (s ushr (exp + 3)) and 0x0F
            return ((sign or (exp shl 4) or mant).inv() and 0xFF).toByte()
        }

        /** Compute a 384-bin waterfall row (`350..2600 Hz`, `0..255` unsigned bytes) from 1024 PCM16 samples @ 12 kHz. */
        fun computeWaterfallRow384(pcm12k: ShortArray, offset: Int = 0): ByteArray {
            val n = 1024
            val re = DoubleArray(n)
            val im = DoubleArray(n)
            val avail = min(n, pcm12k.size - offset)
            for (i in 0 until avail) {
                val w = 0.5 * (1.0 - cos(2.0 * PI * i / (n - 1)))
                re[i] = (pcm12k[offset + i].toDouble() / 32768.0) * w
            }
            // In-place radix-2 FFT
            var j = 0
            for (i in 1 until n) {
                var bit = n ushr 1
                while ((j and bit) != 0) {
                    j = j xor bit
                    bit = bit ushr 1
                }
                j = j xor bit
                if (i < j) {
                    val tr = re[i]; re[i] = re[j]; re[j] = tr
                }
            }
            var len = 2
            while (len <= n) {
                val half = len ushr 1
                val ang = -2.0 * PI / len
                val wrStep = cos(ang)
                val wiStep = sin(ang)
                var i = 0
                while (i < n) {
                    var wr = 1.0
                    var wi = 0.0
                    for (k in 0 until half) {
                        val uR = re[i + k]; val uI = im[i + k]
                        val vR = re[i + k + half] * wr - im[i + k + half] * wi
                        val vI = re[i + k + half] * wi + im[i + k + half] * wr
                        re[i + k] = uR + vR; im[i + k] = uI + vI
                        re[i + k + half] = uR - vR; im[i + k + half] = uI - vI
                        val nwr = wr * wrStep - wi * wiStep
                        wi = wr * wiStep + wi * wrStep
                        wr = nwr
                    }
                    i += len
                }
                len = len shl 1
            }
            // Map 350..2600 Hz (bins 30..222 @ 11.71875 Hz/bin) onto 384 display bins
            val row = ByteArray(384)
            val binLo = 350.0 * n / 12000.0
            val binHi = 2600.0 * n / 12000.0
            for (x in 0 until 384) {
                val b = (binLo + (binHi - binLo) * x / 383.0).toInt().coerceIn(1, n / 2 - 1)
                val pwr = re[b] * re[b] + im[b] * im[b]
                val db = 10.0 * ln(max(pwr, 1e-12)) / ln(10.0)
                val norm = ((db + 90.0) / 72.0 * 255.0).toInt().coerceIn(0, 255)
                row[x] = norm.toByte()
            }
            return row
        }
    }
}
