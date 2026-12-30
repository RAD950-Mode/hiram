//! The channel editor (edit in place on a channel: hold SLOT on a channel, MENU 8, end of Add repeater; manual
//! chapters 6 and 10, EDIT-1 to EDIT-7, CHAN-5, CHAN-18; HomeEditCh mock-up). Zone, name and frequency at the
//! top, twelve settings in a 3 x 4 grid under them. Arrows pick, the knob changes at once and the channel is
//! saved (EDIT-4); changing zone or number moves the channel (EDIT-5), and Home makes it the one home channel
//! (CHAN-18). OK on the name types it (A7), on the frequency types it (A1), on a setting opens its bigger
//! editor (A5, A6).
//!
//! The same editor edits a stored channel no slot is on (EDIT-8): an HF memory, which a slot can't sit on below 18 MHz.

use super::entry::{Entry, EntryFor};
use super::nav::Dest;
use super::text::TextFor;
use super::{Cx, Hints, View};
use crate::chan::{Channel, ChannelStore, FLAG_APRS, FLAG_RX_ONLY, MAX_CHANNELS};
use crate::chfield::{ChField, Ctx, Op};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::Item;
use crate::{App, Screen, EDIT_IDLE_MS};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChEdit {
    /// 0 zone, 1 name, 2 frequency, 3-14 the grid row by row.
    pub cell: u8,
    /// EDIT-8: the stored channel edited; None: the active slot's.
    pub num: Option<u16>,
}

impl ChEdit {
    /// The active slot's channel.
    pub const fn slot(cell: u8) -> Self {
        ChEdit { cell, num: None }
    }

    /// A stored channel, its slots (if any) following (EDIT-8).
    pub(crate) const fn stored(num: u16) -> Self {
        ChEdit { cell: 0, num: Some(num) }
    }

    /// The channel edited, as last changed.
    pub(crate) fn channel(self, app: &App, store: &impl ChannelStore) -> Option<Channel> {
        match self.num {
            Some(n) => app.latest(n, store),
            None => app.slots[app.active as usize].ch,
        }
    }

    /// Why a setting is greyed on the channel edited (EDIT-7): a stored one is no slot's, so only its own flags count.
    pub(crate) fn greyed(self, app: &App, it: Item, ch: &Channel) -> Option<&'static str> {
        match self.num {
            None => app.greyed(it),
            Some(_) => (it == Item::Power && ch.flags & FLAG_RX_ONLY != 0).then_some(crate::chfield::Refusal::RxOnly.why()),
        }
    }
}

/// The editor a screen up now was opened from, or the one up (TERM-17).
pub(crate) fn open_editor(app: &App) -> Option<ChEdit> {
    let ed = |s: &Screen| if let Screen::ChEdit(e) = s { Some(*e) } else { None };
    match app.screen {
        Screen::Value(_) | Screen::Tones(_) | Screen::Text(_) | Screen::Entry(_) => app.back.iter().rev().flatten().find_map(ed),
        s => ed(&s),
    }
}

/// EDIT-8: the stored channel `old` becomes `c` (another number moves it): saved, the slots on it and the home channel
/// following.
pub(crate) fn put_stored(app: &mut App, old: &Channel, c: Channel) {
    if c == *old {
        return;
    }
    if app.set.home_ch == Some(old.num) {
        app.set.home_ch = Some(c.num); // CHAN-18
    }
    for s in app.slots.iter_mut() {
        if let Some(o) = s.ch.as_mut().filter(|o| o.num == old.num) {
            o.num = c.num; // the slot goes on with the channel, as EDIT-5's
        }
    }
    app.put_channel_from(c, (c.num != old.num).then_some(old.num));
}

/// A cell: a channel field ([`crate::chfield`]: its steps, text and checks), or the number (moves the channel to
/// the next free one: the editor's own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    F(ChField),
    Number,
}

/// The twelve settings (EDIT-2; chapter 10's list), row by row.
const CELLS: [Cell; 12] = [
    Cell::F(ChField::It(Item::Mode)),
    Cell::F(ChField::It(Item::RxTone)),
    Cell::F(ChField::It(Item::Tones)),
    Cell::F(ChField::It(Item::Offset)),
    Cell::F(ChField::It(Item::Power)),
    Cell::F(ChField::It(Item::Squelch)),
    Cell::F(ChField::It(Item::BusyLock)),
    Cell::F(ChField::Scan),
    Cell::F(ChField::Flag(FLAG_APRS)),
    Cell::F(ChField::Flag(FLAG_RX_ONLY)),
    Cell::Number,
    Cell::F(ChField::Home),
];

const ZONE: u8 = 0;
const NAME: u8 = 1;
const FREQ: u8 = 2;
const GRID0: u8 = 3;
/// The Offset cell (shift and offset), where hold 7 and 8 open the editor on a channel.
#[cfg(test)]
pub(crate) const OFFSET_CELL: u8 = GRID0 + 3;
/// Grid geometry: 3 columns of 72 at 77 apart, 4 rows of 29 at 34 apart (HomeEditCh).
const GX: i32 = 7;

impl Cell {
    fn label(self) -> &'static str {
        match self {
            Cell::F(f) => f.label(false),
            Cell::Number => "Number",
        }
    }
}

/// Changes the active slot's channel (keeping undo), moves the slot with it and saves it (EDIT-4, EDIT-5).
/// One body for its six callers.
#[inline(never)]
pub(crate) fn edit(app: &mut App, f: &mut dyn FnMut(&mut Channel)) {
    let a = app.active;
    let Some(old) = app.slots[a as usize].ch.filter(|_| app.slots[a as usize].on_channel()) else { return };
    app.keep_undo();
    let mut c = old;
    f(&mut c);
    if c == old {
        return;
    }
    if app.set.home_ch == Some(old.num) {
        app.set.home_ch = Some(c.num); // CHAN-18: renumbering carries it
    }
    let s = &mut app.slots[a as usize];
    (s.ch, s.zone) = (Some(c), c.zone);
    app.undo_follows(c.num);
    // CHAN-4: the Radio task refuses a receive-only channel itself too: RX only turned off here, it went on refusing PTT
    if c.rx != old.rx || (c.flags ^ old.flags) & FLAG_RX_ONLY != 0 {
        app.send_slot(a);
    }
    app.save_channel(a, (c.num != old.num).then_some(old.num));
}

/// A field's change through its rules ([`crate::chfield`]): kept and saved (EDIT-4), Home set (CHAN-18), or the
/// refusal as a toast.
fn apply(e: ChEdit, app: &mut App, store: &impl ChannelStore, f: ChField, op: Op) {
    let Some(old) = e.channel(app, store) else { return };
    let mut c = old;
    let mut home = app.set.home_ch;
    let num = c.num;
    if let Err(r) = f.change(&mut c, &mut home, op, Ctx { hf: e.num.is_some(), zones: store.zones(), region: app.set.region(), room: &|z| store.zone_room(z, num) }) {
        return app.refusal_toast(r);
    }
    if e.num.is_some() {
        app.set.home_ch = home;
        return put_stored(app, &old, c);
    }
    if home != app.set.home_ch {
        set_home(app, home.is_some());
    }
    let moved = app.slots[app.active as usize].ch.is_some_and(|o| o.zone != c.zone);
    edit(app, &mut |x| *x = c);
    if moved {
        place(app, store);
    }
}

/// Where the channel now sits in its zone (by number, CHAN-10), counting the others in the store.
fn place(app: &mut App, store: &impl ChannelStore) {
    let a = app.active as usize;
    if let Some(c) = app.slots[a].ch {
        store.slot_zones(app.slots.each_ref().map(|s| s.zone)); // the new zone's list first, which answers this too
        let pos = (0..store.zone_len(c.zone)).filter_map(|i| store.zone_at(c.zone, i)).take_while(|o| o.num < c.num).count();
        app.slots[a].pos = pos as u16;
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("chedit");
pub(crate) use layout::{GCOLS};

impl View for ChEdit {
    /// KEY-19: ◀▶ move across the edit grid; elsewhere they are the knob.
    fn own_arrows(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Channel editor"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("HomeEditCh.png")
    }

    fn title(self, app: &App, b: &mut Buf<10>) {
        // EDIT-1; EDIT-8: no slot's, an HF memory
        let _ = if self.num.is_some() { uwrite!(b, "EDIT") } else { uwrite!(b, "EDIT {}", w::LETTERS[app.active as usize] as char) };
    }

    fn timeout(self) -> Option<u32> {
        Some(EDIT_IDLE_MS) // EDIT-6
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        if self.num.is_none() && !app.slots[app.active as usize].on_channel() {
            return app.go_home();
        }
        if self.channel(app, store).is_none() {
            return app.back(); // EDIT-8: gone from the store meanwhile
        }
        let cell = self.cell;
        let to = |c: u8| Screen::ChEdit(ChEdit { cell: c, ..self });
        // the grid as drawn: three across on the RT-950, four on a landscape screen
        const GC: u8 = GCOLS as u8;
        let (r, col) = if cell >= GRID0 { ((cell - GRID0) / GC, (cell - GRID0) % GC) } else { (0, 0) };
        match (e.key, e.press) {
            (Key::Up, Short | Repeat) => {
                app.screen = to(match cell {
                    ZONE => ZONE,
                    NAME | FREQ => cell - 1,
                    _ if r == 0 => FREQ,
                    _ => cell - GC,
                })
            }
            (Key::Down, Short | Repeat) => {
                app.screen = to(match cell {
                    ZONE | NAME => cell + 1,
                    FREQ => GRID0,
                    _ if r == CELLS.len() as u8 / GC - 1 => cell,
                    _ => cell + GC,
                })
            }
            (Key::Left, Short | Repeat) if cell >= GRID0 && col > 0 => app.screen = to(cell - 1),
            (Key::Right, Short | Repeat) if cell >= GRID0 && col < GC - 1 => app.screen = to(cell + 1),
            (Key::Left | Key::Right, Short | Repeat) if cell < GRID0 => self.knob(app, if e.key == Key::Right { 1 } else { -1 }, store),
            (Key::Exit | Key::Slot, Short) => app.back(), // EDIT-6: leaves the edit, one level back
            (Key::Star, Short) if self.num.is_none() => {
                app.do_undo();
                place(app, store);
            }
            (Key::Hash, Short) => match self.at() {
                // MENU-18: back to the default
                Some(Cell::F(ChField::It(i))) if self.num.is_none() => app.reset(i),
                Some(Cell::F(f)) => apply(self, app, store, f, Op::Reset),
                _ => {}
            },
            (Key::Menu, Short) => match cell {
                NAME => {
                    super::text::open(app, self.num.map_or(TextFor::ChannelName, TextFor::Channel), store);
                }
                FREQ => {
                    app.open(Dest::Entry(0));
                    app.screen = Screen::Entry(Entry::new(EntryFor::ChannelFreq, None));
                }
                _ => {
                    if let (Some(Cell::F(ChField::It(i))), None) = (self.at(), self.num) {
                        app.open(Dest::value(i)); // MENU-17
                    }
                }
            },
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let Some(ch) = self.channel(app, store) else { return };
        match self.at() {
            Some(Cell::F(ChField::It(i))) if self.num.is_none() => app.change(i, d), // the slot's setting, through the channel's rules
            Some(Cell::F(f)) => apply(self, app, store, f, Op::Step(d)),
            Some(Cell::Number) => {
                // The next free number that way (EDIT-5: renumbering moves the channel).
                let free = (1..MAX_CHANNELS as i32)
                    .map(|k| (ch.num as i32 + d.signum() * k).rem_euclid(MAX_CHANNELS as i32) as u16)
                    .find(|&n| store.get(n).is_none());
                if let (Some(n), Some(_)) = (free, self.num) {
                    put_stored(app, &ch, Channel { num: n, ..ch });
                    app.screen = Screen::ChEdit(ChEdit { num: free, ..self });
                } else if let Some(n) = free {
                    edit(app, &mut |c| c.num = n);
                    place(app, store);
                }
            }
            None => {}
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, app: &App) -> Hints {
        if app.undo.is_some() && self.num.is_none() {
            hints!("Knob" "Change", "*" "Undo", "BACK" "Done")
        } else if matches!(self.cell, NAME | FREQ) {
            hints!(ARROWS "Pick", "OK" "Type", "BACK" "Done")
        } else {
            hints!(ARROWS "Pick", "Knob" "Change", "BACK" "Done")
        }
    }
}

impl ChEdit {
    /// The focused cell: zone, name and frequency above the grid's.
    fn at(self) -> Option<Cell> {
        match self.cell {
            ZONE => Some(Cell::F(ChField::Zone)),
            NAME => Some(Cell::F(ChField::Name)),
            FREQ => Some(Cell::F(ChField::Rx)),
            c => CELLS.get((c - GRID0) as usize).copied(),
        }
    }
}

/// Home on or off for the active slot's channel: one home channel per radio (CHAN-17, CHAN-18).
fn set_home(app: &mut App, on: bool) {
    let Some(ch) = app.slots[app.active as usize].ch else { return };
    let is = app.set.home_ch == Some(ch.num);
    if on != is {
        app.keep_undo();
        app.set.home_ch = if on { Some(ch.num) } else { None };
    }
}
