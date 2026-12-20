//! CW heard (DEC-25): the Morse the DSP task's decoder (`udsp::cw`) reads in a slot's audio, kept for its card,
//! where it takes the state word's place ("CW PI3UTR"), as DTMF heard does (DEC-6.1). [`END_MS`] after its last
//! character the text is finished: it goes to the event log if it holds a callsign (DEC-25.3), and a character
//! after that starts a new text. It stays on the card [`HOLD_MS`] after its last character, unless a new
//! transmission (the squelch opening again, or a new ID) replaces it sooner (DEC-25.1).

/// The characters kept: the newest, older ones dropped from the front.
pub const MAX: usize = 10;
/// The packed text's bytes: six bits a character.
const BYTES: usize = (MAX * 6).div_ceil(8);
/// A text is finished this long after its last character (the decoder's string ends after as long: `udsp::cw`).
pub const END_MS: u32 = 5000;
/// Shown this long after the last character (Alex, Dec 20, 2026: 5 s was too short to read it).
pub const HOLD_MS: u32 = 30_000;

/// The characters a text holds, a 6-bit code each (its place here plus 1; 0 ends the text).
static CHARS: &[u8; 44] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 /?=+-.,";

/// A slot's text: A-Z, 0-9, punctuation and single spaces, six bits a character (8 bytes: the live snapshot
/// holds three, and a ninth byte would cost four with the padding).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Heard {
    p: [u8; BYTES],
}

/// A [`Heard`]'s characters, unpacked.
pub struct Text {
    t: [u8; MAX],
    n: u8,
}

impl Text {
    pub fn as_bytes(&self) -> &[u8] {
        &self.t[..self.n as usize]
    }
}

impl Heard {
    pub const NONE: Heard = Heard { p: [0; BYTES] };

    pub fn is_empty(&self) -> bool {
        self.p[0] & 0x3F == 0
    }

    fn code(&self, i: usize) -> u8 {
        let bit = i * 6;
        let w = self.p[bit / 8] as u16 | (*self.p.get(bit / 8 + 1).unwrap_or(&0) as u16) << 8;
        (w >> (bit % 8)) as u8 & 0x3F
    }

    fn set(&mut self, i: usize, c: u8) {
        let bit = i * 6;
        let mut w = self.p[bit / 8] as u16 | (*self.p.get(bit / 8 + 1).unwrap_or(&0) as u16) << 8;
        w = w & !(0x3F << (bit % 8)) | (c as u16) << (bit % 8);
        self.p[bit / 8] = w as u8;
        if let Some(x) = self.p.get_mut(bit / 8 + 1) {
            *x = (w >> 8) as u8;
        }
    }

    /// The characters.
    pub fn text(&self) -> Text {
        let mut t = Text { t: [0; MAX], n: 0 };
        for i in 0..MAX {
            let c = self.code(i);
            if c == 0 {
                break;
            }
            t.t[i] = CHARS[c as usize - 1];
            t.n += 1;
        }
        t
    }

    /// A character on the end: no space first or twice running, none outside [`CHARS`]; full, the oldest goes (and
    /// a space left in front).
    pub fn push(&mut self, c: u8) {
        if !CHARS.contains(&c) {
            return;
        }
        let mut t = self.text();
        let n = t.n as usize;
        if c == b' ' && (n == 0 || t.t[n - 1] == b' ') {
            return;
        }
        if n == MAX {
            t.t.copy_within(1.., 0);
            t.t[MAX - 1] = c;
            if t.t[0] == b' ' {
                t.t.copy_within(1.., 0);
                t.n -= 1;
            }
        } else {
            t.t[n] = c;
            t.n += 1;
        }
        *self = Heard::NONE;
        for (i, &x) in t.as_bytes().iter().enumerate() {
            self.set(i, CHARS.iter().position(|&y| y == x).unwrap_or(0) as u8 + 1);
        }
    }
}

/// A slot's text and when its last character came: the Radio task keeps one per slot and publishes [`Track::heard`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Track {
    pub heard: Heard,
    at: u32,
    /// The text is finished ([`END_MS`] passed): handed out for the log, kept for the card only.
    ended: bool,
    /// The slot's squelch at the last tick (a new transmission is its opening).
    open: bool,
}

impl Track {
    pub const NEW: Track = Track { heard: Heard::NONE, at: 0, ended: false, open: false };

    /// A character from the decoder at `now` (ms): after a finished text, the start of a new one.
    pub fn char(&mut self, c: u8, now: u32) {
        if self.ended {
            self.heard = Heard::NONE;
            self.ended = false;
        }
        self.heard.push(c);
        self.at = now;
    }

    /// Every tick, with the slot's squelch: [`END_MS`] after the last character the text is finished and returned
    /// once (for the event log, DEC-25.3); it leaves the card [`HOLD_MS`] after it, or when the squelch opens again
    /// once it is finished (a new transmission). True in the second value if the card's text changed.
    pub fn tick(&mut self, now: u32, open: bool) -> (Option<Heard>, bool) {
        let rise = open && !self.open;
        self.open = open;
        if self.heard.is_empty() {
            return (None, false);
        }
        let age = now.wrapping_sub(self.at);
        let mut done = None;
        if !self.ended && age >= END_MS {
            self.ended = true;
            done = Some(self.heard);
        }
        let gone = age >= HOLD_MS || self.ended && rise && done.is_none();
        if gone {
            self.heard = Heard::NONE;
            self.ended = false;
        }
        (done, gone)
    }
}

/// DEC-25.3: the first word of `text` that looks like a callsign: an ITU prefix (one to three characters with a
/// letter among them), a digit, then one to four letters, with a `/` part before or after allowed ("PI3UTR",
/// "VE7RVF/R", "4X1AB", "DL/PA3ABC"). "DE", "73", "QRV" and the like are not.
pub fn callsign(text: &[u8]) -> Option<&[u8]> {
    text.split(|&c| c == b' ').find(|w| w.split(|&c| c == b'/').any(base_call) && w.len() <= MAX)
}

fn base_call(w: &[u8]) -> bool {
    if !(3..=8).contains(&w.len()) || !w.iter().all(u8::is_ascii_alphanumeric) {
        return false;
    }
    let letters = w.iter().rev().take_while(|c| c.is_ascii_uppercase()).count();
    if !(1..=4).contains(&letters) || letters >= w.len() {
        return false;
    }
    let d = w.len() - letters - 1; // the digit before the suffix
    let prefix = &w[..d];
    w[d].is_ascii_digit() && (1..=3).contains(&prefix.len()) && prefix.iter().any(u8::is_ascii_uppercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(s: &[u8]) -> Heard {
        let mut h = Heard::NONE;
        s.iter().for_each(|&c| h.push(c));
        h
    }

    /// DEC-25.1: characters in order, single spaces, the newest ten.
    #[test]
    fn dec_25_1_text_kept() {
        assert_eq!(heard(b" PI3UTR  K").text().as_bytes(), b"PI3UTR K");
        assert_eq!(heard(b"DE PI3UTR PI3UTR").text().as_bytes(), b"UTR PI3UTR");
        assert_eq!(heard(b"ABC DEFGHIJKL").text().as_bytes(), b"DEFGHIJKL", "the space left in front dropped");
        assert_eq!(heard(b"ABCDEFGHIJKLMN").text().as_bytes(), b"EFGHIJKLMN");
        assert_eq!(heard(b"0189 /?=+-.,").text().as_bytes(), b"89 /?=+-.,", "every character kept");
        assert!(heard(b"  ").is_empty());
    }

    fn sent(t: &mut Track, text: &[u8], from: u32) -> u32 {
        for (i, &c) in text.iter().enumerate() {
            t.char(c, from + i as u32 * 300);
        }
        from + (text.len() as u32 - 1) * 300
    }

    /// DEC-25.1, DEC-25.3: finished (handed out once, for the log) 5 s after the last character; on the card until 30
    /// s after it: shown at 29 s, gone at 30.
    #[test]
    fn dec_25_1_held_30_s_and_finished_at_5() {
        let mut t = Track::NEW;
        let last = sent(&mut t, b"PI3UTR", 1000);
        assert_eq!(t.tick(last + END_MS - 1, true), (None, false));
        let (done, gone) = t.tick(last + END_MS, true);
        assert_eq!(done.map(|h| h.text().as_bytes().to_vec()), Some(b"PI3UTR".to_vec()), "finished at 5 s");
        assert!(!gone && !t.heard.is_empty(), "still on the card");
        assert_eq!(t.tick(last + 29_000, false), (None, false), "shown at 29 s");
        assert_eq!(t.heard.text().as_bytes(), b"PI3UTR");
        assert_eq!(t.tick(last + HOLD_MS, false), (None, true), "gone at 30 s");
        assert!(t.heard.is_empty());
        assert_eq!(t.tick(last + 2 * HOLD_MS, false), (None, false), "nothing to clear");
    }

    /// DEC-25.1: a new transmission replaces a finished text before the 30 s: the squelch opening again (voice),
    /// or a new ID's first character. Before the text is finished, neither: a flutter mid-ID keeps it.
    #[test]
    fn dec_25_1_a_new_transmission_replaces_it() {
        let mut t = Track::NEW;
        let last = sent(&mut t, b"PI3UTR", 1000);
        t.tick(last + 100, true);
        t.tick(last + 200, false);
        assert_eq!(t.tick(last + 300, true), (None, false), "the squelch flutters before it is finished: kept");
        t.tick(last + END_MS, false); // finished, the carrier gone
        assert_eq!(t.tick(last + 8_000, true), (None, true), "a voice transmission: replaced at once");
        assert!(t.heard.is_empty());

        let last = sent(&mut t, b"PI3UTR", 20_000);
        t.tick(last + END_MS, true);
        let again = sent(&mut t, b"PI2NOS", last + 12_000);
        assert_eq!(t.heard.text().as_bytes(), b"PI2NOS", "a new ID starts a new text, not \"PI3UTRPI2NOS\"");
        assert_eq!(t.tick(again + END_MS, true).0.map(|h| h.text().as_bytes().to_vec()), Some(b"PI2NOS".to_vec()));
    }

    /// DEC-25.3: what counts as a callsign.
    #[test]
    fn dec_25_3_callsigns() {
        for (t, want) in [
            (&b"PI3UTR"[..], Some(&b"PI3UTR"[..])),
            (b"DE PI3UTR", Some(b"PI3UTR")),
            (b"VE7RVF/R", Some(b"VE7RVF/R")),
            (b"W1AW 73", Some(b"W1AW")),
            (b"4X1AB", Some(b"4X1AB")),
            (b"DL/PA3ABC", Some(b"DL/PA3ABC")),
            (b"GB3WE", Some(b"GB3WE")),
            (b"DE 73", None),
            (b"QRV", None),
            (b"EEEE", None),
            (b"12345", None),
            (b"TEST", None),
            (b"K1", None),
        ] {
            assert_eq!(callsign(t), want, "{}", core::str::from_utf8(t).unwrap());
        }
    }
}
