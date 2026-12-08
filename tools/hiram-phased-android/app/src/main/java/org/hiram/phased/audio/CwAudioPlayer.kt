package org.hiram.phased.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack

/** Low-latency 24 kHz mono float CW audio output for `PhasedDsp`. */
class CwAudioPlayer(private val sampleRate: Int = 24_000) {
    @Volatile var muted: Boolean = true
    private var track: AudioTrack? = null

    fun start() {
        if (track != null) return
        val minBuf = AudioTrack.getMinBufferSize(
            sampleRate,
            AudioFormat.CHANNEL_OUT_MONO,
            AudioFormat.ENCODING_PCM_FLOAT,
        ).coerceAtLeast(sampleRate / 10 * 4)

        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        val fmt = AudioFormat.Builder()
            .setSampleRate(sampleRate)
            .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
            .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
            .build()

        track = AudioTrack.Builder()
            .setAudioAttributes(attrs)
            .setAudioFormat(fmt)
            .setBufferSizeInBytes(minBuf * 2)
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build().apply { play() }
    }

    fun write(samples: FloatArray) {
        if (muted || samples.isEmpty()) return
        val t = track ?: return
        t.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
    }

    fun stop() {
        try {
            track?.pause()
            track?.flush()
            track?.release()
        } catch (_: Exception) {
        }
        track = null
    }
}
