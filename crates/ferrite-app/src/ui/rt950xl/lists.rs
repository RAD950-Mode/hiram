//! The lists' drawing helpers in Ferrite XL (`ui-rt950xl`): the heading line, the two-line rows' title, the
//! confirmation box and an empty list's lines in 16 px text.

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
    let lw = text4_width(left, &BODY);
    // the right-hand text in the room the left leaves, its end fitted on purpose ("newest first · VHF")
    let room = W - 16 - lw - 12;
    // (only its last " \u{b7} " part goes: a menu's path is whole or not there)
    let whole = text4_width(right, &BODY) <= room || right.windows(2).any(|p| p == "\u{b7}".as_bytes());
    let right = if room >= 6 * BODY_ADV && whole { w::fit_name(right, &BODY, room) } else { b"" };
    let rw = text4_width(right, &BODY);
    let base = y + 18;
    ferrite_ui::canvas::banded(lcd, 0, y, W, 25, BG, |lcd| {
        lcd.text4_rows(8, base, w::fit_name(left, &BODY, W - 16), &BODY, SUB, BG, y, y + 24);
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
    w::field(lcd, x, wd, y + 8, y + 30, y + 26, w::fixed(what, &BODY_B, wd), const { &w::st(&BODY_B, TEXT, SURFACE, Align::Center) });
    w::field(lcd, x, wd, y + 30, y + 52, y + 48, w::fit_name(name, &BODY, wd), const { &w::st(&BODY, TEXT, SURFACE, Align::Center) });
    w::field(lcd, x, wd, y + 56, y + 78, y + 74, by_radio!("OK confirms", rm08 = "Push or MENU confirms").as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Center) });
    w::field(lcd, x, wd, y + 78, y + 100, y + 96, by_radio!("BACK keeps it", rm08 = "EXIT keeps it").as_bytes(), const { &w::st(&BODY, SUB, SURFACE, Align::Center) });
}

/// What an empty list says, in the middle of the page ([`App::empty_now`]): the second line wrapped onto two where it
/// is longer than the width ("Channels you tune, use or hear").
#[inline(always)]
pub(crate) fn empty_now(lcd: &mut impl Panel, line1: &[u8], line2: &[u8]) {
    // the heading on two lines where it needs them ("No channels with a position"), the note under it
    lcd.fill(8, 112, W - 16, 86, BG); // (one heading line or two: the other's rows go)
    let (h1, h2) = crate::screens::xl::two_lines(line1, &BODY_B, W - 16);
    let y = if h2.is_empty() { 124 } else { 112 };
    lcd.fill(8, 112, W - 16, 86, BG); // another note's lines, at other rows
    w::field(lcd, 8, W - 16, y, y + 22, y + 18, h1, const { &w::st(&BODY_B, SUB, BG, Align::Center) });
    let y = if h2.is_empty() { y + 24 } else {
        w::field(lcd, 8, W - 16, y + 22, y + 44, y + 40, h2, const { &w::st(&BODY_B, SUB, BG, Align::Center) });
        y + 46
    };
    let (a, b) = crate::screens::xl::two_lines(line2, &BODY, W - 16);
    w::field(lcd, 8, W - 16, y, y + 20, y + 16, a, const { &w::st(&BODY, DIM, BG, Align::Center) });
    w::field(lcd, 8, W - 16, y + 20, y + 40, y + 36, b, const { &w::st(&BODY, DIM, BG, Align::Center) });
}

/// Ferrite XL draws its own two-line rows ([`row2_own`]).
pub(crate) const OWN_ROW2: bool = true;

/// A two-line row ([`Row2`]) in Ferrite XL: the RT-950's, with the room its 16 px lines lack found on the second
/// line. A title too long beside the right-hand text (an event's time or frequency) puts that text at the second
/// line's right when it has none there and the line's text still fits, else is left out ("MMSI 316001234" whole);
/// a second line too long beside the tag column starts under the tag ("Weather alert (SAME)").
pub(crate) fn row2_own(lcd: &mut impl Panel, y: i32, r: &Row2) {
    use crate::screens::geometry::lists::{GEO, TAG_W};
    let g = &GEO[r.compact as usize];
    let h = g.h;
    let bg = if r.selected { BLUE } else { BG };
    let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (TEXT, SUB) };
    lcd.fill(0, y, W, h - 1, bg);
    lcd.fill(0, y + h - 1, W, 1, LINE);
    let (ty, th, tb, t0, t1) = g.tag;
    let mut x = 8; // the side margin (DISP-2)
    if r.icon != 0 && sym_icon(lcd, x, y + ty, r.icon, sub, bg) {
        x += if r.tag_w > 0 { r.tag_w as i32 } else { TAG_W };
    } else if !r.tag.is_empty() {
        let tw = text4_width(r.tag, &BODY) + 8;
        let tx = x + ferrite_ui::gfx::text4_ink(r.tag, &BODY).map_or(4, |(l, rr)| (tw - (rr - l) + 1) / 2 - l);
        lcd.fill(x, y + ty, tw, th, bg);
        lcd.text4_rows(tx, y + tb, r.tag, &BODY, sub, bg, y + t0, y + t1);
        lcd.frame_r(x, y + ty, tw, th, 1, if r.selected { BLUE_FG } else { DIM });
        x += if r.tag_w > 0 { r.tag_w as i32 } else { TAG_W }.max(tw + 4);
    }
    let mut xr = W - 8;
    match r.arrow {
        Some(Some(deg)) => {
            arrow(lcd, W - 16, y + g.arrow, 6, deg as i32, fg, bg);
            xr = W - 26;
        }
        Some(None) => {
            lcd.fill(W - 21, y + g.arrow, 9, 2, fg);
            xr = W - 26;
        }
        None => {}
    }
    let (f, base) = if r.big && !r.compact { big_title(y) } else { (&BODY_B, y + g.base) };
    let tx = if r.dot { x + 10 } else { x };
    // A title too long beside the right-hand text: that text moves to the second line's right where that line has
    // none and its own text still fits beside it, else it is left out (the title wins: an event's time, which its
    // detail shows).
    let rw = text4_width(r.right, &BODY_B);
    let squeezed = !r.right.is_empty() && text4_width(r.title, f) > xr - rw - 6 - tx;
    let down = squeezed && r.sub_right.is_empty() && text4_width(r.sub, &BODY) <= W - 8 - 8 - rw - 6;
    if !r.right.is_empty() && !squeezed {
        lcd.text4_rows(xr - rw, y + g.base, r.right, &BODY_B, fg, bg, y + g.rows.0, y + g.rows.1);
        xr -= rw + 6;
    }
    if r.dot {
        lcd.fill_r(x, y + g.arrow - 4, 6, 6, 3, if r.selected { BLUE_FG } else { BLUE });
    }
    lcd.text4_rows(tx, base, w::fit_name(r.title, f, xr - tx), f, fg, bg, y + g.rows.0.max(1), y + g.rows.1);
    // line 2
    let (sr, sf, sc_r) = if down { (r.right, &BODY_B, fg) } else { (r.sub_right, &BODY, sub) };
    let srw = text4_width(sr, sf);
    if srw > 0 {
        lcd.text4_rows(W - 8 - srw, y + g.sub.0, sr, sf, sc_r, bg, y + g.sub.1, y + h - 1);
    }
    let sc = if r.selected || r.sub_c == 0 { sub } else { r.sub_c };
    let room = |x: i32| W - 8 - x - if srw > 0 { srw + 6 } else { 0 };
    let sx = 8; // every row's second line from the margin, beside a tag or not
    lcd.text4_rows(sx, y + g.sub.0, w::fit_name(r.sub, &BODY, room(sx)), &BODY, sc, bg, y + g.sub.1, y + h - 1);
}
