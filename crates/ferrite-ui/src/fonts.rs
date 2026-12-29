//! The text fonts by role, and the bars' metrics that follow from them: the one place a build picks its text size.
//!
//! Screens draw text in a role ([`BODY`], [`BODY_B`], [`MENU`], [`TITLE`]), not a named size, and lay out the bars
//! from the metrics here. The RT-950 Pro maps the roles to the 12, 12 bold, 14 and 15 bold px fonts; the RM-08 (a
//! mobile, read at arm's length: its text is never under 16 px) to 16, 16 bold, 18 bold and 20 bold px. Both sets
//! are in `assets.rs`; the linker keeps only the one a radio's build names. The roles are plain re-exports and the
//! metrics constants, so the RT-950's image is the same bytes as before the roles. The digit and name fonts are the
//! same on both.
//!
//! Code that must lay out differently for the bigger text reads [`LARGE`] (a constant: the other branch is
//! dropped), the way the short screen reads `widgets::SHORT`. A Large path is its own function or a constant table:
//! inline branches in shared code changed the RT-950's code generation.

#[cfg(any(
    all(feature = "ui-rm08", feature = "ui-rt950xl"),
    all(feature = "ui-rt950", any(feature = "ui-rm08", feature = "ui-rt950xl"))
))]
compile_error!("one UI per image: ui-rt950, ui-rm08 or ui-rt950xl");
#[cfg(all(feature = "radio-rm08", not(feature = "ui-rm08")))]
compile_error!("the RM-08's landscape screen takes ui-rm08");

// One `pick` per UI (ui/UI-LAYERS.md): its name, its text roles and the bars' metrics that follow from them.
// A new UI is a new block here, its feature in Cargo.toml and its line in ferrite-app's build.rs (FALLBACK).

/// `ui-rt950`, the default: the RT-950 Pro's 12 px UI.
#[cfg(not(any(feature = "ui-rm08", feature = "ui-rt950xl")))]
mod pick {
    pub const UI: &str = "rt950";
    pub const FLAVOUR: &str = if cfg!(feature = "flavour-hiram") { "hiram" } else { "" };
    pub use crate::assets::{UI_12 as BODY, UI_12B as BODY_B, UI_14 as MENU, UI_15B as TITLE};
    pub const LARGE: bool = false;
    pub const TAG_EXTRA: i32 = 0;
    pub const SBAR_H: i32 = 20;
    pub const SBAR_BASE: i32 = 14;
    pub const HINT_H: i32 = 20;
    pub const HINT_BASE: i32 = 15;
    pub const BODY_LINE: i32 = 17;
    pub const BODY_ASC: i32 = 13;
    pub const BODY_ADV: i32 = 7;
    pub const BODY_STEP: i32 = 15;
    pub const MENU_ASC: i32 = 15;
    pub const BODY_MID: i32 = 5;
    pub const INK_UP: i32 = 13;
    pub const INK_DOWN: i32 = 4;
    pub const MENU_MID: i32 = 6;
    pub const POPUP_X: i32 = 24;
    pub const CLOCK_HALF: i32 = 22;
    pub const SBAR_GAP: i32 = 5;
    pub const SBAR_SQUEEZE: bool = false;
    pub const TOAST_TALL: bool = false;
    pub const KV_WORDS: bool = false;
    pub const NUM_X: i32 = 0;
    pub const ROW_GAP: i32 = 8;
}

/// `ui-rm08`: the RM-08's landscape UI, never under 16 px.
#[cfg(feature = "ui-rm08")]
mod pick {
    pub const UI: &str = "rm08";
    pub const FLAVOUR: &str = "";
    pub use crate::assets::{UI_16 as BODY, UI_16B as BODY_B, UI_18B as MENU, UI_20B as TITLE};
    pub const LARGE: bool = true;
    pub const TAG_EXTRA: i32 = 16;
    // The panel's outer 5 px are behind the bezel (the user, Dec 8, 2026): the bars are taller so their text's ink
    // stays clear of it, capitals from row 6 of the status bar and descenders to 6 rows above the bottom.
    pub const SBAR_H: i32 = 23;
    pub const SBAR_BASE: i32 = 17;
    pub const HINT_H: i32 = 24;
    pub const HINT_BASE: i32 = 14;
    pub const BODY_LINE: i32 = 22;
    pub const BODY_ASC: i32 = 17;
    pub const BODY_ADV: i32 = 10;
    pub const BODY_STEP: i32 = 19;
    pub const MENU_ASC: i32 = 19;
    pub const BODY_MID: i32 = 6;
    pub const INK_UP: i32 = 14;
    pub const INK_DOWN: i32 = 4;
    pub const MENU_MID: i32 = 7;
    pub const POPUP_X: i32 = 24;
    pub const CLOCK_HALF: i32 = 32;
    pub const SBAR_GAP: i32 = 5;
    pub const SBAR_SQUEEZE: bool = false;
    pub const TOAST_TALL: bool = false;
    pub const KV_WORDS: bool = false;
    pub const NUM_X: i32 = 0;
    pub const ROW_GAP: i32 = 8;
}

/// `ui-rt950xl`, Ferrite XL: the RT-950 Pro's portrait screen in the RM-08's 16 px roles, for old eyes. (The bars
/// keep the RM-08's heights for now.)
#[cfg(feature = "ui-rt950xl")]
mod pick {
    pub const UI: &str = "rt950xl";
    pub const FLAVOUR: &str = "xl";
    pub use crate::assets::{UI_16 as BODY, UI_16B as BODY_B, UI_18B as MENU, UI_20B as TITLE};
    pub const LARGE: bool = true;
    pub const TAG_EXTRA: i32 = 16;
    // The panel's outer 5 px are behind the bezel (the user, Dec 8, 2026): the bars are taller so their text's ink
    // stays clear of it, capitals from row 6 of the status bar and descenders to 6 rows above the bottom.
    pub const SBAR_H: i32 = 23;
    pub const SBAR_BASE: i32 = 17;
    pub const HINT_H: i32 = 24;
    pub const HINT_BASE: i32 = 17; // (its capitals halfway between the bar's rule and the screen's end)
    pub const BODY_LINE: i32 = 22;
    pub const BODY_ASC: i32 = 17;
    pub const BODY_ADV: i32 = 10;
    pub const BODY_STEP: i32 = 19;
    pub const MENU_ASC: i32 = 19;
    pub const BODY_MID: i32 = 6;
    pub const INK_UP: i32 = 14;
    pub const INK_DOWN: i32 = 4;
    pub const MENU_MID: i32 = 7;
    // the popup nearly as wide as the screen: its 16 px text needs 210 px for the keypad lock's choices
    pub const POPUP_X: i32 = 6;
    // the status bar's left half: "SCN", "TW", the envelope and its count fit beside the clock in 16 px, the marks
    // 4 px apart
    pub const CLOCK_HALF: i32 = 30;
    pub const SBAR_GAP: i32 = 4;
    pub const SBAR_SQUEEZE: bool = true;
    pub const TOAST_TALL: bool = true;
    // a two-line kv value breaks between words; one that can't goes whole on the line under its label
    pub const KV_WORDS: bool = true;
    // a menu row's number from 4 px in: its bold 18 px digit inside the 8 px margin
    pub const NUM_X: i32 = 4;
    // a row's name and its value 4 px apart at the least ("Longitude" beside "075°42.000' W")
    pub const ROW_GAP: i32 = 4;
}

/// The text fonts by role. BODY: labels, lists, values, the bars. BODY_B: emphasis (keys in hints, the clock, tags).
/// MENU: the menus' rows (MENU 0). TITLE: headings (setup pages, alerts, popups).
pub use pick::{BODY, BODY_B, MENU, TITLE};
/// A letter or number inside an icon (an APRS symbol's overlay, the battery's percentage, SBAR-9.2): sized by the
/// icon, so 12 px bold on every radio.
#[cfg(not(all(target_os = "none", feature = "ui-rm08")))]
pub use crate::assets::UI_12B as ICON_LABEL;
#[cfg(all(target_os = "none", feature = "ui-rm08"))]
pub use overlay::ICON_LABEL;

/// UI_12B's 0-9, ? and A-Z, the only ones the RM-08's image draws: an APRS overlay is a digit or a capital
/// (`Sym::overlay`, APRS 1.2), and the status bar shows volts, not a percentage. The whole font elsewhere, the RM-08's
/// simulator too (built there only to check it).
#[cfg(any(test, all(target_os = "none", feature = "ui-rm08")))]
mod overlay {
    use crate::assets::UI_12B;
    use crate::font4::{Font4, Glyph4};
    /// Its runs ([`Font4::codes`]).
    const CODES: [u16; 6] = [0x30, 10, 0x3F, 1, 0x41, 26];
    const N: usize = 37;
    /// Its `i`th glyph in UI_12B, whose first run starts at a space.
    const fn at(i: usize) -> &'static Glyph4 {
        assert!(UI_12B.codes[0] == 0x20 && UI_12B.codes[1] >= 0x5F && !UI_12B.rle);
        let c = if i < 10 { 0x30 + i } else if i == 10 { 0x3F } else { 0x41 + i - 11 };
        &UI_12B.glyphs[c - 0x20]
    }
    const fn bytes(g: &Glyph4) -> usize {
        g.pixels().div_ceil(2)
    }
    const LEN: usize = {
        let (mut i, mut n) = (0, 0);
        while i < N {
            n += bytes(at(i));
            i += 1;
        }
        n
    };
    const BUILT: ([Glyph4; N], [u8; LEN]) = {
        let mut g = [const { Glyph4::new(0, 0, 0, 0, 0, 0) }; N];
        let mut b = [0u8; LEN];
        let (mut i, mut n) = (0, 0);
        while i < N {
            let s = at(i);
            let (mut k, len) = (0, bytes(s));
            while k < len {
                b[n + k] = UI_12B.bits[s.off as usize + k];
                k += 1;
            }
            g[i] = s.moved(n as u16);
            n += len;
            i += 1;
        }
        (g, b)
    };
    #[cfg_attr(target_os = "none", link_section = ".slow_rodata")]
    static GLYPHS: [Glyph4; N] = BUILT.0;
    #[cfg_attr(target_os = "none", link_section = ".slow_rodata")]
    static BITS: [u8; LEN] = BUILT.1;
    #[cfg_attr(target_os = "none", link_section = ".slow_rodata")]
    static CODE: [u16; 6] = CODES;
    pub static ICON_LABEL: Font4 = Font4 { line_h: UI_12B.line_h, ascent: UI_12B.ascent, rle: false, codes: &CODE, glyphs: &GLYPHS, bits: &BITS, spi: None };

    /// APRS-3.3: every overlay character (and '?') is drawn as the whole font draws it.
    #[cfg(test)]
    #[test]
    fn overlay_font_draws_as_the_whole_one() {
        for c in (b'0'..=b'9').chain(*b"?").chain(b'A'..=b'Z') {
            let (a, b) = (ICON_LABEL.glyph(c as u32).unwrap(), UI_12B.glyph(c as u32).unwrap());
            assert_eq!((a.w(), a.h(), a.x(), a.y(), a.adv()), (b.w(), b.h(), b.x(), b.y(), b.adv()), "{}", c as char);
            assert_eq!(ICON_LABEL.bits[a.off as usize..][..bytes(a)], UI_12B.bits[b.off as usize..][..bytes(b)], "{}", c as char);
        }
        assert_eq!((ICON_LABEL.glyphs.len(), ICON_LABEL.line_h, ICON_LABEL.ascent), (N, UI_12B.line_h, UI_12B.ascent));
        assert!(!ICON_LABEL.has('a') && !ICON_LABEL.has('%'));
    }
}

/// The UI this image is built with: "rt950", "rm08" or "rt950xl" (its goldens' directory, `just test <ui>`).
pub const UI: &str = pick::UI;
/// The build's flavour (LINK-35.3): "" for a radio's standard UI, else a short lower-case slug (`xl`, Ferrite XL).
/// `HELLO` names it after the model byte and the update file's entry carries it (`ui`), so Console updates a radio
/// with the flavour it runs and can switch it to another. More flavours will follow XL; each is a UI here.
pub const FLAVOUR: &str = pick::FLAVOUR;
/// How much more room a header's state tag takes than in the 12 px UI (`screens::home::head_right_w`).
pub const TAG_EXTRA: i32 = pick::TAG_EXTRA;
/// The bigger text (the RM-08's): screens lay out for 16 px body text, with fewer details where it doesn't fit.
pub const LARGE: bool = pick::LARGE;
/// The status bar's height, its rule in the last row (rows 0-19 on both radios).
pub const SBAR_H: i32 = pick::SBAR_H;
/// The status bar's text baseline.
pub const SBAR_BASE: i32 = pick::SBAR_BASE;
/// The hint bar's height: the bottom rows of the screen, the rule in its first.
pub const HINT_H: i32 = pick::HINT_H;
/// The hint bar's (and a toast's) text baseline below its top.
pub const HINT_BASE: i32 = pick::HINT_BASE;
/// [`BODY`]'s line height and ascent (its `line_h` and `ascent`, as constants for layout).
pub const BODY_LINE: i32 = pick::BODY_LINE;
pub const BODY_ASC: i32 = pick::BODY_ASC;
/// [`BODY`]'s advance (it is monospaced): a column of n characters is n * BODY_ADV wide.
pub const BODY_ADV: i32 = pick::BODY_ADV;
/// The baseline step from one wrapped [`BODY`] line to the next.
pub const BODY_STEP: i32 = pick::BODY_STEP;
/// [`MENU`]'s ascent.
pub const MENU_ASC: i32 = pick::MENU_ASC;
/// From a row's middle to the baseline that centres [`BODY`]'s capitals (half the cap height), and [`MENU`]'s.
pub const BODY_MID: i32 = pick::BODY_MID;
pub const MENU_MID: i32 = pick::MENU_MID;
/// The rows a line of [`BODY`] text paints, above and below its baseline, where its line box is too tall for a
/// 20-row bar (the RM-08's): its capitals and descenders.
pub const INK_UP: i32 = pick::INK_UP;
pub const INK_DOWN: i32 = pick::INK_DOWN;
/// A shortcut popup's left edge (`widgets::POPUP_BOX`), the box centred: Ferrite XL's portrait screen needs it wider.
pub const POPUP_X: i32 = pick::POPUP_X;
/// The status bar: half the clock's field (centred) and the gap between the left half's marks.
pub const CLOCK_HALF: i32 = pick::CLOCK_HALF;
pub const SBAR_GAP: i32 = pick::SBAR_GAP;
/// The status bar's right half drops its Bluetooth and GPS marks where they don't fit beside its words (Ferrite XL).
pub const SBAR_SQUEEZE: bool = pick::SBAR_SQUEEZE;
/// A toast too long for the hint bar's one line takes a second above it (Ferrite XL: `widgets::toast_tall`).
pub const TOAST_TALL: bool = pick::TOAST_TALL;
/// A two-line key/value row (`widgets::kv`) breaks its value between words only; a value that can't be broken so goes
/// on the line under its label, from x = 24 (Ferrite XL).
pub const KV_WORDS: bool = pick::KV_WORDS;
/// Where a 16 px list row's number column starts (`widgets::list_row`; it ends at 25).
pub const NUM_X: i32 = pick::NUM_X;
/// The least gap between a 16 px list row's name and its value (`widgets::list_row`).
pub const ROW_GAP: i32 = pick::ROW_GAP;

// The text's descenders stay inside each bar.
const _: () = assert!(SBAR_BASE + 3 < SBAR_H && HINT_BASE + 3 < HINT_H + 1);

#[cfg(test)]
mod tests {
    use super::*;

    /// The constants are the fonts' own metrics.
    #[test]
    fn metrics_match_the_fonts() {
        assert_eq!((BODY.line_h as i32, BODY.ascent as i32), (BODY_LINE, BODY_ASC));
        assert_eq!(MENU.ascent as i32, MENU_ASC);
        assert_eq!(crate::gfx::text4_width(b"M", &BODY), BODY_ADV);
        assert_eq!(crate::gfx::text4_width(b"0123456789", &BODY), 10 * BODY_ADV);
    }
}
