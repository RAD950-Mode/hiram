//! The boot screen: logo, wordmark, version and callsign, nothing else while the start-up is quick (BOOT-9,
//! decision 215: no progress bar, no "Self-test n of m"); a step that takes long gets one line naming it ([`BootInfo::note`]).
//! A failed check shows on the same screen, in red, naming the check; the radio then waits for a key (BOOT-10).
//! With the boot screen set to the owner card (MENU 0 7 3 3, SETUP-11), the card fills the screen instead and
//! the wordmark, version and self-test shrink to its bottom line (BootC mock-up, less its small logo); a failed
//! check still shows the logo screen, as the failure matters more.
//!
//! BOOT-18 (decision 321): the logo screen animates for its first [`ANIM_MS`] ("Charge and flash",
//! research/boot-animation/preview.html): the 14 windings fill in dim 25 ms apart, then the logo and the wordmark
//! flash bright together with a glow that settles. [`draw_at`] draws the screen as the animation has it `t` ms
//! in, [`frame`] only the logo and the wordmark (the version, the line and the status are never redrawn by it);
//! from [`ANIM_MS`] on both are the still screen's pixels. The owner card doesn't animate.
use crate::assets::*;
use crate::fonts::*;
#[cfg(not(feature = "flavour-hiram"))]
use crate::bootanim::{self, Logo, Name, WINDINGS};
#[cfg(feature = "flavour-hiram")]
use crate::bootanim::{self, WINDINGS};
#[cfg(not(feature = "flavour-hiram"))]
use crate::gfx::{blend, text4_ink, text4_width, Align, Gfx, BG, BLUE, LINE, RED, SUB, TEXT};
#[cfg(feature = "flavour-hiram")]
use crate::gfx::{blend, text4_width, Align, Gfx, BG, BLUE, LINE, RED, SUB, TEXT};
use crate::panel::{Panel, H, W};
use crate::theme::{ink_on, map, map_bg};
use crate::text::Buf;
use crate::v;
use crate::widgets::{fit, hint_bar, HINT_Y, SHORT};

/// BOOT-9, SELF-3: the line naming a check that is still running after half a second (no "…" after it: the text
/// fonts have none, a "?" showed).
pub fn check_note<const N: usize>(b: &mut Buf<N>, label: &str) {
    let _ = ufmt::uwrite!(b, "Checking {}", label);
}

/// The status line while Back to stock writes the backup, under "Back to stock" (Ferrite XL's line holds 24 characters).
pub const RESTORING: &[u8] = if 28 * crate::fonts::BODY_ADV > W { b"Keep the cable in" } else { b"Restoring: keep the cable in" };

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Pending,
    Ok,
    Off,
    Fail,
}

#[derive(Clone, Copy)]
pub struct Check {
    pub label: &'static str,
    pub value: &'static str,
    pub state: State,
}

/// The owner card's lines (SETUP-11): user data, any bytes. Characters the fonts lack draw as '?', and a line
/// too long for the screen is cut; the e-mail (up to 40 characters, ferrite#378) takes two lines when it needs them.
#[derive(Clone, Copy, Default)]
pub struct Owner<'a> {
    pub name: &'a [u8],
    pub phone: &'a [u8],
    /// The e-mail's first part and the rest (stored apart), shown as one.
    pub email: &'a [u8],
    pub email_more: &'a [u8],
}

impl Owner<'_> {
    /// The e-mail whole, into `buf`.
    pub fn email<'b>(&self, buf: &'b mut [u8; 48]) -> &'b [u8] {
        let (a, b) = (&self.email[..self.email.len().min(48)], self.email_more);
        let b = &b[..b.len().min(48 - a.len())];
        buf[..a.len()].copy_from_slice(a);
        buf[a.len()..a.len() + b.len()].copy_from_slice(b);
        &buf[..a.len() + b.len()]
    }
}

pub struct BootInfo<'a> {
    pub version: &'a str,
    /// The owner's callsign, on the owner card; None until one is set.
    pub callsign: Option<&'a [u8]>,
    /// The logo screen's line under the version: Power-on message (0 7 3 2) gives the callsign, a text or None.
    pub line: Option<&'a [u8]>,
    /// The owner card, when the boot screen is set to it (MENU 0 7 3 3); None: the logo.
    pub owner: Option<Owner<'a>>,
    pub checks: &'a [Check],
    /// A slow step's line ("Checking GPS…", "Installing SSB patch"); None: the status line stays empty.
    pub note: Option<&'a [u8]>,
}

/// The text column's width, 12 px margins.
const COL: i32 = W - 24;
/// The logo's left edge: centred.
pub const LOGO_X: i32 = W / 2 - bootanim::SIZE / 2;
/// The logo screen's rows, top to bottom: the logo's top, the wordmark's, the version's and the line's baselines,
/// the status line's box (top, bottom, baseline). The short (landscape) screen packs them closer: 240 rows hold
/// the same stack with the foot under it. There each line's box ends before the next line's ink starts (#672: the
/// line's box once covered the version's lower half): the logo's square at the top (its windings' ends 7 rows
/// down), the wordmark's box under it, the version's digits clear of the line's box, the line's box above the
/// status line's.
#[cfg(not(feature = "flavour-hiram"))]
pub const LOGO_Y: i32 = if SHORT { 0 } else { 28 };
#[cfg(feature = "flavour-hiram")]
pub const LOGO_Y: i32 = 0;
#[cfg(not(feature = "flavour-hiram"))]
pub const NAME_BASE: i32 = if SHORT { 152 } else { 188 };
#[cfg(feature = "flavour-hiram")]
pub const NAME_BASE: i32 = 126; // NAME_26's background starts below the portrait's last row.
#[cfg(not(feature = "flavour-hiram"))]
const VER_BASE: i32 = NAME_BASE + 21;
#[cfg(feature = "flavour-hiram")]
const VER_BASE: i32 = if SHORT { 182 } else { 274 };
#[cfg(not(feature = "flavour-hiram"))]
const LINE_BASE: i32 = if SHORT { 196 } else { 243 };
#[cfg(feature = "flavour-hiram")]
const LINE_BASE: i32 = if SHORT { 196 } else { 259 };
const STATUS: (i32, i32, i32) = if SHORT { (201, FOOT.0, 215) } else { (276, 298, 290) };
/// The foot's line: its first row and its baseline (the 16 px text's tall letters need 14 rows over it: at H - 12
/// their tops were cut).
const FOOT: (i32, i32) = if crate::fonts::LARGE && SHORT { (H - 21, H - 7) } else if crate::fonts::LARGE { (H - 22, H - 7) } else { (H - 22, H - 12) };

/// The callsign in capitals (SETUP-12), at most 16 characters.
fn upper(call: &[u8], out: &mut [u8; 16]) -> usize {
    let n = call.len().min(out.len());
    for (d, s) in out.iter_mut().zip(call) {
        *d = s.to_ascii_uppercase();
    }
    n
}

/// Full screen.
pub fn draw(lcd: &mut impl Panel, b: &BootInfo) {
    paint(lcd, b, true)
}

/// Only what the self-test changes: the bar and the status line (the logo, wordmark and card stay). Redrawing the
/// whole screen per check flashed the logo on the radio (Oct 12, 2026). Call after [`draw`], with the same
/// owner/failed layout (a failure switches from the card to the logo screen: [`draw`] again then).
pub fn update(lcd: &mut impl Panel, b: &BootInfo) {
    paint(lcd, b, false)
}

/// Whether `b` shows the owner card (the logo screen otherwise): a change needs [`draw`].
pub fn shows_card(b: &BootInfo) -> bool {
    b.owner.is_some() && !b.checks.iter().any(|c| c.state == State::Fail)
}

/// BOOT-18: [`draw`] with the logo and the wordmark as the animation has them `t` ms in (at 0 not there yet).
pub fn draw_at(lcd: &mut impl Panel, b: &BootInfo, t: u32) {
    paint_at(lcd, b, true, Some(t))
}

/// BOOT-18: one frame of the animation, `t` ms in: only the logo's square and the wordmark's line (every pixel of
/// them once, no blank between). Nothing on the owner card. From [`ANIM_MS`] on, the still screen's pixels.
pub fn frame(lcd: &mut impl Panel, b: &BootInfo, t: u32) {
    if !shows_card(b) {
        anim(lcd, t)
    }
}

/// BOOT-9: the logo screen shows at least this long, ms.
pub const LOGO_MS: u32 = 1500;
/// BOOT-9 (decision 531, #268): the owner card shows at least this long, ms (any key skips it), long enough for a
/// finder to read it.
pub const CARD_MS: u32 = 8000;
/// BOOT-9: a check still pending this long, ms, counts as failed.
pub const CHECKS_MS: u32 = 5000;

/// BOOT-9: whether the boot screen ends `t` ms in: every check reported (`done`), the screen's least time gone or
/// a key pressed on the owner card (`skip`), the animation over; or a check still pending at [`CHECKS_MS`]. The
/// owner card's longer time holds only the screen: the checks still fail at [`CHECKS_MS`].
pub fn ends(t: u32, card: bool, done: bool, skip: bool, animating: bool) -> bool {
    let least = if card { CARD_MS } else { LOGO_MS };
    (done && (t >= least || skip) && !animating) || (!done && t >= CHECKS_MS) || t >= least.max(CHECKS_MS)
}

/// BOOT-18: the animation's length, ms: the windings fill from 100 ms, 25 ms apart; the flash at [`FLASH_AT`];
/// the glow settled by here, and the screen is the still one.
pub const ANIM_MS: u32 = 1300;
/// The first winding starts to fill, ms.
const FILL_AT: u32 = 100;
/// One winding to the next, ms.
const FILL_MS: u32 = 25;
/// A winding's fade in, ms.
#[cfg(not(feature = "flavour-hiram"))]
const FILL_RISE: u32 = 90;
/// The flash: the last winding filled, then a 180 ms pause.
pub const FLASH_AT: u32 = FILL_AT + WINDINGS as u32 * FILL_MS + 180;
/// The flash's strength (0-255) every 10 ms from [`FLASH_AT`]: a 60 ms rise, then the preview's decay
/// (e^(-t/260 ms)) scaled to reach 0 at [`ANIM_MS`] so the last frame is the still one. Read once a frame: a
/// `const`, in the slow flash.
#[cfg(not(feature = "flavour-hiram"))]
const FLASH: [u8; 68] = [
    0, 42, 85, 128, 170, 207, 198, 190, 182, 174, 167, 160, 153, 146, 140, 134, 128, 123, 117, 112, 107, 102, 97, 93,
    89, 85, 81, 77, 73, 69, 66, 63, 60, 57, 54, 51, 48, 46, 43, 41, 38, 36, 34, 32, 30, 28, 26, 24, 23, 21, 19, 18,
    16, 15, 14, 12, 11, 10, 9, 8, 6, 5, 4, 3, 3, 2, 1, 0,
];
/// The wordmark's line box: its top and bottom rows (the version's box starts under the wordmark/tagline).
#[cfg(not(feature = "flavour-hiram"))]
const NAME_Y: (i32, i32) = (NAME_BASE - 40, NAME_BASE - 40 + 48);
#[cfg(all(test, feature = "flavour-hiram"))]
const NAME_Y: (i32, i32) = (NAME_BASE - 26, 242);
/// How far the wordmark's glow reaches past its core box, px; the core box is the ink's, less this much each side
/// and between these rows.
#[cfg(not(feature = "flavour-hiram"))]
const NAME_REACH: i32 = 15;
#[cfg(not(feature = "flavour-hiram"))]
const NAME_IN: i32 = 10;
#[cfg(not(feature = "flavour-hiram"))]
const NAME_CORE_Y: (i32, i32) = (NAME_BASE - 20, NAME_BASE - 8);
/// The halos' strongest levels (of 15) at the flash's peak: about the preview's glow seen through its blur.
#[cfg(not(feature = "flavour-hiram"))]
const LOGO_HALO: u32 = 6;
#[cfg(not(feature = "flavour-hiram"))]
const NAME_HALO: u32 = 6;

/// x/den eased out (cubic) as 0-256; x past den is 256.
#[cfg(not(feature = "flavour-hiram"))]
fn ease(x: u32, den: u32) -> u32 {
    let k = 256 - x.min(den) * 256 / den;
    256 - k * k * k / 65536
}

/// 0-256 as a blend level 0-15.
#[cfg(not(feature = "flavour-hiram"))]
fn level(a: u32) -> u8 {
    ((a * 15 + 128) >> 8).min(15) as u8
}

/// The flash's strength `t` ms in (0-255).
#[cfg(not(feature = "flavour-hiram"))]
fn flash(t: u32) -> u32 {
    if t < FLASH_AT {
        return 0;
    }
    FLASH.get(((t - FLASH_AT) / 10) as usize).map_or(0, |&f| f as u32)
}

/// One frame: the logo and the wordmark as they are `t` ms in. Worked out here once a frame; the pixels are
/// `bootanim`'s.
#[cfg(not(feature = "flavour-hiram"))]
#[inline(never)]
fn anim(lcd: &mut dyn Panel, t: u32) {
    let t = t.min(ANIM_MS);
    let bg = map_bg(BG);
    let (ring, wind, hi) = (ink_on(map(SUB), bg), ink_on(map(BLUE), bg), ink_on(map(TEXT), bg));
    let f = flash(t);
    let flashed = t >= FLASH_AT;
    let mut halo = [0u16; 16];
    for (a, c) in halo.iter_mut().enumerate() {
        *c = blend(bg, wind, a as u8);
    }
    // The ring: up to a third while the windings fill, then full in 120 ms from the flash.
    let ring_a = if flashed { 82 + 174 * ease(t - FLASH_AT, 120) / 256 } else { 82 * ease(t, 200) / 256 };
    let ring = match level(ring_a) {
        15 => ring,
        a => blend(bg, ring, a),
    };
    // Each winding: dim (0.37) in 90 ms from its turn; from the flash full, tinted toward white by the flash.
    let tint = blend(wind, hi, level(230 * f / 255));
    let wind: [(u16, u8); WINDINGS] = core::array::from_fn(|i| {
        let at = FILL_AT + i as u32 * FILL_MS;
        if flashed {
            (tint, 15)
        } else {
            (wind, level(95 * ease(t.saturating_sub(at), FILL_RISE) * (t >= at) as u32 / 256))
        }
    });
    let peak = |k: u32| ((k * f + 127) / 255) as u8;
    if crate::logo::present() {
        // UPD-23: no logo part, the wordmark alone
        bootanim::logo(lcd, LOGO_X, LOGO_Y, &Logo { bg, ring, wind, halo, peak: peak(LOGO_HALO) });
    }
    if !flashed {
        return; // the wordmark's line stays as drawn: empty
    }
    // The wordmark in 90 ms from the flash, as the still screen places it (text4_aligned, centred on its ink).
    let s = b"FERRITE";
    let w = text4_width(s, &WORD_40);
    let (l, r) = text4_ink(s, &WORD_40).unwrap_or((0, w));
    let x = W / 2 - (l + r) / 2;
    let core = (x + l + NAME_IN, x + r - NAME_IN, NAME_CORE_Y.0, NAME_CORE_Y.1);
    let area = (x.min(x + l - NAME_REACH), (x + w).max(x + r + NAME_REACH), NAME_Y.0, NAME_Y.1);
    let name = Name { bg, fg: hi, alpha: level(ease(t - FLASH_AT, 90)), halo, peak: peak(NAME_HALO), core, reach: NAME_REACH };
    bootanim::name(lcd, s, &WORD_40, x, NAME_BASE, area, &name);
}

/// The still logo (the animation's last frame: the ring and the windings at full), when the logo part is there
/// (UPD-23); the wordmark alone otherwise.
#[cfg(not(feature = "flavour-hiram"))]
#[inline(never)]
fn still_logo(lcd: &mut dyn Panel) {
    if crate::logo::present() {
        let bg = map_bg(BG);
        let (ring, wind) = (ink_on(map(SUB), bg), ink_on(map(BLUE), bg));
        bootanim::logo(lcd, LOGO_X, LOGO_Y, &Logo { bg, ring, wind: [(wind, 15); WINDINGS], halo: [bg; 16], peak: 0 });
    }
}

/// Hiram flavour splash: 92 px Hiram Percy Maxim portrait medallion (inside the 112x112 `RING` mask of SPI
/// `logo.bin`, centered at (55.5, 51.5)), `HIRAM` + `Experimental & HF DSP`, and Comp D's `OFFICIAL FLAVOUR OF
/// [toroid] FERRITE` candy-cup sublogo streamed from the `HFLV` chunk of `logo.bin`.
#[cfg(feature = "flavour-hiram")]
#[inline(never)]
fn hiram_portrait(lcd: &mut dyn Panel, x: i32, y: i32) {
    use crate::logo::{Rows, RING};
    if !crate::logo::present() {
        return;
    }
    let bg = map_bg(BG);
    let light_bg = ((bg >> 11) as u32 + (((bg >> 5) & 63) as u32) / 2 + (bg & 31) as u32) > 48;
    let (p_bg, p_fg) = if light_bg {
        (crate::gfx::SURFACE, TEXT)
    } else {
        (bg, ink_on(map(TEXT), bg))
    };
    const S: i32 = bootanim::SIZE;
    lcd.window(x, y, x + S - 1, y + S - 1);
    lcd.mask_hint(x, y, x + S - 1, y + S - 1, p_fg);
    if lcd.text_only() {
        return;
    }
    let mut r1 = Rows::new(RING);
    let mut a1 = [0u8; S as usize];
    let mut line = [0u16; S as usize];
    for row in 0..S {
        r1.next_row(&mut a1);
        // Portrait is centered at (55.5, 51.5) with radius 45.5 px (diameter 92 px).
        let dy = 2 * row + 1 - 104;
        for (col, px) in line.iter_mut().enumerate() {
            let mut c = if light_bg {
                let dx = 2 * col as i32 + 1 - S;
                let d2 = dx * dx + dy * dy;
                // Softly anti-aliased dark circular backdrop on light themes (r = 45..46 px).
                if d2 <= 90 * 90 {
                    p_bg
                } else if d2 < 92 * 92 {
                    let a = ((92 * 92 - d2) * 15 / (92 * 92 - 90 * 90)) as u8;
                    blend(bg, p_bg, a)
                } else {
                    bg
                }
            } else {
                bg
            };
            if a1[col] != 0 {
                c = blend(c, p_fg, a1[col]);
            }
            *px = c;
        }
        lcd.push_buf(&line);
    }
}

/// Detect red-only night-vision themes (Night Red) so full-color SPI sprites tint cleanly to red luminance.
#[cfg(feature = "flavour-hiram")]
fn is_red_theme(bg: u16, fg: u16) -> bool {
    let (fr, fg_g, fb) = (fg >> 11, (fg >> 5) & 63, fg & 31);
    let (br, bg_g, bb) = (bg >> 11, (bg >> 5) & 63, bg & 31);
    br < 8 && bg_g < 8 && bb < 8 && fr >= 14 && fg_g < 14 && fb < 8
}

/// Stream the muted Take 6 `flavour` candy-cup sprite and `18x18` mini Ferrite toroid from `part::LOGO`'s `HFLV`
/// chunk (zero MCU flash, zero static RAM). Returns the mini toroid size drawn (0 if absent).
#[cfg(feature = "flavour-hiram")]
#[inline(never)]
fn hiram_flavour_sublogo(lcd: &mut dyn Panel, cup_y: i32, tor_x: i32, tor_y: i32) {
    let Some(base) = crate::logo::hflv_offset() else { return };
    let mut hdr = [0u8; 4];
    if !crate::logo::read_body_at(base + 4, &mut hdr) {
        return;
    }
    let (cw, ch, pal_n, tor_s) = (hdr[0] as usize, hdr[1] as usize, hdr[2] as usize, hdr[3] as usize);
    if cw == 0 || cw > 80 || ch == 0 || ch > 64 || pal_n > 64 || tor_s > 24 {
        return;
    }
    let bg = map_bg(BG);
    let fg = ink_on(map(TEXT), bg);
    let red_only = is_red_theme(bg, fg);
    let mut pal_raw = [0u8; 128];
    let pal_bytes = pal_n * 2;
    if !crate::logo::read_body_at(base + 8, &mut pal_raw[..pal_bytes]) {
        return;
    }
    let mut pal = [bg; 65];
    for i in 0..pal_n {
        let c = u16::from_le_bytes([pal_raw[i * 2], pal_raw[i * 2 + 1]]);
        pal[i + 1] = if red_only {
            let lum = ((c >> 11) as u32 * 77 + (((c >> 5) & 63) as u32 >> 1) * 150 + (c & 31) as u32 * 29) >> 8;
            let a = ((lum * 15) / 31).min(15) as u8;
            blend(bg, fg, a)
        } else {
            c
        };
    }

    // 1. Draw centered candy-cup sprite (`cw x ch`) at `cup_y`
    let cx = (W - cw as i32) / 2;
    lcd.window(cx, cup_y, cx + cw as i32 - 1, cup_y + ch as i32 - 1);
    lcd.mask_hint(cx, cup_y, cx + cw as i32 - 1, cup_y + ch as i32 - 1, fg);
    let pix_off = base + 8 + pal_bytes as u32;
    if !lcd.text_only() {
        let mut row_idx = [0u8; 80];
        let mut row_px = [0u16; 80];
        for r in 0..ch {
            if !crate::logo::read_body_at(pix_off + (r * cw) as u32, &mut row_idx[..cw]) {
                return;
            }
            for x in 0..cw {
                let k = row_idx[x] as usize;
                row_px[x] = if k <= pal_n { pal[k] } else { bg };
            }
            lcd.push_buf(&row_px[..cw]);
        }
    }

    // 2. Draw `tor_s x tor_s` Ferrite toroid (low nibble = ring in SUB, high nibble = windings in BLUE)
    if tor_s == 0 {
        return;
    }
    let ring_col = ink_on(map(SUB), bg);
    let wind_col = ink_on(map(BLUE), bg);
    lcd.window(tor_x, tor_y, tor_x + tor_s as i32 - 1, tor_y + tor_s as i32 - 1);
    lcd.mask_hint(tor_x, tor_y, tor_x + tor_s as i32 - 1, tor_y + tor_s as i32 - 1, wind_col);
    if lcd.text_only() {
        return;
    }
    let tor_off = pix_off + (cw * ch) as u32;
    let mut trow = [0u8; 24];
    let mut tpx = [0u16; 24];
    for r in 0..tor_s {
        if !crate::logo::read_body_at(tor_off + (r * tor_s) as u32, &mut trow[..tor_s]) {
            return;
        }
        for x in 0..tor_s {
            let b = trow[x];
            let ra = b & 0x0F;
            let wa = b >> 4;
            let mut c = bg;
            if ra != 0 {
                c = blend(c, ring_col, ra);
            }
            if wa != 0 {
                c = blend(c, wind_col, wa);
            }
            tpx[x] = c;
        }
        lcd.push_buf(&tpx[..tor_s]);
    }
}

#[cfg(feature = "flavour-hiram")]
#[inline(never)]
fn hiram_splash(lcd: &mut dyn Panel) {
    hiram_portrait(lcd, LOGO_X, LOGO_Y);
    lcd.text4_aligned(W / 2, NAME_BASE, Align::Center, b"HIRAM", &NAME_26, TEXT, BG);
    lcd.text4_aligned(W / 2, NAME_BASE + 16, Align::Center, b"Experimental & HF DSP", &BODY_B, BLUE, BG);
    // Flanking hairlines + "OFFICIAL FLAVOUR OF"
    let of_text = b"OFFICIAL FLAVOUR OF";
    let of_w = text4_width(of_text, &BODY);
    let rule_gap = 6;
    let left_end = (W - of_w) / 2 - rule_gap;
    let right_start = (W + of_w) / 2 + rule_gap;
    if left_end > 20 {
        lcd.fill(18, 204, left_end - 18, 1, LINE);
        lcd.fill(right_start, 204, W - 18 - right_start, 1, LINE);
    }
    lcd.text4_aligned(W / 2, 209, Align::Center, of_text, &BODY, SUB, BG);
    // Centered `[18x18 toroid] FERRITE` lockup
    let fw = text4_width(b"FERRITE", &NAME_22);
    let total_w = 18 + 5 + fw;
    let start_x = (W - total_w) / 2;
    hiram_flavour_sublogo(lcd, 147, start_x, 215);
    lcd.text4(start_x + 23, 232, b"FERRITE", &NAME_22, TEXT, BG);
}

#[cfg(feature = "flavour-hiram")]
#[inline(never)]
fn anim(lcd: &mut dyn Panel, t: u32) {
    if t == 0 {
        return;
    }
    hiram_splash(lcd);
}

#[cfg(feature = "flavour-hiram")]
#[inline(never)]
fn still_logo(lcd: &mut dyn Panel) {
    hiram_splash(lcd);
}

fn paint(lcd: &mut impl Panel, b: &BootInfo, full: bool) {
    paint_at(lcd, b, full, None)
}

fn paint_at(lcd: &mut impl Panel, b: &BootInfo, full: bool, t: Option<u32>) {
    let n = b.checks.len() as i32;
    let done = b.checks.iter().filter(|c| c.state != State::Pending).count() as i32;
    let failed = b.checks.iter().find(|c| c.state == State::Fail);
    if let (Some(o), None) = (b.owner, failed) {
        return card(lcd, b, &o, done, n, full);
    }
    if full {
        lcd.fill(0, 0, W, H, BG);
        if let Some(t) = t {
            anim(lcd, t);
        } else {
            still_logo(lcd);
            #[cfg(not(feature = "flavour-hiram"))]
            lcd.text4_aligned(W / 2, NAME_BASE, Align::Center, b"FERRITE", &WORD_40, TEXT, BG);
        }
        lcd.text4_aligned(W / 2, VER_BASE, Align::Center, b.version.as_bytes(), &BODY, SUB, BG);
        if let Some(l) = b.line {
            lcd.text4_aligned(W / 2, LINE_BASE, Align::Center, crate::widgets::fit_name(l, &TITLE, COL), &TITLE, TEXT, BG);
        }
    }
    let _ = (done, n);
    let mut line = Buf::<31>::new();
    let (text, col): (&[u8], u16) = if let Some(c) = failed {
        (v!(line, "{}: {}", c.label, if c.value.is_empty() { "failed" } else { c.value }), RED)
    } else {
        (b.note.unwrap_or(b""), SUB)
    };
    // Each line paints its own full width (no blank first).
    crate::widgets::field(lcd, 0, W, STATUS.0, STATUS.1, STATUS.2, text, &crate::widgets::st(&BODY, col, BG, Align::Center));
    // BOOT-9.1: the foot says # is help (HOME-10), unless a failed check needs its "any key"
    let more: &[u8] = if failed.is_some() { b"Any key: continue" } else { b"Press # for help" };
    crate::widgets::field(lcd, 0, W, FOOT.0, H, FOOT.1, more, const { &crate::widgets::st(&BODY, SUB, BG, Align::Center) });
}

/// The owner card (D13, BootC mock-up): who owns the radio and how to reach them, with the logo, version and
/// self-test in one line at the bottom. Any key skips it (the firmware's UI task).
fn card(lcd: &mut impl Panel, b: &BootInfo, o: &Owner, done: i32, n: i32, full: bool) {
    if full {
        card_static(lcd, b, o);
    }
    // The bottom line: wordmark and version, the self-test on the right (the version gives way); the bar.
    let brand: &[u8] = if cfg!(feature = "flavour-hiram") { b"HIRAM" } else { b"FERRITE" };
    let x = 12 + crate::gfx::text4_width(brand, &BODY_B);
    // A slow step's note on the right (the version gives way); nothing while the start-up is quick (decision 215).
    let _ = (done, n);
    let status: &[u8] = b.note.unwrap_or(b"");
    let right = W - 12 - crate::gfx::text4_width(status, &BODY);
    // (Ferrite XL: the wordmark gives way too while a note doesn't fit beside it, "Checking BK4829 VHF")
    if NOTE_OVER {
        crate::widgets::field(lcd, 12, x - 6, HINT_Y - 35, HINT_Y - 19, HINT_Y - 23, if right < x + 8 { b"" } else { b"FERRITE" }, const { &crate::widgets::st(&BODY_B, TEXT, BG, Align::Left) });
    }
    let version = if crate::gfx::text4_width(b.version.as_bytes(), &BODY) <= right - x - 8 { b.version.as_bytes() } else { b"" }; // whole or not
    crate::widgets::field(lcd, x + 6, W - 18 - x, HINT_Y - 35, HINT_Y - 19, HINT_Y - 23, version, const { &crate::widgets::st(&BODY, SUB, BG, Align::Left) });
    crate::widgets::field(lcd, right, W - 12 - right, HINT_Y - 35, HINT_Y - 19, HINT_Y - 23, status, const { &crate::widgets::st(&BODY, SUB, BG, Align::Left) });
}

/// The owner card's lines: the baselines of its title, the callsign, the name, the rule's row, the contact lines' title,
/// and the step between the phone and each line of the e-mail. (The short screen's are closer, all three contact lines
/// over the bottom line: at the tall screen's places the e-mail's second line was left out.)
const CARD: (i32, i32, i32, i32, i32, i32) = if SHORT { (26, 57, 81, 90, 108, 20) } else { (32, 66, 93, 113, 137, 17) };

/// Whether the longest note and the wordmark don't fit the card's bottom line together ([`card`] draws both then).
const NOTE_OVER: bool = 12 + 27 * crate::fonts::BODY_ADV > W - 24;

/// The card's fixed part: drawn once.
fn card_static(lcd: &mut impl Panel, b: &BootInfo, o: &Owner) {
    lcd.fill(0, 0, W, H, BG);
    lcd.text4(12, CARD.0, b"THIS RADIO BELONGS TO", &BODY, SUB, BG);
    if let Some(call) = b.callsign {
        let mut up = [0u8; 16];
        let k = upper(call, &mut up);
        lcd.text4(12, CARD.1, fit(&up[..k], &NAME_26, COL), &NAME_26, TEXT, BG); // 13 characters fit (decision 220)
    }
    lcd.text4(12, CARD.2, fit(o.name, &BODY_B, COL), &BODY_B, TEXT, BG);
    let mut buf = [0u8; 48];
    let email = o.email(&mut buf);
    if !o.phone.is_empty() || !email.is_empty() {
        lcd.fill(12, CARD.3, COL, 1, LINE);
        // (a screen whose column is narrower than the line, Ferrite XL's at 16 px: on two lines)
        const TWO: bool = crate::fonts::BODY_ADV * 24 > W - 24;
        let mut y = if TWO {
            lcd.text4(12, 132, b"IF FOUND,", &BODY, SUB, BG);
            lcd.text4(12, 152, b"PLEASE CONTACT", &BODY, SUB, BG);
            172
        } else {
            lcd.text4(12, CARD.4, b"IF FOUND, PLEASE CONTACT", &BODY, SUB, BG);
            CARD.4 + 18 + 2 * SHORT as i32
        };
        let (e1, e2) = crate::widgets::two_lines(email, &BODY_B, COL);
        for line in [o.phone, e1, e2].into_iter().filter(|l| !l.is_empty()) {
            if y > HINT_Y - 40 {
                break; // it would meet the bottom line
            }
            lcd.text4(12, y, fit(line, &BODY_B, COL), &BODY_B, TEXT, BG);
            y += if TWO { 20 } else { CARD.5 };
        }
    }
    if !NOTE_OVER {
        let brand: &[u8] = if cfg!(feature = "flavour-hiram") { b"HIRAM" } else { b"FERRITE" };
        lcd.text4(12, HINT_Y - 23, brand, &BODY_B, TEXT, BG);
    }
    // (Ferrite XL's bar has no room for both)
    let hints = [("Any key", "skip"), ("", "Set in Console")];
    hint_bar(lcd, if const { LARGE && W < 320 } { &hints[1..] } else { &hints });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::FrameBuffer;

    fn count(fb: &FrameBuffer, y0: i32, y1: i32, c: u16) -> usize {
        (y0..y1).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) == c).count()
    }

    fn info<'a>(owner: Option<Owner<'a>>, checks: &'a [Check]) -> BootInfo<'a> {
        BootInfo { version: "v0.9.0", callsign: Some(b"va7fer"), line: Some(b"Hello"), owner, checks, note: None }
    }

    /// BOOT-9 (#672): on every screen size the logo screen's lines don't cover each other: adding the line under
    /// the version (a callsign with descenders' room) and a status note changes only pixels that were the ground,
    /// so the wordmark, the version and the line each show whole (the RM-08's line box once hid half the version).
    #[test]
    fn the_logo_screens_lines_show_whole() {
        let ok = [Check { label: "Flash", value: "", state: State::Ok }];
        let bare = BootInfo { line: None, ..info(None, &ok) };
        let (mut a, mut b) = (FrameBuffer::new(), FrameBuffer::new());
        draw(&mut a, &bare);
        draw(&mut b, &BootInfo { line: Some(b"VA7FER gpq"), note: Some(b"Checking GPS"), ..bare });
        let mut changed = 0;
        for y in 0..H {
            for x in 0..W {
                if a.at(x, y) != b.at(x, y) {
                    assert_eq!(a.at(x, y), BG, "({x}, {y}): the line or the note drew over the screen's ink");
                    changed += 1;
                }
            }
        }
        assert!(changed > 100, "the line and the note drawn");
        // the version's digits sit below the wordmark's box (the animation redraws it every frame)
        let mut v = FrameBuffer::new();
        draw(&mut v, &BootInfo { version: "", ..bare });
        let first = (0..H).find(|&y| (0..W).any(|x| v.at(x, y) != a.at(x, y))).unwrap();
        assert!(first >= NAME_Y.1, "the version's top row {first} inside the wordmark's box (to {})", NAME_Y.1);
    }

    /// BOOT-9 (decision 531, #268): the owner card shows at least 8 s, any key skips it; the logo at least 1.5 s;
    /// a check still pending at 5 s ends the boot screen (it counts as failed) even while the card shows.
    #[test]
    fn the_owner_card_shows_8_s_unless_a_key_skips_it() {
        assert_eq!(CARD_MS, 8000);
        // The card, every check done: held until 8 s, or ended by a key.
        assert!(!ends(7999, true, true, false, false));
        assert!(ends(8000, true, true, false, false));
        assert!(ends(600, true, true, true, false));
        // The logo: 1.5 s, not before the animation ends.
        assert!(!ends(1499, false, true, false, false));
        assert!(ends(1500, false, true, false, false));
        assert!(!ends(1500, false, true, false, true));
        // A check still pending: 5 s, card or not; the card's time doesn't delay the failure.
        assert!(!ends(4999, true, false, false, false));
        assert!(ends(5000, true, false, false, false));
        assert!(ends(5000, false, false, false, true));
    }

    /// BOOT-10: a failed check names itself in red ("failed" when it has no value of its own) with "Any key:
    /// continue" under it, on the logo screen even when the owner card is set.
    #[test]
    fn a_failed_check_shows_in_red_on_the_logo_screen() {
        let owner = Owner { name: b"Alex", phone: b"", email: b"", email_more: b"" };
        let bad = [Check { label: "Flash", value: "", state: State::Fail }];
        let b = info(Some(owner), &bad);
        assert!(!shows_card(&b));
        let mut fb = FrameBuffer::new();
        draw(&mut fb, &b);
        assert!(count(&fb, STATUS.0, STATUS.1, RED) > 50, "the check's line in red");
        assert!((H - 22..H).flat_map(|y| (0..W).map(move |x| (x, y))).any(|(x, y)| fb.at(x, y) != BG), "any key: continue");
        #[cfg(not(feature = "flavour-hiram"))]
        assert!(count(&fb, LOGO_Y, LOGO_Y + 112, BLUE) > 100, "the logo");
        #[cfg(feature = "flavour-hiram")]
        assert!((LOGO_Y..LOGO_Y + 112).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) != BG).count() > 1000, "the logo");
    }

    /// BOOT-9.1: with every check fine, the logo screen's foot says "Press # for help" (a line of text there).
    #[test]
    fn the_foot_says_hash_is_help() {
        let ok = [Check { label: "Flash", value: "", state: State::Ok }];
        let mut fb = FrameBuffer::new();
        draw(&mut fb, &info(None, &ok));
        let lit = (H - 22..H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x, y) != BG).count();
        assert!(lit > 100, "the help line: {lit} pixels");
    }

    /// SETUP-11: the owner card with only a name has no contact block (no rule, no "If found"); with a phone or an
    /// email it has. The callsign shows in capitals.
    #[test]
    fn the_owner_card_shows_contact_lines_only_when_set() {
        let mut fb = FrameBuffer::new();
        let ok = [Check { label: "Flash", value: "", state: State::Ok }];
        let b = info(Some(Owner { name: b"Alex", phone: b"", email: b"", email_more: b"" }), &ok);
        assert!(shows_card(&b));
        draw(&mut fb, &b);
        assert_eq!(count(&fb, CARD.3, CARD.3 + 1, LINE), 0);
        let (y0, y1) = (CARD.4 - 7, 190.min(HINT_Y - 36)); // above the bottom line
        assert_eq!(count(&fb, y0, y1, TEXT) + count(&fb, y0, y1, SUB), 0, "no contact block");
        draw(&mut fb, &info(Some(Owner { name: b"Alex", phone: b"", email: b"a@example.ca", email_more: b"" }), &ok));
        assert_eq!(count(&fb, CARD.3, CARD.3 + 1, LINE), COL as usize, "the rule over the contact block");
        let y = if crate::fonts::BODY_ADV * 24 > W - 24 { 172 } else { CARD.4 + 18 };
        assert!(count(&fb, y - 5, y + 15, TEXT) > 50, "the email on the first contact line");
        let mut up = [0u8; 16];
        let n = upper(b"va7fer-9", &mut up);
        assert_eq!(&up[..n], b"VA7FER-9");
    }

    /// The checks as the firmware names them (`tasks/ui.rs`), the one at `at` in `state`.
    fn checks(at: usize, state: State) -> [Check; 6] {
        let mut c = ["MCU", "SPI flash", "BK4829 VHF", "BK4829 UHF", "SI4732", "Calibration"].map(|label| Check { label, value: "", state: State::Ok });
        c[at].state = state;
        c
    }

    /// BOOT-9, BOOT-10, BOOT-18, DISP-31, SETUP-11: the boot screen as a start-up goes, in every theme, with the logo and with
    /// the longest owner card (10 and 20 characters, the settings' own limits): nothing cut or drawn over at any step (the drawing checks of [`crate::overlap`]), and
    /// after each step (the animation's end, a check named and done, the patch's install, a failed check, back to
    /// stock) the panel is the screen as drawn from blank.
    #[cfg(feature = "clipcheck")] // (the workspace's tests have it on)
    #[test]
    fn every_step_draws_clean() {
        let long = Owner { name: b"Peggy Quigley-Jones,", phone: b"+1 (867) 555-0199 xy", email: b"peggy.quigley-jones@", email_more: b"gjoahaven.example" };
        let short = Owner { name: b"Peggy", phone: b"", email: b"", email_more: b"" };
        let names = checks(0, State::Ok).map(|c| {
            let mut note = Buf::<31>::new();
            check_note(&mut note, c.label);
            note
        });
        let mut found = std::vec::Vec::new();
        for theme in [crate::theme::DARK, crate::theme::DAYLIGHT, crate::theme::NIGHT_RED, crate::theme::CYBERPUNK, crate::theme::COLOR] {
            crate::theme::set(theme);
            for (call, line, owner) in [
                (None, None, None),
                (Some(b"va7fer".as_slice()), Some(b"VA7FER".as_slice()), None),
                (Some(b"VE3WWW"), Some(b"Good day, Peggy Quigley (jq)"), None),
                (Some(b"ve3www-15p"), None, Some(long)),
                (Some(b"VE3WWW"), None, Some(short)),
                (None, None, Some(short)),
            ] {
                let ok = checks(0, State::Ok);
                let base = BootInfo { version: "0.9.18-dev", callsign: call, line, owner, checks: &ok, note: None };
                let mut fb = FrameBuffer::new();
                let mut step = |what: &str, b: &BootInfo, fb: &FrameBuffer| {
                    crate::clipcheck::start();
                    crate::clipcheck::context(what);
                    crate::overlap::frame(|p| draw(&mut crate::canvas::direct(p), b));
                    let _ = crate::overlap::left(&fb.px, None);
                    found.extend(crate::clipcheck::take().iter().map(|c| std::format!("theme {theme}: {c}")));
                    crate::clipcheck::stop();
                };
                draw_at(&mut fb, &base, 0);
                for t in (0..=ANIM_MS + 33).step_by(33) {
                    frame(&mut fb, &base, t);
                }
                if owner.is_some() {
                    draw(&mut fb, &base);
                }
                step("started", &base, &fb);
                for (i, n) in names.iter().enumerate() {
                    let c = checks(i, State::Pending);
                    let b = BootInfo { checks: &c, note: Some(n.as_bytes()), ..base };
                    update(&mut fb, &b);
                    step("a check running", &b, &fb);
                }
                let b = BootInfo { note: Some(b"Installing SSB patch"), ..base };
                update(&mut fb, &b);
                step("the patch", &b, &fb);
                update(&mut fb, &base);
                step("done", &base, &fb);
                for i in 0..6 {
                    let mut c = checks(i, State::Fail);
                    c[4].value = "not tested";
                    let b = BootInfo { checks: &c, ..base };
                    // (a failure turns the card into the logo screen: drawn whole)
                    if owner.is_some() && i == 0 {
                        draw(&mut fb, &b);
                    } else {
                        update(&mut fb, &b);
                    }
                    step(c[i].label, &b, &fb);
                }
                for note in [RESTORING, b"Done: restarting"] {
                    let b = BootInfo { callsign: None, line: Some(b"Back to stock"), owner: None, checks: &[], note: Some(note), ..base };
                    draw(&mut fb, &b);
                    step("back to stock", &b, &fb);
                }
            }
        }
        crate::theme::set(crate::theme::DARK);
        found.sort();
        found.dedup();
        assert!(found.is_empty(), "{} faults:\n{}", found.len(), found.join("\n"));
    }

    fn shot(fb: &FrameBuffer, y0: i32, y1: i32) -> std::vec::Vec<u16> {
        fb.px[(y0 * W) as usize..(y1 * W) as usize].to_vec()
    }

    #[cfg(not(feature = "flavour-hiram"))]
    fn nib(raw: &[u8], i: usize) -> u8 {
        if i.is_multiple_of(2) { raw[i / 2] >> 4 } else { raw[i / 2] & 15 }
    }

    /// The pixels of winding `k` off the ring (by the logo's masks) that differ from the ground.
    #[cfg(not(feature = "flavour-hiram"))]
    fn lit(fb: &FrameBuffer, k: usize) -> usize {
        let mut n = 0;
        for row in 0..112 {
            for col in 0..112 {
                let i = (row * 112 + col) as usize;
                let ours = nib(&LOGO112_WIND_RAW, i) >= 8 && nib(&LOGO112_RING_RAW, i) == 0;
                if ours && bootanim::winding(2 * col + 1 - 112, 2 * row + 1 - 112) == k && fb.at(LOGO_X + col, LOGO_Y + row) != BG {
                    n += 1;
                }
            }
        }
        n
    }

    /// BOOT-18.1: from [`ANIM_MS`] on, the animated screen is the still one, pixel for pixel, in every theme: the
    /// boot screen after the animation is unchanged. A frame writes only the logo's square and the wordmark's
    /// line, never the version under them.
    #[test]
    fn the_animation_ends_on_the_still_screen() {
        for theme in [crate::theme::DARK, crate::theme::DAYLIGHT, crate::theme::NIGHT_RED, crate::theme::CYBERPUNK, crate::theme::COLOR] {
            crate::theme::set(theme);
            let b = info(None, &[]);
            let (mut still, mut anim) = (FrameBuffer::new(), FrameBuffer::new());
            draw(&mut still, &b);
            draw_at(&mut anim, &b, ANIM_MS);
            assert!(still.px == anim.px, "theme {theme}: draw_at(ANIM_MS) is the still screen");
            let mut f = FrameBuffer::new();
            draw_at(&mut f, &b, 0);
            for t in (0..=ANIM_MS + 40).step_by(33) {
                frame(&mut f, &b, t);
            }
            frame(&mut f, &b, ANIM_MS);
            assert!(still.px == f.px, "theme {theme}: frames end on the still screen");
            let before = f.writes.clone();
            frame(&mut f, &b, 700);
            for y in 0..H {
                for x in 0..W {
                    let i = (y * W + x) as usize;
                    let ours = (LOGO_X..LOGO_X + 112).contains(&x) && (LOGO_Y..LOGO_Y + 112).contains(&y) || (NAME_Y.0..NAME_Y.1).contains(&y);
                    assert!(ours || f.writes[i] == before[i], "theme {theme}: ({x}, {y}) written by a frame");
                }
            }
        }
        crate::theme::set(crate::theme::DARK);
    }

    /// BOOT-18.1: the version (and the line and status under it) are on the screen from the first frame and never
    /// animated; the logo and the wordmark aren't there yet.
    #[test]
    fn the_version_is_there_from_the_first_frame() {
        let b = info(None, &[]);
        let (mut still, mut first) = (FrameBuffer::new(), FrameBuffer::new());
        draw(&mut still, &b);
        draw_at(&mut first, &b, 0);
        assert!(shot(&still, NAME_Y.1, H) == shot(&first, NAME_Y.1, H), "below the wordmark: as the still screen");
        assert!(shot(&first, 0, NAME_Y.1).iter().all(|&c| c == BG), "no logo or wordmark yet");
    }

    /// BOOT-18.1: the windings fill in turn, 25 ms apart from 100 ms, dim; the wordmark only from the flash.
    #[cfg(not(feature = "flavour-hiram"))]
    #[test]
    fn the_windings_fill_in_turn() {
        let b = info(None, &[]);
        let mut fb = FrameBuffer::new();
        for k in 0..WINDINGS {
            let t = FILL_AT + k as u32 * FILL_MS + 10;
            draw_at(&mut fb, &b, t);
            assert!(lit(&fb, k) > 50, "winding {k} filling at {t} ms");
            if k + 1 < WINDINGS {
                assert_eq!(lit(&fb, k + 1), 0, "winding {} not yet at {t} ms", k + 1);
            }
            assert!(shot(&fb, NAME_Y.0, NAME_Y.1).iter().all(|&c| c == BG), "no wordmark before the flash");
        }
        // Dim: at the end of the charge every winding is lit, but well under its full colour.
        draw_at(&mut fb, &b, FLASH_AT - 1);
        assert!((0..WINDINGS).all(|k| lit(&fb, k) > 50));
        let mut sfb = FrameBuffer::new();
        draw(&mut sfb, &b);
        // The blue channel over the ground's, summed over the logo's square.
        let blue = |f: &FrameBuffer| -> u32 { (LOGO_Y..LOGO_Y + 112).flat_map(|y| (LOGO_X..LOGO_X + 112).map(move |x| (x, y))).map(|(x, y)| ((f.at(x, y) & 31) - (BG & 31)) as u32).sum() };
        assert!(blue(&fb) * 2 < blue(&sfb), "dim before the flash: {} against {}", blue(&fb), blue(&sfb));
    }

    /// BOOT-18.1: at the flash the logo and the wordmark light together, brighter than the still screen, with a
    /// glow past the ring (where the still screen has the ground); it settles back by [`ANIM_MS`].
    #[cfg(not(feature = "flavour-hiram"))]
    #[test]
    fn the_flash_lights_logo_and_name_together() {
        let b = info(None, &[]);
        let (mut sfb, mut fb) = (FrameBuffer::new(), FrameBuffer::new());
        draw(&mut sfb, &b);
        draw_at(&mut fb, &b, FLASH_AT + 60);
        let red = |f: &FrameBuffer, y0: i32, y1: i32| -> u32 { (y0..y1).flat_map(|y| (0..W).map(move |x| (x, y))).map(|(x, y)| (f.at(x, y) >> 11) as u32).sum() };
        assert!(red(&fb, LOGO_Y, LOGO_Y + 112) > red(&sfb, LOGO_Y, LOGO_Y + 112) + 1000, "the logo brighter than still");
        assert!(red(&fb, NAME_Y.0, NAME_Y.1) * 2 > red(&sfb, NAME_Y.0, NAME_Y.1), "the wordmark there");
        assert_ne!(fb.at(W / 2, LOGO_Y + 56 - 47), BG, "a glow above the ring");
        assert_eq!(sfb.at(W / 2, LOGO_Y + 56 - 47), BG);
        assert_ne!(fb.at(W / 2, NAME_Y.1 - 8), BG, "a glow under the wordmark");
        assert_eq!(fb.at(W / 2, NAME_Y.1 - 1), BG, "faded out by the version's line");
        draw_at(&mut fb, &b, FLASH_AT + 400);
        let mid = red(&fb, LOGO_Y, LOGO_Y + 112);
        draw_at(&mut fb, &b, FLASH_AT + 60);
        assert!(mid < red(&fb, LOGO_Y, LOGO_Y + 112), "settling");
    }

    /// BOOT-18.4: the owner card isn't animated: a frame draws nothing on it.
    #[test]
    fn the_owner_card_stays_still() {
        let b = info(Some(Owner { name: b"Alex", phone: b"", email: b"", email_more: b"" }), &[]);
        let mut fb = FrameBuffer::new();
        draw(&mut fb, &b);
        let before = fb.writes.clone();
        frame(&mut fb, &b, 700);
        assert!(fb.writes == before);
    }

    /// BOOT-9: an update repaints only the status line (the logo stays as drawn: redrawing it flashed on the radio).
    #[test]
    fn an_update_leaves_the_logo_alone() {
        let mut fb = FrameBuffer::new();
        let pending = [Check { label: "GPS", value: "", state: State::Pending }];
        let b = BootInfo { note: Some(b"Checking GPS"), ..info(None, &pending) };
        draw(&mut fb, &b);
        let before = fb.writes.clone();
        update(&mut fb, &BootInfo { note: None, ..b });
        for y in 0..STATUS.0 - 6 {
            for x in 0..W {
                let i = (y * W + x) as usize;
                assert_eq!(fb.writes[i], before[i], "({x}, {y}) written again");
            }
        }
        assert_eq!(count(&fb, STATUS.0, STATUS.1, SUB), 0, "the note cleared");
    }

    #[cfg(feature = "flavour-hiram")]
    #[test]
    #[ignore]
    fn dump_hiram_boot_preview() {
        let dir = std::env::var("BOOT_PREVIEW_DIR").unwrap_or_else(|_| "/tmp".into());
        let b = BootInfo { version: "v0.9.19 · 75115a0", callsign: Some(b"NQ6N"), line: Some(b"NQ6N"), owner: None, checks: &[], note: None };
        for (name, theme) in [("dark", crate::theme::DARK), ("night", crate::theme::NIGHT_RED), ("day", crate::theme::DAYLIGHT)] {
            crate::theme::set(theme);
            let mut fb = FrameBuffer::new();
            draw(&mut fb, &b);
            fb.write_ppm(std::path::Path::new(&std::format!("{dir}/hiram_boot_{name}.ppm"))).unwrap();
        }
        crate::theme::set(crate::theme::DARK);
    }
}
