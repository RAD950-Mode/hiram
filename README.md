# Hiram — Official HF, VHF & UHF Weak-Signal Flavour of Ferrite for the Radtel RT-950 Pro

Website & Web Flasher: **[hiramfirmware.org](https://hiramfirmware.org)** · Operator Manual: **[docs/hiram-user-manual.md](docs/hiram-user-manual.md)** · Firmware Hacks: **[hiramfirmware.org/firmware-hacks/](https://hiramfirmware.org/firmware-hacks/)** · Engineering Blog: **[hiramfirmware.org/blog/](https://hiramfirmware.org/blog/)** · Community: **[`#flavour-hiram` on Ferrite Discord](https://discord.gg/fYygBVD2Kx)**

**Hiram** (named after Hiram Percy Maxim, W1AW) is the first **official flavour of [Ferrite](https://ferritefw.dev)** (`flavour-hiram`) — an open-source, bare-metal Rust firmware for the unmodified Radtel RT-950 Pro, maintained by **Matt, NQ6N** in collaboration with the Ferrite project (see [Hiram Is Becoming an Official Flavour of Ferrite](https://hiramfirmware.org/blog/hiram-ferrite-flavour/)). Hiram shares Ferrite's tested radio core, calibration protection, `.ffw` update format, and USB/BLE link protocol while compiling in a specialized HF/VHF/UHF weak-signal, Polar SSB, satellite, and RF-science stack. Hiram is independent of and not affiliated with or endorsed by Radtel.

## Quick Install & Web Console

Plug your RT-950 Pro into Chrome, Edge, or Brave (desktop or Android USB-OTG) with its multi-pin pogo-pin USB programming cable and open **[hiramfirmware.org/console/](https://hiramfirmware.org/console/)** (no local Rust toolchain required):

- **Install or 1-click update firmware** across all three Hiram builds (with automatic stock calibration backup on first install and direct updates on existing Hiram/Ferrite radios) via **[hiramfirmware.org/install/](https://hiramfirmware.org/install/)**.
- **Operate directly over USB** with live 12-bit PCM panafall & browser DSP, **FreeDV RADE V2** (`700D`/`700E`/`1600`), **SGP4 Satellite Pass Predictor** with auto-sync to the radio, **Share Remote** (private `/remote/<uuid>` link + 6-digit PIN + QR code), and a **persistent cross-mode QSO logbook** with ADIF 3.1.4 export, **LoTW** signing/upload & QSL sync, and optional email magic-link cloud sync.

## Three Hiram Builds

Because the AT32F403A has `948 KB` of usable application flash and `96 KB` of SRAM, Hiram ships three specialized builds from the same repository (selectable in [hiramfirmware.org/install/](https://hiramfirmware.org/install/) or via `tools/mkbtf.sh`):

| Build | File / Command | Highlights |
|---|---|---|
| **Standard Hiram** | `hiram-tx.ffw` / `tools/mkbtf.sh tx hiram` | Everyday HF/VHF/UHF operating, 2×6 Hiram Hub (`MENU 0 3 8`), Polar SSB, CW Skimmer, FT8/FT4/WSPR-2/JS8Call/BPSK31/RTTY/FM-Hell/QRSS, Meteor Scatter, SGP4 Satellites, Ionospheric Doppler, Phased-Array RX, and **full 1200-baud APRS & FX.25** (`#` & `V/M` = APRS Heard; `SIDE2` = APRS Messages). |
| **Hiram Lab** | `hiram-lab-tx.ffw` / `tools/mkbtf.sh tx hiram-exp` | Swaps APRS out to fit **Hiram Lab** (`SIDE2` on Hub / `MENU 0 3 9` — 5 zero-PA `DAC2 = 0 V` flea-power RF bench instruments plus `5 PA Self-Cal`, which keys TX and sweeps PA bias into a **50 Ω dummy load**), **RFI Hunter** (`V/M`), and **RAD-950 / RAD-950-60** (`#`). |
| **HiramSat** | `hiramsat-tx.ffw` / `tools/mkbtf.sh tx hiram-sat` | Experimental CubeSat / hosted-payload flight-computer build booting straight into the gold-on-obsidian Mission Screen (`MENU 0 3 0`; see [HIRAM-SAT.md](HIRAM-SAT.md)). |

## Modes Unlocked on the RT-950 Pro

Hiram boots into the **Hiram Hub** launcher (`0` opens Standard Ferrite Home; `MENU 0 3 8` returns to Hiram Hub):

- **Voice & CW:**
  - **SSB (`Hub 1`):** Live-microphone Polar EER SSB transmit with Physics-Informed Digital Predistortion (DPD), Predictive Coherent RF Blanking (`-28.4 dB` PEP IMD3), Onboard PA Self-Calibration (50 Ω dummy load), Personal Voice Setup, glitchless `±10 kHz` sliding-window SI4732 BFO receive on HF, adaptive Dual-BK4829 internal BFO on 6 m / 2 m / 70 cm, and browser **FreeDV RADE V2** (`700D`/`700E`/`1600`) via the Web Console.
  - **CW (`Hub 2`):** Raised-cosine zero-backwave CW TX, built-in `PF1`/`PF2` & pogo-pin accessory port iambic paddle keyer, 9 memories, simultaneous USB + BLE Kenwood TS-480 CAT, fast-flash 52-channel 128-pt Blackman FFT **CW Skimmer** (`OS-CFAR` + QRN surge gating), parabolic `±3 Hz` **Auto-Zero-Beat (Spot)**, **Skimmer QSY**, narrow CW APF, and sharp `SBCUTFLT=0` CW skirts.
- **Weak-Signal & Digital QSO:**
  - **FT8**, **FT4**, **WSPR-2**, **JS8Call**, **Polar BPSK31**, **RTTY (45.45 baud ITA2)**, **FM-Hell (Feld-Hell)**, and **QRSS (4 Hz DFCW)** (TX-only), plus **RAD-950 / RAD-950-60** in the Hiram Lab build — with on-MCU TX and on-MCU RX decoders.
- **Satellites & Scatter:**
  - **SGP4 FM & Linear SSB/CW Satellites (`Hub 9` / `MENU 0 3 6`):** Live Doppler-tracked split, `±50 Hz` linear (`±100 Hz` FM) fine trim, selectable `NAR`/`SSB`/`WID` IF filters, and **2-radio wireless full-duplex** with local Doppler extrapolation between 433.92 MHz companion sync bursts.
  - **Meteor & Propagation Scatter:** **MSK144**, **ISCAT-A/B**, **JT4A–G** (all TX + on-MCU RX), and **HSCW** (high-speed meteor CW TX).
- **RF Science & Coherent Arrays:**
  - **Phased-Array RX (`LINK 0x67`):** Coherent quadrature DDC streaming across **2+ unmodified RT-950 Pros** for HF low-band (160m/80m/40m) and VHF/UHF RX beamforming, MVDR null steering (`18.9 dB` measured cardioid null), and 360° Capon RDF using the cross-platform Rust desktop app ([tools/hiram-phased](tools/hiram-phased)), Android app ([RAD950-Mode/hiram-android](https://github.com/RAD950-Mode/hiram-android)), and BLE bridge ([tools/hiram-ble](tools/hiram-ble)).
  - **Ionospheric Doppler / SID** ([tools/iono_doppler.py](tools/iono_doppler.py)), plus **Hiram Lab** and **RFI Hunter** in the Hiram Lab build.
- **Web Console & Headless Remote CLI ([tools/hiram_remote.py](tools/hiram_remote.py)):** Operate directly over USB or share your radio from the browser at `hiramfirmware.org/console/`, or run `tools/hiram_remote.py` on a Raspberry Pi / shack PC for unattended 24/7 remote access with PSKReporter, WSPRnet, and Telnet DX Cluster feeds.
- **Kept from Ferrite:** Core VHF/UHF FM & AM, HF/SSB (`SI4732`), `SGP4` Satellites, GPS/BDS/GLONASS, USB & BLE Link, and full 1200-baud **APRS & FX.25** (in Standard Hiram).
- **Evicted on ARM for Flash/RAM Headroom:** ACARS, Band Scope, SSTV, POCSAG Pager, Marine DSC, NOAA SAME, DTMF, Broadcast FM, and VT100 full-screen terminal pages (APRS is also swapped out in Hiram Lab to fit RAD-950, RFI Hunter, and Hiram Lab).

## Building from Source

All workspace crates (including `digimodes/urad950`) live directly in this repository:

```bash
git clone https://github.com/RAD950-Mode/hiram.git
cd hiram

# Build & audit ARM release .btf / .ffw update packages
# (runs slowcheck, stackcheck, stallcheck, regcheck, flash dry-run, and ffw check)
tools/mkbtf.sh tx hiram       # Standard Hiram -> target/ferrite-hiram-tx.ffw
tools/mkbtf.sh tx hiram-exp   # Hiram Lab      -> target/ferrite-hiram-exp-tx.ffw
tools/mkbtf.sh tx hiram-sat   # HiramSat       -> target/ferrite-hiramsat-tx.ffw
tools/mkbtf.sh tx             # Standard Ferrite (clean upstream build from the same core)

# Run host unit tests (or `just test hiram` when just + cargo-nextest are installed)
cargo test --features ferrite-app/flavour-hiram -p ferrite-core -p ferrite-radio -p ferrite-app -p bk4829 --lib
python3 -m unittest -q tools/test_ffw.py

# Build the desktop Phased-Array console
(cd tools/hiram-phased && cargo build --release)
```

> **SI4732 SSB Patch Note:** Stock radio firmware and the SI4732 SSB patch are never included in this repository. To check or install your own radio's stock `.BTF` SSB patch over USB:
> ```bash
> python3 tools/ferrite_link.py <PORT> ssb-check
> python3 tools/ferrite_link.py <PORT> ssb-install /path/to/RT_950Pro_OEM.BTF
> ```

## License & Required Notice

Required Notice: Copyright 2026 Alex Harvey (https://ferritefw.dev)

Hiram is an official flavour of Ferrite and is licensed under the **PolyForm Noncommercial License 1.0.0** — see [LICENSE.md](LICENSE.md) and [TRADEMARKS.md](TRADEMARKS.md). Free for personal, amateur radio, educational, and noncommercial use; not for commercial sale.
