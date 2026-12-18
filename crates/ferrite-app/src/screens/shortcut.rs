//! The shortcut map (MENU 0 9 1 3; manual chapter 7, HOME-8, KEY-11, KEY-21): the ten hold-digit shortcuts
//! with what each would do now. Holding a digit on home runs its shortcut at once ([`super::nav::hold_digit`]);
//! here ▲▼ (or the knob, or a digit) pick one and OK runs it on home, as nicFW's function menu does, while the
//! help line names the digit to hold next time.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::App;
use ferrite_core::keys::Key;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub sel: u8,
}

/// The ten shortcuts (KEY-11), by digit.
pub(crate) const SHORTCUTS: [&str; 10] = [
    "Home channel",
    "Band scope",
    "TX power",
    "Squelch",
    "Watch on/off",
    "Tones",
    "Step",
    "Shift",
    "Offset",
    "Copy VFO/channel",
];

/// The popup's name for a shortcut that opened a screen (HOME-8): 9 says which way it copies (KEY-23).
pub(crate) fn name(app: &App, d: u8) -> &'static str {
    match d % 10 {
        9 if app.slot(app.active()).on_channel() => "Copy to VFO",
        9 => "Save as channel",
        d => SHORTCUTS[d as usize],
    }
}


// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("shortcut");

impl View for Shortcut {
    fn name(self) -> &'static str {
        "Shortcut map"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Shortcut");
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        match (e.key, e.press) {
            (Key::Exit, Press::Short) => app.back(),
            (Key::Up | Key::Down, Press::Short | Press::Repeat) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Digit(d), Press::Short) => app.screen = crate::Screen::Shortcut(Shortcut { sel: d }),
            // KEY-21: OK runs it from home, as holding the digit there would
            (Key::Menu, Press::Short) => {
                app.go_home();
                super::nav::hold_digit(app, self.sel, store);
            }
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        let sel = (self.sel as i32 + d).rem_euclid(SHORTCUTS.len() as i32) as u8;
        app.screen = crate::Screen::Shortcut(Shortcut { sel });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd);
    }

    fn hints(self, _: &App) -> Hints {
        hints!(UD "Pick", "OK" "Run", "BACK" "Back")
    }
}
