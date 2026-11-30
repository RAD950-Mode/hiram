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
    pub manual_phase_deg: f64,
    pub manual_gain_db: f64,
    pub steer_az_deg: f64,
    pub spacing_m: f64,
    pub freq_hz: f64,
    pub cw_offset_hz: f64,
    pub cw_pitch_hz: f64,
    pub ref_track: bool,
    pub ref_offset_hz: f64,

    // Running state
    pub cal_df_hz: f64,
    pub cal_phase_rad: f64,
    pub cal_snr_db: f64,
    pub ref_locked: bool,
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
            manual_phase_deg: 0.0,
            manual_gain_db: 0.0,
            steer_az_deg: 45.0,
            spacing_m: 40.0,
            freq_hz: 1_825_000.0,
            cw_offset_hz: 0.0,
            cw_pitch_hz: 700.0,
            ref_track: false,
            ref_offset_hz: -250.0,
            cal_df_hz: 0.0,
            cal_phase_rad: 0.0,
            cal_snr_db: 0.0,
            ref_locked: false,
            lo_phase: 0.0,
            cw_phase: 0.0,
            cw_lpf_re: 0.0,
            cw_lpf_im: 0.0,
            agc_rms: 0.05,
            sim_t: 0.0,
            sim_rng: 0x1234_5678_9ABC_DEF0,
        }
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

        // 2. Compute 2-element combining weights (w0, w1)
        let (w0, w1) = match self.mode {
            CombineMode::RadioA => (C64::new(1.0, 0.0), C64::new(0.0, 0.0)),
            CombineMode::RadioB => (C64::new(0.0, 0.0), C64::new(1.0, 0.0)),
            CombineMode::Manual => {
                let g = 10.0f64.powf(self.manual_gain_db / 20.0);
                let ph = self.manual_phase_deg.to_radians();
                (C64::new(0.707, 0.0), C64::from_polar(0.707 * g, ph))
            }
            CombineMode::Mrc => {
                // Coherent sum aligning channel 1 to channel 0
                let mut r10 = C64::default();
                for i in 0..n {
                    r10 = r10.add(x0[i].mul(x1[i].conj()));
                }
                let ph = r10.arg();
                (C64::new(0.707, 0.0), C64::from_polar(0.707, ph))
            }
            CombineMode::AutoNull | CombineMode::SteerNull => {
                // 2x2 Hermitian covariance R + diagonal loading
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
                // R^-1 = (1/det) * [[r11, -r01], [-r01*, r00]]
                let (s0, s1) = if self.mode == CombineMode::SteerNull {
                    let lambda = 299_792_458.0 / self.freq_hz.max(100_000.0);
                    let phi = 2.0 * PI * self.spacing_m * self.steer_az_deg.to_radians().sin() / lambda;
                    (C64::new(1.0, 0.0), C64::from_polar(1.0, phi))
                } else {
                    // Auto-Null: minimize total power subject to w0 = 1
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

        let mut y = Vec::with_capacity(n);
        let mut p0_sum = 0.0;
        for i in 0..n {
            p0_sum += x0[i].norm2();
            y.push(x0[i].mul(w0).add(x1[i].mul(w1)));
        }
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
