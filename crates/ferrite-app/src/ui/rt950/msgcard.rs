//! The message card's drawing on the RT-950 Pro (`ui-rt950`, the default UI): a card over home's content area.

use crate::screens::msgcard::*;
use ferrite_ui::assets::*;
use ferrite_ui::widgets as w;

/// [`MsgCard`]'s drawing: "Message", the sender, where it is (`at`, empty when unknown) and the text, wrapped.
pub(super) fn render(app: &mut App, lcd: &mut impl Panel, at: &[u8]) {
    lcd.fill_r(8, 28, 224, 264, 6, SURFACE);
    lcd.frame_r(8, 28, 224, 264, 6, LINE);
    w::envelope(lcd, 22, 42, BLUE);
    lcd.text4(40, 51, b"Message", &UI_12B, BLUE, SURFACE);
    w::field(lcd, 20, 200, 60, 82, 77, app.card.from.as_bytes(), const { &w::st(&UI_15B, TEXT, SURFACE, Align::Left) });
    w::field(lcd, 20, 200, 82, 100, 95, at, const { &w::st(&UI_12, SUB, SURFACE, Align::Left) });
    lcd.fill(20, 106, 200, 1, LINE);
    w::wrap(lcd, 20, 200, 112, 284, 128, 18, app.card.text.as_bytes(), &UI_14, TEXT, SURFACE);
}
