# Z-Axis (3D) Phased Array Architecture & Implementation Plan

> **Scope:** Physics reference, RF design tradeoffs, RT-950 Pro (`ferrite` / `hiram`) firmware changes, and `tools/hiram-phased` desktop application changes needed to upgrade Hiram from a 2D planar array `(x, y)` to a full 3D `(x, y, z)` phased/interferometric receiver array.

---

## 1. Overview & Why Z-Axis Matters

Adding a Z axis does **not** raise the theoretical white-noise peak gain ceiling: $N$ coherent elements always top out at $10 \log_{10}(N)\text{ dB}$ against uniform isotropic noise whether they sit in 1D, 2D, or 3D.

Where 3D vertical aperture delivers **real HF SNR improvement** is in two situations that occur constantly at real stations:

1. **Same-Azimuth Elevation Discrimination (Nulling Groundwave RFI / High-Angle QRM):**
   In a flat 2D horizontal array ($z_k = 0$), element phase varies with elevation angle $\theta$ strictly as $\cos\theta$:
   $$\phi_{\text{horiz}} = \frac{2\pi}{\lambda}\big[(x_k - x_0)\sin\alpha + (y_k - y_0)\cos\alpha\big]\cos\theta$$
   Near the horizon, $\cos\theta$ is nearly flat ($\cos 0^\circ = 1.00$, $\cos 15^\circ = 0.966$). A horizontal array has very little leverage to separate a **$0^\circ$ local groundwave noise source** (neighbor's solar inverter, plasma TV, power-line noise) from a **$15^\circ$ skywave DX signal** coming down the exact same compass bearing.

   Adding vertical separation ($\Delta z$) adds a $\sin\theta$ term:
   $$\phi_z = \frac{2\pi}{\lambda}(z_k - z_0)\sin\theta$$
   Because $\sin\theta$ has its **steepest slope right at the horizon** ($\sin 0^\circ = 0$, $\sin 15^\circ = 0.259$, $\sin 30^\circ = 0.500$), MVDR / Capon or LCMV beamforming can place a deep null on $0^\circ$ groundwave RFI — or on $60^\circ\text{--}85^\circ$ high-angle NVIS QRM — while preserving gain on $10^\circ\text{--}25^\circ$ DX at the **exact same azimuth**. When local QRM dominates the band floor, that easily translates to **10–30+ dB of practical SNR gain**.

2. **Terrain & Multi-Level Phase Correction:**
   Even without tall towers, real deployments span sloped yards, hillsides, balconies, or roofs. On 40m–10m, an unmodeled $5\text{--}15\text{ m}$ height difference produces $45^\circ\text{--}180^\circ$ of phase error that defocuses 2D geometric steering and fills in nulls. Recording $z_k$ eliminates that loss and converts natural site slope into usable vertical aperture.

---

## 2. RF & Array Physics Reference

### 2.1 3D Steering Vector (ENU Convention)

Matching `tools/hiram-phased/src/dsp.rs` (`x` = East, `y` = North, `z` = Up; azimuth $\alpha$ clockwise from North where $0^\circ = \text{N}, 90^\circ = \text{E}$; elevation $\theta \in [0^\circ, 90^\circ]$ above the local horizon):

$$a_k(\alpha, \theta) = \exp\!\left(j\,\frac{2\pi}{\lambda}\Big[\big((x_k - x_0)\sin\alpha + (y_k - y_0)\cos\alpha\big)\cos\theta + (z_k - z_0)\sin\theta\Big]\right)$$

* Setting $z_k = 0$ and $\theta = 0^\circ$ reduces identically to the existing 2D horizontal `steering_vec(az_deg)` formula.
* Noise-Sense (`AUX`) nodes continue to get $a_k = 0$ so MVDR treats them strictly as reference noise sensors without affecting desired-signal steering or DOA.

### 2.2 Band-by-Band Vertical Aperture ($\Delta z / \lambda$)

To steer or null cleanly in elevation, vertical aperture should generally be $\Delta z \gtrsim 0.15\lambda\text{--}0.25\lambda$ (though adaptive MVDR still extracts useful nulls at $\sim 0.1\lambda$ against very strong local RFI).

Example using a **60 ft ($18.3\text{ m}$) building roof + ground-level split**:

| Band | Wavelength $\lambda$ | $\Delta z / \lambda$ at $\Delta z = 18.3\text{ m}$ (60 ft) | Phase diff $\delta$ ($0^\circ$ RFI vs $15^\circ$ DX) | Elevation Steering / Nulling Verdict |
| :--- | :--- | :--- | :--- | :--- |
| **160m** | $160\text{ m}$ | $0.11\lambda$ | $10.7^\circ$ | Marginal for geometric steering; adaptive MVDR still gets usable groundwave attenuation against strong RFI |
| **80m** | $80\text{ m}$ | $0.23\lambda$ | $21.3^\circ$ | **Sweet spot** for steepening low-angle nulling without grating lobes |
| **40m** | $40\text{ m}$ | $0.46\lambda$ | $42.6^\circ$ | **Ideal half-wave aperture**; full $180^\circ$ elevation control, zero grating lobes |
| **20m** | $20\text{ m}$ | $0.91\lambda$ | $85.3^\circ$ | **Very sharp** elevation nulling ($\sim 90^\circ$ leverage between $0^\circ$ and $15^\circ$), still under $1\lambda$ |
| **15m** | $14\text{ m}$ | $1.31\lambda$ | $121.8^\circ$ | Sharp nulling; a pure 2-tier ($0'/60'$) split creates vertical grating lobes unless broken up by $(x,y)$ spread or a mid-height node |
| **10m** | $10\text{ m}$ | $1.83\lambda$ | $170.5^\circ$ | Very sharp nulling with grating lobes in pure 2-tier geometry (mitigated by $x,y$ scatter + adaptive MVDR) |

### 2.3 Roof/Ground Split Ratio & Post-Null Array Gain

For a 2-tier array of $N_{\text{gnd}}$ ground nodes and $N_{\text{roof}}$ roof nodes ($N = N_{\text{gnd}} + N_{\text{roof}}$), placing a deterministic null on an interferer separated in vertical phase by $\delta = \frac{2\pi \Delta z}{\lambda}(\sin\theta_{\text{DX}} - \sin\theta_{\text{int}})$ yields a residual white-noise array gain of:

$$G_{\text{null}} = \frac{4\,N_{\text{gnd}}\,N_{\text{roof}}}{N}\,\sin^2\!\left(\frac{\delta}{2}\right)$$

Evaluated for an **8-node array** at optimal vertical separation ($\delta = 180^\circ$):

| Split (Ground / Roof) | Max post-null white-noise gain | Penalty vs. ideal 8-node ($+9.0\text{ dB}$) | Notes |
| :--- | :--- | :--- | :--- |
| **1 ground + 1 roof** ($N=2$) | $+3.0\text{ dB}$ ($2.0\times$) | $0\text{ dB}$ (for $N=2$) | Plus **15–30+ dB** same-bearing QRM cancellation |
| **7 ground + 1 roof** ($N=8$) | $+5.4\text{ dB}$ ($3.5\times$) | $-3.6\text{ dB}$ | Single roof node must carry the inverse weight of 7 ground nodes, raising its thermal-noise share |
| **6 ground + 2 roof** ($N=8$) | $+7.8\text{ dB}$ ($6.0\times$) | $-1.2\text{ dB}$ | Sweet spot starts around **25%** elevated nodes |
| **5 ground + 3 roof** ($N=8$) | $+8.8\text{ dB}$ ($7.5\times$) | $-0.2\text{ dB}$ | Essentially full 8-element white-noise gain preserved |
| **4 ground + 4 roof** ($N=8$) | **$+9.0\text{ dB}$ ($8.0\times$)** | **$0.0\text{ dB}$** | Symmetric split: maximum post-null SNR |

Key takeaways:
* **Not capped at 3 dB:** Even **1 roof node** creates a vertical degree of freedom worth **15–30+ dB** when rejecting strong same-azimuth RFI, and up to $+5.4\text{ dB}$ ($N=8$) to $+6.0\text{ dB}$ (large $N$) white-noise gain on top of that.
* **25%–50% elevated nodes** eliminates nearly all of the post-null white-noise penalty.
* **$K$ distinct height tiers give $K - 1$ simultaneous elevation nulls:** Ground + roof (2 tiers) gives 1 elevation null; adding a mid-floor balcony or hill tier (3 tiers) lets MVDR null $0^\circ$ groundwave RFI *and* $75^\circ$ NVIS QRM simultaneously along the same azimuth.

### 2.4 Practical RF & Geometric Caveats

1. **Ground Reflection & Image-Antenna Effects:**
   Over lossy earth, a vertical whip $1\text{ m}$ above ground and an identical whip $18.3\text{ m}$ up on a roof experience different ground-reflection image phases and impedance loading.
   * *Sloped hillside terrain* (all whips mounted at the same height above local earth) stays cleanest for pure delay-and-sum geometric steering.
   * *Mixed roof + ground tiers* work well under **adaptive MVDR / Capon**, which learns the true complex spatial covariance $R$ directly from the data without requiring an analytical ground-reflection model.

2. **The 3D Slant-Range Calibration Pitfall:**
   Both **1-click `CAL` calibration** and **continuous off-center Ref Beacon tracking** (`dsp.rs:calibrate_known_xy`, `ref_track`) subtract the geometric propagation delay $d_k = \|\mathbf{p}_k - \mathbf{b}\|$.
   If a reference beacon sits on the ground $15\text{ m}$ horizontally from a $60'$ ($18.3\text{ m}$) roof node:
   * 2D horizontal distance: $15.00\text{ m}$
   * True 3D slant range: $\sqrt{15.0^2 + 18.3^2} = 23.66\text{ m}$
   * Error if Z is ignored: **$8.66\text{ m}$**, which is **$78^\circ$ of phase error on 40m** and **$156^\circ$ on 20m** — corrupting array calibration for every roof node. All calibration distances *must* use 3D Euclidean slant range.

3. **L1 GNSS Vertical Precision & Building-Wall Multipath:**
   Single-frequency L1 GNSS (`ATGM336H`) vertical GDOP is $\approx 1.5\text{--}2\times$ worse than horizontal ($\sim \pm 3\text{--}5\text{ m}$ single-epoch, $\sim \pm 1\text{--}2\text{ m}$ relative $\Delta z$ under clear-sky stationary averaging).
   * Right beside a $60'$ building, sky blockage and wall reflections can bias ground-node GPS altitude by several meters.
   * On **80m–40m**, common-view stationary GNSS averaging (gated by `kind == 3` and low HDOP) is usable directly.
   * On **20m–10m** (or tight urban canyons), operators need a per-node **manual `Z` override** (e.g., tape-measured `0.0 m` ground / `+18.3 m` roof) — and future custom PCB nodes include the **`DPS310` barometer** ($\pm 2\text{ cm}$ relative height; see [hiram-custom-rx-node-design.md](./hiram-custom-rx-node-design.md)) to lock relative $\Delta z$ cleanly on all bands.

---

## 3. Data Flow Architecture

```mermaid
flowchart LR
    GPS["ATGM336H GNSS ($GNGGA alt_dm)"] -->|"firmware/src/tasks/gps.rs -> POSITION"| APP["ferrite-app Fix (lat, lon, alt_dm, sats, hdop)"]
    APP -->|"PHASED_IQ (0x67) subcmd 4 [18 B]"| LINK["hiram-phased/src/link.rs (NodeGpsFix)"]
    LINK -->|"HDOP-weighted 3D average"| ENU["compute_enu_3d + manual Z override"]
    BARO["Future Custom PCB (LC76G + DPS310)"] -.->|"HaLow / UDP PNT + baro dZ"| ENU
    ENU -->|"elements_xyz() + beacon_xyz"| DSP["PhasedDsp 3D (steering_vec(az, el), slant CAL, MVDR/LCMV)"]
    DSP -->|"az + el pattern cuts"| UI["egui UI (EL slider, Array Map Z badges, Elev Cut plot)"]
```

---

## 4. Radio Firmware Implementation (`ferrite` / `hiram`)

### 4.1 Current Firmware Audit

The radio's GPS stack already captures elevation to **decimeter ($0.1\text{ m}$) resolution**; it just stops short of the wire protocol:

| Layer | File & Location | Current State |
| :--- | :--- | :--- |
| **GPS Module Init** | [firmware/src/tasks/gps.rs](../firmware/src/tasks/gps.rs#L359-L366) | Already configures ATGM336H for tri-constellation (`PCAS04,7`) and Stationary Kalman dynamics (`PCAS11,1`). |
| **NMEA Parser** | [crates/ferrite-core/src/gps.rs](../crates/ferrite-core/src/gps.rs#L262-L271) & [L365-L386](../crates/ferrite-core/src/gps.rs#L365-L386) | Already parses `$GNGGA` field 9 (MSL altitude) into `GpsFix.alt_dm: i32` (decimeters) and populates `used` and `hdop10`. |
| **App Fix Struct** | [crates/ferrite-app/src/data.rs](../crates/ferrite-app/src/data.rs#L240-L253) & [radio_data.rs](../crates/ferrite-app/src/radio_data.rs#L220-L233) | `fix_of(g, now_ms)` truncates `alt_m: g.alt_dm / 10` (losing $0.1\text{ m}$ precision; $0.9\text{ m}$ rounding noise on 20m/10m). |
| **Link Record (`LINK-66`)** | [crates/ferrite-app/src/link.rs](../crates/ferrite-app/src/link.rs#L1595-L1606) | `radio_record()` packs 14 bytes (`watch, bsave, kind, sound, lat, lon, age`) — **no altitude, no HDOP, no sat count**. |
| **Phased IQ Control (`0x67`)** | [crates/ferrite-app/src/link.rs](../crates/ferrite-app/src/link.rs#L561-L600) | Handles subcommands `[0]` (stop), `[1, ...]` (start), `[2, ...]` (atomic tune), `[3, ...]` (push status). Subcommands `>= 4` return `Status::BadArg`. |

### 4.2 Existing Protocol Bug Found in `tools/hiram-phased/src/link.rs`

Audit note: [tools/hiram-phased/src/link.rs](../tools/hiram-phased/src/link.rs#L20) currently defines `const FRAME_RADIO_RECORD: u8 = 0x66;` and sends `[0x66]` in `request_gps()`.
In [crates/ferrite-core/src/link.rs](../crates/ferrite-core/src/link.rs#L237), frame type `0x66` is actually **`msg::RAD950_TX`**, whereas `LINK-66` (`what::RADIO = 14`) is read via `msg::READ` (`0x10`) and returns 14 bytes rather than 11. Live GPS polling from the Rust desktop app is therefore currently failing silently unless routed correctly.

### 4.3 Recommended Protocol Extension: `PHASED_IQ` (`0x67`) Subcommand `4`

Rather than changing `RADIO_LEN` (14 → 18 bytes on `what::RADIO`, which touches shared Ferrite storage/link contracts and tests like `radio_record_reads_and_writes`), add a dedicated **subcommand `4` (`GET_PNT`)** to `msg::PHASED_IQ` (`0x67`), which already works identically over both **USB cable** and **BLE**:

* **Request:** `msg::PHASED_IQ` (`0x67`), payload `[4]` (1 byte).
* **Response:** `Status::Ok` followed by **18 bytes** (little-endian):

| Offset | Size | Field | Encoding / Notes |
| :--- | :--- | :--- | :--- |
| `0` | 1 B | `kind: u8` | `0` = no fix / fixed-manual, `2` = 2D fix, `3` = 3D fix, `4` = phone-supplied |
| `1` | 1 B | `sats_used: u8` | Satellites used in solution (`0` if unavailable) |
| `2..4` | 2 B | `hdop_x10: u16` | HDOP × 10 (e.g. `12` = HDOP `1.2`; `0` if unknown) |
| `4..8` | 4 B | `lat_e7: i32` | Latitude in $10^{-7}$ degrees (or fixed pos if `kind == 0 && fixed_on`) |
| `8..12` | 4 B | `lon_e7: i32` | Longitude in $10^{-7}$ degrees |
| `12..16` | 4 B | `alt_dm: i32` | MSL altitude in **decimeters ($0.1\text{ m}$)**; **`i32::MIN`** if 2D-only / unavailable |
| `16..18` | 2 B | `age_s: u16` | Fix age in seconds (`0xFFFF` when no live fix) |

*Why this is cleaner:* Zero impact on Ferrite's `what::RADIO` (`RADIO_LEN = 14`), carries `alt_dm` + `hdop_x10` + `sats_used` needed for 3D survey weighting, and aligns all phased-array control under `0x67`.

### 4.4 Exact Firmware File Changes

1. **`crates/ferrite-app/src/data.rs`, `gpsdata.rs`, `radio_data.rs`, `crates/ferrite-store/src/store.rs`** ([trait Data](../crates/ferrite-app/src/data.rs#L644-L652)):
   * Add a `Data::fix_alt_dm(&self) -> Option<i32>` method (defaulting to `alt_m * 10` on 3D non-fixed fixes, overridden in `GpsData` / `RadioData` / `Store` to return `GpsFix.alt_dm` directly at full decimeter resolution without modifying the `Fix` struct or touching any existing `Fix` literals).
2. **`crates/ferrite-core/src/link.rs`** ([msg::PHASED_IQ](../crates/ferrite-core/src/link.rs#L238-L241)):
   * Document subcommand `[4]` (`GET_PNT` 18-byte reply).
3. **`crates/ferrite-app/src/link.rs`** ([Session::handle](../crates/ferrite-app/src/link.rs#L561-L600)):
   * Pass `st.data().fix()` and `st.data().fix_alt_dm()` into `phased_pnt(app, fix, alt_dm, &mut o)` for the `[4]` match arm under `msg::PHASED_IQ`.
   * Map `Some(f)` → `kind` (`4` if `f.phone`, `3` if `f.three_d`, else `2`), `sats_used`, `hdop_x10`, `lat`, `lon`, `alt_dm` (`i32::MIN` if `!f.three_d` and `!f.phone`), `age_s`.
   * Map `None` / fixed pos → `kind = 0`, `sats_used = 0`, `hdop_x10 = 0`, `fixed` lat/lon if `fixed_on`, `alt_dm = i32::MIN`, `age_s = 0xFFFF`.
4. **`crates/ferrite-app/src/link/tests.rs`**:
   * Add `phased_pnt_reports_3d_2d_and_nofix` verifying `PHASED_IQ [4]` returns the 18-byte record for a 3D fix (`alt_dm == 740`), a 2D fix (`alt_dm == i32::MIN`), and no-fix (`age_s == 0xFFFF`).
5. *(Optional)* **`crates/ferrite-app/src/screens/phased.rs`**:
   * Display `3D` / `2D` + height badge on `MENU 0 3 11` when `onboard_fix()` is present.

---

## 5. Desktop App Implementation (`tools/hiram-phased` & `tools/phased_app.py`)

### 5.1 Link Client (`tools/hiram-phased/src/link.rs`)

* Remove bogus `FRAME_RADIO_RECORD = 0x66`.
* Expand `NodeGpsFix`:
  ```rust
  pub struct NodeGpsFix {
      pub kind: u8,
      pub sats_used: u8,
      pub hdop_x10: u16,
      pub lat_deg: f64,
      pub lon_deg: f64,
      pub alt_m: Option<f64>,
      pub age_s: u16,
  }
  ```
* `request_gps()` calls `self.send_frame(FRAME_PHASED_IQ, &[4])`.
* In `drain_packets()`, match `body[0] == (FRAME_PHASED_IQ | 0x80) && body[2] == 0 && body.len() >= 3 + 18` to decode `alt_dm` (treating `i32::MIN` as `None`) into `alt_m = Some(alt_dm as f64 * 0.1)`. *(Optional fallback: if a node runs older firmware returning `BadArg` on `[4]`, issue `msg::READ` `0x10` for `what::RADIO` for 2D-only backwards compatibility.)*

### 5.2 3D Stationary PNT Survey (`tools/hiram-phased/src/main.rs`)

1. **HDOP-Weighted 3D ENU Solver (`compute_enu` → `compute_enu_3d`):**
   * Replace `gps_sum_lat`, `gps_sum_lon`, `gps_cnt` with weighted accumulators per node:
     * Horizontal weight $w_{xy} = 1 / \max(\text{hdop}, 0.8)^2$.
     * Vertical Z accumulator (`gps_sum_alt`, `gps_w_z`): accumulate **only** when `kind == 3`, `alt_m.is_some()`, `sats_used >= 5`, and `hdop_x10 <= 35` ($\text{HDOP} \le 3.5$) so building-canyon multipath doesn't poison Z.
   * Reference $z_0$ can be either the lowest non-AUX node or the mean Z of active array nodes (so ground nodes naturally read `z ≈ 0.0 m` and roof nodes read `+18.3 m`, or centered around mean Z — differences $z_k - z_0$ in `steering_vec` are shift-invariant). Using the **lowest array node as $z = 0$** for display keeps UI badges intuitive (`+0.0m`, `+18.3m`).
2. **Per-Node Manual Z Override & Units:**
   * Add `z_override_m: Vec<Option<f64>>` plus `WorkerCmd::SetNodeZ { idx, z_m: Option<f64> }`.
   * If `Some(z_m)` is set for node `idx`, it takes precedence over averaged GPS altitude while still using GPS `(x, y)` — critical when deploying nodes right next to a 60' concrete/brick wall on 20m–10m.
   * Add `beacon_z_m: f64` (default `0.0`) and `cal_z_m: f64` (default `0.0`) so local beacon/calibration transmitters can also specify height.

### 5.3 3D DSP Engine (`tools/hiram-phased/src/dsp.rs`)

1. **Upgrade Geometry State to 3D:**
   * Replace `gps_xy: Option<Vec<(f64, f64)>>` → `gps_xyz: Option<Vec<(f64, f64, f64)>>`.
   * Replace `elements_xy()` → `elements_xyz() -> Vec<(f64, f64, f64)>` (for non-GPS presets `Line` / `Polygon`, default `z = 0.0`, optionally allowing a `Sim` 2-tier 3D preset where even indices sit at `0.0 m` and odd indices or designated roof nodes sit at `18.3 m`!).
   * Replace `beacon_xy: Option<(f64, f64)>` → `beacon_xyz: Option<(f64, f64, f64)>`.
2. **Add Elevation Controls:**
   * `pub steer_el_deg: f64` (default `15.0`° for HF skywave DX)
   * `pub null_el_deg: f64` (default `0.0`° for horizon/groundwave QRM)
3. **3D Steering Vector:**
   ```rust
   pub fn steering_vec(&self, az_deg: f64, el_deg: f64) -> Vec<C64> {
       let xyz = self.elements_xyz();
       let active = self.active_array_indices();
       let (x0, y0, z0) = xyz[active[0]];
       let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
       let (az, el) = (az_deg.to_radians(), el_deg.to_radians());
       let (sa, ca) = (az.sin(), az.cos());
       let (se, ce) = (el.sin(), el.cos());
       xyz.iter().enumerate().map(|(k, &(x, y, z))| {
           if self.noise_sense.get(k).copied().unwrap_or(false) {
               C64::default()
           } else {
               let horiz = ((x - x0) * sa + (y - y0) * ca) * ce;
               let vert = (z - z0) * se;
               C64::from_polar(1.0, 2.0 * PI * (horiz + vert) / lambda)
           }
       }).collect()
   }
   ```
4. **3D Slant-Range Calibration & Beacon Tracking:**
   * Update `calibrate_known_xy` → `calibrate_known_xyz(&mut self, cal_x: f64, cal_y: f64, cal_z: f64)`:
     $$d_k = \sqrt{(x_k - x_{\text{cal}})^2 + (y_k - y_{\text{cal}})^2 + (z_k - z_{\text{cal}})^2}$$
   * Update `ref_track` geometric phase removal ([dsp.rs](../tools/hiram-phased/src/dsp.rs)) to use 3D Euclidean slant range from `beacon_xyz`.
5. **Beamforming Modes & 3D Pattern Plots:**
   * **`SteerNull` (MVDR):** Pass `self.steering_vec(self.steer_az_deg, self.steer_el_deg)`.
   * **`Manual`:** Use `self.steering_vec(self.null_az_deg, self.null_el_deg)` when `PolarMode::Null` is active.
   * *(Optional Phase 2 upgrade — **LCMV** Dual Constraint):* Constrain $\mathbf{C}^H \mathbf{w} = [1, 0]^T$ where $\mathbf{C} = [\mathbf{a}(\alpha_{\text{DX}}, \theta_{\text{DX}}),\, \mathbf{a}(\alpha_{\text{null}}, \theta_{\text{null}})]$, letting the user keep $15^\circ$ DX gain while pinning a hard null on $0^\circ$ groundwave along the same bearing:
     $$\mathbf{w} = \mathbf{R}^{-1}\mathbf{C}\big(\mathbf{C}^H \mathbf{R}^{-1}\mathbf{C}\big)^{-1}\begin{bmatrix}1 \\ 0\end{bmatrix}$$
   * **Azimuth + Elevation Patterns:** Compute the $360^\circ$ azimuth cut at `self.steer_el_deg`, plus `el_pattern_db: [f32; 19]` and `el_rdf_norm: [f32; 19]` ($0^\circ\text{--}90^\circ$ in $5^\circ$ steps at fixed `self.steer_az_deg`).
6. **3D Simulator Scenario (`gen_sim_block`):**
   * Upgrade `gen_sim_block` to simulate a true 3D test case when roof/vertical nodes are active:
     * Desired CW DX at `(45° Az, 15° El)`
     * Same-azimuth local groundwave QRM at `(45° Az, 0° El)` (impossible for 2D arrays to reject!)
     * High-angle NVIS QRM at `(210° Az, 70° El)` or `(45° Az, 75° El)`

### 5.4 Desktop UI (`tools/hiram-phased/src/main.rs`)

All 3D UI elements are gated behind **`Enable 3D Mode (Z-Axis / Elevation)`** in **Settings → GEOMETRY** (default **OFF**), so 2D characterization and calibration remain uncluttered:

1. **Settings → GEOMETRY & Beacon Controls:**
   * **`Enable 3D Mode (Z-Axis / Elevation)`** checkbox (`mode_3d = false` by default).
   * When enabled: displays `dZ` span in the GPS status line, **Node Heights (Z)** rows showing averaged GPS `alt`, `HDOP`, manual `Z (m)` override (`Set` / `Auto`) plus a `"Demo 60' Roof"` preset, and optional `Z(m)` / `Alt(m)` inputs in **Off-Center Beacon Position**.
2. **Operate → Elevation Controls (when `3D Mode` is ON):**
   * **`EL °` slider ($0^\circ\text{--}90^\circ$)** + quick presets (`0° Hor`, `15° DX`, `30° Mid`, `75° NVIS`).
   * **Elevation Cut ($0^\circ\text{--}90^\circ$)** interactive quarter-circle plot showing live vertical array pattern (cyan), Capon elevation RDF (amber), and steered elevation ray (emerald/red).
   * **Array Map Z Visualization:** Outer cyan altitude halo + height badge (`R2 +18m`) on elevated nodes, `dZ={:.1}m ({:.2}λ)` in the header, and an inline `Z` `DragValue` during 1-click `CAL`.

### 5.5 Python Tool Parity (`tools/phased_app.py`)

If keeping the legacy Python prototype in sync alongside Rust `hiram-phased`:
* Parse extended PNT fix (`PHASED_IQ [4]`) in `_poll_gps()` ([tools/phased_app.py:550](../tools/phased_app.py#L550)) to populate 3D ENU coordinates.
* Add `el_deg` parameter to `steering_vector()` and pass 3D coordinates `[x, y, z]`.

---

## 6. Phased Rollout & Verification Plan

| Phase | Scope | Verification |
| :--- | :--- | :--- |
| **Phase 1: 3D DSP, Sim & UI** | `tools/hiram-phased/src/{dsp,main}.rs`: 3D `steering_vec`, 3D slant-range `CAL`, `EL` slider, elevation cut plot, roof+ground simulator mode | `cargo test --manifest-path tools/hiram-phased/Cargo.toml`; verify in sim mode that 20m/40m roof+ground array nulls a `45° Az / 0° El` interferer while preserving `45° Az / 15° El` DX |
| **Phase 2: Firmware PNT + Link Fix** | `crates/ferrite-app`: preserve `alt_dm` on `Fix`, add `PHASED_IQ [4]`; `tools/hiram-phased/src/link.rs`: replace `0x66` bug with `0x67 [4]` + HDOP-weighted `compute_enu_3d` + manual Z override | `just test` (all Ferrite workspace + driver + tool tests) + `cargo fw-clippy`; live USB/BLE query against `ronald` radios checking `alt_dm`, `sats`, `hdop` |
| **Phase 3: 60' Roof Field Test** | Deploy 2+ ground nodes + 1–2 nodes on $60'$ roof on 40m and 20m with local Ref Beacon; compare GPS auto-Z vs tape-measured Z override | Verify 3D slant-range `CAL` converges cleanly; measure same-bearing local QRM null depth with and without Z enabled |
| **Phase 4: Custom HaLow/GNSS PCB** | Feed `LC76G` GNSS + `DPS310` barometer ($\pm 2\text{ cm}$ relative $\Delta z$) packets into the same `compute_enu_3d` pipeline (see [hiram-custom-rx-node-design.md](./hiram-custom-rx-node-design.md)) | Validate sub-decimeter Z lock across 160m–10m without manual tape-measure overrides |
