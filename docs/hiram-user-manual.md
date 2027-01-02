# Ferrite Hiram Edition — RT-950 Pro Field & Operator Manual

This manual covers all **Hiram** weak-signal, Polar SSB, satellite Doppler, ionospheric monitoring, and coherent phased-array capabilities built into Ferrite for the **Radtel RT-950 Pro** handheld transceiver.

> **Safety & Regulatory Reminder:** Never transmit on real PA power (`Low` / `Mid` / `High`) or run **PA Self-Cal** without a 50 Ω dummy load or resonant antenna attached. Use `Flea 0V` (`--flea`) for indoor bench testing (`DAC2 = 0 V`, zero external PA drive). Always observe your amateur license privileges and band plans.

---

## 1. Hiram Builds & Hiram Hub — One-Tap Startup Launcher

Because the RT-950 Pro has a 948 KB MCU flash ceiling, Hiram ships as **three focused builds**:
- **Main Hiram (`flavour-hiram`, recommended):** Everyday HF, weak-signal, satellite, phased-array, and VHF APRS operating (`7` and `V/M` both open **APRS Heard**, `SIDE2` opens **APRS Messages**).
- **Hiram Lab (`hiram-exp`):** Adds dual-chip RF bench tools (5 zero-PA flea-power instruments + dummy-load **PA Self-Cal**), RFI Hunter, and RAD-950 on top of Main Hiram (`7` = RAD-950, `V/M` = RFI Hunter, `SIDE2` = Hiram Lab; swaps out APRS).
- **HIRAM-SAT (`hiram-sat-flight`):** Flight-trimmed dual-radio CubeSat / high-altitude balloon flatsat build that clears terrestrial modes and boots straight into the gold-on-obsidian Mission Screen.

On power-on, Main Hiram and Hiram Lab boot directly into the **2×6 Hiram Hub** (grouped into **Core Operating** `1–6` on top and **More & Lab** `7–0` below; from Standard Ferrite FM Home, press **`BACK`** — shown right in the hint bar as `BACK Hub` — or dial `MENU 0 3 8`).

| Key | Screen / Mode | Highlights |
|---|---|---|
| **`1`** | **SSB Voice** | Purpose-built HF/VHF/UHF SSB transceiver (chuff-free sliding BFO, Auto-Notch, 12 kHz Physics-DPD Polar EER, predictive coherent `RF Blank`, 5 s 0 mW Voice Setup & 1.6 s dummy-load PA Self-Cal) |
| **`2`** | **CW Morse** | Purpose-built CW transceiver (sharp 500 Hz skirt, 52-ch FFT CW Skimmer, parabolic Spot & QSY, CW APF, PF1/PF2 & pogo-port iambic keyer; hold `MENU` in FUNC mode for Quick Keys) |
| **`3`** | **FT8** | 15 s 8-GFSK weak-signal QSOs on 17m–10m & 6m/2m/70cm (clear green `TX+RX` vs amber `RX ONLY` badges; hold `SIDE1` for Quick Keys) |
| **`4`** | **JS8Call** | Off-grid 15 s HF messaging & unattended gateway chat |
| **`5`** | **WSPR** | 2-minute 100–200 mW global propagation beacon & Fano DX spotter + PA drift pre-comp |
| **`6`** | **Satellites** | SGP4 pass predictor (`MENU 0 3 6`) with FM full-duplex, **Linear SSB/CW** (`7` IF filter: SSB/NAR/WID, `8` USB/LSB), ±50 kHz VFO (±50 Hz fine) & 433.920 MHz flea-FSK 2-radio FDX |
| **`7`** | **APRS** *(Main)* / **RAD950** *(Lab)* | Main Hiram: opens live APRS Heard list (`MENU 0 5 1`). Hiram Lab: 10 s / 60 s RAD-950 chat, grid map & QSO log |
| **`8`** | **More Digi** | Two-way on-MCU RX+TX for **FT4**, **Polar BPSK31**, **FM-Hell 105** (live LCD ticker), **RTTY 45.45**, plus **QRSS-3** |
| **`9`** | **Scatter** | VHF/UHF/10m **MSK144** (TX+RX), **ISCAT-A/B** (TX+RX), **JT4G** (TX+Fano RX), **JT4F/A** & **HSCW** |
| **`*`** | **Iono SID** | Live WWV/WWVH/CHU sub-Hz F2 Doppler & solar-flare SID strip chart |
| **`#`** | **Phased** | Multi-radio HF & 6m/2m/70cm BFO phased-array receiver node |
| **`0`** | **FM & Menu** | Standard Ferrite Home (A/B/C VFOs, FM/AM repeaters, channels, full `MENU 0`). Press **`BACK`** on Home (or `MENU 0 3 8`) to return to Hiram Hub |
| **`V/M`** | **APRS Heard** *(Main)* / **RFI Hunter** *(Lab)* | Main Hiram: opens live APRS Heard list (`MENU 0 5 1`). Hiram Lab: multi-band HF/VHF/UHF noise floor & SMPS harmonic foxhunt |
| **`SIDE2`** | **APRS Messages** *(Main)* / **Hiram Lab** *(Lab)* | Main Hiram: two-way APRS message inbox (`MENU 0 5 2`). Hiram Lab (`MENU 0 3 9`): 5 zero-PA (`DAC2 = 0 V`) RF bench instruments + dummy-load **PA Self-Cal** |
| **`SIDE1`** | **Hiram Help** | Built-in 3-page quick guide (Web Console, Web Remote & Android App) |

> **Safe PTT on Hiram Hub:** Pressing PTT on the Hub screen never keys FM accidentally — it prompts you to press **`1`** for SSB or **`0`** for Standard Ferrite FM Home.

| Main Hiram Hub (`7 APRS`) | Hiram Lab Hub (`7 RAD950`, `SIDE2 Lab`) |
|---|---|
| ![Main Hiram Hub 2x6 Launcher](manual-images/hiram-hub.png) | ![Hiram Lab Hub 2x6 Launcher](manual-images/hiram-hub-lab.png) |

---

## 2. Quick-Reference Cheat Sheet

*(From Standard Ferrite, press `BACK` on Home or `MENU 0 3 8` to open **Hiram Hub**.)*

| Feature | Hub Key (or `MENU` Path) | Key Controls |
|---|---|---|
| **SSB Voice (12 kHz Physics-DPD Polar SSB)** | **`1`** | **Knob** chuff-free VFO, `▲`/`▼` BW (`1.2–4.0 kHz`), `◄`/`►` RIT, `1` Band, `2` USB/LSB, `3` CESSB+, `4` AGC, `5` NR, `6` Power, `7` Mic, `8` Gate, `9` Self-Cal, `0` Step, `#` Auto-Notch, **`MENU`** Settings (incl. `RF Blank`, 5 s Voice Setup & 1.6 s dummy-load PA Self-Cal), **Hold PTT** TX |
| **CW Morse** | **`2`** | **Knob** chuff-free VFO, `▲`/`▼` BW, `◄`/`►` Shift, `7` Skim, `8` Spot, `9` QSY, `PF1`/`PF2` or Pogo paddle, `V/M` Func/Mem |
| **FT8 / JS8 / WSPR (+ RAD950 in Lab)** | **`3` / `4` / `5`** *(+ `7` in Lab)* | `8` Self-Cal, `1` CQ / Beacon, `OK` Answer, `*` Setup, `#` Menu, **Hold `SIDE1`** Quick Keys |
| **Satellite Mode (FM & Linear SSB/CW)** | **`6`** *(or `MENU 0 3 6`)* | `▲`/`▼` pick pass, `OK` open pass, `0` Pointing view, `▲`/`▼` ±1 kHz & Knob/`◄`/`►` **±50 Hz** fine (`±50 kHz` Linear VFO; FM uses ±100 Hz), `7` IF Filter (`SSB`/`NAR`/`WID`), `8` USB/LSB, `*` `SSB`/`CW` (in pass) or FDX TX (on pass list → select peer → `OK`), `6` FDX RX (inside pass; `9` sync burst), `PTT` transmit |
| **APRS Packet & Messaging** *(Main Hiram)* | **`7`** / **`V/M`** (`MENU 0 5 1`) & **`SIDE2`** (`MENU 0 5 2`) | `7` & `V/M` both open APRS Heard, `SIDE2` opens Messages, GPS vs. Fixed position toggle |
| **More Digi (FT4 / BPSK31 / FM-Hell / RTTY / QRSS)** | **`8`** *(or `#` → Digital QSO)* | `▲`/`▼` select row (`Mode`/`Freq`/`Msg`/`Output`/`Monitor`), `◄`/`►` edit, **`PTT`** / **`OK`** / **`1`** Transmit, `2` Stop, `0` Clear RX, `3`/`SIDE1` Monitor, `8` HF Self-Cal |
| **Scatter MS (MSK144 / ISCAT / JT4G / HSCW)** | **`9`** | `*` Cycle Mode (`MSK144`/`ISCAT-A`/`ISCAT-B`/`JT4G`/`JT4F`/`JT4A`/`HSCW`), `◄`/`►`/Knob Calling Band (`6m`/`2m`/`1.25m`/`70cm`/`10m`), `5` Even/Odd, `1` Arm CQ, **`PTT`** Instant Burst, `2` Stop, `0` Clear Pings, `3`/`SIDE1` Monitor, `8` 10m Self-Cal |
| **Ionospheric Doppler / SID Monitor** | **`*`** *(or Operate `#` → Iono Doppler)* | `▲`/`▼` switch WWV/WWVH/CHU station, `1` Re-zero baseline, `SIDE1` Monitor audio |
| **Phased-Array Node (HF & VHF/UHF BFO)** | **`#`** | `*` Mute/Unmute speaker, `SIDE1` Dim LCD, `EXIT` return to Hub |
| **Hiram Lab RF Bench** *(Hiram Lab)* | **`SIDE2`** *(or `MENU 0 3 9`; `V/M` RFI Hunter)* | 5 zero-PA (`DAC2 = 0 V`) instruments (RF Generator, Fixed-AGC Sweeper, 3× Phase Scope, RX Gain/REG_7D Diag, USB API) + **`5 PA Self-Cal`** (keys TX into **50 Ω dummy load**) |

---

## 3. Usability Map: Standalone Radio vs. Companion App

| Capability | Standalone On-Radio UX | Companion App / CLI |
|---|---|---|
| **SSB Voice (12 kHz Physics-DPD Polar SSB)** | **Full standalone transceiver (`1` on Hub)** — live panafall, chuff-free VFO knob, passband/RIT/AGC/NR/RF Atten/Auto-Notch (`#`), predictive coherent `RF Blank` (`Smart`/`Gentle`/`Off`), 5 s 0 mW Voice Setup, 1.6 s dummy-load PA Self-Cal, physical PTT. | Browser Live Mic + Offline DVK Baker in Web Console (`/console/`), or `aux_dig_tx.py --mode polar-mic` for arbitrary frequency & `DAC1` internal loopback tests. |
| **CW Morse + 52-ch FFT Skimmer** | **Full standalone transceiver (`2` on Hub)** — sharp 500 Hz skirt, 3-row horizontal Skimmer, parabolic `8:Spot`, `9:QSY`, CW APF & Auto-Notch, PF1/PF2 & pogo-port iambic keyer, 9 memories, USB+BLE TS-480 CAT. | Works with any TS-480 logger over USB or Bluetooth, plus Web Remote Skimmer & Spot/QSY. |
| **FT8, JS8Call, WSPR (+ RAD950 in Lab)** | **Full standalone (`3`–`5` on Main Hiram; `7` RAD-950 in Hiram Lab)** — bold band + `TX+RX`/`RX ONLY` header, panafall, activity list, auto-QSO, log, worked-grid map, **Hold `SIDE1`** Quick Keys. | Web Console PSKReporter/WSPRnet spotting, zero-knowledge browser **ARRL LoTW** `.p12` upload & QSL sync, plus `aux_dig_tx.py --wspr-drift`. |
| **Scatter MS (MSK144 / ISCAT / JT4G / HSCW)** | **Full standalone (`9` on Hub)** — 6m/2m/1.25m/70cm Dual-BK4829 BFO RX + 10m SI4732 RX + Class-C `REG_40` TX; live on-MCU **MSK144**, **ISCAT-A/B**, and **JT4G** Fano decoders + JT4F/A & HSCW TX. | Also drivable via `AUX_DIG_TX` (`mode 7–10`) over USB. |
| **Auto `REG_40` Slope & Offset Self-Cal** | **1-button standalone** (`9` in SSB, `8` in FT8/JS8/WSPR/Scatter/More Digi); PA-off, zero relay clicks, zero RF, persisted with cross-band `rx_ppm` across all HF bands & reboots. | Also readable via `aux_dig_tx.py --status`. |
| **More Digi (FT4 / BPSK31 / FM-Hell / RTTY / QRSS)** | **Full standalone RX+TX (`8` on Hub)** — live on-MCU **FT4** LDPC+OSD, **BPSK31** Varicode, **RTTY 45.45** ITA2, and **FM-Hell 105** live scrolling LCD ticker tape, plus preset TX messages using your callsign + grid. | `aux_dig_tx.py` supports arbitrary custom ASCII text and arbitrary frequencies. |
| **Ionospheric Doppler / SID Monitor** | **Full standalone (`*` on Hub)** live strip-chart & F2 vertical velocity readout on WWV/WWVH/CHU. | `iono_doppler.py --station wwv10 --on-radio` logs CSV history & plots on PC. |
| **Linear SSB/CW & FM Satellites** | **Full standalone (`6` on Hub; `MENU 0 3 6`)** — SGP4 passes, BFO SSB/CW downlink (`7` cycles matched 12.5 kHz IF filters: `SSB ±2.5` / `NAR ±2.0` / `WID ±3.75 kHz`; `8` USB/LSB), `±50 kHz` (100 kHz) inverting VFO (**±50 Hz** fine; FM uses ±100 Hz), glitch-free sub-Hz TX Doppler, plus zero-middleman **`433.920 MHz` flea-FSK 2-radio FDX** (`6` inside RX pass; `*` from TX pass list → select peer → `OK`). | Web Console **Sync Sats**, **Auto-Sync Satellites** category filters, live minutes-to-AOS pass list & SGP4 skyplot, plus `sat_duplex.py` for USB-tethered 2-radio **CW** full-duplex passes. |
| **APRS Packet & Messaging** *(Main Hiram)* | **Full standalone (`7` & `V/M` open APRS Heard, `SIDE2` opens Messages; `MENU 0 5 1/2`)** — 1200-baud AFSK beacons, heard stations, two-way messages, GPS vs. Fixed APRS position toggle. | Web Console APRS desk + `hiram_remote.py` GPS/Fixed position control & live packet feed. |
| **Hiram Lab (RF Bench)** *(Hiram Lab)* | **Full standalone (`SIDE2` on Hub or `MENU 0 3 9`)** — 5 zero-PA (`DAC2 = 0 V`) instruments (RF Generator, Fixed-AGC Sweeper, 3× Phase Scope, RX Gain/REG_7D Diag, USB API) plus **`5 PA Self-Cal`**, which **keys TX and sweeps PA bias** (requires a **50 Ω dummy load**). | Interactive **Hiram Lab** tab in Web Console or `python3 tools/hiram_lab.py` for CSV/JSON export & complex `H(f)`. |
| **Phased-Array RX / BFO / Coherent TX** | Radio acts as an **automatic smart RF node** (`#` on Hub shows lock, SNR, GPS 3D, drops) for **2+ unmodified RT-950 Pros**. | Driven by `hiram-phased` desktop GUI (MVDR/MRC/DOA, HF Pre-Align, Round-Robin Auto-Cal, Coherent TX), **XIAO ESP32-S3 TCI Hub** (Console `RX ANT`), or `coherent_tx_bench.py`. |
| **Web Remote & FreeDV Digital Voice** | Streams 12-bit linear PCM audio + 384-bin waterfall over USB serial. | Operate from any browser via `hiram_remote.py` / `/remote/`, or run **FreeDV 700D / 700E / 1600** digital voice in the Web Console. |

---

## 4. One-Time Setup & Self-Calibration

### 4.1 Callsign, Grid Square & Clock Sync
1. From **Main Hiram Hub** (`MENU 0 3 8` from Standard Ferrite), press **`3`** (FT8) → **`*`** *(or `#` → `*` in Hiram Lab)* to open **Setup**.
2. Set your **Callsign** (e.g., `NQ6N`) and **4-character Maidenhead Grid** (e.g., `CM87`), and enable **GPS Grid / Clock** if outdoors.
3. All weak-signal modes (FT8, JS8Call, WSPR, FT4, JT4G, RAD-950) require UTC clock alignment within ~1 second:
   - **Outdoors:** Wait for the green GPS icon in the top status bar (automatic sub-100 ms PPS sync).
   - **At a computer:** Connecting the Web Console or `hiram_remote.py` syncs UTC automatically over USB.
   - **Indoors (standalone):** Open any weak-signal mode (`3`–`5`) and press **`#` → Sync WWV/CHU** to lock time & crystal offset over the air from WWV/CHU.

![Hiram Setup Screen](manual-images/rad950-setup.png)

### 4.2 Zero-RF Auto Self-Calibration (Carrier Offset + `REG_40` Slope)
Every RT-950 Pro's SI4732 watch crystal and BK4829 deviation slope differ slightly. Before transmitting SSB, FT8, JS8, or WSPR on an HF band (17m–10m):
1. Press **`9`** inside **SSB**, or press **`8`** (or `#` → *Self-Calibrate*) from any weak-signal Operate screen (`3`–`7`).
2. In ~1.5 seconds, the radio keys the BK4829 internally at **`DAC2 = 0 V`** (zero external RF, no band-relay click) and measures internal PCB leakage into the SI4732 at `m = 0` and `m = 200`.
3. It automatically calibrates both your **cross-band `rx_ppm` crystal trim** (shown as `CAL -12Hz`) and your chip's exact **`REG_40` Hz/LSB slope** (e.g., `0.3584 Hz/LSB`), used across SSB, CW, FT8, JS8, WSPR, FT4, and BPSK31.
4. For **SSB Voice**, open **`SSB → MENU`** to run **5 s 0 mW Voice Setup** (no antenna needed, personalizes mic gain/gate/EQ/V12A phase dispersion) and optional **1.6 s PA Self-Cal** into a 50 Ω dummy load for cleaner QRP Low SSB.

---

## 5. Weak-Signal Operating (`3`–`5` on Main Hiram Hub)

Press **`3`** (FT8), **`4`** (JS8Call), or **`5`** (WSPR) directly from **Main Hiram Hub** (`MENU 0 3 8` from Standard Ferrite; and **`#`** for RAD-950 in **Hiram Lab**) to land straight in that mode. You can also cycle modes at any time via **`#` → Cycle mode**.

![Operate Menu showing Cycle mode, Self-Calibrate, WWV/CHU, Monitor, and Digital QSO](manual-images/hiram-operate-menu.png)

### 5.1 FT8 (HF 17m–10m & VHF/UHF 6m/2m/70cm)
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

### 5.2 JS8Call Normal (Off-Grid HF Messaging)
- Uses authentic JS8Call Normal framing (`6.25 Hz` 8-GFSK, 15 s slots, LDPC(174, 91), Costas A/B/C, CRC-12) so you can communicate with unattended JS8Call stations and APRS/SMS gateways worldwide.
- **Controls:** Press **`4`** on **Hiram Hub** (or cycle into **`JS8`** via `#` → *Cycle mode*). Decoded frames appear under **JS8 ACTIVITY**; press **`1`** to call CQ/heartbeat, **`9`** to send free text (up to 36 chars chained across 1–3 frames), or **`OK`** to reply to a highlighted station.

![JS8Call Normal Operate Screen](manual-images/hiram-js8-operate.png)

### 5.3 WSPR-2 (100 mW–200 mW Global Propagation Beacon & RX)
- Transmits ultra-narrow `1.4648 Hz` 4-GFSK over 110.6 s (`-28 dB` decode threshold) while receiving and displaying global DX spots with callsign, grid, power (`dBm`), SNR, and new-grid badges.
- **Controls:**
  - `1`: Toggle automated **WSPR Beacon** ON/OFF.
  - `6`: Cycle **TX Duty** (`20%` / `33%` / `50%` / `100%`).
  - `9`: Cycle reported **TX Power (`dBm`)** (`10`–`37 dBm`; `20`–`23 dBm` / `100`–`200 mW` keeps the handheld cool over 2-minute transmissions).
  - `◄` / `►`: Nudge TX audio offset ±10 Hz (or `▲`/`▼` auto-pick clear frequency).
- **PA Thermal Drift Pre-Compensation:** If your radio drifts during 2-minute WSPR bursts (e.g., `-180 mHz/min` as the PA warms), configure drift pre-compensation via `aux_dig_tx.py --wspr-drift -180`. The transmitter linearly pre-compensates `REG_40` across all 162 symbols so your trace stays razor-straight on wsprnet.org.

![WSPR-2 Operate Screen](manual-images/hiram-wspr-operate.png)

### 5.4 Scatter MS — Meteor, Ionospheric, Aircraft & Rain Scatter (`9` on Hub)
Powered by the RT-950 Pro's **100% constant-envelope `REG_40` TX** (full Class-C PA efficiency on 6m, 2m, 1.25m, 70cm & 10m) and **Dual-BK4829 Internal BFO linear USB RX** (works on **both patched and unpatched radios** at `>= 30 MHz`!):

- **MSK144 (Meteor Scatter — TX + Live RX):** 2,000 bps continuous-phase MSK/OQPSK (`±500 Hz` around `1,500 Hz`, 72 ms 144-bit frames, `LDPC(128, 90)` + `CRC-13 0x15D7`, 15 s UTC Even/Odd slots). Decodes meteor pings **live in real time** (with 2-frame coherent averaging) right on the handheld screen!
- **ISCAT-A / ISCAT-B (Ionospheric, Aircraft, Troposcatter & Meteor — TX + RX):** Authentic 42-FSK (`21.533` / `43.066 Hz` spacing, Costas `[0, 1, 3, 2]` + `len`/`len+5` header + `@` BOM) with multi-repeat soft overlay decoding across each 15 s slot.
- **JT4G (Rain Scatter, Aircraft Scatter, Deep Troposcatter & EME — TX + Live On-MCU Fano RX):** Authentic 207-symbol 4-FSK (`315 Hz` spacing, `K=32 r=1/2` convolutional FEC + bit-reversal interleaver, 47.3 s burst in 60 s slots) decoded live on the MCU via a `±175 Hz` Goertzel comb and Fano sequential decoder (`JT4F` `157.5 Hz` and `JT4A` `4.375 Hz` TX also included).
- **HSCW (High-Speed CW Meteor Scatter — TX):** 1,000 lpm (`200 WPM`) `DAC2`-keyed continuous callsign/grid meteor bursts.
- **Built-in Calling Dials (`◄` / `►` / Knob / `4`):** `6m 50.260` · `6m 50.280` · `2m 144.150` · `2m 144.360` (EU) · `1.25m 222.150` · `70cm 432.150` · `10m 28.195 MHz`.
- **Controls:** `*` cycles mode, `5` toggles `EVN`/`ODD` UTC period, `1` arms/disarms UTC CQ sequencing (or fires a one-shot burst if no GPS UTC lock), **`PTT`** fires/aborts an instant burst, `2` stops TX, `0` clears decoded pings (or stops TX when active), `3` / `SIDE1` toggles speaker monitor, `8` runs PA-off HF Self-Cal on 10m, `▲`/`▼` + `OK` inspects decoded pings.

| Scatter MS — MSK144 Live Pings (6m) | Scatter MS — JT4G Fano RX (60s Slot) |
|---|---|
| ![Scatter MS Operate Screen showing live MSK144 meteor pings on 6m 50.260 MHz](manual-images/hiram-scatter-operate.png) | ![Scatter MS JT4G 60s Fano RX Decode](manual-images/hiram-scatter-jt4g.png) |

### 5.5 RAD-950 distress location (Hiram Lab)

In **Send distress**, select **Location** with ▲/▼ and change the source with ◄/►. With GPS set to **Auto** or **On**, opening this screen requests continuous fixes. GPS Off and Low Power Mode still take precedence. Check the displayed position and grid before arming the alert.

- **GPS** uses the onboard receiver. A fix less than 10 seconds old shows **Fresh GPS**. Older fixes show **Last known GPS**, even while the clock stays synchronized. A phone position is never sent as an onboard fix.
- **Manual** uses the fixed position enabled at `0 6 9`. This choice appears only when a fixed position is available.
- **Grid only** sends one burst without precise coordinates. It uses the grid source selected in RAD-950 Setup. With GPS selected, a fix at least 10 seconds old shows **Last known GPS grid**. Check that the grid still applies. The receiver gets the grid without its age. If no grid is available, the screen shows **No location (1 burst)**.

The radio saves the source, grid and coordinates together when you arm the alert. The later position burst uses that same snapshot. FT8 SOS uses its own message format.

---

## 6. SSB — Purpose-Built HF/VHF/UHF SSB Transceiver (`1` on Hub)

Modeled after **CW**, **SSB** turns the RT-950 Pro into a dedicated SSB transceiver across **10 amateur bands** (`80m / 40m / 20m` RX-only via SI4732; **`17m / 15m / 12m / 10m`** TX+RX via SI4732 + Polar EER; **`6m / 2m / 70cm`** TX+RX via adaptive Dual-BK4829 Internal BFO + Polar EER):
- **Receive Engine:** Glitchless `±10 kHz` sliding-window SI4732 BFO tuning (zero mute/chuff across 1 kHz boundaries), dynamic cross-band `rx_ppm` crystal scaling, dual closed-loop anti-clip leveling + RF Hang-AGC (plus manual `6–36 dB` RF Atten), `+32 dB` Adaptive Auto-Notch heterodyne killer (`#`), and adaptive Dual-BK4829 BFO above 30 MHz.
- **Live voice** uses the idle BK4829 as a microphone codec feeding PA2. At 6 kHz, linear mode uses a 31-tap Hilbert filter and CESSB+ uses 128-sample overlap-add processing. CESSB+ requires the fast MCU clock.
- DAC2 controls the PA envelope. The phase tracker delays frequency commands by four samples to align them with the filtered envelope, then feeds back the phase error from rounding, register limits and shared SPI writes.

| SSB Operate (10m USB RX + Panafall + Auto-Notch) | SSB Live CESSB+ Polar TX (PTT Held) | SSB Settings (`MENU`) |
|---|---|---|
| ![SSB Operate Screen](manual-images/hiram-rtssb.png) | ![SSB Live TX Screen](manual-images/hiram-rtssb-tx.png) | ![SSB Settings Screen](manual-images/hiram-rtssb-settings.png) |

### Step-by-Step On-Radio Operation
1. Press **`1`** from **Hiram Hub** *(press `BACK` on Standard Ferrite Home or `MENU 0 3 8` to reach Hiram Hub)*.
2. **Tune & Shape the Receiver:**
   - **Top Knob:** Chuff-free sliding-BFO VFO tuning (`100 Hz / 500 Hz / 1 kHz / 5 kHz / 10 kHz` — press **`0`** to cycle step).
   - **`▲` / `▼`:** Adjust SI4732 hardware passband width (`1.2 / 2.2 / 3.0 / 4.0 kHz`, live-highlighted on the `0–3.0 kHz` panafall).
   - **`◄` / `►`:** Adjust **RIT / passband shift** (`±1000 Hz` in `50 Hz` steps; **`*`** zeroes RIT).
   - **`#`:** 1-tap toggle **Adaptive Auto-Notch** (`+32 dB` heterodyne carrier suppression; green `N1440` badge shows locked frequency).
   - **`1`** opens the 10-band picker (`80m`–`70cm`, auto-selecting LSB below 10 MHz and USB above), **`2`** toggles **USB/LSB**, **`3`** toggles **CESSB+**, **`4`** cycles **AGC** (`FAST/MED/SLOW`), **`5`** cycles **Noise Reduction** (`OFF/LOW/MED/HIGH`), **`6`** cycles **TX Power** (`Flea / Low / Mid / High`), **`7`** steps **Mic Gain**, **`8`** steps **Noise Gate**, and **`9`** runs a 1.5 s PA-off **Self-Cal** on 17m–10m.
   - **`MENU`** opens the full 11-row **SSB Settings** screen (including **RF Atten** `AUTO / 6–36 dB` and **Auto-Notch**).
3. **Hold Physical PTT to Transmit:**
   - Hold radio PTT (or speaker-mic PTT) and speak normally ~1–2 inches from the mic.
   - The screen switches to the red **`ON AIR · CESSB+ USB`** banner with a live green/gold/red **MIC level bar**.
   - **Release PTT** to immediately unkey and return to SSB receive on the exact tuned frequency.
   - *(Tip: Unplug any USB cable when using the internal electret mic on the air — USB's 1 kHz SOF frame rate can couple slight hum into the mic line while plugged into a computer.)*

### Checking SSB with test tones

Connect a suitable dummy load before testing. The built-in source feeds PCM to the same 6 kHz modulator as voice. It bypasses the microphone codec and USB audio transport. Use linear mode first, then repeat with `--test-cessb` or `--lsb`. Profile 2 always selects LSB.

| Profile | Tone frequencies (Hz) |
|---|---|
| 0 / 2 | 700 / 700 LSB |
| 1 | 500 + 900 |
| 3 | 700 + 900 |
| 4 | 700 + 1900 |
| 5 | 1000 |

```bash
python3 tools/aux_dig_tx.py --port "$PORT" --mode polar-ssb --freq 28400000 --profile 3 --param 4000 --flea
```

`--param` counts half milliseconds in this mode (default 2 s, minimum 100 ms). `--flea` keeps the external PA bias at zero and leaves the external TX selects off. Leakage is possible. For a loaded low-power measurement replace `--flea` with `--power 0`. The tool checks firmware support before starting and rejects aborted runs and missed ticks. A timing pass alone cannot establish RF quality.

For streamed test clips, keep the sender's JSON and matching `.diag76` together and run `python3 tools/voice_tx_verify.py --source clip.ulaw capture.json`. Check receiver clipping and lost samples separately. During USB voice playback the display waits until streaming ends to redraw.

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

## 7. Digital QSO — On-MCU FT4, BPSK31, FM-Hell, RTTY & QRSS (`7` on Hub)

Press **`7`** from **Hiram Hub** *(or `#` → `Digital QSO`)* for full two-way on-MCU RX + TX across HF (`17m–10m` via SI4732) and VHF/UHF (`6m/2m/70cm` via Dual-BK4829 BFO), plus QRSS-3 and Polar SSB test profiles:

| Mode | Bandwidth / Spacing | On-MCU Capability | Best Use |
|---|---|---|---|
| **FT4** | 4-GFSK, `20.83 Hz` spacing (`7.5 s`, 105 syms) | **TX + Live LDPC+OSD RX** | 2× faster weak-signal QSOs than FT8 |
| **Polar BPSK31** | `31.25 baud` Polar (`DAC2` zero-cross + `REG_40` ±180° flips) | **TX + Live Varicode RX + AFC** | Classic ultra-narrow HF keyboard chat |
| **FM-Hell 105** | `105 Hz` shift `5×7` bitmap (`122.5 px/s`) | **TX + Live Scrolling LCD Tape RX** | Paints human-readable text onto the LCD & any SDR waterfall |
| **RTTY 45.45** | `45.45 baud`, `170 Hz` shift, ITA2 Baudot (USOS) | **TX + Live 24-bin Goertzel RX** | Classic HF/VHF contesting & radioteletype QSOs |
| **QRSS-3** | `4 Hz` shift DFCW (`3 s`/unit) | **TX** | Milliwatt grabber beacons visible worldwide |

### On-Radio Operation
1. Press **`7`** on **Hiram Hub** *(opens clean with cleared RX buffer; press `BACK` when done to return straight to Hiram Hub)*.
2. Use **`▲` / `▼`** and **`◄` / `►`** to configure **Mode**, **Freq**, **Msg** (`CQ DE <CALL> <GRID>`, `<CALL> BEACON`, `RYRY DE <CALL>`, or `73 DE <CALL>`), **Output** (`Flea 0V` / `Low` / `Mid` / `High`), and **Monitor** (`Speaker ON` / `OFF`).
3. Watch live decodes in the lower RX panel: **FT4** displays a `7.5 s` slot progress bar + SNR + decoded QSOs; **BPSK31** and **RTTY 45.45** stream a 2-line 48-character live text tape; **FM-Hell 105** paints glowing amber `2×4 px` pixels across the scrolling ticker tape.
4. Press **`PTT`**, **`OK`**, or **`1`** to transmit; press **`2`** to stop early; press **`0`** to clear the RX display; press **`3`** or **`SIDE1`** to toggle speaker monitor; press **`8`** to run 1.5 s PA-off HF Self-Cal on 17m–10m.

| FT4 Live LDPC+OSD RX | Polar BPSK31 Live Varicode RX | FM-Hell 105 Live LCD Ticker Tape |
|---|---|---|
| ![Digital QSO FT4 RX](manual-images/hiram-digi-ft4.png) | ![Digital QSO Polar BPSK31 RX](manual-images/hiram-aux-tx-digital.png) | ![Digital QSO FM-Hell 105 Ticker Tape](manual-images/hiram-digi-fmhell.png) |

### Custom Text via USB (`aux_dig_tx.py`)
```bash
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode fmhell --freq 28089000 --text "CQ DE NQ6N" --power 0
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode rtty   --freq 28085000 --text "RYRY DE NQ6N CM87" --power 0
python3 tools/aux_dig_tx.py --port /dev/cu.usbserial-2140 --mode qrss   --freq 28001000 --text "NQ6N" --param 3 --power 0
```

---

## 8. Pocket Ionospheric Doppler & Solar-Flare (SID) Monitor (`*` on Hub)

Turn your handheld into a real-time space-weather instrument by tracking sub-Hz Doppler shifts (`±0.1–2.0 Hz`) of the ionospheric F2 reflection layer on **WWV** (`5 / 10 / 15 / 20 MHz`), **WWVH**, or **CHU** (`3.33 / 7.85 / 14.67 MHz`).

1. Press **`*`** on **Hiram Hub** *(or Operate `#` → `Iono Doppler`; press `EXIT` to return straight to Hiram Hub)*.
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
python3 tools/iono_doppler.py --port /dev/cu.usbserial-2140 --station wwv10 --on-radio --csv wwv_log.csv
```

---

## 9. Satellite Mode — FM, Linear SSB/CW & Sub-Hz Doppler (`6` on Hub)

Open **Satellites** with `6` on **Hiram Hub** or `MENU 0 3 6`. The SGP4 predictor handles FM voice satellites and inverting linear SSB/CW transponders with automatic Doppler correction.

**No clock yet** means the predictor needs a date and time. It prefers GPS UTC even when the display clock is set by hand. You can also sync over USB or set the clock at `0 6 6`. WWV/CHU minute sync and digital slot sync alone cannot supply a date.

For your position, the predictor uses a recent onboard fix, then a fresh phone position, then the configured fixed position. Indoors it can still predict from the last onboard fix since power-on if none of those is available. GPS Off and Low Power Mode clear the saved onboard fix. Auto standby retains it.

1. Pick an upcoming pass with **`▲` / `▼`**, and press **`OK`**.
2. Press **`0`** to toggle the live azimuth/elevation pointing view.
3. **On FM Satellites:** Hold **`PTT`** for full-duplex or half-duplex FM voice (`*` toggles `Full` / `Half`), with automatic CTCSS arming/access tones.
4. **On Linear Transponders (`Kind::Linear`):**
   - **Receive:** Automatically engages the **Dual-BK4829 Internal BFO** for USB/LSB voice (0 Hz carrier offset) and CW (±700 Hz pitch) downlink reception with clean `42/14` AF headroom.
   - **IF Filter (`7`) & Sideband (`8`):** Press **`7`** to cycle three matched 12.5 kHz BK4829 IF filters — **SSB (`±2.5 kHz`, `0x2408`)**, **NAR (`±2.0 kHz`, `0x1208`)**, and **WID (`±3.75 kHz`, `0x4808`)** — keeping the BFO parked inside a sliding Doppler window. Press **`8`** to toggle **USB / LSB** sideband.
   - **Passband Tuning (`▲`/`▼` ±1 kHz, Knob/`◄`/`►` ±50 Hz):** Tunes **`±50 kHz` (100 kHz)** across the inverting transponder passband in **50 Hz fine steps** (automatically counter-tuning the uplink `f_up - trim` as you tune the downlink `f_down + trim`; FM transponders use 100 Hz steps).
   - **Mode Toggle (`*` inside pass):** Switches uplink between **`SSB`** (**12 kHz Physics-DPD Polar EER LSB voice**, default) and **`CW`** (glitch-free sub-Hz `REG_40` CW carrier with continuous `±40 Hz` Doppler tracking).
   - **Two-Radio Wireless Full-Duplex (`433.920 MHz` Flea-FSK):** Inside the active pass on your RX radio, press **`6`** to enable `FDX RX` (`9` sends a manual sync burst). On your TX radio, press **`*`** from the **Satellites pass list**, select the peer with `▲`/`▼` (or `1`–`4`), and confirm with **`OK`** (`MENU`) for zero-cable two-radio full-duplex passes with live Doppler sync.
   - **Hold `PTT`:** Transmits your LSB Polar SSB voice (or CW carrier), then immediately restores BFO downlink receive on release.
5. **Web Console Satellite Sync & USB 2-Radio CW Duplex:** Use the Web Console's **Sync Sats** button or **Auto-Sync Satellites** category filters to keep onboard TLEs and UTC current (with live minutes-to-AOS pass predictions), or pair two radios over USB with `sat_duplex.py` for full-duplex **Morse CW** passes (Radio A = Dual-BK4829 BFO RX, Radio B = sub-Hz `REG_40` CW keyer):
```bash
python3 tools/sat_duplex.py --rx /dev/cu.usbserial-2140 --tx /dev/cu.usbserial-2120 --down 145950000 --up 435100000 --flea
```

| Satellite Pass View | Keyed Full-Duplex Uplink |
|---|---|
| ![Satellite Pass](manual-images/sat-pass.png) | ![Satellite Keyed](manual-images/sat-keyed.png) |

---

## 10. Hiram Phased-Array RX & Coherent TX (`#` on Hub)

Connect 2 to N unmodified RT-950 Pros via USB (`1000 sps`) or Bluetooth LE (`250 sps`) to **`tools/hiram-phased`** for multi-element **low-band LF/MF/HF (`0.15–30 MHz`, including `630m`, `160m`, `80m`, `40m`, and `20m`)** and **VHF/UHF (`6m`, `2m`, `70cm`)** beamforming, adaptive RFI nulling (**MVDR**, up to `18.9 dB` measured cardioid nulling), Maximum Ratio Combining (**MRC**), 360° Capon direction-finding (**RDF**), and closed-loop coherent TX beamforming.

- **On the Radio (`*` on Hub):** Usually opened automatically by `hiram-phased`, or open manually to view live mode (`160m / USB / Fixed 1` on SI4732 HF, or `2m / BK-BFO / USB` on VHF/UHF), 3D GPS+BDS+GLO stationary PNT lock, reference beacon lock (`+1.4 Hz / 28 dB`), I/Q stream rate, packet drops, and battery voltage. Press **`*`** to unmute/mute the local speaker, **`SIDE1`** to dim the screen, or **`EXIT`** to return to Hiram Hub.

![Phased-Array Node Screen on 160m (1.825 MHz) SI4732 USB with Fixed AGC & Reference Lock](manual-images/hiram-phased.png)

### Band Coverage & Reference Beacon Matrix

| Band Range | Coherent Phased RX Path | Reference Beacon (`--mode ref`) | Built-In RT-950 Pro TX Helpers |
|---|---|---|---|
| **Low Bands: `0.15–18 MHz`** (`630m`, `AM BCB`, `160m`, `80m`, `60m`, `40m`, `30m`, `20m`) | **SI4732 linear SSB RX** (Fixed AGC; requires SI4732 SSB patch) | **HackRF One, Hamlib rig, or QMX** *(plus optional 3rd-harmonic RT-950 Pro trick on 40m: `3 × 7 MHz = 21 MHz`)* | External reference/cal source (BK4829 TX hardware starts at `18 MHz`) |
| **Upper HF: `18–30 MHz`** (`17m`, `15m`, `12m`, `10m`) | **SI4732 linear SSB RX** | **Spare RT-950 Pro** (zero external hardware) or HackRF / Hamlib / QMX | **HF Pre-Align (`< 1 Hz`)**, **Round-Robin Auto-Cal**, & **Coherent TX** |
| **VHF / UHF: `30–1300 MHz`** (`6m`, `2m`, `WX`, `70cm`) | **Dual-BK4829 Internal BFO** (works even on unpatched radios) | **Spare RT-950 Pro** (or HackRF / Hamlib) | **Round-Robin Auto-Cal** & **Coherent TX (`18–520 MHz`)** |

### Key `hiram-phased` Capabilities
1. **Low-Band & HF Coherent Phased-Array RX (`0.15–30 MHz`, `SI4732`):** Originally engineered for noisy low bands (`630m`, `160m`, `80m`, `40m`, `20m`), streaming zero-drop complex DDC I/Q with Fixed AGC and continuous phase-lock against a local flea-power reference tone (`HackRF One`, `Hamlib`, or `QMX`) to null power-line/inverter QRM and steer weak-signal DX beams.
2. **6m / 2m / 70cm Coherent Phased-Array RX (`BK-BFO`):** Select `6m`, `2m`, `WX`, or `70cm` in the `hiram-phased` top bar — every node automatically engages its **Dual-BK4829 Internal BFO** (zero hardware mods) to stream phase-coherent SSB/CW I/Q into MVDR/MRC/Capon RDF.
3. **Zero-External-Hardware Reference Beacon (`Rt950Pro`, `>= 18 MHz`):** In *Settings → Ref Beacon*, select an extra RT-950 Pro as a flea-power sub-Hz carrier reference (`18–520 MHz`, auto-tracking the main dial, plus a 3rd-harmonic 40m mode).
4. **HF Pre-Align (`< 1 Hz`, `17m–10m`):** Click **HF Pre-Align (<1 Hz)** to pulse each node's internal 26 MHz BK4829 into its SI4732 (PA-off, zero RF), collapsing initial crystal spread across nodes before phase lock.
5. **Round-Robin Auto-Cal (`>= 18 MHz`):** Click **Auto-Cal** to have each node take a brief flea-power turn transmitting while the other nodes record it, automatically solving the N×N front-end phase-offset matrix.
6. **Closed-Loop Coherent TX Beamforming (`tx_beam.rs` / `coherent_tx_bench.py`, `18–520 MHz`):** Uses a monitor receiver (HackRF One, RTL-SDR, or spare RT-950 Pro) + orthogonal Walsh sub-Hz phase dithering to phase-lock N transmitting RT-950 Pros to `< 5°` and electronically steer their combined RF beam in azimuth:
```bash
python3 tools/coherent_tx_bench.py --r1 /dev/cu.usbserial-2120 --r2 /dev/cu.usbserial-2140 --freq 432200000 --flea
```

---

## 11. Side Accessory Connector & Programming Cable Hardware

Unlike handhelds that use a 2-pin Kenwood K1 (`2.5 mm` / `3.5 mm`) jack, the **Radtel RT-950 / RT-950 Pro** uses a **thumb-screw-secured, multi-pin pogo-pin side accessory connector** (physically patterned after the Motorola MotoTRBO / XPR / M6-style flat-contact side accessory block, with spring-loaded pogo pins on the mating cable).

- **USB Programming & Remote Cable:** Always use the dedicated **Radtel RT-950 / RT-950 Pro multi-pin pogo-pin USB programming cable** (CH340 USB-to-serial bridged to MCU `UART4` `PC10`/`PC11`). Seat the side block flush and tighten the thumb screw firmly before flashing or streaming audio. *(The USB-C port on the battery/body is for charging only.)*
- **Critical BTL Audio Amplifier Warning:** The RT-950 Pro drives external speakers with a **Bridge-Tied Load (BTL)** audio amplifier (`EXT SPK +` and `EXT SPK −` are both floating and isolated from chassis ground). **Do not** use generic Kenwood-to-Motorola adapters or unverified third-party speaker mics that tie speaker negative to ground — shorting either BTL speaker line to ground can damage the internal audio amplifier IC. Use only RT-950-wired accessories (such as the Radtel `MIC-950`).
- **External CW Paddle Wiring (`Pogo Port` in CW Settings):** Built-in keying works out of the box on the radio's **`PF1` (Dit)** and **`PF2` (Dah)** side buttons, over USB/BLE serial, or via an external 3.5 mm TRS paddle / straight key with zero radio modifications:
  - **Verified Off-the-Shelf Parts (~$14 total):**
    1. **Pogo-to-Kenwood K1 (2-pin) adapter (~$7):** *Audio Adapter with 2-Pin Plug for GP328Plus / Retevis RT29 / RT48 / RT82 / Ailunce HD1* (thumb-screw multi-pin pogo block to standard 2-pin Kenwood K1 socket).
    2. **4-wire Kenwood K1 pigtail (~$13 / 2-pack):** *Fumei 2PCS 4 Wires to K Plug Adapter (1.8 m Coiled Cable for Kenwood / Baofeng / HYT)* (or any 4-wire DIY Kenwood 2-pin K1 pigtail).
    3. **3.5 mm stereo (TRS) jack or plug** matching your paddle cable. *(Always verify wire colors by continuity to the K1 plug contacts with a multimeter.)*
  - **Pin-to-Pin Wiring Table (3.5 mm Paddle TRS → Kenwood K1 2-Pin Plug):**

    | Paddle 3.5 mm TRS | Kenwood K1 2-Pin Plug | RT-950 Pro Signal | Notes |
    | --- | --- | --- | --- |
    | **3.5 mm TRS Sleeve** (Common / GND) | **K1 2.5 mm TRS Sleeve** | Signal `GND` | Common ground return for both paddles |
    | **3.5 mm TRS Tip** (Dit) | **K1 3.5 mm TRS Sleeve** | `PE6` (Ext PTT, active-low) | Direct zero-RC digital GPIO — Dit paddle (or Straight Key tip) |
    | **3.5 mm TRS Ring** (Dah) | **K1 3.5 mm TRS Ring** | `PC15` (`ACC_DET`, ~75–90 ms net RC stretch) | Dah paddle (leave open for Straight Key); clean squeeze keying up to ~25 WPM (direct breakout recommended for 30–45 WPM) |
    | *(Not connected)* | **K1 2.5 mm TRS Tip** | Floating BTL `EXT SPK+` | **Leave unconnected & insulated — never ground!** |

  - **Setup in CW Mode:** Open **CW** (`2` on Hiram Hub) and explicitly select **`Paddle Src = Pogo Port`** (`MENU` → Paddle Src). Default **`AUTO`** only listens to the built-in `PF1`/`PF2` side buttons and BLE touch paddles so unplugging a speaker-mic or K1 adapter can never trigger transmission, and active USB Link / CAT sessions always pre-empt external paddles. In **`Pogo Port`**, internal speaker RX audio and CW sidetone stay unmuted automatically, and `PC15` switches to `InFloat` during Dah to trim its hardware RC release tail (~75 ms on short taps, ~90 ms when held). Verify in **Practice Mode** (`*`, zero RF) before transmitting, and switch away from `Pogo Port` (or exit CW) before unplugging a K1 adapter.
  - **High-speed 30–45 WPM direct pogo-pin breakout (recommended for fast semi-break-in iambic):** Wire **`PE6`** (Dit) and **`PC11`** (`UART4_RX`, Dah) directly to signal **`GND`** (leaving `ACC_DET` / `PC15` and `EXT SPK +/−` unconnected) and select **`Paddle Src = Pogo Port`**. Both `PE6` and `PC11` have zero hardware RC delay (1 ms polling, 2 ms `PC11` UART-glitch qualification, and 3 ms release debounce) for crisp 45 WPM semi-break-in keying.

---

## 12. Troubleshooting & Tips

- **Polar SSB audio sounds hum-modulated while plugged into USB:** Unplug the USB cable (or test via `--inject-hz 1500`). The RT-950 Pro's internal electret mic shares power/ground proximity with the USB serial line, so 1 kHz USB SOF pulses can couple in when tethered to a PC. On battery with physical PTT, the mic line is clean.
- **No TX / "TX-allowed band only":** Real-RF transmit requires a valid factory calibration block, a frequency inside your selected regulatory region (`MENU 0 8`), and a charged battery. Indoor bench tests can always use **`Output: Flea 0V`** (`--flea`) with `DAC2 = 0 V`.
- **FT8 / WSPR decodes look shifted by 30–100 Hz:** Run **`9` (Self-Cal)** in SSB or **`8` (Self-Calibrate)** in FT8/JS8/WSPR on that band (17m–10m), or check your UTC clock via GPS / **Sync WWV/CHU**.
- **Switching between Hiram Hub and Standard Ferrite:** Press **`BACK`** (`EXIT`) from any Hiram screen to return cleanly to **Hiram Hub** (shutting down all special DSP, BFO, and Digital QSO states). Press **`SIDE1`** on Hiram Hub for the built-in 3-page Console / Remote / Android App quick guide. From **Hiram Hub**, press **`0`** for **Standard Ferrite Home** (FM/AM VFOs & channels — **Main Hiram** retains full 1200-baud APRS packet/messaging while **Hiram Lab** swaps APRS out for RAD-950, RFI Hunter, and Hiram Lab; legacy Marine DSC, POCSAG Pager, NOAA SAME, Band Scope, FM Broadcast, DTMF, SSTV, and ACARS are evicted on ARM to provide flash headroom for the HF/weak-signal DSP stack). Press **`BACK`** on Home (or `MENU 0 3 8`) to return to **Hiram Hub**. Holding **`BACK`** from any screen jumps directly to Standard Ferrite Home.
