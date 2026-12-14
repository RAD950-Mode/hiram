package org.hiram.phased

import android.Manifest
import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.*
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AppCompatActivity
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import org.hiram.phased.audio.CwAudioPlayer
import org.hiram.phased.beacon.HackRfBeacon
import org.hiram.phased.desks.*
import org.hiram.phased.dsp.*
import org.hiram.phased.engine.ArrayEngine
import org.hiram.phased.engine.ArraySnapshot
import org.hiram.phased.engine.LinkHealth
import org.hiram.phased.flash.*
import org.hiram.phased.link.*
import org.hiram.phased.radio.*
import org.hiram.phased.remote.RemoteControlServer
import org.hiram.phased.ui.*
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

class MainActivity : AppCompatActivity() {

    private lateinit var beacon: HackRfBeacon
    private lateinit var audio: CwAudioPlayer
    private lateinit var engine: ArrayEngine
    private lateinit var bleScanner: BleScannerHelper
    private lateinit var remoteServer: RemoteControlServer
    private lateinit var session: HiramSessionController

    private var activeMode: HiramMode = HiramMode.HUB
    private var activeTab = 0
    private var scannedBle: List<ScannedBleRadio> = emptyList()

    // Unified Hiram top bar & root views
    private lateinit var backToHubBtn: Button
    private lateinit var headerTitle: TextView
    private lateinit var statusLine: TextView
    private lateinit var refLockPill: TextView
    private lateinit var haltTxBtn: Button
    private lateinit var muteBtn: Button
    private lateinit var hubView: HiramHubView
    private lateinit var modeDeskShell: ScrollView
    private lateinit var modeDeskHost: FrameLayout
    private lateinit var remotePanafall: RemotePanafallView
    private lateinit var modeDesks: Map<HiramMode, HiramDesk>
    private lateinit var phasedContainer: LinearLayout
    private val slotTickHandler = android.os.Handler(android.os.Looper.getMainLooper())
    private val slotTickRunnable = object : Runnable {
        override fun run() {
            if (activeMode in setOf(HiramMode.FT8, HiramMode.WSPR, HiramMode.SCATTER)) {
                modeDesks[activeMode]?.render(session.state)
            }
            slotTickHandler.postDelayed(this, 350L)
        }
    }
    private lateinit var linkStrip: LinearLayout
    private var lastLinkStripSig: String = ""
    private var lastSavedPrefsSig: String = ""
    private lateinit var tabBtns: List<Button>
    private lateinit var tabOperate: ScrollView
    private lateinit var tabNodes: ScrollView
    private lateinit var tabBeacon: ScrollView
    private lateinit var tabFlash: ScrollView

    // Flash tab state & views
    private var loadedFfw: FfwPackage? = null
    private var detectedSerials: List<DetectedSerialDevice> = emptyList()
    private val flashRunning = AtomicBoolean(false)
    private val flashCancelled = AtomicBoolean(false)
    private val flashLogLines = ArrayDeque<String>(200)
    private lateinit var flashUsbStatus: TextView
    private lateinit var flashGrantBtn: Button
    private lateinit var flashPkgStatus: TextView
    private lateinit var flashBackupCheck: CheckBox
    private lateinit var flashPinEdit: EditText
    private lateinit var flashFullBtn: Button
    private lateinit var flashPartsBtn: Button
    private lateinit var flashCancelBtn: Button
    private lateinit var flashProgressBar: ProgressBar
    private lateinit var flashStageLabel: TextView
    private lateinit var flashLogView: TextView

    private val pickFfwLauncher = registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) loadFfwFromUri(uri)
    }

    // Operate tab views
    private lateinit var panafallView: PanafallView
    private lateinit var polarView: PolarRadarView
    private lateinit var elCutView: ElevationCutView
    private lateinit var elSection: LinearLayout
    private lateinit var freqEdit: EditText
    private lateinit var azLabel: TextView
    private lateinit var azSeek: SeekBar
    private lateinit var elLabel: TextView
    private lateinit var elSeek: SeekBar
    private lateinit var polarModeBtn: Button
    private lateinit var refTrackCheck: CheckBox
    private lateinit var calBtn: Button
    private lateinit var modeBtns: Map<CombineMode, Button>

    // Nodes & BLE tab views
    private lateinit var bleScanStatus: TextView
    private lateinit var bleScannedList: LinearLayout
    private lateinit var usbRadioStatus: TextView
    private lateinit var usbDetectedList: LinearLayout
    private lateinit var liveNodesList: LinearLayout
    private lateinit var tcpInput: EditText
    private lateinit var agcLabel: TextView
    private lateinit var agcSeek: SeekBar
    private lateinit var rateBtns: Map<Int, Button>
    private lateinit var remoteSwitch: Switch
    private lateinit var remoteUrlLabel: TextView

    // Beacon & Geometry tab views
    private lateinit var hackrfStatus: TextView
    private lateinit var hackrfEnableSwitch: Switch
    private lateinit var hackrfVgaLabel: TextView
    private lateinit var hackrfVgaSeek: SeekBar
    private lateinit var refOffsetLabel: TextView
    private lateinit var refOffsetSeek: SeekBar
    private lateinit var mode3dSwitch: Switch
    private lateinit var spacingLabel: TextView
    private lateinit var spacingSeek: SeekBar
    private lateinit var layoutBtns: Map<ArrayLayout, Button>
    private lateinit var zOverrideContainer: LinearLayout
    private lateinit var arrayMapView: ArrayMapView

    private val usbReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            val act = intent?.action
            if (act == HackRfBeacon.ACTION_USB_PERMISSION ||
                act == UsbSerialPort.ACTION_USB_PERMISSION ||
                act == UsbManager.ACTION_USB_DEVICE_ATTACHED ||
                act == UsbManager.ACTION_USB_DEVICE_DETACHED
            ) {
                engine.syncBeacon()
                runOnUiThread {
                    renderSnapshot(engine.snapshot)
                    refreshFlashUsbStatus()
                    refreshUsbRadioList(requestMissingPermissions = false)
                    hubView.refreshUsbList()
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        beacon = HackRfBeacon(this)
        audio = CwAudioPlayer(24_000)
        engine = ArrayEngine(beacon, audio)
        bleScanner = BleScannerHelper(this)
        session = HiramSessionController(applicationContext)

        val prefs = getSharedPreferences("hiram_phased", Context.MODE_PRIVATE)
        restoreSessionSettings(prefs)
        engine.onBeaconPpmSaved = { ppm ->
            prefs.edit().putFloat("beacon_ppm", ppm.toFloat()).apply()
        }
        remoteServer = RemoteControlServer(
            context = applicationContext,
            engine = engine,
            onRemoteStateChanged = {
                runOnUiThread {
                    syncControlsFromState()
                    renderSnapshot(engine.snapshot)
                }
            },
            onBleScan = { runOnUiThread { startBleScan() } },
            onBleConnectAll = { runOnUiThread { connectScannedBle() } },
            onBleDisconnect = {
                runOnUiThread {
                    getSharedPreferences("hiram_phased", Context.MODE_PRIVATE).edit().remove("saved_ble_macs").apply()
                    bleScanStatus.text = "Live session stopped (saved radios cleared)."
                    engine.setSimMode(5)
                }
            },
            onTcpConnect = { specs ->
                runOnUiThread { connectTcpSpecs(specs) }
            },
            onFirmwareUploaded = { pkg ->
                runOnUiThread {
                    loadedFfw = pkg
                    updateFlashPkgUi()
                    appendFlashLog("Received .ffw via Web API: ${pkg.summaryLine}")
                }
            },
        )
        engine.remoteUrlsProvider = { remoteServer.getLocalUrls() }
        if (prefs.getBoolean("remote_server_enabled", true)) {
            remoteServer.start()
        }

        setContentView(buildRootUi())
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        syncControlsFromState()
        WindowInsetsControllerCompat(window, window.decorView).apply {
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }
        registerUsbReceiver()

        engine.onSnapshot = { snap ->
            runOnUiThread { renderSnapshot(snap) }
        }
        engine.start()
        engine.syncBeacon()
        initFlasherState(prefs)
        autoReconnectSavedBle(prefs)

        session.addStateListener { st ->
            runOnUiThread { renderRadioState(st) }
        }
        session.addToastListener { msg ->
            runOnUiThread { Toast.makeText(this, msg, Toast.LENGTH_SHORT).show() }
        }
        session.addWaterfallListener { row, marker ->
            remotePanafall.pushRow(row, marker)
        }
        handleIncomingDeepLink(intent)
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (activeMode != HiramMode.HUB) {
                    openMode(HiramMode.HUB)
                } else {
                    isEnabled = false
                    onBackPressedDispatcher.onBackPressed()
                }
            }
        })
        slotTickHandler.postDelayed(slotTickRunnable, 350L)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // With launchMode="singleTask", USB_DEVICE_ATTACHED or deep links deliver here without losing session!
        if (intent.action == UsbManager.ACTION_USB_DEVICE_ATTACHED) {
            engine.syncBeacon()
            runOnUiThread {
                renderSnapshot(engine.snapshot)
                refreshFlashUsbStatus()
                hubView.refreshUsbList()
            }
        }
        handleIncomingDeepLink(intent)
    }

    private fun handleIncomingDeepLink(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme == "https" && uri.host == "hiramfirmware.org" && uri.path?.startsWith("/remote/") == true) {
            hubView.prefillRemoteUrl(uri.toString())
            openMode(HiramMode.HUB)
            Toast.makeText(this, "Loaded remote session link — enter PIN to connect", Toast.LENGTH_LONG).show()
        }
    }

    private fun restoreSessionSettings(prefs: android.content.SharedPreferences) {
        val savedFreq = prefs.getInt("freq_hz", 14_030_000)
        val savedRate = prefs.getInt("rate_hz", 250)
        val savedAgc = prefs.getInt("agc_level", 10).coerceIn(1, 10)
        var savedRefOff = prefs.getFloat("ref_offset_hz", -60f).toDouble()
        val savedRefTrack = prefs.getBoolean("ref_track", false)
        var savedVga = prefs.getInt("beacon_vga_db", 8).coerceIn(0, 47)
        if (!prefs.getBoolean("ref_tuning_v2", false)) {
            if (savedRate == 250 && kotlin.math.abs(savedRefOff - (-95.0)) < 1.0) savedRefOff = -60.0
            if (savedVga == 0) savedVga = 8
            prefs.edit()
                .putBoolean("ref_tuning_v2", true)
                .putFloat("ref_offset_hz", savedRefOff.toFloat())
                .putInt("beacon_vga_db", savedVga)
                .apply()
        }
        val savedBeaconOn = prefs.getBoolean("beacon_enabled", false)
        val savedPpm = prefs.getFloat("beacon_ppm", 0f).toDouble()
        val savedModeIdx = prefs.getInt("combine_mode", CombineMode.SteerNull.ordinal)
        val savedLayoutIdx = prefs.getInt("layout", ArrayLayout.Polygon.ordinal)
        val savedSpacing = prefs.getFloat("spacing_m", 14f).toDouble()
        val saved3d = prefs.getBoolean("mode_3d", false)

        engine.freqHz = savedFreq
        engine.rateHz = savedRate
        engine.agcLevel = savedAgc
        beacon.vgaDb = savedVga
        beacon.enabled = savedBeaconOn
        engine.updateDsp {
            freqHz = savedFreq.toDouble()
            refOffsetHz = savedRefOff
            refTrack = savedRefTrack
            mode = CombineMode.values().getOrElse(savedModeIdx) { CombineMode.SteerNull }
            layout = ArrayLayout.values().getOrElse(savedLayoutIdx) { ArrayLayout.Polygon }
            spacingM = savedSpacing
            mode3d = saved3d
        }
        if (savedPpm != 0.0) {
            engine.applySavedBeaconPpm(savedPpm)
        }
    }

    private fun syncControlsFromState() {
        freqEdit.setText("%.1f".format(engine.freqHz / 1000.0))
        agcSeek.progress = (engine.agcLevel - 1).coerceIn(0, 9)
        hackrfVgaSeek.progress = beacon.vgaDb.coerceIn(0, 47)
        hackrfEnableSwitch.isChecked = beacon.enabled
        refTrackCheck.isChecked = engine.dsp.refTrack
        mode3dSwitch.isChecked = engine.dsp.mode3d
        spacingSeek.progress = engine.dsp.spacingM.toInt().coerceIn(1, 60)
        val half = (engine.rateHz * 0.44).coerceAtLeast(100.0)
        val p = (((engine.dsp.refOffsetHz + half) / (2.0 * half)) * 220.0).toInt().coerceIn(0, 220)
        refOffsetSeek.progress = p
    }

    private fun persistSnapshotIfChanged(s: ArraySnapshot) {
        val sig = "${s.freqHz}|${s.rateHz}|${s.agcLevel}|${s.refOffsetHz.toInt()}|${s.refTrack}|${s.beaconEnabled}|${s.beaconVgaDb}|${s.mode.ordinal}|${s.layout.ordinal}|${s.spacingM.toInt()}|${s.mode3d}"
        if (sig == lastSavedPrefsSig) return
        lastSavedPrefsSig = sig
        getSharedPreferences("hiram_phased", Context.MODE_PRIVATE).edit()
            .putInt("freq_hz", s.freqHz)
            .putInt("rate_hz", s.rateHz)
            .putInt("agc_level", s.agcLevel)
            .putFloat("ref_offset_hz", s.refOffsetHz.toFloat())
            .putBoolean("ref_track", s.refTrack)
            .putBoolean("beacon_enabled", s.beaconEnabled)
            .putInt("beacon_vga_db", s.beaconVgaDb)
            .putInt("combine_mode", s.mode.ordinal)
            .putInt("layout", s.layout.ordinal)
            .putFloat("spacing_m", s.spacingM.toFloat())
            .putBoolean("mode_3d", s.mode3d)
            .apply()
    }

    @SuppressLint("MissingPermission")
    private fun autoReconnectSavedBle(prefs: android.content.SharedPreferences) {
        val raw = prefs.getString("saved_ble_macs", "")?.trim() ?: ""
        if (raw.isEmpty()) return
        val macs = raw.split(",").map { it.trim() }.filter { it.isNotEmpty() }.take(8)
        if (macs.isEmpty()) return
        val hasPerm = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            ContextCompat.checkSelfPermission(this, Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED
        } else true
        if (!hasPerm) return
        val btMgr = getSystemService(Context.BLUETOOTH_SERVICE) as? android.bluetooth.BluetoothManager ?: return
        val adapter = btMgr.adapter ?: return
        if (!adapter.isEnabled) return

        bleScanStatus.text = "Restoring ${macs.size} session radio(s)..."
        bleScanner.serialBleExec.submit {
            val nodes = ArrayList<RadioNodeLink>()
            for (mac in macs) {
                try {
                    val dev = adapter.getRemoteDevice(mac)
                    val node = BleRadioNode(applicationContext, dev, -70, bleScanner.serialBleExec)
                    node.connectBlocking(isReconnect = true)
                    // Keep attached even if initial connect fails: watchdog will keep retrying!
                    nodes.add(node)
                } catch (_: Exception) {}
                Thread.sleep(200)
            }
            if (nodes.isNotEmpty()) {
                runOnUiThread {
                    bleScanStatus.text = "Maintaining ${nodes.size} session BLE radio(s)"
                    engine.attachLiveNodes(nodes)
                }
            }
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        slotTickHandler.removeCallbacks(slotTickRunnable)
        session.release()
        bleScanner.stopScan()
        remoteServer.stop()
        try { unregisterReceiver(usbReceiver) } catch (_: Exception) {}
        engine.stop()
    }

    @SuppressLint("UnspecifiedRegisterReceiverFlag")
    private fun registerUsbReceiver() {
        val filter = IntentFilter().apply {
            addAction(HackRfBeacon.ACTION_USB_PERMISSION)
            addAction(UsbSerialPort.ACTION_USB_PERMISSION)
            addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
            addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            registerReceiver(usbReceiver, filter, RECEIVER_NOT_EXPORTED)
        } else {
            registerReceiver(usbReceiver, filter)
        }
    }

    private fun buildRootUi(): View {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.rgb(7, 11, 20))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)
        }
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
            )
            v.setPadding(bars.left, bars.top + dp(4), bars.right, bars.bottom)
            insets
        }

        // Top Header Bar
        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(Color.rgb(12, 19, 34))
            setPadding(dp(10), dp(8), dp(10), dp(8))
            gravity = Gravity.CENTER_VERTICAL
        }
        backToHubBtn = makePillButton("← HUB", Color.rgb(30, 41, 59)) {
            openMode(HiramMode.HUB)
        }.apply { visibility = View.GONE }
        header.addView(backToHubBtn)

        val titleCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { setMargins(dp(4), 0, dp(4), 0) }
        }
        headerTitle = TextView(this).apply {
            text = "HIRAM HUB"
            setTextColor(Color.rgb(56, 189, 248))
            textSize = 15f
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
        }
        titleCol.addView(headerTitle)
        statusLine = TextView(this).apply {
            text = "Not connected · USB-OTG or Internet Remote"
            setTextColor(Color.rgb(148, 163, 184))
            textSize = 11.5f
            typeface = Typeface.MONOSPACE
        }
        titleCol.addView(statusLine)
        header.addView(titleCol)

        refLockPill = TextView(this).apply {
            text = "REF OFF"
            textSize = 11f
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
            setTextColor(Color.rgb(148, 163, 184))
            setPadding(dp(8), dp(6), dp(8), dp(6))
            gravity = Gravity.CENTER
            background = GradientDrawable().apply {
                setColor(Color.rgb(30, 41, 59))
                cornerRadius = dp(6).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, dp(34)).apply { setMargins(dp(4), 0, dp(4), 0) }
            visibility = View.GONE
            setOnClickListener {
                engine.updateDsp { refTrack = !refTrack }
                refTrackCheck.isChecked = engine.snapshot.refTrack
            }
        }
        header.addView(refLockPill)

        haltTxBtn = makePillButton("HALT TX", Color.rgb(220, 38, 38)) {
            session.sendCommand(JSONObject().put("cmd", "halt_tx"))
        }.apply { visibility = View.GONE }
        header.addView(haltTxBtn)

        muteBtn = makePillButton("AUDIO OFF", Color.rgb(51, 65, 85)) {
            if (activeMode == HiramMode.PHASED) {
                audio.muted = !audio.muted
                renderSnapshot(engine.snapshot)
            } else {
                val on = session.toggleAudio()
                muteBtn.text = if (on) "AUDIO ON" else "AUDIO OFF"
                styleChip(muteBtn, on, Color.rgb(16, 185, 129))
            }
        }
        header.addView(muteBtn)
        root.addView(header)

        // 1. Hiram Mode Hub Home Screen
        hubView = HiramHubView(this, session) { mode -> openMode(mode) }

        // 2. Specialized Single-Radio Mode Desk Shell (Shared Live Panafall + Mode Desk)
        remotePanafall = RemotePanafallView(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(168)).apply {
                setMargins(0, 0, 0, dp(8))
            }
            onTapHz = { hz -> handlePanafallTap(hz) }
        }
        modeDesks = mapOf(
            HiramMode.SSB to SsbDesk(this, session) { ensureMicPermission() },
            HiramMode.CW to CwDesk(this, session),
            HiramMode.FT8 to Ft8Desk(this, session),
            HiramMode.JS8CALL to Js8Desk(this, session),
            HiramMode.WSPR to WsprDesk(this, session),
            HiramMode.SCATTER to ScatterDesk(this, session),
            HiramMode.DIGI to DigiDesk(this, session),
            HiramMode.IONO to IonoDesk(this, session),
            HiramMode.SAT to SatDesk(this, session),
            HiramMode.RFI to RfiDesk(this, session),
        )
        modeDeskHost = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
        }
        modeDesks.values.forEach { d ->
            d.root.visibility = View.GONE
            modeDeskHost.addView(d.root)
        }
        val deskInner = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(10), dp(8), dp(10), dp(22))
            addView(remotePanafall)
            addView(modeDeskHost)
        }
        modeDeskShell = ScrollView(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)
            addView(deskInner)
            visibility = View.GONE
        }

        // 3. Existing Coherent Phased RX Array + USB Flasher Container (100% preserved)
        phasedContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)
            visibility = View.GONE
        }

        // Compact Always-Visible Link Status Strip (one dot per radio + HackRF beacon)
        val linkScroll = HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
            setBackgroundColor(Color.rgb(9, 14, 26))
        }
        linkStrip = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), dp(4), dp(10), dp(4))
        }
        linkScroll.addView(linkStrip)
        phasedContainer.addView(linkScroll)

        // Tab Bar
        val tabBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(Color.rgb(10, 15, 25))
            setPadding(dp(6), dp(4), dp(6), dp(4))
        }
        tabBtns = listOf("OPERATE", "NODES", "BEACON", "FLASH").mapIndexed { idx, title ->
            Button(this).apply {
                text = title
                textSize = 11f
                typeface = Typeface.MONOSPACE
                layoutParams = LinearLayout.LayoutParams(0, dp(38), 1f).apply { setMargins(dp(2), 0, dp(2), 0) }
                setOnClickListener { selectTab(idx) }
            }.also { tabBar.addView(it) }
        }
        phasedContainer.addView(tabBar)

        // Tab Contents
        tabOperate = buildOperateTab()
        tabNodes = buildNodesTab()
        tabBeacon = buildBeaconTab()
        tabFlash = buildFlashTab()
        val phasedStack = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f)
            addView(tabOperate)
            addView(tabNodes)
            addView(tabBeacon)
            addView(tabFlash)
        }
        phasedContainer.addView(phasedStack)
        selectTab(0)

        // Root content frame switching between Hub / Specialized Mode Desk / Phased RX Suite
        val rootStack = FrameLayout(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f)
            addView(hubView.root)
            addView(modeDeskShell)
            addView(phasedContainer)
        }
        root.addView(rootStack)
        openMode(HiramMode.HUB, notifyRadio = false)
        return root
    }

    private fun openMode(mode: HiramMode, notifyRadio: Boolean = true) {
        activeMode = mode
        backToHubBtn.visibility = if (mode == HiramMode.HUB) View.GONE else View.VISIBLE
        headerTitle.text = mode.title
        headerTitle.setTextColor(mode.accentHex.toInt())

        val isPhasedOrFlash = (mode == HiramMode.PHASED || mode == HiramMode.FLASH)
        hubView.root.visibility = if (mode == HiramMode.HUB) View.VISIBLE else View.GONE
        phasedContainer.visibility = if (isPhasedOrFlash) View.VISIBLE else View.GONE
        modeDeskShell.visibility = if (!isPhasedOrFlash && mode != HiramMode.HUB) View.VISIBLE else View.GONE
        refLockPill.visibility = if (mode == HiramMode.PHASED) View.VISIBLE else View.GONE

        if (mode == HiramMode.FLASH) {
            selectTab(3)
            refreshFlashUsbStatus()
        } else if (mode == HiramMode.PHASED) {
            if (activeTab == 3) selectTab(0)
            renderSnapshot(engine.snapshot)
        } else if (mode == HiramMode.HUB) {
            hubView.refreshUsbList()
            renderRadioState(session.state)
        } else {
            // Specialized single-radio mode desk
            modeDesks.forEach { (m, desk) ->
                desk.root.visibility = if (m == mode) View.VISIBLE else View.GONE
            }
            val hidePanafall = (mode == HiramMode.IONO || mode == HiramMode.RFI)
            remotePanafall.visibility = if (hidePanafall) View.GONE else View.VISIBLE
            configurePanafallForMode(mode, session.state)
            modeDeskShell.scrollTo(0, 0)
            if (notifyRadio && session.state.connected && mode.hubKey != null) {
                session.sendCommand(JSONObject().put("cmd", "switch_mode").put("mode", mode.id))
            }
            renderRadioState(session.state)
        }
    }

    private fun configurePanafallForMode(mode: HiramMode, st: HiramRadioState) {
        when (mode) {
            HiramMode.FT8 -> {
                remotePanafall.minHz = 200; remotePanafall.maxHz = 2800
                remotePanafall.txMarkerHz = st.ft8.txHz; remotePanafall.txMarkerWidthHz = 50
                remotePanafall.modeLabel = "FT8 PANAFALL (TAP TO SET TX Hz)"
            }
            HiramMode.WSPR -> {
                remotePanafall.minHz = 1400; remotePanafall.maxHz = 1600
                remotePanafall.txMarkerHz = st.wspr.txHz; remotePanafall.txMarkerWidthHz = 8
                remotePanafall.modeLabel = "WSPR-2 SUBBAND (1400–1600 Hz)"
            }
            HiramMode.CW -> {
                remotePanafall.minHz = 300; remotePanafall.maxHz = 2200
                remotePanafall.txMarkerHz = st.cw.pitch; remotePanafall.txMarkerWidthHz = 100
                remotePanafall.modeLabel = "CW PASSBAND (TAP TO ZERO-BEAT)"
            }
            HiramMode.SSB -> {
                remotePanafall.minHz = 200; remotePanafall.maxHz = 3000
                remotePanafall.txMarkerHz = -1
                remotePanafall.modeLabel = "SSB AUDIO PASSBAND"
            }
            HiramMode.SCATTER -> {
                remotePanafall.minHz = 200; remotePanafall.maxHz = 2600
                remotePanafall.txMarkerHz = 1450; remotePanafall.txMarkerWidthHz = 100
                remotePanafall.modeLabel = "SCATTER PASSBAND (MSK144 / JT4)"
            }
            else -> {
                remotePanafall.minHz = 300; remotePanafall.maxHz = 2600
                remotePanafall.txMarkerHz = -1
                remotePanafall.modeLabel = "${mode.title} PASSBAND"
            }
        }
        remotePanafall.invalidate()
    }

    private fun handlePanafallTap(hz: Int) {
        when (activeMode) {
            HiramMode.FT8 -> {
                val snapped = ((hz.coerceIn(400, 1900) + 25) / 50) * 50
                session.sendCommand(JSONObject().put("cmd", "ft8_set").put("tx_hz", snapped))
            }
            HiramMode.WSPR -> {
                val snapped = ((hz.coerceIn(1420, 1580) + 5) / 10) * 10
                session.sendCommand(JSONObject().put("cmd", "wspr_set").put("tx_hz", snapped))
            }
            HiramMode.CW -> {
                val delta = hz - session.state.cw.pitch
                if (kotlin.math.abs(delta) > 15) {
                    session.sendCommand(JSONObject().put("cmd", "tune").put("delta_hz", delta))
                }
            }
            else -> {}
        }
    }

    private fun ensureMicPermission(): Boolean {
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            return true
        }
        ActivityCompat.requestPermissions(this, arrayOf(Manifest.permission.RECORD_AUDIO), 202)
        return false
    }

    private fun renderRadioState(st: HiramRadioState) {
        hubView.render(st)
        if (activeMode != HiramMode.PHASED && activeMode != HiramMode.FLASH) {
            statusLine.text = if (st.connected) {
                val parts = listOfNotNull(
                    st.transport.label,
                    st.callsign.takeIf { it.isNotEmpty() },
                    st.band.takeIf { it.isNotEmpty() },
                    if (st.freqHz > 0) HiramBands.formatFreqMhz(st.freqHz) else null,
                )
                parts.joinToString(" · ")
            } else {
                st.transportDetail
            }
            val txLive = st.keyed || st.ft8.stage != "idle" || st.wspr.beaconOn || st.scatter.armed
            haltTxBtn.visibility = if (st.connected && txLive) View.VISIBLE else View.GONE
            val audOn = session.audio.enabled
            muteBtn.text = if (audOn) "AUDIO ON" else "AUDIO OFF"
            styleChip(muteBtn, audOn, Color.rgb(16, 185, 129))
        }
        modeDesks[activeMode]?.let { desk ->
            configurePanafallForMode(activeMode, st)
            desk.render(st)
        }
    }

    private fun selectTab(idx: Int) {
        activeTab = idx
        tabOperate.visibility = if (idx == 0) View.VISIBLE else View.GONE
        tabNodes.visibility = if (idx == 1) View.VISIBLE else View.GONE
        tabBeacon.visibility = if (idx == 2) View.VISIBLE else View.GONE
        tabFlash.visibility = if (idx == 3) View.VISIBLE else View.GONE
        if (idx == 3) refreshFlashUsbStatus()
        tabBtns.forEachIndexed { i, b ->
            styleChip(b, i == idx, Color.rgb(14, 116, 144))
        }
    }

    private fun buildOperateTab(): ScrollView {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(10), dp(8), dp(10), dp(16))
        }

        // Band presets + direct kHz VFO
        val bandsRow = HorizontalScrollView(this).apply { isHorizontalScrollBarEnabled = false }
        val bandsInner = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        val bands = listOf(
            "160m" to 1_825_000, "80m" to 3_530_000, "40m" to 7_030_000,
            "WWV" to 10_000_000, "20m" to 14_030_000, "15m" to 21_030_000, "10m" to 28_030_000,
        )
        for ((lbl, fHz) in bands) {
            bandsInner.addView(makePillButton(lbl, Color.rgb(30, 41, 59)) {
                engine.setFrequency(fHz)
                freqEdit.setText("%.1f".format(fHz / 1000.0))
            })
        }
        bandsRow.addView(bandsInner)
        box.addView(bandsRow)

        // VFO kHz bar
        val vfoRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(6), 0, dp(4))
        }
        vfoRow.addView(makeLabel("VFO (kHz): "))
        freqEdit = EditText(this).apply {
            setText("%.1f".format(engine.freqHz / 1000.0))
            inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL
            setTextColor(Color.WHITE)
            setBackgroundColor(Color.rgb(17, 24, 39))
            setPadding(dp(8), dp(6), dp(8), dp(6))
            typeface = Typeface.MONOSPACE
            layoutParams = LinearLayout.LayoutParams(dp(110), WRAP_CONTENT)
        }
        vfoRow.addView(freqEdit)
        vfoRow.addView(makePillButton("TUNE", Color.rgb(2, 132, 199)) {
            val khz = freqEdit.text.toString().toDoubleOrNull() ?: return@makePillButton
            engine.setFrequency((khz * 1000.0).toInt())
        })
        vfoRow.addView(makePillButton("-1k", Color.rgb(30, 41, 59)) {
            engine.setFrequency(engine.freqHz - 1000)
            freqEdit.setText("%.1f".format(engine.freqHz / 1000.0))
        })
        vfoRow.addView(makePillButton("+1k", Color.rgb(30, 41, 59)) {
            engine.setFrequency(engine.freqHz + 1000)
            freqEdit.setText("%.1f".format(engine.freqHz / 1000.0))
        })
        box.addView(vfoRow)

        // Panafall
        panafallView = PanafallView(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(195)).apply { setMargins(0, dp(4), 0, dp(6)) }
            onCwOffsetDrag = { hz -> engine.updateDsp { cwOffsetHz = hz } }
        }
        box.addView(panafallView)

        // Combine Mode Chips
        val modeScroll = HorizontalScrollView(this).apply { isHorizontalScrollBarEnabled = false }
        val modeRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        val mMap = mutableMapOf<CombineMode, Button>()
        for (m in CombineMode.values()) {
            val btn = makePillButton(m.shortLabel, Color.rgb(30, 41, 59)) {
                engine.updateDsp { mode = m }
            }
            mMap[m] = btn
            modeRow.addView(btn)
        }
        modeBtns = mMap
        modeScroll.addView(modeRow)
        box.addView(modeScroll)

        // Polar Radar + Optional 3D Elevation Cut
        val polarRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(235)).apply { setMargins(0, dp(6), 0, dp(4)) }
        }
        polarView = PolarRadarView(this).apply {
            layoutParams = LinearLayout.LayoutParams(0, MATCH_PARENT, 1f)
            onAngleDrag = { deg ->
                engine.updateDsp {
                    if (polarMode == PolarMode.Null) nullAzDeg = deg else steerAzDeg = deg
                }
            }
        }
        polarRow.addView(polarView)

        elCutView = ElevationCutView(this).apply {
            layoutParams = LinearLayout.LayoutParams(0, MATCH_PARENT, 0.85f)
            visibility = View.GONE
            onElDrag = { el -> engine.updateDsp { steerElDeg = el } }
        }
        polarRow.addView(elCutView)
        box.addView(polarRow)

        // Steering Controls
        val ctrlRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        polarModeBtn = makePillButton("BEAM STEER", Color.rgb(2, 132, 199)) {
            engine.updateDsp {
                polarMode = if (polarMode == PolarMode.Beam) PolarMode.Null else PolarMode.Beam
            }
        }
        ctrlRow.addView(polarModeBtn)
        refTrackCheck = CheckBox(this).apply {
            text = "Ref Lock"
            setTextColor(Color.rgb(232, 121, 249))
            setOnCheckedChangeListener { _, checked -> engine.updateDsp { refTrack = checked } }
        }
        ctrlRow.addView(refTrackCheck)
        calBtn = makePillButton("CAL", Color.rgb(16, 185, 129)) { engine.calibrateCenter() }
        ctrlRow.addView(calBtn)
        ctrlRow.addView(makePillButton("CLR", Color.rgb(71, 85, 105)) { engine.clearCal() })
        box.addView(ctrlRow)

        // AZ slider
        azLabel = makeLabel("Beam AZ: 45°")
        box.addView(azLabel)
        azSeek = SeekBar(this).apply {
            max = 359
            progress = 45
            setOnSeekBarChangeListener(simpleSeek { p ->
                engine.updateDsp {
                    if (polarMode == PolarMode.Null) nullAzDeg = p.toDouble() else steerAzDeg = p.toDouble()
                }
            })
        }
        box.addView(azSeek)

        // 3D EL slider (hidden when 3D Mode is OFF!)
        elSection = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
        }
        elLabel = makeLabel("Elevation EL: 15°")
        elSection.addView(elLabel)
        elSeek = SeekBar(this).apply {
            max = 90
            progress = 15
            setOnSeekBarChangeListener(simpleSeek { p -> engine.updateDsp { steerElDeg = p.toDouble() } })
        }
        elSection.addView(elSeek)
        box.addView(elSection)

        return ScrollView(this).apply { addView(box) }
    }

    private fun buildNodesTab(): ScrollView {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(20))
        }

        // BLE Controls Card
        box.addView(makeSectionTitle("DIRECT BLUETOOTH LE (RT-950 PRO)"))
        val bleBtns = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        bleBtns.addView(makePillButton("SCAN BLE (6s)", Color.rgb(2, 132, 199)) { startBleScan() })
        bleBtns.addView(makePillButton("CONNECT ALL BLE", Color.rgb(16, 185, 129)) { connectScannedBle() })
        bleBtns.addView(makePillButton("STOP / FORGET", Color.rgb(190, 18, 60)) {
            getSharedPreferences("hiram_phased", Context.MODE_PRIVATE).edit().remove("saved_ble_macs").apply()
            bleScanStatus.text = "Live session stopped (saved radios cleared)."
            engine.setSimMode(5)
        })
        box.addView(bleBtns)

        bleScanStatus = makeLabel("Tap SCAN BLE to discover nearby RT-950 Pros (walkie-talkie / FFE0).")
        box.addView(bleScanStatus)
        bleScannedList = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        box.addView(bleScannedList)

        // Direct USB-OTG / USB Hub Serial RT-950 Pro Radios (full 8-bit I/Q up to 1000 sps!)
        box.addView(makeSectionTitle("USB SERIAL RADIOS (CABLE / HUB · UP TO 1000 SPS)"))
        val usbRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        usbRow.addView(makePillButton("SCAN USB", Color.rgb(3, 105, 161)) {
            refreshUsbRadioList(requestMissingPermissions = true)
        })
        usbRow.addView(makePillButton("CONNECT USB", Color.rgb(21, 128, 61)) {
            connectUsbRadios(append = false)
        })
        usbRow.addView(makePillButton("+ ADD USB", Color.rgb(71, 85, 105)) {
            connectUsbRadios(append = true)
        })
        box.addView(usbRow)
        usbRadioStatus = makeLabel("Plug 1+ RT-950 Pro USB programming cables (or a USB hub) and tap SCAN USB.")
        box.addView(usbRadioStatus)
        usbDetectedList = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        box.addView(usbDetectedList)
        refreshUsbRadioList(requestMissingPermissions = false)

        // Remote Web Control Head (self-hosted HTTP + JSON + SSE on port 8765)
        box.addView(makeSectionTitle("REMOTE WEB CONTROL HEAD (HTTP / SSE)"))
        val remRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        remRow.addView(TextView(this).apply {
            text = "Host Web UI & JSON/SSE API (:8765)"
            setTextColor(Color.WHITE)
            textSize = 13f
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
        })
        remoteSwitch = Switch(this).apply {
            isChecked = remoteServer.isRunning
            setOnCheckedChangeListener { _, checked ->
                getSharedPreferences("hiram_phased", Context.MODE_PRIVATE)
                    .edit().putBoolean("remote_server_enabled", checked).apply()
                if (checked) remoteServer.start() else remoteServer.stop()
                renderSnapshot(engine.snapshot)
            }
        }
        remRow.addView(remoteSwitch)
        box.addView(remRow)
        remoteUrlLabel = makeLabel("Open in browser or curl /api/state: (checking interfaces...)").apply {
            typeface = Typeface.MONOSPACE
            setTextColor(Color.rgb(125, 211, 252))
            setTextIsSelectable(true)
        }
        box.addView(remoteUrlLabel)

        // Optional TCP (Wi-Fi HaLow / Remote Bridge)
        box.addView(makeSectionTitle("TCP BRIDGES (WI-FI / LAN)"))
        val tcpRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        tcpInput = EditText(this).apply {
            hint = "tcp:192.168.1.50:9500 tcp:192.168.1.50:9501"
            setHintTextColor(Color.rgb(100, 116, 139))
            setTextColor(Color.WHITE)
            setBackgroundColor(Color.rgb(17, 24, 39))
            setPadding(dp(8), dp(8), dp(8), dp(8))
            textSize = 12f
            typeface = Typeface.MONOSPACE
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
        }
        tcpRow.addView(tcpInput)
        tcpRow.addView(makePillButton("CONNECT TCP", Color.rgb(14, 116, 144)) { connectTcpSpecs() })
        box.addView(tcpRow)

        // Sample Rate & AGC
        box.addView(makeSectionTitle("STREAM RATE & FIXED AGC"))
        val rateRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        val rMap = mutableMapOf<Int, Button>()
        for (r in listOf(250, 500, 1000)) {
            val b = makePillButton("$r sps", Color.rgb(30, 41, 59)) { engine.setSampleRate(r) }
            rMap[r] = b
            rateRow.addView(b)
        }
        rateBtns = rMap
        box.addView(rateRow)

        agcLabel = makeLabel("SI4732 RF Attenuation: 10/10 (raise if CLIP)")
        box.addView(agcLabel)
        agcSeek = SeekBar(this).apply {
            max = 9 // 1..10 (1 = max gain, 10 = max attenuation)
            progress = 9
            setOnSeekBarChangeListener(simpleSeek { p -> engine.setAgc(p + 1) })
        }
        box.addView(agcSeek)

        // Simulator presets
        box.addView(makeSectionTitle("BUILT-IN SIMULATOR"))
        val simRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        for (n in listOf(2, 3, 4, 5, 8)) {
            simRow.addView(makePillButton("Sim $n", Color.rgb(51, 65, 85)) { engine.setSimMode(n) })
        }
        box.addView(simRow)

        // Active Node Telemetry Cards
        box.addView(makeSectionTitle("ACTIVE ARRAY NODES"))
        liveNodesList = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        box.addView(liveNodesList)

        return ScrollView(this).apply { addView(box) }
    }

    private fun buildBeaconTab(): ScrollView {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(20))
        }

        // HackRF One USB-C OTG Beacon Card
        box.addView(makeSectionTitle("HACKRF ONE USB-C OTG REFERENCE BEACON"))
        hackrfStatus = makeLabel("HackRF: Checking USB...")
        box.addView(hackrfStatus)

        val hrfRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        hrfRow.addView(makePillButton("GRANT USB", Color.rgb(2, 132, 199)) {
            beacon.requestPermission()
            renderSnapshot(engine.snapshot)
        })
        hackrfEnableSwitch = Switch(this).apply {
            text = "Enable Flea-Power CW TX (-a 0)"
            setTextColor(Color.WHITE)
            setPadding(dp(10), 0, 0, 0)
            setOnCheckedChangeListener { _, checked ->
                beacon.enabled = checked
                if (checked) {
                    // Auto-enable Ref Track when beacon is switched ON; auto-hunt if live & unlocked
                    engine.updateDsp { refTrack = true }
                    if (engine.isLive && !engine.snapshot.refLocked) {
                        engine.startBeaconAutoFind()
                    }
                } else {
                    engine.syncBeacon()
                }
                renderSnapshot(engine.snapshot)
            }
        }
        hrfRow.addView(hackrfEnableSwitch)
        box.addView(hrfRow)

        val trimRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(4), 0, dp(2))
        }
        trimRow.addView(makePillButton("AUTO-FIND BEACON", Color.rgb(5, 150, 105)) {
            engine.startBeaconAutoFind()
        })
        trimRow.addView(makePillButton("CENTER", Color.rgb(2, 132, 199)) {
            val s = engine.snapshot
            if (s.refTrack) {
                beacon.txTrimHz -= kotlin.math.round(s.calDfHz0).toLong()
                val ppm = beacon.txTrimHz.toDouble() * 1e6 / s.freqHz.toDouble()
                engine.applySavedBeaconPpm(ppm)
                engine.onBeaconPpmSaved?.invoke(ppm)
            }
        })
        trimRow.addView(makePillButton("RESET", Color.rgb(51, 65, 85)) {
            engine.applySavedBeaconPpm(0.0)
            engine.onBeaconPpmSaved?.invoke(0.0)
        })
        box.addView(trimRow)

        hackrfVgaLabel = makeLabel("HackRF TX VGA Gain: 0 dB (-a 0 flea-power)")
        box.addView(hackrfVgaLabel)
        hackrfVgaSeek = SeekBar(this).apply {
            max = 47
            progress = 0
            setOnSeekBarChangeListener(simpleSeek { p ->
                beacon.vgaDb = p
                if (beacon.enabled) engine.syncBeacon()
                renderSnapshot(engine.snapshot)
            })
        }
        box.addView(hackrfVgaSeek)

        refOffsetLabel = makeLabel("Ref Beacon Offset: -95 Hz (inside ±125 Hz @ 250 sps)")
        box.addView(refOffsetLabel)
        refOffsetSeek = SeekBar(this).apply {
            max = 220 // maps to -110..+110 at 250 sps (scaled dynamically by rateHz)
            progress = 15
            setOnSeekBarChangeListener(simpleSeek { p ->
                val half = (engine.rateHz * 0.44).toInt().coerceAtLeast(100)
                val hz = (p.toDouble() / 220.0) * (2.0 * half) - half
                engine.updateDsp { refOffsetHz = hz }
            })
        }
        box.addView(refOffsetSeek)

        // Geometry & 3D Mode
        box.addView(makeSectionTitle("ARRAY GEOMETRY & 3D Z-AXIS"))
        val layRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        val lMap = mutableMapOf<ArrayLayout, Button>()
        for (lay in ArrayLayout.values()) {
            val b = makePillButton(lay.label, Color.rgb(30, 41, 59)) {
                engine.updateDsp { layout = lay }
            }
            lMap[lay] = b
            layRow.addView(b)
        }
        layoutBtns = lMap
        box.addView(layRow)

        spacingLabel = makeLabel("Nominal Diameter / Spacing: 14.0 m")
        box.addView(spacingLabel)
        spacingSeek = SeekBar(this).apply {
            max = 60
            progress = 14
            setOnSeekBarChangeListener(simpleSeek { p ->
                engine.updateDsp { spacingM = maxOf(1, p).toDouble() }
            })
        }
        box.addView(spacingSeek)

        mode3dSwitch = Switch(this).apply {
            text = "Enable 3D Mode (Z-Axis / Elevation)"
            setTextColor(Color.rgb(16, 185, 129))
            isChecked = false
            setOnCheckedChangeListener { _, checked ->
                engine.updateDsp { mode3d = checked }
            }
        }
        box.addView(mode3dSwitch)

        zOverrideContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
        }
        box.addView(zOverrideContainer)

        // Array Map
        box.addView(makeSectionTitle("TOP-DOWN ENU ARRAY MAP"))
        arrayMapView = ArrayMapView(this).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(230)).apply { setMargins(0, dp(4), 0, dp(8)) }
        }
        box.addView(arrayMapView)

        return ScrollView(this).apply { addView(box) }
    }

    private fun ensureBlePermissions(): Boolean {
        val needed = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            arrayOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT)
        } else {
            arrayOf(Manifest.permission.ACCESS_FINE_LOCATION)
        }
        val missing = needed.filter { ContextCompat.checkSelfPermission(this, it) != PackageManager.PERMISSION_GRANTED }
        if (missing.isNotEmpty()) {
            ActivityCompat.requestPermissions(this, missing.toTypedArray(), 101)
            return false
        }
        return true
    }

    private fun startBleScan() {
        if (!ensureBlePermissions()) {
            bleScanStatus.text = "Grant Bluetooth permissions and tap SCAN BLE again."
            return
        }
        bleScanStatus.text = "Scanning for RT-950 Pro BLE radios (6s)..."
        bleScannedList.removeAllViews()
        val ok = bleScanner.startScan { list ->
            scannedBle = list
            runOnUiThread { renderScannedBleList(list) }
        }
        if (!ok) {
            bleScanStatus.text = "Bluetooth adapter off or unavailable."
            return
        }
        bleScanStatus.postDelayed({
            bleScanner.stopScan()
            bleScanStatus.text = "Scan done: found ${scannedBle.size} RT-950 Pro radio(s)."
        }, 6000)
    }

    private fun renderScannedBleList(list: List<ScannedBleRadio>) {
        bleScannedList.removeAllViews()
        for ((idx, r) in list.withIndex()) {
            val tv = TextView(this).apply {
                text = "  #${idx + 1}  ${r.address}  RSSI=${r.rssi} dBm [${r.quality}] (${r.name})"
                textSize = 12f
                typeface = Typeface.MONOSPACE
                setTextColor(
                    when (r.quality) {
                        "GREAT" -> Color.rgb(52, 211, 153)
                        "OK" -> Color.rgb(251, 191, 36)
                        else -> Color.rgb(248, 113, 113)
                    }
                )
            }
            bleScannedList.addView(tv)
        }
    }

    private fun connectScannedBle() {
        if (!ensureBlePermissions()) return
        bleScanner.stopScan()
        val targets = scannedBle.take(8)
        if (targets.isEmpty()) {
            bleScanStatus.text = "No radios scanned yet — tap SCAN BLE first."
            return
        }
        bleScanStatus.text = "Connecting ${targets.size} radio(s) sequentially & unlocking 115200 baud..."
        bleScanner.serialBleExec.submit {
            val connected = ArrayList<RadioNodeLink>()
            for ((i, s) in targets.withIndex()) {
                runOnUiThread { bleScanStatus.text = "Connecting #${i + 1}/${targets.size} (${s.address})..." }
                val node = BleRadioNode(applicationContext, s.device, s.rssi, bleScanner.serialBleExec)
                var ok = false
                for (attempt in 1..2) {
                    if (node.connectBlocking(isReconnect = false)) {
                        ok = true
                        break
                    }
                    Thread.sleep(800)
                }
                if (ok) connected.add(node) else node.close()
                Thread.sleep(250)
            }
            runOnUiThread {
                if (connected.isNotEmpty()) {
                    val macs = connected.mapNotNull { it.address }.joinToString(",")
                    if (macs.isNotEmpty()) {
                        getSharedPreferences("hiram_phased", Context.MODE_PRIVATE).edit()
                            .putString("saved_ble_macs", macs)
                            .apply()
                    }
                    bleScanStatus.text = "Connected ${connected.size}/${targets.size} BLE radio(s) live (auto-maintained)!"
                    engine.attachLiveNodes(connected)
                } else {
                    bleScanStatus.text = "Failed to connect to BLE radios. Check range & orientation."
                }
            }
        }
    }

    private fun refreshUsbRadioList(requestMissingPermissions: Boolean) {
        if (!::usbRadioStatus.isInitialized || !::usbDetectedList.isInitialized) return
        val devs = UsbSerialPort.findDevices(this)
        usbDetectedList.removeAllViews()
        if (devs.isEmpty()) {
            usbRadioStatus.text = "No USB serial cables attached (plug RT-950 Pro USB-C cable or hub; HackRF is ignored)."
            return
        }
        val permitted = devs.count { it.hasPermission }
        usbRadioStatus.text = "Found ${devs.size} USB serial cable(s) ($permitted permitted). Tap CONNECT USB or + ADD USB."
        var asked = false
        for (d in devs) {
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(4), dp(2), dp(4), dp(2))
            }
            val tv = TextView(this).apply {
                text = "• ${d.label}  [${if (d.hasPermission) "READY" else "NEEDS PERMISSION"}]"
                textSize = 11.5f
                typeface = Typeface.MONOSPACE
                setTextColor(if (d.hasPermission) Color.rgb(134, 239, 172) else Color.rgb(251, 191, 36))
                layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
            }
            row.addView(tv)
            if (!d.hasPermission) {
                row.addView(makePillButton("GRANT", Color.rgb(180, 83, 9)) {
                    UsbSerialPort.requestPermission(this, d.device)
                })
                if (requestMissingPermissions && !asked) {
                    asked = true
                    UsbSerialPort.requestPermission(this, d.device)
                }
            }
            usbDetectedList.addView(row)
        }
    }

    private fun connectUsbRadios(append: Boolean) {
        val devs = UsbSerialPort.findDevices(this)
        if (devs.isEmpty()) {
            refreshUsbRadioList(requestMissingPermissions = false)
            usbRadioStatus.text = "No USB serial cables detected — plug in RT-950 Pro cable(s) first."
            return
        }
        val missing = devs.firstOrNull { !it.hasPermission }
        if (missing != null) {
            usbRadioStatus.text = "Requesting Android USB permission for ${missing.label} — tap Allow, then CONNECT USB."
            UsbSerialPort.requestPermission(this, missing.device)
            refreshUsbRadioList(requestMissingPermissions = false)
            return
        }
        usbRadioStatus.text = "Probing ${devs.size} USB serial radio(s) @ 115200 baud..."
        Thread({
            val okNodes = ArrayList<RadioNodeLink>()
            for ((idx, d) in devs.take(8).withIndex()) {
                runOnUiThread { usbRadioStatus.text = "Handshaking USB #${idx + 1}/${devs.size} (${d.chip.displayName})..." }
                val node = UsbRadioNode(applicationContext, d.device, d.chip)
                if (node.connectBlocking()) {
                    okNodes.add(node)
                } else {
                    node.close()
                }
            }
            runOnUiThread {
                if (okNodes.isNotEmpty()) {
                    val ids = okNodes.joinToString(", ") { it.radioId ?: it.label }
                    usbRadioStatus.text = "Connected ${okNodes.size}/${devs.size} USB radio(s): $ids (@115200 · full 8-bit up to 1000 sps)"
                    if (append) {
                        engine.appendLiveNodes(okNodes)
                    } else {
                        engine.attachLiveNodes(okNodes)
                    }
                } else {
                    usbRadioStatus.text = "No RT-950 Pro answered Ferrite HELLO on USB (check cable & power)."
                }
            }
        }, "HiramUsbConnect").apply { isDaemon = true; start() }
    }

    private fun connectTcpSpecs(specsOverride: List<String>? = null) {
        val specs = specsOverride ?: tcpInput.text.toString().trim().split(Regex("[\\s,]+")).filter { it.isNotEmpty() }
        if (specs.isEmpty()) return
        if (specsOverride != null) tcpInput.setText(specs.joinToString(" "))
        bleScanStatus.text = "Connecting ${specs.size} TCP node(s)..."
        Thread {
            val okNodes = specs.mapNotNull { spec ->
                val full = if (spec.startsWith("tcp:")) spec else "tcp:$spec"
                val node = TcpRadioNode(full)
                if (node.connectBlocking()) node else { node.close(); null }
            }
            runOnUiThread {
                if (okNodes.isNotEmpty()) {
                    bleScanStatus.text = "Connected ${okNodes.size}/${specs.size} TCP node(s)!"
                    engine.attachLiveNodes(okNodes)
                } else {
                    bleScanStatus.text = "TCP connect failed."
                }
            }
        }.start()
    }

    private fun renderSnapshot(s: ArraySnapshot) {
        persistSnapshotIfChanged(s)
        if (activeMode != HiramMode.PHASED && activeMode != HiramMode.FLASH) {
            return
        }
        val tag = if (s.isLive) "LIVE (${s.nodes.size}-el)" else "SIM (${s.nodes.size}-el)"
        statusLine.text = "$tag · ${"%.4f".format(s.freqHz / 1e6)} MHz · ${s.rateHz}sps · Δ${"%+.1f".format(s.floorDeltaDb)}dB"
        renderLinkStrip(s)

        // High-contrast sunlight-readable REF LOCK pill in the top header (with live SNR & Δf Hz)
        val dfTxt = "%+.0fHz".format(s.calDfHz0)
        val (pillTxt, pillBg, pillFg) = when {
            s.beaconHunting -> Triple("HUNTING...", Color.rgb(2, 132, 199), Color.WHITE)
            s.refLocked -> Triple("LOCK ${"%.0f".format(s.calSnrDb)}dB $dfTxt", Color.rgb(5, 150, 105), Color.WHITE)
            s.refTrack -> Triple("SRCH ${"%.0f".format(s.calSnrDb)}dB", Color.rgb(217, 119, 6), Color.WHITE)
            else -> Triple("REF OFF", Color.rgb(30, 41, 59), Color.rgb(148, 163, 184))
        }
        refLockPill.text = pillTxt
        refLockPill.setTextColor(pillFg)
        refLockPill.background = GradientDrawable().apply { setColor(pillBg); cornerRadius = dp(6).toFloat() }
        if (refTrackCheck.isChecked != s.refTrack) refTrackCheck.isChecked = s.refTrack

        muteBtn.text = if (s.audioMuted) "AUDIO OFF" else "AUDIO ON"
        styleChip(muteBtn, !s.audioMuted, Color.rgb(16, 185, 129))

        // Operate tab updates
        if (activeTab == 0) {
            panafallView.update(s)
            polarView.update(s)
            elCutView.visibility = if (s.mode3d) View.VISIBLE else View.GONE
            elSection.visibility = if (s.mode3d) View.VISIBLE else View.GONE
            if (s.mode3d) elCutView.update(s)

            polarModeBtn.text = if (s.polarMode == PolarMode.Null) "NULL STEER" else "BEAM STEER"
            styleChip(polarModeBtn, true, if (s.polarMode == PolarMode.Null) Color.rgb(225, 29, 72) else Color.rgb(2, 132, 199))
            val curAz = if (s.polarMode == PolarMode.Null) s.nullAzDeg else s.steerAzDeg
            azLabel.text = "${if (s.polarMode == PolarMode.Null) "Null" else "Beam"} AZ: ${"%.0f".format(curAz)}°"
            elLabel.text = "Elevation EL: ${"%.0f".format(s.steerElDeg)}°"
            calBtn.text = if (s.hasStaticCal) "CAL ✓" else "CAL"
            modeBtns.forEach { (m, btn) -> styleChip(btn, s.mode == m, Color.rgb(2, 132, 199)) }
        }

        // Nodes tab updates
        if (activeTab == 1) {
            rateBtns.forEach { (r, btn) -> styleChip(btn, s.rateHz == r, Color.rgb(2, 132, 199)) }
            agcLabel.text = "SI4732 RF Attenuation: ${s.agcLevel}/10 (raise if CLIP)"
            if (remoteSwitch.isChecked != remoteServer.isRunning) remoteSwitch.isChecked = remoteServer.isRunning
            val endpoints = remoteServer.getEndpoints()
            remoteUrlLabel.text = when {
                !remoteServer.isRunning -> "Remote Control Head: OFF"
                endpoints.isEmpty() -> "Listening on :${remoteServer.port} (waiting for Wi-Fi / hotspot / Tailscale)"
                else -> buildString {
                    endpoints.forEachIndexed { idx, ep ->
                        if (idx > 0) append("\n")
                        append("[${ep.tag} · ${ep.scope}] ${ep.url}")
                    }
                    if (endpoints.none { it.tag == "Tailscale" }) {
                        append("\n(No Tailscale VPN detected — LAN/hotspot only)")
                    }
                }
            }
            renderNodeCards(s)
        }

        // Beacon & 3D tab updates
        if (activeTab == 2) {
            val huntExtra = if (s.huntStatus.isNotEmpty()) "\n${s.huntStatus}" else ""
            val mbpsStr = if (s.beaconEnabled) " · ${"%.1f".format(s.beaconTxMbps)} MB/s" else ""
            hackrfStatus.text = "${s.beaconStatus}$mbpsStr\nCal: trim ${"%+d".format(s.beaconTrimHz)} Hz (${"%+.1f".format(s.beaconPpm)} ppm) · Δf ${"%+.1f".format(s.calDfHz0)} Hz$huntExtra"
            hackrfVgaLabel.text = "HackRF TX VGA Gain: ${s.beaconVgaDb} dB"
            val targetMhz = (s.freqHz.toLong() + s.centerHz.toLong() + s.refOffsetHz.toLong() + s.beaconTrimHz) / 1e6
            refOffsetLabel.text = "Ref Offset: ${"%+.0f".format(s.refOffsetHz)} Hz (±${s.rateHz / 2} Hz BW · TX ${"%.6f".format(targetMhz)} MHz)"
            layoutBtns.forEach { (lay, btn) -> styleChip(btn, s.layout == lay, Color.rgb(2, 132, 199)) }
            spacingLabel.text = "Nominal Diameter / Spacing: ${"%.1f".format(s.spacingM)} m"
            zOverrideContainer.visibility = if (s.mode3d) View.VISIBLE else View.GONE
            if (s.mode3d && zOverrideContainer.childCount != s.nodes.size) {
                rebuildZOverrideRows(s.nodes.size)
            }
            arrayMapView.update(s)
        }
    }

    private fun healthColor(h: LinkHealth): Int = when (h) {
        LinkHealth.ONLINE -> Color.rgb(16, 185, 129)     // Emerald green
        LinkHealth.RECOVERING -> Color.rgb(245, 158, 11) // Amber
        LinkHealth.OFFLINE -> Color.rgb(239, 68, 68)     // Red
        LinkHealth.STANDBY -> Color.rgb(100, 116, 139)   // Slate gray
    }

    private fun renderLinkStrip(s: ArraySnapshot) {
        val sb = StringBuilder()
        sb.append(s.isLive).append('|').append(s.beaconHealth.ordinal).append('|').append(s.beaconHunting)
            .append('|').append(remoteServer.isRunning).append('|').append(s.remoteUrls.size)
        if (s.isLive) {
            for (n in s.nodes) sb.append('|').append(n.health.ordinal).append(n.clipped).append(n.radioId)
        } else {
            sb.append("|sim").append(s.nodes.size)
        }
        val sig = sb.toString()
        if (sig == lastLinkStripSig) return
        lastLinkStripSig = sig

        linkStrip.removeAllViews()

        fun addDotPill(text: String, dotCol: Int, borderCol: Int, onClick: () -> Unit) {
            val pill = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(7), dp(3), dp(8), dp(3))
                background = GradientDrawable().apply {
                    setColor(Color.rgb(17, 24, 39))
                    setStroke(2, borderCol)
                    cornerRadius = dp(10).toFloat()
                }
                layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                    setMargins(0, 0, dp(6), 0)
                }
                setOnClickListener { onClick() }
            }
            val dot = View(this).apply {
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(dotCol)
                }
                layoutParams = LinearLayout.LayoutParams(dp(8), dp(8)).apply { setMargins(0, 0, dp(5), 0) }
            }
            val lbl = TextView(this).apply {
                this.text = text
                textSize = 10.5f
                typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
                setTextColor(Color.rgb(226, 232, 240))
            }
            pill.addView(dot)
            pill.addView(lbl)
            linkStrip.addView(pill)
        }

        if (s.isLive) {
            s.nodes.forEachIndexed { idx, n ->
                val col = healthColor(n.health)
                val border = if (n.clipped) Color.rgb(239, 68, 68) else col
                val suffix = if (n.clipped) "!" else ""
                val idTag = if (n.radioId.isNotEmpty()) " ${n.radioId}" else ""
                addDotPill("R${idx + 1}$idTag$suffix", col, border) { selectTab(1) }
            }
        } else {
            addDotPill("SIM×${s.nodes.size}", Color.rgb(100, 116, 139), Color.rgb(51, 65, 85)) { selectTab(1) }
        }

        val bCol = if (s.beaconHunting) Color.rgb(56, 189, 248) else healthColor(s.beaconHealth)
        val bTxt = when {
            s.beaconHunting -> "HRF HUNT"
            s.beaconHealth == LinkHealth.ONLINE -> "HRF TX"
            s.beaconHealth == LinkHealth.RECOVERING -> "HRF WAIT"
            s.beaconHealth == LinkHealth.OFFLINE -> "HRF ERR"
            else -> "HRF OFF"
        }
        addDotPill(bTxt, bCol, bCol) { selectTab(2) }

        val webCol = when {
            !remoteServer.isRunning -> Color.rgb(100, 116, 139)
            s.remoteUrls.isNotEmpty() -> Color.rgb(56, 189, 248)
            else -> Color.rgb(245, 158, 11)
        }
        addDotPill(if (remoteServer.isRunning) "WEB :${remoteServer.port}" else "WEB OFF", webCol, webCol) {
            selectTab(1)
        }
    }

    private fun renderNodeCards(s: ArraySnapshot) {
        liveNodesList.removeAllViews()
        s.nodes.forEachIndexed { idx, n ->
            val card = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(dp(10), dp(8), dp(10), dp(8))
                background = GradientDrawable().apply {
                    setColor(Color.rgb(12, 19, 34))
                    setStroke(2, Color.rgb(30, 41, 59))
                    cornerRadius = dp(6).toFloat()
                }
                layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(4), 0, dp(4)) }
            }
            val top = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
            val rssiStr = n.rssiDbm?.let { " ${it}dBm" } ?: ""
            val clipStr = if (n.clipCount > 0) " CLIP(${n.clipCount})" else ""
            val agcStr = if (n.agcFixed) " FIX" else " AGC!"
            val idPrefix = if (n.radioId.isNotEmpty()) "${n.radioId} " else ""
            top.addView(TextView(this).apply {
                text = "R${idx + 1} $idPrefix(${n.label})$rssiStr  PNT:${n.pntLabel()}$agcStr$clipStr"
                textSize = 12f
                typeface = Typeface.MONOSPACE
                setTextColor(if (n.clipped) Color.rgb(248, 113, 113) else Color.rgb(226, 232, 240))
                layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
            })
            if (idx > 0) {
                top.addView(CheckBox(this).apply {
                    text = "AUX"
                    isChecked = n.noiseSense
                    setTextColor(Color.rgb(245, 158, 11))
                    textSize = 11f
                    setOnClickListener { engine.toggleNoiseSense(idx) }
                })
            }
            card.addView(top)
            val fwStr = if (n.fwBuild.isNotEmpty()) {
                val mismatch = s.expectedFwBuild.isNotEmpty() && n.fwBuild != s.expectedFwBuild
                "  fw:${n.fwBuild}${if (mismatch) "!" else ""}"
            } else ""
            card.addView(TextView(this).apply {
                text = "pkts:${n.packets}  drp:${n.drops}  rms:${"%.2f".format(n.rms)}  batt:${n.battPct}%$fwStr  [${n.status}]"
                textSize = 11f
                typeface = Typeface.MONOSPACE
                val mismatch = n.fwBuild.isNotEmpty() && s.expectedFwBuild.isNotEmpty() && n.fwBuild != s.expectedFwBuild
                setTextColor(if (mismatch) Color.rgb(250, 204, 21) else Color.rgb(148, 163, 184))
            })
            liveNodesList.addView(card)
        }
    }

    private fun rebuildZOverrideRows(n: Int) {
        zOverrideContainer.removeAllViews()
        zOverrideContainer.addView(makeLabel("Per-Node Manual Z Height Overrides (m, e.g. 0 or 18.3 for 60' roof):"))
        for (i in 0 until n) {
            val row = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
            row.addView(makeLabel("R${i + 1} Z(m): "))
            val ed = EditText(this).apply {
                hint = "GPS"
                setHintTextColor(Color.rgb(100, 116, 139))
                inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL or InputType.TYPE_NUMBER_FLAG_SIGNED
                setTextColor(Color.WHITE)
                setBackgroundColor(Color.rgb(17, 24, 39))
                setPadding(dp(8), dp(4), dp(8), dp(4))
                layoutParams = LinearLayout.LayoutParams(dp(90), WRAP_CONTENT)
            }
            row.addView(ed)
            row.addView(makePillButton("SET", Color.rgb(16, 185, 129)) {
                val v = ed.text.toString().trim().toDoubleOrNull()
                engine.setNodeZOverride(i, v)
            })
            zOverrideContainer.addView(row)
        }
    }

    private fun buildFlashTab(): ScrollView {
        val scroll = ScrollView(this)
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(8), dp(12), dp(24))
        }

        col.addView(makeSectionTitle("RT-950 PRO USB-OTG FIRMWARE FLASHER"))
        col.addView(makeLabel("Connect the RT-950 Pro programming cable via USB-C OTG (CH340, CP210x, FTDI, PL2303, or CDC-ACM). Calibration (0xF000) & MCU option bytes are never written."))

        // USB Cable Card
        col.addView(makeSectionTitle("1. USB PROGRAMMING CABLE"))
        flashUsbStatus = TextView(this).apply {
            text = "Scanning USB-OTG..."
            textSize = 12f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.rgb(245, 158, 11))
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = GradientDrawable().apply {
                setColor(Color.rgb(15, 23, 42))
                setStroke(2, Color.rgb(30, 41, 59))
                cornerRadius = dp(6).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(2), 0, dp(6)) }
        }
        col.addView(flashUsbStatus)

        val usbBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        usbBtnRow.addView(makePillButton("REFRESH USB", Color.rgb(30, 64, 175)) { refreshFlashUsbStatus() })
        flashGrantBtn = makePillButton("GRANT USB PERMISSION", Color.rgb(217, 119, 6)) {
            val dev = detectedSerials.firstOrNull()?.device
            if (dev != null) {
                UsbSerialPort.requestPermission(this, dev)
                appendFlashLog("Requested Android USB permission for ${dev.deviceName}")
            } else {
                appendFlashLog("No USB serial cable detected. Plug in OTG cable first.")
            }
        }
        usbBtnRow.addView(flashGrantBtn)
        col.addView(usbBtnRow)

        // Firmware Package Card
        col.addView(makeSectionTitle("2. FIRMWARE PACKAGE (.FFW)"))
        flashPkgStatus = TextView(this).apply {
            text = "Loading bundled firmware..."
            textSize = 11.5f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.rgb(226, 232, 240))
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = GradientDrawable().apply {
                setColor(Color.rgb(15, 23, 42))
                setStroke(2, Color.rgb(30, 41, 59))
                cornerRadius = dp(6).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(2), 0, dp(6)) }
        }
        col.addView(flashPkgStatus)

        val pkgBtnRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        pkgBtnRow.addView(makePillButton("USE BUNDLED", Color.rgb(14, 116, 144)) {
            File(filesDir, "firmware/uploaded.ffw").delete()
            loadBundledFfw()
        })
        pkgBtnRow.addView(makePillButton("PICK .FFW FILE", Color.rgb(51, 65, 85)) {
            pickFfwLauncher.launch(arrayOf("*/*"))
        })
        col.addView(pkgBtnRow)
        col.addView(makeLabel("Tip: you can also push a new .ffw from your laptop over Wi-Fi/tether: curl --data-binary @ferrite-tx.ffw http://<phone>:8765/api/firmware"))

        // Safety + Controls
        col.addView(makeSectionTitle("3. FLASH RADIO"))
        flashBackupCheck = CheckBox(this).apply {
            text = "I have a whole-chip SPI backup (.fbin) saved for this radio"
            setTextColor(Color.rgb(250, 204, 21))
            textSize = 12f
            setOnCheckedChangeListener { _, checked ->
                getSharedPreferences("hiram_phased", Context.MODE_PRIVATE).edit()
                    .putBoolean("flash_backup_ack", checked)
                    .apply()
                updateFlashButtons()
            }
        }
        col.addView(flashBackupCheck)

        val pinRow = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        pinRow.addView(makeLabel("Radio PIN (if locked): "))
        flashPinEdit = EditText(this).apply {
            hint = "none"
            setHintTextColor(Color.rgb(100, 116, 139))
            inputType = InputType.TYPE_CLASS_NUMBER
            setTextColor(Color.WHITE)
            setBackgroundColor(Color.rgb(17, 24, 39))
            setPadding(dp(8), dp(4), dp(8), dp(4))
            layoutParams = LinearLayout.LayoutParams(dp(100), WRAP_CONTENT)
        }
        pinRow.addView(flashPinEdit)
        col.addView(pinRow)

        val actRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, dp(6), 0, dp(6))
        }
        flashFullBtn = makePillButton("FLASH FULL (.FFW)", Color.rgb(5, 150, 105)) { startFlash(partsOnly = false) }
        flashPartsBtn = makePillButton("SPI PARTS ONLY", Color.rgb(2, 132, 199)) { startFlash(partsOnly = true) }
        flashCancelBtn = makePillButton("CANCEL", Color.rgb(185, 28, 28)) {
            flashCancelled.set(true)
            appendFlashLog("Cancel requested...")
        }.apply { isEnabled = false; alpha = 0.45f }
        actRow.addView(flashFullBtn)
        actRow.addView(flashPartsBtn)
        actRow.addView(flashCancelBtn)
        col.addView(actRow)

        flashStageLabel = TextView(this).apply {
            text = "Idle — ready to flash"
            textSize = 12f
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
            setTextColor(Color.rgb(148, 163, 184))
            setPadding(0, dp(4), 0, dp(4))
        }
        col.addView(flashStageLabel)

        flashProgressBar = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            progress = 0
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, dp(16)).apply { setMargins(0, 0, 0, dp(8)) }
        }
        col.addView(flashProgressBar)

        col.addView(makeSectionTitle("FLASH LOG"))
        flashLogView = TextView(this).apply {
            text = "(no flash activity yet)"
            textSize = 10.5f
            typeface = Typeface.MONOSPACE
            setTextColor(Color.rgb(148, 163, 184))
            setPadding(dp(8), dp(8), dp(8), dp(8))
            background = GradientDrawable().apply {
                setColor(Color.rgb(9, 14, 26))
                setStroke(2, Color.rgb(30, 41, 59))
                cornerRadius = dp(6).toFloat()
            }
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
        }
        col.addView(flashLogView)

        scroll.addView(col)
        return scroll
    }

    private fun initFlasherState(prefs: android.content.SharedPreferences) {
        flashBackupCheck.isChecked = prefs.getBoolean("flash_backup_ack", false)
        refreshFlashUsbStatus()
        // Prefer an uploaded/picked .ffw ONLY if it is newer than the installed APK;
        // installing a new APK automatically supersedes any older cached upload.
        val uploaded = File(filesDir, "firmware/uploaded.ffw")
        val apkUpdatedAt = try {
            packageManager.getPackageInfo(packageName, 0).lastUpdateTime
        } catch (_: Exception) {
            0L
        }
        if (uploaded.isFile && uploaded.lastModified() >= apkUpdatedAt) {
            Thread {
                try {
                    val pkg = FfwPackage.parseAndValidate(uploaded.readBytes(), "uploaded.ffw")
                    runOnUiThread {
                        loadedFfw = pkg
                        updateFlashPkgUi()
                        appendFlashLog("Loaded saved .ffw: ${pkg.summaryLine}")
                    }
                    return@Thread
                } catch (_: Exception) {}
                runOnUiThread { loadBundledFfw() }
            }.start()
        } else {
            if (uploaded.isFile) uploaded.delete()
            loadBundledFfw()
        }
    }

    private fun loadBundledFfw() {
        Thread {
            try {
                val raw = assets.open("firmware/ferrite-tx.ffw").use { it.readBytes() }
                val pkg = FfwPackage.parseAndValidate(raw, "bundled ferrite-tx.ffw")
                runOnUiThread {
                    loadedFfw = pkg
                    updateFlashPkgUi()
                    appendFlashLog("Loaded bundled .ffw: ${pkg.summaryLine}")
                }
            } catch (e: Exception) {
                runOnUiThread {
                    loadedFfw = null
                    flashPkgStatus.text = "No bundled .ffw found (${e.message}). Use PICK .FFW FILE or upload via HTTP."
                    flashPkgStatus.setTextColor(Color.rgb(245, 158, 11))
                    updateFlashButtons()
                }
            }
        }.start()
    }

    private fun loadFfwFromUri(uri: android.net.Uri) {
        appendFlashLog("Reading .ffw from $uri...")
        Thread {
            try {
                val raw = contentResolver.openInputStream(uri)?.use { it.readBytes() }
                    ?: throw IllegalStateException("Cannot open selected file")
                val name = uri.lastPathSegment?.substringAfterLast('/') ?: "picked.ffw"
                val pkg = FfwPackage.parseAndValidate(raw, name)
                val dir = File(filesDir, "firmware").apply { mkdirs() }
                File(dir, "uploaded.ffw").writeBytes(raw)
                runOnUiThread {
                    loadedFfw = pkg
                    updateFlashPkgUi()
                    appendFlashLog("Verified & loaded: ${pkg.summaryLine}")
                }
            } catch (e: Exception) {
                runOnUiThread {
                    appendFlashLog("REFUSED .ffw: ${e.message}")
                    flashPkgStatus.text = "INVALID .FFW:\n${e.message}"
                    flashPkgStatus.setTextColor(Color.rgb(248, 113, 113))
                }
            }
        }.start()
    }

    private fun refreshFlashUsbStatus() {
        detectedSerials = UsbSerialPort.findDevices(this)
        val first = detectedSerials.firstOrNull()
        if (first == null) {
            flashUsbStatus.text = "No USB-serial programming cable detected.\nPlug RT-950 Pro cable into USB-C OTG."
            flashUsbStatus.setTextColor(Color.rgb(245, 158, 11))
            flashGrantBtn.isEnabled = false
            flashGrantBtn.alpha = 0.45f
        } else if (!first.hasPermission) {
            flashUsbStatus.text = "FOUND: ${first.label}\nUSB permission required — tap GRANT USB PERMISSION."
            flashUsbStatus.setTextColor(Color.rgb(250, 204, 21))
            flashGrantBtn.isEnabled = true
            flashGrantBtn.alpha = 1f
        } else {
            val extra = if (detectedSerials.size > 1) "\n(+${detectedSerials.size - 1} other USB serial device)" else ""
            flashUsbStatus.text = "READY: ${first.label}\nUSB permission granted (115200 8N1)$extra"
            flashUsbStatus.setTextColor(Color.rgb(52, 211, 153))
            flashGrantBtn.isEnabled = false
            flashGrantBtn.alpha = 0.45f
        }
        updateFlashButtons()
    }

    private fun updateFlashPkgUi() {
        val pkg = loadedFfw
        engine.expectedFwBuild = pkg?.build.orEmpty()
        if (pkg == null) {
            flashPkgStatus.text = "No .ffw package loaded."
            flashPkgStatus.setTextColor(Color.rgb(245, 158, 11))
        } else {
            val partsTxt = pkg.spiParts.joinToString("\n") {
                "  • ${it.name} (${it.data.size} B @ 0x%06X)".format(Locale.US, it.addr)
            }
            flashPkgStatus.text = buildString {
                append("VERIFIED [${pkg.sourceLabel}]\n")
                append(pkg.summaryLine)
                if (partsTxt.isNotEmpty()) {
                    append("\nSPI parts (UPD-24 checked):\n")
                    append(partsTxt)
                }
            }
            flashPkgStatus.setTextColor(Color.rgb(52, 211, 153))
        }
        updateFlashButtons()
    }

    private fun updateFlashButtons() {
        val busy = flashRunning.get()
        val usbReady = detectedSerials.firstOrNull()?.hasPermission == true
        val pkgReady = loadedFfw != null
        val acked = flashBackupCheck.isChecked
        val canFull = !busy && usbReady && pkgReady && acked
        val canParts = !busy && usbReady && pkgReady && (loadedFfw?.spiParts?.isNotEmpty() == true)
        flashFullBtn.isEnabled = canFull
        flashFullBtn.alpha = if (canFull) 1f else 0.45f
        flashPartsBtn.isEnabled = canParts
        flashPartsBtn.alpha = if (canParts) 1f else 0.45f
        flashCancelBtn.isEnabled = busy
        flashCancelBtn.alpha = if (busy) 1f else 0.45f
    }

    private fun appendFlashLog(line: String) {
        android.util.Log.i("RadioFlasher", line)
        val ts = SimpleDateFormat("HH:mm:ss", Locale.US).format(Date())
        synchronized(flashLogLines) {
            flashLogLines.addLast("[$ts] $line")
            while (flashLogLines.size > 80) flashLogLines.removeFirst()
        }
        val text = synchronized(flashLogLines) { flashLogLines.joinToString("\n") }
        runOnUiThread { flashLogView.text = text }
    }

    private fun startFlash(partsOnly: Boolean) {
        val pkg = loadedFfw ?: return
        val dev = detectedSerials.firstOrNull() ?: return
        if (!dev.hasPermission) {
            UsbSerialPort.requestPermission(this, dev.device)
            appendFlashLog("Please grant USB permission first, then tap Flash again.")
            return
        }
        if (!flashRunning.compareAndSet(false, true)) return
        flashCancelled.set(false)
        val pin = flashPinEdit.text.toString().trim().takeIf { it.isNotEmpty() }
        runOnUiThread {
            flashProgressBar.progress = 0
            flashStageLabel.text = if (partsOnly) "Starting SPI parts write..." else "Starting full flash..."
            flashStageLabel.setTextColor(Color.rgb(56, 189, 248))
            updateFlashButtons()
        }
        appendFlashLog("=== Starting ${if (partsOnly) "SPI PARTS ONLY" else "FULL FLASH"} on ${dev.label} ===")
        Thread {
            var ok = false
            try {
                UsbSerialPort.open(applicationContext, dev.device, 115_200).use { port ->
                    val flasher = RadioFlasher()
                    flasher.flash(
                        port = port,
                        pkg = pkg,
                        partsOnly = partsOnly,
                        pin = pin,
                        cancelled = flashCancelled,
                        onLog = { msg -> appendFlashLog(msg) },
                        onProgress = { p ->
                            runOnUiThread {
                                flashProgressBar.progress = p.percent.coerceIn(0, 100)
                                flashStageLabel.text = "${p.stage}: ${p.detail}"
                                if (p.success == true) {
                                    flashStageLabel.setTextColor(Color.rgb(52, 211, 153))
                                }
                            }
                        },
                    )
                }
                ok = true
                engine.recordEvent("Flashed RT-950 Pro (${pkg.build}${if (partsOnly) " parts-only" else ""})")
            } catch (e: Exception) {
                val msg = e.message ?: e.javaClass.simpleName
                appendFlashLog("ERROR: $msg")
                runOnUiThread {
                    flashStageLabel.text = "FAILED: $msg"
                    flashStageLabel.setTextColor(Color.rgb(248, 113, 113))
                }
            } finally {
                flashRunning.set(false)
                runOnUiThread {
                    if (ok) {
                        flashProgressBar.progress = 100
                    }
                    refreshFlashUsbStatus()
                    updateFlashButtons()
                }
            }
        }.start()
    }

    private fun makeSectionTitle(text: String) = TextView(this).apply {
        this.text = text
        setTextColor(Color.rgb(56, 189, 248))
        textSize = 12f
        typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
        setPadding(0, dp(10), 0, dp(4))
    }

    private fun makeLabel(text: String) = TextView(this).apply {
        this.text = text
        setTextColor(Color.rgb(203, 213, 225))
        textSize = 12f
        typeface = Typeface.MONOSPACE
        setPadding(0, dp(4), 0, dp(2))
    }

    private fun makePillButton(label: String, bgColor: Int, onClick: () -> Unit): Button {
        return Button(this).apply {
            text = label
            textSize = 11f
            setTextColor(Color.WHITE)
            typeface = Typeface.MONOSPACE
            setPadding(dp(10), dp(4), dp(10), dp(4))
            minHeight = dp(34)
            minimumHeight = dp(34)
            minWidth = 0
            minimumWidth = 0
            layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, dp(36)).apply { setMargins(dp(3), dp(2), dp(3), dp(2)) }
            background = GradientDrawable().apply { setColor(bgColor); cornerRadius = dp(6).toFloat() }
            setOnClickListener { onClick() }
        }
    }

    private fun styleChip(b: Button, active: Boolean, activeColor: Int) {
        b.setTextColor(if (active) Color.WHITE else Color.rgb(148, 163, 184))
        b.background = GradientDrawable().apply {
            setColor(if (active) activeColor else Color.rgb(24, 34, 52))
            cornerRadius = dp(6).toFloat()
        }
    }

    private fun simpleSeek(onChange: (Int) -> Unit) = object : SeekBar.OnSeekBarChangeListener {
        override fun onProgressChanged(sb: SeekBar?, progress: Int, fromUser: Boolean) {
            if (fromUser) onChange(progress)
        }
        override fun onStartTrackingTouch(sb: SeekBar?) {}
        override fun onStopTrackingTouch(sb: SeekBar?) {}
    }

    private fun dp(v: Int): Int = (v * resources.displayMetrics.density).toInt()
}
