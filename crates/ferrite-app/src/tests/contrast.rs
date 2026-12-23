//! DISP-8.1 (DISP-8, DISP-9, DISP-18): every text as drawn stands out from its ground, in every theme. The screens'
//! tests (`screens::cov`'s harness and this crate's `tests::T`) draw each state they reach once more in each theme
//! of [`THEMES`] ([`Audit::check`]), with ferrite-ui's `contrast` notes on: each text's and icon's colours after the
//! theme mapped them. A text under its floor (`ferrite_ui::contrast::floor`: 4.5:1 as DISP-8 asks, 2:1 for greyed
//! text, 3:1 for icons) fails the test that drew it.
//!
//! Why every theme on every state: a theme maps only the token colours, where they enter the drawing primitives; a
//! raw `rgb565(..)` passes through. ferrite#761 (the satellite list's row of a pass that is up, a raw dark green
//! fill under TEXT) read fine in dark and was black on dark green in daylight for seven weeks: it needed daylight, a
//! pass up and the selection on another row, and the screenshots run in dark with the first row selected.

use ferrite_core::msg::{Device, LiveAll};
use ferrite_ui::contrast::{self, Draw};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::theme::{COLOR, CYBERPUNK, DARK, DAYLIGHT, NIGHT_RED};
use std::collections::BTreeSet;
use std::string::String;
use std::vec::Vec;

use crate::chan::ChannelStore;
use crate::App;

/// The themes every state is drawn in: each of 0 7 1's, the Colour theme in Phosphor (its default) and Plasma (the
/// darkest of its colours, whose secondary text is lifted to keep 4.5:1, theme::SUB_FLOOR).
pub(crate) const THEMES: [(u8, u8); 6] = [(DARK, 0), (DAYLIGHT, 0), (NIGHT_RED, 0), (CYBERPUNK, 0), (COLOR, 0), (COLOR, 4)];

/// Draws known to be under their floor, each waiting on a design call (listed in the PR that added this audit, Dec
/// 22, 2026): (the screen's name, the colours given as `contrast::name` writes them, fg then bg, the themes as
/// `contrast::theme_name` writes them, the reason). A field is alternatives split by `|`, each matched whole or,
/// ending in `*`, as a prefix. Once decided and fixed, an entry goes; one that matches nothing is harmless.
const WAITING: &[(&str, &str, &str, &str, &str)] = &[
    // TX-12's banner and the refusal dialog: white on RED is 3.9:1 in dark, 3.6:1 in cyberpunk (5.6:1 in daylight).
    // Dark ink (BLUE_FG) would pass, but it changes the transmit look everyone sees: the owner's call.
    ("Transmit|Transmit refused", "WHITE", "RED", "dark|cyberpunk", "TX banner: white on red under 4.5:1"),
    // the RM-08's home: a transmitting row's pill (white on red) and its letter (red on white), the same pair
    ("Home", "WHITE|RED", "RED|WHITE", "dark|cyberpunk", "RM-08 TX pill: white and red under 4.5:1"),
    // Low Power Mode's own look (PWR-24.7: amber, white and green on black, raw colours so it stays the same in every
    // theme). Night red and the Colour theme grade raw colours to their brightness: its red and amber go under 4.5:1
    // (and night red's DISP-18 wants full red only). What LPM should look like in each theme is a design call.
    ("Home", "raw *|BLACK", "raw *|BLACK", "night red|Colour *", "Low Power Mode's raw palette in night red and Colour"),
    // A chip on a LINE fill (the zone list's band chip, the crossband "Can't start yet" note): SUB on LINE is 4.4:1
    // in Phosphor, 3.6:1 in Plasma. Brighter SUB in the Colour theme, or a darker LINE fill there (night red's
    // outline treatment), is a design call.
    ("Zones|Crossband repeater", "SUB", "LINE", "Colour *", "Colour theme: SUB text on a LINE chip"),
];

/// Whether `s` matches a [`WAITING`] field.
fn matches(field: &str, s: &str) -> bool {
    field.split('|').any(|p| p.strip_suffix('*').map_or(p == s, |pre| s.starts_with(pre)))
}

fn waiting(d: &Draw) -> bool {
    let theme = contrast::theme_name(d.theme, d.color);
    WAITING.iter().any(|&(screen, fg, bg, th, _why)| {
        matches(screen, &d.context) && matches(fg, &contrast::name(d.given.0)) && matches(bg, &contrast::name(d.given.1)) && matches(th, &theme)
    })
}

/// The draws under their floor when the screen as it stands is drawn in theme `theme` (colour `color`); the app is
/// left as it was ([`App::render_in_theme`]).
pub(crate) fn low_in(app: &mut App, theme: u8, color: u8, live: &LiveAll, dev: &Device, store: &impl ChannelStore) -> Vec<Draw> {
    let mut fb = FrameBuffer::new();
    contrast::context(app.screen().name());
    contrast::start();
    app.render_in_theme(theme, color, &mut fb, live, dev, store);
    let all = contrast::take();
    contrast::stop();
    let low: Vec<Draw> = contrast::low(&all).into_iter().filter(|d| !waiting(d)).cloned().collect();
    shot(&fb, app.screen().name(), theme, color, !low.is_empty());
    low
}

/// `FERRITE_CONTRAST_SHOTS=DIR`: each screen and theme with text under its floor saved as `DIR/<screen>-<theme>.ppm`
/// (the first state only), and with `FERRITE_CONTRAST_ONLY=<screen>` that screen in every theme whatever it found (its
/// last state):
/// the pictures for a fix's before and after.
fn shot(fb: &FrameBuffer, screen: &str, theme: u8, color: u8, low: bool) {
    let Some(dir) = std::env::var_os("FERRITE_CONTRAST_SHOTS") else { return };
    let only = std::env::var("FERRITE_CONTRAST_ONLY").ok().as_deref() == Some(screen);
    if !low && !only {
        return;
    }
    let name = std::format!("{screen}-{}", contrast::theme_name(theme, color)).replace([' ', '/'], "_");
    let path = std::path::Path::new(&dir).join(std::format!("{name}.ppm"));
    if path.exists() && !only {
        return; // the first state found; the screen asked for: its last
    }
    let (w, h) = (ferrite_ui::panel::W, ferrite_ui::panel::H);
    let mut out = std::format!("P6 {w} {h} 255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let c = fb.at(x, y);
            out.extend([((c >> 11) * 255 / 31) as u8, (((c >> 5) & 63) * 255 / 63) as u8, ((c & 31) * 255 / 31) as u8]);
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(path, out);
}

/// The failures a harness saw, each once (a line per draw).
#[derive(Default)]
pub(crate) struct Audit {
    seen: BTreeSet<String>,
    off: bool,
}

impl Audit {
    /// The screen as it stands, drawn in every theme of [`THEMES`].
    pub fn check(&mut self, app: &mut App, live: &LiveAll, dev: &Device, store: &impl ChannelStore) {
        if self.off {
            return;
        }
        for (t, c) in THEMES {
            for d in low_in(app, t, c, live, dev, store) {
                self.seen.insert(std::format!("{d}"));
            }
        }
    }

    /// No checks from now on (a test that measures the drawing itself, which the extra draws would disturb).
    pub fn off(&mut self) {
        self.off = true;
    }

    /// Panics listing every failure, unless the thread is panicking already.
    pub fn finish(&mut self) {
        let seen = core::mem::take(&mut self.seen);
        if !seen.is_empty() && !std::thread::panicking() {
            let lines: Vec<String> = seen.into_iter().collect();
            panic!(
                "text under its contrast floor (DISP-8; draw it in tokens, not raw rgb565, so every theme maps it):\n  {}",
                lines.join("\n  ")
            );
        }
    }
}
