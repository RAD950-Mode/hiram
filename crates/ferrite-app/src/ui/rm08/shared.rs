//! The shared helpers' drawing on the RM-08 (`ui-rm08`): the message page on the short screen.

use crate::screens::shared::*;
use crate::screens::land::wrap_prefix;
use ferrite_ui::fonts::{BODY, TITLE};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A message page's drawing ([`crate::App::message`]), in 16 px lines (first baseline 141, 19 apart). The heading,
/// the line (when there is one) and as much of the text as fits, centred between the status bar and the moving bar
/// under them (PWR-17, UPD-16.1, at HINT_Y - 12), not on the RT-950's rows (the text crowded the bar, the top stood
/// empty, an empty line left a gap and a long text stopped at four lines: the bench, Dec 15, 2026). A text that
/// doesn't fit ends at its last whole line; one that fits on one line is centred under the heading, as the heading
/// is (bench feedback Dec 8, 2026).
pub(crate) fn message(lcd: &mut impl Panel, head: &[u8], line: &[u8], text: &[u8], c: u16) {
    const MS: (i32, i32) = (141, 19);
    let ty = if line.is_empty() { 92 } else { 124 }; // the text's top, the heading's at 60
    let bottom = w::HINT_Y - 16;
    let lowest = w::SBAR_H + 6 - 60; // the highest the heading goes
    // the lines it wraps to, as it is wrapped below (on words, not its width over the line's)
    let need = (1..8).find(|&n| crate::screens::land::wrap_start(text, &BODY, W - 32, n).len() >= text.len()).unwrap_or(8);
    let rows = need.min((bottom - (ty + lowest)) / MS.1);
    let used = ty + rows * MS.1 - 60;
    let dy = (w::SBAR_H + (bottom - w::SBAR_H - used) / 2 - 60).clamp(lowest, 0);
    w::field(lcd, 10, W - 20, 60 + dy, 86 + dy, 80 + dy, head, &w::st(&TITLE, c, BG, Align::Center));
    if !line.is_empty() {
        w::field(lcd, 10, W - 20, 92 + dy, 116 + dy, 110 + dy, line, const { &w::st(&TITLE, TEXT, BG, Align::Center) });
    }
    let (ty, base) = (ty + dy, MS.0 + (ty - 124) + dy);
    if text4_width(text, &BODY) <= W - 32 {
        w::field(lcd, 16, W - 32, ty, w::HINT_Y - 10, base, text, const { &w::st(&BODY, SUB, BG, Align::Center) });
        return;
    }
    w::wrap(lcd, 16, W - 32, ty, w::HINT_Y - 10, base, MS.1, wrap_prefix(text, &BODY, W - 32, rows), &BODY, SUB, BG);
}
