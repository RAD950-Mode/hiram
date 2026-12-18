//! The terminal over the cable and Bluetooth (manual chapter 37). Since Dec 10, 2026 the VT100 pages are gone (the
//! page templates, their SPI part and the renderer): what is left is the plain command line, and only where the line
//! commands are (TERM-12; the `line-cmds` feature: the bench builds and the simulator), in [`line`]. A user build
//! has no terminal: a typed Enter gets one line pointing to Ferrite Console ([`gone`]).
//!
//! The command line never blocks (TERM-4): bytes in through [`Term::feed`], lines out through [`Term::poll`] while
//! the [`Sink`] has room. Its commands, dump and load are [`cmd`] (the link's `CMD` runs the same, LINK-34); a
//! command that answers in several lines (a dump, a load's report, help) streams them, then the prompt comes back.

pub(crate) use crate::chfield::parse_mhz;
use crate::App;
use ferrite_core::freq::Freq10;
use ferrite_ui::text::{Buf, Zero};

/// Text from a template (in slow flash) and its arguments into a buffer, through the terminal's one formatter
/// ([`cmd::fmt_into`]): no `uwrite!` expansion per call site.
macro_rules! put {
    ($o:expr, $t:literal) => {{
        use $crate::term::cmd::Fmt as _;
        $o.fill($t, &[])
    }};
    ($o:expr, $t:literal, $($a:expr),+ $(,)?) => {{
        use $crate::term::cmd::Fmt as _;
        $o.fill($t, &[$($crate::term::cmd::Arg::from($a)),+])
    }};
}

pub mod cmd;
pub mod debug;
#[cfg(feature = "line-cmds")]
mod line;
#[cfg(feature = "line-cmds")]
pub use line::Term;
#[cfg(not(feature = "line-cmds"))]
mod gone;
#[cfg(not(feature = "line-cmds"))]
pub use gone::Term;

/// Where the terminal's output goes: the cable's transmit buffer.
pub trait Sink {
    /// Bytes that can be put now without blocking.
    fn room(&self) -> usize;
    fn put(&mut self, b: &[u8]);
}

/// Terminal size limits: the prompt keeps what fits in the width (the size question outlived the VT100 pages,
/// decision 570).
pub const MIN_COLS: u8 = 80;
pub const MAX_COLS: u8 = 200;
pub const MIN_ROWS: u8 = 24;
pub const MAX_ROWS: u8 = 64;

/// What a user build's cable says to a typed Enter (no terminal since Dec 10, 2026). It starts with "Ferrite terminal",
/// the mark `tools/btf.py` (FERRITE_MARK) and Console tell a Ferrite image by: keep it (the line build has it in its
/// goodbye, and `tools/mkbtf.sh` checks every image for it).
pub const GONE: &[u8] = b"Ferrite terminal: not in this build. Use Ferrite Console: console.ferritefw.dev\r\n";

// ---- Helpers ----

/// Settings the terminal leaves to the radio: they open their own screens there (the PIN, Extend TX's warning)
/// or the cable may not change them (the region: TERM-7; Dry TX, TX-48: the PC never decides whether a key-up has
/// power).
fn blocked(p: &[u8]) -> bool {
    matches!(p, [9, 3] | [9, 3, 1] | [8, 8, 4] | [8, 8, 5] | [9, 4])
}

/// "146.52000": MHz with five decimals (10 Hz steps), as the channel list shows it.
fn mhz5(f: Freq10) -> Buf<12> {
    let mut b = Buf::new();
    put!(b, "{}.{}", f / 100_000, Zero(f % 100_000, 5));
    b
}

use crate::screens::Screen;

/// The channel open in one of the radio's editors (TERM-17): the active slot's channel while its channel
/// editor, or an editor opened from it, is on the radio's screen.
pub(crate) fn radio_channel(app: &App) -> Option<u16> {
    let from_editor = app.back.iter().flatten().any(|s| matches!(s, Screen::ChEdit(_)));
    let open = match app.screen {
        Screen::ChEdit(_) => true,
        Screen::Value(_) | Screen::Tones(_) | Screen::Text(_) | Screen::Entry(_) => from_editor,
        _ => false,
    };
    let s = &app.slots[app.active as usize];
    s.ch.filter(|_| open && s.on_channel()).map(|c| c.num)
}

/// The setting highlighted in the radio's menu (TERM-17): the knob changes it there at once (MENU-16).
pub(crate) fn radio_setting(app: &App) -> Option<([u8; 3], usize)> {
    match app.screen {
        Screen::Group(g) if g.sub == 0 => Some(([g.g, g.row + 1, 0], 2)),
        Screen::Group(g) => Some(([g.g, g.sub, g.row + 1], 3)),
        _ => None,
    }
}

/// `n` in decimal, written into the end of `d`: one formatter for every number the terminal shows.
#[inline(never)]
pub(crate) fn digits(mut n: u32, d: &mut [u8; 10]) -> &[u8] {
    let mut i = d.len();
    loop {
        i -= 1;
        d[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &d[i..];
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_line;
/// The command line and the keystrokes fuzzed (ferrite-fuzzkit).
#[cfg(test)]
mod tests_fuzz;
