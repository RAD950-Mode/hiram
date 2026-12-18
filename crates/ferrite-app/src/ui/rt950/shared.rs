//! The shared helpers' drawing on the RT-950 Pro (`ui-rt950`, the default UI): the message page, upstream's.

use crate::screens::shared::*;
use ferrite_ui::fonts::{BODY, TITLE};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A message page's drawing ([`crate::App::message`]): the heading in `c` and the line centred on their rows, the
/// text wrapped under them.
#[inline(always)]
pub(crate) fn message(lcd: &mut impl Panel, head: &[u8], line: &[u8], text: &[u8], c: u16) {
    w::field(lcd, 10, W - 20, 60, 86, 80, head, &w::st(&TITLE, c, BG, Align::Center));
    w::field(lcd, 10, W - 20, 92, 116, 110, line, const { &w::st(&TITLE, TEXT, BG, Align::Center) });
    w::wrap(lcd, 16, W - 32, 124, w::HINT_Y - 10, 140, 15, text, &BODY, SUB, BG);
}
