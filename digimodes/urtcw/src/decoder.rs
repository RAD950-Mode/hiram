//! Lightweight `no_std` CW audio decoder and zero-beat tuning indicator at `24,000 Hz`.
//!
//! Designed to run inside Ferrite's shared `Decoder` union (~160 bytes total RAM,
//! zero heap, zero `libm` dependency). Evaluates 4 integer Goertzel filters every
//! `5 ms` (`120` samples @ `24,000 Hz`):
//! - `center` (`pitch_hz`, default `700 Hz`)
//! - `low` (`pitch_hz - 100 Hz`) and `high` (`pitch_hz + 100 Hz`) for a zero-beat tuning bar
//! - `ref` (`pitch_hz + 250 Hz`) for wideband noise floor estimation

use crate::morse::{decode_pattern, Pattern};

pub const SAMPLE_RATE_HZ: u32 = 24_000;
const BLOCK_SAMPLES: u16 = 120; // 5 ms at 24,000 Hz
const BLOCK_MS: u16 = 5;

/// Live CW receive meter & zero-beat tuning snapshot.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct CwMeter {
    /// True while a CW tone is currently detected at `pitch_hz`.
    pub tone_on: bool,
    /// Estimated received speed in WPM (`8..=45`).
    pub wpm_est: u8,
    /// Relative signal strength above noise (`0..=30` dB-ish).
    pub snr_est: u8,
    /// Zero-beat tuning offset indicator (`-2` = too low, `0` = centered, `+2` = too high).
    pub tune_err: i8,
}

/// Minimal Q14 Goertzel resonator (`coeff = round(2 * cos(2*pi*f/fs) * 16384)`).
#[derive(Copy, Clone, Debug)]
struct Goertzel {
    coeff_q14: i32,
    s1: i64,
    s2: i64,
}

impl Goertzel {
    const fn new(freq_hz: u16) -> Self {
        Self {
            coeff_q14: two_cos_q14(freq_hz as u32, SAMPLE_RATE_HZ),
            s1: 0,
            s2: 0,
        }
    }

    #[inline]
    fn push(&mut self, x: i32) {
        let s0 = (x as i64) + ((self.coeff_q14 as i64 * self.s1) >> 14) - self.s2;
        self.s2 = self.s1;
        self.s1 = s0;
    }

    /// Approximate magnitude (`sqrt(s1^2 + s2^2 - coeff*s1*s2)`) and reset state.
    #[inline]
    fn finish_mag(&mut self) -> u32 {
        // Scale down before squaring so `i64` never overflows even on full-scale square waves.
        let a = self.s1 >> 6;
        let b = self.s2 >> 6;
        let p = a * a + b * b - (((self.coeff_q14 as i64 * a) >> 14) * b);
        self.s1 = 0;
        self.s2 = 0;
        if p <= 0 {
            0
        } else {
            isqrt64(p as u64) as u32
        }
    }
}

/// Pure-integer `round(2 * cos(2 * pi * f / fs) * 16384)` using Taylor series (`cos(x) = 1 - x^2/2 + x^4/24 - x^6/720`).
/// Accurate to `< 1 LSB` across `0..2,500 Hz` at `24,000 Hz` (`x <= 0.65 rad`).
const fn two_cos_q14(freq_hz: u32, fs_hz: u32) -> i32 {
    // x in Q20 radians: x = 2 * pi * f / fs, where 2*pi*2^20 = 6_588_397
    let x: i64 = (freq_hz as i64 * 6_588_397) / fs_hz as i64;
    let x2: i64 = (x * x) >> 20; // Q20
    let x4: i64 = (x2 * x2) >> 20; // Q20
    let x6: i64 = (x4 * x2) >> 20; // Q20
    let cos_q20: i64 = (1 << 20) - (x2 / 2) + (x4 / 24) - (x6 / 720);
    // Multiply by 2 and shift from Q20 -> Q14 (net >> 5 with rounding)
    ((cos_q20 + 16) >> 5) as i32
}

const fn isqrt64(n: u64) -> u64 {
    if n == 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) >> 1;
    while y < x {
        x = y;
        y = (x + n / x) >> 1;
    }
    x
}

/// Zero-allocation CW audio decoder + zero-beat tuning indicator.
pub struct CwDecoder {
    pitch_hz: u16,
    g_center: Goertzel,
    g_low: Goertzel,
    g_high: Goertzel,
    g_ref: Goertzel,
    samp_in_block: u16,
    noise_ema: u32,
    sig_ema: u32,
    tone_on: bool,
    run_ms: u16,
    /// Estimated dit duration in ms (`26..=150` -> `8..=45` WPM).
    dit_ms: u16,
    pat: Pattern,
    word_space_emitted: bool,
    pub meter: CwMeter,
}

impl CwDecoder {
    pub const fn new(pitch_hz: u16) -> Self {
        let p = if pitch_hz < 400 {
            400
        } else if pitch_hz > 1000 {
            1000
        } else {
            pitch_hz
        };
        Self {
            pitch_hz: p,
            g_center: Goertzel::new(p),
            g_low: Goertzel::new(p - 100),
            g_high: Goertzel::new(p + 100),
            g_ref: Goertzel::new(p + 250),
            samp_in_block: 0,
            noise_ema: 0,
            sig_ema: 0,
            tone_on: false,
            run_ms: 0,
            dit_ms: 67, // ~18 WPM initial guess
            pat: Pattern::EMPTY,
            word_space_emitted: true,
            meter: CwMeter {
                tone_on: false,
                wpm_est: 18,
                snr_est: 0,
                tune_err: 0,
            },
        }
    }

    pub fn pitch_hz(&self) -> u16 {
        self.pitch_hz
    }

    /// Feed a block of `24,000 Hz` signed 16-bit audio samples.
    /// Calls `emit(ch)` for each decoded ASCII byte (uppercase A-Z, 0-9, punctuation, or `' '`).
    pub fn feed<F: FnMut(u8)>(&mut self, samples: &[i16], mut emit: F) {
        for &s in samples {
            let x = s as i32;
            self.g_center.push(x);
            self.g_low.push(x);
            self.g_high.push(x);
            self.g_ref.push(x);
            self.samp_in_block += 1;
            if self.samp_in_block >= BLOCK_SAMPLES {
                self.samp_in_block = 0;
                self.finish_block(&mut emit);
            }
        }
    }

    fn finish_block<F: FnMut(u8)>(&mut self, emit: &mut F) {
        let mc = self.g_center.finish_mag();
        let ml = self.g_low.finish_mag();
        let mh = self.g_high.finish_mag();
        let mr = self.g_ref.finish_mag();

        // Track noise floor from adjacent reference bin (+250 Hz)
        self.noise_ema = if self.noise_ema == 0 {
            mr.max(1)
        } else {
            ((self.noise_ema as u64 * 31 + mr as u64) >> 5).max(1) as u32
        };

        // Track peak signal envelope slowly
        if mc > self.sig_ema {
            self.sig_ema = ((self.sig_ema as u64 * 3 + mc as u64) >> 2) as u32;
        } else {
            self.sig_ema = ((self.sig_ema as u64 * 63 + mc as u64) >> 6) as u32;
        }

        // Adaptive threshold with hysteresis
        let floor = self.noise_ema.saturating_mul(3).max(40);
        let dyn_thresh = (self.sig_ema >> 1).max(floor);
        let on_thresh = dyn_thresh;
        let off_thresh = (dyn_thresh * 3) >> 2;

        let next_on = if self.tone_on {
            mc >= off_thresh
        } else {
            mc >= on_thresh
        };

        // Zero-beat tuning offset indicator when any of the 3 bins is above noise floor
        let max3 = mc.max(ml).max(mh);
        let tune_err = if max3 < floor {
            0
        } else if mc >= ml && mc >= mh {
            0
        } else if ml > mh {
            if ml > mc.saturating_mul(2) { -2 } else { -1 }
        } else if mh > mc.saturating_mul(2) {
            2
        } else {
            1
        };

        let ratio = mc / self.noise_ema.max(1);
        let snr_est = (ratio.min(30)) as u8;

        if next_on == self.tone_on {
            self.run_ms = self.run_ms.saturating_add(BLOCK_MS);
            if !self.tone_on {
                // Check for character-end / word-end gap while key is up
                let char_gap = self.dit_ms.saturating_mul(2) + (self.dit_ms >> 2); // 2.25 dits
                let word_gap = self.dit_ms.saturating_mul(5) + (self.dit_ms >> 1); // 5.5 dits
                if !self.pat.is_empty() && self.run_ms >= char_gap {
                    if let Some(ch) = decode_pattern(self.pat) {
                        emit(ch);
                        self.word_space_emitted = false;
                    }
                    self.pat = Pattern::EMPTY;
                }
                if !self.word_space_emitted && self.run_ms >= word_gap {
                    emit(b' ');
                    self.word_space_emitted = true;
                }
            }
        } else {
            // Transition
            if self.tone_on {
                // Key-down ended: classify dit vs dah (ignore glitches < 15 ms)
                let dur = self.run_ms;
                if dur >= 15 {
                    let split = self.dit_ms.saturating_mul(2);
                    let is_dah = dur >= split;
                    // Adapt dit_ms estimate smoothly
                    let obs_dit = if is_dah { dur / 3 } else { dur };
                    let obs_clamped = obs_dit.clamp(26, 150);
                    self.dit_ms = ((self.dit_ms as u32 * 7 + obs_clamped as u32) / 8) as u16;
                    if let Some(p) = self.pat.push(is_dah) {
                        self.pat = p;
                    } else {
                        self.pat = Pattern::EMPTY;
                    }
                }
            }
            self.tone_on = next_on;
            self.run_ms = BLOCK_MS;
        }

        let wpm_est = (1200u16 / self.dit_ms.max(26)).clamp(8, 45) as u8;
        self.meter = CwMeter {
            tone_on: self.tone_on,
            wpm_est,
            snr_est,
            tune_err,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyer::{IambicKeyer, KeyerConfig, PaddleInput};

    fn synth_cw_audio(text: &[u8], wpm: u8, tone_hz: f32, amp: f32, noise: f32) -> ([u8; 64], usize, CwMeter) {
        let mut keyer = IambicKeyer::new(KeyerConfig {
            wpm,
            ..Default::default()
        });
        keyer.send_text(text);

        let mut dec = CwDecoder::new(700);
        let mut out = [0u8; 64];
        let mut out_len = 0usize;
        let mut seed = 0x1357_9bdfu32;
        let mut phase = 0.0f32;
        let dphase = 2.0 * core::f32::consts::PI * tone_hz / SAMPLE_RATE_HZ as f32;
        let mut buf = [0i16; 24]; // 1 ms @ 24 kHz

        // Run until macro finishes + 600 ms trailing silence
        let mut idle_after = 0u16;
        for _ in 0..30_000 {
            let k = keyer.tick(1, PaddleInput::default());
            for s in &mut buf {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = ((seed >> 16) as i16 as f32) * (noise / 32768.0);
                let v = if k.rf_key_down {
                    amp * phase.sin() + n
                } else {
                    n
                };
                phase += dphase;
                if phase > 2.0 * core::f32::consts::PI {
                    phase -= 2.0 * core::f32::consts::PI;
                }
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            dec.feed(&buf, |ch| {
                if out_len < out.len() {
                    out[out_len] = ch;
                    out_len += 1;
                }
            });
            if !keyer.macro_active() && !k.rf_key_down {
                idle_after += 1;
                if idle_after >= 600 {
                    break;
                }
            }
        }
        (out, out_len, dec.meter)
    }

    #[test]
    fn keyer_to_decoder_roundtrip_18_and_25_wpm() {
        for wpm in [18u8, 25u8] {
            let (out, len, meter) = synth_cw_audio(b"CQ DE NQ6N K", wpm, 700.0, 12_000.0, 1_500.0);
            let s = core::str::from_utf8(&out[..len]).unwrap().trim();
            assert_eq!(s, "CQ DE NQ6N K", "decoded mismatch at {wpm} WPM: got {s:?}");
            assert!(
                (meter.wpm_est as i16 - wpm as i16).abs() <= 3,
                "wpm_est={} expected ~{wpm}",
                meter.wpm_est
            );
        }
    }

    #[test]
    fn zero_beat_tuning_indicator_detects_low_center_high() {
        for (freq, expected_sign) in [(600.0f32, -1i8), (700.0f32, 0i8), (800.0f32, 1i8)] {
            let mut dec = CwDecoder::new(700);
            let mut buf = [0i16; 240];
            let mut phase = 0.0f32;
            let dphase = 2.0 * core::f32::consts::PI * freq / SAMPLE_RATE_HZ as f32;
            for _ in 0..20 {
                for s in &mut buf {
                    *s = (12_000.0 * phase.sin()) as i16;
                    phase += dphase;
                }
                dec.feed(&buf, |_| {});
            }
            assert_eq!(
                dec.meter.tune_err.signum(),
                expected_sign,
                "freq={freq} gave tune_err={}",
                dec.meter.tune_err
            );
        }
    }
}
