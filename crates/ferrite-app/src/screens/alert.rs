//! The alert (B17; manual chapters 23 and 24, WX-4 to WX-9; Alert mock-up): a SAME warning (also DSC distress)
//! over any screen, with a flashing border and the tone until OK (WX-6). It shows the
//! event, the areas, issue and expiry with minutes left, the originator, and the slot and frequency it was
//! heard on (WX-5). The decoders raise it with [`App::raise_alert`].

use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::settings::Text;
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::{Buf, Zero};
use ufmt::uwrite;

/// The alert's dark red fill: a theme token (DISP-9).
use ferrite_ui::theme::ALERT_BG;
/// The border flashes at this half-period (WX-6).
const FLASH_MS: u32 = 500;
/// No time.
pub const NO_TIME: u16 = 0xFFFF;

/// What kind of alert: the header line.
pub const KINDS: [&str; 3] = ["WEATHER ALERT", "DSC DISTRESS", "JAMMING ALARM"];

/// The last alert, as the decoder reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlertInfo {
    /// Index into [`KINDS`].
    pub kind: u8,
    pub event: Text<30>,
    pub areas: Text<20>,
    pub from: Text<14>,
    /// Minutes since midnight, or [`NO_TIME`].
    pub issued: u16,
    pub until: u16,
    /// The slot it was heard on and the frequency.
    pub slot: u8,
    pub freq: Freq10,
}

impl AlertInfo {
    pub const NONE: AlertInfo = AlertInfo {
        kind: 0,
        event: Text::EMPTY,
        areas: Text::EMPTY,
        from: Text::EMPTY,
        issued: NO_TIME,
        until: NO_TIME,
        slot: 0,
        freq: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Alert {
    /// OK pressed: the tone stops and the border stays (WX-6).
    pub silenced: bool,
}

fn hhmm(b: &mut Buf<28>, m: u16) {
    let _ = uwrite!(b, "{}:{}", Zero((m / 60) as u32, 2), Zero((m % 60) as u32, 2));
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("alert");

impl View for Alert {
    fn own_hold_menu(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Alert"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("Alert.png")
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match (e.key, e.press) {
            // WX-7: OK silences; MENU (one key with OK: held) opens the event log, as OK does once silenced.
            (Key::Menu, Press::Short) if !self.silenced => app.screen = Screen::Alert(Alert { silenced: true }),
            (Key::Menu, Press::Short | Press::Long) => {
                app.go_home();
                app.open(Dest::EventLog);
            }
            (Key::Exit, Press::Short) => app.back(), // KEY-5: back one level, to the screen it came over
            _ => {}
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        // Another alert while one is up is a page of its own: drawing its heading cleared the rows and the tone's line,
        // and those that read the same as the first one's (From, Heard, "Tone sounding") stayed blank.
        let a = &*app.alert_info;
        let which = Mix::new().h(&a.kind).h(&a.event).h(&a.areas).get();
        app.new_page(lcd, which);
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        if self.silenced {
            hints!("OK" "Log", "BACK" "Back")
        } else {
            hints!("OK" "Silence", "BACK" "Back") // silenced, OK opens the log
        }
    }
}
