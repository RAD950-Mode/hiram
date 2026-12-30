//! The channel browser (MENU 0 2 1; manual chapter 10, CHAN-10 to CHAN-15): pick a zone or a view (C8),
//! its channels (C9), and a channel's actions (C10: edit, rename, move, renumber, copy to slot, skip, delete).
//! Views are computed, never stored (CHAN-14): All by number, per band (Broadcast is the saved FM stations the
//! FM screen's OK opens, BCR-31), Recent from the event log, Nearby by distance from the GPS fix (CHAN-15: empty
//! without one). Channels are read from the store as rows are
//! drawn; the browser keeps only its position. HF mode's memories (HF-37) are a view of it too, on V/M there.
//!
//! Deleting asks first and names the channel (CHAN-13, MENU-23).

use super::lists::*;
use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::{Channel, ChannelStore, FLAG_HIDDEN, NO_ZONE, ZoneId};
use crate::data::Op;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::chan_label;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::keys::Key;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The views after the zones: All, five bands, Recent, Nearby.
const VIEWS: [&str; 9] = ["All", "2 m", "70 cm", "Air", "Marine", "Broadcast", "Recent", "Nearby", "HF memories"];
const V_ALL: u8 = 1;
/// The browser's `view` while picking one.
pub const PICKER: u8 = 255;
/// The band views: 2 to this.
const V_BANDS: u8 = 6;
pub(crate) const V_BROADCAST: u8 = 6;
const V_RECENT: u8 = 7;
const V_NEARBY: u8 = 8;
/// HF mode's memories (HF-37): every channel below 64 MHz. On V/M in HF mode, not in the picker.
const V_HF: u8 = 9;
use super::zones::{NearList, NEAR_MAX};
/// The band views' edges (CHAN-14: "2 m, 70 cm, air, marine"; BCR-31: broadcast FM, 76-108 MHz, the bands of every
/// region, BCR-21).
const BAND_VIEWS: [(Freq10, Freq10); 5] =
    [(mhz(144), mhz(148)), (mhz(420), mhz(450)), (mhz(108), mhz(137)), (mhz(156), mhz(163)), (mhz(76), mhz(108) + 1)];
/// Recent: up to ten channels (CHAN-25).
const RECENT_MAX: u16 = crate::chan::RECENT_MAX as u16;

/// The row actions (C10), in order.
const ACTIONS: [(&str, crate::text::Txt); 8] = [
    ("Edit", txt!("Its settings, in place on the active slot", rm08 = "Its settings, on the active slot")),
    ("Rename", txt!("Up to 16 characters", rm08 = "Up to 16 letters")),
    ("Move", txt!("To another zone, or none")),
    ("Renumber", txt!("Changes its place in its zone")),
    ("Copy to slot", txt!("The active slot goes to this channel", rm08 = "The active slot goes to it")),
    ("Skip", txt!("Left out of every scan")),
    ("Hide", txt!("Out of the lists; still there by number", rm08 = "Out of lists; kept by number")),
    ("Delete", txt!("Asks first")),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    List,
    /// The actions menu, its row.
    Actions(u8),
    /// Picking a zone to move to: it is kept in `cur.top` meanwhile (NO_ZONE: none), as [`Mode::Renumber`]'s
    /// number is, so the state stays small with 2-byte zone numbers (decision 333).
    Move,
    /// Picking a new number: it is kept in `cur.top` meanwhile (the list isn't shown), so the state stays
    /// eight bytes.
    Renumber,
}

crate::screens::shared::mix_variants!(Mode { List, Actions(n), Move, Renumber });

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Browse {
    /// [`PICKER`]: picking a view (C8); 0: a zone's channels; else 1 + an index into VIEWS.
    pub view: u8,
    pub zone: ZoneId,
    pub cur: Cursor,
    pub mode: Mode,
}

crate::screens::shared::mix_fields!(Browse { view, zone, cur, mode });

impl Browse {
    pub fn new() -> Self {
        Browse { view: PICKER, zone: 0, cur: Cursor::default(), mode: Mode::List }
    }

    /// Something is being done to the channel picked ([`super::held`]).
    pub(crate) fn acting(&self) -> bool {
        self.view != PICKER && self.mode != Mode::List
    }

    pub(crate) fn nearby(&self) -> bool {
        self.view == V_NEARBY
    }
}

/// [`super::held::Held::step`] on the list `b` shows: each row's channel by its number.
pub(crate) fn held<S: ChannelStore, R>(b: Browse, app: &mut App, store: &S, step: impl FnOnce(u16, u16, &dyn Fn(u16) -> Option<u32>) -> R) -> R {
    let v = view_of(store, &b, app);
    step(b.cur.sel, v.n(), &|i| v.at(i).map(|c| c.num as u32))
}

/// A view: how many items, which show, and the channel at an index.
struct ViewOf<'a, S: ChannelStore> {
    store: &'a S,
    view: u8,
    zone: ZoneId,
    /// Hidden channels are listed too (the list's options; decision 63).
    hidden: bool,
    /// Nearby's rows (the App's, found when the fix or the records changed).
    near: NearList,
    /// `near` holds every row of a [`Self::searched`] view ([`count`]): a few among thousands of channels, so nothing
    /// searches every record for the next row (CHAN-29.2). The indexes are then its rows', as Nearby's.
    few: bool,
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render`.
super::layout!("browse");
use layout::{PICK_ROWS};

impl<S: ChannelStore> ViewOf<'_, S> {
    fn n(&self) -> u16 {
        match self.view {
            _ if self.few => self.near.n as u16,
            0 => self.store.zone_len(self.zone),
            V_RECENT => (0..RECENT_MAX).take_while(|&r| self.recent(r).is_some()).count() as u16,
            V_NEARBY if self.store.data().fix().is_none() => 0,
            V_NEARBY => self.near.n as u16,
            _ => self.store.count(),
        }
    }

    /// The frequencies of a band view, or of the HF memories.
    fn band(&self) -> Option<(Freq10, Freq10)> {
        match self.view {
            2..=V_BANDS => Some(BAND_VIEWS[self.view as usize - 2]),
            V_HF => Some((0, crate::chan::HF_TOP)),
            _ => None,
        }
    }

    /// A view that looks through every record for its rows: a band's, the HF memories, All without its hidden channels.
    fn searched(&self) -> bool {
        self.band().is_some() || self.view == V_ALL && !self.hidden
    }

    fn keep(&self, i: u16) -> bool {
        self.few || self.band().is_none() && (self.hidden || self.view == V_RECENT) || self.kept(i).is_some()
    }

    /// The channel at `i`, if the view lists it. A hidden one is left out unless the lists show them; Recent lists what was
    /// used. One read for all of it: a pass asks this of every channel (CHAN-29.2).
    fn kept(&self, i: u16) -> Option<Channel> {
        let all = self.hidden || self.view == V_RECENT;
        self.at(i).filter(|c| self.band().is_none_or(|(lo, hi)| c.rx >= lo && c.rx < hi) && (all || c.flags & FLAG_HIDDEN == 0))
    }

    fn at(&self, i: u16) -> Option<Channel> {
        match self.view {
            _ if self.few => self.near.nums().get(i as usize).and_then(|&n| self.store.get(n)),
            0 => self.store.zone_at(self.zone, i),
            V_RECENT => self.recent(i),
            V_NEARBY => self.nearest(i).map(|(c, _)| c),
            _ => self.store.by_number(i),
        }
    }

    /// Recent (CHAN-25): the r-th channel used, newest first, from the store's list; a deleted one is skipped.
    fn recent(&self, r: u16) -> Option<Channel> {
        (0..RECENT_MAX).filter_map(|k| self.store.recent(k)).filter_map(|n| self.store.get(n)).nth(r as usize)
    }

    /// Nearby: the r-th nearest listed channel with a position, and its distance and bearing (CHAN-15), from the
    /// list found once ([`NearList`]): one record read a row.
    fn nearest(&self, r: u16) -> Option<(Channel, (u32, u16))> {
        if r >= self.near.n as u16 {
            return None;
        }
        let here = self.store.data().fix()?.pos;
        let (c, p) = self.store.located(self.near.nums[r as usize])?;
        Some((c, dist_bearing(here, p)))
    }
}

/// The Nearby view (CHAN-15), opened from the zones page's Nearby row (CHAN-29).
pub(crate) fn nearby_view(store: &impl ChannelStore, app: &mut App) -> Browse {
    let mut b = Browse { view: V_NEARBY, ..Browse::new() };
    let v = view_of(store, &b, app);
    b.cur = Cursor::first(v.n(), &|i| v.keep(i));
    b
}

/// BCR-31: the Broadcast view, the saved FM stations, opened by OK on the FM screen.
pub(crate) fn broadcast_view(store: &impl ChannelStore, app: &mut App) -> Browse {
    opened(store, V_BROADCAST, app)
}

/// HF-37: HF mode's memories, on the one it is tuned to (else the first).
pub(crate) fn hf_view(store: &impl ChannelStore, app: &mut App) -> Browse {
    opened(store, V_HF, app)
}

/// A band's view, or the HF memories, on the channel HF mode is tuned to (HF-37), else the first. It scrolls only when that
/// one is past the first page.
fn opened(store: &impl ChannelStore, view: u8, app: &mut App) -> Browse {
    let b = Browse { view, ..Browse::new() };
    let cur = count(app, &plain_view(store, &b, app.set.show_hidden));
    let v = view_of(store, &b, app);
    Browse { cur: cur.shown(v.n(), ROWS2, &|i| v.keep(i)), ..b }
}

/// The view `b` shows; Nearby's rows found again first when the fix or the records changed.
fn view_of<'a, S: ChannelStore>(store: &'a S, b: &Browse, app: &mut App) -> ViewOf<'a, S> {
    let hidden = app.set.show_hidden;
    let near = if b.view == V_NEARBY { app.near_list.fresh(store, hidden) } else { NearList::NONE };
    let mut v = ViewOf { store, view: b.view, zone: b.zone, hidden, near, few: false };
    if v.searched() && shown(app, &v) as usize <= NEAR_MAX {
        (v.near, v.few) = (app.near_list, true);
    }
    v
}

/// A view other than Nearby, without the App.
fn plain_view<'a, S: ChannelStore>(store: &'a S, b: &Browse, hidden: bool) -> ViewOf<'a, S> {
    debug_assert!(b.view != V_NEARBY);
    ViewOf { store, view: b.view, zone: b.zone, hidden, near: NearList::NONE, few: false }
}

/// The picker's rows: the zones that exist, then the views.
fn picker_n(store: &impl ChannelStore) -> u16 {
    store.zones() + V_NEARBY as u16
}

fn picker_keep(store: &impl ChannelStore, i: u16) -> bool {
    i < picker_n(store)
}

impl View for Browse {
    /// KEY-19: renumbering steps 10 with ◀▶; otherwise they are the knob.
    fn own_arrows(self) -> bool {
        true
    }

    /// Hold MENU: the list's options (show hidden channels).
    fn options(self, app: &mut App) -> bool {
        app.open_screen(super::opts::Of::Channels.screen());
        true
    }

    fn name(self) -> &'static str {
        "Channel browser"
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Channels");
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let mut s = self;
        let v = view_of(store, &self, app);
        let ch = if self.view == PICKER { None } else { v.at(self.cur.sel) };
        let ch = ch.filter(|c| self.view != V_HF || c.is_hf()); // (renumbered or deleted meanwhile)
        match (e.key, e.press, self.mode) {
            (Key::Up | Key::Down, Short | Repeat, _) => return self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Left | Key::Right, Short | Repeat, _) => {
                let d = if e.key == Key::Right { 1 } else { -1 };
                return self.knob(app, if self.mode == Mode::Renumber { d * 10 } else { d }, store);
            }
            // C8: open a zone or a view
            (Key::Menu, Short, Mode::List) if self.view == PICKER => {
                let z = store.zones();
                let i = self.cur.sel;
                (s.view, s.zone) = if i < z { (0, i) } else { (1 + (i - z) as u8, 0) };
                let v = view_of(store, &s, app);
                s.cur = Cursor::first(v.n(), &|i| v.keep(i));
            }
            // BCR-31: a saved station plays on the FM screen, as a preset did; its actions are in its zone and All
            (Key::Menu, Short, Mode::List) if self.view == V_BROADCAST => {
                let Some(c) = ch else { return };
                return play(app, c);
            }
            // HF-37: OK tunes the memory, back in HF mode; V/M and BACK go back as it was; ABC its actions
            (Key::Menu, Short, Mode::List) if self.view == V_HF => {
                let Some(c) = ch else { return };
                return super::hf::recall(app, &c);
            }
            (Key::VfoMem | Key::Exit, Short, Mode::List) if self.view == V_HF => return app.back(),
            (Key::Slot, Short, Mode::List) if self.view == V_HF && ch.is_some() => {
                if app.chan_only_refuse() {
                    return; // PIN-5
                }
                s.mode = Mode::Actions(0);
            }
            // APRS-60: where they are around you, this one picked
            (Key::Hash, Short, Mode::List) if self.view == V_NEARBY => {
                let map = ch.map_or(super::map::Map { show: super::map::CHANNELS, ..super::map::Map::new() }, |c| super::map::Map::at_channel(c.num));
                return app.open_screen(Screen::Map(map));
            }
            (Key::Menu, Short, Mode::List) if ch.is_some() => s.mode = Mode::Actions(0),
            (Key::Menu, Short, Mode::Actions(a)) => {
                let Some(c) = ch else { return };
                match a {
                    // EDIT-8: an HF memory where it is stored, no slot moved to it (below 18 MHz none can be)
                    0 if c.hf_mode_only() || self.view == V_HF => return app.open_screen(Screen::ChEdit(super::chedit::ChEdit::stored(c.num))),
                    0 => {
                        copy_to_slot(app, store, &c);
                        return app.open(Dest::ChannelEdit);
                    }
                    1 => return super::text::open(app, super::text::TextFor::Channel(c.num), store),
                    2 => (s.mode, s.cur.top) = (Mode::Move, c.zone),
                    3 => (s.mode, s.cur.top) = (Mode::Renumber, c.num),
                    4 => {
                        copy_to_slot(app, store, &c);
                        if c.hf_mode_only() {
                            return; // CHAN-26: HF mode's, recalled there; no slot went to it
                        }
                        let mut h = Buf::<20>::new();
                        let _ = uwrite!(h, "Slot {}", w::LETTERS[app.active as usize] as char);
                        app.home_or_hf(); // HF-37
                        return app.show_toast(h.as_bytes(), c.name(), false);
                    }
                    5 => {
                        store.data().request(Op::Skip(c.num, !c.skip()));
                        app.toast_t(c.name(), if c.skip() { txt!("back in scans") } else { txt!("skipped in scans") });
                        s.mode = Mode::List;
                    }
                    6 => {
                        // Decision 63: hidden from the lists, unless they show hidden ones.
                        let hide = c.flags & FLAG_HIDDEN == 0;
                        store.data().request(Op::Hide(c.num, hide));
                        app.toast_t(c.name(), if hide { txt!("hidden in lists") } else { txt!("shown in lists") });
                        s.mode = Mode::List;
                    }
                    _ => {
                        // CHAN-13, MENU-23: the shared confirm asks; BACK there returns to Delete.
                        return super::confirm::ask(app, super::confirm::Ask::DeleteChannel(c.num));
                    }
                }
            }
            (Key::Menu, Short, Mode::Move) => {
                let z = self.cur.top;
                let Some(c) = ch else { return };
                if z != NO_ZONE && !store.has_zone(z) {
                    app.show_toast(b"Zone", b"deleted meanwhile", false);
                } else if z != c.zone && !store.zone_room(z, c.num) {
                    app.toast_t(b"Zone full", txt!("256 channels at most")); // CHAN-35
                } else if z != c.zone && store.data().request(Op::Move(c.num, z)) {
                    app.show_toast(c.name(), zone_name(store, z).as_bytes(), false);
                }
                s.mode = Mode::List;
                s.cur.top = s.cur.sel;
            }
            (Key::Menu, Short, Mode::Renumber) => {
                let n = self.cur.top;
                let Some(c) = ch else { return };
                let mut l = Buf::<32>::new();
                chan_label(n, &mut l);
                if n != c.num && !store.data().request(Op::Renumber(c.num, n)) {
                    return app.show_toast(l.as_bytes(), b"is taken", false);
                }
                app.show_toast(c.name(), l.as_bytes(), false);
                s.mode = Mode::List;
                s.cur.top = s.cur.sel;
            }
            (Key::Exit, Short, Mode::List) if self.view != PICKER => {
                // back to the picker, on this view's row
                let row = if self.view == 0 { self.zone } else { store.zones() + self.view as u16 - 1 };
                s = Browse { view: PICKER, cur: Cursor { sel: row, top: 0 }.shown(picker_n(store), PICK_ROWS, &|i| picker_keep(store, i)), ..Browse::new() };
            }
            (Key::Exit, Short, Mode::List) => return app.back(),
            (Key::Exit, Short, Mode::Actions(_)) => s.mode = Mode::List,
            // back to the actions, on the one it came from
            (Key::Exit, Short, m) => {
                s.mode = Mode::Actions(match m {
                    Mode::Move => 2,
                    Mode::Renumber => 3,
                    _ => 6,
                });
                s.cur.top = s.cur.sel;
            }
            _ => return,
        }
        app.screen = Screen::Browse(s);
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        let mut s = self;
        match self.mode {
            Mode::List if self.view == PICKER => s.cur = self.cur.step(d, picker_n(store), PICK_ROWS, &|i| picker_keep(store, i)),
            Mode::List => {
                let v = view_of(store, &self, app);
                // an empty view: nothing to move to (each turn searched every record twice, sim/tests/limits.rs)
                if shown(app, &v) == 0 {
                    return;
                }
                s.cur = self.cur.step(d, v.n(), ROWS2, &|i| v.keep(i));
            }
            Mode::Actions(a) => s.mode = Mode::Actions((a as i32 + d).rem_euclid(ACTIONS.len() as i32) as u8),
            Mode::Move => {
                let z = self.cur.top;
                // the zones that exist, then "none"
                let n = store.zones() as i32 + 1;
                let mut i = if z == NO_ZONE { n - 1 } else { z as i32 };
                for _ in 0..n {
                    i = (i + d.signum()).rem_euclid(n);
                    if i == n - 1 || store.has_zone(i as ZoneId) {
                        break;
                    }
                }
                s.cur.top = if i == n - 1 { NO_ZONE } else { i as ZoneId };
            }
            Mode::Renumber => s.cur.top = (self.cur.top as i32 + d).clamp(0, crate::chan::MAX_CHANNELS as i32 - 1) as u16,
        }
        app.screen = Screen::Browse(s);
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        layout::render(self, app, lcd, cx);
    }

    fn hints(self, _: &App) -> Hints {
        match (self.view, self.mode) {
            (PICKER, _) => hints!(UD "Move", "OK" "Open", "BACK" "Back"),
            (V_BROADCAST, Mode::List) => hints!(UD "Move", "OK" "Listen", "BACK" "Views"),
            (V_HF, Mode::List) => hints!("OK" "Tune", "ABC" "Edit", "BACK" "Back"),
            (V_NEARBY, Mode::List) => hints!("#" "Map", "OK" "Actions", "BACK" "Views"),
            (_, Mode::List) => hints!(UD "Move", "OK" "Actions", "BACK" "Views"),
            (_, Mode::Actions(_)) => hints!(UD "Move", "OK" "Do it", "BACK" "List"),
            (_, Mode::Move) => hints!("Knob" "Zone", "OK" "Move", "BACK" "Cancel"),
            (_, Mode::Renumber) => hints!("Knob" "Number", LR "10", "OK" "Set"),
        }
    }
}

fn zone_name(store: &impl ChannelStore, z: ZoneId) -> Buf<16> {
    store.zone_label(z, b"No zone", b"No zone")
}

/// BCR-31 (decision 352): a saved station plays on the broadcast slot while one plays (BCR-25); otherwise the
/// active slot's VFO goes there, which makes it the broadcast slot (BCR-21). Then back where it was picked from.
fn play(app: &mut App, c: Channel) {
    let (lo, hi) = app.fm_range();
    let f = ((c.rx / 1000) as u16).clamp(lo, hi);
    if app.radio.bcast.is_some() {
        app.fm_set(f); // the reconciler retunes (MODE-2)
    } else if app.aprs_slot(app.active) {
        return app.toast_t(b"APRS slot", txt!("pick A or B"));
    } else {
        super::entry::tune_vfo(app, app.active, f as Freq10 * 1000);
    }
    app.back();
    app.show_toast(c.name(), b"", false);
}

/// The Recent list as shown, for the pages' gates (0 in another view): the front alone stayed the same when two were
/// used between two frames.
pub(crate) fn recent_key(store: &impl ChannelStore, view: u8) -> u32 {
    if view != V_RECENT {
        return 0;
    }
    (0..RECENT_MAX).map_while(|r| store.recent(r)).fold(Mix::new(), |m, n| m.n(n as u32)).get()
}

/// The active slot onto the channel, at its place in its zone.
pub(crate) fn copy_to_slot(app: &mut App, store: &impl ChannelStore, c: &Channel) {
    if let Some(pos) = (0..store.zone_len(c.zone)).find(|&i| store.zone_at(c.zone, i).is_some_and(|o| o.num == c.num)) {
        app.set_channel(app.active, c.zone, pos, store);
    }
}

/// How many channels the view shows: a pass over its records where it filters, kept until the view or the records
/// change (sim/tests/limits.rs: a full radio's 2 m view counted 3986 channels on every redraw).
fn shown<S: ChannelStore>(app: &mut App, v: &ViewOf<'_, S>) -> u16 {
    let n = v.n();
    if v.band().is_none() && v.hidden {
        return n;
    }
    let key = count_key(v);
    if app.view_count.0 != key || v.searched() && app.view_count.1 as usize <= NEAR_MAX && app.near_list.key != key {
        count(app, v);
    }
    app.view_count.1
}

fn count_key<S: ChannelStore>(v: &ViewOf<'_, S>) -> u32 {
    Mix::new().h(&v.view).h(&v.zone).h(&v.store.chan_version()).h(&v.hidden).get() | 1
}

/// The one pass over a view's records: their count and the first [`NEAR_MAX`] numbers, kept for [`shown`] and [`view_of`]. Returns
/// the row of the channel HF mode is tuned to, else of the first (HF-37), with the page still at the first.
#[inline(never)]
fn count<S: ChannelStore>(app: &mut App, v: &ViewOf<'_, S>) -> Cursor {
    let key = count_key(v);
    let mut l = NearList { key, ..NearList::NONE };
    let (mut n, mut first, mut tuned) = (0, None, None); // (row, index)
    for (i, c) in (0..v.n()).filter_map(|i| Some((i, v.kept(i)?))) {
        if let Some(o) = l.nums.get_mut(n as usize) {
            (*o, l.n) = (c.num, l.n + 1);
        }
        first = first.or(Some((n, i)));
        if c.rx == app.set.hf.freq {
            tuned = tuned.or(Some((n, i)));
        }
        n += 1;
    }
    app.view_count = (key, n);
    if v.searched() {
        app.near_list = l;
    }
    let first = first.unwrap_or((0, 0));
    let ((row, i), (_, i0)) = (tuned.unwrap_or(first), first);
    if n as usize <= NEAR_MAX && v.searched() { Cursor { sel: row, top: 0 } } else { Cursor { sel: i, top: i0 } }
}

/// The band views' channel counts (hidden ones too), in one pass over the records, kept until they change: the
/// picker counted each band view with a pass of its own on every redraw, 1.6 s a move on a full radio
/// (sim/tests/limits.rs).
fn band_counts(app: &mut App, store: &impl ChannelStore) -> [u16; BAND_VIEWS.len()] {
    let key = store.chan_version() | 1 << 31;
    if app.band_counts.0 != key {
        let mut n = [0u16; BAND_VIEWS.len()];
        for c in (0..store.count()).filter_map(|i| store.by_number(i)) {
            for (k, &(lo, hi)) in BAND_VIEWS.iter().enumerate() {
                if c.rx >= lo && c.rx < hi {
                    n[k] += 1;
                }
            }
        }
        app.band_counts = (key, n);
    }
    app.band_counts.1
}

/// The list with its selection on a row it shows: a channel renumbered, hidden, moved or deleted left it on a record the
/// view doesn't list, and no row was lit. The nearest after it, else before.
fn settled<S: ChannelStore>(b: Browse, app: &mut App, v: &ViewOf<'_, S>) -> Browse {
    let n = v.n();
    if n == 0 || b.cur.sel < n && v.keep(b.cur.sel) {
        return b;
    }
    let at = b.cur.sel.min(n);
    let Some(sel) = (at..n).find(|&i| v.keep(i)).or_else(|| (0..at).rev().find(|&i| v.keep(i))) else { return b };
    let b = Browse { cur: Cursor { sel, ..b.cur }.shown(n, ROWS2, &|i| v.keep(i)), ..b };
    app.screen = Screen::Browse(b);
    b
}

/// After the shared confirm deleted a channel: the list again, its cursor on a channel that still exists.
pub(crate) fn after_delete(b: Browse, store: &impl ChannelStore, app: &mut App) -> Browse {
    let v = view_of(store, &b, app);
    let cur = Cursor { sel: b.cur.sel.min(v.n().saturating_sub(1)), ..b.cur }.shown(v.n(), ROWS2, &|i| v.keep(i));
    Browse { mode: Mode::List, cur, ..b }
}

#[cfg(test)]
mod nearby_cost {
    use super::*;
    use crate::chan::{Channel, Name, ZoneId};
    use crate::data::{Data, Fix, Pos};
    use core::cell::Cell;
    use std::boxed::Box;

    /// 400 channels, every fifth an HF one, each with a position, and a count of the position lookups.
    struct Many {
        fix: Option<Fix>,
        looks: Cell<u32>,
    }
    const N: u16 = 400;
    impl Data for Many {
        fn fix(&self) -> Option<Fix> {
            self.fix
        }
    }
    impl ChannelStore for Many {
        fn zones(&self) -> ZoneId {
            1
        }
        fn zone_name(&self, _: ZoneId) -> Option<Name> {
            None
        }
        fn zone_len(&self, _: ZoneId) -> u16 {
            N
        }
        fn zone_at(&self, _: ZoneId, i: u16) -> Option<Channel> {
            self.get(i)
        }
        fn count(&self) -> u16 {
            N
        }
        fn get(&self, num: u16) -> Option<Channel> {
            (num < N).then_some(Channel { num, zone: 0, rx: if num % 5 == 0 { 2_900_000 + num as u32 } else { 14_500_000 }, name: [b'x'; 16], cfg: crate::slot::DEFAULT_CFG, flags: 0, tones: 0 })
        }
        fn by_number(&self, i: u16) -> Option<Channel> {
            self.get(i)
        }
        fn position(&self, num: u16) -> Option<Pos> {
            self.looks.set(self.looks.get() + 1);
            // spread out, in no order of distance: number k is (k * 37 mod 400) steps away
            (num < N).then(|| Pos { lat: 450_000_000 + ((num as i32 * 37) % N as i32) * 10_000, lon: -757_000_000 })
        }
        fn data(&self) -> &dyn Data {
            self
        }
    }

    /// HF-37: with more HF memories than a view's list keeps, it opens scrolled only as far as the one tuned needs too.
    #[test]
    fn many_hf_memories_open_on_a_full_page() {
        let s = Many { fix: None, looks: Cell::new(0) };
        let set = Box::leak(Box::new(crate::settings::Settings::DEFAULT));
        let mut app = App::new(set, Box::leak(Box::new(crate::screens::alert::AlertInfo::NONE)));
        for r in [0, 2, ROWS2 - 1, ROWS2, 79] {
            app.set.hf.freq = 2_900_000 + r as u32 * 5;
            assert_eq!(hf_view(&s, &mut app).cur, Cursor { sel: r * 5, top: (r + 1).saturating_sub(ROWS2) * 5 }, "memory {r}");
        }
    }

    /// CHAN-15: a few hundred channels with positions hung the radio on opening Nearby (users' reports, Nov 17,
    /// 2026: the watchdog restarted it). The list is found in one pass and kept; a row is one lookup; and the
    /// order is still nearest first.
    #[test]
    fn nearby_found_once_not_per_row() {
        let here = Pos { lat: 450_000_000, lon: -757_000_000 };
        let s = Many { fix: Some(Fix { pos: here, ..crate::sample::Sample::sample_fix().unwrap() }), looks: Cell::new(0) };
        let set = Box::leak(Box::new(crate::settings::Settings::DEFAULT));
        let mut app = App::new(set, Box::leak(Box::new(crate::screens::alert::AlertInfo::NONE)));
        let b = nearby_view(&s, &mut app);
        let v = view_of(&s, &b, &mut app);
        assert_eq!(v.n(), NEAR_MAX as u16);
        let mut last = 0;
        for r in 0..10 {
            let (c, (m, _)) = v.nearest(r).unwrap();
            assert!(m >= last, "nearest first");
            last = m;
            assert_eq!((c.num as u32 * 37) % N as u32, r as u32, "row {r}");
        }
        assert!(v.nearest(NEAR_MAX as u16).is_none(), "the nearest {NEAR_MAX} only");
        // one pass to find the list, then a lookup a row; again with the same fix and records: no pass
        assert!(s.looks.get() < crate::chan::MAX_CHANNELS as u32 + 20, "{} lookups", s.looks.get());
        let before = s.looks.get();
        let v = view_of(&s, &b, &mut app);
        let _ = v.nearest(3);
        assert!(s.looks.get() - before < 5, "kept, not found again");
    }
}
