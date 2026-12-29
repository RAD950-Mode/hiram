//! Hybrid mode (LINK-83): the AX.25 frames a link session sends and hears.
//!
//! KISS-8: packets go only through KISS, so an app that owns an APRS stack cannot see the radio. This is the
//! link's own frame path instead: the app sends frames with `FRAME` and hears them as `FRAME` events, and while it
//! does the radio's own engine stays silent (KISS-10's rule).
//!
//! The frames cross from the link session to the APRS task, and back, here: in the App both of them share. One
//! frame each way, held whole: 1200 Bd means a frame takes near a second on the air while a session drains its
//! events every poll, so a second slot would only ever hold a frame nobody was reading. One session owns the frames
//! (KISS-10: one engine), so the frame it sends is joined straight in the outgoing slot: no per-session copy.
//!
//! shortcut: one frame buffered each way, so a second heard frame before the session collects the first is dropped
//! and a `FRAME` while one waits is `busy`; a deeper ring if a session is ever seen falling behind. A frame heard
//! while the last is still going out cuts that one short: the session is sent the rest of one frame and then the
//! next from offset 0, so the app drops a half-joined frame when a part starts at 0. A queued frame can also be
//! dropped without an event (5 s of busy channel, Low Power Mode), as KISS's are: the app times out and resends.

use crate::aprs_live::uaprs::kiss::Decoder;
use crate::aprs_live::{FRAME_MAX, FRAME_MIN};

/// What a `FRAME` part did ([`Frames::part`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    /// Taken: how much of the frame the radio has now (the whole frame: queued).
    Have(u16),
    /// The frame before it still waits for the APRS task: the same part again later.
    Busy,
    /// No frame's length, past its total, or not where the last part left off.
    Bad,
}

/// The frames either way (LINK-83), and whether the app is doing APRS now.
pub struct Frames {
    /// The app subscribed: it sends, so the radio's own APRS engine is suspended (KISS-10).
    on: bool,
    /// Which session is that app, as `Session::by` has it ([`crate::remote::BY_CABLE`], [`crate::remote::BY_BT`]):
    /// one engine, as KISS-10 has it, so a second session's `SUBSCRIBE` is refused while it holds
    /// ([`Frames::claim`]).
    owner: Option<u8>,
    /// The frame the app is sending: its total and how much has come; `tx_len == tx_total` (not 0) is a whole
    /// frame waiting for the APRS task.
    tx_total: u16,
    tx_len: u16,
    /// The frame is joined in the KISS port's decoder's buffer: one engine at a time (KISS-10), so KISS's bytes and
    /// the app's parts never both count. Whichever comes ends what the other had there ([`Frames::kiss`]).
    kiss: Decoder,
    /// The frame heard last, which one it was (counting from the first: a session sends the ones after the last it
    /// sent; 0 none) and its length.
    rx_id: u32,
    rx_len: u16,
    rx: [u8; FRAME_MAX],
    /// How many have ever been heard.
    pushed: u32,
}

impl Default for Frames {
    fn default() -> Self {
        Frames::new()
    }
}

impl Frames {
    pub const fn new() -> Self {
        Frames { on: false, owner: None, tx_total: 0, tx_len: 0, kiss: Decoder::new(), rx_id: 0, rx_len: 0, rx: [0; FRAME_MAX], pushed: 0 }
    }

    /// The app is the APRS engine (LINK-83): the radio sends nothing of its own while it is.
    pub fn on(&self) -> bool {
        self.on
    }

    /// The session `by` sends the radio's frames, if no other one is (KISS-10: one engine at a time). The same
    /// session asking again (a keepalive's `SUBSCRIBE`) is fine.
    pub fn claim(&mut self, by: u8) -> bool {
        if self.owner.is_none() || self.owner == Some(by) {
            self.owner = Some(by);
            true
        } else {
            false
        }
    }

    /// The session `by` is the one that claimed the frames.
    pub fn owns(&self, by: u8) -> bool {
        self.owner == Some(by)
    }

    /// The session `by` dropped the frames from its subscription: the other one may have them now, and what it
    /// left half sent or waiting goes with it.
    pub fn release(&mut self, by: u8) {
        if self.owner == Some(by) {
            self.owner = None;
            self.drop_tx();
        }
    }

    /// Whether a session holds the frames now (the ports' poll, each turn). Turning it off drops what the app left
    /// behind, as KISS-13 has a client's frames dropped when KISS goes off; nothing heard outlives the subscription
    /// either. `pushed` goes on counting, so an id is never handed out twice.
    pub fn set_on(&mut self, on: bool) {
        if self.on && !on {
            self.drop_tx();
            self.rx_id = 0;
            self.owner = None; // nobody is the engine now (a session that went quiet included)
        }
        self.on = on;
    }

    /// The frame waiting to go, and one half sent, dropped: Low Power Mode sends nothing, as it drops KISS's
    /// (PWR-24, KISS-13).
    pub fn drop_tx(&mut self) {
        (self.tx_total, self.tx_len) = (0, 0);
    }

    /// KISS-6: the KISS port's decoder, for a byte that came. The app's frame waiting or half joined in its buffer is
    /// dropped first: KISS is the engine now, and a frame it wrote over must never go out.
    pub fn kiss(&mut self) -> &mut Decoder {
        self.drop_tx();
        &mut self.kiss
    }

    /// One part of a frame the app sends (`FRAME`): total, offset, bytes. Parts come in order; a part again (an
    /// answer lost) is copied again. The last one makes the frame whole, for [`Frames::to_send`].
    pub fn part(&mut self, total: u16, off: u16, data: &[u8]) -> Part {
        let end = off as usize + data.len();
        if !(FRAME_MIN..=FRAME_MAX).contains(&(total as usize)) || end > total as usize {
            return Part::Bad;
        }
        if self.tx_len != 0 && self.tx_len == self.tx_total {
            return Part::Busy;
        }
        if off == 0 {
            self.tx_total = total;
        } else if self.tx_total != total || off > self.tx_len {
            return Part::Bad;
        }
        self.kiss.buf_mut()[off as usize..end].copy_from_slice(data);
        self.tx_len = end as u16;
        Part::Have(self.tx_len)
    }

    /// The whole frame waiting for the APRS task, if any: it calls [`Frames::sent`] once it has it queued.
    pub fn to_send(&self) -> Option<&[u8]> {
        (self.tx_len != 0 && self.tx_len == self.tx_total).then(|| &self.kiss.buf()[..self.tx_len as usize])
    }

    /// The APRS task took the frame: the next may come.
    pub fn sent(&mut self) {
        self.drop_tx();
    }

    /// A frame the radio heard, for the session subscribed (KISS-4's rule: the app hears what the radio hears).
    /// False, and dropped, for one longer than a frame.
    pub fn push_rx(&mut self, frame: &[u8]) -> bool {
        if frame.len() > FRAME_MAX {
            return false;
        }
        self.pushed = self.pushed.wrapping_add(1).max(1);
        self.rx_id = self.pushed;
        self.rx_len = frame.len() as u16;
        self.rx[..frame.len()].copy_from_slice(frame);
        true
    }

    /// The frame `id`, while the slot still holds it.
    pub fn heard(&self, id: u32) -> Option<&[u8]> {
        (id != 0 && self.rx_id == id).then(|| &self.rx[..self.rx_len as usize])
    }

    /// The id of the frame held, or 0 if none: where a session that fell behind picks up.
    pub fn latest(&self) -> u32 {
        self.rx_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KISS-10, LINK-83: KISS and Hybrid mode share the buffer, switched in the middle of a frame either way: neither
    /// ever hands over a frame with the other's bytes in it, and each takes its next whole frame.
    #[test]
    fn kiss_and_the_app_never_mix_frames() {
        let mut wire = std::vec::Vec::new();
        crate::aprs_live::uaprs::kiss::encode(0, &[0x55; 40], |b| wire.push(b));
        let kiss = |f: &mut Frames, bytes: &[u8]| -> std::vec::Vec<std::vec::Vec<u8>> { bytes.iter().filter_map(|&b| f.kiss().push(b).map(|r| r.data.to_vec())).collect() };
        for cut in 0..wire.len() {
            // KISS's frame cut short by one of the app's
            let mut f = Frames::new();
            kiss(&mut f, &wire[..cut]);
            assert_eq!((f.part(20, 0, &[7; 10]), f.part(20, 10, &[7; 10])), (Part::Have(10), Part::Have(20)));
            assert_eq!(f.to_send(), Some(&[7u8; 20][..]), "cut at {cut}");
            f.sent();
            // the rest of KISS's: not a frame, and the next one whole
            assert!(kiss(&mut f, &wire[cut..wire.len() - 1]).is_empty(), "cut at {cut}");
            assert_eq!(kiss(&mut f, &wire).last().map(|d| &d[..]), Some(&[0x55u8; 40][..]));
        }
        // the app's frame, half joined or waiting whole, then a KISS byte: never sent, and its next part is refused
        for n in [10u8, 20] {
            let mut f = Frames::new();
            f.part(20, 0, &[7; 20][..n as usize]);
            assert!(kiss(&mut f, &wire[..1]).is_empty());
            assert_eq!(f.to_send(), None);
            assert_eq!(f.part(20, n as u16, &[7; 20][n as usize..]), Part::Bad);
            assert_eq!(f.part(20, 0, &[8; 20]), Part::Have(20), "from its start again");
            assert_eq!(f.to_send(), Some(&[8u8; 20][..]));
        }
    }

    /// LINK-83: a frame joined from parts, `busy` while it waits, the next once the APRS task took it; a part out
    /// of order or of another total is refused.
    #[test]
    fn parts_join_in_place() {
        let mut f = Frames::new();
        let a: std::vec::Vec<u8> = (0..300).map(|i| i as u8).collect();
        assert_eq!(f.part(300, 0, &a[..200]), Part::Have(200));
        assert_eq!(f.part(300, 0, &a[..200]), Part::Have(200), "a part again is copied again");
        assert_eq!(f.part(301, 200, &a[200..]), Part::Bad, "another total");
        assert_eq!(f.part(300, 201, &a[201..]), Part::Bad, "a gap");
        assert!(f.to_send().is_none(), "not whole yet");
        assert_eq!(f.part(300, 200, &a[200..]), Part::Have(300));
        assert_eq!(f.to_send(), Some(&a[..]));
        assert_eq!(f.part(20, 0, &[1; 20]), Part::Busy, "one waits");
        f.sent();
        assert_eq!(f.part(20, 0, &[1; 20]), Part::Have(20));
        assert_eq!(f.part(14, 0, &[1; 14]), Part::Bad, "shorter than two addresses and a control");
        assert_eq!(f.part(329, 0, &[1; 20]), Part::Bad, "longer than KISS takes");
    }

    /// LINK-83, KISS-10: one owner; letting go, or the frames ending, drops what it left waiting.
    #[test]
    fn one_owner_and_its_frame() {
        let mut f = Frames::new();
        f.set_on(true);
        assert!(f.claim(1) && f.claim(1) && !f.claim(2));
        assert_eq!(f.part(20, 0, &[1; 20]), Part::Have(20));
        f.release(2);
        assert!(f.to_send().is_some(), "not the owner's to let go");
        f.release(1);
        assert!(f.to_send().is_none() && f.claim(2));
        assert_eq!(f.part(20, 0, &[1; 20]), Part::Have(20));
        assert!(f.push_rx(&[2; 20]));
        f.set_on(false);
        assert!(f.to_send().is_none() && f.latest() == 0 && !f.owns(2));
    }
}
