package org.hiram.phased.desks

import android.app.AlertDialog
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.*
import org.hiram.phased.radio.BandSpec
import org.hiram.phased.radio.GridMapEntry
import org.hiram.phased.radio.GridStationInfo
import org.hiram.phased.radio.MaidenheadGeo
import org.hiram.phased.ui.GridMapView

object UiKit {
    val BG_ROOT = Color.rgb(7, 11, 20)
    val BG_CARD = Color.rgb(13, 21, 36)
    val BG_WELL = Color.rgb(6, 10, 18)
    val BORDER = Color.rgb(30, 45, 68)
    val CYAN = Color.rgb(56, 189, 248)
    val EMERALD = Color.rgb(16, 185, 129)
    val AMBER = Color.rgb(245, 158, 11)
    val RED = Color.rgb(239, 68, 68)
    val SLATE = Color.rgb(51, 65, 85)
    val TEXT_PRIMARY = Color.rgb(226, 232, 240)
    val TEXT_DIM = Color.rgb(148, 163, 184)
    val MONO: Typeface = Typeface.MONOSPACE
    val MONO_BOLD: Typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)

    fun dp(ctx: Context, v: Int): Int = (v * ctx.resources.displayMetrics.density).toInt()

    fun roundedBg(fill: Int, stroke: Int = 0, radiusPx: Float = 16f, strokePx: Int = 2): GradientDrawable =
        GradientDrawable().apply {
            setColor(fill)
            cornerRadius = radiusPx
            if (stroke != 0) setStroke(strokePx, stroke)
        }

    fun makeCard(ctx: Context, title: String? = null, badge: TextView? = null): LinearLayout {
        val card = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedBg(BG_CARD, BORDER, dp(ctx, 10).toFloat(), dp(ctx, 1))
            setPadding(dp(ctx, 11), dp(ctx, 9), dp(ctx, 11), dp(ctx, 10))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
                setMargins(0, 0, 0, dp(ctx, 8))
            }
        }
        if (title != null || badge != null) {
            val head = LinearLayout(ctx).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, 0, 0, dp(ctx, 6))
            }
            if (title != null) {
                head.addView(TextView(ctx).apply {
                    text = title.uppercase()
                    setTextColor(CYAN)
                    textSize = 11.5f
                    typeface = MONO_BOLD
                    layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
                })
            }
            if (badge != null) head.addView(badge)
            card.addView(head)
        }
        return card
    }

    fun makeBadge(ctx: Context, text: String, bg: Int = Color.rgb(30, 41, 59), fg: Int = TEXT_DIM): TextView =
        TextView(ctx).apply {
            this.text = text
            setTextColor(fg)
            textSize = 10.5f
            typeface = MONO_BOLD
            setPadding(dp(ctx, 7), dp(ctx, 3), dp(ctx, 7), dp(ctx, 3))
            background = roundedBg(bg, 0, dp(ctx, 5).toFloat())
        }

    fun makeButton(
        ctx: Context,
        label: String,
        bgColor: Int = SLATE,
        textColor: Int = Color.WHITE,
        weight: Float = 0f,
        onClick: () -> Unit,
    ): Button = Button(ctx).apply {
        text = label
        isAllCaps = false
        setTextColor(textColor)
        textSize = 11.5f
        typeface = MONO_BOLD
        minHeight = 0
        minimumHeight = 0
        minWidth = 0
        minimumWidth = 0
        setPadding(dp(ctx, 10), dp(ctx, 7), dp(ctx, 10), dp(ctx, 7))
        background = roundedBg(bgColor, 0, dp(ctx, 7).toFloat())
        layoutParams = if (weight > 0f) {
            LinearLayout.LayoutParams(0, WRAP_CONTENT, weight).apply { setMargins(dp(ctx, 2), 0, dp(ctx, 2), 0) }
        } else {
            LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(ctx, 2), 0, dp(ctx, 2), 0) }
        }
        setOnClickListener { onClick() }
    }

    fun makeInput(ctx: Context, hint: String, initial: String = "", weight: Float = 1f): EditText =
        EditText(ctx).apply {
            this.hint = hint
            setText(initial)
            setHintTextColor(Color.rgb(100, 116, 139))
            setTextColor(Color.WHITE)
            textSize = 12.5f
            typeface = MONO
            isSingleLine = true
            setPadding(dp(ctx, 10), dp(ctx, 7), dp(ctx, 10), dp(ctx, 7))
            background = roundedBg(BG_WELL, BORDER, dp(ctx, 7).toFloat(), dp(ctx, 1))
            layoutParams = if (weight > 0f) {
                LinearLayout.LayoutParams(0, WRAP_CONTENT, weight).apply { setMargins(dp(ctx, 2), 0, dp(ctx, 2), 0) }
            } else {
                LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(ctx, 2), 0, dp(ctx, 2), 0) }
            }
        }

    fun makeRow(ctx: Context, topMarginDp: Int = 4): LinearLayout = LinearLayout(ctx).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
            setMargins(0, dp(ctx, topMarginDp), 0, 0)
        }
    }

    fun makeBandStrip(
        ctx: Context,
        bands: List<BandSpec>,
        onSelect: (BandSpec, Int) -> Unit,
    ): Pair<HorizontalScrollView, Map<String, Button>> {
        val scroll = HorizontalScrollView(ctx).apply {
            isHorizontalScrollBarEnabled = false
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
                setMargins(0, 0, 0, dp(ctx, 6))
            }
        }
        val row = LinearLayout(ctx).apply { orientation = LinearLayout.HORIZONTAL }
        val btns = LinkedHashMap<String, Button>()
        bands.forEachIndexed { idx, b ->
            val btn = makeButton(
                ctx,
                b.name,
                bgColor = if (b.txOk) Color.rgb(20, 44, 58) else Color.rgb(25, 34, 50),
                textColor = if (b.txOk) Color.rgb(167, 243, 208) else TEXT_DIM,
            ) { onSelect(b, idx) }
            btns[b.name] = btn
            row.addView(btn)
        }
        scroll.addView(row)
        return scroll to btns
    }

    fun highlightBandStrip(btns: Map<String, Button>, activeBand: String, txBands: Set<String>) {
        for ((name, btn) in btns) {
            val active = name.equals(activeBand, ignoreCase = true)
            val tx = txBands.contains(name)
            btn.background = roundedBg(
                fill = if (active) Color.rgb(14, 116, 144) else if (tx) Color.rgb(18, 40, 52) else Color.rgb(22, 30, 46),
                stroke = if (active) CYAN else if (tx) Color.rgb(16, 110, 82) else BORDER,
                radiusPx = 14f,
                strokePx = 2,
            )
            btn.setTextColor(if (active) Color.WHITE else if (tx) Color.rgb(167, 243, 208) else TEXT_DIM)
        }
    }

    /**
     * Reusable collapsible Maidenhead Grid & Great-Circle Path Map card with Home Grid editor,
     * Fit/Home controls, layer filter chips, and tap-station action dialog.
     */
    class GridMapCard(
        private val ctx: Context,
        title: String,
        private val actionLabel: String,
        private val onHomeGridSet: (String) -> Unit,
        private val onStationAction: (GridStationInfo) -> Unit,
    ) {
        val root: LinearLayout = makeCard(ctx)
        val mapView = GridMapView(ctx)
        private val kpiLabel: TextView
        private val qthEdit: EditText
        private val bodyWrap: LinearLayout
        private var expanded = true

        init {
            val head = makeRow(ctx, 0)
            val titleView = TextView(ctx).apply {
                text = "▾ ${title.uppercase()}"
                setTextColor(CYAN)
                textSize = 11.5f
                typeface = MONO_BOLD
                layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
            }
            kpiLabel = TextView(ctx).apply {
                text = "0 grids · 0 worked"
                setTextColor(TEXT_DIM)
                textSize = 10.5f
                typeface = MONO
            }
            head.addView(titleView)
            head.addView(kpiLabel)
            root.addView(head)

            bodyWrap = LinearLayout(ctx).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(0, dp(ctx, 6), 0, 0)
            }
            head.setOnClickListener {
                expanded = !expanded
                bodyWrap.visibility = if (expanded) View.VISIBLE else View.GONE
                titleView.text = "${if (expanded) "▾" else "▸"} ${title.uppercase()}"
            }

            // Toolbar: Home Grid + Fit + Center
            val bar = makeRow(ctx, 0)
            bar.addView(TextView(ctx).apply {
                text = "QTH "
                setTextColor(TEXT_DIM)
                textSize = 11f
                typeface = MONO_BOLD
            })
            qthEdit = makeInput(ctx, "CM87", "", 0f).apply {
                layoutParams = LinearLayout.LayoutParams(dp(ctx, 76), WRAP_CONTENT).apply { setMargins(0, 0, dp(ctx, 4), 0) }
                gravity = Gravity.CENTER
            }
            bar.addView(qthEdit)
            bar.addView(makeButton(ctx, "Set", Color.rgb(30, 41, 59)) {
                val g = qthEdit.text.toString().trim().uppercase()
                if (MaidenheadGeo.isValidGrid(g)) {
                    qthEdit.setText(g.take(4))
                    onHomeGridSet(g.take(4))
                } else {
                    Toast.makeText(ctx, "Enter valid 4-char grid (e.g. CM87)", Toast.LENGTH_SHORT).show()
                }
            })
            bar.addView(View(ctx).apply { layoutParams = LinearLayout.LayoutParams(0, 1, 1f) })
            bar.addView(makeButton(ctx, "Fit", Color.rgb(30, 41, 59)) { mapView.fitToContent(true) })
            bar.addView(makeButton(ctx, "Home", Color.rgb(30, 41, 59)) { mapView.centerOnHome() })
            bodyWrap.addView(bar)

            // Filter toggles row
            val fltRow = makeRow(ctx, 5)
            fun makeChip(lbl: String, init: Boolean, activeCol: Int, onChange: (Boolean) -> Unit): Button {
                var on = init
                return makeButton(ctx, lbl, if (on) activeCol else Color.rgb(24, 34, 50), Color.WHITE, 1f) {}.also { btn ->
                    btn.textSize = 10f
                    btn.setOnClickListener {
                        on = !on
                        btn.background = roundedBg(if (on) activeCol else Color.rgb(24, 34, 50), 0, dp(ctx, 6).toFloat())
                        btn.setTextColor(if (on) Color.WHITE else TEXT_DIM)
                        onChange(on)
                        mapView.invalidate()
                    }
                }
            }
            fltRow.addView(makeChip("Heard", true, Color.rgb(37, 99, 235)) { mapView.showHeard = it })
            fltRow.addView(makeChip("Worked", true, Color.rgb(5, 150, 105)) { mapView.showWorked = it })
            fltRow.addView(makeChip("Active", true, Color.rgb(185, 28, 28)) { mapView.showActive = it })
            fltRow.addView(makeChip("Paths", true, Color.rgb(14, 116, 144)) { mapView.showPaths = it })
            fltRow.addView(makeChip("Labels", true, Color.rgb(51, 65, 85)) { mapView.showLabels = it })
            bodyWrap.addView(fltRow)

            // Native Canvas Map
            mapView.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(ctx, 270)).apply {
                setMargins(0, dp(ctx, 6), 0, 0)
            }
            mapView.onGridTapped = { entry, distAz -> showGridDialog(entry, distAz) }
            bodyWrap.addView(mapView)
            root.addView(bodyWrap)
        }

        fun update(homeGrid: String, callsign: String, scope: String, entries: Map<String, GridMapEntry>) {
            if (!qthEdit.hasFocus() && homeGrid.isNotEmpty()) {
                qthEdit.setText(homeGrid)
            }
            val nWorked = entries.values.count { it.status == "worked" }
            val home = MaidenheadGeo.gridToBounds(homeGrid)
            var maxKm = 0
            if (home != null) {
                for (e in entries.values) {
                    val gb = MaidenheadGeo.gridToBounds(e.grid) ?: continue
                    val d = MaidenheadGeo.distBearing(home.centerLat, home.centerLon, gb.centerLat, gb.centerLon)
                    if (d.km > maxKm) maxKm = d.km
                }
            }
            val dxStr = if (maxKm > 0) " · DX %,d km".format(maxKm) else ""
            kpiLabel.text = "${entries.size} grids · $nWorked worked$dxStr"
            mapView.update(homeGrid, callsign, scope, entries)
        }

        private fun showGridDialog(entry: GridMapEntry, distAz: MaidenheadGeo.DistAz?) {
            val subtitle = if (distAz != null) {
                "%,d km (%,d mi) · %03d° %s".format(distAz.km, distAz.mi, distAz.az, distAz.compass)
            } else {
                "Set Home Grid for distance & bearing"
            }
            val items = entry.stations.map { s ->
                "${s.call}  (${if (s.snr >= 0) "+" else ""}${s.snr} dB · ${s.hz} Hz · ${s.utc}) — $actionLabel"
            }.toTypedArray()
            AlertDialog.Builder(ctx)
                .setTitle("${entry.grid} · ${entry.status.uppercase()} ($subtitle)")
                .setItems(items) { _, which ->
                    entry.stations.getOrNull(which)?.let { onStationAction(it) }
                }
                .setNegativeButton("Close", null)
                .show()
        }
    }
}
