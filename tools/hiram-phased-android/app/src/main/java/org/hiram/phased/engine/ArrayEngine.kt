package org.hiram.phased.engine

import android.util.Log
import org.hiram.phased.audio.CwAudioPlayer
import org.hiram.phased.beacon.HackRfBeacon
import org.hiram.phased.dsp.*
import org.hiram.phased.link.*
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean

enum class LinkHealth {
    ONLINE,      // Green: streaming IQ / HackRF actively TXing
    RECOVERING,  // Amber: connecting / reconnecting / stalled / hunting / waiting USB
    OFFLINE,     // Red: dropped / retrying
    STANDBY,     // Gray: intentionally off
}

data class NodeTelemetry(
    val label: String,
    val radioId: String = "",
    val fwBuild: String = "",
    val status: String = "Sim",
    val health: LinkHealth = LinkHealth.ONLINE,
    val rssiDbm: Int? = null,
    val packets: Long = 0,
    val drops: Long = 0,
    val rms: Float = 0f,
    val pntFix: Int = 0,
    val pntSats: Int = 0,
    val hdopX10: Int = 0,
    val gpsAltM: Double? = null,
    val zM: Double = 0.0,
    val agcFixed: Boolean = true,
    val clipped: Boolean = false,
    val clipCount: Long = 0,
    val battPct: Int = 100,
    val noiseSense: Boolean = false,
) {
    fun pntLabel(): String = when (pntFix) {
        3 -> "3D($pntSats)"
        2 -> "2D($pntSats)"
        1 -> "SRCH($pntSats)"
        else -> "OFF($pntSats)"
    }
}

data class ArraySnapshot(
    val isLive: Boolean,
    val freqHz: Int,
    val centerHz: Int,
    val rateHz: Int,
    val agcLevel: Int,
    val mode: CombineMode,
    val polarMode: PolarMode,
    val mrcTarget: MrcTarget,
    val layout: ArrayLayout,
    val mode3d: Boolean,
    val steerAzDeg: Double,
    val steerElDeg: Double,
    val nullAzDeg: Double,
    val nullElDeg: Double,
    val manualPhaseDeg: Double,
    val manualGainDb: Double,
    val spacingM: Double,
    val cwOffsetHz: Double,
    val cwPitchHz: Double,
    val refTrack: Boolean,
    val refOffsetHz: Double,
    val refLocked: Boolean,
    val calSnrDb: Double,
    val calDfHz0: Double,
    val calDfHz: DoubleArray,
    val calPhaseDeg: DoubleArray,
    val calSnrPerNode: DoubleArray,
    val hasStaticCal: Boolean,
    val floorDeltaDb: Float,
    val sigAz: SignalAzimuth?,
    val patternDb: FloatArray,
    val rdfNorm: FloatArray,
    val elPatternDb: FloatArray,
    val elRdfNorm: FloatArray,
    val specRefDb: FloatArray,
    val specCombDb: FloatArray,
    val elementsXyz: List<Vec3>,
    val effectiveSpacingM: Double,
    val effectiveDzM: Double,
    val nodes: List<NodeTelemetry>,
    val beaconStatus: String,
    val beaconHealth: LinkHealth,
    val beaconEnabled: Boolean,
    val beaconFreqHz: Long,
    val beaconVgaDb: Int,
    val beaconTxMbps: Float,
    val beaconTrimHz: Long,
    val beaconPpm: Double,
    val beaconHunting: Boolean,
    val huntStatus: String,
    val audioMuted: Boolean,
    val expectedFwBuild: String = "",
    val remoteUrls: List<String>,
)

/** Background phased-array engine driving Simulator or Live BLE/TCP nodes + HackRF Beacon + CW Audio. */
class ArrayEngine(
    val beacon: HackRfBeacon,
    val audio: CwAudioPlayer,
) {
    val dsp = PhasedDsp(5)
    private val gpsSurvey = GpsSurvey(5)
    private val dspLock = Any()

    @Volatile var freqHz: Int = 14_030_000
    @Volatile var centerHz: Int = 1200
    @Volatile var rateHz: Int = 250
    @Volatile var agcLevel: Int = 10
    @Volatile var isLive: Boolean = false
        private set
    @Volatile var beaconPpm: Double = 0.0
    @Volatile var beaconHunting: Boolean = false
        private set
    @Volatile var huntStatus: String = ""
        private set
    @Volatile var onBeaconPpmSaved: ((Double) -> Unit)? = null
    @Volatile var remoteUrlsProvider: (() -> List<String>)? = null
    @Volatile var expectedFwBuild: String = ""
    private var huntThread: Thread? = null

    private val eventLock = Any()
    private val eventLog = ArrayDeque<Pair<Long, String>>(128)
    private var prevRefLocked = false

    fun recordEvent(msg: String) {
        val now = System.currentTimeMillis()
        synchronized(eventLock) {
            if (eventLog.size >= 120) eventLog.removeFirst()
            eventLog.addLast(now to msg)
        }
        Log.i("HiramPhased", msg)
    }

    fun getEventsSnapshot(): List<Pair<Long, String>> = synchronized(eventLock) {
        eventLog.toList()
    }

    private val liveLinks = CopyOnWriteArrayList<RadioNodeLink>()
    private var nodeTels = MutableList(5) { NodeTelemetry("Sim R${it + 1}") }
    private var prevSeq = IntArray(8) { -1 }
    private var iqBufs = Array(8) { ArrayList<C64>(256) }
    private var specRefHistory = ArrayList<C64>(256)
    private var specCombHistory = ArrayList<C64>(256)
    private var specRefDb = FloatArray(256) { -90f }
    private var specCombDb = FloatArray(256) { -90f }

    private val running = AtomicBoolean(false)
    private var worker: Thread? = null

    @Volatile var snapshot: ArraySnapshot = buildSnapshot()
        private set
    @Volatile var onSnapshot: ((ArraySnapshot) -> Unit)? = null

    fun start() {
        if (running.getAndSet(true)) return
        audio.start()
        worker = Thread({ loop() }, "HiramArrayEngine").apply {
            isDaemon = true
            start()
        }
    }

    fun stop() {
        running.set(false)
        beaconHunting = false
        huntThread?.interrupt()
        huntThread = null
        worker?.join(500)
        worker = null
        disconnectLive()
        beacon.stop()
        audio.stop()
    }

    /** Apply a saved crystal-offset PPM calibration to `beacon.txTrimHz` for the current band. */
    fun applySavedBeaconPpm(ppm: Double) {
        beaconPpm = ppm.coerceIn(-150.0, 150.0)
        beacon.txTrimHz = kotlin.math.round(freqHz.toDouble() * beaconPpm / 1e6).toLong()
        syncBeacon()
        publishSnapshot()
    }

    /**
     * Measure the strongest narrowband carrier across the full passband using the most recent
     * `nSamples` (up to 128) of fresh unsmoothed IQ samples from node 0 — zero exponential lag
     * and +6 dB higher processing gain than 32-sample blocks.
     */
    private fun measureFreshPeak(nSamples: Int = 128): Pair<Double, Double> {
        val fs = rateHz.toDouble()
        val xs: List<C64> = synchronized(dspLock) {
            val sz = specRefHistory.size
            if (sz < 32) return 0.0 to 0.0
            val take = minOf(sz, nSamples)
            specRefHistory.subList(sz - take, sz).toList()
        }
        val n = xs.size
        val invN = 1.0 / n.toDouble()
        val pTot = xs.sumOf { it.norm2() } * invN
        val halfSpan = fs * 0.46
        var bestSnr = 0.0
        var bestFreq = 0.0
        var f = -halfSpan
        while (f <= halfSpan) {
            var re = 0.0; var im = 0.0
            val step = -2.0 * kotlin.math.PI * f / fs
            for (i in 0 until n) {
                val ang = step * i.toDouble()
                val c = kotlin.math.cos(ang); val s = kotlin.math.sin(ang)
                val z = xs[i]
                re += z.re * c - z.im * s
                im += z.re * s + z.im * c
            }
            val refPwr = (re * re + im * im) * invN * invN
            val remPwr = kotlin.math.max(pTot - refPwr, 1e-9)
            val snr = (10.0 * kotlin.math.log10((refPwr * n) / remPwr + 1e-6)).coerceIn(0.0, 45.0)
            if (snr > bestSnr) {
                bestSnr = snr
                bestFreq = f
            }
            f += 2.0
        }
        // Fine ±2 Hz refinement (0.5 Hz step)
        val coarse = bestFreq
        var fine = -2.0
        while (fine <= 2.0) {
            val cand = (coarse + fine).coerceIn(-halfSpan, halfSpan)
            var re = 0.0; var im = 0.0
            val step = -2.0 * kotlin.math.PI * cand / fs
            for (i in 0 until n) {
                val ang = step * i.toDouble()
                val c = kotlin.math.cos(ang); val s = kotlin.math.sin(ang)
                val z = xs[i]
                re += z.re * c - z.im * s
                im += z.re * s + z.im * c
            }
            val refPwr = (re * re + im * im) * invN * invN
            val remPwr = kotlin.math.max(pTot - refPwr, 1e-9)
            val snr = (10.0 * kotlin.math.log10((refPwr * n) / remPwr + 1e-6)).coerceIn(0.0, 45.0)
            if (snr > bestSnr) {
                bestSnr = snr
                bestFreq = cand
            }
            fine += 0.5
        }
        return bestSnr to bestFreq
    }

    /**
     * Automatic HackRF ↔ RT-950 Pro crystal-offset finder:
     * Spirals `beacon.txTrimHz` outward across ±110 ppm using fresh unsmoothed 128-sample DFTs,
     * verifies any detected carrier by nudging the HackRF by ±30 Hz (rejecting fixed radio/USB
     * spurs like +24 Hz!), centers dead-on `refOffsetHz`, and persists `beaconPpm` across bands.
     */
    fun startBeaconAutoFind() {
        if (beaconHunting) return
        if (!beacon.enabled) {
            huntStatus = "Enable HackRF TX first"
            publishSnapshot()
            return
        }
        if (!isLive) {
            huntStatus = "Connect >=1 live radio first"
            publishSnapshot()
            return
        }
        beaconHunting = true
        huntStatus = "Hunting beacon..."
        updateDsp {
            refTrack = true
            refWideSearch = true
        }
        huntThread = Thread({
            try {
                val maxHz = kotlin.math.max(400L, kotlin.math.round(freqHz * 110e-6).toLong())
                val stepHz = (rateHz * 0.68).toLong().coerceAtLeast(150L)
                val baseTrim = beacon.txTrimHz
                val candidates = ArrayList<Long>()
                candidates.add(baseTrim)
                var k = 1L
                while (k * stepHz <= maxHz) {
                    candidates.add(baseTrim + k * stepHz)
                    candidates.add(baseTrim - k * stepHz)
                    k++
                }

                var found = false
                for ((idx, trim) in candidates.withIndex()) {
                    if (!running.get() || !beaconHunting || !beacon.enabled) break
                    beacon.txTrimHz = trim
                    syncBeacon()
                    huntStatus = "Hunt ${idx + 1}/${candidates.size}: ${"%+d".format(trim)} Hz..."
                    publishSnapshot()
                    // Clear stale pre-retune samples & let fresh post-retune IQ fill 128 samples (~512 ms @ 250 sps)
                    Thread.sleep(220)
                    synchronized(dspLock) { specRefHistory.clear() }
                    Thread.sleep(620)

                    val (snr1, f1) = measureFreshPeak(128)
                    Log.i("HiramPhased", "Hunt ${idx + 1}/${candidates.size} trim=$trim txMbps=${"%.2f".format(beacon.txMbps)} peak=${"%.1f".format(f1)}Hz snr=${"%.1f".format(snr1)}dB")
                    if (snr1 >= 9.0) {
                        // Verify this peak is truly the HackRF carrier (not a fixed spur like +24 Hz)
                        val nudge = if (f1 > rateHz * 0.22) -30L else 30L
                        beacon.txTrimHz = trim + nudge
                        syncBeacon()
                        Thread.sleep(220)
                        synchronized(dspLock) { specRefHistory.clear() }
                        Thread.sleep(620)
                        val (snr2, f2) = measureFreshPeak(128)
                        val moved = f2 - f1
                        Log.i("HiramPhased", "Hunt verify nudge=$nudge f1=${"%.1f".format(f1)} f2=${"%.1f".format(f2)} moved=${"%.1f".format(moved)} snr2=${"%.1f".format(snr2)}dB")
                        if (snr2 >= 8.5 && kotlin.math.abs(moved - nudge.toDouble()) <= 10.0) {
                            // Confirmed real HackRF carrier! Pull dead-center onto refOffsetHz.
                            val errFromTarget = f2 - dsp.refOffsetHz
                            var centeredTrim = trim + nudge - kotlin.math.round(errFromTarget).toLong()
                            beacon.txTrimHz = centeredTrim
                            syncBeacon()
                            // Post-center verification + fine trim so the carrier lands within ±1 Hz of refOffsetHz
                            Thread.sleep(220)
                            synchronized(dspLock) {
                                specRefHistory.clear()
                                dsp.resetRefHistory()
                            }
                            Thread.sleep(620)
                            val (snr3, f3) = measureFreshPeak(128)
                            val resErr = f3 - dsp.refOffsetHz
                            Log.i("HiramPhased", "Hunt post-center f3=${"%.1f".format(f3)}Hz snr3=${"%.1f".format(snr3)}dB err=${"%.1f".format(resErr)}Hz")
                            if (snr3 >= 8.0 && kotlin.math.abs(resErr) in 1.5..45.0) {
                                centeredTrim -= kotlin.math.round(resErr).toLong()
                                beacon.txTrimHz = centeredTrim
                                syncBeacon()
                                synchronized(dspLock) { dsp.resetRefHistory() }
                            }
                            val ppm = centeredTrim.toDouble() * 1e6 / freqHz.toDouble()
                            beaconPpm = ppm
                            onBeaconPpmSaved?.invoke(ppm)
                            huntStatus = "LOCKED! trim ${"%+d".format(centeredTrim)} Hz (${"%+.1f".format(ppm)} ppm)"
                            recordEvent("Beacon LOCKED centeredTrim=$centeredTrim Hz (${"%.1f".format(ppm)} ppm)")
                            found = true
                            break
                        }
                    }
                }
                if (!found && beaconHunting) {
                    huntStatus = "Not found (±${maxHz} Hz · TX ${"%.1f".format(beacon.txMbps)} MB/s)"
                }
            } catch (_: InterruptedException) {
                huntStatus = "Hunt cancelled"
            } finally {
                beaconHunting = false
                synchronized(dspLock) { dsp.refWideSearch = false }
                publishSnapshot()
            }
        }, "HiramBeaconHunt").apply {
            isDaemon = true
            start()
        }
    }

    fun setSimMode(nRadios: Int) {
        disconnectLive()
        synchronized(dspLock) {
            isLive = false
            val n = nRadios.coerceIn(2, 8)
            dsp.setNAnt(n)
            gpsSurvey.reset(n)
            nodeTels = MutableList(n) { NodeTelemetry("Sim R${it + 1}", status = "Simulated", pntFix = 3, pntSats = 9) }
            resetBuffers(n)
        }
        publishSnapshot()
    }

    fun attachLiveNodes(links: List<RadioNodeLink>) {
        disconnectLive()
        if (links.isEmpty()) {
            setSimMode(5)
            return
        }
        synchronized(dspLock) {
            liveLinks.addAll(links)
            isLive = true
            val n = links.size.coerceIn(1, 8)
            dsp.setNAnt(n)
            gpsSurvey.reset(n)
            nodeTels = links.map {
                NodeTelemetry(
                    it.label,
                    radioId = it.radioId.orEmpty(),
                    fwBuild = it.fwBuild.orEmpty(),
                    status = it.statusText,
                    rssiDbm = it.rssiDbm,
                )
            }.toMutableList()
            resetBuffers(n)
        }
        retuneAllLive()
        publishSnapshot()
        // If HackRF TX was already enabled before radios connected, auto-hunt once IQ stream settles!
        if (beacon.enabled && dsp.refTrack && !dsp.refLocked && !beaconHunting) {
            Thread({
                try {
                    Thread.sleep(1400)
                    if (running.get() && isLive && beacon.enabled && dsp.refTrack && !dsp.refLocked && !beaconHunting) {
                        startBeaconAutoFind()
                    }
                } catch (_: InterruptedException) {}
            }, "HiramPostAttachHunt").apply { isDaemon = true; start() }
        }
    }

    /** Append additional live nodes (e.g. USB serial radios alongside BLE/TCP) without disconnecting existing ones. */
    fun appendLiveNodes(extra: List<RadioNodeLink>) {
        if (extra.isEmpty()) return
        if (!isLive || liveLinks.isEmpty()) {
            attachLiveNodes(extra)
            return
        }
        synchronized(dspLock) {
            val existingAddrs = liveLinks.mapNotNull { it.address }.toSet()
            val added = extra.filter { it.address == null || it.address !in existingAddrs }
            if (added.isEmpty()) {
                for (l in extra) l.close()
                return
            }
            val room = (8 - liveLinks.size).coerceAtLeast(0)
            val take = added.take(room)
            for (l in added.drop(room)) l.close()
            if (take.isEmpty()) return
            liveLinks.addAll(take)
            val n = liveLinks.size.coerceIn(1, 8)
            dsp.setNAnt(n)
            gpsSurvey.reset(n)
            for (l in take) {
                nodeTels.add(
                    NodeTelemetry(
                        l.label,
                        radioId = l.radioId.orEmpty(),
                        fwBuild = l.fwBuild.orEmpty(),
                        status = l.statusText,
                        rssiDbm = l.rssiDbm,
                    )
                )
            }
            resetBuffers(n)
        }
        retuneAllLive()
        publishSnapshot()
    }

    fun disconnectLive() {
        val old = liveLinks.toList()
        liveLinks.clear()
        for (l in old) {
            try { l.sendStopStream() } catch (_: Exception) {}
            try { l.close() } catch (_: Exception) {}
        }
    }

    fun retuneAllLive() {
        val f = freqHz
        val c = centerHz
        val r = rateHz
        val a = agcLevel
        for (l in liveLinks) {
            l.sendAtomicTuneStart(f, c, r, a, mute = true)
        }
        syncBeacon()
    }

    fun syncBeacon() {
        val targetHz = freqHz.toLong() + centerHz.toLong() + dsp.refOffsetHz.toLong()
        beacon.sync(targetHz)
    }

    fun updateDsp(block: PhasedDsp.() -> Unit) {
        synchronized(dspLock) {
            dsp.block()
        }
        syncBeacon()
        publishSnapshot()
    }

    fun setFrequency(newFreqHz: Int) {
        freqHz = newFreqHz.coerceIn(150_000, 30_000_000)
        synchronized(dspLock) { dsp.freqHz = freqHz.toDouble() }
        if (beaconPpm != 0.0) {
            beacon.txTrimHz = kotlin.math.round(freqHz.toDouble() * beaconPpm / 1e6).toLong()
        }
        if (isLive) retuneAllLive() else syncBeacon()
        publishSnapshot()
    }

    fun setSampleRate(newRateHz: Int) {
        rateHz = when {
            newRateHz >= 1000 -> 1000
            newRateHz >= 500 -> 500
            else -> 250
        }
        // Keep refOffsetHz cleanly inside the active Nyquist passband!
        synchronized(dspLock) {
            val maxSafe = rateHz * 0.42
            if (kotlin.math.abs(dsp.refOffsetHz) > maxSafe) {
                dsp.refOffsetHz = when (rateHz) {
                    250 -> -60.0
                    500 -> -180.0
                    else -> -250.0
                }
            }
        }
        if (isLive) retuneAllLive() else syncBeacon()
        publishSnapshot()
    }

    fun setAgc(newAgc: Int) {
        agcLevel = newAgc.coerceIn(1, 10)
        if (isLive) retuneAllLive()
        publishSnapshot()
    }

    fun toggleNoiseSense(idx: Int) {
        synchronized(dspLock) {
            if (idx in 1 until dsp.nAnt) {
                val next = !dsp.noiseSense[idx]
                dsp.setNoiseSense(idx, next)
                if (idx < nodeTels.size) nodeTels[idx] = nodeTels[idx].copy(noiseSense = next)
            }
        }
        publishSnapshot()
    }

    fun setNodeZOverride(idx: Int, zMeters: Double?) {
        synchronized(dspLock) {
            if (idx in dsp.zOverrideM.indices) {
                dsp.zOverrideM[idx] = zMeters
            }
        }
        publishSnapshot()
    }

    fun calibrateCenter() {
        synchronized(dspLock) { dsp.calibrateKnownXyz(0.0, 0.0, 0.0) }
        publishSnapshot()
    }

    fun clearCal() {
        synchronized(dspLock) { dsp.clearStaticCal() }
        publishSnapshot()
    }

    private fun resetBuffers(n: Int) {
        prevSeq = IntArray(8) { -1 }
        iqBufs = Array(8) { ArrayList(256) }
        specRefHistory.clear()
        specCombHistory.clear()
        dsp.resetRefHistory()
    }

    private fun loop() {
        var lastGpsPollMs = 0L
        var lastStatusPushMs = 0L
        var lastUiPublishMs = 0L
        var lastWatchdogMs = 0L
        var lastAfcMs = 0L

        while (running.get()) {
            val now = System.currentTimeMillis()
            val fs = rateHz.toDouble()
            val blkLen = if (rateHz <= 250) 32 else if (rateHz <= 500) 64 else 128

            // Maintain HackRF USB TX automatically if enabled (recovers from stall or OTG re-attach)
            if (now - lastWatchdogMs >= 1500L) {
                lastWatchdogMs = now
                if (beacon.enabled && !beacon.isTransmitting) {
                    syncBeacon()
                }
                if (isLive) {
                    for (l in liveLinks) l.ensureMaintained(now)
                }
            }

            // Closed-loop Beacon AFC: track HackRF crystal warm-up drift so the carrier never slides
            // out of the ±45 Hz lock window or over the Nyquist edge.
            if (now - lastAfcMs >= 3500L && isLive && beacon.enabled && beacon.isTransmitting && !beaconHunting) {
                val (locked, df0) = synchronized(dspLock) { dsp.refLocked to dsp.calDfHz.getOrElse(0) { 0.0 } }
                if (locked && kotlin.math.abs(df0) >= 12.0 && kotlin.math.abs(df0) <= 45.0) {
                    lastAfcMs = now
                    val adj = kotlin.math.round(df0).toLong()
                    beacon.txTrimHz -= adj
                    syncBeacon()
                    val ppm = beacon.txTrimHz.toDouble() * 1e6 / freqHz.toDouble()
                    beaconPpm = ppm
                    onBeaconPpmSaved?.invoke(ppm)
                    synchronized(dspLock) { dsp.resetRefHistory() }
                    recordEvent("Beacon AFC nudge=${-adj} Hz -> trim=${beacon.txTrimHz} Hz (${"%.1f".format(ppm)} ppm)")
                }
            }

            if (!isLive) {
                // Simulator tick
                val tickMs = (blkLen * 1000.0 / fs).toLong().coerceIn(30L, 128L)
                synchronized(dspLock) {
                    val blk = dsp.genSimBlock(blkLen, fs)
                    val (comb, pcm) = dsp.processBlock(blk, fs, 24_000)
                    pushSpec(blk[0], comb)
                    audio.write(pcm)
                    val xyz = dsp.elementsXyz()
                    for (k in nodeTels.indices) {
                        val rms = kotlin.math.sqrt(blk[k].sumOf { it.norm2() } / blkLen).toFloat()
                        nodeTels[k] = nodeTels[k].copy(
                            packets = nodeTels[k].packets + 1,
                            rms = rms,
                            zM = xyz.getOrElse(k) { Vec3(0.0, 0.0, 0.0) }.z,
                        )
                    }
                }
                if (now - lastUiPublishMs >= 50) {
                    lastUiPublishMs = now
                    publishSnapshot()
                }
                Thread.sleep(tickMs)
            } else {
                // Live BLE/TCP node tick
                val links = liveLinks.toList()
                val m = links.size
                if (m == 0) {
                    Thread.sleep(50)
                    continue
                }

                // Poll 0x67 [4] GET_PNT at ~0.5 Hz
                if (now - lastGpsPollMs >= 2000) {
                    lastGpsPollMs = now
                    for (l in links) l.sendGetPnt()
                }
                // Push 0x67 [3] ref lock status to radios at ~1 Hz (with each node's real crystal offset df01Hz!)
                if (now - lastStatusPushMs >= 1000) {
                    lastStatusPushMs = now
                    val locked = dsp.refLocked
                    val searching = dsp.refTrack && !locked
                    val snr = dsp.calSnrDb.toInt()
                    for ((idx, l) in links.withIndex()) {
                        val df01 = (dsp.calDfHz.getOrElse(idx) { 0.0 } * 10.0).toInt()
                        l.sendPushStatus(locked, searching, df01, snr)
                    }
                }

                synchronized(dspLock) {
                    for ((idx, l) in links.withIndex()) {
                        val (pkts, gps) = l.drainPackets()
                        if (gps != null) {
                            gpsSurvey.pushFix(idx, gps.kind, gps.satsUsed, gps.hdopX10, gps.latDeg, gps.lonDeg, gps.altM)
                            dsp.gpsXyz = gpsSurvey.computeEnu3d()
                            nodeTels[idx] = nodeTels[idx].copy(
                                pntFix = gps.kind,
                                pntSats = gps.satsUsed,
                                hdopX10 = gps.hdopX10,
                                gpsAltM = gps.altM,
                            )
                        }
                        val health = when {
                            l.isReady && l.lastPacketMs > 0L && (now - l.lastPacketMs) <= 2500L -> LinkHealth.ONLINE
                            l.isReady || l.statusText.contains("connect", ignoreCase = true) || l.statusText.contains("retry", ignoreCase = true) || l.statusText.contains("resum", ignoreCase = true) -> LinkHealth.RECOVERING
                            else -> LinkHealth.OFFLINE
                        }
                        var nt = nodeTels[idx].copy(
                            radioId = l.radioId ?: nodeTels[idx].radioId,
                            fwBuild = l.fwBuild ?: nodeTels[idx].fwBuild,
                            status = l.statusText,
                            health = health,
                            rssiDbm = l.rssiDbm,
                        )
                        for (pkt in pkts) {
                            var dropsAdd = 0L
                            if (prevSeq[idx] >= 0) {
                                val d = (pkt.seq - prevSeq[idx]) and 0xFFFF
                                if (d > 1 && d < 1000) dropsAdd = (d - 1).toLong()
                            }
                            prevSeq[idx] = pkt.seq
                            var pwr = 0.0
                            val nSamp = pkt.iqI.size
                            for (k in 0 until nSamp) {
                                val c = C64(pkt.iqI[k] / 127.0, pkt.iqQ[k] / 127.0)
                                pwr += c.norm2()
                                iqBufs[idx].add(c)
                            }
                            if (iqBufs[idx].size > 1024) {
                                iqBufs[idx].subList(0, iqBufs[idx].size - 512).clear()
                            }
                            val rms = kotlin.math.sqrt(pwr / nSamp.coerceAtLeast(1)).toFloat()
                            nt = nt.copy(
                                packets = nt.packets + 1,
                                drops = nt.drops + dropsAdd,
                                rms = 0.7f * nt.rms + 0.3f * rms,
                                pntFix = pkt.pntFix,
                                pntSats = pkt.pntSats,
                                agcFixed = pkt.agcFixed,
                                clipped = pkt.clipped,
                                clipCount = nt.clipCount + if (pkt.clipped) 1 else 0,
                                battPct = pkt.battPct,
                            )
                        }
                        nodeTels[idx] = nt
                    }

                    // Run DSP once all currently-streaming nodes have >= blkLen samples (or on ready subset
                    // after >= max(2*blkLen, 128) samples so a single 64-sample BFP4 packet doesn't trigger
                    // premature partial-array DSP before peer packets arrive).
                    val partialThreshold = maxOf(blkLen * 2, 128)
                    val readyIndices = (0 until m).filter { iqBufs[it].size >= blkLen }
                    if (readyIndices.size == m) {
                        val blk = List(m) { k ->
                            val slice = iqBufs[k].subList(0, blkLen).toList()
                            iqBufs[k].subList(0, blkLen).clear()
                            slice
                        }
                        val (comb, pcm) = dsp.processBlock(blk, fs, 24_000)
                        pushSpec(blk[0], comb)
                        audio.write(pcm)
                    } else if (readyIndices.isNotEmpty() && iqBufs[readyIndices[0]].size >= partialThreshold) {
                        // Partial nodes online: run full DSP (including Ref Lock!) on the ready subset
                        val blk = readyIndices.map { k ->
                            val slice = iqBufs[k].subList(0, blkLen).toList()
                            iqBufs[k].subList(0, blkLen).clear()
                            slice
                        }
                        val (comb, pcm) = dsp.processBlock(blk, fs, 24_000)
                        pushSpec(blk[0], comb)
                        audio.write(pcm)
                    }

                    val xyz = dsp.elementsXyz()
                    for (k in 0 until minOf(nodeTels.size, xyz.size)) {
                        nodeTels[k] = nodeTels[k].copy(zM = xyz[k].z)
                    }
                }

                if (now - lastUiPublishMs >= 60) {
                    lastUiPublishMs = now
                    publishSnapshot()
                }
                Thread.sleep(15)
            }
        }
    }

    private fun pushSpec(refSamples: List<C64>, combSamples: List<C64>) {
        specRefHistory.addAll(refSamples)
        specCombHistory.addAll(combSamples)
        if (specRefHistory.size > 256) specRefHistory.subList(0, specRefHistory.size - 256).clear()
        if (specCombHistory.size > 256) specCombHistory.subList(0, specCombHistory.size - 256).clear()
        if (specCombHistory.size >= 64) {
            specRefDb = powerSpectrumDb(specRefHistory, 256)
            specCombDb = powerSpectrumDb(specCombHistory, 256)
        }
    }

    private fun buildSnapshot(): ArraySnapshot = synchronized(dspLock) {
        ArraySnapshot(
            isLive = isLive,
            freqHz = freqHz,
            centerHz = centerHz,
            rateHz = rateHz,
            agcLevel = agcLevel,
            mode = dsp.mode,
            polarMode = dsp.polarMode,
            mrcTarget = dsp.mrcTarget,
            layout = dsp.layout,
            mode3d = dsp.mode3d,
            steerAzDeg = dsp.steerAzDeg,
            steerElDeg = dsp.steerElDeg,
            nullAzDeg = dsp.nullAzDeg,
            nullElDeg = dsp.nullElDeg,
            manualPhaseDeg = dsp.manualPhaseDeg,
            manualGainDb = dsp.manualGainDb,
            spacingM = dsp.spacingM,
            cwOffsetHz = dsp.cwOffsetHz,
            cwPitchHz = dsp.cwPitchHz,
            refTrack = dsp.refTrack,
            refOffsetHz = dsp.refOffsetHz,
            refLocked = dsp.refLocked,
            calSnrDb = dsp.calSnrDb,
            calDfHz0 = dsp.calDfHz.getOrElse(0) { 0.0 },
            calDfHz = dsp.calDfHz.copyOf(),
            calPhaseDeg = DoubleArray(dsp.calPhaseRad.size) { Math.toDegrees(dsp.calPhaseRad[it]) },
            calSnrPerNode = dsp.calSnrPerNode.copyOf(),
            hasStaticCal = dsp.hasStaticCal(),
            floorDeltaDb = dsp.floorDeltaDb,
            sigAz = dsp.sigAz,
            patternDb = dsp.patternDb.copyOf(),
            rdfNorm = dsp.rdfNorm.copyOf(),
            elPatternDb = dsp.elPatternDb.copyOf(),
            elRdfNorm = dsp.elRdfNorm.copyOf(),
            specRefDb = specRefDb.copyOf(),
            specCombDb = specCombDb.copyOf(),
            elementsXyz = dsp.elementsXyz(),
            effectiveSpacingM = dsp.effectiveSpacingM(),
            effectiveDzM = dsp.effectiveDzM(),
            nodes = nodeTels.toList(),
            beaconStatus = beacon.status,
            beaconHealth = when {
                !beacon.enabled -> LinkHealth.STANDBY
                beacon.isTransmitting && beacon.txMbps > 0.2f -> LinkHealth.ONLINE
                beacon.isTransmitting || beacon.findDevice() != null -> LinkHealth.RECOVERING
                else -> LinkHealth.OFFLINE
            },
            beaconEnabled = beacon.enabled,
            beaconFreqHz = beacon.currentFreqHz,
            beaconVgaDb = beacon.vgaDb,
            beaconTxMbps = beacon.txMbps,
            beaconTrimHz = beacon.txTrimHz,
            beaconPpm = beaconPpm,
            beaconHunting = beaconHunting,
            huntStatus = huntStatus,
            audioMuted = audio.muted,
            expectedFwBuild = expectedFwBuild,
            remoteUrls = remoteUrlsProvider?.invoke() ?: emptyList(),
        )
    }

    private fun publishSnapshot() {
        val snap = buildSnapshot()
        if (snap.refLocked != prevRefLocked) {
            prevRefLocked = snap.refLocked
            if (snap.refLocked) {
                recordEvent("Ref Lock ACQUIRED (${"%.1f".format(snap.calSnrDb)} dB, df0=${"%+.1f".format(snap.calDfHz0)} Hz)")
            } else if (snap.refTrack) {
                recordEvent("Ref Lock lost (${"%.1f".format(snap.calSnrDb)} dB)")
            }
        }
        snapshot = snap
        onSnapshot?.invoke(snap)
    }
}
