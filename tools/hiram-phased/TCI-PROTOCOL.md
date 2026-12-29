# Hiram Phased Array — TCI 1.9 Server & `hiram_*` Extension Spec

The **Hiram XIAO Array Hub** (and future Android Hub) exposes the entire N-element phased-array receiver as a **single virtual TCI 1.9 WebSocket SDR transceiver** (`ws://<host>:50001`).

Standard TCI clients (WSJT-X Improved, JTDX, RumLogNG, Log4OM, SDC) connect using standard TCI commands and silently ignore `hiram_*` messages. Array-aware consoles — the **Hub Web UI** (`http://<host>/`), the **Desktop App (`tools/hiram-phased`)**, and the **Android App** — use the exact same WebSocket for live Panafall, 360° Polar/RDF Radar, Elevation, 2D Map, beam steering, calibration, and 48 kHz audio.

## Standard TCI Commands

| Command | Direction | Behavior |
|---|---|---|
| `vfo:0,0,<hz>;` / `dds:0,<hz>;` | Client ↔ Hub | Atomically retunes all array nodes to `<hz>` (`100 kHz – 500 MHz`). |
| `modulation:0,<mode>;` | Client ↔ Hub | Sets/reports modulation (`usb`, `lsb`, `cw`, `am`, `digu`, `digl`). |
| `rx_enable:0,true;` | Client ↔ Hub | Reports receiver enabled. |
| `rx_smeter:0,0,<dbm>;` | Hub → Client | Periodic (2 Hz) beamformed array S-meter in dBm. |
| `audio_start:0;` / `audio_stop:0;` | Client → Hub | Starts/stops binary TCI `RX_AUDIO_STREAM` (`type=1`, `48 kHz` stereo `f32`, 64-byte header). |
| `iq_start:0;` / `iq_stop:0;` | Client → Hub | Starts/stops binary TCI `IQ_STREAM` (`type=0`, native `rate_hz` complex `f32`, 64-byte header). |

## Phased-Array Control Commands (`hiram_*`)

| Command | Arguments | Behavior |
|---|---|---|
| `hiram_mode:<mode>;` | `manual`, `auto_null` (`mvdr`), `steer_null` (`lcmv`), `mrc` (`snr`/`mrc_cursor`), `mrc_az` (`beam`), `radio_a`, `radio_b` | Switches array combiner mode (query with `hiram_mode;`). |
| `hiram_steer:<az>[,<el>];` | `az` `0..360°`, optional `el` `0..90°` | Sets beam steering azimuth/elevation. |
| `hiram_null:<az>[,<el>];` | `az` `0..360°`, optional `el` `0..90°` | Sets null azimuth/elevation. |
| `hiram_manual:<phase>,<gain>;` | `phase` deg (`-180..+180`), `gain` dB (`-24..+24`) | Switches to Manual NCC-2 mode with exact phase & gain. |
| `hiram_cal:<action>;` | `start`, `stop`, `clear` | Triggers, cancels, or clears array phase calibration. |
| `hiram_layout:<lay>[,<m>];` | `line`, `polygon`, `gps` + optional spacing in meters | Updates array geometry. |
| `hiram_3d:<true\|false>;` | `true` / `false` | Enables/disables 3D elevation beamforming. |
| `hiram_status;` | *(none)* | Returns key/value array snapshot (`freq`, `mode`, `az`, `el`, `null_az`, `null_el`, `layout`, `spacing`, `mode3d`, `floor_delta_db`, `cal_active`, `nodes`). |
| `hiram_nodes;` | *(none)* | Returns per-node telemetry (`R1\|UID\|ip:port\|pkts=...\|drops=...\|batt=...\|pnt=...`). |

## Phased-Array Live Telemetry Stream (Hub → Client, ~6 Hz)

| Frame | Format | Meaning |
|---|---|---|
| `hiram_spec:<raw0..127>\|<out0..127>;` | Two 128-bin integer dB arrays (DC at bin 64) | Dual-trace FFT spectrum (Channel 0 raw vs. combined beamformed output) for Panafall & Waterfall. |
| `hiram_polar:<p0..71>\|<r0..71>\|<sig_az>;` | 72 azimuth bins (`0..355°`, 5° step): array factor dB (`-40..0`), Capon RDF (`0..100`), peak azimuth deg (`-1` if none) | Live 360° Polar Pattern & Capon RDF radar. |
| `hiram_el:<e0..18>\|<er0..18>;` | 19 elevation bins (`0..90°`, 5° step): array factor dB, Capon RDF (`0..100`) | Live elevation slice pattern. |
| `hiram_map:<x0>,<y0>,<z0>\|...;` | ENU coordinates in meters per active element | 2D/3D array geometry map. |
