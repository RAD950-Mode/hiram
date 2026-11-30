//! Pure-Rust N-Element (`2..=8`) Phased-Array DSP Engine (no external BLAS/FFT deps):
//! - Radix-2 Hann-windowed FFT for dual-trace spectrum + scrolling waterfall
//! - General `N x N` Hermitian covariance & Gauss-Jordan matrix inversion for MVDR & Capon RDF
//! - True unambiguous 360° signal azimuth estimation for `N >= 3` non-collinear arrays
//! - Cursor-selective narrowband MRC & Azimuth-targeted MRC (Delay-and-Sum)
//! - Reference-beacon crystal phase-lock tracker per element
//! - Built-in N-element (`2 / 3 / 4`) 160m CW + dual-QRM simulator

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, Default)]
pub struct C64 {
    pub re: f64,
    pub im: f64,
}

impl C64 {
    #[inline]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    #[inline]
    pub fn from_polar(r: f64, theta: f64) -> Self {
        Self {
            re: r * theta.cos(),
            im: r * theta.sin(),
        }
    }
    #[inline]
    pub fn conj(self) -> Self {
        Self { re: self.re, im: -self.im }
    }
    #[inline]
    pub fn norm2(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    #[inline]
    pub fn abs(self) -> f64 {
        self.norm2().sqrt()
    }
    #[inline]
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }
    #[inline]
    pub fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    #[inline]
    pub fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    #[inline]
    pub fn mul(self, o: Self) -> Self {
        Self::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    #[inline]
    pub fn div(self, o: Self) -> Self {
        let d = o.norm2().max(1e-18);
        self.mul(o.conj()).scale(1.0 / d)
    }
    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayLayout {
    Line,
    Polygon,
    Gps,
}

impl ArrayLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "Line (E-W)",
            Self::Polygon => "2x2 / Tri",
            Self::Gps => "GPS Survey",
        }
    }
    pub const ALL: [Self; 3] = [Self::Line, Self::Polygon, Self::Gps];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolarMode {
    Beam,
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MrcTarget {
    /// Lock MRC phases to the narrowband signal under the cyan `CW Hz` spectrum cursor.
    Cursor,
    /// Lock MRC phases to the chosen polar compass azimuth (coherent Delay-and-Sum).
    Azimuth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombineMode {
    Manual,
    AutoNull,
    SteerNull,
    Mrc,
    RadioA,
    RadioB,
}

impl CombineMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual NCC-2",
            Self::AutoNull => "Auto-Null (MVDR)",
            Self::SteerNull => "Steer+Null (MVDR)",
            Self::Mrc => "MRC",
            Self::RadioA => "Radio A",
            Self::RadioB => "Radio B",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Manual => "Manual phase & gain combiner (NCC-2 style). Drag the Null handle in Null Steer mode, or adjust Phase/Gain directly.",
            Self::AutoNull => "Blind adaptive MVDR nuller. Automatically minimizes total QRM/noise power across all N elements with no steering required.",
            Self::SteerNull => "Adaptive MVDR beamformer. Holds gain toward your Beam Steer heading while automatically placing up to N-1 deep nulls on off-axis QRM.",
            Self::Mrc => "Maximal Ratio Combining (+3 dB for 2, +4.8 dB for 3, +6 dB for 4 radios). Choose 'Cursor Lock' for the signal under your CW Hz cursor, or 'Azimuth Lock' for a fixed bearing.",
            Self::RadioA => "Single-radio bypass (Node A only) for instant A/B comparison.",
            Self::RadioB => "Single-radio bypass (Node B only) for instant A/B comparison.",
        }
    }

    pub const ALL: [Self; 6] = [
        Self::Manual,
        Self::AutoNull,
        Self::SteerNull,
        Self::Mrc,
        Self::RadioA,
        Self::RadioB,
    ];
}

/// Invert a small `N x N` complex matrix using Gauss-Jordan elimination with partial pivoting.
fn invert_complex_matrix(mat: &[Vec<C64>]) -> Vec<Vec<C64>> {
    let n = mat.len();
    let mut a = mat.to_vec();
    let mut inv = vec![vec![C64::default(); n]; n];
    for i in 0..n {
        inv[i][i] = C64::new(1.0, 0.0);
    }

    for col in 0..n {
        // Partial pivot
        let mut piv = col;
        let mut best = a[col][col].norm2();
        for row in (col + 1)..n {
            let v = a[row][col].norm2();
            if v > best {
                best = v;
                piv = row;
            }
        }
        if piv != col {
            a.swap(col, piv);
            inv.swap(col, piv);
        }
        let diag = a[col][col];
        if diag.norm2() < 1e-18 {
            continue;
        }
        for j in 0..n {
            a[col][j] = a[col][j].div(diag);
            inv[col][j] = inv[col][j].div(diag);
        }
        for row in 0..n {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if factor.norm2() < 1e-24 {
                continue;
            }
            for j in 0..n {
                a[row][j] = a[row][j].sub(factor.mul(a[col][j]));
                inv[row][j] = inv[row][j].sub(factor.mul(inv[col][j]));
            }
        }
    }
    inv
}

/// In-place iterative radix-2 Cooley-Tukey FFT (`buf.len()` must be a power of two).
pub fn fft_in_place(buf: &mut [C64]) {
    let n = buf.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * PI / (len as f64);
        let wlen = C64::new(ang.cos(), ang.sin());
        for i in (0..n).step_by(len) {
            let mut w = C64::new(1.0, 0.0);
            for k in 0..(len / 2) {
                let u = buf[i + k];
                let v = buf[i + k + len / 2].mul(w);
                buf[i + k] = u.add(v);
                buf[i + k + len / 2] = u.sub(v);
                w = w.mul(wlen);
            }
        }
        len <<= 1;
    }
}

/// Compute shifted power spectrum in dBFS (DC in center, length = `n_fft`).
pub fn power_spectrum_db(samples: &[C64], n_fft: usize) -> Vec<f32> {
    let mut buf = vec![C64::default(); n_fft];
    let take = samples.len().min(n_fft);
    let start = samples.len().saturating_sub(take);
    for i in 0..take {
        let w = 0.5 * (1.0 - (2.0 * PI * (i as f64) / ((take.max(2) - 1) as f64)).cos());
        buf[i] = samples[start + i].scale(w);
    }
    fft_in_place(&mut buf);
    let mut out = vec![-120.0f32; n_fft];
    let norm = (take.max(1) as f64) * 0.5;
    let half = n_fft / 2;
    for k in 0..n_fft {
        let src = (k + half) % n_fft;
        let mag = buf[src].abs() / norm;
        out[k] = (20.0 * (mag + 1e-7).log10()) as f32;
    }
    out
}

/// Signal arrival azimuth estimate: either unambiguous (3+ non-collinear elements) or 2-element mirror pair.
#[derive(Clone, Copy, Debug)]
pub enum SignalAzimuth {
    Unambiguous(f32),
    MirrorPair(f32, f32),
}

/// General N-element phased-array combiner, ref-beacon tracker, and CW audio demodulator.
pub struct PhasedDsp {
    pub n_ant: usize,
    pub noise_sense: Vec<bool>,
    pub mode: CombineMode,
    pub polar_mode: PolarMode,
    pub mrc_target: MrcTarget,
    pub layout: ArrayLayout,
    pub manual_phase_deg: f64,
    pub manual_gain_db: f64,
    pub steer_az_deg: f64,
    pub null_az_deg: f64,
    pub spacing_m: f64,
    pub gps_xy: Option<Vec<(f64, f64)>>,
    /// Optional off-center reference beacon position `(east_m, north_m)` relative to array center.
    pub beacon_xy: Option<(f64, f64)>,
    /// Per-element static phase calibration (radians) from 1-click known-azimuth field calibration.
    pub static_cal_rad: Vec<f64>,
    pub freq_hz: f64,
    pub cw_offset_hz: f64,
    pub cw_pitch_hz: f64,
    pub ref_track: bool,
    pub ref_offset_hz: f64,

    // Running state & live polar/RDF outputs (72 bins = every 5 degrees, 0..355 deg)
    pub cal_df_hz: Vec<f64>,
    pub cal_phase_rad: Vec<f64>,
    pub cal_snr_db: f64,
    pub ref_locked: bool,
    pub pattern_db: [f32; 72],
    pub rdf_norm: [f32; 72],
    pub floor_delta_db: f32,
    pub sig_az: Option<SignalAzimuth>,
    nb_phase: f64,
    nb_lpf: Vec<C64>,
    nb_r0k: Vec<C64>,
    cw_phase: f64,
    cw_lpf_re: f64,
    cw_lpf_im: f64,
    agc_rms: f64,
    sim_t: f64,
    sim_rng: u64,
}

impl PhasedDsp {
    pub fn new(n_ant: usize) -> Self {
        let n = n_ant.clamp(1, 8);
        Self {
            n_ant: n,
            noise_sense: vec![false; n],
            mode: CombineMode::Manual,
            polar_mode: PolarMode::Beam,
            mrc_target: MrcTarget::Cursor,
            layout: if n >= 3 { ArrayLayout::Polygon } else { ArrayLayout::Line },
            manual_phase_deg: 0.0,
            manual_gain_db: 0.0,
            steer_az_deg: 45.0,
            null_az_deg: 155.0,
            spacing_m: 40.0,
            gps_xy: None,
            beacon_xy: None,
            static_cal_rad: vec![0.0; n],
            freq_hz: 1_825_000.0,
            cw_offset_hz: 35.0,
            cw_pitch_hz: 700.0,
            ref_track: false,
            ref_offset_hz: -250.0,
            cal_df_hz: vec![0.0; n],
            cal_phase_rad: vec![0.0; n],
            cal_snr_db: 0.0,
            ref_locked: false,
            pattern_db: [0.0; 72],
            rdf_norm: [0.0; 72],
            floor_delta_db: 0.0,
            sig_az: None,
            nb_phase: 0.0,
            nb_lpf: vec![C64::default(); n],
            nb_r0k: vec![C64::new(1.0, 0.0); n],
            cw_phase: 0.0,
            cw_lpf_re: 0.0,
            cw_lpf_im: 0.0,
            agc_rms: 0.05,
            sim_t: 0.0,
            sim_rng: 0x1234_5678_9ABC_DEF0,
        }
    }

    pub fn set_n_ant(&mut self, n_ant: usize) {
        let n = n_ant.clamp(1, 8);
        if self.n_ant != n {
            self.n_ant = n;
            self.noise_sense = vec![false; n];
            self.cal_df_hz = vec![0.0; n];
            self.cal_phase_rad = vec![0.0; n];
            self.static_cal_rad = vec![0.0; n];
            self.nb_lpf = vec![C64::default(); n];
            self.nb_r0k = vec![C64::new(1.0, 0.0); n];
            self.gps_xy = None;
            if n >= 3 && self.layout == ArrayLayout::Line {
                self.layout = ArrayLayout::Polygon;
            }
        }
    }

    pub fn set_noise_sense(&mut self, idx: usize, on: bool) {
        if idx < self.noise_sense.len() && idx > 0 {
            self.noise_sense[idx] = on;
        }
    }

    /// 1-click field calibration from a known transmitter position `(cal_x, cal_y)` in meters
    /// relative to the array center (works accurately in both near-field backyard and far-field!).
    pub fn calibrate_known_xy(&mut self, cal_x: f64, cal_y: f64) {
        let xy = self.elements_xy();
        let active = self.active_array_indices();
        if active.len() < 2 {
            return;
        }
        let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
        let (x0, y0) = xy[active[0]];
        let d0 = (x0 - cal_x).hypot(y0 - cal_y);
        for &k in active.iter().skip(1) {
            if k >= self.nb_r0k.len() || k >= self.static_cal_rad.len() {
                continue;
            }
            let dk = (xy[k].0 - cal_x).hypot(xy[k].1 - cal_y);
            let exp_phi = -2.0 * PI * (dk - d0) / lambda;
            let meas = self.nb_r0k[k].conj().arg();
            let mut diff = self.static_cal_rad[k] + (meas - exp_phi);
            while diff > PI {
                diff -= 2.0 * PI;
            }
            while diff < -PI {
                diff += 2.0 * PI;
            }
            self.static_cal_rad[k] = diff;
        }
    }

    pub fn clear_static_cal(&mut self) {
        for v in &mut self.static_cal_rad {
            *v = 0.0;
        }
    }

    pub fn has_static_cal(&self) -> bool {
        self.static_cal_rad.iter().any(|&v| v.abs() > 1e-4)
    }

    pub fn active_array_indices(&self) -> Vec<usize> {
        let mut idx: Vec<usize> = (0..self.n_ant)
            .filter(|&k| !self.noise_sense.get(k).copied().unwrap_or(false))
            .collect();
        if idx.is_empty() {
            idx.push(0);
        }
        idx
    }

    pub fn elements_xy(&self) -> Vec<(f64, f64)> {
        let n = self.n_ant.max(1);
        if self.layout == ArrayLayout::Gps {
            if let Some(ref g) = self.gps_xy {
                if g.len() == n {
                    return g.clone();
                }
            }
        }
        let active = self.active_array_indices();
        let m = active.len().max(1);
        let d = self.spacing_m;
        let active_coords: Vec<(f64, f64)> = match self.layout {
            ArrayLayout::Line | ArrayLayout::Gps => {
                let half = (m as f64 - 1.0) * 0.5;
                (0..m).map(|k| (((k as f64) - half) * d, 0.0)).collect()
            }
            ArrayLayout::Polygon => match m {
                1 => vec![(0.0, 0.0)],
                2 => vec![(-d * 0.5, 0.0), (d * 0.5, 0.0)],
                3 => {
                    let r = d / 3.0f64.sqrt();
                    (0..3)
                        .map(|k| {
                            let ang = (k as f64) * 2.0 * PI / 3.0;
                            (r * ang.sin(), r * ang.cos())
                        })
                        .collect()
                }
                4 => {
                    let h = d * 0.5;
                    vec![(-h, h), (h, h), (h, -h), (-h, -h)]
                }
                _ => {
                    let r = d * 0.5;
                    (0..m)
                        .map(|k| {
                            let ang = (k as f64) * 2.0 * PI / (m as f64);
                            (r * ang.sin(), r * ang.cos())
                        })
                        .collect()
                }
            },
        };
        let mut out = vec![(0.0, 0.0); n];
        for (pos, &elem_idx) in active.iter().enumerate() {
            out[elem_idx] = active_coords[pos];
        }
        out
    }

    pub fn effective_spacing_m(&self) -> f64 {
        let xy = self.elements_xy();
        let active = self.active_array_indices();
        if active.len() < 2 {
            return 0.0;
        }
        let mut max_d = 0.0f64;
        for i in 0..active.len() {
            for j in (i + 1)..active.len() {
                let a = xy[active[i]];
                let b = xy[active[j]];
                let d = (b.0 - a.0).hypot(b.1 - a.1);
                if d > max_d {
                    max_d = d;
                }
            }
        }
        max_d
    }

    /// Steering vector `a_k(az)` for all `N` elements at azimuth `az_deg` (0=N, 90=E).
    /// Noise Sense (`AUX`) nodes get `a_k = 0` so MVDR uses them strictly for local QRM cancellation!
    pub fn steering_vec(&self, az_deg: f64) -> Vec<C64> {
        let xy = self.elements_xy();
        let active = self.active_array_indices();
        let (x0, y0) = xy[active[0]];
        let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
        let az = az_deg.to_radians();
        let (sa, ca) = (az.sin(), az.cos());
        xy.iter()
            .enumerate()
            .map(|(k, &(x, y))| {
                if self.noise_sense.get(k).copied().unwrap_or(false) {
                    C64::default()
                } else {
                    let proj = (x - x0) * sa + (y - y0) * ca;
                    C64::from_polar(1.0, 2.0 * PI * proj / lambda)
                }
            })
            .collect()
    }

    /// Generate a realistic N-element 160m CW (`45°`) + TWO independent QRM interferers (`155°` & `290°`).
    pub fn gen_sim_block(&mut self, n_samples: usize, fs: f64) -> Vec<Vec<C64>> {
        let n_ant = self.n_ant.max(1);
        let a_dx = self.steering_vec(45.0);
        let a_qrm1 = self.steering_vec(155.0);
        let a_qrm2 = self.steering_vec(290.0);
        let mut out = vec![Vec::with_capacity(n_samples); n_ant];
        let dt = 1.0 / fs;

        for _ in 0..n_samples {
            let t = self.sim_t;
            self.sim_t += dt;
            let slot = ((t * 7.0) as u64) % 24;
            let key = matches!(slot, 0..=2 | 4 | 6..=8 | 10 | 14..=16 | 18..=20 | 22);
            let dx = C64::from_polar(if key { 0.14 } else { 0.0 }, 2.0 * PI * 35.0 * t);
            let qrm1 = C64::from_polar(0.36, 2.0 * PI * -110.0 * t);
            let qrm2 = C64::from_polar(0.26, 2.0 * PI * 140.0 * t);
            let ref_sig = if self.ref_track {
                C64::from_polar(0.22, 2.0 * PI * self.ref_offset_hz * t)
            } else {
                C64::default()
            };

            for k in 0..n_ant {
                let ref_ph = C64::from_polar(1.0, 0.37 * (k as f64));
                let noise = self.next_noise(0.03);
                let is_aux = self.noise_sense.get(k).copied().unwrap_or(false);
                let s = if is_aux {
                    // Indoor/house-side Noise Sense node: strong local QRM, minimal DX!
                    dx.scale(0.05)
                        .add(qrm1.scale(2.2))
                        .add(qrm2.scale(1.8))
                        .add(ref_sig.mul(ref_ph))
                        .add(noise)
                } else {
                    dx.mul(a_dx[k])
                        .add(qrm1.mul(a_qrm1[k]))
                        .add(qrm2.mul(a_qrm2[k]))
                        .add(ref_sig.mul(ref_ph))
                        .add(noise)
                };
                out[k].push(s);
            }
        }
        out
    }

    fn next_noise(&mut self, sigma: f64) -> C64 {
        let mut u = || {
            self.sim_rng = self.sim_rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((self.sim_rng >> 33) as f64 / (u32::MAX as f64)) * 2.0 - 1.0
        };
        C64::new(u() * sigma, u() * sigma)
    }

    /// Combine N aligned complex baseband channels and return `(combined_iq, demod_audio_at_out_rate)`.
    pub fn process_block(&mut self, x_raw: &[Vec<C64>], fs: f64, out_rate: u32) -> (Vec<C64>, Vec<f32>) {
        let m = x_raw.len();
        if m == 0 {
            return (Vec::new(), Vec::new());
        }
        if m != self.n_ant {
            self.set_n_ant(m);
        }
        let n = x_raw.iter().map(|v| v.len()).min().unwrap_or(0);
        if n == 0 {
            return (Vec::new(), Vec::new());
        }

        // 1. Optional Reference-Beacon narrowband DC coherent lock (element k -> element 0)
        let mut x: Vec<Vec<C64>> = vec![Vec::with_capacity(n); m];
        x[0].extend_from_slice(&x_raw[0][..n]);
        if self.ref_track && m >= 2 {
            // Coherently integrate at `ref_offset_hz` (sinc narrowband filter ~fs/n Hz wide)
            // so strong off-frequency QRM does NOT corrupt the reference beacon lock!
            let mut sum_ref = vec![C64::default(); m];
            let mut p_total = vec![0.0f64; m];
            for i in 0..n {
                let mix = C64::from_polar(1.0, -2.0 * PI * self.ref_offset_hz * (i as f64) / fs);
                for k in 0..m {
                    let s = x_raw[k][i].mul(mix);
                    sum_ref[k] = sum_ref[k].add(s);
                    p_total[k] += s.norm2();
                }
            }
            let inv_n = 1.0 / (n as f64);
            let mut min_snr_db = 45.0f64;
            for k in 0..m {
                let mean_ref = sum_ref[k].scale(inv_n);
                let ref_pwr = mean_ref.norm2();
                let rem_pwr = (p_total[k] * inv_n - ref_pwr).max(1e-9);
                // Narrowband SNR (includes N-sample coherent processing gain)
                let snr_lin = (ref_pwr * (n as f64)) / rem_pwr;
                let snr_db = (10.0 * (snr_lin + 1e-6).log10()).clamp(0.0, 45.0);
                if snr_db < min_snr_db {
                    min_snr_db = snr_db;
                }
            }
            self.cal_snr_db = 0.8 * self.cal_snr_db + 0.2 * min_snr_db;
            // Hysteresis prevents lock/search flicker
            if self.cal_snr_db >= 8.0 {
                self.ref_locked = true;
            } else if self.cal_snr_db < 4.5 {
                self.ref_locked = false;
            }
            let xy = self.elements_xy();
            let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
            for k in 1..m {
                if self.ref_locked {
                    let ph_err = sum_ref[k].mul(sum_ref[0].conj()).arg();
                    // Subtract known propagation phase difference if beacon is off-center!
                    let geo_phi = if let Some((bx, by)) = self.beacon_xy {
                        let d0 = (xy[0].0 - bx).hypot(xy[0].1 - by);
                        let dk = (xy[k].0 - bx).hypot(xy[k].1 - by);
                        -2.0 * PI * (dk - d0) / lambda
                    } else {
                        0.0
                    };
                    self.cal_phase_rad[k] = ph_err - geo_phi;
                }
                let total_corr = self.cal_phase_rad[k] + self.static_cal_rad.get(k).copied().unwrap_or(0.0);
                let corr = C64::from_polar(1.0, -total_corr);
                for &s in &x_raw[k][..n] {
                    x[k].push(s.mul(corr));
                }
            }
        } else {
            self.ref_locked = false;
            self.cal_snr_db = 0.0;
            for k in 1..m {
                let sc = self.static_cal_rad.get(k).copied().unwrap_or(0.0);
                if sc.abs() > 1e-4 {
                    let corr = C64::from_polar(1.0, -sc);
                    for &s in &x_raw[k][..n] {
                        x[k].push(s.mul(corr));
                    }
                } else {
                    x[k].extend_from_slice(&x_raw[k][..n]);
                }
            }
        }

        // 2. Narrowband (~45 Hz) cursor cross-correlation around `cw_offset_hz`
        let nb_alpha = (2.0 * PI * 45.0 / fs).clamp(0.02, 0.5);
        let dphi_nb = -2.0 * PI * self.cw_offset_hz / fs;
        let mut r0k_blk = vec![C64::default(); m];
        let mut pk_nb = vec![0.0f64; m];
        for i in 0..n {
            self.nb_phase = (self.nb_phase + dphi_nb) % (2.0 * PI);
            let mix = C64::from_polar(1.0, self.nb_phase);
            for k in 0..m {
                let sk = x[k][i].mul(mix);
                self.nb_lpf[k] = self.nb_lpf[k].add(sk.sub(self.nb_lpf[k]).scale(nb_alpha));
                pk_nb[k] += self.nb_lpf[k].norm2();
            }
            let c0 = self.nb_lpf[0];
            for k in 0..m {
                r0k_blk[k] = r0k_blk[k].add(c0.mul(self.nb_lpf[k].conj()));
            }
        }
        for k in 0..m {
            self.nb_r0k[k] = self.nb_r0k[k].scale(0.75).add(r0k_blk[k].scale(0.25));
        }

        // Estimate signal arrival azimuth using ONLY active outdoor array nodes (`!noise_sense`)
        let active = self.active_array_indices();
        let active_m = active.len();
        let nb_coh = if active_m >= 2 {
            let k1 = active[1];
            r0k_blk[k1].abs() / (pk_nb[0] * pk_nb[k1] + 1e-12).sqrt()
        } else {
            0.0
        };
        self.sig_az = if active_m >= 2 && nb_coh > 0.25 {
            if active_m >= 3 && self.layout != ArrayLayout::Line {
                let mut v_nb: Vec<C64> = self.nb_r0k.iter().map(|c| {
                    let a = c.abs().max(1e-12);
                    c.conj().scale(1.0 / a)
                }).collect();
                v_nb[0] = C64::new(1.0, 0.0);
                let mut best_az = 0.0f32;
                let mut best_score = -1.0f64;
                for deg in 0..360 {
                    let a = self.steering_vec(deg as f64);
                    let mut ip = C64::default();
                    for &k in &active {
                        ip = ip.add(a[k].conj().mul(v_nb[k]));
                    }
                    let sc = ip.norm2();
                    if sc > best_score {
                        best_score = sc;
                        best_az = deg as f32;
                    }
                }
                Some(SignalAzimuth::Unambiguous(best_az))
            } else {
                let k1 = active[1];
                let dphi_10 = self.nb_r0k[k1].conj().arg();
                let xy = self.elements_xy();
                let dx = xy[k1].0 - xy[active[0]].0;
                let dy = xy[k1].1 - xy[active[0]].1;
                let d = dx.hypot(dy);
                let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
                let k_d = 2.0 * PI * d / lambda;
                if k_d > 1e-3 {
                    let u = (dphi_10 / k_d).clamp(-1.0, 1.0);
                    let alpha = dx.atan2(dy);
                    let delta = u.acos();
                    let norm_deg = |rad: f64| {
                        let mut deg = rad.to_degrees() % 360.0;
                        if deg < 0.0 {
                            deg += 360.0;
                        }
                        deg as f32
                    };
                    Some(SignalAzimuth::MirrorPair(norm_deg(alpha - delta), norm_deg(alpha + delta)))
                } else {
                    None
                }
            }
        } else {
            None
        };

        // 3. Build N x N Hermitian covariance R + diagonal loading, and invert R^-1
        let mut r_mat = vec![vec![C64::default(); m]; m];
        let inv_n = 1.0 / (n as f64);
        for i in 0..m {
            for j in 0..m {
                let mut acc = C64::default();
                for t in 0..n {
                    acc = acc.add(x[i][t].mul(x[j][t].conj()));
                }
                r_mat[i][j] = acc.scale(inv_n);
            }
            r_mat[i][i].re += 1e-4;
        }
        let r_inv = invert_complex_matrix(&r_mat);

        // 4. Compute N-element combining weights `w`
        let mut w = vec![C64::default(); m];
        match self.mode {
            CombineMode::RadioA => {
                w[0] = C64::new(1.0, 0.0);
            }
            CombineMode::RadioB => {
                w[1.min(m - 1)] = C64::new(1.0, 0.0);
            }
            CombineMode::Manual => {
                let g = 10.0f64.powf(self.manual_gain_db / 20.0);
                let a_null = self.steering_vec(self.null_az_deg);
                w[0] = C64::new(1.0, 0.0);
                for k in 1..m {
                    let ph = if self.polar_mode == PolarMode::Null {
                        -a_null[k].arg() + PI + self.manual_phase_deg.to_radians()
                    } else {
                        self.manual_phase_deg.to_radians() * (k as f64)
                    };
                    w[k] = C64::from_polar(g, ph);
                }
            }
            CombineMode::Mrc => {
                match self.mrc_target {
                    MrcTarget::Cursor => {
                        for k in 0..m {
                            if self.noise_sense.get(k).copied().unwrap_or(false) {
                                w[k] = C64::default();
                            } else {
                                w[k] = C64::from_polar(1.0, self.nb_r0k[k].arg());
                            }
                        }
                    }
                    MrcTarget::Azimuth => {
                        let a = self.steering_vec(self.steer_az_deg);
                        for k in 0..m {
                            w[k] = a[k].conj();
                        }
                    }
                }
            }
            CombineMode::AutoNull | CombineMode::SteerNull => {
                let s = if self.mode == CombineMode::SteerNull {
                    self.steering_vec(self.steer_az_deg)
                } else {
                    let mut e0 = vec![C64::default(); m];
                    e0[0] = C64::new(1.0, 0.0);
                    e0
                };
                // w_mvdr = R^-1 * s (with conjugate convention y = sum w_k * x_k -> w = (R^-1 s)^*)
                for i in 0..m {
                    let mut sum = C64::default();
                    for j in 0..m {
                        sum = sum.add(r_inv[i][j].mul(s[j]));
                    }
                    w[i] = sum.conj();
                }
            }
        }
        let w_norm = w.iter().map(|c| c.norm2()).sum::<f64>().sqrt().max(1e-6);
        for wk in &mut w {
            *wk = wk.scale(1.0 / w_norm);
        }

        // 5. Update 360-deg Array Factor Pattern & Capon RDF spatial spectrum (72 bins, 5 deg/bin)
        let mut pat_raw = [0.0f64; 72];
        let mut pat_max = 1e-6f64;
        let mut rdf_raw = [0.0f64; 72];
        let mut rdf_min = f64::INFINITY;
        let mut rdf_max = 1e-9f64;
        for k in 0..72 {
            let az = (k as f64) * 5.0;
            let a = self.steering_vec(az);
            let mut resp = C64::default();
            for i in 0..m {
                resp = resp.add(w[i].mul(a[i]));
            }
            let r_abs = resp.abs();
            pat_raw[k] = r_abs;
            if r_abs > pat_max {
                pat_max = r_abs;
            }
            // Capon RDF: 1 / Re(a^H * R^-1 * a)
            let mut denom = 0.0f64;
            for i in 0..m {
                let mut row_s = C64::default();
                for j in 0..m {
                    row_s = row_s.add(r_inv[i][j].mul(a[j]));
                }
                denom += a[i].conj().mul(row_s).re;
            }
            let p_capon = (1.0 / denom.max(1e-9)).log10();
            rdf_raw[k] = p_capon;
            if p_capon < rdf_min {
                rdf_min = p_capon;
            }
            if p_capon > rdf_max {
                rdf_max = p_capon;
            }
        }
        let rdf_span = (rdf_max - rdf_min).max(0.2);
        for k in 0..72 {
            self.pattern_db[k] = (20.0 * ((pat_raw[k] / pat_max) + 1e-4).log10()).clamp(-30.0, 0.0) as f32;
            self.rdf_norm[k] = ((rdf_raw[k] - rdf_min) / rdf_span).clamp(0.0, 1.0) as f32;
        }

        // 6. Combine channels & demodulate CW audio
        let mut y = Vec::with_capacity(n);
        let mut p0_sum = 0.0;
        let mut py_sum = 0.0;
        for t in 0..n {
            p0_sum += x[0][t].norm2();
            let mut yt = C64::default();
            for k in 0..m {
                yt = yt.add(w[k].mul(x[k][t]));
            }
            py_sum += yt.norm2();
            y.push(yt);
        }
        let delta_db = 10.0 * ((py_sum + 1e-12) / (p0_sum + 1e-12)).log10();
        self.floor_delta_db = 0.8 * self.floor_delta_db + 0.2 * (delta_db as f32);

        let blk_rms = (p0_sum / (n as f64)).sqrt().max(1e-4);
        self.agc_rms = 0.92 * self.agc_rms + 0.08 * blk_rms;
        let audio_gain = (0.18 / self.agc_rms).clamp(0.1, 12.0);

        let out_n = ((n as f64) * (out_rate as f64) / fs).round() as usize;
        let mut audio = Vec::with_capacity(out_n);
        let alpha = (2.0 * PI * 180.0 / fs).clamp(0.05, 0.8);
        let mut filtered = Vec::with_capacity(n);
        for (i, &s) in y.iter().enumerate() {
            let shift = C64::from_polar(1.0, -2.0 * PI * self.cw_offset_hz * (i as f64) / fs);
            let shifted = s.mul(shift);
            self.cw_lpf_re += alpha * (shifted.re - self.cw_lpf_re);
            self.cw_lpf_im += alpha * (shifted.im - self.cw_lpf_im);
            filtered.push(C64::new(self.cw_lpf_re, self.cw_lpf_im));
        }

        let dphi = 2.0 * PI * self.cw_pitch_hz / (out_rate.max(8_000) as f64);
        for k in 0..out_n {
            let pos = (k as f64) * (n as f64) / (out_n.max(1) as f64);
            let idx = (pos as usize).min(n - 1);
            let s = filtered[idx];
            let tone = self.cw_phase.cos() * s.re - self.cw_phase.sin() * s.im;
            self.cw_phase = (self.cw_phase + dphi) % (2.0 * PI);
            audio.push((tone * audio_gain).clamp(-0.95, 0.95) as f32);
        }

        (y, audio)
    }
}
