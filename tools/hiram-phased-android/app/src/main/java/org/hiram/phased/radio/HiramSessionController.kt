package org.hiram.phased.radio

import android.content.Context
import android.hardware.usb.UsbDevice
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin

data class GridStationInfo(
    val call: String,
    val grid: String,
    val snr: Int,
    val hz: Int,
    val utc: String,
    val text: String,
    val status: String, // "heard" | "active" | "worked"
    val radioIdx: Int = -1,
)

data class GridMapEntry(
    val grid: String,
    val status: String, // "heard" | "active" | "worked"
    val stations: List<GridStationInfo>,
    val bestSnr: Int,
    val lastUtc: String,
)

/**
 * Unified session controller backing the Hiram Hub and all specialized mode desks across:
 * 1. Direct USB-OTG serial (`UsbHiramClient`)
 * 2. Internet Remote (`InternetRemoteClient` via `hiramfirmware.org/remote/<uuid>` + PIN)
 * 3. Built-in Offline Demo simulator (for UI exploration & emulator verification)
 */
class HiramSessionController(private val context: Context) {
    val audio = RemoteAudioPlayer()

    @Volatile var state = HiramRadioState()
        private set

    val ft8Log = ArrayList<Ft8Row>()
    val wsprLog = ArrayList<WsprRow>()
    val scatLog = ArrayList<Ft8Row>()
    val js8Log = ArrayList<Ft8Row>()
    val ionoHistory = ArrayList<Double>()
    val rfiHistory = ArrayList<Int>()

    private val ft8Seen = HashSet<String>()
    private val wsprSeen = HashSet<String>()
    private val scatSeen = HashSet<String>()
    private val callGridCache = HashMap<String, String>()
    private val workedGrids = HashMap<String, MutableSet<String>>()
    private val prefs = context.getSharedPreferences("hiram_app", Context.MODE_PRIVATE)
    private val utcFmt = SimpleDateFormat("HH:mm:ss", Locale.US).apply {
        timeZone = TimeZone.getTimeZone("UTC")
    }

    var homeGridOverride: String
        get() = prefs.getString("home_grid", "") ?: ""
        set(v) {
            val clean = v.trim().uppercase().take(6)
            prefs.edit().putString("home_grid", clean).apply()
            notifyState()
        }

    var savedRemoteUrl: String
        get() = prefs.getString("remote_url", "") ?: ""
        set(v) { prefs.edit().putString("remote_url", v.trim()).apply() }

    var savedRemotePin: String
        get() = prefs.getString("remote_pin", "") ?: ""
        set(v) { prefs.edit().putString("remote_pin", v.trim()).apply() }

    private val stateListeners = CopyOnWriteArrayList<(HiramRadioState) -> Unit>()
    private val toastListeners = CopyOnWriteArrayList<(String) -> Unit>()
    private val waterfallListeners = CopyOnWriteArrayList<(ByteArray, Int) -> Unit>()

    private var remoteClient: InternetRemoteClient? = null
    private var usbClient: UsbHiramClient? = null
    private val demoExec = Executors.newSingleThreadScheduledExecutor()
    private var demoFuture: ScheduledFuture<*>? = null
    private var demoTick = 0
    private var activeDemoMode = HiramMode.FT8

    init {
        loadWorkedGrids()
    }

    fun addStateListener(l: (HiramRadioState) -> Unit) { stateListeners.add(l) }
    fun addToastListener(l: (String) -> Unit) { toastListeners.add(l) }
    fun addWaterfallListener(l: (ByteArray, Int) -> Unit) { waterfallListeners.add(l) }

    fun resolveHomeGrid(): String {
        val radioGrid = state.grid.trim().uppercase()
        if (MaidenheadGeo.isValidGrid(radioGrid)) return radioGrid.substring(0, 4)
        val ov = homeGridOverride.trim().uppercase()
        if (MaidenheadGeo.isValidGrid(ov)) return ov.substring(0, 4)
        return ""
    }

    fun connectUsb(device: UsbDevice) {
        disconnect()
        state = state.copy(transport = TransportKind.USB, transportDetail = "Connecting USB…", connected = false)
        notifyState()
        val client = UsbHiramClient(
            context = context,
            onUiText = { uiTxt, build ->
                val prev = state
                val next = HiramStateParser.parseUiReadback(uiTxt, prev).copy(
                    connected = true,
                    transport = TransportKind.USB,
                    fwBuild = build.ifEmpty { prev.fwBuild },
                )
                ingestStateUpdate(prev, next)
            },
            onAck = { _, msg -> emitToast(msg) },
            onWaterfallRow = { row, marker -> waterfallListeners.forEach { it(row, marker) } },
            onPcm12k = { pcm -> audio.pushPcm12k(pcm) },
            onConnectionChanged = { ok, detail ->
                state = state.copy(
                    connected = ok,
                    transport = if (ok) TransportKind.USB else TransportKind.NONE,
                    transportDetail = detail,
                )
                notifyState()
            },
        )
        usbClient = client
        client.connect(device)
    }

    fun connectRemote(urlOrUuid: String, pin: String) {
        disconnect()
        savedRemoteUrl = urlOrUuid
        savedRemotePin = pin
        state = state.copy(transport = TransportKind.REMOTE, transportDetail = "Authenticating…", connected = false)
        notifyState()
        val client = InternetRemoteClient(
            onStateJson = { obj ->
                val prev = state
                val next = HiramStateParser.parseRemoteStateJson(obj, prev).copy(
                    connected = true,
                    transport = TransportKind.REMOTE,
                )
                ingestStateUpdate(prev, next)
            },
            onAck = { _, msg -> emitToast(msg) },
            onWaterfallRow = { row, marker -> waterfallListeners.forEach { it(row, marker) } },
            onAudioFrame = { frame -> audio.pushRemoteAudioFrame(frame) },
            onConnectionChanged = { ok, detail ->
                state = state.copy(
                    connected = ok,
                    transport = if (ok) TransportKind.REMOTE else TransportKind.NONE,
                    transportDetail = detail,
                )
                notifyState()
            },
        )
        remoteClient = client
        client.connect(urlOrUuid, pin)
    }

    fun startDemoMode() {
        disconnect()
        ft8Log.clear(); ft8Seen.clear()
        wsprLog.clear(); wsprSeen.clear()
        scatLog.clear(); scatSeen.clear()
        js8Log.clear()
        ionoHistory.clear()
        rfiHistory.clear()
        if (homeGridOverride.isEmpty()) homeGridOverride = "CM87"

        val nowUtc = utcFmt.format(Date())
        val demoFt8 = listOf(
            Ft8Row(0, nowUtc, -4, 850, "CQ K2LAB EN61", "MCU"),
            Ft8Row(1, nowUtc, -11, 1150, "CQ DX W1AW FN31", "MCU"),
            Ft8Row(2, nowUtc, -8, 1450, "NQ6N K7RAT CN85", "MCU"),
            Ft8Row(3, nowUtc, -14, 1750, "CQ JA1XYZ PM95", "MCU"),
            Ft8Row(4, nowUtc, -6, 650, "CQ W5ABC EM12", "MCU"),
            Ft8Row(5, nowUtc, -9, 1300, "NQ6N K2LAB RR73", "MCU"),
        )
        ft8Log.addAll(demoFt8)
        markWorkedGrid("ft8:20m", "EN61")

        val demoScat = listOf(
            Ft8Row(0, nowUtc, +6, 1500, "CQ 260 W7GJ DN27", "MCU"),
            Ft8Row(1, nowUtc, +2, 1420, "CQ N0AKC EN34", "MCU"),
            Ft8Row(2, nowUtc, +9, 1580, "NQ6N K6MYC DM04", "MCU"),
        )
        scatLog.addAll(demoScat)

        val demoWspr = listOf(
            WsprRow(0, nowUtc, "K9AN", "EN50", 23, -12, 1510, 0),
            WsprRow(1, nowUtc, "VK2ZEE", "QF56", 30, -22, 1475, -1),
            WsprRow(2, nowUtc, "G3XBI", "IO91", 20, -18, 1532, 0),
        )
        wsprLog.addAll(demoWspr)
        js8Log.add(Ft8Row(0, nowUtc, -9, 1250, "W6XYZ: @ALLCALL CQ GRID CM98", "MCU"))

        state = HiramRadioState(
            connected = true,
            transport = TransportKind.DEMO,
            transportDetail = "Offline Demo · Simulated RT-950 Pro",
            stationName = "Demo RT-950 Pro",
            callsign = "NQ6N",
            grid = "CM87",
            screenId = "rad950.operate",
            screenTitle = "FT8",
            freqHz = 14_074_000,
            band = "20m",
            txOk = false,
            clock = nowUtc,
            gps = "lock",
            fwBuild = "d2ec184",
            ssb = SsbState(sideband = "USB", bwIdx = 4, cessb = true, pwr = 1),
            cw = CwState(
                wpm = 20, rxWpm = 18, pitch = 700,
                rxText = "CQ CQ DE W1AW W1AW K",
                skim = listOf(CwSkimSpot(680, "CQ W1AW"), CwSkimSpot(1120, "TEST K2LAB")),
            ),
            rad950 = Rad950State(page = "FT8", clk = "gps", utc = true, ssbPatch = true, rxCount = 6, savedCount = 1),
            ft8 = Ft8State(stage = "idle", txHz = 900, rows = demoFt8.size, parity = 0),
            ft8Rows = demoFt8,
            wspr = WsprState(beaconOn = false, txHz = 1500, dbm = 27, duty = "33%", rows = demoWspr.size),
            wsprRows = demoWspr,
            scatter = ScatterState(sub = 0, bandIdx = 0, odd = false, armed = false, msg = "CQ NQ6N CM87"),
            sat = SatState(
                state = "tracking", passes = 4, name = "RS-44 (DOSAAF-85)",
                downMhz = "145.965", upMhz = "435.640", trimHz = 120, az = 215, el = 42, rssi = -88,
            ),
            iono = IonoState(carrierMhz = 10.0, toneHz = 1000.12, dfHz = 0.12, snrDb = 18.4, locked = true),
            rfi = RfiState(state = "scan", range = "1–30 MHz", step = "50 kHz", khz = 14074, rssi = -92, peak = -64, floor = -114, harm = "3x"),
        )
        notifyState()

        demoTick = 0
        demoFuture = demoExec.scheduleAtFixedRate({
            demoTick++
            // Synthetic 384-bin waterfall row with realistic carrier peaks
            val row = ByteArray(384)
            val peaks = when (activeDemoMode) {
                HiramMode.CW -> listOf(95, 165)
                HiramMode.WSPR -> listOf(188, 196, 204)
                HiramMode.SCATTER -> listOf(175, 220)
                else -> listOf(65, 110, 155, 210, 265)
            }
            for (x in 0 until 384) {
                var v = 22.0 + 14.0 * sin(x * 0.27 + demoTick * 0.6) + (Math.random() * 14.0)
                for (pk in peaks) {
                    val d = (x - pk).toDouble()
                    v += 165.0 * kotlin.math.exp(-(d * d) / 14.0) * (0.75 + 0.25 * cos(demoTick * 0.4 + pk))
                }
                row[x] = v.toInt().coerceIn(0, 255).toByte()
            }
            waterfallListeners.forEach { it(row, 0) }

            if (demoTick % 5 == 0) {
                val df = 0.22 * sin(demoTick * 0.08) + 0.08 * cos(demoTick * 0.23)
                synchronized(ionoHistory) {
                    ionoHistory.add(df)
                    if (ionoHistory.size > 90) ionoHistory.removeAt(0)
                }
                val rssi = (-108 + (28 * kotlin.math.abs(sin(demoTick * 0.17)))).toInt()
                synchronized(rfiHistory) {
                    rfiHistory.add(rssi)
                    if (rfiHistory.size > 60) rfiHistory.removeAt(0)
                }
                state = state.copy(
                    clock = utcFmt.format(Date()),
                    iono = state.iono.copy(dfHz = df, toneHz = 1000.0 + df),
                    sat = state.sat.copy(az = (state.sat.az + 2) % 360, el = (20 + (45 * kotlin.math.abs(sin(demoTick * 0.03))).toInt())),
                    rfi = state.rfi.copy(rssi = rssi),
                )
                notifyState()
            }
        }, 0, 200, TimeUnit.MILLISECONDS)
        emitToast("Demo Mode active — exploring simulated RT-950 Pro")
    }

    fun disconnect() {
        demoFuture?.cancel(true)
        demoFuture = null
        audio.stopMicTx()
        remoteClient?.disconnect()
        remoteClient = null
        usbClient?.disconnect()
        usbClient = null
        state = state.copy(
            connected = false,
            transport = TransportKind.NONE,
            transportDetail = "Not connected",
            keyed = false,
        )
        notifyState()
    }

    fun toggleAudio(): Boolean {
        val next = !audio.enabled
        audio.enabled = next
        sendCommand(JSONObject().put("cmd", "audio_enable").put("enabled", next))
        return next
    }

    fun sendCommand(cmd: JSONObject) {
        when (state.transport) {
            TransportKind.REMOTE -> remoteClient?.sendCommand(cmd)
            TransportKind.USB -> usbClient?.enqueueCommand(cmd)
            TransportKind.DEMO -> handleDemoCommand(cmd)
            TransportKind.NONE -> emitToast("Connect via USB-OTG or Internet Remote first")
        }
    }

    fun startVoicePtt(freqHz: Long, sideband: String, cessb: Boolean, power: Int, flea: Boolean): Boolean {
        val ok = audio.startMicTx { ulaw ->
            when (state.transport) {
                TransportKind.REMOTE -> remoteClient?.sendVoiceTxUlaw(ulaw)
                TransportKind.USB -> usbClient?.enqueueVoiceTxUlaw(ulaw)
                else -> {}
            }
        }
        if (!ok) {
            emitToast("Microphone unavailable — grant RECORD_AUDIO permission")
            return false
        }
        sendCommand(
            JSONObject()
                .put("cmd", "voice_tx_start")
                .put("freq_hz", freqHz)
                .put("sb", sideband)
                .put("cessb", cessb)
                .put("power", power)
                .put("flea", flea)
        )
        return true
    }

    fun stopVoicePtt() {
        audio.stopMicTx()
        sendCommand(JSONObject().put("cmd", "voice_tx_stop"))
    }

    fun clearFt8Log() {
        synchronized(ft8Log) {
            ft8Log.clear()
            ft8Seen.clear()
        }
        notifyState()
    }

    fun clearWsprLog() {
        synchronized(wsprLog) {
            wsprLog.clear()
            wsprSeen.clear()
        }
        notifyState()
    }

    fun clearScatterLog() {
        synchronized(scatLog) {
            scatLog.clear()
            scatSeen.clear()
        }
        notifyState()
    }

    fun buildGridMapEntries(mode: HiramMode): Map<String, GridMapEntry> {
        val band = state.band
        val scopeKey = when (mode) {
            HiramMode.SCATTER -> "scatter:$band:${HiramBands.SCATTER_SUBS.getOrElse(state.scatter.sub) { "MSK144" }}"
            HiramMode.WSPR -> "wspr:$band"
            else -> "ft8:$band"
        }
        val out = LinkedHashMap<String, GridMapEntry>()
        val workedSet = synchronized(workedGrids) { HashSet(workedGrids[scopeKey] ?: emptySet()) }

        if (mode == HiramMode.WSPR) {
            val rows = synchronized(wsprLog) { wsprLog.toList() }
            for (r in rows) {
                if (!MaidenheadGeo.isValidGrid(r.grid)) continue
                val g = r.grid.uppercase().substring(0, 4)
                val stn = GridStationInfo(r.call, g, r.snr, r.hz, r.utc, "${r.call} ${r.grid} ${r.dbm}dBm", "heard", r.idx)
                val cur = out[g]
                if (cur == null) {
                    out[g] = GridMapEntry(g, "heard", listOf(stn), r.snr, r.utc)
                } else {
                    val list = (listOf(stn) + cur.stations.filter { it.call != r.call }).take(10)
                    out[g] = cur.copy(stations = list, bestSnr = maxOf(cur.bestSnr, r.snr), lastUtc = r.utc.ifEmpty { cur.lastUtc })
                }
            }
            return out
        }

        val rows = when (mode) {
            HiramMode.SCATTER -> synchronized(scatLog) { scatLog.toList() }
            else -> synchronized(ft8Log) { ft8Log.toList() }
        }
        val myCall = state.callsign
        val activePeer = if (mode == HiramMode.FT8 && state.ft8.stage != "idle") {
            state.ft8.peer.uppercase().substringBefore("/")
        } else ""

        // Walk oldest -> newest to seed callGridCache before follow-up R-xx / RR73 messages
        for (i in rows.indices.reversed()) {
            val r = rows[i]
            val parsed = MaidenheadGeo.parseGridMessage(r.text, myCall) ?: continue
            if (parsed.grid.isNotEmpty()) callGridCache[parsed.call] = parsed.grid
            val grid = parsed.grid.ifEmpty { callGridCache[parsed.call] ?: "" }
            if (grid.isEmpty()) continue
            if (parsed.isQsoDone) {
                workedSet.add(grid)
                markWorkedGrid(scopeKey, grid)
            }
            val callBase = parsed.call.substringBefore("/")
            val isActive = parsed.isToMe || (activePeer.isNotEmpty() && callBase == activePeer)
            val rowStatus = when {
                workedSet.contains(grid) -> "worked"
                isActive -> "active"
                else -> "heard"
            }
            val radioIdx = if (mode == HiramMode.FT8) {
                state.ft8Rows.indexOfFirst { it.hz == r.hz && it.text == r.text }
            } else -1
            val stn = GridStationInfo(parsed.call, grid, r.snr, r.hz, r.utc, r.text, rowStatus, radioIdx)
            val cur = out[grid]
            if (cur == null) {
                out[grid] = GridMapEntry(grid, rowStatus, listOf(stn), r.snr, r.utc)
            } else {
                val mergedStatus = when {
                    cur.status == "worked" || rowStatus == "worked" -> "worked"
                    cur.status == "active" || rowStatus == "active" -> "active"
                    else -> "heard"
                }
                val list = (listOf(stn) + cur.stations.filter { it.call != parsed.call }).take(10)
                out[grid] = GridMapEntry(grid, mergedStatus, list, maxOf(cur.bestSnr, r.snr), r.utc.ifEmpty { cur.lastUtc })
            }
        }
        for (wg in workedSet) {
            if (!out.containsKey(wg) && MaidenheadGeo.isValidGrid(wg)) {
                out[wg] = GridMapEntry(
                    grid = wg,
                    status = "worked",
                    stations = listOf(GridStationInfo("Worked QSO", wg, 0, 0, "Session", "", "worked")),
                    bestSnr = 0,
                    lastUtc = "",
                )
            }
        }
        return out
    }

    private fun ingestStateUpdate(prev: HiramRadioState, next: HiramRadioState) {
        val nowUtc = utcFmt.format(Date())
        // Detect newly worked FT8 grid via stage or saved QSO increment
        val peerUp = next.ft8.peer.trim().uppercase()
        val peerGrid = if (peerUp.isNotEmpty()) callGridCache[peerUp] else null
        if (peerGrid != null && (next.ft8.stage == "rr73" || next.ft8.stage == "73" || next.rad950.savedCount > prev.rad950.savedCount)) {
            markWorkedGrid("ft8:${next.band}", peerGrid)
        }

        // Append decoded traffic rows into rolling session logs
        val scrLower = next.screenId.lowercase()
        val titleUp = next.screenTitle.uppercase()
        if (next.ft8Rows.isNotEmpty()) {
            when {
                titleUp.contains("SCAT") || scrLower.contains("scat") || next.scatter.msg.isNotEmpty() && titleUp != "FT8" -> {
                    synchronized(scatLog) {
                        for (r in next.ft8Rows) {
                            val k = "${r.hz}|${r.text}"
                            if (scatSeen.add(k)) {
                                scatLog.add(0, r.copy(utc = r.utc.ifEmpty { nowUtc }))
                                if (scatLog.size > 120) scatLog.removeAt(scatLog.lastIndex)
                            }
                        }
                    }
                }
                titleUp == "JS8" -> {
                    synchronized(js8Log) {
                        for (r in next.ft8Rows) {
                            if (js8Log.none { it.text == r.text && it.hz == r.hz }) {
                                js8Log.add(0, r.copy(utc = r.utc.ifEmpty { nowUtc }))
                                if (js8Log.size > 100) js8Log.removeAt(js8Log.lastIndex)
                            }
                        }
                    }
                }
                else -> {
                    synchronized(ft8Log) {
                        for (r in next.ft8Rows) {
                            val k = "${r.hz}|${r.text}"
                            if (ft8Seen.add(k)) {
                                ft8Log.add(0, r.copy(utc = r.utc.ifEmpty { nowUtc }))
                                if (ft8Log.size > 160) ft8Log.removeAt(ft8Log.lastIndex)
                            }
                        }
                    }
                }
            }
        }
        if (next.wsprRows.isNotEmpty()) {
            synchronized(wsprLog) {
                for (r in next.wsprRows) {
                    val k = "${r.call}|${r.grid}|${r.hz}|${r.snr}"
                    if (wsprSeen.add(k)) {
                        wsprLog.add(0, r.copy(utc = r.utc.ifEmpty { nowUtc }))
                        if (wsprLog.size > 160) wsprLog.removeAt(wsprLog.lastIndex)
                    }
                }
            }
        }
        if (next.iono.locked) {
            synchronized(ionoHistory) {
                ionoHistory.add(next.iono.dfHz)
                if (ionoHistory.size > 90) ionoHistory.removeAt(0)
            }
        }
        if (next.rfi.khz > 0) {
            synchronized(rfiHistory) {
                rfiHistory.add(next.rfi.rssi)
                if (rfiHistory.size > 60) rfiHistory.removeAt(0)
            }
        }

        state = next
        notifyState()
    }

    private fun handleDemoCommand(cmd: JSONObject) {
        val c = cmd.optString("cmd", "")
        when (c) {
            "switch_mode" -> {
                val m = HiramMode.values().firstOrNull { it.id == cmd.optString("mode") } ?: HiramMode.HUB
                activeDemoMode = m
                val defaultHz = when (m) {
                    HiramMode.SSB -> 28_400_000L
                    HiramMode.CW -> 14_060_000L
                    HiramMode.FT8 -> 14_074_000L
                    HiramMode.JS8CALL -> 14_078_000L
                    HiramMode.WSPR -> 14_095_600L
                    HiramMode.SCATTER -> 50_260_000L
                    HiramMode.DIGI -> 14_080_000L
                    HiramMode.IONO -> 10_000_000L
                    HiramMode.SAT -> 145_965_000L
                    HiramMode.RFI -> 14_074_000L
                    else -> state.freqHz
                }
                state = state.copy(
                    screenTitle = m.title,
                    freqHz = defaultHz,
                    band = HiramBands.bandNameForFreq(defaultHz),
                    txOk = defaultHz in 18_000_000..520_000_000,
                )
            }
            "set_band" -> {
                val band = cmd.optString("band")
                val mode = cmd.optString("mode")
                val list = when (mode) {
                    "ssb" -> HiramBands.SSB; "cw" -> HiramBands.CW; "wspr" -> HiramBands.WSPR
                    "js8call" -> HiramBands.JS8; "scatter" -> HiramBands.SCATTER; else -> HiramBands.FT8
                }
                list.firstOrNull { it.name.equals(band, ignoreCase = true) }?.let { b ->
                    state = state.copy(freqHz = b.dialHz, band = b.name, txOk = b.txOk)
                    emitToast("[DEMO] Tuned to ${b.name} (${HiramBands.formatFreqMhz(b.dialHz)})")
                }
            }
            "tune" -> {
                val delta = cmd.optLong("delta_hz", 0L)
                val target = if (cmd.has("freq_hz")) cmd.optLong("freq_hz") else (state.freqHz + delta)
                val f = target.coerceIn(1_800_000L, 450_000_000L)
                state = state.copy(freqHz = f, band = HiramBands.bandNameForFreq(f), txOk = f in 18_000_000..520_000_000)
            }
            "ft8_set", "ft8_tx" -> {
                var f = state.ft8
                if (cmd.has("tx_hz")) f = f.copy(txHz = cmd.optInt("tx_hz", f.txHz).coerceIn(400, 1900))
                if (cmd.optBoolean("dodge", false)) f = f.copy(txHz = 1050)
                if (cmd.has("parity")) f = f.copy(parity = cmd.optInt("parity", 0) and 1)
                if (cmd.has("auto_answer")) f = f.copy(autoAnswer = cmd.optInt("auto_answer", 0) % 3)
                if (cmd.optBoolean("cq", false)) f = f.copy(stage = "cq", txMsg = "CQ ${state.callsign} ${resolveHomeGrid()}")
                if (cmd.optBoolean("halt", false)) f = f.copy(stage = "idle", peer = "", txMsg = "")
                if (cmd.has("answer_idx")) {
                    val row = ft8Log.getOrNull(cmd.optInt("answer_idx", 0))
                    val peer = row?.let { MaidenheadGeo.parseGridMessage(it.text, state.callsign)?.call } ?: "DX"
                    f = f.copy(stage = "call", peer = peer, txMsg = "$peer ${state.callsign} ${resolveHomeGrid()}")
                }
                if (cmd.has("free_text")) f = f.copy(stage = "cq", txMsg = cmd.optString("free_text").uppercase().take(13))
                state = state.copy(ft8 = f)
                emitToast("[DEMO] FT8 → ${f.stage.uppercase()} ${f.txMsg}".trim())
            }
            "wspr_set", "wspr_beacon" -> {
                var w = state.wspr
                if (cmd.has("tx_hz")) w = w.copy(txHz = cmd.optInt("tx_hz", w.txHz).coerceIn(1420, 1580))
                if (cmd.optBoolean("dodge", false)) w = w.copy(txHz = 1490)
                if (cmd.has("duty")) w = w.copy(duty = listOf("20%", "33%", "50%", "100%").getOrElse(cmd.optInt("duty", 1)) { "33%" })
                if (cmd.has("dbm")) w = w.copy(dbm = cmd.optInt("dbm", 27))
                if (cmd.has("beacon")) w = w.copy(beaconOn = cmd.optInt("beacon", 0) != 0)
                state = state.copy(wspr = w)
            }
            "wspr_drift" -> state = state.copy(wspr = state.wspr.copy(driftMhzMin = cmd.optInt("drift_mhz_min", 0)))
            "scatter_set", "scatter_tx" -> {
                var sc = state.scatter
                if (cmd.has("sub")) sc = sc.copy(sub = cmd.optInt("sub", 0).coerceIn(0, 6))
                if (cmd.has("band_idx")) {
                    val idx = cmd.optInt("band_idx", 0).coerceIn(0, HiramBands.SCATTER.lastIndex)
                    sc = sc.copy(bandIdx = idx)
                    val b = HiramBands.SCATTER[idx]
                    state = state.copy(freqHz = b.dialHz, band = b.name, txOk = true)
                }
                if (cmd.has("odd")) sc = sc.copy(odd = cmd.optInt("odd", 0) != 0)
                if (cmd.has("armed")) sc = sc.copy(armed = cmd.optInt("armed", 0) != 0)
                state = state.copy(scatter = sc)
            }
            "rad950_pwr" -> state = state.copy(rad950 = state.rad950.copy(pwr = cmd.optInt("power", 0).coerceIn(0, 2)))
            "rad950_bw" -> state = state.copy(rad950 = state.rad950.copy(bw = cmd.optInt("bw", 1).coerceIn(0, 2)))
            "ssb_set" -> {
                var s = state.ssb
                if (cmd.has("sb")) s = s.copy(sideband = cmd.optString("sb", s.sideband))
                if (cmd.has("bw")) s = s.copy(bwIdx = cmd.optInt("bw", s.bwIdx))
                if (cmd.has("cessb")) s = s.copy(cessb = cmd.optBoolean("cessb", s.cessb))
                if (cmd.has("pwr")) s = s.copy(pwr = cmd.optInt("pwr", s.pwr))
                state = state.copy(ssb = s)
            }
            "cw_set" -> {
                var cws = state.cw
                if (cmd.has("wpm")) cws = cws.copy(wpm = cmd.optInt("wpm", cws.wpm))
                if (cmd.has("pitch")) cws = cws.copy(pitch = cmd.optInt("pitch", cws.pitch))
                if (cmd.has("bw")) cws = cws.copy(bwIdx = cmd.optInt("bw", cws.bwIdx))
                if (cmd.has("prac")) cws = cws.copy(practice = cmd.optBoolean("prac", cws.practice))
                state = state.copy(cw = cws)
            }
            "cw_send" -> emitToast("[DEMO] Keying CW: ${cmd.optString("text")}")
            "sat_set", "sat_ptt" -> {
                var sa = state.sat
                if (cmd.has("trim_hz")) sa = sa.copy(trimHz = cmd.optInt("trim_hz", sa.trimHz))
                if (cmd.has("hd")) sa = sa.copy(hd = cmd.optInt("hd", 0) != 0)
                if (cmd.has("uhf_only")) sa = sa.copy(uhfOnly = cmd.optInt("uhf_only", 0) != 0)
                if (cmd.has("ptt")) sa = sa.copy(keyed = cmd.optInt("ptt", 0) != 0)
                state = state.copy(sat = sa)
            }
            "halt_tx" -> {
                state = state.copy(
                    keyed = false,
                    ft8 = state.ft8.copy(stage = "idle", peer = "", txMsg = ""),
                    wspr = state.wspr.copy(beaconOn = false),
                    scatter = state.scatter.copy(armed = false, tx = false),
                    sat = state.sat.copy(keyed = false),
                    ssb = state.ssb.copy(tx = false, usbVoiceTx = false),
                )
                emitToast("[DEMO] All TX halted")
            }
            "aux_tx" -> emitToast("[DEMO] Fired ${cmd.optString("mode").uppercase()} burst: ${cmd.optString("text")}")
            "clock_sync" -> emitToast("[DEMO] UTC synced (${utcFmt.format(Date())}Z)")
            "wwv_sync" -> emitToast("[DEMO] WWV/CHU carrier tracking active")
            "voice_tx_start" -> {
                state = state.copy(keyed = true, ssb = state.ssb.copy(tx = true, usbVoiceTx = true))
                emitToast("[DEMO] Polar Voice PTT keyed")
            }
            "voice_tx_stop" -> {
                state = state.copy(keyed = false, ssb = state.ssb.copy(tx = false, usbVoiceTx = false))
            }
        }
        notifyState()
    }

    private fun markWorkedGrid(scopeKey: String, grid4: String) {
        if (!MaidenheadGeo.isValidGrid(grid4)) return
        val g = grid4.uppercase().substring(0, 4)
        synchronized(workedGrids) {
            val set = workedGrids.getOrPut(scopeKey) { LinkedHashSet() }
            if (set.add(g)) saveWorkedGrids()
        }
    }

    private fun loadWorkedGrids() {
        val raw = prefs.getString("worked_grids_json", null) ?: return
        try {
            val obj = JSONObject(raw)
            val keys = obj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                val arr = obj.optJSONArray(k) ?: continue
                val set = LinkedHashSet<String>()
                for (i in 0 until arr.length()) set.add(arr.optString(i))
                workedGrids[k] = set
            }
        } catch (_: Exception) {}
    }

    private fun saveWorkedGrids() {
        val obj = JSONObject()
        for ((k, v) in workedGrids) {
            obj.put(k, org.json.JSONArray(v.toList()))
        }
        prefs.edit().putString("worked_grids_json", obj.toString()).apply()
    }

    private fun notifyState() {
        val snap = state
        stateListeners.forEach { it(snap) }
    }

    private fun emitToast(msg: String) {
        if (msg.isNotEmpty()) toastListeners.forEach { it(msg) }
    }

    fun release() {
        disconnect()
        audio.release()
        demoExec.shutdownNow()
    }
}
