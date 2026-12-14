# Hiram — HF, VHF & UHF Weak-Signal Firmware for the Radtel RT-950 Pro

Website & Web Flasher: **[hiramfirmware.org](https://hiramfirmware.org)** · User Manual: **[docs/hiram-user-manual.md](docs/hiram-user-manual.md)**

**Hiram** (named after Hiram Percy Maxim, W1AW) is an open-source, bare-metal Rust firmware project for the unmodified Radtel RT-950 Pro, created by **Matt, NQ6N** and built on the [Ferrite](https://ferritefw.dev) firmware architecture. It is an **independent, unofficial derivative — not affiliated with, endorsed by, or supported by the Ferrite project or Radtel** (see [TRADEMARKS.md](TRADEMARKS.md)).

## Quick Install

You can back up your radio and flash the latest release directly in Chrome or Edge using the RT-950 Pro's multi-pin pogo-pin USB programming cable and the **[Hiram Web Install Console](https://hiramfirmware.org/install/)** (no local Rust toolchain required).

## Modes Unlocked on the RT-950 Pro

Hiram boots into the **Hiram Hub** launcher (`MENU 0` opens the classic Ferrite radio menu) and fits 19 operating modes inside the AT32F403A's `1,012 KB` Flash and `96 KB` SRAM:

- **Voice & CW:**
  - **SSB (`Hub 1`):** Live-microphone CESSB+ Polar EER SSB transmit, glitchless `±10 kHz` sliding-window SI4732 BFO receive, cross-band `rx_ppm` scaling, dual closed-loop anti-clip + RF Hang-AGC, `+32 dB` Adaptive Auto-Notch, and adaptive Dual-BK4829 internal BFO on 6 m / 2 m / 70 cm.
  - **CW (`Hub 2`):** Raised-cosine zero-backwave CW TX, built-in `PF1`/`PF2` & pogo-pin accessory port iambic paddle keyer, 9 memories, simultaneous USB + BLE Kenwood TS-480 CAT, fast-flash 52-channel 128-pt Blackman FFT **CW Skimmer** (`OS-CFAR` + QRN surge gating), parabolic `±3 Hz` **Auto-Zero-Beat (Spot)**, **Skimmer QSY**, narrow CW APF, and sharp `SBCUTFLT=0` CW skirts.
- **Weak-Signal & Digital QSO:**
  - **FT8**, **FT4**, **WSPR-2**, **JS8Call**, **RAD-950 / RAD-950-60**, **Polar BPSK31**, **RTTY (45.45 baud ITA2)**, **FM-Hell (Feld-Hell)**, and **QRSS (4 Hz DFCW)** — all with on-MCU TX and on-MCU RX decoders (TX-only for QRSS).
- **Scatter & Propagation:**
  - **MSK144** (TX + on-MCU RX), **ISCAT-A/B** (TX + on-MCU RX), **JT4A–G** (TX + on-MCU RX), **HSCW** (high-speed meteor CW TX), and **Linear SSB/CW Satellites** (`SGP4` Doppler-tracked split).
- **RF Science & Coherent Arrays:**
  - **Phased-Array RX (`LINK 0x67`):** Complex quadrature DDC streaming across 2–8 RT-950 Pros with the cross-platform Rust desktop app ([tools/hiram-phased](tools/hiram-phased)), Android app ([tools/hiram-phased-android](tools/hiram-phased-android)), and BLE bridge ([tools/hiram-ble](tools/hiram-ble)) for MVDR null steering, beam forming, and 360° Capon RDF.
  - **Ionospheric Doppler / SID** and **RFI Hunter**.
- **Web Remote CLI ([tools/hiram_remote.py](tools/hiram_remote.py)):** Connects a USB-attached RT-950 Pro to `hiramfirmware.org/remote/<uuid>` for remote control over the internet with PIN authentication and live panafall/skimmer telemetry.
- **Kept from Ferrite:** Core VHF/UHF FM & AM, HF/SSB (`SI4732`), `SGP4` Satellites, GPS/BDS/GLONASS, USB & BLE Link.
- **Evicted on ARM for Flash/RAM Headroom:** APRS, ACARS, Band Scope, SSTV, POCSAG Pager, Marine DSC, NOAA SAME, DTMF, Broadcast FM, and VT100 full-screen terminal pages.

## Building from Source

Hiram consumes [`urad950`](https://github.com/RAD950-Mode/rad950) as a sibling checkout (`../rad950/crates/urad950`):

```bash
# Clone Hiram and its sibling urad950 crate into the same parent directory
git clone https://github.com/RAD950-Mode/hiram.git
git clone https://github.com/RAD950-Mode/rad950.git
cd hiram

# Run host unit tests
cargo test -p ferrite-core -p ferrite-app

# Build the ARM release firmware image (AT32F403A, TX + sat-predict, no VT100)
cargo fw --features tx,sat-predict --no-default-features

# Check interrupt-task stack budgets
python3 tools/stackcheck.py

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

Hiram is derived from Ferrite and is licensed under the **PolyForm Noncommercial License 1.0.0** — see [LICENSE.md](LICENSE.md). Free for personal, amateur radio, educational, and noncommercial use; not for commercial sale.
