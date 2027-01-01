//! Clean-room constant-envelope HF/VHF narrowband chat & beacon modes for BK4829 Class-C PA:
//! - **FT4**: 7.5 s slots, 4-GFSK (`20.83 Hz` spacing, `48 ms/sym`, 105 symbols, reuses `LDPC(174, 91)`).
//! - **FM-Hell 105 / 245**: 5×7 bitmap font painting readable text directly onto any waterfall.
//! - **RTTY**: 45.45 baud (`22 ms/bit`), `170 Hz` shift, authentic ITA2 Baudot LTRS/FIGS framing.
//! - **QRSS / DFCW**: Millihertz-stable slow FSK/dual-frequency CW (`3–5 Hz` shift, `3–10 s` dots).

use crate::crc::add_crc;
use crate::ldpc::encode_ldpc;

// ---------------------------------------------------------------------------
// 1. FT4 (7.5 s, 4-GFSK, 20.83 Hz spacing, 105 symbols)
// ---------------------------------------------------------------------------

pub const FT4_SYMBOLS: usize = 105;
pub const FT4_SYM_MS: u16 = 48;
/// Authentic FT4 4-symbol Costas sync ramps (A, B, C, D) placed at symbols 1..5, 34..38, 67..71, 100..104.
pub const FT4_COSTAS: [[u8; 4]; 4] = [
    [0, 1, 3, 2],
    [1, 0, 2, 3],
    [2, 3, 1, 0],
    [3, 2, 0, 1],
];
const FT4_GRAY2: [u8; 4] = [0, 1, 3, 2];

/// Encode a 77-bit FT8/FT4 payload (`payload[0..10]`) into 105 4-GFSK FT4 channel symbols (`0..=3`).
/// Reuses `uft8`'s exact CRC-14 + LDPC(174, 91) encoder (`174 bits = 87 × 2-bit` symbols + 16 Costas + 2 ramps).
#[inline(never)]
pub fn encode_ft4_tones(payload: &[u8; 10]) -> [u8; FT4_SYMBOLS] {
    // FT4 XOR-scrambles the 77 payload bits with the standard WSJT-X rvec before CRC-14
    const RVEC: [u8; 10] = [0x4A, 0x5E, 0x89, 0xB4, 0xB0, 0x8A, 0x79, 0x55, 0xBE, 0x28];
    let mut scrambled = [0u8; 10];
    for i in 0..10 {
        scrambled[i] = payload[i] ^ RVEC[i];
    }
    scrambled[9] &= 0xF8;
    let a91 = add_crc(&scrambled);
    let cw = encode_ldpc(&a91);

    let mut out = [0u8; FT4_SYMBOLS];
    // Ramp symbols at 0 and 104 are tone 0
    out[1..5].copy_from_slice(&FT4_COSTAS[0]);
    out[34..38].copy_from_slice(&FT4_COSTAS[1]);
    out[67..71].copy_from_slice(&FT4_COSTAS[2]);
    out[100..104].copy_from_slice(&FT4_COSTAS[3]);

    let get_bit = |i: usize| -> u8 { (cw[i >> 3] >> (7 - (i & 7))) & 1 };
    let mut d = 0usize;
    for k in 1..104 {
        if (1..5).contains(&k) || (34..38).contains(&k) || (67..71).contains(&k) || (100..104).contains(&k) {
            continue;
        }
        let idx = ((get_bit(d * 2) << 1) | get_bit(d * 2 + 1)) as usize;
        out[k] = FT4_GRAY2[idx];
        d += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// 2. FM-Hell 105 / 245 (Waterfall-Painting 5×7 Bitmap Font)
// ---------------------------------------------------------------------------

/// Compact 5-column × 7-row uppercase + digit bitmap font (`bit 0` = bottom row, `bit 6` = top row).
/// Each column paints cleanly bottom-to-top onto any receiver's waterfall in FM-Hell / FSK-Hell!
fn hell_glyph(ch: u8) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        b'A' => [0x3F, 0x48, 0x48, 0x48, 0x3F],
        b'B' => [0x7F, 0x49, 0x49, 0x49, 0x36],
        b'C' => [0x3E, 0x41, 0x41, 0x41, 0x22],
        b'D' => [0x7F, 0x41, 0x41, 0x22, 0x1C],
        b'E' => [0x7F, 0x49, 0x49, 0x49, 0x41],
        b'F' => [0x7F, 0x48, 0x48, 0x48, 0x40],
        b'G' => [0x3E, 0x41, 0x49, 0x49, 0x2E],
        b'H' => [0x7F, 0x08, 0x08, 0x08, 0x7F],
        b'I' => [0x00, 0x41, 0x7F, 0x41, 0x00],
        b'J' => [0x02, 0x01, 0x41, 0x7E, 0x40],
        b'K' => [0x7F, 0x08, 0x14, 0x22, 0x41],
        b'L' => [0x7F, 0x01, 0x01, 0x01, 0x01],
        b'M' => [0x7F, 0x20, 0x18, 0x20, 0x7F],
        b'N' => [0x7F, 0x10, 0x08, 0x04, 0x7F],
        b'O' => [0x3E, 0x41, 0x41, 0x41, 0x3E],
        b'P' => [0x7F, 0x48, 0x48, 0x48, 0x30],
        b'Q' => [0x3E, 0x41, 0x45, 0x42, 0x3D],
        b'R' => [0x7F, 0x48, 0x4C, 0x4A, 0x31],
        b'S' => [0x32, 0x49, 0x49, 0x49, 0x26],
        b'T' => [0x40, 0x40, 0x7F, 0x40, 0x40],
        b'U' => [0x7E, 0x01, 0x01, 0x01, 0x7E],
        b'V' => [0x7C, 0x02, 0x01, 0x02, 0x7C],
        b'W' => [0x7E, 0x01, 0x0E, 0x01, 0x7E],
        b'X' => [0x63, 0x14, 0x08, 0x14, 0x63],
        b'Y' => [0x60, 0x10, 0x0F, 0x10, 0x60],
        b'Z' => [0x43, 0x45, 0x49, 0x51, 0x61],
        b'0' => [0x3E, 0x45, 0x49, 0x51, 0x3E],
        b'1' => [0x00, 0x21, 0x7F, 0x01, 0x00],
        b'2' => [0x23, 0x45, 0x49, 0x49, 0x31],
        b'3' => [0x22, 0x41, 0x49, 0x49, 0x36],
        b'4' => [0x0C, 0x14, 0x24, 0x7F, 0x04],
        b'5' => [0x72, 0x51, 0x51, 0x51, 0x4E],
        b'6' => [0x3E, 0x49, 0x49, 0x49, 0x26],
        b'7' => [0x40, 0x47, 0x48, 0x50, 0x60],
        b'8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        b'9' => [0x32, 0x49, 0x49, 0x49, 0x3E],
        b'/' => [0x02, 0x04, 0x08, 0x10, 0x20],
        b'-' => [0x08, 0x08, 0x08, 0x08, 0x08],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

/// Encode ASCII text into FM-Hell / FSK-Hell column-scanned pixels (`0` = space, `1` = ink),
/// packed LSB-first into `out` (returning total pixel count). Each char is 6 cols × 7 rows = 42 pixels.
#[inline(never)]
pub fn encode_fmhell_pixels(text: &[u8], out: &mut [u8]) -> usize {
    out.fill(0);
    let max_px = out.len() * 8;
    let mut pos = 0usize;
    let mut push = |bit: bool| {
        if pos < max_px {
            if bit {
                out[pos >> 3] |= 1 << (pos & 7);
            }
            pos += 1;
        }
    };
    for &ch in text {
        let g = hell_glyph(ch);
        for &col in &g {
            for row in 0..7u8 {
                push(((col >> row) & 1) != 0);
            }
        }
        // 1 blank inter-character column (7 zero pixels)
        for _ in 0..7 {
            push(false);
        }
    }
    pos
}

// ---------------------------------------------------------------------------
// 3. RTTY 45.45 baud (170 Hz shift, authentic ITA2 Baudot LTRS/FIGS)
// ---------------------------------------------------------------------------

const ITA2_LTRS: u8 = 0b11111;
const ITA2_FIGS: u8 = 0b11011;

#[inline(never)]
fn ita2_lookup(ch: u8) -> Option<(bool, u8)> {
    const LTRS: &[u8; 32] = b"\0E\nA SIU\rDRJNFCKTZLWHYPQOBG\0MXV\0";
    const FIGS: &[u8; 32] = b"\03\n- '87\r$4\0,!:(5+)2#6019?&\0./=\0";
    let c = ch.to_ascii_uppercase();
    if c == 0 {
        return None;
    }
    for i in 1..32u8 {
        if LTRS[i as usize] == c {
            return Some((false, i));
        }
    }
    for i in 1..32u8 {
        if FIGS[i as usize] == c {
            return Some((true, i));
        }
    }
    None
}

#[inline(never)]
fn rtty_push_bit(buf: &mut [u8], pos: &mut usize, mark: bool) {
    if *pos < buf.len() * 8 {
        if mark {
            buf[*pos >> 3] |= 1 << (*pos & 7);
        }
        *pos += 1;
    }
}

#[inline(never)]
fn rtty_emit_char(buf: &mut [u8], pos: &mut usize, code: u8) {
    rtty_push_bit(buf, pos, false);
    rtty_push_bit(buf, pos, false);
    for i in 0..5 {
        let b = ((code >> i) & 1) != 0;
        rtty_push_bit(buf, pos, b);
        rtty_push_bit(buf, pos, b);
    }
    for _ in 0..3 {
        rtty_push_bit(buf, pos, true);
    }
}

/// Encode ASCII text into 45.45-baud RTTY mark/space half-bit cells (`1` = Mark, `0` = Space;
/// 2 cells per bit so the 1.5-bit stop element is exact = 3 cells!). Prepends 8 Mark diddle cells.
#[inline(never)]
pub fn encode_rtty_halfbits(text: &[u8], out: &mut [u8]) -> usize {
    out.fill(0);
    let mut pos = 0usize;
    for _ in 0..8 {
        rtty_push_bit(out, &mut pos, true);
    }
    rtty_emit_char(out, &mut pos, ITA2_LTRS);
    let mut in_figs = false;
    let mut after_space = false;
    for &ch in text {
        let Some((want_figs, code)) = ita2_lookup(ch) else {
            continue;
        };
        if ch == b' ' || ch == b'\r' || ch == b'\n' {
            rtty_emit_char(out, &mut pos, code);
            after_space = true;
            continue;
        }
        // USOS-safe TX: always re-emit FIGS after whitespace before a figure (for USOS-ON receivers
        // like MMTTY/2Tone/fldigi), and still emit LTRS when transitioning from FIGS to a letter
        // (for USOS-OFF receivers).
        if want_figs && (!in_figs || after_space) {
            rtty_emit_char(out, &mut pos, ITA2_FIGS);
            in_figs = true;
        } else if !want_figs && in_figs {
            rtty_emit_char(out, &mut pos, ITA2_LTRS);
            in_figs = false;
        }
        after_space = false;
        rtty_emit_char(out, &mut pos, code);
    }
    for _ in 0..8 {
        rtty_push_bit(out, &mut pos, true);
    }
    pos
}

// ---------------------------------------------------------------------------
// 4. QRSS / DFCW (Slow Grabber Waterfall Beacons, 3–5 Hz shift)
// ---------------------------------------------------------------------------

/// Encode callsign into QRSS/DFCW symbol tones (`0` = key-up/space, `1` = dit at `+shift`, `2` = dah at `+2*shift`).
/// Each unit lasts `dot_s` seconds (e.g. QRSS3 = 3 s/dot -> clearly visible on worldwide grabbers at 10 mW!).
#[inline(never)]
pub fn encode_qrss_dfcw(text: &[u8], out: &mut [u8]) -> usize {
    const MORSE: [(u8, &str); 36] = [
        (b'A', ".-"), (b'B', "-..."), (b'C', "-.-."), (b'D', "-.."), (b'E', "."),
        (b'F', "..-."), (b'G', "--."), (b'H', "...."), (b'I', ".."), (b'J', ".---"),
        (b'K', "-.-"), (b'L', ".-.."), (b'M', "--"), (b'N', "-."), (b'O', "---"),
        (b'P', ".--."), (b'Q', "--.-"), (b'R', ".-."), (b'S', "..."), (b'T', "-"),
        (b'U', "..-"), (b'V', "...-"), (b'W', ".--"), (b'X', "-..-"), (b'Y', "-.--"),
        (b'Z', "--.."), (b'0', "-----"), (b'1', ".----"), (b'2', "..---"), (b'3', "...--"),
        (b'4', "....-"), (b'5', "....."), (b'6', "-...."), (b'7', "--..."), (b'8', "---.."),
        (b'9', "----."),
    ];
    let mut n = 0usize;
    let mut push = |tone: u8| {
        if n < out.len() {
            out[n] = tone;
            n += 1;
        }
    };
    for &ch in text {
        let c = ch.to_ascii_uppercase();
        if c == b' ' {
            push(0);
            push(0);
            continue;
        }
        if let Some((_, pat)) = MORSE.iter().find(|&&(k, _)| k == c) {
            for b in pat.bytes() {
                if b == b'.' {
                    push(1);
                } else {
                    // DFCW dah: 2 units on tone 2 (`+shift` above dit!)
                    push(2);
                    push(2);
                }
                push(0);
            }
            push(0);
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::pack_standard;

    #[test]
    fn ft4_encodes_105_symbols_with_authentic_costas_ramps() {
        let payload = pack_standard(b"CQ", b"NQ6N", b"EM10").unwrap();
        let tones = encode_ft4_tones(&payload);
        assert_eq!(tones.len(), 105);
        assert_eq!(tones[0], 0);
        assert_eq!(tones[104], 0);
        assert_eq!(&tones[1..5], &FT4_COSTAS[0]);
        assert_eq!(&tones[34..38], &FT4_COSTAS[1]);
        assert_eq!(&tones[67..71], &FT4_COSTAS[2]);
        assert_eq!(&tones[100..104], &FT4_COSTAS[3]);
        assert!(tones.iter().all(|&t| t <= 3));
    }

    #[test]
    fn fmhell_rtty_and_qrss_dfcw_encode_cleanly() {
        let mut hell = [0u8; 64];
        let px = encode_fmhell_pixels(b"CQ NQ6N", &mut hell);
        assert_eq!(px, 7 * 42);
        assert!(hell.iter().any(|&b| b != 0));

        let mut rtty = [0u8; 64];
        let hb = encode_rtty_halfbits(b"CQ NQ6N 599", &mut rtty);
        assert!(hb > 150 && hb <= 512);

        let mut qrss = [0u8; 64];
        let syms = encode_qrss_dfcw(b"NQ6N", &mut qrss);
        assert!(syms >= 16);
        assert!(qrss[..syms].contains(&1));
        assert!(qrss[..syms].contains(&2));
    }

    #[test]
    fn rtty_usos_roundtrip_numbers_after_space() {
        const LTRS: [u8; 32] = [
            0, b'E', b'\n', b'A', b' ', b'S', b'I', b'U',
            b'\r', b'D', b'R', b'J', b'N', b'F', b'C', b'K',
            b'T', b'Z', b'L', b'W', b'H', b'Y', b'P', b'Q',
            b'O', b'B', b'G', 0, b'M', b'X', b'V', 0,
        ];
        const FIGS: [u8; 32] = [
            0, b'3', b'\n', b'-', b' ', b'\'', b'8', b'7',
            b'\r', b'$', b'4', b'\'', b',', b'!', b':', b'(',
            b'5', b'+', b')', b'2', b'#', b'6', b'0', b'1',
            b'9', b'?', b'&', 0, b'.', b'/', b'=', 0,
        ];
        let msg = b"W1AW 599 001 599 CA DE NQ6N";
        let mut buf = [0u8; 192];
        let n = encode_rtty_halfbits(msg, &mut buf);
        for usos in [true, false] {
            let bit = |i: usize| ((buf[i >> 3] >> (i & 7)) & 1) != 0;
            let mut out = [0u8; 64];
            let mut ol = 0usize;
            let mut figs = false;
            let mut i = 0usize;
            while i + 14 < n {
                if !bit(i) {
                    let mut code = 0u8;
                    for b in 0..5 {
                        if bit(i + 2 + b * 2) {
                            code |= 1 << b;
                        }
                    }
                    assert!(bit(i + 12) && bit(i + 14), "valid 1.5 stop bits");
                    match code {
                        ITA2_LTRS => figs = false,
                        ITA2_FIGS => figs = true,
                        c => {
                            let ch = if figs { FIGS[c as usize] } else { LTRS[c as usize] };
                            if usos && ch == b' ' {
                                figs = false;
                            }
                            if ch >= 0x20 {
                                out[ol] = ch;
                                ol += 1;
                            }
                        }
                    }
                    i += 15;
                } else {
                    i += 1;
                }
            }
            assert_eq!(&out[..ol], msg, "USOS={usos} mismatch");
        }
    }
}
