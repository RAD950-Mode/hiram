//! The window's Radio and View menus (macOS menu bar): the simulator's event keys and its drawing tools, to click
//! instead of remembering the keys (the keys still work; each item names its key).

use crate::macmenu::{Item, MacMenu};
use ferrite_sim::simcore::Event;

/// The Radio menu: what the radio (or the world) would report, in groups (None: a separator).
const RADIO: &[Option<(&str, Event)>] = &[
    Some(("APRS Message Arrives (M)", Event::Message)),
    Some(("Weather Alert on Slot C (N)", Event::Alert)),
    Some(("Beacon: an Automatic Transmit (B)", Event::Beacon)),
    Some(("Station With Another Tone (T)", Event::ToneHint)),
    Some(("Broadcast FM on the Active Slot (R)", Event::FmStation)),
    Some(("Hidden Transmitter to Hunt (H)", Event::FoxHunt)),
    None,
    Some(("GPS: Off, Searching, Fix (F5)", Event::Gps)),
    Some(("Bluetooth On/Off (F6)", Event::Bluetooth)),
    Some(("Battery: Normal, Low, Cut-off (F7)", Event::Battery)),
    Some(("Empty Battery (F9)", Event::EmptyBattery)),
    Some(("Speaker Mic In/Out (K)", Event::SpeakerMic)),
    None,
    Some(("Crossband Repeater (X)", Event::Crossband)),
    Some(("Next Home Layout (L)", Event::Layout)),
    Some(("LED Demo: Screen Off (D)", Event::ScreenOff)),
    None,
    Some(("Unknown SSB Patch at Boot (F10)", Event::SsbPatch)),
    Some(("Write From a New Device (F11)", Event::LinkWrite)),
    None,
    Some(("Power Switch (F8)", Event::PowerSwitch)),
];

/// Menu ids: the Radio menu's from here (its index in [`RADIO`]), the View menu's after; the Terminal menu's are
/// below 100.
const RADIO_ID: usize = 100;
const BT_LINK: usize = 150;
const FLASH: usize = 200;
const OVERLAY: usize = 201;
const SHOT: usize = 202;

pub enum Action {
    Event(Event),
    /// The Bluetooth link for a phone (window.rs `BT_PORT`), on or off.
    BluetoothLink,
    /// F2: flash each region as it is redrawn.
    Flash,
    /// F3: the screen's mock-up over it.
    Overlay,
    /// F12, then shown in Finder.
    Screenshot,
}

pub struct SimMenus {
    flash_item: Option<Item>,
    overlay_item: Option<Item>,
    bt_item: Option<Item>,
    shown: (bool, bool, bool),
}

impl SimMenus {
    /// Adds Radio and View to the menu bar.
    pub fn new() -> SimMenus {
        let mut radio = MacMenu::new("Radio");
        let bt_item = Some(radio.item(&bt_title(false), BT_LINK, true));
        radio.separator();
        for (i, item) in RADIO.iter().enumerate() {
            match item {
                Some((name, _)) => {
                    radio.item(name, RADIO_ID + i, true);
                }
                None => radio.separator(),
            }
        }
        radio.add_to_bar();
        let mut view = MacMenu::new("View");
        let flash_item = Some(view.item(&flash_title(false), FLASH, true));
        let overlay_item = Some(view.item(&overlay_title(false), OVERLAY, true));
        view.separator();
        view.item("Save Screenshot (F12)", SHOT, true);
        view.add_to_bar();
        SimMenus { flash_item, overlay_item, bt_item, shown: (false, false, false) }
    }

    /// What a chosen item does, or None: not one of these menus' (the Terminal menu's).
    pub fn action(&self, id: usize) -> Option<Action> {
        Some(match id {
            FLASH => Action::Flash,
            OVERLAY => Action::Overlay,
            SHOT => Action::Screenshot,
            BT_LINK => Action::BluetoothLink,
            _ => Action::Event(RADIO.get(id.checked_sub(RADIO_ID)?).copied().flatten()?.1),
        })
    }

    /// The View items say what choosing them does now (F2 and F3 switch them too).
    pub fn sync(&mut self, flash: bool, overlay: bool, bt: bool) {
        if self.shown.2 != bt {
            if let Some(item) = self.bt_item {
                item.set_title(&bt_title(bt));
            }
        }
        if self.shown.0 != flash {
            if let Some(item) = self.flash_item {
                item.set_title(&flash_title(flash));
            }
        }
        if self.shown.1 != overlay {
            if let Some(item) = self.overlay_item {
                item.set_title(&overlay_title(overlay));
            }
        }
        self.shown = (flash, overlay, bt);
    }
}

fn bt_title(on: bool) -> String {
    if on {
        format!("Turn Off Bluetooth Link for a Phone (port {})", crate::window::BT_PORT)
    } else {
        "Turn On Bluetooth Link for a Phone".into()
    }
}

fn flash_title(on: bool) -> String {
    format!("{} Redraw Flash (F2)", if on { "Hide" } else { "Show" })
}

fn overlay_title(on: bool) -> String {
    format!("{} Mock-up Overlay (F3)", if on { "Hide" } else { "Show" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_finds_its_action() {
        let m = SimMenus { flash_item: None, overlay_item: None, bt_item: None, shown: (false, false, false) };
        for (i, item) in RADIO.iter().enumerate() {
            match (item, m.action(RADIO_ID + i)) {
                (Some((_, e)), Some(Action::Event(got))) => assert_eq!(*e, got),
                (None, None) => {}
                _ => panic!("item {i}"),
            }
        }
        // the Terminal menu's ids are left to it
        assert!((1..=7).all(|id| m.action(id).is_none()));
        assert!(matches!(m.action(SHOT), Some(Action::Screenshot)));
        assert!(matches!(m.action(BT_LINK), Some(Action::BluetoothLink)));
    }
}
