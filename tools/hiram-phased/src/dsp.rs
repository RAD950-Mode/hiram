//! Pure-Rust Phased-Array DSP Engine (no external BLAS/FFT deps required):
//! - Radix-2 Hann-windowed FFT for dual-trace spectrum + scrolling waterfall
//! - Reference-beacon crystal offset & phase tracker
//! - Combining modes: Manual NCC-2, Auto-Null (MVDR), Steer+Null (MVDR), MRC, A/B Bypass
//! - CW/baseband audio demodulator outputting `f32` samples at the audio device rate (`48 kHz`)
//! - Built-in 2-element 160m CW + QRM simulator for offline testing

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
    pub fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayLayout {
    Line,
    Square2x2,
    Gps,
}

impl ArrayLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Line => "Line (E-W)",
            Self::Square2x2 => "2x2 Square",
            Self::Gps => "GPS Survey",
        }
    }
    pub const ALL: [Self; 3] = [Self::Line, Self::Square2x2, Self::Gps];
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
            Self::Mrc => "MRC (+3 dB)",
            Self::RadioA => "Radio A",
            Self::RadioB => "Radio B",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Manual => "Manual phase & gain combiner (NCC-2 style). Drag the Null handle in Null Steer mode, or adjust Phase/Gain directly.",
            Self::AutoNull => "Blind adaptive MVDR nuller. Automatically minimizes total QRM/noise power with no steering required.",
            Self::SteerNull => "Adaptive MVDR beamformer. Holds gain toward your Beam Steer heading while automatically nulling off-axis QRM.",
            Self::Mrc => "Maximal Ratio Combining (+3 dB). Choose 'Cursor Lock' to lock onto the weak signal under your CW Hz cursor, or 'Azimuth Lock' to point MRC at a specific compass bearing.",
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

/// 2-element phased-array combiner, ref-beacon tracker, and CW audio demodulator.
pub struct PhasedDsp {
    pub mode: CombineMode,
    pub polar_mode: PolarMode,
    pub mrc_target: MrcTarget,
    pub layout: ArrayLayout,
    pub manual_phase_deg: f64,
    pub manual_gain_db: f64,
    pub steer_az_deg: f64,
    pub null_az_deg: f64,
    pub spacing_m: f64,
    pub gps_xy: Option<[(f64, f64); 2]>,
    pub freq_hz: f64,
    pub cw_offset_hz: f64,
    pub cw_pitch_hz: f64,
    pub ref_track: bool,
    pub ref_offset_hz: f64,

    // Running state & live polar/RDF outputs (72 bins = every 5 degrees, 0..355 deg)
    pub cal_df_hz: f64,
    pub cal_phase_rad: f64,
    pub cal_snr_db: f64,
    pub ref_locked: bool,
    pub pattern_db: [f32; 72],
    pub rdf_norm: [f32; 72],
    pub floor_delta_db: f32,
    /// Estimated arrival azimuth(s) (primary, 2-element mirror) of the signal under `cw_offset_hz`.
    pub sig_az_deg: Option<(f32, f32)>,
    nb_phase: f64,
    nb0_lpf: C64,
    nb1_lpf: C64,
    nb_r01: C64,
    lo_phase: f64,
    cw_phase: f64,
    cw_lpf_re: f64,
    cw_lpf_im: f64,
    agc_rms: f64,
    sim_t: f64,
    sim_rng: u64,
}

impl PhasedDsp {
    pub fn new() -> Self {
        Self {
            mode: CombineMode::Manual,
            polar_mode: PolarMode::Beam,
            mrc_target: MrcTarget::Cursor,
            layout: ArrayLayout::Line,
            manual_phase_deg: 0.0,
            manual_gain_db: 0.0,
            steer_az_deg: 45.0,
            null_az_deg: 155.0,
            spacing_m: 40.0,
            gps_xy: None,
            freq_hz: 1_825_000.0,
            cw_offset_hz: 35.0,
            cw_pitch_hz: 700.0,
            ref_track: false,
            ref_offset_hz: -250.0,
            cal_df_hz: 0.0,
            cal_phase_rad: 0.0,
            cal_snr_db: 0.0,
            ref_locked: false,
            pattern_db: [0.0; 72],
            rdf_norm: [0.0; 72],
            floor_delta_db: 0.0,
            sig_az_deg: None,
            nb_phase: 0.0,
            nb0_lpf: C64::default(),
            nb1_lpf: C64::default(),
            nb_r01: C64::default(),
            lo_phase: 0.0,
            cw_phase: 0.0,
            cw_lpf_re: 0.0,
            cw_lpf_im: 0.0,
            agc_rms: 0.05,
            sim_t: 0.0,
            sim_rng: 0x1234_5678_9ABC_DEF0,
        }
    }

    pub fn elements_xy(&self) -> [(f64, f64); 2] {
        let half = self.spacing_m * 0.5;
        match self.layout {
            ArrayLayout::Gps => self.gps_xy.unwrap_or([(-half, 0.0), (half, 0.0)]),
            ArrayLayout::Line => [(-half, 0.0), (half, 0.0)],
            ArrayLayout::Square2x2 => [(-half, -half * 0.5), (half, half * 0.5)],
        }
    }

    pub fn effective_spacing_m(&self) -> f64 {
        let [(x0, y0), (x1, y1)] = self.elements_xy();
        (x1 - x0).hypot(y1 - y0)
    }

    /// Steering vector phase difference `phi` (rad) for element 1 relative to element 0 at azimuth `az_deg` (0=N, 90=E).
    fn steering_phi(&self, az_deg: f64) -> f64 {
        let [(x0, y0), (x1, y1)] = self.elements_xy();
        let dx = x1 - x0;
        let dy = y1 - y0;
        let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
        let az = az_deg.to_radians();
        let proj = dx * az.sin() + dy * az.cos();
        2.0 * PI * proj / lambda
    }

    /// Generate a realistic 2-radio 160m CW + strong QRM block for offline simulator mode.
    pub fn gen_sim_block(&mut self, n: usize, fs: f64) -> (Vec<C64>, Vec<C64>) {
        let mut a = Vec::with_capacity(n);
        let mut b = Vec::with_capacity(n);
        let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
        // DX CW signal at 45 deg, strong local QRM at 155 deg
        let phi_dx = 2.0 * PI * self.spacing_m * (45.0f64.to_radians()).sin() / lambda;
        let phi_qrm = 2.0 * PI * self.spacing_m * (155.0f64.to_radians()).sin() / lambda;
        let dt = 1.0 / fs;

        for _ in 0..n {
            let t = self.sim_t;
            self.sim_t += dt;
            // Simple CW keying envelope ("CQ")
            let slot = ((t * 7.0) as u64) % 24;
            let key = matches!(slot, 0..=2 | 4 | 6..=8 | 10 | 14..=16 | 18..=20 | 22);
            let dx_amp = if key { 0.14 } else { 0.0 };
            let dx = C64::from_polar(dx_amp, 2.0 * PI * 35.0 * t);

            // Strong wideband/harmonic local QRM at -110 Hz and +15 Hz
            let qrm = C64::from_polar(0.38, 2.0 * PI * -110.0 * t)
                .add(C64::from_polar(0.24, 2.0 * PI * 15.0 * t));

            // Optional reference beacon at `ref_offset_hz`
            let ref_sig = if self.ref_track {
                C64::from_polar(0.22, 2.0 * PI * self.ref_offset_hz * t)
            } else {
                C64::default()
            };

            let n1 = self.next_noise(0.03);
            let n2 = self.next_noise(0.03);

            let s0 = dx.add(qrm).add(ref_sig).add(n1);
            let s1 = dx
                .mul(C64::from_polar(1.0, phi_dx))
                .add(qrm.mul(C64::from_polar(1.0, phi_qrm)))
                .add(ref_sig.mul(C64::from_polar(1.0, 0.42)))
                .add(n2);
            a.push(s0);
            b.push(s1);
        }
        (a, b)
    }

    fn next_noise(&mut self, sigma: f64) -> C64 {
        let mut u = || {
            self.sim_rng = self.sim_rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((self.sim_rng >> 33) as f64 / (u32::MAX as f64)) * 2.0 - 1.0
        };
        C64::new(u() * sigma, u() * sigma)
    }

    /// Combine two aligned complex baseband blocks `(x0, x1)` and return:
    /// `(combined_iq, demod_audio_at_out_rate)`.
    pub fn process_block(&mut self, x0: &[C64], x1_raw: &[C64], fs: f64, out_rate: u32) -> (Vec<C64>, Vec<f32>) {
        let n = x0.len().min(x1_raw.len());
        if n == 0 {
            return (Vec::new(), Vec::new());
        }

        // 1. Optional Reference-Beacon cross-correlation phase/freq lock
        let mut x1 = Vec::with_capacity(n);
        if self.ref_track {
            // Mix both channels by -ref_offset_hz and correlate
            let mut acc = C64::default();
            let mut p0 = 0.0;
            let mut p1 = 0.0;
            for i in 0..n {
                let mix = C64::from_polar(1.0, -2.0 * PI * self.ref_offset_hz * (i as f64) / fs);
                let r0 = x0[i].mul(mix);
                let r1 = x1_raw[i].mul(mix);
                acc = acc.add(r1.mul(r0.conj()));
                p0 += r0.norm2();
                p1 += r1.norm2();
            }
            let coh = acc.abs() / (p0 * p1 + 1e-12).sqrt();
            self.cal_snr_db = (20.0 * (coh / (1.0 - coh.min(0.999) + 1e-4)).log10()).clamp(0.0, 45.0);
            self.ref_locked = coh > 0.35;
            if self.ref_locked {
                self.cal_phase_rad = acc.arg();
            }
            let corr = C64::from_polar(1.0, -self.cal_phase_rad);
            for &s in &x1_raw[..n] {
                self.lo_phase = (self.lo_phase + 2.0 * PI * self.cal_df_hz / fs) % (2.0 * PI);
                x1.push(s.mul(corr));
            }
        } else {
            self.ref_locked = false;
            x1.extend_from_slice(&x1_raw[..n]);
        }

        // 2. Narrowband (~45 Hz) cursor cross-correlation around `cw_offset_hz` ->
        //    drives both Cursor-Selective MRC and live arrival-azimuth estimation!
        let nb_alpha = (2.0 * PI * 45.0 / fs).clamp(0.02, 0.5);
        let dphi_nb = -2.0 * PI * self.cw_offset_hz / fs;
        let mut r01_nb = C64::default();
        let mut p0_nb = 0.0;
        let mut p1_nb = 0.0;
        for i in 0..n {
            self.nb_phase = (self.nb_phase + dphi_nb) % (2.0 * PI);
            let mix = C64::from_polar(1.0, self.nb_phase);
            let s0 = x0[i].mul(mix);
            let s1 = x1[i].mul(mix);
            self.nb0_lpf = self.nb0_lpf.add(s0.sub(self.nb0_lpf).scale(nb_alpha));
            self.nb1_lpf = self.nb1_lpf.add(s1.sub(self.nb1_lpf).scale(nb_alpha));
            r01_nb = r01_nb.add(self.nb0_lpf.mul(self.nb1_lpf.conj()));
            p0_nb += self.nb0_lpf.norm2();
            p1_nb += self.nb1_lpf.norm2();
        }
        self.nb_r01 = self.nb_r01.scale(0.75).add(r01_nb.scale(0.25));
        let nb_coh = r01_nb.abs() / (p0_nb * p1_nb + 1e-12).sqrt();
        // Estimate arrival azimuth(s) (primary + 2-element baseline mirror) from narrowband phase Δφ = arg(x1 * x0*)
        self.sig_az_deg = if nb_coh > 0.25 {
            let dphi_10 = self.nb_r01.conj().arg(); // phase of element 1 relative to element 0
            let [(ex0, ey0), (ex1, ey1)] = self.elements_xy();
            let dx = ex1 - ex0;
            let dy = ey1 - ey0;
            let d = dx.hypot(dy);
            let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
            let k_d = 2.0 * PI * d / lambda;
            if k_d > 1e-3 {
                let u = (dphi_10 / k_d).clamp(-1.0, 1.0);
                let alpha = dx.atan2(dy); // baseline orientation (0=N, 90=E)
                let delta = u.acos();
                let norm_deg = |rad: f64| {
                    let mut deg = rad.to_degrees() % 360.0;
                    if deg < 0.0 {
                        deg += 360.0;
                    }
                    deg as f32
                };
                Some((norm_deg(alpha - delta), norm_deg(alpha + delta)))
            } else {
                None
            }
        } else {
            None
        };

        // Compute 2x2 Hermitian covariance R (used for MVDR + live 360-deg Capon RDF!)
        let mut r00 = 1e-4;
        let mut r11 = 1e-4;
        let mut r01 = C64::default();
        for i in 0..n {
            r00 += x0[i].norm2();
            r11 += x1[i].norm2();
            r01 = r01.add(x0[i].mul(x1[i].conj()));
        }
        let inv_n = 1.0 / (n as f64);
        r00 *= inv_n;
        r11 *= inv_n;
        r01 = r01.scale(inv_n);
        let det = (r00 * r11 - r01.norm2()).max(1e-9);

        // Compute 2-element combining weights (w0, w1)
        let (w0, w1) = match self.mode {
            CombineMode::RadioA => (C64::new(1.0, 0.0), C64::new(0.0, 0.0)),
            CombineMode::RadioB => (C64::new(0.0, 0.0), C64::new(1.0, 0.0)),
            CombineMode::Manual => {
                let g = 10.0f64.powf(self.manual_gain_db / 20.0);
                let ph = if self.polar_mode == PolarMode::Null {
                    self.steering_phi(self.null_az_deg) + PI + self.manual_phase_deg.to_radians()
                } else {
                    self.manual_phase_deg.to_radians()
                };
                (C64::new(0.707, 0.0), C64::from_polar(0.707 * g, ph))
            }
            CombineMode::Mrc => {
                let ph = match self.mrc_target {
                    MrcTarget::Cursor => self.nb_r01.arg(),
                    MrcTarget::Azimuth => -self.steering_phi(self.steer_az_deg),
                };
                (C64::new(0.707, 0.0), C64::from_polar(0.707, ph))
            }
            CombineMode::AutoNull | CombineMode::SteerNull => {
                let (s0, s1) = if self.mode == CombineMode::SteerNull {
                    let phi = self.steering_phi(self.steer_az_deg);
                    (C64::new(1.0, 0.0), C64::from_polar(1.0, phi))
                } else {
                    (C64::new(1.0, 0.0), C64::new(0.0, 0.0))
                };
                let mut w0 = C64::new(r11, 0.0).mul(s0).sub(r01.mul(s1)).scale(1.0 / det);
                let mut w1 = r01.conj().scale(-1.0).mul(s0).add(C64::new(r00, 0.0).mul(s1)).scale(1.0 / det);
                let norm = (w0.norm2() + w1.norm2()).sqrt().max(1e-6);
                w0 = w0.scale(1.0 / norm);
                w1 = w1.scale(1.0 / norm);
                (w0, w1)
            }
        };

        // Update 360-deg Array Factor Pattern & Capon RDF spatial spectrum (72 bins, 5 deg/bin)
        let mut pat_raw = [0.0f64; 72];
        let mut pat_max = 1e-6f64;
        let mut rdf_raw = [0.0f64; 72];
        let mut rdf_min = f64::INFINITY;
        let mut rdf_max = 1e-9f64;
        for k in 0..72 {
            let az = (k as f64) * 5.0;
            let phi = self.steering_phi(az);
            let a1 = C64::from_polar(1.0, phi);
            // Array gain |w0*1 + w1*a1|
            let resp = w0.add(w1.mul(a1)).abs();
            pat_raw[k] = resp;
            if resp > pat_max {
                pat_max = resp;
            }
            // Capon RDF: 1 / (a^H R^-1 a)
            let inv_a0 = C64::new(r11, 0.0).sub(r01.mul(a1)).scale(1.0 / det);
            let inv_a1 = r01.conj().scale(-1.0).add(C64::new(r00, 0.0).mul(a1)).scale(1.0 / det);
            let denom = (inv_a0.re + a1.conj().mul(inv_a1).re).max(1e-9);
            let p_capon = (1.0 / denom).log10();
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

        let mut y = Vec::with_capacity(n);
        let mut p0_sum = 0.0;
        let mut py_sum = 0.0;
        for i in 0..n {
            p0_sum += x0[i].norm2();
            let yi = x0[i].mul(w0).add(x1[i].mul(w1));
            py_sum += yi.norm2();
            y.push(yi);
        }
        let delta_db = 10.0 * ((py_sum + 1e-12) / (p0_sum + 1e-12)).log10();
        self.floor_delta_db = 0.8 * self.floor_delta_db + 0.2 * (delta_db as f32);
        // Slow AGC locked to Radio 0 RMS so deep phased nulls remain audibly deep!
        let blk_rms = (p0_sum / (n as f64)).sqrt().max(1e-4);
        self.agc_rms = 0.92 * self.agc_rms + 0.08 * blk_rms;
        let audio_gain = (0.18 / self.agc_rms).clamp(0.1, 12.0);

        // 3. Demodulate complex baseband `y` -> real audio at `out_rate` Hz (CW pitch shifted)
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
