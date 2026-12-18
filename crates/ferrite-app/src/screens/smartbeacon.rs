//! Smart beacon (APRS-24.2; MENU 0 5 6 6): SmartBeaconing's preset and its seven values. Eight rows: the preset
//! (Walking, Cycling, Driving, Custom), then slow speed, slow rate, fast speed, fast rate, turn angle, turn slope
//! and turn time. ▲▼ pick a row; the knob (and ◀▶, KEY-19) or OK changes it. Picking a preset sets the values;
//! changing any value makes it Custom (from the preset's values). The speeds show in 0 6 4's units.

use super::{Cx, Hints, View};
use crate::aprs::{SB_ANGLE, SB_FAST_10S, SB_FAST_KMH, SB_N, SB_NAMES, SB_SLOPE_5, SB_SLOW_KMH, SB_SLOW_MIN, SB_TURN_S};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SmartBeacon {
    pub row: u8,
}

const ROWS: u8 = 1 + SB_N as u8;
/// The value rows' names, in [`crate::aprs::SB_LIMITS`]' order.
const NAMES: [&[u8]; SB_N] = [b"Slow speed", b"Slow rate", b"Fast speed", b"Fast rate", b"Turn angle", b"Turn slope", b"Turn time"];

/// A rate in seconds: "3 min", "90 s".
fn rate(s: u32, b: &mut Buf<40>) {
    let _ = if s.is_multiple_of(60) { uwrite!(b, "{} min", s / 60) } else { uwrite!(b, "{} s", s) };
}

/// Value `i` of `v` as the row shows it.
pub(crate) fn value_text(v: &[u8; SB_N], i: usize, units: u8, b: &mut Buf<40>) {
    b.clear();
    let x = v[i] as u32;
    match i {
        SB_SLOW_KMH | SB_FAST_KMH => super::gps::speed_u(x as u16, units, b),
        SB_SLOW_MIN => rate(x * 60, b),
        SB_FAST_10S => rate(x * 10, b),
        SB_ANGLE => {
            let _ = uwrite!(b, "{}°", x);
        }
        SB_SLOPE_5 => {
            let _ = uwrite!(b, "{}", x * 5);
        }
        SB_TURN_S => {
            let _ = uwrite!(b, "{} s", x);
        }
        _ => {}
    }
}

impl SmartBeacon {
    /// The knob, ◀▶ or OK on the row: the preset round its four, a value by its step.
    fn change(self, app: &mut App, d: i32) {
        if self.row == 0 {
            app.edit_aprs(d, |c, d| c.sb_preset = (c.sb_preset as i32 + d).rem_euclid(SB_NAMES.len() as i32) as u8);
        } else {
            // edit_aprs takes a plain fn: the row and the step packed into one value
            app.edit_aprs((self.row as i32 - 1) << 8 | (d.clamp(-100, 100) + 128), |c, v| c.sb_step((v >> 8) as usize, (v & 0xFF) - 128));
        }
    }
}

impl View for SmartBeacon {
    fn name(self) -> &'static str {
        "Smart beacon"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Smart"); // 8 or fewer (SBAR-5)
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => {
                let row = (self.row as i32 + if e.key == Key::Up { -1 } else { 1 }).rem_euclid(ROWS as i32) as u8;
                app.screen = Screen::SmartBeacon(SmartBeacon { row });
            }
            (Key::Menu, Short) => self.change(app, 1),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        self.change(app, d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        app.page(lcd, 0u8);
        let c = *app.aprs_cfg();
        let v = c.sb_values();
        app.list_head(lcd, b"Smart beacons", if c.smart() { b"" } else { b"not in use" });
        app.row1(lcd, 0, b"Preset", SB_NAMES[c.sb_preset as usize % SB_NAMES.len()].as_bytes(), c.sb_preset != 0, self.row == 0, false);
        let mut b = Buf::<40>::new();
        for (i, name) in NAMES.iter().enumerate() {
            value_text(&v, i, app.set.units, &mut b);
            app.row1(lcd, 1 + i, name, b.as_bytes(), false, self.row as usize == 1 + i, false);
        }
        let help = if c.smart() {
            txt!("Slow rate under the slow speed, fast rate from the fast speed; a turn beacons sooner.")
        } else {
            txt!("Used when the beacon mode is Smart.")
        };
        app.help_txt(lcd, 300 - 52, 48, help, b"MENU 0 5 6 6");
    }

    fn hints(self, _: &App) -> Hints {
        hints!("Knob" "Change", UD "Row", "BACK" "Back")
    }
}
