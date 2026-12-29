//! The value editor, "a bigger editor" (OK on a quick settings row or an edit grid cell; manual chapters 11
//! and 12, MENU-16 to MENU-22, SQL-7; MenuEdit mock-up). The setting's value large between ‹ ›, its default and
//! whose it is; squelch adds its ten levels and the live signal against the opening point, other settings
//! their list of values. The knob or ◀▶ change it live (▲▼ too on the RM-08, which has no ◀▶), digits type a
//! squelch level, # is the default, OK keeps, BACK puts the old value back (MENU-20), PTT keeps it and
//! transmits. Under the box, the next quick rows, as in the mock-up.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::Item;
use crate::{App, MENU_TIMEOUT_MS};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("value");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Value {
    pub item: Item,
    /// The value when it opened (BACK restores it).
    pub old: i32,
}

impl Value {
    pub fn new(item: Item, app: &App) -> Self {
        Value { item, old: cur(app, item).0 }
    }
}

/// The setting's value index on the active slot (or radio-wide), and how many values it has.
/// VFO-16: Split's TX frequency typed (entry, prefilled with today's); its OK or BACK returns. OK on Split opens it
/// from the value editor and the quick list alike (VFO-26: the toast says "OK sets the TX frequency").
pub(crate) fn split_entry(app: &mut App) {
    let tx = app.slot(app.active).cfg().offset.max(0) as ferrite_core::freq::Freq10;
    app.open(super::nav::Dest::Entry(0));
    app.screen = crate::Screen::Entry(super::entry::Entry::with_freq(super::entry::EntryFor::SplitTx, tx));
}

pub(crate) fn cur(app: &App, item: Item) -> (i32, i32) {
    match item {
        Item::Watch => (app.watch as i32, 3),
        Item::BatterySave => (app.bsave as i32, 4),
        _ => item.get(app.slots[app.active as usize].cfg()),
    }
}

/// Value i of the setting, as text (long form).
pub(crate) fn text_of(app: &App, item: Item, i: i32, b: &mut Buf<16>) {
    b.clear();
    match item {
        Item::Watch => b.set(WATCH_TEXT[i as usize % 3].as_bytes()),
        Item::BatterySave if crate::NO_BSAVE || i == 0 => b.set(b"Off"),
        Item::BatterySave => {
            let _ = uwrite!(b, "Level {}", i);
        }
        Item::Offset if i == 3 => b.set(b"Split"), // VFO-16: its TX frequency is typed (OK)
        _ => {
            let mut c = *app.slots[app.active as usize].cfg();
            let shift = crate::slot::shift_at(app.slots[app.active as usize].freq(), app.set.region());
            item.set(&mut c, i, shift);
            item.text(&c, true, b);
        }
    }
}

/// VFO-26.6: under the Offset editor's value, where that choice transmits ("TX 147.120").
fn tx_line(app: &App, i: i32, b: &mut Buf<24>) {
    let s = &app.slots[app.active as usize];
    let mut c = *s.cfg();
    let shift = crate::slot::shift_at(s.freq(), app.set.region());
    Item::Offset.set(&mut c, i, shift);
    b.set(b"TX ");
    b.push(w::freq3(c.tx_of(s.freq())).as_bytes());
}

/// VFO-4.1: what the Mode editor shows after the mode's name: its channel width, or what it is for.
pub(crate) fn mode_width(name: &[u8]) -> &'static str {
    match name {
        b"FM" => " \u{b7} 25 kHz",
        b"NFM" => " \u{b7} 12.5 kHz",
        b"WFM" => " \u{b7} broadcast",
        b"NAM" => " \u{b7} 8.33 kHz", // VFO-4.1, VFO-4.2: the narrow filter, for 8.33 kHz channels
        _ => "",
    }
}

impl View for Value {
    fn name(self) -> &'static str {
        "Value editor"
    }

    fn mockup(self) -> Option<&'static str> {
        (self.item == Item::Squelch).then_some("MenuEdit.png")
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(super::bar_title(self.item.label().as_bytes()));
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS) // MENU-28
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let item = self.item;
        match (e.key, e.press) {
            // MENU-17 on a radio with no ◀▶: ▲▼ go up and down the values as listed; squelch is a level, ▲ is up (SQL-11)
            (Key::Up | Key::Down, Short | Repeat) if crate::UD_ONLY => {
                self.knob(app, if (e.key == Key::Up) == (item == Item::Squelch) { 1 } else { -1 }, store)
            }
            (Key::Digit(d), Short) if item == Item::Squelch => app.change(item, d as i32 + 1 - cur(app, item).0), // MENU-17: level d (index d + 1)
            (Key::Hash, Short) => app.reset(item), // MENU-18
            (Key::Star, Short) => app.do_undo(),   // MENU-22
            // VFO-16: OK on Split sets its TX frequency (entry, prefilled); entry's OK or BACK returns here.
            (Key::Menu, Short) if item == Item::Offset && app.slot(app.active).cfg().split => split_entry(app),
            (Key::Menu, Short) => app.back(), // MENU-20: OK keeps
            (Key::Exit, Short) => {
                // MENU-20: BACK restores the old value
                let now = cur(app, item).0;
                if now != self.old {
                    app.change(item, self.old - now);
                    app.undo = None;
                }
                app.back();
            }
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        app.change(self.item, d);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx)
    }

    fn hints(self, app: &App) -> Hints {
        // Four pairs don't fit at 12 px (see edit.rs); # Default still works.
        if app.undo.is_some() && cur(app, self.item).0 == self.old {
            hints!("Knob" "Change", "*" "Undo", "BACK" "Back")
        } else {
            hints!("Knob" "Change", "OK" "Keep", "BACK" "Undo")
        }
    }
}
