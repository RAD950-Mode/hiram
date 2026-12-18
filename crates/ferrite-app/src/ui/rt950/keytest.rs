//! The keytest screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::keytest::*;
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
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
        w::field(lcd, 10, 220, 28, 54, 48, name.as_bytes(), const { &w::st(&UI_15B, TEXT, BG, Align::Center) });
        w::field(lcd, 10, 220, 58, 76, 72, line.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
    }
    let now = this.key.and_then(cell).or(matches!(this.got, Got::KnobUp | Got::KnobDown).then_some(KNOB));
    if app.dirty(R_ROW, Mix::new().h(&this.seen).h(&now).get()) {
        for (i, (label, _)) in MAP.iter().enumerate() {
            draw_key(lcd, i, label, this.is_seen(i), now == Some(i));
        }
    }
    let count: u32 = this.seen.iter().map(|b| b.count_ones()).sum();
    if app.dirty(R_HELP, Mix::new().h(&count).get()) {
        let mut t = Buf::<40>::new();
        let _ = uwrite!(t, "{} of {} keys seen", count, MAP.len());
        w::field(lcd, 10, 220, 222, 240, 236, t.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
        w::wrap(lcd, 16, 208, 248, 296, 262, 15, b"PTT is tested here, not transmitted. Codes without a name show as Unmapped.", &UI_12, DIM, BG);
    }
}

/// The map: two blocks of 3 x 4 keys (navigation and side keys at the left, the digit pad at the right). A
/// label of one arrow byte draws as a triangle.
pub(super) const KNOB: usize = 8;

pub(super) fn cell(key: Key) -> Option<usize> {
    MAP.iter().position(|(_, m)| *m == Some(key))
}

/// The bytes of seen bits: the map's cells, rounded up.
pub(super) const SEEN: usize = 3;
