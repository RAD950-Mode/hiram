//! The lists' drawing helpers on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own: the heading line, the
//! two-line rows' title and the confirmation box in 16 px text.

use crate::screens::lists::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A two-line row's big title (a callsign) and its baseline: the menus' 18 px bold (the 20 px title would run into
/// the second line).
#[inline(always)]
pub(crate) fn big_title(y: i32) -> (&'static ferrite_ui::font4::Font4, i32) {
    (&MENU, y + 19)
}

/// [`head_at`] in Ferrite Large: 25 rows; the right-hand text only where the left's fits whole beside it.
pub(crate) fn head_at(lcd: &mut impl Panel, y: i32, left: &[u8], right: &[u8]) {
    // (too long: its last " \u{b7} " part goes, as "9 with text" after a slot's frequency)
    let dot = left.windows(2).rposition(|p| p == "\u{b7}".as_bytes()).filter(|_| text4_width(left, &BODY) > W - 16);
    let left = dot.map_or(left, |i| left[..i].trim_ascii_end());
    let lw = text4_width(left, &BODY);
    // the right-hand text in the room the left leaves, its end fitted on purpose ("newest first · VHF")
    let room = W - 16 - lw - 12;
    let right = if room >= 6 * BODY_ADV { crate::screens::land::fit_whole(right, &BODY, room) } else { b"" };
    let rw = text4_width(right, &BODY);
    let base = y + 18;
    ferrite_ui::canvas::banded(lcd, 0, y, W, 25, BG, |lcd| {
        lcd.text4_rows(8, base, w::fit(left, &BODY, W - 16), &BODY, SUB, BG, y, y + 24);
        w::field(lcd, W - 8 - rw, rw + 8, y, y + 24, base, right, const { &w::st(&BODY, SUB, BG, Align::Left) });
        lcd.fill(0, y + 24, W, 1, LINE);
    });
}

/// [`App::confirm_box_draw`] in Ferrite Large: the screen's width, and the keys on two lines.
pub(crate) fn confirm_box(lcd: &mut impl Panel, what: &[u8], name: &[u8]) {
    let (y, h) = (96, 108);
    lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
    lcd.frame_r(6, y, W - 12, h, 3, RED);
    let x = 12;
    let wd = W - 24;
    w::field(lcd, x, wd, y + 8, y + 30, y + 26, w::fit(what, &BODY_B, wd), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Center) });
    w::field(lcd, x, wd, y + 30, y + 52, y + 48, w::fit(name, &BODY, wd), const { &w::st(&BODY, TEXT, SURFACE, Align::Center) });
    w::field(lcd, x, wd, y + 56, y + 78, y + 74, by_radio!("OK confirms", rm08 = "Push or MENU confirms").as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Center) });
    w::field(lcd, x, wd, y + 78, y + 100, y + 96, by_radio!("BACK keeps it", rm08 = "EXIT keeps it").as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Center) });
}

/// What an empty list says, in the middle of the page ([`App::empty_now`]).
#[inline(always)]
pub(crate) fn empty_now(lcd: &mut impl Panel, line1: &[u8], line2: &[u8]) {
    w::field(lcd, 8, W - 16, 130, 147, 143, line1, const { &w::st(&BODY_B, SUB, BG, Align::Center) });
    // on two lines where it needs them ("They show here as they're heard" lost its end)
    let one = crate::screens::land::wrap_start(line2, &BODY, W - 16, 1);
    for (i, t) in [one, line2[one.len()..].trim_ascii_start()].into_iter().enumerate() {
        let y = 152 + BODY_STEP * i as i32;
        w::field(lcd, 8, W - 16, y, y + 18, y + 14, t, const { &w::st(&BODY, DIM, BG, Align::Center) });
    }
}

/// The two-line rows are the shared code's (`screens::lists::row2_now`): no drawing of this UI's own.
pub(crate) const OWN_ROW2: bool = false;

/// (Never called: `OWN_ROW2` is false.)
#[inline(always)]
pub(crate) fn row2_own(_: &mut impl Panel, _: i32, _: &Row2) {}
