//! The map (APRS-60; ferrite#753): where you are in the middle, north up, three range rings with their distances, and
//! what is around you by bearing and distance: the APRS stations heard with a position (a filled dot, dimmed once
//! last heard over an hour ago) and the nearest channels with one (a hollow square; Nearby's list, CHAN-15).
//!
//! Nothing is copied: the heard list and the channels are read when what the page shows changed ([`App::gate`]), into
//! a page of marks on the stack, and only the strips of the screen whose content changed are drawn again.
//!
//! Keys: the knob and ▲▼ the scale, ◀▶ the stations from the nearest out, OK opens the one picked (an APRS station's
//! page; a channel goes on the active slot, as from the zones page, or on the one picked in a box when that is the APRS
//! slot), # both, APRS or channels.
//!
//! The drawing is here; where its parts go is each UI's (`ui/<ui>/geometry.rs`, `map`).

use super::aprs::{call_key, Aprs};
use super::lists::*;
use super::shared::*;
use super::zones::{here, NearList};
use super::{Cx, Hints, View};
use crate::chan::{Channel, ChannelStore};
use crate::data::Pos;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::screens::geometry::map::*;
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::canvas::Band;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// A station last heard longer ago than this (s) is dimmed: out of the card's "/hr" count (APRS-17.2).
const OLD_S: u32 = 3600;
/// The ring spacings the zoom steps through, in tenths of the unit; the outer ring is the third: 1.5 to 150.
const SPACING: [u16; 9] = [5, 10, 20, 30, 50, 100, 200, 300, 500];
/// The scale with nothing to fit: rings at 5, 10 and 15.
const SPACING_EMPTY: usize = 4;
/// A tenth of a kilometre, mile or nautical mile in 1e-7 degree of latitude ([`super::lists::delta`]'s unit).
const TENTH: [i64; 3] = [8_993, 14_473, 16_655];
const UNIT: [&str; 3] = ["km", "mi", "nmi"];
/// The most marks a page holds: the heard list and Nearby's list.
const MARKS: usize = crate::aprs::HEARD_MAX as usize + super::zones::NEAR_MAX;
/// The screen in strips this tall, each drawn when its own content changed.
const STRIP: i32 = 24;
const STRIPS: usize = ((w::HINT_Y - w::SBAR_H + STRIP - 1) / STRIP) as usize;
const _: () = assert!(R_ROW + STRIPS <= R_TOP);

/// The lowest row the picked one's name may take when it goes under its mark: over the texts at the map's foot.
const BOTTOM: i32 = {
    let foot = if TEXT_AT[T_NEXT].0 < CX { TEXT_AT[T_NEXT].2 - INK_UP } else { w::HINT_Y };
    if foot < CY + R { foot } else { CY + R }
};

/// What the map shows: # steps through them.
pub const BOTH: u8 = 0;
pub const APRS: u8 = 1;
pub const CHANNELS: u8 = 2;

/// Which station or channel: `key` is a channel's number, else a callsign's [`call_key`] (0: none picked yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pick {
    pub chan: bool,
    pub key: u16,
}

crate::screens::shared::mix_fields!(Pick { chan, key });

impl Pick {
    const NONE: Pick = Pick { chan: false, key: 0 };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Map {
    pub show: u8,
    /// 0: the scale that fits what is shown; else 1 + the place in [`SPACING`] the knob set.
    pub zoom: u8,
    pub sel: Pick,
    /// No position, as last drawn: the keys have nothing to do, and the hint bar says so.
    pub lost: bool,
    /// "Slot A or B?" over the map (OK on a channel with the APRS slot active): 0 closed, else 1 + the slot marked.
    pub ask: u8,
}

crate::screens::shared::mix_fields!(Map { show, zoom, sel, lost, ask });

/// One of the stations or channels shown.
#[derive(Clone, Copy)]
struct Spot {
    pick: Pick,
    pos: Pos,
    /// From here, east and north in 1e-7 degree of latitude, and the distance squared.
    dx: i64,
    dy: i64,
    d2: u64,
    old: bool,
}

/// What a pass over the stations and channels found.
struct Survey {
    stations: u8,
    channels: u8,
    /// The farthest's distance squared.
    far2: u64,
    /// The one picked, else the nearest.
    sel: Option<Spot>,
}

/// The texts of the page, and their places in [`TEXT_AT`].
const T_COUNT: usize = 0;
const T_COUNT2: usize = 1;
const T_FAR: usize = 2;
const T_NEXT: usize = 3;
const T_NAME: usize = 4;
const T_NAME2: usize = 5;
const T_DIST: usize = 6;
const T_DIR: usize = 7;
const T_MORE: usize = 8;
pub(crate) const TEXTS: usize = 9;

/// A mark's kind.
const M_APRS: u8 = 0;
const M_OLD: u8 = 1;
const M_CHAN: u8 = 2;

/// A mark: pixels right of and above the middle, and its kind.
pub(crate) type Mark = (i8, i8, u8);
/// The one picked: its mark, and its bearing when it is beyond the outer ring (then the mark is at the ring).
pub(crate) type Picked = Option<(Mark, Option<u16>)>;

/// The page as it is drawn, on the stack for one redraw.
pub(crate) struct Page {
    marks: [Mark; MARKS],
    n: u8,
    sel: Picked,
    text: [Buf<32>; TEXTS],
    /// The scale's place in [`SPACING`].
    scale: u8,
    units: u8,
    /// Shown but beyond the outer ring.
    far: u8,
    stations: u8,
    channels: u8,
}

/// The outer ring's distance in 1e-7 degree of latitude.
fn range(scale: usize, units: u8) -> i64 {
    SPACING[scale] as i64 * RINGS as i64 * TENTH[units as usize % 3]
}
const RINGS: i32 = 3;

/// The closest scale that holds a place `far2` away (squared), else the widest.
fn fitting(far2: u64, units: u8) -> usize {
    let fits = |&i: &usize| {
        let r = range(i, units) as u64;
        r * r >= far2
    };
    (0..SPACING.len()).find(fits).unwrap_or(SPACING.len() - 1)
}

/// Every station and channel `show` shows, through `f`, in no order.
fn each(store: &impl ChannelStore, show: u8, near: &NearList, here: Pos, f: &mut dyn FnMut(&Spot)) {
    let mut put = |pick, pos, old| {
        let (dx, dy) = delta(here, pos);
        f(&Spot { pick, pos, dx, dy, d2: (dx * dx) as u64 + (dy * dy) as u64, old });
    };
    if show != CHANNELS {
        let d = store.data();
        for s in (0..d.stations()).filter_map(|i| d.station_ram(i)) {
            if let Some(p) = s.pos {
                put(Pick { chan: false, key: call_key(s.call.as_bytes()) }, p, s.ago_s > OLD_S); // (unknown is the largest)
            }
        }
    }
    for &num in near.nums() {
        if let Some((_, p)) = store.located(num) {
            put(Pick { chan: true, key: num }, p, false);
        }
    }
}

impl Map {
    /// Both, the scale to fit, the nearest picked.
    pub fn new() -> Map {
        Map { show: BOTH, zoom: 0, sel: Pick::NONE, lost: false, ask: 0 }
    }

    /// From the heard list: the stations, `call` picked.
    pub fn at_station(call: &[u8]) -> Map {
        Map { show: APRS, sel: Pick { chan: false, key: call_key(call) }, ..Map::new() }
    }

    /// From Nearby: the channels, `num` picked.
    pub fn at_channel(num: u16) -> Map {
        Map { show: CHANNELS, sel: Pick { chan: true, key: num }, ..Map::new() }
    }

    /// The channels it shows, from the App's Nearby list `near`: found again when the position moved about 1 km or
    /// the channels changed ([`NearList::fresh_km`]), none while it shows APRS alone.
    fn near(self, near: &mut NearList, store: &impl ChannelStore, hidden: bool) -> NearList {
        if self.show == APRS { NearList::NONE } else { near.fresh_km(store, hidden) }
    }

    /// Counts, the farthest, and the one picked moved `step` places out (+1) or in (-1), round at the ends.
    #[inline(never)]
    fn survey(self, store: &impl ChannelStore, near: &NearList, here: Pos, step: i32) -> Survey {
        let mut s = Survey { stations: 0, channels: 0, far2: 0, sel: None };
        let mut first: Option<Spot> = None;
        let order = |s: &Spot| (s.d2, s.pick);
        each(store, self.show, near, here, &mut |p| {
            *(if p.pick.chan { &mut s.channels } else { &mut s.stations }) += 1;
            s.far2 = s.far2.max(p.d2);
            if p.pick == self.sel {
                s.sel = Some(*p);
            }
            if first.is_none_or(|f| order(p) < order(&f)) {
                first = Some(*p);
            }
        });
        let Some(cur) = s.sel else {
            s.sel = first;
            return s;
        };
        if step != 0 {
            // the next one out (in), and the first (last) to go round to
            let (mut next, mut end): (Option<Spot>, Option<Spot>) = (None, None);
            each(store, self.show, near, here, &mut |p| {
                let better = |o: &Option<Spot>| o.is_none_or(|o| if step > 0 { order(p) < order(&o) } else { order(p) > order(&o) });
                if better(&end) {
                    end = Some(*p);
                }
                let past = if step > 0 { order(p) > order(&cur) } else { order(p) < order(&cur) };
                if past && better(&next) {
                    next = Some(*p);
                }
            });
            s.sel = next.or(end);
        }
        s
    }

    fn scale(self, s: &Survey, units: u8) -> usize {
        match self.zoom {
            0 if s.stations == 0 && s.channels == 0 => SPACING_EMPTY,
            0 => fitting(s.far2, units),
            z => (z as usize - 1).min(SPACING.len() - 1),
        }
    }

    /// The page for the position `here` into a blank `p`: every mark placed, the texts; and the one picked.
    #[inline(never)]
    pub(crate) fn page(self, app: &App, store: &impl ChannelStore, near: &NearList, here: Pos, p: &mut Page) -> Pick {
        let s = self.survey(store, near, here, 0);
        let units = app.set.units;
        let scale = self.scale(&s, units);
        let r = range(scale, units);
        let picked = s.sel.map_or(Pick::NONE, |x| x.pick);
        (p.scale, p.units, p.stations, p.channels) = (scale as u8, units, s.stations, s.channels);
        // to the nearest pixel, `of` at the outer ring's radius
        let px = |v: i64, of: i64| ((v * R as i64 * 2 + of * v.signum()) / (of * 2)) as i8;
        each(store, self.show, near, here, &mut |x| {
            let kind = if x.pick.chan { M_CHAN } else if x.old { M_OLD } else { M_APRS };
            let beyond = x.d2 > (r * r) as u64;
            p.far += beyond as u8;
            if x.pick == picked {
                let of = if beyond { isqrt(x.d2) as i64 } else { r };
                p.sel = Some(((px(x.dx, of), px(x.dy, of), kind), beyond.then(|| dist_bearing(here, x.pos).1)));
            } else if !beyond && (p.n as usize) < MARKS {
                p.marks[p.n as usize] = (px(x.dx, r), px(x.dy, r), kind);
                p.n += 1;
            }
        });
        p.texts(self.show);
        match s.sel {
            Some(x) => {
                p.text[T_NEXT].set(b"Next"); // ◀▶'s hint, over the name (the hint bar has no room for it)
                self.about(app, store, here, &x, &mut p.text)
            }
            None => p.text[T_NAME].set(b"Nothing to map"),
        }
        // a name too long for its line where there is room for two: split at the last space that fits
        let name = p.text[T_NAME];
        let (_, wd, ..) = TEXT_AT[T_NAME];
        if TEXT_AT[T_NAME2].1 > 0 && text4_width(name.as_bytes(), &NAME_FONT) > wd {
            let first = w::start_of(name.as_bytes(), &NAME_FONT, wd).len();
            let cut = name.as_bytes()[..first].iter().rposition(|&c| c == b' ').unwrap_or(first);
            p.text[T_NAME].set(&name.as_bytes()[..cut]);
            p.text[T_NAME2].set(name.as_bytes()[cut..].trim_ascii_start());
        } else if TEXT_AT[T_NAME2].1 > 0 {
            p.text.swap(T_NAME, T_NAME2); // one line: beside what follows it
        }
        picked
    }

    /// The one picked, in words: its name, how far and which way, and a station's age or a channel's frequency.
    fn about(self, app: &App, store: &impl ChannelStore, here: Pos, x: &Spot, t: &mut [Buf<32>; TEXTS]) {
        let (m, deg) = dist_bearing(here, x.pos);
        let _ = uwrite!(t[T_DIR], "{} {}\u{b0}", compass_name(deg), deg);
        let mut b = Buf::<12>::new();
        if x.pick.chan {
            let Some(c) = store.get(x.pick.key) else { return };
            name_of(&c, &mut t[T_NAME]);
            let mut f = Buf::<16>::new();
            mhz_text(c.rx, &mut f);
            let _ = uwrite!(t[T_MORE], "{} MHz", Txt(f.as_bytes()));
        } else if let Some((_, s)) = (Map { sel: x.pick, ..self }).station(store) {
            t[T_NAME].set(s.call.as_bytes());
            age_text(s.ago_s, &mut b);
            let _ = uwrite!(t[T_MORE], "{}{}", Txt(b.as_bytes()), if s.ago_s == crate::data::AGO_UNKNOWN { "" } else { " ago" });
        }
        dist_text(m, app.set.units, &mut b); // as the heard list says it, for both
        t[T_DIST].set(b.as_bytes());
    }

    /// The station picked and its place in the heard list.
    fn station(self, store: &impl ChannelStore) -> Option<(u16, crate::data::Station)> {
        let d = store.data();
        (0..d.stations()).find_map(|i| d.station_ram(i).filter(|s| s.pos.is_some() && call_key(s.call.as_bytes()) == self.sel.key).map(|s| (i, s)))
    }

    /// OK: a station's page (BACK comes back by the heard list, as from Traffic); a channel onto the active slot, and home;
    /// with the APRS slot active, which takes none, it asks which one.
    fn ok(self, app: &mut App, store: &impl ChannelStore) {
        if !self.sel.chan {
            if let Some((i, s)) = self.station(store) {
                app.open_screen(Screen::Aprs(Aprs::station_at(i, s.call.as_bytes())));
            }
            return;
        }
        let Some(c) = store.get(self.sel.key) else { return };
        if app.aprs_slot(app.active) && !c.hf_mode_only() {
            app.screen = Screen::Map(Map { ask: 1, ..self });
            return;
        }
        tune(app, store, &c, app.active);
    }

    /// The keys while it asks "Slot A or B?": as the satellites' alarm picker (SAT-12), and A/B goes to the other one.
    fn ask_key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let ask = match (e.key, e.press) {
            (Key::Up | Key::Down | Key::Left | Key::Right, Short | Repeat) | (Key::Slot, Short) => 3 - self.ask,
            (Key::Digit(d @ 1..=2), Short) => d,
            (Key::Menu, Short) => match store.get(self.sel.key) {
                Some(c) => return tune(app, store, &c, self.ask - 1),
                None => 0, // deleted meanwhile
            },
            (Key::Exit, Short) => 0,
            _ => return,
        };
        if ask == 0 {
            // the map's strips under the box are drawn again, no others
            let (_, y, _) = ASK_AT;
            app.drawn.hash[R_ROW + ((y - w::SBAR_H) / STRIP) as usize..=R_ROW + ((y + pick_box_h(2) - 1 - w::SBAR_H) / STRIP) as usize].fill(0);
            (app.drawn.hash[R_GATE], app.drawn.hash[R_HELP]) = (0, 0);
        }
        app.screen = Screen::Map(Map { ask, ..self });
    }
}

/// Channel `c` onto slot `s`, which becomes the active one: OK on the map with it active, or picked in the box
/// (decision 81: never by itself). A scan on it ends; an off slot stays off, and the toast says so.
#[inline(never)]
fn tune(app: &mut App, store: &impl ChannelStore, c: &Channel, s: u8) {
    if c.hf_mode_only() {
        return super::browse::copy_to_slot(app, store, c); // CHAN-26: HF mode's, opened on it
    }
    let mut h = Buf::<20>::new();
    let _ = uwrite!(h, "Slot {}", w::LETTERS[s as usize] as char);
    if app.radio.keyed.is_some() {
        return app.toast_t(h.as_bytes(), txt!("not while transmitting"));
    }
    if s != app.active {
        app.select_slot(s);
    }
    if app.scan_mask & 1 << s != 0 {
        app.stop_scan(s, store);
        app.scan_mask &= !(1 << s);
    }
    super::browse::copy_to_slot(app, store, c);
    app.go_home();
    if app.slot_off(s) {
        app.off_toast(s);
    } else {
        app.show_toast(h.as_bytes(), c.name(), false);
    }
}

/// "Slot A or B?" over the map, drawn when it changed: each slot with what it is on now.
#[inline(never)]
fn ask_box(app: &mut App, lcd: &mut impl Panel, sel: u8) {
    let row = |s: usize| {
        let mut b = Buf::<24>::new();
        b.push(&[w::LETTERS[s], b' ', b' ']);
        let sl = &app.slots[s];
        if app.slot_off(s as u8) {
            b.push(b"Off");
        } else if app.scan_mask & 1 << s != 0 {
            b.push(b"Scanning");
        } else if let Some(c) = sl.ch.filter(|c| sl.on_channel() && !c.name().is_empty()) {
            b.push(c.name());
        } else {
            let mut f = Buf::<16>::new();
            mhz_text(sl.freq(), &mut f);
            b.push(f.as_bytes());
        }
        b
    };
    let rows = [row(0), row(1)];
    if app.dirty(R_HELP, Mix::new().n(sel as u32).h(&rows[0]).h(&rows[1]).get()) {
        pick_box(lcd, ASK_AT, &BODY_B, crate::text::load(txt!("Slot A or B?")).as_bytes(), sel, 2, &mut |i, b| b.set(rows[i].as_bytes()));
    }
}

/// A channel's name, else its frequency.
fn name_of(c: &Channel, b: &mut Buf<32>) {
    b.set(c.name());
    if b.is_empty() {
        let mut f = Buf::<16>::new();
        mhz_text(c.rx, &mut f);
        b.set(f.as_bytes());
    }
}

/// "3 channels".
fn count(b: &mut Buf<32>, n: u8, what: &str) {
    let _ = uwrite!(b, "{} {}", n, what);
}

impl Page {
    /// The counts and the notes beside the rings.
    fn texts(&mut self, show: u8) {
        let two = TEXT_AT[T_COUNT2].1 > 0;
        let t = &mut self.text;
        if show != CHANNELS {
            count(&mut t[T_COUNT], self.stations, "APRS");
        }
        if show != APRS {
            let i = if two && show == BOTH { T_COUNT2 } else { T_COUNT };
            if !t[i].is_empty() {
                t[i].push(" \u{b7} ".as_bytes());
            }
            count(&mut t[i], self.channels, if self.channels == 1 { "channel" } else { "channels" });
        }
        if self.far > 0 {
            count(&mut t[T_FAR], self.far, "farther");
        }
    }

    /// The name of the one picked, as much as its first line holds.
    fn name(&self) -> &[u8] {
        let n = [&self.text[T_NAME], &self.text[T_NAME2]];
        if n[0].is_empty() { n[1] } else { n[0] }.as_bytes()
    }

    /// Where the picked one's name goes, its mark at (x, y): over it or under it, inside the map, where it covers
    /// fewer of the others (over it when alike).
    pub(crate) fn label_at(&self, x: i32, y: i32, name: &[u8]) -> (i32, i32) {
        let nw = text4_width(name, &BODY_B);
        let nx = (x - nw / 2).clamp(8, (MAP_RIGHT - nw).max(8));
        let covered = |base: i32| {
            let on = |&&(mx, my, _): &&Mark| {
                let (mx, my) = (CX + mx as i32, CY - my as i32);
                mx + 3 >= nx && mx - 3 < nx + nw && my + 3 >= base - INK_UP && my - 3 < base + INK_DOWN
            };
            self.marks[..self.n as usize].iter().filter(on).count()
        };
        let (up, down) = (y - 9 - INK_DOWN, y + 10 + INK_UP);
        let under = up - INK_UP < MAP_TOP || (down + INK_DOWN <= BOTTOM && covered(down) < covered(up));
        (nx, if under { down } else { up })
    }

    /// Ring `k` (1 the inner)'s distance, the outer with the unit: "5", "10", "15 km".
    fn ring_text(&self, k: i32) -> Buf<12> {
        let mut b = Buf::<12>::new();
        let v = SPACING[self.scale as usize] as u32 * k as u32;
        let _ = uwrite!(b, "{}", v / 10);
        if !v.is_multiple_of(10) {
            let _ = uwrite!(b, ".{}", v % 10);
        }
        if k == RINGS {
            let _ = uwrite!(b, " {}", UNIT[self.units as usize % 3]);
        }
        b
    }

    /// What is in the rows y0..y1, as a hash; and drawn, given a band: one walk for both, so a strip is drawn again
    /// exactly when something in it changed.
    fn paint(&self, mut lcd: Option<&mut Band>, y0: i32, y1: i32) -> u32 {
        let mut m = Mix::new().h(&self.scale).h(&self.units);
        let vis = |a: i32, b: i32| b > y0 && a < y1;
        if let Some(l) = &mut lcd {
            let (x, y, rw, rh) = UPPER_RULE;
            l.fill(x, y, rw, rh, LINE);
            let (x, y, rw, rh) = LOWER_RULE;
            l.fill(x, y, rw, rh, LINE);
        }
        // the picked one's name: its left, baseline and width
        let name = self.name();
        let label = self.sel.map(|((x, y, _), _)| {
            let (nx, base) = self.label_at(CX + x as i32, CY - y as i32, name);
            (nx, base, text4_width(name, &BODY_B))
        });
        // a line of text, its ink's rows alone (a 16 px font's box reaches past them)
        let text = |lcd: &mut Option<&mut Band>, m: &mut Mix, x: i32, base: i32, s: &[u8], f: &'static ferrite_ui::font4::Font4, c: u16| {
            let (a, b) = (base - INK_UP, base + INK_DOWN);
            if s.is_empty() || !vis(a, b) {
                return;
            }
            *m = m.n(x as u32).n(base as u32).b(s);
            if let Some(l) = lcd {
                l.text4_rows(x, base, s, f, c, BG, a, b);
            }
        };
        for (i, t) in self.text.iter().enumerate() {
            let (x, wd, base, right) = TEXT_AT[i];
            if wd == 0 {
                continue;
            }
            if i == T_NEXT {
                if !t.is_empty() && vis(base - INK_UP, base + INK_DOWN) {
                    m = m.n(base as u32).b(t.as_bytes());
                    if let Some(l) = &mut lcd {
                        w::key_label(&mut **l, x, base, ARROWS_LR, "Next", BG, true);
                    }
                }
                continue;
            }
            let (f, c): (&'static _, u16) = match i {
                T_NAME | T_NAME2 => (&NAME_FONT, TEXT),
                T_DIST => (&BODY_B, TEXT),
                T_DIR | T_MORE => (&BODY, TEXT),
                _ => (&BODY, SUB),
            };
            // the name leaves the distance beside it whole
            let beside = i == T_NAME && base == TEXT_AT[T_DIST].2;
            let wd = if beside { W - 8 - text4_width(self.text[T_DIST].as_bytes(), &BODY_B) - 8 - x } else { wd };
            let s = if matches!(i, T_NAME | T_NAME2) { w::fit_name(t.as_bytes(), f, wd) } else { w::fit(t.as_bytes(), f, wd) };
            text(&mut lcd, &mut m, if right { x + wd - text4_width(s, f) } else { x }, base, s, f, c);
        }
        // the map itself: its names and distances go over its rings and marks, not over the texts beside it
        let _over = w::overlap_ok();
        if let Some(l) = lcd.as_mut().filter(|_| vis(CY - R, CY + R + 1)) {
            (1..=RINGS).for_each(|k| l.circle(CX, CY, R * k / RINGS, DIM));
            l.fill(CX - 4, CY, 9, 1, TEXT); // you
            l.fill(CX, CY - 4, 1, 9, TEXT);
        }
        // (a pixel or two off the picked one's name's line: on it)
        let on_line = |base: i32| label.map(|l| l.1).filter(|lb| (lb - base).abs() <= 2).unwrap_or(base);
        // each ring's distance on it, south-east; N on the outer one
        for k in 1..=RINGS {
            let t = self.ring_text(k);
            let d = R * k * 71 / (RINGS * 100);
            let tw = text4_width(t.as_bytes(), &BODY);
            let (x, base) = ((CX + d - tw / 2).min(MAP_RIGHT - tw), on_line(CY + d + BODY_MID));
            // (left out where the picked one's name would cut it in half)
            let cut = label.is_some_and(|(lx, lb, lw)| x < lx + lw && x + tw > lx && (base - lb).abs() < INK_UP + INK_DOWN);
            if !cut {
                text(&mut lcd, &mut m, x, base, t.as_bytes(), &BODY, SUB);
            }
        }
        text(&mut lcd, &mut m, CX - BODY_ADV / 2, on_line(CY - R + BODY_MID), b"N", &BODY_B, SUB);
        for &(x, y, kind) in &self.marks[..self.n as usize] {
            let (x, y) = (CX + x as i32, CY - y as i32);
            if vis(y - 3, y + 4) {
                m = m.n(x as u32).n(y as u32).n(kind as u32);
                if let Some(l) = &mut lcd {
                    mark(l, x, y, kind, BG);
                }
            }
        }
        if let Some(((x, y, kind), beyond)) = self.sel {
            let (x, y) = (CX + x as i32, CY - y as i32);
            let (nx, base, _) = label.unwrap_or_default();
            if vis(base - INK_UP, base + INK_DOWN) {
                m = m.n(nx as u32).n(base as u32).b(name);
                if let Some(l) = &mut lcd {
                    l.text4_rows(nx, base, name, &BODY_B, TEXT, BG, base - INK_UP, base + INK_DOWN);
                }
            }
            if vis(y - 8, y + 9) {
                m = m.n(x as u32 | 1 << 16).n(y as u32).n(kind as u32).h(&beyond);
                if let Some(l) = &mut lcd {
                    match beyond {
                        Some(deg) => arrow(*l, x, y, 7, deg as i32, BLUE, BG),
                        None => {
                            l.fill_r(x - 7, y - 7, 15, 15, 3, BLUE);
                            mark(l, x, y, kind | 0x80, BLUE);
                        }
                    }
                }
            }
        }
        m.get() | 1
    }
}

/// A mark at (x, y): a filled dot a station, a hollow square a channel (their shapes tell them apart in night red).
fn mark(lcd: &mut Band, x: i32, y: i32, kind: u8, bg: u16) {
    let c = if kind & 0x80 != 0 { BLUE_FG } else if kind == M_OLD { DIM } else { TEXT };
    if kind & 0x7F == M_CHAN {
        lcd.fill(x - 2, y - 2, 5, 5, bg);
        lcd.frame(x - 3, y - 3, 7, 7, c);
    } else {
        lcd.fill(x - 1, y - 2, 3, 5, c);
        lcd.fill(x - 2, y - 1, 5, 3, c);
    }
}

impl View for Map {
    fn name(self) -> &'static str {
        "Map"
    }

    /// The knob is the scale, ◀▶ the stations.
    fn own_arrows(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        if self.ask != 0 {
            return self.ask_key(app, e, store);
        }
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) => self.knob(app, if e.key == Key::Up { 1 } else { -1 }, store),
            (Key::Left | Key::Right, Short | Repeat) => {
                let Some(at) = here(store) else { return };
                let near = self.near(&mut app.near_list, store, app.set.show_hidden);
                if let Some(s) = self.survey(store, &near, at, if e.key == Key::Right { 1 } else { -1 }).sel {
                    app.screen = Screen::Map(Map { sel: s.pick, ..self });
                }
            }
            (Key::Menu, Short) if here(store).is_some() => self.ok(app, store),
            (Key::Hash, Short) => app.screen = Screen::Map(Map { show: (self.show + 1) % 3, ..self }),
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    /// The zoom, from the scale that fits until it is first turned: clockwise and ▲ zoom in (the rings closer).
    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        if self.ask != 0 {
            if d % 2 != 0 {
                self.ask_key(app, KeyEvent { key: Key::Down, press: Press::Short }, store);
            }
            return;
        }
        let Some(at) = here(store) else { return };
        let near = self.near(&mut app.near_list, store, app.set.show_hidden);
        let now = self.scale(&self.survey(store, &near, at, 0), app.set.units) as i32;
        let z = (now - d).clamp(0, SPACING.len() as i32 - 1);
        app.screen = Screen::Map(Map { zoom: z as u8 + 1, ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let at = here(cx.store);
        app.page(lcd, at.is_some());
        if self.lost != at.is_none() {
            app.screen = Screen::Map(Map { lost: at.is_none(), ask: 0, ..self });
        }
        let Some(at) = at else {
            let (a, b) = no_position(app);
            return app.empty(lcd, a, b);
        };
        // while it asks, the map under the box waits (as under the alarm picker, SAT-12.1)
        let up = self.ask != 0 && app.drawn.hash[R_HELP] != 0;
        let me = Map { lost: false, ask: 0, ..self };
        // CHAN-29.2: nothing is read while what the page is made from is the same
        if !up && app.gate((me, cx.store.data().version(), cx.store.chan_version(), cx.dev.clock_min, at, app.set.units, app.set.show_hidden)) {
            let near = self.near(&mut app.near_list, cx.store, app.set.show_hidden);
            draw(me, app, lcd, cx, &near, at);
        }
        // once the map is whole (a key can stop its drawing), and still on the channel asked about
        if let Screen::Map(Map { ask: ask @ 1.., .. }) = app.screen {
            if app.drawn.hash[R_GATE] != 0 {
                ask_box(app, lcd, ask - 1);
            }
        }
    }

    fn hints(self, _: &App) -> Hints {
        if self.lost {
            hints!("BACK" "Back")
        } else if self.ask != 0 {
            hints!("OK" "Tune", UD "Choose", "BACK" "Cancel")
        } else if self.sel == Pick::NONE {
            hints!(UD "Zoom", "#" "Filter")
        } else if self.sel.chan {
            hints!("OK" "Tune", UD "Zoom", "#" "Filter") // (◀▶ Next is on the page, over the name)
        } else {
            hints!("OK" "Open", UD "Zoom", "#" "Filter")
        }
    }
}

/// The page made and its changed strips drawn; the nearest picked stays picked when a nearer one is heard (nothing
/// moves on its own).
#[inline(never)]
fn draw(me: Map, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>, near: &NearList, at: Pos) {
    let mut p = Page::empty();
    let sel = me.page(app, cx.store, near, at, &mut p);
    if sel != me.sel {
        app.screen = Screen::Map(Map { sel, ..me });
    }
    for i in 0..STRIPS {
        if lcd.input_pending() {
            app.drawn.hash[R_GATE] = 0; // the key first, then the rest
            return;
        }
        let y0 = w::SBAR_H + i as i32 * STRIP;
        let y1 = (y0 + STRIP).min(w::HINT_Y);
        if app.dirty(R_ROW + i, p.paint(None, y0, y1)) {
            // (its texts go on in the next strip)
            ferrite_ui::canvas::banded_part(lcd, 0, y0, W, y1 - y0, BG, |b| {
                p.paint(Some(b), y0, y1);
            });
        }
    }
}

/// Without a position: what is missing and where it is set.
pub(crate) fn no_position(app: &App) -> (&'static [u8], &'static [u8]) {
    if app.set.gps == crate::settings::GPS_OFF {
        (b"No position: GPS is off", b"0 6 1 GPS, 0 6 9 fixed")
    } else {
        (b"No position yet", b"0 6 9 sets a fixed one")
    }
}

impl Page {
    /// A blank page for [`Map::page`]. Made of zeros, then `sel` cleared: a constant with its None in it is 640 bytes
    /// of flash.
    #[inline(never)]
    pub(crate) fn empty() -> Page {
        let mut p = Page { marks: [(0, 0, 0); MARKS], n: 0, sel: Some(((0, 0, 0), None)), text: [Buf::new(); TEXTS], scale: 0, units: 0, far: 0, stations: 0, channels: 0 };
        p.sel = None;
        p
    }
}

/// The readback's (LINK-19): `map show=both rings="5 10 15 km" aprs=9 channels=5 farther=2 name="VA3TCJ" dist="2.9 km"
/// dir="S 160°" more="1 h 40 ago"`, or `map position=0`.
pub(crate) struct Shown {
    pub show: &'static str,
    pub rings: Buf<32>,
    pub counts: [u32; 3],
    /// Name, distance, direction, more.
    pub about: [Buf<32>; 4],
}

#[inline(never)]
pub(crate) fn shown(me: Map, app: &App, store: &impl ChannelStore) -> Option<Shown> {
    let at = here(store)?;
    let mut near = app.near_list;
    let near = me.near(&mut near, store, app.set.show_hidden);
    let mut p = Page::empty();
    me.page(app, store, &near, at, &mut p);
    let mut rings = Buf::<32>::new();
    for k in 1..=RINGS {
        if k > 1 {
            rings.push(b" ");
        }
        rings.push(p.ring_text(k).as_bytes());
    }
    let mut name = p.text[T_NAME];
    if TEXT_AT[T_NAME2].1 > 0 {
        if !name.is_empty() {
            name.push(b" ");
        }
        name.push(p.text[T_NAME2].as_bytes());
    }
    Some(Shown {
        show: ["both", "aprs", "channels"][me.show as usize % 3],
        rings,
        counts: [p.stations as u32, p.channels as u32, p.far as u32],
        about: [name, p.text[T_DIST], p.text[T_DIR], p.text[T_MORE]],
    })
}

#[cfg(test)]
impl Page {
    /// The marks as placed: pixels right of and above the middle; the one picked first, with its bearing when it is
    /// beyond the outer ring.
    pub(crate) fn placed(&self) -> (Picked, &[Mark]) {
        (self.sel, &self.marks[..self.n as usize])
    }
}
