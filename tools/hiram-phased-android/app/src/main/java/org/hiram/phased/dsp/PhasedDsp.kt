package org.hiram.phased.dsp

import kotlin.math.*

/** Double-precision complex number matching desktop `tools/hiram-phased/src/dsp.rs`. */
data class C64(val re: Double = 0.0, val im: Double = 0.0) {
    fun conj(): C64 = C64(re, -im)
    fun norm2(): Double = re * re + im * im
    fun abs(): Double = sqrt(norm2())
    fun arg(): Double = atan2(im, re)
    operator fun plus(o: C64): C64 = C64(re + o.re, im + o.im)
    operator fun minus(o: C64): C64 = C64(re - o.re, im - o.im)
    operator fun times(o: C64): C64 = C64(re * o.re - im * o.im, re * o.im + im * o.re)
    operator fun div(o: C64): C64 {
        val d = max(o.norm2(), 1e-18)
        return (this * o.conj()).scale(1.0 / d)
    }
    fun scale(s: Double): C64 = C64(re * s, im * s)

    companion object {
        val ZERO = C64(0.0, 0.0)
        val ONE = C64(1.0, 0.0)
        fun fromPolar(r: Double, theta: Double): C64 = C64(r * cos(theta), r * sin(theta))
    }
}

data class Vec3(val x: Double, val y: Double, val z: Double)

enum class ArrayLayout(val label: String) {
    Line("Line (E-W)"),
    Polygon("Polygon / Circle"),
    Gps("GPS Survey"),
}

enum class PolarMode { Beam, Null }

enum class MrcTarget(val label: String) {
    Cursor("Cursor Lock"),
    Azimuth("Azimuth Lock"),
}

enum class CombineMode(val label: String, val shortLabel: String) {
    Manual("Manual NCC-2", "Manual"),
    AutoNull("Auto-Null (MVDR)", "Auto-Null"),
    SteerNull("Steer+Null (MVDR)", "Steer+Null"),
    Mrc("MRC", "MRC"),
    RadioA("Radio A", "Rad A"),
    RadioB("Radio B", "Rad B"),
}

sealed class SignalAzimuth {
    data class Unambiguous(val deg: Float) : SignalAzimuth()
    data class MirrorPair(val deg1: Float, val deg2: Float) : SignalAzimuth()
}

/** Gauss-Jordan matrix inversion with partial pivoting for small N x N complex Hermitian matrices. */
fun invertComplexMatrix(mat: Array<Array<C64>>): Array<Array<C64>> {
    val n = mat.size
    val a = Array(n) { i -> Array(n) { j -> mat[i][j] } }
    val inv = Array(n) { i -> Array(n) { j -> if (i == j) C64.ONE else C64.ZERO } }

    for (col in 0 until n) {
        var piv = col
        var best = a[col][col].norm2()
        for (row in (col + 1) until n) {
            val v = a[row][col].norm2()
            if (v > best) {
                best = v
                piv = row
            }
        }
        if (piv != col) {
            val ta = a[col]; a[col] = a[piv]; a[piv] = ta
            val ti = inv[col]; inv[col] = inv[piv]; inv[piv] = ti
        }
        val diag = a[col][col]
        if (diag.norm2() < 1e-18) continue
        for (j in 0 until n) {
            a[col][j] = a[col][j] / diag
            inv[col][j] = inv[col][j] / diag
        }
        for (row in 0 until n) {
            if (row == col) continue
            val factor = a[row][col]
            if (factor.norm2() < 1e-24) continue
            for (j in 0 until n) {
                a[row][j] = a[row][j] - factor * a[col][j]
                inv[row][j] = inv[row][j] - factor * inv[col][j]
            }
        }
    }
    return inv
}

/** In-place iterative radix-2 Cooley-Tukey FFT (`buf.size` must be a power of two). */
fun fftInPlace(buf: Array<C64>) {
    val n = buf.size
    var j = 0
    for (i in 1 until n) {
        var bit = n shr 1
        while ((j and bit) != 0) {
            j = j xor bit
            bit = bit shr 1
        }
        j = j xor bit
        if (i < j) {
            val tmp = buf[i]; buf[i] = buf[j]; buf[j] = tmp
        }
    }
    var len = 2
    while (len <= n) {
        val ang = -2.0 * PI / len.toDouble()
        val wlen = C64(cos(ang), sin(ang))
        var i = 0
        while (i < n) {
            var w = C64.ONE
            val half = len shr 1
            for (k in 0 until half) {
                val u = buf[i + k]
                val v = buf[i + k + half] * w
                buf[i + k] = u + v
                buf[i + k + half] = u - v
                w *= wlen
            }
            i += len
        }
        len = len shl 1
    }
}

/** Shifted Hann-windowed power spectrum in dBFS (DC in center, length = `nFft`). */
fun powerSpectrumDb(samples: List<C64>, nFft: Int = 256): FloatArray {
    val buf = Array(nFft) { C64.ZERO }
    val take = min(samples.size, nFft)
    val start = max(0, samples.size - take)
    val denomW = max(2, take) - 1
    for (i in 0 until take) {
        val w = 0.5 * (1.0 - cos(2.0 * PI * i.toDouble() / denomW.toDouble()))
        buf[i] = samples[start + i].scale(w)
    }
    fftInPlace(buf)
    val out = FloatArray(nFft) { -120f }
    val norm = max(1, take).toDouble() * 0.5
    val half = nFft / 2
    for (k in 0 until nFft) {
        val src = (k + half) % nFft
        val mag = buf[src].abs() / norm
        out[k] = (20.0 * log10(mag + 1e-7)).toFloat()
    }
    return out
}

/** HDOP-weighted running 2D/3D ENU GPS array survey matching desktop `hiram-phased`. */
class GpsSurvey(nNodes: Int = 5) {
    private var wLat = DoubleArray(nNodes)
    private var wLon = DoubleArray(nNodes)
    private var wHoriz = DoubleArray(nNodes)
    private var wAlt = DoubleArray(nNodes)
    private var wVert = DoubleArray(nNodes)

    fun reset(nNodes: Int) {
        wLat = DoubleArray(nNodes)
        wLon = DoubleArray(nNodes)
        wHoriz = DoubleArray(nNodes)
        wAlt = DoubleArray(nNodes)
        wVert = DoubleArray(nNodes)
    }

    fun pushFix(idx: Int, kind: Int, sats: Int, hdopX10: Int, latDeg: Double, lonDeg: Double, altM: Double?) {
        if (idx < 0 || idx >= wLat.size || kind < 2) return
        val hdop = (if (hdopX10 in 5..200) hdopX10 / 10.0 else 2.5)
        val w = 1.0 / (hdop * hdop)
        wLat[idx] += latDeg * w
        wLon[idx] += lonDeg * w
        wHoriz[idx] += w
        if (altM != null && kind >= 3 && sats >= 5 && (hdopX10 == 0 || hdopX10 <= 35)) {
            wAlt[idx] += altM * w
            wVert[idx] += w
        }
    }

    /** Returns ENU `(east_m, north_m, up_m)` centered on the array centroid once >= 2 nodes have fixes. */
    fun computeEnu3d(): List<Vec3>? {
        val n = wLat.size
        var validCount = 0
        var sumLat = 0.0
        var sumLon = 0.0
        var sumAlt = 0.0
        var altCount = 0
        val lats = DoubleArray(n)
        val lons = DoubleArray(n)
        val alts = DoubleArray(n)
        val hasFix = BooleanArray(n)
        val hasAlt = BooleanArray(n)

        for (i in 0 until n) {
            if (wHoriz[i] > 0.0) {
                lats[i] = wLat[i] / wHoriz[i]
                lons[i] = wLon[i] / wHoriz[i]
                hasFix[i] = true
                sumLat += lats[i]
                sumLon += lons[i]
                validCount++
                if (wVert[i] > 0.0) {
                    alts[i] = wAlt[i] / wVert[i]
                    hasAlt[i] = true
                    sumAlt += alts[i]
                    altCount++
                }
            }
        }
        if (validCount < 2) return null
        val lat0 = sumLat / validCount
        val lon0 = sumLon / validCount
        val alt0 = if (altCount > 0) sumAlt / altCount else 0.0
        val mPerDegLat = 111_132.92
        val mPerDegLon = 111_412.84 * cos(Math.toRadians(lat0))
        return List(n) { i ->
            if (hasFix[i]) {
                Vec3(
                    x = (lons[i] - lon0) * mPerDegLon,
                    y = (lats[i] - lat0) * mPerDegLat,
                    z = if (hasAlt[i]) alts[i] - alt0 else 0.0,
                )
            } else {
                Vec3(0.0, 0.0, 0.0)
            }
        }
    }
}

/**
 * General N-element (`1..=8`) phased-array DSP engine, exact Kotlin port of
 * `tools/hiram-phased/src/dsp.rs` (2D & 3D ENU steering, MVDR Auto-Null / Steer+Null,
 * Capon RDF, MRC, 3D slant-range calibration, ref-beacon lock, and CW audio demodulator).
 */
class PhasedDsp(nAntInit: Int = 5) {
    var nAnt: Int = nAntInit.coerceIn(1, 8)
        private set
    var noiseSense: BooleanArray = BooleanArray(nAnt)
    var mode: CombineMode = CombineMode.SteerNull
    var polarMode: PolarMode = PolarMode.Beam
    var mrcTarget: MrcTarget = MrcTarget.Cursor
    var layout: ArrayLayout = if (nAnt >= 3) ArrayLayout.Polygon else ArrayLayout.Line
    var manualPhaseDeg: Double = 0.0
    var manualGainDb: Double = 0.0
    var steerAzDeg: Double = 45.0
    var steerElDeg: Double = 15.0
    var nullAzDeg: Double = 155.0
    var nullElDeg: Double = 0.0
    var spacingM: Double = 14.0
    var mode3d: Boolean = false // Default OFF: 2D parity until explicitly flipped ON
    var gpsXyz: List<Vec3>? = null
    var zOverrideM: Array<Double?> = arrayOfNulls(nAnt)
    var beaconXyz: Vec3? = null
    var staticCalRad: DoubleArray = DoubleArray(nAnt)
    var freqHz: Double = 14_030_000.0
    var cwOffsetHz: Double = 35.0
    var cwPitchHz: Double = 700.0
    var refTrack: Boolean = false
    var refOffsetHz: Double = -60.0

    // Live outputs
    var calDfHz: DoubleArray = DoubleArray(nAnt)
    var calPhaseRad: DoubleArray = DoubleArray(nAnt)
    var calSnrPerNode: DoubleArray = DoubleArray(nAnt)
    var calSnrDb: Double = 0.0
    var refLocked: Boolean = false
    /** When true (during Auto-Find Beacon sweep), scan the entire Nyquist passband; otherwise ±35 Hz around refOffsetHz. */
    var refWideSearch: Boolean = false
    val patternDb = FloatArray(72)
    val rdfNorm = FloatArray(72)
    val elPatternDb = FloatArray(19)
    val elRdfNorm = FloatArray(19)
    var floorDeltaDb: Float = 0f
    var sigAz: SignalAzimuth? = null

    private var nbPhase: Double = 0.0
    private var nbLpf: Array<C64> = Array(nAnt) { C64.ZERO }
    internal var nbR0k: Array<C64> = Array(nAnt) { C64.ONE }
    private var refHist: Array<ArrayList<C64>> = Array(nAnt) { ArrayList(128) }
    private var cwPhase: Double = 0.0
    private var cwLpfRe: Double = 0.0
    private var cwLpfIm: Double = 0.0
    private var agcRms: Double = 0.05
    private var simT: Double = 0.0
    private var simRng: Long = 0x123456789ABCDEF0L

    fun setNAnt(newN: Int) {
        val n = newN.coerceIn(1, 8)
        if (nAnt != n) {
            nAnt = n
            noiseSense = BooleanArray(n)
            calDfHz = DoubleArray(n)
            calPhaseRad = DoubleArray(n)
            calSnrPerNode = DoubleArray(n)
            staticCalRad = DoubleArray(n)
            nbLpf = Array(n) { C64.ZERO }
            nbR0k = Array(n) { C64.ONE }
            refHist = Array(n) { ArrayList(128) }
            zOverrideM = arrayOfNulls(n)
            gpsXyz = null
            if (n >= 3 && layout == ArrayLayout.Line) {
                layout = ArrayLayout.Polygon
            }
        }
    }

    fun setNoiseSense(idx: Int, on: Boolean) {
        if (idx in 1 until noiseSense.size) {
            noiseSense[idx] = on
        }
    }

    fun calibrateKnownXyz(calX: Double, calY: Double, calZ: Double) {
        val xyz = elementsXyz()
        val active = activeArrayIndices()
        if (active.size < 2) return
        val lambda = 299_792_458.0 / max(freqHz, 100_000.0)
        val calPos = Vec3(calX, calY, if (mode3d) calZ else 0.0)
        val d0 = slantDist(xyz[active[0]], calPos)
        for (idx in 1 until active.size) {
            val k = active[idx]
            if (k >= nbR0k.size || k >= staticCalRad.size) continue
            val dk = slantDist(xyz[k], calPos)
            val expPhi = -2.0 * PI * (dk - d0) / lambda
            val meas = nbR0k[k].conj().arg()
            var diff = staticCalRad[k] + (meas - expPhi)
            while (diff > PI) diff -= 2.0 * PI
            while (diff < -PI) diff += 2.0 * PI
            staticCalRad[k] = diff
        }
    }

    fun clearStaticCal() {
        staticCalRad.fill(0.0)
    }

    /** Clear rolling Ref-Lock IQ history after retune/beacon jump so stale pre-retune samples don't smear SNR. */
    fun resetRefHistory() {
        for (buf in refHist) buf.clear()
    }

    fun hasStaticCal(): Boolean = staticCalRad.any { abs(it) > 1e-4 }

    fun activeArrayIndices(): List<Int> {
        val out = (0 until nAnt).filter { !noiseSense.getOrElse(it) { false } }
        return if (out.isEmpty()) listOf(0) else out
    }

    fun elementsXyz(): List<Vec3> {
        val n = max(1, nAnt)
        val xy: List<Pair<Double, Double>> = if (layout == ArrayLayout.Gps && gpsXyz?.size == n) {
            gpsXyz!!.map { it.x to it.y }
        } else {
            nominalXy(n)
        }
        return List(n) { k ->
            val z = when {
                !mode3d -> 0.0
                zOverrideM.getOrNull(k) != null -> zOverrideM[k]!!
                layout == ArrayLayout.Gps -> gpsXyz?.getOrNull(k)?.z ?: 0.0
                else -> 0.0
            }
            Vec3(xy[k].first, xy[k].second, z)
        }
    }

    private fun nominalXy(n: Int): List<Pair<Double, Double>> {
        val active = activeArrayIndices()
        val m = max(1, active.size)
        val d = spacingM
        val activeCoords: List<Pair<Double, Double>> = when (layout) {
            ArrayLayout.Line, ArrayLayout.Gps -> {
                val half = (m - 1) * 0.5
                List(m) { k -> ((k - half) * d) to 0.0 }
            }
            ArrayLayout.Polygon -> when (m) {
                1 -> listOf(0.0 to 0.0)
                2 -> listOf((-d * 0.5) to 0.0, (d * 0.5) to 0.0)
                3 -> {
                    val r = d / sqrt(3.0)
                    List(3) { k ->
                        val ang = k * 2.0 * PI / 3.0
                        (r * sin(ang)) to (r * cos(ang))
                    }
                }
                4 -> {
                    val h = d * 0.5
                    listOf((-h) to h, h to h, h to (-h), (-h) to (-h))
                }
                else -> {
                    val r = d * 0.5
                    List(m) { k ->
                        val ang = k * 2.0 * PI / m.toDouble()
                        (r * sin(ang)) to (r * cos(ang))
                    }
                }
            }
        }
        val out = MutableList(n) { 0.0 to 0.0 }
        active.forEachIndexed { pos, elemIdx ->
            out[elemIdx] = activeCoords[pos]
        }
        return out
    }

    fun effectiveDzM(): Double {
        if (!mode3d) return 0.0
        val xyz = elementsXyz()
        val active = activeArrayIndices()
        if (active.size < 2) return 0.0
        var minZ = Double.POSITIVE_INFINITY
        var maxZ = Double.NEGATIVE_INFINITY
        for (idx in active) {
            val z = xyz[idx].z
            if (z < minZ) minZ = z
            if (z > maxZ) maxZ = z
        }
        return max(0.0, maxZ - minZ)
    }

    fun effectiveSpacingM(): Double {
        val xyz = elementsXyz()
        val active = activeArrayIndices()
        if (active.size < 2) return 0.0
        var maxD = 0.0
        for (i in active.indices) {
            for (j in (i + 1) until active.size) {
                val a = xyz[active[i]]
                val b = xyz[active[j]]
                val d = hypot(b.x - a.x, b.y - a.y)
                if (d > maxD) maxD = d
            }
        }
        return maxD
    }

    fun steeringVec(azDeg: Double, elDeg: Double): Array<C64> {
        val xyz = elementsXyz()
        val active = activeArrayIndices()
        val ref = xyz[active[0]]
        val lambda = 299_792_458.0 / max(freqHz, 100_000.0)
        val az = Math.toRadians(azDeg)
        val el = if (mode3d) Math.toRadians(elDeg.coerceIn(0.0, 90.0)) else 0.0
        val sa = sin(az); val ca = cos(az)
        val se = sin(el); val ce = cos(el)
        return Array(xyz.size) { k ->
            if (noiseSense.getOrElse(k) { false }) {
                C64.ZERO
            } else {
                val p = xyz[k]
                val proj = ((p.x - ref.x) * sa + (p.y - ref.y) * ca) * ce + (p.z - ref.z) * se
                C64.fromPolar(1.0, 2.0 * PI * proj / lambda)
            }
        }
    }

    fun genSimBlock(nSamples: Int, fs: Double): List<List<C64>> {
        val n = max(1, nAnt)
        val aDx = steeringVec(45.0, if (mode3d) 15.0 else 0.0)
        val aQrm1 = steeringVec(if (mode3d) 45.0 else 155.0, 0.0)
        val aQrm2 = steeringVec(290.0, if (mode3d) 70.0 else 0.0)
        val out = List(n) { ArrayList<C64>(nSamples) }
        val dt = 1.0 / fs
        for (i in 0 until nSamples) {
            val t = simT
            simT += dt
            val slot = ((t * 7.0).toLong()) % 24L
            val key = slot in 0..2 || slot == 4L || slot in 6..8 || slot == 10L || slot in 14..16 || slot in 18..20 || slot == 22L
            val dx = C64.fromPolar(if (key) 0.14 else 0.0, 2.0 * PI * 35.0 * t)
            val qrm1 = C64.fromPolar(0.36, 2.0 * PI * -110.0 * t)
            val qrm2 = C64.fromPolar(0.26, 2.0 * PI * 140.0 * t)
            val refSig = if (refTrack) C64.fromPolar(0.22, 2.0 * PI * refOffsetHz * t) else C64.ZERO
            for (k in 0 until n) {
                val refPh = C64.fromPolar(1.0, 0.37 * k.toDouble())
                val noise = nextNoise(0.03)
                val isAux = noiseSense.getOrElse(k) { false }
                val s = if (isAux) {
                    dx.scale(0.05) + qrm1.scale(2.2) + qrm2.scale(1.8) + refSig * refPh + noise
                } else {
                    dx * aDx[k] + qrm1 * aQrm1[k] + qrm2 * aQrm2[k] + refSig * refPh + noise
                }
                out[k].add(s)
            }
        }
        return out
    }

    private fun nextNoise(sigma: Double): C64 {
        fun u(): Double {
            simRng = simRng * 6364136223846793005L + 1L
            val v = (simRng ushr 33).toDouble() / 4294967295.0
            return v * 2.0 - 1.0
        }
        return C64(u() * sigma, u() * sigma)
    }

    /** Combine N aligned IQ channels and return `(combinedIq, demodAudioAtOutRate)`. */
    fun processBlock(xRaw: List<List<C64>>, fs: Double, outRate: Int = 24_000): Pair<List<C64>, FloatArray> {
        val m = xRaw.size
        if (m == 0) return emptyList<C64>() to FloatArray(0)
        if (m != nAnt) setNAnt(m)
        val n = xRaw.minOf { it.size }
        if (n == 0) return emptyList<C64>() to FloatArray(0)

        // 1. Optional Ref-Beacon narrowband coherent phase lock
        val x = Array(m) { Array(n) { C64.ZERO } }
        for (i in 0 until n) x[0][i] = xRaw[0][i]

        if (refTrack && m >= 1) {
            // Rolling 128-sample per-channel coherent integration gives +6 dB higher SNR and 4x finer
            // frequency resolution at 250 sps (32-sample blocks) while preserving exact block-start phase.
            val halfSpan = fs * 0.46
            val lockFreqs = DoubleArray(m) { refOffsetHz }
            val sumRef = Array(m) { C64.ZERO }
            var minSnr = 45.0
            val refWinMax = 128

            for (k in 0 until m) {
                val h = refHist[k]
                h.addAll(xRaw[k])
                if (h.size > refWinMax) {
                    h.subList(0, h.size - refWinMax).clear()
                }
            }

            fun evalFreq(ch: List<C64>, candHz: Double, originIdx: Int): Triple<C64, Double, Double> {
                val len = ch.size
                val invL = 1.0 / len.toDouble()
                var re = 0.0; var im = 0.0; var pTot = 0.0
                val step = -2.0 * PI * candHz / fs
                for (i in 0 until len) {
                    val ang = step * (i - originIdx).toDouble()
                    val c = cos(ang); val s = sin(ang)
                    val s0 = ch[i]
                    re += s0.re * c - s0.im * s
                    im += s0.re * s + s0.im * c
                    pTot += s0.norm2()
                }
                val sum = C64(re, im)
                val refPwr = (sum.norm2()) * invL * invL
                val remPwr = max(pTot * invL - refPwr, 1e-9)
                val snrDb = (10.0 * log10((refPwr * len) / remPwr + 1e-6)).coerceIn(0.0, 45.0)
                return Triple(sum, sum.norm2(), snrDb)
            }

            for (k in 0 until m) {
                val ch = refHist[k]
                val originIdx = max(0, ch.size - n)
                var bestFreq = refOffsetHz.coerceIn(-halfSpan, halfSpan)
                var bestSum = C64.ZERO
                var bestMag2 = -1.0
                var bestSnr = 0.0

                // Pass 1: Local search within ±45 Hz of nominal refOffsetHz (2 Hz step)
                var df = -45.0
                while (df <= 45.0) {
                    val cand = (refOffsetHz + df).coerceIn(-halfSpan, halfSpan)
                    val (sum, mag2, snr) = evalFreq(ch, cand, originIdx)
                    if (mag2 > bestMag2) {
                        bestMag2 = mag2; bestFreq = cand; bestSum = sum; bestSnr = snr
                    }
                    df += 2.0
                }

                // Pass 2: During Auto-Find Beacon sweep (or when wide search is requested), scan full passband
                // (excluding ±14 Hz around cwOffsetHz) to locate a carrier with large HackRF/SI4732 crystal offset.
                if (refWideSearch) {
                    bestMag2 = -1.0
                    var f = -halfSpan
                    while (f <= halfSpan) {
                        if (abs(f - cwOffsetHz) >= 14.0) {
                            val (sum, mag2, snr) = evalFreq(ch, f, originIdx)
                            if (mag2 > bestMag2) {
                                bestMag2 = mag2; bestFreq = f; bestSum = sum; bestSnr = snr
                            }
                        }
                        f += 3.0
                    }
                }

                // Pass 3: Fine ±2.5 Hz refinement (0.5 Hz step) for accurate frequency + phase alignment
                val coarse = bestFreq
                var fine = -2.5
                while (fine <= 2.5) {
                    val cand = (coarse + fine).coerceIn(-halfSpan, halfSpan)
                    val (sum, mag2, snr) = evalFreq(ch, cand, originIdx)
                    if (mag2 > bestMag2) {
                        bestMag2 = mag2; bestFreq = cand; bestSum = sum; bestSnr = snr
                    }
                    fine += 0.5
                }

                lockFreqs[k] = bestFreq
                calDfHz[k] = bestFreq - refOffsetHz
                calSnrPerNode[k] = bestSnr
                sumRef[k] = bestSum
                if (bestSnr < minSnr) minSnr = bestSnr
            }

            calSnrDb = 0.70 * calSnrDb + 0.30 * minSnr
            if (calSnrDb >= 8.0) refLocked = true else if (calSnrDb < 4.5) refLocked = false

            val xyz = elementsXyz()
            val lambda = 299_792_458.0 / max(freqHz, 100_000.0)
            for (k in 1 until m) {
                if (refLocked) {
                    val phErr = (sumRef[k] * sumRef[0].conj()).arg()
                    val geoPhi = beaconXyz?.let { b ->
                        val bPos = Vec3(b.x, b.y, if (mode3d) b.z else 0.0)
                        val d0 = slantDist(xyz[0], bPos)
                        val dk = slantDist(xyz[k], bPos)
                        -2.0 * PI * (dk - d0) / lambda
                    } ?: 0.0
                    calPhaseRad[k] = phErr - geoPhi
                }
                val relDf = if (refLocked) (lockFreqs[k] - lockFreqs[0]) else 0.0
                val totalCorr = calPhaseRad[k] + staticCalRad.getOrElse(k) { 0.0 }
                val step = -2.0 * PI * relDf / fs
                for (i in 0 until n) {
                    val corr = C64.fromPolar(1.0, step * i.toDouble() - totalCorr)
                    x[k][i] = xRaw[k][i] * corr
                }
            }
        } else {
            refLocked = false
            calSnrDb = 0.0
            calSnrPerNode.fill(0.0)
            resetRefHistory()
            for (k in 1 until m) {
                val sc = staticCalRad.getOrElse(k) { 0.0 }
                if (abs(sc) > 1e-4) {
                    val corr = C64.fromPolar(1.0, -sc)
                    for (i in 0 until n) x[k][i] = xRaw[k][i] * corr
                } else {
                    for (i in 0 until n) x[k][i] = xRaw[k][i]
                }
            }
        }

        // 2. Narrowband cursor cross-correlation (~45 Hz) around cwOffsetHz
        val nbAlpha = (2.0 * PI * 45.0 / fs).coerceIn(0.02, 0.5)
        val dphiNb = -2.0 * PI * cwOffsetHz / fs
        val r0kBlk = Array(m) { C64.ZERO }
        val pkNb = DoubleArray(m)
        for (i in 0 until n) {
            nbPhase = (nbPhase + dphiNb) % (2.0 * PI)
            val mix = C64.fromPolar(1.0, nbPhase)
            for (k in 0 until m) {
                val sk = x[k][i] * mix
                nbLpf[k] = nbLpf[k] + (sk - nbLpf[k]).scale(nbAlpha)
                pkNb[k] += nbLpf[k].norm2()
            }
            val c0 = nbLpf[0]
            for (k in 0 until m) {
                r0kBlk[k] = r0kBlk[k] + c0 * nbLpf[k].conj()
            }
        }
        for (k in 0 until m) {
            nbR0k[k] = nbR0k[k].scale(0.75) + r0kBlk[k].scale(0.25)
        }

        // Signal azimuth estimate (active outdoor nodes only)
        val active = activeArrayIndices()
        val activeM = active.size
        val nbCoh = if (activeM >= 2) {
            val k1 = active[1]
            r0kBlk[k1].abs() / sqrt(pkNb[0] * pkNb[k1] + 1e-12)
        } else 0.0

        sigAz = if (activeM >= 2 && nbCoh > 0.25) {
            if (activeM >= 3 && layout != ArrayLayout.Line) {
                val vNb = Array(m) { k ->
                    if (k == 0) C64.ONE else nbR0k[k].conj().scale(1.0 / max(nbR0k[k].abs(), 1e-12))
                }
                var bestAz = 0f
                var bestScore = -1.0
                for (deg in 0 until 360) {
                    val a = steeringVec(deg.toDouble(), steerElDeg)
                    var ip = C64.ZERO
                    for (k in active) ip += a[k].conj() * vNb[k]
                    val sc = ip.norm2()
                    if (sc > bestScore) {
                        bestScore = sc
                        bestAz = deg.toFloat()
                    }
                }
                SignalAzimuth.Unambiguous(bestAz)
            } else {
                val k1 = active[1]
                val dphi10 = nbR0k[k1].conj().arg()
                val xyz = elementsXyz()
                val dx = xyz[k1].x - xyz[active[0]].x
                val dy = xyz[k1].y - xyz[active[0]].y
                val d = hypot(dx, dy)
                val lambda = 299_792_458.0 / max(freqHz, 100_000.0)
                val kd = 2.0 * PI * d / lambda
                if (kd > 1e-3) {
                    val u = (dphi10 / kd).coerceIn(-1.0, 1.0)
                    val alpha = atan2(dx, dy)
                    val delta = acos(u)
                    fun normDeg(rad: Double): Float {
                        var deg = Math.toDegrees(rad) % 360.0
                        if (deg < 0.0) deg += 360.0
                        return deg.toFloat()
                    }
                    SignalAzimuth.MirrorPair(normDeg(alpha - delta), normDeg(alpha + delta))
                } else null
            }
        } else null

        // 3. Build N x N Hermitian covariance R + diagonal loading & invert
        val rMat = Array(m) { Array(m) { C64.ZERO } }
        val invN = 1.0 / n.toDouble()
        for (i in 0 until m) {
            for (j in 0 until m) {
                var accRe = 0.0; var accIm = 0.0
                for (t in 0 until n) {
                    val xi = x[i][t]; val xj = x[j][t]
                    accRe += xi.re * xj.re + xi.im * xj.im
                    accIm += xi.im * xj.re - xi.re * xj.im
                }
                rMat[i][j] = C64(accRe * invN, accIm * invN)
            }
            rMat[i][i] = C64(rMat[i][i].re + 1e-4, rMat[i][i].im)
        }
        val rInv = invertComplexMatrix(rMat)

        // 4. Compute combining weights w
        val w = Array(m) { C64.ZERO }
        when (mode) {
            CombineMode.RadioA -> w[0] = C64.ONE
            CombineMode.RadioB -> w[min(1, m - 1)] = C64.ONE
            CombineMode.Manual -> {
                val g = 10.0.pow(manualGainDb / 20.0)
                val aNull = steeringVec(nullAzDeg, nullElDeg)
                w[0] = C64.ONE
                for (k in 1 until m) {
                    val ph = if (polarMode == PolarMode.Null) {
                        -aNull[k].arg() + PI + Math.toRadians(manualPhaseDeg)
                    } else {
                        Math.toRadians(manualPhaseDeg) * k.toDouble()
                    }
                    w[k] = C64.fromPolar(g, ph)
                }
            }
            CombineMode.Mrc -> when (mrcTarget) {
                MrcTarget.Cursor -> {
                    for (k in 0 until m) {
                        w[k] = if (noiseSense.getOrElse(k) { false }) C64.ZERO else C64.fromPolar(1.0, nbR0k[k].arg())
                    }
                }
                MrcTarget.Azimuth -> {
                    val a = steeringVec(steerAzDeg, steerElDeg)
                    for (k in 0 until m) w[k] = a[k].conj()
                }
            }
            CombineMode.AutoNull, CombineMode.SteerNull -> {
                val s = if (mode == CombineMode.SteerNull) {
                    steeringVec(steerAzDeg, steerElDeg)
                } else {
                    Array(m) { if (it == 0) C64.ONE else C64.ZERO }
                }
                for (i in 0 until m) {
                    var sum = C64.ZERO
                    for (j in 0 until m) sum += rInv[i][j] * s[j]
                    w[i] = sum.conj()
                }
            }
        }
        val wNorm = max(sqrt(w.sumOf { it.norm2() }), 1e-6)
        for (k in 0 until m) w[k] = w[k].scale(1.0 / wNorm)

        // 5. Azimuth pattern (72 bins @ 5°) & optional Elevation cut (19 bins @ 5°, 0..90°)
        fun evalDir(a: Array<C64>): Pair<Double, Double> {
            var resp = C64.ZERO
            for (i in 0 until m) resp += w[i] * a[i]
            var denom = 0.0
            for (i in 0 until m) {
                var rowS = C64.ZERO
                for (j in 0 until m) rowS += rInv[i][j] * a[j]
                denom += (a[i].conj() * rowS).re
            }
            return resp.abs() to log10(1.0 / max(denom, 1e-9))
        }

        val patRaw = DoubleArray(72)
        val rdfRaw = DoubleArray(72)
        var patMax = 1e-6
        var rdfMin = Double.POSITIVE_INFINITY
        var rdfMax = Double.NEGATIVE_INFINITY
        for (k in 0 until 72) {
            val (rAbs, pCap) = evalDir(steeringVec(k * 5.0, steerElDeg))
            patRaw[k] = rAbs
            if (rAbs > patMax) patMax = rAbs
            rdfRaw[k] = pCap
            if (pCap < rdfMin) rdfMin = pCap
            if (pCap > rdfMax) rdfMax = pCap
        }
        val rdfSpan = max(rdfMax - rdfMin, 0.2)
        for (k in 0 until 72) {
            patternDb[k] = (20.0 * log10((patRaw[k] / patMax) + 1e-4)).coerceIn(-30.0, 0.0).toFloat()
            rdfNorm[k] = ((rdfRaw[k] - rdfMin) / rdfSpan).coerceIn(0.0, 1.0).toFloat()
        }

        if (mode3d) {
            val elPat = DoubleArray(19)
            val elRdf = DoubleArray(19)
            var elPmax = 1e-6
            var elRmin = Double.POSITIVE_INFINITY
            var elRmax = Double.NEGATIVE_INFINITY
            for (k in 0 until 19) {
                val (rAbs, pCap) = evalDir(steeringVec(steerAzDeg, k * 5.0))
                elPat[k] = rAbs; if (rAbs > elPmax) elPmax = rAbs
                elRdf[k] = pCap; if (pCap < elRmin) elRmin = pCap; if (pCap > elRmax) elRmax = pCap
            }
            val elSpan = max(elRmax - elRmin, 0.2)
            for (k in 0 until 19) {
                elPatternDb[k] = (20.0 * log10((elPat[k] / elPmax) + 1e-4)).coerceIn(-30.0, 0.0).toFloat()
                elRdfNorm[k] = ((elRdf[k] - elRmin) / elSpan).coerceIn(0.0, 1.0).toFloat()
            }
        } else {
            elPatternDb.fill(0f)
            elRdfNorm.fill(0f)
        }

        // 6. Combine channels & demodulate CW audio
        val y = ArrayList<C64>(n)
        var p0Sum = 0.0
        var pySum = 0.0
        for (t in 0 until n) {
            p0Sum += x[0][t].norm2()
            var ytRe = 0.0; var ytIm = 0.0
            for (k in 0 until m) {
                val wk = w[k]; val xkt = x[k][t]
                ytRe += wk.re * xkt.re - wk.im * xkt.im
                ytIm += wk.re * xkt.im + wk.im * xkt.re
            }
            val yt = C64(ytRe, ytIm)
            pySum += yt.norm2()
            y.add(yt)
        }
        val deltaDb = 10.0 * log10((pySum + 1e-12) / (p0Sum + 1e-12))
        floorDeltaDb = (0.8 * floorDeltaDb + 0.2 * deltaDb).toFloat()

        val blkRms = max(sqrt(p0Sum / n.toDouble()), 1e-4)
        agcRms = 0.92 * agcRms + 0.08 * blkRms
        val audioGain = (0.18 / agcRms).coerceIn(0.1, 12.0)

        val outN = ((n.toDouble() * outRate.toDouble()) / fs).roundToInt()
        val audio = FloatArray(outN)
        val alpha = (2.0 * PI * 180.0 / fs).coerceIn(0.05, 0.8)
        val filtered = Array(n) { C64.ZERO }
        for (i in 0 until n) {
            val shift = C64.fromPolar(1.0, -2.0 * PI * cwOffsetHz * i.toDouble() / fs)
            val shifted = y[i] * shift
            cwLpfRe += alpha * (shifted.re - cwLpfRe)
            cwLpfIm += alpha * (shifted.im - cwLpfIm)
            filtered[i] = C64(cwLpfRe, cwLpfIm)
        }

        val dphi = 2.0 * PI * cwPitchHz / max(outRate, 8_000).toDouble()
        for (k in 0 until outN) {
            val idx = ((k.toDouble() * n.toDouble()) / max(1, outN).toDouble()).toInt().coerceAtMost(n - 1)
            val s = filtered[idx]
            val tone = cos(cwPhase) * s.re - sin(cwPhase) * s.im
            cwPhase = (cwPhase + dphi) % (2.0 * PI)
            audio[k] = (tone * audioGain).coerceIn(-0.95, 0.95).toFloat()
        }

        return y to audio
    }

    companion object {
        fun slantDist(a: Vec3, b: Vec3): Double =
            sqrt((a.x - b.x).pow(2) + (a.y - b.y).pow(2) + (a.z - b.z).pow(2))
    }
}
