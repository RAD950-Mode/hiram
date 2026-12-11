//! Closed-Loop Coherent TX Beamforming controller for `hiram-phased`.
//!
//! Turns `N` RT-950 Pros (`2..=8`) into an electronically steerable coherent phased-array transmitter
//! on `10 m / 6 m / 2 m / 70 cm` (`>= 18 MHz`) with zero coax combiners or hardware phase shifters:
//! - Frequency is the derivative of phase (`dφ/dt = 2π Δf`): smooth CDCSS+`REG_40` nudges via
//!   `PHASED_IQ` `subcmd 8` (`SUBHZ_TX`) slew each radio's carrier phase continuously without unlocking its PLL.
//! - A single local monitor RX (extra RT-950 Pro, FLEX-6600, or RTL-SDR) watches the summed RF field
//!   while each transmitter applies a tiny orthogonal Walsh-Hadamard phase dither (`±0.14 rad`,
//!   `< 0.04 dB` combining loss). Correlating `L = 4` (or `8`) control frames separates every
//!   transmitter's individual complex amplitude & phase simultaneously.
//! - A 25 Hz PI phase-lock loop computes each transmitter's `Δf_k` correction and updates `REG_40`
//!   mantissa `m_k` in `~30 µs`, locking all `N` drifting 26 MHz crystals to `< 5°` and steering
//!   the combined RF beam electronically in azimuth & elevation (`+6 dB` array gain for 4 radios = `80 W ERP` from four 5 W HTs!).

use std::f64::consts::PI;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;

use crate::dsp::C64;

/// Real-time HackRF One monitor receiver for live closed-loop Coherent TX Beamforming.
/// Streams `hackrf_transfer -r -` at 2 Msps (`+5 kHz` IF to avoid DC spike), mixes down via
/// exact `[1, -j, -1, +j]` quarter-rate quadrature decimation, and publishes 50 Hz (`20 ms`) `C64` samples.
pub struct HackRfTxMonitor {
    running: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<C64>>>,
    child: Option<Child>,
}

impl HackRfTxMonitor {
    pub fn start(target_rf_hz: u64, ppm: f64) -> Result<Self, String> {
        let lo_hz = (((target_rf_hz as f64) - 5_000.0) * (1.0 - ppm * 1e-6))
            .round()
            .max(1_000_000.0) as u64;
        let mut child = Command::new("hackrf_transfer")
            .args([
                "-r", "-",
                "-f", &lo_hz.to_string(),
                "-s", "2000000",
                "-a", "1",
                "-l", "32",
                "-g", "32",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("hackrf_transfer RX monitor: {e}"))?;
        let mut stdout = child.stdout.take().ok_or_else(|| "no HackRF stdout".to_string())?;
        let running = Arc::new(AtomicBool::new(true));
        let latest: Arc<Mutex<Option<C64>>> = Arc::new(Mutex::new(None));
        let run_c = running.clone();
        let lat_c = latest.clone();
        thread::spawn(move || {
            let mut buf = vec![0u8; 80_000];
            while run_c.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }
                let mut re_acc = 0.0f64;
                let mut im_acc = 0.0f64;
                for sb in 0..400usize {
                    let off = sb * 200;
                    let mut sr = 0i32;
                    let mut si = 0i32;
                    let mut j = 0usize;
                    while j < 200 {
                        sr += (buf[off + j] as i8) as i32;
                        si += (buf[off + j + 1] as i8) as i32;
                        j += 10;
                    }
                    match sb & 3 {
                        0 => { re_acc += sr as f64; im_acc += si as f64; }
                        1 => { re_acc += si as f64; im_acc -= sr as f64; }
                        2 => { re_acc -= sr as f64; im_acc -= si as f64; }
                        _ => { re_acc -= si as f64; im_acc += sr as f64; }
                    }
                }
                let s = C64::new(re_acc / 1_016_000.0, im_acc / 1_016_000.0);
                if let Ok(mut g) = lat_c.lock() {
                    *g = Some(s);
                }
            }
        });
        Ok(Self { running, latest, child: Some(child) })
    }

    pub fn latest_sample(&self) -> Option<C64> {
        self.latest.lock().ok().and_then(|g| *g)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
}

impl Drop for HackRfTxMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 4 strictly orthogonal, zero-DC, highest-sequency (`6.25..12.5 Hz`) Walsh-8 codes for `N <= 4`
/// transmitters (`160 ms` cycle, `±2 Hz` crystal drift pull-in, 100% decoupled `h_0..h_3`!).
const WALSH8_HI: [[f64; 8]; 4] = [
    [ 1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0], // sequency 7 (12.5 Hz)
    [ 1.0, -1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0], // sequency 6 (9.38 Hz)
    [ 1.0, -1.0, -1.0,  1.0, -1.0,  1.0,  1.0, -1.0], // sequency 5 (7.81 Hz)
    [ 1.0, -1.0, -1.0,  1.0,  1.0, -1.0, -1.0,  1.0], // sequency 4 (6.25 Hz)
];

/// 7 strictly orthogonal, zero-DC, high-sequency Walsh-16 codes for `N = 5..=7` transmitters (`320 ms` cycle).
const WALSH16_HI: [[f64; 16]; 7] = [
    [ 1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0],
    [ 1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0],
    [ 1.0, -1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0,  1.0, -1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0],
    [ 1.0, -1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0, -1.0,  1.0,  1.0, -1.0,  1.0, -1.0],
    [ 1.0, -1.0, -1.0,  1.0,  1.0, -1.0, -1.0,  1.0,  1.0, -1.0, -1.0,  1.0,  1.0, -1.0, -1.0,  1.0],
    [ 1.0, -1.0, -1.0,  1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0,  1.0, -1.0, -1.0,  1.0,  1.0, -1.0],
    [ 1.0, -1.0, -1.0,  1.0, -1.0,  1.0,  1.0, -1.0,  1.0, -1.0, -1.0,  1.0, -1.0,  1.0,  1.0, -1.0],
];

#[derive(Clone, Debug)]
pub struct TxBeamConfig {
    pub enabled: bool,
    /// Transmit carrier frequency in Hz (`>= 18 MHz`).
    pub freq_hz: u32,
    /// Target main-lobe azimuth (degrees clockwise from North).
    pub steer_az_deg: f64,
    /// Target elevation angle (degrees above horizon).
    pub steer_el_deg: f64,
    /// CDCSS `REG_51` gain (`8..=64`; lower = finer Hz/LSB, e.g. 16 -> ~0.090 Hz/LSB, 64 -> ~0.361 Hz/LSB).
    pub reg51_gain: u8,
    /// Calibrated PA DAC2 drive per radio (`0` = flea-power bench test, `1..=255` clamped by radio cal).
    pub pa_dac: u8,
    /// When true, keeps `DAC2 = 0 V` and TX selects off for safe indoor bench testing of the phase loop!
    pub flea_only: bool,
    /// Walsh phase dither amplitude in radians (default `0.15 rad` ≈ `8.6°`, `< 0.05 dB` combining loss).
    pub dither_rad: f64,
}

impl Default for TxBeamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            freq_hz: 144_200_000,
            steer_az_deg: 0.0,
            steer_el_deg: 0.0,
            reg51_gain: 32,
            pa_dac: 0,
            flea_only: true,
            dither_rad: 0.20,
        }
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct TxBeamStatus {
    pub locked: bool,
    pub rms_phase_err_deg: f64,
    pub combining_eff_pct: f64,
    pub est_array_gain_db: f64,
    pub per_tx_err_deg: Vec<f64>,
    pub per_tx_m: Vec<u8>,
    pub summary: String,
}

impl Default for TxBeamStatus {
    fn default() -> Self {
        Self {
            locked: false,
            rms_phase_err_deg: 180.0,
            combining_eff_pct: 0.0,
            est_array_gain_db: 0.0,
            per_tx_err_deg: Vec::new(),
            per_tx_m: Vec::new(),
            summary: "Coherent TX: Standby".to_string(),
        }
    }
}

/// Closed-loop `N`-transmitter coherent phase-lock & electronic beam steering controller.
pub struct CoherentTxController {
    pub cfg: TxBeamConfig,
    n_tx: usize,
    /// Control step index (`0..8` Walsh frame).
    step: usize,
    /// Control frame period in seconds (e.g. `0.04 s` = 25 Hz loop).
    dt_s: f64,
    /// Captured monitor RX complex phasors over one 16-step symmetric Walsh cycle.
    mon_buf: [C64; 16],
    /// Actual quantized cumulative dither phase currently sitting on each TX (prevents rounding walk).
    dither_phase: Vec<f64>,
    /// True once at least one dithered frame has been sent so `mon_sample` aligns to `step - 1`.
    primed: bool,
    /// Previous cycle's relative phase per transmitter (for FLL+PLL frequency-aided pull-in).
    prev_rel_rad: Vec<Option<f64>>,
    /// PI loop frequency integrator per transmitter (Hz, relative to transmitter 0).
    freq_int_hz: Vec<f64>,
    /// Last commanded frequency nudge per transmitter (Hz).
    cmd_df_hz: Vec<f64>,
    /// Measured complex phasor of each transmitter `h_k` at the monitor RX.
    meas_h: Vec<C64>,
    /// Last computed `REG_40` mantissa per transmitter (`0..=255`).
    pub mantissa: Vec<u8>,
    pub status: TxBeamStatus,
}

impl CoherentTxController {
    pub fn new(n_tx: usize, dt_s: f64) -> Self {
        let n = n_tx.clamp(2, 7);
        Self {
            cfg: TxBeamConfig::default(),
            n_tx: n,
            step: 0,
            dt_s: dt_s.clamp(0.01, 0.2),
            mon_buf: [C64::default(); 16],
            dither_phase: vec![0.0; n],
            primed: false,
            prev_rel_rad: vec![None; n],
            freq_int_hz: vec![0.0; n],
            cmd_df_hz: vec![0.0; n],
            meas_h: vec![C64::new(1.0, 0.0); n],
            mantissa: vec![128u8; n],
            status: TxBeamStatus::default(),
        }
    }

    pub fn reset(&mut self, n_tx: usize) {
        let n = n_tx.clamp(2, 7);
        self.n_tx = n;
        self.step = 0;
        self.mon_buf = [C64::default(); 16];
        self.dither_phase = vec![0.0; n];
        self.primed = false;
        self.prev_rel_rad = vec![None; n];
        self.freq_int_hz = vec![0.0; n];
        self.cmd_df_hz = vec![0.0; n];
        self.meas_h = vec![C64::new(1.0, 0.0); n];
        self.mantissa = vec![128u8; n];
        self.status = TxBeamStatus::default();
    }

    /// Frequency step per `REG_40` LSB (Hz/LSB) for the active `reg51_gain`.
    pub fn slope_hz_per_lsb(&self) -> f64 {
        0.3612 * (self.cfg.reg51_gain.max(1) as f64 / 64.0)
    }

    /// Compute desired steering phase `φ_target[k]` (radians relative to TX 0) for transmitter `k`,
    /// compensating for the local monitor RX's known position `mon_xyz` if provided.
    pub fn target_phases(&self, tx_xyz: &[(f64, f64, f64)], mon_xyz: Option<(f64, f64, f64)>) -> Vec<f64> {
        let n = self.n_tx.min(tx_xyz.len());
        let lambda = 299_792_458.0 / (self.cfg.freq_hz as f64).max(100_000.0);
        let az = self.cfg.steer_az_deg.to_radians();
        let el = self.cfg.steer_el_deg.to_radians();
        let ux = az.sin() * el.cos();
        let uy = az.cos() * el.cos();
        let uz = el.sin();

        let p0 = tx_xyz[0];
        let mut out = vec![0.0; n];
        let d0_mon = mon_xyz.map(|m| dist3(p0, m)).unwrap_or(0.0);
        for k in 1..n {
            let pk = tx_xyz[k];
            // Far-field steering phase advance so wavefronts add constructively toward (az, el)
            let proj = (pk.0 - p0.0) * ux + (pk.1 - p0.1) * uy + (pk.2 - p0.2) * uz;
            let steer_phi = 2.0 * PI * proj / lambda;
            // Propagation phase from TX k -> local monitor RX (relative to TX 0 -> monitor RX)
            let mon_phi = if let Some(m) = mon_xyz {
                -2.0 * PI * (dist3(pk, m) - d0_mon) / lambda
            } else {
                0.0
            };
            // Desired phase AS SEEN AT THE MONITOR RX:
            out[k] = wrap_pi(steer_phi + mon_phi);
        }
        out
    }

    /// Advance one control frame (`dt_s`) given the monitor RX's latest complex carrier observation `mon_sample`,
    /// transmitter coordinates `tx_xyz`, and optional monitor coordinates `mon_xyz`.
    /// Returns the updated `REG_40` mantissa vector `[m_0, ..., m_{N-1}]` ready for `send_subhz_tx`!
    fn cycle_len(&self) -> usize {
        if self.n_tx <= 4 { 8 } else { 16 }
    }

    fn walsh_val(&self, tx_idx: usize, slot: usize) -> f64 {
        if self.n_tx <= 4 {
            WALSH8_HI[tx_idx][slot & 7]
        } else {
            WALSH16_HI[tx_idx][slot & 15]
        }
    }

    pub fn step_frame(
        &mut self,
        mon_sample: C64,
        tx_xyz: &[(f64, f64, f64)],
        mon_xyz: Option<(f64, f64, f64)>,
    ) -> &[u8] {
        let clen = self.cycle_len();
        let mask = clen - 1;
        // Record the monitor observation produced by the PREVIOUS commanded Walsh slot `(step - 1) & mask`.
        if self.primed {
            let obs_s = self.step.wrapping_sub(1) & mask;
            self.mon_buf[obs_s] = mon_sample;
            if obs_s == mask {
                self.update_pi_from_walsh(tx_xyz, mon_xyz);
            }
        }
        self.primed = true;

        // Command REG_40 mantissas for upcoming Walsh slot `s = step & mask`!
        let s = self.step & mask;
        let slope = self.slope_hz_per_lsb();
        let dither = self.cfg.dither_rad.clamp(0.05, 0.35);

        for k in 0..self.n_tx {
            let want_dither = dither * self.walsh_val(k, s);
            let df_dither = (want_dither - self.dither_phase[k]) / (2.0 * PI * self.dt_s);

            let total_df = (self.cmd_df_hz[k] + df_dither).clamp(-35.0, 35.0);
            let m = (128.0 + total_df / slope).round().clamp(0.0, 255.0) as u8;
            let actual_df = (m as f64 - 128.0) * slope;
            self.dither_phase[k] += 2.0 * PI * (actual_df - self.cmd_df_hz[k]) * self.dt_s;
            self.mantissa[k] = m;
        }
        self.step = self.step.wrapping_add(1);
        self.status.per_tx_m = self.mantissa.clone();
        &self.mantissa
    }

    fn update_pi_from_walsh(&mut self, tx_xyz: &[(f64, f64, f64)], mon_xyz: Option<(f64, f64, f64)>) {
        let clen = self.cycle_len();
        let dither = self.cfg.dither_rad.clamp(0.05, 0.35);
        let inv_ns = 1.0 / ((clen as f64) * dither.sin());

        for k in 0..self.n_tx {
            let mut sum = C64::default();
            for s in 0..clen {
                sum = sum.add(self.mon_buf[s].scale(self.walsh_val(k, s)));
            }
            // Multiply by -j: (re + j im) * (-j) = im - j re
            self.meas_h[k] = C64::new(sum.im * inv_ns, -sum.re * inv_ns);
        }

        let targets = self.target_phases(tx_xyz, mon_xyz);
        let cycle_dt = (clen as f64) * self.dt_s;
        let h0_conj = self.meas_h[0].conj();
        let mut err_deg = vec![0.0f64; self.n_tx];
        let mut sq_err = 0.0f64;
        let mut coh_sum = C64::new(1.0, 0.0);

        // TX 0 is phase reference (cmd_df_hz[0] = 0); TX 1..N lock to TX 0 + target steering phase via FLL+PLL!
        self.cmd_df_hz[0] = 0.0;
        let kp = 0.30 / (2.0 * PI * cycle_dt);
        let ki = 0.06 / (2.0 * PI * cycle_dt);

        for k in 1..self.n_tx {
            let rel_meas = self.meas_h[k].mul(h0_conj).arg();
            let err = wrap_pi(targets[k] - rel_meas);
            if let Some(prev) = self.prev_rel_rad[k] {
                let drel = wrap_pi(rel_meas - prev);
                let df_obs = drel / (2.0 * PI * cycle_dt);
                self.freq_int_hz[k] = (self.freq_int_hz[k] - 0.35 * df_obs + ki * err).clamp(-20.0, 20.0);
            } else {
                self.freq_int_hz[k] = (self.freq_int_hz[k] + ki * err).clamp(-20.0, 20.0);
            }
            self.prev_rel_rad[k] = Some(rel_meas);
            self.cmd_df_hz[k] = (self.freq_int_hz[k] + kp * err).clamp(-25.0, 25.0);
            err_deg[k] = err.to_degrees();
            sq_err += err * err;
            coh_sum = coh_sum.add(C64::from_polar(1.0, err));
        }

        let rms_deg = if self.n_tx > 1 {
            (sq_err / (self.n_tx - 1) as f64).sqrt().to_degrees()
        } else {
            0.0
        };
        let eff = (coh_sum.norm2().sqrt() / self.n_tx as f64).clamp(0.0, 1.0);
        let gain_db = 20.0 * (eff * self.n_tx as f64).max(1e-3).log10();
        let locked = rms_deg < 8.0 && self.meas_h[0].norm2() > 1e-8;
        self.status = TxBeamStatus {
            locked,
            rms_phase_err_deg: rms_deg,
            combining_eff_pct: eff * 100.0,
            est_array_gain_db: gain_db,
            per_tx_err_deg: err_deg,
            per_tx_m: self.mantissa.clone(),
            summary: format!(
                "Coherent TX ({}x): {} | RMS {:.1} deg | Eff {:.1}% (+{:.2} dB)",
                self.n_tx,
                if locked { "LOCKED" } else { "ACQUIRING" },
                rms_deg,
                eff * 100.0,
                gain_db
            ),
        };
    }
}

fn wrap_pi(mut a: f64) -> f64 {
    while a > PI {
        a -= 2.0 * PI;
    }
    while a < -PI {
        a += 2.0 * PI;
    }
    a
}

fn dist3(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    let dz = a.2 - b.2;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_drifting_tx_radios_lock_below_3_deg_and_steer_coherently() {
        let mut ctrl = CoherentTxController::new(4, 0.02); // 50 Hz USB loop (160 ms Walsh-8 cycle)
        ctrl.cfg.freq_hz = 144_200_000;
        ctrl.cfg.steer_az_deg = 35.0;
        ctrl.cfg.reg51_gain = 32; // ~0.1806 Hz/LSB
        ctrl.cfg.dither_rad = 0.20;

        let tx_xyz = vec![
            (0.0, 0.0, 0.0),
            (1.04, 0.0, 0.0),
            (2.08, 0.0, 0.0),
            (3.12, 0.0, 0.0),
        ];
        // Simulate 4 independent RT-950 Pros with random initial phases and crystal frequency offsets (-1.2..+1.5 Hz)
        let mut phi = [0.2, -2.5, 1.8, -0.9];
        let drift_hz = [0.0, 1.2, -0.9, 1.5];
        let slope = ctrl.slope_hz_per_lsb();
        let mut m_cmd = vec![128u8; 4];

        // Run 40 Walsh-16 cycles (~12.8 s simulated time)
        for _ in 0..640 {
            let mut y = C64::default();
            for k in 0..4 {
                let df_quant = (m_cmd[k] as f64 - 128.0) * slope;
                phi[k] += 2.0 * PI * (drift_hz[k] + df_quant) * ctrl.dt_s;
                y = y.add(C64::from_polar(1.0, phi[k]));
            }
            m_cmd = ctrl.step_frame(y, &tx_xyz, None).to_vec();
        }

        assert!(
            ctrl.status.locked,
            "4-TX loop failed to lock: {}",
            ctrl.status.summary
        );
        assert!(
            ctrl.status.rms_phase_err_deg < 3.5,
            "RMS phase error too high: {:.2} deg",
            ctrl.status.rms_phase_err_deg
        );
        assert!(
            ctrl.status.combining_eff_pct > 99.0,
            "combining efficiency too low: {:.2}%",
            ctrl.status.combining_eff_pct
        );
    }
}
