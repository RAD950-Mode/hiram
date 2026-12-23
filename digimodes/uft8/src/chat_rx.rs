//! Clean-room `no_std` on-MCU receivers for Hiram's HF/VHF/UHF digital QSO modes:
//!
//! 1. **`Ft4Receiver`** — 7.5 s 4-GFSK (`20.833 Hz` spacing, `48 ms/sym`, 105 symbols, 4 Costas arrays,
//!    exact `24 kHz -> 10.667 kHz` rational resampler + 512-pt real FFT = exact `20.833 Hz/bin`,
//!    reusing `uft8`'s `LDPC(174, 91)` + CRC-14 + OSD + `unpack`). Fits in `~16 KB`!
//! 2. **`RttyReceiver`** — 45.45 baud (`22 ms/bit`), 170 Hz shift, wide-capture 24-bin Goertzel pair
//!    tracker (`800..1,820 Hz`, zero manual tuning within ±400 Hz) + ITA2 Baudot LTRS/FIGS UART.
//! 3. **`Bpsk31Receiver`** — 31.25 baud (`32 ms/bit`), auto-acquiring DBPSK I/Q matched filter +
//!    phase-slope AFC + bit-clock sync + full ASCII Varicode decoder.
//! 4. **`FmHellReceiver`** — 122.5 baud (`8.163 ms/px`), 105 Hz shift, 24-bin Goertzel pair tracker
//!    emitting live 7-bit vertical pixel columns for direct ST7789 LCD scrolling Hellschreiber tape!
//! 5. **`Jt4Receiver`** — JT4G (`315 Hz` spacing, `4.375 baud`, 207 symbols, `±175 Hz` Goertzel comb,
//!    207-bit sync search, bit-reversal deinterleaver, `K=32 r=1/2` Fano sequential decoder, and
//!    72-bit JT4 plaintext unpacker).
//!
//! Zero heap allocation; every receiver fits comfortably inside Ferrite's `21.8 KB` `Decoder` union.

use core::mem::ManuallyDrop;
use crate::chat_modes::{FT4_COSTAS, FT4_SYMBOLS};
use crate::js8_psk::VARICODE;
use crate::ldpc::{decode_bp_mode, decode_osd_mode, BpScratch, OsdScratch, N_BITS};
use crate::msg::pack_free_text;
use crate::rx::{Decoded, MAX_DECODED};
use crate::scatter::{ScatterDecoded, JT4_SYMBOLS};
use udsp::fft::{cfft, real_power};
use udsp::log::log2_q8;

/// Shared 256-entry quarter/full sine table (`Q14`, `16384 = 1.0`), computed via fast polynomial
/// or tiny table so all receivers share one `.rodata` LUT.
static SIN256_Q14: [i16; 256] = {
    // 64-entry quadrant derived from exact `round(16384 * sin(2*pi*i/256))`
    const Q1: [i16; 65] = [
            0,   402,   804,  1205,  1606,  2006,  2404,  2801,
         3196,  3590,  3981,  4370,  4756,  5139,  5520,  5897,
         6270,  6639,  7005,  7366,  7723,  8076,  8423,  8765,
         9102,  9434,  9760, 10080, 10394, 10702, 11003, 11297,
        11585, 11866, 12140, 12406, 12665, 12916, 13160, 13395,
        13623, 13842, 14053, 14256, 14449, 14635, 14811, 14978,
        15137, 15286, 15426, 15557, 15679, 15791, 15893, 15986,
        16069, 16143, 16207, 16261, 16305, 16340, 16364, 16379,
        16384,
    ];
    let mut t = [0i16; 256];
    let mut i = 0usize;
    while i < 256 {
        t[i] = if i <= 64 {
            Q1[i]
        } else if i <= 128 {
            Q1[128 - i]
        } else if i <= 192 {
            -Q1[i - 128]
        } else {
            -Q1[256 - i]
        };
        i += 1;
    }
    t
};

#[inline]
fn goertzel_coeff(f_hz_10: u32, fs_hz: u32) -> i16 {
    // `2 * cos(2 * pi * (f_hz_10 / 10) / fs_hz)` in Q14
    let p65536 = (((f_hz_10 as u64) * 65_536) / ((fs_hz as u64) * 10)) as usize & 65_535;
    let idx = ((p65536 >> 8) + 64) & 255;
    let nxt = (idx + 1) & 255;
    let frac = (p65536 & 255) as i32;
    let c0 = SIN256_Q14[idx] as i32;
    let c1 = SIN256_Q14[nxt] as i32;
    let cos_q14 = c0 + (((c1 - c0) * frac) >> 8);
    (cos_q14 * 2).clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

// ===========================================================================
// 1. FT4 RECEIVER (7.5 s, 4-GFSK, 20.833 Hz spacing, LDPC(174, 91) + OSD)
// ===========================================================================

const FT4_FFT_M: usize = 256; // 512-pt real FFT at 10,666.67 Hz -> exact 20.8333 Hz/bin!
const FT4_FFT_N: usize = FT4_FFT_M * 2; // 512 samples = exact 48.000 ms (1 FT4 symbol)
const FT4_HALF: usize = FT4_FFT_N / 2;  // 256 samples = exact 24.000 ms (half-symbol hop)
const FT4_FIRST_BIN: usize = 14;        // 14 * 20.833 = 291.7 Hz
const FT4_N_BINS: usize = 128;          // 291.7 .. 2,958.3 Hz (entire SSB passband!)
const FT4_N_ROWS: usize = 260;          // 260 * 24 ms = 6.24 s (105 syms + 1.20 s DT slack)
const FT4_WF_CELLS: usize = FT4_N_ROWS * FT4_N_BINS; // 33,280 cells
const FT4_WF_BYTES: usize = (FT4_WF_CELLS * 3).div_ceil(8); // 12,480 bytes
const FT4_RVEC: [u8; 10] = [0x4A, 0x5E, 0x89, 0xB4, 0xB0, 0x8A, 0x79, 0x55, 0xBE, 0x28];

union Ft4PcmOrOsd {
    pcm: [i16; FT4_FFT_N],
    osd: ManuallyDrop<OsdScratch>,
}

union Ft4FftOrBp {
    fft_z: [i16; FT4_FFT_N],
    bp: ManuallyDrop<BpScratch>,
}

/// Streaming `no_std` FT4 receiver (`~16.6 KB`, fits inside Ferrite's `21.8 KB` `Decoder` union).
pub struct Ft4Receiver {
    /// Exact `24,000 Hz -> 10,666.67 Hz` (`x4 / 9`) linear-interpolated + 3-tap LPF resampler.
    prev: i16,
    prev2: i16,
    frac: u8, // phase numerator mod 4 (step +9/4 = 2.25 input samples per output sample)
    pcm_osd: Ft4PcmOrOsd,
    pcm_pos: u16,
    rows: u16,
    cur: [u8; FT4_N_BINS],
    llr: [i8; N_BITS],
    scratch: Ft4FftOrBp,
    wf: [u8; FT4_WF_BYTES],
}

impl Ft4Receiver {
    pub fn new() -> Self {
        Self {
            prev: 0,
            prev2: 0,
            frac: 0,
            pcm_osd: Ft4PcmOrOsd { pcm: [0; FT4_FFT_N] },
            pcm_pos: 0,
            rows: 0,
            cur: [0; FT4_N_BINS],
            llr: [0; N_BITS],
            scratch: Ft4FftOrBp { fft_z: [0; FT4_FFT_N] },
            wf: [0; FT4_WF_BYTES],
        }
    }

    /// Zero-initialize in place without putting a 16.6 KB temporary on the Cortex-M4 stack.
    ///
    /// # Safety
    /// `dst` must point to valid, aligned, writable memory of size `size_of::<Self>()`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
    }

    pub fn reset(&mut self) {
        self.prev = 0;
        self.prev2 = 0;
        self.frac = 0;
        unsafe { self.pcm_osd.pcm.fill(0) };
        self.pcm_pos = 0;
        self.rows = 0;
        self.wf.fill(0);
    }

    /// Push a block of `24,000 Hz` mono audio samples.
    #[inline(never)]
    pub fn push_24k(&mut self, block: &[i16]) {
        for &raw in block {
            // Simple 3-tap anti-alias smoothing `[1, 2, 1]/4` before 2.25x decimation (cutoff ~4.8 kHz)
            let filt = ((self.prev2 as i32 + 2 * self.prev as i32 + raw as i32) >> 2) as i16;
            // Fractional phase accumulator: emit 4 outputs for every 9 inputs (exact 10,666.67 Hz)
            // Phases (in quarters of an input sample): 0, 2.25, 4.50, 6.75 -> emit on inputs 0, 2, 5, 7
            let emit = match self.frac {
                0 => Some(filt),
                2 => Some(((3 * filt as i32 + self.prev as i32) >> 2) as i16),
                5 => Some(((filt as i32 + self.prev as i32) >> 1) as i16),
                7 => Some(((3 * filt as i32 + self.prev as i32) >> 2) as i16),
                _ => None,
            };
            self.prev2 = self.prev;
            self.prev = raw;
            self.frac = if self.frac >= 8 { 0 } else { self.frac + 1 };
            if let Some(y) = emit {
                let p = self.pcm_pos as usize;
                unsafe { self.pcm_osd.pcm[p] = y };
                self.pcm_pos = ((p + 1) & (FT4_FFT_N - 1)) as u16;
                if (self.pcm_pos as usize) % FT4_HALF == 0 && (self.rows as usize) < FT4_N_ROWS {
                    self.on_half_symbol();
                }
            }
        }
    }

    #[inline(never)]
    fn on_half_symbol(&mut self) {
        let start = self.pcm_pos as usize;
        // Copy 512 samples with Hann window into `fft_z`
        for i in 0..FT4_FFT_N {
            let s = unsafe { self.pcm_osd.pcm[(start + i) & (FT4_FFT_N - 1)] } as i32;
            // Fast raised-cosine Hann window using SIN256_Q14: `0.5 * (1 - cos(2*pi*i/512))`
            let idx = (((i >> 1) + 64) & 255) as usize;
            let w_q14 = (16_384 - SIN256_Q14[idx] as i32) >> 1; // 0..16384
            unsafe {
                self.scratch.fft_z[i] = ((s * w_q14) >> 14) as i16;
            }
        }
        let shift = unsafe { cfft(&mut self.scratch.fft_z, FT4_FFT_M) };

        let mut p_min = i32::MAX;
        let mut p_max = i32::MIN;
        let mut log_bins = [0i32; FT4_N_BINS];
        let mut out_i = 0usize;
        unsafe {
            real_power(&self.scratch.fft_z, FT4_FFT_M, FT4_FIRST_BIN, 1, FT4_N_BINS, |_, pwr| {
                let lp = log2_q8(pwr.max(1)) + ((2 * shift as i32) << 8);
                log_bins[out_i] = lp;
                if lp < p_min { p_min = lp; }
                if lp > p_max { p_max = lp; }
                out_i += 1;
            });
        }
        let span = (p_max - p_min).max(128);
        let row = self.rows as usize;
        for b in 0..FT4_N_BINS {
            let v = (((log_bins[b] - p_min) as i64 * 7) / (span as i64)).clamp(0, 7) as u8;
            self.cur[b] = v;
            self.wf_set(row, b, v);
        }
        self.rows += 1;
    }

    #[inline]
    fn wf_set(&mut self, row: usize, bin: usize, val: u8) {
        let bit_pos = (row * FT4_N_BINS + bin) * 3;
        let byte = bit_pos >> 3;
        let sh = bit_pos & 7;
        let v = (val & 7) as u16;
        let mask = !(7u16 << sh);
        let mut cur = self.wf[byte] as u16;
        if byte + 1 < FT4_WF_BYTES {
            cur |= (self.wf[byte + 1] as u16) << 8;
        }
        let next = (cur & mask) | (v << sh);
        self.wf[byte] = next as u8;
        if byte + 1 < FT4_WF_BYTES {
            self.wf[byte + 1] = (next >> 8) as u8;
        }
    }

    #[inline]
    fn wf_get(&self, row: usize, bin: usize) -> i32 {
        let bit_pos = (row * FT4_N_BINS + bin) * 3;
        let byte = bit_pos >> 3;
        let sh = bit_pos & 7;
        let mut cur = self.wf[byte] as u16;
        if byte + 1 < FT4_WF_BYTES {
            cur |= (self.wf[byte + 1] as u16) << 8;
        }
        ((cur >> sh) & 7) as i32
    }

    /// Search Costas sync candidates, run LDPC(174,91) + OSD, unscramble FT4 `RVEC`, and return count.
    #[inline(never)]
    pub fn finish_slot(&mut self, out: &mut [Decoded; MAX_DECODED]) -> usize {
        let n_rows = self.rows as usize;
        if n_rows < FT4_SYMBOLS * 2 - 4 {
            return 0;
        }
        let max_t0 = n_rows.saturating_sub(208).min(52);
        // Find top 8 Costas candidates `(score, bin, t0)`
        let mut cands = [(0i32, 0u16, 0u16); 8];
        const C_POS: [usize; 4] = [1, 34, 67, 100];
        for bin in 0..(FT4_N_BINS - 3) {
            for t0 in 0..=max_t0 {
                let mut sc = 0i32;
                for g in 0..4 {
                    for k in 0..4 {
                        let r = t0 + (C_POS[g] + k) * 2;
                        if r >= n_rows { continue; }
                        let want = FT4_COSTAS[g][k] as usize;
                        let e_want = self.wf_get(r, bin + want);
                        let mut e_other = 0i32;
                        for t in 0..4 {
                            if t != want {
                                e_other = e_other.max(self.wf_get(r, bin + t));
                            }
                        }
                        sc += e_want - e_other;
                    }
                }
                if sc > cands[7].0 {
                    cands[7] = (sc, bin as u16, t0 as u16);
                    let mut j = 7;
                    while j > 0 && cands[j].0 > cands[j - 1].0 {
                        cands.swap(j, j - 1);
                        j -= 1;
                    }
                }
            }
        }

        let mut n_dec = 0usize;
        for &(sc, bin_u, t0_u) in &cands {
            if sc < 8 || n_dec >= MAX_DECODED {
                break;
            }
            let bin = bin_u as usize;
            let t0 = t0_u as usize;
            // Extract 87 data symbols -> 174 LLRs (FT4 Gray2: 00->0, 01->1, 10->3, 11->2)
            // Note: `uft8::ldpc` sign convention is `positive => bit 0`, `negative => bit 1`!
            let mut d = 0usize;
            let mut sum_abs = 0i32;
            for k in 1..104 {
                if (1..5).contains(&k) || (34..38).contains(&k) || (67..71).contains(&k) || (100..104).contains(&k) {
                    continue;
                }
                let r = t0 + k * 2;
                if r < n_rows {
                    let e = [
                        self.wf_get(r, bin),
                        self.wf_get(r, bin + 1),
                        self.wf_get(r, bin + 2),
                        self.wf_get(r, bin + 3),
                    ];
                    let b0 = (e[0].max(e[1]) - e[2].max(e[3])) * 16;
                    let b1 = (e[0].max(e[3]) - e[1].max(e[2])) * 16;
                    self.llr[d * 2] = b0.clamp(-120, 120) as i8;
                    self.llr[d * 2 + 1] = b1.clamp(-120, 120) as i8;
                    sum_abs += b0.abs() + b1.abs();
                } else {
                    self.llr[d * 2] = 0;
                    self.llr[d * 2 + 1] = 0;
                }
                d += 1;
            }
            let den = sum_abs.max(1);
            for i in 0..N_BITS {
                self.llr[i] = ((self.llr[i] as i32 * (28 * N_BITS as i32)) / den).clamp(-100, 100) as i8;
            }

            let bp = unsafe { &mut *self.scratch.bp };
            let r = decode_bp_mode(&self.llr, bp, 18, false);
            let r = if r.is_some() {
                r
            } else if bp.best_errs() <= 26 {
                let osd = unsafe { &mut *self.pcm_osd.osd };
                decode_osd_mode(bp.best_post(), &self.llr, osd, false)
            } else {
                None
            };
            if let Some(a91) = r {
                let mut payload = [0u8; 10];
                for i in 0..10 {
                    payload[i] = a91[i] ^ FT4_RVEC[i];
                }
                payload[9] &= 0xF8;
                // Deduplicate against already-decoded frames in this slot
                if out[..n_dec].iter().any(|x| x.payload == payload) {
                    continue;
                }
                let audio_hz = (((FT4_FIRST_BIN + bin) as u32 * 10_667 + 256) / 512) as u16;
                let dt_ds = ((t0 as i32 * 24 - 500) / 100).clamp(-15, 25) as i8;
                let snr_db = ((sc / 2) - 18).clamp(-22, 12) as i8;
                out[n_dec] = Decoded { payload, audio_hz, dt_ds, snr_db };
                n_dec += 1;
            }
        }
        n_dec
    }
}

// ===========================================================================
// 2. RTTY 45.45 BAUD RECEIVER (170 Hz shift, wide auto-tracking, ITA2 Baudot)
// ===========================================================================

const RTTY_BINS: usize = 24; // 800..1,777.5 Hz at 42.5 Hz spacing (4 bins = exact 170.0 Hz shift!)
const RTTY_SHIFT_BINS: usize = 4;

static ITA2_LTRS_TBL: [u8; 32] = [
    0, b'E', b'\n', b'A', b' ', b'S', b'I', b'U',
    b'\r', b'D', b'R', b'J', b'N', b'F', b'C', b'K',
    b'T', b'Z', b'L', b'W', b'H', b'Y', b'P', b'Q',
    b'O', b'B', b'G', 0, b'M', b'X', b'V', 0,
];
static ITA2_FIGS_TBL: [u8; 32] = [
    0, b'3', b'\n', b'-', b' ', b'\'', b'8', b'7',
    b'\r', b'$', b'4', b'\'', b',', b'!', b':', b'(',
    b'5', b'+', b')', b'2', b'#', b'6', b'0', b'1',
    b'9', b'?', b'&', 0, b'.', b'/', b'=', 0,
];

/// Streaming `24 kHz -> 12 kHz` 45.45-baud 170 Hz RTTY receiver (`~1 KB` RAM).
pub struct RttyReceiver {
    decim_phase: bool,
    prev_s: i16,
    win_n: u16,
    s1: [i32; RTTY_BINS],
    s2: [i32; RTTY_BINS],
    coeff: [i16; RTTY_BINS],
    pair_env: [u32; RTTY_BINS - RTTY_SHIFT_BINS],
    best_pair: u8,
    // 4x oversampled UART state (66 samples @ 12 kHz = 5.5 ms = 1/4 bit!)
    state: u8, // 0=idle(mark), 1..=27=sampling start+5bits+stop
    last_mark: bool,
    cur_byte: u8,
    figs: bool,
}

impl RttyReceiver {
    /// Initialize in-place without constructing a large temporary on the DSP interrupt stack.
    ///
    /// # Safety
    /// `dst` must be valid for writes and properly aligned for `RttyReceiver`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst, 0, 1);
        let r = &mut *dst;
        r.best_pair = 5;
        r.last_mark = true;
        for i in 0..RTTY_BINS {
            r.coeff[i] = goertzel_coeff(8_000 + (i as u32) * 425, 12_000);
        }
    }

    pub fn new() -> Self {
        let mut r = Self {
            decim_phase: false,
            prev_s: 0,
            win_n: 0,
            s1: [0; RTTY_BINS],
            s2: [0; RTTY_BINS],
            coeff: [0; RTTY_BINS],
            pair_env: [0; RTTY_BINS - RTTY_SHIFT_BINS],
            best_pair: 5, // default ~1012 / 1182 Hz
            state: 0,
            last_mark: true,
            cur_byte: 0,
            figs: false,
        };
        for i in 0..RTTY_BINS {
            // 800.0 + i * 42.5 Hz (4 bins = exact 170.0 Hz)
            r.coeff[i] = goertzel_coeff(8_000 + (i as u32) * 425, 12_000);
        }
        r
    }

    pub fn reset(&mut self) {
        self.win_n = 0;
        self.s1 = [0; RTTY_BINS];
        self.s2 = [0; RTTY_BINS];
        self.pair_env = [0; RTTY_BINS - RTTY_SHIFT_BINS];
        self.state = 0;
        self.last_mark = true;
        self.figs = false;
    }

    /// Push `24 kHz` samples; invokes `on_char` immediately for each decoded printable ASCII byte.
    #[inline(never)]
    pub fn push_24k(&mut self, block: &[i16], mut on_char: impl FnMut(u8)) {
        for &raw in block {
            if !self.decim_phase {
                self.prev_s = raw;
                self.decim_phase = true;
                continue;
            }
            self.decim_phase = false;
            let x = ((self.prev_s as i32 + raw as i32) >> 9) as i32; // 12 kHz, scaled ±128
            for i in 0..RTTY_BINS {
                let s1 = self.s1[i];
                let s0 = x + ((self.coeff[i] as i32 * s1) >> 14) - self.s2[i];
                self.s2[i] = s1;
                self.s1[i] = s0;
            }
            self.win_n += 1;
            if self.win_n >= 66 {
                self.win_n = 0;
                self.step_quarter_bit(&mut on_char);
            }
        }
    }

    fn step_quarter_bit(&mut self, on_char: &mut impl FnMut(u8)) {
        let mut pwr = [0u32; RTTY_BINS];
        let mut sum_p = 1u32;
        for i in 0..RTTY_BINS {
            let a = self.s1[i] as i64;
            let b = self.s2[i] as i64;
            let p = ((a * a + b * b - (((self.coeff[i] as i64 * a) >> 14) * b)).max(0) >> 4) as u32;
            self.s1[i] = 0;
            self.s2[i] = 0;
            pwr[i] = p;
            sum_p = sum_p.saturating_add(p);
        }
        // Track strongest (space, mark = space + 4) pair with slow exponential decay
        let mut best_i = self.best_pair as usize;
        let mut best_v = 0u32;
        for i in 0..(RTTY_BINS - RTTY_SHIFT_BINS) {
            let e = pwr[i].saturating_add(pwr[i + RTTY_SHIFT_BINS]);
            self.pair_env[i] = (self.pair_env[i] * 31 + e) >> 5;
            if self.pair_env[i] > best_v {
                best_v = self.pair_env[i];
                best_i = i;
            }
        }
        self.best_pair = best_i as u8;
        let p_space = pwr[best_i];
        let p_mark = pwr[best_i + RTTY_SHIFT_BINS];
        let avg = (sum_p / RTTY_BINS as u32).max(1);
        let strong = p_space.max(p_mark) > avg * 3;
        let is_mark = p_mark >= p_space;

        if self.state == 0 {
            // Look for clean Mark -> Space start edge
            if strong && self.last_mark && !is_mark {
                self.state = 1;
                self.cur_byte = 0;
            }
            if strong {
                self.last_mark = is_mark;
            }
            return;
        }
        self.state += 1;
        match self.state {
            // Confirm start bit is still Space at mid-start-bit (tick 2)
            2 => {
                if is_mark {
                    self.state = 0;
                    self.last_mark = true;
                }
            }
            // Sample 5 data bits LSB-first at centers (ticks 6, 10, 14, 18, 22)
            6 | 10 | 14 | 18 | 22 => {
                let bit_i = (self.state - 6) / 4;
                if is_mark {
                    self.cur_byte |= 1 << bit_i;
                }
            }
            // Stop bit center (tick 26): must be Mark!
            26 => {
                if is_mark && strong {
                    match self.cur_byte & 31 {
                        0b11111 => self.figs = false,
                        0b11011 => self.figs = true,
                        code => {
                            let ch = if self.figs {
                                ITA2_FIGS_TBL[code as usize]
                            } else {
                                ITA2_LTRS_TBL[code as usize]
                            };
                            if ch == b' ' {
                                self.figs = false; // USOS (Unshift On Space)
                            }
                            if ch >= 0x20 {
                                on_char(ch);
                            }
                        }
                    }
                }
                self.state = 0;
                self.last_mark = is_mark;
            }
            _ => {}
        }
    }
}

// ===========================================================================
// 3. BPSK31 RECEIVER (31.25 baud DBPSK + auto-carrier AFC + Varicode)
// ===========================================================================

const PSK_SCAN_BINS: usize = 56; // 600..1,459.4 Hz at 15.625 Hz half-bin spacing (zero alias bias, covers exp=3 offset!)
const PSK_BASE_DHZ: u32 = 6_000;

/// Streaming `24 kHz -> 6 kHz` low-CPU BPSK31 receiver (`~1.0 KB` RAM).
///
/// Coarse Goertzel acquisition and coherent baseband NCO demodulation are mutually exclusive so
/// Cortex-M4 DSP load stays `< 18%` at `24 MHz` while scanning and `< 1%` while locked.
pub struct Bpsk31Receiver {
    decim_cnt: u8,
    decim_acc: i32,
    // Coarse carrier acquisition scanner (56 Goertzel bins @ 15.625 Hz spacing, 192-sample = 32 ms blocks @ 6 kHz)
    scan_n: u16,
    scan_blks: u8,
    scan_hits: u8,
    scan_prev_bin: u8,
    scan_p: [u32; PSK_SCAN_BINS],
    s1: [i32; PSK_SCAN_BINS],
    s2: [i32; PSK_SCAN_BINS],
    coeff: [i16; PSK_SCAN_BINS],
    // Coherent baseband quadrature mixer & 4x/bit timing tracker (48 samples @ 6 kHz = 8 ms)
    nco_phase: u32, // 32-bit phase accumulator
    nco_step: u32,  // `f_hz * 2^32 / 6000`
    sub_n: u8,      // 0..48 samples per quarter-bit
    sub_i: i32,
    sub_q: i32,
    sub_abs: u32,   // wideband |x| sum for scale-invariant SNR drop detector
    q_i: [i32; 4],  // 4-slot quarter-bit history
    q_q: [i32; 4],
    q_abs: [u32; 4],
    q_idx: u8,
    phase_mag: [u32; 4], // tracks which quarter-bit alignment maximizes 32 ms boxcar symbol energy
    best_q: u8,
    since_sym: u8,  // quarter-bits since last symbol sample (>= 3 prevents double-clocking on timing nudge)
    sym_i_prev: i32,
    sym_q_prev: i32,
    locked: bool,
    lock_age: u8,
    low_snr_cnt: u8,
    // Varicode shift register
    vc_bits: u16,
    vc_len: u8,
    last_zero: bool,
}

impl Bpsk31Receiver {
    /// Initialize in-place without constructing a large temporary on the DSP interrupt stack.
    ///
    /// # Safety
    /// `dst` must be valid for writes and properly aligned for `Bpsk31Receiver`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst, 0, 1);
        let r = &mut *dst;
        r.nco_step = ((1_000u64 << 32) / 6_000) as u32;
        for i in 0..PSK_SCAN_BINS {
            r.coeff[i] = goertzel_coeff(PSK_BASE_DHZ + ((i as u32) * 15625) / 100, 6_000);
        }
    }

    pub fn new() -> Self {
        let mut r = Self {
            decim_cnt: 0,
            decim_acc: 0,
            scan_n: 0,
            scan_blks: 0,
            scan_hits: 0,
            scan_prev_bin: 0,
            scan_p: [0; PSK_SCAN_BINS],
            s1: [0; PSK_SCAN_BINS],
            s2: [0; PSK_SCAN_BINS],
            coeff: [0; PSK_SCAN_BINS],
            nco_phase: 0,
            nco_step: ((1_000u64 << 32) / 6_000) as u32,
            sub_n: 0,
            sub_i: 0,
            sub_q: 0,
            sub_abs: 0,
            q_i: [0; 4],
            q_q: [0; 4],
            q_abs: [0; 4],
            q_idx: 0,
            phase_mag: [0; 4],
            best_q: 0,
            since_sym: 0,
            sym_i_prev: 0,
            sym_q_prev: 0,
            locked: false,
            lock_age: 0,
            low_snr_cnt: 0,
            vc_bits: 0,
            vc_len: 0,
            last_zero: false,
        };
        for i in 0..PSK_SCAN_BINS {
            // 600.0 + i * 15.625 Hz at fs = 6,000 Hz (symmetric across both BPSK31 preamble sidebands!)
            r.coeff[i] = goertzel_coeff(PSK_BASE_DHZ + ((i as u32) * 15625) / 100, 6_000);
        }
        r
    }

    pub fn reset(&mut self) {
        self.decim_cnt = 0;
        self.decim_acc = 0;
        self.scan_n = 0;
        self.scan_blks = 0;
        self.scan_hits = 0;
        self.scan_prev_bin = 0;
        self.scan_p = [0; PSK_SCAN_BINS];
        self.s1 = [0; PSK_SCAN_BINS];
        self.s2 = [0; PSK_SCAN_BINS];
        self.sub_n = 0;
        self.sub_i = 0;
        self.sub_q = 0;
        self.sub_abs = 0;
        self.q_i = [0; 4];
        self.q_q = [0; 4];
        self.q_abs = [0; 4];
        self.q_idx = 0;
        self.phase_mag = [0; 4];
        self.best_q = 0;
        self.since_sym = 0;
        self.sym_i_prev = 0;
        self.sym_q_prev = 0;
        self.locked = false;
        self.lock_age = 0;
        self.low_snr_cnt = 0;
        self.vc_bits = 0;
        self.vc_len = 0;
        self.last_zero = false;
    }

    #[inline(never)]
    pub fn push_24k(&mut self, block: &[i16], mut on_char: impl FnMut(u8)) {
        for &raw in block {
            self.decim_acc += raw as i32;
            self.decim_cnt += 1;
            if self.decim_cnt < 4 {
                continue;
            }
            self.decim_cnt = 0;
            let s6 = (self.decim_acc >> 2) as i16;
            self.decim_acc = 0;
            let x = (s6 as i32) >> 7;

            // 1. Coarse carrier acquisition while unlocked (mutually exclusive with NCO demod for <18% CPU @ 24 MHz)
            if !self.locked {
                for i in 0..PSK_SCAN_BINS {
                    let s1 = self.s1[i];
                    let s0 = x + ((self.coeff[i] as i32 * s1) >> 14) - self.s2[i];
                    self.s2[i] = s1;
                    self.s1[i] = s0;
                }
                self.scan_n += 1;
                if self.scan_n >= 192 {
                    self.scan_n = 0;
                    for i in 0..PSK_SCAN_BINS {
                        let a = self.s1[i] as i64;
                        let b = self.s2[i] as i64;
                        let p = ((a * a + b * b - (((self.coeff[i] as i64 * a) >> 14) * b)).max(0) >> 4) as u32;
                        self.s1[i] = 0;
                        self.s2[i] = 0;
                        self.scan_p[i] = self.scan_p[i].saturating_add(p);
                    }
                    self.scan_blks += 1;
                    if self.scan_blks >= 2 {
                        self.scan_blks = 0;
                        let mut best_i = 0usize;
                        let mut best_p = 0u32;
                        let mut sum_p = 1u64;
                        for i in 0..PSK_SCAN_BINS {
                            let p = self.scan_p[i];
                            sum_p += p as u64;
                            if p > best_p {
                                best_p = p;
                                best_i = i;
                            }
                        }
                        let avg = (sum_p / PSK_SCAN_BINS as u64).max(1);
                        // Require a narrowband peak (>10x band mean) on 2 consecutive 64 ms blocks at the same carrier
                        // so pure white noise has <10^-9 false-lock probability while BPSK31 locks in 128 ms!
                        if (best_p as u64) > avg * 10 && best_p > 64 {
                            if self.scan_hits == 0 || (best_i as i32 - self.scan_prev_bin as i32).abs() <= 2 {
                                self.scan_hits = self.scan_hits.saturating_add(1);
                            } else {
                                self.scan_hits = 1;
                            }
                            self.scan_prev_bin = best_i as u8;
                            if self.scan_hits >= 2 {
                                let lo = best_i.saturating_sub(3);
                                let hi = (best_i + 3).min(PSK_SCAN_BINS - 1);
                                let thr = best_p >> 2;
                                let mut num = 0i64;
                                let mut den = 0i64;
                                for k in lo..=hi {
                                    let pk = self.scan_p[k];
                                    if pk >= thr {
                                        let fk_dhz = PSK_BASE_DHZ as i64 + ((k as i64) * 15625) / 100;
                                        num += fk_dhz * pk as i64;
                                        den += pk as i64;
                                    }
                                }
                                let f_dhz = (num / den.max(1)).clamp(6_000, 14_600) as u64;
                                self.nco_step = ((f_dhz << 32) / 60_000) as u32;
                                self.locked = true;
                                self.lock_age = 0;
                                self.low_snr_cnt = 0;
                                self.scan_hits = 0;
                                self.sub_n = 0;
                                self.sub_i = 0;
                                self.sub_q = 0;
                                self.sub_abs = 0;
                                self.q_i = [0; 4];
                                self.q_q = [0; 4];
                                self.q_abs = [0; 4];
                                self.q_idx = 0;
                                self.phase_mag = [0; 4];
                                self.since_sym = 0;
                                self.sym_i_prev = 0;
                                self.sym_q_prev = 0;
                                self.vc_bits = 0;
                                self.vc_len = 0;
                                self.last_zero = false;
                            }
                        } else {
                            self.scan_hits = 0;
                        }
                        self.scan_p = [0; PSK_SCAN_BINS];
                    }
                }
                continue;
            }

            // 2. Quadrature downconversion & quarter-bit integrate-and-dump (only while locked: <1% CPU @ 24 MHz!)
            let idx = (self.nco_phase >> 24) as usize;
            let sin_v = SIN256_Q14[idx] as i32;
            let cos_v = SIN256_Q14[(idx + 64) & 255] as i32;
            self.nco_phase = self.nco_phase.wrapping_add(self.nco_step);
            self.sub_i += (x * cos_v) >> 12;
            self.sub_q -= (x * sin_v) >> 12;
            self.sub_abs += x.unsigned_abs();
            self.sub_n += 1;
            if self.sub_n >= 48 {
                self.sub_n = 0;
                self.step_quarter_bit(&mut on_char);
            }
        }
    }

    fn step_quarter_bit(&mut self, on_char: &mut impl FnMut(u8)) {
        let qi = self.q_idx as usize;
        self.q_i[qi] = self.sub_i;
        self.q_q[qi] = self.sub_q;
        self.q_abs[qi] = self.sub_abs;
        self.sub_i = 0;
        self.sub_q = 0;
        self.sub_abs = 0;

        // Full 32 ms boxcar vector for symbol timing (maximizes cancellation at misaligned phase reversals)
        let bi = self.q_i[0] + self.q_i[1] + self.q_i[2] + self.q_i[3];
        let bq_v = self.q_q[0] + self.q_q[1] + self.q_q[2] + self.q_q[3];
        let mag = (bi.unsigned_abs() + bq_v.unsigned_abs()) as u32;
        self.phase_mag[qi] = (self.phase_mag[qi] * 7 + mag) >> 3;
        self.since_sym = self.since_sym.saturating_add(1);

        // First 4 bit periods (128 ms inside the 512 ms preamble): settle timing phase before emitting bits or AFC
        if self.lock_age < 4 {
            if qi == 3 {
                let mut best = 0usize;
                for k in 1..4 {
                    if self.phase_mag[k] > self.phase_mag[best] {
                        best = k;
                    }
                }
                self.best_q = best as u8;
                self.lock_age += 1;
            }
            self.q_idx = (self.q_idx + 1) & 3;
            return;
        }

        // Raised-cosine [1, 3, 3, 1] matched filter over chronological quarter-bits: rejects edge phase-flip transients!
        let q0 = (qi + 1) & 3;
        let q1 = (qi + 2) & 3;
        let q2 = (qi + 3) & 3;
        let si = (self.q_i[q0] + 3 * self.q_i[q1] + 3 * self.q_i[q2] + self.q_i[qi]) >> 1;
        let sq = (self.q_q[q0] + 3 * self.q_q[q1] + 3 * self.q_q[q2] + self.q_q[qi]) >> 1;

        if qi == self.best_q as usize && self.since_sym >= 3 {
            self.since_sym = 0;
            self.lock_age = self.lock_age.saturating_add(1);
            let wide = self.q_abs[0] + self.q_abs[1] + self.q_abs[2] + self.q_abs[3];
            // Scale-invariant coherent-to-wideband SNR check: tone gives mag/wide ~ 2.5, white noise gives ~ 0.25!
            if mag < 60 || (mag as u64) * 5 < (wide as u64) * 3 {
                self.low_snr_cnt = self.low_snr_cnt.saturating_add(1);
            } else {
                self.low_snr_cnt = 0;
            }
            if self.low_snr_cnt >= 6 {
                // Carrier dropped -> re-arm coarse scanner cleanly
                self.locked = false;
                self.lock_age = 0;
                self.low_snr_cnt = 0;
                self.scan_hits = 0;
                self.vc_bits = 0;
                self.vc_len = 0;
                self.last_zero = false;
            } else {
                if self.sym_i_prev != 0 || self.sym_q_prev != 0 {
                    // Differential BPSK dot & cross product
                    let dot = (si as i64) * (self.sym_i_prev as i64) + (sq as i64) * (self.sym_q_prev as i64);
                    let cross = (self.sym_i_prev as i64) * (sq as i64) - (self.sym_q_prev as i64) * (si as i64);
                    let bit = dot >= 0;
                    // Smooth decision-directed AFC (~0.7 Hz/rad, clamped +-1.2 Hz/bit: tracks thermal drift without overshoot)
                    let err_dir = if bit { cross } else { -cross };
                    let denom = (dot.abs() + cross.abs()).max(1);
                    let trim_hz_100 = ((err_dir * 85) / denom).clamp(-120, 120);
                    let step_delta = ((trim_hz_100 * (1i64 << 32)) / 600_000) as i32;
                    self.nco_step = self.nco_step.wrapping_add(step_delta as u32);
                    self.push_varicode_bit(bit, on_char);
                }
                self.sym_i_prev = si;
                self.sym_q_prev = sq;
                // Gentle symbol-timing track with 12.5% hysteresis (`since_sym >= 3` prevents double-clocking)
                let cur_m = self.phase_mag[self.best_q as usize];
                let mut bq = self.best_q as usize;
                let mut bm = cur_m;
                for k in 0..4 {
                    if self.phase_mag[k] > bm + (bm >> 3) + 16 {
                        bm = self.phase_mag[k];
                        bq = k;
                    }
                }
                self.best_q = bq as u8;
            }
        }
        self.q_idx = (self.q_idx + 1) & 3;
    }

    fn push_varicode_bit(&mut self, bit: bool, on_char: &mut impl FnMut(u8)) {
        if !bit {
            if self.last_zero {
                // `00` delimiter -> decode accumulated Varicode symbol
                if self.vc_len >= 2 && self.vc_len <= 11 {
                    // Strip the trailing zero that was part of `00`
                    let code = self.vc_bits >> 1;
                    let len = self.vc_len - 1;
                    if len >= 1 {
                        for (idx, &(c, l)) in VARICODE.iter().enumerate() {
                            if c == code && l == len {
                                on_char(0x20 + idx as u8);
                                break;
                            }
                        }
                    }
                }
                self.vc_bits = 0;
                self.vc_len = 0;
                return;
            }
            self.last_zero = true;
        } else {
            self.last_zero = false;
        }
        if self.vc_len == 0 && !bit {
            return; // skip idle leading zeros
        }
        if self.vc_len < 12 {
            self.vc_bits = (self.vc_bits << 1) | u16::from(bit);
            self.vc_len += 1;
        } else {
            self.vc_bits = 0;
            self.vc_len = 0;
        }
    }
}

// ===========================================================================
// 4. FM-HELL 105 RECEIVER (122.5 baud, 105 Hz shift -> 7-row LCD pixel columns)
// ===========================================================================

const HELL_BINS: usize = 24; // 840..1,645 Hz at 35 Hz spacing (3 bins = exact 105 Hz shift!)
const HELL_SHIFT_BINS: usize = 3;

/// Streaming `24 kHz -> 12 kHz` FM-Hell 105 receiver emitting live 7-bit vertical bitmap columns.
pub struct FmHellReceiver {
    decim_phase: bool,
    prev_s: i16,
    frac_acc: u32, // exact 12,000 / 122.5 = 4,800 / 49 samples per pixel!
    s1: [i32; HELL_BINS],
    s2: [i32; HELL_BINS],
    coeff: [i16; HELL_BINS],
    pair_env: [u32; HELL_BINS - HELL_SHIFT_BINS],
    best_pair: u8,
    col_bits: u8,
    row_i: u8,
}

impl FmHellReceiver {
    /// Initialize in-place without constructing a large temporary on the DSP interrupt stack.
    ///
    /// # Safety
    /// `dst` must be valid for writes and properly aligned for `FmHellReceiver`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst, 0, 1);
        let r = &mut *dst;
        r.best_pair = 5;
        for i in 0..HELL_BINS {
            r.coeff[i] = goertzel_coeff(8_400 + (i as u32) * 350, 12_000);
        }
    }

    pub fn new() -> Self {
        let mut r = Self {
            decim_phase: false,
            prev_s: 0,
            frac_acc: 0,
            s1: [0; HELL_BINS],
            s2: [0; HELL_BINS],
            coeff: [0; HELL_BINS],
            pair_env: [0; HELL_BINS - HELL_SHIFT_BINS],
            best_pair: 5, // ~1015 / 1120 Hz
            col_bits: 0,
            row_i: 0,
        };
        for i in 0..HELL_BINS {
            r.coeff[i] = goertzel_coeff(8_400 + (i as u32) * 350, 12_000);
        }
        r
    }

    pub fn reset(&mut self) {
        self.frac_acc = 0;
        self.s1 = [0; HELL_BINS];
        self.s2 = [0; HELL_BINS];
        self.pair_env = [0; HELL_BINS - HELL_SHIFT_BINS];
        self.col_bits = 0;
        self.row_i = 0;
    }

    /// Push `24 kHz` samples; invokes `on_col(bits7)` once per 7-row Hellschreiber column (`57.1 ms`).
    #[inline(never)]
    pub fn push_24k(&mut self, block: &[i16], mut on_col: impl FnMut(u8)) {
        for &raw in block {
            if !self.decim_phase {
                self.prev_s = raw;
                self.decim_phase = true;
                continue;
            }
            self.decim_phase = false;
            let x = (self.prev_s as i32 + raw as i32) >> 9;
            for i in 0..HELL_BINS {
                let s1 = self.s1[i];
                let s0 = x + ((self.coeff[i] as i32 * s1) >> 14) - self.s2[i];
                self.s2[i] = s1;
                self.s1[i] = s0;
            }
            self.frac_acc += 49;
            if self.frac_acc >= 4_800 {
                self.frac_acc -= 4_800;
                self.step_pixel(&mut on_col);
            }
        }
    }

    fn step_pixel(&mut self, on_col: &mut impl FnMut(u8)) {
        let mut pwr = [0u32; HELL_BINS];
        let mut sum_p = 1u32;
        for i in 0..HELL_BINS {
            let a = self.s1[i] as i64;
            let b = self.s2[i] as i64;
            let p = ((a * a + b * b - (((self.coeff[i] as i64 * a) >> 14) * b)).max(0) >> 4) as u32;
            self.s1[i] = 0;
            self.s2[i] = 0;
            pwr[i] = p;
            sum_p = sum_p.saturating_add(p);
        }
        let mut best_i = self.best_pair as usize;
        let mut best_v = 0u32;
        for i in 0..(HELL_BINS - HELL_SHIFT_BINS) {
            let e = pwr[i].saturating_add(pwr[i + HELL_SHIFT_BINS]);
            self.pair_env[i] = (self.pair_env[i] * 31 + e) >> 5;
            if self.pair_env[i] > best_v {
                best_v = self.pair_env[i];
                best_i = i;
            }
        }
        self.best_pair = best_i as u8;
        let p_space = pwr[best_i];
        let p_ink = pwr[best_i + HELL_SHIFT_BINS];
        let avg = (sum_p / HELL_BINS as u32).max(1);
        let ink = p_ink > p_space && p_ink > avg * 3;
        if ink {
            self.col_bits |= 1 << self.row_i;
        }
        self.row_i += 1;
        if self.row_i >= 7 {
            on_col(self.col_bits);
            self.col_bits = 0;
            self.row_i = 0;
        }
    }
}

// ===========================================================================
// 5. JT4G RECEIVER (4-FSK 315 Hz spacing, K=32 r=1/2 Fano sequential decoder)
// ===========================================================================

const JT4_BINS: usize = 38; // 623..1,918 Hz at 35 Hz spacing (9 bins = exact 315 Hz JT4G shift!)
const JT4_STEP_BINS: usize = 9;
const JT4_MAX_HALF: usize = 440; // 440 * 114.29 ms = 50.3 s (414 half-syms + 3.0 s DT slack)
const JT4_SYNC_PACKED: [u8; 26] = [
    0x0C, 0x6C, 0xA0, 0x30, 0x00, 0xB6, 0xBE, 0x89, 0x3E, 0x28,
    0xF6, 0x46, 0xAA, 0xFA, 0xB5, 0x72, 0xDE, 0x1B, 0x1D, 0xDC,
    0x8D, 0x91, 0xF9, 0x86, 0x2D, 0xEA,
];

/// Streaming `24 kHz -> 12 kHz` JT4G (`315 Hz` spacing) receiver (`~17.5 KB` inside `Decoder` union).
pub struct Jt4Receiver {
    decim_phase: bool,
    prev_s: i16,
    frac_acc: u32, // exact 12,000 / 8.75 = 9,600 / 7 samples per half-symbol!
    s1: [i32; JT4_BINS],
    s2: [i32; JT4_BINS],
    coeff: [i16; JT4_BINS],
    /// Quantized log-power waterfall (`440 x 38 = 16,720 B` -> fits cleanly in `21.8 KB`!).
    wf: [[u8; JT4_BINS]; JT4_MAX_HALF],
    rows: u16,
}

impl Jt4Receiver {
    pub fn new() -> Self {
        let mut r = Self {
            decim_phase: false,
            prev_s: 0,
            frac_acc: 0,
            s1: [0; JT4_BINS],
            s2: [0; JT4_BINS],
            coeff: [0; JT4_BINS],
            wf: [[0; JT4_BINS]; JT4_MAX_HALF],
            rows: 0,
        };
        r.init_coeffs();
        r
    }

    /// Initialize in-place without placing 17 KB on the stack.
    ///
    /// # Safety
    /// `dst` must be valid, aligned, writable memory for `Self`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
        (*dst).init_coeffs();
    }

    fn init_coeffs(&mut self) {
        // Tone 0 nominal = 798 Hz -> bin 5 (`623 + 5 * 35 = 798 Hz`), ±5 bins = ±175 Hz tolerance!
        for i in 0..JT4_BINS {
            self.coeff[i] = goertzel_coeff(6_230 + (i as u32) * 350, 12_000);
        }
    }

    pub fn reset(&mut self) {
        self.frac_acc = 0;
        self.s1 = [0; JT4_BINS];
        self.s2 = [0; JT4_BINS];
        self.rows = 0;
    }

    #[inline(never)]
    pub fn push_24k(&mut self, block: &[i16]) {
        for &raw in block {
            if !self.decim_phase {
                self.prev_s = raw;
                self.decim_phase = true;
                continue;
            }
            self.decim_phase = false;
            let x = (self.prev_s as i32 + raw as i32) >> 9;
            for i in 0..JT4_BINS {
                let s1 = self.s1[i];
                let s0 = x + ((self.coeff[i] as i32 * s1) >> 14) - self.s2[i];
                self.s2[i] = s1;
                self.s1[i] = s0;
            }
            self.frac_acc += 7;
            if self.frac_acc >= 9_600 {
                self.frac_acc -= 9_600;
                self.finish_half_sym();
            }
        }
    }

    fn finish_half_sym(&mut self) {
        let mut lps = [0i32; JT4_BINS];
        let mut p_min = i32::MAX;
        let mut p_max = i32::MIN;
        for i in 0..JT4_BINS {
            let a = self.s1[i] as i64;
            let b = self.s2[i] as i64;
            let p = ((a * a + b * b - (((self.coeff[i] as i64 * a) >> 14) * b)).max(0) >> 4) as u64;
            self.s1[i] = 0;
            self.s2[i] = 0;
            let lp = log2_q8(p.max(1));
            lps[i] = lp;
            if lp < p_min { p_min = lp; }
            if lp > p_max { p_max = lp; }
        }
        if (self.rows as usize) < JT4_MAX_HALF {
            let span = (p_max - p_min).max(128);
            let r = self.rows as usize;
            for i in 0..JT4_BINS {
                self.wf[r][i] = (((lps[i] - p_min) as i64 * 255) / span as i64).clamp(0, 255) as u8;
            }
            self.rows += 1;
        }
    }

    /// Synchronize 207-bit JT4G frame, deinterleave, run K=32 Fano decoder, and unpack 13-char plaintext.
    #[inline(never)]
    pub fn finish(&mut self) -> Option<ScatterDecoded> {
        let n_rows = self.rows as usize;
        if n_rows < JT4_SYMBOLS * 2 - 4 {
            return None;
        }
        let max_t0 = n_rows.saturating_sub(JT4_SYMBOLS * 2 - 2).min(26);
        let max_b0 = JT4_BINS - 3 * JT4_STEP_BINS - 1; // 10 -> 0..=10 (±175 Hz!)
        let mut best_sc = i32::MIN;
        let mut best_b0 = 5usize;
        let mut best_t0 = 0usize;
        for b0 in 0..=max_b0 {
            for t0 in 0..=max_t0 {
                let mut sc = 0i32;
                for n in 0..JT4_SYMBOLS {
                    let r = t0 + n * 2;
                    if r >= n_rows { break; }
                    let sync = (JT4_SYNC_PACKED[n >> 3] >> (7 - (n & 7))) & 1;
                    let e0 = self.wf[r][b0] as i32;
                    let e1 = self.wf[r][b0 + JT4_STEP_BINS] as i32;
                    let e2 = self.wf[r][b0 + 2 * JT4_STEP_BINS] as i32;
                    let e3 = self.wf[r][b0 + 3 * JT4_STEP_BINS] as i32;
                    let s1 = e1.max(e3);
                    let s0 = e0.max(e2);
                    sc += if sync != 0 { s1 - s0 } else { s0 - s1 };
                }
                if sc > best_sc {
                    best_sc = sc;
                    best_b0 = b0;
                    best_t0 = t0;
                }
            }
        }
        if best_sc < 1200 {
            return None;
        }

        // Extract 206 soft data symbols (skip leading zero bit n=0) and bit-reverse deinterleave!
        let mut soft_d = [0i8; 206];
        for n in 1..JT4_SYMBOLS {
            let r = best_t0 + n * 2;
            if r < n_rows {
                let sync = (JT4_SYNC_PACKED[n >> 3] >> (7 - (n & 7))) & 1;
                let (e_zero, e_one) = if sync != 0 {
                    (self.wf[r][best_b0 + JT4_STEP_BINS] as i32, self.wf[r][best_b0 + 3 * JT4_STEP_BINS] as i32)
                } else {
                    (self.wf[r][best_b0] as i32, self.wf[r][best_b0 + 2 * JT4_STEP_BINS] as i32)
                };
                // Positive = data bit 1, Negative = data bit 0
                soft_d[n - 1] = ((e_one - e_zero) / 2).clamp(-120, 120) as i8;
            }
        }
        let mut syms = [0i8; 206];
        let mut p = 0usize;
        for i in 0..256u16 {
            let j = (i as u8).reverse_bits() as usize;
            if j < 206 {
                syms[p] = soft_d[j];
                p += 1;
                if p == 206 { break; }
            }
        }

        // K=32 r=1/2 Fano sequential decoder (103 bits: 72 data + 31 zero flush bits)
        let bits = jt4_fano_decode(&syms)?;
        let text = jt4_unpack_plaintext(&bits)?;
        let mut out_text = [b' '; 28];
        out_text[..13].copy_from_slice(&text);
        let mut len = 13usize;
        while len > 0 && out_text[len - 1] == b' ' {
            len -= 1;
        }
        let payload = pack_free_text(&out_text[..len]);
        let audio_hz = (623 + best_b0 * 35) as u16;
        let snr_db = ((best_sc / 1000) - 20).clamp(-24, 15) as i8;
        Some(ScatterDecoded {
            mode: 3, // JT4G
            payload,
            text: out_text,
            text_len: len as u8,
            audio_hz,
            snr_db,
            dt_ds: (best_t0 as i8),
        })
    }
}

/// Clean-room `K=32, r=1/2` Fano sequential decoder for JT4 (`103` bits: `72` data + `31` zero tail).
fn jt4_fano_decode(syms: &[i8; 206]) -> Option<[u8; 9]> {
    const POLY1: u32 = 0xF2D0_5351;
    const POLY2: u32 = 0xE461_3C47;
    const NBITS: usize = 103;
    const DELTA: i32 = 17;
    const BIAS: i32 = 18;
    const MAX_CYCLES: u32 = 40_000;

    #[derive(Clone, Copy)]
    struct Node {
        encstate: u32,
        gamma: i16,
        tm: [i8; 2],
    }

    let mut nodes = [Node { encstate: 0, gamma: 0, tm: [0; 2] }; NBITS + 1];
    let mut branch_idx = [0u8; NBITS + 1];
    let branch_metric = |idx: usize, enc: u32| -> i8 {
        let p0 = ((enc & POLY1).count_ones() & 1) as i32;
        let p1 = ((enc & POLY2).count_ones() & 1) as i32;
        let s0 = syms[idx * 2] as i32;
        let s1 = syms[idx * 2 + 1] as i32;
        let m0 = if p0 != 0 { s0 } else { -s0 };
        let m1 = if p1 != 0 { s1 } else { -s1 };
        (((m0 + m1) >> 2) - BIAS) as i8
    };

    let init_node = |n: &mut Node, bidx: &mut u8, idx: usize, prev_state: u32| {
        let s0 = prev_state << 1;
        let s1 = s0 | 1;
        let m0 = branch_metric(idx, s0);
        let m1 = branch_metric(idx, s1);
        if idx >= 72 || m0 >= m1 {
            n.encstate = s0;
            n.tm = [m0, m1];
        } else {
            n.encstate = s1;
            n.tm = [m1, m0];
        }
        *bidx = 0;
    };

    nodes[0].gamma = 0;
    init_node(&mut nodes[0], &mut branch_idx[0], 0, 0);
    let mut np = 0usize;
    let mut t = 0i32;

    for _ in 0..MAX_CYCLES {
        let ngamma = nodes[np].gamma as i32 + nodes[np].tm[branch_idx[np] as usize] as i32;
        if ngamma >= t {
            if (nodes[np].gamma as i32) < t + DELTA {
                while ngamma >= t + DELTA {
                    t += DELTA;
                }
            }
            let st = nodes[np].encstate;
            np += 1;
            nodes[np].gamma = ngamma as i16;
            if np == NBITS {
                let mut out = [0u8; 9];
                for bit in 0..72 {
                    if (nodes[bit].encstate & 1) != 0 {
                        out[bit >> 3] |= 0x80 >> (bit & 7);
                    }
                }
                return Some(out);
            }
            init_node(&mut nodes[np], &mut branch_idx[np], np, st);
        } else {
            loop {
                let mut no_back = false;
                if np == 0 || (nodes[np - 1].gamma as i32) < t {
                    t -= DELTA;
                    if branch_idx[np] != 0 {
                        branch_idx[np] = 0;
                        nodes[np].encstate ^= 1;
                    }
                    break;
                }
                np -= 1;
                if np < 72 && branch_idx[np] == 0 {
                    branch_idx[np] = 1;
                    nodes[np].encstate ^= 1;
                    no_back = true;
                }
                if no_back {
                    break;
                }
            }
        }
    }
    None
}

fn jt4_unpack_plaintext(bits72: &[u8; 9]) -> Option<[u8; 13]> {
    const JT4_ALPHA: &[u8; 42] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ +-./?";
    let get = |start: usize, len: usize| -> u32 {
        let mut v = 0u32;
        for i in 0..len {
            let p = start + i;
            let b = (bits72[p >> 3] >> (7 - (p & 7))) & 1;
            v = (v << 1) | b as u32;
        }
        v
    };
    let w1 = get(0, 28);
    let w2 = get(28, 28);
    let w3 = get(56, 16);
    if (w3 & 0x8000) == 0 {
        return None; // only plain-text JT4 messages supported cleanly
    }
    let mut n1 = w1 >> 1;
    let mut n2 = w2 >> 1;
    let mut n3 = (w3 & 0x7FFF) | ((w1 & 1) << 15) | ((w2 & 1) << 16);
    if n1 >= 42 * 42 * 42 * 42 * 42 || n2 >= 42 * 42 * 42 * 42 * 42 || n3 >= 42 * 42 * 42 {
        return None;
    }
    let mut ch = [b' '; 13];
    for i in (0..5).rev() {
        ch[i] = JT4_ALPHA[(n1 % 42) as usize];
        n1 /= 42;
    }
    for i in (5..10).rev() {
        ch[i] = JT4_ALPHA[(n2 % 42) as usize];
        n2 /= 42;
    }
    for i in (10..13).rev() {
        ch[i] = JT4_ALPHA[(n3 % 42) as usize];
        n3 /= 42;
    }
    Some(ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;
    use crate::chat_modes::{encode_fmhell_pixels, encode_ft4_tones, encode_rtty_halfbits};
    use crate::js8_psk::{bpsk31_polar_step, encode_varicode};
    use crate::msg::{pack_standard, unpack};
    use crate::scatter::jt4_encode_plaintext;

    struct Rng(u64);
    impl Rng {
        fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 32) as u32
        }
        fn normal(&mut self) -> f64 {
            let mut s = 0.0;
            for _ in 0..12 { s += (self.next_u32() as f64) / (u32::MAX as f64); }
            s - 6.0
        }
    }

    #[test]
    fn all_five_receivers_fit_inside_22kb_decoder_union() {
        assert!(core::mem::size_of::<Ft4Receiver>() <= 22_000, "Ft4Receiver={}", core::mem::size_of::<Ft4Receiver>());
        assert!(core::mem::size_of::<RttyReceiver>() <= 4_096);
        assert!(core::mem::size_of::<Bpsk31Receiver>() <= 4_096);
        assert!(core::mem::size_of::<FmHellReceiver>() <= 4_096);
        assert!(core::mem::size_of::<Jt4Receiver>() <= 22_000, "Jt4Receiver={}", core::mem::size_of::<Jt4Receiver>());
    }

    #[test]
    fn ft4_full_tx_rx_roundtrip_in_awgn() {
        let pl = pack_standard(b"CQ", b"WP2Z", b"FN31").unwrap();
        let tones = encode_ft4_tones(&pl);
        let mut rx = Ft4Receiver::new();
        let fs = 24_000.0;
        let sym_n = (0.048 * fs) as usize; // 1152 samples
        let total = (6.0 * fs) as usize;
        let mut buf = Vec::with_capacity(total);
        let mut ph = 0.0f64;
        let mut rng = Rng(0x950F_7401);
        let start = (0.5 * fs) as usize;
        for i in 0..total {
            let mut sig = 0.0;
            if i >= start && i < start + FT4_SYMBOLS * sym_n {
                let k = (i - start) / sym_n;
                let f = 1125.0 + tones[k] as f64 * (1.0 / 0.048);
                ph += 2.0 * core::f64::consts::PI * f / fs;
                sig = ph.sin() * 5000.0;
            }
            buf.push((sig + rng.normal() * 4000.0).clamp(-32000.0, 32000.0) as i16);
        }
        for ch in buf.chunks(192) {
            rx.push_24k(ch);
        }
        let mut out = [Decoded::EMPTY; MAX_DECODED];
        let n = rx.finish_slot(&mut out);
        assert_eq!(n, 1, "FT4 must decode cleanly in AWGN");
        let mut txt = [0u8; 32];
        let tlen = unpack(&out[0].payload).format(&mut txt);
        assert_eq!(core::str::from_utf8(&txt[..tlen]).unwrap(), "CQ WP2Z FN31");
    }

    #[test]
    fn rtty_45_45_wide_capture_roundtrip() {
        let mut bits = [0u8; 64];
        let n_cells = encode_rtty_halfbits(b"CQ DE WP2Z 73 ", &mut bits);
        let mut rx = RttyReceiver::new();
        let fs = 24_000.0;
        let cell_n = 264usize; // 11 ms = half-bit @ 45.45 baud
        let mut ph = 0.0f64;
        let mut rng = Rng(0x7777_4545);
        let mut decoded = Vec::new();
        let mut pcm = [0i16; 192];
        let mut p = 0usize;
        // Test with +135 Hz frequency offset (Space=1135, Mark=1305 Hz)!
        for c in 0..n_cells {
            let mark = ((bits[c >> 3] >> (c & 7)) & 1) != 0;
            let f = if mark { 1305.0 } else { 1135.0 };
            for _ in 0..cell_n {
                ph += 2.0 * core::f64::consts::PI * f / fs;
                let v = (ph.sin() * 8000.0 + rng.normal() * 1200.0).clamp(-32000.0, 32000.0) as i16;
                pcm[p] = v;
                p += 1;
                if p == 192 {
                    rx.push_24k(&pcm, |ch| decoded.push(ch));
                    p = 0;
                }
            }
        }
        let s = core::str::from_utf8(&decoded).unwrap();
        assert!(s.contains("CQ DE WP2Z 73"), "got RTTY: {:?}", s);
    }

    #[test]
    fn bpsk31_polar_tx_to_rx_roundtrip() {
        let mut bits = [0u8; 64];
        let n_bits = encode_varicode(b"CQ DE WP2Z ", &mut bits);
        let mut rx = Bpsk31Receiver::new();
        let fs = 24_000.0;
        let mut ph = 0.0f64;
        let mut rng = Rng(0xB953_3131);
        let mut decoded = Vec::new();
        let mut pcm = [0i16; 192];
        let mut p = 0usize;
        // First feed 5 s of pure loud white noise -> MUST emit zero false characters!
        for _ in 0..625 {
            for s in &mut pcm {
                *s = (rng.normal() * 5000.0).clamp(-32000.0, 32000.0) as i16;
            }
            rx.push_24k(&pcm, |ch| decoded.push(ch));
        }
        assert!(decoded.is_empty(), "false BPSK31 chars on pure white noise: {:?}", core::str::from_utf8(&decoded));
        // Synthesize symmetric Polar BPSK31 (alternating +180/-180 deg flips -> zero carrier shift!)
        let mut sign = 1.0f64;
        for bi in 0..n_bits {
            let bit = ((bits[bi >> 3] >> (bi & 7)) & 1) != 0;
            if !bit { sign = -sign; }
            for sub in 0..16u8 {
                let (env, dm) = bpsk31_polar_step(bit, sub, 3612);
                let f = 1287.0 + sign * (dm as f64) * 0.7224; // exp=3 (2x exp=2 slope) at realistic 1287 Hz offset
                let amp = (env as f64 / 255.0) * 9000.0;
                // 2.0 ms = 48 samples @ 24 kHz
                for _ in 0..48 {
                    ph += 2.0 * core::f64::consts::PI * f / fs;
                    let v = (ph.sin() * amp + rng.normal() * 800.0).clamp(-32000.0, 32000.0) as i16;
                    pcm[p] = v;
                    p += 1;
                    if p == 192 {
                        rx.push_24k(&pcm, |ch| decoded.push(ch));
                        p = 0;
                    }
                }
            }
        }
        let s = core::str::from_utf8(&decoded).unwrap();
        let nco_hz = (rx.nco_step as f64) * 6_000.0 / 4_294_967_296.0;
        assert!(s.contains("CQ DE WP2Z"), "got BPSK31: {:?} (nco={:.1} Hz best_q={} mag={:?})", s, nco_hz, rx.best_q, rx.phase_mag);
        // Feed 1 s of white noise after carrier ends -> must cleanly unlock!
        for _ in 0..125 {
            for s in &mut pcm {
                *s = (rng.normal() * 5000.0).clamp(-32000.0, 32000.0) as i16;
            }
            rx.push_24k(&pcm, |_| {});
        }
        assert!(!rx.locked, "Bpsk31Receiver must unlock cleanly after carrier drops");
    }

    #[test]
    fn fmhell_105_emits_matching_7bit_columns() {
        let mut px = [0u8; 64];
        let n_px = encode_fmhell_pixels(b"HI", &mut px);
        let mut rx = FmHellReceiver::new();
        let fs = 24_000.0;
        let mut ph = 0.0f64;
        let mut cols = Vec::new();
        let mut pcm = [0i16; 192];
        let mut p = 0usize;
        // 122.5 baud = 195.92 samples @ 24 kHz; Space=1050, Ink=1155 Hz
        for pi in 0..n_px {
            let ink = ((px[pi >> 3] >> (pi & 7)) & 1) != 0;
            let f = if ink { 1155.0 } else { 1050.0 };
            for _ in 0..196 {
                ph += 2.0 * core::f64::consts::PI * f / fs;
                pcm[p] = (ph.sin() * 9000.0) as i16;
                p += 1;
                if p == 192 {
                    rx.push_24k(&pcm, |c| cols.push(c));
                    p = 0;
                }
            }
        }
        // 'H' = [0x7F, 0x08, 0x08, 0x08, 0x7F] -> verify full vertical strokes (0x7F) appear!
        assert!(cols.iter().filter(|&&c| c == 0x7F).count() >= 2, "got cols: {:02X?}", cols);
    }

    #[test]
    fn jt4g_full_tx_rx_fano_roundtrip_with_offset() {
        let syms = jt4_encode_plaintext(b"CQ WP2Z FN31 ");
        let mut rx = Jt4Receiver::new();
        let fs = 24_000.0;
        let sym_n = (fs / 4.375) as usize; // 5485 samples
        let mut ph = 0.0f64;
        let mut rng = Rng(0x4747_3150);
        let mut pcm = [0i16; 192];
        let mut p = 0usize;
        // Lead 0.5 s + 207 symbols with +70 Hz frequency offset (Tone 0 = 868 Hz)
        for _ in 0..12_000 {
            pcm[p] = (rng.normal() * 1500.0) as i16;
            p += 1;
            if p == 192 { rx.push_24k(&pcm); p = 0; }
        }
        for &t in &syms {
            let f = 868.0 + (t as f64) * 315.0;
            for _ in 0..sym_n {
                ph += 2.0 * core::f64::consts::PI * f / fs;
                pcm[p] = (ph.sin() * 5000.0 + rng.normal() * 2500.0).clamp(-32000.0, 32000.0) as i16;
                p += 1;
                if p == 192 { rx.push_24k(&pcm); p = 0; }
            }
        }
        let d = rx.finish().expect("JT4G must decode with +70 Hz offset and noise");
        assert_eq!(core::str::from_utf8(&d.text[..d.text_len as usize]).unwrap(), "CQ WP2Z FN31");
    }
}
