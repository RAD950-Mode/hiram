//! The lists' drawing helpers on the RT-950 Pro (`ui-rt950`, the default UI): a list's heading line, a two-line row's
//! title, a delete's confirmation box.

use crate::screens::lists::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A two-line row's big title (a callsign) and its baseline: the title font.
#[inline(always)]
pub(crate) fn big_title(y: i32) -> (&'static ferrite_ui::font4::Font4, i32) {
    (&TITLE, y + 16)
}

/// [`head`] at `y` (a page with something above its list: ACARS's strip, ACARS-5).
pub(crate) fn head_at(lcd: &mut impl Panel, y: i32, left: &[u8], right: &[u8]) {
    let rw = text4_width(right, &BODY);
    // in bands: the old line goes straight to the new (DISP-25)
    ferrite_ui::canvas::banded(lcd, 0, y, W, 21, BG, move |lcd| {
        lcd.text4_rows(8, y + 14, w::fit_name(left, &BODY, W - 16 - rw - 12), &BODY, SUB, BG, y, y + 20);
        w::field(lcd, W - 8 - rw, rw + 8, y, y + 20, y + 14, right, const { &w::st(&BODY, SUB, BG, Align::Left) });
        lcd.fill(0, y + 20, W, 1, LINE);
    });
}

/// A delete's confirmation: what and its name, then the keys, in a red box.
pub(crate) fn confirm_box(lcd: &mut impl Panel, what: &[u8], name: &[u8]) {
    let (y, h) = (104, 92);
    lcd.fill_r(16, y, W - 32, h, 3, SURFACE);
    lcd.frame_r(16, y, W - 32, h, 3, RED);
    w::field(lcd, 24, W - 48, y + 12, y + 30, y + 26, what, const { &w::st(&BODY_B, TEXT, SURFACE, Align::Center) });
    w::field(lcd, 24, W - 48, y + 34, y + 52, y + 48, name, const { &w::st(&BODY, TEXT, SURFACE, Align::Center) });
    w::field(lcd, 24, W - 48, y + 62, y + 80, y + 76, by_radio!("OK confirms \u{b7} BACK keeps it", rm08 = "Push or MENU confirms \u{b7} EXIT keeps it").as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Center) });
}

/// What an empty list says, in the middle of the page ([`App::empty_now`]).
#[inline(always)]
pub(crate) fn empty_now(lcd: &mut impl Panel, line1: &[u8], line2: &[u8]) {
    w::field(lcd, 8, W - 16, 130, 147, 143, line1, const { &w::st(&BODY_B, SUB, BG, Align::Center) });
    w::field(lcd, 8, W - 16, 152, 169, 165, line2, const { &w::st(&BODY, DIM, BG, Align::Center) });
}

/// The two-line rows are the shared code's (`screens::lists::row2_now`): no drawing of this UI's own.
pub(crate) const OWN_ROW2: bool = false;

/// (Never called: `OWN_ROW2` is false.)
#[inline(always)]
pub(crate) fn row2_own(_: &mut impl Panel, _: i32, _: &Row2) {}
