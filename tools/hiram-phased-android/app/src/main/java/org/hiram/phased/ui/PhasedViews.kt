package org.hiram.phased.ui

import android.content.Context
import android.graphics.*
import android.view.MotionEvent
import android.view.View
import org.hiram.phased.dsp.*
import org.hiram.phased.engine.ArraySnapshot
import kotlin.math.*

/** Dual-trace Spectrum + scrolling Waterfall with touch-draggable CW cursor. */
class PanafallView(context: Context) : View(context) {
    private var snap: ArraySnapshot? = null
    var onCwOffsetDrag: ((Double) -> Unit)? = null

    private val wfRows = 72
    private val wfCols = 256
    private val wfPixels = IntArray(wfRows * wfCols) { Color.rgb(7, 11, 20) }
    private val wfBitmap = Bitmap.createBitmap(wfCols, wfRows, Bitmap.Config.ARGB_8888)
    private val wfSrcRect = Rect(0, 0, wfCols, wfRows)
    private val wfDstRect = RectF()

    private val bgPaint = Paint().apply { color = Color.rgb(9, 14, 24) }
    private val gridPaint = Paint().apply { color = Color.rgb(28, 41, 62); strokeWidth = 1.5f }
    private val refPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(175, 245, 158, 11)
        strokeWidth = 2.4f
        style = Paint.Style.STROKE
    }
    private val combPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(56, 189, 248)
        strokeWidth = 3.2f
        style = Paint.Style.STROKE
    }
    private val cwPaint = Paint().apply {
        color = Color.argb(210, 34, 211, 238)
        strokeWidth = 2.5f
    }
    private val refLinePaint = Paint().apply {
        color = Color.argb(200, 232, 121, 249)
        strokeWidth = 2.5f
    }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184)
        textSize = 26f
        typeface = Typeface.MONOSPACE
    }
    private val refPath = Path()
    private val combPath = Path()

    private val floorDb = -82f
    private val rangeDb = 65f

    fun update(s: ArraySnapshot) {
        snap = s
        // Scroll waterfall down by 1 row
        System.arraycopy(wfPixels, 0, wfPixels, wfCols, (wfRows - 1) * wfCols)
        val comb = s.specCombDb
        for (i in 0 until min(wfCols, comb.size)) {
            val norm = ((comb[i] - floorDb) / rangeDb).coerceIn(0f, 1f)
            wfPixels[i] = waterfallColor(norm)
        }
        wfBitmap.setPixels(wfPixels, 0, wfCols, 0, 0, wfCols, wfRows)
        invalidate()
    }

    private fun waterfallColor(t: Float): Int {
        return when {
            t < 0.25f -> {
                val u = t / 0.25f
                Color.rgb((7 + 12 * u).toInt(), (11 + 30 * u).toInt(), (22 + 78 * u).toInt())
            }
            t < 0.55f -> {
                val u = (t - 0.25f) / 0.30f
                Color.rgb((19 + 15 * u).toInt(), (41 + 148 * u).toInt(), (100 + 135 * u).toInt())
            }
            t < 0.80f -> {
                val u = (t - 0.55f) / 0.25f
                Color.rgb((34 + 216 * u).toInt(), (189 + 10 * u).toInt(), (235 - 190 * u).toInt())
            }
            else -> {
                val u = (t - 0.80f) / 0.20f
                Color.rgb(255, (199 + 56 * u).toInt(), (45 + 205 * u).toInt())
            }
        }
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val s = snap ?: return super.onTouchEvent(event)
        if (event.action == MotionEvent.ACTION_DOWN || event.action == MotionEvent.ACTION_MOVE) {
            parent?.requestDisallowInterceptTouchEvent(true)
            val norm = (event.x / max(1f, width.toFloat())).coerceIn(0.02f, 0.98f)
            val halfSpan = s.rateHz * 0.5
            val hz = (norm - 0.5) * 2.0 * halfSpan
            onCwOffsetDrag?.invoke(hz)
            return true
        }
        return super.onTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, bgPaint)
        val specH = h * 0.56f

        // Grid
        for (i in 1..3) {
            val y = specH * i / 4f
            canvas.drawLine(0f, y, w, y, gridPaint)
        }
        for (i in 1..3) {
            val x = w * i / 4f
            canvas.drawLine(x, 0f, x, h, gridPaint)
        }

        // Waterfall
        wfDstRect.set(0f, specH + 2f, w, h)
        canvas.drawBitmap(wfBitmap, wfSrcRect, wfDstRect, null)

        val s = snap ?: return
        val halfSpan = max(50.0, s.rateHz * 0.5)

        // Spectrum paths
        refPath.reset()
        combPath.reset()
        val n = s.specCombDb.size
        for (i in 0 until n) {
            val x = w * i / (n - 1).toFloat()
            val nr = ((s.specRefDb[i] - floorDb) / rangeDb).coerceIn(0f, 1f)
            val nc = ((s.specCombDb[i] - floorDb) / rangeDb).coerceIn(0f, 1f)
            val yr = specH * (1f - nr)
            val yc = specH * (1f - nc)
            if (i == 0) {
                refPath.moveTo(x, yr)
                combPath.moveTo(x, yc)
            } else {
                refPath.lineTo(x, yr)
                combPath.lineTo(x, yc)
            }
        }
        canvas.drawPath(refPath, refPaint)
        canvas.drawPath(combPath, combPaint)

        // CW cursor
        val cwX = (0.5 + s.cwOffsetHz / (2.0 * halfSpan)).toFloat().coerceIn(0f, 1f) * w
        canvas.drawLine(cwX, 0f, cwX, h, cwPaint)

        // Ref beacon marker
        if (s.refTrack) {
            val rx = (0.5 + s.refOffsetHz / (2.0 * halfSpan)).toFloat().coerceIn(0f, 1f) * w
            canvas.drawLine(rx, 0f, rx, specH, refLinePaint)
        }

        // Legend
        canvas.drawText("±${halfSpan.toInt()} Hz  CW:${"%+.0f".format(s.cwOffsetHz)}Hz  Δ:${"%+.1f".format(s.floorDeltaDb)}dB", 14f, 30f, txtPaint)
    }
}

/** Interactive touch-draggable 360° Polar Compass (Beam pattern + Capon RDF + Signal Azimuth). */
class PolarRadarView(context: Context) : View(context) {
    private var snap: ArraySnapshot? = null
    var onAngleDrag: ((Double) -> Unit)? = null

    private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(34, 49, 74)
        style = Paint.Style.STROKE
        strokeWidth = 2f
    }
    private val beamFill = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(65, 16, 185, 129)
        style = Paint.Style.FILL
    }
    private val beamStroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(16, 185, 129)
        style = Paint.Style.STROKE
        strokeWidth = 3.2f
    }
    private val rdfStroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(200, 251, 146, 60)
        style = Paint.Style.STROKE
        strokeWidth = 2.6f
    }
    private val sigPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(250, 204, 21)
        strokeWidth = 4f
    }
    private val handlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val labelPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184)
        textSize = 26f
        textAlign = Paint.Align.CENTER
        typeface = Typeface.MONOSPACE
    }
    private val path = Path()

    fun update(s: ArraySnapshot) {
        snap = s
        invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.action == MotionEvent.ACTION_DOWN || event.action == MotionEvent.ACTION_MOVE) {
            parent?.requestDisallowInterceptTouchEvent(true)
            val cx = width * 0.5f
            val cy = height * 0.5f
            val dx = (event.x - cx).toDouble()
            val dy = (cy - event.y).toDouble()
            var deg = Math.toDegrees(atan2(dx, dy))
            if (deg < 0) deg += 360.0
            onAngleDrag?.invoke(deg)
            return true
        }
        return super.onTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val cx = width * 0.5f
        val cy = height * 0.5f
        val r = min(width, height) * 0.41f

        // Concentric rings (-10, -20, -30 dB) & crosshairs
        for (f in floatArrayOf(0.33f, 0.66f, 1.0f)) {
            canvas.drawCircle(cx, cy, r * f, ringPaint)
        }
        canvas.drawLine(cx - r, cy, cx + r, cy, ringPaint)
        canvas.drawLine(cx, cy - r, cx, cy + r, ringPaint)

        canvas.drawText("N", cx, cy - r - 10f, labelPaint)
        canvas.drawText("S", cx, cy + r + 28f, labelPaint)
        canvas.drawText("E", cx + r + 20f, cy + 9f, labelPaint)
        canvas.drawText("W", cx - r - 20f, cy + 9f, labelPaint)

        val s = snap ?: return

        // Capon RDF lobe
        path.reset()
        for (k in 0 until 72) {
            val ang = Math.toRadians(k * 5.0)
            val rad = r * (0.12f + 0.86f * s.rdfNorm[k])
            val x = cx + (rad * sin(ang)).toFloat()
            val y = cy - (rad * cos(ang)).toFloat()
            if (k == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        path.close()
        canvas.drawPath(path, rdfStroke)

        // Array beam pattern (-30..0 dB)
        path.reset()
        for (k in 0 until 72) {
            val ang = Math.toRadians(k * 5.0)
            val norm = ((s.patternDb[k] + 30f) / 30f).coerceIn(0.04f, 1f)
            val rad = r * norm
            val x = cx + (rad * sin(ang)).toFloat()
            val y = cy - (rad * cos(ang)).toFloat()
            if (k == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        path.close()
        canvas.drawPath(path, beamFill)
        canvas.drawPath(path, beamStroke)

        // Estimated signal azimuth
        when (val az = s.sigAz) {
            is SignalAzimuth.Unambiguous -> {
                val a = Math.toRadians(az.deg.toDouble())
                canvas.drawLine(cx, cy, cx + (r * 0.95f * sin(a)).toFloat(), cy - (r * 0.95f * cos(a)).toFloat(), sigPaint)
            }
            is SignalAzimuth.MirrorPair -> {
                for (d in floatArrayOf(az.deg1, az.deg2)) {
                    val a = Math.toRadians(d.toDouble())
                    canvas.drawLine(cx, cy, cx + (r * 0.85f * sin(a)).toFloat(), cy - (r * 0.85f * cos(a)).toFloat(), sigPaint)
                }
            }
            null -> {}
        }

        // Active drag handle (Beam = cyan, Null = rose)
        val activeDeg = if (s.polarMode == PolarMode.Null) s.nullAzDeg else s.steerAzDeg
        val ha = Math.toRadians(activeDeg)
        val hx = cx + (r * sin(ha)).toFloat()
        val hy = cy - (r * cos(ha)).toFloat()
        handlePaint.color = if (s.polarMode == PolarMode.Null) Color.rgb(244, 63, 94) else Color.rgb(56, 189, 248)
        canvas.drawLine(cx, cy, hx, hy, handlePaint.apply { strokeWidth = 3f })
        canvas.drawCircle(hx, hy, 12f, handlePaint)
    }
}

/** 0°..90° Elevation Cut plot (visible when 3D Mode is enabled). */
class ElevationCutView(context: Context) : View(context) {
    private var snap: ArraySnapshot? = null
    var onElDrag: ((Double) -> Unit)? = null

    private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(34, 49, 74); style = Paint.Style.STROKE; strokeWidth = 2f
    }
    private val beamStroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(16, 185, 129); style = Paint.Style.STROKE; strokeWidth = 3f
    }
    private val rdfStroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(200, 251, 146, 60); style = Paint.Style.STROKE; strokeWidth = 2.5f
    }
    private val handlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.rgb(56, 189, 248); strokeWidth = 3f }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(148, 163, 184); textSize = 24f; typeface = Typeface.MONOSPACE
    }
    private val path = Path()

    fun update(s: ArraySnapshot) {
        snap = s
        invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.action == MotionEvent.ACTION_DOWN || event.action == MotionEvent.ACTION_MOVE) {
            parent?.requestDisallowInterceptTouchEvent(true)
            val ox = width * 0.14f
            val oy = height * 0.86f
            val dx = max(1f, event.x - ox).toDouble()
            val dy = max(0f, oy - event.y).toDouble()
            val el = Math.toDegrees(atan2(dy, dx)).coerceIn(0.0, 90.0)
            onElDrag?.invoke(el)
            return true
        }
        return super.onTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val ox = width * 0.14f
        val oy = height * 0.86f
        val r = min(width * 0.76f, height * 0.76f)
        for (f in floatArrayOf(0.5f, 1.0f)) {
            canvas.drawArc(ox - r * f, oy - r * f, ox + r * f, oy + r * f, 270f, 90f, false, ringPaint)
        }
        canvas.drawLine(ox, oy, ox + r, oy, ringPaint)
        canvas.drawLine(ox, oy, ox, oy - r, ringPaint)
        canvas.drawText("0° HORIZ", ox + r - 95f, oy + 24f, txtPaint)
        canvas.drawText("90° NVIS", ox + 8f, oy - r + 20f, txtPaint)

        val s = snap ?: return
        path.reset()
        for (k in 0 until 19) {
            val el = Math.toRadians(k * 5.0)
            val rad = r * (0.1f + 0.88f * s.elRdfNorm[k])
            val x = ox + (rad * cos(el)).toFloat()
            val y = oy - (rad * sin(el)).toFloat()
            if (k == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        canvas.drawPath(path, rdfStroke)

        path.reset()
        for (k in 0 until 19) {
            val el = Math.toRadians(k * 5.0)
            val norm = ((s.elPatternDb[k] + 30f) / 30f).coerceIn(0.04f, 1f)
            val rad = r * norm
            val x = ox + (rad * cos(el)).toFloat()
            val y = oy - (rad * sin(el)).toFloat()
            if (k == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        canvas.drawPath(path, beamStroke)

        val elRad = Math.toRadians(s.steerElDeg)
        val hx = ox + (r * cos(elRad)).toFloat()
        val hy = oy - (r * sin(elRad)).toFloat()
        canvas.drawLine(ox, oy, hx, hy, handlePaint)
        canvas.drawCircle(hx, hy, 10f, handlePaint)
    }
}

/** Top-down ENU Array Map showing node positions, polygon footprint, and Z badges in 3D Mode. */
class ArrayMapView(context: Context) : View(context) {
    private var snap: ArraySnapshot? = null

    private val bgPaint = Paint().apply { color = Color.rgb(10, 15, 25) }
    private val gridPaint = Paint().apply { color = Color.rgb(30, 41, 59); strokeWidth = 1.5f }
    private val polyPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.argb(120, 56, 189, 248); style = Paint.Style.STROKE; strokeWidth = 2.5f
    }
    private val nodePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val txtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(226, 232, 240); textSize = 24f; typeface = Typeface.MONOSPACE
    }

    fun update(s: ArraySnapshot) {
        snap = s
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, bgPaint)
        val cx = w * 0.5f
        val cy = h * 0.5f
        canvas.drawLine(0f, cy, w, cy, gridPaint)
        canvas.drawLine(cx, 0f, cx, h, gridPaint)

        val s = snap ?: return
        val pts = s.elementsXyz
        if (pts.isEmpty()) return
        val maxAbs = max(5.0, pts.maxOf { max(abs(it.x), abs(it.y)) } * 1.35)
        val scale = (min(w, h) * 0.42f) / maxAbs.toFloat()

        val path = Path()
        pts.forEachIndexed { idx, p ->
            val x = cx + p.x.toFloat() * scale
            val y = cy - p.y.toFloat() * scale
            if (idx == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        if (pts.size >= 3) path.close()
        canvas.drawPath(path, polyPaint)

        // Center beacon/chair marker
        nodePaint.color = Color.rgb(232, 121, 249)
        canvas.drawCircle(cx, cy, 7f, nodePaint)

        pts.forEachIndexed { idx, p ->
            val x = cx + p.x.toFloat() * scale
            val y = cy - p.y.toFloat() * scale
            val isAux = s.nodes.getOrNull(idx)?.noiseSense == true
            nodePaint.color = when {
                isAux -> Color.rgb(245, 158, 11)
                s.mode3d && abs(p.z) > 1.0 -> Color.rgb(16, 185, 129)
                else -> Color.rgb(56, 189, 248)
            }
            canvas.drawCircle(x, y, 11f, nodePaint)
            val idStr = s.nodes.getOrNull(idx)?.radioId?.takeIf { it.isNotEmpty() }?.let { " $it" } ?: ""
            val lbl = if (s.mode3d) "R${idx + 1}$idStr(${"%+.0f".format(p.z)}m)" else "R${idx + 1}$idStr"
            canvas.drawText(lbl, x + 14f, y + 8f, txtPaint)
        }

        val info = "Span: %.1fm%s".format(
            s.effectiveSpacingM,
            if (s.mode3d) "  ΔZ: %.1fm".format(s.effectiveDzM) else " (2D)"
        )
        canvas.drawText(info, 14f, 30f, txtPaint)
    }
}
