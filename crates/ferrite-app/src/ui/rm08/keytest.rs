//! The keytest screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::keytest::*;
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`KeyTest`]'s drawing.
pub(super) fn render(this: KeyTest, app: &mut App, lcd: &mut impl Panel) {
    let mut name = Buf::<16>::new();
    match (this.key, this.got) {
        (_, Got::KnobUp | Got::KnobDown) => name.set(b"Knob"),
        (Some(key), _) => key_name(key, &mut name),
        (None, Got::Nothing) => name.set(b"Press a key"),
        (None, _) => name.set(b"Unmapped"),
    }
    let mut line = Buf::<32>::new();
    match this.got {
        Got::Nothing => line.set(by_radio!(b"Hold BACK to leave", rm08 = b"Hold mic EXIT to leave")),
        Got::KnobUp => line.set(b"Clockwise"),
        Got::KnobDown => line.set(b"Anticlockwise"),
        g => {
            line.set(match g {
                Got::Down => b"Pressed",
                Got::Up => b"Released",
                Got::Short => b"Short press",
                Got::Long => b"Long press",
                _ => b"Repeat",
            });
            if this.code != 0xFF {
                let _ = uwrite!(line, " \u{b7} code {}", this.code);
            }
        }
    }
    if const { W > H } {
        return this.render_land(app, lcd, &name, &line);
    }
    if app.dirty(R_TOP, Mix::new().h(&name).h(&line).get()) {
        w::field(lcd, 10, W - 20, 28, 54, 48, name.as_bytes(), const { &w::st(&TITLE, TEXT, BG, Align::Center) });
        w::field(lcd, 10, W - 20, 58, 76, 72, line.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
    }
    let now = this.key.and_then(cell).or(matches!(this.got, Got::KnobUp | Got::KnobDown).then_some(KNOB));
    if app.dirty(R_ROW, Mix::new().h(&this.seen).h(&now).get()) {
        for (i, (label, _)) in MAP.iter().enumerate() {
            draw_key(lcd, i, label, this.is_seen(i), now == Some(i));
        }
    }
    let count: u32 = this.seen.iter().map(|b| b.count_ones()).sum();
    // a short screen: the key grid leaves no room for the count and the note above the hint bar
    if w::HINT_Y >= 240 && app.dirty(R_HELP, Mix::new().h(&count).get()) {
        let mut t = Buf::<40>::new();
        let _ = uwrite!(t, "{} of {} keys seen", count, MAP.len());
        w::field(lcd, 10, W - 20, 222, 240, 236, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
        w::wrap(lcd, 16, W - 32, 248, w::HINT_Y - 4, 262, 15, b"PTT is tested here, not transmitted. Codes without a name show as Unmapped.", &BODY, DIM, BG);
    }
}

/// The bytes of seen bits: the map's cells, rounded up.
pub(super) const SEEN: usize = if const { W > H } { 4 } else { 3 };

/// The map: two blocks of 3 x 4 keys (navigation and side keys at the left, the digit pad at the right). A
/// label of one arrow byte draws as a triangle.
pub(super) const KNOB: usize = if const { W > H } { 3 } else { KNOB_RT };

pub(super) fn cell(key: Key) -> Option<usize> {
    if const { W > H } {
        return LAND.iter().position(|(_, m)| *m == Some(key));
    }
    MAP.iter().position(|(_, m)| *m == Some(key))
}

/// The RM-08's map (landscape): its front panel at the left (MENU, EXIT, the knob's push and turn, BAND, "—"), its
/// mic's keys at the right, as 4 x 6. A label the RT-950's map has is taken from it, and an empty one is the key's
/// printed name ([`crate::keys::front_name`]): the RT-950's build then holds no second copy of a label (a duplicate
/// moved its read-only data).
const FRONT: usize = 6;

const LAND: [(&str, Option<Key>); 28] = [
    ("", Some(Key::FrontMenu)), ("", Some(Key::FrontExit)),
    ("", Some(Key::Push)), (MAP[KNOB_RT].0, None),
    ("", Some(Key::Band)), ("", Some(Key::Dash)),
    (MAP[0].0, Some(Key::Menu)), ("", Some(Key::Exit)), ("A/B", Some(Key::Slot)), (MAP[7].0, Some(Key::VfoMem)),
    ("P1", Some(Key::Side(1))), ("P2", Some(Key::Side(2))), ("", Some(Key::Aprs)), (MAP[9].0, Some(Key::Ptt(0))),
    (MAP[12].0, Some(Key::Digit(1))), (MAP[13].0, Some(Key::Digit(2))), (MAP[14].0, Some(Key::Digit(3))), (MAP[1].0, Some(Key::Up)),
    (MAP[15].0, Some(Key::Digit(4))), (MAP[16].0, Some(Key::Digit(5))), (MAP[17].0, Some(Key::Digit(6))), (MAP[4].0, Some(Key::Down)),
    (MAP[18].0, Some(Key::Digit(7))), (MAP[19].0, Some(Key::Digit(8))), (MAP[20].0, Some(Key::Digit(9))),
    (MAP[21].0, Some(Key::Star)), (MAP[22].0, Some(Key::Digit(0))), (MAP[23].0, Some(Key::Hash)),
];

impl KeyTest {
    /// The RM-08's key test: the last key and its press at the top, the front panel's keys at the left and the
    /// mic's at the right, the count beside the press.
    #[inline(always)]
    fn render_land(self, app: &mut App, lcd: &mut impl Panel, name: &Buf<16>, line: &Buf<32>) {
        let count: u32 = self.seen.iter().map(|b| b.count_ones()).sum();
        if app.dirty(R_TOP, Mix::new().h(name).h(line).h(&count).get()) {
            let mut t = Buf::<40>::new();
            let _ = uwrite!(t, "{} of {} seen", count, LAND.len());
            // (from under the status bar's rule to the key map at 66)
            ferrite_ui::canvas::banded(lcd, 0, w::SBAR_H, W, 66 - w::SBAR_H, BG, |lcd| {
                w::field(lcd, 8, 150, 24, 45, 41, name.as_bytes(), const { &w::st(&TITLE, TEXT, BG, Align::Left) });
                w::field(lcd, 160, W - 168, 24, 45, 41, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Right) });
                w::field(lcd, 8, W - 16, 45, 65, 60, line.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
            });
        }
        let now = self.key.and_then(cell).or(matches!(self.got, Got::KnobUp | Got::KnobDown).then_some(KNOB));
        // the headings and the keys in one pass over the area (DISP-25: blanked first, then the keys, flickered)
        if app.dirty(R_ROW, Mix::new().h(&self.seen).h(&now).get()) {
            ferrite_ui::canvas::banded(lcd, 0, 66, W, w::HINT_Y - 66, BG, |lcd| self.keys_land(lcd, now));
        }
    }

    /// The landscape key map's headings and keys.
    #[inline(always)]
    fn keys_land(self, lcd: &mut impl Panel, now: Option<usize>) {
        lcd.text4(8, 78, b"Front panel", &BODY, DIM, BG);
        lcd.text4(LAND_MIC_X, 78, b"Mic keys", &BODY, DIM, BG);
        lcd.fill(LAND_MIC_X - 9, 82, 1, w::HINT_Y - 86, LINE); // under the headings: "Front panel" reaches past it
        for (i, &(label, key)) in LAND.iter().enumerate() {
            // the printed name where the label is empty (the mic's EXIT is printed as the front panel's)
            let label = if !label.is_empty() {
                label.as_bytes()
            } else {
                crate::keys::front_name(match key {
                    Some(Key::Exit) => Key::FrontExit,
                    k => k.unwrap_or(Key::Menu),
                })
            };
            let (x, y, cw) = if i < FRONT {
                (8 + 52 * (i as i32 % 2), 84 + 44 * (i as i32 / 2), 48)
            } else {
                let j = i as i32 - FRONT as i32;
                (LAND_MIC_X + 49 * (j % 4), 84 + 22 * (j / 4), 45)
            };
            key_box(lcd, x, y, cw, if i < FRONT { 40 } else { 20 }, label, self.is_seen(i), now == Some(i));
        }
    }
}

/// The knob's cell in the RT-950's map.
const KNOB_RT: usize = 8;

/// Where the mic's keys start.
const LAND_MIC_X: i32 = 124;

/// One key's box at (x, y), w x h: lit (the last key) blue, seen green-edged, else grey (the landscape map).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn key_box(lcd: &mut impl Panel, x: i32, y: i32, cw: i32, h: i32, label: &[u8], seen: bool, lit: bool) {
    let (bg, edge, fg) = if lit { (BLUE, BLUE, BLUE_FG) } else if seen { (BG, GREEN, TEXT) } else { (BG, LINE, SUB) };
    ferrite_ui::canvas::banded(lcd, x, y, cw, h, BG, |lcd| {
        lcd.fill_r(x, y, cw, h, 1, bg);
        lcd.frame_r(x, y, cw, h, 1, edge);
        let b = label;
        if b.len() == 1 && (0x18..=0x19).contains(&b[0]) {
            lcd.tri(x + cw / 2 - 4, y + h / 2 - 4, 8, [0, 1][(b[0] - 0x18) as usize], fg);
        } else {
            // (the text's rows the box's own: a 16 px line box is taller than a mic key's 20 px)
            let tw = text4_width(b, &BODY);
            lcd.text4_rows(x + (cw - tw) / 2, y + h / 2 + BODY_MID, b, &BODY, fg, bg, y + 1, y + h - 1);
        }
    });
}
