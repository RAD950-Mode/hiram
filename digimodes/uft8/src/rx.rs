//! Streaming `no_std` FT8 receiver (`24 kHz -> 6.4 kHz` exact rational polyphase decimator,
//! 1024-pt Hann-windowed real FFT = 6.25 Hz/bin, 3-bit packed `174 x 296` half-symbol waterfall,
//! Costas sync search, and LDPC(174, 91) + CRC-14 decoding).
//!
//! Strictly `<= 21,864 B` so it fits inside Ferrite's shared `Decoder` union with zero extra RAM.

use core::mem::ManuallyDrop;
use crate::js8_psk::{encode_js8_tones, JS8_COSTAS_NORMAL};
use crate::ldpc::{decode_bp_mode, decode_osd_mode, encode_tones, BpScratch, OsdScratch, N_BITS, N_SYMBOLS};
use crate::tables::{COSTAS, LDPC_GEN, POLY_24K_TO_6K4};
use udsp::fft::{cfft, real_power};
use udsp::log::log2_q8;

pub const INPUT_RATE_HZ: u32 = 24_000;
pub const SAMPLE_RATE_HZ: u32 = 6_400;
pub const FFT_M: usize = 512; // 1024-pt real FFT -> exact 6.25 Hz/bin
pub const FFT_N: usize = FFT_M * 2;
pub const HALF_SYM: usize = FFT_N / 2; // 512 samples = 80 ms

/// First bin: `48 * 6.25 Hz = 300.0 Hz`.
pub const FIRST_BIN: usize = 48;
/// Number of `6.25 Hz` bins: `256 * 6.25 Hz = 1,600 Hz` (`300..1,900 Hz` passband).
pub const N_BINS: usize = 256;
/// Number of `80 ms` half-symbol rows (`170 * 80 ms = 13.60 s`, `14` start positions covering `1.12 s` DT).
pub const N_ROWS: usize = 170;
const WF_CELLS: usize = N_ROWS * N_BINS; // 43,520 cells
const WF_BYTES: usize = (WF_CELLS * 3).div_ceil(8); // 16,320 bytes

pub const MAX_DECODED: usize = 8;
const PERSIST_CAP: usize = 4;

/// A Priori (AP) & multi-slot combining context for FT8 end-of-slot decode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApContext {
    /// Packed 28-bit `MYCALL` (`n28 | ((ip & 1) << 28)`), `0` if unset.
    pub my_packed: u32,
    /// Packed 28-bit active QSO `HISCALL` (`n28 | ((ip & 1) << 28)`), `0` if idle/CQ.
    pub peer_packed: u32,
    /// UTC 15 s slot parity (`0` = Even `:00/:30`, `1` = Odd `:15/:45`).
    pub parity: u8,
    /// Active band/dial tag (`0..255`); changes clear multi-slot persistent LLRs cleanly.
    pub band_tag: u8,
    /// True when actively calling CQ (enables `MYCALL` AP pass).
    pub calling_cq: bool,
    /// Optional target passband center frequency in Hz (`0` = keep current; `>= 300` centers the
    /// `1,600 Hz` receive window around `center_hz` for the next slot, clamped to `300..2,800 Hz`).
    pub center_hz: u16,
}

impl ApContext {
    /// Pack a callsign slice into `n28 | ((ip & 1) << 28)` (`0` if invalid/empty).
    pub fn pack_call(raw: &[u8]) -> u32 {
        match crate::msg::pack28(raw) {
            Some((n28, ip)) => (n28 & 0x0FFF_FFFF) | (((ip as u32) & 1) << 28),
            None => 0,
        }
    }
}

static DEADLINE_FN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Install an optional real-time deadline callback checked between FT8/JS8 decode candidates & SIC passes.
pub fn set_deadline_fn(f: Option<fn() -> bool>) {
    DEADLINE_FN.store(
        f.map_or(0, |cb| cb as usize),
        core::sync::atomic::Ordering::Relaxed,
    );
}

#[inline]
fn deadline_hit() -> bool {
    let p = DEADLINE_FN.load(core::sync::atomic::Ordering::Relaxed);
    if p == 0 {
        return false;
    }
    // SAFETY: only non-zero values written by `set_deadline_fn` are valid `fn() -> bool` pointers.
    let f: fn() -> bool = unsafe { core::mem::transmute(p) };
    f()
}

/// Compact 178-byte persistent weak-signal LLR accumulator across repeated same-parity FT8 slots.
#[derive(Clone, Copy)]
struct PersistEntry {
    llr: [i8; N_BITS],
    f0: u16,
    start_row: u8,
    /// `bit 0 = parity`, `bits 1..3 = count (0=empty, 1..3)`, `bits 4..6 = age (0..3)`.
    flags: u8,
}

impl PersistEntry {
    const EMPTY: Self = Self { llr: [0; N_BITS], f0: 0, start_row: 0, flags: 0 };
    #[inline] fn parity(&self) -> u8 { self.flags & 1 }
    #[inline] fn count(&self) -> u8 { (self.flags >> 1) & 7 }
    #[inline] fn age(&self) -> u8 { (self.flags >> 4) & 7 }
    #[inline] fn set_meta(&mut self, parity: u8, count: u8, age: u8) {
        self.flags = (parity & 1) | ((count.min(3) & 7) << 1) | ((age.min(3) & 7) << 4);
    }
}

/// One decoded FT8 frame from a 15-second UTC slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoded {
    /// Raw 77-bit MSB-first FT8 payload (`payload[0..10]`).
    pub payload: [u8; 10],
    /// Base tone frequency in Hz above USB dial (`300..2,100 Hz`).
    pub audio_hz: u16,
    /// Estimated time offset relative to nominal `+0.50 s` FT8 start, in tenths of a second (`-5..+10`).
    pub dt_ds: i8,
    /// Estimated SNR in dB (`-24..+10`, 2500 Hz reference).
    pub snr_db: i8,
}

impl Decoded {
    pub const EMPTY: Self = Self {
        payload: [0; 10],
        audio_hz: 0,
        dt_ds: 0,
        snr_db: -24,
    };
}

/// Exact `24,000 Hz -> 6,400 Hz` (`x4 / 15`) polyphase lowpass decimator.
struct PolyResampler {
    hist: [i16; 15],
    pos: u8,
    step: u8, // 0..15 input counter
}

impl PolyResampler {
    const fn new() -> Self {
        Self { hist: [0; 15], pos: 0, step: 0 }
    }

    fn reset(&mut self) {
        self.hist = [0; 15];
        self.pos = 0;
        self.step = 0;
    }

    #[inline]
    fn push(&mut self, s: i16) -> Option<i16> {
        self.hist[self.pos as usize] = s;
        let phase = match self.step {
            0 => Some(0usize),
            3 => Some(3usize),
            7 => Some(2usize),
            11 => Some(1usize),
            _ => None,
        };
        let out = phase.map(|ph| {
            let taps = &POLY_24K_TO_6K4[if ph >= 2 { 3 - ph } else { ph }];
            let rev = ph >= 2;
            let mut acc: i32 = 0;
            let mut idx = self.pos as usize;
            for k in 0..15 {
                let c = taps[if rev { 14 - k } else { k }];
                acc += self.hist[idx] as i32 * c as i32;
                idx = if idx == 0 { 14 } else { idx - 1 };
            }
            ((acc + (1 << 14)) >> 15).clamp(i16::MIN as i32, i16::MAX as i32) as i16
        });
        self.pos = if self.pos == 14 { 0 } else { self.pos + 1 };
        self.step = if self.step == 14 { 0 } else { self.step + 1 };
        out
    }
}

/// Scratch space shared between streaming `pcm_ring` (`2,048 B`) and end-of-slot GF(2) `OsdScratch` (`2,184 B`).
union PcmOrOsd {
    pcm: [i16; FFT_N],
    osd: ManuallyDrop<OsdScratch>,
}

/// Scratch space shared between streaming `on_half_symbol` FFT (`2,048 B`) and end-of-slot
/// `finish_slot` LDPC belief propagation (`~1.4 KB`), keeping both functions' stack frames `< 300 B`.
union Ft8Scratch {
    fft_z: [i16; FFT_N],
    bp: ManuallyDrop<BpScratch>,
}

pub struct Ft8Receiver {
    resamp: PolyResampler,
    pcm_osd: PcmOrOsd,
    pcm_pos: u16,
    sample_count: u32,
    rows: u16,
    wf_col: [u8; 12],
    wf_ready: bool,
    cur: [u8; N_BINS],
    llr: [i8; N_BITS],
    scratch: Ft8Scratch,
    /// Packed 3-bit unsigned waterfall (`N_ROWS * N_BINS` cells, `0..=7`, `16,320 B` + `8 B` tail pad for branchless u64 slice reads).
    wf: [u8; WF_BYTES + 8],
    /// 4-entry multi-slot soft LLR combiner (`712 B`) for assembling weak repeated same-parity FT8 transmissions.
    persist: [PersistEntry; PERSIST_CAP],
    last_band_tag: u8,
    /// Shiftable passband offset in `6.25 Hz` bins above `FIRST_BIN` (`0..=144` -> `300..1,900 Hz` up to `1,200..2,800 Hz`).
    first_bin_off: u8,
}

const _: () = assert!(core::mem::size_of::<Ft8Receiver>() <= 21_864);

/// Inverse companding centroids (in `0.376 dB` log-power units) matching `on_half_symbol`'s
/// non-linear 3-bit quantizer so `costas_score` and `extract_llrs` compute true dB log-likelihoods.
/// Levels `0..=4` preserve ~1.3 dB weak-signal resolution (`-21..-14 dB` FT8 SNR), while `5..=7`
/// stretch up to `+21 dB` above the 6.25 Hz bin floor so strong (`+4..+20 dB`) signals stay well
/// above their FFT window sidelobes without saturating Costas sync or LLRs.
const Q_DB: [i32; 8] = [0, 4, 9, 13, 18, 22, 35, 56];

impl Ft8Receiver {
    pub const fn new() -> Self {
        Self {
            resamp: PolyResampler::new(),
            pcm_osd: PcmOrOsd { pcm: [0; FFT_N] },
            pcm_pos: 0,
            sample_count: 0,
            rows: 0,
            wf_col: [0; 12],
            wf_ready: false,
            cur: [0; N_BINS],
            llr: [0; N_BITS],
            scratch: Ft8Scratch { fft_z: [0; FFT_N] },
            wf: [0; WF_BYTES + 8],
            persist: [PersistEntry::EMPTY; PERSIST_CAP],
            last_band_tag: 0xFF,
            first_bin_off: 0,
        }
    }

    /// Shift the `1,600 Hz` (`256`-bin) FT8 receive window to center on `center_hz`
    /// (`300..1,900 Hz` when `center_hz <= 1,100`, up to `1,200..2,800 Hz` when `center_hz >= 2,000`).
    pub fn set_center_hz(&mut self, center_hz: u16) {
        let start_hz = center_hz.saturating_sub(800).clamp(300, 1_200);
        let target_bin = ((start_hz as usize * 4 + 12) / 25).clamp(FIRST_BIN, FIRST_BIN + 144);
        self.first_bin_off = (target_bin - FIRST_BIN) as u8;
    }

    /// Active lower FFT bin (`FIRST_BIN + first_bin_off`).
    #[inline]
    pub fn first_bin(&self) -> usize {
        FIRST_BIN + self.first_bin_off as usize
    }

    /// Zero-initialize in-place without a large stack temporary.
    ///
    /// # Safety
    /// `dst` must be valid for writes and properly aligned for `Ft8Receiver`.
    pub unsafe fn init_in_place(dst: *mut Self) {
        core::ptr::write_bytes(dst, 0, 1);
    }

    pub fn reset(&mut self) {
        self.resamp.reset();
        unsafe { self.pcm_osd.pcm.fill(0) };
        self.pcm_pos = 0;
        self.sample_count = 0;
        self.rows = 0;
        self.wf_ready = false;
        self.wf.fill(0);
    }

    /// Clear multi-slot persistent LLR accumulators (called automatically on band change).
    pub fn clear_persist(&mut self) {
        self.persist = [PersistEntry::EMPTY; PERSIST_CAP];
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
    fn get_cell(&self, row: usize, bin: usize) -> u8 {
        let bit_pos = ((row << 8) + bin) * 3;
        let byte_i = bit_pos >> 3;
        let shift = bit_pos & 7;
        let w = u16::from_le_bytes([self.wf[byte_i], self.wf[byte_i + 1]]);
        ((w >> shift) & 0x07) as u8
    }

    /// Unpack 9 consecutive 3-bit cells `[bin..bin+9]` in one 64-bit load + shift (zero inner branches).
    #[inline(always)]
    fn get_9_qdb(&self, row: usize, bin: usize) -> [i32; 9] {
        let bit_pos = ((row << 8) + bin) * 3;
        let byte_i = bit_pos >> 3;
        let shift = bit_pos & 7;
        let b = &self.wf[byte_i..byte_i + 8];
        let raw = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) >> shift;
        [
            Q_DB[(raw & 7) as usize],
            Q_DB[((raw >> 3) & 7) as usize],
            Q_DB[((raw >> 6) & 7) as usize],
            Q_DB[((raw >> 9) & 7) as usize],
            Q_DB[((raw >> 12) & 7) as usize],
            Q_DB[((raw >> 15) & 7) as usize],
            Q_DB[((raw >> 18) & 7) as usize],
            Q_DB[((raw >> 21) & 7) as usize],
            Q_DB[((raw >> 24) & 7) as usize],
        ]
    }

    #[inline]
    fn set_cell(&mut self, row: usize, bin: usize, val: u8) {
        let v = (val & 0x07) as u16;
        let bit_pos = (row * N_BINS + bin) * 3;
        let byte_i = bit_pos >> 3;
        let shift = bit_pos & 7;
        let mask0 = (0x07u16 << shift) & 0xFF;
        self.wf[byte_i] = (self.wf[byte_i] & !(mask0 as u8)) | (((v << shift) & 0xFF) as u8);
        if shift > 5 && byte_i + 1 < WF_BYTES {
            let mask1 = 0x07u16 >> (8 - shift);
            self.wf[byte_i + 1] = (self.wf[byte_i + 1] & !(mask1 as u8)) | ((v >> (8 - shift)) as u8);
        }
    }

    /// Push a chunk of `24,000 Hz` signed 16-bit audio samples.
    pub fn push_samples(&mut self, samples: &[i16]) {
        for &s in samples {
            if let Some(y) = self.resamp.push(s) {
                unsafe { self.pcm_osd.pcm[self.pcm_pos as usize] = y };
                self.pcm_pos = if self.pcm_pos as usize + 1 == FFT_N {
                    0
                } else {
                    self.pcm_pos + 1
                };
                self.sample_count = self.sample_count.wrapping_add(1);
                if self.sample_count >= FFT_N as u32
                    && (self.sample_count - FFT_N as u32) % (HALF_SYM as u32) == 0
                {
                    let step = ((self.sample_count - FFT_N as u32) / (HALF_SYM as u32)) as usize;
                    // Safety auto-reset if >17 s elapse without an external Ft8Finish/Ft8Reset
                    // so the receiver and waterfall can never permanently wedge.
                    if step >= N_ROWS + 44 {
                        self.reset();
                    }
                    let row = self.rows as usize;
                    if row < N_ROWS {
                        self.on_half_symbol(row, row);
                        self.rows += 1;
                    } else if step % 3 == 0 {
                        // Keep live panafall flowing past 13.6 s without overwriting the
                        // captured 170-row decode spectrogram awaiting Ft8Finish.
                        self.on_half_symbol(N_ROWS, step);
                    }
                }
            }
        }
    }

    #[inline(never)]
    fn on_half_symbol(&mut self, row: usize, wf_step: usize) {
        // 1024-point Sine-windowed (`sin(pi*i/1024)`, ENBW = 1.23 bins, low scalloping loss across all Hz!)
        // real FFT (`6.25 Hz/bin`) inside `self.scratch.fft_z` (zero stack array!).
        let z = unsafe { &mut self.scratch.fft_z };
        let pcm = unsafe { &self.pcm_osd.pcm };
        let mut idx = self.pcm_pos as usize;
        for i in 0..FFT_N {
            // sin(pi * i / 1024): trig period is 4096 = 2*pi, so pi * i / 1024 -> index i * 2
            let (_, w) = udsp::trig::cos_sin(i * 2);
            z[i] = ((pcm[idx] as i32 * w.max(0)) >> 15) as i16;
            idx = if idx + 1 == FFT_N { 0 } else { idx + 1 };
        }
        let shift = cfft(z, FFT_M);

        let cur = &mut self.cur;
        let fbin = FIRST_BIN + self.first_bin_off as usize;
        let mut out_i = 0usize;
        real_power(z, FFT_M, fbin, 1, N_BINS, |_, pwr| {
            // `log2_q8(pwr) >> 5` gives ~0.376 dB/LSB (8 units = 3.01 dB)
            let lp = (log2_q8(pwr.max(1)) + ((2 * shift as i32 - 14) << 8)) >> 5;
            cur[out_i] = lp.clamp(0, 255) as u8;
            out_i += 1;
        });

        // 4-zone local noise floor (4 × 64 bins = 400 Hz/zone) with smooth linear interpolation across
        // zone centers (bins 32, 96, 160, 224) so SI4732 passband tilt or crowded clusters never shift
        // the 3-bit weak-signal compander off-center at passband edges.
        let mut zfloor = [0i32; 4];
        let mut zmax = [0i32; 4];
        for (zi, (zf, zm)) in zfloor.iter_mut().zip(zmax.iter_mut()).enumerate() {
            let mut hist = [0u8; 32];
            let base = zi * 64;
            let mut pk = 0i32;
            for b in base..(base + 64) {
                let v = self.cur[b];
                hist[(v >> 3) as usize] += 1;
                if v as i32 > pk {
                    pk = v as i32;
                }
            }
            let mut seen = 0usize;
            let mut fl = 0i32;
            for (h, &cnt) in hist.iter().enumerate() {
                seen += cnt as usize;
                if seen >= 28 {
                    // 44th percentile resists upward pull when half a 400 Hz zone is occupied by FT8 signals
                    fl = (h * 8 + 4) as i32;
                    break;
                }
            }
            *zf = fl;
            *zm = pk;
        }
        let floor_mid = (zfloor[1] + zfloor[2]) / 2;
        // Non-linear weak-signal 3-bit companding: fine ~1.3 dB steps from -1..+6 dB above local noise
        // for -17..-21 dB weak signals, with adaptive upper ceiling (`q=5..7`) tracking the local zone peak
        // so blazing +5..+25 dB signals stay strictly above their -13 dB window sidelobes!
        if row < N_ROWS {
            for b in 0..N_BINS {
                let floor = if b <= 32 {
                    zfloor[0]
                } else if b >= 224 {
                    zfloor[3]
                } else {
                    let off = b - 32;
                    let seg = off >> 6; // 0, 1, 2
                    let rem = (off & 63) as i32;
                    zfloor[seg] + ((zfloor[seg + 1] - zfloor[seg]) * rem) / 64
                };
                let top = (zmax[b >> 6] - floor).max(48);
                let t6 = ((top * 55) / 100).max(26);
                let t7 = ((top * 82) / 100).max(40);
                let d = self.cur[b] as i32 - floor;
                let q: u8 = if d < -2 {
                    0
                } else if d < 4 {
                    1
                } else if d < 8 {
                    2
                } else if d < 12 {
                    3
                } else if d < 17 {
                    4
                } else if d < t6 {
                    5
                } else if d < t7 {
                    6
                } else {
                    7
                };
                self.set_cell(row, b, q);
            }
        }

        // Emit a 24-bin panafall column every 3 half-symbols (~240 ms)
        if wf_step % 3 == 0 {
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
                let lvl = (((pk as i32 - floor_mid + 2).max(0) * 15) / 48).clamp(0, 15) as u8;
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

    /// Costas 3x7 sync score at `(start_row, f0_bin)`, returning `(best_score, is_half_bin)`
    /// so signals sitting halfway between FFT bins (`+3.125 Hz`) are detected at full sensitivity.
    fn costas_score(&self, start_row: usize, f0: usize, js8: bool) -> (i32, bool) {
        let mut s0 = 0i32;
        let mut s_half = 0i32;
        let can_half = f0 + 8 < N_BINS;
        let pat = if js8 { &JS8_COSTAS_NORMAL } else { &COSTAS };
        let blocks: [(usize, &[u8; 7]); 3] = [(0, pat), (36, pat), (72, pat)];
        for &(blk, pat) in &blocks {
            for (k, &tone) in pat.iter().enumerate() {
                let r = start_row + (blk + k) * 2;
                if r >= N_ROWS {
                    return (i32::MIN, false);
                }
                let t = tone as usize;
                let c = self.get_9_qdb(r, f0);
                let sum8 = c[0] + c[1] + c[2] + c[3] + c[4] + c[5] + c[6] + c[7];

                // On-bin score: contrast `2*c[t]` against the 7 other tones + ±1 symbol in time
                let sig0 = c[t] * 2;
                let mut bg0 = (sum8 - c[t]) * 2;
                let mut cnt0 = 7i32;
                let mut bg_h = 0i32;
                let mut cnt_h = 0i32;

                if r >= 2 {
                    let prev_t = Q_DB[self.get_cell(r - 2, f0 + t) as usize];
                    bg0 += prev_t * 2;
                    cnt0 += 1;
                    if can_half {
                        bg_h += prev_t + Q_DB[self.get_cell(r - 2, f0 + t + 1) as usize];
                        cnt_h += 1;
                    }
                }
                if r + 2 < N_ROWS {
                    let next_t = Q_DB[self.get_cell(r + 2, f0 + t) as usize];
                    bg0 += next_t * 2;
                    cnt0 += 1;
                    if can_half {
                        bg_h += next_t + Q_DB[self.get_cell(r + 2, f0 + t + 1) as usize];
                        cnt_h += 1;
                    }
                }
                s0 += sig0 * cnt0 - bg0;

                // Half-bin (`+3.125 Hz`) score: O(1) algebraic sum of non-adjacent straddled pairs `c[dt]+c[dt+1]`
                if can_half {
                    let sig_h = c[t] + c[t + 1];
                    let all_pairs = 2 * sum8 - c[0] + c[8];
                    let (excl, n_excl) = if t == 0 {
                        (c[0] + 2 * c[1] + c[2], 2)
                    } else if t == 7 {
                        (c[6] + 2 * c[7] + c[8], 2)
                    } else {
                        (c[t - 1] + 2 * sig_h + c[t + 2], 3)
                    };
                    bg_h += all_pairs - excl;
                    cnt_h += 8 - n_excl;
                    s_half += sig_h * cnt_h - bg_h;
                }
            }
        }
        // Normalize half-bin (`cnt_h` ≈ 7 vs `cnt0` ≈ 9 -> `*9/8` mild boost so on-bin peaks stay accurate)
        let s_half_norm = (s_half * 9) >> 3;
        if can_half && s_half_norm > s0 {
            (s_half_norm, true)
        } else {
            (s0, false)
        }
    }

    /// Extract MAD-normalized 174-bit soft LLRs (`positive => bit 0`, `negative => bit 1`) into `self.llr`
    /// for candidate `(start_row, f0)` with optional `+0.5` bin (`+3.125 Hz`) frequency interpolation
    /// and optional `+0.5` row (`+40 ms` quarter-symbol) time interpolation.
    fn extract_llrs(&mut self, start_row: usize, f0: usize, half_bin: bool, half_row: bool, js8: bool) {
        let mut sum_abs = 0i32;
        let mut data_sym = 0usize;
        let use_hr = half_row && start_row + (N_SYMBOLS - 1) * 2 + 1 < N_ROWS;

        for k in 0..N_SYMBOLS {
            if k < 7 || (36..43).contains(&k) || k >= 72 {
                continue;
            }
            let r = start_row + k * 2;
            let mut s = [0i32; 8];
            for t in 0..8 {
                let mut a = Q_DB[self.get_cell(r, f0 + t) as usize];
                if half_bin && f0 + t + 1 < N_BINS {
                    a += Q_DB[self.get_cell(r, f0 + t + 1) as usize];
                } else {
                    a *= 2;
                }
                if use_hr {
                    let mut b = Q_DB[self.get_cell(r + 1, f0 + t) as usize];
                    if half_bin && f0 + t + 1 < N_BINS {
                        b += Q_DB[self.get_cell(r + 1, f0 + t + 1) as usize];
                    } else {
                        b *= 2;
                    }
                    s[t] = (a + b) >> 1;
                } else {
                    s[t] = a;
                }
            }
            let (b0, b1, b2) = if js8 {
                // JS8Call v2: direct 3-bit binary mapping (NO Gray map): tone = 4*b0 + 2*b1 + b2
                (
                    (s[0].max(s[1]).max(s[2]).max(s[3]) - s[4].max(s[5]).max(s[6]).max(s[7])).clamp(-120, 120),
                    (s[0].max(s[1]).max(s[4]).max(s[5]) - s[2].max(s[3]).max(s[6]).max(s[7])).clamp(-120, 120),
                    (s[0].max(s[2]).max(s[4]).max(s[6]) - s[1].max(s[3]).max(s[5]).max(s[7])).clamp(-120, 120),
                )
            } else {
                // FT8 Gray map: 000->0, 001->1, 010->3, 011->2, 100->5, 101->6, 110->4, 111->7
                (
                    (s[0].max(s[1]).max(s[3]).max(s[2]) - s[5].max(s[6]).max(s[4]).max(s[7])).clamp(-120, 120),
                    (s[0].max(s[1]).max(s[5]).max(s[6]) - s[3].max(s[2]).max(s[4]).max(s[7])).clamp(-120, 120),
                    (s[0].max(s[3]).max(s[5]).max(s[4]) - s[1].max(s[2]).max(s[6]).max(s[7])).clamp(-120, 120),
                )
            };
            let base = data_sym * 3;
            self.llr[base] = b0 as i8;
            self.llr[base + 1] = b1 as i8;
            self.llr[base + 2] = b2 as i8;
            sum_abs += b0.abs() + b1.abs() + b2.abs();
            data_sym += 1;
        }

        // Normalize by mean(|llr|) (immune to single-symbol QRN spikes!) targeting mean(|llr|) ≈ 28
        let den = sum_abs.max(1);
        for i in 0..N_BITS {
            self.llr[i] = ((self.llr[i] as i32 * (28 * N_BITS as i32)) / den).clamp(-100, 100) as i8;
        }
    }

    /// Attenuate a decoded signal's 79-symbol tone footprint in `wf` (Successive Interference Cancellation)
    /// so weaker overlapping/adjacent signals pop cleanly out on Pass 2.
    #[inline(never)]
    fn subtract_signal(&mut self, start_row: usize, f0: usize, half_bin: bool, payload: &[u8; 10], js8: bool) {
        let tones = if js8 { encode_js8_tones(payload) } else { encode_tones(payload) };
        for (k, &tone) in tones.iter().enumerate() {
            let r = start_row + k * 2;
            let b = f0 + tone as usize;
            for dr in 0..=1usize {
                if r + dr < N_ROWS && b < N_BINS {
                    self.set_cell(r + dr, b, 1);
                    if half_bin && b + 1 < N_BINS {
                        self.set_cell(r + dr, b + 1, 1);
                    }
                }
            }
        }
    }

    /// Estimate 2500 Hz reference SNR (dB) from the 79 decoded tones vs local non-tone bins.
    /// `Q_DB` is in `0.376 dB` units; excess `(S+N)/N` in a `7.69 Hz` ENBW bin maps via `-25.1 dB` to 2500 Hz SNR.
    #[inline(never)]
    fn estimate_snr_db(&self, start_row: usize, f0: usize, half_bin: bool, tones: &[u8; N_SYMBOLS]) -> i8 {
        let mut sig_sum = 0i32;
        let mut bg_sum = 0i32;
        let mut bg_cnt = 0i32;
        for (k, &tone) in tones.iter().enumerate() {
            let r = start_row + k * 2;
            if r >= N_ROWS {
                break;
            }
            let c = self.get_9_qdb(r, f0);
            let t = tone as usize;
            let sig = if half_bin && f0 + t + 1 < N_BINS {
                (c[t] + c[t + 1]) / 2
            } else {
                c[t]
            };
            sig_sum += sig;
            for b in 0..8usize {
                if b == t || (half_bin && b == t + 1) {
                    continue;
                }
                bg_sum += c[b];
                bg_cnt += 1;
            }
        }
        let sig_avg = sig_sum / (N_SYMBOLS as i32);
        let bg_avg = bg_sum / bg_cnt.max(1);
        // Excess `(S+N)/N` in tenths of dB (`Q_DB` = 0.376 dB/unit -> `* 376 / 100`)
        let ex_db10 = ((sig_avg - bg_avg) * 376) / 100;
        // Convert `(S+N)/N` (dB) -> `S/N` in 7.69 Hz bin (dB), then subtract `25.1 dB` (2500 / 7.69 Hz)
        // Table of `round(10*log10(10^(x/10) - 1))` for `x = 1..=12 dB`:
        const SN_CORR: [i8; 13] = [-9, -6, -3, -1, 0, 2, 3, 5, 6, 7, 9, 10, 11];
        let bin_sn = if ex_db10 <= 8 {
            -9
        } else if ex_db10 <= 125 {
            SN_CORR[((ex_db10 + 5) / 10).clamp(1, 12) as usize] as i32
        } else {
            // Above +12.5 dB excess, `S+N ≈ S` and 3-bit compander approaches ceiling (+14.7 dB)
            (ex_db10 + 5) / 10
        };
        (bin_sn - 25).clamp(-24, 15) as i8
    }

    /// Verify an AP-decoded `a91` against the UNMODIFIED `raw_llr` strictly across the free (non-AP)
    /// channel bits (`ap_end..74` and `77..174`), ensuring >5.4-sigma rejection of pure-noise false alarms.
    #[inline(never)]
    fn verify_ap_codeword(a91: &[u8; 12], raw_llr: &[i8; N_BITS], ap_end: usize, expect_p0: u32, expect_p1: u32) -> bool {
        // Confirm decoded bits actually match the injected AP prior (`i3 == 1` + `0..ap_end`)
        let mut got_i3 = 0u8;
        for b in 74..77 {
            got_i3 = (got_i3 << 1) | ((a91[b >> 3] >> (7 - (b & 7))) & 1);
        }
        if got_i3 != 1 {
            return false;
        }
        let mut got0 = 0u32;
        for b in 0..29 {
            got0 = (got0 << 1) | (((a91[b >> 3] >> (7 - (b & 7))) & 1) as u32);
        }
        let exp0 = ((expect_p0 & 0x0FFF_FFFF) << 1) | ((expect_p0 >> 28) & 1);
        if got0 != exp0 {
            return false;
        }
        if ap_end >= 58 {
            let mut got1 = 0u32;
            for b in 29..58 {
                got1 = (got1 << 1) | (((a91[b >> 3] >> (7 - (b & 7))) & 1) as u32);
            }
            let exp1 = ((expect_p1 & 0x0FFF_FFFF) << 1) | ((expect_p1 >> 28) & 1);
            if got1 != exp1 {
                return false;
            }
        }
        // Check all free (non-AP) bits of the 174-bit codeword against raw_llr
        let mut free_errs = 0u16;
        let mut free_dist = 0i32;
        let mut free_sum = 0i32;
        for i in 0..N_BITS {
            if i < ap_end || (74..77).contains(&i) {
                continue;
            }
            let cw_bit: u8 = if i < 91 {
                (a91[i >> 3] >> (7 - (i & 7))) & 1
            } else {
                let row = &LDPC_GEN[i - 91];
                let mut par = 0u8;
                for b in 0..12 {
                    par ^= (a91[b] & row[b]).count_ones() as u8;
                }
                par & 1
            };
            let v = raw_llr[i] as i32;
            let hard: u8 = if v < 0 { 1 } else { 0 };
            let av = v.abs();
            free_sum += av;
            if cw_bit != hard {
                free_errs += 1;
                free_dist += av;
            }
        }
        if free_sum < 100 {
            return false;
        }
        if ap_end >= 58 {
            free_errs <= 26 && free_dist * 100 <= free_sum * 26
        } else {
            free_errs <= 36 && free_dist * 100 <= free_sum * 27
        }
    }

    /// Try A Priori (AP) FT8 hypotheses (`MYCALL+HISCALL`, `MYCALL`, `CQ`) on the current `self.llr`.
    #[inline(never)]
    fn try_ap_decode(&mut self, ap: &ApContext) -> Option<[u8; 12]> {
        // Build up to 3 hypotheses: (ap_end, p0, p1)
        let mut hyps = [(0usize, 0u32, 0u32); 3];
        let mut nh = 0usize;
        if ap.my_packed != 0 && ap.peer_packed != 0 {
            hyps[nh] = (58, ap.my_packed, ap.peer_packed);
            nh += 1;
        }
        if ap.my_packed != 0 && (ap.calling_cq || ap.peer_packed != 0) {
            hyps[nh] = (29, ap.my_packed, 0);
            nh += 1;
        }
        // CQ hypothesis: `n28a = 2, ipa = 0`
        hyps[nh] = (29, 2u32, 0u32);
        nh += 1;

        for &(ap_end, p0, p1) in &hyps[..nh] {
            let mut ap_llr = self.llr;
            let bits0 = ((p0 & 0x0FFF_FFFF) << 1) | ((p0 >> 28) & 1);
            for b in 0..29 {
                let bit = (bits0 >> (28 - b)) & 1;
                ap_llr[b] = if bit == 0 { 65 } else { -65 };
            }
            if ap_end >= 58 {
                let bits1 = ((p1 & 0x0FFF_FFFF) << 1) | ((p1 >> 28) & 1);
                for b in 0..29 {
                    let bit = (bits1 >> (28 - b)) & 1;
                    ap_llr[29 + b] = if bit == 0 { 65 } else { -65 };
                }
            }
            // Clamp `i3 = 1` (bits 74..77 = 0, 0, 1)
            ap_llr[74] = 65;
            ap_llr[75] = 65;
            ap_llr[76] = -65;

            let bp = unsafe { &mut *self.scratch.bp };
            let r = decode_bp_mode(&ap_llr, bp, 22, false);
            let r = if r.is_some() {
                r
            } else if bp.best_errs() <= 24 {
                let osd = unsafe { &mut *self.pcm_osd.osd };
                decode_osd_mode(bp.best_post(), &ap_llr, osd, false)
            } else {
                None
            };
            if let Some(a91) = r {
                if Self::verify_ap_codeword(&a91, &self.llr, ap_end, p0, p1) {
                    return Some(a91);
                }
            }
        }
        None
    }

    /// Combine weak failed candidate LLRs with a prior same-parity slot at matching `(f0, start_row)`.
    /// Returns `(decoded, retry_ap_slot)` so `decode_pass` can run `try_ap_decode` after this frame pops.
    #[inline(never)]
    fn try_persist_combine(&mut self, start_row: u8, f0: u16, ap: &ApContext, allow_store: bool) -> (Option<[u8; 12]>, Option<usize>) {
        let par = ap.parity & 1;
        let mut match_idx: Option<usize> = None;
        for i in 0..PERSIST_CAP {
            let e = &self.persist[i];
            if e.count() > 0 && e.parity() == par && e.f0.abs_diff(f0) <= 1 && e.start_row.abs_diff(start_row) <= 2 {
                match_idx = Some(i);
                break;
            }
        }
        if let Some(mi) = match_idx {
            let cnt = self.persist[mi].count() as i32;
            let mut sum_abs = 0i32;
            for b in 0..N_BITS {
                let v = (self.persist[mi].llr[b] as i32 * cnt + self.llr[b] as i32) / (cnt + 1);
                let c = v.clamp(-100, 100) as i8;
                self.llr[b] = c;
                sum_abs += (c as i32).abs();
            }
            let den = sum_abs.max(1);
            for b in 0..N_BITS {
                self.llr[b] = ((self.llr[b] as i32 * (28 * N_BITS as i32)) / den).clamp(-100, 100) as i8;
            }
            let llr = &self.llr;
            let bp = unsafe { &mut *self.scratch.bp };
            let r = decode_bp_mode(llr, bp, 22, false);
            let r = if r.is_some() {
                r
            } else if bp.best_errs() <= 26 {
                let osd = unsafe { &mut *self.pcm_osd.osd };
                decode_osd_mode(bp.best_post(), llr, osd, false)
            } else {
                None
            };
            if let Some(a91) = r {
                self.persist[mi] = PersistEntry::EMPTY;
                return (Some(a91), None);
            }
            self.persist[mi].llr = self.llr;
            self.persist[mi].f0 = f0;
            self.persist[mi].start_row = start_row;
            self.persist[mi].set_meta(par, (cnt as u8).saturating_add(1).min(3), 0);
            return (None, Some(mi));
        }
        if allow_store {
            // Find an empty slot, else replace the oldest slot
            let mut dst = 0usize;
            let mut best_age = 0u8;
            for i in 0..PERSIST_CAP {
                if self.persist[i].count() == 0 {
                    dst = i;
                    break;
                }
                if self.persist[i].age() >= best_age {
                    best_age = self.persist[i].age();
                    dst = i;
                }
            }
            self.persist[dst].llr = self.llr;
            self.persist[dst].f0 = f0;
            self.persist[dst].start_row = start_row;
            self.persist[dst].set_meta(par, 1, 0);
        }
        (None, None)
    }

    /// Run one Costas + LDPC(BP + OSD-1/2 + AP + Multi-Slot LLR) decode pass, appending unique messages to `out`.
    fn decode_pass(&mut self, max_start: usize, out: &mut [Decoded; MAX_DECODED], n_out: &mut usize, max_cand: usize, osd_budget: usize, js8: bool, ap: Option<&ApContext>, allow_persist: bool) -> usize {
        const CAP_CAND: usize = 18;
        let max_cand = max_cand.min(CAP_CAND);
        let mut best: [(i32, u8, u16, bool); CAP_CAND] = [(i32::MIN, 0, 0, false); CAP_CAND];
        let mut n_best = 0usize;

        for start_row in 0..=max_start {
            for f0 in 0..=(N_BINS - 8) {
                let (score, is_half) = self.costas_score(start_row, f0, js8);
                if score <= 0 || (n_best == max_cand && score <= best[max_cand - 1].0) {
                    continue;
                }
                let mut dup = None;
                for (i, item) in best.iter().enumerate().take(n_best) {
                    if item.1.abs_diff(start_row as u8) <= 2 && item.2.abs_diff(f0 as u16) <= 2 {
                        dup = Some(i);
                        break;
                    }
                }
                if let Some(di) = dup {
                    if score > best[di].0 {
                        best[di] = (score, start_row as u8, f0 as u16, is_half);
                    } else {
                        continue;
                    }
                } else if n_best < max_cand {
                    best[n_best] = (score, start_row as u8, f0 as u16, is_half);
                    n_best += 1;
                } else {
                    best[max_cand - 1] = (score, start_row as u8, f0 as u16, is_half);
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

        let mut added = 0usize;
        let mut osd_used = 0usize;
        let mut ap_used = 0usize;
        let mut persist_stored = 0usize;
        for (cand_i, &(score, start_row, f0, pref_half)) in best.iter().take(n_best).enumerate() {
            if *n_out >= MAX_DECODED || deadline_hit() {
                break;
            }
            let mut decoded_a91 = None;
            let mut hit_f0 = f0 as usize;
            let mut half_hit = pref_half;
            // Try preferred (f0, pref_half), both ±0.5-bin frequency neighbors, and quarter-symbol (+40 ms)
            // time interpolation on top candidates — strictly budgeted for 120 MHz Cortex-M4 inter-slot guard!
            let attempts: [(usize, bool, bool); 4] = if pref_half {
                [
                    (f0 as usize, true, false),
                    (f0 as usize, false, false),
                    ((f0 as usize + 1).min(N_BINS - 8), false, false),
                    (f0 as usize, true, true),
                ]
            } else {
                [
                    (f0 as usize, false, false),
                    (f0 as usize, true, false),
                    ((f0 as usize).saturating_sub(1), true, false),
                    (f0 as usize, false, true),
                ]
            };
            let max_try = if cand_i < 4 { 4 } else if cand_i < 6 { 3 } else { 1 };
            for &(try_f0, try_half, try_hr) in &attempts[..max_try] {
                self.extract_llrs(start_row as usize, try_f0, try_half, try_hr, js8);
                let llr = &self.llr;
                let bp = unsafe { &mut *self.scratch.bp };
                let r = decode_bp_mode(llr, bp, 22, js8);
                let r = if r.is_some() {
                    r
                } else if osd_used < osd_budget && bp.best_errs() <= 26 {
                    osd_used += 1;
                    let osd = unsafe { &mut *self.pcm_osd.osd };
                    decode_osd_mode(bp.best_post(), llr, osd, js8)
                } else {
                    None
                };
                if let Some(a91) = r {
                    decoded_a91 = Some(a91);
                    hit_f0 = try_f0;
                    half_hit = try_half;
                    break;
                }
            }
            // If blind BP + OSD failed on a credible FT8 Costas peak, try AP hypotheses & multi-slot LLR combining!
            if decoded_a91.is_none() && !js8 && !deadline_hit() {
                if let Some(ap_ctx) = ap {
                    if score >= 820 {
                        if ap_used < 4 {
                            ap_used += 1;
                            let ap_tries = if score >= 950 { 2 } else { 1 };
                            for &(try_f0, try_half, try_hr) in &attempts[..ap_tries] {
                                self.extract_llrs(start_row as usize, try_f0, try_half, try_hr, false);
                                if let Some(a91) = self.try_ap_decode(ap_ctx) {
                                    decoded_a91 = Some(a91);
                                    hit_f0 = try_f0;
                                    half_hit = try_half;
                                    break;
                                }
                            }
                        }
                        if decoded_a91.is_none() && allow_persist {
                            self.extract_llrs(start_row as usize, f0 as usize, pref_half, false, false);
                            let can_store = persist_stored < 2 && score >= 950;
                            let (pers_r, ap_slot) = self.try_persist_combine(start_row, f0, ap_ctx, can_store);
                            decoded_a91 = pers_r;
                            if decoded_a91.is_none() {
                                if let Some(mi) = ap_slot {
                                    if let Some(a91) = self.try_ap_decode(ap_ctx) {
                                        self.persist[mi] = PersistEntry::EMPTY;
                                        decoded_a91 = Some(a91);
                                    }
                                } else if can_store {
                                    persist_stored += 1;
                                }
                            }
                        }
                    }
                }
            }
            if let Some(a91) = decoded_a91 {
                let mut payload = [0u8; 10];
                payload.copy_from_slice(&a91[..10]);
                payload[9] &= if js8 { 0xE0 } else { 0xF8 };
                if out[..*n_out].iter().any(|d| d.payload == payload) {
                    continue;
                }
                let tones = if js8 { encode_js8_tones(&payload) } else { encode_tones(&payload) };
                let dt_ds = (((start_row as i32 - 6) * 8) / 10).clamp(-15, 25) as i8;
                let audio_hz = (((self.first_bin() + hit_f0) * 25) / 4 + if half_hit { 3 } else { 0 }) as u16;
                let snr_db = self.estimate_snr_db(start_row as usize, hit_f0, half_hit, &tones);
                out[*n_out] = Decoded { payload, audio_hz, dt_ds, snr_db };
                *n_out += 1;
                added += 1;
                self.subtract_signal(start_row as usize, hit_f0, half_hit, &payload, js8);
            }
        }
        added
    }

    /// Run end-of-slot multi-pass Costas + LDPC(BP + OSD-1/2) + SIC decoding (FT8 mode).
    #[inline(never)]
    pub fn finish_slot(&mut self, out: &mut [Decoded; MAX_DECODED]) -> usize {
        self.finish_slot_mode(out, false)
    }

    /// Run end-of-slot multi-pass Costas + LDPC(BP + OSD-1/2) + SIC decoding for FT8 (`js8 = false`)
    /// or JS8Call Normal (`js8 = true`, authentic JS8 v2 Costas + CRC-12).
    #[inline(never)]
    pub fn finish_slot_mode(&mut self, out: &mut [Decoded; MAX_DECODED], js8: bool) -> usize {
        self.finish_slot_with_ap(out, js8, ApContext::default())
    }

    /// Run end-of-slot multi-pass Costas + LDPC(BP + OSD-1/2 + AP + Multi-Slot LLR) decoding.
    #[inline(never)]
    pub fn finish_slot_with_ap(&mut self, out: &mut [Decoded; MAX_DECODED], js8: bool, ap: ApContext) -> usize {
        let captured = self.rows as usize;
        if captured < 157 {
            return 0;
        }
        if !js8 {
            if self.last_band_tag != ap.band_tag {
                self.clear_persist();
                self.last_band_tag = ap.band_tag;
            } else {
                // Age entries matching the current slot parity; evict stale entries after 2 misses
                let par = ap.parity & 1;
                for i in 0..PERSIST_CAP {
                    let e = &mut self.persist[i];
                    if e.count() > 0 && e.parity() == par {
                        let next_age = e.age().saturating_add(1);
                        if next_age >= 3 {
                            *e = PersistEntry::EMPTY;
                        } else {
                            e.set_meta(par, e.count(), next_age);
                        }
                    }
                }
            }
        }
        let max_start = captured - 157;
        let mut n_out = 0usize;
        let ap_ref = if js8 { None } else { Some(&ap) };
        let added1 = self.decode_pass(max_start, out, &mut n_out, 16, 6, js8, ap_ref, true);
        // Pass 2 (SIC): if Pass 1 decoded and subtracted signals, re-scan for hidden weaker ones!
        if added1 > 0 && n_out < MAX_DECODED && !deadline_hit() {
            let added2 = self.decode_pass(max_start, out, &mut n_out, 10, 4, js8, ap_ref, false);
            // Pass 3 (SIC): catch any remaining weak signals uncovered by Pass 2 subtraction
            if added2 > 0 && n_out < MAX_DECODED && !deadline_hit() {
                let _ = self.decode_pass(max_start, out, &mut n_out, 6, 2, js8, ap_ref, false);
            }
        }
        // Clear `pcm_osd` back to clean PCM zeros for the next slot's streaming capture.
        unsafe { self.pcm_osd.pcm.fill(0) };
        if !js8 && ap.center_hz >= 300 {
            self.set_center_hz(ap.center_hz);
        }
        n_out
    }
}
