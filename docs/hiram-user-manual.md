# Ferrite Hiram Edition — RT-950 Pro Field & Operator Manual

This manual covers all **Hiram** weak-signal, Polar SSB, satellite Doppler, ionospheric monitoring, and coherent phased-array capabilities built into Ferrite for the **Radtel RT-950 Pro** handheld transceiver.

> **Safety & Regulatory Reminder:** Never transmit on real PA power (`Low` / `Mid` / `High`) without an antenna or 50 Ω dummy load attached. Use `Flea 0V` (`--flea`) for indoor bench testing (`DAC2 = 0 V`, zero external PA drive). Always observe your amateur license privileges and band plans.

---

## 1. Quick-Reference Cheat Sheet

| Feature | How to Open on the Radio | Key Controls |
|---|---|---|
| **RAD950 / FT8 / JS8 / WSPR** | `MENU` `0` `3` `8` | `7` / `#`→*Cycle mode* (`10s`→`60s`→`FT8`→`JS8`→`WSPR`), `8` Self-Cal, `1` CQ / Beacon, `OK` Answer, `*` Setup, `#` Menu |
| **Live Mic Polar EER SSB (CESSB+)** | `MENU` `0` `3` `8` → `#` → **Aux Digital TX** (`Mode: Polar SSB`, `Msg: Live Mic USB/LSB`) | **Hold PTT** to talk (release to return to SSB RX); `◄`/`►` edit row, `▲`/`▼` move row, `2` Stop |
| **FT4 / BPSK31 / FM-Hell / RTTY / QRSS** | `MENU` `0` `3` `8` → `#` → **Aux Digital TX** | `◄`/`►` pick Mode, Band, Message, Power, WSPR drift; `OK` or `1` Transmit, `2` Stop |
| **Ionospheric Doppler / SID Monitor** | `MENU` `0` `3` `8` → `#` → **Iono Doppler** | `▲`/`▼` switch WWV/WWVH/CHU station, `1` Re-zero baseline, `SIDE1` Monitor audio |
| **Satellite Mode (Sub-Hz TX Doppler)** | `MENU` `0` `3` `6` | `▲`/`▼` pick pass, `OK` open pass, `0` Pointing view, `PTT` transmit (smooth ±40 Hz Doppler) |
| **Phased-Array Node (HF & 6m/2m/70cm BFO)** | `MENU` `0` `3` `11` *(or auto-opened by `hiram-phased`)* | `*` Mute/Unmute speaker, `SIDE1` Dim LCD, `BACK` Exit |

---

## 2. Usability Map: Standalone Radio vs. Companion App

| Capability | Standalone On-Radio UX | Companion App / CLI |
|---|---|---|
| **FT8, JS8Call, WSPR, RAD950** | **Full standalone** — dedicated panafall, activity list, band/mode switcher, auto-QSO, log, worked-grid map. | Optional USB/BLE logging. |
| **Auto `REG_40` Slope & Offset Self-Cal** | **1-button standalone** (`8` or `#` → *Self-Calibrate*); PA-off, zero relay clicks, zero RF. | Also readable via `aux_dig_tx.py --status`. |
| **Live Mic CESSB+ Polar SSB Voice** | **Full standalone with physical PTT** inside *Aux Digital TX* (7 preset calling freqs 17m–70cm; CESSB+ on by default). | `aux_dig_tx.py --mode polar-mic` adds arbitrary frequency, gain/gate, `--no-cessb`, and `DAC1` electrical loopback. |
| **FT4 / BPSK31 / FM-Hell / RTTY / QRSS** | **Full standalone TX** inside *Aux Digital TX* (preset messages using your callsign + grid). | `aux_dig_tx.py` supports arbitrary custom ASCII text and arbitrary frequencies. |
| **Ionospheric Doppler / SID Monitor** | **Full standalone** live strip-chart & F2 vertical velocity readout on WWV/WWVH/CHU. | `iono_doppler.py --on-radio` logs CSV history & plots on PC. |
| **Satellite Sub-Hz TX Doppler** | **Automatic & invisible** during any Satellite pass TX (`MENU 0 3 6`). | `sat_duplex.py` pairs 2 radios over USB for full-duplex linear transponder CW/SSB. |
| **Phased-Array RX / BFO / Coherent TX** | Radio acts as an **automatic smart RF node** (`MENU 0 3 11` shows lock, SNR, GPS 3D, drops). | Driven by `hiram-phased` desktop GUI (MVDR/MRC/DOA, HF Pre-Align, Round-Robin Auto-Cal, Coherent TX) or `coherent_tx_bench.py`. |

---

## 3. One-Time Setup & Self-Calibration

### 3.1 Callsign, Grid Square & Clock Sync
1. Open **`MENU` `0` `3` `8`** (RAD950), then press **`*`** (*Setup*).
2. Set your **Callsign** (e.g., `NQ6N`) and **4-character Maidenhead Grid** (e.g., `CM87`), and enable **GPS Grid / Clock** if outdoors.
3. All weak-signal modes (FT8, JS8Call, WSPR, RAD950) require UTC clock alignment within ~1 second:
   - **Outdoors:** Wait for the green GPS icon in the top status bar (automatic sub-100 ms PPS sync).
   - **Indoors (no GPS):** Press **`#` → Sync WWV/CHU** to lock time & crystal offset over the air from WWV/CHU.

![RAD950 Setup Screen](manual-images/rad950-setup.png)

### 3.2 Zero-RF Auto Self-Calibration (Carrier Offset + `REG_40` Slope)
Every RT-950 Pro's SI4732 watch crystal and BK4829 deviation slope differ slightly. Before transmitting FT8, JS8, or WSPR on an HF band (17m–10m):
1. From any weak-signal Operate screen, press **`8`** (or **`#` → Self-Calibrate**).
2. In ~1.5 seconds, the radio keys the BK4829 internally at **`DAC2 = 0 V`** (zero external RF, no band-relay click) and measures internal PCB leakage into the SI4732 at `m = 0` and `m = 200`.
3. It automatically calibrates both your **RX/TX frequency offset** (shown as `CAL -12Hz`) and your chip's exact **`REG_40` Hz/LSB slope** (e.g., `0.3584 Hz/LSB`), used across FT8, JS8, WSPR, FT4, BPSK31, and Polar SSB.

---

## 4. Weak-Signal Operating (`MENU 0 3 8`)

All four synced weak-signal modes share the same clean panafall interface. Switch between **`10s` → `60s` → `FT8` → `JS8` → `WSPR`** at any time via **`#` → Cycle mode**.

![Operate Menu showing Cycle mode, Self-Calibrate, WWV/CHU, Monitor, and Aux Digital TX](manual-images/hiram-operate-menu.png)

### 4.1 FT8 (HF 17m–10m & VHF/UHF 6m/2m/70cm)
- **HF (18.100, 21.074, 24.915, 28.074 MHz):** Uses the SI4732 SSB receiver + BK4829 sub-Hz CDCSS/`REG_40` 8-GFSK transmitter.
- **VHF/UHF (50.313, 144.174, 432.174 MHz):** Automatically activates the **Dual-BK4829 Internal BFO** (one BK4829 in AM mode + the second BK4829 as a zero-PA internal BFO) for linear weak-signal SSB/FT8 reception with no hardware mods.
- **Controls:**
  - `▲` / `▼`: Highlight a decoded station in the **FT8 ACTIVITY** list.
  - `OK`: Answer the highlighted station (automatically runs the full Report → R+Report → RR73 sequence).
  - `1`: Start calling **CQ** on a clear audio slot (auto-picked from the waterfall).
  - `9`: Send 13-character free text.
  - `◄` / `►`: Switch band.
  - `SIDE1` (PF1) or `#` → *Monitor audio*: Toggle live speaker audio.

![FT8 Operate Screen](manual-images/hiram-ft8-operate.png)

### 4.2 JS8Call Normal (Off-Grid HF Messaging)
- Uses authentic JS8Call Normal framing (`6.25 Hz` 8-GFSK, 15 s slots, LDPC(174, 91), Costas A/B/C, CRC-12) so you can communicate with unattended JS8Call stations and APRS/SMS gateways worldwide.
- **Controls:** Cycle into **`JS8`** via `#` → *Cycle mode*. Decoded frames appear under **JS8 ACTIVITY**; press **`1`** to call CQ/heartbeat, **`9`** to send free text (up to 36 chars chained across 1–3 frames), or **`OK`** to reply to a highlighted station.

![JS8Call Normal Operate Screen](manual-images/hiram-js8-operate.png)

### 4.3 WSPR-2 (100 mW–200 mW Global Propagation Beacon & RX)
- Transmits ultra-narrow `1.4648 Hz` 4-GFSK over 110.6 s (`-28 dB` decode threshold) while receiving and displaying global DX spots with callsign, grid, power (`dBm`), SNR, and new-grid badges.
- **Controls:**
  - `1`: Toggle automated **WSPR Beacon** ON/OFF.
  - `6`: Cycle **TX Duty** (`20%` / `33%` / `50%` / `100%`).
  - `9`: Cycle reported **TX Power (`dBm`)** (`10`–`37 dBm`; `20`–`23 dBm` / `100`–`200 mW` keeps the handheld cool over 2-minute transmissions).
  - `◄` / `►`: Nudge TX audio offset ±10 Hz (or `▲`/`▼` auto-pick clear frequency).
- **PA Thermal Drift Pre-Compensation:** If your radio drifts during 2-minute WSPR bursts (e.g., `-180 mHz/min` as the PA warms), dial in **WSPR drf** on the *Aux Digital TX* screen (or via `aux_dig_tx.py --wspr-drift -180`). The transmitter linearly pre-compensates `REG_40` across all 162 symbols so your trace stays razor-straight on wsprnet.org.

![WSPR-2 Operate Screen](manual-images/hiram-wspr-operate.png)

---

## 5. Live Microphone Polar EER SSB Voice (W9GR CESSB+ & Physical PTT)

Your RT-950 Pro can transmit **real, suppressed-carrier Single Sideband (USB/LSB) voice** on **17m, 15m, 12m, 10m, 6m, 2m, and 70cm** using Envelope Elimination & Restoration (EER):
- The **idle BK4829 chip** runs as a zero-RF microphone codec (`REG_30 = 0x0306`, giving hardware 300–3000 Hz voice filtering + MIC AGC into `PA2`).
- The MCU runs a **6 kHz 15-tap Hilbert FIR + W9GR CESSB+** (soft-knee complex envelope compressor + 7-tap complex LPF + overshoot guard, adding ~2–5 dB of average talk power at equal PEP while preserving ~19–30 dB opposite-sideband rejection).
- Instantaneous frequency drives `REG_40 (exp=7)` with 1st-order sigma-delta phase-error feedback and zero-beat carrier trim, while instantaneous voice envelope drives the external Class-C PA bias (`DAC2`) with a ~34 dB suppressed-carrier silence gate.

### Step-by-Step On-Radio Operation
1. Press **`MENU` `0` `3` `8`** → **`#`** → scroll down to **`Aux Digital TX`** → **`OK`**.
2. Use `▲`/`▼` to select each row and `◄`/`►` to configure:
   - **Mode:** `Polar SSB`
   - **Freq:** Choose band (`18.130`, `21.280`, `24.940`, `28.400`, `50.125`, `144.200`, or `432.200 MHz`)
   - **Msg:** `Live Mic USB (PTT)` or `Live Mic LSB (PTT)` *(synthetic `700 Hz USB`, `2-Tone USB`, and `700 Hz LSB` test profiles are also available here)*
   - **Output:** `Low` (recommended for clean thermal/battery margin), `Mid`, `High`, or `Flea 0V` (bench test)
3. **Hold physical PTT** (radio PTT A/B or a connected speaker mic's PTT) and speak normally ~1–2 inches from the microphone:
   - The screen shows the red **`TX`** badge, **`SSB MIC LIVE (release PTT / 2)`**, and a live green/red **voice level bar**.
   - **Release PTT** to immediately unkey and return to SSB receive on the same band (SI4732 on HF, Dual-BK4829 BFO on VHF/UHF).
   - *(Tip: Pressing `OK` or `1` starts hands-free timed TX up to 60 s; press `2` to stop.)*
   - *(Tip: Unplug any USB cable when using the internal electret mic on the air — USB's 1 kHz SOF frame rate can couple slight hum into the mic line while plugged into a computer.)*

![Live Mic Polar EER SSB Active TX Screen with Live Mic Meter](manual-images/hiram-aux-tx-polar-mic.png)

### Companion CLI & Internal Electrical Loopback Test (`aux_dig_tx.py`)
```bash
# Transmit Live Mic CESSB+ USB on any arbitrary frequency (18..520 MHz):
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode polar-mic --freq 144200000 --power 0

# Disable CESSB+ for A/B comparison, or adjust mic gain (1..32) and noise gate (0..64):
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode polar-mic --freq 432200000 --power 0 --gain 10 --gate 15 --no-cessb

# Zero-cable internal electrical loopback (injects a pure 1500 Hz DAC1 tone via PC12 into the idle BK4829 codec):
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode polar-mic --freq 432200000 --power 0 --inject-hz 1500 --inject-level 4
```

---

## 6. Auxiliary Sub-Hz & Polar Digital TX Modes

Inside **`MENU` `0` `3` `8` → `#` → `Aux Digital TX`**, you can transmit five constant-envelope / polar digital modes across 17m–70cm:

| Mode | Bandwidth / Spacing | Best Use |
|---|---|---|
| **FT4** | 4-GFSK, `20.83 Hz` spacing (`7.5 s`, 105 symbols) | 2× faster QSOs than FT8 |
| **BPSK31** | `31.25 baud` Polar (DAC2 cosine dips + `REG_40` 180° flips) | Classic ultra-narrow HF keyboard chat |
| **FM-Hell** | `105 Hz` shift 5×7 pixel bitmap | Paints human-readable callsign directly onto any SDR waterfall (no decoder needed!) |
| **RTTY 45** | `45.45 baud`, `170 Hz` shift, authentic ITA2 Baudot (LTRS/FIGS) | Classic HF/VHF contesting & chat |
| **QRSS-3** | `4 Hz` shift DFCW (`3 s`/unit) | Milliwatt grabber beacons visible worldwide |

### On-Radio Operation
1. Open **`MENU` `0` `3` `8` → `#` → `Aux Digital TX`**.
2. Select **Mode**, **Freq**, **Msg** (`CQ DE <CALL> <GRID>`, `<CALL> BEACON`, `RYRY DE <CALL>`, or `73 DE <CALL>`), and **Output** (`Flea 0V` / `Low` / `Mid` / `High`).
3. Press **`OK`** or **`1`** to transmit; press **`2`** to abort early.
4. Row 5 (**WSPR drf**) adjusts the global WSPR thermal drift pre-compensation (`-500` to `+500 mHz/min`), and the status footer shows your live calibrated **`REG40` Hz/LSB** slope.

![Aux Digital TX Screen configured for Polar BPSK31 on 10m](manual-images/hiram-aux-tx-digital.png)

### Custom Text via USB (`aux_dig_tx.py`)
```bash
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode fmhell --freq 28089000 --text "CQ DE NQ6N" --power 0
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode rtty   --freq 28085000 --text "RYRY DE NQ6N CM87" --power 0
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode qrss   --freq 28001000 --text "NQ6N" --param 3 --power 0
```

---

## 7. Pocket Ionospheric Doppler & Solar-Flare (SID) Monitor

Turn your handheld into a real-time space-weather instrument by tracking sub-Hz Doppler shifts (`±0.1–2.0 Hz`) of the ionospheric F2 reflection layer on **WWV** (`5 / 10 / 15 / 20 MHz`), **WWVH**, or **CHU** (`3.33 / 7.85 / 14.67 MHz`).

1. Open **`MENU` `0` `3` `8` → `#` → `Iono Doppler`**.
2. Press **`▲` / `▼`** to choose the strongest time-signal carrier for the current time of day (e.g., `WWV 10.000 MHz` or `15.000 MHz`).
3. Press **`SIDE1`** if you want to listen to the 1000 Hz carrier beat while positioning your antenna.
4. Once `Tone` stabilizes near `1000.0 Hz`, press **`1`** (**Zero**) to lock the baseline.
5. Watch the live strip chart and **F2 vertical velocity (`F2 Vz`, m/s)**:
   - **Green (`|dF| < 0.3 Hz`):** Normal quiet ionosphere (`Normal`).
   - **Amber (`0.3–0.6 Hz`):** Sunrise/sunset layer height drift or traveling ionospheric disturbance (TID).
   - **Red (`> 0.6 Hz`):** Sudden Ionospheric Disturbance (**SID** — X-ray solar flare rapidly lowering the reflection height!).

![Ionospheric F2 Doppler and Solar-Flare SID Monitor](manual-images/hiram-iono-doppler.png)

For long-duration CSV logging & plotting on a computer:
```bash
python3 tools/iono_doppler.py --port /dev/cu.usbserial-2140 --freq 10000000 --on-radio --csv wwv_log.csv
```

---

## 8. Satellite Mode & Glitch-Free Sub-Hz Doppler (`MENU 0 3 6`)

Ferrite's built-in SGP4 satellite pass predictor automatically uses **glitch-free sub-Hz `REG_40` Doppler pre-compensation** (`±40 Hz` continuous VCO pulling without PLL relock clicks) while you transmit on 2m or 70cm uplinks.

1. Open **`MENU` `0` `3` `6`** (*Satellites*), pick an upcoming pass with **`▲` / `▼`**, and press **`OK`**.
2. Press **`0`** to toggle the live azimuth/elevation pointing view, and **`PTT`** to transmit — uplink Doppler tracks smoothly without retune hiccups.
3. **2-Radio Full-Duplex Linear Satellite (`sat_duplex.py`):** Connect two RT-950 Pros via USB to run simultaneous full-duplex SSB/CW LEO passes (Radio A = Dual-BK4829 Internal BFO SSB/CW downlink RX, Radio B = sub-Hz `REG_40` CW/SSB uplink TX with continuous Doppler steering):
```bash
python3 tools/sat_duplex.py --rx /dev/cu.usbserial-2140 --tx /dev/cu.usbserial-2120 --dl 145950000 --ul 435100000 --flea
```

| Satellite Pass View | Keyed Full-Duplex Uplink |
|---|---|
| ![Satellite Pass](manual-images/sat-pass.png) | ![Satellite Keyed](manual-images/sat-keyed.png) |

---

## 9. Hiram Phased-Array RX & Coherent TX (`MENU 0 3 11`)

Connect 2 to N RT-950 Pros via USB or BLE to **`tools/hiram-phased`** for multi-element HF/VHF/UHF beamforming, adaptive RFI nulling (**MVDR**), Maximum Ratio Combining (**MRC**), 360° Capon direction-finding (**RDF**), and closed-loop coherent TX beamforming.

- **On the Radio (`MENU 0 3 11`):** Usually opened automatically by `hiram-phased`, or open manually to view live mode (`HF / SI4732` or `2m / BK-BFO / USB`), 3D GPS PNT lock, reference beacon lock (`+1.4 Hz / 28 dB`), I/Q stream rate, packet drops, and battery voltage. Press **`*`** to unmute/mute the local speaker or **`SIDE1`** to dim the screen.

![Phased-Array Node Screen in 2m Dual-BK4829 BFO Mode](manual-images/hiram-phased.png)

### Key `hiram-phased` Capabilities
1. **6m / 2m / 70cm Coherent Phased-Array RX (`BK-BFO`):** Select `6m`, `2m`, `WX`, or `70cm` in the `hiram-phased` top bar — every node automatically engages its **Dual-BK4829 Internal BFO** (zero hardware mods) to stream phase-coherent SSB/CW I/Q into MVDR/MRC/Capon RDF.
2. **Zero-External-Hardware Reference Beacon (`Rt950Pro`):** In *Settings → Ref Beacon*, select an extra RT-950 Pro as a flea-power sub-Hz carrier reference (`18–520 MHz`, auto-tracking the main dial, plus a 3rd-harmonic 40m mode).
3. **HF Pre-Align (<1 Hz):** On 17m–10m, click **HF Pre-Align (<1 Hz)** to pulse each node's internal 26 MHz BK4829 into its SI4732 (PA-off, zero RF), collapsing initial crystal spread across nodes before phase lock.
4. **Round-Robin Auto-Cal:** Click **Auto-Cal** to have each node take a brief flea-power turn transmitting while the other nodes record it, automatically solving the N×N front-end phase-offset matrix.
5. **Closed-Loop Coherent TX Beamforming (`tx_beam.rs` / `coherent_tx_bench.py`):** Uses a monitor receiver (HackRF One, RTL-SDR, or spare RT-950 Pro) + orthogonal Walsh sub-Hz phase dithering to phase-lock N transmitting RT-950 Pros to `< 5°` and electronically steer their combined RF beam in azimuth:
```bash
python3 tools/coherent_tx_bench.py --radios /dev/cu.usbserial-2120,/dev/cu.usbserial-2140 --freq 432200000 --flea
```

---

## 10. Troubleshooting & Tips

- **Polar SSB audio sounds hum-modulated while plugged into USB:** Unplug the USB cable (or test via `--inject-hz 1500`). The RT-950 Pro's internal electret mic shares power/ground proximity with the USB serial line, so 1 kHz USB SOF pulses can couple in when tethered to a PC. On battery with physical PTT, the mic line is clean.
- **No TX / "TX-allowed band only":** Real-RF transmit requires a valid factory calibration block, a frequency inside your selected regulatory region (`MENU 0 8`), and a charged battery. Indoor bench tests can always use **`Output: Flea 0V`** (`--flea`) with `DAC2 = 0 V`.
- **FT8 / WSPR decodes look shifted by 30–100 Hz:** Run **`8` (Self-Calibrate)** on that band (17m–10m), or check your UTC clock via GPS / **Sync WWV/CHU**.
- **Returning safely to normal FM/VFO operation:** Press **`BACK`** until you reach the **Home** screen; all special DSP, BFO, and Aux TX states shut down cleanly and restore normal receive.
