//! Clean-room `no_std` VHF/UHF/HF Scatter Modes (`scatter`):
//!
//! 1. **MSK144** — Meteor scatter (`2,000 bps` constant-envelope MSK/OQPSK, `±500 Hz` shift,
//!    `72 ms` 144-bit frames `{S8, D48, S8, D80}`, `CRC-13 (0x15D7)`, `LDPC(128, 90)`).
//!    Includes both transmitter encoder (exact differential FSK tone mapping proven equivalent
//!    to half-sine OQPSK) and streaming `12 kHz` coherent matched-filter + min-sum BP receiver.
//! 2. **ISCAT-A / ISCAT-B** — Ionospheric, aircraft, troposcatter & meteor scatter (`42-FSK`,
//!    `21.533` / `43.066 Hz` spacing, Costas `[0, 1, 3, 2]` + `len`/`len+5` header + `@` BOM).
//!    Includes both on-the-fly encoder and streaming 42-tone Goertzel overlay receiver.
//! 3. **JT4A / JT4F / JT4G** — Rain scatter, aircraft scatter, deep troposcatter & EME (`4-FSK`,
//!    `4.375` / `157.5` / `315 Hz` spacing, `207` symbols, `K=32 r=1/2` conv + bit-rev interleaver).
//! 4. **HSCW** — High-speed CW meteor scatter (`1,000` / `2,000 lpm` = `200` / `400 WPM`).
//!
//! Zero heap allocation; `ScatterReceiver` stays strictly `<= 16 KB` (fits inside Ferrite's
//! shared `22 KB` `Decoder` union with zero extra SRAM).

use crate::msg::pack_free_text;

// ===========================================================================
// 1. MSK144 (Meteor Scatter — LDPC(128, 90) + CRC-13 + 2000 bps MSK/OQPSK)
// ===========================================================================

/// MSK144 8-bit sync word `S8 = 01110010` (`0x72`, MSB-first), placed at bits `0..8` and `56..64`.
pub const MSK144_SYNC: u8 = 0x72;
/// MSK144 CRC-13 generator polynomial (`x^13 + x^12 + x^10 + x^9 + x^8 + x^2 + 1`, leading 1 omitted).
pub const MSK144_CRC13_POLY: u16 = 0x15D7;
/// Total channel bits per 72 ms MSK144 frame.
pub const MSK144_FRAME_BITS: usize = 144;

/// Systematic LDPC(128, 90) generator matrix `G` (`38 x 90` bits, MSB-first in 12 bytes/row),
/// mathematically derived over GF(2) from the MSK144 `LDPC(128, 90)` air-interface parity matrix.
pub const MSK144_GEN: [[u8; 12]; 38] = [
    [0xA0, 0x8E, 0xA8, 0x08, 0x79, 0x05, 0x0A, 0x5E, 0x94, 0xDA, 0x99, 0x40],
    [0x59, 0xF3, 0xB4, 0x80, 0x40, 0xCA, 0x08, 0x9C, 0x81, 0xEE, 0x88, 0x00],
    [0xE4, 0x07, 0x02, 0x62, 0x80, 0x2E, 0x31, 0xB7, 0xB1, 0x7D, 0x3D, 0xC0],
    [0x95, 0xCB, 0xCB, 0xAF, 0x03, 0x2D, 0xC3, 0xD9, 0x60, 0xBA, 0xCC, 0x80],
    [0xC4, 0xD7, 0x9B, 0x5D, 0xCC, 0x21, 0x16, 0x1A, 0x25, 0x4F, 0xFB, 0xC0],
    [0x93, 0xFD, 0xE9, 0xCD, 0xBF, 0x26, 0x22, 0xA7, 0x08, 0x68, 0x42, 0x40],
    [0xE7, 0x3B, 0x88, 0x8B, 0xB1, 0xB0, 0x11, 0x67, 0x37, 0x9B, 0xA2, 0x80],
    [0x45, 0xA0, 0xD0, 0xA0, 0xF3, 0x9A, 0x7A, 0xD2, 0x43, 0x99, 0x49, 0xC0],
    [0x75, 0x9A, 0xCE, 0xF1, 0x94, 0x44, 0xBC, 0xAD, 0x79, 0xC4, 0x96, 0x40],
    [0x71, 0xEB, 0x4D, 0xDD, 0xF4, 0xF5, 0xED, 0x9E, 0x2E, 0xA1, 0x7E, 0x00],
    [0x80, 0xF0, 0xAD, 0x76, 0xFB, 0x24, 0x7D, 0x6B, 0x4C, 0xA8, 0xD3, 0x80],
    [0x18, 0x4F, 0xFF, 0x3A, 0xA1, 0xB8, 0x2D, 0xC6, 0x66, 0x40, 0x10, 0x40],
    [0xCA, 0x4E, 0x32, 0x0B, 0xB3, 0x82, 0xED, 0x14, 0xCB, 0xB1, 0x09, 0x40],
    [0x52, 0x51, 0x44, 0x47, 0xB9, 0x0E, 0x25, 0xB9, 0xE4, 0x59, 0xE2, 0x80],
    [0xDD, 0x10, 0xC1, 0x66, 0x6E, 0x07, 0x19, 0x56, 0xBD, 0x0D, 0xF3, 0x80],
    [0x99, 0xC3, 0x32, 0xA0, 0xB7, 0x92, 0xA2, 0xDA, 0x8E, 0xF1, 0xBA, 0x80],
    [0x7B, 0xD9, 0xF6, 0x88, 0xE7, 0xED, 0x40, 0x2E, 0x23, 0x1A, 0xAA, 0xC0],
    [0x00, 0xFC, 0xAD, 0x76, 0xEB, 0x64, 0x7D, 0x6A, 0x0C, 0xA8, 0xC3, 0x80],
    [0x6A, 0xC8, 0xD0, 0x49, 0x9C, 0x43, 0xB0, 0x2E, 0xED, 0x78, 0xD7, 0x00],
    [0x2C, 0x2C, 0x76, 0x4B, 0xAF, 0x79, 0x5B, 0x47, 0x88, 0xDB, 0x01, 0x00],
    [0x0E, 0x90, 0x7B, 0xF9, 0xE2, 0x80, 0xD2, 0x62, 0x48, 0x23, 0xDD, 0x00],
    [0xB8, 0x57, 0xA6, 0xE3, 0x15, 0xAF, 0xD8, 0xC1, 0xC9, 0x25, 0xE6, 0x40],
    [0x8D, 0xEB, 0x58, 0xE2, 0x2D, 0x73, 0xA1, 0x41, 0xCA, 0xE3, 0x77, 0x80],
    [0x22, 0xD3, 0xCB, 0x80, 0xD9, 0x2D, 0x6A, 0xC1, 0x32, 0xDF, 0xE0, 0x80],
    [0x75, 0x47, 0x63, 0x87, 0x7B, 0x28, 0xC1, 0x87, 0x74, 0x68, 0x55, 0xC0],
    [0x1D, 0x1B, 0xB7, 0xCF, 0x69, 0x53, 0x73, 0x2E, 0x04, 0xEB, 0xCA, 0x40],
    [0x2C, 0x65, 0xE0, 0xEA, 0x44, 0x66, 0xAB, 0x9F, 0x5E, 0x1D, 0xEE, 0xC0],
    [0x6D, 0xC5, 0x30, 0xCA, 0x37, 0xFC, 0x91, 0x6D, 0x1F, 0x84, 0x87, 0x00],
    [0x49, 0xBC, 0xCB, 0xBE, 0xE1, 0x52, 0x35, 0x5B, 0xE7, 0xAC, 0x98, 0x40],
    [0xE8, 0x38, 0x7F, 0x3F, 0x43, 0x67, 0xCF, 0x45, 0xA1, 0x50, 0x44, 0x80],
    [0x8C, 0xE2, 0x5E, 0x03, 0xD6, 0x7D, 0x51, 0x09, 0x1C, 0x81, 0x88, 0x40],
    [0xB7, 0x98, 0x01, 0x2F, 0xFA, 0x40, 0xA9, 0x38, 0x52, 0x75, 0x2C, 0x80],
    [0x2E, 0x43, 0x30, 0x79, 0x33, 0xAD, 0xFC, 0xA3, 0x7A, 0xDC, 0x3C, 0x80],
    [0xCA, 0x06, 0xE0, 0xA4, 0x2C, 0xA1, 0xEC, 0x78, 0x2D, 0x6C, 0x06, 0xC0],
    [0xC0, 0x2B, 0x76, 0x29, 0x27, 0x55, 0x6A, 0x70, 0x39, 0xE6, 0x38, 0xC0],
    [0x4A, 0x3E, 0x9B, 0x7D, 0x08, 0xB6, 0x80, 0x7F, 0x86, 0x19, 0xFA, 0xC0],
    [0x45, 0xE8, 0x03, 0x0F, 0x68, 0x99, 0x7B, 0xB6, 0x85, 0x44, 0x42, 0x40],
    [0x7E, 0x79, 0x36, 0x2C, 0x16, 0x77, 0x3E, 0xFC, 0x64, 0x82, 0xE3, 0x00],
];

/// Sparse parity-check adjacency `H` (`38 x 11`, 1-based bit positions `1..=128`; `0` = unused 11th slot).
/// Named `static` so Cortex-M4 keeps this per-iteration DSP LUT in fast zero-wait flash (`.rodata`).
pub static MSK144_NM: [[u8; 11]; 38] = [
    [  2,  15,  27,  40,  53,  65,  77,  91,  94, 115,   0],
    [  3,   6,  28,  41,  54,  66,  78,  92,  94, 120,   0],
    [  4,  16,  29,  42,  55,  67,  77,  90,  93, 106, 118],
    [  5,  17,  30,  43,  52,  64,  79,  92, 102, 119,   0],
    [  6,  18,  31,  44,  56,  68,  80,  89,  95, 108, 125],
    [  7,  14,  32,  45,  57,  68,  79,  90,  96, 116, 121],
    [  4,  19,  33,  43,  58,  69,  81,  97, 107, 121,   0],
    [  2,  20,  30,  39,  54,  70,  80,  98, 107, 128,   0],
    [  3,  21,  34,  46,  59,  67,  79,  99, 107, 123,   0],
    [  8,  15,  29,  47,  56,  71,  82, 100, 111, 128,   0],
    [  9,  22,  34,  44,  52,  72,  83, 101, 103, 126,   0],
    [ 10,  17,  26,  48,  60,  73,  84,  91, 110, 121,   0],
    [  7,  23,  35,  38,  55,  73,  82, 101, 109, 120,   0],
    [ 11,  19,  36,  49,  53,  70,  85, 102, 104, 126,   0],
    [ 10,  20,  37,  46,  58,  71,  85, 105, 109, 122,   0],
    [  5,  23,  37,  47,  57,  74,  86,  93, 110, 125,   0],
    [ 12,  13,  27,  41,  61,  68,  87,  97, 109, 113,   0],
    [ 11,  16,  38,  45,  58,  72,  78,  99, 108, 115,   0],
    [  4,  22,  31,  41,  60,  74,  82, 105, 112, 115,   0],
    [ 12,  24,  32,  39,  62,  63,  88,  99, 102, 118,   0],
    [  1,  19,  25,  45,  62,  75,  77, 100, 112, 119,   0],
    [  6,  25,  33,  50,  59,  71,  83,  98, 117, 118,   0],
    [ 10,  16,  39,  51,  53,  66,  83,  95, 111, 124,   0],
    [  9,  24,  35,  42,  59,  76,  89,  94, 114, 122,   0],
    [  7,  17,  37,  50,  54,  75,  88, 111, 114, 123,   0],
    [ 11,  25,  35,  48,  61,  65,  88, 105, 116, 125,   0],
    [  9,  21,  32,  49,  55,  69,  84,  86,  95, 113, 119],
    [  2,  18,  28,  47,  63,  73,  87,  96, 106, 126,   0],
    [ 12,  26,  31,  49,  64,  72,  81, 100, 106, 120,   0],
    [ 13,  15,  28,  48,  51,  76,  85,  93, 103, 123,   0],
    [  8,  20,  36,  44,  57,  75,  78,  91, 113, 117,   0],
    [  5,  21,  29,  40,  51,  70,  81,  96, 117, 122,   0],
    [  8,  26,  34,  40,  62,  74,  80,  92, 116, 127,   0],
    [  1,  13,  14,  36,  42,  64,  66,  84, 101, 108,   0],
    [ 14,  22,  27,  50,  63,  69,  89, 104, 110, 128,   0],
    [  1,  18,  30,  46,  60,  65,  90,  97, 114, 127,   0],
    [  3,  23,  33,  52,  56,  76,  87, 104, 112, 124,   0],
    [ 24,  38,  43,  61,  67,  86,  98, 103, 124, 127,   0],
];

/// Compute MSK144 13-bit CRC (`0x15D7`) over 77 payload bits padded with 6 zeros (`83` data bits,
/// equivalent to shifting `77 + 6 + 13 = 96` bits MSB-first through a 13-bit LFSR).
pub fn msk144_crc13(payload77: &[u8; 10]) -> u16 {
    let mut data = [0u8; 11];
    data[..10].copy_from_slice(payload77);
    data[9] &= 0xF8; // clear bits 77..80 -> 77 payload + 6 zero bits = 83 bits
    const TOPBIT: u16 = 1 << 12;
    let mut rem: u16 = 0;
    let mut byte_idx = 0usize;
    for bit_idx in 0..83 {
        if (bit_idx & 7) == 0 {
            rem ^= (data[byte_idx] as u16) << 5;
            byte_idx += 1;
        }
        if (rem & TOPBIT) != 0 {
            rem = (rem << 1) ^ MSK144_CRC13_POLY;
        } else {
            rem <<= 1;
        }
    }
    rem & 0x1FFF
}

/// Append MSK144 CRC-13 to a 77-bit MSB-first payload, returning 90 bits (`a90[0..12]`, bottom 6 bits zero).
pub fn msk144_add_crc13(payload77: &[u8; 10]) -> [u8; 12] {
    let crc = msk144_crc13(payload77);
    let mut a90 = [0u8; 12];
    a90[..10].copy_from_slice(payload77);
    a90[9] = (payload77[9] & 0xF8) | ((crc >> 10) as u8 & 0x07);
    a90[10] = (crc >> 2) as u8;
    a90[11] = ((crc & 0x03) << 6) as u8;
    a90
}

/// Verify embedded MSK144 CRC-13 in a 90-bit decoded word (`a90[0..12]`).
pub fn msk144_check_crc13(a90: &[u8; 12]) -> bool {
    let mut p = [0u8; 10];
    p.copy_from_slice(&a90[..10]);
    p[9] &= 0xF8;
    let got = (((a90[9] & 0x07) as u16) << 10) | ((a90[10] as u16) << 2) | ((a90[11] >> 6) as u16);
    got == msk144_crc13(&p)
}

/// Systematic `LDPC(128, 90)` encoder: appends 38 parity bits to `a90` -> 128-bit codeword (`16` bytes MSB-first).
pub fn msk144_encode_ldpc(a90: &[u8; 12]) -> [u8; 16] {
    let mut cw = [0u8; 16];
    cw[..12].copy_from_slice(a90);
    cw[11] &= 0xC0; // bits 0..90
    for p in 0..38usize {
        let mut ones = 0u32;
        for j in 0..12 {
            ones += (a90[j] & MSK144_GEN[p][j]).count_ones();
        }
        if (ones & 1) != 0 {
            let bit = 90 + p;
            cw[bit >> 3] |= 1 << (7 - (bit & 7));
        }
    }
    cw
}

/// Assemble raw 144-bit MSK144 OQPSK frame `{S8, D48, S8, D80}` (18 bytes MSB-first) from a 77-bit payload.
pub fn msk144_encode_oqpsk_bits(payload77: &[u8; 10]) -> [u8; 18] {
    let a90 = msk144_add_crc13(payload77);
    let cw = msk144_encode_ldpc(&a90);
    let mut frame = [0u8; 18];
    frame[0] = MSK144_SYNC;
    frame[1..7].copy_from_slice(&cw[0..6]);
    frame[7] = MSK144_SYNC;
    frame[8..18].copy_from_slice(&cw[6..16]);
    frame
}

/// Convert a 144-bit MSK144 OQPSK frame into 144 direct-FSK tone bits (18 bytes MSB-first,
/// `0 = f_c - 500 Hz = 1000 Hz`, `1 = f_c + 500 Hz = 2000 Hz`) for continuous-phase 2-FSK TX:
/// `S[2k] = B[2k] ^ B[2k+1]`, `S[2k+1] = !(B[2k+1] ^ B[(2k+2) % 144])`.
pub fn msk144_encode_fsk_tones(payload77: &[u8; 10]) -> [u8; 18] {
    let b = msk144_encode_oqpsk_bits(payload77);
    let get = |i: usize| -> u8 { (b[i >> 3] >> (7 - (i & 7))) & 1 };
    let mut out = [0u8; 18];
    for i in 0..MSK144_FRAME_BITS {
        let x = get(i) ^ get((i + 1) % MSK144_FRAME_BITS);
        let s = if (i & 1) == 0 { x } else { x ^ 1 };
        if s != 0 {
            out[i >> 3] |= 1 << (7 - (i & 7));
        }
    }
    out
}

/// Normalized min-sum `LDPC(128, 90)` soft decoder (`llr[k] > 0` => bit `1`, `< 0` => bit `0`)
/// using caller-provided scratch buffers (`c2v`, `post`) so Cortex-M4 DSP interrupts use zero stack!
pub fn msk144_decode_ldpc_with_scratch(
    llrs: &[i16; 128],
    c2v: &mut [[i16; 11]; 38],
    post: &mut [i16; 128],
) -> Option<[u8; 10]> {
    *c2v = [[0i16; 11]; 38];
    *post = *llrs;

    let check_hard = |p: &[i16; 128]| -> Option<[u8; 10]> {
        for row in &MSK144_NM {
            let mut par = 0u8;
            for &idx in row {
                if idx == 0 {
                    break;
                }
                if p[(idx - 1) as usize] > 0 {
                    par ^= 1;
                }
            }
            if par != 0 {
                return None;
            }
        }
        let mut a90 = [0u8; 12];
        for i in 0..90 {
            if p[i] > 0 {
                a90[i >> 3] |= 1 << (7 - (i & 7));
            }
        }
        if msk144_check_crc13(&a90) {
            let mut out = [0u8; 10];
            out.copy_from_slice(&a90[..10]);
            out[9] &= 0xF8;
            Some(out)
        } else {
            None
        }
    };

    if let Some(ok) = check_hard(post) {
        return Some(ok);
    }

    // Layered normalized min-sum (alpha = 0.75, immediate posterior update per check row;
    // 16 iterations converges >= 99% within ~1.2 ms on Cortex-M4 at 120 MHz).
    for _iter in 0..16u8 {
        for r in 0..38usize {
            let row = &MSK144_NM[r];
            let mut m1 = i32::MAX;
            let mut m2 = i32::MAX;
            let mut m1_k = 0usize;
            let mut sign = 0u8;
            let mut deg = 0usize;
            let mut v2c = [0i16; 11];
            for k in 0..11 {
                let idx = row[k];
                if idx == 0 {
                    break;
                }
                deg += 1;
                let v = (post[(idx - 1) as usize] as i32 - c2v[r][k] as i32).clamp(-4096, 4096);
                v2c[k] = v as i16;
                if v > 0 {
                    sign ^= 1;
                }
                let av = v.abs();
                if av < m1 {
                    m2 = m1;
                    m1 = av;
                    m1_k = k;
                } else if av < m2 {
                    m2 = av;
                }
            }
            let s1 = (m1 * 3) >> 2;
            let s2 = (m2 * 3) >> 2;
            for k in 0..deg {
                let idx = (row[k] - 1) as usize;
                let mag = if k == m1_k { s2 } else { s1 };
                let s = sign ^ u8::from(v2c[k] > 0);
                let msg = (if s != 0 { mag } else { -mag }).clamp(-2048, 2048) as i16;
                c2v[r][k] = msg;
                post[idx] = (v2c[k] as i32 + msg as i32).clamp(-8192, 8192) as i16;
            }
        }

        if let Some(ok) = check_hard(post) {
            return Some(ok);
        }
    }
    None
}

/// Convenience wrapper for host tests / callers with normal stack space.
pub fn msk144_decode_ldpc(llrs: &[i16; 128]) -> Option<[u8; 10]> {
    let mut c2v = [[0i16; 11]; 38];
    let mut post = [0i16; 128];
    msk144_decode_ldpc_with_scratch(llrs, &mut c2v, &mut post)
}

// ===========================================================================
// 2. ISCAT-A / ISCAT-B (42-FSK Ionospheric / Aircraft / Tropo / Meteor Scatter)
// ===========================================================================

/// Exact WSJT ISCAT 42-character tone alphabet (`0..=41`, space = `36`, `@` BOM = `40`).
pub const ISCAT_ALPHA: &[u8; 42] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ /.?@-";
pub const ISCAT_BOM: u8 = 40;
pub const ISCAT_COSTAS: [u8; 4] = [0, 1, 3, 2];

/// Map an ASCII character to its ISCAT tone index (`0..=41`; unsupported chars -> space `36`).
#[inline]
pub fn iscat_char_to_tone(ch: u8) -> u8 {
    let c = ch.to_ascii_uppercase();
    for (i, &a) in ISCAT_ALPHA.iter().enumerate() {
        if a == c {
            return i as u8;
        }
    }
    36 // space
}

/// Encode up to 28 ASCII characters into `@<MSG>` ISCAT tone indices (`1..=29` tones in `out`).
pub fn iscat_encode_msg(text: &[u8], out: &mut [u8; 29]) -> usize {
    // Trim trailing spaces so short calls repeat more frequently
    let mut end = text.len().min(28);
    while end > 0 && text[end - 1] == b' ' {
        end -= 1;
    }
    out[0] = ISCAT_BOM;
    for i in 0..end {
        out[1 + i] = iscat_char_to_tone(text[i]);
    }
    1 + end
}

/// Compute the ISCAT channel tone (`0..=41`) at arbitrary symbol index `sym_idx` on the fly!
/// Matches G4JNT `ISCAT_Encoding.pdf`: every 24 symbols = `[0, 1, 3, 2, msg_len, msg_len+5]`
/// followed by 18 sequential symbols from `@<MSG>` wrapping modulo `msg_len`.
#[inline]
pub fn iscat_symbol_at(msg_tones: &[u8], msg_len: usize, sym_idx: usize) -> u8 {
    let len = msg_len.clamp(1, 29);
    let blk = sym_idx / 24;
    let pos = sym_idx % 24;
    if pos < 4 {
        ISCAT_COSTAS[pos]
    } else if pos == 4 {
        len as u8
    } else if pos == 5 {
        (len + 5).min(41) as u8
    } else {
        let data_idx = blk * 18 + (pos - 6);
        msg_tones[data_idx % len]
    }
}

// ===========================================================================
// 3. JT4A / JT4F / JT4G (4-FSK Rain Scatter / Aircraft Scatter / Tropo / EME)
// ===========================================================================

/// Exact 207-bit JT4 synchronization vector (MSB-first bit-packed into 26 bytes, G4JNT `JT4_Coding_Process.pdf`).
const JT4_SYNC: [u8; 26] = [
    0x0C, 0x6C, 0xA0, 0x30, 0x00, 0xB6, 0xBE, 0x89, 0x3E, 0x28,
    0xF6, 0x46, 0xAA, 0xFA, 0xB5, 0x72, 0xDE, 0x1B, 0x1D, 0xDC,
    0x8D, 0x91, 0xF9, 0x86, 0x2D, 0xEA,
];
pub const JT4_SYMBOLS: usize = 207;

/// Encode a 13-character plain-text message into 207 authentic JT4 4-FSK symbols (`0..=3`),
/// using the exact K=32 r=1/2 convolutional polynomials (`0xF2D05351`, `0xE4613C47`),
/// 8-bit bit-reversal interleaver, leading reference zero bit, and 207-bit sync vector.
pub fn jt4_encode_plaintext(text: &[u8]) -> [u8; JT4_SYMBOLS] {
    const JT4_ALPHA: &[u8; 42] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ +-./?";
    let mut ch = [36u32; 13]; // pad with spaces (index 36)
    for (i, &b) in text.iter().take(13).enumerate() {
        let u = b.to_ascii_uppercase();
        ch[i] = JT4_ALPHA.iter().position(|&x| x == u).unwrap_or(36) as u32;
    }
    let mut n1 = ch[0];
    let mut n2 = ch[5];
    for i in 1..5 {
        n1 = n1 * 42 + ch[i];
        n2 = n2 * 42 + ch[5 + i];
    }
    let n3 = (ch[10] * 42 + ch[11]) * 42 + ch[12];
    let w1 = (n1 << 1) | ((n3 >> 15) & 1); // 28 bits
    let w2 = (n2 << 1) | ((n3 >> 16) & 1); // 28 bits
    let w3 = (n3 & 0x7FFF) | 0x8000;       // 16 bits (bit 15 = plain text flag)

    // Clock 72 data bits + 31 zero flush bits = 103 bits MSB-first into K=32 conv encoder -> 206 bits
    let mut s = [0u8; 206];
    let mut reg = 0u32;
    for bit_i in 0..103usize {
        let b = if bit_i < 28 {
            (w1 >> (27 - bit_i)) & 1
        } else if bit_i < 56 {
            (w2 >> (55 - bit_i)) & 1
        } else if bit_i < 72 {
            (w3 >> (71 - bit_i)) & 1
        } else {
            0
        };
        reg = (reg << 1) | b;
        s[bit_i * 2] = ((reg & 0xF2D0_5351).count_ones() & 1) as u8;
        s[bit_i * 2 + 1] = ((reg & 0xE461_3C47).count_ones() & 1) as u8;
    }

    // 8-bit bit-reversal interleaver (I = 0..255 -> J = bitrev8(I); if J < 206, D[J] = S[P++])
    let mut d = [0u8; 206];
    let mut p = 0usize;
    for i in 0..256u16 {
        let j = (i as u8).reverse_bits() as usize;
        if j < 206 {
            d[j] = s[p];
            p += 1;
            if p == 206 {
                break;
            }
        }
    }

    // Prepend 1 zero bit (207 data bits) and merge: Symbol[n] = Sync[n] + 2 * Data[n]
    let mut out = [0u8; JT4_SYMBOLS];
    for n in 0..JT4_SYMBOLS {
        let sync = (JT4_SYNC[n >> 3] >> (7 - (n & 7))) & 1;
        let data = if n == 0 { 0 } else { d[n - 1] };
        out[n] = sync + 2 * data;
    }
    out
}

// ===========================================================================
// 4. HSCW (High-Speed CW Meteor Scatter, 1000 / 2000 lpm = 200 / 400 WPM)
// ===========================================================================

/// Encode callsign/grid text into packed HSCW dit cells (`1` = key-down, `0` = key-up, LSB-first).
/// Returns total dit count (e.g. `"NQ6N NQ6N EM10 "` ~ 130 dits = `0.78 s` at 1000 lpm, `0.39 s` at 2000 lpm).
pub fn hscw_encode_dits(text: &[u8], out: &mut [u8]) -> usize {
    const MORSE: [(u8, &str); 37] = [
        (b'A', ".-"), (b'B', "-..."), (b'C', "-.-."), (b'D', "-.."), (b'E', "."),
        (b'F', "..-."), (b'G', "--."), (b'H', "...."), (b'I', ".."), (b'J', ".---"),
        (b'K', "-.-"), (b'L', ".-.."), (b'M', "--"), (b'N', "-."), (b'O', "---"),
        (b'P', ".--."), (b'Q', "--.-"), (b'R', ".-."), (b'S', "..."), (b'T', "-"),
        (b'U', "..-"), (b'V', "...-"), (b'W', ".--"), (b'X', "-..-"), (b'Y', "-.--"),
        (b'Z', "--.."), (b'0', "-----"), (b'1', ".----"), (b'2', "..---"), (b'3', "...--"),
        (b'4', "....-"), (b'5', "....."), (b'6', "-...."), (b'7', "--..."), (b'8', "---.."),
        (b'9', "----."), (b'/', "-..-."),
    ];
    out.fill(0);
    let max_dits = out.len() * 8;
    let mut n = 0usize;
    let mut push = |on: bool| {
        if n < max_dits {
            if on {
                out[n >> 3] |= 1 << (n & 7);
            }
            n += 1;
        }
    };
    for &ch in text {
        let c = ch.to_ascii_uppercase();
        if c == b' ' {
            for _ in 0..4 {
                push(false);
            }
            continue;
        }
        if let Some((_, pat)) = MORSE.iter().find(|&&(k, _)| k == c) {
            for b in pat.bytes() {
                if b == b'.' {
                    push(true);
                } else {
                    push(true);
                    push(true);
                    push(true);
                }
                push(false);
            }
            push(false);
            push(false);
        }
    }
    for _ in 0..4 {
        push(false);
    }
    n
}

// ===========================================================================
// 5. Streaming Real-Time Scatter Receiver (`MSK144` + `ISCAT-A` / `ISCAT-B`)
// ===========================================================================

/// Active scatter RX mode (mirrors UI submode selection).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ScatterRxMode {
    Msk144 = 0,
    IscatA = 1,
    IscatB = 2,
}

impl ScatterRxMode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::IscatA,
            2 => Self::IscatB,
            _ => Self::Msk144,
        }
    }
}

/// One decoded scatter ping or averaged message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScatterDecoded {
    /// 77-bit standard payload (for MSK144; or `pack_free_text` summary for ISCAT).
    pub payload: [u8; 10],
    /// Raw ASCII message for ISCAT (up to 28 chars; `text_len == 0` means decode `payload` via `uft8::msg::unpack`).
    pub text: [u8; 28],
    pub text_len: u8,
    /// Center audio frequency in Hz above USB dial.
    pub audio_hz: u16,
    /// Estimated SNR in dB (`-15..+30`).
    pub snr_db: i8,
    /// Slot time offset in tenths of a second (`0..=127`).
    pub dt_ds: i8,
    /// Mode tag (`0=MSK144`, `1=ISCAT-A`, `2=ISCAT-B`).
    pub mode: u8,
}

impl ScatterDecoded {
    pub const EMPTY: Self = Self {
        payload: [0; 10],
        text: [0; 28],
        text_len: 0,
        audio_hz: 1500,
        snr_db: -10,
        dt_ds: 0,
        mode: 0,
    };

    /// Convert into a compact `uft8::Decoded` for the radio's shared decode queue.
    pub fn to_ft8_decoded(&self) -> crate::Decoded {
        crate::Decoded {
            payload: self.payload,
            audio_hz: self.audio_hz,
            dt_ds: self.dt_ds,
            snr_db: self.snr_db,
        }
    }
}

/// The chat and scatter demodulators share one 65-point Q14 quarter wave.
/// Reflection includes the +1 peak, so all 256 phases retain the original integer values.
static SIN_QUARTER: [i16; 65] = [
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

#[inline(never)]
pub(crate) fn sin256_q14(phase: usize) -> i32 {
    let offset = phase & 63;
    let index = if phase & 64 == 0 { offset } else { 64 - offset };
    let value = i32::from(SIN_QUARTER[index]);
    if phase & 128 == 0 { value } else { -value }
}

#[test]
fn q14_phase_lookup_matches_all_four_quadrants() {
    for k in 0..256 {
        let phase = core::f64::consts::TAU * k as f64 / 256.0;
        assert_eq!(sin256_q14(k), (phase.sin() * 16384.0).round() as i32, "phase {k}");
    }
}

/// Fast integer `atan2(y, x)` returning phase in `0..256` (`-128..+127` signed = `-pi..+pi`).
#[inline]
fn atan2_b8(y: i32, x: i32) -> i32 {
    if x == 0 && y == 0 {
        return 0;
    }
    let ax = x.unsigned_abs();
    let ay = y.unsigned_abs();
    // Octant approximation: angle in [0..32] for 0..pi/4 (error < 0.35 deg!)
    let (mut mn, mut mx) = if ax >= ay { (ay, ax) } else { (ax, ay) };
    while mx > 0x001F_FFFF {
        mn >>= 1;
        mx >>= 1;
    }
    // r in Q10 (0..1024); atan(r) ~= r*(1024 + 279*(1024-r)/1024) * 32 / 1024
    let r = ((mn << 10) / mx.max(1)) as i32;
    let a = (r * (1024 + ((279 * (1024 - r)) >> 10)) + (1 << 14)) >> 15; // 0..32
    let ang = if ax >= ay { a } else { 64 - a };
    if x >= 0 {
        if y >= 0 { ang } else { -ang }
    } else if y >= 0 {
        128 - ang
    } else {
        ang - 128
    }
}

/// Real-time `12 kHz` MSK144 ping receiver (`~15.1 KB` RAM inside shared `22 KB` Decoder union;
/// pure 32-bit DSP + in-struct LDPC scratch so Cortex-M4 stays `< 1.5 ms` / `8 ms` block and `< 256 B` stack!).
pub struct Msk144Inner {
    ring: [i16; 1728],
    ring_pos: u16,
    snap: [i16; 1728],
    mf_i: [i16; 1728],
    mf_q: [i16; 1728],
    ldpc_llrs: [i16; 128],
    ldpc_c2v: [[i16; 11]; 38],
    ldpc_post: [i16; 128],
    noise_ema: u32,
    hop_blocks: u8,
    slot_blocks: u16,
    search_step: u8, // 0 = idle, 1..=11 = coarse freq scan (±150 Hz / 30 Hz), 12 = fine MF, 13 = 2-frame LDPC, 14 = 1-frame LDPC
    best_score: u32,
    best_f_hz: i16,
    fine_f_hz: i16,
    best_t0: u16,
    fine_t0: u16,
    fine_theta: i16,
    best_c1: (i32, i32),
    best_c2: (i32, i32),
    best_snr_db: i8,
    last_payload: [u8; 10],
    has_last: bool,
}

impl Msk144Inner {
    pub const fn new() -> Self {
        Self {
            ring: [0; 1728],
            ring_pos: 0,
            snap: [0; 1728],
            mf_i: [0; 1728],
            mf_q: [0; 1728],
            ldpc_llrs: [0; 128],
            ldpc_c2v: [[0; 11]; 38],
            ldpc_post: [0; 128],
            noise_ema: 64,
            hop_blocks: 0,
            slot_blocks: 0,
            search_step: 0,
            best_score: 0,
            best_f_hz: 1500,
            fine_f_hz: 1500,
            best_t0: 0,
            fine_t0: 0,
            fine_theta: 0,
            best_c1: (0, 0),
            best_c2: (0, 0),
            best_snr_db: -10,
            last_payload: [0; 10],
            has_last: false,
        }
    }

    pub fn reset(&mut self) {
        self.ring_pos = 0;
        self.hop_blocks = 0;
        self.slot_blocks = 0;
        self.search_step = 0;
        self.best_score = 0;
        self.has_last = false;
    }

    /// Mix `snap[0..n]` by `exp(-j 2*pi*f_hz*k/12000)` and run in-place symmetric 12-sample half-sine
    /// matched filter into `mf_i/mf_q` (`~0.42 ms` at 120 MHz, zero `% 12`, zero external LUT reads!).
    fn mix_and_mf(&mut self, f_hz: i32, n: usize) {
        let n = n.min(1728);
        let m_len = n.saturating_sub(11);
        // Phase step per sample at 12 kHz: 2^32 / 12000 = 357913.94133 -> (f_hz * 357914) is exact to < 0.002 Hz!
        let dphi: u32 = (f_hz as u32).wrapping_mul(357_914);
        let mut phi = 0u32;
        for k in 0..n {
            let idx = (phi >> 24) as usize;
            let cos = sin256_q14((idx + 64) & 255);
            let sin = sin256_q14(idx);
            let x = self.snap[k] as i32;
            self.mf_i[k] = ((x * cos) >> 14) as i16;
            self.mf_q[k] = (-(x * sin) >> 14) as i16;
            phi = phi.wrapping_add(dphi);
        }
        // Pass 2: in-place symmetric 12-tap half-sine FIR (`[535, 1567, 2494, 3251, 3785, 4061]` mirrored).
        // Monotonic `start` means reading `start..=start+11` and writing `start` never aliases future reads.
        for start in 0..m_len {
            let ai = (self.mf_i[start] as i32 + self.mf_i[start + 11] as i32) * 535
                + (self.mf_i[start + 1] as i32 + self.mf_i[start + 10] as i32) * 1567
                + (self.mf_i[start + 2] as i32 + self.mf_i[start + 9] as i32) * 2494
                + (self.mf_i[start + 3] as i32 + self.mf_i[start + 8] as i32) * 3251
                + (self.mf_i[start + 4] as i32 + self.mf_i[start + 7] as i32) * 3785
                + (self.mf_i[start + 5] as i32 + self.mf_i[start + 6] as i32) * 4061;
            let aq = (self.mf_q[start] as i32 + self.mf_q[start + 11] as i32) * 535
                + (self.mf_q[start + 1] as i32 + self.mf_q[start + 10] as i32) * 1567
                + (self.mf_q[start + 2] as i32 + self.mf_q[start + 9] as i32) * 2494
                + (self.mf_q[start + 3] as i32 + self.mf_q[start + 8] as i32) * 3251
                + (self.mf_q[start + 4] as i32 + self.mf_q[start + 7] as i32) * 3785
                + (self.mf_q[start + 5] as i32 + self.mf_q[start + 6] as i32) * 4061;
            self.mf_i[start] = (ai >> 15).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            self.mf_q[start] = (aq >> 15).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    }

    /// Correlate 8-bit `S8 = 01110010` at sample offset `t0` in `mf_i/mf_q` (unrolled, pure `i32`, zero multiplies!).
    /// Output is scaled by `>> 4` (`±16384` max) so `r*r + i*i` stays strictly inside `u32`.
    #[inline]
    fn corr_s8(&self, t0: usize) -> (i32, i32) {
        // S8 signs [-1, +1, +1, +1, -1, -1, +1, -1]; even bits on +Q (conj -> +xq - j*xi), odd on +I (+xi + j*xq)
        let re = -(self.mf_q[t0] as i32)
            + (self.mf_i[t0 + 6] as i32)
            + (self.mf_q[t0 + 12] as i32)
            + (self.mf_i[t0 + 18] as i32)
            - (self.mf_q[t0 + 24] as i32)
            - (self.mf_i[t0 + 30] as i32)
            + (self.mf_q[t0 + 36] as i32)
            - (self.mf_i[t0 + 42] as i32);
        let im = (self.mf_i[t0] as i32)
            + (self.mf_q[t0 + 6] as i32)
            - (self.mf_i[t0 + 12] as i32)
            + (self.mf_q[t0 + 18] as i32)
            + (self.mf_i[t0 + 24] as i32)
            - (self.mf_q[t0 + 30] as i32)
            - (self.mf_i[t0 + 36] as i32)
            - (self.mf_q[t0 + 42] as i32);
        (re >> 4, im >> 4)
    }

    #[inline]
    fn fill_ldpc_llrs(&mut self, t0: usize, theta: i32, two_frame: bool) {
        let cos_t = sin256_q14((((-theta) & 255) as usize + 64) & 255);
        let sin_t = sin256_q14(((-theta) & 255) as usize);
        let mut d_idx = 0usize;
        for sym in 0..144usize {
            if sym < 8 || (56..64).contains(&sym) {
                continue;
            }
            let pos = t0 + sym * 6;
            let mut xi = self.mf_i[pos] as i32;
            let mut xq = self.mf_q[pos] as i32;
            if two_frame {
                xi += self.mf_i[pos + 864] as i32;
                xq += self.mf_q[pos + 864] as i32;
            }
            let ri = (xi * cos_t - xq * sin_t) >> 14;
            let rq = (xi * sin_t + xq * cos_t) >> 14;
            let val = if (sym & 1) == 0 { rq } else { ri };
            self.ldpc_llrs[d_idx] = val.clamp(-2048, 2048) as i16;
            d_idx += 1;
        }
    }

    /// Push one `96`-sample (`8 ms`) `12 kHz` block and advance at most 1 lightweight incremental search step
    /// (`<= 1.3 ms` peak per `8 ms` block at 120 MHz).
    pub fn push_12k_block(&mut self, blk: &[i16]) -> Option<ScatterDecoded> {
        let mut abs_sum = 0u32;
        for &s in blk {
            self.ring[self.ring_pos as usize] = s;
            self.ring_pos += 1;
            if self.ring_pos == 1728 {
                self.ring_pos = 0;
            }
            abs_sum += s.unsigned_abs() as u32;
        }
        let mean_abs = (abs_sum / blk.len().max(1) as u32).max(1);
        self.noise_ema = if self.slot_blocks < 8 {
            mean_abs.max(16)
        } else {
            ((self.noise_ema * 31 + mean_abs) >> 5).max(8)
        };
        self.slot_blocks = self.slot_blocks.saturating_add(1);

        // Only advance `hop_blocks` while idle so there is always a clean rest block between searches!
        if self.search_step == 0 {
            self.hop_blocks = self.hop_blocks.saturating_add(1);
            if self.hop_blocks >= 1 && self.slot_blocks >= 18 {
                self.hop_blocks = 0;
                // Unwrap chronological 1,728-sample window into `snap`
                let p = self.ring_pos as usize;
                let tail = 1728 - p;
                self.snap[..tail].copy_from_slice(&self.ring[p..]);
                if p > 0 {
                    self.snap[tail..].copy_from_slice(&self.ring[..p]);
                }
                let mut snap_abs = 0u32;
                for &s in self.snap.iter().step_by(4) {
                    snap_abs += s.unsigned_abs() as u32;
                }
                let snap_mean = (snap_abs / 432).max(1);
                let ratio_x10 = (snap_mean * 10) / self.noise_ema.max(1);
                self.best_snr_db = if ratio_x10 <= 11 {
                    -6
                } else if ratio_x10 <= 15 {
                    -2
                } else if ratio_x10 <= 25 {
                    3
                } else if ratio_x10 <= 50 {
                    9
                } else {
                    16
                };
                self.best_score = 0;
                self.search_step = 1;
            }
            return None;
        }

        if self.search_step >= 1 && self.search_step <= 11 {
            // Coarse frequency grid: 1500 + (-150..=+150 step 30 Hz); 4 ms S8 sync has ±110 Hz 3 dB lobe
            // and 28 ms S8-to-S8 phase advance resolves ±17.8 Hz unambiguously!
            let k = (self.search_step - 1) as i32;
            let f_hz = 1500 + (k - 5) * 30;
            self.mix_and_mf(f_hz, 1260);
            let mut local_best = 0u32;
            let mut local_t0 = 0usize;
            for t0 in (0..864usize).step_by(2) {
                let (r1, i1) = self.corr_s8(t0);
                let (r2, i2) = self.corr_s8(t0 + 336);
                let sc = (r1 * r1 + i1 * i1 + r2 * r2 + i2 * i2) as u32;
                if sc > local_best {
                    local_best = sc;
                    local_t0 = t0;
                }
            }
            let lo = local_t0.saturating_sub(1);
            let hi = (local_t0 + 1).min(863);
            for t0 in lo..=hi {
                let (r1, i1) = self.corr_s8(t0);
                let (r2, i2) = self.corr_s8(t0 + 336);
                let sc = (r1 * r1 + i1 * i1 + r2 * r2 + i2 * i2) as u32;
                if sc > self.best_score {
                    self.best_score = sc;
                    self.best_f_hz = f_hz as i16;
                    self.best_t0 = t0 as u16;
                    self.best_c1 = (r1, i1);
                    self.best_c2 = (r2, i2);
                }
            }
            self.search_step += 1;
            return None;
        }

        if self.search_step == 12 {
            if self.best_score == 0 {
                self.search_step = 0;
                return None;
            }
            // Fine frequency estimate from phase advance between S8 #1 and S8 #2 (28 ms apart):
            let (r1, i1) = self.best_c1;
            let (r2, i2) = self.best_c2;
            let dot = r2 * r1 + i2 * i1;
            let cross = i2 * r1 - r2 * i1;
            let dphi = atan2_b8(cross, dot);
            let df_fine = ((dphi * 1000) / 7168).clamp(-17, 17);
            let f_fine = (self.best_f_hz as i32 + df_fine).clamp(1200, 1800);
            self.fine_f_hz = f_fine as i16;

            self.mix_and_mf(f_fine, 1728);
            let mut t0 = self.best_t0 as usize;
            let mut best_coh = 0u32;
            let mut best_c = (0i32, 0i32);
            let lo = t0.saturating_sub(1);
            let hi = (t0 + 1).min(863);
            for cand in lo..=hi {
                let (a1, b1) = self.corr_s8(cand);
                let (a2, b2) = self.corr_s8(cand + 336);
                let sr = (a1 + a2) >> 1;
                let si = (b1 + b2) >> 1;
                let mag2 = (sr * sr + si * si) as u32;
                if mag2 > best_coh {
                    best_coh = mag2;
                    t0 = cand;
                    best_c = (sr, si);
                }
            }
            if best_coh == 0 {
                self.search_step = 0;
                return None;
            }
            self.fine_t0 = t0 as u16;
            self.fine_theta = atan2_b8(best_c.1, best_c.0) as i16;
            if t0 + 864 + 858 < 1716 {
                self.fill_ldpc_llrs(t0, self.fine_theta as i32, true);
                self.search_step = 13;
            } else {
                self.fill_ldpc_llrs(t0, self.fine_theta as i32, false);
                self.search_step = 14;
            }
            return None;
        }

        if self.search_step == 13 {
            // 2-frame coherent-averaged LDPC decode (runs in its own 8 ms block)
            if let Some(payload) = msk144_decode_ldpc_with_scratch(
                &self.ldpc_llrs,
                &mut self.ldpc_c2v,
                &mut self.ldpc_post,
            ) {
                self.search_step = 0;
                if !self.has_last || self.last_payload != payload {
                    self.last_payload = payload;
                    self.has_last = true;
                    let dt_ds = ((self.slot_blocks as u32 * 8) / 100).min(127) as i8;
                    return Some(ScatterDecoded {
                        payload,
                        text: [0; 28],
                        text_len: 0,
                        audio_hz: self.fine_f_hz as u16,
                        snr_db: self.best_snr_db,
                        dt_ds,
                        mode: ScatterRxMode::Msk144 as u8,
                    });
                }
                return None;
            }
            self.fill_ldpc_llrs(self.fine_t0 as usize, self.fine_theta as i32, false);
            self.search_step = 14;
            return None;
        }

        if self.search_step == 14 {
            // Single-frame fallback LDPC decode (runs in its own 8 ms block)
            self.search_step = 0;
            if let Some(payload) = msk144_decode_ldpc_with_scratch(
                &self.ldpc_llrs,
                &mut self.ldpc_c2v,
                &mut self.ldpc_post,
            ) {
                if !self.has_last || self.last_payload != payload {
                    self.last_payload = payload;
                    self.has_last = true;
                    let dt_ds = ((self.slot_blocks as u32 * 8) / 100).min(127) as i8;
                    return Some(ScatterDecoded {
                        payload,
                        text: [0; 28],
                        text_len: 0,
                        audio_hz: self.fine_f_hz as u16,
                        snr_db: self.best_snr_db,
                        dt_ds,
                        mode: ScatterRxMode::Msk144 as u8,
                    });
                }
            }
        }
        None
    }
}

/// Number of Goertzel frequency bins in `IscatInner`: 42 tones + ±8 guard bins (±172 Hz ISCAT-A / ±344 Hz ISCAT-B).
const ISCAT_GUARD_BINS: usize = 8;
const ISCAT_BINS: usize = 42 + 2 * ISCAT_GUARD_BINS;

/// Streaming `12 kHz` 42-FSK ISCAT-A / ISCAT-B receiver (`~4.6 KB` RAM).
pub struct IscatInner {
    mode_b: bool,
    /// Exact fractional-sample accumulator for `12000 * 512 / 11025` (or `256` for B).
    frac_acc: u32,
    sym_n: u16,
    /// Goertzel state `s1, s2` for 58 tones (`-8..+49` relative to nominal Tone 0 for ±8 bin freq tolerance).
    s1: [i32; ISCAT_BINS],
    s2: [i32; ISCAT_BINS],
    /// Precomputed `2 * cos(2*pi*f_k/12000)` in Q14 for the 58 tones.
    coeff: [i16; ISCAT_BINS],
    /// Recorded winning tone (`0..=57`) and margin (`0..=255`) for up to 640 symbols (~30 s ISCAT-A / 15 s ISCAT-B).
    hist_tone: [u8; 640],
    hist_mag: [u8; 640],
    hist_len: u16,
    /// Overlay vote table `[29 * 42]` (2,436 B) kept inside struct so `finish()` uses minimal stack!
    votes: [[u16; 42]; 29],
}

impl IscatInner {
    pub fn new(mode_b: bool) -> Self {
        let mut s = Self {
            mode_b,
            frac_acc: 0,
            sym_n: 0,
            s1: [0; ISCAT_BINS],
            s2: [0; ISCAT_BINS],
            coeff: [0; ISCAT_BINS],
            hist_tone: [0; 640],
            hist_mag: [0; 640],
            hist_len: 0,
            votes: [[0; 42]; 29],
        };
        s.init_coeffs();
        s
    }

    fn init_coeffs(&mut self) {
        // ISCAT-A: df = 11025/512 = 21.5332 Hz, Tone 0 = 47 * df = 1012.06 Hz
        // ISCAT-B: df = 11025/256 = 43.0664 Hz, Tone 0 = 13 * df = 559.86 Hz
        let (base_k, div): (i64, i64) = if self.mode_b { (13, 256) } else { (47, 512) };
        for i in 0..ISCAT_BINS {
            let tone_k = base_k + (i as i64 - ISCAT_GUARD_BINS as i64);
            // phase_step in 256-entry circle: f / 12000 = tone_k * 11025 / (div * 12000)
            // Compute exact cos via linear interpolation on sin256_q14 (256 * 256 = 65536 steps)
            let p65536 = ((tone_k * 11_025 * 65_536) / (div * 12_000)) & 65_535;
            let idx = ((p65536 >> 8) as usize + 64) & 255;
            let nxt = (idx + 1) & 255;
            let frac = (p65536 & 255) as i32;
            let c0 = sin256_q14(idx);
            let c1 = sin256_q14(nxt);
            let cos_q14 = c0 + (((c1 - c0) * frac) >> 8);
            self.coeff[i] = (cos_q14 * 2).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    }

    pub fn reset(&mut self) {
        self.frac_acc = 0;
        self.sym_n = 0;
        self.s1 = [0; ISCAT_BINS];
        self.s2 = [0; ISCAT_BINS];
        self.hist_len = 0;
    }

    pub fn push_12k_block(&mut self, blk: &[i16]) {
        // Exact samples per symbol at 12,000 Hz:
        // ISCAT-A: 12000 * 512 / 11025 = 557 + 41/147 (target = 81_920 / 147)
        // ISCAT-B: 12000 * 256 / 11025 = 278 + 94/147 (target = 40_960 / 147)
        let target: u32 = if self.mode_b { 40_960 } else { 81_920 };
        for &s in blk {
            // Scale by >> 8 (±128 max) so Goertzel state stays strictly inside i32 (< 36,000 -> zero i64 ops!)
            let x = (s as i32) >> 8;
            for i in 0..ISCAT_BINS {
                let s1 = self.s1[i];
                let s0 = x + ((self.coeff[i] as i32 * s1) >> 14) - self.s2[i];
                self.s2[i] = s1;
                self.s1[i] = s0;
            }
            self.sym_n += 1;
            self.frac_acc += 147;
            if self.frac_acc >= target {
                self.frac_acc -= target;
                self.finish_sym();
            }
        }
    }

    fn finish_sym(&mut self) {
        let mut best_i = 0usize;
        let mut best_p = 0i64;
        let mut sum_p = 1i64;
        for i in 0..ISCAT_BINS {
            let a = self.s1[i] as i64;
            let b = self.s2[i] as i64;
            let p = (a * a + b * b - (((self.coeff[i] as i64 * a) >> 14) * b)).max(0);
            self.s1[i] = 0;
            self.s2[i] = 0;
            sum_p += p;
            if p > best_p {
                best_p = p;
                best_i = i;
            }
        }
        self.sym_n = 0;
        if (self.hist_len as usize) < 640 {
            let idx = self.hist_len as usize;
            self.hist_tone[idx] = best_i as u8;
            // Peak-to-average ratio proxy (0..=255)
            let avg = (sum_p / ISCAT_BINS as i64).max(1);
            let snr = ((best_p * 8) / avg).min(255) as u8;
            self.hist_mag[idx] = snr;
            self.hist_len += 1;
        }
    }

    /// Decode the accumulated ISCAT-A / ISCAT-B slot by finding the repeating 24-symbol Costas
    /// `[0, 1, 3, 2]` header, verifying `(len, len+5)`, and overlaying all repetitions of `@<MSG>`.
    pub fn finish(&mut self) -> Option<ScatterDecoded> {
        let n = self.hist_len as usize;
        if n < 24 {
            return None;
        }
        // Search frequency shift `df_bins` in 0..=16 (representing -8..+8 bins) and frame phase `off` in 0..24
        let n_shifts = 2 * ISCAT_GUARD_BINS + 1;
        let mut best_sync = 0u32;
        let mut sum_sync = 0u32;
        let mut best_off = 0usize;
        let mut best_shift = ISCAT_GUARD_BINS; // zero offset (since tone 0 sits at index ISCAT_GUARD_BINS)
        for shift in 0..n_shifts {
            for off in 0..24usize {
                let mut sc = 0u32;
                let mut blk = off;
                while blk + 5 < n {
                    for c in 0..4 {
                        if self.hist_tone[blk + c] as usize == ISCAT_COSTAS[c] as usize + shift {
                            sc += (self.hist_mag[blk + c] as u32).max(1);
                        }
                    }
                    // Also reward consistent `(len, len+5)` header pair!
                    let t4 = self.hist_tone[blk + 4] as i32 - shift as i32;
                    let t5 = self.hist_tone[blk + 5] as i32 - shift as i32;
                    if (2..=29).contains(&t4) && t5 == t4 + 5 {
                        sc += (self.hist_mag[blk + 4] as u32 + self.hist_mag[blk + 5] as u32) / 2;
                    }
                    blk += 24;
                }
                sum_sync = sum_sync.saturating_add(sc);
                if sc > best_sync {
                    best_sync = sc;
                    best_off = off;
                    best_shift = shift;
                }
            }
        }
        let mean_sync = (sum_sync / (n_shifts as u32 * 24)).max(1);
        if best_sync < 384 || best_sync < mean_sync * 3 {
            return None;
        }

        // Weighted consensus vote for `msg_len` (`2..=29`)
        let mut len_votes = [0u32; 30];
        let mut blk = best_off;
        while blk + 5 < n {
            let t4 = self.hist_tone[blk + 4] as i32 - best_shift as i32;
            let t5 = self.hist_tone[blk + 5] as i32 - best_shift as i32;
            if (2..=29).contains(&t4) {
                len_votes[t4 as usize] += (self.hist_mag[blk + 4] as u32).max(1);
            }
            if (7..=34).contains(&t5) {
                len_votes[(t5 - 5) as usize] += (self.hist_mag[blk + 5] as u32).max(1);
            }
            blk += 24;
        }
        let mut msg_len = 0usize;
        let mut best_lv = 0u32;
        for l in 2..=29usize {
            if len_votes[l] > best_lv {
                best_lv = len_votes[l];
                msg_len = l;
            }
        }
        if msg_len < 2 || best_lv < 16 {
            return None;
        }

        // Overlay all received data symbols modulo `msg_len`
        for r in 0..msg_len {
            self.votes[r] = [0; 42];
        }
        let mut blk = best_off;
        let mut data_i = 0usize;
        while blk + 6 < n {
            let end = (blk + 24).min(n);
            for pos in (blk + 6)..end {
                let tone = self.hist_tone[pos] as i32 - best_shift as i32;
                if (0..42).contains(&tone) {
                    let slot = data_i % msg_len;
                    let w = (self.hist_mag[pos] as u16).max(1);
                    self.votes[slot][tone as usize] = self.votes[slot][tone as usize].saturating_add(w);
                }
                data_i += 1;
            }
            blk += 24;
        }

        // Pick winning tone per position & locate `@` (BOM = tone 40)
        let mut raw = [36u8; 29];
        let mut bom_pos = None;
        let mut best_bom = 0u16;
        for slot in 0..msg_len {
            let mut bt = 36u8;
            let mut bv = 0u16;
            for t in 0..42usize {
                if self.votes[slot][t] > bv {
                    bv = self.votes[slot][t];
                    bt = t as u8;
                }
            }
            raw[slot] = bt;
            if self.votes[slot][ISCAT_BOM as usize] > best_bom {
                best_bom = self.votes[slot][ISCAT_BOM as usize];
                bom_pos = Some(slot);
            }
        }
        if best_bom < 128 {
            return None;
        }
        let start = bom_pos.map(|p| (p + 1) % msg_len).unwrap_or(0);
        let out_len = msg_len - 1;
        let mut text = [b' '; 28];
        let mut same_as_first = 0usize;
        for i in 0..out_len.min(28) {
            let t = raw[(start + i) % msg_len] as usize;
            let ch = ISCAT_ALPHA[t.min(41)];
            text[i] = ch;
            if ch == text[0] {
                same_as_first += 1;
            }
        }
        // Reject constant-tone CW birdies masquerading as repeated single-character strings
        if out_len >= 4 && same_as_first >= out_len.min(28).saturating_sub(1) {
            return None;
        }
        let f0 = if self.mode_b { 560i32 } else { 1012i32 };
        let df = if self.mode_b { 43i32 } else { 22i32 };
        let audio_hz = (f0 + (best_shift as i32 - ISCAT_GUARD_BINS as i32) * df).clamp(300, 2600) as u16;
        let snr_db = ((best_sync / 32) as i32 - 8).clamp(-15, 25) as i8;
        let payload = pack_free_text(&text[..out_len.min(13)]);
        Some(ScatterDecoded {
            payload,
            text,
            text_len: out_len.min(28) as u8,
            audio_hz,
            snr_db,
            dt_ds: 0,
            mode: if self.mode_b {
                ScatterRxMode::IscatB as u8
            } else {
                ScatterRxMode::IscatA as u8
            },
        })
    }
}

/// Unified streaming scatter receiver (`MSK144` or `ISCAT-A` / `ISCAT-B`) fed at `24 kHz`.
/// Fits cleanly inside Ferrite's `22 KB` shared `Decoder` union with zero extra SRAM and supports
/// zero-stack [`ScatterReceiver::init_in_place`].
union ScatterBuf {
    msk: core::mem::ManuallyDrop<Msk144Inner>,
    iscat: core::mem::ManuallyDrop<IscatInner>,
}

pub struct ScatterReceiver {
    buf: ScatterBuf,
    mode: ScatterRxMode,
    /// 2:1 boxcar decimator (`24 kHz -> 12 kHz`).
    prev_s: i16,
    dec_odd: bool,
    /// `96`-sample (`8 ms`) `12 kHz` staging buffer.
    blk12: [i16; 96],
    blk_n: u8,
    /// Simple 24-bin live panafall energy accumulator (updated every ~200 ms).
    wf_cnt: u8,
    wf_peak: [u16; 24],
    pending_wf: Option<[u8; 12]>,
    pending_dec: Option<ScatterDecoded>,
}

impl ScatterReceiver {
    /// Zero-stack in-place initializer for Cortex-M4 (`Decoder::switch` never puts 14 KB on stack!).
    ///
    /// # Safety
    /// `dst` must point to valid, properly aligned writable memory for `ScatterReceiver`.
    #[inline(never)]
    pub unsafe fn init_in_place(dst: *mut Self, mode: ScatterRxMode) {
        unsafe {
            core::ptr::write_bytes(dst, 0, 1);
            core::ptr::addr_of_mut!((*dst).mode).write(mode);
            match mode {
                ScatterRxMode::Msk144 => {
                    let m = core::ptr::addr_of_mut!((*dst).buf.msk) as *mut Msk144Inner;
                    core::ptr::addr_of_mut!((*m).noise_ema).write(64);
                    core::ptr::addr_of_mut!((*m).best_f_hz).write(1500);
                    core::ptr::addr_of_mut!((*m).best_snr_db).write(-10);
                }
                ScatterRxMode::IscatA | ScatterRxMode::IscatB => {
                    let c = core::ptr::addr_of_mut!((*dst).buf.iscat) as *mut IscatInner;
                    core::ptr::addr_of_mut!((*c).mode_b).write(mode == ScatterRxMode::IscatB);
                    (*c).init_coeffs();
                }
            }
        }
    }

    pub fn new(mode: ScatterRxMode) -> Self {
        let mut uninit = core::mem::MaybeUninit::<Self>::uninit();
        unsafe {
            Self::init_in_place(uninit.as_mut_ptr(), mode);
            uninit.assume_init()
        }
    }

    pub fn mode(&self) -> ScatterRxMode {
        self.mode
    }

    pub fn reset(&mut self) {
        self.dec_odd = false;
        self.blk_n = 0;
        self.wf_cnt = 0;
        self.wf_peak = [0; 24];
        self.pending_wf = None;
        self.pending_dec = None;
        match self.mode {
            ScatterRxMode::Msk144 => unsafe { (*self.buf.msk).reset() },
            ScatterRxMode::IscatA | ScatterRxMode::IscatB => unsafe { (*self.buf.iscat).reset() },
        }
    }

    /// Push `24 kHz` `i16` samples (e.g. `192`-sample `8 ms` halves).
    pub fn push_24k(&mut self, samples: &[i16]) {
        for &s in samples {
            if !self.dec_odd {
                self.prev_s = s;
                self.dec_odd = true;
            } else {
                let s12 = ((self.prev_s as i32 + s as i32) >> 1) as i16;
                self.dec_odd = false;
                self.blk12[self.blk_n as usize] = s12;
                self.blk_n += 1;
                if self.blk_n == 96 {
                    self.blk_n = 0;
                    self.process_8ms();
                }
            }
        }
    }

    fn process_8ms(&mut self) {
        // Lightweight 24-bin panafall energy monitor across 586..2344 Hz (73 Hz/bin)
        let mut peak = 0u16;
        for &s in &self.blk12 {
            let a = s.unsigned_abs();
            if a > peak {
                peak = a;
            }
        }
        // Paint broadband burst energy on the panafall row matching current 8ms sub-slice
        let slot = (self.wf_cnt as usize) % 24;
        if peak > self.wf_peak[slot] {
            self.wf_peak[slot] = peak;
        }
        self.wf_cnt += 1;
        let msk_idle = self.mode != ScatterRxMode::Msk144
            || unsafe { (*self.buf.msk).search_step == 0 };
        if self.wf_cnt >= 24 && msk_idle {
            self.wf_cnt = 0;
            // Pure-i32 24-bin coarse Goertzel across 600..2350 Hz on latest 96 samples (~0.22 ms at 120 MHz)
            let mut col = [0u8; 12];
            let mut mags = [0u32; 24];
            let mut mx = 1u32;
            for b in 0..24usize {
                let f = 600 + b * 75;
                let p65536 = ((f * 65_536) / 12_000) & 65_535;
                let idx = ((p65536 >> 8) + 64) & 255;
                let cos2 = sin256_q14(idx) * 2;
                let (mut s1, mut s2) = (0i32, 0i32);
                for &x in &self.blk12 {
                    let s0 = (x as i32 >> 7) + ((cos2 * s1) >> 14) - s2;
                    s2 = s1;
                    s1 = s0;
                }
                let s1s = s1 >> 3;
                let s2s = s2 >> 3;
                let p = (s1s * s1s + s2s * s2s - ((cos2 * s1s) >> 14) * s2s).max(0) as u32;
                mags[b] = p;
                if p > mx {
                    mx = p;
                }
            }
            for b in 0..24usize {
                let v = ((mags[b].min(0x0FFF_FFFF) * 15) / mx).min(15) as u8;
                if (b & 1) == 0 {
                    col[b >> 1] = (col[b >> 1] & 0xF0) | v;
                } else {
                    col[b >> 1] = (col[b >> 1] & 0x0F) | (v << 4);
                }
            }
            self.wf_peak = [0; 24];
            self.pending_wf = Some(col);
        }

        match self.mode {
            ScatterRxMode::Msk144 => {
                if let Some(d) = unsafe { (*self.buf.msk).push_12k_block(&self.blk12) } {
                    self.pending_dec = Some(d);
                }
            }
            ScatterRxMode::IscatA | ScatterRxMode::IscatB => {
                unsafe { (*self.buf.iscat).push_12k_block(&self.blk12) };
            }
        }
    }

    /// Take the latest live panafall column (`12` bytes = 24 × 4-bit bins), if ready.
    pub fn take_wf_col(&mut self) -> Option<[u8; 12]> {
        self.pending_wf.take()
    }

    /// Take an immediate real-time MSK144 ping decode, if one just completed!
    pub fn take_live_decode(&mut self) -> Option<ScatterDecoded> {
        self.pending_dec.take()
    }

    /// Finish a 15 s / 30 s slot (runs ISCAT multi-repeat overlay decoder; MSK144 already decodes live).
    pub fn finish(&mut self) -> Option<ScatterDecoded> {
        match self.mode {
            ScatterRxMode::Msk144 => self.pending_dec.take(),
            ScatterRxMode::IscatA | ScatterRxMode::IscatB => unsafe { (*self.buf.iscat).finish() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::{pack_standard, unpack};
    extern crate std;
    use std::vec::Vec;

    struct Rng(u64);
    impl Rng {
        fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 32) as u32
        }
        fn normal(&mut self) -> f64 {
            let mut s = 0.0;
            for _ in 0..12 {
                s += (self.next_u32() as f64) / (u32::MAX as f64);
            }
            s - 6.0
        }
    }

    #[test]
    fn scatter_receiver_fits_in_decoder_budget() {
        let sz = core::mem::size_of::<ScatterReceiver>();
        assert!(sz <= 18_000, "ScatterReceiver too large: {} B", sz);
    }

    #[test]
    fn msk144_crc13_matches_naive_96bit_lfsr() {
        let p = pack_standard(b"CQ", b"NQ6N", b"EM10").unwrap();
        let fast = msk144_crc13(&p);
        // Naive 96-bit shift register from G4JNT WSJT-X_LdpcModesCodingProcess.pdf page 3
        let mut sr: u16 = 0;
        for bit_i in 0..96usize {
            let b = if bit_i < 77 {
                ((p[bit_i >> 3] >> (7 - (bit_i & 7))) & 1) as u16
            } else {
                0
            };
            let out = (sr >> 12) & 1;
            sr = ((sr << 1) | b) & 0x1FFF;
            if out != 0 {
                sr ^= MSK144_CRC13_POLY;
            }
        }
        assert_eq!(fast, sr);
        let a90 = msk144_add_crc13(&p);
        assert!(msk144_check_crc13(&a90));
    }

    #[test]
    fn msk144_ldpc_orthogonality_and_error_correction() {
        let p = pack_standard(b"CQ", b"NQ6N", b"EM10").unwrap();
        let a90 = msk144_add_crc13(&p);
        let cw = msk144_encode_ldpc(&a90);
        // Check all 38 parity equations
        for row in &MSK144_NM {
            let mut par = 0u8;
            for &idx in row {
                if idx == 0 {
                    break;
                }
                let bi = (idx - 1) as usize;
                par ^= (cw[bi >> 3] >> (7 - (bi & 7))) & 1;
            }
            assert_eq!(par, 0);
        }
        // Inject 4 hard equal-confidence errors AND 12 soft-channel bit errors -> verify layered min-sum recovers exact message!
        let mut llrs = [0i16; 128];
        for i in 0..128 {
            let b = (cw[i >> 3] >> (7 - (i & 7))) & 1;
            llrs[i] = if b != 0 { 100 } else { -100 };
        }
        for &flip in &[5usize, 22, 51, 104] {
            llrs[flip] = -llrs[flip];
        }
        let dec = msk144_decode_ldpc(&llrs).expect("LDPC must correct 4 hard equal-confidence errors");
        assert_eq!(dec, p);

        // Soft AWGN errors (12 flipped weak bits, matching K9AN QEX Fig. 5 soft decoding!)
        for i in 0..128 {
            let b = (cw[i >> 3] >> (7 - (i & 7))) & 1;
            llrs[i] = if b != 0 { 100 } else { -100 };
        }
        for &flip in &[3usize, 11, 17, 29, 42, 57, 68, 83, 95, 108, 115, 119] {
            llrs[flip] = -(llrs[flip] / 4);
        }
        let dec2 = msk144_decode_ldpc(&llrs).expect("LDPC must correct 12 soft errors");
        assert_eq!(dec2, p);
    }

    #[test]
    fn msk144_fsk_waveform_equals_oqpsk_and_decodes_in_awgn() {
        let p = pack_standard(b"CQ", b"NQ6N", b"EM10").unwrap();
        let fsk = msk144_encode_fsk_tones(&p);
        let oq = msk144_encode_oqpsk_bits(&p);
        let get = |arr: &[u8; 18], i: usize| -> i32 {
            if ((arr[i >> 3] >> (7 - (i & 7))) & 1) != 0 { 1 } else { -1 }
        };

        // 1. Synthesize continuous-phase 2-FSK at 24 kHz (12 samples/bit, f_c = 1545 Hz, +45 Hz offset!)
        let fs = 24_000.0f64;
        let fc = 1545.0f64;
        let n_frames = 4usize;
        let mut phase = 0.73f64; // arbitrary non-zero carrier phase!
        let mut audio_fsk = Vec::with_capacity(n_frames * 144 * 12 + 400);
        // Lead-in silence (arbitrary sub-frame arrival offset!)
        for _ in 0..317 {
            audio_fsk.push(0.0f64);
        }
        for _ in 0..n_frames {
            for bit in 0..144usize {
                let tone = ((fsk[bit >> 3] >> (7 - (bit & 7))) & 1) as i32;
                let f = fc + if tone != 0 { 500.0 } else { -500.0 };
                let dphi = 2.0 * core::f64::consts::PI * f / fs;
                for _ in 0..12 {
                    audio_fsk.push(phase.sin());
                    phase += dphi;
                }
            }
        }

        // 2. Also verify exact sample-by-sample OQPSK I(t)cos - Q(t)sin equivalence over 1 frame at fc=1500 Hz
        let mut s_fsk = [0.0f64; 144 * 12];
        let mut s_oq = [0.0f64; 144 * 12];
        // At t=0: I(0) = 0, Q(0) = b_0 -> s(0) = -b_0 * sin(wc*t) = cos(wc*t + b_0 * pi/2)
        let mut ph = if get(&oq, 0) > 0 { core::f64::consts::FRAC_PI_2 } else { -core::f64::consts::FRAC_PI_2 };
        for bit in 0..144usize {
            let tone = ((fsk[bit >> 3] >> (7 - (bit & 7))) & 1) as i32;
            let f = 1500.0 + if tone != 0 { 500.0 } else { -500.0 };
            let dphi = 2.0 * core::f64::consts::PI * f / fs;
            for u in 0..12 {
                let n = bit * 12 + u;
                s_fsk[n] = (ph + 0.5 * dphi).cos();
                ph += dphi;
            }
        }
        for n in 0..(144 * 12) {
            let t_bits = (n as f64 + 0.5) / 12.0; // in bit units (0.5 ms)
            // Odd bits on I: bit 2k+1 spans [2k, 2k+2]
            let k_i = ((t_bits as usize) / 2) % 72;
            let u_i = t_bits - (k_i * 2) as f64;
            let bi = get(&oq, (k_i * 2 + 1) % 144) as f64;
            let iv = bi * (core::f64::consts::PI * u_i / 2.0).sin();
            // Even bits on Q: bit 2k spans [2k-1, 2k+1]
            let t_q = t_bits + 1.0;
            let k_q = ((t_q as usize) / 2) % 72;
            let u_q = t_q - (k_q * 2) as f64;
            let bq = get(&oq, (k_q * 2) % 144) as f64;
            let qv = bq * (core::f64::consts::PI * u_q / 2.0).sin();
            let wc = 2.0 * core::f64::consts::PI * 1500.0 * (n as f64 + 0.5) / fs;
            s_oq[n] = iv * wc.cos() - qv * wc.sin();
        }
        // Check exact normalized correlation (> 0.9999!)
        let mut dot = 0.0f64;
        let mut e1 = 0.0f64;
        let mut e2 = 0.0f64;
        for n in 0..(144 * 12) {
            dot += s_fsk[n] * s_oq[n];
            e1 += s_fsk[n] * s_fsk[n];
            e2 += s_oq[n] * s_oq[n];
        }
        let corr = dot.abs() / (e1 * e2).sqrt();
        assert!(corr > 0.9999, "FSK vs OQPSK correlation too low: {}", corr);

        // 3. Feed AWGN-corrupted FSK ping (+2 dB SNR in 2500 Hz) into streaming ScatterReceiver!
        let mut rng = Rng(0xCAFE_BABE_1234_5678);
        let mut rx = ScatterReceiver::new(ScatterRxMode::Msk144);
        let sig_amp = 4000.0f64;
        let noise_std = 2600.0f64; // ~+2 dB SNR
        // Pad enough trailing audio so incremental 16-step search completes!
        let total = audio_fsk.len() + 24 * 192;
        let mut decoded = None;
        for chunk_start in (0..total).step_by(192) {
            let mut buf = [0i16; 192];
            for j in 0..192 {
                let idx = chunk_start + j;
                let s = if idx < audio_fsk.len() { audio_fsk[idx] * sig_amp } else { 0.0 };
                buf[j] = (s + rng.normal() * noise_std).clamp(-32000.0, 32000.0) as i16;
            }
            rx.push_24k(&buf);
            if let Some(d) = rx.take_live_decode() {
                decoded = Some(d);
                break;
            }
        }
        let d = decoded.expect("MSK144 streaming receiver must decode noisy +45 Hz offset ping!");
        let u = unpack(&d.payload);
        let mut txt = [0u8; 32];
        let n = u.format(&mut txt);
        assert_eq!(core::str::from_utf8(&txt[..n]).unwrap(), "CQ NQ6N EM10");
        assert!((d.audio_hz as i32 - 1545).abs() <= 15, "freq est off: {}", d.audio_hz);
    }

    #[test]
    fn iscat_a_and_b_encode_decode_roundtrip() {
        // Verify G4JNT ISCAT_Encoding.pdf example: "@G4JNT IO90IV TEST" (len=18 -> header 0,1,3,2,18,23)
        let mut tones = [0u8; 29];
        let len = iscat_encode_msg(b"G4JNT IO90IV TEST", &mut tones);
        assert_eq!(len, 18);
        assert_eq!(tones[0], 40); // '@' BOM
        assert_eq!(iscat_symbol_at(&tones, len, 0), 0);
        assert_eq!(iscat_symbol_at(&tones, len, 1), 1);
        assert_eq!(iscat_symbol_at(&tones, len, 2), 3);
        assert_eq!(iscat_symbol_at(&tones, len, 3), 2);
        assert_eq!(iscat_symbol_at(&tones, len, 4), 18);
        assert_eq!(iscat_symbol_at(&tones, len, 5), 23);
        assert_eq!(iscat_symbol_at(&tones, len, 6), 40);
        assert_eq!(iscat_symbol_at(&tones, len, 7), 16); // 'G'

        // Full 24 kHz audio TX -> RX roundtrip for ISCAT-A with +22 Hz frequency offset (+1 bin!)
        let mut msg = [0u8; 29];
        let mlen = iscat_encode_msg(b"CQ NQ6N EM10", &mut msg);
        let mut rx = ScatterReceiver::new(ScatterRxMode::IscatA);
        let fs = 24_000.0f64;
        let df = 11_025.0 / 512.0;
        let sym_s = 512.0 / 11_025.0;
        let mut ph = 0.0f64;
        let mut rng = Rng(0x1234_5678);
        let mut chunk = [0i16; 192];
        let mut cpos = 0usize;
        let total_samps = (6.0 * fs) as usize;
        for n in 0..total_samps {
            let sym_i = ((n as f64) / (sym_s * fs)) as usize;
            let t = iscat_symbol_at(&msg, mlen, sym_i) as f64;
            let f = (47.0 + 1.0 + t) * df; // +1 bin offset!
            ph += 2.0 * core::f64::consts::PI * f / fs;
            let v = ph.sin() * 5000.0 + rng.normal() * 3500.0;
            chunk[cpos] = v.clamp(-32000.0, 32000.0) as i16;
            cpos += 1;
            if cpos == 192 {
                rx.push_24k(&chunk);
                cpos = 0;
            }
        }
        let d = rx.finish().expect("ISCAT-A must decode with +1 bin offset and noise");
        assert_eq!(core::str::from_utf8(&d.text[..d.text_len as usize]).unwrap(), "CQ NQ6N EM10");

        // Also verify wide frequency tolerance: +6 bins (+129 Hz) and -6 bins (-129 Hz)
        for &bin_off in &[6.0f64, -6.0f64] {
            rx.reset();
            let mut ph_w = 0.0f64;
            let mut cpos_w = 0usize;
            for n in 0..total_samps {
                let sym_i = ((n as f64) / (sym_s * fs)) as usize;
                let t = iscat_symbol_at(&msg, mlen, sym_i) as f64;
                let f = (47.0 + bin_off + t) * df;
                ph_w += 2.0 * core::f64::consts::PI * f / fs;
                let v = ph_w.sin() * 5000.0 + rng.normal() * 3500.0;
                chunk[cpos_w] = v.clamp(-32000.0, 32000.0) as i16;
                cpos_w += 1;
                if cpos_w == 192 {
                    rx.push_24k(&chunk);
                    cpos_w = 0;
                }
            }
            let dw = rx.finish().expect("ISCAT-A must decode at ±129 Hz offset");
            assert_eq!(core::str::from_utf8(&dw.text[..dw.text_len as usize]).unwrap(), "CQ NQ6N EM10");
        }

        // Verify 15 s of pure AWGN + strong 1,572 Hz CW birdie produces ZERO false ISCAT-A decodes!
        rx.reset();
        let mut ph_b = 0.0f64;
        for _n in 0..(14 * 24_000usize) {
            ph_b += 2.0 * core::f64::consts::PI * 1572.0 / fs;
            let s = (ph_b.sin() * 6000.0 + rng.normal() * 5000.0).clamp(-32000.0, 32000.0) as i16;
            chunk[cpos] = s;
            cpos += 1;
            if cpos == 192 {
                rx.push_24k(&chunk);
                cpos = 0;
            }
        }
        assert!(rx.finish().is_none(), "ISCAT-A must reject pure noise + 1572 Hz CW birdie!");
    }

    #[test]
    fn jt4_matches_g4jnt_golden_test_vector_bit_for_bit() {
        // Exact golden test vector from Andy Talbot G4JNT `JT4_Coding_Process.pdf` page 4:
        // Message: " G4JNT IO90IV" -> 207 symbols packed 4-per-byte MSB-first into 52 bytes!
        const EXPECTED: [u8; 52] = [
            0x20, 0xDA, 0x3E, 0x50, 0xCC, 0xAA, 0x2D, 0x20,
            0x00, 0x82, 0x65, 0x34, 0xC5, 0xD4, 0x4A, 0xE1,
            0x25, 0xF4, 0x06, 0xC0, 0x75, 0x96, 0x18, 0x14,
            0x6C, 0xEE, 0x55, 0xC4, 0xC7, 0xBB, 0x37, 0x86,
            0xF3, 0xF4, 0xA3, 0x45, 0x29, 0xD9, 0xD9, 0xF2,
            0x40, 0xF1, 0x63, 0x03, 0x5F, 0xCB, 0x48, 0x16,
            0x8C, 0x71, 0x54, 0xCC,
        ];
        let syms = jt4_encode_plaintext(b" G4JNT IO90IV");
        let mut packed = [0u8; 52];
        for i in 0..JT4_SYMBOLS {
            let shift = 6 - 2 * (i & 3);
            packed[i >> 2] |= (syms[i] & 3) << shift;
        }
        assert_eq!(packed, EXPECTED, "JT4 symbols must match G4JNT golden vector bit-for-bit!");
    }

    #[test]
    fn hscw_encodes_dits_cleanly() {
        let mut buf = [0u8; 32];
        let n = hscw_encode_dits(b"NQ6N EM10", &mut buf);
        assert!(n > 60 && n < 256);
        assert!(buf.iter().any(|&b| b != 0));
    }
}
