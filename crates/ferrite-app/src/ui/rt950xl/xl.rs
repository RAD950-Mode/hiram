//! Ferrite XL's helpers that more than one of its screens draws with (module `screens::xl`, built for XL alone):
//! the 16 px text on the RT-950 Pro's 240 px width needs a few pieces the 12 px layouts didn't.

use ferrite_core::freq::Freq10;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;
use super::shared::Mix;

/// The rows under the status bar that a screen's slot line takes (top, bottom, baseline), its rule at the bottom:
/// the RT-950's rule at y 40 stays, so the content below starts where the RT-950's does.
pub(crate) const HEAD: (i32, i32, i32) = (w::SBAR_H + 1, 40, 37);
/// Where the slot line's text starts, right of the slot letter.
pub(crate) const HEAD_X: i32 = 30;

/// The first row a menu shows when only `shown` of its `total` rows fit (the user's pick, Dec 16, 2026: fewer rows,
/// the help box under them big enough for the whole help and its MENU path): the list scrolls to keep one row below
/// the selection, as the scrolled tables do.
pub(crate) fn menu_top(sel: usize, total: usize, shown: usize) -> usize {
    if total <= shown { 0 } else { sel.saturating_sub(shown - 2).min(total - shown) }
}

/// The help box's lines under a scrolled menu: four of the 16 px text, the help with its path (five left a line
/// empty under most; the user, Dec 16, 2026: a row or two more).
pub(crate) const HELP_LINES: i32 = 4;
/// The help box's height for [`HELP_LINES`] (help_box_large's own sum).
pub(crate) const HELP_H: i32 = 4 + (BODY_LINE - BODY_ASC) + HELP_LINES * BODY_STEP;

/// A frequency as the slot line shows it: "146.520" where its last two digits are 00, else "446.006 25"
/// (`ferrite_core::freq::format`): the 16 px line has no room for zeros that say nothing.
pub(crate) fn freq_short(f: Freq10, buf: &mut [u8; 16]) -> usize {
    let n = ferrite_core::freq::format(f, buf);
    if n > 3 && buf[n - 3..n] == *b" 00" { n - 3 } else { n }
}

/// The active slot's line at the top of an editor or quick settings (MENU-13: whose settings these are): the slot's
/// letter, the frequency in bold, the slot's head ("VFO · VHF", "CH 012") after it in what is left, the mode at
/// the right; the rule under it.
pub(crate) fn slot_line(lcd: &mut impl Panel, slot: u8, head: &[u8], f: Freq10, mode: &[u8]) {
    let (y0, y1, base) = HEAD;
    lcd.fill(0, y0, HEAD_X, y1 - y0, BG);
    // (the 17 px badge stands in the rule's row, whole)
    w::badge(lcd, 8, y0 + (y1 - y0 - w::BADGE) / 2, slot, true, BG);
    lcd.fill(0, y1, 8, 1, LINE);
    lcd.fill(9 + w::BADGE, y1, W - 9 - w::BADGE, 1, LINE);
    let mut fb = [0u8; 16];
    let n = freq_short(f, &mut fb);
    let fw = text4_width(&fb[..n], &BODY_B) + 10;
    w::field(lcd, HEAD_X, fw, y0, y1, base, &fb[..n], const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
    let mw = text4_width(mode, &BODY);
    let room = W - 8 - mw - 6 - (HEAD_X + fw);
    w::field(lcd, HEAD_X + fw, room + 6, y0, y1, base, w::fit_name(no_lead(head, &BODY, room), &BODY, room), const { &w::st(&BODY, SUB, BG, Align::Left) });
    w::field(lcd, W - 8 - mw, mw + 8, y0, y1, base, mode, const { &w::st(&BODY, SUB, BG, Align::Left) });
}

/// The start of `text` that [`w::wrap`] puts in `lines` lines of `wd` px, ended at the last whole word that fits: the
/// rest left out on purpose (a long text on a card; the screen it opens has all of it).
pub(crate) fn wrap_start<'a>(text: &'a [u8], f: &ferrite_ui::font4::Font4, wd: i32, lines: i32) -> &'a [u8] {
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
                cut = w::fit(rest, f, wd).len();
            }
        }
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
    }
    let end = text.len() - rest.len();
    text[..end].strip_suffix(b" ").unwrap_or(&text[..end])
}

/// A slot's header too long for `wd` px without its first word ("VFO \u{b7} Country": "Country"; "SCAN \u{b7} Airband": the
/// status bar says SCN). A split's "TX 1303.725" is "TX split" there: never part of a frequency.
pub(crate) fn no_lead<'a>(s: &'a [u8], f: &ferrite_ui::font4::Font4, wd: i32) -> &'a [u8] {
    if text4_width(s, f) <= wd {
        return s;
    }
    let s = s.strip_prefix("VFO \u{b7} ".as_bytes()).or_else(|| s.strip_prefix("SCAN \u{b7} ".as_bytes())).unwrap_or(s);
    if s.starts_with(b"TX ") && text4_width(s, f) > wd {
        return if text4_width(b"TX split", f) <= wd { b"TX split" } else { b"Split" };
    }
    // (beside "Heard D754N", "Airband" was "Ai")
    if wd < 4 * BODY_ADV && text4_width(s, f) > wd { b"" } else { s }
}

/// A position's two coordinates on one line of `wd` px: the spaces before the hemispheres go, then the minute marks
/// ("45\u{b0}24.985N 75\u{b0}41.989W"), then a tenth of a second (3 m); no other digit.
pub(crate) fn close_coords(s: &[u8], wd: i32, out: &mut ferrite_ui::text::Buf<48>) {
    out.set(s);
    for step in 0..3 {
        if text4_width(out.as_bytes(), &BODY) <= wd {
            return;
        }
        out.clear();
        let mut last = 0;
        for (i, &c) in s.iter().enumerate() {
            let hemisphere = matches!(s.get(i + 1), Some(b'N' | b'S' | b'E' | b'W'));
            let seconds = s.contains(&b'"');
            let last = core::mem::replace(&mut last, c);
            if (c == b' ' && (hemisphere || last == b' ')) || (step == 1 && c == b'\'' && !seconds) || (step == 2 && seconds && (c == b'.' || last == b'.')) {
                continue;
            }
            out.push(&[c]);
        }
    }
}

/// [`wrap_start`] for a text of ours: host tests fail where it leaves something out (a help text is written to its room).
pub(crate) fn wrap_prefix<'a>(text: &'a [u8], f: &ferrite_ui::font4::Font4, wd: i32, lines: i32) -> &'a [u8] {
    let t = wrap_start(text, f, wd, lines);
    if t.len() < text.trim_ascii_end().len() {
        w::clip_note(|| ("ended", text, wd * lines, text4_width(text, f)));
    }
    t
}

/// The longest start of `s` that fits `wd` px and ends at a whole word ("VFO · VHF" in 82 px: "VFO", not "VFO · VH"),
/// a separator left at its end dropped; a first word too long for `wd` is cut ([`w::fit`]).
pub(crate) fn fit_words<'a>(s: &'a [u8], f: &ferrite_ui::font4::Font4, wd: i32) -> &'a [u8] {
    if text4_width(s, f) <= wd {
        return s;
    }
    let cut = s.iter().enumerate().filter(|&(i, &c)| c == b' ' && text4_width(&s[..i], f) <= wd).map(|(i, _)| i).next_back();
    match cut {
        Some(i) => {
            let mut t = &s[..i];
            // "VFO ·" ends at its word: the dot (two bytes) and the space before it go
            while let Some(r) = t.strip_suffix("\u{b7}".as_bytes()).or_else(|| t.strip_suffix(b" ")) {
                t = r;
            }
            t
        }
        None => w::fit(s, f, wd),
    }
}

/// A line split at its last space that leaves the first part within `wd` px, for two centred lines ("Channels you
/// tune, use or hear"); the second is fitted. Short enough: the line and nothing.
pub(crate) fn two_lines<'a>(s: &'a [u8], f: &ferrite_ui::font4::Font4, wd: i32) -> (&'a [u8], &'a [u8]) {
    if text4_width(s, f) <= wd {
        return (s, b"");
    }
    match s.iter().enumerate().filter(|&(i, &c)| c == b' ' && text4_width(&s[..i], f) <= wd).map(|(i, _)| i).next_back() {
        Some(i) => (&s[..i], w::fit(&s[i + 1..], f, wd)),
        None => (w::fit(s, f, wd), b""),
    }
}

/// How many lines [`w::wrap`] makes of `text` in `wd` px, words kept whole; None when a word is longer than a line.
pub(crate) fn word_lines(text: &[u8], f: &ferrite_ui::font4::Font4, wd: i32) -> Option<i32> {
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

/// A label + value row at y: the label at the left, the value against the right on the same line where both fit
/// (`h` tall), else on the lines under the label, each against the right (the value wrapped at its spaces, the
/// lines [`BODY_STEP`] apart). Returns the row's height. The row's bottom line is LINE.
pub(crate) fn kv_row(lcd: &mut impl Panel, y: i32, h: i32, label: &[u8], value: &[u8], vc: u16, draw: bool) -> i32 {
    const X: i32 = 8;
    const WD: i32 = W - 16;
    let one = text4_width(label, &BODY) + 8 + text4_width(value, &BODY) <= WD;
    let lines = if one { 0 } else { word_lines(value, &BODY, WD).unwrap_or(2).max(1) };
    let rh = h + lines * BODY_STEP;
    if !draw {
        return rh;
    }
    ferrite_ui::canvas::banded(lcd, 0, y, W, rh, BG, |lcd| {
        let base = y + (h - 1) / 2 + BODY_MID; // centred over the rule: descenders clear of it
        let lw = lcd.text4_rows(X, base, w::fixed(label, &BODY, WD), &BODY, SUB, BG, y, y + h - 1);
        if one {
            lcd.text4_rows(X + WD - text4_width(value, &BODY), base, value, &BODY, vc, BG, y, y + h - 1);
        } else {
            let _ = lw;
            let mut rest = value;
            let mut b = base;
            for _ in 0..lines {
                b += BODY_STEP;
                let mut cut = rest.len();
                if text4_width(rest, &BODY) > WD {
                    cut = rest.iter().enumerate().filter(|&(i, &c)| c == b' ' && text4_width(&rest[..i], &BODY) <= WD).map(|(i, _)| i).next_back().unwrap_or_else(|| w::fit(rest, &BODY, WD).len());
                }
                let line = &rest[..cut];
                lcd.text4_rows(X + WD - text4_width(line, &BODY), b, line, &BODY, vc, BG, b - BODY_ASC, b + 4);
                rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
            }
        }
        lcd.fill(0, y + rh - 1, W, 1, LINE);
    });
    rh
}

/// A note in a SURFACE box from y down to `bottom`: the text wrapped in the 16 px lines (ended at its last whole line
/// where the box is short).
pub(crate) fn note_box(lcd: &mut impl Panel, y: i32, bottom: i32, text: &[u8]) {
    ferrite_ui::canvas::banded(lcd, 0, y, W, bottom - y, BG, |lcd| {
        lcd.fill_r(8, y, W - 16, bottom - y, 2, SURFACE);
        let t = wrap_prefix(text, &BODY, W - 32, (bottom - 4 - (y + 3)) / BODY_STEP);
        w::wrap(lcd, 16, W - 32, y + 3, bottom - 3, y + 3 + BODY_ASC, BODY_STEP, t, &BODY, TEXT, SURFACE);
    });
}

impl crate::App {
    /// A table's rows ([`crate::screens::table::Table`], no selection) from its y down to `bottom`, each [`kv_row`]: a
    /// row that would run past `bottom` is left out, with every row after it (a page keeps its first rows). Returns
    /// where the next row would start.
    #[inline(always)]
    pub(crate) fn xl_table<C>(&mut self, lcd: &mut impl Panel, t: &super::table::Table<C>, live: &ferrite_core::msg::LiveAll, dev: &ferrite_core::msg::Device, cx: &C, bottom: i32) -> i32 {
        let mut b = ferrite_ui::text::Buf::<40>::new();
        let mut y = t.y as i32;
        for (i, (label, f)) in t.rows.iter().enumerate() {
            b.clear();
            let c = f(&super::table::Ctx { app: self, live, dev, x: cx }, &mut b);
            let rh = kv_row(lcd, y, t.h as i32, label.as_bytes(), b.as_bytes(), c, false);
            if y + rh > bottom {
                break;
            }
            let key = Mix::new().h(&label).h(&b.as_bytes()).h(&c).h(&y).get();
            if self.dirty(super::shared::R_ROW + i, key) {
                kv_row(lcd, y, t.h as i32, label.as_bytes(), b.as_bytes(), c, true);
            }
            y += rh;
        }
        // rows that end higher than last time clear what the old ones left below (DISP-31)
        let was = self.drawn.table_end as i32;
        if was > y {
            lcd.fill(0, y, W, was.min(bottom) - y, BG);
        }
        self.drawn.table_end = y as i16;
        y
    }
}

impl crate::App {
    /// The other two slots under an editor, one 22 px line each from `y0` (`screens::edit::other_slots` in the 16 px
    /// text): the frequency, the channel's name and the state, cut on purpose to the line.
    #[inline(always)]
    pub(crate) fn xl_other_slots(&mut self, lcd: &mut impl Panel, live: &ferrite_core::msg::LiveAll, y0: i32) {
        use ufmt::uwrite;
        let a = self.active;
        for (k, s) in [(a + 1) % 3, (a + 2) % 3].into_iter().enumerate() {
            let mut t = ferrite_ui::text::Buf::<48>::new();
            t.push(w::freq3(self.label(s, self.shown_freq(s, live))).as_bytes());
            let sl = &self.slots[s as usize];
            let lv = &live.slots[s as usize];
            if lv.scanning {
                let _ = uwrite!(t, " \u{b7} {} \u{b7} {} hits", crate::slot::band_name(lv.freq), lv.hits);
            } else {
                if let Some(c) = sl.ch.filter(|_| sl.on_channel()) {
                    t.push(" \u{b7} ".as_bytes());
                    t.push(c.name());
                }
                let (st, _) = self.state(s, live);
                t.push(" \u{b7} ".as_bytes());
                t.push(st.as_bytes());
            }
            if self.dirty(super::shared::R_LINE + k, Mix::new().h(&s).h(&t).get()) {
                let y = y0 + k as i32 * 22;
                w::badge(lcd, 7, y + 2, s, false, BG);
                w::field(lcd, 7 + w::BADGE, 6, y, y + 22, y + 17, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
                let x = 13 + w::BADGE;
                w::field(lcd, x, W - 8 - x, y, y + 22, y + 17, w::fit_name(t.as_bytes(), &BODY, W - 8 - x), const { &w::st(&BODY, SUB, BG, Align::Left) });
            }
        }
    }
}

/// A setting in an edit grid (`widgets::edit_cell` with 3 px inside it: "T 100.0" whole in a 76 px cell): the label
/// above, the value under it; the focused one blue with the knob mark, a greyed one's value dim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn cell(lcd: &mut impl Panel, x: i32, y: i32, wd: i32, h: i32, label: &[u8], value: &[u8], focused: bool, grey: bool) {
    let (bg, border, lc) = if focused { (FOCUS, BLUE, BLUE) } else { (BG, LINE, SUB) };
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, |lcd| {
        lcd.fill(x, y, wd, h, bg);
        let y1 = y + (h - 40) / 2;
        let l = w::fit_name(label, &BODY, wd - 6);
        let lw = lcd.text4_rows(x + 3, y1 + 16, l, &BODY, lc, bg, y + 1, y1 + 20);
        if focused && lw + 12 < wd - 3 {
            w::knob_mark(lcd, x + 3 + lw + 3, y1 + 6, BLUE, bg);
        }
        let v = w::fit(value, &BODY, wd - 6);
        lcd.text4_rows(x + 3, y1 + 35, v, &BODY, if grey { DIM } else { TEXT }, bg, y1 + 20, y + h - 1);
        lcd.frame_r(x, y, wd, h, 1, border);
    });
}
