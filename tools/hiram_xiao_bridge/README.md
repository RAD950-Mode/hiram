# Hiram Phased RX — XIAO ESP32-S3 BLE-to-Wi-Fi TCP Bridge

Turns a $10 **Seeed Studio XIAO ESP32-S3** (with its U.FL external antenna snapped on) into a dedicated local BLE-to-Wi-Fi bridge for one nearby **Radtel RT-950 Pro** running Hiram.

Placing one XIAO right beside each radio removes host Bluetooth contention and short BLE range limits while speaking the exact same raw Ferrite/Hiram Link TCP `:9500` protocol as `tools/hiram_ble_bridge.py` (and transfers 1-to-1 to the `FGH100M-H` Wi-Fi HaLow add-on later).

## Features

- **Automatic RT-950 Pro discovery & `LINK-15.1` 115,200-baud speed unlock** (`HELLO` → `BAUD 115200` → BT513 `0xFF31` unlock → `!!!!` confirmation).
- **Multi-Wi-Fi priority list (up to 6 networks in NVS flash):** Save your lab Wi-Fi, phone Personal Hotspot (2.4 GHz), and field travel router. On boot or failover, the XIAO performs a fast scan and joins the highest-priority visible SSID immediately; if none are visible, it enters `HIRAM-NODE-<mac4>` AP mode and re-checks every 60 s so turning on a phone hotspot in the field auto-joins all nodes.
- **Dual zero-config discovery:** mDNS (`hiram-node-<mac4>.local` / `_hiram-node._tcp.local`) **plus** a 2 s **UDP broadcast beacon on port `9501`** (`{"type":"hiram-node",...}`) so Android hotspots work reliably even if multicast mDNS is blocked.
- **Raw Ferrite Link TCP bridge on port `:9500`** (`TCP_NODELAY`) + **Web UI on port `80`** (pin/unpin radio MAC, BLE scan picker, manage saved Wi-Fi priority list).

## Build & Flash (`esp32:esp32@3.3.13`)

```bash
arduino-cli compile \
  --fqbn esp32:esp32:XIAO_ESP32S3:PSRAM=opi,PartitionScheme=default_8MB \
  --output-dir target/hiram_xiao_bridge \
  tools/hiram_xiao_bridge
```

> **Note:** On `esp32:esp32@3.3.13`, do **not** pass `CDCOnBoot=cdc` — the board default already enables USB CDC.

## Wi-Fi Provisioning (Lab + Field Hotspot)

Either:

1. **Over USB serial (`115200` baud):**
   ```text
   wifi add "LabWiFi" "lab-password"
   wifi add "Matt-Hotspot-24G" "hotspot-password"
   wifi list
   ```
2. **Over Wi-Fi:** Join `HIRAM-NODE-<mac4>` and add networks in priority order at `http://192.168.4.1/`.
3. **Optional compile-time defaults (git-ignored `tools/hiram_xiao_bridge/secrets.h`):**
   ```cpp
   #define WIFI_NETWORKS { {"LabWiFi", "lab-pass"}, {"PhoneHotspot", "hs-pass"} }
   ```

## Use with `hiram-phased`

```bash
cargo run --release --manifest-path tools/hiram-phased/Cargo.toml -- \
  --ports tcp:hiram-node-a7d0.local:9500,tcp:hiram-node-xxxx.local:9500
```
