# Hiram Phased RX — Standalone XIAO ESP32-S3 Array Hub (AP + Beamformer + TCI 1.9 Server)

Turns a single $10 **Seeed Studio XIAO ESP32-S3** (with its U.FL external antenna) into a pocket-sized Phased-Array SDR controller — **no PC or external router required**:

- **Field AP or Lab Wi-Fi:** Joins your saved Lab Wi-Fi / Phone Hotspot (`ws://hiram-array.local:50001`), OR automatically hosts the **`HIRAM-ARRAY`** 2.4 GHz Field AP (`192.168.4.1`, up to 8 stations) so your `hiram_xiao_bridge` radio nodes auto-join it!
- **Zero-Config Node Discovery:** Listens on **UDP `:9501`** for `hiram_xiao_bridge` discovery beacons, connects TCP `:9500` to up to **6 live RT-950 Pro nodes**, decodes 64-sample BFP4 I/Q, and retunes all radios atomically. *(Runs a built-in 4-element simulator automatically when 0 live nodes are connected so you can test TCI clients anytime.)*
- **Onboard Phased-Array DSP:** Manual NCC-2, Auto-Null MVDR (`N×N` complex Gauss-Jordan), Steer+Null MVDR, SNR-maximizing MRC, Delay-and-Sum steering (`Az/El`), Radio A/B, one-click array phase calibration, and 48 kHz float32 audio upsampling.
- **TCI 1.9 WebSocket Server (`:50001`):** Speaks the exact [TCI-PROTOCOL.md](../hiram-phased/TCI-PROTOCOL.md) contract (standard `vfo`, `modulation`, `rx_smeter`, binary `RX_AUDIO_STREAM` & `IQ_STREAM` plus `hiram_mode`, `hiram_steer`, `hiram_null`, `hiram_cal`, `hiram_status`, `hiram_nodes`).
- **Web Dashboard (`:80`) & USB Serial CLI (`115200` baud).**

## Build (`esp32:esp32@3.3.13`)

```bash
arduino-cli compile \
  --fqbn esp32:esp32:XIAO_ESP32S3:PSRAM=opi,PartitionScheme=default_8MB \
  --output-dir target/hiram_xiao_hub \
  tools/hiram_xiao_hub
```

> **Note:** Do **not** pass `CDCOnBoot=cdc` on `esp32:esp32@3.3.13` — the board default already enables USB CDC.

## Field Workflow

1. Save `"HIRAM-ARRAY"` (open, or with your chosen WPA2 password) into each `hiram_xiao_bridge` node's 6-slot Wi-Fi list.
2. Power on the Hub XIAO and your node XIAOs off USB battery banks.
3. Connect your phone or laptop to **`HIRAM-ARRAY`** (`192.168.4.1`), open **`http://192.168.4.1/`** for live control, and point any TCI client (WSJT-X Improved, JTDX, Android app, etc.) at **`ws://192.168.4.1:50001`**.
