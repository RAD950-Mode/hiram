//! Quick settings (MENU on home; manual chapter 11, MENU-1 and MENU-12 to MENU-22; MenuQuick mock-up): the
//! active slot's nine settings and "0 More". The knob or ◀▶ change the highlighted value live. On a slot in
//! the broadcast band the rows are FM's own (step, AGC, radio monitor, sleep timer: BCR-28).

use super::advanced::Advanced;
use super::fm;
use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::{Item, QUICK};
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Quick {
    /// The highlighted row, 0-9 (9 is "0 More").
    pub row: u8,
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("quick");

impl View for Quick {
    fn name(self) -> &'static str {
        "Quick"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("MenuQuick.png")
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS) // MENU-28
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let row = self.row;
        if bcast(app) {
            let n = FM_ROWS + 2;
            // BCR-31 (decision 352): the saved stations, the channel browser's Broadcast view
            let stations = |app: &mut App| {
                let b = super::browse::broadcast_view(store, app);
                app.open_screen(Screen::Browse(b))
            };
            match (e.key, e.press) {
                (Key::Up, Short | Repeat) => app.screen = Screen::Quick(Quick { row: (row % n + n - 1) % n }),
                (Key::Down, Short | Repeat) => app.screen = Screen::Quick(Quick { row: (row + 1) % n }),
                (Key::Left | Key::Right, Short | Repeat) if row < FM_ROWS => fm::option_change(app, row, if e.key == Key::Right { 1 } else { -1 }),
                (Key::Digit(0), Short) => to_advanced(app),
                (Key::Digit(d @ 1..=FM_ROWS), Short) => app.screen = Screen::Quick(Quick { row: d - 1 }),
                (Key::Digit(STATIONS_KEY), Short) => stations(app),
                (Key::Menu, Short) if row == FM_ROWS => stations(app),
                (Key::Menu, Short) if row > FM_ROWS => to_advanced(app),
                (Key::Menu, Short) => fm::option_change(app, row, 1),
                (Key::Exit, Short) => app.back(),
                _ => {}
            }
            return;
        }
        let item = QUICK[row as usize];
        match (e.key, e.press) {
            (Key::Up, Short | Repeat) => app.screen = Screen::Quick(Quick { row: past_gone((row + 9) % 10, 9) }),
            (Key::Down, Short | Repeat) => app.screen = Screen::Quick(Quick { row: past_gone((row + 1) % 10, 1) }),
            (Key::Digit(0), Short) => to_advanced(app),
            (Key::Digit(9), Short) if crate::NO_BSAVE => {} // the RM-08: no 9 Battery Save
            (Key::Digit(d), Short) => app.screen = Screen::Quick(Quick { row: d - 1 }), // MENU-5
            (Key::Menu, Short) => match item {
                Item::Advanced => to_advanced(app),
                // TSRCH-16: a tone hint: OK uses the heard tone for RX, then asks about TX.
                Item::Tones if heard(app) != 0 => {
                    let (a, t) = (app.active, heard(app));
                    super::probe::set_tone(app, a, t, false);
                    super::confirm::ask(app, super::confirm::Ask::ToneTx(t));
                }
                // MENU 8: save the VFO as a channel, or edit the channel.
                Item::Channel if app.slots[app.active as usize].on_channel() => app.open(Dest::ChannelEdit),
                Item::Channel => app.open(Dest::SaveChannel),
                // VFO-26: on Split, OK types its TX frequency at once, as its toast says
                Item::Offset if app.slot(app.active).cfg().split => super::value::split_entry(app),
                _ => app.open(Dest::value(item)), // MENU-17
            },
            (Key::Hash, Short) => app.reset(item), // MENU-18
            (Key::Star, Short) => app.do_undo(),   // MENU-22
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        if bcast(app) {
            if self.row < FM_ROWS {
                fm::option_change(app, self.row, d);
            }
            return;
        }
        app.change(QUICK[self.row as usize % QUICK.len()], d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if bcast(app) {
            return if self.row == 0 || self.row >= FM_ROWS {
                hints!(UD "Move", "OK" "Open", "BACK" "Back")
            } else {
                hints!(UD "Move", "Knob" "Change", "BACK" "Back")
            };
        }
        if app.undo.is_some() {
            hints!("Knob" "Change", "*" "Undo", "BACK" "Back")
        } else if self.row == 9 {
            hints!(UD "Move", "OK" "Open", "BACK" "Back")
        } else if QUICK[self.row as usize] == Item::Tones && heard(app) != 0 {
            hints!(UD "Move", "OK" "Use heard", "BACK" "Back")
        } else {
            hints!(UD "Move", "Knob" "Change", "BACK" "Back")
        }
    }
}

/// A row's value as drawn (the UI readback reads it too, LINK-19).
pub(crate) fn row_value(app: &App, item: Item) -> Buf<32> {
    let mut v = Buf::<32>::new();
    let mut t = Buf::<16>::new();
    app.item_text(item, true, &mut t);
    v.set(t.as_bytes());
    if item == Item::Tones && heard(app) != 0 {
        // TSRCH-16: "heard 88.5" (decision 372: the set tone beside it no longer fit at 14 px; the help line says
        // OK uses it)
        let mut h = Buf::<24>::new();
        super::shared::heard_text(heard(app), app.slot(app.active).cfg().rx_tone, &mut h);
        v.set(b"heard");
        v.push(&h.as_bytes()[5..]);
    }
    v
}

/// The active slot is in the broadcast band: quick settings are FM's (the readback says so).
pub(crate) fn fm_rows(app: &App) -> bool {
    bcast(app)
}

/// FM's rows on a broadcast slot (BCR-28), then "5 Saved stations" (BCR-31) and "0 More".
const FM_ROWS: u8 = fm::OPTIONS.len() as u8;
const STATIONS_KEY: u8 = FM_ROWS + 1;

/// The active slot is in the broadcast band: quick settings are FM's.
fn bcast(app: &App) -> bool {
    app.in_bcast_band(app.active)
}

/// The row the RM-08 has no setting for: 9 Battery Save (it has no receiver sleep, `crate::NO_BSAVE`).
const GONE: u8 = 8;

/// ▲▼ landing on the missing row (the RM-08's 9) step on past it, `d` the step (1 down, 9 up).
#[inline(always)] // a constant on the RT-950: nothing of it there
fn past_gone(r: u8, d: u8) -> u8 {
    if crate::NO_BSAVE && r == GONE {
        (r + d) % 10
    } else {
        r
    }
}

/// The active slot's tone hint (TSRCH-16), 0 none.
fn heard(app: &App) -> u16 {
    app.heard[app.active as usize]
}

/// MENU 0 from quick settings: advanced settings, one level down (BACK returns here, MENU-24).
fn to_advanced(app: &mut App) {
    app.push_back();
    app.screen = Screen::Advanced(Advanced { row: 0, from_quick: true });
}
