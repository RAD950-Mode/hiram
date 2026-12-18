//! CAT control (LINK-81): the RM-08's USB serial port (the CDC-ACM function, LINK-79) answers a subset of Kenwood's
//! TS-2000 command set, what hamlib's TS-2000 model (2014), flrig and WSJT-X use to follow and set the frequency and
//! mode. Commands are two letters, parameters, `;`; a set command has no answer, a read answers in the same form, and
//! anything not understood (or refused) answers `?;`. CR and LF between commands are ignored; letters may be lower
//! case.
//!
//! | Command | Read | Set |
//! | --- | --- | --- |
//! | `ID` | `ID019;` (the TS-2000) | - |
//! | `PS` | `PS1;` | `PS1` taken; `PS0` refused (the radio can't be switched off from here) |
//! | `AI` | `AI0;` | `AI0` taken; `AI1`-`AI3` refused (no auto information) |
//! | `FA`, `FB` | slot A's, B's frequency, 11 digits in Hz | 11 digits: the slot to its VFO on that frequency, as the keypad would |
//! | `FR`, `FT` | the active slot as the VFO (0 A, 1 B) | `FR0`/`FR1` makes A or B the active slot; `FT` only as `FR` is (the radio transmits on the active slot) |
//! | `MD` | `MD4;` FM (FM, NFM, WFM), `MD5;` AM (AM, NAM) | `MD4` FM, `MD5` AM (a narrow one stays narrow); the rest refused |
//! | `IF` | the TS-2000's 38-byte status: frequency, mode, VFO, receiving, no split | - |
//! | `SM` | `SM0` the active slot's S-meter, 0000-0030 (S9 = 15) | - |
//! | `SQ` | `SQ0` its squelch, 000-255 (level 0-9 scaled) | refused |
//! | `FW`, `SH`, `SL` | `FW0000;`, `SH00;`, `SL00;`: the mode's own filter (what hamlib asks with the mode) | refused |
//! | `FV` | `FV1.00;` | - |
//! | `TX`, `RX`, `KY`, ... | `TX` is refused (`?;`): the RM-08 never transmits (HW.md rule 2), and nothing here can key it; `RX` (receive) is taken: it already is | |
//!
//! Pure logic over a [`Rig`]: the radio's App (`ferrite_app::cat`) and the tests' model.

/// What the protocol needs of the radio. `vfo`: 0 A, 1 B.
pub trait Rig {
    /// The slot's frequency (Hz).
    fn freq(&self, vfo: u8) -> u32;
    /// Tune the slot's VFO to `hz` (Hz); false if the radio refused (out of band, transmitting, a mode that holds it).
    fn set_freq(&mut self, vfo: u8, hz: u32) -> bool;
    /// The slot's mode as Kenwood's digit: 4 FM, 5 AM.
    fn mode(&self, vfo: u8) -> u8;
    /// Set it (4 or 5); false if refused.
    fn set_mode(&mut self, vfo: u8, md: u8) -> bool;
    /// The active slot (0 or 1; the data slot C reads as A).
    fn active(&self) -> u8;
    fn set_active(&mut self, vfo: u8) -> bool;
    /// The active slot's signal, as the TS-2000's main S-meter (0-30, S9 = 15).
    fn smeter(&self) -> u8;
    /// The active slot's squelch, 0-255.
    fn squelch(&self) -> u8;
}

/// Kenwood's mode digits.
pub const MD_FM: u8 = 4;
pub const MD_AM: u8 = 5;
/// The TS-2000's ID.
pub const ID: &[u8] = b"ID019;";
/// The longest command kept (`FA` and 11 digits); longer is refused at its `;`.
const LINE: usize = 16;

/// The parser: bytes in, answers out (`out` is handed each answer whole).
pub struct Cat {
    line: [u8; LINE],
    n: usize,
    over: bool,
}

impl Default for Cat {
    fn default() -> Self {
        Self::new()
    }
}

impl Cat {
    pub const fn new() -> Self {
        Self { line: [0; LINE], n: 0, over: false }
    }

    /// One byte from the port.
    pub fn feed(&mut self, b: u8, rig: &mut impl Rig, out: &mut impl FnMut(&[u8])) {
        match b {
            b';' => {
                let (line, n, over) = (self.line, self.n, self.over);
                (self.n, self.over) = (0, false);
                if over {
                    out(b"?;");
                } else if n > 0 {
                    command(&line[..n], rig, out);
                }
            }
            b'\r' | b'\n' | b' ' => {}
            _ if self.n < LINE => {
                self.line[self.n] = b.to_ascii_uppercase();
                self.n += 1;
            }
            _ => self.over = true,
        }
    }
}

fn digits(s: &[u8]) -> Option<u32> {
    if s.is_empty() || s.len() > 11 || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    s.iter().try_fold(0u32, |v, &d| v.checked_mul(10)?.checked_add((d - b'0') as u32))
}

/// `v` as `w` digits, zero padded.
fn num(v: u32, w: usize, out: &mut [u8]) {
    let mut v = v;
    for i in (0..w).rev() {
        out[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
}

fn freq_answer(cmd: &[u8], hz: u32, out: &mut impl FnMut(&[u8])) {
    let mut a = [0u8; 14];
    a[..2].copy_from_slice(cmd);
    num(hz, 11, &mut a[2..13]);
    a[13] = b';';
    out(&a);
}

fn command(l: &[u8], rig: &mut impl Rig, out: &mut impl FnMut(&[u8])) {
    const NO: &[u8] = b"?;";
    if l.len() < 2 {
        return out(NO);
    }
    let (cmd, p) = (&l[..2], &l[2..]);
    match (cmd, p) {
        (b"ID", []) => out(ID),
        (b"PS", []) => out(b"PS1;"),
        (b"PS", b"1") => {}
        (b"AI", []) => out(b"AI0;"),
        (b"AI", b"0") => {}
        (b"FA" | b"FB", []) => freq_answer(cmd, rig.freq((cmd[1] == b'B') as u8), out),
        (b"FA" | b"FB", _) => match digits(p) {
            Some(hz) if rig.set_freq((cmd[1] == b'B') as u8, hz) => {}
            _ => out(NO),
        },
        (b"FR" | b"FT", []) => out(&[cmd[0], cmd[1], b'0' + rig.active(), b';']),
        (b"FR", [v @ (b'0' | b'1')]) => {
            if !rig.set_active(v - b'0') {
                out(NO)
            }
        }
        // the radio transmits on the active slot: FT can only say so
        (b"FT", [v @ (b'0' | b'1')]) if v - b'0' == rig.active() => {}
        (b"MD", []) => out(&[b'M', b'D', b'0' + rig.mode(rig.active()), b';']),
        (b"MD", [m @ (b'4' | b'5')]) => {
            let a = rig.active();
            if !rig.set_mode(a, m - b'0') {
                out(NO)
            }
        }
        (b"IF", []) => {
            // P1 frequency (11), P2 5 spaces, P3 RIT/XIT offset "+0000", P4 RIT off, P5 XIT off, P6 bank, P7 channel
            // (2), P8 0 receiving, P9 mode, P10 the VFO (0 A, 1 B), P11 no scan, P12 no split, P13 no tone, P14 tone
            // number (2), P15 no shift
            let v = rig.active();
            let mut a = *b"IF00000000000     +000000000000000000;";
            num(rig.freq(v), 11, &mut a[2..13]);
            a[29] = b'0' + rig.mode(v);
            a[30] = b'0' + v;
            out(&a);
        }
        (b"SM", [] | b"0") => {
            let mut a = *b"SM00000;";
            num(rig.smeter().min(30) as u32, 4, &mut a[3..7]);
            out(&a);
        }
        (b"FW", []) => out(b"FW0000;"),
        (b"SH", []) => out(b"SH00;"),
        (b"SL", []) => out(b"SL00;"),
        (b"FV", []) => out(b"FV1.00;"),
        (b"SQ", [] | b"0") => {
            let mut a = *b"SQ0000;";
            num(rig.squelch() as u32, 3, &mut a[3..6]);
            out(&a);
        }
        // Receive: it already is. Transmit, CW keying and the rest: refused, nothing keys the transmitter.
        (b"RX", []) => {}
        _ => out(NO),
    }
}

/// dBm to the TS-2000's main S-meter (0-30): S0-S9 in 6 dB steps from -147 dBm (S9 = -93 dBm, VHF's), 0-15; then
/// to S9+60 dB in 4 dB steps, 15-30.
pub fn smeter(dbm: i16) -> u8 {
    let d = dbm as i32;
    if d <= -147 {
        0
    } else if d <= -93 {
        ((d + 147) * 15 / 54) as u8
    } else {
        (15 + (d + 93) / 4).min(30) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{format, string::String, vec::Vec};

    /// The tests' radio: two slots, the rules a real one has (a band, no transmit).
    struct Model {
        f: [u32; 2],
        md: [u8; 2],
        act: u8,
        sm: u8,
        sq: u8,
        /// Every change asked for, in order: a transmit would show here (and there is no way to ask for one).
        log: Vec<String>,
    }

    impl Rig for Model {
        fn freq(&self, v: u8) -> u32 {
            self.f[v as usize]
        }
        fn set_freq(&mut self, v: u8, hz: u32) -> bool {
            self.log.push(format!("freq {v} {hz}"));
            if !(18_000_000..=1_000_000_000).contains(&hz) {
                return false;
            }
            self.f[v as usize] = hz;
            true
        }
        fn mode(&self, v: u8) -> u8 {
            self.md[v as usize]
        }
        fn set_mode(&mut self, v: u8, md: u8) -> bool {
            self.log.push(format!("mode {v} {md}"));
            self.md[v as usize] = md;
            true
        }
        fn active(&self) -> u8 {
            self.act
        }
        fn set_active(&mut self, v: u8) -> bool {
            self.log.push(format!("active {v}"));
            self.act = v;
            true
        }
        fn smeter(&self) -> u8 {
            self.sm
        }
        fn squelch(&self) -> u8 {
            self.sq
        }
    }

    fn rig() -> Model {
        Model { f: [145_500_000, 433_500_000], md: [4, 5], act: 0, sm: 7, sq: 85, log: Vec::new() }
    }

    fn run(r: &mut Model, s: &str) -> String {
        let mut c = Cat::new();
        let mut o = Vec::new();
        for b in s.bytes() {
            c.feed(b, r, &mut |a| o.extend_from_slice(a));
        }
        String::from_utf8(o).unwrap()
    }

    #[test]
    fn hamlib_opening() {
        let mut r = rig();
        assert_eq!(run(&mut r, "ID;"), "ID019;");
        assert_eq!(run(&mut r, "PS;AI;AI0;PS1;"), "PS1;AI0;");
        assert_eq!(run(&mut r, "\r\nid;\n"), "ID019;", "line ends and case don't matter");
        assert!(r.log.is_empty(), "reads change nothing");
    }

    #[test]
    fn frequencies() {
        let mut r = rig();
        assert_eq!(run(&mut r, "FA;FB;"), "FA00145500000;FB00433500000;");
        assert_eq!(run(&mut r, "FA00146520000;FA;"), "FA00146520000;");
        assert_eq!(run(&mut r, "FB00440000000;FB;"), "FB00440000000;");
        // out of the radio's range, too long, not digits: refused, nothing changed
        assert_eq!(run(&mut r, "FA00001000000;FA;"), "?;FA00146520000;");
        assert_eq!(run(&mut r, "FA001465200000000;"), "?;");
        assert_eq!(run(&mut r, "FA0014652000x;"), "?;");
        assert_eq!(run(&mut r, "FA99999999999;"), "?;", "past u32");
    }

    #[test]
    fn vfo_and_mode() {
        let mut r = rig();
        assert_eq!(run(&mut r, "FR;FT;MD;"), "FR0;FT0;MD4;");
        assert_eq!(run(&mut r, "FR1;FR;MD;"), "FR1;MD5;");
        assert_eq!(run(&mut r, "FT1;FT0;FR2;"), "?;?;", "TX follows RX; no memory VFO");
        assert_eq!(run(&mut r, "MD4;MD;"), "MD4;");
        assert_eq!(run(&mut r, "MD1;MD2;MD3;"), "?;?;?;", "no SSB or CW");
        assert_eq!(r.mode(1), 4);
    }

    #[test]
    fn status_as_the_ts2000_sends_it() {
        let mut r = rig();
        let s = run(&mut r, "IF;");
        assert_eq!(s.len(), 38);
        assert_eq!(&s[..13], "IF00145500000");
        assert_eq!(&s[28..31], "040", "receiving, FM, VFO A");
        assert_eq!(&s[32..33], "0", "no split");
        assert!(s.ends_with(';'));
        r.act = 1;
        let s = run(&mut r, "IF;");
        assert_eq!((&s[2..13], &s[29..31]), ("00433500000", "51"));
    }

    #[test]
    fn meters() {
        let mut r = rig();
        assert_eq!(run(&mut r, "SM0;SM;SQ0;"), "SM00007;SM00007;SQ0085;");
        assert_eq!(run(&mut r, "SQ0100;"), "?;", "the squelch is set on the radio");
        assert_eq!(run(&mut r, "FW;SH;SL;FV;FW2400;"), "FW0000;SH00;SL00;FV1.00;?;");
        assert_eq!((smeter(-150), smeter(-147), smeter(-93), smeter(-33), smeter(0)), (0, 0, 15, 30, 30));
        assert_eq!(smeter(-120), 7);
    }

    /// The RM-08 never transmits: every way a CAT program asks for it is refused, and nothing reaches the radio.
    #[test]
    fn transmit_is_refused() {
        let mut r = rig();
        assert_eq!(run(&mut r, "TX;TX0;TX1;TX2;KY HELLO;"), "?;?;?;?;?;");
        assert_eq!(run(&mut r, "RX;"), "", "receive: it already is");
        assert!(r.log.is_empty());
        let s = run(&mut r, "TX1;IF;");
        assert_eq!(&s[2 + 28..2 + 29], "0", "still receiving");
    }

    #[test]
    fn junk_and_overlong() {
        let mut r = rig();
        assert_eq!(run(&mut r, "ZZ;X;;"), "?;?;");
        assert_eq!(run(&mut r, &"A".repeat(100)), "", "no end yet");
        assert_eq!(run(&mut r, &format!("{};ID;", "A".repeat(100))), "?;ID019;");
    }
}
