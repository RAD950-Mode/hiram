//! Squelch from home (manual chapter 12, SQL-7 and SQL-10; no mock-up, the status bar name "Squelch" is
//! inferred): hold SIDE1 and turn the knob or press ▲▼. The level 0-9 and the active slot's live signal show
//! while SIDE1 is held; the change is live (SQL-7); letting SIDE1 go returns home. Beside the live signal, the
//! noise floor (SQL-12, as nicFW's floor readout): the signal while the squelch is closed, smoothed, so the gap
//! between a station and the noise shows where to set the level.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::LiveAll;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Squelch {
    /// The noise floor, dBm (SQL-12); 0 until one is read.
    pub floor: i16,
}

/// SIDE1 held + knob or ▲▼: one level up or down (stops at 0 and 9), and this screen while SIDE1 is held.
pub fn step(app: &mut App, d: i32) {
    app.keys.used(Key::Side(1));
    // SQL-7.1: the hold's monitor (SIDE1 held past the long press, before the knob turned) ends as the level is set,
    // so the squelch opens and closes with the level as it turns (it stayed open: "Open: you hear it" whatever the
    // level, a review of Nov 20, 2026). A monitor turned on with a tap stays.
    if app.mon_held != 0 {
        let slot = app.mon_held - 1;
        app.mon_held = 0;
        if app.monitor & 1 << slot == 0 {
            app.out.push(ferrite_core::msg::RadioCmd::Monitor { slot, on: false });
        }
    }
    app.step_squelch(d);
    if !matches!(app.screen, Screen::Squelch(_)) {
        app.screen = Screen::Squelch(Squelch { floor: 0 });
    }
}

impl Squelch {
    /// SQL-12's line: the noise floor, and the signal above it while the squelch is open (empty until read).
    pub(crate) fn floor_text(self, rssi: i16, open: bool) -> Buf<40> {
        let mut fl = Buf::<40>::new();
        if self.floor != 0 {
            // (the RT-950's and the RM-08's line has no room for "Noise" beside the signal; Ferrite XL's takes two)
            let above = open && rssi > self.floor;
            fl.push(if above && !layout::TWO_LINES { b"Floor" } else { b"Noise floor" });
            let _ = ufmt::uwrite!(fl, " {} dBm", self.floor);
            if above {
                let _ = ufmt::uwrite!(fl, ", signal +{} dB", rssi - self.floor);
            }
        }
        fl
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`, `TWO_LINES`.
super::layout!("squelch");

impl View for Squelch {
    fn own_side1(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Squelch"
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        if let (Key::Up | Key::Down, Press::Short | Press::Repeat) = (e.key, e.press) {
            step(app, if e.key == Key::Up { 1 } else { -1 });
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        step(app, d);
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        if !app.keys.is_held(Key::Side(1)) {
            app.screen = Screen::Home;
            return;
        }
        // SQL-12: the floor follows the signal while the squelch is closed (an eighth of each reading)
        let lv = live.slots[app.active as usize];
        // SQL-12.1: from the RSSI as read (not held down while closed), while there's no carrier (level 0 too)
        if !lv.carrier && lv.rssi_raw < 0 {
            let floor = if self.floor == 0 { lv.rssi_raw } else { (self.floor * 7 + lv.rssi_raw) / 8 };
            app.screen = Screen::Squelch(Squelch { floor });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        hints!("Knob" "Level", "SIDE1" "Release: done")
    }
}

