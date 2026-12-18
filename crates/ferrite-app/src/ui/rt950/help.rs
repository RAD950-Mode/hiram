//! The help pages' drawing on the RT-950 Pro (`ui-rt950`, the default UI): the key | action rows and the manual's QR code; upstream's, moved here whole.

use crate::screens::help::*;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::qr::{MANUAL_URL, QR_SIZE};
use ferrite_ui::widgets as w;

/// Where the action column starts; keys are drawn in bold from x = 8, as in the hint bar.
pub(crate) const ACTION_X: i32 = 80;
/// The action column's width (to an 8 px right margin).
pub(crate) const ACTION_W: i32 = 240 - 8 - ACTION_X;

/// One key | action line at baseline `b`, or a section heading when the key is empty.
fn row(lcd: &mut impl Panel, b: i32, (key, action): Row) {
    if key.is_empty() {
        w::field(lcd, 8, 224, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&UI_12B, BLUE, BG, Align::Left) });
        return;
    }
    w::key_label(lcd, 8, b, key, "", BG, true);
    w::field(lcd, ACTION_X, ACTION_W, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
}

/// A page of rows from the top of the content area, `h` px apart, with an optional heading line.
pub(super) fn rows(lcd: &mut impl Panel, head: &[u8], rows: impl Iterator<Item = Row>, h: i32) {
    let mut b = 37;
    if !head.is_empty() {
        w::field(lcd, 8, 224, 22, 40, 36, head, const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, 240, 1, LINE);
        b = 58;
    }
    for r in rows {
        row(lcd, b, r);
        b += h;
    }
}

/// Where [`manual`] draws the QR code: x, y and the pixels a module (the help tests find it there).
#[cfg(test)]
pub(crate) const QR_AT: (i32, i32, i32) = ((240 - (QR_SIZE + 8) * 5) / 2, 30, 5);

/// HELP-2: the QR code, centred, and the address under it.
pub(super) fn manual(lcd: &mut impl Panel) {
    const SCALE: i32 = 5;
    let side = (QR_SIZE + 8) * SCALE;
    let y = 30;
    w::manual_qr(lcd, (240 - side) / 2, y, SCALE);
    let t = y + side + 8;
    w::field(lcd, 8, 224, t, t + 17, t + 13, "The full manual".as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Center) });
    w::field(lcd, 8, 224, t + 18, t + 35, t + 31, MANUAL_URL.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
}

/// For the help tests: a key's and an action's widths as the rows draw them.
#[cfg(test)]
pub(crate) fn key_w(key: &str) -> i32 {
    w::key_label(&mut ferrite_ui::fb::FrameBuffer::new(), 0, 0, key, "", 0, false)
}
#[cfg(test)]
pub(crate) fn text_w(s: &str) -> i32 {
    ferrite_ui::gfx::text4_width(s.as_bytes(), &ferrite_ui::fonts::BODY)
}

/// A card on one page here: no parts (Ferrite XL's help splits its cards; `screens::help::SPLIT`).
pub(super) const SPLIT: bool = false;
pub(super) fn parts(_head: &[u8], _rows: &[Row]) -> u8 {
    1
}
pub(super) fn rows_part(_lcd: &mut impl Panel, _head: &[u8], _rows: &[Row], _part: u8) {}
