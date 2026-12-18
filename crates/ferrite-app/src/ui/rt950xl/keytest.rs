//! The key test's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's map of the keys in the 16 px text (a key's
//! four-letter name, "MENU", in the 12 px bold: the 16 px one is wider than its key), the lines around it a little
//! further apart.

use crate::screens::keytest::*;
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::panel::{Panel, W};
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
        Got::Nothing => line.set(b"Hold BACK to leave"),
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
    if app.dirty(R_TOP, Mix::new().h(&name).h(&line).get()) {
        w::field(lcd, 10, W - 20, 30, 58, 52, name.as_bytes(), const { &w::st(&TITLE, TEXT, BG, Align::Center) });
        w::field(lcd, 10, W - 20, 60, 82, 78, line.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
    }
    let now = this.key.and_then(cell).or(matches!(this.got, Got::KnobUp | Got::KnobDown).then_some(KNOB));
    if app.dirty(R_ROW, Mix::new().h(&this.seen).h(&now).get()) {
        for (i, (label, _)) in MAP.iter().enumerate() {
            key(lcd, i, label, this.is_seen(i), now == Some(i));
        }
    }
    let count: u32 = this.seen.iter().map(|b| b.count_ones()).sum();
    if app.dirty(R_HELP, Mix::new().h(&count).get()) {
        let mut t = Buf::<40>::new();
        let _ = uwrite!(t, "{} of {} keys seen", count, MAP.len());
        w::field(lcd, 10, W - 20, 210, 231, 227, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
        w::wrap(lcd, 10, W - 20, 232, w::HINT_Y - 1, 232 + BODY_ASC, BODY_STEP, b"PTT is tested here, not sent. Codes with no name show as Unmapped.", &BODY, DIM, BG);
    }
}

/// A key of the map: two blocks of 3 x 4 (navigation and side keys at the left, the digit pad at the right), 26 px
/// rows from y 92. A label of one arrow byte draws as a triangle.
fn key(lcd: &mut impl Panel, i: usize, label: &str, seen: bool, lit: bool) {
    let (col, row) = ((i % 12) % 3, (i % 12) / 3);
    let x = if i < 12 { 8 } else { W - 116 } + 36 * col as i32;
    let y = 92 + 30 * row as i32;
    let (bg, edge, fg) = if lit { (BLUE, BLUE, BLUE_FG) } else if seen { (BG, GREEN, TEXT) } else { (BG, LINE, SUB) };
    ferrite_ui::canvas::banded(lcd, x, y, 34, 27, BG, |lcd| {
        lcd.fill_r(x, y, 34, 26, 1, bg);
        lcd.frame_r(x, y, 34, 26, 1, edge);
        let b = label.as_bytes();
        if b.len() == 1 && (0x18..=0x1b).contains(&b[0]) {
            lcd.tri(x + 13, y + 9, 8, [0, 1, 3, 2][(b[0] - 0x18) as usize], fg);
        } else {
            let f = if text4_width(b, &BODY) <= 30 { &BODY } else { &ICON_LABEL };
            lcd.text4_aligned(x + 17, y + 13 + BODY_MID, Align::Center, b, f, fg, bg);
        }
    });
}

/// The map: two blocks of 3 x 4 keys (navigation and side keys at the left, the digit pad at the right). A
/// label of one arrow byte draws as a triangle.
pub(super) const KNOB: usize = 8;

pub(super) fn cell(key: Key) -> Option<usize> {
    MAP.iter().position(|(_, m)| *m == Some(key))
}

/// The bytes of seen bits: the map's cells, rounded up.
pub(super) const SEEN: usize = 3;
