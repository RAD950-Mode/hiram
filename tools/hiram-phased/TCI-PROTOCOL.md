# Hiram Phased Array — TCI 1.9 Server & `hiram_*` Extension Spec

`hiram-phased` (and future Android & XIAO ESP32-S3 Hub implementations) exposes the entire N-element phased-array receiver as a **single virtual TCI 1.9 WebSocket SDR transceiver** (`ws://<host>:50001`).

Standard TCI clients (WSJT-X Improved, JTDX, RumLogNG, Log4OM, SDC) connect using standard TCI commands and silently ignore `hiram_*` messages. Array-aware controllers (Android app, web dashboard, scripts) use the exact same WebSocket to steer, switch modes, and calibrate the array live.

## Quick Start

```bash
# Headless TCI array server (4-radio simulator or live USB/XIAO TCP nodes)
cargo run --release --manifest-path tools/hiram-phased/Cargo.toml -- \
  --headless --tci-port 50001 \
  --ports tcp:hiram-node-a7d0.local:9500,tcp:hiram-node-xxxx.local:9500
```

Pass `--tci-port 0` to disable the TCI server.

## Standard TCI Commands

| Command | Direction | Behavior |
|---|---|---|
| `vfo:0,0,<hz>;` / `dds:0,<hz>;` | Client ↔ Server | Atomically retunes all array nodes to `<hz>` (`100 kHz – 500 MHz`). |
| `modulation:0,<mode>;` | Client ↔ Server | Sets/reports modulation (`usb`, `lsb`, `cw`, `am`, `digu`, `digl`). |
| `rx_enable:0,true;` | Client ↔ Server | Reports receiver enabled. |
| `rx_smeter:0,0,<dbm>;` | Server → Client | Periodic (2 Hz) beamformed array S-meter in dBm. |
| `audio_start:0;` / `audio_stop:0;` | Client → Server | Starts/stops binary TCI `RX_AUDIO_STREAM` (`type=1`, `48 kHz` stereo `f32`, 64-byte header). |
| `iq_start:0;` / `iq_stop:0;` | Client → Server | Starts/stops binary TCI `IQ_STREAM` (`type=0`, native `rate_hz` complex `f32`, 64-byte header). |

## Phased-Array Extensions (`hiram_*`)

| Command | Arguments | Behavior |
|---|---|---|
| `hiram_mode:<mode>;` | `manual`, `auto_null` (`mvdr`), `steer_null` (`lcmv`), `mrc` (`snr`/`mrc_cursor`), `mrc_az` (`beam`), `radio_a`, `radio_b` | Switches array combiner mode (query with `hiram_mode;`). |
| `hiram_steer:<az>[,<el>];` | `az` `0..360°`, optional `el` `0..90°` | Sets beam steering azimuth/elevation and switches polar handle to `Beam`. |
| `hiram_null:<az>[,<el>];` | `az` `0..360°`, optional `el` `0..90°` | Sets null azimuth/elevation and switches polar handle to `Null`. |
| `hiram_manual:<phase>,<gain>;` | `phase` deg, `gain` dB | Switches to Manual NCC-2 mode with exact phase & gain. |
| `hiram_cal:<action>;` | `start` (`autocal`), `stop`, `hf_prealign`, `clear`, `xyz,<x>,<y>,<z>`, `ref_on[,<offset_hz>]`, `ref_off` | Triggers or cancels array phase calibration / reference tracking. |
| `hiram_layout:<lay>[,<m>];` | `line`, `polygon`, `gps` + optional spacing in meters | Updates array geometry. |
| `hiram_3d:<true\|false>;` | `true` / `false` | Enables/disables 3D elevation beamforming. |
| `hiram_status;` | *(none)* | Returns key/value array snapshot (`freq`, `mode`, `az`, `el`, `null_az`, `floor_delta_db`, `ref_locked`, `cal_active`, `nodes`). |
| `hiram_nodes;` | *(none)* | Returns per-node telemetry (`R1\|UID\|port\|pkts=...\|drops=...\|batt=...\|pnt=...`). |
