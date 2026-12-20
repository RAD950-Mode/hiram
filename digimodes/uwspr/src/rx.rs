//! Streaming `no_std` WSPR-2 receiver:
//! - Exact `1,500 Hz` complex quadrature mixer (`24,000 Hz / 16` exact 16-phase table)
//! - 2-stage decimation `24,000 Hz -> 375 Hz` (`CIC-2 ÷16 -> 1,500 Hz`, then 15-tap symmetric FIR `÷4 -> 375 Hz`)
//! - 256-point Sine-windowed complex FFT = **exact `1.46484375 Hz/bin`** (exact WSPR tone spacing!)
//! - Half-symbol hop = `128` complex samples (`341.333 ms`), `336` half-symbol rows × `160` bins (`1,383..1,617 Hz`, `234 Hz` wide)
//! - Packed 3-bit non-linearly companded waterfall (`20,160 B`), total struct `<= 21,864 B` (zero extra RAM in Ferrite's `Decoder` union!)
//! - End-of-slot zero-mean 162-symbol WSPR Sync search + half-bin (`+0.73 Hz`) + crystal drift (`±2` bins/2min)
//!   refinement + Fano sequential decoder + re-encode consistency check + 2-pass Signal Subtraction (SIC).

use core::mem::ManuallyDrop;
use crate::fano::{decode_fano, FanoScratch, N_SYMBOLS};
use crate::{deinterleave, unpack_wspr, WsprMsg, SYNC};
use udsp::fft::cfft;
use udsp::log::log2_q8;

pub const INPUT_RATE_HZ: u32 = 24_000;
pub const BASEBAND_RATE_HZ: u32 = 375; // 24,000 / 64 -> 256 samples/sym = exact 1.46484375 Hz/bin!
pub const FFT_N: usize = 256;
pub const HALF_SYM: usize = 128; // 128 complex samples = 341.333 ms

/// Number of `1.46484375 Hz` bins centered on `1,500.0 Hz`: `152` bins = `222.7 Hz` (`1,388.7..1,611.3 Hz`,
/// covering the full 200 Hz WSPR-2 subband with ±11.3 Hz margin while freeing 1 KB for 6-slot persistence).
pub const N_BINS: usize = 152;
/// Bin index corresponding to `1,500.0 Hz` (`DC` of the complex baseband).
pub const CENTER_BIN: usize = N_BINS / 2; // 76
/// Number of `341.333 ms` half-symbol rows: `336` rows = `114.69 s` (`162` symbols = `324` half-sym + `12` DT margin).
pub const N_ROWS: usize = 336;
const WF_CELLS: usize = N_ROWS * N_BINS; // 51,072 cells
const WF_BYTES: usize = (WF_CELLS * 3).div_ceil(8); // 19,152 bytes

pub const MAX_DECODED: usize = 8;
const PERSIST_CAP: usize = 6;

/// Compact 166-byte multi-slot soft LLR accumulator for weak repeating WSPR-2 beacons (`-27..-31 dB`).
#[derive(Clone, Copy)]
struct WsprPersistEntry {
    llr: [i8; N_SYMBOLS],
    mid_hp: u16,
    start_row: u8,
    /// `bits 0..3 = count (0=empty, 1..4)`, `bits 3..6 = age in slots (0..5)`.
    flags: u8,
}

impl WsprPersistEntry {
    const EMPTY: Self = Self { llr: [0; N_SYMBOLS], mid_hp: 0, start_row: 0, flags: 0 };
    #[inline] fn count(&self) -> u8 { self.flags & 7 }
    #[inline] fn age(&self) -> u8 { (self.flags >> 3) & 7 }
    #[inline] fn set_meta(&mut self, count: u8, age: u8) {
        self.flags = (count.min(4) & 7) | ((age.min(7) & 7) << 3);
    }
}

/// Exact 16-phase `cos(2*pi*k/16)` in Q15 for the `1,500 Hz` quadrature mixer at `24,000 Hz`.
/// `sin(2*pi*k/16) = COS16[(k + 12) & 15]`.
static COS16: [i16; 16] = [
    32767, 30274, 23170, 12540, 0, -12540, -23170, -30274,
    -32767, -30274, -23170, -12540, 0, 12540, 23170, 30274,
];

/// 15-tap linear-phase lowpass FIR (`÷4` decimator from `1,500 Hz -> 375 Hz`), cutoff ~135 Hz,
/// > 52 dB stopband attenuation above 240 Hz; Q15 coefficients sum to `32,768`.
static FIR15: [i16; 15] = [
    -287, -470, 0, 1344, 3447, 5672, 7329, 7958,
    7329, 5672, 3447, 1344, 0, -470, -287,
];

/// Inverse companding centroids (in `0.376 dB` units) matching `on_half_symbol`'s 3-bit quantizer.
static Q_DB: [i32; 8] = [0, 4, 9, 13, 18, 24, 31, 39];

/// One decoded WSPR-2 spot from a 2-minute UTC slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub msg: WsprMsg,
    /// Audio frequency in tenths of Hz above USB dial (`13828..16172` = `1,382.8..1,617.2 Hz`).
    pub audio_dhz: u16,
    /// Estimated time offset relative to nominal `+1.0 s` WSPR start, in tenths of a second (`-15..+35`).
    pub dt_ds: i8,
    /// Estimated SNR in dB (`-30..+10`, 2500 Hz reference).
    pub snr_db: i8,
    /// Estimated frequency drift over the 2-minute slot in Hz (`-10..+10`).
    pub drift_hz: i8,
}

impl Decoded {
    pub const EMPTY: Self = Self {
        msg: WsprMsg::EMPTY,
        audio_dhz: 15_000,
        dt_ds: 0,
        snr_db: -30,
        drift_hz: 0,
    };
}

/// 2-stage complex baseband decimator (`24,000 Hz -> 375 Hz`, `÷64`):
/// Stage 1: CIC-2 `÷16` (`24 kHz -> 1,500 Hz`, `-0.13 dB` droop at `±100 Hz`),
/// Stage 2: 15-tap FIR `÷4` (`1,500 Hz -> 375 Hz`, flat across `±110 Hz`).
struct ComplexDecim {
    phase: u8,
    cic_cnt: u8,
    fir_cnt: u8,
    fir_pos: u8,
    int1_i: i32,
    int1_q: i32,
    int2_i: i32,
    int2_q: i32,
    c1_i: i32,
    c1_q: i32,
    c2_i: i32,
    c2_q: i32,
    hist_i: [i16; 15],
    hist_q: [i16; 15],
}

impl ComplexDecim {
    const fn new() -> Self {
        Self {
            phase: 0,
            cic_cnt: 0,
            fir_cnt: 0,
            fir_pos: 0,
            int1_i: 0,
            int1_q: 0,
            int2_i: 0,
            int2_q: 0,
            c1_i: 0,
            c1_q: 0,
            c2_i: 0,
            c2_q: 0,
            hist_i: [0; 15],
            hist_q: [0; 15],
        }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    #[inline]
    fn push(&mut self, s: i16) -> Option<(i16, i16)> {
        let p = self.phase as usize;
        self.phase = (self.phase + 1) & 15;
        // Complex down-mix by exp(-j * 2*pi * 1500/24000 * n): cos = COS16[p], -sin = -COS16[(p+12)&15]
        let c = COS16[p] as i32;
        let sn = COS16[(p + 12) & 15] as i32;
        let xi = (s as i32 * c) >> 15;
        let xq = -(s as i32 * sn) >> 15;

        // CIC-2 integrators (wrapping i32)
        self.int1_i = self.int1_i.wrapping_add(xi);
        self.int1_q = self.int1_q.wrapping_add(xq);
        self.int2_i = self.int2_i.wrapping_add(self.int1_i);
        self.int2_q = self.int2_q.wrapping_add(self.int1_q);

        self.cic_cnt += 1;
        if self.cic_cnt < 16 {
            return None;
        }
        self.cic_cnt = 0;

        // CIC-2 combs (DC gain = 16^2 = 256 -> shift right 8)
        let d1_i = self.int2_i.wrapping_sub(self.c1_i);
        let d1_q = self.int2_q.wrapping_sub(self.c1_q);
        self.c1_i = self.int2_i;
        self.c1_q = self.int2_q;
        let d2_i = d1_i.wrapping_sub(self.c2_i);
        let d2_q = d1_q.wrapping_sub(self.c2_q);
        self.c2_i = d1_i;
        self.c2_q = d1_q;

        // Scale ×2 for mixer 0.5x amplitude -> `>> 7`
        let yi = (d2_i >> 7).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let yq = (d2_q >> 7).clamp(i16::MIN as i32, i16::MAX as i32) as i16;

        let fp = self.fir_pos as usize;
        self.hist_i[fp] = yi;
        self.hist_q[fp] = yq;
        self.fir_pos = if fp == 14 { 0 } else { (fp + 1) as u8 };

        self.fir_cnt += 1;
        if self.fir_cnt < 4 {
            return None;
        }
        self.fir_cnt = 0;

        let mut acc_i = 0i32;
        let mut acc_q = 0i32;
        let mut idx = fp;
        for &tap in &FIR15 {
            let t = tap as i32;
            acc_i += self.hist_i[idx] as i32 * t;
            acc_q += self.hist_q[idx] as i32 * t;
            idx = if idx == 0 { 14 } else { idx - 1 };
        }
        let oi = ((acc_i + (1 << 14)) >> 15).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let oq = ((acc_q + (1 << 14)) >> 15).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        Some((oi, oq))
    }
}

/// Shared scratchpad between streaming `iq_ring` (`1,024 B`) and end-of-slot `FanoScratch` (`1,312 B`).
union IqOrFano {
    /// Interleaved `[re0, im0, re1, im1, ...]` ring buffer of 256 complex baseband samples (`1,024 B`).
    iq_ring: [i16; FFT_N * 2],
    fano: ManuallyDrop<FanoScratch>,
}

pub struct WsprReceiver {
    decim: ComplexDecim,
    iq_fano: IqOrFano,
    iq_pos: u16,
    sample_count: u32,
    rows: u16,
    wf_col: [u8; 12],
    wf_ready: bool,
    cur: [u8; N_BINS],
    /// Packed 3-bit unsigned waterfall (`336 * 152` cells = `19,152 B` + `8 B` tail pad for branchless u64 reads).
    wf: [u8; WF_BYTES + 8],
    /// 6-entry multi-slot soft LLR persistence (`996 B`) for assembling weak repeating WSPR-2 beacons across 2-min slots.
    persist: [WsprPersistEntry; PERSIST_CAP],
    last_band_tag: u8,
}

const _: () = assert!(core::mem::size_of::<WsprReceiver>() <= 21_864);

impl WsprReceiver {
    pub const fn new() -> Self {
        Self {
            decim: ComplexDecim::new(),
            iq_fano: IqOrFano { iq_ring: [0; FFT_N * 2] },
            iq_pos: 0,
            sample_count: 0,
            rows: 0,
            wf_col: [0; 12],
            wf_ready: false,
            cur: [0; N_BINS],
            wf: [0; WF_BYTES + 8],
            persist: [WsprPersistEntry::EMPTY; PERSIST_CAP],
            last_band_tag: 0,
        }
    }

    /// Zero-initialize in-place without a large stack temporary.
    ///
    /// # Safety
    /// `dst` must be valid for writes and properly aligned for `WsprReceiver`.
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst, 0, 1);
    }

    /// Clear current-slot streaming capture state (preserves multi-slot LLR persistence across slots on the same band).
    pub fn reset(&mut self) {
        self.decim.reset();
        unsafe { self.iq_fano.iq_ring.fill(0) };
        self.iq_pos = 0;
        self.sample_count = 0;
        self.rows = 0;
        self.wf_ready = false;
    }

    /// Clear all persistent multi-slot soft LLR accumulators (called automatically on band change).
    pub fn clear_persist(&mut self) {
        for e in &mut self.persist {
            e.flags = 0;
        }
    }

    pub fn take_wf_col(&mut self) -> Option<[u8; 12]> {
        if self.wf_ready {
            self.wf_ready = false;
            Some(self.wf_col)
        } else {
            None
        }
    }

    pub fn rows_captured(&self) -> u16 {
        self.rows
    }

    #[inline(always)]
    fn set_cell(&mut self, row: usize, bin: usize, val: u8) {
        let v = (val & 0x07) as u16;
        let bit_pos = (row * N_BINS + bin) * 3;
        let byte_i = bit_pos >> 3;
        let shift = bit_pos & 7;
        let mask_lo = !(0x07u16 << shift) as u8;
        self.wf[byte_i] = (self.wf[byte_i] & mask_lo) | ((v << shift) as u8);
        if shift > 5 {
            let mask_hi = !(0x07u16 >> (8 - shift)) as u8;
            self.wf[byte_i + 1] = (self.wf[byte_i + 1] & mask_hi) | ((v >> (8 - shift)) as u8);
        }
    }

    /// Load 6 consecutive 3-bit packed waterfall cells `[bin..bin+6]` as a packed 18-bit `u32`.
    #[inline(always)]
    fn raw_6(&self, row: usize, bin: usize) -> u32 {
        let bit_pos = (row * N_BINS + bin) * 3;
        let byte_i = bit_pos >> 3;
        let shift = bit_pos & 7;
        let b = &self.wf[byte_i..byte_i + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]) >> shift
    }

    /// Unpack 5 consecutive 3-bit cells `[bin..bin+5]` in one u32 load + shift.
    #[inline(always)]
    fn get_5_qdb(&self, row: usize, bin: usize) -> [i32; 5] {
        let raw = self.raw_6(row, bin);
        [
            Q_DB[(raw & 7) as usize],
            Q_DB[((raw >> 3) & 7) as usize],
            Q_DB[((raw >> 6) & 7) as usize],
            Q_DB[((raw >> 9) & 7) as usize],
            Q_DB[((raw >> 12) & 7) as usize],
        ]
    }

    /// Unpack 6 consecutive 3-bit cells `[bin..bin+6]` in one u32 load + shift (18 bits + <=7 shift <= 25 bits).
    #[inline(always)]
    fn get_6_qdb(&self, row: usize, bin: usize) -> [i32; 6] {
        let raw = self.raw_6(row, bin);
        [
            Q_DB[(raw & 7) as usize],
            Q_DB[((raw >> 3) & 7) as usize],
            Q_DB[((raw >> 6) & 7) as usize],
            Q_DB[((raw >> 9) & 7) as usize],
            Q_DB[((raw >> 12) & 7) as usize],
            Q_DB[((raw >> 15) & 7) as usize],
        ]
    }

    /// Feed a block of `24 kHz` signed 16-bit audio samples from Si4732 USB RX.
    pub fn push_24k(&mut self, samples: &[i16]) {
        for &s in samples {
            if let Some((re, im)) = self.decim.push(s) {
                let p = self.iq_pos as usize;
                unsafe {
                    self.iq_fano.iq_ring[2 * p] = re;
                    self.iq_fano.iq_ring[2 * p + 1] = im;
                }
                self.iq_pos = if p + 1 == FFT_N { 0 } else { (p + 1) as u16 };
                self.sample_count = self.sample_count.wrapping_add(1);
                if self.sample_count >= FFT_N as u32 && (self.sample_count - FFT_N as u32) % HALF_SYM as u32 == 0 {
                    let step = ((self.sample_count - FFT_N as u32) / HALF_SYM as u32) as usize;
                    // Safety auto-reset if >125 s elapse without an external WsprFinish/WsprReset
                    // so the receiver and waterfall can never permanently wedge.
                    if step >= N_ROWS + 32 {
                        self.reset();
                    }
                    let row = self.rows as usize;
                    if row < N_ROWS {
                        self.on_half_symbol(row, row);
                        self.rows += 1;
                    } else if (step & 1) == 0 {
                        // Keep live panafall flowing past 114.7 s without overwriting the
                        // captured 336-row decode spectrogram awaiting WsprFinish.
                        self.on_half_symbol(N_ROWS, step);
                    }
                }
            }
        }
    }

    #[inline(never)]
    fn on_half_symbol(&mut self, row: usize, wf_step: usize) {
        // 256-pt Sine-windowed complex FFT (`1.46484375 Hz/bin`) on small 1 KB stack buffer
        let mut z = [0i16; FFT_N * 2];
        let ring = unsafe { &self.iq_fano.iq_ring };
        let mut idx = self.iq_pos as usize;
        for i in 0..FFT_N {
            // sin(pi * i / 256): trig period 4096 = 2*pi -> index i * 8
            let (_, w) = udsp::trig::cos_sin(i * 8);
            let w = w.max(0);
            z[2 * i] = ((ring[2 * idx] as i32 * w) >> 15) as i16;
            z[2 * i + 1] = ((ring[2 * idx + 1] as i32 * w) >> 15) as i16;
            idx = if idx + 1 == FFT_N { 0 } else { idx + 1 };
        }
        let shift = cfft(&mut z, FFT_N);

        let mut hist = [0u16; 32];
        for b in 0..N_BINS {
            // Map centered bin b (0..160) -> FFT bin ((b - 80) mod 256)
            let k = (b + FFT_N - CENTER_BIN) & (FFT_N - 1);
            let re = z[2 * k] as i64;
            let im = z[2 * k + 1] as i64;
            let pwr = (re * re + im * im).max(1) as u64;
            let lp = (log2_q8(pwr) + ((2 * shift as i32 - 14) << 8)) >> 5;
            let v = lp.clamp(0, 255) as u8;
            self.cur[b] = v;
            hist[(v >> 3) as usize] += 1;
        }

        // Median noise floor across the 234 Hz passband
        let target = N_BINS / 2;
        let mut seen = 0usize;
        let mut floor = 0i32;
        for (bin, &cnt) in hist.iter().enumerate() {
            seen += cnt as usize;
            if seen >= target {
                floor = (bin * 8 + 4) as i32;
                break;
            }
        }
        // Non-linear 3-bit companding with local-peak top-down guard:
        // - Weak/moderate signals (`lpk - floor <= 35`): pure noise-floor companding (`0.376 dB` resolution at `-26 dB`).
        // - Strong local/bench signals (`+15..+60 dB`): top-down ceiling relative to the local `±3`-bin peak prevents
        //   all 4 adjacent WSPR tone bins from clipping to `q=7`, while leaving distant weak DX spots untouched.
        if row < N_ROWS {
            for b in 0..N_BINS {
                let lo = b.saturating_sub(3);
                let hi = (b + 3).min(N_BINS - 1);
                let mut lpk = self.cur[b];
                for &v in &self.cur[lo..=hi] {
                    if v > lpk {
                        lpk = v;
                    }
                }
                let d = self.cur[b] as i32 - floor;
                let q_weak: u8 = if d < -2 {
                    0
                } else if d < 4 {
                    1
                } else if d < 8 {
                    2
                } else if d < 12 {
                    3
                } else if d < 17 {
                    4
                } else if d < 23 {
                    5
                } else if d < 31 {
                    6
                } else {
                    7
                };
                let q = if lpk as i32 - floor > 35 {
                    let below = (lpk - self.cur[b]) as i32;
                    let q_top: u8 = if below <= 4 {
                        7
                    } else if below <= 12 {
                        6
                    } else if below <= 22 {
                        5
                    } else if below <= 34 {
                        4
                    } else if below <= 50 {
                        3
                    } else if below <= 70 {
                        2
                    } else if below <= 95 {
                        1
                    } else {
                        0
                    };
                    q_weak.min(q_top)
                } else {
                    q_weak
                };
                self.set_cell(row, b, q);
            }
        }

        // Emit a 24-bin panafall column every 2 half-symbols (~683 ms)
        if (wf_step & 1) == 0 {
            let mut col = [0u8; 12];
            for r in 0..24usize {
                let lo = r * N_BINS / 24;
                let hi = ((r + 1) * N_BINS / 24).max(lo + 1);
                let mut pk = 0u8;
                for &v in &self.cur[lo..hi] {
                    if v > pk {
                        pk = v;
                    }
                }
                let lvl = (((pk as i32 - floor + 2).max(0) * 15) / 48).clamp(0, 15) as u8;
                if (r & 1) == 0 {
                    col[r >> 1] = lvl;
                } else {
                    col[r >> 1] |= lvl << 4;
                }
            }
            self.wf_col = col;
            self.wf_ready = true;
        }
    }

    /// Branchless, division-free round-to-nearest frequency bin offset at symbol `k` for linear `drift_bins`.
    #[inline(always)]
    fn drift_off(drift_bins: i32, k: usize) -> i32 {
        ((drift_bins * (k as i32 - 81) * 405) + 32_768) >> 16
    }

    /// Zero-mean 162-symbol WSPR Sync correlation score at `(start_row, f0, drift_bins)`,
    /// returning `(best_score, is_half_bin)`. When `check_half` is false, skips the half-bin
    /// accumulator for fast multi-drift coarse scanning.
    fn sync_score(&self, start_row: usize, f0: usize, drift_bins: i32, check_half: bool) -> (i32, bool) {
        if start_row + (N_SYMBOLS - 1) * 2 >= N_ROWS {
            return (i32::MIN, false);
        }
        let mut s0_1 = 0i32;
        let mut s0_0 = 0i32;
        let mut sh_1 = 0i32;
        let mut sh_0 = 0i32;
        let can_half = check_half && f0 + 4 < N_BINS;

        for (k, &sync_bit) in SYNC.iter().enumerate() {
            let r = start_row + (k << 1);
            let bf = if drift_bins == 0 {
                f0
            } else {
                (f0 as i32 + Self::drift_off(drift_bins, k)).clamp(0, (N_BINS - 5) as i32) as usize
            };
            let raw = self.raw_6(r, bf);
            let c0 = Q_DB[(raw & 7) as usize];
            let c1 = Q_DB[((raw >> 3) & 7) as usize];
            let c2 = Q_DB[((raw >> 6) & 7) as usize];
            let c3 = Q_DB[((raw >> 9) & 7) as usize];
            let diff0 = (c1 + c3) - (c0 + c2);
            if sync_bit != 0 {
                s0_1 += diff0;
            } else {
                s0_0 -= diff0;
            }
            if can_half {
                let c4 = Q_DB[((raw >> 12) & 7) as usize];
                let p0 = c0 + c1;
                let p1 = c1 + c2;
                let p2 = c2 + c3;
                let p3 = c3 + c4;
                let diff_h = p1.max(p3) - p0.max(p2);
                if sync_bit != 0 {
                    sh_1 += diff_h;
                } else {
                    sh_0 -= diff_h;
                }
            }
        }
        // Balance 63 sync-1 symbols vs 99 sync-0 symbols (`s_1 * 99 + s_0 * 63` -> zero DC bias!)
        let sc0 = (s0_1 * 99 + s0_0 * 63) >> 6;
        if can_half {
            let sch = (sh_1 * 99 + sh_0 * 63) >> 7;
            if sch > sc0 {
                return (sch, true);
            }
        }
        (sc0, false)
    }

    fn tone_energies(&self, row: usize, hp: u16) -> [i32; 4] {
        let bf = ((hp as usize) >> 1).min(N_BINS - 5);
        let c = self.get_5_qdb(row, bf);
        if (hp & 1) != 0 {
            [c[0] + c[1], c[1] + c[2], c[2] + c[3], c[3] + c[4]]
        } else {
            [c[0] * 2, c[1] * 2, c[2] * 2, c[3] * 2]
        }
    }

    /// Extract 162 deinterleaved soft LLRs along a per-symbol half-bin trajectory `half_pos[k]`
    /// (where `half_pos = bin * 2 + is_half`), and return `(ok, contrast)` helper for tone verification.
    fn extract_llrs_curve(&self, start_row: usize, half_pos: &[u16; N_SYMBOLS], deint: &mut [i8; N_SYMBOLS]) {
        let mut raw = [0i32; N_SYMBOLS];
        let mut sum_abs = 0i32;
        for (k, &sync_bit) in SYNC.iter().enumerate() {
            let s = self.tone_energies(start_row + (k << 1), half_pos[k]);
            let v = (s[2 + sync_bit as usize] - s[sync_bit as usize]).clamp(-120, 120);
            raw[k] = v;
            sum_abs += v.abs();
        }
        let den = sum_abs.max(1);
        let mut norm = [0i8; N_SYMBOLS];
        for k in 0..N_SYMBOLS {
            norm[k] = ((raw[k] * (28 * N_SYMBOLS as i32)) / den).clamp(-100, 100) as i8;
        }
        deinterleave(&norm, deint);
    }

    /// Verify a Fano-decoded candidate along a per-symbol half-bin trajectory `half_pos[k]`.
    fn verify_tones_curve(&self, start_row: usize, half_pos: &[u16; N_SYMBOLS], tones: &[u8; N_SYMBOLS]) -> (bool, i32) {
        let mut hits = 0i32;
        let mut contrast = 0i32;
        for (k, &tone) in tones.iter().enumerate() {
            let s = self.tone_energies(start_row + (k << 1), half_pos[k]);
            let sig = s[tone as usize];
            let avg_other = (s[0] + s[1] + s[2] + s[3] - sig) / 3;
            contrast += sig - avg_other;
            if sig >= s[0] && sig >= s[1] && sig >= s[2] && sig >= s[3] && sig > avg_other {
                hits += 1;
            }
        }
        (hits >= 72 && contrast >= 600, contrast)
    }

    /// Attenuate a decoded WSPR signal along `half_pos[k]` in `wf` (SIC) so weaker spots decode on Pass 2.
    fn subtract_curve(&mut self, start_row: usize, half_pos: &[u16; N_SYMBOLS], tones: &[u8; N_SYMBOLS]) {
        for (k, &tone) in tones.iter().enumerate() {
            let r = start_row + (k << 1);
            let hp = half_pos[k] as usize;
            let b = (hp >> 1).min(N_BINS - 5) + tone as usize;
            let half = (hp & 1) != 0;
            for dr in 0..=1usize {
                if r + dr < N_ROWS && b < N_BINS {
                    self.set_cell(r + dr, b, 1);
                    if half && b + 1 < N_BINS {
                        self.set_cell(r + dr, b + 1, 1);
                    }
                }
            }
        }
    }

    /// 9-segment half-bin Anti-Alias Viterbi SYNC tracker (`±6` half-bins = `±4.4 Hz` S-curve wander at `0.73 Hz` precision!).
    /// Combines zero-mean SYNC correlation with an in-band vs flanking-bin envelope term (`in_pk - out_bg`) to
    /// prevent `+2`-tone parity aliasing on real un-TCXO'd 10m crystals.
    #[inline(never)]
    fn track_sync_curve(
        &self,
        start_row: usize,
        base_half: i32,
        drift_bins: i32,
        out: &mut [u16; N_SYMBOLS],
    ) {
        const N_SEG: usize = 9; // 9 × 18 = 162 symbols (12.3 s/seg)
        const H_MIN: i32 = -6;
        const H_MAX: i32 = 6;
        const N_ST: usize = (H_MAX - H_MIN + 1) as usize; // 13 half-bin states

        let mut dp_prev = [i32::MIN / 4; N_ST];
        let mut dp_cur = [i32::MIN / 4; N_ST];
        let mut back = [[0u8; N_ST]; N_SEG];
        let max_hp = ((N_BINS - 5) * 2) as i32;

        for seg in 0..N_SEG {
            let k0 = seg * 18;
            let k1 = k0 + 18;
            for st in 0..N_ST {
                let extra_h = H_MIN + st as i32;
                let mut s1 = 0i32;
                let mut s0 = 0i32;
                let mut env = 0i32;
                for k in k0..k1 {
                    let r = start_row + (k << 1);
                    let hp = (base_half + Self::drift_off(drift_bins, k) * 2 + extra_h).clamp(2, max_hp);
                    let bf = (hp >> 1) as usize;
                    let half = (hp & 1) != 0;
                    // Single u32 load of `[bf-1, bf, bf+1, bf+2, bf+3, bf+4]`!
                    let g = self.get_6_qdb(r, bf - 1);
                    let (diff, in_pk, out_bg) = if half {
                        let p0 = g[1] + g[2];
                        let p1 = g[2] + g[3];
                        let p2 = g[3] + g[4];
                        let p3 = g[4] + g[5];
                        ((p1.max(p3) - p0.max(p2)) >> 1, p0.max(p1).max(p2).max(p3) >> 1, (g[0] + g[5]) >> 1)
                    } else {
                        ((g[2] + g[4]) - (g[1] + g[3]), g[1].max(g[2]).max(g[3]).max(g[4]), (g[0] + g[5]) >> 1)
                    };
                    if SYNC[k] != 0 {
                        s1 += diff;
                    } else {
                        s0 -= diff;
                    }
                    env += in_pk - out_bg;
                }
                let emit = ((s1 * 99 + s0 * 63) >> 6) + (env * 3) / 2;
                if seg == 0 {
                    dp_cur[st] = emit - extra_h.abs() * 6;
                } else {
                    let mut best_v = i32::MIN / 4;
                    let mut best_p = st;
                    for prev in 0..N_ST {
                        let step = (st as i32 - prev as i32).abs();
                        if step > 4 {
                            continue;
                        }
                        let v = dp_prev[prev] + emit - step * 10;
                        if v > best_v {
                            best_v = v;
                            best_p = prev;
                        }
                    }
                    dp_cur[st] = best_v;
                    back[seg][st] = best_p as u8;
                }
            }
            dp_prev = dp_cur;
        }

        let mut best_end = 6usize;
        let mut best_v = i32::MIN;
        for st in 0..N_ST {
            if dp_prev[st] > best_v {
                best_v = dp_prev[st];
                best_end = st;
            }
        }
        let mut seg_h = [0i32; N_SEG];
        let mut cur = best_end;
        for seg in (0..N_SEG).rev() {
            seg_h[seg] = H_MIN + cur as i32;
            cur = back[seg][cur] as usize;
        }
        for k in 0..N_SYMBOLS {
            let extra_h = if k <= 9 {
                seg_h[0]
            } else if k >= 153 {
                seg_h[N_SEG - 1]
            } else {
                let u = k - 9;
                let s = u / 18;
                let rem = (u % 18) as i32;
                let num = seg_h[s] * (18 - rem) + seg_h[s + 1] * rem;
                (num + if num >= 0 { 9 } else { -9 }) / 18
            };
            out[k] = (base_half + Self::drift_off(drift_bins, k) * 2 + extra_h).clamp(0, max_hp) as u16;
        }
    }

    #[inline(never)]
    fn try_fano_curve(
        &mut self,
        start_row: usize,
        half_pos: &[u16; N_SYMBOLS],
        deint: &mut [i8; N_SYMBOLS],
        tones_out: &mut [u8; N_SYMBOLS],
    ) -> Option<(WsprMsg, i32)> {
        self.extract_llrs_curve(start_row, half_pos, deint);
        let fano = unsafe { &mut *self.iq_fano.fano };
        let (bits50, _metric) = decode_fano(deint, fano, 20, 14, 18_000)?;
        // Unbiased on-the-fly check on the 62 independent zero-tail coded bits (`deint[100..162]`, 0 B stack array!)
        let mut state: u32 = 0;
        let mut tail_matches = 0i32;
        let mut tail_dot = 0i32;
        let mut tail_abs = 0i32;
        for b in 0..81usize {
            let in_bit = if b < 50 { ((bits50 >> (49 - b)) & 1) as u32 } else { 0 };
            state = (state << 1) | in_bit;
            if b >= 50 {
                let p0 = (state & crate::fano::G0).count_ones() & 1;
                let p1 = (state & crate::fano::G1).count_ones() & 1;
                for (k, p) in [(b * 2, p0), (b * 2 + 1, p1)] {
                    let s = deint[k] as i32;
                    let signed = if p != 0 { s } else { -s };
                    if signed > 0 {
                        tail_matches += 1;
                    }
                    tail_dot += signed;
                    tail_abs += s.abs();
                }
            }
        }
        if tail_matches < 43 || tail_dot * 100 < tail_abs.max(1) * 38 {
            return None;
        }
        let msg = unpack_wspr(bits50)?;
        crate::encode_tones_into(bits50, tones_out);
        let (ok, contrast) = self.verify_tones_curve(start_row, half_pos, tones_out);
        if ok {
            Some((msg, contrast))
        } else {
            None
        }
    }

    /// Combine an undecoded weak candidate's soft LLRs (`deint`) with a matching persistent entry
    /// from prior 2-minute slots on the same band (within ±1.5 Hz and ±0.68 s), run Fano + strict
    /// 62-bit zero-tail + 162-symbol dot-product verification, or store/update the accumulator.
    #[inline(never)]
    fn try_persist_combine(
        &mut self,
        start_row: usize,
        mid_hp: u16,
        deint: &[i8; N_SYMBOLS],
        tones_out: &mut [u8; N_SYMBOLS],
        allow_insert: bool,
    ) -> Option<(WsprMsg, i8)> {
        let mut match_idx: Option<usize> = None;
        for (i, e) in self.persist.iter().enumerate() {
            if e.count() > 0
                && e.mid_hp.abs_diff(mid_hp) <= 2
                && e.start_row.abs_diff(start_row as u8) <= 2
            {
                match_idx = Some(i);
                break;
            }
        }

        if let Some(idx) = match_idx {
            let cnt = self.persist[idx].count() as i32;
            let mut sum = [0i32; N_SYMBOLS];
            let mut sum_abs = 0i32;
            for k in 0..N_SYMBOLS {
                let v = self.persist[idx].llr[k] as i32 * cnt + deint[k] as i32;
                sum[k] = v;
                sum_abs += v.abs();
            }
            let den = sum_abs.max(1);
            let mut comb = [0i8; N_SYMBOLS];
            for k in 0..N_SYMBOLS {
                comb[k] = ((sum[k] * (28 * N_SYMBOLS as i32)) / den).clamp(-100, 100) as i8;
            }

            let fano = unsafe { &mut *self.iq_fano.fano };
            if let Some((bits50, _metric)) = decode_fano(&comb, fano, 20, 14, 18_000) {
                let mut state: u32 = 0;
                let mut tail_matches = 0i32;
                let mut tail_dot = 0i32;
                let mut tail_abs = 0i32;
                let mut all_matches = 0i32;
                let mut all_dot = 0i32;
                let mut all_abs = 0i32;
                for b in 0..81usize {
                    let in_bit = if b < 50 { ((bits50 >> (49 - b)) & 1) as u32 } else { 0 };
                    state = (state << 1) | in_bit;
                    let p0 = (state & crate::fano::G0).count_ones() & 1;
                    let p1 = (state & crate::fano::G1).count_ones() & 1;
                    for (k, p) in [(b * 2, p0), (b * 2 + 1, p1)] {
                        let s = comb[k] as i32;
                        let signed = if p != 0 { s } else { -s };
                        if signed > 0 {
                            all_matches += 1;
                            if b >= 50 {
                                tail_matches += 1;
                            }
                        }
                        all_dot += signed;
                        all_abs += s.abs();
                        if b >= 50 {
                            tail_dot += signed;
                            tail_abs += s.abs();
                        }
                    }
                }
                if tail_matches >= 44
                    && tail_dot * 100 >= tail_abs.max(1) * 40
                    && all_matches >= 114
                    && all_dot * 100 >= all_abs.max(1) * 36
                {
                    if let Some(msg) = unpack_wspr(bits50) {
                        crate::encode_tones_into(bits50, tones_out);
                        self.persist[idx].flags = 0;
                        let snr_db = (-31 + (all_dot / 500)).clamp(-32, -20) as i8;
                        return Some((msg, snr_db));
                    }
                }
            }

            // Not yet decoded: update running LLR accumulator (up to 4 slots deep)
            let new_cnt = (cnt + 1).min(4) as u8;
            let avg_hp = ((self.persist[idx].mid_hp as u32 * cnt as u32 + mid_hp as u32) / (cnt as u32 + 1)) as u16;
            self.persist[idx].llr = comb;
            self.persist[idx].mid_hp = avg_hp;
            self.persist[idx].start_row = start_row as u8;
            self.persist[idx].set_meta(new_cnt, 0);
            return None;
        }

        if !allow_insert {
            return None;
        }
        // Choose an empty slot, or evict the oldest low-count entry
        let mut slot = None;
        for (i, e) in self.persist.iter().enumerate() {
            if e.count() == 0 {
                slot = Some(i);
                break;
            }
        }
        let target = slot.unwrap_or_else(|| {
            let mut best_evict = 0usize;
            let mut best_key = (u8::MAX, 0u8); // prefer lowest count, highest age
            for (i, e) in self.persist.iter().enumerate() {
                let k = (e.count(), e.age());
                if k.0 < best_key.0 || (k.0 == best_key.0 && k.1 > best_key.1) {
                    best_key = k;
                    best_evict = i;
                }
            }
            best_evict
        });
        self.persist[target].llr = *deint;
        self.persist[target].mid_hp = mid_hp;
        self.persist[target].start_row = start_row as u8;
        self.persist[target].set_meta(1, 0);
        None
    }

    fn decode_pass(
        &mut self,
        max_start: usize,
        out: &mut [Decoded; MAX_DECODED],
        n_out: &mut usize,
        max_cand: usize,
        use_persist: bool,
    ) -> usize {
        const CAP: usize = 10;
        let max_cand = max_cand.min(CAP);
        // `(score, start_row, f0, coarse_drift, is_half)`
        let mut best: [(i32, u8, u8, i8, bool); CAP] = [(i32::MIN, 0, 0, 0, false); CAP];
        let mut n_best = 0usize;

        // Coarse search across drift = {0, -4, +4} bins/2min (fast <900 ms on M4F; Viterbi tracker covers ±4.4 Hz curves!)
        for &cd in &[0i32, -4, 4] {
            let check_half = cd == 0;
            for start_row in 0..=max_start {
                for f0 in 0..=(N_BINS - 4) {
                    let (score, is_half) = self.sync_score(start_row, f0, cd, check_half);
                    if score <= 25 || (n_best == max_cand && score <= best[max_cand - 1].0) {
                        continue;
                    }
                    let mut dup = None;
                    for (i, item) in best.iter().enumerate().take(n_best) {
                        if item.1.abs_diff(start_row as u8) <= 2 && item.2.abs_diff(f0 as u8) <= 1 {
                            dup = Some(i);
                            break;
                        }
                    }
                    if let Some(di) = dup {
                        if score > best[di].0 {
                            best[di] = (score, start_row as u8, f0 as u8, cd as i8, is_half);
                        } else {
                            continue;
                        }
                    } else if n_best < max_cand {
                        best[n_best] = (score, start_row as u8, f0 as u8, cd as i8, is_half);
                        n_best += 1;
                    } else {
                        best[max_cand - 1] = (score, start_row as u8, f0 as u8, cd as i8, is_half);
                    }
                    for i in 1..n_best {
                        let mut j = i;
                        while j > 0 && best[j].0 > best[j - 1].0 {
                            best.swap(j, j - 1);
                            j -= 1;
                        }
                    }
                }
            }
        }

        // Also seed the #1 time-averaged 4-bin spectral energy peak (catches curved-drift local HTs whose straight-line sync dipped!)
        let mut top_env = (0i32, 0usize);
        for f0 in 1..=(N_BINS - 6) {
            let mut e = 0i32;
            let mut r = 12usize;
            while r < 316 {
                let g = self.get_6_qdb(r, f0 - 1);
                e += g[1].max(g[2]).max(g[3]).max(g[4]) - ((g[0] + g[5]) >> 1);
                r += 6;
            }
            if e > top_env.0 {
                top_env = (e, f0);
            }
        }
        if top_env.0 > 300 {
            // Find exact start_row of this strong carrier using its TX turn-on/turn-off edge + early-half SYNC!
            let f_env = top_env.1;
            let mut b_sr = 3usize.min(max_start);
            let mut b_f = f_env;
            let mut b_sc = i32::MIN;
            for sr in 0..=max_start {
                for f_try in f_env.saturating_sub(1)..=(f_env + 1).min(N_BINS - 5) {
                    // First 72 symbols (49 s): short enough that slow S-curve wander is tiny, long enough for sharp SYNC!
                    let mut s1 = 0i32;
                    let mut s0 = 0i32;
                    for (k, &sb) in SYNC.iter().enumerate().take(72) {
                        let c = self.get_5_qdb(sr + (k << 1), f_try);
                        let diff = (c[1] + c[3]) - (c[0] + c[2]);
                        if sb != 0 {
                            s1 += diff;
                        } else {
                            s0 -= diff;
                        }
                    }
                    let sc = (s1 * 99 + s0 * 63) >> 6;
                    if sc > b_sc {
                        b_sc = sc;
                        b_sr = sr;
                        b_f = f_try;
                    }
                }
            }
            if !best[..n_best]
                .iter()
                .any(|it| it.1.abs_diff(b_sr as u8) <= 1 && it.2.abs_diff(b_f as u8) <= 1)
            {
                if n_best < CAP {
                    best[n_best] = (b_sc, b_sr as u8, b_f as u8, 0, false);
                    n_best += 1;
                } else {
                    best[CAP - 1] = (b_sc, b_sr as u8, b_f as u8, 0, false);
                }
            }
        }

        let mut added = 0usize;
        let mut deint = [0i8; N_SYMBOLS];
        let mut curve = [0u16; N_SYMBOLS];
        let mut tones = [0u8; N_SYMBOLS];
        for (ci, &(_sc, raw_sr, raw_f0, coarse_d, pref_half)) in best.iter().take(n_best).enumerate() {
            if *n_out >= MAX_DECODED {
                break;
            }
            let mut best_sr = raw_sr as usize;
            let mut best_f0 = raw_f0 as usize;
            let mut best_drift = coarse_d as i32;
            let mut best_half = pref_half;
            let mut best_sc = i32::MIN;
            let refine = ci < 6 || ci + 1 == n_best;
            let sr_lo = best_sr.saturating_sub(if refine { 1 } else { 0 });
            let sr_hi = (best_sr + if refine { 1 } else { 0 }).min(max_start);
            let f0_lo = best_f0.saturating_sub(if refine { 1 } else { 0 });
            let f0_hi = (best_f0 + if refine { 1 } else { 0 }).min(N_BINS - 4);
            let d_lo = (coarse_d as i32 - if refine { 2 } else { 0 }).max(-7);
            let d_hi = (coarse_d as i32 + if refine { 2 } else { 0 }).min(7);
            for sr in sr_lo..=sr_hi {
                for f0 in f0_lo..=f0_hi {
                    for d in d_lo..=d_hi {
                        let (sc, h) = self.sync_score(sr, f0, d, true);
                        if sc > best_sc {
                            best_sc = sc;
                            best_sr = sr;
                            best_f0 = f0;
                            best_drift = d;
                            best_half = h;
                        }
                    }
                }
            }

            let attempts: [(usize, bool); 3] = if best_half {
                [(best_f0, true), (best_f0, false), ((best_f0 + 1).min(N_BINS - 4), false)]
            } else {
                [(best_f0, false), (best_f0, true), (best_f0.saturating_sub(1), true)]
            };
            let n_try = if refine { 3 } else { 1 };
            let mut found = None;
            let max_hp = ((N_BINS - 5) * 2) as i32;
            // 1. Try straight-line linear drift (optimal for weak -25..-26 dB DX spots!)
            for &(try_f0, try_half) in &attempts[..n_try] {
                let base_hp = (try_f0 as i32) * 2 + if try_half { 1 } else { 0 };
                for k in 0..N_SYMBOLS {
                    curve[k] = (base_hp + Self::drift_off(best_drift, k) * 2).clamp(0, max_hp) as u16;
                }
                if let Some((msg, contrast)) = self.try_fano_curve(best_sr, &curve, &mut deint, &mut tones) {
                    found = Some((msg, curve[81], contrast));
                    break;
                }
            }
            // 2. Fallback: Anti-Alias 9-segment half-bin Viterbi SYNC tracker (catches ±4.4 Hz non-linear crystal wander!)
            if found.is_none() && (ci < 2 || ci + 1 == n_best) {
                let base_hp = (best_f0 as i32) * 2 + if best_half { 1 } else { 0 };
                self.track_sync_curve(best_sr, base_hp, best_drift, &mut curve);
                if let Some((msg, contrast)) = self.try_fano_curve(best_sr, &curve, &mut deint, &mut tones) {
                    found = Some((msg, curve[81], contrast));
                }
            }
            // 3. Multi-slot soft LLR persistence (assembles weak -27..-31 dB repeating WSPR beacons across 2-min slots!)
            let mut persist_snr: Option<i8> = None;
            if found.is_none() && use_persist && best_sc >= 45 {
                let base_hp = (best_f0 as i32) * 2 + if best_half { 1 } else { 0 };
                for k in 0..N_SYMBOLS {
                    curve[k] = (base_hp + Self::drift_off(best_drift, k) * 2).clamp(0, max_hp) as u16;
                }
                self.extract_llrs_curve(best_sr, &curve, &mut deint);
                if let Some((msg, psnr)) = self.try_persist_combine(best_sr, curve[81], &deint, &mut tones, ci < 6) {
                    found = Some((msg, curve[81], 0));
                    persist_snr = Some(psnr);
                }
            }

            if let Some((msg, mid_hp, contrast)) = found {
                if out[..*n_out].iter().any(|d| d.msg == msg) {
                    continue;
                }
                // Half-bin `CENTER_BIN * 2` (152) = 1,500.0 Hz (`15,000` dHz); 1 half-bin = `7.3242 dHz`
                let h_off = mid_hp as i32 - (CENTER_BIN as i32 * 2);
                let dhz = 15_000 + (h_off * 1875) / 256;
                let dt_ds = (((best_sr as i32 - 3) * 34) / 10).clamp(-15, 35) as i8;
                let snr_db = persist_snr.unwrap_or_else(|| (-30 + (contrast / 130)).clamp(-30, 10) as i8);
                let est_drift = ((curve[161] as i32 - curve[0] as i32) * 3) / 4;
                let drift_hz = est_drift.clamp(-10, 10) as i8;
                out[*n_out] = Decoded {
                    msg,
                    audio_dhz: dhz.clamp(13_500, 16_500) as u16,
                    dt_ds,
                    snr_db,
                    drift_hz,
                };
                *n_out += 1;
                added += 1;
                self.subtract_curve(best_sr, &curve, &tones);
            }
        }
        added
    }

    /// Run end-of-slot 2-pass WSPR-2 Sync + Drift + Fano + SIC + Multi-Slot Persistence decoding.
    #[inline(never)]
    pub fn finish_slot(&mut self, out: &mut [Decoded; MAX_DECODED]) -> usize {
        self.finish_slot_band(self.last_band_tag, out)
    }

    /// Run end-of-slot WSPR-2 decode with band-change-aware multi-slot soft LLR persistence.
    #[inline(never)]
    pub fn finish_slot_band(&mut self, band_tag: u8, out: &mut [Decoded; MAX_DECODED]) -> usize {
        if band_tag != self.last_band_tag {
            self.clear_persist();
            self.last_band_tag = band_tag;
        } else {
            // Age prior weak-beacon entries (expire after 5 slots = 10 minutes without repeat)
            for e in &mut self.persist {
                let c = e.count();
                if c > 0 {
                    let next_age = e.age() + 1;
                    if next_age > 5 {
                        e.flags = 0;
                    } else {
                        e.set_meta(c, next_age);
                    }
                }
            }
        }
        let captured = self.rows as usize;
        if captured < 323 {
            return 0;
        }
        let max_start = captured - 323;
        let mut n_out = 0usize;
        let added1 = self.decode_pass(max_start, out, &mut n_out, 8, true);
        if added1 > 0 && n_out < MAX_DECODED {
            let _ = self.decode_pass(max_start, out, &mut n_out, 4, false);
        }
        unsafe { self.iq_fano.iq_ring.fill(0) };
        n_out
    }
}
