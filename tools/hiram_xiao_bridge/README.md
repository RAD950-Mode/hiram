# Hiram Phased RX — XIAO ESP32-S3 BLE-to-Wi-Fi TCP Bridge

Turns a $10 **Seeed Studio XIAO ESP32-S3** (with its U.FL external antenna snapped on) into a dedicated local BLE-to-Wi-Fi bridge for one nearby **Radtel RT-950 Pro** running Hiram.

Placing one XIAO right beside each radio removes host Bluetooth contention and short BLE range limits while speaking the exact same raw Ferrite/Hiram Link TCP `:9500` protocol as `tools/hiram_ble_bridge.py` (and transfers 1-to-1 to the `FGH100M-H` Wi-Fi HaLow add-on later).

## Features

- **Automatic RT-950 Pro discovery & `LINK-15.1` 115,200-baud speed unlock** (`HELLO` → `BAUD 115200` → BT513 `0xFF31` unlock → `!!!!` confirmation).
- **Raw Ferrite Link TCP bridge on port `:9500`** (`TCP_NODELAY`) + **mDNS** (`hiram-node-<mac4>.local` / `_hiram-node._tcp.local`).
- **Auto-pin strongest RSSI or pin a specific radio MAC** saved in ESP32 NVS flash via the built-in web UI (`http://hiram-node-<mac4>.local/`) or USB serial CLI.
- **Captive Wi-Fi setup portal** (`HIRAM-NODE-<mac4>` AP on first boot) + optional git-ignored `secrets.h` (`#define WIFI_SSID "..."` / `#define WIFI_PASS "..."`).

## Build & Flash (`esp32:esp32@3.3.13`)

```bash
arduino-cli compile \
  --fqbn esp32:esp32:XIAO_ESP32S3:PSRAM=opi,PartitionScheme=default_8MB \
  --output-dir target/hiram_xiao_bridge \
  tools/hiram_xiao_bridge
```

> **Note:** On `esp32:esp32@3.3.13`, do **not** pass `CDCOnBoot=cdc` — the board default already enables USB CDC.

## First-Time Wi-Fi Provisioning

Either:

1. **Over USB serial (`115200` baud):** type `wifi <ssid> <password>` (or `wifi "<ssid with spaces>" "<pass>"`), or
2. **Over Wi-Fi:** join the `HIRAM-NODE-<mac4>` open AP and enter your 2.4 GHz Wi-Fi credentials at `http://192.168.4.1/`.

## Use with `hiram-phased`

```bash
cargo run --release --manifest-path tools/hiram-phased/Cargo.toml -- \
  --ports tcp:hiram-node-a7d0.local:9500,tcp:hiram-node-xxxx.local:9500
```
