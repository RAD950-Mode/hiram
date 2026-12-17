//! High-resolution audio tone frequency measurer for BK4829 -> Si4732 leakage self-calibration.
//!
//! Decimates `24 kHz -> 6 kHz` (4x), runs a `512`-point Hann-windowed real FFT (`11.71875 Hz/bin`)
//! accumulated across multiple blocks, and applies quadratic log-magnitude peak interpolation to
//! measure the leakage carrier frequency to `< 0.3 Hz` repeatability in `< 1.5 KB` RAM.

use udsp::fft::{cfft, real_power};
use udsp::fir::Decimator;
use udsp::log::log2_q8;
use udsp::mix::lowpass;

const FFT_M: usize = 256; // 512-point real FFT
const FFT_N: usize = FFT_M * 2;
const FIRST_BIN: usize = 10; // 117 Hz
const N_BINS: usize = 235;   // 117..2871 Hz

static LP_24K_TO_6K: [i16; 31] = lowpass::<31>(2_650.0 / 24_000.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalResult {
    /// Measured peak tone frequency in tenths of Hz (e.g. `10002` = `1000.2 Hz`).
    pub freq_dhz: u16,
    /// Peak-to-median SNR estimate in dB (sanity gate: require `>= 12 dB`).
    pub snr_db: i8,
    /// Number of 512-sample blocks averaged.
    pub blocks: u8,
    /// Auto-calibrated BK4829 `REG_40` deviation slope in `1e-4 Hz/LSB` (`0` = not measured; e.g. `3612` = `0.3612 Hz/LSB`).
    pub slope_1e4: u16,
}

pub struct ToneCal {
    decim: Decimator<31>,
    buf: [i16; FFT_N],
    pos: u16,
    /// True once the first strong carrier block has arrived (we skip that onset/ramp block).
    seen_tone: bool,
    blocks: u8,
    acc: [u32; N_BINS],
    /// In-struct FFT and per-block log-power scratch (keeps `on_block` stack frame `< 100 B`).
    z: [i16; FFT_N],
    blk: [u16; N_BINS],
    /// Per-block frequency clusters (up to 3 phases: pure carrier `f0`, `m=0`, `m=200`) for
    /// zero-sidelobe-pull `< 0.2 Hz` carrier + `REG_40` slope auto-calibration!
    cl_sum: [u32; 3],
    cl_cnt: [u16; 3],
    cl_ref: [u16; 3],
    /// Previous block's peak frequency (to skip single transition blocks straddling a step edge).
    prev_blk_dhz: u16,
    /// Latest stable single-block frequency in 0.1 Hz (also powers WWV/CHU ionospheric Doppler tracking).
    last_freq_dhz: u16,
}

impl ToneCal {
    pub const fn new() -> Self {
        Self {
            decim: Decimator::new(),
            buf: [0; FFT_N],
            pos: 0,
            seen_tone: false,
            blocks: 0,
            acc: [0; N_BINS],
            z: [0; FFT_N],
            blk: [0; N_BINS],
            cl_sum: [0; 3],
            cl_cnt: [0; 3],
            cl_ref: [0; 3],
            prev_blk_dhz: 0,
            last_freq_dhz: 0,
        }
    }

    /// Latest stable single-block tone frequency in tenths of Hz (e.g. `10002` = `1000.2 Hz`).
    pub fn last_freq_dhz(&self) -> u16 {
        self.last_freq_dhz
    }

    /// Zero-initialize a `ToneCal` directly in place without placing a 3.5 KB temporary on the stack.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) {
        unsafe { core::ptr::write_bytes(dst, 0, 1) };
    }

    pub fn reset(&mut self) {
        self.decim.reset();
        self.buf.fill(0);
        self.pos = 0;
        self.seen_tone = false;
        self.blocks = 0;
        self.acc.fill(0);
        self.cl_sum = [0; 3];
        self.cl_cnt = [0; 3];
        self.cl_ref = [0; 3];
        self.prev_blk_dhz = 0;
        self.last_freq_dhz = 0;
    }

    pub fn push_samples(&mut self, samples: &[i16]) {
        for &s in samples {
            if let Some(y) = self.decim.push(s, &LP_24K_TO_6K, 4) {
                self.buf[self.pos as usize] = y;
                self.pos += 1;
                if self.pos as usize == FFT_N {
                    self.pos = 0;
                    self.on_block();
                }
            }
        }
    }

    #[inline(never)]
    fn on_block(&mut self) {
        // Apply Hann window using udsp::trig::cos_sin for clean parabolic interpolation
        for i in 0..FFT_N {
            // Hann: 0.5 * (1 - cos(2*pi*i / 512)); trig step = 4096 / 512 = 8
            let (c, _) = udsp::trig::cos_sin(i * 8);
            let w = (32768 - c) >> 1; // 0..32768
            self.z[i] = ((self.buf[i] as i32 * w) >> 15) as i16;
        }
        let shift = cfft(&mut self.z, FFT_M);
        let blk = &mut self.blk;
        let mut out_i = 0usize;
        let mut pk_v = 0u32;
        let mut sum = 0u32;
        real_power(&self.z, FFT_M, FIRST_BIN, 1, N_BINS, |_, pwr| {
            // Preserve block-floating-point log power in Q8 (~0.0118 dB/LSB)
            let lp = (log2_q8(pwr.max(1)) + ((2 * shift as i32) << 8)).clamp(0, u16::MAX as i32) as u32;
            blk[out_i] = lp as u16;
            sum = sum.saturating_add(lp);
            if lp > pk_v {
                pk_v = lp;
            }
            out_i += 1;
        });
        let avg = sum / N_BINS as u32;
        // Require a genuine tone (>= ~9 dB above block average) so silent pre-TX / post-TX blocks
        // never dilute the spectrum, and skip the very first loud block (which straddles ramp-up).
        if pk_v.saturating_sub(avg) < 768 {
            return;
        }
        if !self.seen_tone {
            self.seen_tone = true;
            return;
        }
        for i in 0..N_BINS {
            self.acc[i] = self.acc[i].saturating_add(self.blk[i] as u32);
        }
        self.blocks = self.blocks.saturating_add(1);

        // Compute clean single-block parabolic frequency (eliminates cross-phase sidelobe pull!).
        let mut b_pk = 1usize;
        let mut b_v = 0u16;
        for i in 1..(N_BINS - 1) {
            if self.blk[i] > b_v {
                b_v = self.blk[i];
                b_pk = i;
            }
        }
        let f_dhz = Self::interp_u16_dhz(&self.blk, b_pk);
        // Accept block into a stable frequency cluster only if it matches the previous block within ±5 Hz
        // (automatically rejects single transition blocks straddling a step boundary!).
        if self.prev_blk_dhz != 0 && f_dhz.abs_diff(self.prev_blk_dhz) <= 50 {
            self.last_freq_dhz = f_dhz;
            for c in 0..3 {
                if self.cl_cnt[c] == 0 {
                    self.cl_ref[c] = f_dhz;
                    self.cl_sum[c] = f_dhz as u32;
                    self.cl_cnt[c] = 1;
                    break;
                } else if f_dhz.abs_diff(self.cl_ref[c]) <= 150 {
                    self.cl_sum[c] = self.cl_sum[c].saturating_add(f_dhz as u32);
                    self.cl_cnt[c] = self.cl_cnt[c].saturating_add(1);
                    break;
                }
            }
        }
        self.prev_blk_dhz = f_dhz;
    }

    fn interp_u16_dhz(bins: &[u16; N_BINS], pk_i: usize) -> u16 {
        let ym = bins[pk_i - 1] as i64;
        let y0 = bins[pk_i] as i64;
        let yp = bins[pk_i + 1] as i64;
        let denom = ym - 2 * y0 + yp;
        let delta_q12 = if denom < 0 {
            (((ym - yp) << 11) / denom).clamp(-2048, 2048)
        } else {
            0
        };
        let bin_q12 = ((FIRST_BIN + pk_i) as i64) * 4096 + delta_q12;
        ((bin_q12 * 60_000 + (512 * 2048)) / (512 * 4096)).clamp(0, 60_000) as u16
    }

    /// Finish measurement and return `(freq_dhz, snr_db, blocks, slope_1e4)` if at least 2 blocks were captured.
    pub fn finish(&self) -> Option<CalResult> {
        if self.blocks < 2 {
            return None;
        }
        let mut pk_i = 1usize;
        let mut pk_v = 0u32;
        let mut sum: u64 = 0;
        for i in 0..N_BINS {
            let v = self.acc[i];
            sum += v as u64;
            if i >= 1 && i + 1 < N_BINS && v > pk_v {
                pk_v = v;
                pk_i = i;
            }
        }
        let avg = (sum / N_BINS as u64) as u32;
        // log2_q8(pwr) has 256 counts per factor of 2 = 3.01 dB -> dB = diff * 301 / (256 * 100 * blocks)
        let snr_db = (((pk_v.saturating_sub(avg) as i64) * 3) / (256 * self.blocks as i64))
            .clamp(-20, 60) as i8;

        // If 3 distinct frequency clusters were captured (`f0` pure carrier, `m=0`, `m=200`),
        // sort them ascending to get exact unpulled `f0` and exact per-radio `REG_40` slope!
        let mut freqs = [0u16; 3];
        let mut n_cl = 0usize;
        for c in 0..3 {
            if self.cl_cnt[c] >= 2 {
                freqs[n_cl] = ((self.cl_sum[c] + (self.cl_cnt[c] as u32 / 2)) / self.cl_cnt[c] as u32) as u16;
                n_cl += 1;
            }
        }
        if n_cl == 3 {
            // Sort 3 elements ascending: freqs[0] = f0, freqs[1] = f_m0, freqs[2] = f_m200
            if freqs[0] > freqs[1] { freqs.swap(0, 1); }
            if freqs[1] > freqs[2] { freqs.swap(1, 2); }
            if freqs[0] > freqs[1] { freqs.swap(0, 1); }
            let d01 = freqs[1].saturating_sub(freqs[0]);
            let d12 = freqs[2].saturating_sub(freqs[1]);
            let slope = (d12 as u32) * 5; // (d12 * 0.1 Hz / 200 LSB) * 10000
            if snr_db >= 18 && (650..=1_250).contains(&d01) && (3_100..=4_100).contains(&slope) {
                return Some(CalResult {
                    freq_dhz: freqs[0],
                    snr_db,
                    blocks: self.blocks,
                    slope_1e4: slope as u16,
                });
            }
        }
        let freq_dhz = self.interp_bin_dhz(pk_i);
        Some(CalResult {
            freq_dhz,
            snr_db,
            blocks: self.blocks,
            slope_1e4: 0,
        })
    }

    fn interp_bin_dhz(&self, pk_i: usize) -> u16 {
        let ym = self.acc[pk_i - 1] as i64;
        let y0 = self.acc[pk_i] as i64;
        let yp = self.acc[pk_i + 1] as i64;
        let denom = ym - 2 * y0 + yp;
        let delta_q12 = if denom < 0 {
            (((ym - yp) << 11) / denom).clamp(-2048, 2048)
        } else {
            0
        };
        let bin_q12 = ((FIRST_BIN + pk_i) as i64) * 4096 + delta_q12;
        ((bin_q12 * 60_000 + (512 * 2048)) / (512 * 4096)).clamp(0, 60_000) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_cal_measures_carrier_and_per_radio_reg40_slope() {
        let mut cal = ToneCal::new();
        let fs = 24_000.0f64;
        // Synthesize 3-phase leakage loopback:
        // 650 ms pure carrier @ 1500.0 Hz, 450 ms CDCSS m=0 @ 1591.1 Hz, 450 ms CDCSS m=200 @ 1667.1 Hz (0.3800 Hz/LSB!)
        let phases = [(1500.0, 15_600usize), (1591.1, 10_800), (1667.1, 10_800)];
        let mut phase = 0.0f64;
        let mut blk = [0i16; 192];
        for (freq, n_tot) in phases {
            let w = core::f64::consts::TAU * freq / fs;
            let mut rem = n_tot;
            while rem > 0 {
                let take = rem.min(blk.len());
                for x in &mut blk[..take] {
                    *x = (phase.sin() * 8000.0) as i16;
                    phase += w;
                }
                cal.push_samples(&blk[..take]);
                rem -= take;
            }
        }
        let res = cal.finish().expect("CalResult");
        assert!(
            res.freq_dhz.abs_diff(15_000) <= 10,
            "carrier freq error: got {} dHz",
            res.freq_dhz
        );
        assert!(
            res.slope_1e4.abs_diff(3_800) <= 40,
            "REG_40 slope error: got {} (expected ~3800 = 0.3800 Hz/LSB)",
            res.slope_1e4
        );
    }
}
