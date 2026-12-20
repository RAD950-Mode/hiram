//! The message card's drawing on the RM-08 (`ui-rm08`): the card across the landscape screen, the sender and where
//! it is on one line.

use crate::screens::msgcard::*;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::W;
use ferrite_ui::widgets as w;

/// [`MsgCard`]'s drawing: "Message", the sender with where it is (`at`, empty when unknown) at the right, and the
/// text, wrapped.
pub(super) fn render(app: &mut App, lcd: &mut impl Panel, at: &[u8]) {
    let (y0, y1) = (SBAR_H + 4, w::HINT_Y - 6);
    lcd.fill_r(8, y0, W - 16, y1 - y0, 6, SURFACE);
    lcd.frame_r(8, y0, W - 16, y1 - y0, 6, LINE);
    w::envelope(lcd, 22, y0 + 13, BLUE);
    lcd.text4(40, y0 + 23, b"Message", &BODY_B, BLUE, SURFACE);
    w::field(lcd, 20, 150, y0 + 29, y0 + 55, y0 + 50, app.card.from.as_bytes(), const { &w::st(&TITLE, TEXT, SURFACE, Align::Left) });
    w::field(lcd, 170, W - 190, y0 + 29, y0 + 55, y0 + 49, at, const { &w::st(&BODY, SUB, SURFACE, Align::Right) });
    lcd.fill(20, y0 + 60, W - 40, 1, LINE);
    w::wrap(lcd, 20, W - 40, y0 + 65, y1 - 6, y0 + 84, 19, app.card.text.as_bytes(), &BODY, TEXT, SURFACE);
}
