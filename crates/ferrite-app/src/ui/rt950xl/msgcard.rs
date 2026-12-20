//! The message card's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's card in the 16 px roles.

use crate::screens::msgcard::*;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::W;
use ferrite_ui::widgets as w;

/// [`MsgCard`]'s drawing: "Message", the sender, where it is (`at`, empty when unknown) and the text, wrapped.
pub(super) fn render(app: &mut App, lcd: &mut impl Panel, at: &[u8]) {
    let (y0, y1) = (SBAR_H + 6, w::HINT_Y - 6);
    lcd.fill_r(8, y0, W - 16, y1 - y0, 6, SURFACE);
    lcd.frame_r(8, y0, W - 16, y1 - y0, 6, LINE);
    w::envelope(lcd, 22, y0 + 15, BLUE);
    lcd.text4(40, y0 + 25, b"Message", &BODY_B, BLUE, SURFACE);
    w::field(lcd, 20, W - 40, y0 + 33, y0 + 59, y0 + 54, app.card.from.as_bytes(), const { &w::st(&TITLE, TEXT, SURFACE, Align::Left) });
    w::field(lcd, 20, W - 40, y0 + 59, y0 + 81, y0 + 76, at, const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
    lcd.fill(20, y0 + 87, W - 40, 1, LINE);
    w::wrap(lcd, 20, W - 40, y0 + 93, y1 - 8, y0 + 113, 21, app.card.text.as_bytes(), &BODY, TEXT, SURFACE);
}
