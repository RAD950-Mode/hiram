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
    for (i, row) in inv.iter_mut().enumerate().take(n) {
        row[i] = C64::new(1.0, 0.0);
    }

    for col in 0..n {
        // Partial pivot
        let mut piv = col;
        let mut best = a[col][col].norm2();
        for (row, a_row) in a.iter().enumerate().take(n).skip(col + 1) {
            let v = a_row[col].norm2();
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
    for (k, slot) in out.iter_mut().enumerate().take(n_fft) {
        let src = (k + half) % n_fft;
        let mag = buf[src].abs() / norm;
        *slot = (20.0 * (mag + 1e-7).log10()) as f32;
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
    pub steer_el_deg: f64,
    pub null_az_deg: f64,
    pub null_el_deg: f64,
    pub spacing_m: f64,
    pub mode_3d: bool,
    pub gps_xyz: Option<Vec<(f64, f64, f64)>>,
    pub z_override_m: Vec<Option<f64>>,
    /// Optional off-center reference beacon position `(east_m, north_m, up_m)` relative to array center.
    pub beacon_xyz: Option<(f64, f64, f64)>,
    /// Per-element static phase calibration (radians) from 1-click known-position field calibration.
    pub static_cal_rad: Vec<f64>,
    pub freq_hz: f64,
    pub cw_offset_hz: f64,
    pub cw_pitch_hz: f64,
    pub ref_track: bool,
    pub ref_offset_hz: f64,
    /// Reference beacon harmonic divisor (`1` = fundamental, `3` = 40m/60m SI4732 3rd-harmonic lock).
    pub ref_harmonic_div: u8,

    // Running state & live polar/RDF outputs (72 az bins @ 5 deg; 19 el bins @ 5 deg, 0..90 deg)
    pub cal_df_hz: Vec<f64>,
    pub cal_phase_rad: Vec<f64>,
    ref_prev_raw_rad: Vec<f64>,
    ref_unwrapped_rad: Vec<f64>,
    ref_unwrap_init: Vec<bool>,
    pub cal_snr_db: f64,
    pub ref_locked: bool,
    pub pattern_db: [f32; 72],
    pub rdf_norm: [f32; 72],
    pub el_pattern_db: [f32; 19],
    pub el_rdf_norm: [f32; 19],
    pub floor_delta_db: f32,
    pub sig_az: Option<SignalAzimuth>,
    nb_phase: f64,
    nb_lpf: Vec<C64>,
    nb_r0k: Vec<C64>,
    cw_phase: f64,
    cw_mix_phase: f64,
    cw_lpf_re: f64,
    cw_lpf_im: f64,
    cw_lpf2_re: f64,
    cw_lpf2_im: f64,
    cw_prev_s: C64,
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
            steer_el_deg: 15.0,
            null_az_deg: 155.0,
            null_el_deg: 0.0,
            spacing_m: 40.0,
            mode_3d: false,
            gps_xyz: None,
            z_override_m: vec![None; n],
            beacon_xyz: None,
            static_cal_rad: vec![0.0; n],
            freq_hz: 1_825_000.0,
            cw_offset_hz: 35.0,
            cw_pitch_hz: 700.0,
            ref_track: false,
            ref_offset_hz: -250.0,
            ref_harmonic_div: 1,
            cal_df_hz: vec![0.0; n],
            cal_phase_rad: vec![0.0; n],
            ref_prev_raw_rad: vec![0.0; n],
            ref_unwrapped_rad: vec![0.0; n],
            ref_unwrap_init: vec![false; n],
            cal_snr_db: 0.0,
            ref_locked: false,
            pattern_db: [0.0; 72],
            rdf_norm: [0.0; 72],
            el_pattern_db: [0.0; 19],
            el_rdf_norm: [0.0; 19],
            floor_delta_db: 0.0,
            sig_az: None,
            nb_phase: 0.0,
            nb_lpf: vec![C64::default(); n],
            nb_r0k: vec![C64::new(1.0, 0.0); n],
            cw_phase: 0.0,
            cw_mix_phase: 0.0,
            cw_lpf_re: 0.0,
            cw_lpf_im: 0.0,
            cw_lpf2_re: 0.0,
            cw_lpf2_im: 0.0,
            cw_prev_s: C64::default(),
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
            self.ref_prev_raw_rad = vec![0.0; n];
            self.ref_unwrapped_rad = vec![0.0; n];
            self.ref_unwrap_init = vec![false; n];
            self.static_cal_rad = vec![0.0; n];
            self.nb_lpf = vec![C64::default(); n];
            self.nb_r0k = vec![C64::new(1.0, 0.0); n];
            self.z_override_m = vec![None; n];
            self.gps_xyz = None;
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

    fn slant_dist(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
    }

    /// 1-click field calibration from a known transmitter position `(cal_x, cal_y, cal_z)` in meters
    /// relative to the array center (3D slant-range accurate in both near-field and far-field!).
    pub fn calibrate_known_xyz(&mut self, cal_x: f64, cal_y: f64, cal_z: f64) {
        let xyz = self.elements_xyz();
        let active = self.active_array_indices();
        if active.len() < 2 {
            return;
        }
        let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
        let cz = if self.mode_3d { cal_z } else { 0.0 };
        let cal_pos = (cal_x, cal_y, cz);
        let d0 = Self::slant_dist(xyz[active[0]], cal_pos);
        for &k in active.iter().skip(1) {
            if k >= self.nb_r0k.len() || k >= self.static_cal_rad.len() {
                continue;
            }
            let dk = Self::slant_dist(xyz[k], cal_pos);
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
        self.static_cal_rad.fill(0.0);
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

    pub fn elements_xyz(&self) -> Vec<(f64, f64, f64)> {
        let n = self.n_ant.max(1);
        let xy: Vec<(f64, f64)> = if self.layout == ArrayLayout::Gps {
            if let Some(ref g) = self.gps_xyz {
                if g.len() == n {
                    g.iter().map(|&(x, y, _)| (x, y)).collect()
                } else {
                    self.nominal_xy(n)
                }
            } else {
                self.nominal_xy(n)
            }
        } else {
            self.nominal_xy(n)
        };
        (0..n)
            .map(|k| {
                let z = if !self.mode_3d {
                    0.0
                } else if let Some(z_ovr) = self.z_override_m.get(k).copied().flatten() {
                    z_ovr
                } else if self.layout == ArrayLayout::Gps {
                    self.gps_xyz.as_ref().and_then(|g| g.get(k)).map(|p| p.2).unwrap_or(0.0)
                } else {
                    0.0
                };
                (xy[k].0, xy[k].1, z)
            })
            .collect()
    }

    pub fn elements_xy(&self) -> Vec<(f64, f64)> {
        self.elements_xyz().into_iter().map(|(x, y, _)| (x, y)).collect()
    }

    fn nominal_xy(&self, n: usize) -> Vec<(f64, f64)> {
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

    pub fn effective_dz_m(&self) -> f64 {
        if !self.mode_3d {
            return 0.0;
        }
        let xyz = self.elements_xyz();
        let active = self.active_array_indices();
        if active.len() < 2 {
            return 0.0;
        }
        let mut min_z = f64::INFINITY;
        let mut max_z = f64::NEG_INFINITY;
        for &idx in &active {
            let z = xyz[idx].2;
            min_z = min_z.min(z);
            max_z = max_z.max(z);
        }
        (max_z - min_z).max(0.0)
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

    /// 3D steering vector `a_k(az, el)` in ENU coordinates (`az`: 0=N, 90=E; `el`: 0=horizon, 90=zenith).
    /// When `mode_3d == false`, collapses identically to 2D horizontal steering (`z=0, el=0`).
    /// Noise Sense (`AUX`) nodes get `a_k = 0` so MVDR uses them strictly for local QRM cancellation!
    pub fn steering_vec(&self, az_deg: f64, el_deg: f64) -> Vec<C64> {
        let xyz = self.elements_xyz();
        let active = self.active_array_indices();
        let (x0, y0, z0) = xyz[active[0]];
        let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
        let az = az_deg.to_radians();
        let el = if self.mode_3d {
            el_deg.clamp(0.0, 90.0).to_radians()
        } else {
            0.0
        };
        let (sa, ca) = (az.sin(), az.cos());
        let (se, ce) = (el.sin(), el.cos());
        xyz.iter()
            .enumerate()
            .map(|(k, &(x, y, z))| {
                if self.noise_sense.get(k).copied().unwrap_or(false) {
                    C64::default()
                } else {
                    let proj = ((x - x0) * sa + (y - y0) * ca) * ce + (z - z0) * se;
                    C64::from_polar(1.0, 2.0 * PI * proj / lambda)
                }
            })
            .collect()
    }

    /// Generate a realistic N-element CW DX + QRM scenario (3D includes same-azimuth 0° groundwave + 70° NVIS QRM).
    pub fn gen_sim_block(&mut self, n_samples: usize, fs: f64) -> Vec<Vec<C64>> {
        let n_ant = self.n_ant.max(1);
        let (a_dx, a_qrm1, a_qrm2) = if self.mode_3d {
            (
                self.steering_vec(45.0, 15.0),
                self.steering_vec(45.0, 0.0),
                self.steering_vec(290.0, 70.0),
            )
        } else {
            (
                self.steering_vec(45.0, 0.0),
                self.steering_vec(155.0, 0.0),
                self.steering_vec(290.0, 0.0),
            )
        };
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
            // Fast +/-80 Hz narrowband frequency-acquiring reference tracker around `ref_offset_hz`.
            // Handles VHF/UHF crystal tolerances (where +/-15 Hz is <0.1 ppm) and measures local
            // narrowband SNR against the median of nearby bins so a loud desired signal elsewhere
            // in the passband (e.g. NOAA WX or strong CW) never blocks `REF LOCK`!
            let df_step = (fs / (2.0 * n as f64)).max(2.0); // ~7.8 Hz half-bin spacing at 1000 sps / 64
            let half_bins: i32 = (80.0 / df_step).ceil().clamp(4.0, 14.0) as i32;
            let n_bins = (2 * half_bins + 1) as usize;
            let mut sum_ref = vec![C64::default(); m];
            let mut min_snr_db = 45.0f64;

            // Find peak carrier on element 0 first, then track each element k within +/-25 Hz of it
            // (or independently across +/-80 Hz if elements have larger crystal spread).
            let eval_element = |ek: &[C64], f_center: f64, span_bins: i32| -> (f64, C64, f64) {
                let mut best_p = -1.0f64;
                let mut best_idx = 0usize;
                let mut best_c = C64::default();
                let mut pw = Vec::with_capacity((2 * span_bins + 1) as usize);
                for b in -span_bins..=span_bins {
                    let f = f_center + (b as f64) * df_step;
                    let w = -2.0 * PI * f / fs;
                    let step_rot = C64::from_polar(1.0, w);
                    let mut rot = C64::new(1.0, 0.0);
                    let mut acc = C64::default();
                    for &s in ek.iter().take(n) {
                        acc = acc.add(s.mul(rot));
                        rot = rot.mul(step_rot);
                    }
                    let p = acc.norm2();
                    let idx = pw.len();
                    pw.push(p);
                    if p > best_p {
                        best_p = p;
                        best_idx = idx;
                        best_c = acc;
                    }
                }
                // Parabolic log-power refinement for < 1 Hz frequency tracking
                let delta = if best_idx > 0 && best_idx + 1 < pw.len() {
                    let pm = pw[best_idx - 1].max(1e-18).ln();
                    let p0 = pw[best_idx].max(1e-18).ln();
                    let pp = pw[best_idx + 1].max(1e-18).ln();
                    let denom = pm - 2.0 * p0 + pp;
                    if denom < -1e-9 {
                        (0.5 * (pm - pp) / denom).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                let f_peak = f_center + ((best_idx as i32 - span_bins) as f64 + delta) * df_step;
                // Re-project at exact `f_peak` for unbiased carrier phase
                let w = -2.0 * PI * f_peak / fs;
                let step_rot = C64::from_polar(1.0, w);
                let mut rot = C64::new(1.0, 0.0);
                let mut exact_c = C64::default();
                for &s in ek.iter().take(n) {
                    exact_c = exact_c.add(s.mul(rot));
                    rot = rot.mul(step_rot);
                }
                let exact_p = exact_c.norm2().max(best_p);
                // Local narrowband noise floor = median of bins at least 2 steps away from peak
                let mut bg: Vec<f64> = pw
                    .iter()
                    .enumerate()
                    .filter(|&(idx, _)| idx.abs_diff(best_idx) >= 2)
                    .map(|(_, &v)| v)
                    .collect();
                bg.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let med = bg.get(bg.len() / 2).copied().unwrap_or(1e-12).max(1e-12);
                let snr_db = (10.0 * ((exact_p + 1e-12) / med).log10()).clamp(0.0, 45.0);
                (f_peak, if exact_c.norm2() > 0.0 { exact_c } else { best_c }, snr_db)
            };

            let _ = n_bins;
            let mut ref_freqs = vec![self.ref_offset_hz; m];
            let (f0_peak, c0, snr0) = eval_element(&x_raw[0], self.ref_offset_hz, half_bins);
            self.cal_df_hz[0] = f0_peak - self.ref_offset_hz;
            ref_freqs[0] = f0_peak;
            sum_ref[0] = c0;
            min_snr_db = min_snr_db.min(snr0);

            for k in 1..m {
                let (fk_peak, ck, snrk) = eval_element(&x_raw[k], self.ref_offset_hz, half_bins);
                self.cal_df_hz[k] = fk_peak - self.ref_offset_hz;
                // If element k is within 4 Hz of element 0 (same crystal/RF), evaluate at exact f0_peak
                // so relative phase `arg(sum_ref[k] * sum_ref[0].conj())` has zero frequency-mismatch phase bias.
                if (fk_peak - f0_peak).abs() <= 4.0 {
                    let w = -2.0 * PI * f0_peak / fs;
                    let step_rot = C64::from_polar(1.0, w);
                    let mut rot = C64::new(1.0, 0.0);
                    let mut acc = C64::default();
                    for &s in x_raw[k].iter().take(n) {
                        acc = acc.add(s.mul(rot));
                        rot = rot.mul(step_rot);
                    }
                    ref_freqs[k] = f0_peak;
                    sum_ref[k] = acc;
                } else {
                    ref_freqs[k] = fk_peak;
                    sum_ref[k] = ck;
                }
                min_snr_db = min_snr_db.min(snrk);
            }
            self.cal_snr_db = 0.8 * self.cal_snr_db + 0.2 * min_snr_db;
            // Hysteresis prevents lock/search flicker
            if self.cal_snr_db >= 8.0 {
                self.ref_locked = true;
            } else if self.cal_snr_db < 4.5 {
                self.ref_locked = false;
            }
            let xyz = self.elements_xyz();
            let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
            let div = self.ref_harmonic_div.max(1) as f64;
            for k in 1..m {
                if self.ref_locked {
                    let ph_raw = sum_ref[k].mul(sum_ref[0].conj()).arg();
                    let ph_err = if self.ref_harmonic_div > 1 {
                        if !self.ref_unwrap_init[k] {
                            self.ref_prev_raw_rad[k] = ph_raw;
                            self.ref_unwrapped_rad[k] = ph_raw;
                            self.ref_unwrap_init[k] = true;
                        } else {
                            let mut d = ph_raw - self.ref_prev_raw_rad[k];
                            while d > PI {
                                d -= 2.0 * PI;
                            }
                            while d < -PI {
                                d += 2.0 * PI;
                            }
                            self.ref_unwrapped_rad[k] += d;
                            self.ref_prev_raw_rad[k] = ph_raw;
                        }
                        self.ref_unwrapped_rad[k] / div
                    } else {
                        self.ref_unwrap_init[k] = false;
                        ph_raw
                    };
                    // Subtract known propagation phase difference if beacon is off-center (3D slant range)!
                    let geo_phi = if let Some((bx, by, bz)) = self.beacon_xyz {
                        let b_pos = (bx, by, if self.mode_3d { bz } else { 0.0 });
                        let d0 = Self::slant_dist(xyz[0], b_pos);
                        let dk = Self::slant_dist(xyz[k], b_pos);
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
            // Coherent reference-beacon notch: subtract the exact tracked beacon sinusoid from
            // every aligned channel `x[k]` before MVDR covariance `R` and CW audio demodulation.
            // Keeps the beacon visible on the raw Radio A gray spectrum while removing it by >40 dB
            // from the cyan array trace, speaker audio, and MVDR's spatial null budget!
            if self.ref_locked && (self.cw_offset_hz - self.ref_offset_hz).abs() > 35.0 {
                let inv_n = 1.0 / (n as f64);
                for k in 0..m {
                    let total_corr = if k == 0 {
                        0.0
                    } else {
                        self.cal_phase_rad[k] + self.static_cal_rad.get(k).copied().unwrap_or(0.0)
                    };
                    let amp_k = sum_ref[k].scale(inv_n).mul(C64::from_polar(1.0, -total_corr));
                    let step_pos = C64::from_polar(1.0, 2.0 * PI * ref_freqs[k] / fs);
                    let mut rot = C64::new(1.0, 0.0);
                    for s in x[k].iter_mut().take(n) {
                        *s = s.sub(amp_k.mul(rot));
                        rot = rot.mul(step_pos);
                    }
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
            for (k, xk) in x.iter().enumerate().take(m) {
                let sk = xk[i].mul(mix);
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
                    let a = self.steering_vec(deg as f64, self.steer_el_deg);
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
                let a_null = self.steering_vec(self.null_az_deg, self.null_el_deg);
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
                        let a = self.steering_vec(self.steer_az_deg, self.steer_el_deg);
                        for k in 0..m {
                            w[k] = a[k].conj();
                        }
                    }
                }
            }
            CombineMode::AutoNull | CombineMode::SteerNull => {
                let s = if self.mode == CombineMode::SteerNull {
                    self.steering_vec(self.steer_az_deg, self.steer_el_deg)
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

        // 5. Update 360-deg Azimuth pattern + optional 0..90 deg Elevation cut pattern
        fn eval_dir(w: &[C64], r_inv: &[Vec<C64>], a: &[C64]) -> (f64, f64) {
            let m = w.len();
            let mut resp = C64::default();
            for i in 0..m {
                resp = resp.add(w[i].mul(a[i]));
            }
            let mut denom = 0.0f64;
            for i in 0..m {
                let mut row_s = C64::default();
                for j in 0..m {
                    row_s = row_s.add(r_inv[i][j].mul(a[j]));
                }
                denom += a[i].conj().mul(row_s).re;
            }
            (resp.abs(), (1.0 / denom.max(1e-9)).log10())
        }

        let mut pat_raw = [0.0f64; 72];
        let mut pat_max = 1e-6f64;
        let mut rdf_raw = [0.0f64; 72];
        let mut rdf_min = f64::INFINITY;
        let mut rdf_max = f64::NEG_INFINITY;
        for k in 0..72 {
            let a = self.steering_vec((k as f64) * 5.0, self.steer_el_deg);
            let (r_abs, p_capon) = eval_dir(&w, &r_inv, &a);
            pat_raw[k] = r_abs;
            pat_max = pat_max.max(r_abs);
            rdf_raw[k] = p_capon;
            rdf_min = rdf_min.min(p_capon);
            rdf_max = rdf_max.max(p_capon);
        }
        let rdf_span = (rdf_max - rdf_min).max(0.2);
        for k in 0..72 {
            self.pattern_db[k] = (20.0 * ((pat_raw[k] / pat_max) + 1e-4).log10()).clamp(-30.0, 0.0) as f32;
            self.rdf_norm[k] = ((rdf_raw[k] - rdf_min) / rdf_span).clamp(0.0, 1.0) as f32;
        }

        if self.mode_3d {
            let mut el_pat = [0.0f64; 19];
            let mut el_pmax = 1e-6f64;
            let mut el_rdf = [0.0f64; 19];
            let mut el_rmin = f64::INFINITY;
            let mut el_rmax = f64::NEG_INFINITY;
            for k in 0..19 {
                let a = self.steering_vec(self.steer_az_deg, (k as f64) * 5.0);
                let (r_abs, p_capon) = eval_dir(&w, &r_inv, &a);
                el_pat[k] = r_abs;
                el_pmax = el_pmax.max(r_abs);
                el_rdf[k] = p_capon;
                el_rmin = el_rmin.min(p_capon);
                el_rmax = el_rmax.max(p_capon);
            }
            let el_rspan = (el_rmax - el_rmin).max(0.2);
            for k in 0..19 {
                self.el_pattern_db[k] = (20.0 * ((el_pat[k] / el_pmax) + 1e-4).log10()).clamp(-30.0, 0.0) as f32;
                self.el_rdf_norm[k] = ((el_rdf[k] - el_rmin) / el_rspan).clamp(0.0, 1.0) as f32;
            }
        } else {
            self.el_pattern_db = [0.0; 19];
            self.el_rdf_norm = [0.0; 19];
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
        // 2-pole cascaded complex LPF (~65 Hz bandwidth): rejects off-frequency ref beacon (-250 Hz)
        // by >25 dB and cuts wideband hiss while keeping 25 WPM Morse crisp.
        let alpha = (2.0 * PI * 65.0 / fs).clamp(0.05, 0.7);
        let dphi_mix = -2.0 * PI * self.cw_offset_hz / fs;
        let mut filtered = Vec::with_capacity(n);
        for &s in &y {
            let shift = C64::from_polar(1.0, self.cw_mix_phase);
            self.cw_mix_phase = (self.cw_mix_phase + dphi_mix).rem_euclid(2.0 * PI);
            let shifted = s.mul(shift);
            self.cw_lpf_re += alpha * (shifted.re - self.cw_lpf_re);
            self.cw_lpf_im += alpha * (shifted.im - self.cw_lpf_im);
            self.cw_lpf2_re += alpha * (self.cw_lpf_re - self.cw_lpf2_re);
            self.cw_lpf2_im += alpha * (self.cw_lpf_im - self.cw_lpf2_im);
            filtered.push(C64::new(self.cw_lpf2_re, self.cw_lpf2_im));
        }

        // Smooth linear-interpolated upsampling (eliminates 1000 Hz zero-order-hold staircase buzz)
        let dphi = 2.0 * PI * self.cw_pitch_hz / (out_rate.max(8_000) as f64);
        let prev = self.cw_prev_s;
        for k in 0..out_n {
            let pos = (k as f64) * (n as f64) / (out_n.max(1) as f64);
            let idx = (pos.floor() as usize).min(n - 1);
            let frac = (pos - idx as f64).clamp(0.0, 1.0);
            let s0 = if idx == 0 { prev } else { filtered[idx - 1] };
            let s1 = filtered[idx];
            let re = s0.re + frac * (s1.re - s0.re);
            let im = s0.im + frac * (s1.im - s0.im);
            let tone = self.cw_phase.cos() * re - self.cw_phase.sin() * im;
            self.cw_phase = (self.cw_phase + dphi).rem_euclid(2.0 * PI);
            audio.push((tone * audio_gain).clamp(-0.95, 0.95) as f32);
        }
        if let Some(&last) = filtered.last() {
            self.cw_prev_s = last;
        }

        (y, audio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_3d_off_preserves_2d_parity() {
        let mut dsp = PhasedDsp::new(4);
        dsp.freq_hz = 7_050_000.0;
        dsp.z_override_m = vec![Some(0.0), Some(18.3), Some(0.0), Some(18.3)];
        dsp.mode_3d = false;
        let a0 = dsp.steering_vec(45.0, 0.0);
        let a35 = dsp.steering_vec(45.0, 35.0);
        for k in 0..4 {
            assert!((a0[k].re - a35[k].re).abs() < 1e-12 && (a0[k].im - a35[k].im).abs() < 1e-12);
        }
        assert_eq!(dsp.effective_dz_m(), 0.0);
    }

    #[test]
    fn mode_3d_mvdr_rejects_same_azimuth_groundwave_and_slant_cal_converges() {
        let mut dsp = PhasedDsp::new(4);
        dsp.freq_hz = 7_050_000.0;
        dsp.spacing_m = 20.0;
        dsp.mode_3d = true;
        dsp.mode = CombineMode::SteerNull;
        dsp.steer_az_deg = 45.0;
        dsp.steer_el_deg = 15.0;
        dsp.z_override_m = vec![Some(0.0), Some(18.3), Some(0.0), Some(18.3)];

        let a_dx = dsp.steering_vec(45.0, 15.0);
        let a_gnd = dsp.steering_vec(45.0, 0.0);
        let ph_diff = (a_dx[1].mul(a_gnd[1].conj())).arg().abs();
        assert!(ph_diff > 0.5, "roof node must separate 15° DX from 0° groundwave (diff={ph_diff})");

        for _ in 0..6 {
            let blk = dsp.gen_sim_block(128, 1000.0);
            let _ = dsp.process_block(&blk, 1000.0, 24_000);
        }
        // Check that elevation cut has deeper response at 15° (bin 3) than at 0° (bin 0) on the same azimuth!
        assert!(
            dsp.el_pattern_db[3] - dsp.el_pattern_db[0] > 12.0,
            "expected >12 dB rejection between 15° DX ({:.1} dB) and 0° QRM ({:.1} dB)",
            dsp.el_pattern_db[3],
            dsp.el_pattern_db[0]
        );

        // 3D slant-range calibration check against a beacon at (15, 0, 0)
        dsp.clear_static_cal();
        let xyz = dsp.elements_xyz();
        let cal_pt = (15.0, 0.0, 0.0);
        let lambda = 299_792_458.0 / dsp.freq_hz;
        let d0 = PhasedDsp::slant_dist(xyz[0], cal_pt);
        for k in 0..4 {
            let dk = PhasedDsp::slant_dist(xyz[k], cal_pt);
            // Simulate measured cross-correlation conj matching propagation phase from cal_pt
            dsp.nb_r0k[k] = C64::from_polar(1.0, 2.0 * PI * (dk - d0) / lambda);
        }
        dsp.calibrate_known_xyz(cal_pt.0, cal_pt.1, cal_pt.2);
        assert!(dsp.static_cal_rad[1].abs() < 1e-6, "slant-aligned phase should produce ~0 residual error");
    }

    #[test]
    fn harmonic_3x_ref_beacon_tracks_unwrapped_lo_phase() {
        let mut dsp = PhasedDsp::new(2);
        dsp.freq_hz = 7_074_000.0;
        dsp.ref_track = true;
        dsp.ref_offset_hz = -250.0;
        dsp.ref_harmonic_div = 3;
        let fs = 1000.0;
        let n = 128usize;
        // Sweep true fundamental LO phase difference across 0 -> 1.6 * PI (3x harmonic wraps > 2 full cycles!)
        for step in 0..32 {
            let true_phi = (step as f64) * 0.15; // 0..4.65 rad (> 266 deg)
            let harm_phi = 3.0 * true_phi;
            let mut ch0 = Vec::with_capacity(n);
            let mut ch1 = Vec::with_capacity(n);
            for i in 0..n {
                let w = 2.0 * PI * dsp.ref_offset_hz * (i as f64) / fs;
                ch0.push(C64::from_polar(1.0, w));
                ch1.push(C64::from_polar(1.0, w + harm_phi));
            }
            let _ = dsp.process_block(&[ch0, ch1], fs, 24_000);
            if dsp.ref_locked {
                assert!(
                    (dsp.cal_phase_rad[1] - true_phi).abs() < 0.05,
                    "step {step}: expected {true_phi:.3}, got {:.3}",
                    dsp.cal_phase_rad[1]
                );
            }
        }
        assert!(dsp.ref_locked, "3x harmonic reference should achieve lock");
    }
}
