//! The RM-08's hand microphone: its keys arrive as 4-byte frames on one half-duplex wire (UART4, jack pin 6,
//! 9600 baud), and the radio answers each good frame with 3 bytes (its state, for the mic's light). Pure logic: the
//! firmware's mic task feeds received bytes to [`Parser`] and sends [`reply`]. Source: stock V0.14's parser
//! (0x080263xx) and key tables (0x0802FB45, 0x0802FAEB), `~/Code/rm08/analysis/keypad.md`.
//!
//! Not yet checked on a radio (one wire capture settles them): the event types the mic sends, and wire code 0x00 (maybe the mic
//! knob's push). The knob's up and down codes are right (Dec 27, 2026: five clicks clockwise, five steps up).
//!
//! Frame, mic to radio: `A5 type code sum`, sum = (A5 + type + code) & 0xFF. Reply: `A5 status (A5 + status)`.

use crate::keys::Key;

pub const START: u8 = 0xA5;

/// What the mic says about a key ([`Event`]). The mic times its own long presses and repeats, but Ferrite times them
/// itself from down and up (KEY-3, KEY-4, as for every key), so only these and the knob's steps are used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Down(Key),
    Up(Key),
    /// The mic's knob: +1 or -1 a click.
    Knob(i8),
}

/// Stock's event types.
const T_DOWN: u8 = 0x10;
const T_REPEAT: u8 = 0x20;
const T_KNOB: u8 = 0x30;
const T_LONG: u8 = 0x40;
const T_UP: u8 = 0x80;

/// The mic's keys by wire code (stock's table at 0x0802FB45, names from the manual): `None` for a code with no key.
pub fn key(code: u8) -> Option<Key> {
    Some(match code {
        0x01 => Key::Menu,
        0x02 => Key::Slot, // A/B
        0x03 => Key::Exit,
        0x04 => Key::Up,
        0x05 => Key::VfoMem,
        0x06 => Key::Aprs,
        0x07 => Key::Down,
        0x08 => Key::Side(1), // P1: monitor
        0x09 => Key::Side(2), // P2: reverse
        0x0A..=0x12 => Key::Digit(code - 0x09),
        0x13 => Key::Star,
        0x14 => Key::Digit(0),
        0x15 => Key::Hash,
        _ => return None, // 0x00 is unknown (maybe the knob's push); 0x16-0x19 are the knob
    })
}

/// The key code a mic key goes to the UI as: the RT-950's code for the same key (`crate::keys::MAP`), APRS the RM-08's
/// own (`crate::keys::RM08_CODES`), or None for a wire code with no key. A `const fn` with the codes written out, so the
/// firmware builds its table at compile time (a named static: interrupt context reads it); `codes_map_back` checks it
/// against [`key`] and the key maps.
#[inline]
pub const fn code(wire: u8) -> Option<u8> {
    Some(match wire {
        0x01 => 6,  // MENU
        0x02 => 3,  // A/B: the RT-950's A/B/C
        0x03 => 9,  // EXIT: BACK
        0x04 => 7,  // UP
        0x05 => 2,  // V/M
        0x06 => 32, // APRS (the RM-08's)
        0x07 => 8,  // DOWN
        0x08 => 0,  // P1: SIDE1
        0x09 => 1,  // P2: SIDE2
        0x0A => 10, // 1
        0x0B => 11, // 2
        0x0C => 12, // 3
        0x0D => 14, // 4
        0x0E => 15, // 5
        0x0F => 16, // 6
        0x10 => 18, // 7
        0x11 => 19, // 8
        0x12 => 20, // 9
        0x13 => 13, // *
        0x14 => 17, // 0
        0x15 => 21, // #
        _ => return None,
    })
}

/// A whole frame's event, or None (a bad sum, an unknown code, a type Ferrite times itself).
pub fn decode(frame: [u8; 4]) -> Option<Event> {
    let [s, t, c, sum] = frame;
    if s != START || s.wrapping_add(t).wrapping_add(c) != sum {
        return None;
    }
    match (t, c) {
        // the knob: one click (0x16 / 0x17) or a fast step (0x18 / 0x19), up then down (stock's order, checked on a radio)
        (T_KNOB, 0x16 | 0x18) => Some(Event::Knob(1)),
        (T_KNOB, 0x17 | 0x19) => Some(Event::Knob(-1)),
        (T_DOWN, c) => key(c).map(Event::Down),
        (T_UP, c) => key(c).map(Event::Up),
        (T_REPEAT | T_LONG, _) => None,
        _ => None,
    }
}

/// The radio's state for the mic's light (stock's status byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Idle = 0,
    Transmitting = 1,
    Refused = 2,
    Receiving = 3,
}

/// The reply to a good frame: the radio never speaks first.
pub fn reply(s: Status) -> [u8; 3] {
    [START, s as u8, START.wrapping_add(s as u8)]
}

/// The mic's line as [`Answer`] drives it (the RM-08's UART4). Nothing in it may wait.
pub trait Line {
    /// The receiver off, the line driven.
    fn start(&mut self);
    /// The UART takes another byte now.
    fn room(&mut self) -> bool;
    fn put(&mut self, b: u8);
    /// The last byte's stop bit has gone.
    fn done(&mut self) -> bool;
    /// The line let go, the receiver on.
    fn end(&mut self);
}

/// Turns an answer may take (one goes in three): past it the line is let go, whatever the UART says.
const ANSWER_TURNS: u8 = 10;

/// A [`reply`] on its way out, a turn of the input task (2 ms) at a time. Each turn hands over what the UART has room
/// for and comes back at once: sent with a wait for each byte, it held every interrupt at the input task's level or
/// below for up to 4.5 ms, several times a second (the mic checks in by itself), and the USB sound card's packets with
/// them (Dec 27, 2026: 20 a second went out twice).
#[derive(Default)]
pub struct Answer {
    frame: [u8; 3],
    sent: u8,
    /// Turns so far; 0 when nothing is going out.
    turns: u8,
}

impl Answer {
    pub const fn new() -> Self {
        Answer { frame: [0; 3], sent: 0, turns: 0 }
    }

    /// One is going out: the line is the radio's.
    pub fn on(&self) -> bool {
        self.turns != 0
    }

    pub fn begin(&mut self, frame: [u8; 3], line: &mut impl Line) {
        *self = Answer { frame, sent: 0, turns: 0 };
        line.start();
        self.turn_on(line);
    }

    pub fn turn(&mut self, line: &mut impl Line) {
        if self.on() {
            self.turn_on(line);
        }
    }

    fn turn_on(&mut self, line: &mut impl Line) {
        self.turns += 1;
        while let Some(&b) = self.frame.get(self.sent as usize) {
            if !line.room() {
                break;
            }
            line.put(b);
            self.sent += 1;
        }
        if self.sent as usize == self.frame.len() && line.done() || self.turns >= ANSWER_TURNS {
            line.end();
            self.turns = 0;
        }
    }
}

/// Bytes in, frames out: finds A5, takes four bytes, and starts again at the next A5 after a bad one (a lost byte
/// or a second start byte in the middle). The caller answers each `Some` with [`reply`] when the sum was right.
#[derive(Default)]
pub struct Parser {
    buf: [u8; 4],
    n: usize,
}

impl Parser {
    pub const fn new() -> Self {
        Parser { buf: [0; 4], n: 0 }
    }

    /// One byte: a whole frame whose sum is right, as (its event if Ferrite uses it, the frame was good).
    pub fn push(&mut self, b: u8) -> Option<(Option<Event>, [u8; 4])> {
        if self.n == 0 && b != START {
            return None;
        }
        self.buf[self.n] = b;
        self.n += 1;
        if self.n < 4 {
            return None;
        }
        self.n = 0;
        let f = self.buf;
        if f[0].wrapping_add(f[1]).wrapping_add(f[2]) == f[3] {
            return Some((decode(f), f));
        }
        // a bad sum: look for a start byte inside the frame and go on from there
        if let Some(i) = f[1..].iter().position(|&x| x == START) {
            let rest = &f[1 + i..];
            self.buf[..rest.len()].copy_from_slice(rest);
            self.n = rest.len();
        }
        None
    }
}

/// A second down frame for the key already down, within this long of its last frame, is the same press sent twice.
pub const SAME_PRESS_MS: u32 = 100;

/// What a key's down frame is, with the key still held (as far as its frames said) and when its last frame came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Down {
    /// A press, no key held.
    Press,
    /// A press, and this key's up frame never came: let it go first.
    After(u8),
    /// The same press again: nothing new.
    Same,
}

/// KEY-25.2: on quick taps the mic often sends no up frame between two downs of a key (8 of 92 presses, measured
/// Dec 24, 2026; the downs 200 ms and more apart), so a down for a held key is a new press, unless it comes at once.
pub fn down(held: Option<(u8, u32)>, code: u8, ms: u32) -> Down {
    match held {
        None => Down::Press,
        Some((h, at)) if h == code && ms.wrapping_sub(at) < SAME_PRESS_MS => Down::Same,
        Some((h, _)) => Down::After(h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A UART at 9600: a byte in the data register behind the one going out, 1042 us each. Its clock moves only between
    /// turns: a sender that waited would never get on.
    #[derive(Default)]
    struct Uart {
        us: u32,
        /// When the byte going out ends, and the one behind it.
        shift: Option<(u8, u32)>,
        next: Option<u8>,
        out: std::vec::Vec<(u8, u32)>,
        driven: bool,
        stuck: bool,
    }
    const BYTE_US: u32 = 1042;
    impl Uart {
        fn run(&mut self, us: u32) {
            self.us += us;
            while let Some((b, end)) = self.shift.filter(|&(_, e)| e <= self.us && !self.stuck) {
                assert!(self.driven, "let go with a byte going out");
                self.out.push((b, end));
                self.shift = self.next.take().map(|n| (n, end + BYTE_US));
            }
        }
    }
    impl Line for Uart {
        fn start(&mut self) {
            assert!(!self.driven);
            self.driven = true;
        }
        fn room(&mut self) -> bool {
            self.next.is_none()
        }
        fn put(&mut self, b: u8) {
            assert!(self.driven && self.next.is_none());
            if self.shift.is_none() {
                self.shift = Some((b, self.us + BYTE_US));
            } else {
                self.next = Some(b);
            }
        }
        fn done(&mut self) -> bool {
            self.shift.is_none() && self.next.is_none()
        }
        fn end(&mut self) {
            assert!(self.driven);
            self.driven = false;
        }
    }

    /// LINK-78: the answer to the mic goes out over a few of the input task's turns with no wait in any of them, its
    /// three bytes back to back, and the line is the mic's again soon after the last; a UART that never finishes gets
    /// it back too.
    #[test]
    fn an_answer_never_waits() {
        let (mut u, mut a) = (Uart::default(), Answer::new());
        a.turn(&mut u);
        assert!(!a.on() && !u.driven, "nothing to send, nothing driven");
        for round in 0..3 {
            let t0 = u.us;
            a.begin(reply(Status::Receiving), &mut u);
            let mut turns = 1;
            while a.on() {
                u.run(2000);
                a.turn(&mut u);
                turns += 1;
            }
            assert_eq!(turns, 3, "round {round}");
            assert!(!u.driven);
            let got: std::vec::Vec<_> = core::mem::take(&mut u.out);
            assert_eq!(got, [(0xA5, t0 + BYTE_US), (3, t0 + 2 * BYTE_US), (0xA8, t0 + 3 * BYTE_US)]);
        }
        u.stuck = true;
        a.begin(reply(Status::Idle), &mut u);
        for _ in 1..ANSWER_TURNS {
            assert!(a.on() && u.driven);
            u.run(2000);
            a.turn(&mut u);
        }
        assert!(!a.on() && !u.driven, "20 ms at most");
    }

    fn frame(t: u8, c: u8) -> [u8; 4] {
        [START, t, c, START.wrapping_add(t).wrapping_add(c)]
    }

    /// KEY-25.2: quick taps of one key whose up frames never come are each a press (the times are a bench log's);
    /// the same frame twice at once is one press; another key lets the held one go.
    #[test]
    fn quick_taps_without_ups_all_count() {
        let (mut held, mut presses) = (None, 0);
        for ms in [0, 236, 510, 780] {
            match down(held, 15, ms) {
                Down::Press => assert_eq!(ms, 0),
                d => assert_eq!(d, Down::After(15)),
            }
            (held, presses) = (Some((15, ms)), presses + 1);
        }
        assert_eq!(presses, 4);
        assert_eq!(down(held, 15, 790), Down::Same);
        assert_eq!(down(held, 16, 790), Down::After(15));
        assert_eq!(down(Some((15, u32::MAX - 100)), 15, 120), Down::After(15), "over the clock's wrap");
    }

    /// Stock's wire table, code by code (keypad.md).
    #[test]
    fn wire_codes() {
        let want = [
            (0x01, Key::Menu),
            (0x02, Key::Slot),
            (0x03, Key::Exit),
            (0x04, Key::Up),
            (0x05, Key::VfoMem),
            (0x06, Key::Aprs),
            (0x07, Key::Down),
            (0x08, Key::Side(1)),
            (0x09, Key::Side(2)),
            (0x0A, Key::Digit(1)),
            (0x0B, Key::Digit(2)),
            (0x0C, Key::Digit(3)),
            (0x0D, Key::Digit(4)),
            (0x0E, Key::Digit(5)),
            (0x0F, Key::Digit(6)),
            (0x10, Key::Digit(7)),
            (0x11, Key::Digit(8)),
            (0x12, Key::Digit(9)),
            (0x13, Key::Star),
            (0x14, Key::Digit(0)),
            (0x15, Key::Hash),
        ];
        for (c, k) in want {
            assert_eq!(key(c), Some(k), "code {c:#04x}");
        }
        assert_eq!(key(0x00), None, "0x00 is unknown");
        for c in 0x16..=0xFF {
            assert_eq!(key(c), None, "code {c:#04x}");
        }
    }

    /// Every mic key reaches the UI as itself: its code maps back to the same key (APRS's code is the RM-08's), and
    /// `crate::keys::code` agrees.
    #[test]
    fn codes_map_back() {
        for w in 0..=0xFF {
            match key(w) {
                Some(Key::Aprs) => {
                    assert_eq!(code(w), Some(32));
                    assert_eq!(crate::keys::rm08_key(32), Some(Key::Aprs));
                }
                Some(k) => {
                    assert_eq!(code(w).and_then(crate::keys::key), Some(k), "wire {w:#04x}");
                    assert_eq!(code(w), crate::keys::code(k), "wire {w:#04x}");
                }
                None => assert_eq!(code(w), None),
            }
        }
    }

    #[test]
    fn frames_decode() {
        assert_eq!(decode(frame(0x10, 0x0E)), Some(Event::Down(Key::Digit(5))));
        assert_eq!(decode(frame(0x80, 0x0E)), Some(Event::Up(Key::Digit(5))));
        assert_eq!(decode(frame(0x30, 0x16)), Some(Event::Knob(1)));
        assert_eq!(decode(frame(0x30, 0x19)), Some(Event::Knob(-1)));
        assert_eq!(decode(frame(0x40, 0x0E)), None, "Ferrite times long presses itself");
        assert_eq!(decode(frame(0x20, 0x04)), None, "and repeats");
        let mut bad = frame(0x10, 0x0E);
        bad[3] ^= 1;
        assert_eq!(decode(bad), None, "a bad sum");
    }

    #[test]
    fn replies() {
        assert_eq!(reply(Status::Idle), [0xA5, 0, 0xA5]);
        assert_eq!(reply(Status::Transmitting), [0xA5, 1, 0xA6]);
        assert_eq!(reply(Status::Receiving), [0xA5, 3, 0xA8]);
    }

    #[test]
    fn parser_finds_frames_in_a_stream() {
        let mut p = Parser::new();
        let mut got = std::vec::Vec::new();
        // noise, a good frame, a frame with a bad sum that hides the next start byte, a good frame
        let mut bytes = std::vec![0x00, 0x13, 0xFF];
        bytes.extend(frame(0x10, 0x02));
        bytes.extend([START, 0x10, START]);
        bytes.extend(&frame(0x80, 0x02)[1..]);
        bytes.extend(frame(0x30, 0x17));
        for b in bytes {
            if let Some((e, _)) = p.push(b) {
                got.push(e);
            }
        }
        assert_eq!(got, [Some(Event::Down(Key::Slot)), Some(Event::Up(Key::Slot)), Some(Event::Knob(-1))]);
    }
}
