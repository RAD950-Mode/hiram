//! The help pages' drawing on the RM-08 (`ui-rm08`): the key card in two columns on the landscape screen, the 16 px rows, the manual's QR code at the left with the address beside it; Ferrite XL's too until it has its own (build.rs, FALLBACK).

use crate::screens::help::*;
use ferrite_ui::font4::Font4;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::qr::{MANUAL_URL, QR_SIZE};
use ferrite_ui::widgets as w;

/// Where the action column starts; keys are drawn in bold from x = 8, as in the hint bar.
pub(crate) const ACTION_X: i32 = if W > ferrite_ui::panel::H { 120 } else { 80 }; // the RM-08's key names are longer ("Hold mic EXIT")
/// The action column's width (to an 8 px right margin).
pub(crate) const ACTION_W: i32 = W - 8 - ACTION_X;

/// One key | action line at baseline `b`, or a section heading when the key is empty.
fn row(lcd: &mut impl Panel, b: i32, (key, action): Row) {
    if key.is_empty() {
        w::field(lcd, 8, W - 16, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&BODY_B, BLUE, BG, Align::Left) });
        return;
    }
    w::key_label(lcd, 8, b, key, "", BG, true);
    w::field(lcd, ACTION_X, ACTION_W, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
}

/// Landscape: the rows in two columns, each a key and its action (fitted to the column: the RT-950's key card is
/// wider than half the screen).
pub(crate) const COL_W: i32 = (W - 4) / 2;

#[inline(always)]
fn rows_land(lcd: &mut impl Panel, head: &[u8], rows: impl Iterator<Item = Row> + Clone, h: i32) {
    let mut top = 37;
    if !head.is_empty() {
        w::field(lcd, 8, W - 16, 22, 40, 36, head, const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, W, 1, LINE);
        top = 58;
    }
    let n = rows.clone().count() as i32;
    let per = (n + 1) / 2;
    let kcs = land_keys(lcd, rows.clone());
    for (i, (key, action)) in rows.enumerate() {
        let (c, r) = (i as i32 / per, i as i32 % per);
        let (x, b) = (4 + c * COL_W, top + r * h);
        let kc = (kcs[c.min(1) as usize]).max(w::key_label(lcd, 0, 0, key, "", BG, false)) + 12;
        if b + 4 > w::HINT_Y {
            break;
        }
        if key.is_empty() {
            w::field(lcd, x + 4, COL_W - 8, b - 13, b + 4, b, w::fit(action.as_bytes(), &BODY_B, COL_W - 8), const { &w::st(&BODY_B, BLUE, BG, Align::Left) });
            continue;
        }
        w::key_label(lcd, x + 4, b, key, "", BG, true);
        w::field(lcd, x + 4 + kc, COL_W - kc - 8, b - 13, b + 4, b, w::fit(action.as_bytes(), &BODY, COL_W - kc - 8), &w::st(&BODY, SUB, BG, Align::Left));
    }
    lcd.fill(4 + COL_W - 2, 24, 1, w::HINT_Y - 28, LINE);
}

/// A page of rows from the top of the content area, `h` px apart, with an optional heading line.
pub(super) fn rows(lcd: &mut impl Panel, head: &[u8], rows: impl Iterator<Item = Row> + Clone, h: i32) {
    if const { W > H } {
        return rows_land(lcd, head, rows, h);
    }
    let mut b = 37;
    if !head.is_empty() {
        w::field(lcd, 8, W - 16, 22, 40, 36, head, const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, W, 1, LINE);
        b = 58;
    }
    for r in rows {
        if w::SHORT && b + 4 > w::HINT_Y {
            break; // a short screen: the rows that would run into the hint bar are left out
        }
        row(lcd, b, r);
        b += h;
    }
}

/// Where the QR code is drawn: x, y and the pixels a module. Centred with the address under it; on a landscape
/// screen at the left with the address beside it, 5 px a module.
pub(crate) const QR_AT: (i32, i32, i32) = if const { W > H } {
    // (4 px a module: the 16 px heading and address beside it)
    (4, 30, 4)
} else {
    // 5 px a module, smaller when the code, its gap and the two lines under it wouldn't fit above the hint bar
    const SCALE: i32 = { let s = (w::HINT_Y - 30 - 8 - 36) / (QR_SIZE + 8); if s < 5 { s } else { 5 } };
    ((W - (QR_SIZE + 8) * SCALE) / 2, 30, SCALE)
};

/// HELP-2: the QR code, centred, and the address under it.
pub(super) fn manual(lcd: &mut impl Panel) {
    const SCALE: i32 = QR_AT.2;
    let side = (QR_SIZE + 8) * SCALE;
    let y = QR_AT.1;
    w::manual_qr(lcd, QR_AT.0, y, SCALE);
    if const { W > H } {
        // beside the code: the heading, then the address on three lines at its slashes
        let x = QR_AT.0 + side + 8;
        w::field(lcd, x, W - 8 - x, 60, 77, 73, b"The full manual", const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        let u = MANUAL_URL.as_bytes();
        let a = u.iter().position(|&c| c == b'/').map_or(0, |i| i + 2).min(u.len());
        let b = u[a..].iter().position(|&c| c == b'/').map_or(u.len(), |i| a + i);
        for (i, part) in [&u[..a], &u[a..b], &u[b..]].into_iter().enumerate() {
            let t = 100 + 16 * i as i32 + 3 * LARGE as i32 * i as i32;
            w::field(lcd, x, W - 8 - x, t - 13, t + 3, t, part, const { &w::st(&BODY, SUB, BG, Align::Left) });
        }
        return;
    }
    let t = y + side + 8;
    w::field(lcd, 8, W - 16, t, t + 17, t + 13, "The full manual".as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Center) });
    w::field(lcd, 8, W - 16, t + 18, t + 35, t + 31, MANUAL_URL.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
}

/// Landscape: the widest key that sets where its column's actions start.
const KEY_CAP: i32 = 40; // five characters: "Knob ▲▼" and "+ Knob" push their own

/// Landscape: where each column's actions start, after its widest key: the actions keep what room the column has,
/// and a key wider than [`KEY_CAP`] pushes only its own action along.
#[inline(always)]
pub(crate) fn land_keys(lcd: &mut impl Panel, rows: impl Iterator<Item = Row> + Clone) -> [i32; 2] {
    let per = (rows.clone().count() as i32 + 1) / 2;
    let mut kcs = [0; 2];
    for (i, r) in rows.enumerate() {
        let kw = if r.0.is_empty() { 0 } else { w::key_label(lcd, 0, 0, r.0, "", BG, false) };
        let c = (i as i32 / per).min(1) as usize;
        if kw <= KEY_CAP {
            kcs[c] = kcs[c].max(kw);
        }
    }
    kcs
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

/// The cards take pages, as Ferrite XL's do (`screens::help::SPLIT`): on one, the rows past the hint bar couldn't
/// be reached.
pub(super) const SPLIT: bool = true;
/// The lines' pitch, a row's gap under its last line, and where a page's lines start and must end.
const STEP: i32 = BODY_STEP;
const GAP: i32 = 3;
const TOP: i32 = w::SBAR_H + 4;
const END: i32 = w::HINT_Y - 4 - STEP;
/// The page counter's line ("1/3", right-aligned), under the rows.
const COUNT_Y: i32 = w::HINT_Y - 2 - STEP;

/// How many lines `s` takes wrapped in `wd` px of font `f` (as `w::wrap` breaks it).
fn lines(s: &[u8], wd: i32, f: &Font4) -> i32 {
    let (mut rest, mut n) = (s, 0);
    while !rest.is_empty() {
        let mut cut = rest.len();
        if text4_width(rest, f) > wd {
            cut = 0;
            for (i, &c) in rest.iter().enumerate() {
                if c == b' ' && text4_width(&rest[..i], f) <= wd {
                    cut = i;
                }
            }
            if cut == 0 {
                cut = w::fit(rest, f, wd).len().max(1);
            }
        }
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        n += 1;
    }
    n.max(1)
}

/// A row's height: a heading's one line, a key's action its wrapped lines; and the gap under it.
fn row_h((key, action): Row) -> i32 {
    let n = if key.is_empty() { lines(action.as_bytes(), W - 16, &BODY_B) } else { lines(action.as_bytes(), ACTION_W, &BODY) };
    n * STEP + GAP
}

/// Where each page starts: the first row of part `part` (rows.len() past the last), by filling pages in order; the
/// heading (MENU numbers') takes its line on every page.
fn part_start(head: &[u8], rows: &[Row], part: u8) -> usize {
    let top = if head.is_empty() { TOP } else { TOP + STEP + GAP + 2 };
    let (mut i, mut p) = (0, 0);
    while p < part && i < rows.len() {
        let mut y = top;
        let first = i;
        while i < rows.len() && (y + row_h(rows[i]) - GAP <= END || i == first) {
            y += row_h(rows[i]);
            i += 1;
        }
        // a heading never ends a page
        if i < rows.len() && i > first + 1 && rows[i - 1].0.is_empty() {
            i -= 1;
        }
        p += 1;
    }
    i
}

/// How many pages a card takes.
pub(super) fn parts(head: &[u8], rows: &[Row]) -> u8 {
    let mut n = 1;
    while n < 8 && part_start(head, rows, n) < rows.len() {
        n += 1;
    }
    n
}

/// Page `part` of a card: its heading, then its rows from the top, the key in bold, the action wrapped beside it.
pub(super) fn rows_part(lcd: &mut impl Panel, head: &[u8], rows: &[Row], part: u8) {
    let mut y = TOP;
    if !head.is_empty() {
        w::field(lcd, 8, W - 16, y, y + STEP, y + BODY_ASC - 1, head, const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        lcd.fill(0, y + STEP + 1, W, 1, LINE);
        y += STEP + GAP + 2;
    }
    let (from, to) = (part_start(head, rows, part), part_start(head, rows, part + 1));
    let n = parts(head, rows);
    if n > 1 {
        let mut c = ferrite_ui::text::Buf::<8>::new();
        let _ = ufmt::uwrite!(c, "{}/{}", part + 1, n);
        w::field(lcd, 8, W - 16, COUNT_Y, COUNT_Y + STEP, COUNT_Y + BODY_ASC - 1, c.as_bytes(), const { &w::st(&BODY, DIM, BG, Align::Right) });
    }
    for &r in &rows[from..to.max(from)] {
        let (key, action) = r;
        let base = y + BODY_ASC - 1;
        if key.is_empty() {
            w::wrap(lcd, 8, W - 16, y, y + row_h(r) - GAP, base, STEP, action.as_bytes(), &BODY_B, BLUE, BG);
        } else {
            w::key_label(lcd, 8, base, key, "", BG, true);
            w::wrap(lcd, ACTION_X, ACTION_W, y, y + row_h(r) - GAP, base, STEP, action.as_bytes(), &BODY, SUB, BG);
        }
        y += row_h(r);
    }
}
