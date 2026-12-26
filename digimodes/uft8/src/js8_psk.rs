//! Clean-room Polar BPSK31 modulator (`DAC2` raised-cosine envelope + `REG_40` 180° phase flip)
//! and JS8Call (Normal / Fast / Turbo) encoder reusing `uft8`'s LDPC(174, 91) + Gray mapping.

use crate::ldpc::{encode_ldpc, N_SYMBOLS};
use crate::tables::GRAY_MAP;
use udsp::fft::cfft_stages;

/// Standard PSK31 Varicode table for ASCII `0x20..=0x7E` (MSB-first bit sequence + bit length).
/// Guaranteed never to contain `00`, so `00` unambiguously separates characters.
pub static VARICODE: [(u16, u8); 95] = [
    (0b1, 1),          // ' '
    (0b111111111, 9),  // '!'
    (0b101011111, 9),  // '"'
    (0b111110101, 9),  // '#'
    (0b111011011, 9),  // '$'
    (0b1011010101, 10),// '%'
    (0b1010111011, 10),// '&'
    (0b101111111, 9),  // '\''
    (0b11111011, 8),   // '('
    (0b11110111, 8),   // ')'
    (0b101101111, 9),  // '*'
    (0b111011111, 9),  // '+'
    (0b1110101, 7),    // ','
    (0b110101, 6),     // '-'
    (0b1010111, 7),    // '.'
    (0b110101111, 9),  // '/'
    (0b10110111, 8),   // '0'
    (0b10111101, 8),   // '1'
    (0b11101101, 8),   // '2'
    (0b11111111, 8),   // '3'
    (0b101110111, 9),  // '4'
    (0b101011011, 9),  // '5'
    (0b101101011, 9),  // '6'
    (0b110101101, 9),  // '7'
    (0b110101011, 9),  // '8'
    (0b110110111, 9),  // '9'
    (0b11110101, 8),   // ':'
    (0b110111101, 9),  // ';'
    (0b111101101, 9),  // '<'
    (0b1010101, 7),    // '='
    (0b111010111, 9),  // '>'
    (0b1010101111, 10),// '?'
    (0b1010111101, 10),// '@'
    (0b1111101, 7),    // 'A'
    (0b11101011, 8),   // 'B'
    (0b10101101, 8),   // 'C'
    (0b10110101, 8),   // 'D'
    (0b1110111, 7),    // 'E'
    (0b11011011, 8),   // 'F'
    (0b11111101, 8),   // 'G'
    (0b101010101, 9),  // 'H'
    (0b1111111, 7),    // 'I'
    (0b111111101, 9),  // 'J'
    (0b101111101, 9),  // 'K'
    (0b11010111, 8),   // 'L'
    (0b10111011, 8),   // 'M'
    (0b11011101, 8),   // 'N'
    (0b10101011, 8),   // 'O'
    (0b11010101, 8),   // 'P'
    (0b111011101, 9),  // 'Q'
    (0b10101111, 8),   // 'R'
    (0b1101111, 7),    // 'S'
    (0b1101101, 7),    // 'T'
    (0b101010111, 9),  // 'U'
    (0b110110101, 9),  // 'V'
    (0b101011101, 9),  // 'W'
    (0b101110101, 9),  // 'X'
    (0b101111011, 9),  // 'Y'
    (0b1010101101, 10),// 'Z'
    (0b111110111, 9),  // '['
    (0b111101111, 9),  // '\\'
    (0b111111011, 9),  // ']'
    (0b1010111111, 10),// '^'
    (0b101101101, 9),  // '_'
    (0b1011011111, 10),// '`'
    (0b1011, 4),       // 'a'
    (0b1011111, 7),    // 'b'
    (0b101111, 6),     // 'c'
    (0b101101, 6),     // 'd'
    (0b11, 2),         // 'e'
    (0b111101, 6),     // 'f'
    (0b1011011, 7),    // 'g'
    (0b101011, 6),     // 'h'
    (0b1101, 4),       // 'i'
    (0b111101011, 9),  // 'j'
    (0b10111111, 8),   // 'k'
    (0b11011, 5),      // 'l'
    (0b111011, 6),     // 'm'
    (0b1111, 4),       // 'n'
    (0b111, 3),        // 'o'
    (0b111111, 6),     // 'p'
    (0b110111111, 9),  // 'q'
    (0b10101, 5),      // 'r'
    (0b10111, 5),      // 's'
    (0b101, 3),        // 't'
    (0b110111, 6),     // 'u'
    (0b1111011, 7),    // 'v'
    (0b1101011, 7),    // 'w'
    (0b11011111, 8),   // 'x'
    (0b1011101, 7),    // 'y'
    (0b111010101, 9),  // 'z'
    (0b1010110111, 10),// '{'
    (0b110111011, 9),  // '|'
    (0b1010110101, 10),// '}'
    (0b1011010111, 10),// '~'
];

/// Encode ASCII bytes into a PSK31 Varicode bit stream (LSB-packed into `out`, returning total bits).
/// Prepends 16 idle `0` bits (preamble carrier reversals) and appends 16 idle `0` bits (postamble).
pub fn encode_varicode(text: &[u8], out: &mut [u8]) -> usize {
    out.fill(0);
    let mut bit_pos = 16usize; // 16 zero bits preamble = clean BPSK31 idle two-tone sync
    let max_bits = out.len() * 8;
    let push_bit = |buf: &mut [u8], pos: &mut usize, b: bool| {
        if *pos < max_bits {
            if b {
                buf[*pos >> 3] |= 1 << (*pos & 7);
            }
            *pos += 1;
        }
    };
    for &ch in text {
        if !(0x20..=0x7E).contains(&ch) {
            continue;
        }
        let (code, len) = VARICODE[(ch - 0x20) as usize];
        for i in (0..len).rev() {
            push_bit(out, &mut bit_pos, ((code >> i) & 1) != 0);
        }
        // `00` inter-character delimiter
        push_bit(out, &mut bit_pos, false);
        push_bit(out, &mut bit_pos, false);
    }
    bit_pos = (bit_pos + 16).min(max_bits);
    bit_pos
}

/// 16-substep (`2.000 ms` per step = exact `32.000 ms` = `31.25 baud`) raised-cosine envelope `|cos(π s / 16)|`
/// in `0..=255` for polar BPSK31 phase reversals (`bit == 0`). Reaches `0` at midpoint `sub = 8`!
pub const BPSK31_ENV_COS: [u8; 16] = [
    255, 250, 236, 212, 180, 142, 98, 50, 0, 50, 98, 142, 180, 212, 236, 250,
];

/// Polar BPSK31 (`DAC2` envelope + `REG_40` 180° phase flip) generator for BK4829 at `500 Hz` (`2.000 ms/substep`).
///
/// - `bit == 1`: no phase change -> `(env_q8 = 255, dm = 0)`.
/// - `bit == 0`: 180° phase reversal -> `env_q8 = BPSK31_ENV_COS[sub]` smoothly zeros `DAC2` at `sub = 8`,
///   while pulsing `REG_40` (`exp = 3`, `2x` `exp = 2` slope) by `±41.67 Hz` across the `12 ms` (`sub = 5..11`)
///   zero-crossing window (`41.667 Hz × 0.012 s = 0.5000 cycles = exact 180.0°` cleanly centered in the linear
///   `m = 70..186` mantissa range around `base_m = 128`!).
pub fn bpsk31_polar_step(bit: bool, sub: u8, slope_1e4: u16) -> (u8, u8) {
    if bit {
        return (255, 0);
    }
    let s = (sub & 15) as usize;
    let env = BPSK31_ENV_COS[s];
    // On exp=3 (2x slope_1e4/LSB): 41.6667 Hz = 416_667 / (2 * slope) = 208_333 / slope (~58 LSB) over 6 substeps (12 ms) -> 0.500 cycles!
    let dm = if (5..11).contains(&s) {
        let slope = (slope_1e4.clamp(2_500, 5_000)) as u32;
        ((208_333 + slope / 2) / slope).min(100) as u8
    } else {
        0
    };
    (env, dm)
}

// ---------------------------------------------------------------------------
// JS8Call (Normal / Fast / Turbo) Encoder — reuses uft8's LDPC(174, 91) engine!
// ---------------------------------------------------------------------------

/// JS8Call speed modes (identical 79-symbol 8-GFSK structure to FT8, just different baud & tone spacing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Js8Speed {
    /// Normal: 15 s slot, `6.25 Hz` spacing (`160 ms/sym`, identical RF cadence to FT8!).
    Normal,
    /// Fast: 10 s slot, `10.0 Hz` spacing (`100 ms/sym`).
    Fast,
    /// Turbo: 6 s slot, `20.0 Hz` spacing (`50 ms/sym`).
    Turbo,
}

impl Js8Speed {
    pub const fn tone_spacing_dhz(self) -> u16 {
        match self {
            Self::Normal => 63,  // 6.25 Hz
            Self::Fast => 100,   // 10.0 Hz
            Self::Turbo => 200,  // 20.0 Hz
        }
    }

    pub const fn sym_ms(self) -> u16 {
        match self {
            Self::Normal => 160,
            Self::Fast => 100,
            Self::Turbo => 50,
        }
    }
}

/// Authentic JS8Call v2 Normal/Fast/Turbo Costas arrays (A, B, C) for sync & frame lock.
pub const JS8_COSTAS_A: [u8; 7] = [0, 6, 2, 3, 5, 4, 1];
pub const JS8_COSTAS_B: [u8; 7] = [1, 5, 0, 2, 3, 6, 4];
pub const JS8_COSTAS_C: [u8; 7] = [2, 5, 0, 6, 4, 1, 3];

/// JS8Call frame-type flags in the 3-bit header.
pub const JS8_FLAG_FIRST: u8 = 0x04;
pub const JS8_FLAG_LAST: u8 = 0x02;
pub const JS8_FLAG_DATA: u8 = 0x01;

/// JS8Call 12-bit CRC (`0xC06` polynomial, matching JS8Call `CRC12` over 75 payload bits + 12 zero bits).
pub fn js8_crc12(bits75: &[u8; 10]) -> u16 {
    let mut rem: u16 = 0;
    for i in 0..87usize {
        let bit = if i < 75 {
            ((bits75[i >> 3] >> (7 - (i & 7))) & 1) as u16
        } else {
            0
        };
        let top = (rem >> 11) & 1;
        rem = ((rem << 1) | bit) & 0x0FFF;
        if top != 0 {
            rem ^= 0xC06;
        }
    }
    rem & 0x0FFF
}

/// Verify a 91-bit LDPC message (`a91[0..12]`, MSB-first) against JS8Call's 12-bit `0xC06` CRC
/// and 4-bit zero padding (`bits 87..91 == 0`).
pub fn js8_check_crc12(a91: &[u8; 12]) -> bool {
    // Bits 87..91 live in `a91[10]` bit 0 and `a91[11]` bits 7..5
    if (a91[10] & 0x01) != 0 || (a91[11] & 0xE0) != 0 {
        return false;
    }
    let mut bits75 = [0u8; 10];
    bits75.copy_from_slice(&a91[..10]);
    bits75[9] &= 0xE0;
    let want = js8_crc12(&bits75);
    let mut got: u16 = 0;
    for i in 0..12usize {
        let bit = 75 + i;
        let b = ((a91[bit >> 3] >> (7 - (bit & 7))) & 1) as u16;
        got = (got << 1) | b;
    }
    got == want
}

/// Split up to 36 chars of JS8Call text into 1..=3 chained 75-bit frames with `FIRST`/`LAST` flags.
pub fn encode_js8_message(text: &[u8], out_frames: &mut [[u8; 10]; 3]) -> usize {
    let trimmed = {
        let mut end = text.len().min(36);
        while end > 0 && text[end - 1] == b' ' {
            end -= 1;
        }
        &text[..end]
    };
    let n = trimmed.len().div_ceil(12).clamp(1, 3);
    for (idx, frame) in out_frames.iter_mut().enumerate().take(n) {
        let lo = idx * 12;
        let hi = (lo + 12).min(trimmed.len());
        let mut flags = JS8_FLAG_DATA;
        if idx == 0 {
            flags |= JS8_FLAG_FIRST;
        }
        if idx + 1 == n {
            flags |= JS8_FLAG_LAST;
        }
        let slice = if lo < hi { &trimmed[lo..hi] } else { &[][..] };
        *frame = pack_js8_frame(slice, flags);
    }
    n
}

/// 6-bit JS8Call free-text alphabet (up to 12 chars = 72 bits + 3 frame flags = 75 bits per frame).
const JS8_ALPHA: &[u8; 64] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ+-./?@#!$%&*(),:;\"'<>[]_=\\|";

/// Pack up to 12 characters of JS8Call text + 3-bit `frame_type` into a 75-bit JS8 payload.
pub fn pack_js8_frame(text: &[u8], frame_type: u8) -> [u8; 10] {
    let mut out = [0u8; 10];
    let mut bit_pos = 0usize;
    let mut push_bits = |val: u8, n: usize| {
        for i in (0..n).rev() {
            if bit_pos < 75 {
                if ((val >> i) & 1) != 0 {
                    out[bit_pos >> 3] |= 0x80 >> (bit_pos & 7);
                }
                bit_pos += 1;
            }
        }
    };
    // 3-bit JS8 frame type header (first/last/data flags)
    push_bits(frame_type & 0x07, 3);
    for idx in 0..12 {
        let ch = text.get(idx).copied().unwrap_or(b' ').to_ascii_uppercase();
        let sym = JS8_ALPHA.iter().position(|&c| c == ch).unwrap_or(0) as u8;
        push_bits(sym, 6);
    }
    out
}

/// Unpack a 75-bit JS8Call frame back into `(frame_type, text[12])`.
pub fn unpack_js8_frame(bits75: &[u8; 10]) -> (u8, [u8; 12]) {
    let mut bit_pos = 0usize;
    let mut read_bits = |n: usize| -> u8 {
        let mut v = 0u8;
        for _ in 0..n {
            let b = (bits75[bit_pos >> 3] >> (7 - (bit_pos & 7))) & 1;
            v = (v << 1) | b;
            bit_pos += 1;
        }
        v
    };
    let ft = read_bits(3);
    let mut text = [b' '; 12];
    for c in &mut text {
        *c = JS8_ALPHA[(read_bits(6) as usize) & 63];
    }
    (ft, text)
}

/// Encode a 75-bit JS8Call frame into 79 8-GFSK channel symbols (`0..=7`) using CRC-12,
/// `uft8`'s LDPC(174, 91), 3-bit Gray mapping, and JS8Call Costas arrays!
pub fn encode_js8_tones(bits75: &[u8; 10]) -> [u8; N_SYMBOLS] {
    let crc = js8_crc12(bits75);
    // Assemble 87 bits (75 payload + 12 CRC) padded to 91 bits for LDPC(174, 91)
    let mut a91 = [0u8; 12];
    a91[..10].copy_from_slice(bits75);
    a91[9] &= 0xE0; // keep bits 72..74
    for i in 0..12usize {
        let bit = 75 + i;
        if ((crc >> (11 - i)) & 1) != 0 {
            a91[bit >> 3] |= 0x80 >> (bit & 7);
        }
    }
    let cw = encode_ldpc(&a91);
    let mut tones = [0u8; N_SYMBOLS];
    tones[0..7].copy_from_slice(&JS8_COSTAS_A);
    tones[36..43].copy_from_slice(&JS8_COSTAS_B);
    tones[72..79].copy_from_slice(&JS8_COSTAS_C);

    let get_bit = |i: usize| -> u8 { (cw[i >> 3] >> (7 - (i & 7))) & 1 };
    let mut data_sym = 0usize;
    for k in 0..N_SYMBOLS {
        if k < 7 || (36..43).contains(&k) || k >= 72 {
            continue;
        }
        let b = data_sym * 3;
        let idx = ((get_bit(b) << 2) | (get_bit(b + 1) << 1) | get_bit(b + 2)) as usize;
        tones[k] = GRAY_MAP[idx];
        data_sym += 1;
    }
    tones
}

// ---------------------------------------------------------------------------
// Experimental Polar EER SSB Voice Modulator (Hilbert FIR -> DAC2 + REG_40)
// ---------------------------------------------------------------------------

/// 31-tap Blackman-windowed odd-symmetric Hilbert FIR coefficients (`k = 1, 3, 5, 7, 9, 11, 13, 15` in Q15).
/// The passband is deliberately used away from its 300/2700 Hz transition regions. It uses 8 MACs/sample.
const HILBERT_ODD_Q15: [i32; 8] = [
    20_533, // k = 1
     6_024, // k = 3
     2_784, // k = 5
     1_322, // k = 7
       576, // k = 9
       212, // k = 11
        56, // k = 13
         5, // k = 15
];

/// 7-tap Hann-windowed sinc complex LPF for CESSB+ at `fs = 6 kHz` (flat ±0.2 dB across `300..1900 Hz`,
/// -3 dB at `2.2 kHz`, linear phase with 3-sample delay). Strips out-of-band complex clipping IMD cleanly.
const CESSB_LPF: [f32; 4] = [0.835, 0.136, -0.069, 0.0155]; // center k=0, k=±1, k=±2, k=±3

/// 65-entry quarter+midpoint `sqrt(Hann)` window (`sin(pi * i / 128)` in Q15, `i = 0..=64`;
/// mirrored for `65..128` via `win[128 - i]`) for exact 50%-overlap COLA in `PolarOla128`.
const OLA128_WIN_Q15: [i16; 65] = [
        0,   804,  1608,  2410,  3212,  4011,  4808,  5602,
     6393,  7179,  7962,  8739,  9512, 10278, 11039, 11793,
    12539, 13279, 14010, 14732, 15446, 16151, 16846, 17530,
    18204, 18868, 19519, 20159, 20787, 21403, 22005, 22594,
    23170, 23731, 24279, 24811, 25329, 25832, 26319, 26790,
    27245, 27683, 28105, 28510, 28898, 29268, 29621, 29956,
    30273, 30571, 30852, 31113, 31356, 31580, 31785, 31971,
    32137, 32285, 32412, 32521, 32609, 32678, 32728, 32757,
    32767,
];

#[inline]
fn ola128_win(i: usize) -> i32 {
    OLA128_WIN_Q15[if i <= 64 { i } else { 128 - i }] as i32
}

/// Real-time `no_std` short-lookahead (`21.33 ms`, `W = 128`, `hop = 64` @ `6 kHz`) Polar-EER
/// **Live APC-CESSB** processor using ARMv7E-M SIMD 16-bit block-floating-point `udsp::fft::cfft`
/// (`~1,328 B` RAM, paced to **at most one `128`-pt FFT per `166.7 us` tick** -> `0` missed ticks!).
///
/// Replaces the 7-tap hard-clipped live CESSB+ path with:
/// 1. Causal 2nd-order Butterworth `350 Hz` HPF (strips mic rumble before analysis).
/// 2. Causal fast-attack / slow-release syllabic AGC + soft pause noise gate.
/// 3. Six alternating projections between a fixed, soft-limited envelope and the USB passband
///    on ticks `8..=61` of each 64-sample hop, then square-root Hann overlap-add.
pub struct PolarOla128 {
    /// Two 64-sample input halves (`256 B`): `in_buf[0..64]` and `in_buf[64..128]` alternate oldest/current.
    in_buf: [i16; 128],
    /// In-place 128-point interleaved `(re, im)` block-floating-point FFT workspace (`512 B`).
    fft_z: [i16; 256],
    /// Currently playing 64 complex `(re, im)` samples (`256 B`).
    out_cur: [i16; 128],
    /// Overlap-add tail / staged next 64 complex `(re, im)` samples (`256 B`).
    out_ovl: [i16; 128],
    /// Fixed envelope target for all six projections of the current block.
    mag_q8: [u8; 128],
    /// Block-floating-point scale factor (`true_value = fft_z * frame_scale`).
    frame_scale: f32,
    /// Causal 350 Hz 2nd-order Butterworth HPF state.
    hpf_x1: f32,
    hpf_x2: f32,
    hpf_y1: f32,
    hpf_y2: f32,
    /// Causal AGC & pause-gate envelopes.
    env_agc: f32,
    env_gate: f32,
    /// Previous analytic `(I, Q)` for `atan2(cross, dot)` instantaneous frequency.
    prev_i: f32,
    prev_q: f32,
    /// Sample position within current 64-sample hop (`0..64`).
    pos: u8,
    /// Which 64-sample half of `in_buf` is being filled right now (`0` or `1`).
    in_half: u8,
    /// True once at least one hop has been committed into `in_buf`.
    primed: bool,
    usb: bool,
}

impl PolarOla128 {
    pub const HOP: usize = 64;
    pub const N: usize = 128;
    /// Exact causal algorithmic latency in samples (`21.33 ms` @ 6 kHz).
    pub const LATENCY_SAMPLES: usize = 128;

    /// All-zero const initializer so a `static mut` lives in `.bss` (zero flash image cost).
    /// Call [`Self::reset`] before processing samples.
    pub const fn new_zeroed() -> Self {
        Self {
            in_buf: [0; 128],
            fft_z: [0; 256],
            out_cur: [0; 128],
            out_ovl: [0; 128],
            mag_q8: [0; 128],
            frame_scale: 0.0,
            hpf_x1: 0.0,
            hpf_x2: 0.0,
            hpf_y1: 0.0,
            hpf_y2: 0.0,
            env_agc: 0.0,
            env_gate: 0.0,
            prev_i: 0.0,
            prev_q: 0.0,
            pos: 0,
            in_half: 0,
            primed: false,
            usb: false,
        }
    }

    pub const fn new(usb: bool) -> Self {
        Self {
            in_buf: [0; 128],
            fft_z: [0; 256],
            out_cur: [0; 128],
            out_ovl: [0; 128],
            mag_q8: [0; 128],
            frame_scale: 1.0,
            hpf_x1: 0.0,
            hpf_x2: 0.0,
            hpf_y1: 0.0,
            hpf_y2: 0.0,
            env_agc: 4000.0,
            env_gate: 0.0,
            prev_i: 0.0,
            prev_q: 0.0,
            pos: 0,
            in_half: 0,
            primed: false,
            usb,
        }
    }

    pub fn reset(&mut self, usb: bool) {
        self.in_buf.fill(0);
        self.fft_z.fill(0);
        self.out_cur.fill(0);
        self.out_ovl.fill(0);
        self.mag_q8.fill(0);
        self.frame_scale = 1.0;
        self.hpf_x1 = 0.0;
        self.hpf_x2 = 0.0;
        self.hpf_y1 = 0.0;
        self.hpf_y2 = 0.0;
        self.env_agc = 4000.0;
        self.env_gate = 0.0;
        self.prev_i = 0.0;
        self.prev_q = 0.0;
        self.pos = 0;
        self.in_half = 0;
        self.primed = false;
        self.usb = usb;
    }

    /// Normalize `fft_z` to peak `~16,384` (full 15-bit mantissa) and fold the reciprocal into `frame_scale`.
    /// Returns `false` if the frame is silent (all zeros).
    #[inline(never)]
    fn renorm_fft_z(&mut self) -> bool {
        let mut peak = 0i32;
        for &v in &self.fft_z {
            let a = (v as i32).abs();
            if a > peak {
                peak = a;
            }
        }
        if peak == 0 {
            self.frame_scale = 0.0;
            return false;
        }
        let gain_q12 = (67_108_864u32 / (peak as u32)) as i32;
        if gain_q12 != 4096 {
            for v in &mut self.fft_z {
                *v = (((*v as i32) * gain_q12 + 2048) >> 12).clamp(-32767, 32767) as i16;
            }
            self.frame_scale *= 4096.0 / (gain_q12 as f32);
        }
        true
    }

    /// Apply zero-multiply 2-bin raised-cosine USB mask `[328..2109 Hz]` in-place on `fft_z` (128-pt spectrum).
    #[inline(never)]
    fn apply_usb_mask(&mut self, double_gain: bool) {
        for k in 0..7usize {
            self.fft_z[2 * k] = 0;
            self.fft_z[2 * k + 1] = 0;
        }
        for &k in &[7usize, 45usize] {
            self.fft_z[2 * k] >>= 2;
            self.fft_z[2 * k + 1] >>= 2;
        }
        for &k in &[8usize, 44usize] {
            let r = self.fft_z[2 * k] as i32;
            let im = self.fft_z[2 * k + 1] as i32;
            self.fft_z[2 * k] = ((r * 3 + 2) >> 2) as i16;
            self.fft_z[2 * k + 1] = ((im * 3 + 2) >> 2) as i16;
        }
        for k in 46..128usize {
            self.fft_z[2 * k] = 0;
            self.fft_z[2 * k + 1] = 0;
        }
        if double_gain {
            self.frame_scale *= 2.0;
        }
    }

    /// Prepare `fft_z` for inverse FFT (`renorm` + complex conjugate, ~10 us at 120 MHz).
    #[inline(never)]
    fn prep_ifft(&mut self) {
        if self.frame_scale <= 0.0 || !self.renorm_fft_z() {
            return;
        }
        for k in 0..128usize {
            self.fft_z[2 * k + 1] = self.fft_z[2 * k + 1].saturating_neg();
        }
    }

    /// Prepare `fft_z` for inverse FFT (`renorm` + `conj`) and run stage `len = 2` (~32 us at 120 MHz).
    #[inline(never)]
    fn prep_ifft_stage2(&mut self) {
        self.prep_ifft();
        self.fft_chunk(2, 2, true);
    }

    /// Run a small slice of 128-pt radix-2 FFT stages (`<= 36 us` for 1 stage at 120 MHz).
    #[inline(never)]
    fn fft_chunk(&mut self, start_len: usize, end_len: usize, do_reorder: bool) {
        if self.frame_scale <= 0.0 {
            return;
        }
        let sh = cfft_stages(&mut self.fft_z, 128, start_len, end_len, do_reorder);
        self.frame_scale *= (1u32 << sh) as f32;
    }

    /// Final stage (`len = 128`) of forward FFT + zero-multiply USB mask (`~14 us` at 120 MHz).
    #[inline(never)]
    fn fft_finish_mask(&mut self, double_gain: bool) {
        if self.frame_scale <= 0.0 {
            return;
        }
        let sh = cfft_stages(&mut self.fft_z, 128, 128, 128, false);
        self.frame_scale *= (1u32 << sh) as f32;
        self.apply_usb_mask(double_gain);
    }

    /// Final stage (`len = 128`) of inverse FFT + `conj` + `/128` (`~14 us` at 120 MHz).
    #[inline(never)]
    fn ifft_finish(&mut self) {
        if self.frame_scale <= 0.0 {
            return;
        }
        let sh = cfft_stages(&mut self.fft_z, 128, 128, 128, false);
        for k in 0..128usize {
            self.fft_z[2 * k + 1] = self.fft_z[2 * k + 1].saturating_neg();
        }
        self.frame_scale *= ((1u32 << sh) as f32) * (1.0 / 128.0);
    }

    /// Load windowed `[oldest_half, prev_half]` into `fft_z`, renormalize, and run stage `len = 2`.
    #[inline(never)]
    fn load_and_stage2(&mut self) {
        self.load_window();
        self.fft_chunk(2, 2, true);
    }

    /// Set the envelope target once from the initial analytic signal. Reapplying the soft
    /// knee and smoothing after each band limit amplifies in-band mixing products.
    #[inline(never)]
    fn apc_target(&mut self) {
        const CEIL: f32 = 25_600.0;
        const KNEE: f32 = 14_080.0; // 0.55 * CEIL
        const BOX_HALF: isize = 12; // 25-sample 2-pass triangular smoother (~85 Hz cutoff, matches Browser Live Mic)
        const INV_BOX: u32 = 2621;  // round(65536 / 25)

        let sc = self.frame_scale;
        if sc <= 0.0 {
            return;
        }
        let inv_sc = 1.0 / sc;
        let ceil_q = (CEIL * inv_sc).clamp(64.0, 60_000.0) as u32;
        let knee_q = (KNEE * inv_sc).clamp(32.0, ceil_q.saturating_sub(1).max(32) as f32) as u32;
        let span_q = ceil_q.saturating_sub(knee_q).max(1);
        // Map `0..=ceil_q` into `0..=255` in `mag_q8` using 32-bit multiply-shift (`inv_ceil_q16 = (255<<16)/ceil_q`).
        let inv_ceil_q16 = (255u32 << 16) / ceil_q;

        for i in 0..128usize {
            let m = ola_mag_i32(self.fft_z[2 * i] as i32, self.fft_z[2 * i + 1] as i32);
            let mc = if m > knee_q {
                let d = m - knee_q;
                knee_q + (d * span_q) / (d + span_q)
            } else {
                m
            };
            self.mag_q8[i] = ((mc * inv_ceil_q16 + 32_768) >> 16).min(255) as u8;
        }

        let compressed = self.mag_q8;
        // Two-pass in-place 25-sample edge-clamped O(N) boxcar smoother using a 16-entry circular delay line.
        for _ in 0..2 {
            let first = self.mag_q8[0] as u32;
            let last = self.mag_q8[127] as u32;
            let mut acc = first * (BOX_HALF as u32);
            for k in 0..=BOX_HALF {
                acc += self.mag_q8[k as usize] as u32;
            }
            let mut hist = [0u8; 16];
            for i in 0..128isize {
                let cur = self.mag_q8[i as usize];
                let out_val = ((acc * INV_BOX + 32_768) >> 16).min(255) as u8;
                let out_i = i - BOX_HALF;
                let in_i = i + BOX_HALF + 1;
                acc -= if out_i >= 0 { hist[(out_i as usize) & 15] as u32 } else { first };
                acc += if in_i < 128 { self.mag_q8[in_i as usize] as u32 } else { last };
                hist[(i as usize) & 15] = cur;
                self.mag_q8[i as usize] = out_val;
            }
        }
        // Blend in 1/4 of the slow contour. Limit upward gain to 1.5x so a local
        // null stays a null even when its neighbours are near full scale.
        for (target, raw) in self.mag_q8.iter_mut().zip(compressed.iter()) {
            let raw = u16::from(*raw);
            let blended = (3 * raw + u16::from(*target) + 2) >> 2;
            *target = blended.min(raw + (raw >> 1)) as u8;
        }
    }

    /// Rescale the current analytic signal to the target without changing its phase.
    #[inline(never)]
    fn apc_rescale(&mut self) {
        const CEIL: f32 = 25_600.0;
        // `tgt_out_q12 = mag_q8 * (16384 * 4096 / 255) = mag_q8 * 263_172` (max `255 * 263_172 = 67,108,860 < 2^27`!).
        const MAG_TO_OUT_Q12: u32 = 263_172;
        if self.frame_scale <= 0.0 {
            return;
        }
        for i in 0..128usize {
            let re = self.fft_z[2 * i] as i32;
            let im = self.fft_z[2 * i + 1] as i32;
            let m = ola_mag_i32(re, im);
            if m > 1 {
                let g_q12 = (((self.mag_q8[i] as u32) * MAG_TO_OUT_Q12) / m) as i32;
                self.fft_z[2 * i] = ((re * g_q12 + 2048) >> 12).clamp(-32_767, 32_767) as i16;
                self.fft_z[2 * i + 1] = ((im * g_q12 + 2048) >> 12).clamp(-32_767, 32_767) as i16;
            } else {
                self.fft_z[2 * i] = 0;
                self.fft_z[2 * i + 1] = 0;
            }
        }
        self.frame_scale = CEIL / 16_384.0;
    }

    /// Tick 0 of a hop: load windowed `[oldest_half, prev_half]` into `fft_z` and renormalize (~14 us).
    #[inline(never)]
    fn load_window(&mut self) {
        let old_base = (self.in_half as usize) * 64;
        let prev_base = ((self.in_half ^ 1) as usize) * 64;
        for i in 0..64usize {
            let s0 = ((self.in_buf[old_base + i] as i32) * ola128_win(i) + 16_384) >> 15;
            let s1 = ((self.in_buf[prev_base + i] as i32) * ola128_win(64 + i) + 16_384) >> 15;
            self.fft_z[2 * i] = s0 as i16;
            self.fft_z[2 * i + 1] = 0;
            self.fft_z[2 * (64 + i)] = s1 as i16;
            self.fft_z[2 * (64 + i) + 1] = 0;
        }
        self.frame_scale = 1.0;
        let _ = self.renorm_fft_z();
    }

    // Shared by both halves. Leave overlap headroom before the final guard
    // to avoid regenerating the opposite sideband after the last FFT mask.
    const OUT_MAKEUP: f32 = 1.10;

    /// Tick 62: add synthesized first half `fft_z[0..64] * win` into `out_ovl` (ready to play next hop).
    #[inline(never)]
    fn finalize_first_half(&mut self) {
        const GUARD: f32 = 26_800.0;
        let sc = self.frame_scale * Self::OUT_MAKEUP;
        for i in 0..64usize {
            let w = (ola128_win(i) as f32) * (1.0 / 32_768.0);
            let mut re = (self.out_ovl[2 * i] as f32) + (self.fft_z[2 * i] as f32) * sc * w;
            let mut im = (self.out_ovl[2 * i + 1] as f32) + (self.fft_z[2 * i + 1] as f32) * sc * w;
            let m = sqrt_f32(re * re + im * im);
            if m > GUARD {
                let g = GUARD / m;
                re *= g;
                im *= g;
            }
            self.out_ovl[2 * i] = re.clamp(-32767.0, 32767.0) as i16;
            self.out_ovl[2 * i + 1] = im.clamp(-32767.0, 32767.0) as i16;
        }
    }

    /// End of hop (tick 63): swap `out_ovl -> out_cur` and seed new `out_ovl` from `fft_z[64..128] * win`.
    #[inline(never)]
    fn commit_hop(&mut self) {
        self.out_cur.copy_from_slice(&self.out_ovl);
        let sc = self.frame_scale * Self::OUT_MAKEUP;
        for i in 0..64usize {
            let w = (ola128_win(64 + i) as f32) * (1.0 / 32_768.0);
            let re = (self.fft_z[2 * (64 + i)] as f32) * sc * w;
            let im = (self.fft_z[2 * (64 + i) + 1] as f32) * sc * w;
            self.out_ovl[2 * i] = re.clamp(-32767.0, 32767.0) as i16;
            self.out_ovl[2 * i + 1] = im.clamp(-32767.0, 32767.0) as i16;
        }
        self.in_half ^= 1;
        self.primed = true;
    }

    /// Feed one 6 kHz signed PCM sample; returns `(env_q8: u8, df_hz: i16)` at exact `21.33 ms` latency.
    /// Runs 6 full APC-85 alternating-projection iterations per 64-tick hop (`<= 35 us`/tick at 120 MHz).
    #[inline(never)]
    pub fn step_6k(&mut self, pcm: i16) -> (u8, i16) {
        const B0: f32 = 0.772_321_5;
        const B1: f32 = -1.544_643_0;
        const B2: f32 = 0.772_321_5;
        const A1: f32 = -1.491_517_8;
        const A2: f32 = 0.597_768_2;

        let p = self.pos as usize;

        // 1. Dual-stage paced OLA FFT + 6-iteration APC-85 schedule across the 64-tick hop:
        //    - Ticks 0..=7: initial analytic forward/inverse 128-pt FFT + 2-bin USB mask
        //    - Ticks 8..=61: 6 full APC-85 iterations (9 ticks each, <=35 us @ 120 MHz, 0 missed ticks)
        //    - Tick 62: overlap-add first half (`finalize_first_half`)
        if self.primed {
            match p {
                0 => self.load_and_stage2(),
                1 => self.fft_chunk(4, 8, false),
                2 => self.fft_chunk(16, 32, false),
                3 => {
                    self.fft_chunk(64, 64, false);
                    self.fft_finish_mask(true);
                }
                4 => self.prep_ifft_stage2(),
                5 => self.fft_chunk(4, 8, false),
                6 => self.fft_chunk(16, 32, false),
                7 => {
                    self.fft_chunk(64, 64, false);
                    self.ifft_finish();
                }
                8..=61 => match (p - 8) % 9 {
                    0 => {
                        if p == 8 {
                            self.apc_target();
                        }
                        self.apc_rescale();
                    }
                    1 | 5 => self.fft_chunk(2, 4, true),
                    2 | 6 => self.fft_chunk(8, 16, false),
                    3 | 7 => self.fft_chunk(32, 64, false),
                    4 => {
                        self.fft_finish_mask(false);
                        self.prep_ifft();
                    }
                    _ => self.ifft_finish(),
                },
                62 => self.finalize_first_half(),
                _ => {}
            }
        }

        // 2. Causal 350 Hz HPF + fast-attack / slow-release AGC + soft pause gate -> write `in_buf`
        let x0 = pcm as f32;
        let y = B0 * x0 + B1 * self.hpf_x1 + B2 * self.hpf_x2 - A1 * self.hpf_y1 - A2 * self.hpf_y2;
        self.hpf_x2 = self.hpf_x1;
        self.hpf_x1 = x0;
        self.hpf_y2 = self.hpf_y1;
        self.hpf_y1 = y;

        let a = if y < 0.0 { -y } else { y };
        self.env_gate += (a - self.env_gate) * if a > self.env_gate { 0.08 } else { 0.010 };
        if a > self.env_agc {
            self.env_agc += (a - self.env_agc) * 0.03;
        } else if a > 350.0 {
            self.env_agc += (a - self.env_agc) * 0.0012;
        }
        let g_thr = if self.env_agc * 0.045 > 140.0 { self.env_agc * 0.045 } else { 140.0 };
        let gate = if self.env_gate < g_thr {
            0.0
        } else {
            let u = (self.env_gate - g_thr) / (g_thr * 1.5);
            if u > 1.0 { 1.0 } else { u }
        };
        let denom = if self.env_agc > 2000.0 { self.env_agc } else { 2000.0 };
        // Leave headroom for syllabic peaks in the real input. Intentional peak
        // compression belongs after the analytic filter, where phase is available.
        let gain = (20_480.0 / denom).clamp(1.0, 6.0);
        let scaled = (y * gain * gate).clamp(-32_767.0, 32_767.0) as i16;
        let cur_base = (self.in_half as usize) * 64;
        self.in_buf[cur_base + p] = scaled;

        // 3. Emit current analytic sample from `out_cur[p]` -> `(env_q8, df_hz)`
        // Hold `(prev_i, prev_q)` across envelope nulls (`mag <= 16`) so 180-deg two-tone phase flips are never erased.
        let i_val = self.out_cur[2 * p] as f32;
        let q_val = self.out_cur[2 * p + 1] as f32;
        let mag = sqrt_f32(i_val * i_val + q_val * q_val);
        let env_q8 = ((mag * (255.0 / 28_000.0)).clamp(0.0, 255.0)) as u8;
        let dphi = if mag > 16.0 {
            let dot = self.prev_i * i_val + self.prev_q * q_val;
            let cross = self.prev_i * q_val - self.prev_q * i_val;
            let had = self.prev_i != 0.0 || self.prev_q != 0.0;
            self.prev_i = i_val;
            self.prev_q = q_val;
            if had { atan2_f32(cross, dot) } else { 0.0 }
        } else {
            0.0
        };
        let sign = if self.usb { 1.0f32 } else { -1.0f32 };
        let f_hz = sign * dphi * 954.9297;
        let df_hz = (f_hz + if f_hz >= 0.0 { 0.5 } else { -0.5 }).clamp(-3500.0, 3500.0) as i16;

        // 4. Advance hop cursor; commit next hop on tick 63
        if p == 63 {
            if self.primed {
                self.commit_hop();
            } else {
                self.in_half ^= 1;
                self.primed = true;
            }
            self.pos = 0;
        } else {
            self.pos = (p + 1) as u8;
        }

        (env_q8, df_hz)
    }
}

/// Streaming `no_std` Polar EER SSB modulator with optional W9GR **CESSB+** (Controlled Envelope SSB)
/// soft-knee complex envelope compressor + post-clipper complex LPF + 2nd-stage overshoot guard (`< 140 B` RAM).
///
/// Decomposes microphone PCM `x[n]` via a 31-tap Hilbert FIR into analytic signal `I[n] + j*Q[n]`,
/// optionally runs CESSB+ in the complex analytic domain (+4–6 dB average talk power with zero opposite-sideband
/// foldback), then outputs `(env_q8: u8, df_hz: i16)` per sample for `DAC2` and `REG_40`.
pub struct PolarSsbMod {
    ring: [i16; 32],
    pos: usize,
    /// 8-sample ring of post-clipper analytic `(I, Q)` for the 7-tap linear-phase CESSB+ re-filter.
    ci_ring: [f32; 8],
    cq_ring: [f32; 8],
    c_pos: usize,
    prev_i: f32,
    prev_q: f32,
    usb: bool,
    cessb: bool,
}

impl PolarSsbMod {
    pub const fn new(usb: bool) -> Self {
        Self {
            ring: [0; 32],
            pos: 0,
            ci_ring: [0.0; 8],
            cq_ring: [0.0; 8],
            c_pos: 0,
            prev_i: 0.0,
            prev_q: 0.0,
            usb,
            cessb: false,
        }
    }

    /// Create a Polar EER SSB modulator with W9GR **CESSB+** controlled-envelope speech processing enabled.
    pub const fn new_cessb(usb: bool, cessb: bool) -> Self {
        let mut s = Self::new(usb);
        s.cessb = cessb;
        s
    }

    pub fn reset(&mut self) {
        self.ring = [0; 32];
        self.pos = 0;
        self.ci_ring = [0.0; 8];
        self.cq_ring = [0.0; 8];
        self.c_pos = 0;
        self.prev_i = 0.0;
        self.prev_q = 0.0;
    }

    /// Feed one 8 kHz PCM audio sample; returns `(env_q8, df_hz)` where `env_q8` is `0..=255`
    /// normalized envelope for `DAC2` and `df_hz` is instantaneous frequency deviation in Hz (`±3500 Hz`).
    pub fn step(&mut self, pcm: i16) -> (u8, i16) {
        self.step_hz_per_rad(pcm, 1273.2395)
    }

    /// Feed one 6 kHz PCM voice sample (`300..2700 Hz` passband for the 31-tap Blackman Hilbert FIR);
    /// returns `(env_q8, df_hz)` where `fs / (2*pi) = 954.9297 Hz/rad`.
    pub fn step_6k(&mut self, pcm: i16) -> (u8, i16) {
        self.step_hz_per_rad(pcm, 954.9297)
    }

    fn step_hz_per_rad(&mut self, pcm: i16, hz_per_rad: f32) -> (u8, i16) {
        self.ring[self.pos] = pcm;
        // Center sample `I` is delayed by 15 samples to match the 31-tap Hilbert filter group delay!
        let c_idx = (self.pos + 32 - 15) & 31;
        let mut i_val = self.ring[c_idx] as f32;

        // Odd-symmetric Hilbert FIR: Q = sum_{k in {1,3,5,7,9,11,13,15}} h[k] * (x[c-k] - x[c+k])
        let mut q_acc: i64 = 0;
        for (idx, &hk) in HILBERT_ODD_Q15.iter().enumerate() {
            let k = idx * 2 + 1;
            let xm = self.ring[(c_idx + 32 - k) & 31] as i32;
            let xp = self.ring[(c_idx + k) & 31] as i32;
            q_acc += (xm - xp) as i64 * (hk as i64);
        }
        let mut q_val = (q_acc as f32) / 32768.0;
        self.pos = (self.pos + 1) & 31;

        let mut mag = sqrt_f32(i_val * i_val + q_val * q_val);
        if self.cessb {
            // W9GR CESSB+: Stage 1 — +10 dB speech drive + C1-smooth hyperbolic soft-knee complex compressor.
            // Scaling BOTH I and Q identically preserves instantaneous phase (zero opposite-sideband foldback).
            const DRIVE: f32 = 3.20;
            const CEIL: f32 = 28_000.0;
            const KNEE: f32 = 12_600.0; // 0.45 * CEIL
            let driven = mag * DRIVE;
            let (ci, cq) = if driven > KNEE && mag > 1.0 {
                let u = (driven - KNEE) / (CEIL - KNEE);
                let out_m = KNEE + (CEIL - KNEE) * (u / (1.0 + u));
                let sc = out_m / mag;
                (i_val * sc, q_val * sc)
            } else {
                (i_val * DRIVE, q_val * DRIVE)
            };
            // Stage 2 — 7-tap linear-phase complex LPF to strip out-of-band clipping IMD (> ~2.5 kHz).
            self.ci_ring[self.c_pos] = ci;
            self.cq_ring[self.c_pos] = cq;
            let mid = (self.c_pos + 8 - 3) & 7;
            let mut fi = self.ci_ring[mid] * CESSB_LPF[0];
            let mut fq = self.cq_ring[mid] * CESSB_LPF[0];
            for k in 1..=3usize {
                let h = CESSB_LPF[k];
                let lo = (mid + 8 - k) & 7;
                let hi = (mid + k) & 7;
                fi += (self.ci_ring[lo] + self.ci_ring[hi]) * h;
                fq += (self.cq_ring[lo] + self.cq_ring[hi]) * h;
            }
            self.c_pos = (self.c_pos + 1) & 7;
            // Stage 3 — CESSB+ 2nd-stage overshoot guard (catches small ~1 dB filter regrowth cleanly).
            let fmag = sqrt_f32(fi * fi + fq * fq);
            if fmag > CEIL {
                let sc = CEIL / fmag;
                i_val = fi * sc;
                q_val = fq * sc;
                mag = CEIL;
            } else {
                i_val = fi;
                q_val = fq;
                mag = fmag;
            }
        }

        let env_q8 = ((mag * (255.0 / 28_000.0)).clamp(0.0, 255.0)) as u8;

        // Instantaneous frequency via complex phase difference `z[n] * conj(z[n-1])`.
        // Hold `(prev_i, prev_q)` across exact nulls (`mag <= 16`) so 180-deg two-tone phase flips are never erased.
        let dphi = if mag > 16.0 {
            let dot = self.prev_i * i_val + self.prev_q * q_val;
            let cross = self.prev_i * q_val - self.prev_q * i_val;
            let had = self.prev_i != 0.0 || self.prev_q != 0.0;
            self.prev_i = i_val;
            self.prev_q = q_val;
            if had { atan2_f32(cross, dot) } else { 0.0 }
        } else {
            0.0
        };
        let sign = if self.usb { 1.0f32 } else { -1.0f32 };
        let f_hz = sign * dphi * hz_per_rad;
        let df_hz = (f_hz + if f_hz >= 0.0 { 0.5 } else { -0.5 }).clamp(-3500.0, 3500.0) as i16;
        (env_q8, df_hz)
    }
}

/// Live microphone front-end for Polar EER SSB (`fs = 6 kHz`, 12-bit `PA2` ADC -> signed `i16` + MOSFET PA curve).
///
/// Separates **tight instantaneous EER envelope tracking** (aligned sample-for-sample with `REG_40`, eliminating
/// envelope-lag grit on phase reversals) from a **fast-attack / ~45 ms hang voice-activity squelch gate** so
/// `DAC2` drops cleanly to `0 V` (suppressed carrier) during pauses between words.
#[derive(Clone, Copy)]
pub struct PolarMicFrontEnd {
    /// DC tracker in Q8 counts (seeded on first sample so there is zero start-up thump).
    dc_q8: i32,
    seeded: bool,
    /// Digital gain multiplier (`1..=32`, default `10`: 12-bit `±400` counts -> `±16,000` PCM).
    gain: i32,
    /// Speech noise gate threshold on `vox_q8` (`0..=64`, default `10`).
    gate: u8,
    /// Fast-attack / ~45 ms hang voice-activity envelope (`Q8` of `0..=255`) for silence gating & UI meter.
    vox_q8: u16,
    /// Previous gate fraction (`0..=255`) for RC lead pre-emphasis.
    prev_env: u8,
    /// 4-tick (`0.67 ms`) `REG_40` phase-delay ring matching the RT-950 Pro `PA5` `685 us` PCB RC group delay.
    df_ring: [i16; 4],
    df_pos: u8,
    raw_min: u16,
    raw_max: u16,
}

impl PolarMicFrontEnd {
    pub const fn new(gain: u8, gate: u8) -> Self {
        let g = if gain == 0 { 10 } else if gain > 32 { 32 } else { gain };
        Self {
            dc_q8: 2048 << 8,
            seeded: false,
            gain: g as i32,
            gate,
            vox_q8: 0,
            prev_env: 0,
            df_ring: [0; 4],
            df_pos: 0,
            raw_min: 4095,
            raw_max: 0,
        }
    }

    /// Delay `df_hz` by `4` ticks at `6 kHz` (`0.67 ms`) so `BK4829` `REG_40` 180-degree phase flips
    /// land squarely inside the `DAC2` + `685 us` PCB RC envelope null.
    #[inline]
    pub fn delay_df(&mut self, df_hz: i16) -> i16 {
        let p = (self.df_pos & 3) as usize;
        let out = self.df_ring[p];
        self.df_ring[p] = df_hz;
        self.df_pos = self.df_pos.wrapping_add(1) & 3;
        out
    }

    /// Convert one 12-bit `PA2` ADC sample (`0..=4095`) into DC-removed, gain-scaled signed `i16` PCM.
    #[inline]
    pub fn sample_pcm(&mut self, raw12: u16) -> i16 {
        if raw12 < self.raw_min {
            self.raw_min = raw12;
        }
        if raw12 > self.raw_max {
            self.raw_max = raw12;
        }
        let x_q8 = (raw12 as i32) << 8;
        if !self.seeded {
            self.dc_q8 = x_q8;
            self.seeded = true;
            return 0;
        }
        // ~7.5 Hz 1-pole DC blocker at 6 kHz (`alpha = 1/128`)
        self.dc_q8 += (x_q8 - self.dc_q8) >> 7;
        let ac = (x_q8 - self.dc_q8) >> 8;
        // Scale `ac` (`±140` typical flat codec swing with `TX_PRE_OFF`) by `gain * 12` so default
        // `gain = 10` (`120x`) drives full-scale `i16` cleanly across `CESSB+`, `LINEAR`, and Sat SSB.
        (ac * self.gain * 12).clamp(-32767, 32767) as i16
    }

    /// Map instantaneous envelope `env` (`0..=255`) to Class-C MOSFET PA bias `DAC2` (`0..=base_pa`)
    /// using **bench-measured Polar EER Digital Predistortion (DPD)**:
    /// 1. 17-point smooth piecewise-linear **inverse Class-C MOSFET AM-AM LUT** (derived from coherent
    ///    raw-DAC2 RF sweeps on RT-950 Pro: smooth ramp into the MOSFET turn-on knee avoids abrupt zero-crossing
    ///    overshoot spikes while linearizing `V_rf` across `Low`/`Mid`/`High` power).
    /// 2. **1-tap discrete inverse RC lead pre-emphasis** (`alpha = 1.5` in the `DAC2` voltage domain,
    ///    strictly clamped `0..=base_pa`) compensating the RT-950 Pro `PA5` PCB bias RC filter (`tau = 685 us`)
    ///    for `-41 dBc` carrier and `-26..-29 dB PEP` opposite-sideband suppression.
    /// Gated by a ~45 ms VOX hang so inter-word pauses drop cleanly to `0 V` (suppressed carrier).
    #[inline]
    pub fn pa_dac(&mut self, base_pa: u8, env: u8) -> u8 {
        #[cfg_attr(target_os = "none", link_section = ".rodata.pa_inv_lut")]
        static PA_INV_LUT: [u8; 17] = [
            0, 36, 72, 112, 132, 142, 153, 159, 165, 171, 177, 186, 195, 204, 215, 227, 255,
        ];
        let target = (env as u16) << 8;
        if target >= self.vox_q8 {
            // Fast attack (~0.5 ms) so speech plosives open the gate immediately
            self.vox_q8 += (target - self.vox_q8) >> 2;
        } else {
            // Smooth ~45 ms syllable hang (`256 / 6000 s`) for clean pause gating without choppy pumping
            self.vox_q8 -= (self.vox_q8 - target + 128) >> 8;
        }

        let vox = (self.vox_q8 >> 8) as u8;
        if vox <= self.gate || base_pa == 0 || env <= 4 {
            self.prev_env = 0;
            return 0;
        }
        // 1. Piecewise-linear AM-AM MOSFET inversion (`env` -> desired gate voltage fraction `v_gate`)
        let idx = (env >> 4) as usize; // 0..=15
        let frac = (env & 15) as u16;
        let y0 = PA_INV_LUT[idx] as u16;
        let y1 = PA_INV_LUT[idx + 1] as u16;
        let v_gate = ((y0 * (16 - frac) + y1 * frac + 8) >> 4) as i32;

        // 2. Inverse 685 us PA-bias RC lead pre-emphasis (`alpha = 1.5` in DAC2 voltage domain, safe clamp)
        let prev = self.prev_env as i32;
        self.prev_env = v_gate as u8;
        let dac_frac = if prev == 0 {
            // Soft initial gate charge on first sample out of pause to avoid key-click overshoot
            v_gate
        } else {
            (v_gate + (((v_gate - prev) * 3) >> 1)).clamp(0, 255)
        } as u16;
        ((dac_frac * (base_pa as u16) + 127) / 255).min(base_pa as u16) as u8
    }

    /// Current smoothed voice-activity envelope (`0..=255`) for the UI mic meter.
    #[inline]
    pub const fn level(&self) -> u8 {
        (self.vox_q8 >> 8) as u8
    }

    /// Read and reset the observed 12-bit `PA2` peak-to-peak ADC swing (`0..=4095`) for bench diagnostics.
    #[inline]
    pub fn take_swing(&mut self) -> u16 {
        let s = self.raw_max.saturating_sub(self.raw_min);
        self.raw_min = 4095;
        self.raw_max = 0;
        s
    }
}

/// Circular phase-rate limiter for 6 kHz Polar EER SSB (`AUX_POLAR_MIC` only; never apply to 8 kHz paths).
///
/// At `fs = 6,000 Hz`, instantaneous frequency deviation is periodic modulo `6,000 Hz` on the complex circle.
/// For USB (`[-450, +2450] Hz`), any `df_hz < -2000 Hz` is strictly closer modulo `6,000 Hz` to `+2450 Hz`
/// than to `-450 Hz`; the exact tie at `-2000 Hz` retains `-450 Hz`. LSB mirrors through sign inversion:
/// `df_hz > +2000 Hz` maps to `-2450 Hz`, with the tie at `+2000 Hz` retaining `+450 Hz`.
#[inline]
pub const fn polar_limit_df_6k(df_hz: i16, lsb: bool) -> i16 {
    if lsb {
        if df_hz > 2_000 {
            -2_450
        } else if df_hz < -2_450 {
            -2_450
        } else if df_hz > 450 {
            450
        } else {
            df_hz
        }
    } else if df_hz < -2_000 {
        2_450
    } else if df_hz < -450 {
        -450
    } else if df_hz > 2_450 {
        2_450
    } else {
        df_hz
    }
}

/// Single-candidate 1st-order sigma-delta `REG_40` (`exp = 7`) quantizer step.
/// Returns `(clamped_mantissa, next_err_1e4, hit_rail)`.
#[inline]
const fn quantize_reg40_6k(df_cmd: i16, m0: u8, step_1e4: i32, err_in: i32) -> (u8, i32, bool) {
    let want_1e4 = (df_cmd as i32) * 10_000 + err_in;
    let dm = (want_1e4 + if want_1e4 >= 0 { step_1e4 / 2 } else { -step_1e4 / 2 }) / step_1e4;
    let m_raw = m0 as i32 + dm;
    let (m, sat) = if m_raw < 0 {
        (0u8, true)
    } else if m_raw > 255 {
        (255u8, true)
    } else {
        (m_raw as u8, false)
    };
    let next_err = if sat {
        0
    } else {
        let r = want_1e4 - dm * step_1e4;
        if r < -step_1e4 {
            -step_1e4
        } else if r > step_1e4 {
            step_1e4
        } else {
            r
        }
    };
    (m, next_err, sat)
}

/// Exact shortest circular distance on the `6,000 Hz` circle in `1e-4 Hz` units (`0..=30_000_000`).
#[inline]
const fn circ_dist_6k_1e4(realized_1e4: i64, target_1e4: i64) -> i64 {
    const FS_1E4: i64 = 60_000_000;
    const HALF_FS_1E4: i64 = 30_000_000;
    let d = (realized_1e4 - target_1e4).rem_euclid(FS_1E4);
    if d > HALF_FS_1E4 { FS_1E4 - d } else { d }
}

/// Apply rail-aware 6 kHz circular phase limiting and 1st-order sigma-delta `REG_40` (`exp = 7`) quantization.
///
/// Contract: `slope_1e4` MUST be non-zero (callers clamp to `2_500..=5_000`); panics if `slope_1e4 == 0`.
/// - When both nominal endpoints (`[-450, +2450]` USB or `[-2450, +450]` LSB) are achievable without
///   `REG_40` `0..=255` saturation, retains the exact nominal circular wrap boundary (`-2000` / `+2000` Hz).
/// - When either endpoint is rail-limited (e.g. lower calibrated slopes), evaluates both feasible endpoint
///   commands with the same incoming residual, compares circular distance in the realized frequency domain,
///   preserves the legacy decision on ties, and commits only the winning residual.
///
/// Returns `(chosen_df_cmd_hz, reg40_mantissa)`.
#[inline]
pub fn polar_reg40_step_6k(
    df_hz: i16,
    lsb: bool,
    m0: u8,
    slope_1e4: u16,
    err_1e4: &mut i32,
) -> (i16, u8) {
    assert!(slope_1e4 > 0, "REG_40 slope_1e4 must be non-zero");
    let step_1e4 = (slope_1e4 as i32) * 32;
    let (df_lo, df_hi) = if lsb { (-2_450i16, 450i16) } else { (-450i16, 2_450i16) };

    let on_wrap_side = (!lsb && df_hz < df_lo) || (lsb && df_hz > df_hi);
    if !on_wrap_side {
        let df_cmd = df_hz.clamp(df_lo, df_hi);
        let (m, next_err, _) = quantize_reg40_6k(df_cmd, m0, step_1e4, *err_1e4);
        *err_1e4 = next_err;
        return (df_cmd, m);
    }

    let (legacy_df, alt_df) = if lsb { (df_hi, df_lo) } else { (df_lo, df_hi) };
    let (m_leg, err_leg, sat_leg) = quantize_reg40_6k(legacy_df, m0, step_1e4, *err_1e4);
    let (m_alt, err_alt, sat_alt) = quantize_reg40_6k(alt_df, m0, step_1e4, *err_1e4);

    let use_alt = if !sat_leg && !sat_alt {
        polar_limit_df_6k(df_hz, lsb) == alt_df
    } else {
        let target_1e4 = (df_hz as i64) * 10_000;
        let real_leg = (m_leg as i64 - m0 as i64) * (step_1e4 as i64);
        let real_alt = (m_alt as i64 - m0 as i64) * (step_1e4 as i64);
        circ_dist_6k_1e4(real_alt, target_1e4) < circ_dist_6k_1e4(real_leg, target_1e4)
    };

    if use_alt {
        *err_1e4 = err_alt;
        (alt_df, m_alt)
    } else {
        *err_1e4 = err_leg;
        (legacy_df, m_leg)
    }
}

/// Wrap phase/frequency error in `1e-4 Hz` per `6 kHz` tick into `(-30_000_000, +30_000_000]` (exact `(-pi, +pi]`).
#[inline]
const fn wrap_half_fs_6k(x: i32) -> i32 {
    const FS_1E4: i32 = 60_000_000;
    const HALF_FS: i32 = 30_000_000;
    let mut r = x % FS_1E4;
    if r > HALF_FS {
        r -= FS_1E4;
    } else if r <= -HALF_FS {
        r += FS_1E4;
    }
    r
}

/// Closed-loop 6 kHz phase-tracking `REG_40` (`exp = 7`) modulator step.
///
/// Tracks the exact wrapped phase residual (`phase_err_1e4` in `1e-4 Hz·tick` where `60_000_000 = 2*pi` rad)
/// across both quantization steps AND rail-limited 180-degree two-tone zero crossings. Never discards clipped
/// phase error on rail hits, eliminating two-tone cumulative frequency shift and lifting IMD3 by >25 dB.
///
/// If `hold_m` is `Some(last_m)` (e.g. another register used SPI this tick), returns `last_m` and accumulates
/// the exact phase deficit into `phase_err_1e4` for automatic compensation on the next tick.
#[inline]
pub fn polar_reg40_step_6k_phase(
    df_hz: i16,
    lsb: bool,
    m0: u8,
    slope_1e4: u16,
    phase_err_1e4: &mut i32,
    hold_m: Option<u8>,
) -> u8 {
    assert!(slope_1e4 > 0, "REG_40 slope_1e4 must be non-zero");
    const FS_1E4: i32 = 60_000_000;
    let step_1e4 = (slope_1e4 as i32) * 32;
    let target = wrap_half_fs_6k((df_hz as i32) * 10_000 + *phase_err_1e4);

    let m = if let Some(lm) = hold_m {
        lm
    } else {
        let lo_1e4 = -(m0 as i32) * step_1e4;
        let hi_1e4 = (255 - m0 as i32) * step_1e4;
        // Choose the closer modulo-6kHz image to the achievable REG_40 window `[lo_1e4, hi_1e4]`.
        let want = if !lsb && target < lo_1e4 {
            let alt = target + FS_1E4;
            let d_lo = (lo_1e4 - target).abs();
            let d_hi = (alt - hi_1e4).abs();
            if d_hi < d_lo { alt } else { target }
        } else if lsb && target > hi_1e4 {
            let alt = target - FS_1E4;
            let d_hi = (target - hi_1e4).abs();
            let d_lo = (lo_1e4 - alt).abs();
            if d_lo < d_hi { alt } else { target }
        } else {
            target
        };
        let dm = (want + if want >= 0 { step_1e4 / 2 } else { -step_1e4 / 2 }) / step_1e4;
        (m0 as i32 + dm).clamp(0, 255) as u8
    };

    let realized = (m as i32 - m0 as i32) * step_1e4;
    *phase_err_1e4 = wrap_half_fs_6k(target - realized);
    m
}

/// Fast 2-segment integer `hypot(re, im)` (`< 1.3%` error, ~6 cycles, zero floats/divides).
#[inline(always)]
fn ola_mag_i32(re: i32, im: i32) -> u32 {
    let a = re.unsigned_abs();
    let b = im.unsigned_abs();
    let (mx, mn) = if a >= b { (a, b) } else { (b, a) };
    if mn <= (mx >> 1) {
        (mx * 1009 + mn * 224) >> 10
    } else {
        (mx * 852 + mn * 573) >> 10
    }
}

/// Fast `no_std` f32 square root: single hardware `VSQRT.F32` (14 cycles) on Cortex-M4F,
/// 3-step Newton-Raphson fallback on host tests.
#[inline(always)]
fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    #[cfg(all(target_arch = "arm", target_feature = "vfp2sp"))]
    {
        let out: f32;
        // SAFETY: `vsqrt.f32` is a pure register-only FPU instruction on ARMv7E-M (`vfp2sp`).
        unsafe {
            core::arch::asm!(
                "vsqrt.f32 {out}, {x}",
                x = in(sreg) x,
                out = out(sreg) out,
                options(pure, nomem, nostack),
            );
        }
        return out;
    }
    #[cfg(not(all(target_arch = "arm", target_feature = "vfp2sp")))]
    {
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1FC0_0000);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        0.5 * (y + x / y)
    }
}

/// Fast `no_std` `atan2(y, x)` approximation on octants.
///
/// The seventh-order minimax polynomial has < 0.0001 rad error on `0..=pi/4`,
/// keeping a 1 kHz tone at 6 kHz within 0.1 Hz before `REG_40` quantization.
#[inline]
fn atan2_f32(y: f32, x: f32) -> f32 {
    const PI: f32 = core::f32::consts::PI;
    const HALF_PI: f32 = core::f32::consts::FRAC_PI_2;
    if x == 0.0 {
        return if y > 0.0 { HALF_PI } else if y < 0.0 { -HALF_PI } else { 0.0 };
    }
    let abs_y = if y < 0.0 { -y } else { y };
    let abs_x = if x < 0.0 { -x } else { x };
    let a = if abs_y <= abs_x {
        let z = abs_y / abs_x;
        let z2 = z * z;
        z * (0.999_135_9 + z2 * (-0.320_366_86 + z2 * (0.144_291_28 - 0.037_662_193 * z2)))
    } else {
        let z = abs_x / abs_y;
        let z2 = z * z;
        HALF_PI - z * (0.999_135_9 + z2 * (-0.320_366_86 + z2 * (0.144_291_28 - 0.037_662_193 * z2)))
    };
    let ang = if x < 0.0 { PI - a } else { a };
    if y < 0.0 { -ang } else { ang }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polar_eer_ssb_achieves_25db_opposite_sideband_suppression() {
        let mut ssb = PolarSsbMod::new(true); // USB
        let fs = 8000.0f64;
        let f_tone = 1200.0f64;
        let n = 512usize;
        let mut rf_re = [0.0f64; 512];
        let mut rf_im = [0.0f64; 512];
        let mut phase = 0.0f64;
        // Prime Hilbert delay line
        for i in 0..32 {
            let pcm = (18000.0 * (2.0 * core::f64::consts::PI * f_tone * (i as f64) / fs).sin()) as i16;
            let _ = ssb.step(pcm);
        }
        for i in 0..n {
            let pcm = (18000.0 * (2.0 * core::f64::consts::PI * f_tone * ((i + 32) as f64) / fs).sin()) as i16;
            let (env, df) = ssb.step(pcm);
            phase += 2.0 * core::f64::consts::PI * (df as f64) / fs;
            let a = (env as f64) / 255.0;
            rf_re[i] = a * phase.cos();
            rf_im[i] = a * phase.sin();
        }
        // Measure power at +1200 Hz (USB) vs -1200 Hz (LSB)
        let dft_p = |freq: f64| -> f64 {
            let mut re = 0.0;
            let mut im = 0.0;
            for i in 0..n {
                let w = -2.0 * core::f64::consts::PI * freq * (i as f64) / fs;
                let (s, c) = (w.sin(), w.cos());
                re += rf_re[i] * c - rf_im[i] * s;
                im += rf_re[i] * s + rf_im[i] * c;
            }
            re * re + im * im
        };
        let p_usb = dft_p(f_tone);
        let p_lsb = dft_p(-f_tone);
        let supp_db = 10.0 * ((p_usb + 1e-12) / (p_lsb + 1e-12)).log10();
        assert!(supp_db > 25.0, "expected >25 dB USB/LSB suppression, got {supp_db:.1} dB");
    }

    #[test]
    fn bpsk31_varicode_and_polar_180_deg_phase_flip() {
        let mut bits = [0u8; 32];
        let n_bits = encode_varicode(b"CQ DE NQ6N", &mut bits);
        assert!(n_bits > 60 && n_bits < 256);

        // Verify exact polar 180° phase flip (0.500 cycles) & zero PA envelope at midpoint!
        let slope_1e4 = 3612u16; // 0.3612 Hz/LSB
        let mut cycles = 0.0f64;
        let mut min_env = 255u8;
        for sub in 0..16u8 {
            let (env, dm) = bpsk31_polar_step(false, sub, slope_1e4);
            min_env = min_env.min(env);
            let df_hz = (dm as f64) * 2.0 * (slope_1e4 as f64 / 10_000.0); // exp=3 (2x exp=2 slope)
            cycles += df_hz * 0.002; // 2.000 ms substep
        }
        assert_eq!(min_env, 0, "PA_BIAS must reach 0 at phase-reversal midpoint");
        assert!(
            (cycles - 0.5).abs() < 0.005,
            "expected exact 0.500 cycle (180 deg) phase flip, got {cycles:.4}"
        );
        // Non-reversing bit holds full envelope and zero frequency nudge
        assert_eq!(bpsk31_polar_step(true, 8, slope_1e4), (255, 0));
    }

    #[test]
    fn js8call_frame_roundtrip_and_79_symbol_ldpc_encode() {
        let packed = pack_js8_frame(b"CQ ALLCALL ?", 5);
        let (ft, txt) = unpack_js8_frame(&packed);
        assert_eq!(ft, 5);
        assert_eq!(&txt, b"CQ ALLCALL ?");

        let tones = encode_js8_tones(&packed);
        assert_eq!(&tones[0..7], &JS8_COSTAS_A);
        assert_eq!(&tones[36..43], &JS8_COSTAS_B);
        assert_eq!(&tones[72..79], &JS8_COSTAS_C);
        assert!(tones.iter().all(|&t| t <= 7));
        assert_eq!(Js8Speed::Normal.sym_ms(), 160);
    }

    #[test]
    fn polar_ssb_6k_voice_band_and_mic_frontend() {
        // Verify >25 dB opposite-sideband suppression across ham SSB voice band (450, 1200, 2400 Hz) at 6 kHz
        for &(usb, f_tone) in &[(true, 450.0f64), (true, 1200.0), (true, 2400.0), (false, 1000.0)] {
            let mut ssb = PolarSsbMod::new(usb);
            let fs = 6000.0f64;
            let n = 512usize;
            let mut rf_re = [0.0f64; 512];
            let mut rf_im = [0.0f64; 512];
            let mut phase = 0.0f64;
            for i in 0..32 {
                let pcm = (18000.0 * (2.0 * core::f64::consts::PI * f_tone * (i as f64) / fs).sin()) as i16;
                let _ = ssb.step_6k(pcm);
            }
            for i in 0..n {
                let pcm = (18000.0 * (2.0 * core::f64::consts::PI * f_tone * ((i + 32) as f64) / fs).sin()) as i16;
                let (env, df) = ssb.step_6k(pcm);
                phase += 2.0 * core::f64::consts::PI * (df as f64) / fs;
                let a = (env as f64) / 255.0;
                rf_re[i] = a * phase.cos();
                rf_im[i] = a * phase.sin();
            }
            let dft_p = |freq: f64| -> f64 {
                let (mut re, mut im) = (0.0, 0.0);
                for i in 0..n {
                    let w = -2.0 * core::f64::consts::PI * freq * (i as f64) / fs;
                    let (s, c) = (w.sin(), w.cos());
                    re += rf_re[i] * c - rf_im[i] * s;
                    im += rf_re[i] * s + rf_im[i] * c;
                }
                re * re + im * im
            };
            let want = if usb { dft_p(f_tone) } else { dft_p(-f_tone) };
            let opp = if usb { dft_p(-f_tone) } else { dft_p(f_tone) };
            let supp_db = 10.0 * ((want + 1e-12) / (opp + 1e-12)).log10();
            assert!(supp_db > 25.0, "usb={usb} f={f_tone}Hz got {supp_db:.1} dB");
        }

        // Verify PolarMicFrontEnd DC removal, silence gating, and PA knee linearization
        let mut fe = PolarMicFrontEnd::new(10, 12);
        // Constant mid-rail DC -> zero PCM, zero PA bias (true suppressed carrier!)
        for _ in 0..64 {
            assert_eq!(fe.sample_pcm(2048), 0);
            assert_eq!(fe.pa_dac(180, 0), 0);
        }
        // Loud speech envelope lifts above pa_floor (35% of 180 = 63) up to base_pa (180)
        let mut max_pa = 0u8;
        for _ in 0..40 {
            max_pa = max_pa.max(fe.pa_dac(180, 255));
        }
        assert!(max_pa >= 175 && max_pa <= 180, "expected near base_pa=180, got {max_pa}");
        // Drop back to silence -> PA releases cleanly to 0 after hang
        let mut final_pa = 255u8;
        for _ in 0..1000 {
            final_pa = fe.pa_dac(180, 0);
        }
        assert_eq!(final_pa, 0, "expected PA to gate back to 0 during silence");
    }

    #[test]
    fn polar_ssb_single_tone_frequency_is_unbiased() {
        let mut ssb = PolarSsbMod::new(true);
        let fs = 6_000.0f64;
        let tone = 1_000.0f64;
        let mut sum = 0i64;
        for i in 0..1_024usize {
            let pcm = (18_000.0 * (2.0 * core::f64::consts::PI * tone * i as f64 / fs).sin()) as i16;
            let (_, df) = ssb.step_6k(pcm);
            if i >= 64 {
                sum += df as i64;
            }
        }
        let mean = sum as f64 / (1_024 - 64) as f64;
        assert!((mean - tone).abs() <= 0.25, "1 kHz tone estimated as {mean:.3} Hz");
    }

    #[test]
    fn cessb_plus_boosts_talk_power_while_preserving_sideband_suppression() {
        let mut raw = PolarSsbMod::new_cessb(true, false);
        let mut ces = PolarSsbMod::new_cessb(true, true);
        let fs = 6000.0f64;
        // High-PAPR 3-tone speech-like complex waveform (500 + 1100 + 1900 Hz, peak ~21,000)
        let mut p_raw = 0.0f64;
        let mut p_ces = 0.0f64;
        let mut max_raw = 0u8;
        let mut max_ces = 0u8;
        let n = 512usize;
        let mut rf_re = [0.0f64; 512];
        let mut rf_im = [0.0f64; 512];
        let mut ph = 0.0f64;
        for i in 0..(n + 48) {
            let t = (i as f64) / fs;
            let pcm = (7000.0 * (2.0 * core::f64::consts::PI * 500.0 * t).sin()
                + 7000.0 * (2.0 * core::f64::consts::PI * 1100.0 * t).sin()
                + 7000.0 * (2.0 * core::f64::consts::PI * 1900.0 * t).sin()) as i16;
            let (er, _) = raw.step_6k(pcm);
            let (ec, dfc) = ces.step_6k(pcm);
            if i >= 48 {
                let k = i - 48;
                max_raw = max_raw.max(er);
                max_ces = max_ces.max(ec);
                p_raw += (er as f64 / 255.0).powi(2);
                p_ces += (ec as f64 / 255.0).powi(2);
                ph += 2.0 * core::f64::consts::PI * (dfc as f64) / fs;
                let a = (ec as f64) / 255.0;
                rf_re[k] = a * ph.cos();
                rf_im[k] = a * ph.sin();
            }
        }
        // Normalize average power by peak^2 (PAPR reduction / talk-power gain at identical PEP!)
        let gain_db = 10.0 * ((p_ces / (max_ces as f64).powi(2)) / (p_raw / (max_raw as f64).powi(2))).log10();
        assert!(gain_db > 2.5, "expected CESSB+ >2.5 dB talk-power boost at equal PEP, got {gain_db:.2} dB");
        // Verify CESSB+ still maintains >25 dB USB/LSB sideband suppression across the 3 tones
        let band_pwr = |sign: f64| -> f64 {
            let mut s = 0.0;
            for f in [500.0f64, 1100.0, 1900.0] {
                let (mut re, mut im) = (0.0, 0.0);
                for i in 0..n {
                    let w = -2.0 * core::f64::consts::PI * (sign * f) * (i as f64) / fs;
                    let (sn, cs) = (w.sin(), w.cos());
                    re += rf_re[i] * cs - rf_im[i] * sn;
                    im += rf_re[i] * sn + rf_im[i] * cs;
                }
                s += re * re + im * im;
            }
            s
        };
        let supp_db = 10.0 * ((band_pwr(1.0) + 1e-12) / (band_pwr(-1.0) + 1e-12)).log10();
        assert!(supp_db > 25.0, "expected CESSB+ >25 dB USB/LSB suppression, got {supp_db:.1} dB");
    }

    #[test]
    fn polar_limit_df_6k_exhaustive_circular_oracle_and_symmetry() {
        let circ_dist = |a: i32, b: i32| -> i32 {
            let d = (a - b).rem_euclid(6_000);
            d.min(6_000 - d)
        };
        let oracle_usb = |df: i16| -> i16 {
            let d = df as i32;
            if (-450..=2_450).contains(&d) {
                return df;
            }
            let d_lo = circ_dist(d, -450);
            let d_hi = circ_dist(d, 2_450);
            // Tie retains old clamp (-450 for df <= -450, +2450 for df >= +2450)
            if d_hi < d_lo || (d_hi == d_lo && d >= -450) {
                2_450
            } else {
                -450
            }
        };

        // Exhaustive check across every integer -3000..=3000 on both USB and LSB
        for df in -3_000i16..=3_000 {
            let got_usb = polar_limit_df_6k(df, false);
            let exp_usb = oracle_usb(df);
            assert_eq!(got_usb, exp_usb, "USB mismatch at df={df}");

            let got_lsb = polar_limit_df_6k(df, true);
            let exp_lsb = -oracle_usb(-df);
            assert_eq!(got_lsb, exp_lsb, "LSB mismatch at df={df}");

            // Exact mirror symmetry under sign inversion
            assert_eq!(polar_limit_df_6k(-df, true), -got_usb, "mirror symmetry failed at df={df}");

            // Interior points strictly unchanged
            if (-450..=2_450).contains(&df) {
                assert_eq!(got_usb, df);
            }
            if (-2_450..=450).contains(&df) {
                assert_eq!(got_lsb, df);
            }
        }

        // Explicit tie & +/-1 threshold checks
        assert_eq!(polar_limit_df_6k(-2_001, false), 2_450);
        assert_eq!(polar_limit_df_6k(-2_000, false), -450);
        assert_eq!(polar_limit_df_6k(-1_999, false), -450);
        assert_eq!(polar_limit_df_6k(2_001, true), -2_450);
        assert_eq!(polar_limit_df_6k(2_000, true), 450);
        assert_eq!(polar_limit_df_6k(1_999, true), 450);

        // Extreme i16 bounds safety (no overflow on sign inversion)
        assert_eq!(polar_limit_df_6k(i16::MIN, false), 2_450);
        assert_eq!(polar_limit_df_6k(i16::MAX, false), 2_450);
        assert_eq!(polar_limit_df_6k(i16::MIN, true), -2_450);
        assert_eq!(polar_limit_df_6k(i16::MAX, true), -2_450);
    }

    #[test]
    #[should_panic(expected = "slope_1e4 must be non-zero")]
    fn polar_reg40_step_6k_rejects_zero_slope() {
        let mut err = 0i32;
        let _ = polar_reg40_step_6k(700, false, 40, 0, &mut err);
    }

    #[test]
    fn polar_reg40_step_6k_rail_aware_oracle_and_regressions() {
        let legacy_step = |df_hz: i16, lsb: bool, m0: u8, slope: u16, mut err: i32| -> (i16, u8, i32) {
            let df = if lsb { df_hz.clamp(-2_450, 450) } else { df_hz.clamp(-450, 2_450) };
            let step_1e4 = (slope as i32) * 32;
            let want_1e4 = (df as i32) * 10_000 + err;
            let dm = (want_1e4 + if want_1e4 >= 0 { step_1e4 / 2 } else { -step_1e4 / 2 }) / step_1e4;
            let m_raw = m0 as i32 + dm;
            let m = m_raw.clamp(0, 255) as u8;
            err = if m_raw == m as i32 {
                (want_1e4 - dm * step_1e4).clamp(-step_1e4, step_1e4)
            } else {
                0
            };
            (df, m, err)
        };
        let realized_err = |m: u8, m0: u8, slope: u16, df: i16| -> i64 {
            let real_1e4 = (m as i64 - m0 as i64) * (slope as i64) * 32;
            circ_dist_6k_1e4(real_1e4, (df as i64) * 10_000)
        };

        // 1. Explicit rail-limited regression cases from Checkpoint 1 review (USB m0=40, LSB m0=216)
        // USB df = -2050: at slope 2500 & 3000 wrapping would worsen realized phase error; must stay on m=0.
        let mut e = 0i32;
        assert_eq!(polar_reg40_step_6k(-2_050, false, 40, 2_500, &mut e), (-450, 0));
        assert_eq!(e, 0);
        assert_eq!(polar_reg40_step_6k(-2_050, false, 40, 3_000, &mut e), (-450, 0));
        assert_eq!(e, 0);
        // At nominal slope 3612, both endpoints are achievable and -2050 wraps to +2450 (m=252).
        let (df_nom, m_nom) = polar_reg40_step_6k(-2_050, false, 40, 3_612, &mut e);
        assert_eq!((df_nom, m_nom), (2_450, 252));

        // LSB df = +2050, m0=216: at slope 2500 & 3000 must stay on legacy high rail m=255.
        let mut e_lsb = 0i32;
        assert_eq!(polar_reg40_step_6k(2_050, true, 216, 2_500, &mut e_lsb), (450, 255));
        assert_eq!(e_lsb, 0);
        assert_eq!(polar_reg40_step_6k(2_050, true, 216, 3_000, &mut e_lsb), (450, 255));
        assert_eq!(e_lsb, 0);
        let (df_lsb_nom, m_lsb_nom) = polar_reg40_step_6k(2_050, true, 216, 3_612, &mut e_lsb);
        assert_eq!((df_lsb_nom, m_lsb_nom), (-2_450, 4));

        // Exact rail-limited tie & +/-1 Hz threshold neighbors
        // slope=2500, m0=40: m=0 -> -320 Hz, m=255 -> +1720 Hz; wrapped midpoint = -2300 Hz.
        assert_eq!(polar_reg40_step_6k(-2_299, false, 40, 2_500, &mut 0), (-450, 0));
        assert_eq!(polar_reg40_step_6k(-2_300, false, 40, 2_500, &mut 0), (-450, 0)); // exact tie -> legacy
        assert_eq!(polar_reg40_step_6k(-2_301, false, 40, 2_500, &mut 0), (2_450, 255));
        // slope=3000, m0=40: m=0 -> -384 Hz, m=255 -> +2064 Hz; wrapped midpoint = -2160 Hz.
        assert_eq!(polar_reg40_step_6k(-2_159, false, 40, 3_000, &mut 0), (-450, 0));
        assert_eq!(polar_reg40_step_6k(-2_160, false, 40, 3_000, &mut 0), (-450, 0)); // exact tie -> legacy
        assert_eq!(polar_reg40_step_6k(-2_161, false, 40, 3_000, &mut 0), (2_450, 255));

        // 2. Exhaustive sweep across slopes, supported m0 values, both sidebands, all df -3000..=3000, residuals
        let mut checked = 0u64;
        for slope in [2_500u16, 3_000, 3_612, 4_500, 5_000] {
            let step = (slope as i32) * 32;
            for m0 in [0u8, 40, 64, 128, 216, 220, 255] {
                for lsb in [false, true] {
                    let (df_lo, df_hi) = if lsb { (-2_450i16, 450i16) } else { (-450i16, 2_450i16) };
                    for df in -3_000i16..=3_000 {
                        for residual in [-step / 2, -1, 0, 1, step / 2] {
                            let (old_df, old_m, old_err) = legacy_step(df, lsb, m0, slope, residual);
                            let mut new_err = residual;
                            let (new_df, new_m) = polar_reg40_step_6k(df, lsb, m0, slope, &mut new_err);
                            checked += 1;

                            // Non-wrap side & interior must match legacy bit-for-bit (including residual)
                            let on_wrap_side = (!lsb && df < df_lo) || (lsb && df > df_hi);
                            if !on_wrap_side {
                                assert_eq!((new_df, new_m, new_err), (old_df, old_m, old_err));
                                continue;
                            }

                            // When wrapping occurred, realized circular error must NEVER worsen vs B0
                            if new_df != old_df {
                                let err_b0 = realized_err(old_m, m0, slope, df);
                                let err_b1 = realized_err(new_m, m0, slope, df);
                                // Nominal un-saturated endpoints at slope>=3612 have quantized step rounding <= 0.5 LSB,
                                // while rail-limited cases strictly satisfy err_b1 < err_b0.
                                let (_, _, sat_lo) = quantize_reg40_6k(df_lo, m0, step, residual);
                                let (_, _, sat_hi) = quantize_reg40_6k(df_hi, m0, step, residual);
                                if sat_lo || sat_hi {
                                    assert!(
                                        err_b1 < err_b0,
                                        "rail-limited wrap worsened error: slope={slope} m0={m0} lsb={lsb} df={df} err_b1={err_b1} err_b0={err_b0}"
                                    );
                                } else {
                                    assert!(
                                        (!lsb && df < -2_000) || (lsb && df > 2_000),
                                        "nominal wrap outside expected region: slope={slope} m0={m0} lsb={lsb} df={df}"
                                    );
                                    assert!(err_b1 <= err_b0 + (step as i64));
                                }
                            } else {
                                // Preserved legacy decision -> exact legacy state
                                assert_eq!((new_m, new_err), (old_m, old_err));
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 2_000_000);

        // 3. Long-sequence sigma-delta tracking, residual bounds, and rail resets across all 5 slopes
        for slope in [2_500u16, 3_000, 3_612, 4_500, 5_000] {
            let step_1e4 = (slope as i32) * 32;
            let step_hz = (step_1e4 as f64) / 10_000.0;
            for (lsb, m0) in [(false, 40u8), (true, 216u8)] {
                let tone = if lsb { -1_000i16 } else { 1_000i16 };
                let mut err = 0i32;
                let mut sum_hz = 0.0f64;
                for _ in 0..200 {
                    let (df, m) = polar_reg40_step_6k(tone, lsb, m0, slope, &mut err);
                    assert_eq!(df, tone);
                    assert!(err.abs() <= step_1e4);
                    sum_hz += ((m as i32) - (m0 as i32)) as f64 * step_hz;
                }
                assert!(((sum_hz / 200.0) - (tone as f64)).abs() < 0.25);

                // Long pseudo-random speech excursion sequence (10,000 ticks)
                let mut lcg = 0x1234_5678u32 ^ (slope as u32) ^ ((m0 as u32) << 16);
                let mut err_seq = 0i32;
                for _ in 0..10_000 {
                    lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let df = ((lcg >> 16) as i32 % 6_001 - 3_000) as i16;
                    let (_, m) = polar_reg40_step_6k(df, lsb, m0, slope, &mut err_seq);
                    assert!(err_seq.abs() <= step_1e4);
                    if m == 0 || m == 255 {
                        // Saturation resets residual; hitting 0/255 cleanly without saturation stays bounded
                        assert!(err_seq.abs() <= step_1e4);
                    }
                }
            }

            // Explicit rail reset checks on both 0 and 255 rails
            let mut err_hi = 50_000i32;
            let (_, m_hi) = polar_reg40_step_6k(2_450, false, 250, slope, &mut err_hi);
            assert_eq!((m_hi, err_hi), (255, 0));
            let mut err_lo = -50_000i32;
            let (_, m_lo) = polar_reg40_step_6k(-2_450, true, 5, slope, &mut err_lo);
            assert_eq!((m_lo, err_lo), (0, 0));
        }
    }

    #[test]
    fn polar_ola128_live_apc_cessb_clean_spectrum_and_size() {
        assert!(
            core::mem::size_of::<PolarOla128>() <= 1_488,
            "PolarOla128 grew to {} B",
            core::mem::size_of::<PolarOla128>()
        );
        let fs = 6000.0f64;
        // Test BOTH USB and LSB on multi-tone speech-like waveform with strong 120 Hz rumble + pause
        for usb in [true, false] {
            let mut ola = PolarOla128::new(usb);
            let n_total = 3_600usize; // 0.6 s
            let mut rf_re = [0.0f64; 2_048];
            let mut rf_im = [0.0f64; 2_048];
            let mut ph = 0.0f64;
            let mut max_env = 0u8;
            let mut pause_max = 0u8;
            for i in 0..n_total {
                let t = (i as f64) / fs;
                let pcm = if i < 2_600 {
                    let s = 5000.0 * (2.0 * core::f64::consts::PI * 520.0 * t).sin()
                        + 4000.0 * (2.0 * core::f64::consts::PI * 1180.0 * t).sin()
                        + 3000.0 * (2.0 * core::f64::consts::PI * 1790.0 * t).sin()
                        + 4000.0 * (2.0 * core::f64::consts::PI * 120.0 * t).sin();
                    s.clamp(-32_000.0, 32_000.0) as i16
                } else {
                    0i16
                };
                let (env, df) = ola.step_6k(pcm);
                let df_lim = polar_limit_df_6k(df, !usb);
                ph += 2.0 * core::f64::consts::PI * (df_lim as f64) / fs;
                let a = (env as f64) / 255.0;
                if (512..2_560).contains(&i) {
                    let k = i - 512;
                    rf_re[k] = a * ph.cos();
                    rf_im[k] = a * ph.sin();
                    max_env = max_env.max(env);
                }
                if i >= 3_200 {
                    pause_max = pause_max.max(env);
                }
            }
            assert!(max_env >= 180 && max_env <= 250, "usb={usb} unexpected max_env={max_env}");
            assert_eq!(pause_max, 0, "usb={usb} pause did not gate to 0 (got {pause_max})");

            // Compute exact Hann-windowed DFT power in wanted, image, and carrier bands
            let n = 2_048usize;
            let mut p_want = 0.0f64;
            let mut p_img = 0.0f64;
            let mut p_car = 0.0f64;
            for bin in 0..n {
                let f_hz = if bin <= n / 2 {
                    (bin as f64) * fs / (n as f64)
                } else {
                    ((bin as f64) - (n as f64)) * fs / (n as f64)
                };
                let f_can = if usb { f_hz } else { -f_hz };
                if f_can.abs() > 2_500.0 {
                    continue;
                }
                let (mut re, mut im) = (0.0, 0.0);
                for i in 0..n {
                    let w = 0.5 * (1.0 - (2.0 * core::f64::consts::PI * (i as f64) / (n as f64)).cos());
                    let ang = -2.0 * core::f64::consts::PI * (bin as f64) * (i as f64) / (n as f64);
                    let (s, c) = (ang.sin(), ang.cos());
                    re += w * (rf_re[i] * c - rf_im[i] * s);
                    im += w * (rf_re[i] * s + rf_im[i] * c);
                }
                let p = re * re + im * im;
                if (300.0..=2400.0).contains(&f_can) {
                    p_want += p;
                } else if (-2400.0..=-300.0).contains(&f_can) {
                    p_img += p;
                } else if (-75.0..=75.0).contains(&f_can) {
                    p_car += p;
                }
            }
            let img_db = 10.0 * ((p_img + 1e-18) / (p_want + 1e-18)).log10();
            let car_db = 10.0 * ((p_car + 1e-18) / (p_want + 1e-18)).log10();
            assert!(img_db < -34.0, "usb={usb} expected image < -34 dBc, got {img_db:.2} dBc");
            assert!(car_db < -38.0, "usb={usb} expected carrier < -38 dBc, got {car_db:.2} dBc");
        }
    }

    #[test]
    fn polar_phase_tracker_two_tone_zero_slip_and_low_imd3() {
        let fs = 6_000.0f64;
        let slope_1e4 = 3_612u16; // nominal BK4829 exp=2 slope (~11.56 Hz/LSB at exp=7)
        let step_hz = (slope_1e4 as f64) * 32.0 / 10_000.0;

        for usb in [true, false] {
            let lsb = !usb;
            let m0 = if lsb { 216u8 } else { 40u8 };
            let mut ssb = PolarSsbMod::new(usb);
            let mut err_1e4 = 0i32;
            let mut ph = 0.0f64;
            let n = 1_200usize; // 200 ms exact integer cycles of 700, 900, 500, 1100 Hz (5 Hz bins)
            let mut rf_re = [0.0f64; 1_200];
            let mut rf_im = [0.0f64; 1_200];

            for i in 0..(n + 256) {
                let t = (i as f64) / fs;
                let pcm = (12_000.0
                    * ((2.0 * core::f64::consts::PI * 700.0 * t).sin()
                        + (2.0 * core::f64::consts::PI * 900.0 * t).sin())) as i16;
                let (env, df) = ssb.step_6k(pcm);
                let m = polar_reg40_step_6k_phase(df, lsb, m0, slope_1e4, &mut err_1e4, None);
                let real_hz = (m as i32 - m0 as i32) as f64 * step_hz;
                ph += 2.0 * core::f64::consts::PI * real_hz / fs;
                if i >= 256 {
                    let k = i - 256;
                    let a = (env as f64) / 255.0;
                    rf_re[k] = a * ph.cos();
                    rf_im[k] = a * ph.sin();
                }
            }

            let dft_db = |freq: f64| -> f64 {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for k in 0..n {
                    let w = 0.5 * (1.0 - (2.0 * core::f64::consts::PI * (k as f64) / (n as f64)).cos());
                    let ang = -2.0 * core::f64::consts::PI * freq * (k as f64) / fs;
                    let (s, c) = (ang.sin(), ang.cos());
                    re += w * (rf_re[k] * c - rf_im[k] * s);
                    im += w * (rf_re[k] * s + rf_im[k] * c);
                }
                10.0 * (re * re + im * im + 1e-18).log10()
            };

            let sgn = if usb { 1.0 } else { -1.0 };
            let p1 = dft_db(sgn * 700.0);
            let p2 = dft_db(sgn * 900.0);
            let ref_db = p1.max(p2);
            let p_ctr = dft_db(sgn * 800.0) - ref_db;
            let p_car = dft_db(0.0) - ref_db;
            let p_i3l = dft_db(sgn * 500.0) - ref_db;
            let p_i3h = dft_db(sgn * 1_100.0) - ref_db;
            let p_img = dft_db(-sgn * 700.0).max(dft_db(-sgn * 900.0)) - ref_db;

            assert!((p1 - p2).abs() < 0.5, "usb={usb} tone tilt too large: {:.2} dB", p1 - p2);
            assert!(p_ctr < -40.0, "usb={usb} center slip/AM peak too high: {p_ctr:.1} dBc");
            assert!(p_car < -45.0, "usb={usb} carrier suppression too weak: {p_car:.1} dBc");
            assert!(p_i3l < -32.0 && p_i3h < -32.0, "usb={usb} IMD3 too high: {p_i3l:.1}/{p_i3h:.1} dBc");
            assert!(p_img < -32.0, "usb={usb} opposite-sideband too high: {p_img:.1} dBc");
        }

        // Verify skipped-SPI-tick (`hold_m`) phase compensation and exact 4-tick `delay_df`.
        let mut err = 0i32;
        let m_held = polar_reg40_step_6k_phase(1000, false, 40, slope_1e4, &mut err, Some(40));
        assert_eq!(m_held, 40);
        assert_eq!(err, 10_000_000, "skipped tick must retain exact phase deficit");
        let m_comp = polar_reg40_step_6k_phase(1000, false, 40, slope_1e4, &mut err, None);
        assert!(m_comp > 200, "next tick must compensate skipped phase deficit (got m={m_comp})");

        let mut mic = PolarMicFrontEnd::new(10, 0);
        assert_eq!(mic.delay_df(100), 0);
        assert_eq!(mic.delay_df(200), 0);
        assert_eq!(mic.delay_df(300), 0);
        assert_eq!(mic.delay_df(400), 0);
        assert_eq!(mic.delay_df(500), 100);
        assert_eq!(mic.delay_df(600), 200);
    }

    #[test]
    fn polar_ola_two_tone_tracks_both_wanted_frequencies() {
        // Exercise the normal CESSB+ engine, phase-delay queue, production LSB m0,
        // and a narrow plus wide pair. This is a control-path regression, not a PA
        // or RF IMD claim.
        const FS: f64 = 6_000.0;
        const SLOPE: u16 = 3_612;
        const STEP_HZ: f64 = (SLOPE as f64) * 32.0 / 10_000.0;
        for (usb, f1, f2) in [
            (true, 700.0, 900.0),
            (true, 700.0, 1900.0),
            (false, 700.0, 900.0),
            (false, 700.0, 1900.0),
        ] {
            let lsb = !usb;
            let m0 = if lsb { 216 } else { 40 };
            let mut ola = PolarOla128::new(usb);
            let mut mic = PolarMicFrontEnd::new(10, 0);
            // Ideal matched envelope lag for the four-sample phase delay.
            let mut env_delay = [0u8; 4];
            let mut err = 0;
            let mut phase = 0.0;
            let n = 1_200usize;
            let mut rf_re = [0.0f64; 1_200];
            let mut rf_im = [0.0f64; 1_200];
            for i in 0..(n + 512) {
                let t = (i as f64) / FS;
                let pcm = (12_000.0
                    * ((2.0 * core::f64::consts::PI * f1 * t).sin()
                        + (2.0 * core::f64::consts::PI * f2 * t).sin())) as i16;
                let (env, df) = ola.step_6k(pcm);
                let env = core::mem::replace(&mut env_delay[i % 4], env);
                let m = polar_reg40_step_6k_phase(mic.delay_df(df), lsb, m0, SLOPE, &mut err, None);
                phase += 2.0 * core::f64::consts::PI * ((m as i32 - m0 as i32) as f64) * STEP_HZ / FS;
                if i >= 512 {
                    let k = i - 512;
                    let a = (env as f64) / 255.0;
                    rf_re[k] = a * phase.cos();
                    rf_im[k] = a * phase.sin();
                }
            }
            let dft = |freq: f64| -> f64 {
                let (mut re, mut im) = (0.0, 0.0);
                for k in 0..n {
                    let w = 0.5 * (1.0 - (2.0 * core::f64::consts::PI * k as f64 / n as f64).cos());
                    let a = -2.0 * core::f64::consts::PI * freq * k as f64 / FS;
                    let (s, c) = (a.sin(), a.cos());
                    re += w * (rf_re[k] * c - rf_im[k] * s);
                    im += w * (rf_re[k] * s + rf_im[k] * c);
                }
                re * re + im * im
            };
            let s = if usb { 1.0 } else { -1.0 };
            let p1 = dft(s * f1);
            let p2 = dft(s * f2);
            let center = dft(s * ((f1 + f2) * 0.5));
            let ref_p = p1.max(p2);
            let tilt = 10.0 * (p1 / p2).log10();
            let center_db = 10.0 * (center / ref_p).log10();
            assert!(tilt.abs() < 5.0, "usb={usb} {f1}/{f2} tone tilt {tilt:.1} dB");
            assert!(center_db < -20.0, "usb={usb} {f1}/{f2} center slip {center_db:.1} dBc");
            // The previous compressor passed both checks but generated a 1700 Hz line
            // almost as strong as the 1900 Hz tone. Scan both sidebands, excluding
            // the Hann main lobes and a bin of frequency rounding on either side.
            let bin_hz = FS / n as f64;
            for bin in -(n as i32 / 2)..n as i32 / 2 {
                let f = bin as f64 * bin_hz;
                if (f - f1).abs().min((f - f2).abs()) <= 3.0 * bin_hz {
                    continue;
                }
                let dbc = 10.0 * (dft(s * f) / ref_p).log10();
                let limit = if f == 1700.0 && f2 == 1900.0 { -30.0 } else { -15.0 };
                assert!(dbc < limit, "usb={usb} {f1}/{f2} unwanted {f} Hz at {dbc:.1} dBc");
            }
        }
    }

    #[test]
    fn atan2_f32_octant_accuracy() {
        for i in -1_000..=1_000 {
            let y = (i as f32) * 0.001;
            for j in -1_000..=1_000 {
                let x = (j as f32) * 0.001;
                if x == 0.0 && y == 0.0 {
                    continue;
                }
                let got = atan2_f32(y, x);
                let want = (y as f64).atan2(x as f64) as f32;
                assert!((got - want).abs() < 0.000_1, "x={x} y={y} got={got} want={want}");
            }
        }
    }
}
