//! POCSAG through the BK4829's own FSK modem (DEC-4, DEC-23, decision 453): the modem finds the sync codeword and
//! hands over each batch's 64 bytes as 32 FIFO words; this turns them into codewords and pages. Pure, so the host
//! tests run it; the Radio task feeds it ([`PagerRx::sync`], [`PagerRx::word`], [`PagerRx::end`]).

use crate::decoders::Page;
use upocsag::decode::Decoder;

/// A batch after its sync codeword: 16 codewords of 4 bytes.
pub const BATCH_BYTES: u16 = 64;
/// The modem's frame: the first batch, then 29 more each behind its own sync codeword (the modem doesn't find a
/// sync with no preamble before it quickly enough after a frame ends, bench Nov 24, 2026). The longest the modem
/// takes (2048 bytes); [`PagerRx`] stops at the first missing sync, where the transmission ended.
pub const FRAME_BYTES: u16 = BATCH_BYTES + 29 * (BATCH_BYTES + 4);

/// DEC-7.2 (Discord report, 0.9.12): the longest the Radio task goes without reading the pager's words while it
/// plays a sound (a page's message sound, a key beep), in ms. The BK4829's receive FIFO holds 8 words, about 93 ms
/// at 1200 baud; waiting through a whole sound (the default message sound is 276 ms) overflowed it, so the pages
/// after the one that chimed lost words or went missing when a network sent them back to back.
pub const SOUND_READ_MS: u32 = 10;
/// A sync codeword with more bits wrong than this isn't one.
const SYNC_ERRS: u32 = 4;
/// The sync codeword, as the modem's four sync bytes (byte 0 first on the air).
pub const SYNC_BYTES: [u8; 4] = [0x7C, 0xD2, 0x15, 0xD8];
/// The speeds 0 4 2 5 offers (DEC-23), in the order 0 4 2 5 stores them: the chip's FSK 1.2K and 2.4K, and 512 on the
/// 1.2K mode with its rate word set for 512 (DEC-23.2: older commercial and Australian paging). Ham paging (DAPNET)
/// is 1200, the default.
pub const BAUDS: [u16; 3] = [1200, 2400, 512];

/// DEC-23.2: how long without a sync after a frame means the transmission ended: about two and a half batches (a
/// batch is 544 bits: 453 ms at 1200 baud, 1063 ms at 512), never under 1.2 s.
pub const fn gap_ms(baud: u16) -> u32 {
    let ms = 1_440_000 / if baud == 0 { 1200 } else { baud as u32 };
    if ms < 1200 { 1200 } else { ms }
}
/// The decoder's message buffer (DEC-4.5): 1688 bits, 241 seven-bit characters, so a page of [`PAGE_TEXT`] is
/// whole and one character more shows it was longer.
///
/// [`PAGE_TEXT`]: crate::decoders::PAGE_TEXT
pub const PAGE_BYTES: usize = (crate::decoders::PAGE_TEXT + 1) * 7 / 8 + 1;

/// One batch's words in, codewords to the decoder, pages out.
pub struct PagerRx {
    dec: Decoder<PAGE_BYTES>,
    half: Option<u16>,
    /// The batch's codewords so far: decoded once it is whole, in the polarity its idle codewords show (an
    /// inverted codeword is a codeword too, so a lone one can't tell; the modem's REG_0B flag didn't, on the bench).
    batch: [u32; 16],
    n: u8,
    /// Words of the sync codeword between batches still to come (2, 1), the first's, and whether the frame has
    /// ended (no sync where one belongs: the rest of the frame is noise).
    sync_left: u8,
    sync_hi: u16,
    over: bool,
    /// DEC-4.4: this frame's polarity as its last sync codeword between batches showed it (None in the first batch,
    /// whose sync the modem took).
    sync_neg: Option<bool>,
}

impl Default for PagerRx {
    fn default() -> Self {
        Self::new(1200)
    }
}

impl PagerRx {
    pub const fn new(baud: u16) -> Self {
        let mut dec = Decoder::new();
        dec.baud = baud;
        PagerRx { dec, half: None, batch: [0; 16], n: 0, sync_left: 0, sync_hi: 0, over: false, sync_neg: None }
    }

    pub fn baud(&self) -> u16 {
        self.dec.baud
    }

    /// The modem found a sync codeword: a batch starts (one cut short is decoded as far as it came).
    pub fn sync(&mut self, mut found: impl FnMut(Page)) {
        self.flush(&mut found);
        self.dec.sync();
        (self.half, self.sync_left, self.over, self.sync_neg) = (None, 0, false, None);
    }

    /// The next FIFO word as the modem gives it: the first byte off the air in its low half (bench, Nov 24, 2026:
    /// the idle codeword 7A 89 C1 97 came as 0x897A, 0x97C1), so a codeword is two words, each byte-swapped.
    pub fn word(&mut self, w: u16, mut found: impl FnMut(Page)) {
        if self.over {
            return;
        }
        if self.sync_left > 0 {
            // the sync codeword between two batches, either way up
            self.sync_left -= 1;
            if self.sync_left == 1 {
                self.sync_hi = w;
                return;
            }
            let cw = (self.sync_hi.swap_bytes() as u32) << 16 | w.swap_bytes() as u32;
            let (plain, inv) = ((cw ^ upocsag::SYNC).count_ones(), (!cw ^ upocsag::SYNC).count_ones());
            let ended = plain.min(inv) > SYNC_ERRS;
            if self.n > 0 {
                // a first batch that couldn't tell its polarity: this sync does
                if !ended {
                    self.sync_neg = Some(inv < plain);
                }
                self.flush(&mut found);
            }
            if ended {
                self.over = true; // the transmission ended: what follows is noise
                self.dec.end(|m| found(Page::from(m)));
            } else {
                self.sync_neg = Some(inv < plain); // DEC-4.4: the next batch is the way up its sync is
                self.dec.sync();
            }
            return;
        }
        let Some(hi) = self.half.take() else {
            self.half = Some(w);
            return;
        };
        self.batch[self.n as usize] = (hi.swap_bytes() as u32) << 16 | w.swap_bytes() as u32;
        self.n += 1;
        if self.n as usize == self.batch.len() {
            // DEC-4.4: a first batch with no idle codeword whose first codeword is lost waits for the next sync to
            // show its polarity (guessed from a message codeword, it was read upside down: false tone pages)
            if self.polarity().is_some() {
                self.flush(&mut found);
            }
            self.sync_left = 2;
        }
    }

    /// DEC-4.4: whether the batch is inverted: as its sync codeword showed; in a frame's first batch, by its idle
    /// codewords, else by its first codeword, which can't be a message's (nothing came before it to continue). None
    /// when that one can't be corrected. An inverted codeword is a codeword too, with address and message swapped: read
    /// upside down, a busy network's run of tone-only addresses came out as one "message" repeated ("05.2[05.2[",
    /// Dec 1, 2026), and its text pages were lost. The polarity never carries over from another frame.
    fn polarity(&self) -> Option<bool> {
        if self.sync_neg.is_some() {
            return self.sync_neg;
        }
        let words = &self.batch[..self.n as usize];
        let idle = |cw: u32| upocsag::bch::correct(cw).is_some_and(|(c, _)| c == upocsag::IDLE);
        let (plain, inv) = (words.iter().filter(|&&c| idle(c)).count(), words.iter().filter(|&&c| idle(!c)).count());
        if plain != inv {
            return Some(inv > plain);
        }
        // the first codeword, either way up: a message codeword (top bit set) is upside down
        upocsag::bch::correct(*words.first()?).map(|(c, _)| c >> 31 == 1)
    }

    /// The batch's codewords to the decoder, the right way up ([`Self::polarity`]; not known, as sent).
    fn flush(&mut self, found: &mut impl FnMut(Page)) {
        let neg = self.polarity().unwrap_or(false);
        for i in 0..self.n as usize {
            let cw = if neg { !self.batch[i] } else { self.batch[i] };
            // all zeros (or ones) is what a stalled modem's FIFO reads back, and it passes the check as address 0:
            // taken as idle, never as a page
            let cw = if cw == 0 || cw == u32::MAX { upocsag::IDLE } else { cw };
            self.dec.word(cw, |m| found(Page::from(m)));
        }
        self.n = 0;
    }

    /// The frame ran past the transmission's end: no sync codeword where the next batch's belongs.
    pub fn over(&self) -> bool {
        self.over
    }

    /// The transmission ended (no sync for a batch's time): the page in progress, if any.
    pub fn end(&mut self, mut found: impl FnMut(Page)) {
        self.flush(&mut found);
        self.half = None;
        self.dec.end(|m| found(Page::from(m)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// The words a modem would hand over for `codewords` (after the preamble), batch by batch at each sync; `inv`
    /// flips every bit, as a sender of the other polarity.
    fn run(codewords: &[u32], inv: bool, baud: u16) -> Vec<Page> {
        let mut rx = PagerRx::new(baud);
        let mut out = Vec::new();
        let mut first = true;
        // the modem: its sync at the first sync codeword, then the rest of the frame as words, syncs included,
        // and noise after the transmission
        let noise = [0x1234_5678u32, 0x9ABC_DEF0, 0x0F0F_0F0F, 0xDEAD_BEEF];
        for &cw in codewords.iter().chain(noise.iter().cycle().take(40)) {
            if cw == upocsag::SYNC && first {
                first = false;
                rx.sync(|p| out.push(p));
                continue;
            }
            let cw = if inv { !cw } else { cw };
            // as the FIFO hands them over: each word's first air byte low
            rx.word(((cw >> 16) as u16).swap_bytes(), |p| out.push(p));
            rx.word((cw as u16).swap_bytes(), |p| out.push(p));
        }
        rx.end(|p| out.push(p));
        out
    }

    fn page(address: u32, function: u8, content: upocsag::encode::Content) -> Vec<u32> {
        let mut w = Vec::new();
        upocsag::encode::encode(address, function, content, |x| w.push(x));
        w
    }

    /// DEC-23.2: the end of a transmission is two and a half batches without a sync at 512 baud; 1.2 s at the others.
    #[test]
    fn gap_follows_the_speed() {
        assert_eq!([gap_ms(1200), gap_ms(2400), gap_ms(512), gap_ms(0)], [1200, 1200, 2812, 1200]);
        assert!(gap_ms(512) > 2 * 544 * 1000 / 512, "two batches at 512");
    }

    /// DEC-23: a page over two batches comes out whole, at either speed, in either polarity.
    #[test]
    fn batches_to_pages_either_polarity() {
        let text = b"FERRITE PAGER TEST 1200";
        let w = page(1_234_567, 3, upocsag::encode::Content::Alpha(text));
        assert!(w.iter().filter(|&&x| x == upocsag::SYNC).count() >= 2, "the address in frame 7: two batches");
        for inv in [false, true] {
            for baud in BAUDS {
                let p = run(&w, inv, baud);
                assert_eq!(p.len(), 1, "inv {inv}");
                assert_eq!((p[0].capcode, p[0].function, p[0].baud), (1_234_567, 3, baud));
                assert_eq!(&p[0].text[..p[0].len as usize], text);
            }
        }
        let n = page(42, 0, upocsag::encode::Content::Numeric(b"5551234"));
        let p = run(&n, false, 1200);
        assert_eq!((p[0].capcode, p[0].numeric, &p[0].text[..p[0].len as usize]), (42, true, &b"5551234"[..]));
    }

    /// DEC-4.4: a busy network's transmission with no idle codeword: a run of tone-only addresses (capcodes that share
    /// a codeword in different frames), then a text page across the next batches. Either way up, after a frame of the
    /// other polarity, it comes out as tone pages and the text, never as a repeated "message".
    #[test]
    fn busy_batches_without_idles_either_polarity() {
        let addr = |cap: u32, f: u32| upocsag::bch::encode(((cap >> 3) & 0x3_FFFF) << 2 | f);
        let text = b"TEMPERATURE ALERT: FRIDGE 3 AT 20.3C";
        let mut msg = page(1_313_022, 2, upocsag::encode::Content::Alpha(text));
        msg.retain(|&c| c != upocsag::IDLE && c != upocsag::SYNC);
        // frame 0 onwards: tone-only addresses in frames 0-5 (two each), then the text page (frame 6: its capcode ends in 6) and its message
        let mut cws = Vec::from([upocsag::SYNC]);
        for f in 0..6u32 {
            cws.push(addr(2_012_512 + f, 3));
            cws.push(addr(2_012_512 + f, 3));
        }
        let mut n = 12;
        for &c in &msg {
            if n % 16 == 0 {
                cws.push(upocsag::SYNC);
            }
            cws.push(c);
            n += 1;
        }
        while n % 16 != 0 {
            cws.push(upocsag::IDLE);
            n += 1;
        }
        assert!(!cws[1..17].contains(&upocsag::IDLE), "the first batch has no idle codeword");
        for (before, inv) in [(true, false), (false, true), (false, false), (true, true)] {
            let mut rx = PagerRx::new(1200);
            let mut out = Vec::new();
            // a frame of the other polarity first (idles only)
            rx.sync(|p| out.push(p));
            for _ in 0..16 {
                let c = if before { !upocsag::IDLE } else { upocsag::IDLE };
                rx.word(((c >> 16) as u16).swap_bytes(), |p| out.push(p));
                rx.word((c as u16).swap_bytes(), |p| out.push(p));
            }
            rx.end(|p| out.push(p));
            out.clear();
            rx.sync(|p| out.push(p));
            for &cw in &cws[1..] {
                let cw = if inv { !cw } else { cw };
                rx.word(((cw >> 16) as u16).swap_bytes(), |p| out.push(p));
                rx.word((cw as u16).swap_bytes(), |p| out.push(p));
            }
            rx.end(|p| out.push(p));
            let texts: Vec<_> = out.iter().filter(|p| p.len > 0).collect();
            assert_eq!(texts.len(), 1, "inv {inv} after {before}: one text page, no repeated codeword");
            assert_eq!((texts[0].capcode, texts[0].function), (1_313_022, 2));
            assert_eq!(&texts[0].text[..texts[0].len as usize], text);
            assert!(out.iter().filter(|p| p.len == 0).all(|p| (2_012_512..2_012_518).contains(&p.capcode)), "inv {inv}: tone pages are the addresses");
        }
    }

    /// A stalled FIFO's zero words make no page.
    #[test]
    fn zero_words_make_no_page() {
        let mut rx = PagerRx::new(1200);
        let mut out = Vec::new();
        rx.sync(|p| out.push(p));
        for _ in 0..64 {
            rx.word(0, |p| out.push(p));
        }
        rx.end(|p| out.push(p));
        assert!(out.is_empty());
    }

    /// Two bit errors in a codeword are corrected; a batch cut short ends the page with what came.
    #[test]
    fn errors_corrected() {
        let mut w = page(1_234_567, 3, upocsag::encode::Content::Alpha(b"HELLO WORLD"));
        let i = w.iter().position(|&x| x >> 31 == 1).expect("a message codeword");
        w[i] ^= 0x0000_0101;
        let p = run(&w, false, 1200);
        assert_eq!(&p[0].text[..p[0].len as usize], b"HELLO WORLD");
    }
}
