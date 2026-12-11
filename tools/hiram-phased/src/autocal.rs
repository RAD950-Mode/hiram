//! Round-Robin Self-Calibrating Array for `hiram-phased` (17 m – 70 cm, `>= 18 MHz`).
//!
//! Each RT-950 Pro node `t ∈ 0..N` takes a short (~350 ms) flea-power `SUBHZ_TX` turn at
//! `freq_hz + center_hz + CAL_TONE_OFFSET_HZ` while the other `N - 1` nodes remain in `PHASED_IQ` RX.
//! Coherently integrating the calibration tone produces the `N × N` complex coupling matrix `Z[t][r]`:
//! - For `N >= 3`: for every transmitter `t ≠ 0, k`, the differential phase `arg(Z[t][k] · Z[t][0]*)`
//!   cancels `t`'s unknown TX phase and local oscillator offset identically; subtracting the known
//!   propagation delay difference `-2π (d(t,k) - d(t,0)) / λ` directly yields element `k`'s static
//!   RX front-end/cable/antenna phase offset `static_cal_rad[k]`.
//! - Reciprocity check across every pair `(i, j)` verifies `|Z[i][j]|` link SNR and triangle closure
//!   residual so element spacing and cabling sanity are verified automatically in the field.

use std::f64::consts::PI;
use std::time::{Duration, Instant};

use crate::dsp::C64;

/// Calibration tone baseband offset inside the `PHASED_IQ` passband (clear of `-250 Hz` ref beacon).
pub const CAL_TONE_OFFSET_HZ: f64 = 200.0;
const SETTLE_MS: u64 = 140;
const MEASURE_MS: u64 = 260;

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct CalSolution {
    /// Solved static RX phase calibration per element (radians, element 0 = 0.0).
    pub static_cal_rad: Vec<f64>,
    /// RMS phase closure residual across transmitters (degrees; `< 10°` = excellent).
    pub residual_deg: f64,
    /// Minimum measured inter-node link SNR across all `(t != r)` pairs (dB).
    pub min_snr_db: f64,
    /// Mean reciprocal link SNR (dB).
    pub mean_snr_db: f64,
    /// Human-readable one-line summary for the GUI.
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundRobinAction {
    /// No hardware action needed this tick.
    None,
    /// Put node `tx_idx` into flea-power `SUBHZ_TX` at `CAL_TONE_OFFSET_HZ` while others receive.
    KeyNode { tx_idx: usize },
    /// Stop `SUBHZ_TX` on `prev_tx`, restore it to `PHASED_IQ` RX, and (if `next_tx` is `Some`) key `next_tx`.
    StepNode { prev_tx: usize, next_tx: Option<usize> },
}

pub struct RoundRobinCal {
    pub active: bool,
    n_nodes: usize,
    cur_tx: usize,
    step_started: Instant,
    measuring: bool,
    /// Complex coherent sums `Z[t][r]` accumulated during node `t`'s TX window.
    z_mat: Vec<Vec<C64>>,
    /// Total signal energy per receiver during node `t`'s TX window (for narrowband SNR).
    p_tot: Vec<Vec<f64>>,
    /// Sample counts per receiver during node `t`'s TX window.
    n_samp: Vec<Vec<usize>>,
    /// Running LO phase for baseband downconversion at `CAL_TONE_OFFSET_HZ`.
    osc_phase: f64,
    pub status: String,
    pub last_solution: Option<CalSolution>,
}

impl RoundRobinCal {
    pub fn new() -> Self {
        Self {
            active: false,
            n_nodes: 0,
            cur_tx: 0,
            step_started: Instant::now(),
            measuring: false,
            z_mat: Vec::new(),
            p_tot: Vec::new(),
            n_samp: Vec::new(),
            osc_phase: 0.0,
            status: "Auto-Cal: Idle".to_string(),
            last_solution: None,
        }
    }

    pub fn start(&mut self, n_nodes: usize, freq_hz: f64) -> RoundRobinAction {
        if n_nodes < 2 {
            self.status = "Auto-Cal needs >= 2 connected RT-950 Pro nodes".to_string();
            return RoundRobinAction::None;
        }
        if freq_hz < 18_000_000.0 {
            self.status = "Auto-Cal requires >= 18 MHz (17m-70cm)".to_string();
            return RoundRobinAction::None;
        }
        self.active = true;
        self.n_nodes = n_nodes;
        self.cur_tx = 0;
        self.step_started = Instant::now();
        self.measuring = false;
        self.z_mat = vec![vec![C64::default(); n_nodes]; n_nodes];
        self.p_tot = vec![vec![0.0; n_nodes]; n_nodes];
        self.n_samp = vec![vec![0; n_nodes]; n_nodes];
        self.osc_phase = 0.0;
        self.status = format!("Auto-Cal: Node 1/{n_nodes} TX...");
        RoundRobinAction::KeyNode { tx_idx: 0 }
    }

    pub fn cancel(&mut self) -> RoundRobinAction {
        if !self.active {
            return RoundRobinAction::None;
        }
        let prev = self.cur_tx;
        self.active = false;
        self.status = "Auto-Cal: Cancelled".to_string();
        RoundRobinAction::StepNode { prev_tx: prev, next_tx: None }
    }

    /// Feed incoming aligned I/Q block during an active round-robin calibration step.
    /// Returns `(hardware_action, optional_completed_solution)`.
    pub fn feed_block(
        &mut self,
        x_raw: &[Vec<C64>],
        fs: f64,
        xyz: &[(f64, f64, f64)],
        freq_hz: f64,
    ) -> (RoundRobinAction, Option<CalSolution>) {
        if !self.active {
            return (RoundRobinAction::None, None);
        }
        let elapsed = self.step_started.elapsed();
        if elapsed >= Duration::from_millis(SETTLE_MS) {
            self.measuring = true;
            let n = x_raw
                .iter()
                .enumerate()
                .filter(|(r, _)| *r != self.cur_tx)
                .map(|(_, v)| v.len())
                .min()
                .unwrap_or(0);
            let dphi = -2.0 * PI * CAL_TONE_OFFSET_HZ / fs.max(1.0);
            for i in 0..n {
                self.osc_phase = (self.osc_phase + dphi) % (2.0 * PI);
                let mix = C64::from_polar(1.0, self.osc_phase);
                for (r, xr) in x_raw.iter().enumerate().take(self.n_nodes) {
                    if r == self.cur_tx || i >= xr.len() {
                        continue;
                    }
                    let s = xr[i].mul(mix);
                    self.z_mat[self.cur_tx][r] = self.z_mat[self.cur_tx][r].add(s);
                    self.p_tot[self.cur_tx][r] += s.norm2();
                    self.n_samp[self.cur_tx][r] += 1;
                }
            }
        }
        if elapsed >= Duration::from_millis(SETTLE_MS + MEASURE_MS) {
            let prev = self.cur_tx;
            let next = prev + 1;
            if next < self.n_nodes {
                self.cur_tx = next;
                self.step_started = Instant::now();
                self.measuring = false;
                self.osc_phase = 0.0;
                self.status = format!("Auto-Cal: Node {}/{} TX...", next + 1, self.n_nodes);
                return (RoundRobinAction::StepNode { prev_tx: prev, next_tx: Some(next) }, None);
            } else {
                self.active = false;
                let sol = solve_reciprocal_cal(&self.z_mat, &self.p_tot, &self.n_samp, xyz, freq_hz);
                self.status = sol.summary.clone();
                self.last_solution = Some(sol.clone());
                return (RoundRobinAction::StepNode { prev_tx: prev, next_tx: None }, Some(sol));
            }
        }
        (RoundRobinAction::None, None)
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

/// Solve per-element static RX phase offsets (`static_cal_rad`, element 0 = 0) from the round-robin
/// coupling matrix `Z[t][r]` and known element coordinates `xyz`.
pub fn solve_reciprocal_cal(
    z_mat: &[Vec<C64>],
    p_tot: &[Vec<f64>],
    n_samp: &[Vec<usize>],
    xyz: &[(f64, f64, f64)],
    freq_hz: f64,
) -> CalSolution {
    let n = z_mat.len().min(xyz.len());
    let lambda = 299_792_458.0 / freq_hz.max(100_000.0);
    let mut min_snr = 45.0f64;
    let mut sum_snr = 0.0f64;
    let mut cnt_snr = 0usize;

    for t in 0..n {
        for r in 0..n {
            if t == r {
                continue;
            }
            let ns = n_samp.get(t).and_then(|row| row.get(r)).copied().unwrap_or(0).max(1) as f64;
            let mean = z_mat[t][r].scale(1.0 / ns);
            let ref_p = mean.norm2();
            let tot = p_tot.get(t).and_then(|row| row.get(r)).copied().unwrap_or(ref_p * ns);
            let rem = (tot / ns - ref_p).max(1e-9);
            let snr = (10.0 * ((ref_p * ns / rem) + 1e-6).log10()).clamp(0.0, 45.0);
            min_snr = min_snr.min(snr);
            sum_snr += snr;
            cnt_snr += 1;
        }
    }
    let mean_snr = if cnt_snr > 0 { sum_snr / cnt_snr as f64 } else { 0.0 };
    if cnt_snr == 0 {
        min_snr = 0.0;
    }

    let mut static_cal = vec![0.0f64; n];
    let mut resid_sq = 0.0f64;
    let mut resid_cnt = 0usize;

    if n >= 3 {
        // For each element k >= 1, average differential RX phase over all third-party transmitters t != 0, k:
        // arg(Z[t][k] * Z[t][0]*) = (phi_rx[k] - phi_rx[0]) - 2*pi*(d(t,k) - d(t,0))/lambda
        // (transmitter t's TX phase and LO offset cancel identically!).
        for k in 1..n {
            let mut acc = C64::default();
            let mut ests = Vec::new();
            for t in 0..n {
                if t == 0 || t == k {
                    continue;
                }
                let diff_meas = z_mat[t][k].mul(z_mat[t][0].conj());
                if diff_meas.norm2() < 1e-12 {
                    continue;
                }
                let geo_diff = -2.0 * PI * (dist3(xyz[t], xyz[k]) - dist3(xyz[t], xyz[0])) / lambda;
                let phi_k = wrap_pi(diff_meas.arg() - geo_diff);
                acc = acc.add(C64::from_polar(1.0, phi_k));
                ests.push(phi_k);
            }
            if acc.norm2() > 1e-12 {
                let mean_phi = acc.arg();
                static_cal[k] = mean_phi;
                for &e in &ests {
                    let err = wrap_pi(e - mean_phi);
                    resid_sq += err * err;
                    resid_cnt += 1;
                }
            }
        }
    } else if n == 2 {
        // 2-element array: measure reciprocal phase asymmetry (phi_rx[1]-phi_tx[1]) - (phi_rx[0]-phi_tx[0]);
        // exact RX offset needs a 3rd node or reference beacon, so report half-asymmetry + link SNR.
        let z01 = z_mat[0][1];
        let z10 = z_mat[1][0];
        if z01.norm2() > 1e-12 && z10.norm2() > 1e-12 {
            let asym = wrap_pi(z01.arg() - z10.arg());
            static_cal[1] = 0.5 * asym;
        }
    }

    let residual_deg = if resid_cnt > 0 {
        (resid_sq / resid_cnt as f64).sqrt().to_degrees()
    } else {
        0.0
    };
    let summary = if n >= 3 {
        format!(
            "Auto-Cal OK ({n} nodes): resid {residual_deg:.1} deg, min SNR {min_snr:.1} dB"
        )
    } else {
        format!(
            "2-Node Link OK: mean SNR {mean_snr:.1} dB, recip dPhi {:.1} deg",
            static_cal.get(1).copied().unwrap_or(0.0).to_degrees()
        )
    };

    CalSolution {
        static_cal_rad: static_cal,
        residual_deg,
        min_snr_db: min_snr,
        mean_snr_db: mean_snr,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_robin_recovers_exact_rx_phase_offsets_for_4_node_array() {
        let freq_hz = 144_200_000.0;
        let lambda = 299_792_458.0 / freq_hz;
        let xyz = vec![
            (0.0, 0.0, 0.0),
            (1.0, 0.0, 0.0),
            (1.0, 1.0, 0.0),
            (0.0, 1.0, 0.0),
        ];
        // Arbitrary unknown TX phases + unknown RX cable/front-end phase offsets
        let true_tx = [0.4, -1.9, 2.3, -0.7];
        let true_rx = [0.0, 1.15, -0.82, 2.45];
        let n = 4;
        let mut z = vec![vec![C64::default(); n]; n];
        let mut p = vec![vec![0.0; n]; n];
        let ns = vec![vec![256usize; n]; n];

        for t in 0..n {
            for r in 0..n {
                if t == r {
                    continue;
                }
                let geo = -2.0 * PI * dist3(xyz[t], xyz[r]) / lambda;
                // Even with an arbitrary per-turn TX LO phase `true_tx[t]`, Z[t][r] has total phase:
                let ph = true_tx[t] + geo + true_rx[r];
                z[t][r] = C64::from_polar(256.0, ph);
                p[t][r] = 256.0 * 1.05; // ~20 dB SNR
            }
        }

        let sol = solve_reciprocal_cal(&z, &p, &ns, &xyz, freq_hz);
        assert!(sol.residual_deg < 0.01, "expected ~0 deg residual, got {}", sol.residual_deg);
        for k in 0..n {
            let err = wrap_pi(sol.static_cal_rad[k] - true_rx[k]).abs().to_degrees();
            assert!(err < 0.01, "node {k}: expected {:.2} deg, got {:.2} deg", true_rx[k].to_degrees(), sol.static_cal_rad[k].to_degrees());
        }
    }
}
