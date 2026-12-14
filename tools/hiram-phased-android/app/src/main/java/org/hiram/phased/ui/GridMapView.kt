package org.hiram.phased.ui

import android.content.Context
import android.graphics.*
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import org.hiram.phased.radio.GridMapEntry
import org.hiram.phased.radio.MaidenheadGeo
import kotlin.math.*

/**
 * Native offline-capable dark-basemap Maidenhead Grid & Great-Circle Path Map (GridTracker style)
 * for FT8, Scatter, and WSPR desks on Android.
 *
 * Renders simplified world continents + lat/lon graticule, exact `2° x 1°` Maidenhead grid squares
 * color-coded by status (Blue = Heard, Green = Worked, Red/Coral = Active QSO & Home QTH),
 * dashed spherical great-circle paths with clean `±180°` antimeridian splitting, pinch-zoom & pan,
 * and tap-to-inspect station selection. Works 100% offline over USB-OTG!
 */
class GridMapView(context: Context) : View(context) {
    private var entries: Map<String, GridMapEntry> = emptyMap()
    private var homeGrid: String = ""
    private var myCall: String = ""
    private var scopeLabel: String = "FT8"

    var showHeard = true
    var showWorked = true
    var showActive = true
    var showPaths = true
    var showLabels = true
    var onGridTapped: ((GridMapEntry, MaidenheadGeo.DistAz?) -> Unit)? = null

    // Web-Mercator-like viewport centered on North America by default
    private var centerLon = -96.0
    private var centerLat = 38.0
    private var zoom = 2.6f // 1.0 = full world width, up to 16.0
    private var userMoved = false
    private var autoFitted = false

    private var lastTouchX = 0f
    private var lastTouchY = 0f
    private var downX = 0f
    private var downY = 0f
    private var dragging = false

    private val scaleDetector = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScale(detector: ScaleGestureDetector): Boolean {
            zoom = (zoom * detector.scaleFactor).coerceIn(1.0f, 16.0f)
            userMoved = true
            invalidate()
            return true
        }
    })

    private val oceanPaint = Paint().apply { color = Color.rgb(9, 14, 24) }
    private val landFillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(26, 33, 44)
        style = Paint.Style.FILL
    }
    private val landStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(54, 67, 86)
        style = Paint.Style.STROKE
        strokeWidth = 1.5f
    }
    private val graticulePaint = Paint().apply {
        color = Color.argb(45, 100, 130, 175)
        strokeWidth = 1f
    }
    private val rectFillPaint = Paint().apply { style = Paint.Style.FILL }
    private val rectStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.2f
    }
    private val arcPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2.4f
        pathEffect = DashPathEffect(floatArrayOf(12f, 9f), 0f)
    }
    private val tagBgPaint = Paint().apply {
        color = Color.argb(215, 7, 11, 20)
        style = Paint.Style.FILL
    }
    private val tagBorderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.4f
    }
    private val tagTxtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 21f
        typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
    }
    private val legendBgPaint = Paint().apply {
        color = Color.argb(220, 10, 16, 30)
        style = Paint.Style.FILL
    }
    private val legendTxtPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.rgb(203, 213, 225)
        textSize = 21f
        typeface = Typeface.MONOSPACE
    }
    private val workPath = Path()

    fun update(
        home: String,
        call: String,
        scope: String,
        gridMap: Map<String, GridMapEntry>,
    ) {
        homeGrid = home
        myCall = call
        scopeLabel = scope
        entries = gridMap
        if (!autoFitted && !userMoved && gridMap.isNotEmpty()) {
            fitToContent(force = false)
        }
        invalidate()
    }

    fun fitToContent(force: Boolean = true) {
        if (!force && userMoved) return
        val lats = ArrayList<Double>()
        val lons = ArrayList<Double>()
        MaidenheadGeo.gridToBounds(homeGrid)?.let {
            lats.add(it.centerLat); lons.add(it.centerLon)
        }
        for (e in entries.values) {
            MaidenheadGeo.gridToBounds(e.grid)?.let {
                lats.add(it.centerLat); lons.add(it.centerLon)
            }
        }
        if (lats.isEmpty()) return
        val minLat = lats.min(); val maxLat = lats.max()
        val minLon = lons.min(); val maxLon = lons.max()
        centerLat = ((minLat + maxLat) / 2.0).coerceIn(-60.0, 68.0)
        val lonSpan = (maxLon - minLon).coerceAtLeast(12.0)
        if (lonSpan < 200.0) {
            centerLon = (minLon + maxLon) / 2.0
            zoom = (280.0 / (lonSpan * 1.45)).toFloat().coerceIn(1.1f, 6.5f)
        } else {
            // Worldwide span (e.g. NA + JA + EU)
            centerLon = MaidenheadGeo.gridToBounds(homeGrid)?.centerLon ?: -96.0
            zoom = 1.15f
        }
        autoFitted = true
        if (force) userMoved = false
        invalidate()
    }

    fun centerOnHome() {
        val h = MaidenheadGeo.gridToBounds(homeGrid) ?: return
        centerLat = h.centerLat
        centerLon = h.centerLon
        zoom = max(zoom, 3.0f)
        invalidate()
    }

    private fun lonToX(lon: Double): Float {
        var dl = lon - centerLon
        while (dl > 180.0) dl -= 360.0
        while (dl < -180.0) dl += 360.0
        val pxPerDeg = (width.coerceAtLeast(1) * zoom) / 360.0
        return (width / 2.0 + dl * pxPerDeg).toFloat()
    }

    private fun latToY(lat: Double): Float {
        val clamped = lat.coerceIn(-78.0, 78.0)
        val cClamped = centerLat.coerceIn(-70.0, 70.0)
        val my = ln(tan(PI / 4.0 + Math.toRadians(clamped) / 2.0))
        val cy = ln(tan(PI / 4.0 + Math.toRadians(cClamped) / 2.0))
        val pxPerRad = (width.coerceAtLeast(1) * zoom) / (2.0 * PI)
        return (height / 2.0 - (my - cy) * pxPerRad).toFloat()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        scaleDetector.onTouchEvent(event)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                parent?.requestDisallowInterceptTouchEvent(true)
                downX = event.x; downY = event.y
                lastTouchX = event.x; lastTouchY = event.y
                dragging = false
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (!scaleDetector.isInProgress && event.pointerCount == 1) {
                    val dx = event.x - lastTouchX
                    val dy = event.y - lastTouchY
                    if (hypot(event.x - downX, event.y - downY) > 12f) dragging = true
                    if (dragging) {
                        val degPerPx = 360.0 / (width.coerceAtLeast(1) * zoom)
                        centerLon -= dx * degPerPx
                        if (centerLon > 180.0) centerLon -= 360.0
                        if (centerLon < -180.0) centerLon += 360.0
                        centerLat = (centerLat + dy * degPerPx * cos(Math.toRadians(centerLat)).coerceAtLeast(0.25))
                            .coerceIn(-65.0, 70.0)
                        userMoved = true
                        invalidate()
                    }
                    lastTouchX = event.x; lastTouchY = event.y
                }
                return true
            }
            MotionEvent.ACTION_UP -> {
                if (!dragging && !scaleDetector.isInProgress) {
                    handleTap(event.x, event.y)
                }
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    private fun handleTap(tx: Float, ty: Float) {
        val home = MaidenheadGeo.gridToBounds(homeGrid)
        var best: GridMapEntry? = null
        var bestDist = 48f
        for (e in entries.values) {
            if (!isVisible(e.status)) continue
            val gb = MaidenheadGeo.gridToBounds(e.grid) ?: continue
            val cx = lonToX(gb.centerLon)
            val cy = latToY(gb.centerLat)
            val d = hypot(tx - cx, ty - cy)
            if (d < bestDist) {
                bestDist = d
                best = e
            }
        }
        if (best != null) {
            val gb = MaidenheadGeo.gridToBounds(best.grid)
            val distAz = if (home != null && gb != null) {
                MaidenheadGeo.distBearing(home.centerLat, home.centerLon, gb.centerLat, gb.centerLon)
            } else null
            onGridTapped?.invoke(best, distAz)
        }
    }

    private fun isVisible(status: String): Boolean = when (status) {
        "worked" -> showWorked
        "active" -> showActive
        else -> showHeard
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        canvas.drawRect(0f, 0f, w, h, oceanPaint)

        // 1. Maidenhead 20° lon / 10° lat field graticule
        var lon = -180.0
        while (lon <= 180.0) {
            val x = lonToX(lon)
            if (x in -2f..(w + 2f)) canvas.drawLine(x, 0f, x, h, graticulePaint)
            lon += 20.0
        }
        var lat = -60.0
        while (lat <= 70.0) {
            val y = latToY(lat)
            if (y in -2f..(h + 2f)) canvas.drawLine(0f, y, w, y, graticulePaint)
            lat += 10.0
        }

        // 2. Simplified world landmasses (vector polygons — works 100% offline!)
        for (poly in WORLD_POLYGONS) {
            workPath.reset()
            var prevX = Float.NaN
            var started = false
            for (i in poly.indices step 2) {
                val px = lonToX(poly[i].toDouble())
                val py = latToY(poly[i + 1].toDouble())
                if (!started || (!prevX.isNaN() && abs(px - prevX) > w * 0.45f)) {
                    workPath.moveTo(px, py)
                    started = true
                } else {
                    workPath.lineTo(px, py)
                }
                prevX = px
            }
            workPath.close()
            canvas.drawPath(workPath, landFillPaint)
            canvas.drawPath(workPath, landStrokePaint)
        }

        val home = MaidenheadGeo.gridToBounds(homeGrid)

        // 3. Great-circle dashed paths
        if (showPaths && home != null) {
            for (e in entries.values) {
                if (!isVisible(e.status)) continue
                val gb = MaidenheadGeo.gridToBounds(e.grid) ?: continue
                if (gb.grid4 == home.grid4) continue
                arcPaint.color = when (e.status) {
                    "worked" -> Color.argb(210, 52, 211, 153)
                    "active" -> Color.argb(235, 248, 113, 113)
                    else -> Color.argb(185, 96, 165, 250)
                }
                val segs = MaidenheadGeo.greatCircleSegments(home.centerLat, home.centerLon, gb.centerLat, gb.centerLon, 36)
                for (seg in segs) {
                    workPath.reset()
                    var prevX = Float.NaN
                    for (idx in seg.indices) {
                        val px = lonToX(seg[idx].second)
                        val py = latToY(seg[idx].first)
                        if (idx == 0 || (!prevX.isNaN() && abs(px - prevX) > w * 0.45f)) {
                            workPath.moveTo(px, py)
                        } else {
                            workPath.lineTo(px, py)
                        }
                        prevX = px
                    }
                    canvas.drawPath(workPath, arcPaint)
                }
            }
        }

        // 4. Home QTH rectangle
        if (home != null) {
            drawGridSquare(canvas, home, Color.argb(95, 239, 68, 68), Color.rgb(248, 113, 113))
            if (showLabels) {
                drawTag(canvas, lonToX(home.centerLon), latToY(home.centerLat), myCall.ifEmpty { home.grid4 }, Color.rgb(254, 202, 202), Color.rgb(248, 113, 113))
            }
        }

        // 5. Remote grid squares (heard -> worked -> active on top)
        val sorted = entries.values.sortedBy { when (it.status) { "heard" -> 0; "worked" -> 1; else -> 2 } }
        for (e in sorted) {
            if (!isVisible(e.status)) continue
            val gb = MaidenheadGeo.gridToBounds(e.grid) ?: continue
            if (home != null && gb.grid4 == home.grid4) continue
            val (fill, stroke, txtCol) = when (e.status) {
                "worked" -> Triple(Color.argb(85, 16, 185, 129), Color.rgb(52, 211, 153), Color.rgb(167, 243, 208))
                "active" -> Triple(Color.argb(95, 239, 68, 68), Color.rgb(248, 113, 113), Color.rgb(254, 202, 202))
                else -> Triple(Color.argb(70, 59, 130, 246), Color.rgb(96, 165, 250), Color.rgb(191, 219, 254))
            }
            drawGridSquare(canvas, gb, fill, stroke)
            if (showLabels && e.stations.isNotEmpty()) {
                val stn = e.stations.first()
                val lbl = if (e.stations.size > 1) "${stn.call} +${e.stations.size - 1}" else stn.call
                drawTag(canvas, lonToX(gb.centerLon), latToY(gb.centerLat), lbl, txtCol, stroke)
            }
        }

        // 6. Floating bottom-left scope & count legend (GridTracker style, auto-sized to text)
        val nHeard = entries.values.count { it.status == "heard" }
        val nWorked = entries.values.count { it.status == "worked" }
        val nActive = entries.values.count { it.status == "active" }
        val line1 = "Scope: $scopeLabel"
        val heardTxt = "■ Heard $nHeard"
        val workedTxt = "■ Worked $nWorked"
        val line3 = "■ Active $nActive · Tap grid"
        val heardW = legendTxtPaint.measureText(heardTxt)
        val workedW = legendTxtPaint.measureText(workedTxt)
        val gap = 18f
        val contentW = maxOf(
            legendTxtPaint.measureText(line1),
            heardW + gap + workedW,
            legendTxtPaint.measureText(line3),
        )
        val padX = 14f
        val boxW = contentW + padX * 2f
        val boxH = 92f
        val bx = 12f
        val by = h - boxH - 12f
        val rectF = RectF(bx, by, bx + boxW, by + boxH)
        canvas.drawRoundRect(rectF, 10f, 10f, legendBgPaint)
        tagBorderPaint.color = Color.argb(95, 100, 130, 180)
        canvas.drawRoundRect(rectF, 10f, 10f, tagBorderPaint)
        legendTxtPaint.color = Color.rgb(203, 213, 225)
        canvas.drawText(line1, bx + padX, by + 27f, legendTxtPaint)
        legendTxtPaint.color = Color.rgb(147, 197, 253)
        canvas.drawText(heardTxt, bx + padX, by + 54f, legendTxtPaint)
        legendTxtPaint.color = Color.rgb(110, 231, 183)
        canvas.drawText(workedTxt, bx + padX + heardW + gap, by + 54f, legendTxtPaint)
        legendTxtPaint.color = Color.rgb(252, 165, 165)
        canvas.drawText(line3, bx + padX, by + 80f, legendTxtPaint)
        legendTxtPaint.color = Color.rgb(203, 213, 225)
    }

    private fun drawGridSquare(canvas: Canvas, gb: MaidenheadGeo.GridBounds, fillCol: Int, strokeCol: Int) {
        val x0 = lonToX(gb.lon0)
        val x1 = lonToX(gb.lon1)
        val y0 = latToY(gb.lat1)
        val y1 = latToY(gb.lat0)
        if (abs(x1 - x0) > width * 0.5f) return
        val left = min(x0, x1)
        val right = max(x0, x1).coerceAtLeast(left + 10f)
        val top = min(y0, y1)
        val bottom = max(y0, y1).coerceAtLeast(top + 8f)
        rectFillPaint.color = fillCol
        rectStrokePaint.color = strokeCol
        canvas.drawRect(left, top, right, bottom, rectFillPaint)
        canvas.drawRect(left, top, right, bottom, rectStrokePaint)
    }

    private fun drawTag(canvas: Canvas, cx: Float, cy: Float, text: String, txtCol: Int, borderCol: Int) {
        val tw = tagTxtPaint.measureText(text)
        val padH = 6f
        val box = RectF(cx - tw / 2f - padH, cy - 13f, cx + tw / 2f + padH, cy + 11f)
        canvas.drawRoundRect(box, 5f, 5f, tagBgPaint)
        tagBorderPaint.color = borderCol
        canvas.drawRoundRect(box, 5f, 5f, tagBorderPaint)
        tagTxtPaint.color = txtCol
        canvas.drawText(text, cx - tw / 2f, cy + 6f, tagTxtPaint)
    }

    companion object {
        // Simplified continent polygons [lon, lat, ...] for fast crisp offline dark-basemap rendering
        private val WORLD_POLYGONS: List<FloatArray> = listOf(
            // North America
            floatArrayOf(
                -168f,66f, -162f,70f, -140f,70f, -125f,70f, -95f,70f, -80f,63f, -64f,60f, -55f,52f,
                -60f,46f, -70f,42f, -75f,35f, -81f,31f, -80f,25f, -83f,29f, -90f,29f, -97f,26f,
                -97f,20f, -87f,21f, -83f,10f, -78f,8f, -85f,10f, -92f,15f, -105f,20f, -110f,24f,
                -115f,31f, -121f,35f, -124f,42f, -124f,48f, -135f,56f, -150f,60f, -162f,56f, -166f,62f
            ),
            // Greenland
            floatArrayOf(-52f,60f, -42f,60f, -22f,70f, -18f,81f, -45f,83f, -62f,77f, -55f,68f),
            // South America
            floatArrayOf(
                -78f,9f, -70f,12f, -60f,8f, -50f,2f, -35f,-6f, -38f,-15f, -42f,-23f, -53f,-34f,
                -65f,-42f, -68f,-55f, -74f,-52f, -72f,-35f, -71f,-18f, -81f,-5f, -79f,2f
            ),
            // Europe
            floatArrayOf(
                -9f,37f, -9f,43f, -2f,44f, -4f,48f, 2f,51f, 8f,54f, 10f,58f, 5f,61f, 15f,69f, 28f,71f,
                40f,67f, 42f,58f, 38f,46f, 28f,41f, 23f,37f, 18f,40f, 12f,44f, 5f,43f, -5f,36f
            ),
            // UK & Ireland
            floatArrayOf(-6f,50f, 2f,51f, 0f,55f, -5f,58f, -7f,54f),
            // Africa
            floatArrayOf(
                -17f,15f, -13f,28f, -6f,36f, 10f,37f, 15f,32f, 32f,31f, 43f,12f, 51f,11f,
                41f,-2f, 40f,-15f, 33f,-26f, 20f,-35f, 15f,-26f, 12f,-6f, 8f,4f, -5f,5f, -16f,11f
            ),
            // Asia
            floatArrayOf(
                28f,41f, 40f,46f, 42f,58f, 60f,68f, 95f,74f, 135f,72f, 172f,66f, 162f,58f,
                142f,53f, 135f,44f, 128f,35f, 122f,31f, 114f,22f, 108f,16f, 103f,2f, 98f,15f,
                88f,22f, 77f,8f, 68f,24f, 58f,25f, 48f,30f, 36f,37f
            ),
            // Japan
            floatArrayOf(130f,31f, 136f,34f, 141f,38f, 145f,44f, 140f,42f, 136f,37f, 131f,34f),
            // Australia
            floatArrayOf(114f,-22f, 122f,-17f, 131f,-12f, 142f,-11f, 153f,-26f, 150f,-37f, 138f,-35f, 128f,-32f, 115f,-34f),
            // New Zealand
            floatArrayOf(167f,-46f, 174f,-41f, 178f,-37f, 174f,-35f, 170f,-43f),
        )
    }
}
