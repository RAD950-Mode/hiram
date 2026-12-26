//! Label + value pages as data: the Status page, the system pages ([`super::info`]), link status, the GPS
//! position and an APRS station. A page is a [`Table`], a `const` (in the slow flash with every unnamed constant;
//! it is read once per redraw): each row a label and a function that writes the value and returns its colour.
//! One renderer ([`App::table`]) draws any table through the one label + value drawer ([`w::kv`]), and one key
//! handler ([`key`]) moves and opens the rows of a table that has a selection. The screen's state stays its row.
//!
//! Adding a row is one line in its table.

use super::nav::Dest;
use super::shared::*;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, LiveAll};
use ferrite_ui::gfx::{Gfx, BG};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, KvStyle};
use crate::screens::geometry::table::*;

/// What a row's value is written from: the App, the Radio task's snapshot, the radio-wide state, and the
/// page's own thing `x` (a GPS fix, a station; `()` for the radio's own pages).
pub(crate) struct Ctx<'a, C> {
    pub app: &'a App,
    pub live: &'a LiveAll,
    pub dev: &'a Device,
    pub x: &'a C,
}

/// A row's value: written into the buffer, its colour returned.
pub(crate) type Val<C> = fn(&Ctx<'_, C>, &mut Buf<40>) -> u16;

/// Where OK on a row goes.
#[derive(Clone, Copy)]
pub(crate) enum Go {
    /// Nothing to set: a toast says so.
    Later,
    Open(Dest),
    /// Quick settings at this row.
    Quick(u8),
}

/// A label + value page: its rows, the first row's top, the row height and the row style.
pub(crate) struct Table<C: 'static> {
    pub rows: &'static [(&'static str, Val<C>)],
    /// What OK does on each row; empty for a page without a selection.
    pub go: &'static [Go],
    pub y: i16,
    pub h: i16,
    pub style: KvStyle,
}

impl<C> Table<C> {
    pub(crate) const fn len(&self) -> u8 {
        self.rows.len() as u8
    }
}

/// A [`Table`] with its context: what [`App::table`] draws, one body for every kind of page.
struct Rows<'a> {
    n: usize,
    y: i16,
    h: i16,
    style: &'a KvStyle,
    /// Row `i`: its value into the buffer, its label and colour.
    row: &'a dyn Fn(&App, usize, &mut Buf<40>) -> (&'static str, u16),
}

/// Where a scrolling table's rows end (the hint bar starts below).
const TABLE_END: i32 = w::HINT_Y - 2;

impl App {
    /// Label + value row `i` (region R_ROW + i) from y, drawn when what it shows changed. Returns where the next
    /// row starts.
    pub(crate) fn kv(&mut self, lcd: &mut impl Panel, i: usize, y: i32, h: i32, st: &KvStyle, label: &[u8], value: &[u8], c: u16, sel: bool) -> i32 {
        let h = w::kv_h(st, value, h);
        if self.dirty(R_ROW + i, Mix::new().h(&label).h(&value).h(&c).h(&sel).h(&y).get()) {
            w::kv(lcd, y, h, st, label, value, c, sel, self.cue());
        }
        y + h
    }

    /// The rows (bits by row index) a wrapping table draws on one line so it ends above the hint bar: the two-line
    /// rows from the last one up, until it fits (DISP-31, ferrite#575).
    #[inline(never)]
    fn table_one_line(&self, t: &Rows, top: usize, shown: usize) -> u32 {
        let mut b = Buf::<40>::new();
        let mut hs = [0i32; 32];
        let mut end = t.y as i32;
        #[allow(clippy::needless_range_loop)] // (52 B less than the iterators)
        for i in top..(top + shown).min(t.n).min(32) {
            b.clear();
            (t.row)(self, i, &mut b);
            hs[i] = w::kv_h(t.style, b.as_bytes(), t.h as i32);
            end += hs[i];
        }
        let mut one = 0u32;
        for i in (top..(top + shown).min(32)).rev() {
            if end <= TABLE_END {
                break;
            }
            if hs[i] > ONE_LINE_H {
                one |= 1 << i;
                end -= hs[i] - ONE_LINE_H;
            }
        }
        one
    }

    /// Draws a table's rows, row `sel` selected; returns where the next row would start.
    pub(crate) fn table<C>(&mut self, lcd: &mut impl Panel, t: &Table<C>, live: &LiveAll, dev: &Device, x: &C, sel: Option<u8>) -> i32 {
        let row = |app: &App, i: usize, b: &mut Buf<40>| {
            let (label, f) = t.rows[i];
            (label, f(&Ctx { app, live, dev, x }, b))
        };
        self.table_rows(lcd, &Rows { n: t.rows.len(), y: t.y, h: t.h, style: &t.style, row: &row }, sel)
    }

    #[inline(never)]
    fn table_rows(&mut self, lcd: &mut impl Panel, t: &Rows, sel: Option<u8>) -> i32 {
        let mut b = Buf::<40>::new();
        let mut y = t.y as i32;
        // A table with a selection scrolls to keep it in view when its rows don't all fit above the hint bar.
        let n = t.n;
        // (h 0: rows size themselves, and such a table doesn't scroll)
        let fit = if t.h == 0 { n } else { ((TABLE_END - t.y as i32) / t.h as i32).max(1) as usize };
        let top = match sel {
            // a landscape screen shows fewer rows: the one after the selection stays in view too
            Some(s) if n > fit => (s as usize + 1 + SCROLL_AHEAD).saturating_sub(fit).min(n - fit),
            _ => 0,
        };
        let shown = if sel.is_some() { fit.min(n) } else { n };
        // DISP-31 (ferrite#575): nothing past the table's end into the hint bar. The hints aren't drawn again when
        // the next page is shorter, so what crossed into them stayed on screen. Rows that would wrap go on one line
        // (cut to fit), from the last one up, until the table fits; a row that still doesn't fit isn't drawn.
        let one_line = if t.style.wrap { self.table_one_line(t, top, shown) } else { 0 };
        let one = KvStyle { wrap: false, ..*t.style };
        for i in top..(top + shown).min(n) {
            b.clear();
            let (label, c) = (t.row)(self, i, &mut b);
            let (st, h, v) = if i < 32 && one_line & 1 << i != 0 {
                // (a value in the body font, on a row of the UI's one-line height: geometry::table::ONE_LINE_AT_ROW_H)
                (&one, if ONE_LINE_AT_ROW_H { t.h as i32 } else { ONE_LINE_H }, w::fit_name(b.as_bytes(), &ferrite_ui::fonts::BODY, w::kv_value_w(&one, label.as_bytes())))
            } else {
                (t.style, t.h as i32, b.as_bytes())
            };
            if y + w::kv_h(st, v, h) > TABLE_END {
                w::clip_note(|| ("dropped", label.as_bytes(), TABLE_END - y, h)); // (host tests: this row and the rest never show)
                break;
            }
            y = self.kv(lcd, i - top, y, h, st, label.as_bytes(), v, c, sel == Some(i as u8));
        }
        // DISP-31: rows that end higher than last time (shorter values, another station) clear what the old ones left
        // below, also when a popup over them went in the same frame (its regions forgotten, the rows still there: Status
        // kept a second GPS row). A cleared screen or page starts from 0.
        let was = self.drawn.table_end as i32;
        if was > y {
            lcd.fill(0, y, W, was.min(TABLE_END) - y, BG);
        }
        self.drawn.table_end = y as i16;
        // DISP-24: rows above or below the page. Each row draws its own part of the cue (w::kv), so a row's
        // change doesn't send the whole cue again: no rows for the cue's hash.
        let more = shown < n;
        self.scroll_cue(lcd, (0, 0), t.y as i32, y - t.y as i32, more, top as u32, shown as u32, n as u32);
        y
    }
}

/// What a key did on a table with a selection.
pub(crate) enum Act {
    /// Moved to this row.
    Move(u8),
    /// OK: done (the row's [`Go`]).
    Opened,
    Back,
    None,
}

/// ▲▼ (and repeats) move with wrap, OK opens the row's [`Go`], BACK is the caller's.
pub(crate) fn key<C>(app: &mut App, t: &Table<C>, row: u8, e: KeyEvent) -> Act {
    use Press::*;
    let n = t.len();
    match (e.key, e.press) {
        (Key::Up, Short | Repeat) => Act::Move((row + n - 1) % n),
        (Key::Down, Short | Repeat) => Act::Move((row + 1) % n),
        (Key::Menu, Short) => {
            match t.go[row as usize] {
                Go::Open(d) => app.open(d),
                Go::Quick(row) => {
                    app.push_back(); // BACK returns to the table
                    app.screen = Screen::Quick(super::quick::Quick { row });
                }
                Go::Later => app.show_toast(t.rows[row as usize].0.as_bytes(), b"nothing to set", false),
            }
            Act::Opened
        }
        (Key::Exit, Short) => Act::Back,
        _ => Act::None,
    }
}

/// The knob over a table's rows, with wrap.
pub(crate) fn knob<C>(t: &Table<C>, row: u8, d: i32) -> u8 {
    (row as i32 + d).rem_euclid(t.len() as i32) as u8
}
