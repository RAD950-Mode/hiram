//! What the list and data screens (group C: event log, APRS, GPS, waypoints, channel browser, zones, scan
//! lists) share: walking a list read on demand, the list page (header, rows, empty text), two-line rows,
//! the confirm box, the compass, and the numbers they show (distance, bearing, age, position,
//! grid square), in integer maths (no float on the radio).
//!
//! Lists never copy their items: the state is a selected index and the top row's, items are read from the
//! store as rows are drawn, and the whole page is skipped while nothing it shows changed ([`App::gate`]).

use super::shared::*;
use crate::data::Pos;
use crate::App;
use core::hash::Hash;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::{Buf, Zero};
use ferrite_ui::widgets as w;
use ufmt::uwrite;
pub(crate) use crate::screens::geometry::lists::*;

/// A region of their own: the gate (nothing read from the store while the page shows the same thing). The page
/// is [`App::page`].
pub(crate) const R_GATE: usize = 17;

/// The list header's line (count at the left, what the list is at the right), y 20-40.
pub(crate) const HEAD_Y: i32 = w::SBAR_H;
/// Two-line rows on a page.
pub(crate) const ROWS2: u16 = ((w::HINT_Y - LIST_Y) / ROW2_H) as u16;
pub(crate) const ROWS2C: u16 = ((w::HINT_Y - LIST_Y) / ROW2C_H) as u16;
pub(crate) const ROWS1: u16 = ROWS1_FULL - 2;
pub(crate) const ROWS1_FULL: u16 = ((w::HINT_Y - LIST_Y) / ROW1_H) as u16;

impl App {
    /// Opens a screen that has no [`super::nav::Dest`] of its own (a screen's options, a page reached only
    /// from another), remembering this one for BACK as [`App::open`] does.
    pub(crate) fn open_screen(&mut self, s: crate::Screen) {
        self.push_back();
        self.screen = s;
        self.reconcile_mode(); // MODE-2
    }

    /// VFO-25: a slot still on its factory frequency (A 146.520, B 443.475: US frequencies) that the chosen region
    /// refuses moves to 145.500 or 433.500, in band in every region. Users who chose the UK in setup found every
    /// key-up refused (Nov 17, 2026). A frequency the user tuned is never touched.
    pub(crate) fn region_start(&mut self) {
        use ferrite_core::freq::mhz;
        let region = self.set.tx_region();
        for (i, (factory, start)) in [(mhz(146) + 52_000, mhz(145) + 50_000), (mhz(443) + 47_500, mhz(433) + 50_000)].into_iter().enumerate() {
            let s = &mut self.slots[i];
            if s.vfo_mode && s.vfo == factory && ferrite_core::txplan::check(factory, region, false).is_err() {
                s.vfo = start;
            }
        }
    }

    /// The region changed (setup, 0 9 4): a VFO on 2 m or 1.25 m still on a region default step takes the new
    /// region's (VFO-18), and a VFO in FM or NFM on an FM band the region's mode (SETUP-7). A step the user picked
    /// is left alone.
    pub(crate) fn region_steps(&mut self) {
        use crate::slot::{band_near, band_step, BAND_125M, BAND_VHF, BANDS, STEP_5K};
        self.send_si_opts(); // BCR-32: FM de-emphasis and band, MW spacing follow the region
        let region = self.set.region();
        for i in 0..self.slots.len() {
            let s = &mut self.slots[i];
            let was = s.cfg;
            let b = band_near(s.vfo);
            if matches!(b, BAND_VHF | BAND_125M) && (s.cfg.step == BANDS[b].step || s.cfg.step == STEP_5K) {
                s.cfg.step = band_step(b, region);
            }
            // SETUP-7: a VFO still on its band's FM default follows the region's (wide or NFM)
            if BANDS[b].mode == 0 && s.cfg.mode <= 1 {
                s.cfg.mode = crate::slot::band_mode(b, region);
                s.cfg.narrow = crate::slot::mode_narrow(s.cfg.mode);
            }
            // ...and so does the mode kept for each other FM band (VFO-1.1): it comes back as the region's
            for (k, d) in BANDS.iter().enumerate() {
                if d.mode == 0 && s.kept_mode(k) <= 1 {
                    s.keep_mode(k, crate::MODE_UNSET);
                }
                // ...and a step kept on 2 m or 1.25 m that is a region default (VFO-1.2, VFO-18)
                let st = s.kept_step(k);
                if matches!(k, BAND_VHF | BAND_125M) && (st == d.step || st == STEP_5K) {
                    s.keep_step(k, crate::MODE_UNSET);
                }
            }
            if s.cfg != was && s.vfo_mode {
                self.send_slot(i as u8);
            }
        }
        if self.aprs_c() {
            self.send_slot(crate::aprs::APRS_SLOT); // C held on the region's APRS frequency goes to the new one's
        }
    }

    /// "Go" (INBOX-10, MENU-26): the active slot to a VFO on that frequency, then home.
    pub(crate) fn go_freq(&mut self, f: ferrite_core::freq::Freq10) {
        use crate::slot::band_near;
        let a = self.active as usize;
        let region = self.set.region();
        let s = &mut self.slots[a];
        let b = band_near(f);
        if band_near(s.vfo) != b || !s.vfo_mode {
            s.band_mode_change(band_near(s.vfo), b, region); // VFO-1.1, VFO-1.2 (the same band: its own mode and step stay)
            (s.cfg.offset, s.cfg.split) = (0, false);
        }
        (s.vfo_mode, s.vfo, s.mem[b]) = (true, f, f);
        self.send_slot(a as u8);
        self.go_home();
        let mut t = Buf::<16>::new();
        mhz_text(f, &mut t);
        let mut h = Buf::<20>::new();
        let _ = uwrite!(h, "Go: {}", w::LETTERS[a] as char);
        self.show_toast(h.as_bytes(), t.as_bytes(), false);
    }

    /// False while the page shows exactly what `key` says (state, the store's version, the minute): the
    /// screen then reads nothing from the store and draws nothing.
    #[inline(always)]
    pub(crate) fn gate<K: MixIn>(&mut self, key: K) -> bool {
        self.dirty(R_GATE, Mix::new().h(&key).get())
    }
}

/// A list's position: the selected index and the top row's, among `n` items of which `keep` says which show
/// (a filter or a view; `|_| true` for all). Indexes are the store's, so a filtered list needs no RAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Cursor {
    pub sel: u16,
    pub top: u16,
}

crate::screens::shared::mix_fields!(Cursor { sel, top });

impl Cursor {
    /// The next shown index after (d > 0) or before `from`, if any.
    fn next(from: u16, d: i32, n: u16, keep: &dyn Fn(u16) -> bool) -> Option<u16> {
        if d > 0 {
            (from + 1..n).find(|&i| keep(i))
        } else {
            (0..from.min(n)).rev().find(|&i| keep(i))
        }
    }

    /// The first shown index.
    pub fn first(n: u16, keep: &dyn Fn(u16) -> bool) -> Cursor {
        let i = (0..n).find(|&i| keep(i)).unwrap_or(0);
        Cursor { sel: i, top: i }
    }

    /// Moves `d` shown items (the knob: any number; ▲▼: one), wrapping at the ends, and scrolls so the
    /// selection stays on a page of `vis` rows.
    /// Once round the list, the steps left are taken modulo the shown items it found: a fast turn over a sparse
    /// view (a band view on a full radio: a few channels among 4000 records) went round it again for each, a pass
    /// over the records each time (sim/tests/limits.rs, Nov 17, 2026).
    pub fn step(self, d: i32, n: u16, vis: u16, keep: &dyn Fn(u16) -> bool) -> Cursor {
        let mut sel = self.sel;
        let mut left = d.unsigned_abs().min(n as u32);
        let mut taken = 0u32;
        while left > 0 {
            left -= 1;
            taken += 1;
            sel = match Self::next(sel, d, n, keep) {
                Some(i) => i,
                None if d > 0 => match (0..n).find(|&i| keep(i)) {
                    Some(i) => i,
                    None => return self,
                },
                None => match (0..n).rev().find(|&i| keep(i)) {
                    Some(i) => i,
                    None => return self,
                },
            };
            if sel == self.sel {
                left %= taken; // round once: `taken` shown items
            }
        }
        Cursor { sel, top: self.top }.shown(n, vis, keep)
    }

    /// Scrolls so `sel` is on the page.
    pub fn shown(self, n: u16, vis: u16, keep: &dyn Fn(u16) -> bool) -> Cursor {
        let (sel, mut top) = (self.sel, self.top);
        if sel < top || !keep(top) {
            top = sel;
        }
        // back from sel, a page's rows at most and not past top: the page's top when that many were found. (It
        // counted every row from top to sel and stepped top on: a wrap to a full radio's last channel read 4000
        // records twice, sim/tests/limits.rs.)
        let (mut t, mut k) = (sel.min(n.saturating_sub(1)), 1);
        while k < vis && t > top {
            match (top..t).rev().find(|&i| keep(i)) {
                Some(i) => (t, k) = (i, k + 1),
                None => break,
            }
        }
        if k == vis {
            top = top.max(t);
        }
        Cursor { sel, top }
    }

    /// DISP-24: whether there are shown items above the page or below its `rows` (a full page of `vis`).
    /// Cheap for a dense filter: each side stops at the first kept item found.
    pub fn more(self, n: u16, vis: u16, rows: usize, keep: &dyn Fn(u16) -> bool) -> bool {
        if (0..self.top.min(n)).any(keep) {
            return true;
        }
        if rows < vis as usize {
            return false;
        }
        // the last index on the page, then any kept one after it
        let mut seen = 0;
        let mut i = self.top;
        while i < n {
            if keep(i) {
                seen += 1;
                if seen == rows {
                    break;
                }
            }
            i += 1;
        }
        Self::next(i, 1, n, keep).is_some()
    }

    /// The indexes on the page, top first, through `f(row, index)`.
    pub fn rows(self, n: u16, vis: u16, keep: &dyn Fn(u16) -> bool, mut f: impl FnMut(usize, u16)) -> usize {
        let mut row = 0;
        let mut i = self.top;
        while row < vis as usize && i < n {
            if keep(i) {
                f(row, i);
                row += 1;
            }
            i += 1;
        }
        row
    }
}

/// A two-line row (APRS heard, events, messages, waypoints): an outlined tag, a title (callsigns in
/// the bigger bold font), a right-hand value and an arrow on the first line; a sub line under it; a dot for
/// unread.
#[derive(Clone, Copy, Hash, Default)]
pub struct Row2<'a> {
    pub tag: &'a [u8],
    pub title: &'a [u8],
    pub big: bool,
    pub right: &'a [u8],
    /// A bearing arrow at the right edge, degrees from north; Some(None) a dash (no position).
    pub arrow: Option<Option<u16>>,
    pub sub: &'a [u8],
    pub sub_right: &'a [u8],
    pub sub_c: u16,
    /// The tag column's width (0: [`TAG_W`]); a list with longer tags sets it so its titles line up.
    pub tag_w: u8,
    pub dot: bool,
    pub selected: bool,
    /// [`ROW2C_H`] tall, the title in the 12 px bold font (`big` is ignored): Traffic's ten to a page.
    pub compact: bool,
    /// APRS-3.3: an APRS symbol's icon in the tag column, in place of `tag` when the icon set has it
    /// ([`crate::data::Sym::icon_key`]; 0 none).
    pub icon: u32,
}

crate::screens::shared::mix_fields!(Row2<'_> { tag, title, big, right, arrow, sub, sub_right, sub_c, tag_w, dot, selected, compact, icon });

/// Where a two-line row's parts go, from its top: the tag's box (top, height) and the label's baseline and painted
/// rows, the arrow's centre, the first line's baseline and painted rows, the second line's baseline and first
/// painted row (it paints to the row's line).
pub(crate) struct Geo {
    pub(crate) h: i32,
    pub(crate) tag: (i32, i32, i32, i32, i32),
    pub(crate) arrow: i32,
    pub(crate) base: i32,
    pub(crate) rows: (i32, i32),
    pub(crate) sub: (i32, i32),
}

impl Row2<'_> {
    /// The row's height: [`ROW2_H`], or [`ROW2C_H`] when compact.
    pub(crate) fn h(&self) -> i32 {
        GEO[self.compact as usize].h
    }
}

/// APRS-3.3: an APRS symbol's icon (`key`: [`crate::data::Sym::icon_key`]) centred in the tag column from `x`, its
/// top at `y`, the overlay character over its middle; false (nothing drawn) when the icon set has none.
pub(crate) fn sym_icon(lcd: &mut impl Panel, x: i32, y: i32, key: u32, c: u16, bg: u16) -> bool {
    let (alt, code, overlay) = (key >> 16 & 1 != 0, (key >> 8) as u8, key as u8);
    if !ferrite_ui::aprs_sym::has(alt, code) {
        return false;
    }
    let ix = x + (TAG_W - 8 - ferrite_ui::aprs_sym::SIZE) / 2;
    let _symbol = w::overlap_ok(); // the overlay character stands on the icon
    lcd.sym_icon(ix, y, alt, code, c, bg);
    if overlay != 0 {
        let s = [overlay];
        let w = text4_width(&s, &ferrite_ui::fonts::ICON_LABEL);
        lcd.text4(ix + (ferrite_ui::aprs_sym::SIZE - w) / 2, y + 12, &s, &ferrite_ui::fonts::ICON_LABEL, c, bg);
    }
    true
}

/// A two-line row at y, off-screen in bands with its part of the scroll cue (DISP-25).
pub(crate) fn row2(lcd: &mut impl Panel, y: i32, r: &Row2, cue: w::Cue) {
    ferrite_ui::canvas::banded(lcd, 0, y, W, r.h(), BG, |b| {
        row2_now(b, y, r);
        cue.draw(b);
    });
}

#[inline(never)]
fn row2_now(lcd: &mut impl Panel, y: i32, r: &Row2) {
    // (a UI that draws its own: Ferrite XL's 16 px lines need the second line's room)
    if layout::OWN_ROW2 {
        return layout::row2_own(lcd, y, r);
    }
    let g = &GEO[r.compact as usize];
    let h = g.h;
    // two lines in 24 px, or a big title over its line: a "p" may meet the "k" under it
    let _tight = (r.compact || r.big && r.title.iter().any(|c| b"gjpqy".contains(c))).then(w::overlap_ok);
    let bg = if r.selected { BLUE } else { BG };
    let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (TEXT, SUB) };
    lcd.fill(0, y, W, h - 1, bg);
    lcd.fill(0, y + h - 1, W, 1, LINE);
    let (ty, th, tb, t0, t1) = g.tag;
    let mut x = 8; // the side margin (DISP-2)
    if r.icon != 0 && sym_icon(lcd, x, y + ty, r.icon, sub, bg) {
        // APRS-3.3: the icon centred in the tag column, so titles line up with the rows that show a tag
        x += if r.tag_w > 0 { r.tag_w as i32 } else { TAG_W };
    } else if !r.tag.is_empty() {
        // 15 px tall so the 9 px capitals centre (DISP-19), the ink centred across
        let tw = text4_width(r.tag, &BODY) + 8;
        let tx = x + text4_ink(r.tag, &BODY).map_or(4, |(l, rr)| (tw - (rr - l) + 1) / 2 - l);
        lcd.fill(x, y + ty, tw, th, bg);
        lcd.text4_rows(tx, y + tb, r.tag, &BODY, sub, bg, y + t0, y + t1);
        lcd.frame_r(x, y + ty, tw, th, 1, if r.selected { BLUE_FG } else { DIM });
        x += if r.tag_w > 0 { r.tag_w as i32 } else { TAG_W }.max(tw + 4);
    }
    // right side of line 1: arrow, value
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
    if !r.right.is_empty() {
        let rw = text4_width(r.right, &BODY_B);
        lcd.text4_rows(xr - rw, y + g.base, r.right, &BODY_B, fg, bg, y + g.rows.0, y + g.rows.1);
        xr -= rw + 6;
    }
    // the big title on the tag's baseline: its capitals end 3 px above the sub line's (ferrite#33: 1 px at y + 18)
    let (f, base) = if r.big && !r.compact { big_title(y) } else { (&BODY_B, y + g.base) };
    let mut tx = x;
    if r.dot {
        lcd.fill_r(x, y + g.arrow - 4, 6, 6, 3, if r.selected { BLUE_FG } else { BLUE });
        tx += 10;
    }
    lcd.text4_rows(tx, base, w::fit_name(r.title, f, xr - tx), f, fg, bg, y + g.rows.0.max(1), y + g.rows.1);
    // line 2
    let srw = text4_width(r.sub_right, &BODY);
    if srw > 0 {
        lcd.text4_rows(W - 8 - srw, y + g.sub.0, r.sub_right, &BODY, sub, bg, y + g.sub.1, y + h - 1);
    }
    let sc = if r.selected || r.sub_c == 0 { sub } else { r.sub_c };
    lcd.text4_rows(x, y + g.sub.0, w::fit_name(r.sub, &BODY, W - 8 - x - srw - 6), &BODY, sc, bg, y + g.sub.1, y + h - 1);
}

impl App {
    /// Two-line row `i` of a list page, drawn when it changed.
    pub(crate) fn row2(&mut self, lcd: &mut impl Panel, i: usize, r: &Row2) {
        if self.dirty(R_ROW + i, Mix::new().h(r).get()) {
            row2(lcd, LIST_Y + i as i32 * r.h(), r, self.cue());
        }
    }

    /// One-line row `i` (name, value, dot) of a list page.
    pub(crate) fn row1(&mut self, lcd: &mut impl Panel, i: usize, name: &[u8], value: &[u8], dot: bool, selected: bool, grey: bool) {
        let r = w::Row { num: None, name, value, dot, selected, grey };
        self.list_row(lcd, i, LIST_Y + i as i32 * ROW1_H, ROW1_H, &r);
    }

    /// Rows `from..` of a page that has fewer rows than before: cleared.
    /// An empty page's blank rows are marked apart (2): [`App::empty`]'s note is drawn over them, so the first rows
    /// to come clear the rest again, and the note, gone with them, is drawn again when the list empties (Discord
    /// report, Dec 9, 2026: "No stations heard yet" stayed under the heard list's first stations).
    pub(crate) fn rows_end(&mut self, lcd: &mut impl Panel, from: usize, rows: u16, h: i32) {
        self.rows_end_at(lcd, from, rows, LIST_Y, h);
    }

    /// [`App::rows_end`] for a list whose rows start at `y0` (ACARS's, under its strip: ferrite#574).
    pub(crate) fn rows_end_at(&mut self, lcd: &mut impl Panel, from: usize, rows: u16, y0: i32, h: i32) {
        let blank = if from == 0 { 2 } else { 1 };
        let mut noted = false;
        for i in from..rows as usize {
            noted |= self.drawn.hash[R_ROW + i] == 2;
            if self.dirty(R_ROW + i, blank) {
                lcd.fill(0, y0 + i as i32 * h, W, h, BG);
            }
        }
        if noted && from > 0 {
            self.drawn.hash[R_NOTE] = 0;
        }
    }

    /// DISP-24: the scroll cue beside a list page drawn by [`Cursor::rows`] (`rows` of `vis`, `h` each, from
    /// [`LIST_Y`]); the thumb's place is the top index's share of `n` (for a filtered list, of the whole store).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn list_cue(&mut self, lcd: &mut impl Panel, cur: Cursor, n: u16, vis: u16, h: i32, rows: usize, keep: &dyn Fn(u16) -> bool) {
        let more = cur.more(n, vis, rows, keep);
        self.scroll_cue(lcd, (0, vis as usize), LIST_Y, vis as i32 * h, more, cur.top as u32, vis as u32, n as u32);
    }

    /// The list header: a count or title at the left, what the list holds at the right, a line under it.
    pub(crate) fn list_head(&mut self, lcd: &mut impl Panel, left: &[u8], right: &[u8]) {
        if self.dirty(R_TOP, Mix::new().h(&left).h(&right).get()) {
            head(lcd, left, right);
        }
    }

    /// What an empty list says, in the middle of the page.
    pub(crate) fn empty(&mut self, lcd: &mut impl Panel, line1: &[u8], line2: &[u8]) {
        if self.dirty(R_NOTE, Mix::new().h(&line1).h(&line2).get()) {
            Self::empty_now(lcd, line1, line2);
        }
    }

    pub(crate) fn empty_now(lcd: &mut impl Panel, line1: &[u8], line2: &[u8]) {
        layout::empty_now(lcd, line1, line2);
    }

    /// The box asking before a destructive action (MENU-23): what goes, and the keys.
    /// [`Self::confirm_box`] with its second line from the text pack (UPD-22), read only when the box is drawn.
    pub(crate) fn confirm_box_t(&mut self, lcd: &mut impl Panel, what: &[u8], name: crate::text::Txt) {
        if self.dirty(R_HELP, Mix::new().h(&what).h(&name.0).get()) {
            self.confirm_box_draw(lcd, what, crate::text::load(name).as_bytes());
        }
    }

    fn confirm_box_draw(&mut self, lcd: &mut impl Panel, what: &[u8], name: &[u8]) {
        let _box = w::over_screen(); // over the list
        layout::confirm_box(lcd, what, name);
    }
}

/// [`pick_box`]'s height with `n` rows.
pub(crate) const fn pick_box_h(n: i32) -> i32 {
    35 + 23 * n
}

/// A small box of `n` choices over a page, row `sel` marked: the satellites' alarm picker (SAT-12), the map's slot
/// (APRS-60.4). `at`: its left, top and width; `text` gives row i's.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(crate) fn pick_box(lcd: &mut impl Panel, at: (i32, i32, i32), f: &'static ferrite_ui::font4::Font4, title: &[u8], sel: u8, n: usize, text: &mut dyn FnMut(usize, &mut Buf<24>)) {
    let (x, y, wd) = at;
    let h = pick_box_h(n as i32);
    let _box = w::over_screen(); // over the page
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill_r(x, y, wd, h, 6, SURFACE);
        lcd.frame_r(x, y, wd, h, 6, LINE);
        let tx = x + if wd > 200 { 12 } else { 7 };
        lcd.text4_rows(tx, y + 20, title, f, TEXT, SURFACE, y + 4, y + 24);
        for i in 0..n {
            let ry = y + 28 + i as i32 * 23;
            let on = i as u8 == sel;
            let bg = if on { FOCUS } else { SURFACE };
            lcd.fill(x + 6, ry, wd - 12, 21, bg);
            if on {
                lcd.fill(x + 6, ry, 3, 21, BLUE);
            }
            let mut t = Buf::<24>::new();
            text(i, &mut t);
            lcd.text4_rows(x + 16, ry + 15, t.as_bytes(), f, if on { TEXT } else { SUB }, bg, ry, ry + 21);
        }
    });
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `head_at` (a list's heading line), `big_title` (a
// two-line row's title font and baseline), `confirm_box` (a delete's confirmation), `empty_now` (an empty list's two
// lines); the rows' numbers are in `geometry::lists`.
super::layout!("lists");
pub(crate) use layout::head_at;
use layout::big_title;

/// The two-line rows' big title font, to measure one with.
pub(crate) fn big_font() -> &'static ferrite_ui::font4::Font4 {
    big_title(0).0
}

pub(crate) fn head(lcd: &mut impl Panel, left: &[u8], right: &[u8]) {
    head_at(lcd, HEAD_Y, left, right);
}

/// Record text (ASCII) into ufmt.
pub(crate) struct Txt<'a>(pub &'a [u8]);
impl ufmt::uDisplay for Txt<'_> {
    fn fmt<W: ufmt::uWrite + ?Sized>(&self, f: &mut ufmt::Formatter<'_, W>) -> Result<(), W::Error> {
        /// One copy, not one for each buffer size.
        #[inline(never)]
        fn text(b: &[u8]) -> &str {
            ferrite_core::strtab::utf8(b).unwrap_or("?")
        }
        f.write_str(text(self.0))
    }
}

// ---- shapes ----

/// sin of an angle in tenths of a degree, x 4096 (Bhaskara's approximation, within 0.2 %).
pub fn sin10(d10: i32) -> i32 {
    let d = d10.rem_euclid(3600) as i64;
    let (x, s) = if d <= 1800 { (d, 1) } else { (d - 1800, -1) };
    let p = x * (1800 - x);
    (s * 4 * 4096 * p / (4_050_000 - p)) as i32
}

pub fn cos10(d10: i32) -> i32 {
    sin10(d10 + 900)
}

/// A filled navigation arrow (a dart with a notched tail) centred at (cx, cy), pointing `deg` clockwise from
/// up, `r` from the centre to the tip; its box (2r + 1 square) painted bg first.
pub fn arrow(lcd: &mut impl Panel, cx: i32, cy: i32, r: i32, deg: i32, c: u16, bg: u16) {
    lcd.fill(cx - r, cy - r, 2 * r + 1, 2 * r + 1, bg);
    // the dart in unit coordinates x 16: tip, right wing, notch, left wing
    let pts = [(0, -16), (11, 14), (0, 6), (-11, 14)];
    let (s, co) = (sin10(deg * 10) as i64, cos10(deg * 10) as i64);
    let p = pts.map(|(x, y)| {
        let (x, y) = (x as i64 * r as i64, y as i64 * r as i64);
        // rotate clockwise on screen (y down): x' = x cos - y sin, y' = x sin + y cos
        (((x * co - y * s) / 4096 / 16) as i32 + cx, ((x * s + y * co) / 4096 / 16) as i32 + cy)
    });
    for t in [[p[0], p[1], p[2]], [p[0], p[2], p[3]]] {
        tri_fill(lcd, t, c, cx - r, cy - r, 2 * r + 1);
    }
}

/// A filled triangle, clipped to the box x0, y0, size.
fn tri_fill(lcd: &mut impl Panel, t: [(i32, i32); 3], c: u16, x0: i32, y0: i32, size: i32) {
    let edge = |a: (i32, i32), b: (i32, i32), x: i32, y: i32| (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
    let area = edge(t[0], t[1], t[2].0, t[2].1);
    if area == 0 {
        return;
    }
    for y in y0..y0 + size {
        let mut run: Option<i32> = None;
        for x in x0..=x0 + size {
            let inside = x < x0 + size && {
                let e = [edge(t[0], t[1], x, y), edge(t[1], t[2], x, y), edge(t[2], t[0], x, y)];
                e.iter().all(|&v| v * area.signum() >= 0)
            };
            match (inside, run) {
                (true, None) => run = Some(x),
                (false, Some(s)) => {
                    lcd.fill(s, y, x - s, 1, c);
                    run = None;
                }
                _ => {}
            }
        }
    }
}

/// A ring: radius r, `t` px thick.
pub fn ring(lcd: &mut impl Panel, cx: i32, cy: i32, r: i32, t: i32, c: u16) {
    let ri = r - t;
    for dy in -r..=r {
        let xo = isqrt((r * r - dy * dy) as u64) as i32;
        if dy.abs() < ri {
            let xi = isqrt((ri * ri - dy * dy) as u64) as i32;
            lcd.fill(cx - xo, cy + dy, xo - xi, 1, c);
            lcd.fill(cx + xi + 1, cy + dy, xo - xi, 1, c);
        } else {
            lcd.fill(cx - xo, cy + dy, 2 * xo + 1, 1, c);
        }
    }
}

/// The compass (AprsStation, waypoint go): a ring, N at the top, the arrow to the target; None draws a dash.
pub fn compass(lcd: &mut impl Panel, cx: i32, cy: i32, r: i32, deg: Option<u16>) {
    ferrite_ui::canvas::banded(lcd, cx - r - 1, cy - r - 1, 2 * r + 3, 2 * r + 3, BG, |lcd| {
        let _dial = w::overlap_ok(); // the N and the needle on the dial
        ring(lcd, cx, cy, r, 2, LINE);
        lcd.text4(cx - 4, cy - r + 17, b"N", &BODY, SUB, BG);
        match deg {
            Some(d) => {
                arrow(lcd, cx, cy, r / 2, d as i32, BLUE, BG);
                lcd.fill_r(cx - 2, cy - 2, 5, 5, 2, TEXT);
            }
            None => lcd.fill(cx - 6, cy, 13, 2, SUB),
        }
    });
}

pub fn isqrt(v: u64) -> u64 {
    if v < 2 {
        return v;
    }
    let mut x = 1u64 << ((64 - v.leading_zeros()).div_ceil(2));
    loop {
        let y = (x + v / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

// ---- numbers ----

/// Distance in metres and bearing in degrees from a to b (flat-earth: within 0.5 % to a few hundred km), the short
/// way round in longitude: 179.9 E to 179.9 W is 0.2 degrees east, across the date line.
pub fn dist_bearing(a: Pos, b: Pos) -> (u32, u16) {
    let (dx, dy) = delta(a, b);
    let d = isqrt((dx * dx) as u64 + (dy * dy) as u64);
    let m = (d * M_NUM / M_DEN) as u32;
    (m, atan2_deg(dx, dy))
}

/// Metres in 1e-7 degree: [`M_NUM`] / [`M_DEN`].
const M_NUM: u64 = 111_195;
const M_DEN: u64 = 10_000_000;

/// From a to b, east and north, in 1e-7 degree of latitude, the short way round in longitude.
pub(crate) fn delta(a: Pos, b: Pos) -> (i64, i64) {
    let mid = a.lat.saturating_add(b.lat) / 2_000_000; // tenths of a degree
    let dy = (b.lat as i64 - a.lat as i64).clamp(-2_000_000_000, 2_000_000_000);
    const TURN: i64 = 3_600_000_000;
    let dlon = (b.lon as i64 - a.lon as i64 + TURN / 2).rem_euclid(TURN) - TURN / 2;
    let dx = (dlon * cos10(mid) as i64 / 4096).clamp(-2_000_000_000, 2_000_000_000);
    (dx, dy)
}

/// A distance to compare with, for a search over many places (CHAN-29.2): [`Reach::past`] says a place is farther
/// than it without the root and the arctangent, which cost 0.4 ms a place on the radio (1.7 s for 4000 channels).
#[derive(Clone, Copy)]
pub struct Reach(u64);

impl Reach {
    /// Nothing is past it.
    pub const ALL: Reach = Reach(u64::MAX);

    pub fn metres(m: u32) -> Reach {
        // the least distance [`dist_bearing`] gives more than `m` for, squared
        let d = ((m as u64 + 1) * M_DEN).div_ceil(M_NUM);
        Reach(d.saturating_mul(d))
    }

    /// Whether [`dist_bearing`]'s distance from `a` to `b` is more than this one.
    pub fn past(self, a: Pos, b: Pos) -> bool {
        let (dx, dy) = delta(a, b);
        (dx * dx) as u64 + (dy * dy) as u64 >= self.0
    }
}

/// Degrees clockwise from north of the vector (east, north).
fn atan2_deg(x: i64, y: i64) -> u16 {
    if x == 0 && y == 0 {
        return 0;
    }
    // atan(k/8) in hundredths of a degree, k = 0..8, interpolated
    const T: [i64; 9] = [0, 713, 1404, 2056, 2657, 3201, 3687, 4119, 4500];
    let (ax, ay) = (x.abs(), y.abs());
    let (lo, hi) = if ax < ay { (ax, ay) } else { (ay, ax) };
    let r = lo * 8 * 256 / hi; // 0..2048
    let k = (r / 256) as usize;
    let a = if k >= 8 { T[8] } else { T[k] + (T[k + 1] - T[k]) * (r % 256) / 256 };
    // a is the angle off the major axis
    let from_north = if ax < ay { a } else { 9000 - a };
    let deg = match (x >= 0, y >= 0) {
        (true, true) => from_north,
        (true, false) => 18000 - from_north,
        (false, false) => 18000 + from_north,
        (false, true) => 36000 - from_north,
    };
    ((deg + 50) / 100 % 360) as u16
}

/// "N", "NE" ... for a bearing: eight 45-degree sectors centred on the points (N is 338-22).
pub fn compass_name(deg: u16) -> &'static str {
    ["N", "NE", "E", "SE", "S", "SW", "W", "NW"][((deg as u32 * 2 + 45) / 90 % 8) as usize]
}

/// A distance in the units of 0 6 4 (GPS-16): "850 m", "4.2 km"; "300 ft", "2.6 mi"; "1.84 nmi". The GPS
/// screen's own ([`super::gps::dist_u`]), for the lists' narrower buffers.
pub fn dist_text(m: u32, units: u8, b: &mut Buf<12>) {
    let mut t = Buf::<16>::new();
    super::gps::dist_u(m, units, &mut t);
    b.clear();
    b.push(t.as_bytes());
}

/// A distance for a narrow column (the zones page, CHAN-28): at most three digits and never wrapping. Under 10:
/// "0.4km", "2.3km"; under 100: "23.4km"; under 1000: "123km" (no decimal); then "far". In 0 6 4's units:
/// Imperial gives miles the same way ("2.3mi"), Nautical nautical miles ("2.3nm").
pub fn dist_short(m: u32, units: u8, b: &mut Buf<12>) {
    b.clear();
    // metres in one of the unit, x 1000
    let (u, per) = match units {
        1 => ("mi", 1_609_344u64),
        2 => ("nm", 1_852_000),
        _ => ("km", 1_000_000),
    };
    // tenths of the unit, rounded
    let tenths = ((m as u64 * 10_000 + per / 2) / per) as u32;
    let _ = if tenths < 1000 {
        uwrite!(b, "{}.{}{}", tenths / 10, tenths % 10, u)
    } else {
        let whole = ((m as u64 * 1000 + per / 2) / per) as u32;
        if whole < 1000 { uwrite!(b, "{}{}", whole, u) } else { uwrite!(b, "far") }
    };
}

/// Where a channel is from the fix, compass letters first (CHAN-28): "NE 2.3km", "N 123km", "W far".
pub fn place_text(m: u32, deg: u16, units: u8, b: &mut Buf<12>) {
    let mut d = Buf::<12>::new();
    dist_short(m, units, &mut d);
    b.clear();
    let _ = uwrite!(b, "{} {}", compass_name(deg), Txt(d.as_bytes()));
}

/// "0 s", "40 s", "12 min", "3 h", "1 h 20", "2 d" (never "now": it reads "now ago" beside "ago", Alex Oct 22).
pub fn age_text(s: u32, b: &mut Buf<12>) {
    b.clear();
    let m = s / 60;
    let _ = match s {
        crate::data::AGO_UNKNOWN => uwrite!(b, "earlier"), // INBOX-6.1
        0..=59 => uwrite!(b, "{} s", s),
        60..=3599 => uwrite!(b, "{} min", m),
        _ if m < 24 * 60 && !m.is_multiple_of(60) && m < 10 * 60 => uwrite!(b, "{} h {}", m / 60, m % 60),
        _ if m < 24 * 60 => uwrite!(b, "{} h", m / 60),
        _ => uwrite!(b, "{} d", m / 1440),
    };
}

/// The clock minute `ago_s` before `now_min` (minutes of the day), as "14:10"; "--:--" without either (INBOX-6.1).
pub fn clock_text(now_min: Option<u16>, ago_s: u32, b: &mut Buf<12>) {
    b.clear();
    match now_min.filter(|_| ago_s != crate::data::AGO_UNKNOWN) {
        Some(n) => {
            let t = (n as i32 - (ago_s / 60) as i32).rem_euclid(1440);
            let _ = uwrite!(b, "{}:{}", t / 60, Zero((t % 60) as u32, 2));
        }
        None => b.set(b"--:--"),
    }
}

/// A position on one line in 0 6 3's format (GPS-15.5), compact to fit a list row: "45°25.290'N 75°41.832'W"
/// (DDM, the default), "45.42150°N 75.69720°W", "45°25'17"N 75°41'50"W" (DMS to the second), or the grid square
/// ("FN25dk"). The GPS page shows each coordinate in full ([`coord`]).
pub fn pos_text(p: Pos, fmt: u8, b: &mut Buf<32>) {
    b.clear();
    if fmt == 3 {
        b.push(&grid(p));
        return;
    }
    for (v, pos, neg) in [(p.lat, "N", "S"), (p.lon, "E", "W")] {
        if !b.is_empty() {
            b.push(b" ");
        }
        let a = (v as i64).unsigned_abs();
        let deg = (a / 10_000_000) as u32;
        let h = if v >= 0 { pos } else { neg };
        let _ = match fmt {
            0 => {
                let f = (a % 10_000_000 / 100) as u32;
                uwrite!(b, "{}.{}\u{b0}{}", deg, Zero(f, 5), h)
            }
            2 => {
                let s = ((a % 10_000_000) * 3600 / 10_000_000) as u32; // whole seconds
                uwrite!(b, "{}\u{b0}{}'{}\"{}", deg, Zero(s / 60, 2), Zero(s % 60, 2), h)
            }
            _ => {
                let mm = ((a % 10_000_000) * 60_000 / 10_000_000) as u32; // thousandths of a minute
                let (mi, f) = (mm / 1000, mm % 1000);
                uwrite!(b, "{}\u{b0}{}.{}'{}", deg, Zero(mi, 2), Zero(f, 3), h)
            }
        };
    }
}

/// One coordinate in the 0 6 3 format: "45.42150° N", "45°25.290' N", "45°25'17.4\" N".
pub(crate) fn coord(v: i32, pos: &str, neg: &str, fmt: u8, b: &mut Buf<24>) {
    b.clear();
    let a = (v as i64).unsigned_abs();
    let deg = (a / 10_000_000) as u32;
    let h = if v >= 0 { pos } else { neg };
    let _ = match fmt {
        0 => {
            let f = (a % 10_000_000 / 100) as u32; // 5 decimals
            uwrite!(b, "{}.{}\u{b0} {}", deg, Zero(f, 5), h)
        }
        2 => {
            let ds = (a % 10_000_000) * 36_000 / 10_000_000; // tenths of a second
            let (mi, se) = ((ds / 600) as u32, (ds % 600) as u32);
            uwrite!(b, "{}\u{b0}{}'{}.{}\" {}", deg, Zero(mi, 2), Zero(se / 10, 2), se % 10, h)
        }
        _ => {
            let mm = (a % 10_000_000) * 60_000 / 10_000_000; // thousandths of a minute
            let (mi, f) = ((mm / 1000) as u32, (mm % 1000) as u32);
            uwrite!(b, "{}\u{b0}{}.{}' {}", deg, Zero(mi, 2), Zero(f, 3), h)
        }
    };
}

/// The Maidenhead grid square, six characters ("FN25dk"). GPS-3.2: a position off the globe is taken at its edge, and
/// the poles and the date line themselves fall in the last square (RR99xx), not past it (ferrite#149).
pub fn grid(p: Pos) -> [u8; 6] {
    let p = p.on_globe();
    let lon = (p.lon as i64 + 1_800_000_000).min(3_599_999_999); // 0..360 degrees, x 1e7
    let lat = (p.lat as i64 + 900_000_000).min(1_799_999_999);
    let d = 10_000_000i64;
    [
        b'A' + (lon / (20 * d)) as u8,
        b'A' + (lat / (10 * d)) as u8,
        b'0' + (lon % (20 * d) / (2 * d)) as u8,
        b'0' + (lat % (10 * d) / d) as u8,
        b'a' + (lon % (2 * d) * 24 / (2 * d)) as u8,
        b'a' + (lat % d * 24 / d) as u8,
    ]
}

/// A typed grid square, 4 or 6 characters in either case ("FN31", "fn31pr"), as the centre of the square
/// (GPS-21); None if it isn't one.
pub fn grid_pos(g: &[u8]) -> Option<Pos> {
    if g.len() != 4 && g.len() != 6 {
        return None;
    }
    let up = |i: usize| g[i].to_ascii_uppercase();
    let letter = |i: usize, max: u8| up(i).checked_sub(b'A').filter(|&v| v < max).map(|v| v as i64);
    let digit = |i: usize| g[i].checked_sub(b'0').filter(|&v| v < 10).map(|v| v as i64);
    let d = 10_000_000i64;
    // degrees x 1e7 from the south-west corner (-180, -90)
    let mut lon = letter(0, 18)? * 20 * d + digit(2)? * 2 * d;
    let mut lat = letter(1, 18)? * 10 * d + digit(3)? * d;
    if g.len() == 6 {
        // subsquares: 5' of longitude, 2.5' of latitude; to their centre
        lon += letter(4, 24)? * 2 * d / 24 + d / 24;
        lat += letter(5, 24)? * d / 24 + d / 48;
    } else {
        lon += d; // the square's centre: 1 degree in, half a degree up
        lat += d / 2;
    }
    Some(Pos { lat: (lat - 90 * d) as i32, lon: (lon - 180 * d) as i32 })
}

/// A frequency as "146.520" (MHz, at least three decimals, more when they aren't zero).
pub fn mhz_text(f: u32, b: &mut Buf<16>) {
    b.clear();
    let khz = f / 100;
    let rest = f % 100;
    let _ = uwrite!(b, "{}.{}{}{}", khz / 1000, khz % 1000 / 100, khz % 100 / 10, khz % 10);
    if rest != 0 {
        let _ = uwrite!(b, "{}", rest / 10);
        if !rest.is_multiple_of(10) {
            let _ = uwrite!(b, "{}", rest % 10);
        }
    }
}

#[cfg(test)]
mod tests {
    /// GPS-3.2 (ferrite#149): a position off the globe (a damaged record, the link) gives the edge's square, never
    /// a panic or letters past R; the poles and the date line fall in the last square.
    #[test]
    fn grid_off_the_globe() {
        use crate::data::Pos;
        let g = |lat: i32, lon: i32| std::string::String::from_utf8(grid(Pos { lat, lon }).to_vec()).unwrap();
        assert_eq!(g(900_000_000, 1_800_000_000), "RR99xx", "the north pole on the date line");
        assert_eq!(g(-900_000_000, -1_800_000_000), "AA00aa", "the south pole, the other side");
        assert_eq!(g(i32::MAX, i32::MAX), "RR99xx");
        assert_eq!(g(i32::MIN, i32::MIN), "AA00aa");
        assert_eq!(g(950_000_000, 0), g(900_000_000, 0), "past the pole: the pole");
        let p = Pos { lat: -950_000_000, lon: 2_000_000_000 }.on_globe();
        assert_eq!((p.lat, p.lon), (-900_000_000, 1_800_000_000));
        let mut s = crate::settings::Settings::DEFAULT;
        s.fixed = Pos { lat: i32::MAX, lon: i32::MIN };
        s.sanitize();
        assert_eq!((s.fixed.lat, s.fixed.lon), (900_000_000, -1_800_000_000), "a loaded record's position kept on the globe");
    }

    /// DISP-24: more above or below, with and without a filter.
    #[test]
    fn more_rows() {
        use super::Cursor;
        let all = |_: u16| true;
        assert!(Cursor::first(20, &all).more(20, 8, 8, &all), "20 rows, 8 shown");
        assert!(!Cursor::first(5, &all).more(5, 8, 5, &all), "all fit");
        let even = |i: u16| i.is_multiple_of(2);
        assert!(Cursor { sel: 14, top: 14 }.more(20, 3, 3, &even), "rows above");
        let c = Cursor { sel: 0, top: 0 };
        assert!(!c.more(6, 3, 3, &even), "0, 2, 4 fill the page and nothing follows");
        assert!(c.more(8, 3, 3, &even), "6 follows");
    }

    use super::*;
    use crate::sample::HERE;

    /// GPS-11, CHAN-28: distance and bearing across the date line take the short way round, as the APRS footprint's
    /// distance does (APRS-35): 179.9 E and 179.9 W on the equator are 0.2 degrees apart, 22.2 km, due east one way
    /// and due west the other; on Taveuni (Fiji, 16.8 S), which the 180th meridian crosses, 0.02 degrees is 2.1 km.
    #[test]
    fn geo_across_the_date_line() {
        let (e, w) = (Pos { lat: 0, lon: 1_799_000_000 }, Pos { lat: 0, lon: -1_799_000_000 });
        let (m, b) = dist_bearing(e, w);
        assert!((22_100..22_400).contains(&m), "{m}");
        assert_eq!(b, 90, "east across the line");
        let (m, b) = dist_bearing(w, e);
        assert!((22_100..22_400).contains(&m), "{m}");
        assert_eq!(b, 270, "and west back");
        let (m, b) = dist_bearing(Pos { lat: -168_000_000, lon: 1_799_900_000 }, Pos { lat: -168_000_000, lon: -1_799_900_000 });
        assert!((2_100..2_160).contains(&m), "{m}");
        assert_eq!(compass_name(b), "E");
        // the line itself, written either way, is one place
        assert_eq!(dist_bearing(Pos { lat: 0, lon: 1_800_000_000 }, Pos { lat: 0, lon: -1_800_000_000 }).0, 0);
        // and half the way round stays half the way round
        assert!(dist_bearing(Pos { lat: 0, lon: 0 }, Pos { lat: 0, lon: 1_799_000_000 }).0 > 19_000_000);
    }

    #[test]
    fn geo() {
        // The sample's VE3KPW-9: 4.2 km at 48 degrees.
        let (m, b) = dist_bearing(HERE, Pos { lat: 454_467_741, lon: -756_572_082 });
        assert!((4150..4250).contains(&m), "{m}");
        assert!((47..=49).contains(&b), "{b}");
        let (m, b) = dist_bearing(HERE, Pos { lat: 452_277_209, lon: -764_557_333 });
        assert!((62_500..63_500).contains(&m), "{m}");
        assert!((249..=251).contains(&b), "{b}");
        assert_eq!(dist_bearing(HERE, HERE), (0, 0));
        assert_eq!(compass_name(48), "NE");
        assert_eq!(compass_name(350), "N");
        assert_eq!(&grid(HERE), b"FN25dk");
        for d in (0..3600).step_by(37) {
            let s = sin10(d) as f64 / 4096.0;
            assert!((s - (d as f64 / 10.0).to_radians().sin()).abs() < 0.003, "{d}");
        }
    }

    /// CHAN-29.2: the quick "farther than" agrees with the distance itself, at every edge.
    #[test]
    fn reach_agrees_with_the_distance() {
        let mut x = 0x02F6_E2B1_u32;
        for k in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let span = [2_000, 200_000, 20_000_000, 900_000_000][k % 4];
            let y = x.rotate_left(11);
            let p = Pos { lat: (HERE.lat as i64 + (x % (2 * span)) as i64 - span as i64).clamp(-900_000_000, 900_000_000) as i32, lon: (HERE.lon as i64 + (y % (2 * span)) as i64 - span as i64).clamp(-1_800_000_000, 1_800_000_000) as i32 };
            let m = dist_bearing(HERE, p).0;
            assert!(!Reach::metres(m).past(HERE, p), "{p:?}: {m} m");
            assert!(m == 0 || Reach::metres(m - 1).past(HERE, p), "{p:?}: {m} m");
            assert!(!Reach::ALL.past(HERE, p));
        }
    }

    /// GPS-15.5: 0 6 3's four names, and a list row's one-line position in its format with the GPS page's symbols.
    /// GPS-16.1: a list's distance in 0 6 4's units.
    #[test]
    fn texts() {
        assert_eq!(crate::settings::COORD_FORMATS, ["Decimal", "DDM", "DMS", "Grid square"], "GPS-15.5");
        let mut b = Buf::<12>::new();
        let s = |b: &Buf<12>| std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap();
        dist_text(4200, 0, &mut b);
        assert_eq!(s(&b), "4.2 km");
        dist_text(23_400, 0, &mut b);
        assert_eq!(s(&b), "23 km");
        dist_text(850, 0, &mut b);
        assert_eq!(s(&b), "850 m");
        // GPS-16: 0 6 4's units, as the GPS screen (a heard station's distance was always km to 0.9.9)
        dist_text(4200, 1, &mut b);
        assert_eq!(s(&b), "2.6 mi");
        dist_text(4200, 2, &mut b);
        assert_eq!(s(&b), "2.26 nmi");
        dist_text(1_234_000, 2, &mut b);
        assert_eq!(s(&b), "666 nmi");
        age_text(120, &mut b);
        assert_eq!(s(&b), "2 min");
        age_text(4800, &mut b);
        assert_eq!(s(&b), "1 h 20");
        clock_text(Some(14 * 60 + 32), 22 * 60, &mut b);
        assert_eq!(s(&b), "14:10");
        let mut p = Buf::<32>::new();
        pos_text(HERE, 1, &mut p);
        assert_eq!(p.as_bytes(), "45\u{b0}25.290'N 75\u{b0}41.832'W".as_bytes(), "GPS-15.5: DDM, with its symbols");
        pos_text(HERE, 0, &mut p);
        assert_eq!(p.as_bytes(), "45.42150\u{b0}N 75.69720\u{b0}W".as_bytes());
        pos_text(HERE, 2, &mut p);
        assert_eq!(p.as_bytes(), "45\u{b0}25'17\"N 75\u{b0}41'49\"W".as_bytes(), "DMS to the whole second (49.9 s reads 49)");
        pos_text(HERE, 3, &mut p);
        assert_eq!(p.as_bytes(), b"FN25dk", "the grid square, six characters");
        let mut f = Buf::<16>::new();
        mhz_text(14_439_000, &mut f);
        assert_eq!(f.as_bytes(), b"144.390");
        mhz_text(43_998_750, &mut f);
        assert_eq!(f.as_bytes(), b"439.9875");
    }

    #[test]
    fn cursor_walks_a_filtered_list() {
        let keep = |i: u16| i.is_multiple_of(3); // 0, 3, 6, 9, 12, 15, 18
        let c = Cursor::first(20, &keep);
        assert_eq!(c, Cursor { sel: 0, top: 0 });
        let c = c.step(4, 20, 3, &keep);
        assert_eq!(c.sel, 12);
        assert_eq!(c.top, 6, "three rows: 6, 9, 12");
        let c = c.step(-1, 20, 3, &keep);
        assert_eq!((c.sel, c.top), (9, 6));
        let c = Cursor::first(20, &keep).step(-1, 20, 3, &keep);
        assert_eq!((c.sel, c.top), (18, 12), "wraps to the end");
        let mut seen = std::vec::Vec::new();
        c.rows(20, 3, &keep, |_, i| seen.push(i));
        assert_eq!(seen, [12, 15, 18]);
    }
}

#[cfg(test)]
#[path = "tests_c.rs"]
mod tests_c;
