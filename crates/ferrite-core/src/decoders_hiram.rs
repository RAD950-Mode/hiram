//! The decoder slot. The radio runs one decoder at a time, so the active one lives in a single static of this
//! enum and every decoder shares its memory: the slot is as large as the largest. FT8/FT4 (uft48) and WSPR
//! (uwspr), about 12.75 KB each, join when their audio path is in (milestone 6); the budget below already holds
//! them.

use crate::msg::DecoderKind;
use core::mem::ManuallyDrop;
#[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
use uafsk::Demodulator as Afsk;
#[cfg(feature = "hiram-exp")]
use urad950::Receiver as Rad950;
#[cfg(feature = "hiram-exp")]
use urad950::CompactReceiver60 as Rad950_60;
use uft8::{
    Bpsk31Receiver, FmHellReceiver, Ft4Receiver, Ft8Receiver, Jt4Receiver, RttyReceiver,
    ScatterDecoded, ScatterReceiver, ScatterRxMode, ToneCal,
};
use uwspr::WsprReceiver;
use crate::wwv::{WwvReceiver, WwvStatus};
use urtcw::CwMeter;

/// Audio rate the DSP task feeds the decoders.
pub const RATE_HZ: u32 = 24_000;

/// RAM the slot may take: holds FT8/WSPR/Scatter/APRS (and RAD950-60 in `hiram-exp`).
pub const BUDGET: usize = 22 * 1024;

/// Symmetric half-Blackman window for 128-pt CW Skimmer FFT (`Q15: 0..32767`, 130 B in fast flash).
#[cfg_attr(target_os = "none", link_section = ".rodata.cw_win")]
static CW_BLACKMAN_65: [u16; 65] = [
        0,     7,    29,    64,   115,   181,   264,   363,
      479,   615,   770,   945,  1143,  1364,  1609,  1880,
     2177,  2503,  2857,  3242,  3657,  4104,  4583,  5094,
     5639,  6216,  6827,  7469,  8144,  8850,  9585, 10350,
    11141, 11957, 12797, 13658, 14537, 15431, 16338, 17255,
    18178, 19104, 20029, 20949, 21861, 22761, 23644, 24508,
    25347, 26158, 26938, 27682, 28388, 29050, 29667, 30236,
    30752, 31214, 31620, 31966, 32253, 32477, 32638, 32735,
    32767,
];

/// Quarter-wave sine table for 128-pt CW Skimmer FFT (`sin(i * pi / 64) * 32767`, `i = 0..=32`, 66 B in fast flash).
#[cfg_attr(target_os = "none", link_section = ".rodata.cw_sin")]
static CW_SIN_Q15: [i16; 33] = [
        0,  1608,  3212,  4808,  6393,  7962,  9512, 11039,
    12539, 14010, 15446, 16846, 18204, 19519, 20787, 22005,
    23170, 24279, 25329, 26319, 27245, 28105, 28898, 29621,
    30273, 30852, 31356, 31785, 32137, 32412, 32609, 32728,
    32767,
];

/// Fast Q15 `(cos(2π*k/128), sin(2π*k/128))` using the 66 B fast-flash table (`k` modulo 128).
#[inline]
fn cw_cos_sin_128(k: usize) -> (i32, i32) {
    let sin128 = |idx: usize| -> i32 {
        let i = idx & 127;
        match i {
            0..=32 => CW_SIN_Q15[i] as i32,
            33..=64 => CW_SIN_Q15[64 - i] as i32,
            65..=96 => -(CW_SIN_Q15[i - 64] as i32),
            _ => -(CW_SIN_Q15[128 - i] as i32),
        }
    };
    (sin128(k + 32), sin128(k))
}

/// Fast division-free Euclidean magnitude `sqrt(re^2 + im^2)` (±0.24 dB max error, 4 cycles on Cortex-M4).
#[inline]
fn fast_mag(re: i32, im: i32) -> u32 {
    let a = re.unsigned_abs();
    let b = im.unsigned_abs();
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    hi.max(((hi.saturating_mul(7)) >> 3).saturating_add(lo >> 1))
}

/// Fine FFT skimmer channel count (`k = 6..=57` of 128-pt @ 6 kHz -> `281..2,672 Hz`, `46.875 Hz/bin`).
const SKIM_FIRST_BIN: usize = 6;
const SKIM_BINS: usize = 52;
/// Minimum FFT magnitude floor (~`-65 dBFS`, silences dead stopband / ADC LSB while copying S1 CW).
const SKIM_MIN_FLOOR: u32 = 450;

const FLAG_TONE_ON: u8 = 1 << 0;
const FLAG_SPACE_SENT: u8 = 1 << 1;
const FLAG_CONFIRMED: u8 = 1 << 2;
const FLAG_INIT: u8 = 1 << 3;

/// Per-bin CW skimmer state (`40 B × 56 = 2,240 B` inside `Decoder` union, 0 B extra global RAM).
/// Each 46.875 Hz channel independently tracks its own noise floor, key-down envelope, bimodal
/// `(dit, dah)` speed (`8..48 WPM`), and anti-ping-pong peak ownership.
#[derive(Copy, Clone)]
struct SkimBin {
    noise_ema: u32,
    sig_ema: u32,
    dit_q4: u16,     // dit length in 1/16 hops (5.333 ms/hop); 0 = cold-start unlocked
    dah_q4: u16,     // dah length in 1/16 hops
    run_hops: u16,   // hops in current tone_on / tone_off state
    active_age: u16, // hops since last confirmed key-down (< 375 = owns channel)
    cur_durs: [u8; 7],
    cur_gaps: [u8; 7],
    cur_n: u8,
    hist: [u8; 8],
    hist_idx: u8,
    hist_n: u8,
    debounce: u8,
    /// Up to 2 held unconfirmed chars before >=3 total elements prove a real CW track (high bit `0x80|dur` = deferred 1-elem).
    pending: [u8; 2],
    pending_n: u8,
    confirm_elems: u8,
    flags: u8,
}

impl SkimBin {
    #[inline]
    fn tone_on(&self) -> bool {
        self.flags & FLAG_TONE_ON != 0
    }

    #[inline]
    fn owned(&self) -> bool {
        self.tone_on() || self.active_age < 375
    }

    #[inline]
    fn push_hist(&mut self, dur: u8) {
        self.hist[self.hist_idx as usize] = dur;
        self.hist_idx = (self.hist_idx + 1) & 7;
        if self.hist_n < 8 {
            self.hist_n += 1;
        }
    }

    #[inline]
    fn char_gap_hops(&self) -> u16 {
        if self.dit_q4 != 0 {
            // ~2.125 * dit (catches hand-keyed & fast CW cleanly without splitting intra-char 1-dit gaps)
            ((self.dit_q4 as u32 * 34) >> 8).clamp(4, 70) as u16
        } else if self.cur_n >= 2 {
            // Use shortest intra-char gap observed so far as dit proxy while cold-starting
            let mut mg = u8::MAX;
            for &g in &self.cur_gaps[1..self.cur_n as usize] {
                if g > 0 && g < mg {
                    mg = g;
                }
            }
            if mg < u8::MAX {
                ((mg as u16).clamp(4, 28) * 9) >> 2
            } else {
                20
            }
        } else if self.cur_n == 1 {
            // Wait long enough to catch a 1-dit intra-char gap; if a 3-dit gap happens after a cold-start
            // dah (e.g. "TEST"), flush_char splits segments cleanly using cur_gaps once speed locks!
            let d0 = self.cur_durs[0] as u16;
            (d0 + (d0 >> 2)).clamp(8, 36)
        } else {
            16
        }
    }

    #[inline]
    fn word_gap_hops(&self) -> u16 {
        if self.dit_q4 != 0 {
            // ~5.0 * dit
            ((self.dit_q4 as u32 * 80) >> 8).clamp(12, 160) as u16
        } else {
            45
        }
    }

    fn emit_segment(
        &mut self,
        bin_k: u8,
        seg: &[u8],
        split_q4: &mut u16,
        on_skim: &mut impl FnMut(u8, u8),
    ) {
        let n = seg.len();
        if n == 0 {
            return;
        }
        // Resolve any deferred cold-start 1-element characters now that speed may have locked
        for p in &mut self.pending[..self.pending_n as usize] {
            if *p & 0x80 != 0 {
                let p_dur = (*p & 0x7F) as u16;
                *p = if (p_dur << 4) >= *split_q4 { b'T' } else { b'E' };
            }
        }

        let mut pat = urtcw::Pattern::EMPTY;
        for &dur in seg {
            let is_dah = ((dur as u16) << 4) >= *split_q4;
            if self.dit_q4 != 0 {
                let d_q4 = (dur as u32) << 4;
                if is_dah {
                    self.dah_q4 = (((self.dah_q4 as u32 * 7 + d_q4) >> 3).clamp(144, 1600)) as u16;
                    self.dit_q4 = (((self.dit_q4 as u32 * 15 + (self.dah_q4 as u32 / 3)) >> 4).clamp(48, 512)) as u16;
                } else {
                    self.dit_q4 = (((self.dit_q4 as u32 * 7 + d_q4) >> 3).clamp(48, 512)) as u16;
                    self.dah_q4 = (((self.dah_q4 as u32 * 15 + self.dit_q4 as u32 * 3) >> 4).clamp(144, 1600)) as u16;
                }
                *split_q4 = (self.dit_q4 + self.dah_q4) >> 1;
            }
            if let Some(next_p) = pat.push(is_dah) {
                pat = next_p;
            } else {
                return;
            }
        }

        if let Some(ch) = urtcw::decode_pattern(pat) {
            if self.flags & FLAG_CONFIRMED != 0 {
                on_skim(bin_k, ch);
                self.flags &= !FLAG_SPACE_SENT;
            } else {
                self.confirm_elems = self.confirm_elems.saturating_add(n as u8);
                // Require >= 3 total Morse elements (e.g. a single C/Q/D/K/5, or T+E+S, or T+U)
                // to confirm a real CW station and reject stray HF band-noise "ET"/"EE" blips!
                if self.confirm_elems >= 3 {
                    for j in 0..self.pending_n as usize {
                        let pc = self.pending[j];
                        if pc != 0 && pc & 0x80 == 0 {
                            on_skim(bin_k, pc);
                        }
                    }
                    self.pending_n = 0;
                    self.flags |= FLAG_CONFIRMED;
                    on_skim(bin_k, ch);
                    self.flags &= !FLAG_SPACE_SENT;
                } else if (self.pending_n as usize) < self.pending.len() {
                    self.pending[self.pending_n as usize] = ch;
                    self.pending_n += 1;
                } else {
                    // Sliding 2-char hold for repeated 1-elem blips
                    self.pending[0] = self.pending[1];
                    self.pending[1] = ch;
                }
            }
        }
    }

    fn flush_char(&mut self, bin_k: u8, on_skim: &mut impl FnMut(u8, u8)) {
        let n = self.cur_n as usize;
        if n == 0 {
            return;
        }
        let durs = self.cur_durs;
        let gaps = self.cur_gaps;
        self.cur_n = 0;

        let mut min_gap = u8::MAX;
        for &g in &gaps[1..n] {
            if g > 0 && g < min_gap {
                min_gap = g;
            }
        }

        let mut h_min = u8::MAX;
        let mut h_max = 0u8;
        for &h in &self.hist[..self.hist_n as usize] {
            if h < h_min {
                h_min = h;
            }
            if h > h_max {
                h_max = h;
            }
        }
        let bimodal = self.hist_n >= 2
            && (h_max as u16) * 10 >= (h_min as u16) * 21
            && (h_max as u16) <= (h_min as u16) * 5;

        let mut resynced = false;
        let mut split_q4: u16;
        if self.dit_q4 == 0 {
            if bimodal {
                self.dit_q4 = (h_min as u16).clamp(3, 32) << 4;
                self.dah_q4 = (h_max as u16).clamp(9, 100) << 4;
                split_q4 = (self.dit_q4 + self.dah_q4) >> 1;
                resynced = true;
            } else if n >= 2 && min_gap >= 3 && min_gap <= 32 {
                let sum: u16 = durs[..n].iter().map(|&x| x as u16).sum();
                let avg = sum / (n as u16);
                if avg * 10 >= (min_gap as u16) * 19 {
                    self.dit_q4 = (avg / 3).max(min_gap as u16).clamp(3, 32) << 4;
                    self.dah_q4 = avg.clamp(9, 100) << 4;
                } else {
                    self.dit_q4 = avg.clamp(3, 32) << 4;
                    self.dah_q4 = self.dit_q4.saturating_mul(3).min(1600);
                }
                split_q4 = (self.dit_q4 + self.dah_q4) >> 1;
                resynced = true;
            } else if n == 1 && self.flags & FLAG_CONFIRMED == 0 && (self.pending_n as usize) < self.pending.len() {
                // Defer ambiguous single-element cold-start ('T' vs 'E') until next char locks speed
                self.pending[self.pending_n as usize] = 0x80 | durs[0].min(127);
                self.pending_n += 1;
                self.confirm_elems = self.confirm_elems.saturating_add(1);
                return;
            } else {
                let d0 = durs[0] as u16;
                split_q4 = if d0 >= 22 { (d0.saturating_sub(1)) << 4 } else { (d0 * 2) << 4 };
            }
        } else {
            // Check recent elements (up to last 6) for instant WPM jump (e.g. 14 WPM -> 34 WPM QSO reply)
            let mut r_min = u8::MAX;
            let mut r_max = 0u8;
            let recent_n = (self.hist_n as usize).min(6);
            for k in 0..recent_n {
                let idx = (self.hist_idx as usize + 8 - 1 - k) & 7;
                let h = self.hist[idx];
                if h < r_min { r_min = h; }
                if h > r_max { r_max = h; }
            }
            let r_bimodal = recent_n >= 3
                && (r_max as u16) * 10 >= (r_min as u16) * 21
                && (r_max as u16) <= (r_min as u16) * 5;
            if r_bimodal {
                let hist_split = (r_min as u16 + r_max as u16) << 3;
                let cur_split = (self.dit_q4 + self.dah_q4) >> 1;
                if hist_split.abs_diff(cur_split) * 10 > cur_split * 3 {
                    self.dit_q4 = (r_min as u16).clamp(3, 32) << 4;
                    self.dah_q4 = (r_max as u16).clamp(9, 100) << 4;
                    resynced = true;
                }
            } else if bimodal {
                let hist_split = (h_min as u16 + h_max as u16) << 3;
                let cur_split = (self.dit_q4 + self.dah_q4) >> 1;
                if hist_split.abs_diff(cur_split) * 10 > cur_split * 3 {
                    self.dit_q4 = (h_min as u16).clamp(3, 32) << 4;
                    self.dah_q4 = (h_max as u16).clamp(9, 100) << 4;
                    resynced = true;
                }
            }
            split_q4 = (self.dit_q4 + self.dah_q4) >> 1;
        }

        // Split any merged inter-char gaps when speed just locked/resynced OR buffer filled up
        if (resynced || n >= 6) && self.dit_q4 != 0 && n >= 2 {
            let gap_thr = self.char_gap_hops();
            let mut seg_start = 0usize;
            for j in 1..n {
                if (gaps[j] as u16) >= gap_thr {
                    self.emit_segment(bin_k, &durs[seg_start..j], &mut split_q4, on_skim);
                    seg_start = j;
                }
            }
            self.emit_segment(bin_k, &durs[seg_start..n], &mut split_q4, on_skim);
        } else {
            self.emit_segment(bin_k, &durs[..n], &mut split_q4, on_skim);
        }
    }
}

/// 128-pt Blackman-windowed overlap-add FFT CW audio spectrum (`0..3,000 Hz`, `46.875 Hz/bin`, `5.33 ms` hop)
/// + 52-channel OS-CFAR parallel CW Skimmer (`281..2,672 Hz`) + unified tuned CW decoder & sub-bin parabolic
/// zero-beat estimator (`±3 Hz`) + 24-bin LCD panafall feed.
/// All FFT scratch lives inside this struct (in the shared `Decoder` union -> 0 B extra RAM, 0 B extra stack).
struct CwSpectrum {
    dec_acc: i32,
    dec_cnt: u8,
    ring_wr: u8,
    hop_cnt: u8,
    wf_hops: u8,
    warmup: u8,
    pitch_hz: u16,
    tune_hold_hops: u16,
    tune_err_q4: i32,
    meter: urtcw::CwMeter,
    ring: [i16; 128],
    fft_re: [i32; 128],
    fft_im: [i32; 128],
    mags: [u32; 64],
    peak: [u32; 24],
    floor_ema: u32,
    pending: Option<[u8; 12]>,
    skim: [SkimBin; SKIM_BINS],
}

impl CwSpectrum {
    /// Initialize in-place without placing a ~4 KB temporary on the Cortex-M4 stack.
    unsafe fn init_in_place(dst: *mut Self) {
        unsafe {
            core::ptr::write_bytes(dst, 0, 1);
            let s = &mut *dst;
            s.pitch_hz = 700;
            s.meter = urtcw::CwMeter {
                tone_on: false,
                wpm_est: 18,
                snr_est: 0,
                tune_err: 0,
            };
            s.floor_ema = SKIM_MIN_FLOOR >> 1;
            for b in &mut s.skim {
                b.noise_ema = SKIM_MIN_FLOOR >> 2;
                b.active_age = 1000;
                b.flags = FLAG_SPACE_SENT;
            }
        }
    }

    #[inline]
    fn set_pitch(&mut self, pitch_hz: u16) {
        let p = pitch_hz.clamp(400, 900);
        if p != self.pitch_hz {
            self.pitch_hz = p;
            self.tune_err_q4 = 0;
            self.tune_hold_hops = 0;
            self.meter.tune_err = 0;
        }
    }

    #[inline]
    fn target_bin(&self) -> u8 {
        (((self.pitch_hz as u32) * 8 + 187) / 375)
            .clamp(SKIM_FIRST_BIN as u32, (SKIM_FIRST_BIN + SKIM_BINS - 1) as u32) as u8
    }

    #[inline]
    fn tune_err_hz(&self) -> i16 {
        let q = self.tune_err_q4;
        let rounded = if q >= 0 { (q + 8) >> 4 } else { -((-q + 8) >> 4) };
        rounded.clamp(-300, 300) as i16
    }

    fn push_24k(&mut self, samples: &[i16], mut on_skim: impl FnMut(u8, u8)) {
        for &s in samples {
            self.dec_acc += s as i32;
            self.dec_cnt += 1;
            if self.dec_cnt == 4 {
                // Full-resolution 4x boxcar decimation (24 kHz -> 6 kHz), preserving weak S1 LSBs
                let x = (self.dec_acc >> 2).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                self.dec_acc = 0;
                self.dec_cnt = 0;
                self.ring[self.ring_wr as usize] = x;
                self.ring_wr = (self.ring_wr + 1) & 127;
                self.hop_cnt += 1;
                if self.hop_cnt == 32 {
                    self.hop_cnt = 0;
                    self.finish_hop(&mut on_skim);
                }
            }
        }
    }

    #[inline(never)]
    fn run_fft_128(&mut self) {
        let start = self.ring_wr as usize;
        // Block-floating-point prescale: target max |x| <= 8191 (13-bit signed) so even with worst-case
        // 1.207^6 = 3.1x complex butterfly growth, |wr*vr - wi*vi| <= 1.18e9 << i32::MAX (zero overflow ever!).
        let mut max_abs = 1u32;
        for n in 0..128usize {
            let a = (self.ring[(start + n) & 127] as i32).unsigned_abs();
            if a > max_abs {
                max_abs = a;
            }
        }
        // shift_up in [-2..=5]: positive shifts left, negative shifts right
        let lz = max_abs.leading_zeros() as i32;
        let shift_up = (lz - 19).clamp(-2, 5);

        // Load Blackman-windowed samples in bit-reversed order (-58 dB sidelobes, fast-flash 130 B table).
        for n in 0..128usize {
            let raw = self.ring[(start + n) & 127] as i32;
            let x = if shift_up >= 0 { raw << shift_up } else { raw >> (-shift_up) };
            let w = CW_BLACKMAN_65[if n <= 64 { n } else { 128 - n }] as i32;
            let rev = ((n as u8).reverse_bits() >> 1) as usize;
            self.fft_re[rev] = (x * w) >> 15;
            self.fft_im[rev] = 0;
        }

        // In-place 32-bit radix-2 DIT FFT (7 stages, >> 1 per stage -> provably overflow-free in i32!)
        let mut half = 1usize;
        let mut step_k = 64usize; // 128 / (2 * half)
        while half < 128 {
            let len = half << 1;
            for j in 0..half {
                let (wr, wi_pos) = cw_cos_sin_128(j * step_k);
                let wi = -wi_pos;
                let mut u_idx = j;
                while u_idx < 128 {
                    let v_idx = u_idx + half;
                    let vr = self.fft_re[v_idx];
                    let vi = self.fft_im[v_idx];
                    let tr = (wr * vr - wi * vi) >> 15;
                    let ti = (wr * vi + wi * vr) >> 15;
                    let ur = self.fft_re[u_idx];
                    let ui = self.fft_im[u_idx];
                    self.fft_re[u_idx] = (ur + tr) >> 1;
                    self.fft_im[u_idx] = (ui + ti) >> 1;
                    self.fft_re[v_idx] = (ur - tr) >> 1;
                    self.fft_im[v_idx] = (ui - ti) >> 1;
                    u_idx += len;
                }
            }
            half = len;
            step_k >>= 1;
        }

        let post_shift = (7 - shift_up) as u32;
        for k in 0..64usize {
            let mag = fast_mag(self.fft_re[k], self.fft_im[k]) << post_shift;
            self.mags[k] = mag;
            // Exact rational map: 46.875 Hz / 125 Hz = 3 / 8 -> 24 panafall bins
            let b24 = ((k * 3) >> 3).min(23);
            if mag > self.peak[b24] {
                self.peak[b24] = mag;
            }
        }
    }

    #[inline(never)]
    fn finish_hop(&mut self, on_skim: &mut impl FnMut(u8, u8)) {
        // Skip only the first 2 hops (10.7 ms) so the Blackman window center has real audio before init
        if self.warmup < 2 {
            self.warmup += 1;
            return;
        }
        self.run_fft_128();

        // Compute instantaneous passband noise reference (median of 16 evenly spaced bins across 300..2700 Hz).
        // Unlike mean, median is 100% immune to CW signals & harmonics, while tracking SI4732 FAST AGC pumping
        // and broadband QRN lightning crashes with 0 ms lag!
        let mut samp = [0u32; 16];
        for j in 0..16usize {
            samp[j] = self.mags[SKIM_FIRST_BIN + j * 3];
        }
        // Partial selection sort for index 7..=8 (median of 16)
        for a in 0..9usize {
            let mut min_j = a;
            for b in (a + 1)..16 {
                if samp[b] < samp[min_j] {
                    min_j = b;
                }
            }
            samp.swap(a, min_j);
        }
        let spec_med = samp[7];
        // Note: on a narrow 500 Hz SI4732 filter, >= 9 of 16 bins are in the stopband (~0), so spec_med is ~0;
        // in that case the per-bin noise_ema + local in-band neighbor guard handles passband noise cleanly.

        // Snapshot ownership before updating so neighbor yield checks are order-independent
        let mut owned = [false; 64];
        let mut qrn_surge = 0u32;
        for i in 0..SKIM_BINS {
            let k = SKIM_FIRST_BIN + i;
            let b = &self.skim[i];
            owned[k] = b.owned();
            if b.flags & FLAG_INIT != 0 && !b.tone_on() && self.mags[k] >= b.noise_ema.saturating_mul(4).max(SKIM_MIN_FLOOR) {
                qrn_surge += 1;
            }
        }
        // Broadband lightning/QRN surge gate: only fires when >= 18 unkeyed bins surge >= 4x noise simultaneously.
        // Uses 2.0x spectral median (blocks flat lightning crashes while STILL copying clipped S9+30 CW peaks!).
        let broadband_surge = qrn_surge >= 18;
        let med_gate = if broadband_surge {
            spec_med.saturating_mul(2)
        } else {
            0
        };

        for i in 0..SKIM_BINS {
            let k = SKIM_FIRST_BIN + i;
            // Local out-of-lobe CFAR guard: min of {k-5..k-3, k+3..k+5}
            let m = self.mags[k];
            let m_l = self.mags[k - 1];
            let m_r = self.mags[k + 1];
            let os_cfar = self.mags[k - 5]
                .min(self.mags[k - 4])
                .min(self.mags[k - 3])
                .min(self.mags[k + 3])
                .min(self.mags[k + 4])
                .min(self.mags[k + 5]);

            let b = &mut self.skim[i];
            if b.flags & FLAG_INIT == 0 {
                b.noise_ema = m.min(os_cfar.saturating_mul(6).max(SKIM_MIN_FLOOR)).max(os_cfar).max(spec_med).max(64);
                b.flags |= FLAG_INIT;
            }

            let is_on = b.tone_on();
            if !is_on {
                // ALWAYS update clamped per-bin noise tracker (~170 ms tau -> true Rayleigh mean ~1.25*sigma).
                let cap = b.noise_ema.saturating_mul(3).max(SKIM_MIN_FLOOR);
                let obs = m.min(cap);
                b.noise_ema = ((b.noise_ema.saturating_mul(31).saturating_add(obs)) >> 5).max(64);
                // Hold sig_ema across short inter-char/word gaps (300 ms), then gently relax for QSB
                if b.run_hops > 56 && b.sig_ema > 0 {
                    b.sig_ema = b.sig_ema.saturating_sub((b.sig_ema >> 6).max(1));
                }
            }

            // Onset gate: 4.0x per-bin noise (~5.0*sigma) + 2.0x broadband lightning surge median + 2.5x local CFAR + floor.
            let noise_on = b
                .noise_ema
                .saturating_mul(4)
                .max(med_gate)
                .max((os_cfar.saturating_mul(5)) >> 1)
                .max(SKIM_MIN_FLOOR);
            let noise_off = ((b.noise_ema.saturating_mul(5)) >> 1).max((SKIM_MIN_FLOOR * 3) >> 2);
            // Adaptive threshold: -10 dB on / -12 dB off below key-down peak (survives rapid QSB + rejects adjacent clicks)
            let on_thr = ((b.sig_ema.saturating_mul(5)) >> 4).max(noise_on);
            let off_thr = (b.sig_ema >> 2).max(noise_off);

            if !is_on {
                let peak_ok = if owned[k] {
                    // Owned track: stay locked on half-bin signals without ping-ponging to k±1
                    m >= ((m_l * 3) >> 2) && m >= ((m_r * 3) >> 2)
                } else {
                    // Unowned: strict local peak + yield to any already-owned neighbor unless +6 dB stronger
                    let strict = m >= m_l && m > m_r;
                    let yield_l = owned[k - 1] && m <= m_l.saturating_mul(2);
                    let yield_r = owned[k + 1] && m <= m_r.saturating_mul(2);
                    strict && !yield_l && !yield_r
                };
                let raw_on = peak_ok && m >= on_thr;

                if raw_on {
                    b.debounce = b.debounce.saturating_add(1);
                    if b.debounce >= 2 {
                        // Confirmed key-down onset (10.7 ms glitch rejection); record preceding off-gap
                        if (b.cur_n as usize) < b.cur_gaps.len() {
                            b.cur_gaps[b.cur_n as usize] = if b.cur_n == 0 { 0 } else { b.run_hops.min(255) as u8 };
                        }
                        b.flags |= FLAG_TONE_ON;
                        b.run_hops = 2;
                        b.debounce = 0;
                        b.active_age = 0;
                        if m > b.sig_ema {
                            b.sig_ema = m;
                        }
                    }
                } else {
                    let adv = 1u16 + b.debounce as u16;
                    b.debounce = 0;
                    b.run_hops = b.run_hops.saturating_add(adv);
                    b.active_age = b.active_age.saturating_add(adv);

                    if b.cur_n > 0 && b.run_hops >= b.char_gap_hops() {
                        b.flush_char(k as u8, on_skim);
                    }
                    if b.flags & FLAG_SPACE_SENT == 0
                        && b.flags & FLAG_CONFIRMED != 0
                        && b.run_hops >= b.word_gap_hops()
                    {
                        on_skim(k as u8, b' ');
                        b.flags |= FLAG_SPACE_SENT;
                    }
                    // Expire unconfirmed hold after ~1.0 s so isolated noise blips never accumulate
                    if b.pending_n != 0 && b.run_hops > 190 {
                        b.pending_n = 0;
                        b.confirm_elems = 0;
                    }
                    // Reset speed & confirmation after ~4.0 s quiet for next station on this frequency
                    if b.run_hops > 750 && (b.dit_q4 != 0 || b.flags & FLAG_CONFIRMED != 0) {
                        b.dit_q4 = 0;
                        b.dah_q4 = 0;
                        b.hist_n = 0;
                        b.hist_idx = 0;
                        b.sig_ema = 0;
                        b.pending_n = 0;
                        b.confirm_elems = 0;
                        b.flags &= !FLAG_CONFIRMED;
                    }
                }
            } else {
                b.active_age = 0;
                let raw_off = m < off_thr;
                if raw_off {
                    b.debounce = b.debounce.saturating_add(1);
                    if b.debounce >= 2 {
                        let on_hops = b.run_hops;
                        b.flags &= !FLAG_TONE_ON;
                        b.run_hops = 2;
                        b.debounce = 0;
                        if on_hops >= 3 && on_hops <= 120 {
                            b.push_hist(on_hops as u8);
                            if (b.cur_n as usize) < b.cur_durs.len() {
                                b.cur_durs[b.cur_n as usize] = on_hops as u8;
                                b.cur_n += 1;
                            }
                            if (b.cur_n as usize) == b.cur_durs.len() {
                                // Buffer full (e.g. slow->fast WPM jump before old char_gap expired): resync & split!
                                b.flush_char(k as u8, on_skim);
                            }
                        } else if on_hops > 120 {
                            // Continuous tuning carrier / birdie: drop partial pattern
                            b.cur_n = 0;
                        }
                    }
                } else {
                    let adv = 1u16 + b.debounce as u16;
                    b.debounce = 0;
                    b.run_hops = b.run_hops.saturating_add(adv);
                    // Update key-down envelope plateau (tracks QSB smoothly without decaying on key-up)
                    if b.run_hops >= 2 {
                        if m > b.sig_ema {
                            b.sig_ema = (b.sig_ema.saturating_mul(3).saturating_add(m)) >> 2;
                        } else {
                            b.sig_ema = (b.sig_ema.saturating_mul(7).saturating_add(m)) >> 3;
                        }
                    }
                    if b.run_hops > 150 {
                        b.cur_n = 0;
                    }
                }
            }
        }

        // 3-bin parabolic (Jacobsen) sub-bin frequency estimator & unified CwMeter around live `pitch_hz`
        // Search ±6 bins (±281 Hz) around `target_bin` for SPOT zero-beat capture, and derive tuned meter
        // from bins within ±2 bins (±94 Hz) of `pitch_hz`.
        let tb = self.target_bin() as usize;
        let lo_k = tb.saturating_sub(6).max(SKIM_FIRST_BIN + 1);
        let hi_k = (tb + 6).min(SKIM_FIRST_BIN + SKIM_BINS - 2);
        let mut best_k = 0usize;
        let mut best_m = 0u32;
        for k in lo_k..=hi_k {
            let m = self.mags[k];
            if m > best_m && m >= self.mags[k - 1] && m >= self.mags[k + 1] {
                // Share the skimmer's debounced onset and skip a possible falling edge.
                // An isolated noise peak must never replace or refresh the held SPOT.
                let bin = &self.skim[k - SKIM_FIRST_BIN];
                if bin.tone_on() && bin.debounce == 0 {
                    best_m = m;
                    best_k = k;
                }
            }
        }
        if best_k != 0 {
            let mut ml = self.mags[best_k - 1];
            let mut mc = self.mags[best_k];
            let mut mr = self.mags[best_k + 1];
            // Scale to <= 16383 so numerator & denominator stay strictly 32-bit signed (zero 64-bit div)
            let sh = (32u32.saturating_sub(mc.leading_zeros())).saturating_sub(14);
            if sh > 0 {
                ml >>= sh;
                mc >>= sh;
                mr >>= sh;
            }
            let num = (ml as i32 - mr as i32) << 8;
            let den = (ml as i32 - 2 * mc as i32 + mr as i32) << 1;
            let delta_q8 = if den < -1 { (num / den).clamp(-128, 128) } else { 0 };
            // 46.875 Hz / 256 = 375 / 2048 Hz per Q8 bin unit
            let est_hz = (((best_k as i32 * 256 + delta_q8) * 375) + 1024) >> 11;
            let err_hz = (est_hz - self.pitch_hz as i32).clamp(-300, 300);
            let err_q4 = err_hz << 4;
            if self.tune_hold_hops == 0 || (err_q4 - self.tune_err_q4).abs() > 480 {
                self.tune_err_q4 = err_q4;
            } else {
                self.tune_err_q4 = (self.tune_err_q4 * 3 + err_q4) >> 2;
            }
            self.tune_hold_hops = 470; // hold ~2.5 s across inter-word spaces for SPOT
        } else if self.tune_hold_hops > 0 {
            self.tune_hold_hops -= 1;
            if self.tune_hold_hops == 0 {
                self.tune_err_q4 = 0;
            }
        }

        // Update live CwMeter from bins within ±2 (±94 Hz) of live `pitch_hz`
        let m_lo = tb.saturating_sub(2).max(SKIM_FIRST_BIN);
        let m_hi = (tb + 2).min(SKIM_FIRST_BIN + SKIM_BINS - 1);
        let mut tuned_on = false;
        let mut best_snr = 0u32;
        let mut best_dit = 0u16;
        let mut best_wpm_age = u16::MAX;
        for k in m_lo..=m_hi {
            let b = &self.skim[k - SKIM_FIRST_BIN];
            if b.tone_on() {
                tuned_on = true;
            }
            let r = self.mags[k] / b.noise_ema.max(64);
            if r > best_snr {
                best_snr = r;
            }
            if b.dit_q4 >= 48 && b.active_age < best_wpm_age {
                best_wpm_age = b.active_age;
                best_dit = b.dit_q4;
            }
        }
        self.meter.tone_on = tuned_on;
        if best_dit >= 48 {
            // 1 dit = 1.2 s / WPM = 225 hops / WPM -> dit_q4 = 3600 / WPM
            self.meter.wpm_est = ((3600u32 + (best_dit as u32 >> 1)) / best_dit as u32).clamp(5, 48) as u8;
        }
        // Map linear magnitude SNR ratio to approximate dB (0..=30) without floats or log tables
        let snr_db = if best_snr <= 1 {
            0
        } else {
            let msb = 31 - best_snr.leading_zeros();
            let frac = if msb >= 2 { (best_snr >> (msb - 2)) & 3 } else { 0 };
            ((msb * 6) + ((frac * 3) >> 1)).min(30) as u8
        };
        self.meter.snr_est = snr_db;
        self.meter.tune_err = self.tune_err_hz().clamp(-127, 127) as i8;

        // Emit one 24-bin panafall row every 18 hops (~96 ms, identical LCD scroll rate)
        self.wf_hops += 1;
        if self.wf_hops >= 18 {
            self.wf_hops = 0;
            // Estimate noise floor from 25th-percentile bin (6th smallest of 24).
            let mut sorted = self.peak;
            for i in 0..6 {
                let mut min_j = i;
                for j in (i + 1)..24 {
                    if sorted[j] < sorted[min_j] {
                        min_j = j;
                    }
                }
                sorted.swap(i, min_j);
            }
            let obs_floor = sorted[5].max(SKIM_MIN_FLOOR >> 2);
            self.floor_ema = ((self.floor_ema.saturating_mul(7).saturating_add(obs_floor)) >> 3).max(SKIM_MIN_FLOOR >> 2);

            let mut packed = [0u8; 12];
            for i in 0..24 {
                // Map peak/floor ratio to 4-bit level (0..=15, ~2 dB per step above noise floor).
                let r = (self.peak[i].saturating_mul(8) / self.floor_ema.max(1)).max(1);
                let msb = 31 - r.leading_zeros();
                let frac = if msb >= 2 { (r >> (msb - 2)) & 3 } else { 0 };
                let q = (msb * 4 + frac).saturating_sub(11);
                let lvl = q.min(15) as u8;
                if i & 1 == 0 {
                    packed[i >> 1] = lvl << 4;
                } else {
                    packed[i >> 1] |= lvl;
                }
                self.peak[i] = 0;
            }
            self.pending = Some(packed);
        }
    }

    fn take(&mut self) -> Option<[u8; 12]> {
        self.pending.take()
    }
}

struct CwSlot {
    spec: CwSpectrum,
}

union DecoderInner {
    off: (),
    #[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
    afsk: ManuallyDrop<Afsk>,
    #[cfg(feature = "hiram-exp")]
    rad950: ManuallyDrop<Rad950>,
    #[cfg(feature = "hiram-exp")]
    rad950_60: ManuallyDrop<Rad950_60>,
    ft8: ManuallyDrop<Ft8Receiver>,
    wspr: ManuallyDrop<WsprReceiver>,
    tone_cal: ManuallyDrop<ToneCal>,
    wwv: ManuallyDrop<WwvReceiver>,
    cw: ManuallyDrop<CwSlot>,
    #[cfg(not(target_os = "none"))]
    acars: ManuallyDrop<crate::acarsrx::Demod>,
    phased: ManuallyDrop<crate::phased::PhasedDdc>,
    scatter: ManuallyDrop<ScatterReceiver>,
    ft4: ManuallyDrop<Ft4Receiver>,
    rtty: ManuallyDrop<RttyReceiver>,
    bpsk31: ManuallyDrop<Bpsk31Receiver>,
    fmhell: ManuallyDrop<FmHellReceiver>,
    jt4: ManuallyDrop<Jt4Receiver>,
}

/// Shared decoder slot: holds one active decoder at a time inside a single union,
/// initialized in-place by [`Decoder::switch`] so `dsp::task` never allocates a giant temporary on the stack.
pub struct Decoder {
    kind: DecoderKind,
    inner: DecoderInner,
}

/// A screen that takes the slot while it's open, the other decoders waiting (SSTV-1, ACARS-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    None,
    Sstv,
    Acars,
    Phased,
}

/// What a decoder found, handed to the event bus.
pub enum Found<'a> {
    Frame(&'a [u8]),
    /// An FX.25 block, collected but not corrected (APRS-44): too slow for the DSP task, so the APRS task
    /// corrects it ([`uafsk::Fx25Block::decode`]).
    Fx25(&'a uafsk::Fx25Block),
    /// A frame heard but not decoded (APRS-56): its FCS failed on every slicer.
    Miss(&'a uafsk::Miss),
    Call(&'a udsc::Call<'a>),
    Wwv(WwvStatus),
    Cw { ch: Option<u8>, meter: CwMeter },
    CwSkim { bin: u8, ch: u8 },
    /// SSTV-2: a picture started (its VIS code), a line of it, or its end (whole or not).
    SstvStart(u8),
    SstvLine(u16, &'a [u16; usstv::mode::WIDTH]),
    SstvEnd(bool),
    /// ACARS-11: a frame's bytes after SOH, up to its CRC.
    Acars(&'a [u8]),
    /// Live real-time Scatter ping decode (MSK144).
    Scatter(ScatterDecoded),
    /// Live real-time RTTY / BPSK31 decoded ASCII character.
    AuxChar(u8),
    /// Live real-time FM-Hell 105 vertical 7-bit pixel column.
    HellCol(u8),
}

impl Decoder {
    pub const fn off() -> Self {
        Self { kind: DecoderKind::Off, inner: DecoderInner { off: () } }
    }

    pub fn afsk() -> Self {
        let mut d = Self::off();
        d.switch(DecoderKind::Afsk);
        d
    }

    #[cfg(not(target_os = "none"))]
    pub fn dsc() -> Self {
        let mut d = Self::off();
        d.switch(DecoderKind::Dsc);
        d
    }

    #[cfg(feature = "hiram-exp")]
    pub fn rad950() -> Self {
        let mut d = Self::off();
        d.switch(DecoderKind::Rad950);
        d
    }

    #[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
    #[inline(never)]
    unsafe fn init_afsk(dst: *mut ManuallyDrop<Afsk>) {
        // SAFE-8.3: initialize in-place so the ~3.5 KB `uafsk::Demodulator` never lives on the DSP interrupt stack.
        let slot = unsafe { &mut *(dst as *mut core::mem::MaybeUninit<Afsk>) };
        Afsk::init(slot, uafsk::fsk::Config::new(RATE_HZ));
    }

    #[cfg(not(target_os = "none"))]
    #[inline(never)]
    unsafe fn init_acars(dst: *mut ManuallyDrop<crate::acarsrx::Demod>) {
        dst.write(ManuallyDrop::new(crate::acarsrx::Demod::new(RATE_HZ)));
    }

    /// Switch the active decoder in-place without constructing a `Decoder`-sized temporary on the stack.
    #[inline(never)]
    pub fn switch(&mut self, kind: DecoderKind) {
        self.kind = DecoderKind::Off;
        match kind {
            DecoderKind::Off => {}
            #[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
            DecoderKind::Afsk => {
                unsafe {
                    Self::init_afsk(core::ptr::addr_of_mut!(self.inner.afsk));
                }
                self.kind = DecoderKind::Afsk;
            }
            #[cfg(all(target_os = "none", feature = "hiram-exp"))]
            DecoderKind::Afsk => {}
            #[cfg(not(target_os = "none"))]
            DecoderKind::Dsc => {}
            #[cfg(feature = "hiram-exp")]
            DecoderKind::Rad950 => {
                unsafe {
                    Rad950::init_in_place(core::ptr::addr_of_mut!(self.inner.rad950) as *mut Rad950);
                }
                self.kind = DecoderKind::Rad950;
            }
            #[cfg(feature = "hiram-exp")]
            DecoderKind::Rad950_60 => {
                unsafe {
                    Rad950_60::init_in_place(core::ptr::addr_of_mut!(self.inner.rad950_60) as *mut Rad950_60);
                }
                self.kind = DecoderKind::Rad950_60;
            }
            #[cfg(not(feature = "hiram-exp"))]
            DecoderKind::Rad950 | DecoderKind::Rad950_60 => {}
            DecoderKind::Ft8 => {
                unsafe {
                    Ft8Receiver::init_in_place(core::ptr::addr_of_mut!(self.inner.ft8) as *mut Ft8Receiver);
                }
                self.kind = DecoderKind::Ft8;
            }
            DecoderKind::Wspr => {
                unsafe {
                    WsprReceiver::init_in_place(core::ptr::addr_of_mut!(self.inner.wspr) as *mut WsprReceiver);
                }
                self.kind = DecoderKind::Wspr;
            }
            DecoderKind::ToneCal => {
                unsafe {
                    ToneCal::init_in_place(core::ptr::addr_of_mut!(self.inner.tone_cal) as *mut ToneCal);
                }
                self.kind = DecoderKind::ToneCal;
            }
            DecoderKind::Wwv => {
                unsafe {
                    WwvReceiver::init_in_place(core::ptr::addr_of_mut!(self.inner.wwv) as *mut WwvReceiver);
                }
                self.kind = DecoderKind::Wwv;
            }
            DecoderKind::Cw => {
                unsafe {
                    let slot = core::ptr::addr_of_mut!(self.inner.cw) as *mut CwSlot;
                    CwSpectrum::init_in_place(core::ptr::addr_of_mut!((*slot).spec));
                }
                self.kind = DecoderKind::Cw;
            }
            DecoderKind::Sstv => {}
            #[cfg(not(target_os = "none"))]
            DecoderKind::Acars => {
                unsafe {
                    Self::init_acars(core::ptr::addr_of_mut!(self.inner.acars));
                }
                self.kind = DecoderKind::Acars;
            }
            #[cfg(target_os = "none")]
            DecoderKind::Acars => {}
            DecoderKind::Phased => {
                unsafe {
                    core::ptr::addr_of_mut!(self.inner.phased)
                        .write(ManuallyDrop::new(crate::phased::PhasedDdc::new(1200, 500)));
                }
                self.kind = DecoderKind::Phased;
            }
            DecoderKind::ScatterMsk | DecoderKind::ScatterIscatA | DecoderKind::ScatterIscatB => {
                let mode = match kind {
                    DecoderKind::ScatterIscatA => ScatterRxMode::IscatA,
                    DecoderKind::ScatterIscatB => ScatterRxMode::IscatB,
                    _ => ScatterRxMode::Msk144,
                };
                unsafe {
                    ScatterReceiver::init_in_place(
                        core::ptr::addr_of_mut!(self.inner.scatter) as *mut ScatterReceiver,
                        mode,
                    );
                }
                self.kind = kind;
            }
            DecoderKind::ScatterJt4 => {
                unsafe {
                    Jt4Receiver::init_in_place(core::ptr::addr_of_mut!(self.inner.jt4) as *mut Jt4Receiver);
                }
                self.kind = DecoderKind::ScatterJt4;
            }
            DecoderKind::Ft4 => {
                unsafe {
                    Ft4Receiver::init_in_place(core::ptr::addr_of_mut!(self.inner.ft4) as *mut Ft4Receiver);
                }
                self.kind = DecoderKind::Ft4;
            }
            DecoderKind::Rtty => {
                unsafe {
                    RttyReceiver::init_in_place(core::ptr::addr_of_mut!(self.inner.rtty) as *mut RttyReceiver);
                }
                self.kind = DecoderKind::Rtty;
            }
            DecoderKind::Bpsk31 => {
                unsafe {
                    Bpsk31Receiver::init_in_place(core::ptr::addr_of_mut!(self.inner.bpsk31) as *mut Bpsk31Receiver);
                }
                self.kind = DecoderKind::Bpsk31;
            }
            DecoderKind::FmHell => {
                unsafe {
                    FmHellReceiver::init_in_place(core::ptr::addr_of_mut!(self.inner.fmhell) as *mut FmHellReceiver);
                }
                self.kind = DecoderKind::FmHell;
            }
        }
    }

    /// Initialize the shared decoder slot as a phased-array narrowband DDC at `(center_hz, rate_hz)`.
    #[inline(never)]
    pub fn set_phased(&mut self, center_hz: u16, rate_hz: u16) {
        self.kind = DecoderKind::Off;
        unsafe {
            core::ptr::addr_of_mut!(self.inner.phased)
                .write(ManuallyDrop::new(crate::phased::PhasedDdc::new(center_hz, rate_hz)));
        }
        self.kind = DecoderKind::Phased;
    }

    /// Feed a 24 kHz audio block to the active phased-array DDC and emit 76-byte wire packets
    /// (32-sample 8-bit or 64-sample 4-bit BFP when bit 15 of `rate_hz` was set in `set_phased`).
    #[inline(never)]
    pub fn push_phased_wire(
        &mut self,
        block: &[i16],
        t0_us: u32,
        extra_flags: u16,
        on_wire: impl FnMut(&[u8; crate::phased::PACKET_BYTES], u8),
    ) {
        if self.kind == DecoderKind::Phased {
            unsafe { (*self.inner.phased).push_wire(block, t0_us, extra_flags, on_wire) };
        }
    }

    /// Feed a 24 kHz audio block to the active phased-array DDC with microsecond timestamp `t0_us`.
    #[inline(never)]
    pub fn push_phased(
        &mut self,
        block: &[i16],
        t0_us: u32,
        on_packet: impl FnMut(&crate::phased::IqPacket),
    ) {
        if self.kind == DecoderKind::Phased {
            unsafe { (*self.inner.phased).push(block, t0_us, on_packet) };
        }
    }

    /// Diagnostic snapshot of the active RAD950 receiver: `(symbols, active_tracks, acquired)`.
    #[cfg(feature = "hiram-exp")]
    pub fn rad950_diag(&self) -> (u16, u8, bool) {
        if self.kind == DecoderKind::Rad950 {
            let d = unsafe { &*self.inner.rad950 };
            d.diag()
        } else if self.kind == DecoderKind::Rad950_60 {
            let d = unsafe { &*self.inner.rad950_60 };
            let (syms, sub) = d.diag();
            (syms, sub, false)
        } else {
            (0, 0, false)
        }
    }

    /// Update the live CW RX target pitch (`400..=900 Hz`) for the unified FFT CW decoder & parabolic zero-beat.
    pub fn set_cw_pitch(&mut self, pitch_hz: u16) {
        if self.kind == DecoderKind::Cw {
            unsafe { (*self.inner.cw).spec.set_pitch(pitch_hz) };
        }
    }

    /// Exact sub-bin parabolic frequency offset of the strongest CW tone near `pitch_hz` (`±300 Hz`, for `SPOT`).
    pub fn cw_tune_err_hz(&self) -> i16 {
        if self.kind == DecoderKind::Cw {
            unsafe { (*self.inner.cw).spec.tune_err_hz() }
        } else {
            0
        }
    }

    /// Take the latest 24-bin packed 4-bit panafall column (RAD950/FT8/WSPR/Scatter/CW cadence).
    pub fn rad950_take_wf(&mut self) -> Option<[u8; 12]> {
        #[cfg(feature = "hiram-exp")]
        if self.kind == DecoderKind::Rad950 {
            let d = unsafe { &mut *self.inner.rad950 };
            return d.take_wf_col();
        } else if self.kind == DecoderKind::Rad950_60 {
            let d = unsafe { &mut *self.inner.rad950_60 };
            return d.take_waterfall_col();
        }
        if self.kind == DecoderKind::Ft8 {
            let d = unsafe { &mut *self.inner.ft8 };
            d.take_wf_col()
        } else if self.kind == DecoderKind::Wspr {
            let d = unsafe { &mut *self.inner.wspr };
            d.take_wf_col()
        } else if self.kind == DecoderKind::Cw {
            let d = unsafe { &mut *self.inner.cw };
            d.spec.take()
        } else if matches!(
            self.kind,
            DecoderKind::ScatterMsk | DecoderKind::ScatterIscatA | DecoderKind::ScatterIscatB
        ) {
            unsafe { (*self.inner.scatter).take_wf_col() }
        } else {
            None
        }
    }

    /// Finish the current RAD950 slot (or 60 s minute), write decoded frames to `out`, optionally export the best
    /// failed-CRC soft candidate for Cooperative RX, and reset for the next slot.
    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    pub fn rad950_finish_with_soft(
        &mut self,
        out: &mut [urad950::Decoded; urad950::MAX_DECODED],
        soft: Option<&mut Option<urad950::SoftCandidate>>,
    ) -> usize {
        self.rad950_finish_with_stats(out, soft).0
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn rad950_finish_15s(
        &mut self,
        out: &mut [urad950::Decoded; urad950::MAX_DECODED],
        soft: Option<&mut Option<urad950::SoftCandidate>>,
    ) -> usize {
        let d = unsafe { &mut *self.inner.rad950 };
        let n = d.finish_slot_with_soft(out, soft);
        d.reset();
        n
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn rad950_finish_60s(
        &mut self,
        out: &mut [urad950::Decoded; urad950::MAX_DECODED],
    ) -> urad950::FinishStats {
        let d = unsafe { &mut *self.inner.rad950_60 };
        let stats = d.finish_minute_with_stats(out);
        d.reset();
        stats
    }

    #[cfg(feature = "hiram-exp")]
    pub fn rad950_finish_with_stats(
        &mut self,
        out: &mut [urad950::Decoded; urad950::MAX_DECODED],
        soft: Option<&mut Option<urad950::SoftCandidate>>,
    ) -> (usize, Option<urad950::FinishStats>) {
        if self.kind == DecoderKind::Rad950 {
            (self.rad950_finish_15s(out, soft), None)
        } else if self.kind == DecoderKind::Rad950_60 {
            let stats = self.rad950_finish_60s(out);
            (stats.total_decoded as usize, Some(stats))
        } else {
            (0, None)
        }
    }

    /// Reset the RAD950 receiver for a fresh RX slot/minute without running LDPC decode (used after a TX slot).
    #[cfg(feature = "hiram-exp")]
    pub fn rad950_reset(&mut self) {
        if self.kind == DecoderKind::Rad950 {
            unsafe { (*self.inner.rad950).reset() };
        } else if self.kind == DecoderKind::Rad950_60 {
            unsafe { (*self.inner.rad950_60).reset() };
        }
    }

    /// Advance `RAD950-60` to the next 10-second sub-burst inside the active 60 s RX minute.
    #[cfg(feature = "hiram-exp")]
    pub fn rad950_start_subslot(&mut self) {
        if self.kind == DecoderKind::Rad950_60 {
            unsafe { (*self.inner.rad950_60).start_subslot() };
        }
    }

    /// Finish the current 10 s RAD950 UTC slot, write decoded frames to `out`, and reset for the next slot.
    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    pub fn rad950_finish(&mut self, out: &mut [urad950::Decoded; urad950::MAX_DECODED]) -> usize {
        self.rad950_finish_with_soft(out, None)
    }

    /// Finish the current 15 s FT8 slot, write decoded messages into `out`, and reset for the next slot.
    #[inline(never)]
    pub fn ft8_finish(&mut self, out: &mut [uft8::Decoded; uft8::MAX_DECODED]) -> (usize, u16) {
        self.ft8_finish_mode(out, false)
    }

    /// Finish the current 15 s FT8 (`js8 = false`) or JS8Call Normal (`js8 = true`) slot and reset.
    #[inline(never)]
    pub fn ft8_finish_mode(&mut self, out: &mut [uft8::Decoded; uft8::MAX_DECODED], js8: bool) -> (usize, u16) {
        self.ft8_finish_with_ap(out, js8, uft8::ApContext::default())
    }

    /// Finish the current 15 s FT8/JS8 slot with A Priori (AP) callsign hints & multi-slot combining.
    #[inline(never)]
    pub fn ft8_finish_with_ap(
        &mut self,
        out: &mut [uft8::Decoded; uft8::MAX_DECODED],
        js8: bool,
        ap: uft8::ApContext,
    ) -> (usize, u16) {
        if self.kind != DecoderKind::Ft8 {
            return (0, 0);
        }
        let d = unsafe { &mut *self.inner.ft8 };
        let rows = d.rows_captured();
        let n = d.finish_slot_with_ap(out, js8, ap);
        d.reset();
        (n, rows)
    }

    /// Reset the FT8 receiver cleanly for a fresh 15 s RX slot without decoding (used after TX).
    pub fn ft8_reset(&mut self) {
        if self.kind == DecoderKind::Ft8 {
            unsafe { (*self.inner.ft8).reset() };
        }
    }

    /// Finish the current 2-minute WSPR-2 slot, write decoded spots into `out`, and reset for the next slot.
    #[inline(never)]
    pub fn wspr_finish(&mut self, out: &mut [uwspr::Decoded; uwspr::MAX_DECODED]) -> (usize, u16) {
        self.wspr_finish_band(0, out)
    }

    /// Finish the current 2-minute WSPR-2 slot with band-aware multi-slot soft LLR persistence.
    #[inline(never)]
    pub fn wspr_finish_band(&mut self, band_tag: u8, out: &mut [uwspr::Decoded; uwspr::MAX_DECODED]) -> (usize, u16) {
        if self.kind != DecoderKind::Wspr {
            return (0, 0);
        }
        let d = unsafe { &mut *self.inner.wspr };
        let rows = d.rows_captured();
        let n = d.finish_slot_band(band_tag, out);
        d.reset();
        (n, rows)
    }

    /// Reset the WSPR-2 receiver cleanly for a fresh 2-minute RX slot without decoding (used after TX).
    pub fn wspr_reset(&mut self) {
        if self.kind == DecoderKind::Wspr {
            unsafe { (*self.inner.wspr).reset() };
        }
    }

    /// Finish the BK4829 -> Si4732 leakage self-calibration tone measurement and reset.
    #[inline(never)]
    pub fn tone_cal_finish(&mut self) -> Option<uft8::CalResult> {
        if self.kind != DecoderKind::ToneCal {
            return None;
        }
        let d = unsafe { &mut *self.inner.tone_cal };
        let res = d.finish();
        d.reset();
        res
    }

    /// Latest stable single-block `ToneCal` frequency in tenths of Hz (for live WWV/CHU ionospheric Doppler).
    pub fn tone_cal_live_dhz(&self) -> u16 {
        if self.kind == DecoderKind::ToneCal {
            unsafe { (*self.inner.tone_cal).last_freq_dhz() }
        } else {
            0
        }
    }

    /// Finish the current FT4 7.5 s slot (Costas + LDPC(174, 91) + OSD) and reset.
    #[inline(never)]
    pub fn ft4_finish(&mut self, out: &mut [uft8::Decoded; uft8::MAX_DECODED]) -> usize {
        if self.kind != DecoderKind::Ft4 {
            return 0;
        }
        let d = unsafe { &mut *self.inner.ft4 };
        let n = d.finish_slot(out);
        d.reset();
        n
    }

    /// Reset the active FT4 receiver without decoding (after TX).
    pub fn ft4_reset(&mut self) {
        if self.kind == DecoderKind::Ft4 {
            unsafe { (*self.inner.ft4).reset() };
        }
    }

    /// Finish the current Scatter RX slot (runs ISCAT overlay or JT4G Fano decoder) and reset for the next slot.
    #[inline(never)]
    pub fn scatter_finish(&mut self) -> Option<ScatterDecoded> {
        if self.kind == DecoderKind::ScatterJt4 {
            let d = unsafe { &mut *self.inner.jt4 };
            let res = d.finish();
            d.reset();
            return res;
        }
        if !matches!(
            self.kind,
            DecoderKind::ScatterMsk | DecoderKind::ScatterIscatA | DecoderKind::ScatterIscatB
        ) {
            return None;
        }
        let d = unsafe { &mut *self.inner.scatter };
        let res = d.finish();
        d.reset();
        res
    }

    /// Reset the Scatter RX receiver cleanly for a fresh slot without decoding (used after TX).
    pub fn scatter_reset(&mut self) {
        if self.kind == DecoderKind::ScatterJt4 {
            unsafe { (*self.inner.jt4).reset() };
            return;
        }
        if matches!(
            self.kind,
            DecoderKind::ScatterMsk | DecoderKind::ScatterIscatA | DecoderKind::ScatterIscatB
        ) {
            unsafe { (*self.inner.scatter).reset() };
        }
    }

    pub fn sstv() -> Self {
        let mut d = Self::off();
        d.switch(DecoderKind::Sstv);
        d
    }

    /// Which screen has the slot now.
    pub fn claim(&self) -> Claim {
        match self.kind {
            DecoderKind::Sstv => Claim::Sstv,
            DecoderKind::Acars => Claim::Acars,
            DecoderKind::Phased => Claim::Phased,
            _ => Claim::None,
        }
    }

    /// Puts a new decoder in the slot: SSTV's or ACARS's while its screen has it (SSTV-1, ACARS-11), else `kind`.
    #[inline(never)]
    pub fn set(&mut self, claim: Claim, kind: crate::msg::DecoderKind) {
        let target = match claim {
            Claim::Sstv => DecoderKind::Sstv,
            Claim::Acars => DecoderKind::Acars,
            Claim::Phased => DecoderKind::Phased,
            Claim::None => kind,
        };
        self.switch(target);
    }

    /// SSTV-2.5: disabled on sol950 build.
    pub fn sstv_force(&mut self, _vis: u8, _found: impl FnMut(Found)) {}

    /// The AFSK demodulator's carrier detect: 1200-baud data heard now (APRS-56.4); false for the others.
    pub fn busy(&self) -> bool {
        #[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
        {
            self.kind == DecoderKind::Afsk && unsafe { (*self.inner.afsk).busy() }
        }
        #[cfg(all(target_os = "none", feature = "hiram-exp"))]
        {
            false
        }
    }

    /// One block of audio. Each decoder in a frame of its own (ferrite#73).
    #[inline]
    pub fn push(&mut self, block: &[i16], mut found: impl FnMut(Found)) {
        match self.kind {
            DecoderKind::Off => {}
            #[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
            DecoderKind::Afsk => push_afsk(unsafe { &mut *self.inner.afsk }, block, &mut found),
            #[cfg(all(target_os = "none", feature = "hiram-exp"))]
            DecoderKind::Afsk => {}
            #[cfg(not(target_os = "none"))]
            DecoderKind::Dsc => {}
            #[cfg(feature = "hiram-exp")]
            DecoderKind::Rad950 => unsafe { (*self.inner.rad950).push_samples(block) },
            #[cfg(feature = "hiram-exp")]
            DecoderKind::Rad950_60 => unsafe { (*self.inner.rad950_60).push_samples(block) },
            #[cfg(not(feature = "hiram-exp"))]
            DecoderKind::Rad950 | DecoderKind::Rad950_60 => {}
            DecoderKind::Ft8 => unsafe { (*self.inner.ft8).push_samples(block) },
            DecoderKind::Wspr => unsafe { (*self.inner.wspr).push_24k(block) },
            DecoderKind::ToneCal => unsafe { (*self.inner.tone_cal).push_samples(block) },
            DecoderKind::Wwv => {
                let d = unsafe { &mut *self.inner.wwv };
                if let Some(st) = d.feed(block) {
                    found(Found::Wwv(st));
                }
            }
            DecoderKind::Cw => push_cw(unsafe { &mut *self.inner.cw }, block, &mut found),
            DecoderKind::Sstv => {}
            #[cfg(not(target_os = "none"))]
            DecoderKind::Acars => push_acars(unsafe { &mut *self.inner.acars }, block, &mut found),
            #[cfg(target_os = "none")]
            DecoderKind::Acars => {}
            DecoderKind::Phased => {}
            DecoderKind::ScatterMsk | DecoderKind::ScatterIscatA | DecoderKind::ScatterIscatB => {
                push_scatter(unsafe { &mut *self.inner.scatter }, block, &mut found);
            }
            DecoderKind::ScatterJt4 => unsafe { (*self.inner.jt4).push_24k(block) },
            DecoderKind::Ft4 => unsafe { (*self.inner.ft4).push_24k(block) },
            DecoderKind::Rtty => unsafe { (*self.inner.rtty).push_24k(block, |ch| found(Found::AuxChar(ch))) },
            DecoderKind::Bpsk31 => unsafe { (*self.inner.bpsk31).push_24k(block, |ch| found(Found::AuxChar(ch))) },
            DecoderKind::FmHell => unsafe { (*self.inner.fmhell).push_24k(block, |col| found(Found::HellCol(col))) },
        }
    }
}

#[inline(never)]
fn push_scatter<F: FnMut(Found)>(d: &mut ScatterReceiver, block: &[i16], found: &mut F) {
    d.push_24k(block);
    if let Some(dec) = d.take_live_decode() {
        found(Found::Scatter(dec));
    }
}

#[inline(never)]
fn push_cw<F: FnMut(Found)>(d: &mut CwSlot, block: &[i16], found: &mut F) {
    let mut skim_out = [(0u8, 0u8); 8];
    let mut sn = 0usize;
    d.spec.push_24k(block, |bin, ch| {
        if sn < skim_out.len() {
            skim_out[sn] = (bin, ch);
            sn += 1;
        }
    });
    let tb = d.spec.target_bin();
    let meter = d.spec.meter;
    let mut emitted_main = false;
    for &(bin, ch) in &skim_out[..sn] {
        if bin.abs_diff(tb) <= 2 {
            found(Found::Cw { ch: Some(ch), meter });
            emitted_main = true;
        }
        found(Found::CwSkim { bin, ch });
    }
    if !emitted_main {
        found(Found::Cw { ch: None, meter });
    }
}

#[cfg(any(not(target_os = "none"), not(feature = "hiram-exp")))]
#[inline(never)]
fn push_afsk<F: FnMut(Found)>(d: &mut Afsk, block: &[i16], found: &mut F) {
    block.iter().for_each(|&x| d.push(x, |f| found(Found::Frame(f))));
    // The demodulator's one block buffer: handed over (the DSP task copies it into APRS_RX's slot, which a plain
    // frame's size already sets), then freed for the next tag.
    if let Some(b) = d.pending_fx25() {
        found(Found::Fx25(b));
        d.release_fx25();
    }
    if let Some(m) = d.take_miss() {
        found(Found::Miss(&m)); // a miss's window (32 bits) is longer than a block: one at most
    }
}

#[cfg(not(target_os = "none"))]
#[inline(never)]
fn push_acars<F: FnMut(Found)>(d: &mut crate::acarsrx::Demod, block: &[i16], found: &mut F) {
    d.feed(block, |f| found(Found::Acars(f)));
}

const _: () = assert!(core::mem::size_of::<Decoder>() <= BUDGET);

/// A pager message's characters kept (DEC-4.5): the event log keeps a long page in up to four records of 64.
pub const PAGE_TEXT: usize = 240;
/// What ends a page cut at [`PAGE_TEXT`] (DEC-4.5), in place of the last three characters kept.
pub const PAGE_CUT: &[u8; 3] = b"...";
/// The largest capcode: POCSAG addresses are 21 bits.
pub const CAPCODE_MAX: u32 = (1 << 21) - 1;

/// A decoded page, crossing from the Radio task to the UI task (DEC-4, DEC-7): 248 bytes, two at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    /// The 21-bit address (capcode).
    pub capcode: u32,
    pub baud: u16,
    /// Function bits, 0-3.
    pub function: u8,
    /// Read as numeric characters (else 7-bit text).
    pub numeric: bool,
    pub len: u8,
    pub text: [u8; PAGE_TEXT],
}

impl Page {
    /// A message's text, read the way it most likely is (DEC-4.1): as 7-bit characters when nine in ten of them are
    /// printable (the padding senders end with, NUL, ETX and EOT, left out), else as numeric digits. Function 0 is
    /// numeric by convention, so there a clean digit reading (digits, space, '-' and '.' only) still wins; but many
    /// networks send text on function 0 too (fire and CAD pages, the sigid test pages), and going by the function
    /// bits alone showed those as digits and U, [ and ]. A tone-only page has no text.
    pub fn from(m: &upocsag::Message) -> Page {
        let mut p = Page { capcode: m.address, baud: m.baud, function: m.function, numeric: false, len: 0, text: [0; PAGE_TEXT] };
        let (mut n, mut ok, mut pad) = (0usize, 0usize, 0usize);
        for c in m.alpha() {
            n += 1;
            let printable = (0x20..0x7F).contains(&c);
            ok += printable as usize;
            pad = if matches!(c, 0 | 3 | 4) { pad + 1 } else { 0 };
        }
        let n = n - pad.min(n); // the trailing padding isn't the message
        let digits = m.numeric().filter(|&c| c != b' ').all(|c| c.is_ascii_digit() || c == b'-' || c == b'.');
        let text = n > 0 && ok * 10 >= n * 9;
        // DEC-4.5: a character past PAGE_TEXT, other than the spaces numeric pages end padded with, means a cut
        let mut cut = false;
        let mut put = |c: u8| {
            if (p.len as usize) < PAGE_TEXT {
                p.text[p.len as usize] = c;
                p.len += 1;
            } else {
                cut |= c != b' ';
            }
        };
        // function 0 is numeric by convention: text only when the digits aren't clean; the others text first
        if text && (m.function != 0 || !digits) {
            m.alpha().filter(|c| (0x20..0x7F).contains(c)).for_each(&mut put);
        } else {
            p.numeric = true;
            m.numeric().for_each(&mut put);
        }
        if cut {
            p.text[PAGE_TEXT - PAGE_CUT.len()..].copy_from_slice(PAGE_CUT);
        }
        while p.len > 0 && p.text[p.len as usize - 1] == b' ' {
            p.len -= 1; // numeric pages end padded with spaces
        }
        p
    }

    pub fn text(&self) -> &[u8] {
        &self.text[..self.len as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page through the codec and back, as both kinds.
    #[test]
    fn page_text() {
        extern crate std;
        use std::vec::Vec;
        for (function, content, want, numeric) in [
            (3, upocsag::encode::Content::Alpha(b"STN 4 RESPOND HWY 417"), &b"STN 4 RESPOND HWY 417"[..], false),
            (0, upocsag::encode::Content::Numeric(b"5551234"), &b"5551234"[..], true),
            (0, upocsag::encode::Content::Numeric(b"0151-234.56"), &b"0151-234.56"[..], true),
            // DEC-4.1: text on function 0, as fire and CAD networks send it
            (0, upocsag::encode::Content::Alpha(b"STN 4 RESPOND HWY 417"), &b"STN 4 RESPOND HWY 417"[..], false),
            (0, upocsag::encode::Content::Alpha(b"THE QUICK BROWN FOX\x04\0\0"), &b"THE QUICK BROWN FOX"[..], false),
            // a short text page on function 3 stays text even where its digit reading would be clean
            (3, upocsag::encode::Content::Alpha(b"OK"), &b"OK"[..], false),
        ] {
            let mut words = Vec::new();
            upocsag::encode::encode(1_234_567, function, content, |w| words.push(w));
            let mut d: upocsag::decode::Decoder = upocsag::decode::Decoder::new();
            d.baud = 1200;
            let mut got = None;
            for w in words {
                if w == upocsag::SYNC {
                    d.sync(); // a batch starts
                } else {
                    d.word(w, |m| got = Some(Page::from(m)));
                }
            }
            d.end(|m| got = got.or(Some(Page::from(m))));
            let p = got.expect("decoded");
            assert_eq!((p.capcode, p.function, p.baud, p.numeric), (1_234_567, function, 1200, numeric));
            assert_eq!(p.text(), want);
        }
    }

    /// DEC-4.1: the recordings' text pages sent on function 0 (the sigid test page, a CAD fire page) show as text,
    /// as multimon-ng's alpha reading has them, through the same path the radio takes (upocsag's receiver, then
    /// [`Page::from`]). A missing recording is skipped.
    #[test]
    fn recorded_function_0_text_pages_read_as_text() {
        extern crate std;
        use std::vec::Vec;
        for (name, want) in [("sigid_1200", &b"THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG 1234567890"[..]), ("sigid_1200_variant", b"FROM: sducad@fire.ca.gov")] {
            let Some(path) = ferrite_fuzzkit::testdata_file(&std::format!("pocsag/{name}.9600.wav")) else { continue };
            let (samples, rate) = ferrite_fuzzkit::read_wav(&path).expect("a wav");
            let mut rx: upocsag::Receiver = upocsag::Receiver::new(rate);
            let mut pages = Vec::new();
            for x in samples {
                rx.push(x, |m| pages.push(Page::from(m)));
            }
            rx.flush(|m| pages.push(Page::from(m)));
            let p = pages.iter().find(|p| p.function == 0 && p.len > 0).unwrap_or_else(|| panic!("{name}: a function 0 page"));
            assert!(!p.numeric && p.text().starts_with(want), "{name}: {:?}", std::string::String::from_utf8_lossy(p.text()));
        }
    }

    #[test]
    fn slot_size() {
        let n = core::mem::size_of::<Decoder>();
        std::println!("decoder slot: {n} B");
        assert!(n <= BUDGET);
    }

    /// The other slots: Off takes audio and does nothing; DSC and AFSK decode nothing from silence.
    #[test]
    fn other_slots_on_silence() {
        let mut hits = 0;
        for mut d in [Decoder::off(), Decoder::dsc(), Decoder::afsk()] {
            d.push(&[0; 2400], |_| hits += 1);
        }
        assert_eq!(hits, 0);
    }

    /// A page of `content` through the codec and back, with the radio's decoder buffer ([`crate::pagerrx::PAGE_BYTES`]).
    fn round_trip(function: u8, content: upocsag::encode::Content) -> Page {
        extern crate std;
        use std::vec::Vec;
        let mut words = Vec::new();
        upocsag::encode::encode(42, function, content, |w| words.push(w));
        let mut d: upocsag::decode::Decoder<{ crate::pagerrx::PAGE_BYTES }> = upocsag::decode::Decoder::new();
        d.baud = 1200;
        let mut got = None;
        for w in words {
            if w == upocsag::SYNC {
                d.sync();
            } else {
                d.word(w, |m| got = Some(Page::from(m)));
            }
        }
        d.end(|m| got = got.or(Some(Page::from(m))));
        got.expect("decoded")
    }

    /// DEC-4.5: text pages of 64, 65, 150 and 240 characters are kept whole, through the radio's decoder buffer.
    #[test]
    fn dec_4_5_long_pages_kept_whole() {
        extern crate std;
        use std::vec::Vec;
        for n in [64usize, 65, 150, 240] {
            let text: Vec<u8> = (0..n).map(|i| if i % 7 == 6 && i + 1 < n { b' ' } else { b'A' + (i % 26) as u8 }).collect();
            let p = round_trip(3, upocsag::encode::Content::Alpha(&text));
            assert!(!p.numeric);
            assert_eq!(p.text(), &text[..], "{n} characters");
        }
    }

    /// DEC-4.5: a page longer than [`PAGE_TEXT`] keeps its first 237 characters and ends "...", text or numeric;
    /// a numeric page of exactly 240 digits is whole (its padding spaces past the end are no cut).
    #[test]
    fn dec_4_5_page_past_240_cut_and_marked() {
        extern crate std;
        use std::vec::Vec;
        let text: Vec<u8> = (0..300usize).map(|i| b'A' + (i % 26) as u8).collect();
        let p = round_trip(3, upocsag::encode::Content::Alpha(&text));
        assert_eq!(p.len as usize, PAGE_TEXT);
        assert_eq!(&p.text()[..PAGE_TEXT - 3], &text[..PAGE_TEXT - 3]);
        assert!(p.text().ends_with(PAGE_CUT));
        let digits: Vec<u8> = (0..300usize).map(|i| b'0' + (i % 10) as u8).collect();
        let p = round_trip(0, upocsag::encode::Content::Numeric(&digits));
        assert!(p.numeric && p.text().ends_with(PAGE_CUT) && p.text().starts_with(&digits[..PAGE_TEXT - 3]));
        let p = round_trip(0, upocsag::encode::Content::Numeric(&digits[..PAGE_TEXT]));
        assert_eq!(p.text(), &digits[..PAGE_TEXT]);
    }

    #[test]
    fn cw_skimmer_decodes_two_simultaneous_stations() {
        extern crate std;
        use std::vec::Vec;
        // Two simultaneous stations at VERY different speeds: 12 WPM (slow) + 36 WPM (contest fast)!
        let mut k1 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 12, ..Default::default() });
        let mut k2 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 36, ..Default::default() });
        k1.send_text(b"CQ CQ");
        k2.send_text(b"TEST TEST");

        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);

        let mut bins: [Vec<u8>; 64] = core::array::from_fn(|_| Vec::new());
        let mut p1 = 0.0f32;
        let mut p2 = 0.0f32;
        let dp1 = 2.0 * core::f32::consts::PI * 687.5 / 24_000.0; // ~bin 15 (703.1 Hz)
        let dp2 = 2.0 * core::f32::consts::PI * 1562.5 / 24_000.0; // ~bin 33 (1546.9 Hz)
        let mut buf = [0i16; 24]; // 1 ms @ 24 kHz

        for _ in 0..8000 {
            let o1 = k1.tick(1, urtcw::PaddleInput::default());
            let o2 = k2.tick(1, urtcw::PaddleInput::default());
            for s in &mut buf {
                let mut v = 0.0f32;
                if o1.rf_key_down {
                    v += 8000.0 * p1.sin();
                }
                if o2.rf_key_down {
                    v += 8000.0 * p2.sin();
                }
                p1 += dp1;
                p2 += dp2;
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            d.push(&buf, |f| {
                if let Found::CwSkim { bin, ch } = f {
                    if ch != b' ' {
                        bins[bin as usize].push(ch);
                    }
                }
            });
        }
        let s15 = core::str::from_utf8(&bins[15]).unwrap();
        let s33 = core::str::from_utf8(&bins[33]).unwrap();
        assert!(s15.ends_with("CQCQ"), "bin 15 (12 WPM) should decode CQCQ, got {s15:?}");
        assert!(s33.ends_with("TESTTEST"), "bin 33 (36 WPM) should decode TESTTEST, got {s33:?}");
        // Neighboring bins must stay silent thanks to anti-ping-pong ownership
        assert!(bins[14].is_empty() && bins[16].is_empty(), "neighbors of 15: {:?} {:?}", bins[14], bins[16]);
        assert!(bins[32].is_empty() && bins[34].is_empty(), "neighbors of 33: {:?} {:?}", bins[32], bins[34]);
    }

    fn lcg_noise(state: &mut u32) -> f32 {
        // Approximate Gaussian noise via sum of 4 uniforms (mean 0, std ~ 1.0)
        let mut acc = 0.0f32;
        for _ in 0..4 {
            *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let u = ((*state >> 8) as f32) * (1.0 / 16_777_216.0) - 0.5;
            acc += u;
        }
        acc * 1.732
    }

    #[test]
    fn cw_skimmer_half_bin_and_near_far_with_noise() {
        extern crate std;
        use std::vec::Vec;
        // Station A: exact half-bin 726.56 Hz (k = 15.5!), weak (A=350), 22 WPM
        // Station B: 914.06 Hz (187.5 Hz away), +26 dB stronger (A=7000), 30 WPM
        // Plus broadband white noise (sigma=45)
        let mut k1 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 22, ..Default::default() });
        let mut k2 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 30, ..Default::default() });
        k1.send_text(b"CQ DE W1AW ");
        k2.send_text(b"TEST K2LAB ");

        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);

        let mut bins: [Vec<u8>; 64] = core::array::from_fn(|_| Vec::new());
        let mut p1 = 0.0f32;
        let mut p2 = 0.0f32;
        let dp1 = 2.0 * core::f32::consts::PI * 726.5625 / 24_000.0; // exact k = 15.5!
        let dp2 = 2.0 * core::f32::consts::PI * 914.0625 / 24_000.0; // exact k = 19.5!
        let mut rng = 0x1234_5678u32;
        let mut buf = [0i16; 24];

        // 500 ms noise warmup, then 8000 ms signal
        for ms in 0..8500 {
            let (on1, on2) = if ms < 500 {
                (false, false)
            } else {
                (
                    k1.tick(1, urtcw::PaddleInput::default()).rf_key_down,
                    k2.tick(1, urtcw::PaddleInput::default()).rf_key_down,
                )
            };
            for s in &mut buf {
                let mut v = 45.0 * lcg_noise(&mut rng);
                if on1 {
                    v += 350.0 * p1.sin();
                }
                if on2 {
                    v += 7000.0 * p2.sin();
                }
                p1 += dp1;
                p2 += dp2;
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            d.push(&buf, |f| {
                if let Found::CwSkim { bin, ch } = f {
                    bins[bin as usize].push(ch);
                }
            });
        }

        // Half-bin station A must lock onto ONE of bin 15 or 16 (not split/shredded across both!)
        let a_bin = if bins[15].len() >= bins[16].len() { 15 } else { 16 };
        let a_other = if a_bin == 15 { 16 } else { 15 };
        let sa = core::str::from_utf8(&bins[a_bin]).unwrap();
        assert!(sa.contains("CQ DE W1AW"), "weak half-bin station A (bin {a_bin}) got {sa:?}, other={:?}", core::str::from_utf8(&bins[a_other]));
        assert!(bins[a_other].is_empty(), "half-bin station A ping-ponged into bin {a_other}: {:?}", core::str::from_utf8(&bins[a_other]));

        // Strong station B must lock onto ONE of bin 19 or 20
        let b_bin = if bins[19].len() >= bins[20].len() { 19 } else { 20 };
        let b_other = if b_bin == 19 { 20 } else { 19 };
        let sb = core::str::from_utf8(&bins[b_bin]).unwrap();
        assert!(sb.contains("TEST K2LAB"), "strong half-bin station B (bin {b_bin}) got {sb:?}, other={:?}", core::str::from_utf8(&bins[b_other]));
        assert!(bins[b_other].is_empty(), "half-bin station B ping-ponged into bin {b_other}: {:?}", core::str::from_utf8(&bins[b_other]));
    }

    #[test]
    fn cw_skimmer_silent_on_500hz_band_noise_and_qrn() {
        extern crate std;
        use std::vec::Vec;
        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);

        // Simulate narrow 500 Hz passband noise (2-pole resonator centered at 700 Hz) + periodic QRN lightning crashes
        let mut rng = 0xDEAD_BEEFu32;
        let mut bp_y1 = 0.0f32;
        let mut bp_y2 = 0.0f32;
        let w0 = 2.0 * core::f32::consts::PI * 700.0 / 24_000.0;
        let r = 0.965f32; // ~260 Hz 3dB half-bandwidth -> ~520 Hz passband
        let a1 = 2.0 * r * w0.cos();
        let a2 = -(r * r);

        let mut emitted: Vec<(u8, u8)> = Vec::new();
        let mut buf = [0i16; 24];
        for ms in 0..6000 {
            // 15 ms broadband QRN crash every 700 ms
            let qrn = (ms % 700) >= 400 && (ms % 700) < 415;
            for s in &mut buf {
                let n = lcg_noise(&mut rng);
                let y = 180.0 * n + a1 * bp_y1 + a2 * bp_y2;
                bp_y2 = bp_y1;
                bp_y1 = y;
                let mut v = y * 0.15;
                if qrn {
                    v += 3000.0 * lcg_noise(&mut rng);
                }
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            d.push(&buf, |f| {
                if let Found::CwSkim { bin, ch } = f {
                    emitted.push((bin, ch));
                }
            });
        }
        assert!(emitted.is_empty(), "500 Hz band noise + QRN should emit 0 false chars, got {emitted:?}");
    }

    #[test]
    fn cw_skimmer_all_dit_all_dah_qsb_and_42wpm() {
        extern crate std;
        use std::vec::Vec;
        // Station 1: "555 000 HOS 5NN" at 24 WPM with 10 dB QSB fading (A = 600..2000)
        // Station 2: "CQ TEST K1ABC" at 42 WPM (contest fast!) at off-center 1000 Hz
        let mut k1 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 24, ..Default::default() });
        let mut k2 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 42, ..Default::default() });
        k1.send_text(b"555 000 HOS 5NN ");
        k2.send_text(b"CQ TEST K1ABC ");

        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);

        let mut bins: [Vec<u8>; 64] = core::array::from_fn(|_| Vec::new());
        let mut p1 = 0.0f32;
        let mut p2 = 0.0f32;
        let dp1 = 2.0 * core::f32::consts::PI * 610.0 / 24_000.0;  // bin 13 (609.4 Hz)
        let dp2 = 2.0 * core::f32::consts::PI * 1000.0 / 24_000.0; // bin 21 (984.4 Hz, off-center)
        let mut rng = 0xCAFE_BABEu32;
        let mut buf = [0i16; 24];

        for ms in 0..10_000 {
            let o1 = k1.tick(1, urtcw::PaddleInput::default());
            let o2 = k2.tick(1, urtcw::PaddleInput::default());
            // 0.35 Hz QSB fading between 600 and 2000 (-10.5 dB fades!)
            let qsb = 1300.0 + 700.0 * (2.0 * core::f32::consts::PI * 0.35 * (ms as f32) / 1000.0).sin();
            for s in &mut buf {
                let mut v = 40.0 * lcg_noise(&mut rng);
                if o1.rf_key_down {
                    v += qsb * p1.sin();
                }
                if o2.rf_key_down {
                    v += 1500.0 * p2.sin();
                }
                p1 += dp1;
                p2 += dp2;
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            d.push(&buf, |f| {
                if let Found::CwSkim { bin, ch } = f {
                    bins[bin as usize].push(ch);
                }
            });
        }
        let s1 = core::str::from_utf8(&bins[13]).unwrap();
        let s2 = core::str::from_utf8(&bins[21]).unwrap();
        assert!(s1.contains("555 000 HOS 5NN"), "all-dit/all-dah + QSB got {s1:?}");
        assert!(s2.contains("CQ TEST K1ABC"), "42 WPM off-center got {s2:?}");
    }

    #[test]
    fn cw_skimmer_crowded_band_weak_snr_weighting_and_speed_jump() {
        extern crate std;
        use std::vec::Vec;
        // 4 simultaneous stations in a crowded 1 kHz span with noise (sigma = 100 @ 24 kHz -> ~45.6 in 2.5 kHz):
        //   Stn 1:  420 Hz, 15 WPM, light keying (40% weight), weak (A = 140 -> +6.7 dB in 2.5 kHz)
        //   Stn 2:  750 Hz (330 Hz away, realistic 5 ms raised-cosine edge!), 28 WPM, strong (A = 5000 -> +31 dB!)
        //   Stn 3:  940 Hz (190 Hz away from +31 dB Stn 2!), 10 WPM QRS, heavy keying (60% weight), medium (A = 900)
        //   Stn 4: 1200 Hz, starts at 14 WPM ("CQ DE W1"), 0.8 s pause, jumps to 34 WPM ("K2LAB K2LAB") on SAME freq!
        let mut k1 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 15, weight_pct: 40, ..Default::default() });
        let mut k2 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 28, ..Default::default() });
        let mut k3 = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 10, weight_pct: 60, ..Default::default() });
        let mut k4a = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 14, ..Default::default() });
        let mut k4b = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 34, ..Default::default() });
        k1.send_text(b"CQ W1AW ");
        k2.send_text(b"TEST N0CALL ");
        k3.send_text(b"QRS 73 ");
        k4a.send_text(b"CQ DE W1 ");
        k4b.send_text(b"K2LAB K2LAB ");

        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);

        let mut bins: [Vec<u8>; 64] = core::array::from_fn(|_| Vec::new());
        let mut p = [0.0f32; 4];
        let dp = [
            2.0 * core::f32::consts::PI * 420.0 / 24_000.0,  // bin 9 (421.9 Hz)
            2.0 * core::f32::consts::PI * 750.0 / 24_000.0,  // bin 16 (750.0 Hz)
            2.0 * core::f32::consts::PI * 940.0 / 24_000.0,  // bin 20 (937.5 Hz)
            2.0 * core::f32::consts::PI * 1200.0 / 24_000.0, // bin 26 (1218.8 Hz)
        ];
        let mut env2 = 0.0f32; // 5 ms smooth key-shaping ramp on strong +31 dB station
        let mut rng = 0x5150_7373u32;
        let mut buf = [0i16; 24];

        for ms in 0..13_500 {
            let on1 = ms >= 400 && k1.tick(1, urtcw::PaddleInput::default()).rf_key_down;
            let on2 = ms >= 400 && k2.tick(1, urtcw::PaddleInput::default()).rf_key_down;
            let on3 = ms >= 400 && k3.tick(1, urtcw::PaddleInput::default()).rf_key_down;
            let on4 = if ms >= 400 && ms < 8000 {
                k4a.tick(1, urtcw::PaddleInput::default()).rf_key_down
            } else if ms >= 8800 {
                // Only 800 ms gap before a 2.4x faster station answers on the same bin!
                k4b.tick(1, urtcw::PaddleInput::default()).rf_key_down
            } else {
                false
            };
            for s in &mut buf {
                let target2 = if on2 { 1.0 } else { 0.0 };
                env2 += (target2 - env2).clamp(-1.0 / 120.0, 1.0 / 120.0); // 5 ms ramp @ 24 kHz
                let mut v = 100.0 * lcg_noise(&mut rng);
                if on1 { v += 140.0 * p[0].sin(); }
                if env2 > 0.0 { v += 5000.0 * env2 * p[1].sin(); }
                if on3 { v += 900.0 * p[2].sin(); }
                if on4 { v += 1400.0 * p[3].sin(); }
                for j in 0..4 { p[j] += dp[j]; }
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            d.push(&buf, |f| {
                if let Found::CwSkim { bin, ch } = f {
                    bins[bin as usize].push(ch);
                }
            });
        }

        let s1 = core::str::from_utf8(&bins[9]).unwrap();
        let s2 = core::str::from_utf8(&bins[16]).unwrap();
        let s3 = core::str::from_utf8(&bins[20]).unwrap();
        let s4 = core::str::from_utf8(&bins[26]).unwrap();
        assert!(s1.contains("CQ W1AW"), "weak 15 WPM 40%-wt stn 1 (bin 9) got {s1:?}");
        assert!(s2.contains("TEST N0CALL"), "strong 28 WPM stn 2 (bin 16) got {s2:?}");
        assert!(s3.contains("QRS 73"), "10 WPM 60%-wt QRS stn 3 (bin 20) got {s3:?}");
        assert!(s4.contains("CQ DE W1") && s4.contains("K2LAB"), "same-freq 14->34 WPM jump (bin 26) got {s4:?}");
    }

    #[test]
    fn cw_spot_holds_offset_through_noise_then_expires() {
        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);
        d.set_cw_pitch(700);
        let mut rng = 0xCAFE_1234u32;
        let mut buf = [0i16; 24];
        let mut phase = 0.0f32;
        for ms in 0..3_500 {
            for sample in &mut buf {
                let tone = if (300..600).contains(&ms) { 2500.0 * phase.sin() } else { 0.0 };
                phase += 2.0 * core::f32::consts::PI * 930.0 / 24_000.0;
                *sample = (tone + 120.0 * lcg_noise(&mut rng)) as i16;
            }
            d.push(&buf, |_| {});
            let err = d.cw_tune_err_hz();
            if (500..2_900).contains(&ms) {
                assert!((err - 230).abs() <= 6, "at {ms} ms, SPOT lost the tone: {err} Hz");
            } else if ms < 300 || ms >= 3_200 {
                assert_eq!(err, 0, "at {ms} ms, SPOT acquired noise");
            }
        }
    }

    #[test]
    fn cw_unified_parabolic_spot_and_dynamic_pitch() {
        extern crate std;
        use std::vec::Vec;
        let mut d = Decoder::off();
        d.switch(DecoderKind::Cw);

        // 1. Sub-bin parabolic estimator accuracy across off-pitch offsets around 700 Hz
        for &(tone_hz, expect_err) in &[(930.0f32, 230i16), (555.0, -145), (717.0, 17), (700.0, 0)] {
            d.set_cw_pitch(700);
            let mut ph = 0.0f32;
            let dp = 2.0 * core::f32::consts::PI * tone_hz / 24_000.0;
            let mut rng = 0x1234_5678u32;
            let mut buf = [0i16; 24];
            for _ms in 0..350 {
                for s in &mut buf {
                    let v = 3000.0 * ph.sin() + 100.0 * lcg_noise(&mut rng);
                    ph += dp;
                    *s = v.clamp(-32767.0, 32767.0) as i16;
                }
                d.push(&buf, |_| {});
            }
            let got = d.cw_tune_err_hz();
            assert!(
                (got - expect_err).abs() <= 6,
                "tone {tone_hz} Hz @ pitch 700: expected {expect_err} Hz ±6, got {got} Hz"
            );
        }

        // 2. Dynamic pitch = 550 Hz: main Found::Cw RX text decodes cleanly at 550 Hz (not hardcoded 700!)
        d.switch(DecoderKind::Cw);
        d.set_cw_pitch(550);
        let mut keyer = urtcw::IambicKeyer::new(urtcw::KeyerConfig { wpm: 22, ..Default::default() });
        keyer.send_text(b"CQ DE K2LAB K ");
        let mut ph = 0.0f32;
        let dp = 2.0 * core::f32::consts::PI * 550.0 / 24_000.0;
        let mut rng = 0xCAFE_1234u32;
        let mut buf = [0i16; 24];
        let mut main_rx = Vec::new();
        for ms in 0..7_500 {
            let on = ms >= 300 && keyer.tick(1, urtcw::PaddleInput::default()).rf_key_down;
            for s in &mut buf {
                let v = (if on { 2500.0 * ph.sin() } else { 0.0 }) + 120.0 * lcg_noise(&mut rng);
                ph += dp;
                *s = v.clamp(-32767.0, 32767.0) as i16;
            }
            d.push(&buf, |f| {
                if let Found::Cw { ch: Some(c), .. } = f {
                    main_rx.push(c);
                }
            });
        }
        let rx_str = core::str::from_utf8(&main_rx).unwrap();
        assert!(rx_str.contains("CQ DE K2LAB"), "dynamic 550 Hz pitch RX got {rx_str:?}");
        assert!(d.cw_tune_err_hz().abs() <= 6, "550 Hz pitch err got {}", d.cw_tune_err_hz());
    }
}
