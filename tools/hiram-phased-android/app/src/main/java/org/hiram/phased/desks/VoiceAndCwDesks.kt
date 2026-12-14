package org.hiram.phased.desks

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.text.InputType
import android.view.Gravity
import android.view.MotionEvent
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
import org.hiram.phased.ui.IonoChartView
import org.hiram.phased.ui.RfiSpectrumView
import org.hiram.phased.ui.SatSkyplotView
import org.json.JSONObject

interface HiramDesk {
    val root: View
    fun render(state: HiramRadioState)
}

/** 1. SSB Voice Transceiver Desk (USB/LSB, CESSB, IF BW, PA Power, Hold-to-Talk Mic PTT). */
class SsbDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
    private val requestMicPermission: () -> Boolean,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val vfoTxt = TextView(ctx)
    private val bandPill = makeBadge(ctx, "—")
    private val bandBtns: Map<String, Button>
    private val sbBtns = LinkedHashMap<String, Button>()
    private val pwrBtns = ArrayList<Button>()
    private val bwBtns = ArrayList<Button>()
    private val cessbBtn: Button
    private val pttBtn: Button
    private val fleaCheck: CheckBox
    private var lastState = HiramRadioState()

    init {
        val vfoCard = makeCard(ctx, "SSB VFO & Sideband", bandPill)
        vfoTxt.apply {
            text = "28.40000 MHz  USB"
            setTextColor(Color.WHITE)
            textSize = 22f
            typeface = MONO_BOLD
            gravity = Gravity.CENTER
            setPadding(0, dp(ctx, 2), 0, dp(ctx, 6))
        }
        vfoCard.addView(vfoTxt)

        val (strip, btns) = makeBandStrip(ctx, HiramBands.SSB) { b, _ ->
            session.sendCommand(JSONObject().put("cmd", "set_band").put("mode", "ssb").put("band", b.name))
        }
        bandBtns = btns
        vfoCard.addView(strip)

        val stepRow = makeRow(ctx, 2)
        listOf(-5000 to "-5k", -1000 to "-1k", -100 to "-100", 100 to "+100", 1000 to "+1k", 5000 to "+5k").forEach { (d, lbl) ->
            stepRow.addView(makeButton(ctx, lbl, Color.rgb(24, 34, 52), Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "tune").put("delta_hz", d))
            })
        }
        vfoCard.addView(stepRow)
        root.addView(vfoCard)

        // Sideband + IF Filter + CESSB + Power
        val ctrlCard = makeCard(ctx, "Voice DSP & PA Controls")
        val sbRow = makeRow(ctx, 0)
        listOf("USB", "LSB").forEach { sb ->
            val b = makeButton(ctx, sb, SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "ssb_set").put("sb", sb))
            }
            sbBtns[sb] = b
            sbRow.addView(b)
        }
        cessbBtn = makeButton(ctx, "CESSB: ON", EMERALD, Color.WHITE, 1.3f) {
            session.sendCommand(JSONObject().put("cmd", "ssb_set").put("cessb", !lastState.ssb.cessb))
        }
        sbRow.addView(cessbBtn)
        ctrlCard.addView(sbRow)

        val bwRow = makeRow(ctx, 6)
        listOf("1.8k" to 2, "2.2k" to 3, "3.0k" to 4, "4.0k" to 5).forEach { (lbl, idx) ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "ssb_set").put("bw", idx))
            }
            bwBtns.add(b)
            bwRow.addView(b)
        }
        ctrlCard.addView(bwRow)

        val pwrRow = makeRow(ctx, 6)
        listOf("Low 1W", "Mid 2.5W", "High 5W").forEachIndexed { idx, lbl ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "ssb_set").put("pwr", idx))
            }
            pwrBtns.add(b)
            pwrRow.addView(b)
        }
        ctrlCard.addView(pwrRow)

        val utilRow = makeRow(ctx, 6)
        utilRow.addView(makeButton(ctx, "1.5s Self-Cal", Color.rgb(30, 41, 59), Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ssb_set").put("self_cal", true))
        })
        utilRow.addView(makeButton(ctx, "Notch Toggle", Color.rgb(30, 41, 59), Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "ssb_set").put("notch", !lastState.ssb.notch))
        })
        ctrlCard.addView(utilRow)
        root.addView(ctrlCard)

        // Hold-to-Talk Polar Mic PTT Card
        val pttCard = makeCard(ctx, "Polar Voice PTT (Phone Mic → Radio)")
        fleaCheck = CheckBox(ctx).apply {
            text = "Flea 0V Bench Safe Mode (zero PA drive)"
            setTextColor(TEXT_DIM)
            textSize = 11.5f
            typeface = MONO
            isChecked = false
        }
        pttCard.addView(fleaCheck)

        pttBtn = Button(ctx).apply {
            text = "HOLD TO TALK (MIC PTT)"
            setTextColor(Color.WHITE)
            textSize = 14f
            typeface = MONO_BOLD
            background = roundedBg(Color.rgb(153, 27, 27), RED, dp(ctx, 10).toFloat(), dp(ctx, 2))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(ctx, 56)).apply {
                setMargins(0, dp(ctx, 6), 0, 0)
            }
        }
        @SuppressLint("ClickableViewAccessibility")
        pttBtn.setOnTouchListener { v, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    v.parent?.requestDisallowInterceptTouchEvent(true)
                    if (requestMicPermission()) {
                        val f = lastState.freqHz.takeIf { it >= 18_000_000L } ?: 28_400_000L
                        val ok = session.startVoicePtt(f, lastState.ssb.sideband, lastState.ssb.cessb, lastState.ssb.pwr, fleaCheck.isChecked)
                        if (ok) {
                            pttBtn.text = "TRANSMITTING — RELEASE TO UNKEY"
                            pttBtn.background = roundedBg(RED, Color.WHITE, dp(ctx, 10).toFloat(), dp(ctx, 2))
                        }
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    session.stopVoicePtt()
                    pttBtn.text = "HOLD TO TALK (MIC PTT)"
                    pttBtn.background = roundedBg(Color.rgb(153, 27, 27), RED, dp(ctx, 10).toFloat(), dp(ctx, 2))
                    true
                }
                else -> false
            }
        }
        pttCard.addView(pttBtn)
        root.addView(pttCard)
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        vfoTxt.text = "${HiramBands.formatFreqMhz(state.freqHz)}  ${state.ssb.sideband}"
        bandPill.text = if (state.band.isNotEmpty()) "${state.band} · ${if (state.txOk) "TX+RX" else "RX ONLY"}" else "—"
        highlightBandStrip(bandBtns, state.band, HiramBands.SSB.filter { it.txOk }.map { it.name }.toSet())
        sbBtns.forEach { (sb, b) ->
            b.background = roundedBg(if (state.ssb.sideband.equals(sb, true)) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }
        cessbBtn.text = if (state.ssb.cessb) "CESSB: ON" else "CESSB: OFF"
        cessbBtn.background = roundedBg(if (state.ssb.cessb) EMERALD else SLATE, 0, dp(ctx, 7).toFloat())
        val bwMap = listOf(2, 3, 4, 5)
        bwBtns.forEachIndexed { i, b ->
            b.background = roundedBg(if (state.ssb.bwIdx == bwMap[i]) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }
        pwrBtns.forEachIndexed { i, b ->
            b.background = roundedBg(if (state.ssb.pwr == i) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }
    }
}

/** 2. CW Morse & Skimmer Desk (VFO, WPM/Pitch, Keyboard Keyer, M1–M9 Memories, Skimmer Copy). */
class CwDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val vfoTxt = TextView(ctx)
    private val wpmBadge = makeBadge(ctx, "20 WPM")
    private val bandBtns: Map<String, Button>
    private val wpmSeek: SeekBar
    private val rxCopyView: TextView
    private val skimList: LinearLayout
    private val keyerInput: EditText
    private val pitchBtns = ArrayList<Button>()
    private val pracBtn: Button
    private var lastState = HiramRadioState()

    init {
        val vfoCard = makeCard(ctx, "CW Transceiver & Tuning", wpmBadge)
        vfoTxt.apply {
            text = "14.06000 MHz  CW"
            setTextColor(Color.WHITE)
            textSize = 22f
            typeface = MONO_BOLD
            gravity = Gravity.CENTER
            setPadding(0, dp(ctx, 2), 0, dp(ctx, 6))
        }
        vfoCard.addView(vfoTxt)

        val (strip, btns) = makeBandStrip(ctx, HiramBands.CW) { b, _ ->
            session.sendCommand(JSONObject().put("cmd", "set_band").put("mode", "cw").put("band", b.name))
        }
        bandBtns = btns
        vfoCard.addView(strip)

        val stepRow = makeRow(ctx, 2)
        listOf(-500 to "-500", -100 to "-100", -50 to "-50", 50 to "+50", 100 to "+100", 500 to "+500").forEach { (d, lbl) ->
            stepRow.addView(makeButton(ctx, lbl, Color.rgb(24, 34, 52), Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "tune").put("delta_hz", d))
            })
        }
        vfoCard.addView(stepRow)

        val wpmRow = makeRow(ctx, 6)
        wpmRow.addView(TextView(ctx).apply {
            text = "WPM "
            setTextColor(TEXT_DIM); textSize = 11f; typeface = MONO_BOLD
        })
        wpmSeek = SeekBar(ctx).apply {
            max = 40 // 5..45 WPM
            progress = 15
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(sb: SeekBar?, p: Int, fromUser: Boolean) {
                    wpmBadge.text = "${p + 5} WPM"
                }
                override fun onStartTrackingTouch(sb: SeekBar?) {}
                override fun onStopTrackingTouch(sb: SeekBar?) {
                    session.sendCommand(JSONObject().put("cmd", "cw_set").put("wpm", (sb?.progress ?: 15) + 5))
                }
            })
        }
        wpmRow.addView(wpmSeek)
        pracBtn = makeButton(ctx, "Prac", SLATE) {
            session.sendCommand(JSONObject().put("cmd", "cw_set").put("prac", !lastState.cw.practice))
        }
        wpmRow.addView(pracBtn)
        vfoCard.addView(wpmRow)

        val pitchRow = makeRow(ctx, 4)
        listOf(500, 600, 700, 800).forEach { hz ->
            val b = makeButton(ctx, "${hz}Hz", SLATE, Color.WHITE, 1f) {
                session.sendCommand(JSONObject().put("cmd", "cw_set").put("pitch", hz))
            }
            pitchBtns.add(b)
            pitchRow.addView(b)
        }
        vfoCard.addView(pitchRow)
        root.addView(vfoCard)

        // Keyboard CW Keyer + M1..M9 Memories
        val keyCard = makeCard(ctx, "Keyboard CW Keyer & Memories (M1–M9)")
        val kRow = makeRow(ctx, 0)
        keyerInput = makeInput(ctx, "Type CW text (e.g. CQ CQ DE NQ6N K)", "", 1f)
        kRow.addView(keyerInput)
        kRow.addView(makeButton(ctx, "Send", EMERALD) {
            val t = keyerInput.text.toString().trim()
            if (t.isNotEmpty()) {
                session.sendCommand(JSONObject().put("cmd", "cw_send").put("text", t))
                keyerInput.setText("")
            }
        })
        kRow.addView(makeButton(ctx, "Stop", RED) {
            session.sendCommand(JSONObject().put("cmd", "cw_send").put("text", ""))
        })
        keyCard.addView(kRow)

        val memLabels = listOf("M1 CQ", "M2 CALL", "M3 599", "M4 TU 73", "M5 AGN?", "M6 QTH", "M7 RIG", "M8 POTA", "M9 TEST")
        for (r in 0 until 3) {
            val mRow = makeRow(ctx, 4)
            for (c in 0 until 3) {
                val slot = r * 3 + c + 1
                mRow.addView(makeButton(ctx, memLabels[slot - 1], Color.rgb(22, 34, 52), Color.rgb(167, 243, 208), 1f) {
                    session.sendCommand(JSONObject().put("cmd", "cw_macro").put("slot", slot))
                })
            }
            keyCard.addView(mRow)
        }
        root.addView(keyCard)

        // Live CW RX Copy & Skimmer
        val rxCard = makeCard(ctx, "CW RX Copy & Multi-Channel Skimmer")
        rxCopyView = TextView(ctx).apply {
            text = "Listening for Morse code…"
            setTextColor(Color.rgb(167, 243, 208))
            textSize = 13f
            typeface = MONO_BOLD
            setPadding(dp(ctx, 8), dp(ctx, 8), dp(ctx, 8), dp(ctx, 8))
            background = roundedBg(BG_WELL, BORDER, dp(ctx, 6).toFloat(), dp(ctx, 1))
        }
        rxCard.addView(rxCopyView)
        skimList = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(ctx, 6), 0, 0)
        }
        rxCard.addView(skimList)
        root.addView(rxCard)
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        vfoTxt.text = "${HiramBands.formatFreqMhz(state.freqHz)}  CW"
        wpmBadge.text = "${state.cw.wpm} WPM" + if (state.cw.rxWpm > 0) " · RX ${state.cw.rxWpm}" else ""
        if (!wpmSeek.isPressed) wpmSeek.progress = (state.cw.wpm - 5).coerceIn(0, 40)
        highlightBandStrip(bandBtns, state.band, HiramBands.CW.filter { it.txOk }.map { it.name }.toSet())
        pracBtn.background = roundedBg(if (state.cw.practice) AMBER else SLATE, 0, dp(ctx, 7).toFloat())
        listOf(500, 600, 700, 800).forEachIndexed { i, hz ->
            pitchBtns[i].background = roundedBg(if (state.cw.pitch == hz) Color.rgb(14, 116, 144) else SLATE, 0, dp(ctx, 7).toFloat())
        }
        rxCopyView.text = state.cw.rxText.ifEmpty { "Listening for Morse code…" }
        skimList.removeAllViews()
        for (sp in state.cw.skim.take(6)) {
            val row = makeRow(ctx, 2)
            row.addView(TextView(ctx).apply {
                text = "${sp.hz} Hz  ${sp.text}"
                setTextColor(TEXT_PRIMARY); textSize = 11.5f; typeface = MONO
                layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
            })
            row.addView(makeButton(ctx, "QSY", Color.rgb(30, 41, 59)) {
                val delta = sp.hz - state.cw.pitch
                session.sendCommand(JSONObject().put("cmd", "tune").put("delta_hz", delta))
            })
            skimList.addView(row)
        }
    }
}

/** 8. Ionosphere WWV/CHU Doppler Desk. */
class IonoDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val kpiTxt = TextView(ctx)
    private val chart = IonoChartView(ctx)
    private val lockBadge = makeBadge(ctx, "SEARCHING")

    init {
        val card = makeCard(ctx, "WWV / CHU Ionospheric Doppler (±1.5 Hz)", lockBadge)
        kpiTxt.apply {
            text = "Carrier: 10.000 MHz · Δf: +0.00 Hz · SNR: —"
            setTextColor(TEXT_PRIMARY); textSize = 12f; typeface = MONO_BOLD
            setPadding(0, 0, 0, dp(ctx, 6))
        }
        card.addView(kpiTxt)
        chart.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(ctx, 210))
        card.addView(chart)

        val actRow = makeRow(ctx, 6)
        actRow.addView(makeButton(ctx, "Save Freq Cal", EMERALD, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "wwv_sync").put("action", "freq_cal"))
        })
        actRow.addView(makeButton(ctx, "Stop Track", RED, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "wwv_sync").put("action", "stop"))
        })
        card.addView(actRow)
        root.addView(card)

        val presetCard = makeCard(ctx, "Reference Standard Presets")
        for (i in HiramBands.WWV_PRESETS.indices step 2) {
            val row = makeRow(ctx, 4)
            for (j in 0..1) {
                val idx = i + j
                if (idx < HiramBands.WWV_PRESETS.size) {
                    val (label, _) = HiramBands.WWV_PRESETS[idx]
                    row.addView(makeButton(ctx, label, Color.rgb(22, 34, 52), Color.rgb(125, 211, 252), 1f) {
                        session.sendCommand(JSONObject().put("cmd", "wwv_sync").put("action", "start").put("preset", idx))
                    })
                }
            }
            presetCard.addView(row)
        }
        root.addView(presetCard)
    }

    override fun render(state: HiramRadioState) {
        val io = state.iono
        lockBadge.text = if (io.locked) "LOCKED" else "TRACKING"
        lockBadge.background = roundedBg(if (io.locked) Color.rgb(16, 95, 68) else SLATE, 0, dp(ctx, 5).toFloat())
        kpiTxt.text = "Carrier: %.3f MHz · Δf: %+.2f Hz · SNR: %.1f dB".format(io.carrierMhz, io.dfHz, io.snrDb)
        val hist = synchronized(session.ionoHistory) { session.ionoHistory.toList() }
        chart.setHistory(hist)
    }
}

/** 9. Satellite LEO Pass, Polar Skyplot & Doppler Trim Desk. */
class SatDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val skyplot = SatSkyplotView(ctx)
    private val passBadge = makeBadge(ctx, "READY")
    private val freqLine = TextView(ctx)
    private val trimLine = TextView(ctx)
    private var lastState = HiramRadioState()

    init {
        val skyCard = makeCard(ctx, "LEO Satellite Polar Skyplot", passBadge)
        skyplot.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(ctx, 230))
        skyCard.addView(skyplot)
        freqLine.apply {
            text = "DN — MHz · UP — MHz"
            setTextColor(Color.WHITE); textSize = 13f; typeface = MONO_BOLD
            gravity = Gravity.CENTER; setPadding(0, dp(ctx, 6), 0, dp(ctx, 2))
        }
        trimLine.apply {
            text = "Doppler Trim: 0 Hz"
            setTextColor(CYAN); textSize = 11.5f; typeface = MONO; gravity = Gravity.CENTER
        }
        skyCard.addView(freqLine)
        skyCard.addView(trimLine)
        root.addView(skyCard)

        val ctrlCard = makeCard(ctx, "Doppler Trim & Uplink Controls")
        val trimRow = makeRow(ctx, 0)
        listOf(-250 to "-250", -50 to "-50", 0 to "0 Hz", 50 to "+50", 250 to "+250").forEach { (d, lbl) ->
            trimRow.addView(makeButton(ctx, lbl, Color.rgb(24, 34, 52), Color.WHITE, 1f) {
                val target = if (d == 0) 0 else lastState.sat.trimHz + d
                session.sendCommand(JSONObject().put("cmd", "sat_set").put("trim_hz", target))
            })
        }
        ctrlCard.addView(trimRow)

        val prefRow = makeRow(ctx, 6)
        prefRow.addView(makeButton(ctx, "Half-Duplex", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "sat_set").put("hd", if (lastState.sat.hd) 0 else 1))
        })
        prefRow.addView(makeButton(ctx, "UHF Only", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "sat_set").put("uhf_only", if (lastState.sat.uhfOnly) 0 else 1))
        })
        prefRow.addView(makeButton(ctx, "Next Pass", Color.rgb(30, 41, 59), Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "key").put("key", "DOWN"))
        })
        ctrlCard.addView(prefRow)

        val ptt = Button(ctx).apply {
            text = "HOLD TO KEY SATELLITE UPLINK"
            setTextColor(Color.WHITE); textSize = 13.5f; typeface = MONO_BOLD
            background = roundedBg(Color.rgb(153, 27, 27), RED, dp(ctx, 9).toFloat(), dp(ctx, 2))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(ctx, 50)).apply { setMargins(0, dp(ctx, 8), 0, 0) }
        }
        @SuppressLint("ClickableViewAccessibility")
        ptt.setOnTouchListener { v, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    v.parent?.requestDisallowInterceptTouchEvent(true)
                    session.sendCommand(JSONObject().put("cmd", "sat_ptt").put("ptt", 1))
                    ptt.background = roundedBg(RED, Color.WHITE, dp(ctx, 9).toFloat(), dp(ctx, 2))
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    session.sendCommand(JSONObject().put("cmd", "sat_ptt").put("ptt", 0))
                    ptt.background = roundedBg(Color.rgb(153, 27, 27), RED, dp(ctx, 9).toFloat(), dp(ctx, 2))
                    true
                }
                else -> false
            }
        }
        ctrlCard.addView(ptt)
        root.addView(ctrlCard)
    }

    override fun render(state: HiramRadioState) {
        lastState = state
        val s = state.sat
        passBadge.text = if (s.name.isNotEmpty()) s.name else "${s.passes} PASSES"
        skyplot.azDeg = s.az; skyplot.elDeg = s.el; skyplot.satName = s.name; skyplot.rssiDbm = s.rssi
        skyplot.invalidate()
        freqLine.text = "DN ${s.downMhz.ifEmpty { "—" }} MHz  ·  UP ${s.upMhz.ifEmpty { "—" }} MHz"
        trimLine.text = "Doppler Trim: %+d Hz · AZ %d° EL %d° · %s".format(
            s.trimHz, s.az, s.el, if (s.hd) "Half-Duplex" else "Full-Duplex"
        )
    }
}

/** 10. RFI Spectrum Sniffer Desk. */
class RfiDesk(
    private val ctx: Context,
    private val session: HiramSessionController,
) : HiramDesk {
    override val root: LinearLayout = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
    private val spec = RfiSpectrumView(ctx)
    private val kpiTxt = TextView(ctx)
    private val stateBadge = makeBadge(ctx, "SCAN")

    init {
        val card = makeCard(ctx, "RFI Sniffer & Harmonic Sweep", stateBadge)
        kpiTxt.apply {
            text = "RSSI: — dBm · Peak: — · Floor: — · Harm: 1x"
            setTextColor(TEXT_PRIMARY); textSize = 11.5f; typeface = MONO_BOLD
            setPadding(0, 0, 0, dp(ctx, 6))
        }
        card.addView(kpiTxt)
        spec.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(ctx, 210))
        card.addView(spec)

        val row = makeRow(ctx, 6)
        row.addView(makeButton(ctx, "Hold / Scan", Color.rgb(14, 116, 144), Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "key").put("key", "MENU"))
        })
        row.addView(makeButton(ctx, "Range", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "key").put("key", "1"))
        })
        row.addView(makeButton(ctx, "Harmonic", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "key").put("key", "3"))
        })
        row.addView(makeButton(ctx, "Reset Peak", SLATE, Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "key").put("key", "0"))
        })
        card.addView(row)
        root.addView(card)
    }

    override fun render(state: HiramRadioState) {
        val r = state.rfi
        stateBadge.text = r.state.uppercase()
        kpiTxt.text = "${r.khz} kHz · RSSI ${r.rssi} dBm · Peak ${r.peak} · Floor ${r.floor} · ${r.harm}"
        val hist = synchronized(session.rfiHistory) { session.rfiHistory.toList() }
        spec.setHistory(hist, r.floor)
    }
}
