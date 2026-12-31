//! The pieces the look review's screens are made of (`docs/img/screens/*.png`): status bar, slot letter, tags,
//! chips, frequency, segmented S-meter, list rows with number, name, value and default dot, help box, hint bar,
//! edit cell with the knob mark, toast. Each one paints its whole box, background included, so any one of them
//! can be redrawn alone (HOME-7). Numbers are pixels on the 240 x 320 portrait screen.

use crate::assets::*;
use crate::fonts::*;
use crate::font4::Font4;
use crate::gfx::*;
use crate::panel::{Panel, H, W};
use crate::text::Buf;
use ferrite_core::freq::{self, Freq10};
use ferrite_core::msg::GpsState;

/// Status bar rows 0-19 (the line is row 19), content 20-299, hint bar 300-319 (HOME-1): the bottom 20 rows of
/// the screen, whatever its height.
pub use crate::fonts::SBAR_H;
pub const HINT_Y: i32 = H - crate::fonts::HINT_H;
/// The status bar's icons, moved down to stay centred in a taller bar (Ferrite Large's).
const SBAR_DY: i32 = (SBAR_H - 20) / 2;
/// How much lower a screen's content starts than under the RT-950's 20 px status bar: 0 there, 3 on the RM-08,
/// whose bar is taller so its text clears the bezel (about 5 px of the panel's edge hidden, Dec 8, 2026). Fixed
/// top positions add it.
pub const TOP_DY: i32 = SBAR_H - 20;
/// Half the clock's slot in the middle of the status bar (SBAR-2): wide enough for `14:32Z` in the bold role.
/// The slot letter's box ([`badge`]), a tag's height ([`tag`]) and a chip's ([`chip`]): they hold [`BODY_B`] and
/// [`BODY`] text, so they grow with it.
pub const BADGE: i32 = if crate::fonts::LARGE { 17 } else { 13 };
/// The slot letter's baseline from the top of its box: text beside a badge at y sits on y + BADGE_BASE.
pub const BADGE_BASE: i32 = if crate::fonts::LARGE { 15 } else { 11 };
pub const TAG_H: i32 = if crate::fonts::LARGE { 20 } else { 15 };
pub const CHIP_H: i32 = crate::fonts::BODY_LINE;
/// Between two chips of [`chips_sel`] (Ferrite XL's closer, so the ten marks of a message's 1 key fit).
const CHIP_GAP: i32 = if crate::fonts::LARGE && W < H { 2 } else { 4 };
pub const CLOCK_HALF: i32 = crate::fonts::CLOCK_HALF;
/// A screen shorter than the RT-950's (the RM-08's): screens not yet laid out for it leave out what would run into
/// the hint bar. Every such check starts with `SHORT &&`, so on the RT-950 the compiler drops it (a constant
/// false) and its image is unchanged; the checks go once those screens get their landscape layouts.
pub const SHORT: bool = H < 320;

/// Hint-bar arrows: these bytes in a key name draw as triangles.
pub const UP: &str = "\x18";
pub const DOWN: &str = "\x19";
pub const RIGHT: &str = "\x1a";
pub const LEFT: &str = "\x1b";

pub const LETTERS: [u8; 3] = *b"ABC";

pub fn slot_colour(slot: u8) -> u16 {
    [BLUE, AMBER, VIOLET][slot as usize % 3]
}

/// The longest start of s (whole UTF-8 characters) that fits in w pixels. Host tests fail where the end is cut off and
/// doesn't show elsewhere: a value, an address or a help text has its room; a name too long for its goes through
/// [`fit_name`].
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn fit<'a>(s: &'a [u8], f: &Font4, w: i32) -> &'a [u8] {
    let c = start_of(s, f, w);
    #[cfg(feature = "clipcheck")]
    crate::overlap::rules::cut(s, c, false);
    c
}

/// Where `s` has its last `b` (0: nowhere, or first).
#[inline(never)]
fn last(s: &[u8], b: u8) -> usize {
    s.iter().rposition(|&c| c == b).unwrap_or(0)
}

/// A name, a message's preview or a line of parts, cut to its room on purpose: at the last " \u{b7} " or word that
/// leaves at least half of what fits, with no loose separator at the end; a single long word where the room ends. Host
/// tests still fail where a number, a call or a unit is cut.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn fit_name<'a>(s: &'a [u8], f: &Font4, w: i32) -> &'a [u8] {
    let mut c = start_of(s, f, w);
    if c.len() < s.len() {
        let half = c.len() / 2;
        if s[c.len()] != b' ' {
            // at the last dot where that leaves half, else the last space that does, else the dot ("012", never
            // "012 \u{b7} Repeate")
            let dot = last(c, 0xB7).saturating_sub(1);
            let dot = if c.get(dot) == Some(&0xC2) { dot } else { 0 };
            let space = last(c, b' ');
            let at = if dot >= half || space < half { dot } else { space };
            if at > 0 {
                c = &c[..at];
            }
        }
        // (a number whose word doesn't fit goes with it: "Calling 2" of "Calling 2 m")
        if s[c.len()] == b' ' {
            let i = last(c, b' ');
            if i > 0 && i >= c.len() / 2 && c[i + 1..].iter().all(|b| matches!(b, b'0'..=b'9' | b'.')) {
                c = &c[..i];
            }
        }
        while let [r @ .., b' ' | b'(' | b'[' | b',' | b'-' | b'/' | b':'] | [r @ .., 0xC2, 0xB7] = c {
            c = r;
        }
    }
    #[cfg(feature = "clipcheck")]
    crate::overlap::rules::cut(s, c, true);
    c
}

/// [`fit`] for a caller that shortens the text its own way (the checks of [`crate::clipcheck`] don't see this cut).
#[inline(never)]
pub fn start_of<'a>(s: &'a [u8], f: &Font4, w: i32) -> &'a [u8] {
    if text4_width(s, f) <= w {
        return s;
    }
    let mut end = 0;
    for i in 1..=s.len() {
        if i == s.len() || s[i] & 0xC0 != 0x80 {
            if text4_width(&s[..i], f) > w {
                break;
            }
            end = i;
        }
    }
    &s[..end]
}

/// A text [`field`] may cut to its own width and font, on purpose: `field` does the cutting, so the radio measures
/// it once; the clip checker gets it cut already. Not for a name font ([`crate::names::usable`] may swap it).
#[cfg(not(feature = "clipcheck"))]
#[inline(always)]
pub fn cut_ok<'a>(s: &'a [u8], _: &Font4, _: i32) -> &'a [u8] {
    s
}
#[cfg(feature = "clipcheck")]
pub use fit as cut_ok;

/// A fixed text of ours (a label, a help line), written to its room `w`: the radio doesn't measure it; host tests fail
/// where it doesn't fit ([`fit`]).
#[cfg(not(feature = "clipcheck"))]
#[inline(always)]
pub fn fixed<'a>(s: &'a [u8], _: &Font4, _: i32) -> &'a [u8] {
    s
}
#[cfg(feature = "clipcheck")]
pub use fit as fixed;

/// A line too long for `w` split in two for two lines (an e-mail, SETUP-11): before its '@' when both parts fit,
/// else where the first line is full; the second is cut to `w` too. Short enough: the line and nothing.
pub fn two_lines<'a>(s: &'a [u8], f: &Font4, w: i32) -> (&'a [u8], &'a [u8]) {
    let first = fit(s, f, w);
    if first.len() == s.len() {
        return (s, b"");
    }
    let at = s.iter().rposition(|&c| c == b'@').filter(|&i| i > 0 && i <= first.len());
    let cut = match at {
        Some(i) if text4_width(&s[i..], f) <= w => i,
        _ => first.len(),
    };
    (&s[..cut], fit(&s[cut..], f, w))
}

/// Where [`wrap`] and its kin end a line of `w` px: the last space the text before it fits up to; None with no such
/// space.
#[inline(never)]
pub fn word_cut(s: &[u8], f: &Font4, w: i32) -> Option<usize> {
    let mut cut = None;
    for (i, &c) in s.iter().enumerate() {
        if c == b' ' && text4_width(&s[..i], f) <= w {
            cut = Some(i);
        }
    }
    cut
}

/// How much of `s` the next wrapped line takes: all of it where it fits, else to its last whole word, else (a word
/// longer than the line) what fits of it, a character at least.
#[inline(never)]
pub fn line_end(s: &[u8], f: &Font4, w: i32) -> usize {
    if text4_width(s, f) <= w {
        return s.len();
    }
    word_cut(s, f, w).filter(|&i| i > 0).unwrap_or_else(|| fit(s, f, w).len().max(1))
}

/// Host tests: a word longer than the line, split inside it by [`line_end`]; nothing on the radio.
#[inline(always)]
#[allow(unused_variables)]
pub fn split_word(s: &[u8], cut: usize, f: &Font4, w: i32) {
    #[cfg(feature = "clipcheck")]
    if s.get(cut).is_some_and(|&c| c != b' ') {
        let word = s.split(|&c| c == b' ').next().unwrap_or(s);
        crate::clipcheck::note("word", word, w, text4_width(word, f));
    }
}

/// [`fit`] inside a widget: the text the caller gave is cut, which [`crate::clipcheck`] notes (a deliberate cut is
/// fitted by the caller first).
fn cut<'a>(s: &'a [u8], f: &Font4, w: i32) -> &'a [u8] {
    let r = fit(s, f, w);
    #[cfg(feature = "clipcheck")]
    if r.len() < s.len() {
        crate::clipcheck::note("cut", s, w, text4_width(s, f));
    }
    r
}

/// How [`field`] draws its text: font, colours and alignment. A call with constant ones passes
/// `const { &st(..) }`, one address in place of four arguments (the flash audit's #7, Nov 1).
pub struct Style {
    pub f: &'static Font4,
    pub fg: u16,
    pub bg: u16,
    pub align: Align,
}

/// A [`Style`].
pub const fn st(f: &'static Font4, fg: u16, bg: u16, align: Align) -> Style {
    Style { f, fg, bg, align }
}

/// Text in the box x..x+w, y0..y1: aligned, cut to fit, the rest of the box painted bg. The workhorse for
/// redrawing a value in place without clearing it first (no flicker). A thin shim: one body for every panel.
#[inline]
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn field(lcd: &mut impl Panel, x: i32, w: i32, y0: i32, y1: i32, baseline: i32, s: &[u8], st: &Style) -> i32 {
    field_at(lcd, x, w, y0, y1, baseline, s, st)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(feature = "clipcheck", track_caller)]
fn field_at(lcd: &mut dyn Panel, x: i32, w: i32, y0: i32, y1: i32, baseline: i32, s: &[u8], st: &Style) -> i32 {
    // UPD-31 (ferrite#636): measured, cut and cleared by the font that draws: a name font without its part draws
    // in UI_15B, narrower, and the box past it kept the end of a longer name
    let (f, fg, bg) = (crate::names::usable(st.f), st.fg, st.bg);
    clip_site!();
    let s = cut(s, f, w);
    let tw = text4_width(s, f);
    let tx = match st.align {
        Align::Left => x,
        Align::Right => x + w - tw,
        // the ink in the middle (an odd leftover pixel goes on the left, where the glyphs' anti-aliasing is
        // lighter), kept inside the box
        Align::Center => match text4_ink(s, f) {
            Some((l, r)) => (x + (w - (r - l) + 1) / 2 - l).clamp(x, (x + w - tw).max(x)),
            None => x + (w - tw) / 2,
        },
    };
    // (night red draws a LINE fill as an outlined box, so the ground beside the text was two more boxes)
    let ground = if crate::theme::outlined(bg) { BG } else { bg };
    lcd.fill(x, y0, tx - x, y1 - y0, ground);
    lcd.text4_rows(tx, baseline, s, f, fg, bg, y0, y1);
    // the box's rows above and below the font's line box
    let top = baseline - f.ascent as i32;
    lcd.fill(tx, y0, tw, top - y0, ground);
    lcd.fill(tx, top + f.line_h as i32, tw, y1 - top - f.line_h as i32, ground);
    lcd.fill(tx + tw, y0, x + w - tx - tw, y1 - y0, ground);
    tw
}

/// The 14 x 14 slot letter: filled for the active slot, outlined for the others.
pub fn badge(lcd: &mut impl Panel, x: i32, y: i32, slot: u8, filled: bool, bg: u16) {
    crate::canvas::banded(lcd, x, y, BADGE + 1, BADGE + 1, bg, move |b| badge_now(b, x, y, slot, filled, bg));
}

fn badge_now(lcd: &mut impl Panel, x: i32, y: i32, slot: u8, filled: bool, bg: u16) {
    let c = slot_colour(slot);
    let (fg, back) = if filled { (BLUE_FG, c) } else { (c, bg) };
    // 13 x 13: the 9 px letter sits 1 px from the top and bottom inside (an even box can't centre an odd
    // letter), and its 5 px strokes 3 px from each side (the glyph has a 1 px left bearing). The 14 px clear
    // wipes a box drawn at the old size.
    lcd.fill(x, y, BADGE + 1, BADGE + 1, bg);
    lcd.fill_r(x, y, BADGE, BADGE, 1, back);
    let lx = if crate::fonts::LARGE { 4 } else { 3 };
    lcd.text4_rows(x + lx, y + BADGE_BASE, &[LETTERS[slot as usize % 3]], &BODY_B, fg, back, y + 1, y + BADGE - 1);
    if !filled {
        lcd.frame_r(x, y, BADGE, BADGE, 1, c);
    }
}

/// An outlined tag ("RX", "EDIT") ending at x_right; returns its width. Night red fills it, black text on solid
/// red (DISP-18: a filled highlight, where the other themes have the outline's colour).
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn tag(lcd: &mut impl Panel, x_right: i32, y: i32, s: &[u8], c: u16, bg: u16) -> i32 {
    clip_site!();
    // 15 px tall so the 9 px capitals sit 2 px from the top and bottom inside (DISP-19)
    let w = text4_width(s, &BODY_B) + 10;
    let x = x_right - w;
    let night = crate::theme::get() == crate::theme::NIGHT_RED;
    crate::canvas::banded(lcd, x, y, w, TAG_H + 1, bg, move |b| {
        let back = if night { c } else { bg };
        field(b, x, w, y, y + TAG_H, y + TAG_H - 3 - crate::fonts::LARGE as i32, s, &st(&BODY_B, c, back, Align::Center));
        b.frame_r(x, y, w, TAG_H, 1, c);
    });
    w
}

/// A card's border, radius 3. Night red, where every border is the same red, draws the active card's 2 px
/// (DISP-18: a heavier outline marks it), the second line just outside, in the gap around the card, so the card's
/// content keeps its room; an inactive card's gap is `around` (the screen's ground).
#[allow(clippy::too_many_arguments)]
pub fn card_border(lcd: &mut impl Panel, x: i32, y: i32, w: i32, h: i32, c: u16, active: bool, around: u16) {
    lcd.frame_r(x, y, w, h, 3, c);
    if crate::theme::get() == crate::theme::NIGHT_RED {
        lcd.frame_r(x - 1, y - 1, w + 2, h + 2, 4, if active { c } else { around });
    }
}

/// An outlined chip ("NFM", "T 100.0"); returns its width.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn chip(lcd: &mut impl Panel, x: i32, y: i32, s: &[u8], fg: u16, bg: u16) -> i32 {
    clip_site!();
    let w = text4_width(s, &BODY) + 10;
    field(lcd, x, w, y, y + CHIP_H, y + BODY_ASC, s, &st(&BODY, fg, bg, Align::Center));
    lcd.frame_r(x, y, w, CHIP_H, 1, LINE);
    w
}

/// The big card's chip row in fixed slots (HOME-4): mode, tone, shift and power each keep their own x and width, so
/// a value coming or going never moves its neighbours; power is pinned to the right edge. Widths fit the widest
/// text each can show in BODY (7 px a character, 4 px padding each side): "NFM", "T 254.1", "R-12.5M" (a
/// reversed shift) and "No TX". x..x+w, all inside 15..226.
/// Ferrite Large's 10 px characters leave room for three: tone, shift and power; the mode chip goes (width 0).
pub const SLOT_MODE: (i32, i32) = if crate::fonts::LARGE { (15, 0) } else { (15, 36) };
/// (On a wide screen the tone's is 6 px wider: "T 100.0" filled it to its frame.)
pub const SLOT_TONE: (i32, i32) = if crate::fonts::LARGE { (15, if W > 240 { 80 } else { 74 }) } else { (54, 57) };
pub const SLOT_SHIFT: (i32, i32) = if crate::fonts::LARGE { (if W > 240 { 101 } else { 93 }, if W > 240 { 80 } else { 74 }) } else { (114, 57) };
pub const SLOT_POWER: (i32, i32) = if crate::fonts::LARGE { (W - 70, 56) } else { (W - 64, 50) };

/// A chip in a fixed slot (x, w) at y..y+17: the slot is cleared first, then a chip of the slot's full width when
/// `s` isn't empty, so a shorter value never leaves pixels behind.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn chip_slot(lcd: &mut impl Panel, slot: (i32, i32), y: i32, s: &[u8], fg: u16, frame: u16, bg: u16) {
    clip_site!();
    crate::canvas::banded(lcd, slot.0, y, slot.1, CHIP_H, bg, move |b| chip_slot_now(b, slot, y, s, fg, frame, bg));
}

fn chip_slot_now(lcd: &mut impl Panel, slot: (i32, i32), y: i32, s: &[u8], fg: u16, frame: u16, bg: u16) {
    let (x, w) = slot;
    lcd.fill(x, y, w, CHIP_H, bg);
    if !s.is_empty() {
        field(lcd, x + 1, w - 2, y + 1, y + CHIP_H - 1, y + BODY_ASC, cut(s, &BODY, w - 4), &st(&BODY, fg, bg, Align::Center));
        lcd.frame_r(x, y, w, CHIP_H, 1, frame);
    }
}

/// A row of chips in the box x..x+w, y..y+17.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn chips(lcd: &mut impl Panel, x: i32, y: i32, w: i32, items: &[&[u8]], bg: u16) {
    clip_site!();
    chips_sel(lcd, x, y, w, items, None, bg)
}

/// [`chips`] with one of them selected (accent text and outline): a row of choices such as MENU's Recent.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn chips_sel(lcd: &mut impl Panel, x: i32, y: i32, w: i32, items: &[&[u8]], sel: Option<usize>, bg: u16) {
    clip_site!();
    let mut cx = x;
    for (i, s) in items.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
        if cx + text4_width(s, &BODY) + 10 > x + w {
            #[cfg(feature = "clipcheck")]
            crate::clipcheck::note("dropped", s, x + w - cx, text4_width(s, &BODY) + 10);
            break;
        }
        let cw = chip(lcd, cx, y, s, if sel == Some(i) { BLUE } else { TEXT }, bg);
        if sel == Some(i) {
            lcd.frame_r(cx, y, cw, CHIP_H, 1, BLUE);
        }
        cx += cw + CHIP_GAP;
    }
    lcd.fill(cx, y, x + w - cx, CHIP_H, bg);
}

/// "146.520" in `big` and "00" in `small` on one baseline, painting only the digits' rows (the big font's line
/// box would reach into its neighbours) and clearing to x_end. The small digits (10 Hz) only where they end by
/// x_end: 1000 MHz and up on home's big card leaves them out. An 8.33 kHz channel name ([`freq::NAMED`], VFO-18.2)
/// has none. Returns where the text ends.
pub fn freq(
    lcd: &mut impl Panel,
    x: i32,
    x_end: i32,
    baseline: i32,
    f: Freq10,
    big: &'static Font4,
    small: &'static Font4,
    fg: u16,
    fg_small: u16,
    bg: u16,
) -> i32 {
    let mut b = [0u8; 16];
    let n = freq::format(f & !freq::NAMED, &mut b);
    let split = n.saturating_sub(3);
    let h = digit_h(big);
    let (y0, y1) = (baseline - h, baseline + 1);
    let w = lcd.text4_rows(x, baseline, &b[..split], big, fg, bg, y0, y1);
    let sx = x + w + 4;
    lcd.fill(x + w, y0, 4, y1 - y0, bg);
    let hs = digit_h(small);
    let tail = &b[split + 1..n];
    let tail = if f & freq::NAMED == 0 && sx + text4_width(tail, small) <= x_end { tail } else { &[] };
    lcd.fill(sx, y0, text4_width(tail, small), h - hs, bg);
    let ws = lcd.text4_rows(sx, baseline, tail, small, fg_small, bg, baseline - hs, y1);
    lcd.fill(sx + ws, y0, x_end - sx - ws, y1 - y0, bg);
    sx + ws
}

/// [`freq`] centred between `x` and `x_end`, the space left of it cleared too. Returns where the text ends.
#[allow(clippy::too_many_arguments)]
pub fn freq_centred(
    lcd: &mut impl Panel,
    x: i32,
    x_end: i32,
    baseline: i32,
    f: Freq10,
    big: &'static Font4,
    small: &'static Font4,
    fg: u16,
    fg_small: u16,
    bg: u16,
) -> i32 {
    let w = freq_width(f, big, small);
    let sx = (x + (x_end - x - w) / 2).max(x);
    let (y0, y1) = (baseline - digit_h(big), baseline + 1);
    lcd.fill(x, y0, sx - x, y1 - y0, bg);
    self::freq(lcd, sx, x_end, baseline, f, big, small, fg, fg_small, bg)
}

/// How wide [`freq`] draws `f` when its small digits fit: "146.520", 4 px, "00".
pub fn freq_width(f: Freq10, big: &'static Font4, small: &'static Font4) -> i32 {
    let mut b = [0u8; 16];
    let n = freq::format(f & !freq::NAMED, &mut b);
    let split = n.saturating_sub(3);
    let tail = if f & freq::NAMED == 0 { &b[split + 1..n] } else { &[] };
    text4_width(&b[..split], big) + 4 + text4_width(tail, small)
}

/// Height of a digit above the baseline.
pub fn digit_h(f: &Font4) -> i32 {
    f.glyph('0' as u32).map_or(f.ascent as i32, |g| -g.y())
}

/// "146.520" (three decimals), for compact lines; an 8.33 kHz channel name ([`freq::NAMED`]) as it is.
pub fn freq3(f: Freq10) -> Buf<12> {
    let mut b = [0u8; 16];
    let n = freq::format(f & !freq::NAMED, &mut b);
    Buf::from(&b[..n.saturating_sub(3)])
}

/// The S-meter: 20 segments 8 px wide on a 10 px pitch, 8 px tall. Only segments between the old and new
/// level are drawn (None: all of them).
pub const METER_SEGS: u8 = 20;
/// The meter's width: the last segment ends 8 px after its 10 px step (ferrite#430: clearing 200 px cut into the
/// label beside it).
pub const METER_W: i32 = (METER_SEGS as i32 - 1) * 10 + 8;
pub fn meter(lcd: &mut impl Panel, x: i32, y: i32, old: Option<u8>, lit: u8, on: u16, bg: u16) {
    let (a, b) = match old {
        Some(o) => (o.min(lit), o.max(lit)),
        None => (0, METER_SEGS),
    };
    if old.is_none() {
        // the whole meter in one band: the gaps' background and every segment (DISP-25)
        crate::canvas::banded(lcd, x, y, METER_W, 8, bg, move |band| meter_segs(band, x, y, 0, METER_SEGS, lit, on));
    } else {
        meter_segs(lcd, x, y, a, b, lit, on);
    }
}

/// [`meter`] with a held peak: `peak` (a level as [`meter_level`] gives, 0 none) above the live bar marks its top
/// segment, drawn empty with an amber stripe down its middle so it reads apart from the bar and from an empty
/// segment in every theme (night red and cyberpunk draw green and amber alike; night red outlines the empty segment
/// around the stripe). `old` is the (lit, peak) last drawn: only the segments whose look changed are drawn (None:
/// all of them, in one band).
pub fn meter_peak(lcd: &mut impl Panel, x: i32, y: i32, old: Option<(u8, u8)>, now: (u8, u8), on: u16, bg: u16) {
    let on = if crate::theme::outlined(on) { SUB } else { on };
    match old {
        None => crate::canvas::banded(lcd, x, y, METER_W, 8, bg, move |band| {
            for i in 0..METER_SEGS {
                peak_seg(band, x + i as i32 * 10, y, seg_look(i, now), on);
            }
        }),
        Some(was) => {
            for i in 0..METER_SEGS {
                let look = seg_look(i, now);
                if look != seg_look(i, was) {
                    // DISP-25: off-screen, sent once: a lit segment becoming the peak showed its empty colour
                    // under the peak's mark for a moment (ferrite#294's sim runs)
                    let sx = x + i as i32 * 10;
                    crate::canvas::banded(lcd, sx, y, 8, 8, bg, move |band| peak_seg(band, sx, y, look, on));
                }
            }
        }
    }
}

/// [`meter_peak`] sized for a row (a landscape screen's home rows): segments `seg` px wide on a `seg + 2` px
/// pitch, 8 px tall, the peak's stripe 2 px wide down the middle. Only landscape layouts call it (generic: nothing
/// of it in a build that doesn't).
#[allow(clippy::too_many_arguments)]
pub fn meter_peak_sized(lcd: &mut impl Panel, x: i32, y: i32, seg: i32, old: Option<(u8, u8)>, now: (u8, u8), on: u16, bg: u16) {
    let on = if crate::theme::outlined(on) { SUB } else { on };
    let pitch = seg + 2;
    match old {
        None => crate::canvas::banded(lcd, x, y, METER_SEGS as i32 * pitch, 8, bg, move |band| {
            for i in 0..METER_SEGS {
                sized_seg(band, x + i as i32 * pitch, y, seg, seg_look(i, now), on);
            }
        }),
        Some(was) => {
            for i in 0..METER_SEGS {
                let look = seg_look(i, now);
                if look != seg_look(i, was) {
                    let sx = x + i as i32 * pitch;
                    crate::canvas::banded(lcd, sx, y, seg, 8, bg, move |band| sized_seg(band, sx, y, seg, look, on));
                }
            }
        }
    }
}

/// [`meter_peak_sized`] whole, straight into what `lcd` is (a band already off the screen, its ground painted): no
/// band of its own, the gaps left as they are.
pub fn meter_peak_in(lcd: &mut impl Panel, x: i32, y: i32, seg: i32, now: (u8, u8), on: u16) {
    let on = if crate::theme::outlined(on) { SUB } else { on };
    for i in 0..METER_SEGS {
        sized_seg(lcd, x + i as i32 * (seg + 2), y, seg, seg_look(i, now), on);
    }
}

fn sized_seg(lcd: &mut impl Panel, x: i32, y: i32, seg: i32, look: u8, on: u16) {
    lcd.fill_r(x, y, seg, 8, 1, if look == 1 { on } else { LINE });
    if look == 2 {
        lcd.fill(x + seg / 2 - 1, y, 2, 8, AMBER);
    }
}

/// Segment `i` (from 0) of a meter showing `(lit, peak)`: 0 empty, 1 lit, 2 the held peak.
fn seg_look(i: u8, (lit, peak): (u8, u8)) -> u8 {
    if i < lit {
        1
    } else if peak > lit && i + 1 == peak {
        2
    } else {
        0
    }
}

fn peak_seg(lcd: &mut impl Panel, x: i32, y: i32, look: u8, on: u16) {
    lcd.fill_r(x, y, 8, 8, 1, if look == 1 { on } else { LINE });
    if look == 2 {
        lcd.fill(x + 2, y, 4, 8, AMBER);
    }
}

fn meter_segs(lcd: &mut impl Panel, x: i32, y: i32, a: u8, b: u8, lit: u8, on: u16) {
    // DISP-18: night red outlines a DIM fill, which would read as empty: lit segments are solid there
    let on = if crate::theme::outlined(on) { SUB } else { on };
    for i in a..b.min(METER_SEGS) {
        lcd.fill_r(x + i as i32 * 10, y, 8, 8, 1, if i < lit { on } else { LINE });
    }
}

/// dBm to lit segments: S0 (-127 dBm) to S9 (-73 dBm) over the first 17, then 20 dB per segment to S9 + 60.
pub fn meter_level(dbm: i16) -> u8 {
    let d = dbm as i32;
    if d <= -127 {
        0
    } else if d <= -73 {
        ((d + 127) * 17 / 54) as u8
    } else {
        (17 + (d + 73) / 20).min(METER_SEGS as i32) as u8
    }
}

/// SQL-12.3: the level as a number, "-93 dBm".
pub fn dbm_text(dbm: i16) -> Buf<12> {
    let mut b = Buf::new();
    let _ = ufmt::uwrite!(b, "{} dBm", dbm.clamp(-140, 20));
    b
}

/// "S7", "S9", "+20".
pub fn s_text(dbm: i16) -> Buf<4> {
    let mut b = Buf::new();
    let d = dbm as i32;
    if d < -63 {
        let s = ((d + 127).max(0) / 6).min(9);
        let _ = ufmt::uwrite!(b, "S{}", s);
    } else {
        let _ = ufmt::uwrite!(b, "+{}", ((d + 73) / 10 * 10).min(60));
    }
    b
}

/// One line of text with keys in bold: `key` (arrows as triangles), then `label`. Returns the width.
pub fn key_label(lcd: &mut impl Panel, x: i32, baseline: i32, key: &str, label: &str, bg: u16, draw: bool) -> i32 {
    key_label_in(lcd, x, baseline, key, label, (KEYS, SUB, bg), draw)
}

/// [`key_label`] in other colours: the key's, the label's and the background (Low Power Mode's amber band).
#[allow(clippy::too_many_arguments)]
pub fn key_label_in(lcd: &mut impl Panel, x: i32, baseline: i32, key: &str, label: &str, (kc, lc, bg): (u16, u16, u16), draw: bool) -> i32 {
    let key = shown_key(key);
    let (y0, y1) = (baseline - INK_UP, baseline + INK_DOWN);
    let mut px = x;
    for part in key.as_bytes().split_inclusive(|&c| (0x18..=0x1b).contains(&c)) {
        let (text, arrow) = match part.last() {
            Some(&c) if (0x18..=0x1b).contains(&c) => (&part[..part.len() - 1], Some(c)),
            _ => (part, None),
        };
        if draw {
            px += lcd.text4_rows(px, baseline, text, &BODY_B, kc, bg, y0, y1);
        } else {
            px += text4_width(text, &BODY_B);
        }
        if let Some(c) = arrow {
            if draw {
                lcd.fill(px, y0, BODY_ADV, y1 - y0, bg);
                let dir = [0, 1, 3, 2][(c - 0x18) as usize];
                lcd.tri(px, baseline - BODY_ADV, BODY_ADV - 1, dir, kc);
            }
            px += BODY_ADV;
        }
    }
    if !label.is_empty() {
        if draw {
            lcd.fill(px, y0, 4, y1 - y0, bg);
            px += 4;
            px += lcd.text4_rows(px, baseline, label.as_bytes(), &BODY, lc, bg, y0, y1);
        } else {
            px += 4 + text4_width(label.as_bytes(), &BODY);
        }
    }
    px - x
}

/// A line like "Hold V/M save this VFO as a channel" at x, the rest of the row to x_end cleared.
pub fn key_line(lcd: &mut impl Panel, x: i32, x_end: i32, baseline: i32, key: &str, label: &str, bg: u16) {
    let w = key_label(lcd, x, baseline, key, label, bg, true);
    lcd.fill(x + w, baseline - INK_UP, x_end - x - w, INK_UP + INK_DOWN, bg);
}

/// The hint bar holds at most this many key + label pairs (KEY-9): more overflow 240 px in the 12 px font.
pub const HINT_MAX: usize = 3;

/// The hint bar's width for these pairs, with the smallest gap between them; it fits when this is at most W - 16 (8 px
/// margins).
pub fn hint_width(lcd: &mut impl Panel, items: &[(&str, &str)]) -> i32 {
    items.iter().map(|(k, l)| key_label(lcd, 0, 0, k, l, BG, false) + HINT_GAP).sum::<i32>() - HINT_GAP
}

/// The least between two hints.
pub const HINT_GAP: i32 = if crate::fonts::LARGE { 6 } else { 8 };

/// Something drawn in the hint bar's place (the RM-08's C strip): host tests' clip check counts its writes to those
/// rows as the hint bar's (a zero-size guard on the radio).
pub struct HintOwn(#[cfg(feature = "clipcheck")] #[allow(dead_code)] crate::clipcheck::HintArea);

pub fn hint_own() -> HintOwn {
    HintOwn(
        #[cfg(feature = "clipcheck")]
        crate::clipcheck::HintArea::new(),
    )
}

/// [`hint_own`] for a band that starts at row `y`, a few over the hint bar's, for the rest of the frame.
#[inline(always)]
pub fn hint_from(_y: i32) {
    #[cfg(feature = "clipcheck")]
    crate::clipcheck::hint_from(_y);
}

/// A frame starts (the simulator calls it): host tests' clip check judges the hint bar's rows per frame; nothing on
/// the radio.
#[inline(always)]
pub fn clip_frame() {
    #[cfg(feature = "clipcheck")]
    crate::clipcheck::frame();
}

/// The whole screen drawn from blank, for host tests' overlap check ([`crate::overlap`]): `draw` is called only there;
/// nothing on the radio.
#[inline(always)]
#[allow(unused_variables)]
pub fn overlap_frame(draw: impl FnOnce(&mut dyn Panel)) {
    #[cfg(feature = "clipcheck")]
    crate::overlap::frame(draw);
}

/// What the App is about to draw, for host tests' list of the states drawn ([`crate::overlap::drawn`]): `say` is called
/// only there; nothing on the radio.
#[inline(always)]
#[allow(unused_variables)]
pub fn overlap_state(say: impl Fn(&mut dyn core::fmt::Write) -> core::fmt::Result) {
    #[cfg(feature = "clipcheck")]
    crate::overlap::drawn(&say);
}

/// A drawing whose own parts overlap on purpose (an icon's, a chart's labels over its lines), while the guard lives:
/// host tests' overlap check ([`crate::overlap`]) passes them, not what they cover around them. The call site says why.
/// Zero-sized on the radio.
pub struct OverlapOk(#[cfg(feature = "clipcheck")] #[allow(dead_code)] crate::overlap::Allow);

pub fn overlap_ok() -> OverlapOk {
    OverlapOk(
        #[cfg(feature = "clipcheck")]
        crate::overlap::Allow::new(),
    )
}

/// A box a screen draws over its own rows on purpose (a question, a picker), while the guard lives: host tests' overlap
/// check lets it cover them, as a popup's. Zero-sized on the radio.
pub struct OverScreen(#[cfg(feature = "clipcheck")] #[allow(dead_code)] crate::overlap::Cover);

pub fn over_screen() -> OverScreen {
    OverScreen(
        #[cfg(feature = "clipcheck")]
        crate::overlap::Cover::new(),
    )
}

/// Host tests: a line of values wrapped at `cut` with a number's unit alone on the next line ("10.0" / "ms"; running
/// text may break there); nothing on the radio.
#[inline(always)]
#[allow(unused_variables)]
pub fn lone_unit(s: &[u8], cut: usize) {
    #[cfg(feature = "clipcheck")]
    if cut < s.len() && s[..cut].last().is_some_and(u8::is_ascii_digit) {
        let rest = s[cut..].trim_ascii_start();
        let (word, after) = rest.split_at(rest.iter().position(|&c| c == b' ').unwrap_or(rest.len()));
        if (after.is_empty() || after.starts_with(" \u{b7}".as_bytes())) && [b"ms".as_slice(), b"s", b"min", b"h", b"Hz", b"kHz", b"MHz", b"dB", b"dBm", b"m", b"km", b"mi", b"ft", b"V", b"W"].contains(&word) {
            crate::clipcheck::note("unit", s, cut as i32, 0);
        }
    }
}

/// A clipped text, for drawing code outside this crate: `note` gives the kind (as [`crate::clipcheck`] has them),
/// the text, its room and its width. Called only in host tests: nothing on the radio, not even the arguments.
#[inline(always)]
#[allow(unused_variables)]
pub fn clip_note<'a>(note: impl FnOnce() -> (&'static str, &'a [u8], i32, i32)) {
    #[cfg(feature = "clipcheck")]
    {
        let (kind, text, room, width) = note();
        crate::clipcheck::note(kind, text, room, width);
    }
}

/// The hint bar (KEY-9): up to [`HINT_MAX`] key + label pairs, the first at the left margin, the last at the
/// right, the one between centred in the gap.
pub fn hint_bar(lcd: &mut impl Panel, items: &[(&str, &str)]) {
    #[cfg(feature = "clipcheck")]
    let _own = crate::clipcheck::HintArea::bar();
    // Off-screen, sent once (DISP-25): the key boxes were drawn over their own blank.
    crate::canvas::banded(lcd, 0, HINT_Y, W, HINT_H, BG, move |b| hint_bar_now(b, items));
}

fn hint_bar_now(lcd: &mut impl Panel, items: &[(&str, &str)]) {
    let _bar = overlap_ok(); // the rule over a tall "/" in 16 px (KEY-9.2, below)
    let base = HINT_Y + HINT_BASE; // text rows HINT_Y + 2 .. HINT_Y + HINT_H - 1
    lcd.fill(0, HINT_Y + 1, W, 1, BG);
    lcd.fill(0, HINT_Y + HINT_H - 1, W, 1, BG);
    hint_bar_pairs(lcd, base, items);
    // KEY-9.2: the rule last: Ferrite Large's labels reach up to HINT_Y (their baseline 14 rows down, the bezel's
    // margin below), and drawn after it they broke it above each label.
    lcd.fill(0, HINT_Y, W, 1, RULE);
}

fn hint_bar_pairs(lcd: &mut impl Panel, base: i32, items: &[(&str, &str)]) {
    let n = items.len().min(HINT_MAX);
    let mut w = [0i32; HINT_MAX];
    for i in 0..n {
        w[i] = key_label(lcd, 0, base, items[i].0, items[i].1, BG, false);
    }
    let total: i32 = w[..n].iter().sum();
    // host tests: the set is made to fit where it is written (the app's `hints!`)
    #[cfg(feature = "clipcheck")]
    if total + (if crate::fonts::LARGE { HINT_GAP } else { 4 }) * (n as i32 - 1) > W - 16 || items.iter().any(|&(k, l)| l.is_empty() && k != "BACK") {
        crate::clipcheck::note("hintword", items.iter().map(|(k, l)| std::format!("{k} {l}")).collect::<std::vec::Vec<_>>().join(" | ").as_bytes(), W - 16, total);
    }
    let gap = if n > 1 { (W - 16 - total) / (n as i32 - 1) } else { 0 };
    let (mut x, mut end) = (8, 0);
    for i in 0..n {
        if i == n - 1 && n > 1 {
            x = W - 8 - w[i];
        }
        lcd.fill(end, HINT_Y + 2, x - end, HINT_H - 3, BG);
        key_label(lcd, x, base, items[i].0, items[i].1, BG, true);
        end = x + w[i];
        x = end + gap;
    }
    lcd.fill(end, HINT_Y + 2, W - end, HINT_H - 3, BG);
}

/// The manual's QR code (HELP-2) at x, y, `scale` px a module, with the 4-module quiet zone: inverted, the code's
/// dark modules in the theme's text colour on its background (decided Oct 8, 2026), so night red stays red (daylight,
/// dark on white, is a plain code). Phone cameras read inverted codes. Dark modules go out as runs along each row. Returns the side in px.
pub fn manual_qr(lcd: &mut impl Panel, x: i32, y: i32, scale: i32) -> i32 {
    use crate::qr::{MANUAL_QR, QR_SIZE};
    let side = (QR_SIZE + 8) * scale;
    lcd.fill(x, y, side, side, BG);
    let (x0, y0) = (x + 4 * scale, y + 4 * scale);
    for (r, &bits) in MANUAL_QR.iter().enumerate() {
        let mut c = 0;
        while c < QR_SIZE {
            let dark = |c: i32| bits >> (QR_SIZE - 1 - c) & 1 != 0;
            if !dark(c) {
                c += 1;
                continue;
            }
            let start = c;
            while c < QR_SIZE && dark(c) {
                c += 1;
            }
            lcd.fill(x0 + start * scale, y0 + r as i32 * scale, (c - start) * scale, scale, TEXT);
        }
    }
    side
}

/// The envelope: 12 x 9.
pub fn envelope(lcd: &mut impl Panel, x: i32, y: i32, c: u16) {
    let _icon = overlap_ok(); // one icon's parts
    lcd.frame(x, y, 12, 9, c);
    lcd.line(x + 1, y + 1, x + 5, y + 5, c);
    lcd.line(x + 6, y + 5, x + 10, y + 1, c);
}

/// A bell, 11 x 11 (alert tone; with `slash`, alerts paused: SBAR-18).
pub fn bell(lcd: &mut impl Panel, x: i32, y: i32, c: u16, bg: u16, slash: bool) {
    let _icon = overlap_ok(); // one icon's parts
    lcd.fill(x, y, 11, 11, bg);
    lcd.fill_r(x + 2, y + 1, 7, 8, 3, c);
    lcd.fill(x + 1, y + 7, 9, 2, c);
    lcd.fill(x + 4, y + 9, 3, 2, c);
    lcd.fill_r(x + 4, y + 3, 3, 4, 1, bg);
    if slash {
        lcd.line(x, y, x + 10, y + 10, bg);
        lcd.line(x + 1, y, x + 10, y + 9, c);
    }
}

/// A warning triangle, 13 x 12, with its "!" in bg.
pub fn warn_icon(lcd: &mut impl Panel, x: i32, y: i32, c: u16, bg: u16) {
    let _icon = overlap_ok(); // one icon's parts
    for i in 0..12 {
        let n = i / 2;
        lcd.fill(x + 6 - n, y + i, 2 * n + 1, 1, c);
    }
    lcd.fill(x + 6, y + 4, 1, 4, bg);
    lcd.fill(x + 6, y + 9, 1, 2, bg);
}

/// A progress bar: `pct` of w filled in `c`, the rest LINE.
pub fn progress(lcd: &mut impl Panel, x: i32, y: i32, w: i32, h: i32, pct: u8, c: u16) {
    let f = w * pct.min(100) as i32 / 100;
    lcd.fill(x, y, f, h, c);
    lcd.fill(x + f, y, w - f, h, LINE);
}

/// Text wrapped on words into lines `step` apart from `baseline`, in the box x..x+w, rows y0..y1; the rest of
/// the box painted bg. Returns the lines used.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn wrap(lcd: &mut impl Panel, x: i32, w: i32, y0: i32, y1: i32, baseline: i32, step: i32, s: &[u8], f: &'static Font4, fg: u16, bg: u16) -> i32 {
    clip_site!();
    // Ferrite Large: a step laid out for the 12 px text spaces the bigger lines apart
    let step = if crate::fonts::LARGE { step.max(f.line_h as i32 - 3) } else { step };
    let (mut rest, mut base, mut n) = (s, baseline, 0);
    let top = baseline - f.ascent as i32;
    lcd.fill(x, y0, w, top - y0, bg);
    let mut y = top;
    while y < y1 {
        let cut = line_end(rest, f, w);
        split_word(rest, cut, f, w);
        lone_unit(rest, cut);
        let line = &rest[..cut];
        // (Ferrite Large: the bigger lines' boxes overlap by 3 rows, so each keeps its descenders and the next starts
        // under them)
        let bottom = (base - f.ascent as i32 + step + 2 * crate::fonts::LARGE as i32).min(y1);
        field(lcd, x, w, y, bottom, base, line, &st(f, fg, bg, Align::Left));
        if !line.is_empty() {
            n += 1;
        }
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        y = bottom;
        base += step;
    }
    #[cfg(feature = "clipcheck")]
    if !rest.is_empty() {
        crate::clipcheck::note("lines", s, w * n, text4_width(s, f));
    }
    n
}

/// A toast in place of the hint bar (HOME-9): bold head, then body.
/// The largest box [`popup`] draws (x, y, w, h), for clearing it.
pub const POPUP_BOX: (i32, i32, i32, i32) = (crate::fonts::POPUP_X, POPUP_MID - POPUP_H / 2, W - 2 * crate::fonts::POPUP_X, POPUP_H);
/// The box's height with a value under the name: the RM-08's value in 26 px (bench feedback Dec 8, 2026: "larger
/// font please").
const POPUP_H: i32 = if crate::fonts::LARGE { 80 } else { 64 };
/// The content area's middle row (160 on the RT-950), which the popup is centred on.
const POPUP_MID: i32 = (SBAR_H + HINT_Y) / 2;

/// A hold-digit shortcut's popup in the middle of the content area (HOME-8): what ran, and under it the new
/// value when it has one.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn popup(lcd: &mut impl Panel, head: &[u8], body: &[u8]) {
    clip_site!();
    let (x, _, w, _) = POPUP_BOX;
    let (y, h) = if body.is_empty() { (POPUP_MID - 22, 44) } else { (POPUP_BOX.1, POPUP_H) };
    // Off-screen: the box keeps whatever was under its rounded corners (DISP-25).
    crate::canvas::banded_over(lcd, x, y, w, h, move |b| popup_now(b, head, body));
}

fn popup_now(lcd: &mut impl Panel, head: &[u8], body: &[u8]) {
    let (x, _, w, _) = POPUP_BOX;
    let (y, h) = if body.is_empty() { (POPUP_MID - 22, 44) } else { (POPUP_BOX.1, POPUP_H) };
    lcd.fill_r(x, y, w, h, 4, BLUE);
    lcd.fill_r(x + 1, y + 1, w - 2, h - 2, 3, TOAST);
    let hb = if body.is_empty() { y + 28 } else { y + 26 };
    lcd.text4_aligned(W / 2, hb, Align::Center, cut(head, &TITLE, w - 16), &TITLE, TEXT, TOAST);
    if crate::fonts::LARGE && !body.is_empty() {
        // the value in the name font's 26 px where it has every character and it fits, else in TITLE's 20, else
        // (Ferrite XL's narrower box) in BODY's 16
        let big = body.iter().all(|&c| crate::assets::NAME_26.has(c as char)) && text4_width(body, &crate::assets::NAME_26) <= w - 16;
        let f = if big { &crate::assets::NAME_26 } else if text4_width(body, &TITLE) <= w - 16 { &TITLE } else { &BODY };
        if crate::fonts::TOAST_TALL && text4_width(body, f) > w - 16 {
            // (Ferrite XL: a value too long for the box's line on two, centred)
            let (a, b) = popup_split(body, w - 16);
            lcd.text4_aligned(W / 2, y + 51, Align::Center, a, &BODY, TEXT, TOAST);
            lcd.text4_aligned(W / 2, y + 70, Align::Center, cut(b, &BODY, w - 16), &BODY, TEXT, TOAST);
            return;
        }
        lcd.text4_aligned(W / 2, y + 64, Align::Center, cut(body, f, w - 16), f, TEXT, TOAST);
    } else if !body.is_empty() {
        lcd.text4_aligned(W / 2, y + 50, Align::Center, cut(body, &BODY, w - 16), &BODY, TEXT, TOAST);
    }
}

/// Whether a toast's head and body fit the hint bar's one line as [`toast`] lays them out, with nothing cut
/// (HOME-9, INBOX-1); the toast tests check every toast against it.
pub fn toast_fits(head: &[u8], body: &[u8], icon: bool) -> bool {
    if crate::fonts::TOAST_TALL && toast_one(head, body, icon).is_none() {
        return toast_split(head, body, icon).is_some();
    }
    let x = if icon { 26 } else { 8 };
    let hw = text4_width(head, &BODY_B);
    if hw > W - 8 - x {
        return false;
    }
    body.is_empty() || text4_width(body, &BODY) <= W - 8 - (x + hw + 7)
}

/// The room [`toast`] leaves its body after `head`, in pixels (0: none): to [`fit`] a body that isn't ours (a
/// message, an alert's event) to it.
pub fn toast_room(head: &[u8], icon: bool) -> i32 {
    if crate::fonts::TOAST_TALL {
        return W - 16; // (Ferrite XL: a body that doesn't fit after the head goes on its own line, `toast_split`)
    }
    let x = if icon { 26 } else { 8 } + text4_width(head, &BODY_B);
    if x < W - 15 {
        W - 8 - (x + 7)
    } else {
        0
    }
}

/// Whether a shortcut popup's head and body fit their lines as [`popup`] lays them out (HOME-8).
pub fn popup_fits(head: &[u8], body: &[u8]) -> bool {
    let w = POPUP_BOX.2 - 16;
    if crate::fonts::TOAST_TALL && text4_width(body, &BODY) > w {
        return text4_width(head, &TITLE) <= w && text4_width(popup_split(body, w).1, &BODY) <= w;
    }
    text4_width(head, &TITLE) <= w && text4_width(body, &BODY) <= w
}

/// Ferrite XL: a popup's value split for its two lines, at the last space that leaves the first within `w` px.
fn popup_split(s: &[u8], w: i32) -> (&[u8], &[u8]) {
    match word_cut(s, &BODY, w) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (fit(s, &BODY, w), b""),
    }
}

#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn toast(lcd: &mut impl Panel, head: &[u8], body: &[u8], icon: bool) {
    clip_site!();
    #[cfg(feature = "clipcheck")]
    let _own = crate::clipcheck::HintArea::new();
    if toast_tall(head, body, icon) {
        return crate::canvas::banded(lcd, 0, HINT_Y - TOAST_UP, W, HINT_H + TOAST_UP, TOAST, move |b| toast_two(b, head, body, icon));
    }
    crate::canvas::banded(lcd, 0, HINT_Y, W, HINT_H, TOAST, move |b| toast_now(b, head, body, icon));
}

/// Ferrite XL ([`crate::fonts::TOAST_TALL`]): the rows a toast too long for the hint bar's one line takes above it
/// for its second line.
pub const TOAST_UP: i32 = 20;

/// Whether [`toast`] draws this one on two lines (Ferrite XL's 16 px text: about 22 characters across the hint bar,
/// so a head and body that don't fit one line take a second above it, nothing cut). Always false elsewhere.
pub fn toast_tall(head: &[u8], body: &[u8], icon: bool) -> bool {
    crate::fonts::TOAST_TALL && toast_one(head, body, icon).is_none()
}

/// A toast's one line, where it fits: the left edge of the head.
fn toast_one(head: &[u8], body: &[u8], icon: bool) -> Option<i32> {
    let x = if icon { 26 } else { 8 };
    let hw = text4_width(head, &BODY_B);
    let fits = hw <= W - 8 - x && (body.is_empty() || text4_width(body, &BODY) <= W - 8 - (x + hw + 7));
    fits.then_some(x)
}

/// A two-line toast's split: the head and as many of the body's words as fit after it on the upper line, the rest on
/// the lower (the hint bar's) line; None where the rest doesn't fit either.
fn toast_split<'a>(head: &[u8], body: &'a [u8], icon: bool) -> Option<(&'a [u8], &'a [u8])> {
    let x = if icon { 26 } else { 8 };
    let hw = text4_width(head, &BODY_B);
    if hw > W - 8 - x {
        return None;
    }
    if text4_width(body, &BODY) <= W - 16 {
        return Some((&body[..0], body)); // the head on its line, the body whole on the next
    }
    let room = W - 8 - (x + hw + 7);
    // the longest start of the body, ended at a space, that fits after the head (none: all of it below)
    let cut = word_cut(body, &BODY, room);
    let (a, b) = match cut {
        Some(i) => (&body[..i], &body[i + 1..]),
        None => (&body[..0], body),
    };
    (text4_width(b, &BODY) <= W - 16).then_some((a, b))
}

/// [`toast`] on two lines (Ferrite XL): the head and the body's first words on the upper line, the rest on the hint
/// bar's.
fn toast_two(lcd: &mut impl Panel, head: &[u8], body: &[u8], icon: bool) {
    let top = HINT_Y - TOAST_UP;
    lcd.fill(0, top, W, 1, BLUE);
    lcd.fill(0, top + 1, W, HINT_H + TOAST_UP - 1, TOAST);
    let mut x = 8;
    if icon {
        envelope(lcd, x, top + 6, BLUE);
        x += 18;
    }
    let (a, b) = toast_split(head, body, icon).unwrap_or((b"", body));
    let base = HINT_Y - 4;
    x += lcd.text4_rows(x, base, fit(head, &BODY_B, W - 8 - x), &BODY_B, TEXT, TOAST, top + 1, HINT_Y);
    if !a.is_empty() {
        lcd.text4_rows(x + 7, base, a, &BODY, TEXT, TOAST, top + 1, HINT_Y);
    }
    lcd.text4_rows(8, HINT_Y + HINT_BASE, fit(b, &BODY, W - 16), &BODY, TEXT, TOAST, HINT_Y, HINT_Y + HINT_H);
}

fn toast_now(lcd: &mut impl Panel, head: &[u8], body: &[u8], icon: bool) {
    if crate::fonts::LARGE {
        return toast_large(lcd, head, body, icon);
    }
    lcd.fill(0, HINT_Y, W, 1, BLUE);
    lcd.fill(0, HINT_Y + 1, W, HINT_H - 1, TOAST);
    let mut x = 8;
    if icon {
        envelope(lcd, x, HINT_Y + 6 + (HINT_H - 20) / 2, BLUE);
        x += 18;
    }
    let base = HINT_Y + HINT_BASE;
    x += lcd.text4_rows(x, base, cut(head, &BODY_B, W - 8 - x), &BODY_B, TEXT, TOAST, HINT_Y + 1, HINT_Y + HINT_H);
    if !body.is_empty() && x < W - 15 {
        x += if head.is_empty() { 0 } else { 7 }; // a body alone starts where a head would
        lcd.text4_rows(x, base, cut(body, &BODY, W - 8 - x), &BODY, TEXT, TOAST, HINT_Y + 1, HINT_Y + HINT_H);
    }
}

/// [`toast`] in Ferrite Large: the head whole where it fits, then as much of the body as fits after it (fitted on
/// purpose: the bigger text holds about 22 characters across, and a toast stays one line, UI rule 7).
fn toast_large(lcd: &mut impl Panel, head: &[u8], body: &[u8], icon: bool) {
    lcd.fill(0, HINT_Y, W, 1, BLUE);
    lcd.fill(0, HINT_Y + 1, W, HINT_H - 1, TOAST);
    let mut x = 8;
    if icon {
        envelope(lcd, x, HINT_Y + 6, BLUE);
        x += 18;
    }
    let base = HINT_Y + HINT_BASE + 1; // ("V/M": the stroke clear of the rule)
    x += lcd.text4_rows(x, base, fit(head, &BODY_B, W - 8 - x), &BODY_B, TEXT, TOAST, HINT_Y + 1, HINT_Y + HINT_H);
    if !body.is_empty() && x < W - 15 {
        x += if head.is_empty() { 0 } else { 7 };
        lcd.text4_rows(x, base, fit_name(body, &BODY, W - 8 - x), &BODY, TEXT, TOAST, HINT_Y + 1, HINT_Y + HINT_H);
    }
}

/// A menu row: number, name (with a dot when not default, MENU-12), value at the right. Selected rows are
/// filled blue; greyed rows (MENU-14) draw their name dim.
pub struct Row<'a> {
    pub num: Option<u8>,
    pub name: &'a [u8],
    pub value: &'a [u8],
    pub dot: bool,
    pub selected: bool,
    pub grey: bool,
}

#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn list_row(lcd: &mut impl Panel, y: i32, h: i32, r: &Row, cue: Cue, big: bool) {
    clip_site!();
    crate::canvas::banded(lcd, 0, y, W, h, BG, move |b| {
        list_row_now(b, y, h, r, big);
        cue.draw(b);
    });
}

/// [`list_row`] in a column (x .. x + wd) instead of the screen's width: a short screen's menu in two columns or a
/// list beside its detail. No scroll cue. Only landscape layouts call it (generic: nothing of it in a build that
/// doesn't).
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn list_row_in(lcd: &mut impl Panel, x0: i32, wd: i32, y: i32, h: i32, r: &Row, big: bool) {
    clip_site!();
    crate::canvas::banded(lcd, x0, y, wd, h, BG, move |lcd| {
        let bg = if r.selected { BLUE } else { BG };
        let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (if r.grey { DIM } else { TEXT }, SUB) };
        let nf: &Font4 = if big { &MENU } else { &BODY };
        let base = if big { y + h / 2 + MENU_MID } else { y + h / 2 + BODY_MID };
        let end = x0 + wd - 8;
        let x = if let Some(n) = r.num {
            field(lcd, x0, 25, y, y + h, base, &[b'0' + n % 10], &st(nf, sub, bg, Align::Center));
            x0 + 25
        } else {
            lcd.fill(x0, y, 8, h, bg);
            x0 + 8
        };
        let name = cut(r.name, nf, end - x - if r.value.is_empty() { 0 } else { 32 });
        let nw = field(lcd, x, text4_width(name, nf), y, y + h, base, name, &st(nf, fg, bg, Align::Left));
        let x = x + nw;
        let value = cut(r.value, nf, end - x - if r.dot { 18 } else { 8 });
        let vw = text4_width(value, nf);
        let vx = end - vw;
        lcd.fill(x, y, vx - x, h, bg);
        if r.dot {
            lcd.fill_r(x + 4, base - 7, 6, 6, 3, if r.selected { BLUE_FG } else { AMBER });
        }
        field(lcd, vx, vw, y, y + h, base, value, &st(nf, sub, bg, Align::Right));
        lcd.fill(end, y, 8, h, bg);
    });
}

fn list_row_now(lcd: &mut impl Panel, y: i32, h: i32, r: &Row, big: bool) {
    if crate::fonts::LARGE {
        return list_row_large(lcd, y, h, r, big);
    }
    let bg = if r.selected { BLUE } else { BG };
    let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (if r.grey { DIM } else { TEXT }, SUB) };
    // The menus' rows (DISP-6) are in the 14 px font, names and values.
    let nf: &Font4 = if big { &MENU } else { &BODY };
    let base = if big { y + h / 2 + MENU_MID } else { y + h / 2 + BODY_MID };
    let nbase = base;
    let x = if let Some(n) = r.num {
        field(lcd, 0, 25, y, y + h, nbase, &[b'0' + n % 10], &st(nf, sub, bg, Align::Center));
        25
    } else {
        lcd.fill(0, y, 8, h, bg);
        8
    };
    // The name keeps its room (all of it with no value); the value gets the rest.
    let name = cut(r.name, nf, W - 8 - x - if r.value.is_empty() { 8 } else { 40 });
    let nw = field(lcd, x, text4_width(name, nf), y, y + h, nbase, name, &st(nf, fg, bg, Align::Left));
    let x = x + nw;
    let value = cut(r.value, nf, W - 8 - x - if r.dot { 18 } else { 8 });
    let vw = text4_width(value, nf);
    let vx = W - 8 - vw;
    lcd.fill(x, y, vx - x, h, bg);
    if r.dot {
        lcd.fill_r(x + 4, base - 7, 6, 6, 3, if r.selected { BLUE_FG } else { AMBER });
    }
    field(lcd, vx, vw, y, y + h, base, value, &st(nf, sub, bg, Align::Right));
    lcd.fill(W - 8, y, 8, h, bg);
}

/// [`list_row`] in Ferrite Large: the name first, whole; the value at the right only where all of it fits beside
/// the name (it shows when the item is opened), else left out. A name too long for the row is fitted.
fn list_row_large(lcd: &mut impl Panel, y: i32, h: i32, r: &Row, big: bool) {
    let bg = if r.selected { BLUE } else { BG };
    let (fg, sub) = if r.selected { (BLUE_FG, BLUE_FG) } else { (if r.grey { DIM } else { TEXT }, SUB) };
    let nf: &Font4 = if big { &MENU } else { &BODY };
    // (4 px over the row's end: a descender clear of the picked row under it, on the 20 px rows)
    let base = (y + h / 2 + if big { MENU_MID } else { BODY_MID }).min(y + h - 4);
    let x = if let Some(n) = r.num {
        if crate::fonts::NUM_X > 0 {
            lcd.fill(0, y, crate::fonts::NUM_X, h, bg);
        }
        field(lcd, crate::fonts::NUM_X, 25 - crate::fonts::NUM_X, y, y + h, base, &[b'0' + n % 10], &st(nf, sub, bg, Align::Center));
        25
    } else {
        lcd.fill(0, y, 8, h, bg);
        8
    };
    let dot = if r.dot { 18 } else { crate::fonts::ROW_GAP };
    let (nw, vw) = (text4_width(r.name, nf), text4_width(r.value, nf));
    let both = r.value.is_empty() || x + nw + dot + vw <= W - 8;
    let value: &[u8] = if both { r.value } else { b"" };
    let name = fit_name(r.name, nf, W - 8 - x - if r.dot { 18 } else { 0 });
    let nw = field(lcd, x, text4_width(name, nf), y, y + h, base, name, &st(nf, fg, bg, Align::Left));
    let x = x + nw;
    let vw = text4_width(value, nf);
    let vx = (W - 8 - vw).max(x);
    lcd.fill(x, y, vx - x, h, bg);
    if r.dot {
        lcd.fill_r(x + 4, base - 7, 6, 6, 3, if r.selected { BLUE_FG } else { AMBER });
    }
    field(lcd, vx, vw, y, y + h, base, value, &st(nf, sub, bg, Align::Right));
    lcd.fill(vx + vw, y, W - vx - vw, h, bg);
}

/// How a label + value row is laid out. One drawer ([`kv`]) for every "label: value" row: the Status page and
/// the system pages ([`KV_STATUS`]), detail pages ([`KV_DETAIL`]) and a pair on a card ([`KV_PAIR`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KvStyle {
    /// Where the value starts; it runs to x = W - 8 (232 on the RT-950).
    pub vx: i16,
    /// The value against x = W - 8 instead of at vx.
    pub right: bool,
    /// The baseline below the row's top; 0 centres it in the row.
    pub base: i8,
    /// A LINE under the row, in its last pixel row.
    pub line: bool,
    /// A value too wide for one line goes on to a second (the row is then 36 px tall, else 19).
    pub wrap: bool,
}

/// The Status page: value at the right, a line under each row.
pub const KV_STATUS: KvStyle = KvStyle { vx: 108, right: true, base: 0, line: true, wrap: false };
/// A detail page (the AprsStation mock-up): value from x = 68, on two lines when it needs them.
/// (The RM-08's 16 px labels: "Category" and "Position" whole, from x = 98.)
pub const KV_DETAIL: KvStyle = KvStyle { vx: if crate::fonts::LARGE { 98 } else { 68 }, right: false, base: 13, line: true, wrap: true };
/// A pair on a card ("Last alert   14:28"): no line, 17 px.
pub const KV_PAIR: KvStyle = KvStyle { vx: if crate::fonts::LARGE { 120 } else { 90 }, right: false, base: 13, line: false, wrap: false };

/// Clear pixels kept after a label before a value drawn against the right edge.
const LABEL_GAP: i32 = 8;

/// Where a row's value may start: at the style's column, or for a value against the right edge just past its
/// label and the gap, however long the label is, so the two never share a pixel.
fn value_from(st: &KvStyle, label: &[u8]) -> i32 {
    match st.right {
        true => 8 + text4_width(label, &BODY) + LABEL_GAP,
        false => st.vx as i32,
    }
}

/// A wrapping row's line: the body's line and 2 (19 px); the RM-08's 16 px rows 20 (its descenders reach into the
/// line under the row: a detail page's rows all fit above its text).
const KV_LINE: i32 = if crate::fonts::LARGE { 20 } else { BODY_LINE + 2 };
/// A wrapping row's height on two lines.
const KV_LINE2: i32 = if crate::fonts::LARGE { 38 } else { 2 * BODY_LINE + 2 };

/// A row's height: `h`, or for a wrapping style 19 px, 36 for a value on two lines.
pub fn kv_h(st: &KvStyle, value: &[u8], h: i32) -> i32 {
    if !st.wrap {
        h
    } else if text4_width(value, &BODY) <= W - 8 - st.vx as i32 {
        KV_LINE
    } else {
        KV_LINE2
    }
}

/// The widest value a [`kv`] row shows whole beside `label` (up to x = 232); a wider one is cut.
pub fn kv_value_w(st: &KvStyle, label: &[u8]) -> i32 {
    W - 8 - value_from(st, label)
}

/// A label + value row from y, `h` tall ([`kv_h`]): the label in SUB at x = 8, the value in `vc`; all white on
/// blue when selected. Paints the whole row.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn kv(lcd: &mut impl Panel, y: i32, h: i32, st: &KvStyle, label: &[u8], value: &[u8], vc: u16, selected: bool, cue: Cue) {
    clip_site!();
    crate::canvas::banded(lcd, 0, y, W, h, BG, move |b| {
        kv_now(b, y, h, st, label, value, vc, selected);
        cue.draw(b);
    });
}

#[allow(clippy::too_many_arguments)]
fn kv_now(lcd: &mut impl Panel, y: i32, h: i32, st: &KvStyle, label: &[u8], value: &[u8], vc: u16, selected: bool) {
    if crate::fonts::LARGE {
        return kv_large(lcd, y, h, st, label, value, vc, selected);
    }
    let bg = if selected { BLUE } else { BG };
    let (lc, vc) = if selected { (BLUE_FG, BLUE_FG) } else { (SUB, vc) };
    // Label first, then the value in what it leaves: a label stops at the value's column (or the row's right
    // margin), and a right-aligned value is fitted after the label, never under it.
    let label_max = if st.right { W - 16 } else { st.vx as i32 - 8 };
    let label = cut(label, &BODY, label_max);
    let vx = value_from(st, label);
    let vw = W - 8 - vx;
    let y1 = y + h - st.line as i32;
    let base = y + if st.base == 0 { h / 2 + BODY_MID } else { st.base as i32 };
    lcd.fill(0, y, W, y1 - y, bg);
    lcd.text4_rows(8, base, label, &BODY, lc, bg, y, y1);
    let mut v = fit(value, &BODY, vw);
    // one line: the value cut to it (two: the first full, the second cut)
    #[cfg(feature = "clipcheck")]
    if !st.wrap && v.len() < value.len() {
        crate::clipcheck::note("cut", value, vw, text4_width(value, &BODY));
    }
    if st.wrap && v.len() < value.len() {
        // the second line from the last space, comma or dash whose rest fits on it (a position's longitude stays
        // whole: "48°59.530'N" over "123°49.249'W"), else from where the first line is full
        let brk = kv_cut(value, v.len(), vw);
        lcd.text4_rows(vx, base + BODY_LINE, fit_name(value[brk..].trim_ascii_start(), &BODY, vw), &BODY, vc, bg, y, y1);
        v = &value[..brk];
    }
    let x = if st.right { W - 8 - text4_width(v, &BODY) } else { vx };
    lcd.text4_rows(x, base, v, &BODY, vc, bg, y, y1);
    if st.line {
        lcd.fill(0, y1, W, 1, LINE);
    }
}

/// [`kv`] in Ferrite Large: as the normal one, but a label or a one-line value too long for the bigger text is
/// fitted on purpose (its end left out) rather than cut.
#[allow(clippy::too_many_arguments)]
fn kv_large(lcd: &mut impl Panel, y: i32, h: i32, st: &KvStyle, label: &[u8], value: &[u8], vc: u16, selected: bool) {
    let bg = if selected { BLUE } else { BG };
    let (lc, vc) = if selected { (BLUE_FG, BLUE_FG) } else { (SUB, vc) };
    let label = fit(label, &BODY, if st.right { W - 16 } else { st.vx as i32 - 8 });
    let vx = value_from(st, label);
    let vw = W - 8 - vx;
    let y1 = y + h - st.line as i32;
    let mut v = fit(value, &BODY, vw);
    if !st.wrap && v.len() < value.len() {
        v = fit_name(value, &BODY, vw); // one line: its last parts go ("9 min ago · 9 times")
    }
    // a centred style's value on two lines: the first centred in the row's first line (in the whole row, the
    // second's baseline was past the row's end and only the tops of its letters showed)
    let mid = if st.wrap && v.len() < value.len() { h.min(KV_LINE) } else { h };
    // (centred over the rule, so a descender ends clear of it)
    let room = mid - st.line as i32;
    // (a 16 px row, the RM-08's Status tables: a clear row over the capitals, and the descenders end on its rule)
    let _tight = (room <= 16).then(overlap_ok);
    let base = y + if st.base == 0 { (room / 2 + BODY_MID).min(room - if room <= 16 { 3 } else { 4 }) } else { st.base as i32 + BODY_ASC - 15 };
    let base2 = base + KV_LINE - 2;
    let y2 = base2 - INK_UP; // the second line's rows, under the first's descenders
    lcd.fill(0, y, W, y1 - y, bg);
    lcd.text4_rows(8, base, label, &BODY, lc, bg, y, y1);
    let mut rest: &[u8] = b"";
    if crate::fonts::KV_WORDS && st.wrap && v.len() < value.len() {
        match kv_words(value, vw, vw).or_else(|| kv_words(value, vw, W - 32).map(|b| b | 1 << 15)) {
            Some(brk) if brk >> 15 != 0 => {
                // the first words beside the label, the rest on the line under it from x = 24
                let brk = brk & 0x7fff;
                v = value[..brk].trim_ascii_end();
                let r = value[brk..].trim_ascii_start();
                let x = if st.right { W - 8 - text4_width(r, &BODY) } else { 24 };
                let x0 = if st.right { W - 8 - text4_width(v, &BODY) } else { vx };
                lcd.text4_rows(x0, base, v, &BODY, vc, bg, y, y1);
                lcd.text4_rows(x, base2, r, &BODY, vc, bg, y2, y1);
                v = b"";
            }
            Some(brk) => {
                rest = value[brk..].trim_ascii_start();
                v = value[..brk].trim_ascii_end();
            }
            None => {
                // no break between words leaves both lines whole: the value on the line under the label
                let r = fit_name(value, &BODY, W - 32);
                let x = if st.right { W - 8 - text4_width(r, &BODY) } else { 24 };
                lcd.text4_rows(x, base2, r, &BODY, vc, bg, y2, y1);
                v = b"";
            }
        }
    } else if st.wrap && v.len() < value.len() {
        let brk = kv_cut(value, v.len(), vw);
        rest = value[brk..].trim_ascii_start();
        v = value[..brk].trim_ascii_end();
    }
    // the first line, then the second (in reading order)
    let x = if st.right { W - 8 - text4_width(v, &BODY) } else { vx };
    lcd.text4_rows(x, base, v, &BODY, vc, bg, y, y1);
    if !rest.is_empty() {
        let r = fit(rest, &BODY, vw);
        let x = if st.right { W - 8 - text4_width(r, &BODY) } else { vx };
        lcd.text4_rows(x, base2, r, &BODY, vc, bg, y2, y1);
    }
    if st.line {
        lcd.fill(0, y1, W, 1, LINE);
    }
}

/// Ferrite XL's two-line kv value's break: after the last space whose first part fits `vw` and whose rest fits `rw`.
fn kv_words(value: &[u8], vw: i32, rw: i32) -> Option<usize> {
    value
        .iter()
        .enumerate()
        .rev()
        .filter(|&(_, &ch)| ch == b' ')
        .map(|(p, _)| p + 1)
        .find(|&p| text4_width(value[..p].trim_ascii_end(), &BODY) <= vw && text4_width(&value[p..], &BODY) <= rw)
}

/// A two-line kv value's break (APRS-5.1): after the last space, comma or dash in the first line's `first` bytes
/// whose rest fits the second line, else where the first line is full.
pub(crate) fn kv_cut(value: &[u8], first: usize, vw: i32) -> usize {
    value[..first]
        .iter()
        .enumerate()
        .rev()
        .filter(|&(_, &ch)| ch == b' ' || ch == b',' || ch == b'-')
        .map(|(p, _)| p + 1)
        .find(|&p| text4_width(value[p..].trim_ascii_start(), &BODY) <= vw)
        .unwrap_or(first)
}

/// DISP-24: the scroll cue at the right edge of a list or table with more rows than fit: a 3 px track (LINE)
/// from `y` for `h`, and a thumb (SUB) for the page, placed at the first shown row's share of all `n` rows (at
/// least 12 px tall); 1 px corners (DISP-19). x 236-238, right of the values (they end at 232).
pub const CUE_X: i32 = W - 4;

/// A scroll cue on the screen (h 0: none): its track from y, h tall, and the thumb's place in it. A row redrawn
/// beside it draws its part of the cue in the same band, so the cue never blanks under a row's redraw (DISP-25).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cue {
    pub y: i16,
    pub h: i16,
    pub ty: i16,
    pub th: i16,
}

impl Cue {
    /// `h` of a cue that just went from beside its rows.
    pub const GONE: i16 = -1;

    /// Rows `top..top + shown` of `n` beside a track from y, h tall: the thumb's share and place.
    pub fn new(y: i32, h: i32, top: u32, shown: u32, n: u32) -> Self {
        let n = n.max(1);
        let th = (h as u32 * shown.min(n) / n).max(12).min(h as u32) as i32;
        let room = (h - th).max(0) as u32;
        let span = n.saturating_sub(shown).max(1);
        let ty = y + (room * top.min(span) / span) as i32;
        Cue { y: y as i16, h: h as i16, ty: ty as i16, th: th as i16 }
    }

    /// The cue's pixels inside what `lcd` takes (a row's band clips it to the row).
    pub fn draw(self, lcd: &mut impl Panel) {
        if self.h > 0 {
            lcd.fill_r(CUE_X, self.y as i32, 3, self.h as i32, 1, LINE);
            lcd.fill_r(CUE_X, self.ty as i32, 3, self.th as i32, 1, SUB);
        }
    }
}

pub fn scroll_cue(lcd: &mut impl Panel, cue: Cue) {
    // Track and thumb off-screen, sent once (DISP-25); the corners keep the background.
    crate::canvas::banded_over(lcd, CUE_X, cue.y as i32, 3, cue.h as i32, move |b| cue.draw(b));
}

/// The help line at the foot of a menu (MENU-15): a rounded box, the text wrapped on words, then the path.
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn help_box(lcd: &mut impl Panel, y: i32, h: i32, text: &[u8], path: &[u8]) {
    clip_site!();
    crate::canvas::banded(lcd, 0, y, W, h, BG, move |b| help_box_now(b, y, h, text, path));
}

fn help_box_now(lcd: &mut impl Panel, y: i32, h: i32, text: &[u8], path: &[u8]) {
    if crate::fonts::LARGE {
        return help_box_large(lcd, y, h, text, path);
    }
    lcd.fill(0, y, W, h, BG);
    lcd.fill_r(8, y, W - 16, h, 2, SURFACE);
    let max = W - 32;
    let (mut line, mut rest) = (0, text);
    while !rest.is_empty() && line < 2 {
        // the longest run of whole words that fits
        let cut = line_end(rest, &BODY, max);
        let base = y + BODY_ASC + line * BODY_STEP;
        let w = lcd.text4_rows(16, base, &rest[..cut], &BODY, TEXT, SURFACE, y + 2, y + h - 2);
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        if rest.is_empty() && !path.is_empty() {
            let pw = text4_width(path, &BODY);
            if 16 + w + 7 + pw <= 16 + max {
                lcd.text4_rows(16 + w + 7, base, path, &BODY, SUB, SURFACE, y + 2, y + h - 2);
            } else if line == 0 {
                lcd.text4_rows(16, base + BODY_STEP, path, &BODY, SUB, SURFACE, y + 2, y + h - 2);
            }
        }
        line += 1;
    }
    #[cfg(feature = "clipcheck")]
    if !rest.is_empty() {
        crate::clipcheck::note("lines", text, 2 * max, text4_width(text, &BODY));
    }
}

/// [`help_box`] in Ferrite Large: as many lines of the bigger text as the box holds, ended at a word; the path
/// only where it fits after the text. The rest of a long note is left out (the manual has it).
fn help_box_large(lcd: &mut impl Panel, y: i32, h: i32, text: &[u8], path: &[u8]) {
    lcd.fill(0, y, W, h, BG);
    lcd.fill_r(8, y, W - 16, h, 2, SURFACE);
    let max = W - 32;
    let lines = ((h - 4 - (BODY_LINE - BODY_ASC)) / BODY_STEP).max(1);
    let (mut line, mut rest) = (0, text);
    while !rest.is_empty() && line < lines {
        let cut = line_end(rest, &BODY, max);
        let base = y + 2 + BODY_ASC + line * BODY_STEP;
        // (each line's own rows: the line box reaches up into the descenders of the line above)
        let top = |base: i32| (base - INK_UP).max(y + 2);
        let w = lcd.text4_rows(16, base, &rest[..cut], &BODY, TEXT, SURFACE, top(base), y + h - 2);
        rest = rest[cut..].strip_prefix(b" ").unwrap_or(&rest[cut..]);
        if rest.is_empty() && !path.is_empty() {
            if 16 + w + 7 + text4_width(path, &BODY) <= 16 + max {
                lcd.text4_rows(16 + w + 7, base, path, &BODY, SUB, SURFACE, top(base), y + h - 2);
            } else if line + 1 < lines {
                lcd.text4_rows(16, base + BODY_STEP, fit(path, &BODY, max), &BODY, SUB, SURFACE, top(base + BODY_STEP), y + h - 2);
            }
        }
        line += 1;
    }
    if !rest.is_empty() {
        clip_note(|| ("ended", text, max * lines, text4_width(text, &BODY)));
    }
}

/// A setting in the edit grid: label above, value below; the focused one is blue with the knob mark.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(feature = "clipcheck", track_caller)]
pub fn edit_cell(lcd: &mut impl Panel, x: i32, y: i32, w: i32, h: i32, label: &[u8], value: &[u8], focused: bool, grey: bool) {
    clip_site!();
    crate::canvas::banded(lcd, x, y, w, h, BG, move |b| edit_cell_now(b, x, y, w, h, label, value, focused, grey));
}

#[allow(clippy::too_many_arguments)]
fn edit_cell_now(lcd: &mut impl Panel, x: i32, y: i32, w: i32, h: i32, label: &[u8], value: &[u8], focused: bool, grey: bool) {
    if crate::fonts::LARGE {
        return edit_cell_large(lcd, x, y, w, h, label, value, focused, grey);
    }
    let (bg, border, lc) = if focused { (FOCUS, BLUE, BLUE) } else { (BG, LINE, SUB) };
    lcd.fill(x, y, w, h, bg);
    // the two lines are laid out for 29 px; a taller cell moves them down to keep them centred
    let (y0, y) = (y, y + (h - 29) / 2);
    let lw = lcd.text4_rows(x + 6, y + 12, label, &BODY, lc, bg, y0 + 1, y + 15);
    if focused && lw + 14 < w - 6 {
        knob_mark(lcd, x + 6 + lw + 4, y + 4, BLUE, bg);
    }
    let v = cut(value, &BODY, w - 10);
    // (a "g" clear of the frame; under 29 px the lines are as close as they can be)
    let _tight = (h < 29).then(overlap_ok);
    lcd.text4_rows(x + 6, y + if h < 29 { 24 } else { 25 }, v, &BODY, if grey { DIM } else { TEXT }, bg, y + 15, y0 + h - 1);
    lcd.frame_r(x, y0, w, h, 1, border);
}

/// [`edit_cell`] for the RM-08's 16 px text: the lines laid out for 40 px (19 apart), centred in a taller cell; a
/// label too long for the cell is fitted on purpose.
#[allow(clippy::too_many_arguments)]
fn edit_cell_large(lcd: &mut impl Panel, x: i32, y: i32, w: i32, h: i32, label: &[u8], value: &[u8], focused: bool, grey: bool) {
    let (bg, border, lc) = if focused { (FOCUS, BLUE, BLUE) } else { (BG, LINE, SUB) };
    lcd.fill(x, y, w, h, bg);
    let (y0, y) = (y, y + (h - 40) / 2);
    let l = fit_name(label, &BODY, w - 8);
    let lw = lcd.text4_rows(x + 6, y + 16, l, &BODY, lc, bg, y0 + 1, y + 20);
    if focused && lw + 14 < w - 6 {
        knob_mark(lcd, x + 6 + lw + 4, y + 6, BLUE, bg);
    }
    let v = cut(value, &BODY, w - 10);
    // (in a 38 px cell, Ferrite XL's grids', up from the frame: a "y" or a "g" stood on it)
    let (base, top) = if h < 40 { (33, 19) } else { (35, 20) };
    lcd.text4_rows(x + 6, y + base, v, &BODY, if grey { DIM } else { TEXT }, bg, y + top, y0 + h - 1);
    lcd.frame_r(x, y0, w, h, 1, border);
}

/// The knob mark: a small ring, open at the top right, with a tick (the knob changes this).
pub fn knob_mark(lcd: &mut impl Panel, x: i32, y: i32, c: u16, bg: u16) {
    let _icon = overlap_ok(); // one icon's parts
    lcd.frame_r(x, y, 8, 8, 3, c);
    lcd.fill(x + 5, y, 3, 3, bg);
    lcd.fill(x + 4, y, 3, 1, c);
    lcd.fill(x + 6, y + 1, 1, 2, c);
}

/// What the status bar shows (manual chapter 8). Compared with what is on screen, so only changed parts redraw.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct StatusBar {
    /// The screen's own name; empty on home (SBAR-5).
    pub name: Buf<10>,
    pub locked: bool,
    /// The lock covers PTT too (KEY-14.3, SBAR-3): the padlock in red.
    pub lock_ptt: bool,
    pub scan: bool,
    /// Watched slots: 3 = TW, 2 = DW, else nothing (SBAR-16).
    pub watch: u8,
    /// VOX on (0 8 2, SBAR-25): `VOX` in amber after TW/DW, as speech can key the radio.
    pub vox: bool,
    /// A speaker mic plugged in (SND-12, SBAR-26): `SPK` after VOX, so it's clear which mic is live.
    pub spk: bool,
    pub inbox: u8,
    pub alert: bool,
    pub clock: Option<u16>,
    pub utc: bool,
    /// The 12 h clock (MENU 0 6 6, SBAR-2.1): `2:32p`; UTC stays 24 h, as it always is (`14:32Z`).
    pub h12: bool,
    /// The callsign, drawn in the clock's place while there's no time (SBAR-2); empty with none set. The slot holds
    /// 6 characters (AX.25's, SETUP-13), so a longer callsign keeps its first 6.
    pub call: Buf<6>,
    pub gps: GpsState,
    /// SBAR-8: Bluetooth on (0 9 2 1), and a device connected.
    pub bt_on: bool,
    pub bt: bool,
    /// 0-4 bars; on a fixed supply (the RM-08, `ferrite_core::model::FIXED_SUPPLY`) its volts in tenths.
    pub battery: u8,
    /// SBAR-9.2 (ferrite#571): the charge in percent, drawn as a number over the icon.
    pub battery_pct: u8,
    /// SBAR-9.3 (#658): no settled reading yet: two grey dashes in place of the number.
    pub battery_settling: bool,
    pub battery_low: bool,
    /// SBAR-9.1: the fill's colour, `ferrite_core::battery::tier`'s (0 green, 1 amber, 2 red); on a fixed supply
    /// the volts' (`Supply::tier`: 0 normal, 1 amber, 2 red).
    pub battery_tier: u8,
    pub battery_cutoff: bool,
    /// The cut-off blink's off phase.
    pub blink_off: bool,
    /// Weather alerts paused (HF mode with SAME on): a slashed bell after the inbox (SBAR-18).
    pub alerts_paused: bool,
    /// Dry TX on (TX-48, SBAR-22): "DRY" left of the Bluetooth and GPS marks.
    pub dry: bool,
    /// Low Power Mode (PWR-24, SBAR-24): "LOW" left of those.
    pub lpm: bool,
    /// SAT-20: a pass alarm set: 0 none; else [`SAT_UP`] while overhead, or the minutes to the rise (up to
    /// [`SAT_UP`] - 1), with [`SAT_TEXT`] while the time shows instead of the satellite (every other 2 s).
    pub sat: u16,
}

/// [`StatusBar::sat`]: the satellite overhead now; the time shown, not the icon.
pub const SAT_UP: u16 = 0x3FFF;
pub const SAT_TEXT: u16 = 0x8000;

impl StatusBar {
    fn left_eq(&self, o: &Self) -> bool {
        (self.name, self.locked, self.lock_ptt, self.scan, self.watch, self.vox, self.spk, self.inbox, self.alert, self.alerts_paused)
            == (o.name, o.locked, o.lock_ptt, o.scan, o.watch, o.vox, o.spk, o.inbox, o.alert, o.alerts_paused)
    }

    fn right_eq(&self, o: &Self) -> bool {
        (self.gps, self.bt_on, self.bt, self.battery, (self.battery_pct, self.battery_settling), self.battery_low, self.battery_tier, self.battery_cutoff, self.blink_off, self.dry, self.lpm, self.sat)
            == (o.gps, o.bt_on, o.bt, o.battery, (o.battery_pct, o.battery_settling), o.battery_low, o.battery_tier, o.battery_cutoff, o.blink_off, o.dry, o.lpm, o.sat)
    }

    /// Draws what differs from `old` (everything with None).
    pub fn draw(&self, lcd: &mut impl Panel, old: Option<&StatusBar>) {
        if const { W > H } {
            return self.draw_land(lcd, old); // the RM-08's, bigger (a constant: not in the RT-950's build)
        }
        if old.is_none() {
            lcd.fill(0, SBAR_H - 1, W, 1, RULE);
        }
        // Each half drawn off-screen and sent once (DISP-25): it was blanked and drawn, which flickered.
        if old.is_none_or(|o| !self.left_eq(o)) {
            if crate::fonts::SBAR_SQUEEZE {
                let me = self.squeeze_left();
                crate::canvas::banded(lcd, 0, 0, W / 2 - CLOCK_HALF, SBAR_H - 1, BG, move |b| me.draw_left(b));
            } else {
                crate::canvas::banded(lcd, 0, 0, W / 2 - CLOCK_HALF, SBAR_H - 1, BG, move |b| self.draw_left(b));
            }
        }
        if old.is_none_or(|o| (o.clock, o.utc, o.h12, o.call) != (self.clock, self.utc, self.h12, self.call)) {
            let mut b = Buf::<8>::new();
            let t = match self.clock {
                Some(m) => {
                    let _ = ufmt::uwrite!(b, "{}", crate::text::Clock(m, self.h12 && !self.utc));
                    if self.utc {
                        b.push(b"Z");
                    }
                    b.as_bytes()
                }
                // SBAR-2: no time, the callsign in its place (cut to the slot), or nothing.
                None => self.call.as_bytes(),
            };
            // 98..142: wide enough for `14:32Z` (41 px) or a 6-character callsign, still centred on 120 (SBAR-2): W / 2 - CLOCK_HALF..W / 2 + CLOCK_HALF.
            field(lcd, W / 2 - CLOCK_HALF, 2 * CLOCK_HALF, 0, SBAR_H - 1, SBAR_BASE, t, const { &st(&BODY_B, KEYS, BG, Align::Center) });
        }
        if old.is_none_or(|o| !self.right_eq(o)) {
            crate::canvas::banded(lcd, W / 2 + CLOCK_HALF, 0, W / 2 - CLOCK_HALF, SBAR_H - 1, BG, move |b| self.draw_right(b));
        }
    }

    fn draw_left(&self, lcd: &mut impl Panel) {
        let (y0, y1, base, gap, x_end) = (0, SBAR_H - 1, SBAR_BASE, crate::fonts::SBAR_GAP, W / 2 - CLOCK_HALF);
        let mut count = Buf::<4>::new();
        let _ = ufmt::uwrite!(count, "{}", self.inbox.min(99));
        // Icons first, in order (SBAR-3): the name gets what is left of the ~90 px (SBAR-5).
        let icons = if self.locked { 14 + gap } else { 0 }
            + if self.scan { 3 * crate::fonts::BODY_ADV + gap } else { 0 }
            + if self.watch >= 2 { 2 * crate::fonts::BODY_ADV + gap } else { 0 }
            + if self.vox { text4_width(b"VOX", &BODY) + gap } else { 0 }
            + if self.spk { text4_width(b"SPK", &BODY) + gap } else { 0 }
            + if self.inbox > 0 { 14 + text4_width(count.as_bytes(), &BODY_B) + gap } else { 0 }
            + if self.alerts_paused { 11 + gap } else { 0 };
        // With more marks than room SCN and TW go first, then SPK (VOX and SPK are on every screen: SBAR-25, SBAR-26);
        // the unread count never runs into the clock.
        let tail = if self.inbox > 0 { 14 + text4_width(count.as_bytes(), &BODY_B) } else { 0 } + if self.alerts_paused { 11 + gap } else { 0 };
        let mut x = 8;
        lcd.fill(0, y0, 8, y1, BG);
        if !self.name.is_empty() {
            // (Ferrite XL's squeezed bar keeps the name's gap inside the left half too)
            // (Ferrite XL: the name whole, else its short form, else none, clear of the marks after it)
            let name = squeeze_name(self.name.as_bytes(), x_end - 8 - icons - if crate::fonts::SBAR_SQUEEZE { gap } else { 2 });
            // (a name with no room left goes, its gap too)
            if !name.is_empty() {
                x += field(lcd, x, text4_width(name, &BODY), y0, y1, base, name, const { &st(&BODY, SUB, BG, Align::Left) });
                lcd.fill(x, y0, gap, y1, BG);
                x += gap;
            }
        }
        if self.locked {
            lcd.mask4(x, 2 + SBAR_DY, &ICON_LOCK, if self.lock_ptt { RED } else { SUB }, None, BG);
            lcd.fill(x, 16 + SBAR_DY, 14, 3, BG);
            lcd.fill(x + 14, y0, gap, y1, BG);
            x += 14 + gap;
        }
        // SBAR-25: VOX on, in amber (attention, SBAR-12): speech keys the radio. SBAR-26: a speaker mic plugged in, in
        // grey (a state, not a warning).
        for (on, t, c, watch) in [
            (self.scan, b"SCN".as_slice(), SUB, true),
            (self.watch >= 2, if self.watch >= 3 { b"TW".as_slice() } else { b"DW" }, SUB, true),
            (self.vox, b"VOX", AMBER, false),
            (self.spk, b"SPK", SUB, false),
        ] {
            let w = text4_width(t, &BODY);
            let after = tail + if watch { (self.vox as i32 + self.spk as i32) * (text4_width(b"VOX", &BODY) + gap) } else { 0 };
            if on && x + w + gap + after <= x_end {
                field(lcd, x, w + gap, y0, y1, base, t, &st(&BODY, c, BG, Align::Left));
                x += w + gap;
            }
        }
        if self.inbox > 0 {
            let c = if self.alert { RED } else { SUB };
            lcd.fill(x, y0, 14, y1, BG);
            envelope(lcd, x, 5 + SBAR_DY, c);
            x += 14;
            let w = text4_width(count.as_bytes(), &BODY_B);
            field(lcd, x, w, y0, y1, base, count.as_bytes(), &st(&BODY_B, if self.alert { RED } else { TEXT }, BG, Align::Left));
            x += w;
        }
        if self.alerts_paused {
            lcd.fill(x, y0, gap, y1, BG);
            x += gap;
            lcd.fill(x, y0, 11, y1, BG);
            bell(lcd, x, 4 + SBAR_DY, SUB, BG, true);
            x += 11;
        }
        lcd.fill(x, y0, x_end - x, y1, BG);
    }

    fn draw_right(&self, lcd: &mut impl Panel) {
        const BATT_X: i32 = W - 38; // 202 on the RT-950 Pro
        lcd.fill(W / 2 + CLOCK_HALF, 0, W / 2 - CLOCK_HALF, SBAR_H - 1, BG);
        // Battery at the right edge (SBAR-9): body 17 x 10 and a nub.
        // SBAR-9.1: green above 80 %, amber to 31 %, red at 30 % and below; the outline red with it.
        let c = if self.battery_cutoff || self.battery_tier >= 2 { RED } else { SUB };
        let fillc = match self.battery_tier {
            _ if self.battery_cutoff => RED,
            0 => BATT,
            1 => AMBER,
            _ => RED,
        };
        // SBAR-9.2 (ferrite#571): the percentage over the icon, a body 26 x 15 with a nub (no fill, no setting);
        // a fixed supply (the RM-08) shows its volts instead
        if !const { ferrite_core::model::FIXED_SUPPLY } && !(self.battery_cutoff && self.blink_off) {
            let mut b = Buf::<4>::new();
            // SBAR-9.3 (#658): until the reading settles, grey dashes: the power-up reading climbs for 15 s
            let fillc = if self.battery_settling {
                b.set(b"--");
                SUB
            } else {
                let _ = ufmt::uwrite!(b, "{}", self.battery_pct.min(100));
                fillc
            };
            lcd.frame_r(BATT_X, 3 + SBAR_DY, 26, 15, 1, c);
            lcd.fill(BATT_X + 26, 7 + SBAR_DY, 2, 7, c);
            // in the fill's colour (SBAR-9.1's tiers), inside the outline (decided on mock-ups, Dec 13, 2026)
            field(lcd, BATT_X + 1, 24, 4 + SBAR_DY, 17 + SBAR_DY, 15 + SBAR_DY, b.as_bytes(), &st(&crate::fonts::ICON_LABEL, fillc, BG, Align::Center));
        }
        let mut x = if const { ferrite_core::model::FIXED_SUPPLY } { self.draw_volts(lcd) } else { BATT_X };
        // All three marks together use the full 60 px beside the RT-950 battery:
        // two 21 px words with 1 px gaps, then 16 px for the satellite.
        let compact = !crate::fonts::LARGE && self.dry && self.lpm && self.sat != 0;
        let gap = if compact { 1 } else { 4 };
        let dry_gap = if crate::fonts::LARGE { 2 } else { gap };
        let sat_w = if compact { 16 } else if crate::fonts::SBAR_SQUEEZE { 26 } else { 20 };
        // Reserve the alarm and both operating-mode labels before placing Bluetooth and GPS.
        let dry_w = if self.dry { text4_width(b"DRY", &BODY_B) + dry_gap } else { 0 };
        let low_w = if self.lpm { text4_width(b"LOW", &BODY_B) + gap } else { 0 };
        let room = x - (W / 2 + CLOCK_HALF) - dry_w - low_w - if self.sat != 0 { sat_w } else { 0 };
        let gps_w = if self.gps != GpsState::Off { 17 } else { 0 };
        // SBAR-8: on with nothing connected grey, connected blue; night red has only red, so there connected is the
        // rune cut out of a filled badge and on the rune alone.
        if (self.bt_on || self.bt) && gps_w + 16 <= room {
            x -= 16;
            if crate::theme::get() == crate::theme::NIGHT_RED && self.bt {
                lcd.fill_r(x - 1, 3 + SBAR_DY, 13, 13, 2, BLUE);
                lcd.mask4(x, 4 + SBAR_DY, &ICON_BT, BG, None, BLUE);
            } else {
                lcd.mask4(x, 4 + SBAR_DY, &ICON_BT, if self.bt { BLUE } else { SUB }, None, BG);
            }
        }
        if gps_w != 0 && gps_w <= room {
            x -= gps_w;
            // SBAR-7: searching dim, the ring only; a fix green with its centre filled (a colour and a shape).
            if self.gps == GpsState::Fix {
                let _icon = overlap_ok(); // the ring's centre filled
                lcd.mask4(x, 4 + SBAR_DY, &ICON_GPS, GREEN, None, BG);
                lcd.fill_r(x + 3, 7 + SBAR_DY, 6, 6, 3, GREEN);
            } else {
                lcd.mask4(x, 4 + SBAR_DY, &ICON_GPS, DIM, None, BG);
            }
        }
        // SBAR-22: Dry TX in amber (night red's red, cyberpunk's magenta), a word as DISP-10 asks: 151..175 at most.
        if self.dry {
            x -= dry_w;
            field(lcd, x, dry_w - dry_gap, 0, SBAR_H - 1, SBAR_BASE, b"DRY", const { &st(&BODY_B, AMBER, BG, Align::Left) });
        }
        if self.lpm {
            x -= low_w;
            field(lcd, x, low_w - gap, 0, SBAR_H - 1, SBAR_BASE, b"LOW", const { &st(&BODY_B, BATT, BG, Align::Left) });
        }
        // SAT-20: the pass alarm: a satellite riding a dashed arc, every other 2 s the time to the rise ("12",
        // "3H") or UP; white over an hour away, amber within it, green overhead. 16 px, left of the others.
        // (Ferrite XL: "UP" and "59" in its 16 px bold are 22 px: a wider slot)
        if self.sat != 0 {
            x -= sat_w;
            let m = self.sat & SAT_UP;
            let c = if m == SAT_UP { GREEN } else if m <= 60 { AMBER } else { TEXT };
            if self.sat & SAT_TEXT != 0 {
                let mut b = Buf::<4>::new();
                if m == SAT_UP {
                    b.set(b"UP");
                } else if m <= 99 {
                    let _ = ufmt::uwrite!(b, "{}", crate::text::Zero(m as u32, 2));
                } else {
                    let _ = ufmt::uwrite!(b, "{}H", (m / 60).min(9));
                }
                field(lcd, x, sat_w - 2, 0, SBAR_H - 1, SBAR_BASE, b.as_bytes(), &st(&BODY_B, c, BG, Align::Center));
            } else {
                sat_icon(lcd, x + 1, 3 + SBAR_DY, c);
            }
        }
    }
}

/// The status bar's short names ([`squeeze_name`]): a name, its short form, each ended by a NUL.
const SHORT_NAMES: &str =
    "Band scope\0Scope\0Busy lock\0Busy\0Bluetooth\0BT\0APRS log\0APRS\0Heard\0APRS\0Smart\0APRS\0\
     Traffic\0APRS\0Advanced\0Adv\0Backlight\0Disp\0Display\0Disp\0Callsign\0Call\0Channel\0Chan\0\
     Channels\0Chan\0Compose\0New\0Counter\0Freq\0Frequency\0Freq\0DTMF mem\0DTMF\0Decoders\0Dec\0\
     Distress\0DSC\0Event\0Log\0Event log\0Log\0Events\0Log\0Fox hunt\0Fox\0Key test\0Keys\0\
     Shortcut\0Keys\0Location\0Loc\0Mailbox\0Mail\0Message\0Msg\0Messages\0Msgs\0Options\0Opts\0\
     POCSAG\0Page\0Passes\0Sat\0Position\0Pos\0Repeater\0Rptr\0Search\0Find\0Squelch\0SQL\0\
     Status\0Stat\0System\0Sys\0Tones\0Tone\0Refused\0TX\0Transmit\0TX\0Waypoint\0Wpts\0";
/// Those whose short form is this bar's own. (Ferrite XL: names of 8 letters or fewer too, whole beside the mail badge in
/// 12 px, short only at 16 px.)
const SHORT_NAMES_HERE: &str = if crate::fonts::SBAR_SQUEEZE {
    "My station\0Stn\0Battery\0Batt\0Beacon\0Bcn\0Checks\0Test\0Confirm\0Conf\0Contacts\0Cont\0Digipeat\0Digi\0\
     Extend\0Ext\0Manual\0Help\0Mic gain\0Mic\0Offset\0Shift\0Ranges\0Range\0Recent\0HF\0\
     RX tone\0Tone\0Reverse\0Rev\0Side+PTT\0Side\0Sounds\0Sound\0Update\0Upd\0Weather\0WX\0\
     Menu nos\0Menu\0EDIT A\0EDIT\0EDIT B\0EDIT\0EDIT C\0EDIT\0Writing\0Link\0Permit\0TX\0"
} else {
    "My station\0Station\0HIRAM HUB\0Hub\0HIRAM LAB\0Lab\0HIRAM HELP\0Help\0HIRAM-SAT\0Sat\0"
};

/// `name`'s short form in one of the tables.
#[inline(never)]
fn short_name(table: &'static str, name: &[u8]) -> Option<&'static str> {
    let mut t = ferrite_core::strtab::items(table);
    loop {
        let (long, short) = (t.next()?, t.next()?);
        if long.as_bytes() == name {
            return Some(short);
        }
    }
}

/// The status bar: a screen's name in `room` px beside the marks: whole, else in four letters at most, else
/// nothing (never part of a word: "Squel").
pub fn squeeze_name(name: &[u8], room: i32) -> &[u8] {
    if text4_width(name, &BODY) <= room {
        return name;
    }
    let s = if name.starts_with(b"MENU ") {
        "Menu"
    } else {
        short_name(SHORT_NAMES, name).or_else(|| short_name(SHORT_NAMES_HERE, name)).unwrap_or("")
    }
    .as_bytes();
    if text4_width(s, &BODY) <= room {
        // (five letters go only beside ten unread or more, at 16 px)
        if s.is_empty() && name.len() > if crate::fonts::SBAR_SQUEEZE { 5 } else { 8 } && room >= text4_width(b"Scan", &BODY) {
            clip_note(|| ("dropped", name, room, text4_width(name, &BODY))); // a short form is missing above
        }
        s
    } else {
        b""
    }
}

impl StatusBar {
    /// Ferrite XL ([`crate::fonts::SBAR_SQUEEZE`]): the left half's marks that fit its 16 px words beside the clock.
    /// The screen's name goes first (as everywhere, SBAR-5), then the watch mark (DW, TW), the speaker mic's and the
    /// scan's; the lock, VOX, the inbox and the paused alerts keep their place.
    fn squeeze_left(&self) -> StatusBar {
        let mut me = *self;
        let gap = crate::fonts::SBAR_GAP;
        let w3 = 3 * crate::fonts::BODY_ADV + gap;
        let width = |m: &StatusBar| {
            let mut count = Buf::<4>::new();
            let _ = ufmt::uwrite!(count, "{}", m.inbox.min(99));
            8 + if m.locked { 14 + gap } else { 0 }
                + if m.scan { w3 } else { 0 }
                + if m.watch >= 2 { 2 * crate::fonts::BODY_ADV + gap } else { 0 }
                + if m.vox { w3 } else { 0 }
                + if m.spk { w3 } else { 0 }
                + if m.inbox > 0 { 14 + text4_width(count.as_bytes(), &BODY_B) + gap } else { 0 }
                + if m.alerts_paused { 11 + gap } else { 0 }
        };
        let room = W / 2 - CLOCK_HALF;
        if width(&me) > room {
            me.watch = 0;
        }
        if width(&me) > room {
            me.spk = false;
        }
        if width(&me) > room {
            me.scan = false;
        }
        me
    }
}

/// A fixed supply above its sense's range (the RM-08's, about 12.3 V): a battery box with its two terminals, 19 x 13,
/// filled green (the supply is fine).
#[inline(always)]
fn supply_icon(lcd: &mut impl Panel, x: i32, y: i32) {
    lcd.fill(x + 3, y, 4, 2, SUB);
    lcd.fill(x + 12, y, 4, 2, SUB);
    lcd.frame_r(x, y + 2, 19, 11, 1, SUB);
    lcd.fill(x + 2, y + 4, 15, 7, BATT);
}

/// SAT-20's mark, 15 x 12 from rectangles: a dashed arc (its path's dots, two on, two off) with the satellite's
/// body and panels at the top.
fn sat_icon(lcd: &mut impl Panel, x: i32, y: i32, c: u16) {
    for k in 0..=13 {
        // y = 10 - 16 t (1 - t) along x = 1 + 13 t, in 1/13 steps
        if k % 4 < 2 {
            lcd.fill(x + 1 + k, y + 10 - 16 * k * (13 - k) / 169, 1, 1, DIM);
        }
    }
    lcd.fill(x + 5, y + 2, 5, 4, c);
    lcd.fill(x + 1, y + 3, 3, 2, c);
    lcd.fill(x + 11, y + 3, 3, 2, c);
}

/// A hint's key as this radio prints it: the hints name the RT-950's keys, and the RM-08 prints some
/// differently ([`rm08_key`]). A constant check, so the RT-950's build has none of it. Tests expect hint text through
/// this too.
#[inline(always)]
pub const fn shown_key(k: &str) -> &str {
    if const { ferrite_core::model::MODEL.id == 2 } {
        rm08_key(k)
    } else {
        k
    }
}

/// A hint's key as the RM-08 prints it (decided Dec 1, 2026): OK is the knob's Push (MENU too), BACK is EXIT, this
/// screen's options are hold Push, home is hold EXIT on the mic, the slot key is the mic's A/B, the side keys the
/// mic's P1 and P2, the mic's PTT is PTT A and there is no PTT B, and the only sideways key is BAND (right). Every
/// other key is printed as the RT-950's.
#[inline(always)]
const fn rm08_key(k: &str) -> &str {
    match k.as_bytes() {
        b"OK" => "Push",
        b"*/OK" => "*/Push",
        b"BACK" => "EXIT",
        b"Hold MENU" => "Hold Push",
        b"Hold BACK" => "Hold mic EXIT",
        b"ABC" => "A/B",
        b"Hold ABC" => "Hold A/B",
        b"SIDE1" | b"PF1" => "P1",
        b"SIDE2" | b"PF2" => "P2",
        b"PTT A" => "PTT", // one PTT, the mic's: the RT-950's PTT A
        b"PTT B" => "",    // no key on the RM-08
        b"\x1b\x1a" => "BAND",
        _ => k,
    }
}

impl StatusBar {
    /// A fixed supply's volts at the right edge, where the battery is (`13.8V`): the normal colour, amber at or
    /// below the supply's amber level, red under its red one. Returns where the text starts.
    #[inline(always)]
    fn draw_volts(&self, lcd: &mut impl Panel) -> i32 {
        let mut b = Buf::<8>::new();
        let _ = ufmt::uwrite!(b, "{}.{}V", self.battery / 10, self.battery % 10);
        let c = match self.battery_tier {
            0 => TEXT,
            1 => AMBER,
            _ => RED,
        };
        let w = text4_width(b.as_bytes(), &BODY_B);
        field(lcd, W - 8 - w, w, 0, SBAR_H - 1, SBAR_BASE, b.as_bytes(), &st(&BODY_B, c, BG, Align::Left));
        W - 8 - w
    }
}

/// The landscape status bar (the RM-08's, a mobile read at arm's length): the same marks in the same places, in 16 px
/// text (bold for the clock, the inbox count and the supply) inside the same 20 rows, so every screen's content area
/// is unchanged. The capitals sit on row 15; descenders stop above the rule.
const LB: i32 = SBAR_BASE;
/// The RM-08's status bar marks, this far below where a 20 px bar has them (its bar is taller: the panel's top 5
/// rows are behind the bezel).
const LD: i32 = SBAR_H - 20;
const LCLOCK: (i32, i32) = (W / 2 - 32, 64);

impl StatusBar {
    #[inline(always)]
    fn draw_land(&self, lcd: &mut impl Panel, old: Option<&StatusBar>) {
        if old.is_none() {
            lcd.fill(0, SBAR_H - 1, W, 1, RULE);
        }
        if old.is_none_or(|o| !self.left_eq(o)) {
            crate::canvas::banded(lcd, 0, 0, LCLOCK.0, SBAR_H - 1, BG, move |b| self.draw_left_land(b));
        }
        if old.is_none_or(|o| (o.clock, o.utc, o.h12, o.call) != (self.clock, self.utc, self.h12, self.call)) {
            let mut b = Buf::<8>::new();
            let t = match self.clock {
                Some(m) => {
                    let _ = ufmt::uwrite!(b, "{}", crate::text::Clock(m, self.h12 && !self.utc));
                    if self.utc {
                        b.push(b"Z");
                    }
                    b.as_bytes()
                }
                None => self.call.as_bytes(),
            };
            field(lcd, LCLOCK.0, LCLOCK.1, 0, SBAR_H - 1, LB, fit(t, &UI_16B, LCLOCK.1), const { &st(&UI_16B, KEYS, BG, Align::Center) });
        }
        if old.is_none_or(|o| !self.right_eq(o)) {
            let x0 = LCLOCK.0 + LCLOCK.1;
            crate::canvas::banded(lcd, x0, 0, W - x0, SBAR_H - 1, BG, move |b| self.draw_right_land(b));
        }
    }

    #[inline(always)]
    fn draw_left_land(&self, lcd: &mut impl Panel) {
        let (y0, y1, gap, x_end) = (0, SBAR_H - 1, 7, LCLOCK.0);
        let f = &UI_16;
        let mut count = Buf::<4>::new();
        let _ = ufmt::uwrite!(count, "{}", self.inbox.min(99));
        let tail = if self.inbox > 0 { 15 + text4_width(count.as_bytes(), &UI_16B) + gap } else { 0 } + if self.alerts_paused { 11 + gap } else { 0 };
        let icons = if self.locked { 14 + gap } else { 0 }
            + if self.scan { text4_width(b"SCN", f) + gap } else { 0 }
            + if self.watch >= 2 { text4_width(b"DW", f) + gap } else { 0 }
            + if self.vox { text4_width(b"VOX", f) + gap } else { 0 }
            + if self.spk { text4_width(b"SPK", f) + gap } else { 0 }
            + tail;
        lcd.fill(0, y0, x_end, y1, BG);
        let mut x = 8;
        if !self.name.is_empty() {
            let name = squeeze_name(self.name.as_bytes(), (x_end - 8 - icons - gap).max(0));
            if !name.is_empty() {
                x += lcd.text4_rows(x, LB, name, f, SUB, BG, y0, y1) + gap;
            }
        }
        if self.locked {
            lcd.mask4(x, 2 + LD, &ICON_LOCK, if self.lock_ptt { RED } else { SUB }, None, BG);
            lcd.fill(x, 16 + LD, 14, 3, BG);
            x += 14 + gap;
        }
        for (on, t, c, watch) in [
            (self.scan, b"SCN".as_slice(), SUB, true),
            (self.watch >= 2, if self.watch >= 3 { b"TW".as_slice() } else { b"DW" }, SUB, true),
            (self.vox, b"VOX".as_slice(), AMBER, false),
            (self.spk, b"SPK".as_slice(), SUB, false),
        ] {
            // (as in `draw_left`: SCN and TW go before VOX and SPK; the count never runs into the clock)
            let after = tail + if watch { (self.vox as i32 + self.spk as i32) * (text4_width(b"VOX", f) + gap) } else { 0 };
            if on && x + text4_width(t, f) + gap + after <= x_end {
                x += lcd.text4_rows(x, LB, t, f, c, BG, y0, y1) + gap;
            }
        }
        if self.inbox > 0 {
            envelope(lcd, x, 5 + LD, if self.alert { RED } else { AMBER });
            x += 15;
            x += lcd.text4_rows(x, LB, count.as_bytes(), &UI_16B, if self.alert { RED } else { AMBER }, BG, y0, y1) + gap;
        }
        if self.alerts_paused {
            bell(lcd, x, 4 + LD, SUB, BG, true);
        }
    }

    #[inline(always)]
    fn draw_right_land(&self, lcd: &mut impl Panel) {
        let x0 = LCLOCK.0 + LCLOCK.1;
        lcd.fill(x0, 0, W - x0, SBAR_H - 1, BG);
        // SBAR-9.4: a fixed supply that's fine shows its icon, no number: above the sense's range (about 12.3 V,
        // ferrite_core::model::SUPPLY_ABOVE) or above its amber level. The volts appear only when the supply is low
        // (amber or red), so a reading that dips while keyed (the RM-08's sense drops under transmit current, the
        // supply itself doesn't: Dec 17, 2026) never shows as a number. The Status page keeps the volts.
        let mut x = if self.battery == ferrite_core::model::DV_ABOVE || self.battery_tier == 0 {
            supply_icon(lcd, W - 8 - 19, 4 + LD);
            W - 8 - 19
        } else {
            let mut b = Buf::<8>::new();
            let _ = ufmt::uwrite!(b, "{}.{}V", self.battery / 10, self.battery % 10);
            let c = match self.battery_tier {
                0 => TEXT,
                1 => AMBER,
                _ => RED,
            };
            let w = text4_width(b.as_bytes(), &UI_16B);
            lcd.text4_rows(W - 8 - w, LB, b.as_bytes(), &UI_16B, c, BG, 0, SBAR_H - 1);
            W - 8 - w
        };
        if self.bt_on || self.bt {
            x -= 17;
            if crate::theme::get() == crate::theme::NIGHT_RED && self.bt {
                lcd.fill_r(x - 1, 3 + LD, 13, 13, 2, BLUE);
                lcd.mask4(x, 4 + LD, &ICON_BT, BG, None, BLUE);
            } else {
                lcd.mask4(x, 4 + LD, &ICON_BT, if self.bt { BLUE } else { SUB }, None, BG);
            }
        }
        if self.gps != GpsState::Off {
            x -= 18;
            if self.gps == GpsState::Fix {
                let _icon = overlap_ok(); // the ring's centre filled
                lcd.mask4(x, 4 + LD, &ICON_GPS, GREEN, None, BG);
                lcd.fill_r(x + 3, 7 + LD, 6, 6, 3, GREEN);
            } else {
                lcd.mask4(x, 4 + LD, &ICON_GPS, DIM, None, BG);
            }
        }
        // (the marks in 16 px bold where the right half holds them beside the supply's volts)
        for (on, t, c) in [(self.dry, b"DRY".as_slice(), AMBER), (self.lpm, b"LOW".as_slice(), BATT)] {
            let w = text4_width(t, &UI_16B);
            if on && x - w - 5 >= x0 {
                x -= w + 5;
                lcd.text4_rows(x, LB, t, &UI_16B, c, BG, 0, SBAR_H - 1);
            }
        }
        if self.sat != 0 && x - 22 >= x0 {
            x -= 22;
            let m = self.sat & SAT_UP;
            let c = if m == SAT_UP { GREEN } else if m <= 60 { AMBER } else { TEXT };
            if self.sat & SAT_TEXT != 0 {
                let mut b = Buf::<4>::new();
                if m == SAT_UP {
                    b.set(b"UP");
                } else if m <= 99 {
                    let _ = ufmt::uwrite!(b, "{}", crate::text::Zero(m as u32, 2));
                } else {
                    let _ = ufmt::uwrite!(b, "{}H", (m / 60).min(9));
                }
                field(lcd, x, 20, 0, SBAR_H - 1, LB, b.as_bytes(), &st(&UI_16B, c, BG, Align::Center));
            } else {
                sat_icon(lcd, x + 3, 3 + LD, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::FrameBuffer;

    /// The one word-wrap step breaks a line where the loops written out in each screen did: at the last space the text
    /// before it fits up to, else inside the word, a character at least.
    #[test]
    fn line_end_breaks_as_the_loops_it_replaced() {
        let old = |s: &[u8], w: i32| {
            let mut cut = s.len();
            if text4_width(s, &BODY) > w {
                cut = 0;
                for (i, &c) in s.iter().enumerate() {
                    if c == b' ' && text4_width(&s[..i], &BODY) <= w {
                        cut = i;
                    }
                }
                if cut == 0 {
                    cut = fit(s, &BODY, w).len().max(1);
                }
            }
            cut
        };
        for s in ["", " ", "a", "Hold SIDE1 for the scan list", " two  spaces  here ", "Averyveryverylongword and more", "MENU 0 7 3 5"] {
            for w in 0..300 {
                assert_eq!(line_end(s.as_bytes(), &BODY, w), old(s.as_bytes(), w), "{s:?} in {w} px");
            }
        }
        assert_eq!((word_cut(b" ab", &BODY, 200), word_cut(b"ab", &BODY, 200)), (Some(0), None));
    }

    /// DISP-25, HOME-6.1: the signal falls back one segment under a peak just reached: that lit segment becomes the
    /// peak's mark with no blank between (it was filled empty, then marked: 32 px of flicker in the sim's runs).
    #[test]
    fn meter_peak_mark_over_a_lit_segment_does_not_flicker() {
        let mut fb = FrameBuffer::new();
        meter_peak(&mut fb, 14, 100, None, (5, 5), GREEN, SURFACE);
        fb.begin_pass();
        meter_peak(&mut fb, 14, 100, Some((5, 5)), (4, 5), GREEN, SURFACE);
        let r = fb.end_pass(false);
        assert_eq!(r.flicker, 0, "{:?}", r.bbox);
        assert_eq!(fb.at(14 + 4 * 10 + 3, 104), AMBER, "the peak's mark");
    }

    /// APRS-5.1: a position in degrees and minutes breaks between latitude and longitude, never inside one (a
    /// lone "W" on the second line, found on the clear radio, Oct 22, 2026).
    #[test]
    fn two_line_value_breaks_between_words() {
        let v = "48\u{b0}59.530'N 123\u{b0}49.249'W".as_bytes();
        let vw = 232 - 104;
        let first = fit(v, &BODY, vw).len();
        assert!(first < v.len(), "too long for one line, as on the radio");
        let cut = kv_cut(v, first, vw);
        assert_eq!(&v[cut..], "123\u{b0}49.249'W".as_bytes());
    }

    /// A right-aligned value never covers its label: with a label too long for the style's column, the value
    /// starts past the label's last inked pixel, and a value too long for what is left is cut rather than drawn
    /// over it. About's version row (SELF-5.1, decision 518) has room for a dirty 0.9.10 build's whole version.
    #[test]
    fn kv_right_value_clear_of_a_long_label() {
        let row = |label: &[u8], value: &[u8]| {
            let mut fb = FrameBuffer::new();
            kv(&mut fb, 40, 18, &KV_STATUS, label, value, GREEN, false, Cue::default());
            fb
        };
        let inked = |fb: &FrameBuffer, x: i32, c: u16| (41..57).any(|y| fb.at(x, y) == c);
        let label: &[u8] = b"Unofficial build";
        assert!(8 + text4_width(label, &BODY) > KV_STATUS.vx as i32, "the label runs past the value column");
        for value in [&b"v0.9.8 abc1234+"[..], b"v0.9.10-rc1 abcdef12+ dirty"] {
            let fb = row(label, value);
            let last_label = (0..W).rev().find(|&x| inked(&fb, x, SUB)).expect("the label");
            let first_value = (0..W).find(|&x| inked(&fb, x, GREEN)).expect("the value");
            assert!(first_value > last_label, "{:?}: value at {first_value}, label to {last_label}", core::str::from_utf8(value));
            assert!((first_value..W).all(|x| !inked(&fb, x, SUB)), "no label pixel among the value's");
        }
        // (Ferrite XL's About lays a long value under its label: ui/rt950xl/info.rs)
        assert!(crate::fonts::SBAR_SQUEEZE || text4_width(b"v0.9.10 1234567+", &BODY) <= kv_value_w(&KV_STATUS, b"Unofficial"));
        assert_eq!(kv_value_w(&KV_DETAIL, b"Any label at all"), W - 8 - KV_DETAIL.vx as i32, "a fixed column's room");
    }

    /// A centred row's value on two lines (Ferrite XL's Status page, "Scan  C: 120.150 \u{b7} Airband") has its second
    /// line whole: the capitals end above the row's rule.
    #[test]
    fn kv_centred_second_line_whole() {
        if !crate::fonts::LARGE {
            return; // (kv_large's rows)
        }
        let st = KvStyle { wrap: true, ..KV_STATUS };
        let value: &[u8] = b"C: 120.150 MHZ AIRBAND AND MORE";
        let h = kv_h(&st, value, 20);
        assert_eq!(h, KV_LINE2);
        let mut fb = FrameBuffer::new();
        kv(&mut fb, 40, h, &st, b"Scan", value, GREEN, false, Cue::default());
        assert!((0..W).any(|x| fb.at(x, 40 + h - 6) == GREEN), "the second line");
        assert!((0..W).all(|x| fb.at(x, 40 + h - 2) == BG), "the second line runs into the rule");
    }

    #[test]
    fn meter_levels() {
        assert_eq!(meter_level(-140), 0);
        assert_eq!(meter_level(-85), 13); // S7, as in the HomeA mock-up
        assert_eq!(meter_level(-73), 17);
        assert_eq!(meter_level(0), METER_SEGS);
        assert_eq!(s_text(-85).as_bytes(), b"S7");
        assert_eq!(s_text(-60).as_bytes(), b"+10");
        assert_eq!(s_text(-140).as_bytes(), b"S0");
    }

    /// The held peak's segment reads apart from a lit and an empty one in every theme: night red and cyberpunk draw
    /// green and amber alike, so the mark is a stripe in an empty segment, not a filled one.
    #[test]
    fn meter_peak_reads_apart_in_every_theme() {
        let row = |fb: &FrameBuffer, seg: i32, y: i32| (0..8).map(|dx| fb.at(10 + seg * 10 + dx, y)).collect::<std::vec::Vec<_>>();
        for th in [crate::theme::DARK, crate::theme::DAYLIGHT, crate::theme::NIGHT_RED, crate::theme::CYBERPUNK, crate::theme::COLOR] {
            crate::theme::set(th);
            let mut fb = FrameBuffer::new();
            // segments 0-2 lit, 3-5 empty, 6 the peak (a level of 7), 7-19 empty
            meter_peak(&mut fb, 10, 50, None, (3, 7), GREEN, SURFACE);
            let look = |seg| (row(&fb, seg, 51), row(&fb, seg, 54));
            let (lit, empty, peak) = (look(1), look(4), look(6));
            assert_ne!(peak, lit, "theme {th}: the peak isn't another lit segment");
            assert_ne!(peak, empty, "theme {th}: the peak isn't an empty segment");
            assert_eq!(look(5), empty, "theme {th}: below the peak, empty");
            assert_eq!(look(7), empty, "theme {th}: above the peak, empty");
        }
        crate::theme::set(crate::theme::DARK);
    }

    /// A change draws only the segments whose look changed, and ends in the picture drawing it whole gives; no peak
    /// at or under the bar.
    #[test]
    fn meter_peak_draws_only_what_changed() {
        struct Count(FrameBuffer, u64);
        impl Panel for Count {
            fn window(&mut self, a: i32, b: i32, c: i32, d: i32) {
                self.0.window(a, b, c, d)
            }
            fn push(&mut self, c: u16, n: u32) {
                self.1 += n as u64;
                self.0.push(c, n)
            }
            fn push_buf(&mut self, p: &[u16]) {
                self.1 += p.len() as u64;
                self.0.push_buf(p)
            }
        }
        let steps = [(3, 7), (3, 7), (5, 7), (5, 0), (9, 0), (2, 9), (2, 2), (8, 3), (0, 20), (20, 0)];
        let mut lcd = Count(FrameBuffer::new(), 0);
        meter_peak(&mut lcd, 10, 50, None, steps[0], GREEN, SURFACE);
        for w in steps.windows(2) {
            lcd.1 = 0;
            meter_peak(&mut lcd, 10, 50, Some(w[0]), w[1], GREEN, SURFACE);
            let changed = (0..METER_SEGS).filter(|&i| seg_look(i, w[0]) != seg_look(i, w[1])).count() as u64;
            assert!(lcd.1 <= changed * (64 + 32), "{:?} to {:?}: {} px for {changed} segments", w[0], w[1], lcd.1);
            let mut whole = FrameBuffer::new();
            meter_peak(&mut whole, 10, 50, None, w[1], GREEN, SURFACE);
            for y in 50..58 {
                for x in 10..210 {
                    assert_eq!(lcd.0.at(x, y), whole.at(x, y), "{:?} to {:?} at ({x}, {y})", w[0], w[1]);
                }
            }
        }
        assert_eq!(seg_look(2, (3, 3)), 1, "a peak at the bar is the bar");
        assert!((0..METER_SEGS).all(|i| seg_look(i, (5, 2)) != 2), "a peak under the bar isn't marked");
    }

    #[test]
    fn fit_whole_chars() {
        let s = "A·B·C".as_bytes();
        assert_eq!(fit(s, &BODY, 1000), s);
        assert_eq!(fit(s, &BODY, 2 * BODY_ADV), "A·".as_bytes()); // never half a middle dot
        assert_eq!(fit(s, &BODY, 0), b"");
    }

    #[test]
    fn field_paints_its_box_only() {
        let mut fb = FrameBuffer::new();
        fb.px.fill(0x1234);
        field(&mut fb, 20, 100, 30, 47, 43, b"Narrow", const { &st(&BODY, TEXT, BG, Align::Right) });
        assert_eq!(fb.at(19, 35), 0x1234);
        assert_eq!(fb.at(120, 35), 0x1234);
        assert_eq!(fb.at(20, 29), 0x1234);
        assert_eq!(fb.at(20, 47), 0x1234);
        assert_eq!(fb.at(21, 31), BG);
        assert!((70..120).any(|x| fb.at(x, 40) != BG), "text at the right");
    }

    #[test]
    fn status_bar_redraws_only_changes() {
        struct Count(FrameBuffer, u64);
        impl Panel for Count {
            fn window(&mut self, a: i32, b: i32, c: i32, d: i32) {
                self.0.window(a, b, c, d)
            }
            fn push(&mut self, c: u16, n: u32) {
                self.1 += n as u64;
                self.0.push(c, n)
            }
            fn push_buf(&mut self, p: &[u16]) {
                self.1 += p.len() as u64;
                self.0.push_buf(p)
            }
        }
        let mut lcd = Count(FrameBuffer::new(), 0);
        let a = StatusBar { clock: Some(14 * 60 + 32), watch: 3, gps: GpsState::Fix, battery: 4, ..Default::default() };
        a.draw(&mut lcd, None);
        assert!(lcd.1 >= W as u64 * 20);
        lcd.1 = 0;
        a.draw(&mut lcd, Some(&a));
        assert_eq!(lcd.1, 0, "nothing changed, nothing drawn");
        let b = StatusBar { clock: Some(14 * 60 + 33), ..a };
        b.draw(&mut lcd, Some(&a));
        let cw = if W > H { LCLOCK.1 } else { 2 * CLOCK_HALF };
        assert!(lcd.1 > 0 && lcd.1 <= cw as u64 * (SBAR_H - 1) as u64, "only the clock (its {cw} px field): {} px", lcd.1);
    }

    #[cfg(not(any(feature = "ui-rt950xl", feature = "ui-rm08")))]
    #[test]
    fn pass_alarm_fits_beside_power_labels_and_leaves_the_clock_intact() {
        for dry in [false, true] {
            for lpm in [false, true] {
                let bar = StatusBar { clock: Some(843), utc: true, gps: GpsState::Fix, bt: true, dry, lpm, ..Default::default() };
                let mut fb = FrameBuffer::new();
                #[cfg(feature = "clipcheck")]
                crate::clipcheck::start();
                bar.draw(&mut fb, None);
                let original = fb.px.clone();
                let icon = StatusBar { sat: 45, ..bar };
                icon.draw(&mut fb, Some(&bar));
                let before = fb.px.clone();
                let text = StatusBar { sat: SAT_TEXT | 45, ..bar };
                text.draw(&mut fb, Some(&icon));
                assert!(before != fb.px, "alarm icon and countdown must both be visible");
                for row in 0..SBAR_H as usize {
                    let start = row * W as usize;
                    let left = start..start + (W / 2 + CLOCK_HALF) as usize;
                    assert_eq!(before[left.clone()], original[left.clone()]);
                    assert_eq!(fb.px[left.clone()], original[left]);
                }
                bar.draw(&mut fb, Some(&text));
                assert!(fb.px == original);
                #[cfg(feature = "clipcheck")]
                {
                    let clips = crate::clipcheck::take();
                    crate::clipcheck::stop();
                    assert!(clips.is_empty(), "{clips:?}");
                }
            }
        }
    }

    /// SBAR-22, TX-48: Dry TX's "DRY" sits left of the GPS and Bluetooth marks, inside the right half, in every
    /// theme; night red stays red or black (DISP-18).
    #[test]
    fn status_bar_dry_mark() {
        for t in [crate::theme::DARK, crate::theme::DAYLIGHT, crate::theme::NIGHT_RED, crate::theme::CYBERPUNK, crate::theme::COLOR] {
            crate::theme::set(t);
            let off = StatusBar { gps: GpsState::Fix, bt: true, battery: 4, ..Default::default() };
            let on = StatusBar { dry: true, ..off };
            let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
            off.draw(&mut a, None);
            on.draw(&mut b, None);
            let diff: std::vec::Vec<(i32, i32)> =
                (0..SBAR_H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| a.at(x, y) != b.at(x, y)).collect();
            assert!(!diff.is_empty(), "theme {t}: DRY drawn");
            // (Ferrite XL's squeezed bar: Bluetooth gives DRY its place)
            let right = if crate::fonts::SBAR_SQUEEZE { W - 38 } else { W - 28 - 16 - 17 };
            assert!(diff.iter().all(|&(x, _)| (W / 2 + CLOCK_HALF..right).contains(&x)), "theme {t}: inside the right half, left of GPS and Bluetooth");
            if t == crate::theme::NIGHT_RED {
                assert!(diff.iter().all(|&(x, y)| b.at(x, y) & 0x07FF == 0), "night red: red or black only");
            }
            // Turning it off redraws the right half only.
            off.draw(&mut b, Some(&on));
            assert!(b.px == a.px, "theme {t}: off again as before");
        }
        crate::theme::set(crate::theme::DARK);
    }

    /// SBAR-26: a speaker mic plugged in draws "SPK" in the left half beside VOX, and nothing else; the screen
    /// name gives way for it (SBAR-5).
    #[test]
    fn status_bar_spk_mark() {
        // (the left half holds fewer of the 16 px words: VOX beside SPK)
        let off = if crate::fonts::LARGE {
            StatusBar { vox: true, battery: 4, ..Default::default() }
        } else {
            StatusBar { scan: true, watch: 3, vox: true, inbox: 12, battery: 4, ..Default::default() }
        };
        let on = StatusBar { spk: true, ..off };
        let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
        off.draw(&mut a, None);
        on.draw(&mut b, None);
        let diff: std::vec::Vec<(i32, i32)> =
            (0..SBAR_H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| a.at(x, y) != b.at(x, y)).collect();
        assert!(!diff.is_empty(), "SPK drawn");
        assert!(diff.iter().all(|&(x, _)| x < W / 2 - CLOCK_HALF), "inside the left half");
        off.draw(&mut b, Some(&on));
        assert!(b.px == a.px, "off again as before");
    }

    /// SBAR-25: VOX on draws "VOX" in the left half (before the clock's 98) and nothing else, in every theme;
    /// night red stays red or black (DISP-18).
    #[test]
    fn status_bar_vox_mark() {
        for t in [crate::theme::DARK, crate::theme::DAYLIGHT, crate::theme::NIGHT_RED, crate::theme::CYBERPUNK, crate::theme::COLOR] {
            crate::theme::set(t);
            // (the RM-08's 16 px marks that have no room are left out whole)
            let off = StatusBar { scan: !crate::fonts::LARGE, watch: if crate::fonts::LARGE { 0 } else { 3 }, inbox: 12, battery: 4, ..Default::default() };
            let on = StatusBar { vox: true, ..off };
            let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
            off.draw(&mut a, None);
            on.draw(&mut b, None);
            let diff: std::vec::Vec<(i32, i32)> =
                (0..SBAR_H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| a.at(x, y) != b.at(x, y)).collect();
            assert!(!diff.is_empty(), "theme {t}: VOX drawn");
            assert!(diff.iter().all(|&(x, _)| x < W / 2 - 22), "theme {t}: inside the left half");
            if t == crate::theme::NIGHT_RED {
                assert!(diff.iter().all(|&(x, y)| b.at(x, y) & 0x07FF == 0), "night red: red or black only");
            }
            off.draw(&mut b, Some(&on));
            assert!(b.px == a.px, "theme {t}: off again as before");
        }
        crate::theme::set(crate::theme::DARK);
    }

    /// SBAR-7: the GPS mark with a fix is green with its centre filled; searching, dim with the centre empty.
    #[test]
    fn status_bar_gps_fix_stands_out() {
        crate::theme::set(crate::theme::DARK);
        let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
        StatusBar { gps: GpsState::Searching, ..Default::default() }.draw(&mut a, None);
        StatusBar { gps: GpsState::Fix, ..Default::default() }.draw(&mut b, None);
        let x = right_icons(&StatusBar::default()) - 17; // SBAR-9.2: left of the 26 px battery
        let px = |f: &FrameBuffer, c: u16| (0..SBAR_H).flat_map(|y| (x..x + 12).map(move |x| (x, y))).filter(|&(x, y)| f.at(x, y) == c).count();
        assert!(px(&b, GREEN) > 20 && px(&b, DIM) == 0, "a fix: green");
        assert!(px(&a, DIM) > 0 && px(&a, SUB) == 0 && px(&a, GREEN) == 0, "searching: dim");
        assert_ne!(a.at(x + 6, 10), b.at(x + 6, 10), "the centre filled only with a fix");
    }

    /// SBAR-24, PWR-24: Low Power Mode's "LOW" sits left of the battery (GPS and Bluetooth are off in the mode),
    /// inside the right half, with DRY beside it too, in every theme.
    #[test]
    fn status_bar_lpm_mark() {
        for t in [crate::theme::DARK, crate::theme::DAYLIGHT, crate::theme::NIGHT_RED, crate::theme::CYBERPUNK, crate::theme::COLOR] {
            crate::theme::set(t);
            let off = StatusBar { battery: 2, ..Default::default() };
            for on in [StatusBar { lpm: true, ..off }, StatusBar { lpm: true, dry: true, ..off }] {
                let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
                off.draw(&mut a, None);
                on.draw(&mut b, None);
                let diff: std::vec::Vec<(i32, i32)> =
                    (0..SBAR_H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| a.at(x, y) != b.at(x, y)).collect();
                assert!(!diff.is_empty(), "theme {t}: LOW drawn");
                assert!(diff.iter().all(|&(x, _)| (W / 2 + 22..W - 28).contains(&x)), "theme {t}: inside the right half, left of the battery");
                off.draw(&mut b, Some(&on));
                assert!(b.px == a.px, "theme {t}: off again as before");
            }
        }
        crate::theme::set(crate::theme::DARK);
    }

    /// KEY-9.2: the hint bar's rule is whole above its labels, in every UI (Ferrite Large's broke it above each).
    #[test]
    fn hint_rule_is_unbroken() {
        let mut fb = FrameBuffer::new();
        hint_bar(&mut fb, &[("Hold ABC", "Edit"), ("OK", "Quick"), (LEFT, "Band")]);
        // RULE is LINE's colour, marked apart for the themes (the frame buffer holds LINE)
        let gaps = (0..W).filter(|&x| fb.at(x, HINT_Y) != LINE).count();
        assert_eq!(gaps, 0, "the rule broken at {gaps} px");
    }

    #[test]
    fn widgets_draw_inside_their_boxes() {
        let mut fb = FrameBuffer::new();
        fb.px.fill(0x1234);
        freq(&mut fb, 15, 225, 89, 14_652_000, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
        assert!(fb.at(15, 89 - digit_h(&DIG_46) - 1) == 0x1234, "freq painted above its digits");
        assert!(fb.at(15, 90) == 0x1234, "freq painted below the baseline");
        chips(&mut fb, 15, 97, 210, &[b"NFM", "T 100.0".as_bytes()], SURFACE);
        meter(&mut fb, 15, 124, None, 7, GREEN, SURFACE);
        assert_eq!(fb.at(16, 128), GREEN);
        assert_eq!(fb.at(15 + 8 * 10 + 1, 128), LINE);
        hint_bar(&mut fb, &[("Hold ABC", "Edit"), ("OK", "Quick"), (LEFT, "Band")]);
        hint_bar(&mut fb, &[(UP, ""), ("Knob", "Change")]);
        toast(&mut fb, b"VE3KPW-9", b"On my way", true);
        list_row(&mut fb, 41, 22, &Row { num: Some(1), name: b"Squelch", value: b"4", dot: true, selected: true, grey: false }, Cue::default(), false);
        kv(&mut fb, 20, 18, &KV_STATUS, b"Transmit", b"Ready", GREEN, false, Cue::default());
        help_box(&mut fb, 265, 33, b"Audio opens above this level. Home: SIDE1 + knob.", b"MENU 1");
        edit_cell(&mut fb, 161, 85, 72, 31, b"Tone", b"T 100.0", true, false);
        badge(&mut fb, 14, 33, 2, false, SURFACE);
        tag(&mut fb, 226, 32, b"RX", GREEN, SURFACE);
        // nothing escaped the screen's bands: the status bar rows were never touched
        assert!((0..240).all(|x| fb.at(x, 0) == 0x1234));
    }

    /// SBAR-9.1: the battery's fill is green above 80 %, amber to 31 %, red at 30 % and below, the outline red with
    /// it; at cut-off it is red and blinks (gone in the blink's off phase).
    #[test]
    fn status_bar_battery_colours() {
        if ferrite_core::model::FIXED_SUPPLY {
            return; // the RM-08 shows its supply's volts: status_bar_supply_volts
        }
        crate::theme::set(crate::theme::DARK);
        let m = crate::theme::map;
        // (the number's pixels in colour `c` inside the body, the outline's left edge)
        let bar = |pct: u8, tier: u8, cutoff: bool, blink_off: bool, c: u16| {
            let mut fb = FrameBuffer::new();
            StatusBar { battery: 4, battery_pct: pct, battery_tier: tier, battery_cutoff: cutoff, blink_off, ..Default::default() }.draw(&mut fb, None);
            let n = (5..17).flat_map(|y| (204..226).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) == m(c)).count();
            (n, fb.at(202, 10))
        };
        let lit = |r: (usize, u16)| r.0 > 10;
        assert!(lit(bar(90, 0, false, false, BATT)) && bar(90, 0, false, false, BATT).1 == m(SUB), "green number, grey outline");
        assert!(lit(bar(54, 1, false, false, AMBER)) && bar(54, 1, false, false, AMBER).1 == m(SUB));
        assert!(lit(bar(18, 2, false, false, RED)) && bar(18, 2, false, false, RED).1 == m(RED), "red, the outline too");
        assert!(lit(bar(90, 0, true, false, RED)) && bar(90, 0, true, false, RED).1 == m(RED), "the cut-off: red");
        assert_eq!(bar(90, 0, true, true, RED), (0, BG), "the blink's off phase");
    }

    /// SBAR-9.2 (ferrite#571): the charge as a number over the icon; another value draws other pixels, and 100 fits
    /// inside the body (nothing on its outline's columns but the outline).
    #[test]
    fn status_bar_battery_number() {
        if ferrite_core::model::FIXED_SUPPLY {
            return; // the RM-08 shows its supply's volts: status_bar_supply_volts
        }
        crate::theme::set(crate::theme::DARK);
        let draw = |pct: u8| {
            let mut fb = FrameBuffer::new();
            StatusBar { battery: 4, battery_pct: pct, ..Default::default() }.draw(&mut fb, None);
            (4 + SBAR_DY..17 + SBAR_DY).flat_map(|y| (203..227).map(move |x| (x, y))).map(|(x, y)| fb.at(x, y)).collect::<std::vec::Vec<u16>>()
        };
        assert_ne!(draw(82), draw(81), "the number follows the charge");
        let mut fb = FrameBuffer::new();
        StatusBar { battery: 4, battery_pct: 100, ..Default::default() }.draw(&mut fb, None);
        let m = crate::theme::map;
        assert!((4 + SBAR_DY..17 + SBAR_DY).all(|y| fb.at(202, y) == m(SUB) && fb.at(227, y) == m(SUB)), "100 inside the outline");
    }

    /// SBAR-9.3 (#658: "77 -> 88 -> 95 -> 100" seen at every power-on): until the reading settles the body holds
    /// grey dashes whatever the climbing percentage says, never its number or the tier's colour.
    #[test]
    fn status_bar_battery_dashes_while_settling() {
        if ferrite_core::model::FIXED_SUPPLY {
            return; // the RM-08 shows its supply's volts
        }
        crate::theme::set(crate::theme::DARK);
        let m = crate::theme::map;
        let draw = |pct: u8, settling: bool| {
            let mut fb = FrameBuffer::new();
            StatusBar { battery: 4, battery_pct: pct, battery_settling: settling, battery_tier: 1, ..Default::default() }.draw(&mut fb, None);
            (4 + SBAR_DY..17 + SBAR_DY).flat_map(|y| (203..227).map(move |x| (x, y))).map(|(x, y)| fb.at(x, y)).collect::<std::vec::Vec<u16>>()
        };
        assert_eq!(draw(77, true), draw(100, true), "the climbing number isn't shown");
        assert_ne!(draw(77, true), draw(77, false), "dashes, not the number");
        let px = draw(77, true);
        assert!(px.iter().any(|&c| c == m(SUB)), "grey dashes inside the body");
        assert!(!px.iter().any(|&c| c == m(AMBER)), "not in the tier's colour");
    }

    /// SBAR-2: the clock as hh:mm with Z when it is UTC; with no time, the callsign in its place.
    #[test]
    fn status_bar_clock_or_callsign() {
        let field_px = |s: &StatusBar| {
            let mut fb = FrameBuffer::new();
            s.draw(&mut fb, None);
            let (x0, x1) = if W > H { (LCLOCK.0, LCLOCK.0 + LCLOCK.1) } else { (W / 2 - CLOCK_HALF, W / 2 + CLOCK_HALF) };
            (0..SBAR_H - 1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| fb.at(x, y)).collect::<std::vec::Vec<u16>>()
        };
        let local = field_px(&StatusBar { clock: Some(14 * 60 + 32), ..Default::default() });
        let utc = field_px(&StatusBar { clock: Some(14 * 60 + 32), utc: true, ..Default::default() });
        let call = field_px(&StatusBar { call: Buf::from(b"VA7FER"), ..Default::default() });
        let none = field_px(&StatusBar::default());
        assert!(none.iter().all(|&c| c == BG), "nothing without either");
        assert!(local != none && utc != local && call != none && call != local);
        let ink = |v: &[u16]| v.iter().filter(|&&c| c != BG).count();
        assert!(ink(&utc) > ink(&local), "the Z added");
        // SBAR-2.1: 12 h draws differently, and not in UTC (which stays 24 h); `12:32p` fits the field.
        let h12 = field_px(&StatusBar { clock: Some(14 * 60 + 32), h12: true, ..Default::default() });
        assert!(h12 != local);
        assert_eq!(field_px(&StatusBar { clock: Some(14 * 60 + 32), utc: true, h12: true, ..Default::default() }), utc);
        assert!(crate::gfx::text4_width(b"12:32p", &BODY_B) <= 2 * CLOCK_HALF, "the longest fits the clock's field");
        assert!(crate::gfx::text4_width(b"12:32p", &UI_16B) <= LCLOCK.1, "and the landscape bar's");
    }

    /// A tag is outlined in its colour; in night red it is filled (red, with black text: DISP-18).
    #[test]
    fn tags_fill_in_night_red() {
        let mut fb = FrameBuffer::new();
        let w = tag(&mut fb, 226, 32, b"RX", GREEN, SURFACE);
        assert_eq!((fb.at(226 - w + 2, 34), fb.at(226 - w, 40)), (crate::theme::map(SURFACE), crate::theme::map(GREEN)));
        crate::theme::set(crate::theme::NIGHT_RED);
        let mut fb = FrameBuffer::new();
        tag(&mut fb, 226, 32, b"RX", GREEN, SURFACE);
        assert_eq!(fb.at(226 - w + 2, 34), crate::theme::NIGHT_INK, "filled red");
        crate::theme::set(crate::theme::DARK);
    }

    /// A row of chips stops at the first that wouldn't fit (never a cut chip); the selected one has a blue outline.
    #[test]
    fn chips_stop_at_the_edge() {
        let mut fb = FrameBuffer::new();
        let items: [&[u8]; 4] = [b"One", b"Two", b"", b"Three hundred"];
        // (80 px of the 12 px text; the RM-08's 16 px chips are wider: 110)
        let rw = if crate::fonts::LARGE { 110 } else { 80 };
        chips_sel(&mut fb, 10, 50, rw, &items, Some(1), SURFACE);
        let w0 = text4_width(b"One", &BODY) + 10;
        assert_eq!(fb.at(10 + w0 + CHIP_GAP, 58), crate::theme::map(BLUE), "the second chip's outline is blue");
        assert!((50..50 + CHIP_H).all(|y| (10 + rw..240).all(|x| fb.at(x, y) == 0)), "nothing past the row's width");
    }

    /// HOME-9: a toast's head must fit beside its icon, and the body after it.
    #[test]
    fn toast_fit() {
        assert!(toast_fits(b"VE3KPW-9", b"On my way", true));
        assert!(toast_fits(b"VE3KPW-9", b"", true));
        assert!(!toast_fits(&[b'W'; 60], b"", false), "a head too wide");
        assert!(!toast_fits(b"VE3KPW-9", &[b'W'; 60], false), "a body too wide");
        assert_eq!(dbm_text(-200).as_bytes(), b"-140 dBm");
        assert_eq!(dbm_text(-93).as_bytes(), b"-93 dBm");
    }

    /// A word longer than the box is cut where the line is full (wrapped text, the menu's help box); the help box
    /// keeps two lines at most.
    #[test]
    fn long_words_are_cut_at_the_box() {
        let long = [b'M'; 60];
        let mut fb = FrameBuffer::new();
        let lines = wrap(&mut fb, 10, 100, 100, 160, 113, 15, &long, &BODY, TEXT, BG);
        assert!(lines >= 2, "{lines} lines");
        assert!((100..160).all(|y| (110..240).all(|x| fb.at(x, y) == 0)), "nothing past the box");
        let mut fb = FrameBuffer::new();
        help_box(&mut fb, 200, 50, &long, b"MENU 1");
        assert!((200..250).any(|y| (16..224).any(|x| fb.at(x, y) == crate::theme::map(TEXT))));
    }

    /// Where the battery (the RT-950) or the supply's volts (the RM-08) start: the icons to their left end there.
    fn right_icons(s: &StatusBar) -> i32 {
        if ferrite_core::model::FIXED_SUPPLY && W > H && (s.battery == ferrite_core::model::DV_ABOVE || s.battery_tier == 0) {
            W - 8 - 19 // SBAR-9.4: a fine supply's icon
        } else if ferrite_core::model::FIXED_SUPPLY {
            let mut b = Buf::<8>::new();
            let _ = ufmt::uwrite!(b, "{}.{}V", s.battery / 10, s.battery % 10);
            let f = if W > H { &UI_16B } else { &BODY_B };
            W - 8 - text4_width(b.as_bytes(), f) - (W > H) as i32
        } else {
            W - 38 // SBAR-9.2: the 26 px battery
        }
    }

    /// A fixed supply (the RM-08): its icon at the right edge while fine (SBAR-9.4), its volts only when low, amber at
    /// or below 11.7 V, red under 10.6 V; above its sense's range (about 12.3 V) the icon too.
    #[test]
    fn status_bar_supply_volts() {
        if !ferrite_core::model::FIXED_SUPPLY {
            return;
        }
        crate::theme::set(crate::theme::DARK);
        let tier = |mv: u16| ferrite_core::model::MODEL.supply.tier(mv);
        let bar = |mv: u16| {
            let mut fb = FrameBuffer::new();
            let s = StatusBar { battery: ferrite_core::model::decivolts(mv), battery_tier: tier(mv), ..Default::default() };
            s.draw(&mut fb, None);
            let x0 = right_icons(&s);
            let inks: std::vec::Vec<u16> = (0..SBAR_H - 1).flat_map(|y| (x0..W).map(move |x| (x, y))).map(|(x, y)| fb.at(x, y)).filter(|&c| c != BG).collect();
            (x0, inks)
        };
        // SBAR-9.4: fine (above the amber level): the icon, no number, whatever the volts
        let (x0, ink) = bar(12_200);
        assert!(x0 > W - if W > H { 70 } else { 50 } && x0 < W - 20, "at the right edge: {x0}");
        assert!(ink.contains(&crate::theme::map(BATT)) && !ink.contains(&TEXT), "12.2 V: the icon alone");
        assert_eq!(bar(12_200).1, bar(11_900).1, "no number while fine");
        let (x1, low) = bar(11_500);
        assert!(x1 > W - if W > H { 70 } else { 50 } && x1 < W - 20, "at the right edge: {x1}");
        assert!(low.contains(&AMBER) && !low.contains(&TEXT), "11.5 V: the volts, amber");
        assert!(bar(10_400).1.contains(&RED) && !bar(10_400).1.contains(&AMBER), "10.4 V: red");
        assert_ne!(bar(11_500).1, bar(11_000).1, "low: the volts change");
        // above the supply sense's range (about 12.3 V): the supply's icon, green, no number
        let above = bar(ferrite_core::model::SUPPLY_ABOVE).1;
        assert!(above.contains(&crate::theme::map(BATT)) && !above.contains(&TEXT), "above the range: the icon alone");
    }
}
