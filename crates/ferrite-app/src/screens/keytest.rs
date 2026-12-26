//! The key test (D9; MENU 0 9 1 2; manual chapters 7 and 36): the last key's name, code and press type, and a
//! map of every key, lit once seen. Codes come from [`App::raw_key`], which the firmware calls for every
//! matrix code, mapped or not, so the test is how the unmapped keys get their names (KEY-2). Short BACK and PTT
//! are tested like any key here: hold BACK leaves, and PTT does not transmit from this screen.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::{self as k, Key};
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// What happened last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Got {
    Nothing,
    Down,
    Up,
    Short,
    Long,
    Repeat,
    KnobUp,
    KnobDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyTest {
    /// The last key (None: a code with no meaning yet, or the knob).
    key: Option<Key>,
    got: Got,
    /// Its matrix code, 0xFF unknown.
    code: u8,
    /// Keys seen, a bit per [`MAP`] cell (three bytes: the state stays small; four for the RM-08's 28 keys).
    seen: [u8; SEEN],
}

impl KeyTest {
    pub fn new() -> Self {
        KeyTest { key: None, got: Got::Nothing, code: 0xFF, seen: [0; SEEN] }
    }
}

const MAP: [(&str, Option<Key>); 24] = [
    ("MENU", Some(Key::Menu)), ("\x18", Some(Key::Up)), ("BACK", Some(Key::Exit)),
    ("\x1b", Some(Key::Left)), ("\x19", Some(Key::Down)), ("\x1a", Some(Key::Right)),
    ("SLOT", Some(Key::Slot)), ("V/M", Some(Key::VfoMem)), ("Knob", None),
    ("PTT", Some(Key::Ptt(0))), ("S1", Some(Key::Side(1))), ("S2", Some(Key::Side(2))),
    ("1", Some(Key::Digit(1))), ("2", Some(Key::Digit(2))), ("3", Some(Key::Digit(3))),
    ("4", Some(Key::Digit(4))), ("5", Some(Key::Digit(5))), ("6", Some(Key::Digit(6))),
    ("7", Some(Key::Digit(7))), ("8", Some(Key::Digit(8))), ("9", Some(Key::Digit(9))),
    ("*", Some(Key::Star)), ("0", Some(Key::Digit(0))), ("#", Some(Key::Hash)),
];

/// The key's name as the manual writes it.
pub fn key_name(key: Key, b: &mut Buf<16>) {
    if const { ferrite_core::model::MODEL.id == 2 } {
        // the RM-08's mic prints EXIT, A/B, P1 and P2 on the keys the RT-950 calls BACK, SLOT, SIDE1 and SIDE2
        match key {
            Key::Exit => return b.set(crate::keys::front_name(Key::FrontExit)),
            Key::Slot => return b.set(b"A/B"),
            Key::Side(n) => {
                let _ = uwrite!(b, "P{}", n);
                return;
            }
            _ => {}
        }
    }
    match key {
        Key::Menu => b.set(by_radio!(b"MENU/OK".as_slice(), rm08 = b"MENU")),
        Key::Exit => b.set(b"BACK"),
        Key::Up => b.set(b"Up"),
        Key::Down => b.set(b"Down"),
        Key::Left => b.set(b"Left"),
        Key::Right => b.set(b"Right"),
        Key::Slot => b.set(b"SLOT"),
        Key::VfoMem => b.set(b"V/M"),
        Key::Digit(d) => {
            let _ = uwrite!(b, "{}", d);
        }
        Key::Star => b.set(b"*"),
        Key::Hash => b.set(b"#"),
        Key::Ptt(_) => b.set(b"PTT"),
        Key::Side(n) => {
            let _ = uwrite!(b, "SIDE{}", n);
        }
        // the RM-08's front panel and its mic's APRS key, as printed
        Key::FrontMenu | Key::FrontExit | Key::Push | Key::Band | Key::Dash | Key::Aprs => b.set(crate::keys::front_name(key)),
    }
}

impl KeyTest {
    /// After `key` did `got`: its code (when known from the table), and it is seen.
    fn saw(mut self, key: Option<Key>, got: Got) -> Self {
        if key != self.key {
            // a code comes before its key (App::raw_key); a different key without one has no known code
            self.code = key.and_then(|k| (0..k::CODES as u8).find(|&c| k::key(c) == Some(k))).unwrap_or(0xFF);
        }
        self.key = key;
        self.got = got;
        if let Some(i) = key.and_then(cell) {
            self.mark(i);
        }
        self
    }

    fn mark(&mut self, i: usize) {
        self.seen[i / 8] |= 1 << (i % 8);
    }

    fn is_seen(&self, i: usize) -> bool {
        self.seen[i / 8] & 1 << (i % 8) != 0
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("keytest");
use layout::{SEEN, cell, KNOB};

impl View for KeyTest {
    fn own_side1(self) -> bool {
        true
    }

    /// KEY-19: every key is under test.
    fn own_arrows(self) -> bool {
        true
    }

    fn own_hold_menu(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Key test"
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        let got = match e.press {
            Press::Short => Got::Short,
            Press::Long => Got::Long,
            Press::Repeat => Got::Repeat,
            Press::LongUp => return, // the release after a long press: already shown as long
        };
        app.screen = Screen::KeyTest(self.saw(Some(e.key), got));
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let mut s = self;
        s.mark(KNOB);
        (s.key, s.got, s.code) = (None, if d > 0 { Got::KnobUp } else { Got::KnobDown }, 0xFF);
        app.screen = Screen::KeyTest(s);
    }

    fn raw(self, app: &mut App, key: Option<Key>, code: Option<u8>, down: bool) {
        let mut s = self.saw(key, if down { Got::Down } else { Got::Up });
        if let Some(c) = code {
            s.code = c;
        }
        app.screen = Screen::KeyTest(s);
    }

    fn ptt(self, app: &mut App, down: bool) {
        // Tested, not transmitted: the key test is where PTT's code is found.
        self.raw(app, Some(Key::PTT), None, down);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd);
    }

    fn hints(self, _: &App) -> Hints {
        hints!("Any key" "Test", "Hold BACK" "Leave")
    }
}

/// One key's box: lit (the last key) blue, seen green-edged, else grey.
#[allow(dead_code)] // (Ferrite XL's drawing has its own, ui/rt950xl/keytest.rs)
fn draw_key(lcd: &mut impl Panel, i: usize, label: &str, seen: bool, lit: bool) {
    let (col, row) = ((i % 12) % 3, (i % 12) / 3);
    let x = if i < 12 { 8 } else { W - 114 } + 36 * col as i32;
    let y = 96 + 30 * row as i32;
    let (bg, edge, fg) = if lit { (BLUE, BLUE, BLUE_FG) } else if seen { (BG, GREEN, TEXT) } else { (BG, LINE, SUB) };
    // 25 px tall: the 9 px label and the arrows centre (DISP-19)
    ferrite_ui::canvas::banded(lcd, x, y, 34, 26, BG, |lcd| {
        lcd.fill_r(x, y, 34, 25, 1, bg);
        lcd.frame_r(x, y, 34, 25, 1, edge);
        let b = label.as_bytes();
        if b.len() == 1 && (0x18..=0x1b).contains(&b[0]) {
            lcd.tri(x + 13, y + 9, 8, [0, 1, 3, 2][(b[0] - 0x18) as usize], fg);
        } else {
            lcd.text4_aligned(x + 17, y + 17, Align::Center, b, &BODY, fg, bg);
        }
    });
}
