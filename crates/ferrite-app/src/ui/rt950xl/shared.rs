//! The shared helpers' drawing in Ferrite XL (`ui-rt950xl`): the message page in the 16 px text.

use crate::screens::shared::*;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A message page's drawing ([`crate::App::message`]): the heading in `c` and the line centred on their rows (each in
/// the title's 20 px where it fits, else the 16 px bold: "from Ferrite Console"), the text wrapped under them, its
/// lines 19 px apart.
#[inline(always)]
pub(crate) fn message(lcd: &mut impl Panel, head: &[u8], line: &[u8], text: &[u8], c: u16) {
    let big = |s: &[u8]| -> &'static ferrite_ui::font4::Font4 { if text4_width(s, &TITLE) <= W - 20 { &TITLE } else { &BODY_B } };
    w::field(lcd, 10, W - 20, 60, 86, 80, head, &w::st(big(head), c, BG, Align::Center));
    w::field(lcd, 10, W - 20, 92, 116, 110, line, &w::st(big(line), TEXT, BG, Align::Center));
    w::wrap(lcd, 12, W - 24, 122, w::HINT_Y - 4, 122 + BODY_ASC, BODY_STEP, text, &BODY, SUB, BG);
}
