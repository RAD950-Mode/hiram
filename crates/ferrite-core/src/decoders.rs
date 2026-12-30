//! The decoder slot. The radio runs one decoder at a time, so the active one lives in a single static of this
//! enum and every decoder shares its memory: the slot is as large as the largest. FT8/FT4 (uft48) and WSPR
//! (uwspr), about 12.75 KB each, join when their audio path is in (milestone 6); the budget below already holds
//! them.

#[cfg(not(target_os = "none"))]
use udsc::Receiver as Dsc;
use uafsk::Demodulator as Afsk;

/// Audio rate the DSP task feeds the decoders.
pub const RATE_HZ: u32 = 24_000;

/// RAM the slot may take: FT8's or WSPR's footprint.
pub const BUDGET: usize = 13 * 1024;

/// `repr(u8)` (SAFE-8.3): each variant is laid out as a `repr(C)` struct of the tag and its decoder, so [`put`] can
/// write a decoder straight into the slot instead of building it on the stack and copying it in.
#[allow(clippy::large_enum_variant)] // the slot is as large as its largest decoder by design
#[repr(u8)]
pub enum Decoder {
    Off = 0,
    /// APRS and other 1200-baud AFSK packet (uaprs parses the frames).
    Afsk(Afsk) = 1,
    /// Marine DSC, channel 70. Out of the radio's image while nothing there starts it (roadmap 6c; 3.4 KB).
    #[cfg(not(target_os = "none"))]
    Dsc(Dsc) = 2,
    /// SSTV pictures (chapter 27a), while the SSTV screen is open.
    Sstv(usstv::Decoder) = 3,
    /// ACARS (ACARS-11), while the ACARS screen is open and the radio tuned for it.
    Acars(crate::acarsrx::Demod) = 4,
    /// CW IDs (DEC-25), on the slot heard while 0 4 6 is on and APRS doesn't want the slot.
    Cw(udsp::cw::Decoder) = 5,
}

/// One variant of [`Decoder`] as the language lays it out under `repr(u8)`: the tag, then the decoder.
#[repr(C)]
struct Slot<T> {
    tag: u8,
    val: T,
}

/// SAFE-8.3: put a decoder in the slot where it lives. `*d = Decoder::Sstv(..)` built the 8 KB SSTV decoder in a
/// frame of its own and copied it over (`set_sstv`'s frame was 8056 B, on top of whatever the DSP task's interrupt
/// preempted); written through the variant's own address, the constructor fills the slot directly. The tag goes
/// last, so the slot reads Off until the decoder is whole.
#[inline(always)]
fn put<T>(d: &mut Decoder, tag: u8, init: impl FnOnce(&mut core::mem::MaybeUninit<T>)) {
    *d = Decoder::Off; // the old one dropped first; Off is the tag alone
    let p = (d as *mut Decoder).cast::<Slot<core::mem::MaybeUninit<T>>>();
    // SAFETY: under `repr(u8)` every variant `V(T) = tag` is laid out as `Slot<T>` (the Reference, "Primitive
    // representation of enums with fields"), and `MaybeUninit<T>` as `T`; the caller's tag is T's variant, `d` is
    // valid and exclusively ours, `init` leaves a whole T (`MaybeUninit::write`, or a field-by-field init that
    // returns it assumed init), and the slot holds Off (nothing to drop) until the tag makes it that variant.
    unsafe {
        init(&mut *core::ptr::addr_of_mut!((*p).val));
        core::ptr::addr_of_mut!((*p).tag).write(tag);
    }
}

/// A screen that takes the slot while it's open, the other decoders waiting (SSTV-1, ACARS-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    None,
    Sstv,
    Acars,
}

/// What a decoder found, handed to the event bus.
pub enum Found<'a> {
    Frame(&'a [u8]),
    /// An FX.25 block, collected but not corrected (APRS-44): too slow for the DSP task, so the APRS task
    /// corrects it ([`uafsk::Fx25Block::decode`]).
    Fx25(&'a uafsk::Fx25Block),
    /// A frame heard but not decoded (APRS-56): its FCS failed on every slicer.
    Miss(&'a uafsk::Miss),
    #[cfg(not(target_os = "none"))]
    Call(&'a udsc::Call<'a>),
    /// SSTV-2: a picture started (its VIS code), a line of it, or its end (whole or not).
    SstvStart(u8),
    SstvLine(u16, &'a [u16; usstv::mode::WIDTH]),
    SstvEnd(bool),
    /// ACARS-11: a frame's bytes after SOH, up to its CRC.
    Acars(&'a [u8]),
    /// DEC-25: a Morse character (A-Z, 0-9, punctuation, b' ' between words).
    Cw(u8),
}

/// The SSTV decoder's lines, to the slot's caller.
struct SstvOut<'f, F: FnMut(Found)>(&'f mut F);

impl<F: FnMut(Found)> usstv::Sink for SstvOut<'_, F> {
    fn start(&mut self, mode: &'static usstv::Mode) {
        (self.0)(Found::SstvStart(mode.vis));
    }
    fn line(&mut self, y: u16, px: &[u16; usstv::mode::WIDTH]) {
        (self.0)(Found::SstvLine(y, px));
    }
    fn end(&mut self, complete: bool) {
        (self.0)(Found::SstvEnd(complete));
    }
}

impl Decoder {
    pub fn afsk() -> Self {
        Decoder::Afsk(Afsk::new(uafsk::fsk::Config::new(RATE_HZ)))
    }

    #[cfg(not(target_os = "none"))]
    pub fn dsc() -> Self {
        Decoder::Dsc(Dsc::new(uafsk::fsk::Config::new(RATE_HZ)))
    }

    pub fn sstv() -> Self {
        Decoder::Sstv(usstv::Decoder::new(RATE_HZ))
    }

    /// Which screen has the slot now.
    pub fn claim(&self) -> Claim {
        match self {
            Decoder::Sstv(_) => Claim::Sstv,
            Decoder::Acars(_) => Claim::Acars,
            _ => Claim::None,
        }
    }

    /// Puts a new decoder in the slot: SSTV's or ACARS's while its screen has it (SSTV-1, ACARS-11), else `kind`. In a frame of its own:
    /// a decoder is built by value, as large as the slot, and built inline in the DSP task's poll it made that frame
    /// 12.9 KB on every poll, on top of what the DSP's interrupt preempts. Black faulted receiving SSTV (the stack ran
    /// into the statics, Nov 17, 2026); here the temporary (9.6 KB for SSTV's) is on the stack only while the slot
    /// changes, not on every block of audio.
    #[inline(never)]
    pub fn set(&mut self, claim: Claim, kind: crate::msg::DecoderKind) {
        use crate::msg::DecoderKind;
        *self = Decoder::Off; // the old one dropped first (nothing of it is kept)
        // ferrite#73: each kind built in a frame of its own, as large as that decoder: one frame for all held SSTV's
        // 11 KB for any change, APRS's on or off too, on top of whatever the DSP task's interrupt preempted.
        match (claim, kind) {
            (Claim::Sstv, _) => set_sstv(self),
            (Claim::Acars, _) => set_acars(self),
            (Claim::None, DecoderKind::Off) => {}
            (Claim::None, DecoderKind::Afsk) => set_afsk(self),
            #[cfg(not(target_os = "none"))]
            (Claim::None, DecoderKind::Dsc) => set_dsc(self),
            (Claim::None, DecoderKind::Cw) => set_cw(self),
        }
    }

    /// DEC-25: the carrier gone or the slot changed: the CW character in progress out, the decoder afresh.
    pub fn finish(&mut self, mut found: impl FnMut(Found)) {
        if let Decoder::Cw(d) = self {
            d.finish(&mut |c| found(Found::Cw(c)));
        }
    }

    /// SSTV-2.5: a mode started by hand (its VIS code; 0 stops the picture being received).
    pub fn sstv_force(&mut self, vis: u8, mut found: impl FnMut(Found)) {
        if let Decoder::Sstv(d) = self {
            let mut out = SstvOut(&mut found);
            match usstv::Mode::by_vis(vis) {
                Some(m) => d.force(m, &mut out),
                None => d.stop(&mut out),
            }
        }
    }

    /// The AFSK demodulator's carrier detect: 1200-baud data heard now (APRS-56.4); false for the others.
    pub fn busy(&self) -> bool {
        matches!(self, Decoder::Afsk(d) if d.busy())
    }

    /// One block of audio. Each decoder in a frame of its own (ferrite#73): inline, the AFSK path that runs on
    /// every block while APRS listens carried SSTV's and ACARS's locals too, on the stack the DSP task's interrupt
    /// adds to whatever it preempts.
    #[inline]
    pub fn push(&mut self, block: &[i16], mut found: impl FnMut(Found)) {
        match self {
            Decoder::Off => {}
            Decoder::Afsk(d) => push_afsk(d, block, &mut found),
            #[cfg(not(target_os = "none"))]
            Decoder::Dsc(d) => push_dsc(d, block, &mut found),
            Decoder::Sstv(d) => push_sstv(d, block, &mut found),
            Decoder::Acars(d) => push_acars(d, block, &mut found),
            Decoder::Cw(d) => push_cw(d, block, &mut found),
        }
    }
}

#[inline(never)]
fn set_sstv(d: &mut Decoder) {
    put::<usstv::Decoder>(d, 3, |s| {
        usstv::Decoder::init(s, RATE_HZ);
    });
}

#[inline(never)]
fn set_acars(d: &mut Decoder) {
    put::<crate::acarsrx::Demod>(d, 4, |s| {
        s.write(crate::acarsrx::Demod::new(RATE_HZ));
    });
}

#[inline(never)]
fn set_afsk(d: &mut Decoder) {
    put::<Afsk>(d, 1, |s| {
        Afsk::init(s, uafsk::fsk::Config::new(RATE_HZ));
    });
}

#[cfg(not(target_os = "none"))]
#[inline(never)]
fn set_dsc(d: &mut Decoder) {
    put::<Dsc>(d, 2, |s| {
        s.write(Dsc::new(uafsk::fsk::Config::new(RATE_HZ)));
    });
}

#[inline(never)]
fn set_cw(d: &mut Decoder) {
    put::<udsp::cw::Decoder>(d, 5, |s| {
        s.write(udsp::cw::Decoder::new(RATE_HZ));
    });
}

#[inline(never)]
fn push_cw<F: FnMut(Found)>(d: &mut udsp::cw::Decoder, block: &[i16], found: &mut F) {
    d.feed(block, &mut |c| found(Found::Cw(c)));
}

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
fn push_dsc<F: FnMut(Found)>(d: &mut Dsc, block: &[i16], found: &mut F) {
    block.iter().for_each(|&x| d.push(x, |c| found(Found::Call(c))));
}

#[inline(never)]
fn push_sstv<F: FnMut(Found)>(d: &mut usstv::Decoder, block: &[i16], found: &mut F) {
    d.feed(block, &mut SstvOut(found));
}

#[inline(never)]
fn push_acars<F: FnMut(Found)>(d: &mut crate::acarsrx::Demod, block: &[i16], found: &mut F) {
    d.feed(block, |f| found(Found::Acars(f)));
}

const _: () = assert!(core::mem::size_of::<Decoder>() <= BUDGET);

/// DEC-18, DEC-25.4: the decoder the slot runs when no screen claims it: what APRS wants (AFSK) first, else CW
/// while a slot is heard for it (`cw`, [`crate::msg::CW_NONE`] for none), else none.
pub fn wanted(aprs: crate::msg::DecoderKind, cw: u8) -> crate::msg::DecoderKind {
    use crate::msg::DecoderKind;
    if aprs != DecoderKind::Off {
        aprs
    } else if cw != crate::msg::CW_NONE {
        DecoderKind::Cw
    } else {
        DecoderKind::Off
    }
}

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
        let (mut n, mut ok, mut pad, mut ends) = (0usize, 0usize, 0usize, 0usize);
        for c in m.alpha() {
            n += 1;
            let printable = (0x20..0x7F).contains(&c);
            ok += printable as usize;
            ends += matches!(c, b'\t' | b'\n' | b'\r') as usize;
            pad = if matches!(c, 0 | 3 | 4) { pad + 1 } else { 0 };
        }
        let n = n - pad.min(n); // the trailing padding isn't the message
        // nor are the line ends of a text of short lines: counted as unprintable they had it read as digits (not where
        // they are many: a few digits read as text can hold one)
        let n = if ok > 4 * ends { n - ends } else { n };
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
            // a line's end (CR, LF, both) or a tab is one space: dropped, it ran the two words together
            let mut gap = true;
            for c in m.alpha() {
                let end = matches!(c, b'\t' | b'\n' | b'\r');
                let c = if end { b' ' } else { c };
                if (0x20..0x7F).contains(&c) && !(end && gap) {
                    put(c);
                    gap = c == b' ';
                }
            }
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

    /// SAFE-8.3: `set` writes each decoder straight into the slot (`put`): every kind lands as its own variant, from
    /// any other, and runs (a block of silence through it, then a whole SSTV picture's worth of state dropped).
    #[test]
    fn set_puts_each_kind_in_place() {
        use crate::msg::DecoderKind as K;
        type Is = fn(&Decoder) -> bool;
        let want: [(Claim, K, Is); 6] = [
            (Claim::Sstv, K::Off, |d| matches!(d, Decoder::Sstv(_))),
            (Claim::Acars, K::Afsk, |d| matches!(d, Decoder::Acars(_))),
            (Claim::None, K::Afsk, |d| matches!(d, Decoder::Afsk(_))),
            (Claim::None, K::Dsc, |d| matches!(d, Decoder::Dsc(_))),
            (Claim::None, K::Cw, |d| matches!(d, Decoder::Cw(_))),
            (Claim::None, K::Off, |d| matches!(d, Decoder::Off)),
        ];
        extern crate std;
        let mut d = std::boxed::Box::new(Decoder::Off);
        for (claim, kind, is) in want.iter().chain(want.iter().rev()) {
            d.set(*claim, *kind);
            assert!(is(&d), "{claim:?} {kind:?}");
            assert_eq!(d.claim(), *claim);
            d.push(&[0i16; 240], |_| {});
        }
    }

    /// DEC-25.4, DEC-18: the slot is APRS's when it wants it, CW's only when it doesn't and a slot is heard; and
    /// the CW decoder in the slot reads a generated ID's characters.
    #[test]
    fn dec_25_4_cw_yields_to_aprs() {
        use crate::msg::{DecoderKind, CW_NONE};
        assert_eq!(wanted(DecoderKind::Afsk, 1), DecoderKind::Afsk, "APRS first");
        assert_eq!(wanted(DecoderKind::Off, 1), DecoderKind::Cw);
        assert_eq!(wanted(DecoderKind::Off, CW_NONE), DecoderKind::Off, "no slot heard");
        assert_eq!(wanted(DecoderKind::Afsk, CW_NONE), DecoderKind::Afsk);
        let mut d = Decoder::Off;
        d.set(Claim::None, DecoderKind::Cw);
        assert!(matches!(d, Decoder::Cw(_)));
        // "K7S" at 20 WPM, 800 Hz: 60 ms a dot (marks and gaps in dots)
        extern crate std;
        let mut x = std::vec::Vec::new();
        let elems = [(false, 5), (true, 3), (false, 1), (true, 1), (false, 1), (true, 3), (false, 3)]
            .into_iter()
            .chain([(true, 3), (false, 1), (true, 3), (false, 1), (true, 1), (false, 1), (true, 1), (false, 1), (true, 1), (false, 3)])
            .chain([(true, 1), (false, 1), (true, 1), (false, 1), (true, 1), (false, 10)]);
        for (on, dots) in elems {
            for i in 0..dots * 60 * 24 {
                let t = i as f32 / 24_000.0;
                x.push(if on { (6000.0 * (2.0 * core::f32::consts::PI * 800.0 * t).sin()) as i16 } else { 0 });
            }
        }
        let mut got = std::vec::Vec::new();
        for b in x.chunks(192) {
            d.push(b, |f| if let Found::Cw(c) = f { got.push(c) });
        }
        d.finish(|f| if let Found::Cw(c) = f { got.push(c) });
        assert_eq!(got, b"K7S");
    }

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
        for mut d in [Decoder::Off, Decoder::dsc(), Decoder::afsk()] {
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
}
