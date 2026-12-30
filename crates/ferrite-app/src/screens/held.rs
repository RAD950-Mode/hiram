//! What a page acts on, kept by what it is and not by its row. The options, the questions, the editors and the text
//! entries over a list act on the item picked in it, and the list can move under them: Console or Pocket add or delete
//! one, a fix sorts Nearby again, a scan ends on another channel. [`follow`] keeps the row on the item picked (each tick,
//! and before each key); an item that has gone closes what acts on it, with a toast. A plain list isn't followed: what is
//! lit is what OK takes.

use super::acars::Acars;
use super::browse::{self, Browse};
use super::confirm::{Ask, Confirm};
use super::entry::{Entry, EntryFor, FreqSet};
use super::gps::{Gps, Page as GpsPage};
use super::lists::Cursor;
use super::opts::{Of, Options};
use super::scanlists::{Page, ScanLists};
use super::shared::*;
use super::text::{Text, TextFor};
use super::zones::Zones;
use super::Screen;
use crate::chan::ChannelStore;
use crate::data::Data;
use crate::App;

/// The item acted on: its list, its row there, what it is (a hash), and the list's length and version then.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Held {
    list: u8,
    sel: u16,
    n: u16,
    id: u32,
    ver: u32,
}

impl Held {
    pub(crate) const NONE: Held = Held { list: 0, sel: 0, n: 0, id: 0, ver: 0 };
}

const SLOT: u8 = 1;
const CONTACTS: u8 = 2;
const WAYPOINTS: u8 = 3;
const PRESETS: u8 = 4;
const BOOK: u8 = 5;
/// One just asked for, not written yet (the radio's store writes later): opened when it is there. `n`: how many before it.
const NEW_PRESET: u8 = 6;
const NEW_ZONE: u8 = 7;
const ACARS: u8 = 8;
/// The channel browser's lists: this and the view.
const BROWSE: u8 = 16;

/// How far from its old row an item is looked for.
const FAR: u16 = 128;

/// Where the item is now.
enum Now {
    Same,
    At(u16),
    Gone,
}

impl Held {
    /// The item at `sel` of a list of `n`, held from now; or where the one held has gone. `id` says what each is.
    fn step(&mut self, list: u8, sel: u16, n: u16, ver: u32, id: &dyn Fn(u16) -> Option<u32>) -> Now {
        let same = self.list == list && self.sel == sel;
        if same && self.ver == ver {
            return Now::Same;
        }
        let here = if sel < n { id(sel) } else { None };
        // (a range preset is changed in its place: as many as before, so none moved)
        if !same || here == Some(self.id) || list == PRESETS && self.n == n && here.is_some() {
            match here {
                Some(id) => *self = Held { list, sel, n, id, ver },
                None => *self = Held::NONE,
            }
            return Now::Same;
        }
        // the nearest first: one added or deleted moves it a row. Not past FAR: each row can be a flash read, and an item
        // moved further is taken as gone
        let find = |k: u16| [sel.checked_sub(k), sel.checked_add(k)].into_iter().flatten().find(|&i| i < n && id(i) == Some(self.id));
        match (0..=sel.max(n).min(FAR)).find_map(find) {
            Some(i) => {
                (self.sel, self.n, self.ver) = (i, n, ver);
                Now::At(i)
            }
            None => {
                *self = Held::NONE;
                Now::Gone
            }
        }
    }
}

/// The page that acts on a list's item: the list, its screen's place on the back stack (None: the screen up), and whether
/// the screen up is only there for the item (a question about it, its options, its name being typed).
fn acting(app: &App) -> Option<(Screen, Option<usize>, bool)> {
    let under = app.back.iter().rposition(|b| b.is_some());
    let list = |i: Option<usize>| i.and_then(|i| app.back[i]);
    let over = match app.screen {
        Screen::Options(Options { of: Of::Contacts, .. }) => matches!(list(under), Some(Screen::Contacts(_))),
        Screen::Options(Options { of: Of::Waypoints, .. }) => matches!(list(under), Some(Screen::Gps(_))),
        Screen::Confirm(Confirm { ask: Ask::DeletePreset(_), .. })
        | Screen::Text(Text { to: TextFor::Preset(_), .. })
        | Screen::Entry(Entry { to: EntryFor::Setting(FreqSet::RangeStart(_) | FreqSet::RangeEnd(_)), .. }) => matches!(list(under), Some(Screen::ScanLists(_))),
        _ => false,
    };
    if over {
        return Some((list(under)?, under, true));
    }
    let acts = |s: &Screen| match s {
        Screen::Gps(g) => g.page == GpsPage::Go,
        Screen::ScanLists(s) => matches!(s.page, Page::Edit(_)),
        Screen::Browse(b) => b.acting(),
        // (ACARS-7: the message being read)
        Screen::Acars(a) => a.detail,
        _ => false,
    };
    if acts(&app.screen) {
        return Some((app.screen, None, false));
    }
    let i = app.back.iter().rposition(|b| b.as_ref().is_some_and(acts))?;
    Some((app.back[i]?, Some(i), false))
}

/// The screen up acts on the active slot's channel (or its VFO).
fn on_slot(app: &App) -> bool {
    match app.screen {
        Screen::Value(_) | Screen::Tones(_) | Screen::Confirm(Confirm { ask: Ask::ToneTx(_) | Ask::CopyToVfo, .. }) | Screen::Text(Text { to: TextFor::ChannelName, .. }) => true,
        Screen::Entry(e) => matches!(e.to, EntryFor::SplitTx | EntryFor::OffsetAmount) || e.to == EntryFor::ChannelFreq && super::chedit::open_editor(app).is_none_or(|c| c.num.is_none()),
        _ => false,
    }
}

/// The active slot, and the channel it is on.
fn slot_id(app: &App) -> u32 {
    let s = &app.slots[app.active as usize];
    s.ch.filter(|_| s.on_channel()).map_or(u32::MAX, |c| c.num as u32) ^ (app.active as u32) << 24
}

pub(crate) fn call_id(c: &[u8]) -> u32 {
    Mix::new().b(c).get()
}

fn waypoint_id(d: &dyn Data, i: u16) -> Option<u32> {
    d.waypoint(i).map(|w| Mix::new().b(w.name.as_bytes()).h(&w.pos.lat).h(&w.pos.lon).get())
}

fn preset_id(d: &dyn Data, i: u16) -> Option<u32> {
    d.preset(i as u8).map(|p| Mix::new().b(p.name.as_bytes()).h(&p.start).h(&p.end).h(&p.step).h(&p.mode).h(&p.resume).get())
}

/// See the module's text. Called each tick, and before each key, knob step and drawing. True: the item has gone and what
/// was up for it has closed, so the key coming isn't for what shows now.
#[inline(never)]
pub(crate) fn follow(app: &mut App, store: &impl ChannelStore) -> bool {
    if matches!(app.held.list, NEW_PRESET | NEW_ZONE) {
        made(app, store);
        return false;
    }
    if on_slot(app) {
        let id = slot_id(app);
        if app.held.list != SLOT {
            app.held = Held { list: SLOT, id, ..Held::NONE };
        } else if app.held.id != id {
            app.held = Held::NONE;
            app.back();
            closed(app, b"Slot", b"changed channel");
            return true;
        }
        return false;
    }
    let Some((list, at, over)) = acting(app) else {
        if app.held.list != BOOK || !matches!(app.screen, Screen::Compose(_)) {
            app.held = Held::NONE;
        }
        return false;
    };
    let d = store.data();
    let ver = d.version();
    let mut h = app.held;
    let now = match list {
        Screen::Contacts(c) => h.step(CONTACTS, c.cur.sel, d.contacts(), ver, &|i| d.contact(i).map(|c| call_id(c.call.as_bytes()))),
        Screen::Gps(g) => h.step(WAYPOINTS, g.cur.sel, d.waypoints(), ver, &|i| waypoint_id(d, i)),
        Screen::ScanLists(s) => {
            let n = if h.list == PRESETS && h.ver == ver { h.n } else { d.presets() as u16 };
            h.step(PRESETS, s.cur.sel, n, ver, &|i| preset_id(d, i))
        }
        Screen::Acars(a) => {
            let Some(l) = d.acars() else { return false };
            h.step(ACARS, a.cur.sel, l.len(), l.version(), &|i| l.get(i, &mut []).map(|(m, _)| m.seq as u32))
        }
        Screen::Browse(b) => {
            let ver = Mix::new().h(&store.chan_version()).h(&(if b.nearby() { ver } else { 0 })).get();
            // (the view isn't made up for nothing: nor under a stored channel's editor, which has its number (EDIT-8). Each
            // edit changes the records, and some views look through them all: the row is found again on the way back)
            let editor = super::chedit::open_editor(app).filter(|_| at.is_some()).and_then(|e| e.num);
            if h.list == BROWSE + b.view && h.sel == b.cur.sel && (h.ver == ver || editor.is_some()) {
                h.id = editor.map_or(h.id, |n| n as u32); // (given another number there: that one)
                Now::Same
            } else {
                browse::held(b, app, store, |sel, n, id| h.step(BROWSE + b.view, sel, n, ver, id))
            }
        }
        _ => Now::Same,
    };
    app.held = h;
    let (what, list): (&[u8], _) = match (now, list) {
        (Now::Same, _) => return false,
        (Now::At(i), s) => {
            put(app, at, moved(s, i));
            // the questions and entries that carry the row
            match &mut app.screen {
                Screen::Confirm(Confirm { ask: Ask::DeletePreset(p), .. })
                | Screen::Text(Text { to: TextFor::Preset(p), .. })
                | Screen::Entry(Entry { to: EntryFor::Setting(FreqSet::RangeStart(p) | FreqSet::RangeEnd(p)), .. }) => *p = i as u8,
                _ => {}
            }
            return false;
        }
        (Now::Gone, Screen::Contacts(c)) => (b"Contact", Screen::Contacts(super::contacts::Contacts { cur: within(c.cur, d.contacts()) })),
        (Now::Gone, Screen::Gps(g)) => (b"Waypoint", Screen::Gps(Gps { page: GpsPage::Waypoints, cur: within(g.cur, d.waypoints()) })),
        (Now::Gone, Screen::ScanLists(s)) => (b"Range", Screen::ScanLists(ScanLists { page: Page::Presets, cur: within(s.cur, d.presets() as u16) })),
        (Now::Gone, Screen::Acars(a)) => (b"Message", Screen::Acars(Acars { detail: false, line: 0, cur: within(a.cur, d.acars().map_or(0, |l| l.len())), ..a })),
        (Now::Gone, Screen::Browse(b)) => (b"Channel", Screen::Browse(browse::after_delete(b, store, app))),
        _ => return false,
    };
    put(app, at, list);
    if over {
        app.back();
    }
    if over || at.is_none() {
        closed(app, what, b"left the list");
        return true;
    }
    false
}

/// A page closed on its own: a key still held was for that page, not for what shows now.
fn closed(app: &mut App, what: &[u8], why: &[u8]) {
    app.keys.kill(None);
    app.show_toast(what, why, false);
}

fn put(app: &mut App, at: Option<usize>, s: Screen) {
    match at {
        Some(i) => app.back[i] = Some(s),
        None => app.screen = s,
    }
}

fn within(c: Cursor, n: u16) -> Cursor {
    let sel = c.sel.min(n.saturating_sub(1));
    Cursor { sel, top: c.top.min(sel) }
}

/// The list's screen with its item at `i`.
fn moved(mut s: Screen, i: u16) -> Screen {
    match &mut s {
        Screen::Contacts(super::contacts::Contacts { cur }) | Screen::Gps(Gps { cur, .. }) | Screen::ScanLists(ScanLists { cur, .. }) | Screen::Acars(Acars { cur, .. }) => *cur = cur.follow_to(i),
        // (moving and renumbering keep what is picked in `top`)
        Screen::Browse(Browse { cur, .. }) => cur.sel = i,
        _ => {}
    }
    s
}

/// A range preset (or a zone) was asked for with `n` there before it: opened when it is written.
pub(crate) fn wait_new(app: &mut App, zone: bool, n: u16, store: &impl ChannelStore) {
    app.held = Held { list: if zone { NEW_ZONE } else { NEW_PRESET }, n, ver: store.data().version().wrapping_sub(1), ..Held::NONE };
    made(app, store);
}

fn made(app: &mut App, store: &impl ChannelStore) {
    let (d, h) = (store.data(), app.held);
    let ver = d.version();
    match app.screen {
        Screen::ScanLists(s) if h.list == NEW_PRESET && s.page == Page::Presets => {
            app.held.ver = ver;
            if h.ver == ver || d.presets() as u16 <= h.n {
                return;
            }
            // it takes the first place free, not the last
            let n = d.presets();
            let i = (0..n).rev().find(|&i| d.preset(i).is_some_and(|p| p.is_new())).unwrap_or(n - 1);
            let cur = Cursor { sel: i as u16, top: s.cur.top }.shown(n as u16, super::lists::ROWS2, &|_| true);
            app.screen = Screen::ScanLists(ScanLists { page: Page::Edit(0), cur });
        }
        Screen::Zones(z) if h.list == NEW_ZONE && z.mode == 0 => {
            if store.zones() <= h.n {
                return;
            }
            app.screen = Screen::Zones(Zones::on(h.n, z, app, store));
        }
        _ => {}
    }
    app.held = Held::NONE;
}

/// Compose's address book (APRS-38): the row of the station picked at `sel`, wherever a packet or a contact has moved it.
/// By the counts and the newest station, which are in RAM: the book is some hundred reads to make.
pub(crate) fn book_row(app: &mut App, d: &dyn Data, sel: u16) -> u16 {
    let first = d.station_ram(0).map_or(0, |s| call_id(s.call.as_bytes()));
    let ver = Mix::new().h(&d.contacts()).h(&d.messages()).h(&d.stations()).h(&first).get();
    if (app.held.list, app.held.sel, app.held.ver) == (BOOK, sel, ver) {
        return sel;
    }
    let b = super::contacts::Book::new(d);
    match app.held.step(BOOK, sel, b.len(), ver, &|i| b.row(d, i).map(|r| call_id(r.1.as_bytes()))) {
        Now::At(i) => i,
        _ => sel,
    }
}
