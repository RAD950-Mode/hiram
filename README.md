# Hiram — HF & Weak-Signal Firmware for the RT-950 Pro

Website: **[hiramfirmware.org](https://hiramfirmware.org)**

**Hiram** (named after Hiram Percy Maxim, W1AW) is an unofficial HF and weak-signal amateur radio firmware variant built from [Ferrite](https://ferritefw.dev). It is **not affiliated with or supported by the Ferrite project** (see [TRADEMARKS.md](TRADEMARKS.md)).

## Why Hiram Exists

The RT-950 Pro's AT32F403A MCU has `1,010 KB` of usable application Flash and `96 KB` of SRAM. Upstream Ferrite already uses ~95–98% of both for its broad VHF/UHF/utility feature set. Hiram trades unused VHF utility decoders (**SSTV**, **POCSAG Pager**, **DSC**) for dedicated HF & weak-signal operating capabilities while keeping core VHF/UHF, Satellites, APRS/KISS, and ACARS intact.

## Included HF & Weak-Signal Features

- **RAD-950 & RAD-950-60 (`MENU 0 3 8`):** On-radio weak-signal digital QSO mode (`urad950`, 15 s & 60 s LDPC frames, automatic OTA slot sync, chat, rendezvous, grids overview, persistent flash QSO log, HackRF/desktop interop).
- **RTCW (`MENU 0 3 9`):** Real-time CW training & operating helper.
- **RFI Hunter (`MENU 0 3 10`):** Multi-band local noise / interference hunting tool.
- **Multi-Radio Phased-Array RX (`msg::PHASED_IQ = 0x67`):** On-radio `no_std` fixed-point quadrature DDC (`24 kHz → 250 sps` zero-drop BLE / `500` / `1000 sps` USB complex `i8`) + desktop console (`tools/phased_app.py` + `tools/phased_ui.html`) featuring:
  - Simultaneous multi-radio HF/MF tuning (630m, 160m CW, 80m CW, 40m CW, 20m, WWV/CHU & broadcast beacons)
  - Live dual-trace spectrum + scrolling waterfall with Panafall Floor/Range controls & Web Audio CW filter
  - 360° Polar Null/Beam steering, NCC-2 manual phase/gain sliders, Auto-Null QRM (MVDR), simultaneous **Steer+Null (MVDR)**, MRC, and live 360° Capon RDF
  - Integrated flea-power **HackRF One GPSDO Reference Beacon** controller for continuous `< 1°` LO/phase lock
  - Live **GPS PNT Array Survey** (`LINK-66`) & 2D top-down Array Map
  - In-UI **USB / BLE Scanner** and live port switcher (`USB`, `ble:...`, `tcp:IP:PORT`)
- **Kept from Ferrite:** Full VHF/UHF, HF/SSB (`SI4732`), Broadcast FM, Satellites (`sgp4`), APRS / KISS, ACARS, Band Scope, Frequency Counter, Tone Search.
- **Removed for Flash & Stack Headroom:** SSTV, POCSAG Pager, DSC.

## Building

```bash
# ARM TX firmware (AT32F403A)
cargo fw --features tx --target-dir /tmp/ferrite-arm-target

# Desktop Phased-Array Console (160m CW simulator or live USB/BLE/TCP radios)
python3 tools/phased_app.py --sim --open
python3 tools/phased_app.py --ports /dev/ttyUSB0 /dev/ttyUSB2 --freq 1.825e6 --rate 1000 --open
```

## License & Required Notice

Required Notice: Copyright 2026 Alex Harvey (https://ferritefw.dev)

Hiram is derived from Ferrite and is licensed under the **PolyForm Noncommercial License 1.0.0** — see [LICENSE.md](LICENSE.md). Free for personal, amateur, educational, and noncommercial use; not for commercial sale.
