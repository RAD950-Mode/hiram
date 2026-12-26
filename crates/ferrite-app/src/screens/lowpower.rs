//! Low Power Mode's home (PWR-24.7, decision 234; the approved mock-up `LowPowerMode`): while the mode is on, home is
//! drawn this way instead of 0 7 2's layout ([`App::home_layout`]). The keys are home's (tuning, V/M, editing);
//! only the drawing differs.
//!
//! The whole 240 x 320 in fixed colours (theme-independent, so it never passes for the normal home): an amber band
//! top (LOW POWER, the clock, the battery %) and bottom (home's own hints), amber sides, and the active slot alone,
//! big, on black: its head line, the frequency, mode/tone/shift/power, then RX with an 8-block meter, or TX with
//! the time keyed. Over the frequency, while SIDE1 + SIDE2 are held, a "Leaving" box fills over the second
//! ([`App::lpm_leave_progress`]).

use super::shared::*;
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::{rgb565, Align};
use ferrite_ui::panel::{self, Panel};
use ferrite_ui::text::Buf;
// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: (see below).
super::layout!("lowpower");
pub(crate) use layout::render;
#[cfg(test)]
pub(crate) use layout::METER_Y;

use ferrite_ui::widgets as w;

/// The mode's own colours, the same in every theme (PWR-24.7).
pub const LP_AMBER: u16 = rgb565(0xFF, 0xB0, 0x00);
const LP_BLACK: u16 = 0;
const LP_TEXT: u16 = rgb565(0xFF, 0xFF, 0xFF);
const LP_SUB: u16 = rgb565(0xE8, 0xE4, 0xD8);
const LP_DIM: u16 = rgb565(0xC8, 0xC2, 0xB2);
const LP_EMPTY: u16 = rgb565(0x8A, 0x84, 0x74);
const LP_GREEN: u16 = rgb565(0x4C, 0xFF, 0x8F);
const LP_RED: u16 = rgb565(0xFF, 0x50, 0x50);

/// The bands' heights, and the sides' width.
const TOP_H: i32 = 26;
const BOTTOM_Y: i32 = panel::H - 26;
const SIDE_W: i32 = 4;
/// The text column: 14 to 226 (the screen's width less 14 each side).
const X: i32 = 14;
const W: i32 = panel::W - 28;
/// The meter: 8 blocks of 23 x 32, 4 apart, across the text column (big to read at the mode's dim backlight); on
/// the short screen right of its text, to the column's end.
const BLOCKS: i32 = 8;

/// RX or TX in black on a filled block of its colour, on the head line's baseline: an outline all but vanished
/// at the mode's dim backlight.
fn filled_tag(lcd: &mut impl Panel, x_right: i32, baseline: i32, s: &[u8], c: u16) {
    let wd = ferrite_ui::gfx::text4_width(s, &TITLE) + 12;
    let y = baseline - 16;
    let _tag = w::over_screen(); // its own ground on the page's black
    w::field(lcd, x_right - wd, wd, y, y + 20, baseline, s, &w::st(&TITLE, LP_BLACK, c, Align::Center));
}

fn push_num(b: &mut Buf<32>, n: u32) {
    let mut d = [0u8; 10];
    let mut i = d.len();
    let mut v = n;
    loop {
        i -= 1;
        d[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    b.push(&d[i..]);
}
