//! The programming cable (UART4): when it may send.
//!
//! - **Keyed (TX-43, TX audit F9):** nothing is sent, so a bias resistor from pin 11 never carries data into the
//!   transmitted audio. The link task asks before every byte; the Radio task marks the radio keyed just before the
//!   key-up plan runs, so a byte in flight is the most that can overlap.
//! - **Speaker mic (SND-14, decision 578, ferrite#640):** as stock. Radtel's speaker mics take their mic bias from
//!   pin 11 (PC10, UART4 TX); stock holds PC10 as a GPIO output high and puts it on the UART only for a programming
//!   session. With a speaker mic in, PC10 is held high and nothing is sent ([`Bias`]); the UART still receives, and
//!   a link session on the cable (Console's `HELLO`, which a speaker mic never sends) puts the pin back on the UART
//!   while it lasts, so a programming cable the radio takes for a speaker mic still answers (ferrite#421, the
//!   reason decision 535 had dropped decision 146's hold).

/// A speaker mic in the side connector (SND-12): the input task's debounced state (`acc`, [`ferrite_core::acc`]'s
/// packed byte), or PC15 reading low (`pc15_low`) while that is still being decided (the boot check, a change), so
/// the cable goes quiet at the first sign of one.
pub fn spkmic(acc: u8, pc15_low: bool) -> bool {
    use ferrite_core::acc::{CHANGING, ON};
    acc & ON != 0 || acc & CHANGING != 0 && pc15_low
}

/// SND-14: the cable's transmit pin (PC10) held high as a GPIO, the cable sending nothing: a speaker mic in
/// ([`spkmic`]) and no link session on the cable (`session`: a valid link frame within the session's time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bias {
    quiet: bool,
}

impl Bias {
    /// The state for this turn; `Some(quiet)` when it changes (the link task then moves the pin: held high, what
    /// waits dropped; or back on the UART).
    pub fn step(&mut self, spkmic: bool, session: bool) -> Option<bool> {
        let quiet = spkmic && !session;
        (quiet != self.quiet).then(|| {
            self.quiet = quiet;
            quiet
        })
    }

    /// The pin is held: nothing may be sent, and what is put for the cable is dropped.
    pub fn quiet(&self) -> bool {
        self.quiet
    }
}

/// Whether the cable may send a byte now. `dry`: the PA drive held at 0 (the `tx-dry` build, or Dry TX on: TX-48),
/// where the bench reads the chips over the cable while keyed (`research/tx-vs-stock.md` section 6), so keying holds
/// nothing. `quiet`: SND-14's hold ([`Bias::quiet`]), in every build, Dry TX or not.
pub fn may_send(keyed: bool, dry: bool, quiet: bool) -> bool {
    !quiet && (dry || !keyed)
}

/// Software flow control for a terminal program sending a file (the terminal's `load`, TERM-13), on the cable and
/// Bluetooth alike. Each port holds 576 bytes (the UART's 512-byte ring and the UI's 64), and a USB serial adapter
/// may send a few hundred more after an XOFF (issue #236: the host's driver has them queued already), so XOFF goes
/// out early, once [`Flow::XOFF_AT`] bytes wait (512 left to arrive in), and again after every
/// [`Flow::XOFF_AGAIN`] bytes that still come while above it (an XOFF lost, or a host that didn't stop); XON once
/// only [`Flow::XON_AT`] wait. Never while the link holds the port (LINK-23: a binary frame can't carry them), and
/// never once a 0x00 has come (TERM-2: a link is taking the port, and an XOFF would arrive in front of its first
/// answer, Console issue #93); a terminal sending text sends no 0x00.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flow {
    held: bool,
    sync: bool,
    /// Bytes received since the last XOFF.
    since: u16,
}

impl Flow {
    pub const XOFF_AT: u16 = 64;
    pub const XOFF_AGAIN: u16 = 64;
    pub const XON_AT: u16 = 32;
    pub const XOFF: u8 = 0x13;
    pub const XON: u8 = 0x11;

    /// A byte received while the terminal holds the port.
    pub fn got(&mut self, b: u8) {
        if b == 0 {
            self.sync = true;
        }
        self.since = self.since.saturating_add(1);
    }

    /// The link holds the port: no flow control (what was held is let go without an XON: the link's sender
    /// doesn't use it).
    pub fn link(&mut self) {
        *self = Self::default();
    }

    /// The byte to send now, if any, with `waiting` bytes received and not yet taken.
    pub fn step(&mut self, waiting: u16) -> Option<u8> {
        if waiting == 0 {
            self.sync = false;
        }
        if !self.sync && waiting >= Self::XOFF_AT && (!self.held || self.since >= Self::XOFF_AGAIN) {
            (self.held, self.since) = (true, 0);
            Some(Self::XOFF)
        } else if self.held && waiting <= Self::XON_AT {
            self.held = false;
            Some(Self::XON)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_core::acc::{CHANGING, ON};

    /// SND-14 (decision 578, ferrite#640): a speaker mic detected holds the pin high and the cable sends nothing,
    /// keyed or not, Dry TX or not; PC15 low while the detect is still deciding counts.
    #[test]
    fn speaker_mic_holds_the_cable() {
        assert!(spkmic(ON, false) && spkmic(CHANGING, true) && !spkmic(CHANGING, false) && !spkmic(0, true));
        let mut b = Bias::default();
        assert_eq!(b.step(false, false), None, "no speaker mic: the UART's");
        assert!(may_send(false, false, b.quiet()));
        assert_eq!(b.step(spkmic(ON, false), false), Some(true), "plugged in: held");
        assert_eq!(b.step(true, false), None);
        for (keyed, dry) in [(false, false), (true, false), (false, true), (true, true)] {
            assert!(!may_send(keyed, dry, b.quiet()), "nothing sent: keyed {keyed}, dry {dry}");
        }
        assert_eq!(b.step(false, false), Some(false), "unplugged: back on the UART");
        assert!(may_send(false, false, b.quiet()));
    }

    /// SND-14.2, ferrite#421: a programming cable the radio takes for a speaker mic. Console's `HELLO` (a link
    /// session) puts the pin back on the UART so the radio answers; held again once the session ends, and an unplug
    /// mid-session leaves it on the UART.
    #[test]
    fn a_link_session_takes_the_pin_back() {
        let mut b = Bias::default();
        assert_eq!(b.step(true, false), Some(true));
        assert_eq!(b.step(true, true), Some(false), "HELLO: the UART's");
        assert!(may_send(false, false, b.quiet()), "the answer goes");
        assert!(!may_send(true, false, b.quiet()), "TX-43 still holds it while keyed");
        assert_eq!(b.step(true, true), None);
        assert_eq!(b.step(true, false), Some(true), "the session over: held again");
        assert_eq!(b.step(true, true), Some(false));
        assert_eq!(b.step(false, true), None, "unplugged in a session: stays on the UART");
        assert_eq!(b.step(false, false), None);
    }

    /// TERM-13, TERM-13.1: a file sent too fast is paused with XOFF (64 bytes waiting) and let go with XON (32).
    #[test]
    fn xoff_then_xon() {
        let mut f = Flow::default();
        assert_eq!(f.step(63), None);
        assert_eq!(f.step(64), Some(Flow::XOFF));
        assert_eq!(f.step(300), None, "once while nothing more comes");
        assert_eq!(f.step(33), None);
        assert_eq!(f.step(32), Some(Flow::XON));
        assert_eq!(f.step(0), None);
    }

    /// TERM-13.1, LINK-23 (Console issue #93): once a 0x00 has come (a link taking the port), no XOFF goes ahead of its answers; the
    /// link then holds the port and nothing is sent at all.
    #[test]
    fn no_xoff_after_a_sync() {
        let mut f = Flow::default();
        f.got(0);
        for b in [1u8; 200] {
            f.got(b);
        }
        assert_eq!(f.step(201), None);
        f.link();
        assert_eq!(f.step(0), None);
        // back with the terminal, a text sender is paused again
        assert_eq!(f.step(64), Some(Flow::XOFF));
    }

    /// KISS-6.2 (decision 517): KISS bytes are binary too. A client's settings (TXDELAY, persistence, slot time:
    /// no 0x00 in them) waiting while the UI task is busy got an XOFF, a 0x13 in the client's KISS stream, maybe
    /// in the middle of a frame going to it. Taken as binary (`ports::Ports::binary`), the link task sends neither.
    #[test]
    fn no_xoff_into_kiss() {
        let settings = [0xC0u8, 0x01, 30, 0xC0, 0xC0, 0x02, 63, 0xC0, 0xC0, 0x03, 10, 0xC0];
        let mut f = Flow::default();
        for &b in settings.iter().cycle().take(64) {
            f.got(b);
        }
        assert_eq!(f.step(64), Some(Flow::XOFF), "taken as a terminal: the XOFF the KISS client got");
        // binary, the link task calls `link` and never `step`: what was held is let go without an XON
        f.link();
        assert_eq!(f.step(0), None, "no XON into it either");
    }

    /// TERM-13.1 (issue #236): bytes that keep coming after an XOFF get another one every 64; none after a 0x00.
    #[test]
    fn xoff_again_while_bytes_still_come() {
        let mut f = Flow::default();
        assert_eq!(f.step(64), Some(Flow::XOFF));
        for _ in 0..63 {
            f.got(b'a');
        }
        assert_eq!(f.step(127), None);
        f.got(b'a');
        assert_eq!(f.step(128), Some(Flow::XOFF), "again");
        for _ in 0..64 {
            f.got(b'a');
        }
        assert_eq!(f.step(40), None, "below the mark: no XOFF, not yet XON");
        assert_eq!(f.step(32), Some(Flow::XON));
        // LINK-23: a link taking the port gets no XOFF, the first or a repeat
        f.got(0);
        for _ in 0..200 {
            f.got(1);
        }
        assert_eq!(f.step(201), None);
    }

    /// A host sending at full speed into a port of 576 bytes (the UART's ring and the UI's) that stops `late`
    /// bytes after each XOFF and starts again `late` bytes after an XON, while the terminal takes one 46-byte
    /// line and then waits `stall` byte times for the store. Returns the bytes lost and the XOFFs sent.
    fn feed(total: usize, late: usize, stall: usize, honours: bool) -> (usize, usize) {
        const ROOM: usize = 576;
        const LINE: usize = 46;
        let mut f = Flow::default();
        let (mut sent, mut waiting, mut lost, mut xoffs) = (0, 0usize, 0, 0);
        // the host: paused or not, and the byte count at which what the radio last said takes effect
        let (mut paused, mut change): (bool, Option<(usize, bool)>) = (false, None);
        let (mut line, mut wait) = (0usize, 0usize);
        let mut t = 0usize;
        while sent < total || waiting > 0 {
            t += 1;
            assert!(t < 10_000_000, "stuck: sent {sent}, waiting {waiting}, paused {paused}");
            // one byte time on the wire
            if let Some((at, p)) = change {
                if t >= at {
                    (paused, change) = (p, None);
                }
            }
            if sent < total && !paused {
                sent += 1;
                f.got(b'a');
                if waiting < ROOM {
                    waiting += 1;
                } else {
                    lost += 1;
                }
            }
            // the terminal: a line's bytes as fast as they come, then a wait for the store
            if wait > 0 {
                wait -= 1;
            } else if waiting > 0 {
                waiting -= 1;
                line += 1;
                if line == LINE {
                    (line, wait) = (0, stall);
                }
            }
            match f.step(waiting as u16) {
                Some(Flow::XOFF) => {
                    xoffs += 1;
                    // the first XOFF on its way stops the host; a repeat doesn't put that off
                    if honours && !matches!(change, Some((_, true))) {
                        change = Some((t + late, true));
                    }
                }
                Some(Flow::XON) => change = Some((t + late, false)),
                _ => {}
            }
        }
        (lost, xoffs)
    }

    /// TERM-13.1 (issue #236): a load at 115200 with the store taking 50 ms a line (575 byte times) loses nothing
    /// though the host stops up to 500 bytes after an XOFF; 160 bytes waiting (before) left room for 416.
    #[test]
    fn a_late_host_loses_nothing() {
        for late in [0, 100, 300, 500] {
            let (lost, xoffs) = feed(5_300, late, 575, true);
            assert_eq!(lost, 0, "{late} bytes late");
            assert!(xoffs > 1, "{late}: {xoffs}");
        }
        let (lost, _) = feed(5_300, 600, 575, true);
        assert!(lost > 0, "a host later than the room is beyond any threshold");
        // a host that never stops: XOFF keeps coming, every 64 bytes
        let (lost, xoffs) = feed(5_300, 0, 575, false);
        assert!(lost > 0 && xoffs > 50, "{lost} {xoffs}");
    }
}
