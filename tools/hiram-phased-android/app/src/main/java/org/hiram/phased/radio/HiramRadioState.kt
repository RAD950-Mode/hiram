package org.hiram.phased.radio

import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.*

enum class TransportKind(val label: String) {
    NONE("OFFLINE"),
    USB("USB-OTG"),
    REMOTE("INTERNET"),
    DEMO("DEMO"),
}

enum class HiramMode(
    val id: String,
    val title: String,
    val subtitle: String,
    val hubKey: String?,
    val accentHex: Long,
) {
    HUB("hub", "HIRAM HUB", "All Modes & Radio Link", null, 0xFF38BDF8),
    SSB("ssb", "SSB VOICE", "160m–70cm · USB/LSB · CESSB · Mic PTT", "1", 0xFF38BDF8),
    CW("cw", "CW MORSE", "Keyer · M1–M9 · Live Skimmer Copy", "2", 0xFF34D399),
    FT8("ft8", "FT8", "15s UTC · QSO Sequencer · Grid Map", "3", 0xFF60A5FA),
    JS8CALL("js8call", "JS8CALL", "15s Frames · Keyboard QSO Chat", "4", 0xFFA78BFA),
    WSPR("wspr", "WSPR-2", "2-Min Beacon · Drift Comp · Spots Map", "5", 0xFFF59E0B),
    SCATTER("scatter", "SCATTER", "MSK144 · ISCAT · JT4 · HSCW · Grid Map", "6", 0xFFF472B6),
    DIGI("digi", "DIGITAL", "FT4 · BPSK31 · RTTY · Hell · QRSS", "7", 0xFF2DD4BF),
    IONO("iono", "IONOSPHERE", "WWV/CHU Carrier · ±1.5 Hz SID Chart", "8", 0xFF22D3EE),
    SAT("sat", "SATELLITE", "LEO Skyplot · Doppler Trim · Duplex", "9", 0xFF818CF8),
    RFI("rfi", "RFI SNIFFER", "Peak / Floor / Harmonic Spectrum", "VM", 0xFFFB7185),
    PHASED("phased", "PHASED RX", "Coherent Multi-Radio Array & MVDR Null", null, 0xFF10B981),
    FLASH("flash", "USB FLASHER", "Native USB-OTG .ffw Firmware & Backup", null, 0xFFFBBF24),
}

data class BandSpec(val name: String, val dialHz: Long, val txOk: Boolean = true)

object HiramBands {
    val SSB = listOf(
        BandSpec("160m", 1_900_000, false), BandSpec("80m", 3_850_000, false),
        BandSpec("60m", 5_357_000, false), BandSpec("40m", 7_185_000, false),
        BandSpec("20m", 14_230_000, false), BandSpec("17m", 18_130_000, true),
        BandSpec("15m", 21_280_000, true), BandSpec("12m", 24_940_000, true),
        BandSpec("10m", 28_400_000, true), BandSpec("6m", 50_125_000, true),
        BandSpec("2m", 144_200_000, true), BandSpec("70cm", 432_200_000, true),
    )
    val CW = listOf(
        BandSpec("160m", 1_810_000, false), BandSpec("80m", 3_560_000, false),
        BandSpec("60m", 5_357_000, false), BandSpec("40m", 7_030_000, false),
        BandSpec("30m", 10_116_000, false), BandSpec("20m", 14_060_000, false),
        BandSpec("17m", 18_086_000, true), BandSpec("15m", 21_060_000, true),
        BandSpec("12m", 24_906_000, true), BandSpec("10m", 28_060_000, true),
        BandSpec("6m", 50_090_000, true), BandSpec("2m", 144_100_000, true),
        BandSpec("70cm", 432_100_000, true),
    )
    val FT8 = listOf(
        BandSpec("160m", 1_840_000, false), BandSpec("80m", 3_573_000, false),
        BandSpec("60m", 5_357_000, false), BandSpec("40m", 7_074_000, false),
        BandSpec("30m", 10_136_000, false), BandSpec("20m", 14_074_000, false),
        BandSpec("17m", 18_100_000, true), BandSpec("15m", 21_074_000, true),
        BandSpec("12m", 24_915_000, true), BandSpec("10m", 28_074_000, true),
        BandSpec("6m", 50_313_000, true), BandSpec("2m", 144_174_000, true),
        BandSpec("70cm", 432_174_000, true),
    )
    val JS8 = listOf(
        BandSpec("160m", 1_842_000, false), BandSpec("80m", 3_578_000, false),
        BandSpec("60m", 5_357_000, false), BandSpec("40m", 7_078_000, false),
        BandSpec("30m", 10_130_000, false), BandSpec("20m", 14_078_000, false),
        BandSpec("17m", 18_104_000, true), BandSpec("15m", 21_078_000, true),
        BandSpec("12m", 24_922_000, true), BandSpec("10m", 28_078_000, true),
        BandSpec("6m", 50_318_000, true), BandSpec("2m", 144_178_000, true),
        BandSpec("70cm", 432_178_000, true),
    )
    val WSPR = listOf(
        BandSpec("160m", 1_836_600, false), BandSpec("80m", 3_568_600, false),
        BandSpec("60m", 5_287_200, false), BandSpec("40m", 7_038_600, false),
        BandSpec("30m", 10_138_700, false), BandSpec("20m", 14_095_600, false),
        BandSpec("17m", 18_104_600, true), BandSpec("15m", 21_094_600, true),
        BandSpec("12m", 24_924_600, true), BandSpec("10m", 28_124_600, true),
        BandSpec("6m", 50_293_000, true), BandSpec("2m", 144_489_000, true),
        BandSpec("70cm", 432_300_000, true),
    )
    val SCATTER = listOf(
        BandSpec("6m NA", 50_260_000, true),
        BandSpec("6m Alt", 50_280_000, true),
        BandSpec("2m NA", 144_150_000, true),
        BandSpec("2m EU", 144_360_000, true),
        BandSpec("1.25m", 222_150_000, true),
        BandSpec("70cm", 432_150_000, true),
        BandSpec("10m", 28_195_000, true),
    )
    val SCATTER_SUBS = listOf("MSK144", "ISCAT-A", "ISCAT-B", "JT4G", "JT4F", "JT4A", "HSCW")
    val WWV_PRESETS = listOf(
        "WWV 2.5 MHz" to 2_500_000L,
        "WWV 5.0 MHz" to 5_000_000L,
        "WWV 10.0 MHz" to 10_000_000L,
        "WWV 15.0 MHz" to 15_000_000L,
        "WWV 20.0 MHz" to 20_000_000L,
        "CHU 3.33 MHz" to 3_330_000L,
        "CHU 7.85 MHz" to 7_850_000L,
        "CHU 14.67 MHz" to 14_670_000L,
    )

    fun bandNameForFreq(freqHz: Long): String = when (freqHz) {
        in 1_800_000..2_000_000 -> "160m"
        in 3_500_000..4_000_000 -> "80m"
        in 5_250_000..5_410_000 -> "60m"
        in 7_000_000..7_300_000 -> "40m"
        in 10_100_000..10_150_000 -> "30m"
        in 14_000_000..14_350_000 -> "20m"
        in 18_068_000..18_168_000 -> "17m"
        in 21_000_000..21_450_000 -> "15m"
        in 24_890_000..24_990_000 -> "12m"
        in 28_000_000..29_700_000 -> "10m"
        in 50_000_000..54_000_000 -> "6m"
        in 144_000_000..148_000_000 -> "2m"
        in 222_000_000..225_000_000 -> "1.25m"
        in 420_000_000..450_000_000 -> "70cm"
        else -> if (freqHz > 0) "%.3f MHz".format(freqHz / 1e6) else "—"
    }

    fun formatFreqMhz(freqHz: Long): String =
        if (freqHz <= 0) "---.---.--" else "%.5f MHz".format(freqHz / 1e6)
}

data class SsbState(
    val sideband: String = "USB",
    val bwIdx: Int = 4,
    val cessb: Boolean = true,
    val pwr: Int = 1,
    val mic: Int = 10,
    val gate: Int = 12,
    val tx: Boolean = false,
    val attenIdx: Int = 0,
    val notch: Boolean = false,
    val agc: Int = 1,
    val nr: Int = 0,
    val stepHz: Int = 1000,
    val usbVoiceTx: Boolean = false,
)

data class CwSkimSpot(val hz: Int, val text: String)

data class CwState(
    val wpm: Int = 20,
    val rxWpm: Int = 0,
    val bwIdx: Int = 2,
    val pitch: Int = 700,
    val tuneErr: Int = 0,
    val attenIdx: Int = 0,
    val skimOn: Boolean = true,
    val practice: Boolean = false,
    val tx: Boolean = false,
    val pwr: Int = 1,
    val stepHz: Int = 100,
    val agc: Int = 1,
    val nr: Int = 0,
    val rxText: String = "",
    val skim: List<CwSkimSpot> = emptyList(),
)

data class Rad950State(
    val page: String = "Operate",
    val clk: String = "none",
    val utc: Boolean = false,
    val ssbPatch: Boolean = true,
    val rxCount: Int = 0,
    val savedCount: Int = 0,
    val tx: Boolean = false,
    val pwr: Int = 0,
    val bw: Int = 1,
    val mon: Boolean = false,
    val slotMs: Int = 0,
    val notice: String = "",
    val auxMode: Int = -1,
    val auxRx: String = "",
)

data class Ft8State(
    val stage: String = "idle",
    val txHz: Int = 900,
    val rows: Int = 0,
    val slotMs: Int = 0,
    val tries: Int = 0,
    val parity: Int = 0,
    val autoAnswer: Int = 0,
    val peer: String = "",
    val txMsg: String = "",
    val calHz: Int? = null,
    val calSnr: Int? = null,
    val calBusy: Boolean = false,
)

data class Ft8Row(
    val idx: Int = -1,
    val utc: String = "",
    val snr: Int = -10,
    val hz: Int = 1200,
    val text: String = "",
    val src: String = "MCU",
)

data class WsprState(
    val beaconOn: Boolean = false,
    val txHz: Int = 1500,
    val dbm: Int = 27,
    val duty: String = "33%",
    val rows: Int = 0,
    val slotMs: Int = 0,
    val txCount: Int = 0,
    val driftMhzMin: Int = 0,
    val mon: Boolean = false,
)

data class WsprRow(
    val idx: Int = -1,
    val utc: String = "",
    val call: String = "",
    val grid: String = "",
    val dbm: Int = 23,
    val snr: Int = -15,
    val hz: Int = 1500,
    val drift: Int = 0,
)

data class ScatterState(
    val sub: Int = 0,
    val bandIdx: Int = 0,
    val odd: Boolean = false,
    val armed: Boolean = false,
    val mon: Boolean = false,
    val tx: Boolean = false,
    val msg: String = "",
)

data class SatState(
    val state: String = "ready",
    val passes: Int = 0,
    val name: String = "",
    val downMhz: String = "",
    val upMhz: String = "",
    val trimHz: Int = 0,
    val hd: Boolean = false,
    val uhfOnly: Boolean = false,
    val power: Int = 0,
    val az: Int = 0,
    val el: Int = 0,
    val rssi: Int = -120,
    val keyed: Boolean = false,
)

data class IonoState(
    val carrierMhz: Double = 10.0,
    val toneHz: Double = 1000.0,
    val dfHz: Double = 0.0,
    val snrDb: Double = 0.0,
    val locked: Boolean = false,
)

data class RfiState(
    val state: String = "scan",
    val range: String = "",
    val step: String = "",
    val khz: Int = 0,
    val rssi: Int = -110,
    val peak: Int = -90,
    val floor: Int = -115,
    val harm: String = "1x",
)

data class HiramRadioState(
    val connected: Boolean = false,
    val transport: TransportKind = TransportKind.NONE,
    val transportDetail: String = "Not connected",
    val stationName: String = "",
    val callsign: String = "",
    val grid: String = "",
    val screenId: String = "HiramHub",
    val screenTitle: String = "HiramHub",
    val freqHz: Long = 0,
    val band: String = "",
    val txOk: Boolean = false,
    val keyed: Boolean = false,
    val clock: String = "",
    val gps: String = "",
    val toast: String = "",
    val fwBuild: String = "",
    val ssb: SsbState = SsbState(),
    val cw: CwState = CwState(),
    val rad950: Rad950State = Rad950State(),
    val ft8: Ft8State = Ft8State(),
    val ft8Rows: List<Ft8Row> = emptyList(),
    val wspr: WsprState = WsprState(),
    val wsprRows: List<WsprRow> = emptyList(),
    val scatter: ScatterState = ScatterState(),
    val sat: SatState = SatState(),
    val iono: IonoState = IonoState(),
    val rfi: RfiState = RfiState(),
)

/**
 * Maidenhead grid square math, spherical great-circle paths (with ±180° antimeridian split),
 * and FT8 / Scatter / WSPR message parsing (explicitly excluding `RR73`).
 */
object MaidenheadGeo {
    private val GRID4_RE = Regex("^[A-R]{2}\\d{2}$")
    private val GRID6_RE = Regex("^[A-R]{2}\\d{2}[A-X]{2}$")
    private val CALL_RE = Regex("^(?:[A-Z]{1,2}\\d[A-Z]{1,4}|[0-9][A-Z]\\d[A-Z]{1,3})(?:/[A-Z0-9]{1,4})?$")
    private val COMPASS_16 = arrayOf("N","NNE","NE","ENE","E","ESE","SE","SSE","S","SSW","SW","WSW","W","WNW","NW","NNW")

    data class GridBounds(val grid4: String, val lat0: Double, val lon0: Double) {
        val lat1: Double get() = lat0 + 1.0
        val lon1: Double get() = lon0 + 2.0
        val centerLat: Double get() = lat0 + 0.5
        val centerLon: Double get() = lon0 + 1.0
    }

    data class DistAz(val km: Int, val mi: Int, val az: Int, val compass: String)

    data class ParsedGridMsg(
        val to: String,
        val call: String,
        val grid: String,
        val isCq: Boolean,
        val isToMe: Boolean,
        val isQsoDone: Boolean,
    )

    fun isValidGrid(tok: String?): Boolean {
        val s = (tok ?: "").trim().uppercase()
        if (s.isEmpty() || s == "RR73") return false
        return GRID4_RE.matches(s) || GRID6_RE.matches(s)
    }

    fun gridToBounds(grid: String?): GridBounds? {
        val g = (grid ?: "").trim().uppercase()
        if (!isValidGrid(g)) return null
        val c0 = g[0].code - 65
        val c1 = g[1].code - 65
        val d2 = g[2].digitToInt()
        val d3 = g[3].digitToInt()
        return GridBounds(
            grid4 = g.substring(0, 4),
            lat0 = c1 * 10.0 - 90.0 + d3,
            lon0 = c0 * 20.0 - 180.0 + d2 * 2.0,
        )
    }

    fun distBearing(lat1: Double, lon1: Double, lat2: Double, lon2: Double): DistAz {
        val r = 6371.0
        val d2r = PI / 180.0
        val p1 = lat1 * d2r
        val p2 = lat2 * d2r
        val dl = (lon2 - lon1) * d2r
        val dlat = p2 - p1
        val a = sin(dlat / 2).pow(2) + cos(p1) * cos(p2) * sin(dl / 2).pow(2)
        val km = (2.0 * r * atan2(sqrt(a), sqrt(max(0.0, 1.0 - a)))).roundToInt()
        val y = sin(dl) * cos(p2)
        val x = cos(p1) * sin(p2) - sin(p1) * cos(p2) * cos(dl)
        val az = (((atan2(y, x) / d2r) + 360.0) % 360.0).roundToInt() % 360
        val compass = COMPASS_16[((az / 22.5).roundToInt()) % 16]
        return DistAz(km, (km * 0.621371).roundToInt(), az, compass)
    }

    fun greatCircleSegments(
        lat1: Double,
        lon1: Double,
        lat2: Double,
        lon2: Double,
        steps: Int = 40,
    ): List<List<Pair<Double, Double>>> {
        val d2r = PI / 180.0
        val r2d = 180.0 / PI
        val p1 = lat1 * d2r
        val l1 = lon1 * d2r
        val p2 = lat2 * d2r
        val l2 = lon2 * d2r
        val x1 = cos(p1) * cos(l1); val y1 = cos(p1) * sin(l1); val z1 = sin(p1)
        val x2 = cos(p2) * cos(l2); val y2 = cos(p2) * sin(l2); val z2 = sin(p2)
        val dot = (x1 * x2 + y1 * y2 + z1 * z2).coerceIn(-1.0, 1.0)
        val omega = acos(dot)
        if (omega < 1e-5) return listOf(listOf(lat1 to lon1, lat2 to lon2))
        val sinO = sin(omega)
        val pts = ArrayList<Pair<Double, Double>>(steps + 1)
        for (i in 0..steps) {
            val f = i.toDouble() / steps
            val a = sin((1.0 - f) * omega) / sinO
            val b = sin(f * omega) / sinO
            val x = a * x1 + b * x2
            val y = a * y1 + b * y2
            val z = a * z1 + b * z2
            pts.add(atan2(z, hypot(x, y)) * r2d to atan2(y, x) * r2d)
        }
        val segs = ArrayList<List<Pair<Double, Double>>>()
        var cur = ArrayList<Pair<Double, Double>>().apply { add(pts[0]) }
        for (i in 1 until pts.size) {
            val prev = pts[i - 1]
            val next = pts[i]
            val dl = next.second - prev.second
            if (abs(dl) > 180.0) {
                val edgeOut = if (dl > 0) -180.0 else 180.0
                val edgeIn = -edgeOut
                val adjNextLon = if (dl > 0) next.second - 360.0 else next.second + 360.0
                val t = (edgeOut - prev.second) / (adjNextLon - prev.second)
                val midLat = prev.first + t * (next.first - prev.first)
                cur.add(midLat to edgeOut)
                segs.add(cur)
                cur = ArrayList<Pair<Double, Double>>().apply {
                    add(midLat to edgeIn)
                    add(next)
                }
            } else {
                cur.add(next)
            }
        }
        if (cur.size > 1) segs.add(cur)
        return segs
    }

    private fun stripCall(tok: String?): String =
        (tok ?: "").trim().uppercase().removePrefix("<").removeSuffix(">")

    fun parseGridMessage(rawText: String, myCall: String): ParsedGridMsg? {
        val cleaned = rawText.replace(Regex("\\s*\\[[^\\]]*]\\s*"), " ").trim().uppercase()
        if (cleaned.isEmpty()) return null
        val parts = cleaned.split(Regex("\\s+")).filter { it.isNotEmpty() }
        if (parts.size < 2) return null

        val me = stripCall(myCall).substringBefore("/")
        var to = ""
        var call = ""
        var grid = ""
        var extra = ""
        var isCq = false

        if (parts[0] == "CQ") {
            isCq = true
            to = "CQ"
            var idx = 1
            if (parts.size >= 3 && !CALL_RE.matches(stripCall(parts[1])) &&
                (Regex("^[A-Z]{2,4}$").matches(parts[1]) || Regex("^\\d{2,4}$").matches(parts[1]))
            ) {
                idx = 2
            }
            call = stripCall(parts.getOrNull(idx))
            val cand = parts.getOrNull(idx + 1)
            if (isValidGrid(cand)) grid = cand!!.substring(0, 4)
        } else {
            to = stripCall(parts[0])
            call = stripCall(parts[1])
            extra = parts.getOrNull(2) ?: ""
            if (isValidGrid(extra)) grid = extra.substring(0, 4)
        }

        if (grid.isEmpty()) {
            for (i in 2 until parts.size) {
                if (isValidGrid(parts[i])) {
                    grid = parts[i].substring(0, 4)
                    break
                }
            }
        }

        if (call.isEmpty() || !CALL_RE.matches(call)) {
            val p0 = stripCall(parts[0])
            if (CALL_RE.matches(p0) && isValidGrid(parts.getOrNull(1))) {
                call = p0
                to = ""
                grid = parts[1].substring(0, 4)
            } else {
                return null
            }
        }

        val baseTo = to.substringBefore("/")
        val baseCall = call.substringBefore("/")
        if (me.isNotEmpty() && baseCall == me) return null

        val isToMe = me.isNotEmpty() && baseTo == me
        val isQsoDone = isToMe && (extra == "RR73" || extra == "RRR" || extra == "73" ||
            parts.contains("RR73") || parts.contains("RRR") || parts.contains("73"))

        return ParsedGridMsg(to, call, grid, isCq, isToMe, isQsoDone)
    }
}

/**
 * Parsers converting BOTH:
 * 1. Direct USB-OTG Ferrite Link `UI` (0x33) ASCII readback text
 * 2. Internet Remote `hiramfirmware.org` JSON `{"type":"state", ...}`
 * into the exact same [HiramRadioState].
 */
object HiramStateParser {
    private val KV_RE = Regex("""([a-zA-Z0-9_]+)=("([^"]*)"|(\S+))""")
    private val FT8_ROW_RE = Regex("""^ft8_row\s+(\d+)\s+(-?\d+)dB\s+(\d+)Hz\s+"([^"]*)"""")
    private val WSPR_ROW_RE = Regex("""^wspr_row\s+(\d+)\s+(\S+)\s+(\S+)\s+(\d+)dBm\s+(-?\d+)dB\s+(\d+)Hz(?:\s+drift=(-?\d+))?""")
    private val PASS_NAME_RE = Regex("""^pass\s+"([^"]*)"""")

    fun parseKvLine(line: String): Map<String, String> {
        val out = HashMap<String, String>()
        for (m in KV_RE.findAll(line)) {
            val k = m.groupValues[1]
            val v = if (m.groupValues[3].isNotEmpty() || m.groupValues[2].startsWith("\"")) {
                m.groupValues[3]
            } else {
                m.groupValues[4]
            }
            out[k] = v
        }
        return out
    }

    fun parseRemoteUrlAndUuid(input: String): Pair<String, String>? {
        val raw = input.trim()
        if (raw.isEmpty()) return null
        val sessionRe = Regex("^[a-zA-Z0-9_-]{8,64}$")
        if (sessionRe.matches(raw)) {
            return "https://hiramfirmware.org" to raw
        }
        val normalized = if (raw.startsWith("http://") || raw.startsWith("https://")) raw else "https://$raw"
        return try {
            val uri = java.net.URI(normalized)
            val scheme = uri.scheme ?: "https"
            val host = uri.host ?: return null
            val portPart = if (uri.port > 0) ":${uri.port}" else ""
            val pathParts = (uri.path ?: "").split("/").filter { it.isNotEmpty() }
            val uuid = when {
                pathParts.size >= 2 && pathParts[0] == "remote" -> pathParts[1]
                pathParts.size == 1 -> pathParts[0]
                else -> return null
            }
            if (!sessionRe.matches(uuid)) return null
            "$scheme://$host$portPart" to uuid
        } catch (_: Exception) {
            null
        }
    }

    fun parseUiReadback(uiText: String, prev: HiramRadioState): HiramRadioState {
        var screenId = prev.screenId
        var screenTitle = prev.screenTitle
        var freqHz = prev.freqHz
        var call = prev.callsign
        var grid = prev.grid
        var clock = prev.clock
        var gps = prev.gps
        var toast = prev.toast
        var keyed = false
        var ssb = prev.ssb
        var cw = prev.cw
        var rad950 = prev.rad950
        var ft8 = prev.ft8
        var wspr = prev.wspr
        var scatter = prev.scatter
        var sat = prev.sat
        var rfi = prev.rfi
        val ft8Rows = ArrayList<Ft8Row>()
        val wsprRows = ArrayList<WsprRow>()
        val skimList = ArrayList<CwSkimSpot>()
        var cwRxText = cw.rxText

        for (rawLine in uiText.lineSequence()) {
            val line = rawLine.trim()
            if (line.isEmpty()) continue
            val kv = parseKvLine(line)
            when {
                line.startsWith("screen ") || line.startsWith("scr ") -> {
                    val toks = line.split(Regex("\\s+"))
                    if (toks.size > 1) screenId = toks[1].trim('"')
                    kv["title"]?.takeIf { it.isNotEmpty() }?.let { screenTitle = it }
                }
                line.startsWith("state ") || line.startsWith("st ") -> {
                    keyed = kv["keyed"]?.let { it != "-" && it != "0" && it.isNotEmpty() } ?: false
                    kv["dial"]?.toLongOrNull()?.takeIf { it > 0 }?.let { freqHz = it }
                }
                line.startsWith("bar ") -> {
                    kv["call"]?.takeIf { it.isNotEmpty() && it != "-" }?.let { call = it }
                    kv["clock"]?.takeIf { it.isNotEmpty() }?.let { clock = it }
                    kv["gps"]?.takeIf { it.isNotEmpty() }?.let { gps = it }
                }
                line.startsWith("toast ") -> {
                    toast = line.removePrefix("toast ").trim().trim('"')
                }
                line.startsWith("rtssb ") -> {
                    kv["freq10"]?.toLongOrNull()?.takeIf { it > 0 }?.let { freqHz = it * 10L }
                    ssb = ssb.copy(
                        sideband = kv["sb"] ?: ssb.sideband,
                        bwIdx = kv["bw"]?.toIntOrNull() ?: ssb.bwIdx,
                        cessb = (kv["cessb"]?.toIntOrNull() ?: 1) != 0,
                        pwr = kv["pwr"]?.toIntOrNull() ?: ssb.pwr,
                        mic = kv["mic"]?.toIntOrNull() ?: ssb.mic,
                        gate = kv["gate"]?.toIntOrNull() ?: ssb.gate,
                        tx = (kv["tx"]?.toIntOrNull() ?: 0) != 0,
                        notch = (kv["notch"]?.toIntOrNull() ?: 0) != 0,
                        agc = kv["agc"]?.toIntOrNull() ?: ssb.agc,
                        nr = kv["nr"]?.toIntOrNull() ?: ssb.nr,
                        stepHz = kv["step"]?.toIntOrNull() ?: ssb.stepHz,
                    )
                }
                line.startsWith("rtcw ") -> {
                    kv["freq10"]?.toLongOrNull()?.takeIf { it > 0 }?.let { freqHz = it * 10L }
                    cw = cw.copy(
                        wpm = kv["wpm"]?.toIntOrNull() ?: cw.wpm,
                        rxWpm = kv["rx_wpm"]?.toIntOrNull() ?: cw.rxWpm,
                        bwIdx = kv["bw500"]?.toIntOrNull() ?: cw.bwIdx,
                        pitch = kv["pitch"]?.toIntOrNull() ?: cw.pitch,
                        tuneErr = kv["err"]?.toIntOrNull() ?: kv["tune"]?.toIntOrNull() ?: 0,
                        skimOn = (kv["skim"]?.toIntOrNull() ?: 1) != 0,
                        practice = (kv["prac"]?.toIntOrNull() ?: 0) != 0,
                        tx = (kv["tx"]?.toIntOrNull() ?: 0) != 0,
                    )
                }
                line.startsWith("rx text=") -> {
                    cwRxText = kv["text"] ?: cwRxText
                }
                line.startsWith("skim ") -> {
                    skimList.add(CwSkimSpot(kv["hz"]?.toIntOrNull() ?: 0, kv["text"] ?: ""))
                }
                line.startsWith("rad950 ") -> {
                    val parts = line.split(Regex("\\s+"))
                    kv["dial"]?.toLongOrNull()?.takeIf { it > 0 }?.let { freqHz = it * 10L }
                    kv["call"]?.takeIf { it.isNotEmpty() && it != "-" }?.let { call = it }
                    kv["grid"]?.takeIf { MaidenheadGeo.isValidGrid(it) }?.let { grid = it.uppercase().take(4) }
                    rad950 = rad950.copy(
                        page = parts.getOrNull(1) ?: rad950.page,
                        clk = kv["clk"] ?: rad950.clk,
                        utc = (kv["utc"]?.toIntOrNull() ?: 0) != 0,
                        ssbPatch = (kv["ssb"]?.toIntOrNull() ?: 1) != 0,
                        rxCount = kv["rx"]?.toIntOrNull() ?: rad950.rxCount,
                        savedCount = kv["saved"]?.toIntOrNull() ?: rad950.savedCount,
                        tx = (kv["tx"]?.toIntOrNull() ?: 0) != 0,
                        pwr = kv["pwr"]?.toIntOrNull() ?: rad950.pwr,
                        bw = kv["bw"]?.toIntOrNull() ?: rad950.bw,
                        mon = (kv["mon"]?.toIntOrNull() ?: 0) != 0,
                        slotMs = kv["slot_ms"]?.toIntOrNull() ?: rad950.slotMs,
                        notice = kv["notice"] ?: rad950.notice,
                        auxMode = kv["aux_m"]?.toIntOrNull() ?: rad950.auxMode,
                        auxRx = kv["aux_rx"] ?: rad950.auxRx,
                    )
                }
                line.startsWith("ft8 ") -> {
                    ft8 = ft8.copy(
                        stage = kv["stage"] ?: ft8.stage,
                        txHz = kv["hz"]?.toIntOrNull() ?: ft8.txHz,
                        rows = kv["rows"]?.toIntOrNull() ?: ft8.rows,
                        slotMs = kv["slot_ms"]?.toIntOrNull() ?: ft8.slotMs,
                        tries = kv["tries"]?.toIntOrNull() ?: ft8.tries,
                        parity = kv["par"]?.toIntOrNull() ?: ft8.parity,
                        autoAnswer = kv["auto"]?.toIntOrNull() ?: ft8.autoAnswer,
                        peer = kv["peer"] ?: ft8.peer,
                        txMsg = kv["txmsg"] ?: ft8.txMsg,
                        calHz = kv["cal_hz"]?.toIntOrNull(),
                        calSnr = kv["cal_snr"]?.toIntOrNull(),
                        calBusy = (kv["cal_busy"]?.toIntOrNull() ?: 0) != 0,
                    )
                }
                line.startsWith("ft8_row ") -> {
                    FT8_ROW_RE.matchEntire(line)?.let { m ->
                        ft8Rows.add(
                            Ft8Row(
                                idx = m.groupValues[1].toInt(),
                                snr = m.groupValues[2].toInt(),
                                hz = m.groupValues[3].toInt(),
                                text = m.groupValues[4],
                                src = "MCU",
                            )
                        )
                    }
                }
                line.startsWith("wspr ") -> {
                    wspr = wspr.copy(
                        beaconOn = (kv["bcn"]?.toIntOrNull() ?: 0) != 0,
                        txHz = kv["hz"]?.toIntOrNull() ?: wspr.txHz,
                        dbm = kv["dbm"]?.toIntOrNull() ?: wspr.dbm,
                        duty = kv["duty"] ?: wspr.duty,
                        rows = kv["rows"]?.toIntOrNull() ?: wspr.rows,
                        slotMs = kv["slot_ms"]?.toIntOrNull() ?: wspr.slotMs,
                        txCount = kv["tx_n"]?.toIntOrNull() ?: wspr.txCount,
                        driftMhzMin = kv["drift"]?.toIntOrNull() ?: wspr.driftMhzMin,
                        mon = (kv["mon"]?.toIntOrNull() ?: 0) != 0,
                    )
                }
                line.startsWith("wspr_row ") -> {
                    WSPR_ROW_RE.matchEntire(line)?.let { m ->
                        wsprRows.add(
                            WsprRow(
                                idx = m.groupValues[1].toInt(),
                                call = m.groupValues[2],
                                grid = m.groupValues[3],
                                dbm = m.groupValues[4].toInt(),
                                snr = m.groupValues[5].toInt(),
                                hz = m.groupValues[6].toInt(),
                                drift = m.groupValues[7].toIntOrNull() ?: 0,
                            )
                        )
                    }
                }
                line.startsWith("scatter ") -> {
                    scatter = scatter.copy(
                        sub = kv["sub"]?.toIntOrNull() ?: scatter.sub,
                        bandIdx = kv["band_idx"]?.toIntOrNull() ?: scatter.bandIdx,
                        odd = (kv["odd"]?.toIntOrNull() ?: 0) != 0,
                        armed = (kv["arm"]?.toIntOrNull() ?: 0) != 0,
                        mon = (kv["mon"]?.toIntOrNull() ?: 0) != 0,
                        tx = (kv["tx"]?.toIntOrNull() ?: 0) != 0,
                        msg = kv["msg"] ?: scatter.msg,
                    )
                }
                line.startsWith("pass ") -> {
                    val nm = PASS_NAME_RE.find(line)?.groupValues?.getOrNull(1) ?: sat.name
                    sat = sat.copy(
                        name = nm,
                        downMhz = kv["down"] ?: sat.downMhz,
                        upMhz = kv["up"] ?: sat.upMhz,
                        trimHz = kv["trim"]?.toIntOrNull() ?: sat.trimHz,
                        hd = (kv["hd"]?.toIntOrNull() ?: 0) != 0,
                        uhfOnly = (kv["uhf_only"]?.toIntOrNull() ?: 0) != 0,
                        power = kv["power"]?.toIntOrNull() ?: sat.power,
                    )
                }
                line.startsWith("sat ") -> {
                    sat = sat.copy(
                        state = kv["state"] ?: sat.state,
                        passes = kv["passes"]?.toIntOrNull() ?: sat.passes,
                    )
                }
                line.startsWith("sat_look ") -> {
                    sat = sat.copy(
                        az = kv["az"]?.toIntOrNull() ?: sat.az,
                        el = kv["el"]?.toIntOrNull() ?: sat.el,
                        rssi = kv["rssi"]?.toIntOrNull() ?: sat.rssi,
                        keyed = (kv["keyed"]?.toIntOrNull() ?: 0) != 0,
                    )
                }
                line.startsWith("rfi ") -> {
                    val khz = kv["khz"]?.toIntOrNull() ?: rfi.khz
                    if (khz > 0) freqHz = khz * 1000L
                    rfi = rfi.copy(
                        state = kv["state"] ?: rfi.state,
                        range = kv["range"] ?: rfi.range,
                        step = kv["step"] ?: rfi.step,
                        khz = khz,
                        rssi = kv["rssi"]?.toIntOrNull() ?: rfi.rssi,
                        peak = kv["pk"]?.toIntOrNull() ?: rfi.peak,
                        floor = kv["flr"]?.toIntOrNull() ?: rfi.floor,
                        harm = kv["harm"] ?: rfi.harm,
                    )
                }
            }
        }

        cw = cw.copy(rxText = cwRxText, skim = if (skimList.isNotEmpty()) skimList else cw.skim)
        val band = HiramBands.bandNameForFreq(freqHz)
        val txOk = freqHz in 18_000_000..520_000_000

        return prev.copy(
            screenId = screenId,
            screenTitle = screenTitle,
            freqHz = freqHz,
            band = band,
            txOk = txOk,
            keyed = keyed || ssb.tx || cw.tx || rad950.tx || scatter.tx || sat.keyed,
            callsign = call,
            grid = grid,
            clock = clock,
            gps = gps,
            toast = toast,
            ssb = ssb,
            cw = cw,
            rad950 = rad950,
            ft8 = ft8,
            ft8Rows = ft8Rows,
            wspr = wspr,
            wsprRows = wsprRows,
            scatter = scatter,
            sat = sat,
            rfi = rfi,
        )
    }

    fun parseRemoteStateJson(obj: JSONObject, prev: HiramRadioState): HiramRadioState {
        val freqHz = obj.optLong("freq_hz", prev.freqHz)
        val band = obj.optString("band", "").ifEmpty { HiramBands.bandNameForFreq(freqHz) }
        val call = obj.optString("call", "").ifEmpty { prev.callsign }
        val grid = obj.optString("grid", "").ifEmpty { prev.grid }
        val screenId = obj.optString("screen_id", prev.screenId)
        val screenTitle = obj.optString("screen_title", prev.screenTitle)

        val ssb = obj.optJSONObject("ssb")?.let { j ->
            prev.ssb.copy(
                sideband = j.optString("sb", prev.ssb.sideband),
                bwIdx = j.optInt("bw", prev.ssb.bwIdx),
                cessb = j.optInt("cessb", 1) != 0,
                pwr = j.optInt("pwr", prev.ssb.pwr),
                mic = j.optInt("mic", prev.ssb.mic),
                gate = j.optInt("gate", prev.ssb.gate),
                tx = j.optInt("tx", 0) != 0,
                attenIdx = j.optInt("atten_idx", prev.ssb.attenIdx),
                notch = j.optInt("notch", 0) != 0,
                agc = j.optInt("agc", prev.ssb.agc),
                nr = j.optInt("nr", prev.ssb.nr),
                stepHz = j.optInt("step_hz", prev.ssb.stepHz),
                usbVoiceTx = j.optInt("usb_voice_tx", 0) != 0,
            )
        } ?: prev.ssb

        val cw = obj.optJSONObject("cw")?.let { j ->
            val skimArr = j.optJSONArray("skim")
            val skim = ArrayList<CwSkimSpot>()
            if (skimArr != null) {
                for (i in 0 until skimArr.length()) {
                    val item = skimArr.optJSONObject(i) ?: continue
                    skim.add(CwSkimSpot(item.optInt("hz", 0), item.optString("text", "")))
                }
            }
            prev.cw.copy(
                wpm = j.optInt("wpm", prev.cw.wpm),
                rxWpm = j.optInt("rx_wpm", prev.cw.rxWpm),
                bwIdx = j.optInt("bw_idx", prev.cw.bwIdx),
                pitch = j.optInt("pitch", prev.cw.pitch),
                tuneErr = j.optInt("err", j.optInt("tune", 0)),
                attenIdx = j.optInt("atten_idx", prev.cw.attenIdx),
                skimOn = j.optInt("skim_on", 1) != 0,
                practice = j.optInt("prac", 0) != 0,
                tx = j.optInt("tx", 0) != 0,
                pwr = j.optInt("pwr", prev.cw.pwr),
                stepHz = j.optInt("step_hz", prev.cw.stepHz),
                agc = j.optInt("agc", prev.cw.agc),
                nr = j.optInt("nr", prev.cw.nr),
                rxText = j.optString("rx_text", prev.cw.rxText),
                skim = if (skim.isNotEmpty()) skim else prev.cw.skim,
            )
        } ?: prev.cw

        val rad950 = obj.optJSONObject("rad950")?.let { j ->
            prev.rad950.copy(
                page = j.optString("page", prev.rad950.page),
                clk = j.optString("clk", prev.rad950.clk),
                utc = j.optInt("utc", 0) != 0,
                ssbPatch = j.optInt("ssb", 1) != 0,
                rxCount = j.optInt("rx", prev.rad950.rxCount),
                savedCount = j.optInt("saved", prev.rad950.savedCount),
                tx = j.optInt("tx", 0) != 0,
                pwr = j.optInt("pwr", prev.rad950.pwr),
                bw = j.optInt("bw", prev.rad950.bw),
                mon = j.optInt("mon", 0) != 0,
                slotMs = j.optInt("slot_ms", prev.rad950.slotMs),
                notice = j.optString("notice", prev.rad950.notice),
                auxMode = j.optInt("aux_m", prev.rad950.auxMode),
                auxRx = j.optString("aux_rx", prev.rad950.auxRx),
            )
        } ?: prev.rad950

        val ft8 = obj.optJSONObject("ft8")?.let { j ->
            prev.ft8.copy(
                stage = j.optString("stage", prev.ft8.stage),
                txHz = j.optInt("hz", prev.ft8.txHz),
                rows = j.optInt("rows", prev.ft8.rows),
                slotMs = j.optInt("slot_ms", prev.ft8.slotMs),
                tries = j.optInt("tries", prev.ft8.tries),
                parity = j.optInt("parity", prev.ft8.parity),
                autoAnswer = j.optInt("auto", prev.ft8.autoAnswer),
                peer = j.optString("peer", ""),
                txMsg = j.optString("txmsg", ""),
                calHz = if (j.isNull("cal_hz")) null else j.optInt("cal_hz"),
                calSnr = if (j.isNull("cal_snr")) null else j.optInt("cal_snr"),
                calBusy = j.optInt("cal_busy", 0) != 0,
            )
        } ?: prev.ft8

        val ft8Rows = parseFt8RowsJson(obj.optJSONArray("ft8_rows"))

        val wspr = obj.optJSONObject("wspr")?.let { j ->
            prev.wspr.copy(
                beaconOn = j.optInt("bcn", 0) != 0,
                txHz = j.optInt("hz", prev.wspr.txHz),
                dbm = j.optInt("dbm", prev.wspr.dbm),
                duty = j.optString("duty", prev.wspr.duty),
                rows = j.optInt("rows", prev.wspr.rows),
                slotMs = j.optInt("slot_ms", prev.wspr.slotMs),
                txCount = j.optInt("tx_n", prev.wspr.txCount),
                driftMhzMin = j.optInt("drift", prev.wspr.driftMhzMin),
                mon = j.optInt("mon", 0) != 0,
            )
        } ?: prev.wspr

        val wsprRows = parseWsprRowsJson(obj.optJSONArray("wspr_rows"))

        val scatter = obj.optJSONObject("scatter")?.let { j ->
            prev.scatter.copy(
                sub = j.optInt("sub", prev.scatter.sub),
                bandIdx = j.optInt("band_idx", prev.scatter.bandIdx),
                odd = j.optInt("odd", 0) != 0,
                armed = j.optInt("arm", 0) != 0,
                mon = j.optInt("mon", 0) != 0,
                tx = j.optInt("tx", 0) != 0,
                msg = j.optString("msg", prev.scatter.msg),
            )
        } ?: prev.scatter

        val sat = obj.optJSONObject("sat")?.let { j ->
            prev.sat.copy(
                state = j.optString("state", prev.sat.state),
                passes = j.optInt("passes", prev.sat.passes),
                name = j.optString("name", prev.sat.name),
                downMhz = j.optString("down", prev.sat.downMhz),
                upMhz = j.optString("up", prev.sat.upMhz),
                trimHz = j.optInt("trim", prev.sat.trimHz),
                hd = j.optInt("hd", 0) != 0,
                uhfOnly = j.optInt("uhf_only", 0) != 0,
                power = j.optInt("power", prev.sat.power),
                az = j.optInt("az", prev.sat.az),
                el = j.optInt("el", prev.sat.el),
                rssi = j.optInt("rssi", prev.sat.rssi),
                keyed = j.optInt("keyed", 0) != 0,
            )
        } ?: prev.sat

        val iono = obj.optJSONObject("iono")?.let { j ->
            prev.iono.copy(
                carrierMhz = j.optDouble("carrier_mhz", prev.iono.carrierMhz),
                toneHz = j.optDouble("tone_hz", prev.iono.toneHz),
                dfHz = j.optDouble("df_hz", prev.iono.dfHz),
                snrDb = j.optDouble("snr_db", prev.iono.snrDb),
                locked = j.optBoolean("locked", prev.iono.locked),
            )
        } ?: prev.iono

        val rfi = obj.optJSONObject("rfi")?.let { j ->
            prev.rfi.copy(
                state = j.optString("state", prev.rfi.state),
                range = j.optString("range", prev.rfi.range),
                step = j.optString("step", prev.rfi.step),
                khz = j.optInt("khz", prev.rfi.khz),
                rssi = j.optInt("rssi", prev.rfi.rssi),
                peak = j.optInt("pk", prev.rfi.peak),
                floor = j.optInt("flr", prev.rfi.floor),
                harm = j.optString("harm", prev.rfi.harm),
            )
        } ?: prev.rfi

        return prev.copy(
            connected = true,
            stationName = obj.optString("station_name", prev.stationName),
            callsign = call,
            grid = grid,
            screenId = screenId,
            screenTitle = screenTitle,
            freqHz = freqHz,
            band = band,
            txOk = obj.optBoolean("tx_ok", freqHz in 18_000_000..520_000_000),
            keyed = ssb.tx || cw.tx || rad950.tx || scatter.tx || sat.keyed,
            clock = obj.optString("clock", prev.clock),
            gps = obj.optString("gps", prev.gps),
            toast = obj.optString("toast", prev.toast),
            ssb = ssb,
            cw = cw,
            rad950 = rad950,
            ft8 = ft8,
            ft8Rows = ft8Rows,
            wspr = wspr,
            wsprRows = wsprRows,
            scatter = scatter,
            sat = sat,
            iono = iono,
            rfi = rfi,
        )
    }

    private fun parseFt8RowsJson(arr: JSONArray?): List<Ft8Row> {
        if (arr == null) return emptyList()
        val out = ArrayList<Ft8Row>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            out.add(
                Ft8Row(
                    idx = o.optInt("idx", i),
                    utc = o.optString("utc", ""),
                    snr = o.optInt("snr", -10),
                    hz = o.optInt("hz", 1200),
                    text = o.optString("text", ""),
                    src = o.optString("src", "MCU"),
                )
            )
        }
        return out
    }

    private fun parseWsprRowsJson(arr: JSONArray?): List<WsprRow> {
        if (arr == null) return emptyList()
        val out = ArrayList<WsprRow>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            out.add(
                WsprRow(
                    idx = o.optInt("idx", i),
                    utc = o.optString("utc", ""),
                    call = o.optString("call", ""),
                    grid = o.optString("grid", ""),
                    dbm = o.optInt("dbm", 23),
                    snr = o.optInt("snr", -15),
                    hz = o.optInt("hz", 1500),
                    drift = o.optInt("drift", 0),
                )
            )
        }
        return out
    }
}
