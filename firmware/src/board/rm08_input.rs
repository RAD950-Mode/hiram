//! The RM-08's input sampler (in place of the RT-950's `tasks/input.rs`, picked by `tasks/mod.rs`): the channel knob
//! every 2 ms, the keys every 10 ms, the mic's frames as they come; while the screen is dark, one turn every 25 ms for
//! all of them (PWR-26.17, as the RT-950's). The UI task owns what the keys mean.
//!
//! - Front panel: five keys straight to ground (`board::FRONT_KEYS`, PC0-PC4) and PTT A and B (PE2, PE3), read as one
//!   word and debounced as stock does, three equal readings in a row (0x080166BC, at its 10 ms scan, L). Press and
//!   release only: long press and repeat are the UI's (KEY-3, KEY-4), as on the RT-950.
//! - The power/volume knob's push (PE0, `board::KNOB_SW`) is the power key, not a UI key: held [`POWER_OFF_MS`] (after
//!   it has read released [`POWER_OFF_ARM_MS`] in a row, no sooner than [`POWER_OFF_GRACE_MS`] after start, as the
//!   press that switched the radio on may still be held and bounce), it asks
//!   for the power-off (`board::ask_power_off`), which the UI task carries out as the RT-950's switch-off; the power
//!   hold (PC15) is then released once the knob is let go, as stock does. A short press does nothing yet (stock's short
//!   action 0x0D isn't traced).
//! - The channel knob: PB4/PB5, polled, as the RT-950's (stock 0x08010904, from its 1 kHz tick).
//! - The hand mic: UART4 at 9600 on PC11 (`hal::uart::listen`; PC10 an input but for the reply), its
//!   4-byte frames through `ferrite_core::mic::Parser`; its keys go to the UI as the RT-950's codes for the same keys
//!   (`ferrite_core::mic::code`), its knob as knob steps. The mic times its own long presses and repeats; Ferrite
//!   times them itself from down and up, so the mic's are dropped. The mic's PTT is wired, on PE2/PE3.
//!
//! The reply stock sends for every good frame (`ferrite_core::mic::reply`, its state for the mic's TX/RX lights) is sent
//! ([`MIC_REPLY`]; the user, Dec 7, 2026: the mic's keys are erratic without it, checked with the explore image first).
//! Stock's half duplex (0x08026420, `putc` 0x0802BB2C; `analysis/keypad.md`; `hal::uart::HalfDuplex`): the
//! UART's own single-wire mode (CTRL3 HDSEL) is not
//! used. The send clears CTRL1.RE, switches PC10 from input pull-up to alternate-function push-pull (0x0802632C, argument
//! 1), writes each byte and waits for TC (transmit complete) after each, then sets RE again and returns PC10 to input
//! pull-up (argument 0). PC10 and PC11 are joined on the board (jack pin 6), so while PC10 drives the line the receiver
//! would hear the radio's own bytes: hence RE off for the send. Ferrite never waits for a byte: the reply goes out over
//! a few of this task's turns (`ferrite_core::mic::Answer`), as anything it holds up here waits, the USB sound card too. The radio never speaks first: one reply per good
//! frame, sent from the parser (0x08026374) when the frame's 10 ms of silence has ended it.

use crate::board::{ask_power_off, ENC_A, ENC_B, FRONT_KEYS, KNOB_SW, MIC_BAUD, PTT_KEYS};
use crate::chan::{Input, INPUT, RF_BUSY_KEYED, RF_BUSY_RX, RF_STATE, SCREEN_DARK};
use crate::hal::uart;
use crate::report::UART_CPS;
use core::sync::atomic::Ordering::Relaxed;
use embassy_sync::channel::TrySendError;
use embassy_time::{Duration, Instant, Timer};
use ferrite_core::mic::{self, Answer, Event, Parser, Status};
use keypad::{Encoder, Keys};

/// Quadrature steps per click: 2, as the RT-950's channel knob (the same pins and stock code; checked on a radio, Dec 27,
/// 2026: five clicks, five steps). It turns the other way round (`model::knob_step`).
const PER_DETENT: i8 = 2;
/// Stock's debounce: three equal readings in a row (0x080166BC).
const DEBOUNCE: u8 = 3;

/// PWR-26.17: after a knob step seen in the slow turn, the full speed for this long (ms), whatever the screen.
const FAST_AFTER_MS: u32 = 1000;
/// PWR-26.17: the turn: the knob's pins, the keys' scan, and while the screen is dark one turn for all.
const KNOB_MS: u32 = 2;
const KEYS_MS: u32 = 10;
const DARK_MS: u32 = 25;

/// The power knob held this long asks for the power-off. Stock's long press is its 100th scan of a held key (counter
/// at 0x20000274, L: about 1 s at a 10 ms scan); the power-off itself is stock's (0x08010DB0).
const POWER_OFF_MS: u32 = 1000;
/// The power-off is never asked for this soon after start: the hand that switched the radio on (or restarted it from a
/// stop) may still be on the knob, and a bounce mid-hold armed it (the bench's starts that went off again just after
/// the boot screen, Dec 9, 2026).
const POWER_OFF_GRACE_MS: u32 = 5000;
/// The knob must read released this long in a row before a hold counts (a bounce is not a release).
const POWER_OFF_ARM_MS: u32 = 300;

/// The mic's reply (`ferrite_core::mic::reply`): sent after each good frame, as stock does (the user, Dec 7, 2026).
const MIC_REPLY: bool = true;

/// The mic's wire codes 0x00-0x15 to the codes the UI takes (`ferrite_core::mic::code`; 0xFF none), worked out at
/// compile time: a named static stays in the fast flash, which interrupt context reads (tools/slowcheck.py).
static MIC_CODES: [u8; 0x16] = {
    let mut t = [0xFF; 0x16];
    let mut w = 0;
    while w < t.len() {
        if let Some(c) = mic::code(w as u8) {
            t[w] = c;
        }
        w += 1;
    }
    t
};

/// The mic's wire code as the UI's key code.
fn mic_code(wire: u8) -> Option<u8> {
    MIC_CODES.get(wire as usize).copied().filter(|&c| c != 0xFF)
}

/// The knob switch's bit in the debounced word: a code no key has on either radio (`ferrite_core::keys::key(23)` is
/// None). Its presses and releases stay here.
const KNOB_BIT: u8 = 23;

#[embassy_executor::task]
pub async fn task() {
    // board::init made every key, PTT and encoder pin an input with its pull-up, and PC10 / PC11 too.
    uart::listen(UART_CPS, MIC_BAUD);
    let mut keys = Keys::new(DEBOUNCE, 0, 0);
    let mut enc = Encoder::new(PER_DETENT);
    enc.update(ENC_A.read(), ENC_B.read());
    let mut mic = Mic::new();
    // The power knob: seen released since power on (the press that switched the radio on doesn't count), and since
    // when it has been held.
    let (mut knob_armed, mut knob_since) = (false, None::<u32>);
    let mut knob_up_since = None::<u32>;
    let (mut ms, mut keys_at, mut fast_until) = (0u32, 0u32, 0u32);
    let mut ab = (ENC_A.read(), ENC_B.read());
    let mut next = Instant::now();
    loop {
        let slow = SCREEN_DARK.load(Relaxed) && !mic.answer.on() && ms.wrapping_sub(fast_until) as i32 >= 0;
        let now_ab = (ENC_A.read(), ENC_B.read());
        let d = ferrite_core::model::knob_step(enc.update(now_ab.0, now_ab.1));
        if slow {
            if now_ab != ab {
                let _ = INPUT.try_send(Input::Knob(1));
                fast_until = ms.wrapping_add(FAST_AFTER_MS);
            }
        } else if d != 0 {
            let _ = INPUT.try_send(Input::Knob(d));
        }
        ab = now_ab;
        mic_poll(&mut mic, ms);
        if ms.wrapping_sub(keys_at) as i32 >= 0 {
            keys_at = ms.wrapping_add(if slow { DARK_MS } else { KEYS_MS });
            let mut raw = 0u32;
            for (p, code) in FRONT_KEYS.into_iter().chain(PTT_KEYS) {
                if !p.read() {
                    raw |= 1 << code;
                }
            }
            let bt = crate::board::BT_PTT.load(Relaxed);
            if bt & ferrite_core::stuck::PTT_A != 0 {
                raw |= 1 << ferrite_core::keys::CODE_PTT_A;
            }
            if bt & ferrite_core::stuck::PTT_B != 0 {
                raw |= 1 << ferrite_core::keys::CODE_PTT_B;
            }
            if !KNOB_SW.read() {
                raw |= 1 << KNOB_BIT;
            }
            // The knob's push is the power key only: never sent to the UI. KEY-25.1: a full queue is tried again on the
            // next poll: a PTT release is never lost.
            keys.tick(raw, |e| {
                matches!(e, keypad::Event::Press(KNOB_BIT) | keypad::Event::Release(KNOB_BIT)) || INPUT.try_send(Input::Key(e)).is_ok()
            });
            if keys.down() & 1 << KNOB_BIT == 0 {
                let up = *knob_up_since.get_or_insert(ms);
                if ms >= POWER_OFF_GRACE_MS && ms.wrapping_sub(up) >= POWER_OFF_ARM_MS {
                    knob_armed = true;
                }
                knob_since = None;
            } else {
                knob_up_since = None;
                if knob_armed {
                    let since = *knob_since.get_or_insert(ms);
                    if ms.wrapping_sub(since) >= POWER_OFF_MS {
                        ask_power_off();
                    }
                }
            }
        }
        let step = if slow && !mic.answer.on() { DARK_MS } else { KNOB_MS };
        ms = ms.wrapping_add(step);
        next += Duration::from_millis(step as u64);
        if next < Instant::now() {
            next = Instant::now(); // behind (a long interrupt): no burst of turns to catch up
        }
        Timer::at(next).await;
    }
}

/// The mic's side of the input task: the frame parser, the reply owed, and the key held.
struct Mic {
    parser: Parser,
    /// When the last byte came (the task's ms).
    last_rx: u32,
    /// Good frames not answered yet: one reply each, once the line has been quiet [`MIC_QUIET_MS`] (stock's frame
    /// end), never while the mic may still be sending (the receiver is off while a reply goes, and a byte then is
    /// lost). A fast tap's down and up frames can come back to back: each gets its answer.
    reply_due: u8,
    /// The one going out.
    answer: Answer,
    /// The mic key held (its UI code) and when its last frame came: the mic repeats while a key is held, so silence
    /// for [`MIC_LOST_UP_MS`] means its up frame was lost, and the key is let go here.
    held: Option<(u8, u32)>,
}

/// The mic's repeat frame type (stock's event types: 0x10 down, 0x20 repeat, 0x40 long, 0x80 up).
const MIC_REPEAT: u8 = 0x20;

/// The mic keys that step (UP and DOWN, the UI's codes 7 and 8: `ferrite_core::keys`): driven by the mic's own
/// frames, never held in the UI. Plain codes, not `keys::key` (its table is in slow flash; this runs in an
/// interrupt executor: tools/slowcheck.py).
fn stepping(code: u8) -> bool {
    code == 7 || code == 8
}

/// Stock's frame end, and when its reply goes: 10 ms of silence on the line (0x080117CC).
const MIC_QUIET_MS: u32 = 10;
/// A held mic key with no frame for this long is let go (a lost up frame would otherwise auto-repeat for ever).
const MIC_LOST_UP_MS: u32 = 1500;

impl Mic {
    fn new() -> Self {
        Mic { parser: Parser::new(), last_rx: 0, reply_due: 0, answer: Answer::new(), held: None }
    }
}

/// The mic's bytes so far through the parser: each good frame's key down or up, or knob step, to the UI; the reply
/// once the line is quiet; a held key let go when its frames stop.
#[inline(never)]
fn mic_poll(m: &mut Mic, ms: u32) {
    m.answer.turn(&mut uart::HalfDuplex(UART_CPS));
    while let Some(b) = uart::getc(UART_CPS) {
        m.last_rx = ms;
        let Some((ev, frame)) = m.parser.push(b) else { continue };
        m.reply_due = m.reply_due.saturating_add(1).min(4);
        let code = mic_code(frame[2]);
        let held = m.held; // with its last frame's time, before this one's
        if let (Some((h, _)), Some(c)) = (m.held, code) {
            if h == c {
                m.held = Some((h, ms)); // a repeat or long frame: still held
            }
        }
        let input = match ev {
            // UP and DOWN: taps the mic drives, a step per down frame here and per repeat frame below; the UI never
            // sees them held, so it never auto-repeats them and a lost up frame can't run a list away (bench, Dec 7,
            // 2026: a single tap jumped several items)
            Some(Event::Down(_)) if code.is_some_and(stepping) => code.map(|c| {
                let _ = INPUT.try_send(Input::Key(keypad::Event::Press(c)));
                Input::Key(keypad::Event::Release(c))
            }),
            Some(Event::Up(_)) if code.is_some_and(stepping) => None,
            Some(Event::Down(_)) => code.and_then(|c| {
                match mic::down(held, c, ms) {
                    mic::Down::Same => return None,
                    mic::Down::After(h) => {
                        let _ = INPUT.try_send(Input::Key(keypad::Event::Release(h))); // KEY-25.2: its up never came
                    }
                    mic::Down::Press => {}
                }
                m.held = Some((c, ms));
                Some(Input::Key(keypad::Event::Press(c)))
            }),
            Some(Event::Up(_)) => code.map(|c| {
                if m.held.is_some_and(|(h, _)| h == c) {
                    m.held = None;
                }
                Input::Key(keypad::Event::Release(c))
            }),
            Some(Event::Knob(d)) => Some(Input::Knob(d)),
            // the mic's own repeat of a held UP or DOWN: one more step
            None if frame[1] == MIC_REPEAT && code.is_some_and(stepping) => code.map(|c| {
                let _ = INPUT.try_send(Input::Key(keypad::Event::Press(c)));
                Input::Key(keypad::Event::Release(c))
            }),
            None => None,
        };
        if let Some(i) = input {
            if let Err(TrySendError::Full(Input::Key(keypad::Event::Release(c)))) = INPUT.try_send(i) {
                if !stepping(c) {
                    m.held = Some((c, ms)); // KEY-25.1: its release goes when its frames have stopped, below
                }
            }
        }
    }
    let quiet = ms.wrapping_sub(m.last_rx);
    if MIC_REPLY && m.reply_due > 0 && quiet >= MIC_QUIET_MS && !m.answer.on() {
        m.reply_due -= 1;
        m.answer.begin(mic::reply(status()), &mut uart::HalfDuplex(UART_CPS));
    }
    if let Some((c, at)) = m.held {
        if ms.wrapping_sub(at) >= MIC_LOST_UP_MS && INPUT.try_send(Input::Key(keypad::Event::Release(c))).is_ok() {
            m.held = None;
        }
    }
}

/// The radio's state for the mic's light, as stock's status byte (0 idle, 1 transmitting, 3 receiving).
fn status() -> Status {
    let s = RF_STATE.load(Relaxed);
    if s & RF_BUSY_KEYED != 0 {
        Status::Transmitting
    } else if s & RF_BUSY_RX != 0 {
        Status::Receiving
    } else {
        Status::Idle
    }
}
