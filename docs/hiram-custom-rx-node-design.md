# Custom Contest-Grade Distributed HF Receiver Node — Rev A Hardware Design Document

**Target Application:** Single-PCB, **RX-only**, purpose-built replacement for the Radtel RT-950 Pro + external wireless bridge — engineered for **160m–10m (1.8–30 MHz)** coherent **Phased RX**, **Collaborative RX (`COOP_RX`)**, and **RAD-950 / RAD-950-60** weak-signal reception in **high-RF contest environments** across 2 to 20+ node 2D/3D arrays.

**Locked-In Rev A Requirements:**
- **RX-Only:** Zero transmit path, zero mechanical T/R relay, minimum noise and maximum simplicity.
- **High-Z Active Short-Whip Input (Hi-Z / DXE Style) + 50 Ω Coax Bypass:** Onboard **TI `OPA810` JFET-input voltage-probe buffer** (`1 MΩ || <4 pF`, 140 MHz BW, 9 V headroom) switchable to a standard 50 Ω coax input — lets each node connect straight to a **1.5–4 m vertical whip + 2–4 short ground radials** with zero capacitive-divider loss and near-zero mutual coupling between array elements.
- **Onboard Wi-Fi HaLow + BLE:** **Quectel `FGH100M-H` (Morse Micro `MM6108`, 902–928 MHz)** soldered *directly onto the main PCB* alongside **`ESP32-S3-WROOM-1-N16R8`** (built-in BLE 5.0 + 2.4 GHz Wi-Fi). No stacked daughterboards, no external bridge, no proprietary pogo-pin programming cables.
- **Contest-Grade Front-End:** RF overload limiter + **0–31.5 dB high-IP3 digital step attenuator (`PE4312`)** + **6-band switched high-IP3 Bandpass Filter (BPF) bank** (`160m`, `80m`, `40m/30m`, `20m/17m`, `15m/12m`, `10m`) for >45 dB rejection of adjacent multi-op contest transmitters and AM broadcast.
- **Multi-Constellation GNSS + Z-Axis Ready (<$10):** **Quectel `LC76G` (`LC76GPAMD`, ~$6.62)** 4-constellation GNSS (`GPS + GLONASS + Galileo + BeiDou + QZSS`, `1PPS`) paired with an **Infineon `DPS310` precision barometric altimeter (~$1.80, ±2 cm relative Z-axis resolution)** = **$8.42 total**.

---

## 1. System Block Diagram

```mermaid
flowchart LR
  subgraph WHIP["0. Switchable High-Z Short-Whip Front-End"]
    W_IN["Whip Terminal / SMA\n(1.5-4m Vertical + Short Radials)"] --> W_ESD["90V GDT + 1M Bleed\n+ BAV199 Clamp\n+ Opt. 100pF Cap Pad"]
    W_ESD --> OPA["High-Z JFET Buffer\nTI OPA810 (9V Rail)\n1 MOhm || <4 pF -> 50 Ohm"]
    C_IN["50 Ohm Coax SMA\n(Bypass / Cal / Beverage)"] --> MODE["Input Select\n(PE4259 / Jumper)"]
    OPA --> MODE
  end

  subgraph RF["1. Contest-Grade 50 Ohm HF Front-End (Shielded Can)"]
    MODE --> LIM["Antiparallel RF Limiter\n(SMP1340 / BAV99)"]
    LIM --> ISO["1:1 Isolation\nTransformer\n(ADT1-1WT+)"]
    ISO --> DSA["Step Attenuator\nPE4312\n0..31.5 dB (+52 dBm IIP3)"]
    DSA --> BPF["6-Band Switched BPF\n2x PE42442 (+65 dBm IIP3)\n160 / 80 / 40-30 / 20-17 / 15-12 / 10m"]
    BPF --> QSD["Tayloe QSD Mixer\nSN74CBTLV3253\n+ 74LVC74 /4"]
    QSD --> INA["Low-Noise Diff\nBaseband Amp\n2x OPA1678"]
  end

  subgraph CLK["2. Coherent Timing, GNSS & Z-Axis"]
    GNSS["Quectel LC76G\n4-Constellation GNSS\n+ 1PPS (~$6.62)"] -->|"1PPS"| CAPT["ESP32-S3 MCPWM\nHardware Capture"]
    BARO["Infineon DPS310\nPrecision Barometer\n(±2 cm rel Z, ~$1.80)"] -->|"I2C"| MCU
    TCXO["25 MHz 0.5 ppm\nVCTCXO + MCP4725 DAC"] --> PLL["Si5351A-B-GT\nDual-Output Clock"]
    PLL -->|"CLK0: 4x f_LO"| QSD
    PLL -->|"CLK1: 12.288 MHz MCLK"| ADC
    PLL -.->|"CLK2: -50 dBm Self-Cal Tone"| ISO
  end

  subgraph DIG["3. Digitizer & Compute (Onboard)"]
    INA -->|"I & Q Analog"| ADC["24-bit Stereo I2S ADC\nTI TLV320ADC5140\n(106 dB DR, 3.3V-only, PGA)"]
    ADC -->|"I2S 48 kHz / 24-bit"| MCU["ESP32-S3-WROOM-1-N16R8\n16 MB Flash / 8 MB PSRAM\nOnboard BLE 5.0 + 2.4 GHz Wi-Fi"]
    CAPT --> MCU
  end

  subgraph NET["4. Onboard Wi-Fi HaLow (Far Right Edge)"]
    MCU -->|"HSPI + IRQ"| HALOW["Quectel FGH100M-H\n(Morse Micro MM6108)\n902-928 MHz Soldered Onboard"]
    HALOW --> ANT915["Edge SMA Female\n915 MHz Antenna"]
    MCU --> ANT24["Onboard 2.4 GHz PCB Ant\n(BLE Provisioning + Fallback)"]
  end

  subgraph PWR["5. Quiet Power Tree (12V LiFePO4 / 3S or 5V USB)"]
    BATT["12V LiFePO4 / 3S Li-Ion\n(or 5V USB-C Bench)"] --> LDO9["Quiet 9V LDO\nTI TPS7A4901\n(4 mA -> OPA810 Headroom)"]
    BATT --> LDOA["Analog/RF LDO\nTI TPS7A2030 (3.0 V)\n6.5 uVrms, 85 dB PSRR"]
    BATT --> LDOD["Digital/HaLow Rail\nPi-Filtered 3.3 V"]
    LDO9 --> WHIP
    LDOA --> RF
    LDOA --> CLK
    LDOA --> ADC
    LDOD --> MCU
    LDOD --> HALOW
  end
```

---

## 2. Why Tayloe QSD SDR Beats the RT-950 Pro's `SI4732-A10` (Especially in Contests)

| Metric | **Rev A: GPS-Locked Tayloe QSD + `TLV320ADC5140`** | **RT-950 Pro (`SI4732-A10`)** |
| :--- | :--- | :--- |
| **Dynamic Range (Blocking / SFDR)** | **~100–106 dB** (+ 31.5 dB step attenuator) | ~60 dB (easily desensed in a contest) |
| **Adjacent-Band Rejection** | **>45–55 dB** (dedicated 6-band switched BPF) | Wideband front-end only |
| **Output Bandwidth** | **48 kHz / 96 kHz True Complex I/Q** | ~3 kHz real audio only |
| **Inter-Node Gain Stability** | **Fixed linear gain + 1 dB calibrated PGA** | Uncontrollable internal AGC (corrupts nulls) |
| **Inter-Node Phase Coherence** | **GPS-disciplined VCTCXO + `Si5351A`** (`<0.01 Hz`) | Free-running 32.768 kHz XTAL (±10–50 Hz drift) |

---

## 3. Detailed Subsystem & Component Design

### 3.0 High-Z Active Short-Whip Buffer (`TI OPA810` — Hi-Z / DX Engineering Array Topology)
This is the exact principle behind **Hi-Z Antennas (K7TJR)**, **DX Engineering `RFA-1`/`AVS`**, **W8JI**, and **YCCC** short-vertical receive arrays:

- **Why it's essential for a short whip + short radials:** A 2.5 m (8 ft) vertical on 160m (`1.8 MHz`) looks like a `~25 pF` series capacitor ($X_C \approx -3,500\ \Omega$). Loading it directly with `50 Ω` throws away **~37 dB** of signal. Loading it with a **High-Z (`1 MΩ || <4 pF`) voltage-probe buffer** right at the base gives:
  1. **Flat, untuned response across 160m–10m** with zero matching coils.
  2. **Virtually zero element-to-element mutual coupling** (almost no RF current flows on each whip, so 8–20 elements won't detune each other even at tight spacing!).
  3. **Tiny ground-system requirement:** Because feedpoint current is microamps, **2–4 short 1.5–2 m wire radials on the grass** (or a single 1 m ground stake attached to the PCB's heavy ground lug) is plenty!
- **Recommended Op-Amp: TI `OPA810` (`OPA810IDBVR` SOT-23-5 or `OPA810IDR` SOIC-8, ~$3.50 @ qty 10 on DigiKey/Mouser)**
  - **JFET input:** `2 pA` bias current, `6.3 nV/√Hz` noise, `5 fA/√Hz` current noise, `<4 pF` input capacitance.
  - **HF Speed:** `140 MHz` small-signal BW (`70 MHz` GBWP), `200 V/µs` slew rate — flat phase and amplitude from 1.8 to 30 MHz!
  - **Massive Contest Headroom:** `4.75 V – 27 V` supply range at just **`3.7 mA`** quiescent current! Running it from a quiet **9 V linear LDO (`TPS7A4901`)** (when powered by a standard ham 12 V LiFePO4 / 3S Li-Ion pack) gives `~7.5 Vpp` linear swing before clipping (`>+20 dBm` equivalent) — preventing AM-broadcast or nearby-kW-TX intermodulation! *(And unlike discrete `J310` source followers, every `OPA810` has identical gain/phase to `<0.05 dB` / `<0.2°` across all 20 boards with zero FET hand-sorting!)*
- **Circuit Details:**
  - **Input Protection (before the JFET gate):** `90 V` Gas Discharge Tube (`<0.5 pF`) to the radial/ground-stake lug + `1 MΩ` 1206 static-bleed resistor + low-capacitance clamping diodes (**`BAV199`**, `<2 pF`, `5 nA` leakage) + series `100 Ω` gate protection resistor (`1.3 nV/√Hz` noise, negligible).
  - **Switchable Lossless Capacitive Pad (Contest Trick!):** A GPIO-switched `100 pF` C0G shunt capacitor (via a low-capacitance reed/MOSFET switch) forms a lossless capacitive voltage divider with the whip's ~25 pF capacitance, giving **-14 dB pre-amp attenuation** right at the whip if a 50 kW AM tower is 1 km away — boosting effective IP3 by +14 dB with zero noise penalty!
  - **Topology:** Non-inverting `G = +2` (`+6 dB`, using `499 Ω / 499 Ω` 0.1% resistors) driving a `49.9 Ω` series matching resistor → **exact `0 dB` unity voltage gain into the `50 Ω` downstream chain**! AC-coupled via `100 nF` C0G (biased at `V_CC / 2` via `470 kΩ` + `470 kΩ` bypassed with `10 µF` so the input impedance stays `~235 kΩ` — or `1 MΩ / 1 MΩ` for `500 kΩ`!).
  - **Dual-Input Flexibility (`High-Z Whip` vs. `50 Ω Coax`):** A `PE4259` SPDT switch lets you toggle each node in software between the **High-Z Short-Whip terminal** and a standard **50 Ω SMA coax jack** (for Beverages, loops, or lab calibration).
  - **Layout Rule:** Clear all ground/power copper pours directly underneath the High-Z input trace and `OPA810` `IN+` pin to keep stray shunt capacitance `<1 pF`!

### 3.1 Contest-Grade 50 Ω Front-End Protection & Attenuator
In a multi-op or Field Day contest environment, a transmitting antenna 50–150 m away can easily induce **+15 to +25 dBm** onto a receive array element:
1. **Input Connector:** Edge-launch **SMA female** (50 Ω).
2. **ESD & Overload Limiter:**
   - 100 kΩ static bleed resistor + low-capacitance TVS/GDT at input.
   - Antiparallel RF limiter diodes (**Skyworks `SMP1340-079LF`** PIN limiter or **`BAV99` / `HSMS-2822`** fast low-capacitance Schottky pair) behind a series `10 Ω` 0805 surge resistor (or fast 50 mA polyfuse) — clamps >+10 dBm induced RF safely with negligible insertion loss (`<0.15 dB`) and minimal IMD below 0 dBm.
3. **Galvanic Isolation Transformer:** **Mini-Circuits `ADT1-1WT+`** (0.4–800 MHz, ~$2.50) or **Coilcraft `WBC1-1L`** (~$1.50). Breaks common-mode shield currents and digital ground loops on 160m/80m.
4. **Digital Step Attenuator (DSA):** **pSemi `PE4312`** (~$1.80, 1 MHz – 4 GHz, **0 to 31.5 dB in 0.5 dB steps**, **+52 dBm IIP3**, SPI/parallel controlled by ESP32-S3). Lets the host dial in exact matched attenuation across all 20 nodes if a local transmitter is on the same band!

### 3.2 6-Band Switched Contest BPF Bank
To prevent a nearby kW transmitter on 80m or 40m from blocking reception on 160m or 20m, every band passes through a dedicated **5th-order Chebyshev bandpass filter** (C0G/NP0 0603 capacitors + high-Q shielded/air-core 0805/1008 inductors, or miniature T25-2 / T25-6 iron-powder toroids if hand-wound; SMD **Coilcraft `0805CS` / Wurth `WE-KI` / TDK `NLFC`** for 100% turnkey JLCPCB SMT assembly!).

- **RF Switches:** **2× pSemi `PE42442` (SP4T, +65 dBm IIP3, 0.35 dB loss)** + **2× `PE4259` (SPDT, +65 dBm IIP3)** — avoids the +30 dBm IP3 distortion limit of cheap CMOS muxes in contest fields!
- **Filter Bank Allocation (8 selectable paths via 3 GPIO select bits):**

| Slot | Band Coverage | Passband (-1 dB) | Contest Role |
| :---: | :--- | :--- | :--- |
| **0** | **160m** | `1.78 – 2.05 MHz` | Steep AM broadcast (<1.7 MHz) + 80m rejection (>45 dB) |
| **1** | **80m** | `3.45 – 4.05 MHz` | Rejects 160m + 40m transmitters |
| **2** | **40m (+30m)** | `6.90 – 10.2 MHz` | Covers 40m contest + 30m WARC (or narrow `6.9–7.35 MHz` for pure contest) |
| **3** | **20m (+17m)** | `13.8 – 18.3 MHz` | Covers 20m contest + 17m RAD-950 band |
| **4** | **15m (+12m)** | `20.8 – 25.1 MHz` | Covers 15m contest + 12m RAD-950 band |
| **5** | **10m** | `27.8 – 29.8 MHz` | Covers 10m contest + 10m RAD-950; rejects FM broadcast (88–108 MHz) |
| **6** | **Wideband Bypass** | `1.8 – 30 MHz` (32 MHz LPF) | General coverage / SWL / 60m |
| **7** | **50 Ω Self-Cal Load** | Internal 50 Ω termination | Noise-floor measurement + `Si5351A CLK2` phase/amplitude self-calibration |

> [!TIP]
> **50 Ω Self-Cal Slot (Path 7):** Switching the input to an internal 50 Ω load while weakly injecting `Si5351A CLK2` lets every node automatically measure and calibrate its own I/Q amplitude/phase balance and noise floor in the field before a contest starts!

### 3.3 Quadrature Sampling Detector (QSD) & 24-Bit ADC
- **Quadrature Divider:** **`SN74LVC74A`** (~$0.25) dividing `Si5351A CLK0` ($4 \times f_{\text{LO}}$) into exact 0°/90°/180°/270° clocks.
- **Commutating Mixer:** **`SN74CBTLV3253`** (~$0.40) into 4 × **47 nF C0G/NP0** capacitors (matched 1% or 2% tolerance for >40 dB raw image rejection before digital I/Q cal).
- **Baseband Differential Amplifier:** **2× TI `OPA1678`** (~$0.85 each; $4.5\text{ nV}/\sqrt{\text{Hz}}$, rail-to-rail) running from the quiet **3.0 V analog rail**, providing ~24 dB fixed gain + 22 kHz 2-pole Sallen-Key anti-aliasing filter.
- **24-Bit Stereo I2S ADC:** **TI `TLV320ADC5140`** (~$4.50) — runs directly on **3.0–3.3 V** (zero 5 V boost rail needed!), **106–120 dB dynamic range**, built-in **0–42 dB I2C programmable gain amplifier (1 dB steps)** for exact gain matching across all array nodes. *(Budget drop-in option: TI `PCM1808` ~$1.50 if you don't mind adding a tiny 5 V rail.)*

### 3.4 Multi-Constellation GNSS + Precision Z-Axis (<$10 Combined!)
For 3D phased arrays (hillslopes, multi-height towers, vertical elevation-angle nulling), raw single-band GPS altitude has ±3–5 m wander — far worse than horizontal X/Y. Combining a sub-$7 multi-constellation GNSS with a $1.80 precision barometer solves **both** precision timing and Z-axis elevation for **under $9 total**:

1. **GNSS Module:** **Quectel `LC76G` (`LC76GPAMD`)** — **~$6.62 @ qty 10 (LCSC) / ~$7.45 (DigiKey)**
   - **4 Concurrent Constellations:** GPS + GLONASS + Galileo + BeiDou + QZSS (Airoha AG3352 engine).
   - **Built-in LNA + SAW filter** (works great with a cheap $3 passive or active external GPS puck antenna via IPEX1/SMA).
   - **Accuracy & Timing:** 1.5 m CEP horizontal, clean **`1PPS`** timing output, ultra-low power (~25 mW tracking), stocked directly at LCSC for JLCPCB turnkey assembly.
   - *(Future RTK drop-in option: if you ever want cm-level absolute X/Y/Z without tape-measuring, Quectel **`LC29H(DA)`** dual-band L1+L5 RTK is ~$21 @ qty 10 on DigiKey.)*
2. **Z-Axis Relative Elevation Sensor:** **Infineon `DPS310`** (or **Bosch `BMP390`**) — **~$1.80 (LCSC)**
   - **Relative altitude resolution:** `±0.002 hPa` ≈ **`±2 cm` height precision**!
   - **How it works across the array:** Weather/barometric drift is identical across a 250 m field, so subtracting Node 0's live pressure from Node $k$'s live pressure (`ΔP → ΔZ`) yields **<15–20 cm real-time relative Z-axis elevation** for every node automatically — zero manual surveying, zero weather drift, and adds just 2 × 2.5 mm on the shared I2C bus!
3. **Coherent Clocking (GPSDO):**
   - **25.000 MHz 0.5 ppm VCTCXO** (**Kyocera `KT2520K`** / **ECS `ECS-TXO-2520MV`**, ~$1.80) + 12-bit I2C DAC (**`MCP4725`**, ~$0.70) disciplined in firmware to the `LC76G` `1PPS`.
   - Drives **`Si5351A-B-GT`** (~$1.20): `CLK0` = $4 \times f_{\text{LO}}$, `CLK1` = `12.288 MHz` ADC `MCLK`, `CLK2` = self-cal tone.
   - `LC76G` `1PPS` feeds an ESP32-S3 hardware capture timer synced to I2S `WS` (`LRCLK`) for sub-microsecond UTC sample timestamping.

### 3.5 Onboard MCU + Onboard Wi-Fi HaLow (All on One PCB!)
- **MCU + BLE/Wi-Fi:** **`ESP32-S3-WROOM-1-N16R8`** (~$3.50, 16 MB Flash, 8 MB PSRAM, dual-core 240 MHz + SIMD DSP, native USB-C, onboard BLE 5.0 + 2.4 GHz Wi-Fi).
- **Onboard Wi-Fi HaLow:** **`Quectel FGH100M-H` (`FGH100MABMD`)** (~$17.50 @ qty 10 on DigiKey/Mouser) — **13 × 13 mm FCC-certified SMD module** containing Morse Micro **`MM6108`** (902–928 MHz US ISM).
  - Solders **directly onto the PCB** (no stacking headers, no external bridge!).
  - Connected to ESP32-S3 over HSPI (`SCK`, `MOSI`, `MISO`, `CS`, `IRQ`, `RESET`, `WAKE`).
  - Feeds a right-edge **SMA female** jack for a rugged 915 MHz whip antenna.
  - Interoperates directly with your **Heltec `HC01P V2.0` Pi HAT AP**, **Morse Micro `HaLowLink 1`**, or **Heltec `HT-H7608`**.

### 3.6 Quiet Power Tree (Contest-Headroom 12 V / 3S Li-Ion OR 5 V USB-C)
160m (`1.8 MHz`) receivers are notoriously sensitive to switching-regulator harmonics (`400 kHz – 2.2 MHz`). Keep the power tree brutally clean:
- **Primary Field Power (Recommended for Contest Headroom):** Standard ham **12 V LiFePO4** or **3S Li-Ion** pack (9.6–14.4 V, e.g. 3–6 Ah → **20–40 hours** continuous contest runtime!):
  - **9.0 V High-Z Whip Rail (`V_WHIP_9V`):** **TI `TPS7A4901`** (~$1.60, ultra-low-noise `15 µVrms`, 150 mA linear LDO) — feeds the `OPA810` (`3.7 mA`) with **zero switching noise** and huge `7.5 Vpp` contest overload headroom!
  - **3.0 V Analog/RF Rail (`AVDD_3V0`):** Pre-regulated to ~4.0 V (or fed via quiet high-frequency `>2.5 MHz` shielded buck **`TPS62933` / `LM61440`** — switching well *above* 160m, heavily LC pi-filtered) followed by **TI `TPS7A2030`** (`6.5 µVrms`, `85 dB PSRR`) for VCTCXO, `Si5351A`, QSD, `OPA1678`, and `TLV320ADC5140`.
  - **3.3 V Digital/HaLow Rail (`DVDD_3V3`):** Quiet high-freq (`>2.5 MHz`) shielded buck + `BLM18PG121SN1` ferrite bead + `47 µF` bulk cap for `ESP32-S3`, `FGH100M-H`, and `LC76G`.
- **Compact 5 V USB-C / 1S Bench Option:** Powering via USB-C 5 V automatically powers the `OPA810` at **~4.8 V** (still linear and clean for bench/casual use, just slightly less extreme contest headroom than 9 V) and uses pure linear LDOs everywhere (zero switchers at all!).

---

## 4. PCB Layout & Shielding (4-Layer JLCPCB, ~95 × 50 mm)

- **Stackup:** JLCPCB 4-layer `JLC04161H-7628` (`L1: RF/Sig`, `L2: Solid Unbroken GND`, `L3: Zoned Power + I2C/SPI`, `L4: Decoupling + Battery/LEDs`).
- **3 Strict Spatial Zones (Left → Right):**
  1. **Zone 1 (Left 40 mm) — HF Front-End & Clocking:** Left-edge HF SMA → Limiter → `ADT1-1WT+` → `PE4312` → 6-Band BPF → QSD → `OPA1678` → `TLV320ADC5140` + VCTCXO/`Si5351A`. Covered by a **2-compartment stamped SMD RF shield can** (Compartment A: Limiter/DSA/BPF; Compartment B: QSD/Clock/ADC) with dense perimeter GND via stitching!
  2. **Zone 2 (Center 30 mm) — MCU, GNSS, Barometer & Power:** `ESP32-S3-WROOM-1` (2.4 GHz antenna overhang on top edge), `LC76G` (bottom-edge GPS IPEX/SMA), `DPS310` (small vent hole in enclosure for accurate barometric Z-axis), USB-C, `BQ24075`, LDOs.
  3. **Zone 3 (Right 25 mm) — Onboard HaLow:** `Quectel FGH100M-H` → 50 Ω coplanar waveguide → right-edge **915 MHz SMA female** (maximum physical separation ~95 mm from the HF SMA input!).

---

## 5. Updated Bill of Materials (BOM — Qty 10–20 Estimate)

| Subsystem | Part | Source | Est. Cost (Qty 10–20) |
| :--- | :--- | :--- | ---: |
| **4-Layer PCB** | 95 × 50 mm, controlled impedance | JLCPCB | $3.00 |
| **High-Z Whip Buffer** | **TI `OPA810` (`$3.50`) + `GDT` + `BAV199` + `PE4259` + `TPS7A4901` 9V LDO** | DigiKey / Mouser | **$6.20** |
| **Front-End Limiter + Iso** | `SMP1340` + `ADT1-1WT+` | DigiKey / Mouser | $3.00 |
| **Step Attenuator** | pSemi `PE4312` (0–31.5 dB, +52 dBm IIP3) | DigiKey / LCSC | $1.80 |
| **6-Band Contest BPF** | 2× `PE42442` + 2× `PE4259` + C0G caps + RF inductors | DigiKey / LCSC | $7.50 |
| **Tayloe QSD + Amps** | `SN74CBTLV3253` + `74LVC74A` + 2× `OPA1678` | LCSC / TI | $2.35 |
| **24-Bit I2S ADC** | TI `TLV320ADC5140` (106 dB DR, 3.3V, PGA) | DigiKey / LCSC | $4.50 |
| **Coherent GPSDO Clock** | `Si5351A-B-GT` + 25 MHz 0.5ppm VCTCXO + `MCP4725` | LCSC / DigiKey | $3.70 |
| **GNSS + Z-Axis (<$10!)** | **Quectel `LC76G` (`$6.62`) + Infineon `DPS310` (`$1.80`)** | LCSC / DigiKey | **$8.42** |
| **MCU + BLE / 2.4G Wi-Fi** | `ESP32-S3-WROOM-1-N16R8` | LCSC / DigiKey | $3.50 |
| **Onboard Wi-Fi HaLow** | **Quectel `FGH100M-H` (`FGH100MABMD`, MM6108)** | DigiKey / Mouser | **$17.50** |
| **Quiet Power Tree** | `TPS62933` (>2.5 MHz) + `TPS7A2030` + `TLV75733P` + USB-C | LCSC / DigiKey | $3.80 |
| **Mechanics / RF Cans** | 4× SMA/lug/IPEX, 2-bay RF shield can, passives, JST | LCSC / DigiKey | $4.80 |
| **Total Parts BOM** | **Complete Hi-Z Active Whip + Contest Coherent HaLow SDR** | | **~$70.07** |
| *(Value Option)* | *Swap `TLV320ADC5140` → `PCM1808` & 4-band BPF* | | *~$63.00* |

> [!NOTE]
> For **~$70/node** assembled, each board replaces a **$150+ commercial Hi-Z/DXE active vertical preamp**, a **$70 Radtel RT-950 Pro**, a **$20 XIAO+HaLow wireless bridge**, and a **GPSDO** — all in one pocket-sized weatherproof PCB that drops straight onto a 2.5 m whip + 4 short radials!

---

## 6. Next Steps to Take This Into Hardware
1. **Validate HaLow Backhaul First:** Use the **Heltec `HC01P V2.0` Pi HAT** + **Seeed XIAO ESP32-S3 + Seeed `FGH100M-H`** you just ordered to verify streaming bandwidth, latency, and mDNS auto-discovery with `hiram-phased` (exact same `ESP32-S3` + `FGH100M-H` chip pair as this custom PCB — **100% of the firmware transfers directly!**).
2. **Design & Simulate the 6-Band BPF:** Compute exact standard E12/E24 C0G capacitor + Coilcraft/TDK inductor values for the 6 Chebyshev BPFs (160m, 80m, 40/30m, 20/17m, 15/12m, 10m) and verify >45 dB adjacent-band rejection in SPICE/Python before KiCad schematic capture.
3. **KiCad Schematic & 4-Layer Layout:** Generate the schematic, JLCPCB-ready BOM/CPL, and order 5 assembled Rev A prototypes (~$350 total including PCBA setup) to measure 160m–10m MDS, IIP3, blocking dynamic range, and inter-node phase coherence on the bench.
