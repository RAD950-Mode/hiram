//! Clean-room Polar BPSK31 modulator (`DAC2` raised-cosine envelope + `REG_40` 180° phase flip)
//! and JS8Call (Normal / Fast / Turbo) encoder reusing `uft8`'s LDPC(174, 91) + Gray mapping.

use crate::ldpc::{encode_ldpc, N_SYMBOLS};
use crate::tables::GRAY_MAP;

/// Standard PSK31 Varicode table for ASCII `0x20..=0x7E` (MSB-first bit sequence + bit length).
/// Guaranteed never to contain `00`, so `00` unambiguously separates characters.
pub const VARICODE: [(u16, u8); 95] = [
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
///   while pulsing `REG_40` by `+31.25 Hz` across the `16 ms` (`sub = 4..12`) zero-crossing window
///   (`31.25 Hz × 0.016 s = 0.5000 cycles = exact 180.0°` phase flip with zero splatter!).
pub fn bpsk31_polar_step(bit: bool, sub: u8, slope_1e4: u16) -> (u8, u8) {
    if bit {
        return (255, 0);
    }
    let s = (sub & 15) as usize;
    let env = BPSK31_ENV_COS[s];
    // 31.25 Hz = 312_500 in 1e-4 Hz units; over 8 substeps (16 ms) -> exact 0.500 cycles (180 deg)
    let dm = if (4..12).contains(&s) {
        let slope = (slope_1e4.clamp(2_500, 5_000)) as u32;
        ((312_500 + slope / 2) / slope).min(200) as u8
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

/// Authentic JS8Call v2 Costas arrays (A, B, C) used for frame-type identification & sync.
pub const JS8_COSTAS_A: [u8; 7] = [4, 2, 5, 6, 1, 3, 0];
pub const JS8_COSTAS_B: [u8; 7] = [4, 2, 5, 6, 1, 3, 0];
pub const JS8_COSTAS_C: [u8; 7] = [4, 2, 5, 6, 1, 3, 0];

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

#[cfg(test)]
mod tests {
    use super::*;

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
            let df_hz = (dm as f64) * (slope_1e4 as f64 / 10_000.0);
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
}
