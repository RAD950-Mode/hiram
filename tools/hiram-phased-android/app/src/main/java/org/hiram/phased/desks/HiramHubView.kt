package org.hiram.phased.desks

import android.content.Context
import android.graphics.Color
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.*
import org.hiram.phased.desks.UiKit.BORDER
import org.hiram.phased.desks.UiKit.BG_CARD
import org.hiram.phased.desks.UiKit.CYAN
import org.hiram.phased.desks.UiKit.EMERALD
import org.hiram.phased.desks.UiKit.MONO
import org.hiram.phased.desks.UiKit.MONO_BOLD
import org.hiram.phased.desks.UiKit.RED
import org.hiram.phased.desks.UiKit.SLATE
import org.hiram.phased.desks.UiKit.TEXT_DIM
import org.hiram.phased.desks.UiKit.TEXT_PRIMARY
import org.hiram.phased.desks.UiKit.dp
import org.hiram.phased.desks.UiKit.makeBadge
import org.hiram.phased.desks.UiKit.makeButton
import org.hiram.phased.desks.UiKit.makeCard
import org.hiram.phased.desks.UiKit.makeInput
import org.hiram.phased.desks.UiKit.makeRow
import org.hiram.phased.desks.UiKit.roundedBg
import org.hiram.phased.flash.DetectedSerialDevice
import org.hiram.phased.flash.UsbSerialPort
import org.hiram.phased.radio.*
import org.json.JSONObject

/**
 * Hiram Hub Home Screen:
 * 1. Unified Radio Connection Card (USB-OTG Direct | Internet Remote URL+PIN | Offline Demo)
 * 2. 2-Column Hiram Mode Hub Menu launching each specialized native operating desk,
 *    plus the Coherent Phased RX Array suite and USB-OTG Firmware Flasher.
 */
class HiramHubView(
    private val ctx: Context,
    private val session: HiramSessionController,
    private val onOpenMode: (HiramMode) -> Unit,
) {
    val root: ScrollView = ScrollView(ctx)
    private val connBadge = makeBadge(ctx, "OFFLINE")
    private val connSummary = TextView(ctx).apply {
        setTextColor(TEXT_DIM)
        textSize = 11.5f
        typeface = MONO
    }
    private val usbPanel: LinearLayout
    private val remotePanel: LinearLayout
    private val usbDevicesContainer: LinearLayout
    private val urlInput: EditText
    private val pinInput: EditText
    private val disconnectBtn: Button
    private val syncUtcBtn: Button
    private val tabBtns = ArrayList<Button>()
    private var connTab = 0 // 0 = USB, 1 = Internet

    init {
        val body = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(ctx, 10), dp(ctx, 8), dp(ctx, 10), dp(ctx, 20))
        }

        // 1. Unified Connection Card
        val connCard = makeCard(ctx, "Radio Connection (USB-OTG or Internet)", connBadge)
        connSummary.text = "Plug in an RT-950 Pro via USB-OTG cable, or connect over hiramfirmware.org/remote/<uuid>."
        connCard.addView(connSummary)

        val tabRow = makeRow(ctx, 7)
        listOf("USB-OTG Direct", "Internet URL / PIN").forEachIndexed { idx, lbl ->
            val b = makeButton(ctx, lbl, SLATE, Color.WHITE, 1f) { selectConnTab(idx) }
            tabBtns.add(b)
            tabRow.addView(b)
        }
        connCard.addView(tabRow)

        // USB-OTG Panel
        usbPanel = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(ctx, 8), 0, 0)
        }
        usbDevicesContainer = LinearLayout(ctx).apply { orientation = LinearLayout.VERTICAL }
        usbPanel.addView(usbDevicesContainer)
        val usbActRow = makeRow(ctx, 4)
        usbActRow.addView(makeButton(ctx, "Scan USB", Color.rgb(30, 41, 59), Color.WHITE, 1f) { refreshUsbList() })
        usbActRow.addView(makeButton(ctx, "Offline Demo", Color.rgb(67, 56, 202), Color.WHITE, 1f) { session.startDemoMode() })
        usbPanel.addView(usbActRow)
        connCard.addView(usbPanel)

        // Internet Remote URL / PIN Panel
        remotePanel = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(ctx, 8), 0, 0)
            visibility = View.GONE
        }
        urlInput = makeInput(ctx, "https://hiramfirmware.org/remote/<uuid>", session.savedRemoteUrl, 0f).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, 0, 0, dp(ctx, 6)) }
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
        }
        val pinRow = makeRow(ctx, 0)
        pinInput = makeInput(ctx, "6-digit PIN", session.savedRemotePin, 1f).apply {
            inputType = InputType.TYPE_CLASS_NUMBER
        }
        val connectNetBtn = makeButton(ctx, "Connect Remote", Color.rgb(14, 116, 144), Color.WHITE) {
            session.connectRemote(urlInput.text.toString(), pinInput.text.toString())
        }
        pinRow.addView(pinInput)
        pinRow.addView(connectNetBtn)
        remotePanel.addView(urlInput)
        remotePanel.addView(pinRow)
        remotePanel.addView(TextView(ctx).apply {
            text = "Run `python3 tools/hiram_remote.py --port auto --audio` on your shack host to generate a private URL & 6-digit PIN."
            setTextColor(TEXT_DIM)
            textSize = 10.5f
            typeface = MONO
            setPadding(0, dp(ctx, 5), 0, 0)
        })
        connCard.addView(remotePanel)

        // Active link quick actions
        val activeRow = makeRow(ctx, 7)
        syncUtcBtn = makeButton(ctx, "Sync UTC Clock", Color.rgb(20, 83, 45), Color.WHITE, 1f) {
            session.sendCommand(JSONObject().put("cmd", "clock_sync").put("action", "usb_now"))
        }
        disconnectBtn = makeButton(ctx, "Disconnect", RED, Color.WHITE, 1f) {
            session.disconnect()
        }
        activeRow.addView(syncUtcBtn)
        activeRow.addView(disconnectBtn)
        connCard.addView(activeRow)
        body.addView(connCard)

        // 2. Hiram Mode Hub Grid (2 columns)
        body.addView(TextView(ctx).apply {
            text = "HIRAM MODE HUB — TAP ANY MODE TO OPERATE"
            setTextColor(CYAN)
            textSize = 11.5f
            typeface = MONO_BOLD
            setPadding(dp(ctx, 4), dp(ctx, 4), dp(ctx, 4), dp(ctx, 6))
        })

        val modes = listOf(
            HiramMode.SSB, HiramMode.CW,
            HiramMode.FT8, HiramMode.JS8CALL,
            HiramMode.WSPR, HiramMode.SCATTER,
            HiramMode.DIGI, HiramMode.IONO,
            HiramMode.SAT, HiramMode.RFI,
            HiramMode.PHASED, HiramMode.FLASH,
        )
        for (i in modes.indices step 2) {
            val row = LinearLayout(ctx).apply {
                orientation = LinearLayout.HORIZONTAL
                layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
                    setMargins(0, 0, 0, dp(ctx, 7))
                }
            }
            row.addView(makeModeCard(modes[i]))
            if (i + 1 < modes.size) {
                row.addView(makeModeCard(modes[i + 1]))
            }
            body.addView(row)
        }

        root.addView(body)
        selectConnTab(if (session.savedRemoteUrl.isNotEmpty()) 1 else 0)
        refreshUsbList()
    }

    private fun makeModeCard(mode: HiramMode): View {
        val accent = mode.accentHex.toInt()
        val card = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            background = roundedBg(BG_CARD, Color.argb(120, Color.red(accent), Color.green(accent), Color.blue(accent)), dp(ctx, 10).toFloat(), dp(ctx, 1))
            setPadding(dp(ctx, 11), dp(ctx, 10), dp(ctx, 11), dp(ctx, 10))
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply {
                setMargins(dp(ctx, 3), 0, dp(ctx, 3), 0)
            }
            isClickable = true
            isFocusable = true
            setOnClickListener { onOpenMode(mode) }
        }
        val top = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        top.addView(TextView(ctx).apply {
            text = mode.title
            setTextColor(accent)
            textSize = 13.5f
            typeface = MONO_BOLD
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
        })
        val tagTxt = when (mode) {
            HiramMode.PHASED -> "ARRAY"
            HiramMode.FLASH -> "OTG"
            else -> mode.hubKey ?: ""
        }
        if (tagTxt.isNotEmpty()) {
            top.addView(makeBadge(ctx, tagTxt, Color.rgb(20, 30, 48), accent))
        }
        card.addView(top)
        card.addView(TextView(ctx).apply {
            text = mode.subtitle
            setTextColor(TEXT_DIM)
            textSize = 10.5f
            typeface = MONO
            setPadding(0, dp(ctx, 4), 0, 0)
        })
        return card
    }

    private fun selectConnTab(idx: Int) {
        connTab = idx
        usbPanel.visibility = if (idx == 0) View.VISIBLE else View.GONE
        remotePanel.visibility = if (idx == 1) View.VISIBLE else View.GONE
        tabBtns.forEachIndexed { i, b ->
            b.background = roundedBg(if (i == idx) Color.rgb(14, 116, 144) else Color.rgb(24, 34, 50), 0, dp(ctx, 7).toFloat())
            b.setTextColor(if (i == idx) Color.WHITE else TEXT_DIM)
        }
    }

    fun prefillRemoteUrl(url: String) {
        urlInput.setText(url)
        selectConnTab(1)
    }

    fun refreshUsbList() {
        usbDevicesContainer.removeAllViews()
        val devs: List<DetectedSerialDevice> = try {
            UsbSerialPort.findDevices(ctx)
        } catch (_: Exception) {
            emptyList()
        }
        if (devs.isEmpty()) {
            usbDevicesContainer.addView(TextView(ctx).apply {
                text = "No USB-OTG radio cable detected. Connect RT-950 Pro via USB-OTG adapter or switch to Internet URL/PIN."
                setTextColor(TEXT_DIM)
                textSize = 11f
                typeface = MONO
                setPadding(0, dp(ctx, 2), 0, dp(ctx, 4))
            })
            return
        }
        for (d in devs) {
            val row = makeRow(ctx, 3)
            row.addView(TextView(ctx).apply {
                text = d.label
                setTextColor(TEXT_PRIMARY)
                textSize = 11f
                typeface = MONO
                layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
            })
            if (!d.hasPermission) {
                row.addView(makeButton(ctx, "Grant USB", Color.rgb(180, 83, 9)) {
                    UsbSerialPort.requestPermission(ctx, d.device)
                })
            } else {
                row.addView(makeButton(ctx, "Connect", EMERALD) {
                    session.connectUsb(d.device)
                })
            }
            usbDevicesContainer.addView(row)
        }
    }

    fun render(st: HiramRadioState) {
        val connected = st.connected
        connBadge.text = if (connected) st.transport.label else "OFFLINE"
        connBadge.background = roundedBg(
            if (connected) Color.rgb(16, 95, 68) else Color.rgb(30, 41, 59),
            0,
            dp(ctx, 5).toFloat(),
        )
        connBadge.setTextColor(if (connected) Color.rgb(167, 243, 208) else TEXT_DIM)

        connSummary.text = if (connected) {
            val idStr = listOfNotNull(
                st.callsign.takeIf { it.isNotEmpty() },
                st.grid.takeIf { it.isNotEmpty() },
                st.band.takeIf { it.isNotEmpty() },
                if (st.freqHz > 0) HiramBands.formatFreqMhz(st.freqHz) else null,
            ).joinToString(" · ")
            "${st.transportDetail}\n$idStr"
        } else {
            st.transportDetail.ifEmpty { "Plug in RT-950 Pro via USB-OTG, enter Internet URL + PIN, or try Demo Mode." }
        }
        disconnectBtn.visibility = if (connected || st.transport != TransportKind.NONE) View.VISIBLE else View.GONE
        syncUtcBtn.visibility = if (connected) View.VISIBLE else View.GONE
    }
}
