//! Host only (the `contrast` feature): the colours every text and icon is drawn in, after the theme mapped them
//! (DISP-8, DISP-9, DISP-18). The drawing primitives ([`crate::gfx::Gfx::text4`], `mask4`, `sym_icon`) note each
//! draw here with the colours they were given and the colours actually shown; the screens' tests draw every screen
//! in every theme and fail on text that doesn't stand out from its ground ([`low`]).
//!
//! Why at the primitives: a theme maps only the token colours where they enter them ([`crate::theme::map`]), so a
//! raw `rgb565(..)` passes through unchanged. A raw dark fill under TEXT read fine in dark and was near-black on
//! dark green in daylight (ferrite#761: the satellite list's row of a pass that is up, seven weeks unseen). Only
//! the colours as drawn, in each theme, catch that.
//!
//! The radio's image never has this module: the hooks in the drawing code are `cfg`'d out with the feature.

use core::cell::{Cell, RefCell};
use core::fmt;
use std::collections::BTreeSet;
use std::string::String;
use std::vec::Vec;

use crate::gfx::{DIM, LINE};

/// What was drawn: a text or an icon (a mask, an APRS symbol).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Text,
    Icon,
}

/// One text or icon as drawn: where, its colours as the screen gave them (`given`: fg, bg) and as shown (`shown`,
/// after the theme), the theme (and the Colour theme's colour) and what the test said it was drawing.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Draw {
    pub kind: Kind,
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub given: (u16, u16),
    pub shown: (u16, u16),
    pub theme: u8,
    pub color: u8,
    pub context: String,
}

impl Draw {
    /// The contrast ratio of the colours shown ([`ratio`]).
    pub fn ratio(&self) -> f32 {
        ratio(self.shown.0, self.shown.1)
    }

    /// The least [`Draw::ratio`] this draw may have ([`floor`]).
    pub fn floor(&self) -> f32 {
        floor(self.kind, self.given.0)
    }
}

impl fmt::Display for Draw {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let what = match self.kind {
            Kind::Text => "text",
            Kind::Icon => "icon",
        };
        write!(
            f,
            "{} {what} {:?} at ({}, {}): {:.2}:1 < {:.1}; given {} on {}, shown #{} on #{}",
            theme_name(self.theme, self.color),
            self.text,
            self.x,
            self.y,
            self.ratio(),
            self.floor(),
            name(self.given.0),
            name(self.given.1),
            hex(self.shown.0),
            hex(self.shown.1),
        )?;
        if !self.context.is_empty() {
            write!(f, " ({})", self.context)?;
        }
        Ok(())
    }
}

/// Text's least contrast with its ground: DISP-8's 4.5:1 (WCAG 2's AA for body text), which the token tables
/// already meet pair by pair (`theme::tests::text_contrast`); here it is held for every text as actually drawn,
/// whatever colours the screen picked.
pub const TEXT_FLOOR: f32 = 4.5;
/// Greyed text (DIM: a setting that doesn't apply, a pass too low to work) is an inactive control, outside DISP-8
/// (as WCAG 2 leaves inactive controls out), but it must still be legible to be read as "greyed": 2:1 is where
/// grey on a ground stops reading as text at all. DIM on its own grounds is 3.2:1 in dark, 3.6:1 in daylight.
pub const DIM_FLOOR: f32 = 2.0;
/// An icon, a mask (a symbol, a status glyph) is a graphic, not text: WCAG 2's 3:1 for graphical objects
/// (1.4.11), as for text drawn in LINE (a hairline's colour, used for ornaments, never for words to read).
pub const ICON_FLOOR: f32 = 3.0;

/// The least contrast ratio a draw of `kind` given in `fg` may be shown with.
pub fn floor(kind: Kind, fg: u16) -> f32 {
    match (kind, fg) {
        (_, DIM) => DIM_FLOOR,
        (Kind::Icon, _) | (_, LINE) => ICON_FLOOR,
        (Kind::Text, _) => TEXT_FLOOR,
    }
}

/// An RGB565 channel in 0..1, as the panel shows it (gamma-encoded, as sRGB), to linear light.
fn lin(v: u16, bits: u32) -> f32 {
    let c = v as f32 / ((1u32 << bits) - 1) as f32;
    if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// WCAG 2's relative luminance of an RGB565 colour, 0 (black) to 1 (white).
pub fn luminance(c: u16) -> f32 {
    0.2126 * lin(c >> 11, 5) + 0.7152 * lin((c >> 5) & 0x3F, 6) + 0.0722 * lin(c & 0x1F, 5)
}

/// WCAG 2's contrast ratio of two RGB565 colours, 1 (the same) to 21 (black and white). Chosen over a perceptual
/// lightness difference (OKLab's ΔL) because DISP-8 is written in it, and because it is what the token tables'
/// own test measures, so a screen and the palette are held to one scale.
pub fn ratio(a: u16, b: u16) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The draws under their floor, each once.
pub fn low(draws: &[Draw]) -> Vec<&Draw> {
    draws.iter().filter(|d| d.ratio() + 1e-4 < d.floor()).collect()
}

/// A theme's name, with the Colour theme's colour.
pub fn theme_name(t: u8, color: u8) -> String {
    const COLOURS: [&str; 10] = ["Phosphor", "Amber", "Aurora", "Ice", "Plasma", "Neon", "Xenon", "Sodium", "Radium", "Ultraviolet"];
    match t {
        crate::theme::DARK => "dark".into(),
        crate::theme::DAYLIGHT => "daylight".into(),
        crate::theme::NIGHT_RED => "night red".into(),
        crate::theme::CYBERPUNK => "cyberpunk".into(),
        crate::theme::COLOR => std::format!("Colour {}", COLOURS.get(color as usize).unwrap_or(&"?")),
        t => std::format!("theme {t}"),
    }
}

fn hex(c: u16) -> String {
    let (r, g, b) = ((c >> 11) as u32 * 255 / 31, ((c >> 5) & 63) as u32 * 255 / 63, (c & 31) as u32 * 255 / 31);
    std::format!("{r:02X}{g:02X}{b:02X}")
}

/// A colour given to the drawing by its token's name, else as a raw colour (`raw #RRGGBB`: one no theme maps).
pub fn name(c: u16) -> String {
    use crate::gfx::*;
    use crate::theme::{ALERT_BG, ALERT_TONE, PASS_FILL};
    let n = match c {
        BG => "BG",
        SURFACE => "SURFACE",
        LINE => "LINE",
        TEXT => "TEXT",
        SUB => "SUB",
        DIM => "DIM",
        BLUE => "BLUE",
        BLUE_FG => "BLUE_FG",
        GREEN => "GREEN",
        AMBER => "AMBER",
        RED => "RED",
        VIOLET => "VIOLET",
        FOCUS => "FOCUS",
        TOAST => "TOAST",
        WHITE => "WHITE",
        BLACK => "BLACK",
        FREQ => "FREQ",
        KEYS => "KEYS",
        RULE => "RULE",
        BATT => "BATT",
        ALERT_BG => "ALERT_BG",
        ALERT_TONE => "ALERT_TONE",
        PASS_FILL => "PASS_FILL",
        c => return std::format!("raw #{}", hex(c)),
    };
    n.into()
}

std::thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static CONTEXT: RefCell<String> = const { RefCell::new(String::new()) };
    static DRAWS: RefCell<BTreeSet<Draw>> = const { RefCell::new(BTreeSet::new()) };
}

/// Start noting draws on this thread (each test thread has its own), from none.
pub fn start() {
    ON.with(|o| o.set(true));
    DRAWS.with(|d| d.borrow_mut().clear());
}

/// Stop noting draws on this thread.
pub fn stop() {
    ON.with(|o| o.set(false));
}

/// Whether draws are being noted.
pub fn on() -> bool {
    ON.with(|o| o.get())
}

/// What is being drawn, named in each draw noted from now on (a screen's name).
pub fn context(s: &str) {
    CONTEXT.with(|c| {
        let mut c = c.borrow_mut();
        c.clear();
        c.push_str(s);
    });
}

/// The draws noted since [`start`] or the last take, each once.
pub fn take() -> Vec<Draw> {
    DRAWS.with(|d| core::mem::take(&mut *d.borrow_mut())).into_iter().collect()
}

/// A text or icon drawn at (x, y): given `given` (fg, bg), shown in `shown`.
pub fn note(kind: Kind, s: &[u8], x: i32, y: i32, given: (u16, u16), shown: (u16, u16)) {
    if !on() {
        return;
    }
    let d = Draw {
        kind,
        text: String::from_utf8_lossy(s).into_owned(),
        x,
        y,
        given,
        shown,
        theme: crate::theme::get(),
        color: crate::theme::color(),
        context: CONTEXT.with(|c| c.borrow().clone()),
    };
    DRAWS.with(|v| {
        v.borrow_mut().insert(d);
    });
}

/// The draws as lines, for a test's failure message.
pub fn report(draws: &[&Draw]) -> String {
    let mut s = String::new();
    for d in draws {
        s.push_str(&std::format!("  {d}\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::FrameBuffer;
    use crate::fonts::BODY;
    use crate::gfx::*;
    use crate::theme;

    #[test]
    fn ratio_matches_wcag() {
        assert!((ratio(WHITE, BLACK) - 21.0).abs() < 0.01);
        assert!((ratio(TEXT, TEXT) - 1.0).abs() < 1e-6);
        assert_eq!(ratio(BG, TEXT), ratio(TEXT, BG));
    }

    /// A text is noted with the colours the theme shows; a raw dark fill under TEXT passes daylight unmapped and
    /// is caught (ferrite#761's row).
    #[test]
    fn notes_themed_colours() {
        let mut fb = FrameBuffer::new();
        start();
        theme::set(theme::DAYLIGHT);
        fb.text4(10, 40, b"AO-91", &BODY, TEXT, BG);
        fb.text4(10, 80, b"SO-50", &BODY, TEXT, rgb565(0x12, 0x32, 0x1D));
        fb.text4(10, 120, b"   ", &BODY, TEXT, rgb565(0x12, 0x32, 0x1D));
        theme::set(theme::DARK);
        let d = take();
        stop();
        assert_eq!(d.len(), 2, "{d:?}");
        assert_eq!(d[0].shown, (theme::day(TEXT), WHITE));
        let low = low(&d);
        assert_eq!(low.len(), 1);
        assert_eq!(low[0].text, "SO-50");
        assert!(std::format!("{}", low[0]).contains("raw #"));
    }
}
