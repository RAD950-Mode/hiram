package org.hiram.phased.desks

import android.content.Context
import android.graphics.Color
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.*
import org.hiram.phased.desks.UiKit.AMBER
import org.hiram.phased.desks.UiKit.BG_WELL
import org.hiram.phased.desks.UiKit.BORDER
import org.hiram.phased.desks.UiKit.CYAN
import org.hiram.phased.desks.UiKit.EMERALD
import org.hiram.phased.desks.UiKit.MONO
import org.hiram.phased.desks.UiKit.MONO_BOLD
import org.hiram.phased.desks.UiKit.RED
import org.hiram.phased.desks.UiKit.SLATE
import org.hiram.phased.desks.UiKit.TEXT_DIM
import org.hiram.phased.desks.UiKit.TEXT_PRIMARY
import org.hiram.phased.desks.UiKit.dp
import org.hiram.phased.desks.UiKit.highlightBandStrip
import org.hiram.phased.desks.UiKit.makeBadge
import org.hiram.phased.desks.UiKit.makeBandStrip
import org.hiram.phased.desks.UiKit.makeButton
import org.hiram.phased.desks.UiKit.makeCard
import org.hiram.phased.desks.UiKit.makeInput
import org.hiram.phased.desks.UiKit.makeRow
import org.hiram.phased.desks.UiKit.roundedBg
import org.hiram.phased.radio.*
import org.json.JSONObject

/** 3. FT8 Desk — 15s UTC Slot Bar, QSO Sequencer, Band Activity, Free-Text/SOS, & Interactive Grid Map. */
class Ft8Desk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val slotBar = ProgressBar(ctx, null, android.R.attr.progressBarStyleHorizontal).apply { max = 150 }
    private val slotLabel = TextView(ctx)
    private val stagePill = makeBadge(ctx, "IDLE")
    private val nextTxBox = TextView(ctx)
    private val txHzLbl = makeBadge(ctx, "900 Hz", Color.rgb(60, 28, 28), Color.rgb(252, 165, 165))
    private val bandBtns: Map<String, Button>
    private val autoBtns = ArrayList<Button>()
    private val parBtns = ArrayList<Button>()
    private val pwrBtns = ArrayList<Button>()
    private val bwBtns = ArrayList<Button>()
    private val fltBtns = LinkedHashMap<String, Button>()
    private val trafficList = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val meList = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val freeTextInput: EditText
    private val gridMapCard: UiKit.GridMapCard
    private var filterMode = "all"
    private var lastState = HiramRadioState()

    init {
        // Band + UTC Slot + TX Hz Card
        val topCard = makeCard(ctx, "FT8 Operating Desk (15 s UTC)", txHzLbl)
        val (strip, btns) = makeBandStrip(ctx, HiramBands.FT8) { b, _ ->
            session.sendCommand(JSONObject().put("cmd", "set_band").put("mode", "ft8").put("band", b.name))
        }
        bandBtns = btns
        topCard.addView(strip)

        slotLabel.apply {
            text = "15 s UTC SLOT · EVEN (:00/:30)"
            setTextColor(CYAN); textSize = 11f; typeface = MONO_BOLD
        }
        topCard.addView(slotLabel)
        topCard.addView(slotBar)

        val hzRow = makeRow(ctx, 6)
        hzRow.addView(makeButton(ctx, "-50 Hz", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_set").put("tx_hz", (lastState.ft8.txHz - 50).coerceAtLeast(400)))
        })
        hzRow.addView(makeButton(ctx, "+50 Hz", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_set").put("tx_hz", (lastState.ft8.txHz + 50).coerceAtMost(1900)))
        })
        hzRow.addView(makeButton(ctx, "Clear TX Dodge", EMERALD, Color.WHITE, 1.4f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_set").put("dodge", true))
        })
        topCard.addView(hzRow)

        val parRow = makeRow(ctx, 5)
        listOf("Even :00/:30" to 0, "Odd :15/:45" to 1).forEach { (lbl, p) ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "ft8_set").put("parity", p))
            }
            parBtns.add(b); parRow.addView(b)
        }
        listOf("Auto OFF" to 0, "CQ" to 1, "ALL" to 2).forEach { (lbl, a) ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 0.7f) {
                session.sendCommand(JSONObject().put("cmd", "ft8_set").put("auto_answer", a))
            }
            autoBtns.add(b); parRow.addView(b)
        }
        topCard.addView(parRow)
        root.addView(topCard)

        // QSO Sequencer + PA Power + RF Filter + Free-Text
        val seqCard = makeCard(ctx, "FT8 QSO Sequencer", stagePill)
        nextTxBox.apply {
            text = "— STANDBY (RX ONLY) —"
            setTextColor(Color.rgb(253, 230, 138)); textSize = 13.5f; typeface = MONO_BOLD
            setPadding(dp(ctx, 10), dp(ctx, 8), dp(ctx, 10), dp(ctx, 8))
            background = roundedBg(BG_WELL, BORDER, dp(ctx, 7).toFloat(), dp(ctx, 1))
        }
        seqCard.addView(nextTxBox)

        val actRow = makeRow(ctx, 6)
        actRow.addView(makeButton(ctx, "Call CQ", EMERALD, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("cq", true))
        })
        actRow.addView(makeButton(ctx, "Halt TX", RED, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("halt", true))
        })
        actRow.addView(makeButton(ctx, "Self-Cal", Color.rgb(30, 41, 59), Color.WHITE, 0.9f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_set").put("self_cal", true))
        })
        seqCard.addView(actRow)

        val pwrRow = makeRow(ctx, 6)
        listOf("1 W", "2.5 W", "5 W").forEachIndexed { i, lbl ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "rad950_pwr").put("power", i))
            }
            pwrBtns.add(b); pwrRow.addView(b)
        }
        listOf("2.2k", "3.0k", "4.0k").forEachIndexed { i, lbl ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 0.9f) {
                session.sendCommand(JSONObject().put("cmd", "rad950_bw").put("bw", i))
            }
            bwBtns.add(b); pwrRow.addView(b)
        }
        seqCard.addView(pwrRow)

        val ftRow = makeRow(ctx, 6)
        freeTextInput = makeInput(ctx, "13-char Free-Text (e.g. TNX 73)", "", 1f)
        ftRow.addView(freeTextInput)
        ftRow.addView(makeButton(ctx, "Send", Color.rgb(14, 116, 144)) {
            val t = freeTextInput.text.toString().trim().uppercase().take(13)
            if (t.isNotEmpty()) session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("free_text", t))
        })
        ftRow.addView(makeButton(ctx, "SOS", AMBER, Color.BLACK) {
            val sos = "SOS ${lastState.callsign.ifEmpty { "NQ6N" }} ${session.resolveHomeGrid()}".trim().take(13)
            freeTextInput.setText(sos)
        })
        seqCard.addView(ftRow)
        root.addView(seqCard)

        // Band Activity Card
        val actCard = makeCard(ctx, "Band Activity (Tap Row to Reply)")
        val fltRow = makeRow(ctx, 0)
        listOf("all" to "All", "cq" to "CQ Only", "me" to "To Me").forEach { (k, lbl) ->
            val b = makeButton(ctx, lbl, if (k == "all") Color.rgb(14, 116, 144) else SLATE, Color.WHITE, 1f) {
                filterMode = k
                render(lastState)
            }
            fltBtns[k] = b; fltRow.addView(b)
        }
        fltRow.addView(makeButton(ctx, "Clear", Color.rgb(30, 41, 59)) { session.clearFt8Log() })
        actCard.addView(fltRow)
        trafficList.setPadding(0, dp(ctx, 6), 0, 0)
        actCard.addView(trafficList)
        root.addView(actCard)

        // Directed-to-Me Card
        val meCard = makeCard(ctx, "Directed to My Callsign")
        meCard.addView(meList)
        root.addView(meCard)

        // Interactive Maidenhead Grid & Great-Circle Path Map
        gridMapCard = UiKit.GridMapCard(
            ctx = ctx,
            title = "FT8 Path & Maidenhead Grid Map",
            actionLabel = "Reply",
            onHomeGridSet = { g -> session.homeGridOverride = g },
            onStationAction = { stn ->
                if (stn.radioIdx >= 0) {
                    session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("answer_idx", stn.radioIdx))
                } else {
                    val hz = ((stn.hz.coerceIn(400, 1900) + 25) / 50) * 50
                    session.sendCommand(JSONObject().put("cmd", "ft8_set").put("tx_hz", hz))
                }
            },
        )
        root.addView(gridMapCard.root)
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        val slotSec = ((System.currentTimeMillis() % 15_000L) / 100L).toInt()
        val isEven = ((System.currentTimeMillis() / 15_000L) % 2L) == 0L
        slotBar.progress = slotSec
        slotLabel.text = "15 s UTC SLOT · ${if (isEven) "EVEN (:00/:30)" else "ODD (:15/:45)"} · ${"%.1f".format(slotSec / 10.0)}s · Saved ${state.rad950.savedCount}"
        txHzLbl.text = "${state.ft8.txHz} Hz"
        stagePill.text = state.ft8.stage.uppercase()
        stagePill.background = roundedBg(if (state.ft8.stage == "idle") SLATE else EMERALD, 0, dp(ctx, 5).toFloat())
        nextTxBox.text = state.ft8.txMsg.ifEmpty {
            when (state.ft8.stage) {
                "idle" -> "— STANDBY (RX ONLY) —"
                "cq" -> "CQ ${state.callsign} ${session.resolveHomeGrid()}".trim()
                else -> "${state.ft8.peer} ${state.callsign}".trim()
            }
        }
        highlightBandStrip(bandBtns, state.band, HiramBands.FT8.filter { it.txOk }.map { it.name }.toSet())
        parBtns.forEachIndexed { i, b -> b.background = roundedBg(if (state.ft8.parity == i) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat()) }
        autoBtns.forEachIndexed { i, b -> b.background = roundedBg(if (state.ft8.autoAnswer == i) EMERALD else SLATE, 0, dp(ctx, 7).toFloat()) }
        pwrBtns.forEachIndexed { i, b -> b.background = roundedBg(if (state.rad950.pwr == i) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat()) }
        bwBtns.forEachIndexed { i, b -> b.background = roundedBg(if (state.rad950.bw == i) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat()) }
        fltBtns.forEach { (k, b) -> b.background = roundedBg(if (k == filterMode) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat()) }

        // Render Band Activity rows
        val rows = synchronized(session.ft8Log) { session.ft8Log.toList() }
        val myUp = state.callsign.uppercase()
        val filtered = rows.filter { r ->
            val t = r.text.uppercase()
            when (filterMode) {
                "cq" -> t.startsWith("CQ ")
                "me" -> myUp.isNotEmpty() && t.contains(myUp)
                else -> true
            }
        }.take(24)

        trafficList.removeAllViews()
        if (filtered.isEmpty()) {
            trafficList.addView(TextView(ctx).apply {
                text = "Listening for 15 s FT8 frames…"
                setTextColor(TEXT_DIM); textSize = 11.5f; typeface = MONO
            })
        } else {
            for (r in filtered) {
                val tUp = r.text.uppercase()
                val isMe = myUp.isNotEmpty() && tUp.contains(myUp)
                val isCq = tUp.startsWith("CQ ")
                val bg = when {
                    isMe -> Color.rgb(58, 22, 26)
                    isCq -> Color.rgb(16, 44, 34)
                    else -> BG_WELL
                }
                val row = LinearLayout(ctx).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    background = roundedBg(bg, BORDER, dp(ctx, 6).toFloat(), dp(ctx, 1))
                    setPadding(dp(ctx, 8), dp(ctx, 6), dp(ctx, 8), dp(ctx, 6))
                    layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, 0, 0, dp(ctx, 3)) }
                    setOnClickListener {
                        val radioIdx = state.ft8Rows.indexOfFirst { it.hz == r.hz && it.text == r.text }
                        if (radioIdx >= 0) {
                            session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("answer_idx", radioIdx))
                        } else {
                            val hz = ((r.hz.coerceIn(400, 1900) + 25) / 50) * 50
                            session.sendCommand(JSONObject().put("cmd", "ft8_set").put("tx_hz", hz))
                        }
                    }
                }
                row.addView(TextView(ctx).apply {
                    text = "${r.utc.takeLast(5)}  ${if (r.snr >= 0) "+" else ""}${r.snr}dB  ${r.hz}Hz"
                    setTextColor(TEXT_DIM); textSize = 10.5f; typeface = MONO
                    setPadding(0, 0, dp(ctx, 8), 0)
                })
                row.addView(TextView(ctx).apply {
                    text = r.text
                    setTextColor(if (isMe) Color.rgb(254, 202, 202) else if (isCq) Color.rgb(167, 243, 208) else TEXT_PRIMARY)
                    textSize = 11.5f; typeface = MONO_BOLD
                    layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
                })
                trafficList.addView(row)
            }
        }

        // Directed to me
        val mine = if (myUp.isNotEmpty()) rows.filter { it.text.uppercase().contains(myUp) }.take(8) else emptyList()
        meList.removeAllViews()
        if (mine.isEmpty()) {
            meList.addView(TextView(ctx).apply {
                text = "No frames directed to ${myUp.ifEmpty { "your callsign" }} yet…"
                setTextColor(TEXT_DIM); textSize = 11f; typeface = MONO
            })
        } else {
            for (r in mine) {
                meList.addView(TextView(ctx).apply {
                    text = "[${r.utc}] ${if (r.snr >= 0) "+" else ""}${r.snr}dB ${r.hz}Hz  ${r.text}"
                    setTextColor(Color.rgb(254, 202, 202)); textSize = 11.5f; typeface = MONO_BOLD
                    setPadding(0, dp(ctx, 2), 0, dp(ctx, 2))
                })
            }
        }

        // Grid Map
        val scope = "${state.band.ifEmpty { "" }} FT8".trim()
        gridMapCard.update(session.resolveHomeGrid(), state.callsign, scope, session.buildGridMapEntries(HiramMode.FT8))
    }
}

/** 4. WSPR-2 Propagation Beacon & Spots Map Desk. */
class WsprDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val slotBar = ProgressBar(ctx, null, android.R.attr.progressBarStyleHorizontal).apply { max = 120 }
    private val slotLbl = TextView(ctx)
    private val bcnBadge = makeBadge(ctx, "STANDBY")
    private val payloadView = TextView(ctx)
    private val bandBtns: Map<String, Button>
    private val dutyBtns = ArrayList<Button>()
    private val dbmBtns = ArrayList<Button>()
    private val driftLbl = TextView(ctx)
    private val driftSeek: SeekBar
    private val spotsList = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val gridMapCard: UiKit.GridMapCard
    private var lastState = HiramRadioState()

    init {
        val topCard = makeCard(ctx, "WSPR-2 Beacon (120 s Window)", bcnBadge)
        val (strip, btns) = makeBandStrip(ctx, HiramBands.WSPR) { b, _ ->
            session.sendCommand(JSONObject().put("cmd", "set_band").put("mode", "wspr").put("band", b.name))
        }
        bandBtns = btns
        topCard.addView(strip)

        slotLbl.apply { setTextColor(CYAN); textSize = 11f; typeface = MONO_BOLD }
        topCard.addView(slotLbl)
        topCard.addView(slotBar)

        payloadView.apply {
            text = "— — 27 dBm"
            setTextColor(Color.rgb(253, 230, 138)); textSize = 14f; typeface = MONO_BOLD
            setPadding(dp(ctx, 10), dp(ctx, 7), dp(ctx, 10), dp(ctx, 7))
            background = roundedBg(BG_WELL, BORDER, dp(ctx, 7).toFloat(), dp(ctx, 1))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(ctx, 6), 0, 0) }
        }
        topCard.addView(payloadView)

        val actRow = makeRow(ctx, 6)
        actRow.addView(makeButton(ctx, "Arm Beacon", EMERALD, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "wspr_beacon").put("beacon", 1))
        })
        actRow.addView(makeButton(ctx, "Stop TX", RED, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "wspr_beacon").put("beacon", 0))
        })
        actRow.addView(makeButton(ctx, "Dodge QRM", AMBER, Color.BLACK, 1f) {
            session.sendCommand(JSONObject().put("cmd", "wspr_set").put("dodge", true))
        })
        topCard.addView(actRow)

        val dutyRow = makeRow(ctx, 6)
        listOf("20%", "33%", "50%", "100%").forEachIndexed { idx, lbl ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "wspr_set").put("duty", idx))
            }
            dutyBtns.add(b); dutyRow.addView(b)
        }
        topCard.addView(dutyRow)

        val dbmRow = makeRow(ctx, 5)
        listOf(20, 23, 27, 30, 33).forEach { dbm ->
            val b = makeButton(ctx, "${dbm}dBm", SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "wspr_set").put("dbm", dbm))
            }
            dbmBtns.add(b); dbmRow.addView(b)
        }
        topCard.addView(dbmRow)

        driftLbl.apply {
            text = "PA Thermal Drift Pre-Comp: 0 mHz/min"
            setTextColor(TEXT_DIM); textSize = 11f; typeface = MONO
            setPadding(0, dp(ctx, 6), 0, 0)
        }
        driftSeek = SeekBar(ctx).apply {
            max = 400 // -2000..+2000 in 10 mHz steps
            progress = 200
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(sb: SeekBar?, p: Int, fromUser: Boolean) {
                    driftLbl.text = "PA Thermal Drift Pre-Comp: %+d mHz/min".format((p - 200) * 10)
                }
                override fun onStartTrackingTouch(sb: SeekBar?) {}
                override fun onStopTrackingTouch(sb: SeekBar?) {
                    val v = ((sb?.progress ?: 200) - 200) * 10
                    session.sendCommand(JSONObject().put("cmd", "wspr_drift").put("drift_mhz_min", v))
                }
            })
        }
        topCard.addView(driftLbl)
        topCard.addView(driftSeek)
        root.addView(topCard)

        val spotsCard = makeCard(ctx, "WSPR-2 Decoded Spots")
        spotsCard.addView(makeButton(ctx, "Clear Spots", Color.rgb(30, 41, 59)) { session.clearWsprLog() })
        spotsList.setPadding(0, dp(ctx, 6), 0, 0)
        spotsCard.addView(spotsList)
        root.addView(spotsCard)

        gridMapCard = UiKit.GridMapCard(
            ctx = ctx,
            title = "WSPR-2 Propagation Path Map",
            actionLabel = "Spot Info",
            onHomeGridSet = { g -> session.homeGridOverride = g },
            onStationAction = { stn -> Toast.makeText(ctx, "${stn.call} (${stn.grid}) ${stn.snr} dB", Toast.LENGTH_SHORT).show() },
        )
        root.addView(gridMapCard.root)
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        val sec = ((System.currentTimeMillis() / 1000L) % 120L).toInt()
        slotBar.progress = sec
        slotLbl.text = "120 s WSPR WINDOW · %02d:%02d / 02:00 · TX Hz %d".format(sec / 60, sec % 60, state.wspr.txHz)
        bcnBadge.text = if (state.wspr.beaconOn) "ARMED (${state.wspr.duty})" else "STANDBY"
        bcnBadge.background = roundedBg(if (state.wspr.beaconOn) EMERALD else SLATE, 0, dp(ctx, 5).toFloat())
        payloadView.text = "${state.callsign.ifEmpty { "NOCALL" }}  ${session.resolveHomeGrid().ifEmpty { "----" }}  ${state.wspr.dbm} dBm"
        highlightBandStrip(bandBtns, state.band, HiramBands.WSPR.filter { it.txOk }.map { it.name }.toSet())
        listOf("20%", "33%", "50%", "100%").forEachIndexed { i, lbl ->
            dutyBtns[i].background = roundedBg(if (state.wspr.duty == lbl) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }
        listOf(20, 23, 27, 30, 33).forEachIndexed { i, dbm ->
            dbmBtns[i].background = roundedBg(if (state.wspr.dbm == dbm) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }

        val home = MaidenheadGeo.gridToBounds(session.resolveHomeGrid())
        val rows = synchronized(session.wsprLog) { session.wsprLog.toList() }.take(24)
        spotsList.removeAllViews()
        if (rows.isEmpty()) {
            spotsList.addView(TextView(ctx).apply {
                text = "Listening for 2-minute WSPR-2 spots…"
                setTextColor(TEXT_DIM); textSize = 11.5f; typeface = MONO
            })
        } else {
            for (r in rows) {
                val gb = MaidenheadGeo.gridToBounds(r.grid)
                val distStr = if (home != null && gb != null) {
                    val d = MaidenheadGeo.distBearing(home.centerLat, home.centerLon, gb.centerLat, gb.centerLon)
                    " · %,d km %03d°".format(d.km, d.az)
                } else ""
                spotsList.addView(TextView(ctx).apply {
                    text = "${r.utc.takeLast(5)}  ${r.call}  ${r.grid}  ${if (r.snr >= 0) "+" else ""}${r.snr}dB  ${r.dbm}dBm$distStr"
                    setTextColor(TEXT_PRIMARY); textSize = 11f; typeface = MONO
                    setPadding(dp(ctx, 6), dp(ctx, 5), dp(ctx, 6), dp(ctx, 5))
                    background = roundedBg(BG_WELL, BORDER, dp(ctx, 5).toFloat(), dp(ctx, 1))
                    layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, 0, 0, dp(ctx, 3)) }
                })
            }
        }
        val scope = "${state.band.ifEmpty { "" }} WSPR".trim()
        gridMapCard.update(session.resolveHomeGrid(), state.callsign, scope, session.buildGridMapEntries(HiramMode.WSPR))
    }
}

/** 5. Scatter MS / Tropo / EME Desk (MSK144, ISCAT, JT4, HSCW + Interactive Grid Map). */
class ScatterDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val seqBadge = makeBadge(ctx, "WATCHING")
    private val slotBar = ProgressBar(ctx, null, android.R.attr.progressBarStyleHorizontal).apply { max = 100 }
    private val slotLbl = TextView(ctx)
    private val bandBtns: Map<String, Button>
    private val subBtns = ArrayList<Button>()
    private val oddBtns = ArrayList<Button>()
    private val burstMsgEdit: EditText
    private val burstFreqEdit: EditText
    private val burstFleaCheck: CheckBox
    private val pingList = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val gridMapCard: UiKit.GridMapCard
    private var lastState = HiramRadioState()

    init {
        val topCard = makeCard(ctx, "Scatter (Meteor / Tropo / EME)", seqBadge)
        val (strip, btns) = makeBandStrip(ctx, HiramBands.SCATTER) { _, idx ->
            session.sendCommand(JSONObject().put("cmd", "scatter_set").put("band_idx", idx))
        }
        bandBtns = btns
        topCard.addView(strip)

        val subScroll = HorizontalScrollView(ctx).apply { isHorizontalScrollBarEnabled = false }
        val subRow = LinearLayout(ctx).apply { orientation = LinearLayout.HORIZONTAL }
        HiramBands.SCATTER_SUBS.forEachIndexed { idx, name ->
            val b = makeButton(ctx, name, SLATE) {
                session.sendCommand(JSONObject().put("cmd", "scatter_set").put("sub", idx))
            }
            subBtns.add(b); subRow.addView(b)
        }
        subScroll.addView(subRow)
        topCard.addView(subScroll)

        slotLbl.apply {
            setTextColor(CYAN); textSize = 11f; typeface = MONO_BOLD
            setPadding(0, dp(ctx, 6), 0, 0)
        }
        topCard.addView(slotLbl)
        topCard.addView(slotBar)

        val seqRow = makeRow(ctx, 6)
        listOf("Even" to 0, "Odd" to 1).forEach { (lbl, odd) ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 0.7f) {
                session.sendCommand(JSONObject().put("cmd", "scatter_set").put("odd", odd))
            }
            oddBtns.add(b); seqRow.addView(b)
        }
        seqRow.addView(makeButton(ctx, "Arm UTC CQ", EMERALD, Color.WHITE, 1.1f) {
            session.sendCommand(JSONObject().put("cmd", "scatter_tx").put("armed", 1))
        })
        seqRow.addView(makeButton(ctx, "Stop", RED, Color.WHITE, 0.8f) {
            session.sendCommand(JSONObject().put("cmd", "scatter_tx").put("armed", 0))
        })
        topCard.addView(seqRow)
        root.addView(topCard)

        // Direct One-Shot Burst (aux_tx)
        val burstCard = makeCard(ctx, "Direct One-Shot Scatter Burst (aux_tx)")
        val bRow = makeRow(ctx, 0)
        burstMsgEdit = makeInput(ctx, "CQ NQ6N CM87", "CQ NQ6N CM87", 1.3f)
        burstFreqEdit = makeInput(ctx, "50260000", "50260000", 0.8f).apply {
            inputType = InputType.TYPE_CLASS_NUMBER
        }
        bRow.addView(burstMsgEdit)
        bRow.addView(burstFreqEdit)
        burstCard.addView(bRow)
        burstFleaCheck = CheckBox(ctx).apply {
            text = "Flea 0V Bench Safe"
            setTextColor(TEXT_DIM); textSize = 11f; typeface = MONO; isChecked = true
        }
        burstCard.addView(burstFleaCheck)
        burstCard.addView(makeButton(ctx, "Fire One-Shot Burst Now", Color.rgb(14, 116, 144), Color.WHITE, 0f) {
            val subName = HiramBands.SCATTER_SUBS.getOrElse(lastState.scatter.sub) { "MSK144" }.lowercase()
            val hz = burstFreqEdit.text.toString().toLongOrNull() ?: lastState.freqHz.takeIf { it >= 18_000_000L } ?: 50_260_000L
            session.sendCommand(
                JSONObject()
                    .put("cmd", "aux_tx")
                    .put("mode", subName)
                    .put("freq", hz)
                    .put("text", burstMsgEdit.text.toString().trim().uppercase())
                    .put("flea", burstFleaCheck.isChecked)
                    .put("power", lastState.rad950.pwr)
            )
        }.apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(ctx, 4), 0, 0) }
        })
        root.addView(burstCard)

        // Ping Decoder List
        val pingCard = makeCard(ctx, "Meteor / Scatter Ping Decoder (Tap to Stage)")
        pingCard.addView(makeButton(ctx, "Clear Pings", Color.rgb(30, 41, 59)) { session.clearScatterLog() })
        pingList.setPadding(0, dp(ctx, 6), 0, 0)
        pingCard.addView(pingList)
        root.addView(pingCard)

        // Interactive Maidenhead Grid & Great-Circle Path Map
        gridMapCard = UiKit.GridMapCard(
            ctx = ctx,
            title = "Scatter Path & Maidenhead Grid Map",
            actionLabel = "Stage Reply",
            onHomeGridSet = { g -> session.homeGridOverride = g },
            onStationAction = { stn ->
                val me = lastState.callsign.ifEmpty { "NQ6N" }.uppercase()
                val rpt = "${stn.call} $me R${if (stn.snr >= 0) "+" else "-"}${"%02d".format(kotlin.math.abs(stn.snr))}"
                burstMsgEdit.setText(rpt)
                Toast.makeText(ctx, "Staged scatter reply → $rpt", Toast.LENGTH_SHORT).show()
            },
        )
        root.addView(gridMapCard.root)
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        val subName = HiramBands.SCATTER_SUBS.getOrElse(state.scatter.sub) { "MSK144" }
        val period = if (state.scatter.sub in 3..5) 60 else 15
        val sec = ((System.currentTimeMillis() / 1000.0) % period)
        slotBar.progress = ((sec / period) * 100.0).toInt().coerceIn(0, 100)
        slotLbl.text = "$period s $subName · ${if (state.scatter.odd) "ODD" else "EVEN"} · ${"%.1f".format(sec)}s"
        seqBadge.text = when {
            state.scatter.tx -> "BURST TX"
            state.scatter.armed -> "ARMED"
            else -> "WATCHING"
        }
        seqBadge.background = roundedBg(if (state.scatter.tx) RED else if (state.scatter.armed) EMERALD else SLATE, 0, dp(ctx, 5).toFloat())
        highlightBandStrip(bandBtns, HiramBands.SCATTER.getOrElse(state.scatter.bandIdx) { HiramBands.SCATTER[0] }.name, HiramBands.SCATTER.map { it.name }.toSet())
        subBtns.forEachIndexed { i, b -> b.background = roundedBg(if (i == state.scatter.sub) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat()) }
        oddBtns.forEachIndexed { i, b -> b.background = roundedBg(if ((if (state.scatter.odd) 1 else 0) == i) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat()) }
        if (!burstFreqEdit.hasFocus() && state.freqHz > 0) burstFreqEdit.setText(state.freqHz.toString())

        val rows = synchronized(session.scatLog) { session.scatLog.toList() }.take(20)
        pingList.removeAllViews()
        if (rows.isEmpty()) {
            pingList.addView(TextView(ctx).apply {
                text = "Monitoring for MSK144 / ISCAT / JT4 pings…"
                setTextColor(TEXT_DIM); textSize = 11.5f; typeface = MONO
            })
        } else {
            for (r in rows) {
                pingList.addView(TextView(ctx).apply {
                    text = "${r.utc.takeLast(5)}  ${if (r.snr >= 0) "+" else ""}${r.snr}dB  ${r.hz}Hz  ${r.text}"
                    setTextColor(Color.rgb(249, 168, 212)); textSize = 11.5f; typeface = MONO_BOLD
                    setPadding(dp(ctx, 8), dp(ctx, 6), dp(ctx, 8), dp(ctx, 6))
                    background = roundedBg(BG_WELL, BORDER, dp(ctx, 5).toFloat(), dp(ctx, 1))
                    layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, 0, 0, dp(ctx, 3)) }
                    setOnClickListener {
                        val me = state.callsign.ifEmpty { "NQ6N" }.uppercase()
                        val peer = MaidenheadGeo.parseGridMessage(r.text, me)?.call ?: "DX"
                        val rpt = "$peer $me R${if (r.snr >= 0) "+" else "-"}${"%02d".format(kotlin.math.abs(r.snr))}"
                        burstMsgEdit.setText(rpt)
                        Toast.makeText(ctx, "Staged → $rpt", Toast.LENGTH_SHORT).show()
                    }
                })
            }
        }
        val scope = "${state.band.ifEmpty { "" }} $subName".trim()
        gridMapCard.update(session.resolveHomeGrid(), state.callsign, scope, session.buildGridMapEntries(HiramMode.SCATTER))
    }
}

/** 6. JS8Call Keyboard-to-Keyboard Desk. */
class Js8Desk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val bandBtns: Map<String, Button>
    private val logView = TextView(ctx)
    private val msgInput: EditText

    init {
        val card = makeCard(ctx, "JS8Call Keyboard-to-Keyboard")
        val (strip, btns) = makeBandStrip(ctx, HiramBands.JS8) { b, _ ->
            session.sendCommand(JSONObject().put("cmd", "set_band").put("mode", "js8call").put("band", b.name))
        }
        bandBtns = btns
        card.addView(strip)

        logView.apply {
            text = "Listening for JS8Call 15 s frames…"
            setTextColor(Color.rgb(221, 214, 254)); textSize = 11.5f; typeface = MONO
            setPadding(dp(ctx, 8), dp(ctx, 8), dp(ctx, 8), dp(ctx, 8))
            background = roundedBg(BG_WELL, BORDER, dp(ctx, 6).toFloat(), dp(ctx, 1))
            minLines = 6
        }
        card.addView(logView)

        val row = makeRow(ctx, 6)
        msgInput = makeInput(ctx, "Message (e.g. @ALLCALL CQ GRID CM87)", "", 1f)
        row.addView(msgInput)
        row.addView(makeButton(ctx, "Send", EMERALD) {
            val t = msgInput.text.toString().trim().uppercase().take(13)
            if (t.isNotEmpty()) {
                session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("free_text", t))
                msgInput.setText("")
            }
        })
        card.addView(row)

        val qRow = makeRow(ctx, 5)
        qRow.addView(makeButton(ctx, "Call CQ", Color.rgb(14, 116, 144), Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("cq", true))
        })
        qRow.addView(makeButton(ctx, "Heartbeat", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "key").put("key", "2"))
        })
        qRow.addView(makeButton(ctx, "Halt TX", RED, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ft8_tx").put("halt", true))
        })
        card.addView(qRow)
        root.addView(card)
    }

    override fun render(state: HiramRadioState) {
        highlightBandStrip(bandBtns, state.band, HiramBands.JS8.filter { it.txOk }.map { it.name }.toSet())
        val rows = synchronized(session.js8Log) { session.js8Log.toList() }.take(16)
        logView.text = if (rows.isEmpty()) "Listening for JS8Call 15 s frames…" else rows.joinToString("\n") {
            "[${it.utc.takeLast(5)}] ${if (it.snr >= 0) "+" else ""}${it.snr}dB  ${it.text}"
        }
    }
}

/** 7. Digital Multi-Mode QSO Desk (FT4 / BPSK31 / RTTY / FM-Hell / QRSS). */
class DigiDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val modes = listOf("ft4" to "FT4", "bpsk31" to "BPSK31", "rtty" to "RTTY", "fmhell" to "FM-Hell", "qrss" to "QRSS")
    private var selectedMode = "ft4"
    private val modeBtns = LinkedHashMap<String, Button>()
    private val copyView = TextView(ctx)
    private val textInput: EditText
    private val freqInput: EditText
    private val fleaCheck: CheckBox
    private var lastState = HiramRadioState()

    init {
        val card = makeCard(ctx, "Digital Modes (FT4 · BPSK31 · RTTY · Hell · QRSS)")
        val mRow = makeRow(ctx, 0)
        modes.forEach { (id, lbl) ->
            val b = makeButton(ctx, lbl, if (id == selectedMode) Color.rgb(14, 116, 144) else SLATE, Color.WHITE, 1f) {
                selectedMode = id
                updateModeBtns()
            }
            modeBtns[id] = b; mRow.addView(b)
        }
        card.addView(mRow)

        copyView.apply {
            text = "Waiting for decoded digital text…"
            setTextColor(Color.rgb(153, 246, 228)); textSize = 12f; typeface = MONO
            setPadding(dp(ctx, 8), dp(ctx, 8), dp(ctx, 8), dp(ctx, 8))
            background = roundedBg(BG_WELL, BORDER, dp(ctx, 6).toFloat(), dp(ctx, 1))
            minLines = 5
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(ctx, 6), 0, 0) }
        }
        card.addView(copyView)

        val tRow = makeRow(ctx, 6)
        textInput = makeInput(ctx, "CQ CQ DE NQ6N CM87", "CQ NQ6N CM87", 1.3f)
        freqInput = makeInput(ctx, "28180000", "28180000", 0.8f).apply { inputType = InputType.TYPE_CLASS_NUMBER }
        tRow.addView(textInput)
        tRow.addView(freqInput)
        card.addView(tRow)

        fleaCheck = CheckBox(ctx).apply {
            text = "Flea 0V Bench Safe"
            setTextColor(TEXT_DIM); textSize = 11f; typeface = MONO; isChecked = true
        }
        card.addView(fleaCheck)

        val sendRow = makeRow(ctx, 4)
        sendRow.addView(makeButton(ctx, "Transmit Frame", EMERALD, Color.WHITE, 1.3f) {
            val hz = freqInput.text.toString().toLongOrNull() ?: lastState.freqHz.takeIf { it >= 18_000_000L } ?: 28_180_000L
            session.sendCommand(
                JSONObject()
                    .put("cmd", "aux_tx")
                    .put("mode", selectedMode)
                    .put("freq", hz)
                    .put("text", textInput.text.toString().trim().uppercase())
                    .put("flea", fleaCheck.isChecked)
                    .put("power", lastState.rad950.pwr)
            )
        })
        sendRow.addView(makeButton(ctx, "Halt TX", RED, Color.WHITE, 0.7f) {
            session.sendCommand(JSONObject().put("cmd", "halt_tx"))
        })
        card.addView(sendRow)
        root.addView(card)
    }

    private fun updateModeBtns() {
        modeBtns.forEach { (id, b) ->
            b.background = roundedBg(if (id == selectedMode) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        if (!freqInput.hasFocus() && state.freqHz > 0) freqInput.setText(state.freqHz.toString())
        val chunks = ArrayList<String>()
        if (state.rad950.auxRx.isNotEmpty()) chunks.add(state.rad950.auxRx)
        for (r in state.ft8Rows) chunks.add("[${r.snr}dB ${r.hz}Hz] ${r.text}")
        if (chunks.isNotEmpty()) copyView.text = chunks.joinToString("\n")
    }
}
