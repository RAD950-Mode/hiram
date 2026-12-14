package org.hiram.phased.ui

import android.content.Context
import android.graphics.*
import android.view.MotionEvent
import android.view.View
import kotlin.math.*

/**
 * 384-bin Spectrum + Scrolling Waterfall view for Hiram Web Remote & USB-OTG desks.
 * Supports touch-to-tune / touch-to-set TX offset (FT8/WSPR/CW/SSB) with passband bracket.
 */
class RemotePanafallView(context: Context) : View(context) {
    private val wfRows = 90
    private val wfCols = 384
    private val wfPixels = IntArray(wfRows * wfCols) { Color.rgb(7, 11, 20) }
    private val wfBitmap = Bitmap.createBitmap(wfCols, wfRows, Bitmap.Config.ARGB_8888)
    private val wfSrc = Rect(0, 0, wfCols, wfRows)
    private val wfDst = RectF()
    private val latestRow = FloatArray(wfCols) { 20f }

    var minHz: Int = 350
    var maxHz: Int = 2600
    var txMarkerHz: Int = -1
    var txMarkerWidthHz: Int = 50
    var modeLabel: String = "PASSBAND"
    var onTapHz: ((Int) -> Unit)? = null

    private val bgPaint = Paint().apply { color = Color.rgb(6, 10, 18) }
    private val gridPaint = Paint().apply { color = Color.rgb(24, 38, 60); strokeWidth = 1.2f }
    private val specLinePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(56, 189, 248)
        strokeWidth = 2.4f
        style = Paint.Style.STROKE
    }
    private val specFillPaint = Paint().apply {
        color = Color.argb(45, 56, 189, 248)
        style = Paint.Style.FILL
    }
    private val txBandPaint = Paint().apply {
        color = Color.argb(48, 248, 113, 113)
        style = Paint.Style.FILL
    }
    private val txEdgePaint = Paint().apply {
        color = Color.argb(215, 248, 113, 113)
        strokeWidth = 2.2f
    }
    private val rulerBgPaint = Paint().apply { color = Color.rgb(12, 19, 34) }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184)
        textSize = 22f
        typeface = Typeface.MONOSPACE
    }
    private val specPath = Path()
    private val fillPath = Path()

    fun pushRow(bins: ByteArray, marker: Int = 0) {
        if (bins.size < wfCols) return
        if (marker == 2) {
            minHz = 150; maxHz = 4000
        } else if (marker == 3) {
            minHz = 200; maxHz = 3000
        }
        System.arraycopy(wfPixels, 0, wfPixels, wfCols, (wfRows - 1) * wfCols)
        for (i in 0 until wfCols) {
            val v = (bins[i].toInt() and 0xFF).toFloat()
            latestRow[i] = latestRow[i] * 0.45f + v * 0.55f
            wfPixels[i] = colorForLevel(v / 255f)
        }
        wfBitmap.setPixels(wfPixels, 0, wfCols, 0, 0, wfCols, wfRows)
        postInvalidateOnAnimation()
    }

    private fun colorForLevel(t: Float): Int {
        val c = t.coerceIn(0f, 1f)
        return when {
            c < 0.28f -> {
                val u = c / 0.28f
                Color.rgb((6 + 10 * u).toInt(), (10 + 30 * u).toInt(), (20 + 84 * u).toInt())
            }
            c < 0.58f -> {
                val u = (c - 0.28f) / 0.30f
                Color.rgb((16 + 22 * u).toInt(), (40 + 150 * u).toInt(), (104 + 132 * u).toInt())
            }
            c < 0.82f -> {
                val u = (c - 0.58f) / 0.24f
                Color.rgb((38 + 212 * u).toInt(), (190 + 14 * u).toInt(), (236 - 196 * u).toInt())
            }
            else -> {
                val u = (c - 0.82f) / 0.18f
                Color.rgb(255, (204 + 51 * u).toInt(), (40 + 215 * u).toInt())
            }
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.action == MotionEvent.ACTION_DOWN || event.action == MotionEvent.ACTION_MOVE) {
            parent?.requestDisallowInterceptTouchEvent(true)
            val frac = (event.x / max(1f, width.toFloat())).coerceIn(0f, 1f)
            val hz = (minHz + frac * (maxHz - minHz)).roundToInt()
            onTapHz?.invoke(hz)
            return true
        }
        return super.onTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, bgPaint)

        val specH = h * 0.36f
        val rulerH = 26f
        val wfTop = specH + rulerH

        // Gridlines
        for (i in 1..2) {
            val y = specH * i / 3f
            canvas.drawLine(0f, y, w, y, gridPaint)
        }

        // Spectrum trace
        specPath.reset()
        fillPath.reset()
        for (i in 0 until wfCols) {
            val x = w * i / (wfCols - 1f)
            val norm = (latestRow[i] / 255f).coerceIn(0f, 1f)
            val y = specH - 3f - norm * (specH - 8f)
            if (i == 0) {
                specPath.moveTo(x, y)
                fillPath.moveTo(x, specH)
                fillPath.lineTo(x, y)
            } else {
                specPath.lineTo(x, y)
                fillPath.lineTo(x, y)
            }
        }
        fillPath.lineTo(w, specH)
        fillPath.close()
        canvas.drawPath(fillPath, specFillPaint)
        canvas.drawPath(specPath, specLinePaint)

        // Ruler
        canvas.drawRect(0f, specH, w, wfTop, rulerBgPaint)
        val span = (maxHz - minHz).coerceAtLeast(100)
        val step = if (span <= 400) 50 else if (span <= 2500) 400 else 500
        var f = ((minHz + step - 1) / step) * step
        while (f < maxHz) {
            val x = w * (f - minHz) / span.toFloat()
            canvas.drawLine(x, specH, x, wfTop, gridPaint)
            canvas.drawText("$f", x + 3f, specH + rulerH - 6f, txtPaint)
            f += step
        }

        // Waterfall
        wfDst.set(0f, wfTop, w, h)
        canvas.drawBitmap(wfBitmap, wfSrc, wfDst, null)

        // TX passband marker
        if (txMarkerHz in minHz..maxHz) {
            val x0 = w * (txMarkerHz - minHz) / span.toFloat()
            val x1 = w * ((txMarkerHz + txMarkerWidthHz).coerceAtMost(maxHz) - minHz) / span.toFloat()
            canvas.drawRect(x0, 0f, max(x1, x0 + 3f), h, txBandPaint)
            canvas.drawLine(x0, 0f, x0, h, txEdgePaint)
            if (x1 - x0 > 4f) canvas.drawLine(x1, 0f, x1, h, txEdgePaint)
        }

        // Label badge & bottom border
        canvas.drawText(modeLabel, 10f, 24f, txtPaint)
        canvas.drawLine(0f, h - 1f, w, h - 1f, gridPaint)
    }
}

/** Polar Skyplot radar view for LEO satellite azimuth/elevation tracking. */
class SatSkyplotView(context: Context) : View(context) {
    var azDeg: Int = 0
    var elDeg: Int = 0
    var satName: String = ""
    var rssiDbm: Int = -120

    private val bgPaint = Paint().apply { color = Color.rgb(7, 11, 20) }
    private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(34, 52, 78)
        style = Paint.Style.STROKE
        strokeWidth = 1.8f
    }
    private val satPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(52, 211, 153)
        style = Paint.Style.FILL
    }
    private val beamPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(150, 129, 140, 248)
        strokeWidth = 2.6f
    }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184)
        textSize = 24f
        typeface = Typeface.MONOSPACE
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, bgPaint)
        val cx = w / 2f
        val cy = h / 2f
        val r = min(w, h) * 0.41f

        for (frac in listOf(1f, 0.667f, 0.333f)) {
            canvas.drawCircle(cx, cy, r * frac, ringPaint)
        }
        canvas.drawLine(cx - r, cy, cx + r, cy, ringPaint)
        canvas.drawLine(cx, cy - r, cx, cy + r, ringPaint)

        canvas.drawText("N", cx - 7f, cy - r - 8f, txtPaint)
        canvas.drawText("S", cx - 7f, cy + r + 22f, txtPaint)
        canvas.drawText("E", cx + r + 8f, cy + 7f, txtPaint)
        canvas.drawText("W", cx - r - 22f, cy + 7f, txtPaint)

        val elClamped = elDeg.coerceIn(0, 90)
        val rad = r * (1f - elClamped / 90f)
        val ang = Math.toRadians(azDeg.toDouble())
        val sx = cx + (rad * sin(ang)).toFloat()
        val sy = cy - (rad * cos(ang)).toFloat()

        canvas.drawLine(cx, cy, sx, sy, beamPaint)
        canvas.drawCircle(sx, sy, 10f, satPaint)
        canvas.drawText(
            "${satName.ifEmpty { "SAT" }}  AZ ${azDeg}°  EL ${elDeg}°  ${rssiDbm} dBm",
            12f,
            h - 10f,
            txtPaint,
        )
    }
}

/** Ionosphere WWV/CHU Doppler ±1.5 Hz strip chart with ±0.6 Hz SID alert lines. */
class IonoChartView(context: Context) : View(context) {
    private var samples: List<Double> = emptyList()
    private val bgPaint = Paint().apply { color = Color.rgb(6, 10, 18) }
    private val zeroPaint = Paint().apply { color = Color.argb(120, 52, 211, 153); strokeWidth = 1.6f }
    private val sidPaint = Paint().apply {
        color = Color.argb(130, 248, 113, 113)
        strokeWidth = 1.6f
        pathEffect = DashPathEffect(floatArrayOf(10f, 8f), 0f)
    }
    private val tracePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(34, 211, 238)
        strokeWidth = 3f
        style = Paint.Style.STROKE
    }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184)
        textSize = 22f
        typeface = Typeface.MONOSPACE
    }
    private val path = Path()

    fun setHistory(data: List<Double>) {
        samples = data
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, bgPaint)
        fun yOf(df: Double): Float = (h / 2f - df.coerceIn(-1.5, 1.5).toFloat() * (h / 3.2f))

        canvas.drawLine(0f, yOf(0.0), w, yOf(0.0), zeroPaint)
        canvas.drawLine(0f, yOf(0.6), w, yOf(0.6), sidPaint)
        canvas.drawLine(0f, yOf(-0.6), w, yOf(-0.6), sidPaint)
        canvas.drawText("+0.6 Hz SID", 10f, yOf(0.6) - 6f, txtPaint)
        canvas.drawText("0.0 Hz", 10f, yOf(0.0) - 6f, txtPaint)
        canvas.drawText("-0.6 Hz SID", 10f, yOf(-0.6) + 20f, txtPaint)

        if (samples.size < 2) return
        path.reset()
        for (i in samples.indices) {
            val x = w * i / (samples.size - 1f)
            val y = yOf(samples[i])
            if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        canvas.drawPath(path, tracePaint)
    }
}

/** RFI Sniffer live RSSI sweep bar chart. */
class RfiSpectrumView(context: Context) : View(context) {
    private var samples: List<Int> = emptyList()
    var floorDbm: Int = -115
    private val bgPaint = Paint().apply { color = Color.rgb(6, 10, 18) }
    private val barPaint = Paint().apply { color = Color.rgb(251, 113, 133) }
    private val lowPaint = Paint().apply { color = Color.rgb(56, 189, 248) }
    private val floorPaint = Paint().apply { color = Color.argb(140, 245, 158, 11); strokeWidth = 1.8f }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184)
        textSize = 22f
        typeface = Typeface.MONOSPACE
    }

    fun setHistory(data: List<Int>, floor: Int) {
        samples = data
        floorDbm = floor
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, bgPaint)

        fun yOf(dbm: Int): Float {
            val norm = ((dbm + 125f) / 75f).coerceIn(0f, 1f)
            return h - 8f - norm * (h - 24f)
        }

        val fy = yOf(floorDbm)
        canvas.drawLine(0f, fy, w, fy, floorPaint)
        canvas.drawText("FLOOR $floorDbm dBm", 10f, fy - 6f, txtPaint)

        if (samples.isEmpty()) return
        val bw = (w / samples.size.coerceAtLeast(1)).coerceAtLeast(4f)
        for (i in samples.indices) {
            val dbm = samples[i]
            val x = i * bw
            val y = yOf(dbm)
            val p = if (dbm > floorDbm + 15) barPaint else lowPaint
            canvas.drawRect(x + 1f, y, x + bw - 1f, h - 4f, p)
        }
    }
}
