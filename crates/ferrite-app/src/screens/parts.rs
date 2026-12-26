//! Drawing pieces the radio-activity screens share and `ferrite_ui::widgets` doesn't have yet: a progress bar,
//! a short segmented meter, wrapped text, a dialog box, a framed card, a tick and an
//! arrow (marks are drawn shapes: the fonts are cut to text). Candidates for the display library; each paints
//! its whole box, so it can be redrawn alone.

use ferrite_ui::fonts::*;
use ferrite_ui::font4::Font4;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A rounded bar filled `num / den` in `fg` over LINE.
pub fn bar(lcd: &mut impl Panel, x: i32, y: i32, wd: i32, h: i32, num: u32, den: u32, fg: u16, bg: u16) {
    let f = (wd as u32 * num.min(den)).checked_div(den).unwrap_or(0) as i32;
    // in bands, so a moving bar never shows its blank track (DISP-25)
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, bg, move |lcd| {
        lcd.fill_r(x, y, wd, h, h / 2, LINE);
        if f > 0 {
            lcd.fill_r(x, y, f.max(h), h, h / 2, fg);
        }
    });
}

/// `n` segments `sw` wide on a `pitch`, `h` tall, the first `lit` in `on`.
pub fn segs(lcd: &mut impl Panel, x: i32, y: i32, n: u8, lit: u8, sw: i32, pitch: i32, h: i32, on: u16, bg: u16) {
    lcd.fill(x, y, n as i32 * pitch, h, bg);
    for i in 0..n {
        lcd.fill_r(x + i as i32 * pitch, y, sw, h, 1, if i < lit { on } else { LINE });
    }
}

/// Text wrapped on words into lines of `wd` pixels from baseline `y`, `lh` apart, at most `max` lines; each
/// line's box painted. Returns the lines used.
pub fn wrap(lcd: &mut impl Panel, x: i32, wd: i32, y: i32, lh: i32, max: i32, s: &[u8], f: &'static Font4, fg: u16, bg: u16) -> i32 {
    let (mut rest, mut n) = (s, 0);
    while !rest.is_empty() && n < max {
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
                // (host tests: a word longer than the line, split inside it)
                w::clip_note(|| {
                    let word = rest.split(|&c| c == b' ').next().unwrap_or(rest);
                    ("word", word, wd, text4_width(word, f))
                });
            }
        }
        w::lone_unit(rest, cut);
        let base = y + n * lh;
        // (a 16 px line in the 16 px text: 13 rows over the baseline for a parenthesis, 3 under it)
        let under = if LARGE && lh < 17 { 3 } else { 4 };
        w::field(lcd, x, wd, base - lh + under, base + under, base, &rest[..cut], &w::st(f, fg, bg, Align::Left));
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        n += 1;
    }
    if !rest.is_empty() {
        w::clip_note(|| ("wrap", s, wd * n, text4_width(s, f))); // (host tests: lines left over)
    }
    n
}

/// How many lines `wrap` makes of s (at most `max`).
pub fn lines(s: &[u8], f: &Font4, wd: i32, max: i32) -> i32 {
    let (mut rest, mut n) = (s, 0);
    while !rest.is_empty() && n < max {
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
    n
}

/// A card: SURFACE, rounded, a 1 px border.
pub fn card(lcd: &mut impl Panel, x: i32, y: i32, wd: i32, h: i32, border: u16) {
    ferrite_ui::canvas::banded(lcd, x, y, wd, h, BG, move |lcd| {
        lcd.fill_r(x, y, wd, h, 3, SURFACE);
        lcd.frame_r(x, y, wd, h, 3, border);
    });
}

/// A dialog: a card with a coloured title band ("Can't transmit"). The body is the caller's, on SURFACE.
pub fn dialog(lcd: &mut impl Panel, y: i32, h: i32, title: &[u8], c: u16) {
    ferrite_ui::canvas::banded(lcd, 10, y, W - 20, h, BG, move |lcd| {
        card(lcd, 10, y, W - 20, h, c);
        lcd.fill_r(11, y + 1, W - 22, 24, 2, c);
        lcd.fill(11, y + 14, W - 22, 11, c);
        lcd.text4_rows(19, y + 18, title, &BODY_B, title_ink(c), c, y + 2, y + 25);
    });
}

/// A dialog's title ink on its bar of colour `c`: dark on amber (white on it was 1.6:1 in dark, DISP-8; BLUE_FG is
/// the dark ink on a filled colour, white in daylight, where AMBER is dark), else white.
pub fn title_ink(c: u16) -> u16 {
    if c == AMBER { BLUE_FG } else { WHITE }
}

/// [`path_chip`]'s height and baseline.
pub const PATH_CHIP_H: i32 = 17 + 3 * LARGE as i32;
pub const PATH_CHIP_B: i32 = 13 + 2 * LARGE as i32;

/// A key chip like the hint bar's ("MENU 0 8 8"), blue outlined; returns its width.
pub fn path_chip(lcd: &mut impl Panel, x: i32, y: i32, s: &[u8], bg: u16) -> i32 {
    // 17 px tall like the chips, so the 9 px capitals centre (DISP-19); 20 in the 16 px text, its descenders inside
    let wd = text4_width(s, &BODY_B) + 12;
    ferrite_ui::canvas::banded(lcd, x, y, wd, PATH_CHIP_H + 1, bg, move |lcd| {
        w::field(lcd, x, wd, y, y + PATH_CHIP_H, y + PATH_CHIP_B, s, &w::st(&BODY_B, BLUE, bg, Align::Center));
        lcd.frame_r(x, y, wd, PATH_CHIP_H, 1, BLUE);
    });
    wd
}

/// A tick: 9 x 7.
pub fn tick(lcd: &mut impl Panel, x: i32, y: i32, c: u16) {
    lcd.line(x, y + 3, x + 3, y + 6, c);
    lcd.line(x + 3, y + 6, x + 8, y, c);
    lcd.line(x + 1, y + 3, x + 3, y + 5, c);
}

/// A right arrow (`dir` 3) or left arrow (2) `len` long, 2 px thick, centred on y.
pub fn arrow(lcd: &mut impl Panel, x: i32, y: i32, len: i32, dir: u8, c: u16) {
    if dir == 3 {
        lcd.fill(x, y - 1, len - 5, 2, c);
        lcd.tri(x + len - 9, y - 5, 10, 3, c);
    } else {
        lcd.fill(x + 5, y - 1, len - 5, 2, c);
        lcd.tri(x, y - 5, 10, 2, c);
    }
}

/// A two-headed arrow (crossband's sides).
pub fn arrow2(lcd: &mut impl Panel, x: i32, y: i32, len: i32, c: u16) {
    lcd.fill(x + 4, y - 1, len - 8, 2, c);
    lcd.tri(x, y - 4, 8, 2, c);
    lcd.tri(x + len - 8, y - 4, 8, 3, c);
}

/// A filled dot (status lights).
pub fn dot(lcd: &mut impl Panel, x: i32, y: i32, d: i32, c: u16, bg: u16) {
    ferrite_ui::canvas::banded(lcd, x, y, d, d, bg, move |lcd| lcd.fill_r(x, y, d, d, d / 2, c));
}

/// Level 0-255 (dBm + 160) as a bar height out of `h`, from -130 dBm (empty) to -40 dBm (full).
pub fn level_h(v: u8, h: i32) -> i32 {
    if v == 0 {
        return 0;
    }
    let dbm = v as i32 - 160;
    ((dbm + 130).clamp(1, 90) * h / 90).max(1)
}
