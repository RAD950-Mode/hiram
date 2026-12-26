//! Drawing for a landscape screen (the RM-08's 320 x 240): a list at the left as wide as the RT-950's screen, so
//! every row's name and value fit as they do there, and the selected row's detail (its help and menu path) in a
//! column at the right. Only landscape code calls these; every one is generic or `#[inline(always)]`, so the
//! RT-950's build has none of it.

use super::groups::Help;
use super::shared::*;
use crate::App;
use ferrite_ui::assets::{UI_16, UI_16B, UI_18B};
use ferrite_ui::fonts::*;
use ferrite_ui::font4::Font4;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, Row};

/// The list's width (a list page that isn't a menu: the channel browser's zones, an editor's rows): its help column
/// beside it (the menus have theirs on one line under the rows).
pub(crate) const LIST_W: i32 = 220;
/// The detail column: from here to the screen's right edge.
pub(crate) const SIDE_X: i32 = LIST_W + 4;
pub(crate) const SIDE_W: i32 = W - SIDE_X - 8; // (88 px, inside the 8 px margin, DISP-2)
/// The content area: under the status bar to the hint bar.
pub(crate) const TOP: i32 = w::SBAR_H + 2;
pub(crate) const BOTTOM: i32 = w::HINT_Y;

/// A list row as [`w::list_row`] draws it, in the list's column (x 0 to `wd`): number, name with the not-default
/// dot, value at the right; the selected row blue.
#[inline(always)]
pub(crate) fn row(lcd: &mut impl Panel, y: i32, h: i32, wd: i32, r: &Row, big: bool) {
    row_at(lcd, 0, y, h, wd, r, big);
}

/// [`row`] in a column from x0.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn row_at(lcd: &mut impl Panel, x0: i32, y: i32, h: i32, wd: i32, r: &Row, big: bool) {
    ferrite_ui::canvas::banded(lcd, x0, y, wd, h, BG, |lcd| {
        // the column's own coordinates: x from x0, the value against x0 + wd - 8
        let wd = x0 + wd;
        let bg = if r.selected { BLUE } else { BG };
        let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (if r.grey { DIM } else { TEXT }, SUB) };
        let nf: &'static Font4 = if big { &MENU } else { &BODY };
        let base = y + h / 2 + if big { MENU_MID } else { BODY_MID };
        lcd.fill(x0, y, wd - x0, h, bg);
        let x = if let Some(n) = r.num {
            // (from 4 px in: a bold 18 px digit stays inside the 8 px margin)
            w::field(lcd, x0 + 4, 21, y, y + h, base, &[b'0' + n % 10], &w::st(nf, sub, bg, Align::Center));
            x0 + 25
        } else {
            x0 + 8
        };
        let name = w::fit_name(r.name, nf, wd - 8 - x - if r.value.is_empty() { 8 } else { 3 * BODY_ADV + 8 });
        let nw = lcd.text4_rows(x, base, name, nf, fg, bg, y, y + h);
        let x = x + nw;
        let value = w::fit_name(r.value, nf, wd - 8 - x - if r.dot { 18 } else { 8 });
        let vw = text4_width(value, nf);
        if r.dot {
            lcd.fill_r(x + 4, base - 8, 7, 7, 3, if r.selected { BLUE_FG } else { AMBER });
        }
        lcd.text4_rows(wd - 8 - vw, base, value, nf, sub, bg, y, y + h);
    });
}

/// The detail column's help (MENU-15 at the side): the path on top in SUB, the help wrapped under it, from `y`
/// to the hint bar, with a rule at its left.
#[inline(always)]
pub(crate) fn side_help(lcd: &mut impl Panel, y: i32, text: &[u8], path: &[u8]) {
    ferrite_ui::canvas::banded(lcd, LIST_W, y, W - LIST_W, BOTTOM - y, BG, |lcd| {
        // the menus' column ([`menu_side`]): the path in bold, the help in 16 px, what it doesn't hold left out
        lcd.fill(LIST_W + 1, y + 3, 1, BOTTOM - y - 6, LINE);
        let mut base = y + 17;
        if !path.is_empty() {
            // "MENU 0 7 1 2": MENU over the digits when it doesn't fit on one line
            if text4_width(path, &BODY_B) <= SIDE_W {
                lcd.text4(SIDE_X, base, path, &BODY_B, SUB, BG);
            } else if let Some(sp) = path.iter().position(|&c| c == b' ') {
                lcd.text4(SIDE_X, base, &path[..sp], &BODY_B, SUB, BG);
                base += BODY_STEP;
                lcd.text4(SIDE_X, base, w::fit(&path[sp + 1..], &BODY_B, SIDE_W), &BODY_B, SUB, BG);
            }
            base += 26;
        }
        let lines = (BOTTOM - 2 - (base - BODY_ASC)) / BODY_STEP;
        let text = help_fit(text, &BODY, SIDE_W, lines);
        w::wrap(lcd, SIDE_X, SIDE_W, base - BODY_ASC, BOTTOM - 2, base, BODY_STEP, text.as_bytes(), &BODY, TEXT, BG);
    });
}

impl App {
    /// [`App::menu_row`] in the list's column.
    #[inline(always)]
    pub(crate) fn land_row(&mut self, lcd: &mut impl Panel, i: usize, y: i32, h: i32, r: &Row, big: bool) {
        if self.dirty(R_ROW + i, Mix::new().h(&r.num).h(&r.name).h(&r.value).h(&r.dot).h(&r.selected).h(&r.grey).get()) {
            row(lcd, y, h, LIST_W, r, big);
        }
    }

    /// [`App::list_row`] in a column from x0, `wd` wide.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(crate) fn land_row_at(&mut self, lcd: &mut impl Panel, i: usize, x0: i32, wd: i32, y: i32, h: i32, r: &Row) {
        if self.dirty(R_ROW + i, Mix::new().h(&r.num).h(&r.name).h(&r.value).h(&r.dot).h(&r.selected).h(&r.grey).h(&y).get()) {
            row_at(lcd, x0, y, h, wd, r, false);
        }
    }

    /// [`App::row1`] (a list page's one-line row, 12 px) in the list's column, `h` tall from y.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(crate) fn land_row1(&mut self, lcd: &mut impl Panel, i: usize, y: i32, h: i32, name: &[u8], value: &[u8], dot: bool, selected: bool, grey: bool) {
        let r = Row { num: None, name, value, dot, selected, grey };
        self.land_row(lcd, i, y, h, &r, false);
    }

    /// [`App::help_note`] in the detail column, from `y`.
    #[inline(always)]
    pub(crate) fn land_help(&mut self, lcd: &mut impl Panel, y: i32, help: Help, path: &[u8]) {
        let m = match help {
            Help::Note(t) => Mix::new().h(&1u8).h(&t.map_or(0xFFFF, |t| t.0)),
            Help::Why(w) => Mix::new().h(&2u8).h(w),
        };
        if self.dirty(R_HELP, m.h(&path).h(&y).get()) {
            side_help(lcd, y, help.load().as_bytes(), path);
        }
    }
}

/// A label + value row in a column from x, `wd` wide (the Status page's style, [`w::KV_STATUS`]): the label in SUB
/// at the left, the value against the right in `vc`, a line under; white on blue when selected. The value is fitted
/// to the room the label leaves.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn kv_in(lcd: &mut impl Panel, x: i32, wd: i32, y: i32, h: i32, label: &[u8], value: &[u8], vc: u16, sel: bool) {
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        let bg = if sel { BLUE } else { BG };
        let (lc, vc) = if sel { (BLUE_FG, BLUE_FG) } else { (SUB, vc) };
        lcd.fill(x, y, wd, h - 1, bg);
        let base = y + (h - 1) / 2 + BODY_MID; // centred over the rule: descenders clear of it
        let lw = lcd.text4_rows(x + 6, base, w::fit(label, &BODY, wd - 12), &BODY, lc, bg, y, y + h - 1);
        let v = w::fit(value, &BODY, wd - 12 - lw - 8);
        lcd.text4_rows(x + wd - 6 - text4_width(v, &BODY), base, v, &BODY, vc, bg, y, y + h - 1);
        lcd.fill(x, y + h - 1, wd, 1, LINE);
    });
}

/// A choice in a rounded box from x, `wd` wide: name at the left, a note at the right; the chosen one blue-edged
/// (setup's choices, in a column).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn choice_in(lcd: &mut impl Panel, x: i32, wd: i32, y: i32, h: i32, name: &[u8], note: &[u8], sel: bool) {
    let (bg, edge) = if sel { (FOCUS, BLUE) } else { (BG, LINE) };
    ferrite_ui::canvas::banded(lcd, x, y - 1, wd, h + 2, BG, |lcd| {
        lcd.fill_r(x, y, wd, h, 1, bg);
        lcd.frame_r(x, y, wd, h, 1, edge);
        let base = y + h / 2 + BODY_MID - LARGE as i32; // a descender clear of the frame
        let nw = lcd.text4_rows(x + 7, base, w::fit(name, &BODY, wd - 14), &BODY, TEXT, bg, y + 1, y + h - 1);
        let n = w::fit(note, &BODY, wd - 14 - nw - 8);
        lcd.text4_rows(x + wd - 7 - text4_width(n, &BODY), base, n, &BODY, SUB, bg, y + 1, y + h - 1);
    });
}

/// [`kv_in`]'s row in a column, on two lines when label and value don't fit on one: the label, then the value
/// under it against the right, on a third what is left of it (a position's longitude). The row is [`kv2_h`] tall.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn kv2_in(lcd: &mut impl Panel, x: i32, wd: i32, y: i32, h: i32, h2: i32, label: &[u8], value: &[u8], vc: u16) {
    let all = kv2_h(wd, h, h2, label, value);
    if all == h {
        return kv_in(lcd, x, wd, y, h, label, value, vc, false);
    }
    ferrite_ui::canvas::banded(lcd, x, y, wd, all, BG, |lcd| {
        // each line kept to its own rows, so the second never paints over the first's descenders
        let (base, mid) = (y + h / 2 + BODY_MID, y + h - 1);
        lcd.text4_rows(x + 6, base, w::fit(label, &BODY, wd - 12), &BODY, SUB, BG, y, mid);
        let v = fit_whole(value, &BODY, wd - 12);
        lcd.text4_rows(x + wd - 6 - text4_width(v, &BODY), base + h2 - h, v, &BODY, vc, BG, mid, y + h2 - 1);
        if all > h2 {
            let v = fit_whole(value[v.len()..].trim_ascii_start(), &BODY, wd - 12);
            lcd.text4_rows(x + wd - 6 - text4_width(v, &BODY), base + 2 * (h2 - h), v, &BODY, vc, BG, y + h2 - 1, y + all - 1);
        }
        lcd.fill(x, y + all - 1, wd, 1, LINE);
    });
}

/// [`kv2_in`]'s row height: `h`, `h2` with the value under the label, or a line more.
fn kv2_h(wd: i32, h: i32, h2: i32, label: &[u8], value: &[u8]) -> i32 {
    let v = text4_width(value, &BODY);
    if text4_width(label, &BODY) + 8 + v <= wd - 12 {
        h
    } else if v <= wd - 12 {
        h2
    } else {
        2 * h2 - h
    }
}

impl App {
    /// A table without a selection ([`App::table`]) in a column from x, `wd` wide: each row on one line, `h` tall, or
    /// on two, `h2`, or three when its value doesn't fit beside its label. Returns where the next row would start.
    /// The rows end above `bottom`: a row that would run past it is left out on purpose,
    /// with every row after it (a page with more rows than the 16 px text holds keeps its first ones); with `some`, a
    /// later one that fits still shows.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(crate) fn table_upto<C>(&mut self, lcd: &mut impl Panel, t: &super::table::Table<C>, live: &ferrite_core::msg::LiveAll, dev: &ferrite_core::msg::Device, cx: &C, x: i32, wd: i32, h2: i32, bottom: i32, some: bool) -> i32 {
        let mut b = ferrite_ui::text::Buf::<40>::new();
        let mut y = t.y as i32;
        for (i, (label, f)) in t.rows.iter().enumerate() {
            b.clear();
            let c = f(&super::table::Ctx { app: self, live, dev, x: cx }, &mut b);
            if some && b.as_bytes() == b"-" {
                self.forget(R_ROW + i, 1); // (another may take its place)
                continue; // `some`: a row with nothing to say is left out
            }
            let mut rh = kv2_h(wd, t.h as i32, h2, label.as_bytes(), b.as_bytes());
            if some && y + rh > bottom {
                // the end of the page: the row's first part alone ("2 min ago" of "2 min ago · 6 times"), or a later row
                let s = b;
                if let Some(i) = s.as_bytes().windows(2).position(|c| c == "\u{b7}".as_bytes()) {
                    b.set(s.as_bytes()[..i].trim_ascii_end());
                    rh = kv2_h(wd, t.h as i32, h2, label.as_bytes(), b.as_bytes());
                }
                if y + rh > bottom {
                    self.forget(R_ROW + i, 1);
                    continue;
                }
            }
            if y + rh > bottom {
                break;
            }
            let key = Mix::new().h(&label).h(&b.as_bytes()).h(&c).h(&y).get();
            if self.dirty(R_ROW + i, key) {
                kv2_in(lcd, x, wd, y, t.h as i32, h2, label.as_bytes(), b.as_bytes(), c);
            }
            y += rh;
        }
        // rows that end higher than last time clear what the old ones left below (DISP-31)
        let was = self.drawn.table_end as i32;
        if was > y {
            lcd.fill(x, y, wd, was.min(BOTTOM) - y, BG);
        }
        self.drawn.table_end = y as i16;
        y
    }
}

/// A note in a SURFACE box in a column from x, `wd` wide, from y to the hint bar at most: the text wrapped.
#[inline(always)]
pub(crate) fn note_in(lcd: &mut impl Panel, x: i32, wd: i32, y: i32, text: &[u8]) {
    ferrite_ui::canvas::banded(lcd, x, y, wd, BOTTOM - 2 - y, BG, |lcd| {
        lcd.fill_r(x, y, wd, BOTTOM - 2 - y, 2, SURFACE);
        let text = help_fit(text, &BODY, wd - 12, (BOTTOM - 5 - (y + 3)) / BODY_STEP);
        // (a text of one line in the middle of a low box)
        let one = BOTTOM - 2 - y < 40 && text4_width(text.as_bytes(), &BODY) <= wd - 12;
        let base = if one { y + (BOTTOM - 2 - y) / 2 + BODY_MID } else { y + 3 + BODY_ASC };
        w::wrap(lcd, x + 6, wd - 12, y + 3, BOTTOM - 5, base, BODY_STEP, text.as_bytes(), &BODY, TEXT, SURFACE);
    });
}

// The RM-08's menus and settings lists (one pattern for all of them): five 33 px rows across the screen in 18 px
// bold, the value in 16 px at the right, the list scrolling one row at a time with the row after the selection in
// sight (the one before it going up), a scroll cue at the list's right edge; under the rows a divider and the
// selected row's help on one line with its MENU number (the user's pick of three, Dec 8, 2026).

/// The menu list's width (the screen's: no pane beside it, the user's pick of Dec 8, 2026); its rows' height and
/// how many show above the help line ([`menu_foot`]).
pub(crate) const M_LIST_W: i32 = W;
/// The scroll cue's column at the list's right, wide enough that the cue is 7 px in from the panel's edge (5 px
/// are behind the bezel).
pub(crate) const M_CUE: i32 = 11;
pub(crate) const M_ROW_H: i32 = 33;
pub(crate) const M_ROWS: usize = 5;

/// The first row shown with `sel` selected of `n`, `shown` at a time: the selection is never in the last row
/// while a row follows it, nor in the first while one comes before (the list moves a row a step, and a list as long
/// as the page never moves).
#[inline(always)]
pub(crate) fn menu_top(sel: usize, n: usize, shown: usize) -> usize {
    if sel >= n {
        return 0; // nothing in the list selected (a header above it is)
    }
    (sel + 2).saturating_sub(shown).min(n.saturating_sub(shown))
}

/// The room a menu row's name and value share: from the number's column to the cue's.
const M_ROOM: i32 = M_LIST_W - M_CUE - 8 - M_NAME_X;
const M_NAME_X: i32 = 26;

/// A menu row's name and value as they fit: both (the value in 16 px); a short value whole beside the
/// name's start; else the whole name with the value's start where five characters fit, else the name alone. The value's font, and
/// whether the value isn't whole (the help column shows the selected row's).
#[inline(always)]
pub(crate) fn menu_fit<'a>(name: &'a [u8], value: &'a [u8], dot: bool) -> (&'a [u8], &'a [u8], &'static Font4, bool) {
    let room = M_ROOM - if dot { 14 } else { 0 };
    let nw = text4_width(name, &UI_18B);
    if value.is_empty() {
        return (w::fit(name, &UI_18B, room), value, &UI_16, false);
    }
    if nw + 8 + text4_width(value, &UI_16) <= room {
        return (name, value, &UI_16, false);
    }
    // a short value (a state: On, None, 12.5k) whole beside the name's first eight characters or more
    let vw = text4_width(value, &UI_16);
    if vw <= 7 * 10 && room - vw - 8 >= 8 * 11 {
        return (w::fit(name, &UI_18B, room - vw - 8), value, &UI_16, false);
    }
    // the value's start where five characters of it fit beside the whole name (a greyed row's reason)
    if room - nw - 8 >= 5 * 10 {
        return (name, w::fit(value, &UI_16, room - nw - 8), &UI_16, true);
    }
    (w::fit(name, &UI_18B, room), b"", &UI_16, true)
}

/// A menu row as the RM-08 draws it: number, name (18 px bold), the not-default dot, the value at the right in 16 px
/// (where it doesn't fit, the help column shows it); the selected row blue, a line under
/// the others.
#[inline(always)]
pub(crate) fn menu_row(lcd: &mut impl Panel, y: i32, h: i32, r: &Row) {
    ferrite_ui::canvas::banded(lcd, 0, y, M_LIST_W - M_CUE, h, BG, |lcd| {
        const WD: i32 = M_LIST_W - M_CUE;
        let bg = if r.selected { BLUE } else { BG };
        let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (if r.grey { DIM } else { TEXT }, SUB) };
        lcd.fill(0, y, WD, h, bg);
        if !r.selected {
            lcd.fill(0, y + h - 1, WD, 1, LINE);
        }
        let base = y + h / 2 + 7;
        let (y0, y1) = (y + 1, y + h - 1);
        let x = match r.num {
            Some(n) => {
                w::field(lcd, 3, M_NAME_X - 4, y0, y1, base, &[b'0' + n % 10], &w::st(&UI_16, sub, bg, Align::Center));
                M_NAME_X
            }
            None => 10,
        };
        let (name, value, vf, _) = menu_fit(r.name, r.value, r.dot);
        let nw = lcd.text4_rows(x, base, name, &UI_18B, fg, bg, y0, y1);
        if r.dot {
            lcd.fill_r(x + nw + 5, base - 9, 7, 7, 3, if r.selected { BLUE_FG } else { AMBER });
        }
        let vw = text4_width(value, vf);
        lcd.text4_rows(WD - 8 - vw, base, value, vf, sub, bg, y0, y1);
    });
}

/// The selected row's help under the list (`y` is the list's top: the line sits under its rows); see [`menu_foot`].
#[inline(always)]
pub(crate) fn menu_side(lcd: &mut impl Panel, _y: i32, text: &[u8], path: &[u8], value: &[u8]) {
    menu_foot(lcd, text, path, value)
}


/// The help line under the menu's rows: a divider along its top (the user, Dec 8, 2026), then on a SURFACE strip the
/// selected row's help (its value instead, in blue, where the row had no room for it) ending at its last whole word,
/// its MENU number at the right.
#[inline(always)]
fn menu_foot(lcd: &mut impl Panel, text: &[u8], path: &[u8], value: &[u8]) {
    const Y: i32 = w::SBAR_H + M_ROW_H * M_ROWS as i32 + 1;
    ferrite_ui::canvas::banded(lcd, 0, Y, W, BOTTOM - Y, BG, |lcd| {
        lcd.fill(0, Y, W, BOTTOM - Y, SURFACE);
        // the divider between the list and its help line (the user, Dec 8, 2026)
        lcd.fill(0, Y, W, 2, DIM);
        let pw = text4_width(path, &BODY_B);
        let base = Y + (BOTTOM - Y) / 2 + BODY_MID;
        lcd.text4_rows(W - 8 - pw, base, path, &UI_16B, SUB, SURFACE, Y, BOTTOM);
        let t = if value.is_empty() { text } else { value };
        let room = W - 24 - pw;
        let t = help_fit(t, &UI_16, room, 1);
        lcd.text4_rows(8, base, t.as_bytes(), &UI_16, if value.is_empty() { TEXT } else { BLUE }, SURFACE, Y, BOTTOM);
    });
}

/// As much of `s` as `wd` holds in whole words: a value never ends in half a frequency or half a bearing. A number
/// that doesn't fit takes the word before it along ("last 118.950" goes whole); a first word too long for the line
/// is cut (a name), or left out (a frequency).
pub(crate) fn fit_whole<'a>(s: &'a [u8], f: &Font4, wd: i32) -> &'a [u8] {
    let cut = w::start_of(s, f, wd);
    if cut.len() == s.len() {
        return s;
    }
    const DOT: &[u8] = "\u{b7}".as_bytes();
    let number = |i: usize| s[i..].split(|&c| c == b' ').next().unwrap_or_default().windows(2).any(|c| c[0].is_ascii_digit() && c[1] == b'.');
    let mut end = match (s.get(cut.len()), cut.iter().rposition(|&c| c == b' ')) {
        (Some(b' '), _) => cut.len(),
        (_, Some(i)) => {
            // the number's own label goes with it, back to the dot before them
            let dot = cut[..i].windows(2).rposition(|c| c == DOT);
            if number(i + 1) { dot.map_or(i, |d| if d + 2 == i { i } else { d }) } else { i }
        }
        _ => return if number(0) { b"" } else { cut },
    };
    while let [head @ .., b' '] = &s[..end] {
        end = head.len();
        if head.ends_with(DOT) {
            end -= DOT.len();
        }
    }
    s[..end].strip_suffix(DOT).unwrap_or(&s[..end]).trim_ascii_end()
}

/// What of a help text shows in `lines` lines of `wd` px: all of it; else its sentences that fit whole; else its
/// first words and "..." (a text that stopped in the middle of a sentence read as broken).
pub(crate) fn help_fit(text: &[u8], f: &Font4, wd: i32, lines: i32) -> Buf<160> {
    let t = wrap_start(text, f, wd, lines); // (a cut on purpose, and seen as one: no check)
    if t.len() >= text.len() {
        return Buf::from(t);
    }
    let full = |i: usize| matches!(t[i], b'.' | b';') && text.get(i + 1).is_none_or(|&c| c == b' ');
    if let Some(i) = (0..t.len()).rev().find(|&i| full(i)) {
        return Buf::from(if t[i] == b';' { &t[..i] } else { &t[..i + 1] });
    }
    let mut end = t.len();
    loop {
        while let [head @ .., b',' | b':' | b'(' | b' '] = &t[..end] {
            end = head.len();
        }
        let mut b = Buf::<160>::from(&t[..end.min(157)]);
        b.push(b"...");
        let Some(sp) = t[..end].iter().rposition(|&c| c == b' ') else { return b };
        // (its last word with the dots on one line: a narrow column cut "refused...")
        let last = b.as_bytes().rsplit(|&c| c == b' ').next().unwrap_or(b"");
        if text4_width(last, f) <= wd && wrap_start(b.as_bytes(), f, wd, lines).len() >= b.len() {
            w::clip_note(|| ("fitted", text, wd * lines, text4_width(text, f))); // (the survey lists it)
            return b;
        }
        end = sp;
    }
}

/// The lines `text` wraps to at `wd` breaking only at spaces; None where a word is wider than the line.
pub(crate) fn word_lines(text: &[u8], f: &Font4, wd: i32) -> Option<i32> {
    let (mut n, mut line) = (0, 0);
    let space = text4_width(b" ", f);
    for word in text.split(|&c| c == b' ').filter(|w| !w.is_empty()) {
        let ww = text4_width(word, f);
        if ww > wd {
            return None;
        }
        if line > 0 && line + space + ww <= wd {
            line += space + ww;
        } else {
            n += 1;
            line = ww;
        }
    }
    Some(n)
}

/// One of a menu row's parts: number, name, value, the not-default dot, greyed.
pub(crate) type MenuItem = (Option<u8>, Buf<32>, Buf<24>, bool, bool);

impl App {
    /// The RM-08's menu list from `y`: [`M_ROWS`] of `n` rows (`shown` fewer under a header of the screen's own), the
    /// window around `sel`, each row drawn when what it shows changed; the scroll cue at the list's right edge.
    #[inline(always)]
    /// Returns the selected row's value where its row has no room for it (the help column shows it).
    pub(crate) fn menu_list(&mut self, lcd: &mut impl Panel, y: i32, shown: usize, n: usize, sel: usize, mut item: impl FnMut(&App, usize) -> MenuItem) -> Buf<24> {
        let top = menu_top(sel, n, shown);
        let mut gone = Buf::<24>::new();
        for j in 0..shown {
            let i = top + j;
            let ry = y + M_ROW_H * j as i32;
            if i >= n {
                if self.dirty(R_ROW + j, 1) {
                    lcd.fill(0, ry, M_LIST_W - M_CUE, M_ROW_H, BG);
                }
                continue;
            }
            let (num, name, value, dot, grey) = item(self, i);
            if i == sel && menu_fit(name.as_bytes(), value.as_bytes(), dot).3 {
                gone = value;
            }
            let k = Mix::new().h(&(num, name, value)).h(&(dot, grey, i == sel)).get() | 2;
            if self.dirty(R_ROW + j, k) {
                let r = Row { num, name: name.as_bytes(), value: value.as_bytes(), dot, selected: i == sel, grey };
                menu_row(lcd, ry, M_ROW_H, &r);
            }
        }
        // the cue: a 3 px track down the list's right edge, its thumb where the page is
        let more = n > shown;
        if self.dirty(R_SCROLL, Mix::new().h(&(more, top, n)).h(&(shown, y)).get() | 1) {
            let (x, h) = (M_LIST_W - M_CUE + 2, M_ROW_H * shown as i32);
            lcd.fill(M_LIST_W - M_CUE, y, M_CUE, h, BG);
            if more {
                let _cue = w::overlap_ok(); // the thumb on its track
                lcd.fill(x, y + 2, 2, h - 4, LINE);
                let th = ((h - 4) * shown as i32 / n as i32).max(12);
                let ty = y + 2 + (h - 4 - th) * top as i32 / (n - shown) as i32;
                lcd.fill(x - 1, ty, 3, th, SUB);
            }
        }
        gone
    }

    /// [`App::land_help`] in the RM-08's menu column.
    #[inline(always)]
    pub(crate) fn menu_help(&mut self, lcd: &mut impl Panel, y: i32, help: Help, path: &[u8], value: &[u8]) {
        let m = match help {
            Help::Note(t) => Mix::new().h(&1u8).h(&t.map_or(0xFFFF, |t| t.0)),
            Help::Why(w) => Mix::new().h(&2u8).h(w),
        };
        if self.dirty(R_HELP, m.h(&path).h(&y).h(&value).get()) {
            menu_side(lcd, y, help.load().as_bytes(), path, value);
        }
    }

    /// [`App::menu_help`] with a text of the screen's own.
    #[inline(always)]
    pub(crate) fn menu_help_text(&mut self, lcd: &mut impl Panel, y: i32, text: &[u8], path: &[u8], value: &[u8]) {
        if self.dirty(R_HELP, Mix::new().h(&text).h(&path).h(&y).h(&value).get()) {
            menu_side(lcd, y, text, path, value);
        }
    }
}

/// `s` as a menu row's name.
#[inline(always)]
pub(crate) fn nm(s: &[u8]) -> Buf<32> {
    Buf::from(&s[..s.len().min(32)])
}

/// `s` as a menu row's value.
#[inline(always)]
pub(crate) fn val(s: &[u8]) -> Buf<24> {
    Buf::from(&s[..s.len().min(24)])
}

/// [`wrap_start`] for a text of ours: host tests fail where it leaves something out (a help text is written to its room).
pub(crate) fn wrap_prefix<'a>(text: &'a [u8], f: &Font4, wd: i32, lines: i32) -> &'a [u8] {
    let t = wrap_start(text, f, wd, lines);
    if t.len() < text.trim_ascii_end().len() {
        w::clip_note(|| ("ended", text, wd * lines, text4_width(text, f)));
    }
    t
}

/// The start of `text` that [`w::wrap`] puts in `lines` lines of `wd` px, after the last whole line.
pub(crate) fn wrap_start<'a>(text: &'a [u8], f: &Font4, wd: i32, lines: i32) -> &'a [u8] {
    let mut rest = text;
    for _ in 0..lines.max(0) {
        if rest.is_empty() {
            return text;
        }
        let mut cut = rest.len();
        if text4_width(rest, f) > wd {
            cut = 0;
            for (i, &c) in rest.iter().enumerate() {
                if c == b' ' && text4_width(&rest[..i], f) <= wd {
                    cut = i;
                }
            }
            if cut == 0 {
                cut = w::start_of(rest, f, wd).len();
            }
        }
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
    }
    let end = text.len() - rest.len();
    let mut out = &text[..end];
    while let [head @ .., b' '] = out {
        out = head;
    }
    out
}
