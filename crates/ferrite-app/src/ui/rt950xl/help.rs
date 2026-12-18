//! The help pages' drawing in Ferrite XL (`ui-rt950xl`): the key cards in the 16 px text, a key in bold and its
//! action wrapped beside it, each card over as many pages as it takes (the user, Dec 16, 2026: pages rather than
//! the 12 px text, for reading and for the flash). `rows` (the 12 px card on one page) stays for the contract; the
//! help screen draws `rows_part`. The manual's QR code is the RT-950's.

use crate::screens::help::*;
use ferrite_ui::fonts::{BODY, BODY_ASC, BODY_B, BODY_STEP};
use ferrite_ui::font4::Font4;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::qr::{MANUAL_URL, QR_SIZE};
use ferrite_ui::widgets as w;

/// The 12 px card's action column, for the contract and its tests: XL draws its cards in 16 px ([`rows_part`]).
#[cfg(test)]
pub(crate) const ACTION_X: i32 = ACTION16_X;
#[cfg(test)]
pub(crate) const ACTION_W: i32 = W - 8 - ACTION_X;

/// The contract's one-page card: never drawn in XL (its cards take pages, `screens::help::render` draws
/// [`rows_part`]).
pub(super) fn rows(_lcd: &mut impl Panel, _head: &[u8], _rows: impl Iterator<Item = Row> + Clone, _h: i32) {}

/// Where [`manual`] draws the QR code: x, y and the pixels a module (the help tests find it there).
#[cfg(test)]
pub(crate) const QR_AT: (i32, i32, i32) = ((W - (QR_SIZE + 8) * 5) / 2, 30, 5);

/// HELP-2: the QR code, centred, and the address under it.
pub(super) fn manual(lcd: &mut impl Panel) {
    const SCALE: i32 = 5;
    let side = (QR_SIZE + 8) * SCALE;
    let y = 30;
    w::manual_qr(lcd, (W - side) / 2, y, SCALE);
    let t = y + side + 8;
    w::field(lcd, 8, 224, t, t + 22, t + 17, "The full manual".as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Center) });
    w::field(lcd, 8, 224, t + 22, t + 44, t + 39, MANUAL_URL.strip_prefix("https://").unwrap_or(MANUAL_URL).as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Center) });
}

/// For the help tests: a key's and an action's widths as the rows draw them (in the 16 px text).
#[cfg(test)]
pub(crate) fn key_w(key: &str) -> i32 {
    key.bytes().map(|c| if (0x18..=0x1b).contains(&c) { ferrite_ui::fonts::BODY_ADV } else { text4_width(&[c], &BODY_B) }).sum()
}
#[cfg(test)]
pub(crate) fn text_w(s: &str) -> i32 {
    text4_width(s.as_bytes(), &BODY)
}

/// Ferrite XL's cards take pages (`screens::help::SPLIT`).
pub(super) const SPLIT: bool = true;
/// The 16 px card's action column: right of the widest key ("Hold MENU", "PTT+SIDE2" in bold), to the margin.
pub(crate) const ACTION16_X: i32 = 104;
const ACTION16_W: i32 = W - 8 - ACTION16_X;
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
    let n = if key.is_empty() { lines(action.as_bytes(), W - 16, &BODY_B) } else { lines(action.as_bytes(), ACTION16_W, &BODY) };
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
            w::wrap(lcd, ACTION16_X, ACTION16_W, y, y + row_h(r) - GAP, base, STEP, action.as_bytes(), &BODY, SUB, BG);
        }
        y += row_h(r);
    }
}
