//! Themes (0 7 1 1; manual chapter 31, DISP-9): dark is the token table in [`crate::gfx`] as drawn; daylight,
//! Colour and night red change colours where they enter the drawing primitives ([`crate::gfx::Gfx::fill`], `text4_rows`,
//! `mask4`), once per call, never per pixel. Text is blended from the mapped colours, so anti-aliasing stays right.
//!
//! - **Daylight**: the dark tokens swapped for the look-review's daylight palette (HomeADay, MenuQuickDay,
//!   TransmitDay, ScopeDay). A colour that isn't a token passes through (the scope's waterfall stays dark, as drawn).
//! - **Colour** (DISP-18.2): one colour on black, like a monochrome terminal, in the colour picked at
//!   0 7 1 2 ([`COLORS`]: Phosphor's green, Amber's vintage CRT #FFB000, Aurora's
//!   blue-green, Ice, Plasma's violet, Neon's pink, Xenon's white, Sodium's orange, Radium's yellow-green or Ultraviolet's magenta). Every token is that colour at a level of its own ([`mono`]): text, receive and transmit at full, the
//!   accent and the slot letters a step or two down, secondary text mid, lines dim, the ground and the cards black.
//!   A colour that isn't a token (the scope's spectrum and waterfall) is the colour at its own brightness. As in
//!   night red, hue can't carry meaning; DISP-10 gives every state a shape and a word. Red is left to night red.
//! - **Cyberpunk**: the owner's mock-up palette (Oct 15, 2026): deep violet grounds, cyan for the accent and the
//!   frequency, magenta for receive, the meter and the bars' rules, yellow for the battery and slot C. The role
//!   tokens ([`FREQ`], [`KEYS`], [`RULE`], [`BATT`]) take their own colours here and their base token's elsewhere.
//! - **Night red** (DISP-18, strict): red or black only. Grounds, surfaces and card backgrounds are black; text,
//!   digits, lines, outlines and meters full red; a filled highlight (a selected row, the active slot's letter, a
//!   tag) solid red with black text on it ([`ink_on`]). A dim fill (LINE, DIM: an empty meter segment, a track)
//!   is drawn as a red outline, black inside ([`outlined`]). Only colours that aren't tokens (the scope's
//!   spectrum and waterfall gradient) keep red levels, at their own brightness ([`graded`]). Hue can't carry
//!   meaning here; DISP-10 already gives every state a shape and a word.

use crate::gfx::*;

pub const DARK: u8 = 0;
pub const DAYLIGHT: u8 = 1;
pub const NIGHT_RED: u8 = 2;
pub const CYBERPUNK: u8 = 3;
pub const COLOR: u8 = 4;

/// The Colour theme's colours (0 7 1 2), each at full level, its brightest channel at 0xFF so a level reads
/// straight off the brightest channel ([`ink_on`]). Red is left to night red.
pub const COLORS: [(u8, u8, u8); 10] = [
    (0x00, 0xFF, 0x00), // Phosphor: a green-screen terminal's phosphor
    (0xFF, 0xB0, 0x00), // Amber: a vintage CRT's #FFB000
    (0x00, 0xFF, 0xD0), // Aurora: the northern lights' blue-green
    (0x00, 0xA0, 0xFF), // Ice
    (0xB8, 0x50, 0xFF), // Plasma: a plasma globe's violet, as deep as text 4.5:1 on black allows (#A000FF reaches 4.0)
    (0xFF, 0x00, 0xA0), // Neon: a neon sign's pink
    (0xFF, 0xFF, 0xFF), // Xenon: a xenon arc lamp's white
    (0xFF, 0x84, 0x00), // Sodium: a sodium-vapour lamp's orange
    (0xC8, 0xFF, 0x00), // Radium: an old radium dial's yellow-green
    (0xFF, 0x00, 0xFF), // Ultraviolet: a blacklight's magenta, full (ferrite#569: #FF68FF looked dim); its secondary text lifted to keep 4.5:1 (SUB_FLOOR)
];
pub const TERMINAL_GREEN: u8 = 0;
pub const AMBER_CRT: u8 = 1;

// The radio: one global, set and read by the UI task only (never from interrupts). On the PC, one per thread, so
// parallel tests and simulators can't change each other's theme.
#[cfg(not(any(test, feature = "std")))]
static THEME: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(DARK);
#[cfg(any(test, feature = "std"))]
std::thread_local! {
    static THEME: core::cell::Cell<u8> = const { core::cell::Cell::new(DARK) };
}

#[cfg(not(any(test, feature = "std")))]
static HUE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(TERMINAL_GREEN);
#[cfg(any(test, feature = "std"))]
std::thread_local! {
    static HUE: core::cell::Cell<u8> = const { core::cell::Cell::new(TERMINAL_GREEN) };
}

/// The Colour theme's colour every following draw uses, an index into [`COLORS`] (out of range: Phosphor).
pub fn set_color(i: u8) {
    let i = if (i as usize) < COLORS.len() { i } else { TERMINAL_GREEN };
    #[cfg(not(any(test, feature = "std")))]
    HUE.store(i, core::sync::atomic::Ordering::Relaxed);
    #[cfg(any(test, feature = "std"))]
    HUE.with(|c| c.set(i));
}

pub fn color() -> u8 {
    #[cfg(not(any(test, feature = "std")))]
    return HUE.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(any(test, feature = "std"))]
    HUE.with(|c| c.get())
}

/// The theme every following draw uses.
pub fn set(t: u8) {
    #[cfg(not(any(test, feature = "std")))]
    THEME.store(t, core::sync::atomic::Ordering::Relaxed);
    #[cfg(any(test, feature = "std"))]
    THEME.with(|c| c.set(t));
}

pub fn get() -> u8 {
    #[cfg(not(any(test, feature = "std")))]
    return THEME.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(any(test, feature = "std"))]
    THEME.with(|c| c.get())
}

/// A colour as the current theme draws it (an ink: text, lines, a mask, a thin or a highlight fill).
#[inline]
pub fn map(c: u16) -> u16 {
    match get() {
        CYBERPUNK => cyber(c),
        DAYLIGHT => day(base(c)),
        COLOR => mono_in(color(), base(c)),
        NIGHT_RED => night(base(c)),
        _ => base(c),
    }
}

/// A role token as the token it is drawn as outside cyberpunk; other colours as they are.
#[inline]
pub fn base(c: u16) -> u16 {
    match c {
        FREQ | KEYS => TEXT,
        RULE => LINE,
        BATT => GREEN,
        c => c,
    }
}

/// The cyberpunk palette (0 7 1, DISP-18): the owner's mock-up (Oct 15, 2026), colour only, no glows.
pub fn cyber(c: u16) -> u16 {
    const GROUND: u16 = rgb565(0x0A, 0x04, 0x14);
    const CYAN: u16 = rgb565(0x00, 0xF0, 0xFF);
    const MAGENTA: u16 = rgb565(0xFF, 0x2B, 0xD6);
    const YELLOW: u16 = rgb565(0xFF, 0xE6, 0x00);
    match c {
        BG => GROUND,
        SURFACE => rgb565(0x12, 0x08, 0x26),
        LINE => rgb565(0x3A, 0x24, 0x66),
        TEXT => rgb565(0xF2, 0xE9, 0xFF),
        SUB => rgb565(0xB9, 0xA6, 0xD9),
        DIM => rgb565(0x6C, 0x5A, 0x8E),
        BLUE | FREQ | KEYS => CYAN,
        BLUE_FG => GROUND,
        GREEN | RULE | AMBER => MAGENTA,
        VIOLET | BATT => YELLOW,
        RED => rgb565(0xFF, 0x3B, 0x5C),
        FOCUS => rgb565(0x24, 0x10, 0x48),
        TOAST => rgb565(0x1E, 0x0E, 0x3A),
        ALERT_BG => rgb565(0x2A, 0x08, 0x20),
        ALERT_TONE => MAGENTA,
        PASS_FILL => rgb565(0x08, 0x26, 0x2C),
        _ => c,
    }
}

/// A colour as the current theme draws it as a ground behind text or a mask, or a band's background: night red
/// puts LINE and DIM grounds to black, as [`outlined`] fills are inside.
#[inline]
pub fn map_bg(c: u16) -> u16 {
    match get() {
        NIGHT_RED if matches!(c, LINE | DIM) => BLACK,
        _ => map(c),
    }
}

/// Night red's full red, the one colour besides black.
pub const NIGHT_INK: u16 = 0xF800;

/// The ink drawn over a ground already themed: black on night red's solid red (a filled highlight's text) and on
/// the Colour theme's bright fills (inverse video: the transmit banner, a filled tag), else `fg` as it is.
#[inline]
pub fn ink_on(fg: u16, bg: u16) -> u16 {
    match get() {
        NIGHT_RED if bg == NIGHT_INK => BLACK,
        COLOR if peak(bg) >= 0x80 => BLACK,
        _ => fg,
    }
}

/// A colour's brightest channel, 0-255: the Colour theme's level, since every colour in [`COLORS`] has a channel
/// at 0xFF.
const fn peak(c: u16) -> u8 {
    let r = ((c >> 11) & 31) as u32 * 255 / 31;
    let g = ((c >> 5) & 63) as u32 * 255 / 63;
    let b = (c & 31) as u32 * 255 / 31;
    let m = if r > g { r } else { g };
    (if m > b { m } else { b }) as u8
}

/// Night red draws a fill of this colour, more than 2 px both ways, as a red outline with black inside (an empty
/// meter segment, a bar's track; DISP-18): the dim fills that separate by shade in the other themes.
#[inline]
pub fn outlined(c: u16) -> bool {
    matches!(c, LINE | DIM) && get() == NIGHT_RED
}

/// The alert screen's dark red ground and its "Tone sounding" line, and the crossband "passing" card's dark green
/// fill (screens' own tints; the satellite list's row of a pass that is up uses the fill too, SAT-1). Tokens: every
/// theme maps them (DISP-9), so a screen names them here instead of drawing their RGB.
pub const ALERT_BG: u16 = rgb565(0x1A, 0x0E, 0x10);
pub const ALERT_TONE: u16 = rgb565(0xF2, 0x8B, 0x8E);
pub const PASS_FILL: u16 = rgb565(0x10, 0x22, 0x16);

/// The daylight palette: high contrast for sun, from the daylight boards.
pub fn day(c: u16) -> u16 {
    match c {
        BG => rgb565(0xFF, 0xFF, 0xFF),
        SURFACE => rgb565(0xEE, 0xF1, 0xF4),
        LINE => rgb565(0xB3, 0xBC, 0xC7),
        TEXT => rgb565(0x0B, 0x0D, 0x10),
        SUB => rgb565(0x3D, 0x46, 0x52),
        DIM => rgb565(0x7A, 0x83, 0x8E),
        BLUE => rgb565(0x00, 0x57, 0xC2),
        BLUE_FG => WHITE,
        // 4.5:1 on the cards, toasts and the RM-08's selected row (DISP-8.1, the contrast audit: #0E7A2A was 4.4:1 on
        // a toast, #9A6700 3.9:1)
        GREEN => rgb565(0x0D, 0x73, 0x27),
        AMBER => rgb565(0x87, 0x5A, 0x00),
        RED => rgb565(0xC2, 0x1A, 0x1F),
        VIOLET => rgb565(0x6A, 0x3F, 0xD1),
        FOCUS => rgb565(0xE1, 0xEC, 0xFA),
        TOAST => rgb565(0xDC, 0xE7, 0xF5),
        ALERT_BG => rgb565(0xFC, 0xEC, 0xEC),
        ALERT_TONE => rgb565(0xC2, 0x1A, 0x1F),
        PASS_FILL => rgb565(0xE6, 0xF4, 0xEA),
        _ => c,
    }
}

/// Night red (DISP-18): the grounds black, every other token full red; a colour that isn't a token (the scope's
/// gradient) red at its own brightness.
pub fn night(c: u16) -> u16 {
    match c {
        BG | SURFACE | TOAST | BLUE_FG | BLACK | ALERT_BG | PASS_FILL => BLACK,
        LINE | TEXT | SUB | DIM | BLUE | GREEN | AMBER | RED | VIOLET | FOCUS | WHITE | ALERT_TONE => NIGHT_INK,
        _ => graded(c),
    }
}

/// Colour `i` of [`COLORS`] at an 8-bit level. Below 8 it is black: RGB565's red and blue have 5 bits to green's
/// 6, so they would round to 0 first and leave a tint of another colour.
pub const fn tint(i: u8, v: u8) -> u16 {
    let (r, g, b) = COLORS[i as usize % COLORS.len()];
    const fn k(c: u8, v: u8) -> u8 {
        (c as u16 * v as u16 / 0xFF) as u8
    }
    if v < 8 { BLACK } else { rgb565(k(r, v), k(g, v), k(b, v)) }
}

/// The Colour theme's level for each token: the ground and the cards black (as night red's), lines dim, secondary
/// text mid, the accent and slot letters a step or two down, text, receive and transmit full; a colour that isn't
/// a token at its own brightness.
fn mono(c: u16) -> u8 {
    match c {
        BG | BLUE_FG | BLACK | SURFACE => 0,
        FOCUS => 0x22,
        PASS_FILL => 0x26,
        TOAST => 0x2C,
        ALERT_BG => 0x1A,
        LINE => 0x40,
        DIM => 0x6C,
        VIOLET => 0xA0,
        SUB => 0xB4,
        AMBER => 0xC8,
        BLUE => 0xE6,
        TEXT | GREEN | RED | ALERT_TONE | WHITE => 0xFF,
        _ => level(c) as u8,
    }
}

/// The lowest level each colour of [`COLORS`] draws its coloured text at (secondary text SUB, AMBER, the accent
/// BLUE and slot C's VIOLET): a dark colour needs them brighter to keep 4.5:1 (DISP-8) on black and on the grounds
/// it lights (the selected row's FOCUS, a toast, the alert's and the passing card's tints), and for black text on a
/// VIOLET fill (slot C's badge); the others keep [`mono`]'s levels. Worked out by the screens' contrast audit (Dec
/// 22, 2026; it was SUB and AMBER only, on black only: Plasma's selected row was 4.1:1, its slot C letter 2.4:1).
const SUB_FLOOR: [u8; COLORS.len()] = [0, 0xB0, 0, 0xD3, 0xF3, 0xE8, 0, 0xC8, 0, 0xD8];

/// The lowest level each colour draws greyed text (DIM) at: 2:1 on its grounds, where grey stops reading as text
/// (`ferrite_ui::contrast::DIM_FLOOR`); Plasma's was 1.5:1.
const DIM_FLOOR: [u8; COLORS.len()] = [0, 0, 0, 0x7A, 0x8D, 0x88, 0, 0x78, 0, 0x80];

/// The Colour theme in colour `i` of [`COLORS`]: that colour on black only, each token at its own level.
pub fn mono_in(i: u8, c: u16) -> u16 {
    let v = mono(c);
    let k = i as usize % COLORS.len();
    let v = match c {
        SUB | AMBER | BLUE | VIOLET => v.max(SUB_FLOOR[k]),
        DIM => v.max(DIM_FLOOR[k]),
        _ => v,
    };
    tint(i, v)
}

/// A colour's luminance (Rec. 601 weights), scaled so the brightest text reaches 255: the level night red and
/// the Colour theme keep for colours that aren't tokens (the scope's spectrum and waterfall).
fn level(c: u16) -> u32 {
    let r = ((c >> 11) & 31) as u32 * 255 / 31;
    let g = ((c >> 5) & 63) as u32 * 255 / 63;
    let b = (c & 31) as u32 * 255 / 31;
    let l = (77 * r + 150 * g + 29 * b) >> 8;
    (l * 268 / 255).min(255) // TEXT (luminance 243) -> full
}

/// Red at the colour's luminance: night red's levels for colours that aren't tokens.
pub fn graded(c: u16) -> u16 {
    ((level(c) as u16) >> 3) << 11
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DISP-18: night red is red or black only: grounds black, every other token full red; only colours that
    /// aren't tokens (the scope's gradient) keep levels, red alone.
    #[test]
    fn night_is_red_or_black() {
        for c in [BG, SURFACE, TOAST, BLUE_FG, BLACK, ALERT_BG, PASS_FILL] {
            assert_eq!(night(c), BLACK, "{c:04x}: a ground is black");
        }
        for c in [LINE, DIM, SUB, TEXT, BLUE, GREEN, AMBER, RED, VIOLET, FOCUS, WHITE, ALERT_TONE] {
            assert_eq!(night(c), NIGHT_INK, "{c:04x}: full red");
        }
        let wf = rgb565(0x1A, 0x55, 0x80); // a waterfall level
        assert_eq!(night(wf) & 0x07FF, 0, "green and blue off");
        assert!(night(wf) > 0 && night(wf) < NIGHT_INK, "the scope's gradient keeps a level");
        set(NIGHT_RED);
        assert_eq!(ink_on(night(TEXT), night(FOCUS)), BLACK, "text on a filled highlight is black");
        assert_eq!(ink_on(night(TEXT), night(SURFACE)), NIGHT_INK);
        assert!(outlined(LINE) && outlined(DIM) && !outlined(SUB));
        assert_eq!(map_bg(LINE), BLACK);
        set(DARK);
        assert!(!outlined(LINE));
        assert_eq!(ink_on(TEXT, NIGHT_INK), TEXT, "only night red blacks it");
    }

    const ALL: [u16; 19] = [BG, SURFACE, LINE, TEXT, SUB, DIM, BLUE, BLUE_FG, GREEN, AMBER, RED, VIOLET, FOCUS, TOAST, WHITE, BLACK, ALERT_BG, ALERT_TONE, PASS_FILL];

    /// Whether `c` is colour `i` of [`COLORS`] at some level (or black): each channel in the colour's proportion,
    /// give or take RGB565's rounding.
    fn in_hue(i: u8, c: u16) -> bool {
        if c == BLACK {
            return true;
        }
        let (r, g, b) = COLORS[i as usize];
        let v = peak(c) as i32;
        let got = [((c >> 11) & 31) as i32 * 255 / 31, ((c >> 5) & 63) as i32 * 255 / 63, (c & 31) as i32 * 255 / 31];
        [r, g, b].iter().zip(got).all(|(&want, got)| (want as i32 * v / 255 - got).abs() <= 12)
    }

    /// DISP-18.2: the Colour theme in every colour is that colour or black only. Every token, every colour that
    /// isn't one (the scope's gradient) and anything between two of them (text's anti-aliasing) is the colour at
    /// some level; the ground and the cards are black, text the colour at full, the gradient keeps a level, and
    /// text on a bright fill is black.
    #[test]
    fn color_is_its_colour_or_black() {
        for i in 0..COLORS.len() as u8 {
            for c in ALL {
                assert!(in_hue(i, mono_in(i, c)), "colour {i}: {c:04x} is {:04x}", mono_in(i, c));
            }
            let (r, g, b) = COLORS[i as usize];
            assert_eq!((mono_in(i, BG), mono_in(i, SURFACE), mono_in(i, TEXT)), (BLACK, BLACK, rgb565(r, g, b)), "colour {i}");
            let wf = rgb565(0x1A, 0x55, 0x80); // a waterfall level
            assert!(in_hue(i, mono_in(i, wf)) && mono_in(i, wf) != BLACK && mono_in(i, wf) != mono_in(i, TEXT), "colour {i}: the gradient keeps a level");
            assert!(in_hue(i, blend(mono_in(i, BG), mono_in(i, TEXT), 7)), "colour {i}: anti-aliasing stays in the colour");
            set(COLOR);
            set_color(i);
            assert_eq!(map(BG), BLACK);
            assert_eq!(map(TEXT), mono_in(i, TEXT), "colour {i}: map follows the colour picked");
            assert_eq!(ink_on(map(WHITE), map(RED)), BLACK, "colour {i}: text on a bright fill is black (the transmit banner)");
            assert_eq!(ink_on(map(TEXT), map(SURFACE)), map(TEXT), "colour {i}: on a dark ground it stays bright");
            assert_eq!(ink_on(map(TEXT), map(FOCUS)), map(TEXT), "colour {i}");
        }
        set_color(COLORS.len() as u8);
        assert_eq!(color(), TERMINAL_GREEN, "a damaged index draws Phosphor");
        set_color(TERMINAL_GREEN);
        set(DARK);
    }

    /// DISP-18.2: Phosphor is pure green and Amber #FFB000 with no blue, at the same levels.
    #[test]
    fn terminal_and_amber() {
        for c in ALL {
            assert_eq!(mono_in(TERMINAL_GREEN, c) & 0xF81F, 0, "{c:04x}: green only");
            assert_eq!(mono_in(AMBER_CRT, c) & 0x1F, 0, "{c:04x}: no blue");
            assert_eq!(mono_in(AMBER_CRT, c) == BLACK, mono_in(TERMINAL_GREEN, c) == BLACK, "{c:04x}: black where terminal is");
        }
        assert_eq!(mono_in(TERMINAL_GREEN, TEXT), rgb565(0, 0xFF, 0));
        assert_eq!(mono_in(AMBER_CRT, TEXT), rgb565(0xFF, 0xB0, 0x00));
        assert_eq!(mono_in(TERMINAL_GREEN, SUB), rgb565(0, 0xB4, 0));
        assert_eq!(mono_in(AMBER_CRT, LINE), rgb565(0x40, 0x2C, 0));
    }

    #[test]
    fn daylight_swaps_tokens_and_leaves_the_rest() {
        assert_eq!(day(BG), WHITE);
        assert_eq!(day(TEXT), rgb565(0x0B, 0x0D, 0x10));
        let other = rgb565(0x0F, 0x2A, 0x45); // the scope's waterfall
        assert_eq!(day(other), other);
    }

    /// The role tokens are distinct from every token and draw as their base token outside cyberpunk.
    #[test]
    fn role_tokens() {
        let all = [BG, SURFACE, LINE, TEXT, SUB, BLUE, BLUE_FG, GREEN, AMBER, RED, VIOLET, FOCUS, TOAST, DIM, WHITE, BLACK, ALERT_BG, ALERT_TONE, PASS_FILL];
        for r in [FREQ, KEYS, RULE, BATT] {
            assert!(!all.contains(&r), "{r:04x} is a token's value");
        }
        let term = |c| mono_in(TERMINAL_GREEN, c);
        for (t, f) in [(DARK, (|c| c) as fn(u16) -> u16), (DAYLIGHT, day), (NIGHT_RED, night), (COLOR, term)] {
            set(t);
            assert_eq!((map(FREQ), map(KEYS), map(RULE), map(BATT)), (f(TEXT), f(TEXT), f(LINE), f(GREEN)), "theme {t}");
        }
        set(CYBERPUNK);
        assert_eq!(map(FREQ), rgb565(0x00, 0xF0, 0xFF));
        assert_eq!(map(RULE), rgb565(0xFF, 0x2B, 0xD6));
        assert_eq!(map(BATT), rgb565(0xFF, 0xE6, 0x00));
        set(DARK);
    }

    #[test]
    fn the_theme_switches_map() {
        set(NIGHT_RED);
        assert_eq!(map(BG), night(BG));
        set(DAYLIGHT);
        assert_eq!(map(BG), WHITE);
        set(COLOR);
        assert_eq!(map(BG), BLACK);
        set(DARK);
        assert_eq!(map(BG), BG);
    }

    /// WCAG contrast ratio of two RGB565 colours.
    fn contrast(a: u16, b: u16) -> f32 {
        let lin = |v: u16, bits: u32| {
            let c = v as f32 / ((1u32 << bits) - 1) as f32;
            if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let lum = |c: u16| 0.2126 * lin(c >> 11, 5) + 0.7152 * lin((c >> 5) & 0x3F, 6) + 0.0722 * lin(c & 0x1F, 5);
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// DISP-8: text is at least 4.5:1 against its ground in the dark, daylight, cyberpunk and Colour (every colour) themes (main and secondary
    /// text, the state colours, text on the selected row and on a toast), and night red draws all text at full
    /// red on black. Greyed text (DIM, a setting that doesn't apply) is an inactive control, outside the rule.
    #[test]
    fn text_contrast() {
        let pairs = [(TEXT, BG), (SUB, BG), (BLUE, BG), (GREEN, BG), (AMBER, BG), (RED, BG), (TEXT, SURFACE), (TEXT, TOAST), (BLUE_FG, BLUE)];
        for (f, g) in pairs {
            assert!(contrast(f, g) >= 4.5, "dark: {f:04x} on {g:04x} is {:.2}", contrast(f, g));
            assert!(contrast(day(f), day(g)) >= 4.5, "daylight: {f:04x} on {g:04x} is {:.2}", contrast(day(f), day(g)));
            for i in 0..COLORS.len() as u8 {
                let (a, b) = (mono_in(i, f), mono_in(i, g));
                assert!(contrast(a, b) >= 4.5, "colour {i}: {f:04x} on {g:04x} is {:.2}", contrast(a, b));
            }
            assert!(contrast(cyber(f), cyber(g)) >= 4.5, "cyberpunk: {f:04x} on {g:04x} is {:.2}", contrast(cyber(f), cyber(g)));
        }
        for (f, g) in [(FREQ, SURFACE), (KEYS, BG), (VIOLET, SURFACE), (TEXT, FOCUS)] {
            assert!(contrast(cyber(f), cyber(g)) >= 4.5, "cyberpunk: {f:04x} on {g:04x} is {:.2}", contrast(cyber(f), cyber(g)));
        }
        assert_eq!(night(TEXT), NIGHT_INK, "night red: text at full red");
        assert_eq!((night(SUB), night(DIM)), (NIGHT_INK, NIGHT_INK), "night red: secondary text too (DISP-18)");
    }

    /// DISP-8 on the grounds text is drawn on besides the screen's (the cards, the selected row, a toast, the
    /// screens' tints), for the coloured text the screens' contrast audit found under 4.5:1 there (Dec 22, 2026):
    /// daylight's AMBER and GREEN, and in every colour of the Colour theme SUB, AMBER, BLUE and VIOLET (and black on
    /// VIOLET, slot C's badge), greyed text (DIM) at 2:1 at least (`contrast::DIM_FLOOR`).
    #[test]
    fn coloured_text_on_every_ground() {
        let grounds = [BG, SURFACE, FOCUS, TOAST, ALERT_BG, PASS_FILL];
        // the RM-08's selected row in daylight (`ui/rm08/home/land.rs` DAY_SEL, daylight's own colour)
        let day_sel = rgb565(0xD3, 0xDC, 0xE7);
        for g in grounds.map(day) {
            for f in [TEXT, SUB, BLUE, GREEN, AMBER, RED, VIOLET] {
                assert!(contrast(day(f), g) >= 4.5, "daylight: {f:04x} on {g:04x} is {:.2}", contrast(day(f), g));
            }
        }
        // on the RM-08's selected row: the colours its rows draw there (a slot's letter, its state); RED there is
        // 4.4:1, but a transmitting row is drawn red, not selected (the screens' audit checks what is drawn)
        for f in [TEXT, SUB, BLUE, GREEN, AMBER] {
            assert!(contrast(day(f), day_sel) >= 4.5, "daylight: {f:04x} on the RM-08's selected row is {:.2}", contrast(day(f), day_sel));
        }
        for g in grounds {
            for i in 0..COLORS.len() as u8 {
                for f in [SUB, AMBER, BLUE, VIOLET] {
                    let (a, b) = (mono_in(i, f), mono_in(i, g));
                    assert!(contrast(a, b) >= 4.5, "colour {i}: {f:04x} on {g:04x} is {:.2}", contrast(a, b));
                }
                let (a, b) = (mono_in(i, DIM), mono_in(i, g));
                assert!(contrast(a, b) >= 2.0, "colour {i}: DIM on {g:04x} is {:.2}", contrast(a, b));
            }
        }
        for i in 0..COLORS.len() as u8 {
            assert!(contrast(BLACK, mono_in(i, VIOLET)) >= 4.5, "colour {i}: black on slot C's badge");
        }
    }

    /// DISP-8 on the screens' own tints: text on the alert screen's ground and on the crossband "passing" card,
    /// and the alert's tone on its ground, stay readable in every theme, and each theme gives the tints colours of
    /// its own; a colour that isn't a token (the scope's waterfall) passes through cyberpunk as drawn.
    #[test]
    fn the_screens_tints_in_every_theme() {
        const HUES: [fn(u16) -> u16; 7] = [
            |c| mono_in(0, c), |c| mono_in(1, c), |c| mono_in(2, c), |c| mono_in(3, c),
            |c| mono_in(4, c), |c| mono_in(5, c), |c| mono_in(6, c),
        ];
        type Palette = (&'static str, fn(u16) -> u16);
        let mut all: std::vec::Vec<Palette> = std::vec![("dark", |c| c), ("daylight", day), ("cyberpunk", cyber)];
        all.extend(HUES.iter().map(|&f| ("color", f)));
        for (name, f) in all {
            for (fg, g) in [(TEXT, ALERT_BG), (TEXT, PASS_FILL), (TEXT, FOCUS), (SUB, SURFACE)] {
                assert!(contrast(f(fg), f(g)) >= 4.5, "{name}: {fg:04x} on {g:04x} is {:.2}", contrast(f(fg), f(g)));
            }
            assert!(contrast(f(ALERT_TONE), f(ALERT_BG)) >= 3.0, "{name}: the alert's tone");
        }
        // Phosphor and Amber too; another colour's dim level can round onto one of dark's tints in RGB565 (Neon's
        // alert ground is dark's), and `color_is_its_colour_or_black` already holds each to its own colour
        for f in [day as fn(u16) -> u16, cyber, HUES[0], HUES[1]] {
            assert!([ALERT_BG, ALERT_TONE, PASS_FILL, DIM, LINE, TOAST].iter().all(|&c| f(c) != c), "a colour of its own");
        }
        let other = rgb565(0x0F, 0x2A, 0x45);
        assert_eq!(cyber(other), other);
    }
}
