//! Every page that shows, or keeps, one item of a list, while the list changes under it: one added above it, one deleted
//! above it, the item itself deleted, the list put in another order, or cleared. On the radio's own records, whose
//! writes are queued as on the radio ([`FlashStore::set_deferred`]): a change is asked for, the screen runs on, then it is
//! written.
//!
//! What must hold: the page is still on the same item or has closed; a key pressed then acts on that item or on nothing.
//!
//! **A new screen, question, options page or text entry** doesn't compile here until [`on_a_list`] and its fellows say
//! what it is: [`Tried`] with a page in [`PAGES`], or [`Exempt`] with the reason.

#[path = "../../../fuzz/src/aprs_screen.rs"]
#[allow(clippy::duplicate_mod)]
mod aprs_screen;

use aprs_screen::frame;
use ferrite_app::chan::{ChanWrite, Channel, ChannelStore};
use ferrite_app::data::{Contact, Data, Event, Op, Pos, RangePreset, Src, Waypoint, WpSrc, ZoneCfg};
use ferrite_app::radio_data::RadioData;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::screens::confirm::Ask;
use ferrite_app::screens::entry::{EntryFor, FreqSet};
use ferrite_app::screens::nav::Dest;
use ferrite_app::screens::opts::Of;
use ferrite_app::screens::text::TextFor;
use ferrite_app::screens::Screen;
use ferrite_app::settings::Settings;
use ferrite_app::App;
use ferrite_core::freq::mhz;
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, LiveAll};
use ferrite_store::sim::SimFlash;
use ferrite_store::{block, FlashStore};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::text::Buf;
use std::collections::BTreeSet;

type Store = FlashStore<SimFlash, RadioData>;

// ---- the radio ----

struct R {
    app: App,
    st: Store,
    fb: FrameBuffer,
    t: u32,
    live: LiveAll,
    dev: Device,
}

impl R {
    fn new() -> R {
        let mut app = App::new(Box::leak(Box::new(Settings::DEFAULT)), Box::leak(Box::new(AlertInfo::NONE)));
        let st = FlashStore::mount(SimFlash::new(), RadioData::new());
        st.set_deferred(true);
        let s = app.settings_mut();
        s.set_callsign(b"VE7ABC");
        s.aprs_mode = true;
        s.backlight = 0;
        st.extra.set_callsign(app.aprs_call().as_bytes());
        let mut r = R { app, st, fb: FrameBuffer::new(), t: 100_000, live: Default::default(), dev: Default::default() };
        r.step();
        r
    }

    /// What was asked for written, as the storage task does.
    fn write(&mut self) {
        while let Some(w) = self.app.pop_write() {
            assert!(self.st.apply(w));
        }
        while let Some(j) = self.st.next_job() {
            let _ = block(self.st.run(j)); // (false: what it was for has gone)
        }
    }

    /// A pass of the UI, nothing written yet.
    fn pass(&mut self) {
        self.t += 50;
        self.app.tick(self.t, &self.live, &self.st);
        while self.app.pop_cmd().is_some() {}
        self.app.render(&mut self.fb, &self.live, &self.dev, &self.st);
    }

    fn step(&mut self) {
        self.pass();
        self.write();
        self.pass();
    }

    fn key(&mut self, k: Key, hold: bool) {
        self.app.key_down(k, self.t, &self.st);
        for _ in 0..if hold { 20 } else { 1 } {
            self.pass();
        }
        self.app.key_up(k, self.t, &self.st);
        self.step();
    }

    /// Keys by letters: M MENU, m MENU held, B BACK, S ABC, U D L R, digits, # and *; > < the knob.
    fn keys(&mut self, s: &str) {
        for c in s.chars() {
            let k = match c {
                '>' | '<' => {
                    self.app.knob(if c == '>' { 1 } else { -1 }, self.t, &self.st);
                    self.step();
                    continue;
                }
                'M' | 'm' => Key::Menu,
                'B' => Key::Exit,
                'S' => Key::Slot,
                'U' => Key::Up,
                'D' => Key::Down,
                'L' => Key::Left,
                'R' => Key::Right,
                '#' => Key::Hash,
                '*' => Key::Star,
                d => Key::Digit(d.to_digit(10).unwrap() as u8),
            };
            self.key(k, c == 'm');
        }
    }

    fn ask(&mut self, op: Op) {
        assert!(self.st.request(op));
    }

    fn heard(&mut self, line: &str) {
        let f = frame(line.as_bytes()).unwrap();
        let me = self.app.aprs_call();
        self.t += 1000;
        self.st.extra.aprs.receive(&f, self.t / 1000, me.as_bytes(), &self.st.aprs_cfg());
        self.st.extra.changed();
    }

    fn message(&mut self, from: &str, text: &str) {
        assert!(self.st.message_to_us(from.as_bytes(), text.as_bytes(), b"", b"VE7ABC"));
        self.app.notify_message(from.as_bytes(), text.as_bytes());
    }

    fn acars(&mut self, reg: &str, text: &str) {
        let mut b = [0u8; 300];
        let f = ferrite_core::acars::Fields { mode: b'2', reg: reg.as_bytes(), ack: ferrite_core::acars::NAK, label: *b"H1", block: b'1', msgno: b"M09A", flight: b"AC0001", text: text.as_bytes(), more: false };
        let n = ferrite_core::acars::encode(&f, &mut b);
        self.t += 60_000;
        self.st.extra.acars.frame(&b[..n], mhz(131), self.t / 1000).unwrap();
    }

    /// The texts drawn (the toast's left out: it says what went).
    fn texts(&mut self) -> String {
        let mut l = ferrite_app::term::cmd::Line::new();
        let mut v = Vec::new();
        ferrite_app::uistate::each_line(&mut self.app, &self.st, &self.dev, &self.live, true, &mut l, &mut |x| v.push(s(x)));
        v.into_iter().filter(|x| !x.starts_with("toast")).collect::<Vec<_>>().join("\n")
    }

    fn page(&self) -> String {
        let mode = if let Screen::Browse(b) = self.app.screen() { format!(" {:?}", b.mode) } else { String::new() };
        format!("{} {}{mode}", ferrite_app::uistate::id(self.app.screen()), self.app.screen().name())
    }

    /// Every record stored, each as a line, what a message would be sent to, and where slot A is.
    fn world(&self) -> Vec<String> {
        let d = &self.st;
        let mut v = Vec::new();
        v.extend((0..d.contacts()).filter_map(|i| d.contact(i)).map(|c| format!("contact {} {}", s(c.call.as_bytes()), s(c.name.as_bytes()))));
        v.extend((0..d.waypoints()).filter_map(|i| d.waypoint(i)).map(|w| format!("waypoint {} {:?}", s(w.name.as_bytes()), w.pos)));
        v.extend((0..d.presets()).filter_map(|i| d.preset(i)).map(|p| format!("range {} {} {} {} {} {}", s(p.name.as_bytes()), p.start, p.end, p.step, p.mode, p.resume)));
        v.extend((0..d.count()).filter_map(|i| d.by_number(i)).map(|c| format!("channel {} {}. {} {:?} {} zone {}", s(c.name()), c.num, c.rx, c.cfg, c.flags, c.zone)));
        v.extend((0..d.zones()).filter_map(|i| d.zone_name(i).map(|n| format!("zone {i}. {}", s(n.as_bytes())))));
        v.extend((0..d.messages()).filter_map(|i| d.message(i)).map(|m| format!("message {} {}", s(m.peer.as_bytes()), s(m.text.as_bytes()))));
        let to = d.draft().to;
        if !to.is_empty() {
            v.push(format!("writing to {}", s(to.as_bytes())));
        }
        // (with the channel or the event it is of)
        let f = self.app.slot(0).freq();
        let c = PLACES.iter().zip(1..).find(|x| channel_rx(10 * x.1) == f).map(|x| x.0.to_string());
        let e = (1..7).map(event).find(|e| e.freq == f).map(|e| s(e.text.as_bytes()));
        v.push(format!("slot A on {f} {}", c.or(e).unwrap_or_default()));
        v
    }
}

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

// ---- the lists ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    /// One more, before the item picked.
    Added,
    /// The first of the list deleted.
    Before,
    /// The item picked deleted.
    Itself,
    /// The others put after it, or before it.
    Order,
    Cleared,
}

const CHANGES: [Change; 5] = [Change::Added, Change::Before, Change::Itself, Change::Order, Change::Cleared];

/// A list the changes are made to. Its items are known by their names; `change` is None when the list can't change so.
struct List {
    seed: fn(&mut R),
    names: fn(&R) -> Vec<String>,
    change: fn(&mut R, Change, &str) -> bool,
}

const CALLS: [&str; 5] = ["VE7KAA", "VE7KBB", "VE7KCC", "VE7KDD", "VE7KEE"];

fn contact(call: &str) -> Op {
    Op::SaveContact(Contact { call: Buf::from(call.as_bytes()), name: Buf::from(&call.as_bytes()[3..]) })
}

const CONTACTS: List = List {
    seed: |r| CALLS.iter().for_each(|c| r.ask(contact(c))),
    names: |r| (0..r.st.contacts()).filter_map(|i| r.st.contact(i)).map(|c| s(c.call.as_bytes())).collect(),
    change: |r, c, me| {
        let l = (CONTACTS.names)(r);
        let del = |r: &mut R, c: &str| r.ask(Op::DeleteContact(Buf::from(c.as_bytes())));
        match c {
            Change::Added => r.ask(contact("AA1AA")),
            Change::Before => del(r, &l[0]),
            Change::Itself => del(r, me),
            Change::Order => {
                del(r, &l[0]);
                del(r, &l[1]);
                r.ask(contact("ZZ9ZZ"));
            }
            Change::Cleared => l.iter().for_each(|c| del(r, c)),
        }
        true
    },
};

const PLACES: [&str; 5] = ["ALFA", "BRAVO", "CHARLIE", "DELTA", "ECHO"];

fn place(name: &str) -> Waypoint {
    let k = name.bytes().map(|b| b as i32).sum::<i32>();
    Waypoint { name: Buf::from(name.as_bytes()), pos: Pos { lat: 490_000_000 + k * 10_000, lon: -1_230_000_000 }, src: WpSrc::Link }
}

const WAYPOINTS: List = List {
    seed: |r| PLACES.iter().for_each(|n| assert!(r.st.add_waypoint(&place(n)))),
    names: |r| (0..r.st.waypoints()).filter_map(|i| r.st.waypoint(i)).map(|w| s(w.name.as_bytes())).collect(),
    change: |r, c, me| {
        let l = (WAYPOINTS.names)(r);
        match c {
            Change::Added => assert!(r.st.add_waypoint(&place("FOXTROT"))),
            Change::Before => r.ask(Op::DeleteWaypoint(0)),
            Change::Itself => r.ask(Op::DeleteWaypoint(l.iter().position(|n| n == me).unwrap() as u16)),
            Change::Order => {
                r.ask(Op::DeleteWaypoint(l.len() as u16 - 1));
                r.write();
                assert!(r.st.add_waypoint(&place(l.last().unwrap())));
            }
            Change::Cleared => l.iter().for_each(|_| {
                r.ask(Op::DeleteWaypoint(0));
                r.write();
            }),
        }
        true
    },
};

fn range(k: usize) -> RangePreset {
    RangePreset { name: Buf::from(format!("RANGE{k}").as_bytes()), start: mhz(430 + k as u32), end: mhz(440 + k as u32), step: 10, mode: 0, narrow: true, skips: 0, resume: 0 }
}

const RANGES: List = List {
    seed: |r| {
        while r.st.presets() > 0 {
            r.ask(Op::DeletePreset(0));
            r.write();
        }
        for k in 0..6 {
            assert!(r.st.add_preset(&range(k)));
            r.write();
        }
        r.ask(Op::DeletePreset(0)); // (a place free before the others: a new one takes it)
    },
    names: |r| (0..r.st.presets()).filter_map(|i| r.st.preset(i)).map(|p| s(p.name.as_bytes())).collect(),
    change: |r, c, me| {
        let l = (RANGES.names)(r);
        match c {
            Change::Added => r.ask(Op::NewPreset),
            Change::Before => r.ask(Op::DeletePreset(0)),
            Change::Itself => r.ask(Op::DeletePreset(l.iter().position(|n| n == me).unwrap() as u8)),
            Change::Order => {
                r.ask(Op::DeletePreset(1));
                r.write();
                r.ask(Op::DeletePreset(0));
                r.write();
                r.ask(Op::NewPreset);
            }
            Change::Cleared => l.iter().for_each(|_| {
                r.ask(Op::DeletePreset(0));
                r.write();
            }),
        }
        true
    },
};

fn channel_rx(num: u16) -> u32 {
    mhz(146) + num as u32 * 1000
}

fn channel(name: &str, num: u16, zone: u16) -> ChanWrite {
    let mut n = [0; 16];
    n[..name.len()].copy_from_slice(name.as_bytes());
    ChanWrite::Put { ch: Channel { num, zone, rx: channel_rx(num), name: n, cfg: Default::default(), flags: 0, tones: 0 }, from: None }
}

const CHANNELS: List = List {
    seed: |r| {
        while r.st.zones() > 0 {
            r.ask(Op::DeleteZone(r.st.zones() - 1));
            r.write();
        }
        assert!(r.st.add_zone(b"HOME", &ZoneCfg::default()));
        assert!(r.st.add_zone(b"OTHER", &ZoneCfg::default()));
        r.write();
        while let Some(c) = r.st.by_number(0) {
            assert!(r.st.apply(ChanWrite::Delete(c.num)));
            r.write();
        }
        for (i, n) in PLACES.iter().enumerate() {
            assert!(r.st.apply(channel(n, 10 + 10 * i as u16, 0)));
            r.write();
        }
    },
    names: |r| (0..r.st.count()).filter_map(|i| r.st.by_number(i)).map(|c| s(c.name())).collect(),
    change: |r, c, me| {
        let all: Vec<Channel> = (0..r.st.count()).filter_map(|i| r.st.by_number(i)).collect();
        let del = |r: &mut R, c: &Channel| assert!(r.st.apply(ChanWrite::Delete(c.num)));
        match c {
            Change::Added => assert!(r.st.apply(channel("FOXTROT", 5, 0))),
            Change::Before => del(r, &all[0]),
            Change::Itself => del(r, all.iter().find(|c| s(c.name()) == me).unwrap()),
            Change::Order => {
                let c = all[0];
                assert!(r.st.apply(ChanWrite::Put { ch: Channel { num: 90, ..c }, from: Some(c.num) }));
            }
            Change::Cleared => all.iter().for_each(|c| {
                del(r, c);
                r.write();
            }),
        }
        true
    },
};

/// Zones are known by their numbers, which don't move: only deleting them can change what a page is on.
const ZONES: List = List {
    seed: |r| {
        while r.st.zones() > 0 {
            r.ask(Op::DeleteZone(r.st.zones() - 1));
            r.write();
        }
        for n in PLACES {
            assert!(r.st.add_zone(n.as_bytes(), &ZoneCfg::default()));
            r.write();
        }
        assert!(r.st.apply(channel(PLACES[2], 30, 2)));
    },
    names: |r| (0..r.st.zones()).filter_map(|i| r.st.zone_name(i)).map(|n| s(n.as_bytes())).filter(|n| !n.is_empty()).collect(),
    change: |r, c, me| {
        let at = (0..r.st.zones()).find(|&i| r.st.zone_name(i).is_some_and(|n| s(n.as_bytes()) == me));
        match c {
            // (one before the last keeps its record; only the last goes)
            Change::Itself | Change::Cleared => (if c == Change::Itself { at.unwrap() } else { 0 }..r.st.zones()).rev().for_each(|z| {
                r.write();
                r.ask(Op::DeleteZone(z));
            }),
            _ => return false,
        }
        true
    },
};

const STATIONS: List = List {
    seed: |r| CALLS.iter().rev().for_each(|c| hear(r, c)),
    names: |r| (0..r.st.stations()).filter_map(|i| r.st.station(i)).map(|c| s(c.call.as_bytes())).collect(),
    change: |r, c, _| {
        match c {
            Change::Added => hear(r, "VE7KZZ"),
            Change::Order => hear(r, CALLS[4]),
            Change::Cleared => r.ask(Op::ClearHeard),
            _ => return false, // (none goes alone)
        }
        true
    },
};

fn hear(r: &mut R, call: &str) {
    r.heard(&format!("{call}>APRS,WIDE2-1:!4903.50N/12311.12W-{call} here"));
}

/// The conversations: their stations, the newest first.
const CHATS: List = List {
    seed: |r| {
        for c in CALLS.iter().rev() {
            r.message(c, &format!("from {c}"));
            r.write();
        }
    },
    names: |r| {
        let mut v: Vec<String> = Vec::new();
        for m in (0..r.st.messages()).filter_map(|i| r.st.message(i)) {
            let p = s(m.peer.as_bytes());
            if !v.contains(&p) {
                v.push(p);
            }
        }
        v
    },
    change: |r, c, me| {
        let l = (CHATS.names)(r);
        let del = |r: &mut R, c: &str| r.ask(Op::DeleteFrom(Buf::from(c.as_bytes())));
        match c {
            Change::Added => r.message("VE7KZZ", "from VE7KZZ"),
            Change::Before => del(r, &l[0]),
            Change::Itself => del(r, me),
            Change::Order => r.message(&l[4], &format!("again from {}", l[4])),
            Change::Cleared => r.ask(Op::ClearMessages),
        }
        true
    },
};

const WORDS: [&str; 5] = ["echo msg", "delta msg", "charlie msg", "bravo msg", "alfa msg"];

/// One conversation's messages, the newest first.
const MESSAGES: List = List {
    seed: |r| {
        for w in WORDS.iter().rev() {
            r.message("VE7KAA", w);
            r.write();
        }
    },
    names: |r| (0..r.st.messages()).filter_map(|i| r.st.message(i)).map(|m| s(m.text.as_bytes())).collect(),
    change: |r, c, me| {
        let l = (MESSAGES.names)(r);
        match c {
            Change::Added => r.message("VE7KAA", "foxtrot msg"),
            Change::Before => r.ask(Op::DeleteMessage(0)),
            Change::Itself => r.ask(Op::DeleteMessage(l.iter().position(|n| n == me).unwrap() as u16)),
            Change::Order => return false,
            Change::Cleared => r.ask(Op::ClearMessages),
        }
        true
    },
};

fn event(k: u32) -> Event {
    Event { part: 0, src: Src::Dtmf, ago_s: 0, freq: mhz(147) + k * 1000, slot: 0, unread: true, id: 0, x: 0, y: 0, pos: None, name: Buf::new(), text: Buf::from(format!("5550{k}").as_bytes()) }
}

const EVENTS: List = List {
    seed: |r| {
        for k in 1..6 {
            assert!(r.st.log(&event(k)));
            r.write();
        }
    },
    names: |r| (0..r.st.events()).filter_map(|i| r.st.event(i)).map(|e| s(e.text.as_bytes())).collect(),
    change: |r, c, _| {
        match c {
            Change::Added => assert!(r.st.log(&event(6))),
            Change::Cleared => r.ask(Op::ClearLog),
            _ => return false, // (none goes alone)
        }
        true
    },
};

const ACARS: List = List {
    seed: |r| (1..6).for_each(|k| r.acars(&format!("C-FAA{k}"), &format!("TEXT {k}"))),
    names: |r| {
        let l = r.st.acars().unwrap();
        (0..l.len()).filter_map(|i| l.get(i, &mut [])).map(|(m, _)| s(m.reg())).collect()
    },
    change: |r, c, _| {
        match c {
            Change::Added => r.acars("C-FAA9", "TEXT 9"),
            _ => return false, // (none goes alone; the oldest makes room, which `the_oldest_read_makes_room` has)
        }
        true
    },
};

// ---- the pages ----

/// A page over a list with its third item picked: how it is opened, and the keys tried on it.
struct Page {
    name: &'static str,
    list: &'static List,
    open: Dest,
    /// From the list as it opens to the page, by keys.
    keys: &'static str,
    /// The page draws its item's name.
    named: bool,
    acts: &'static [&'static str],
}

const fn page(name: &'static str, list: &'static List, open: Dest, keys: &'static str, named: bool, acts: &'static [&'static str]) -> Page {
    Page { name, list, open, keys, named, acts }
}

const PAGES: &[Page] = &[
    // APRS-40, MENU-23
    page("contact options", &CONTACTS, Dest::Contacts, ">>m", false, &["M5M", ">MM"]),
    page("contact delete?", &CONTACTS, Dest::Contacts, ">>m>M", false, &["M"]),
    page("contact name", &CONTACTS, Dest::Contacts, ">>mM", false, &["5M"]),
    // GPS-10.2, GPS-11, GPS-12
    page("go to a waypoint", &WAYPOINTS, Dest::Waypoints, ">>M", true, &["m>>>>>MM"]),
    page("waypoint options", &WAYPOINTS, Dest::Waypoints, ">>m", false, &[">>>>>MM"]),
    page("waypoint delete?", &WAYPOINTS, Dest::Waypoints, ">>m>>>>>M", false, &["M"]),
    page("go to, delete?", &WAYPOINTS, Dest::Waypoints, ">>Mm>>>>>M", false, &["M"]),
    // SCAN-4, MENU-23, MENU-31
    page("range editor", &RANGES, Dest::RangePresets, ">>M", true, &["DDD>", "M5M"]),
    page("range name", &RANGES, Dest::RangePresets, ">>MM", false, &["5M"]),
    page("range start", &RANGES, Dest::RangePresets, ">>MDM", false, &["431500M"]),
    page("range delete?", &RANGES, Dest::RangePresets, ">>*", true, &["M"]),
    // CHAN-13, CHAN-22, EDIT-5
    page("channel actions", &CHANNELS, Dest::Browse, "M>>M", true, &["M", ">M5M", ">>M>M", ">>>M>M", ">>>>M", ">>>>>M", ">>>>>>M", "<MM"]),
    page("channel name", &CHANNELS, Dest::Browse, "M>>M>M", false, &["5M"]),
    page("channel move", &CHANNELS, Dest::Browse, "M>>M>>M", true, &[">M"]),
    page("channel number", &CHANNELS, Dest::Browse, "M>>M>>>M", true, &[">M"]),
    page("channel delete?", &CHANNELS, Dest::Browse, "M>>M<M", true, &["M"]),
    // CHAN-12
    page("zone editor", &ZONES, Dest::Zones, ">>S", false, &["M5M", "D>"]),
    page("zone name", &ZONES, Dest::Zones, ">>SM", false, &["5M"]),
    page("zone delete?", &ZONES, Dest::Zones, ">>*", true, &["M"]),
    // APRS-3.1, APRS-41
    page("station", &STATIONS, Dest::AprsHeard, ">>M", true, &["M", "mMM", "m>M5M", "m>>M"]),
    page("station options", &STATIONS, Dest::AprsHeard, ">>Mm", false, &["M", ">M5M", ">>M"]),
    // APRS-61.2, APRS-61.8, APRS-46.1
    page("conversation", &CHATS, Dest::AprsMessages, ">>M", true, &[]),
    page("chat options", &CHATS, Dest::AprsMessages, ">>m", false, &["MM"]),
    page("chat delete?", &CHATS, Dest::AprsMessages, ">>mM", false, &["M"]),
    page("message options", &MESSAGES, Dest::AprsMessages, "M<<m", false, &["MM"]),
    page("message delete?", &MESSAGES, Dest::AprsMessages, "M<<mM", false, &["M"]),
    // INBOX-10
    page("event", &EVENTS, Dest::EventLog, ">>M", true, &["#"]),
    // ACARS-7
    page("ACARS message", &ACARS, Dest::Acars, ">>M", true, &[]),
];

/// `p` opened on its list, and the item picked: the list's third (where the page says which one it is, that one).
fn opened(p: &Page) -> (R, String) {
    let mut r = R::new();
    (p.list.seed)(&mut r);
    r.write();
    r.step();
    let me = (p.list.names)(&r)[2].clone();
    r.keys("B"); // (used just now: a menu left alone closes)
    r.app.open(p.open);
    r.step();
    r.keys(p.keys);
    (r, me)
}

/// The records an act changed must be the item's own; what it added, too.
fn judge(was: &[String], now: &[String], me: &str, what: &str) {
    for x in was.iter().filter(|x| !now.contains(x) && !x.starts_with("slot")).chain(now.iter().filter(|x| !was.contains(x))) {
        // (a record renamed is told by the other of its pair)
        let own = |x: &str| x.contains(me);
        let kind = x.split(' ').next().unwrap();
        let pair = was.iter().filter(|y| !now.contains(y)).any(|y| y.starts_with(kind) && own(y));
        assert!(own(x) || pair, "{what}: {x:?} changed\nwas {was:#?}\nnow {now:#?}");
    }
}

/// See the module's text. Each page, each change, each act.
#[test]
fn a_page_stays_on_its_item() {
    let mut seen = BTreeSet::new();
    for p in PAGES {
        let mut acted = false;
        for c in CHANGES {
            for (k, act) in p.acts.iter().chain(if p.acts.is_empty() { &[""][..] } else { &[] }).enumerate() {
                let (mut r, me) = opened(p);
                let what = format!("{}, {c:?}, {act:?}, on {me}", p.name);
                let at = r.page();
                seen.insert(kind(r.app.screen()));
                let shown = r.texts();
                assert!(!p.named || shown.contains(&me), "{what}: opened on another\n{shown}");
                if k == 0 && c == CHANGES[0] {
                    check(r.app.screen(), &what);
                    // nothing moved: the keys do something to the item
                    let was = r.world();
                    r.keys(act);
                    judge(&was, &r.world(), &me, &what);
                    acted |= was != r.world();
                    (r, _) = opened(p);
                }
                let before = (p.list.names)(&r);
                if !(p.list.change)(&mut r, c, &me) {
                    continue;
                }
                r.pass(); // asked for, not written: the screen goes on
                r.write();
                let after = (p.list.names)(&r);
                assert!(before != after, "{what}: nothing changed");
                let was = r.world();
                if !after.contains(&me) {
                    // the item has gone. A key at once does nothing to another
                    // (written in steps, the page may have closed already: then the key is the list's)
                    if r.page() == at {
                        r.keys(&act.chars().next().map_or("M".into(), |c| c.to_string()));
                    }
                    judge(&was, &r.world(), &me, &format!("{what}, gone"));
                    let x = r.texts();
                    let other = after.iter().find(|n| r.page() == at && p.named && x.contains(*n));
                    assert_eq!(other, None, "{what}: gone, and still up on another: {at} {} {:?}\n{x}", r.page(), r.app.screen());
                    continue;
                }
                r.step();
                assert_eq!(r.page(), at, "{what}: closed");
                let x = r.texts();
                if p.named {
                    assert!(x.contains(&me), "{what}: its name has gone\n{x}");
                    assert!(!before.iter().any(|n| *n != me && x.contains(n)), "{what}: names another\n{x}");
                }
                r.keys(act);
                judge(&was, &r.world(), &me, &what);
            }
        }
        assert!(acted || p.acts.is_empty(), "{}: no act does anything", p.name);
    }
    assert_eq!(seen.iter().map(String::as_str).collect::<Vec<_>>(), TRIED, "what is said to be tried has a page, and the other way round");
}

/// LINK-71: a change is asked for and the key comes before it is written: both are queued, and the key's is written
/// after the change. It must still go to the item it was pressed on.
#[test]
fn a_key_before_the_write_stays_on_its_item() {
    before_the_write(&|p| !p.name.starts_with("range"));
}

/// The same for the range presets (MENU 0 1 4), kept by their places in the list until the write.
#[test]
#[ignore = "open: a range preset's change is queued with its place, not its record: one added or deleted before it in the queue moves it"]
fn a_key_before_the_write_stays_on_its_range() {
    before_the_write(&|p| p.name.starts_with("range"));
}

fn before_the_write(which: &dyn Fn(&Page) -> bool) {
    for p in PAGES.iter().filter(|p| which(p)) {
        for c in CHANGES {
            for act in p.acts {
                let (mut r, me) = opened(p);
                let was = r.world();
                // (a change made in steps is written on the way)
                if !(p.list.change)(&mut r, c, &me) {
                    continue;
                }
                // (gone: only the key that comes before the write was for the item)
                if act.len() > 1 && matches!(c, Change::Itself | Change::Cleared) {
                    continue;
                }
                let mid = (p.list.names)(&r);
                r.keys(act);
                r.write();
                let now = r.world();
                let l = (p.list.names)(&r);
                // what the change itself did, without the key
                let (mut q, _) = opened(p);
                (p.list.change)(&mut q, c, &me);
                q.write();
                let only = q.world();
                judge(&only, &now, &me, &format!("{}, {c:?}, {act:?}, on {me}, unwritten ({mid:?} then {l:?}, {} before)", p.name, was.len()));
            }
        }
    }
}

/// ACARS-2, ACARS-7: 16 messages are kept: the one being read is the oldest and makes room: its page closes.
#[test]
fn the_oldest_read_makes_room() {
    let (mut r, me) = opened(PAGES.iter().find(|p| p.name == "ACARS message").unwrap());
    let at = r.page();
    for k in 0..40 {
        r.acars(&format!("C-GB{k:02}"), "TEXT");
        r.step();
        if (ACARS.names)(&r).contains(&me) {
            assert!(r.texts().contains(&me), "after {k}");
        } else {
            assert_eq!((r.page().as_str(), at.as_str()), ("Acars ACARS", "Acars ACARS message"));
            return;
        }
    }
    panic!("never full");
}

/// GPS-12: the arrival alarm watches the waypoint gone to, asked at every moment: as another is asked for, before it is
/// written, and as it is written, before the next pass of the screen.
#[test]
fn the_arrival_alarm_keeps_its_waypoint() {
    for c in CHANGES {
        let (mut r, me) = opened(PAGES.iter().find(|p| p.name == "go to a waypoint").unwrap());
        let there = |r: &mut R| r.app.going_to(&r.st).flatten().map(|w| s(w.name.as_bytes()));
        assert_eq!(there(&mut r).as_ref(), Some(&me));
        let gone = matches!(c, Change::Itself | Change::Cleared);
        assert!((WAYPOINTS.change)(&mut r, c, &me));
        if !gone {
            assert_eq!(there(&mut r).as_ref(), Some(&me), "{c:?}: asked for");
        }
        r.write();
        assert_eq!(there(&mut r), (!gone).then(|| me.clone()), "{c:?}: written");
        r.step();
        assert_eq!(there(&mut r), (!gone).then_some(me), "{c:?}: a pass later");
    }
}

/// GPS-10: the same with one marked here, by the radio's own key: it goes on top once it is written.
#[test]
fn marking_here_keeps_the_one_gone_to() {
    let (mut r, me) = opened(PAGES.iter().find(|p| p.name == "go to a waypoint").unwrap());
    let g = ferrite_core::msg::GpsFix { on: true, fix: 3, used: 9, view: 12, lat: 492_000_000, lon: -1_231_000_000, alt_dm: 700, speed_kn10: 0, course10: 0, hdop10: 9, unix: 1_798_500_000, at_ms: r.t };
    r.st.extra.set_gps(&g, r.t);
    let there = |r: &mut R| r.app.going_to(&r.st).flatten().map(|w| s(w.name.as_bytes()));
    let n = r.st.waypoints();
    r.app.key_down(Key::Hash, r.t, &r.st);
    r.app.key_up(Key::Hash, r.t, &r.st);
    assert_eq!(there(&mut r).as_ref(), Some(&me), "asked for");
    r.pass();
    assert_eq!(there(&mut r).as_ref(), Some(&me), "a pass later");
    r.write();
    assert_eq!(r.st.waypoints(), n + 1, "marked");
    assert_eq!(there(&mut r).as_ref(), Some(&me), "written");
}

// ---- every screen says whether it keeps an item ----

enum Kept {
    /// Has a page in [`PAGES`].
    Tried,
    /// Why it needs none.
    #[allow(dead_code)]
    Exempt(&'static str),
}
use Kept::{Exempt, Tried};

/// All that is [`Tried`] below, as [`kind`] names it.
const TRIED: &[&str] = &[
    "Acars", "Aprs", "Browse", "Confirm DeleteChannel", "Confirm DeletePreset", "Confirm DeleteZone", "Entry Setting(RangeStart", "Gps", "Log", "Msgs", "Options Chat", "Options Contacts", "Options Msg", "Options Station",
    "Options Waypoints", "ScanLists", "Text Channel", "Text ContactName", "Text Preset", "Text Zone", "Zones",
];

/// A screen's name here: a question, options page, text or entry with what it is for.
fn kind(s: Screen) -> String {
    let x = match s {
        Screen::Options(o) => format!("Options {:?}", o.of),
        Screen::Confirm(c) => format!("Confirm {:?}", c.ask),
        Screen::Text(t) => format!("Text {:?}", t.to),
        Screen::Entry(e) => format!("Entry {:?}", e.to),
        s => ferrite_app::uistate::id(s).into(),
    };
    x.split(|c: char| c.is_ascii_digit()).next().unwrap().trim_end_matches('(').into()
}

/// A page of [`PAGES`] is on a screen said to be tried, and so are what it asks or edits.
fn check(s: Screen, what: &str) {
    assert!(matches!(on_a_list(s), Tried), "{what}: {s:?} is said to need no page");
}

/// No `_` here: a new screen must be put in.
fn on_a_list(s: Screen) -> Kept {
    const FIXED: Kept = Exempt("no list: settings, a state or fixed rows");
    const LIT: Kept = Exempt("a plain list: OK takes the row lit, nothing is kept over a key press");
    match s {
        Screen::Options(o) => options(o.of),
        Screen::Confirm(c) => ask(c.ask),
        Screen::Text(t) => text(t.to),
        Screen::Entry(e) => entry(e.to),
        Screen::Aprs(_) | Screen::Msgs(_) | Screen::Log(_) | Screen::Gps(_) | Screen::Browse(_) | Screen::Zones(_) | Screen::ScanLists(_) | Screen::Acars(_) => Tried,
        Screen::Home => Exempt("a slot keeps its channel by number (tests/max_a.rs, fish_*)"),
        Screen::Scan(_) => Exempt("the hit list's row follows its hit (scan tests)"),
        Screen::Sat(_) => Exempt("a satellite is kept by its catalogue number (sat tests: Console rewrites the list)"),
        Screen::Sstv(_) => Exempt("a picture is kept by its slot and number (fish-2's tests)"),
        Screen::AprsTraffic(_) => Exempt("the packet shown is kept by its number (traffic tests)"),
        Screen::Map(_) => Exempt("what is picked is kept by its callsign or number (map tests)"),
        Screen::Compose(_) => Exempt("the address book follows the station (theme_1.rs: the_address_book_keeps_the_station_picked)"),
        Screen::Save(_) => Exempt("a free number and a zone, checked when saved (theme_1.rs)"),
        Screen::ChEdit(_) | Screen::Value(_) | Screen::Tones(_) => Exempt("on the slot's channel: closes when the slot leaves it (theme_1.rs)"),
        Screen::MsgCard(_) => Exempt("the message is kept by its number (msgcard tests)"),
        Screen::Contacts(_) | Screen::AprsSent(_) | Screen::Recall(_) => LIT,
        Screen::QuickMsgs(_) | Screen::SameCodes(_) | Screen::Dtmf(_) => Exempt("fixed places: nothing moves them"),
        Screen::Hf(_) => Exempt("the frequency itself is kept"),
        Screen::Edit(_) | Screen::Quick(_) | Screen::QGrid(_) | Screen::Advanced(_) | Screen::Status(_) | Screen::Shortcut(_) => FIXED,
        Screen::Transmit(_) | Screen::TxRefused(_) | Screen::Emergency(_) | Screen::ExtendTx(_) => FIXED,
        Screen::Scope(_) | Screen::Probe(_) | Screen::Crossband(_) | Screen::Squelch(_) | Screen::Fox(_) | Screen::Alert(_) => FIXED,
        Screen::Group(_) | Screen::Setup(_) | Screen::Pin(_) | Screen::Info(_) | Screen::KeyTest(_) | Screen::Link(_) | Screen::Coming(_) => FIXED,
        Screen::PosEntry(_) | Screen::AutoReply(_) | Screen::SmartBeacon(_) | Screen::Permit(_) => FIXED,
    }
}

fn options(of: Of) -> Kept {
    match of {
        Of::Contacts | Of::Waypoints | Of::Station | Of::Chat | Of::Msg => Tried,
        Of::MsgSending | Of::MsgEnded => Exempt("as Of::Msg, the same rows"),
        Of::Log | Of::Heard | Of::Messages | Of::Gps | Of::Scope | Of::Channels | Of::AprsCard | Of::PagerCard => Exempt("on the whole list, no item"),
    }
}

fn ask(a: Ask) -> Kept {
    match a {
        Ask::DeleteChannel(_) | Ask::DeleteZone(_) | Ask::DeletePreset(_) => Tried,
        Ask::ToneTx(_) | Ask::CopyToVfo => Exempt("on the slot's channel (theme_1.rs)"),
        Ask::Reset { .. } | Ask::AcceptCal | Ask::ClearSkips | Ask::ClearRecent => Exempt("all of it, no item"),
    }
}

fn text(t: TextFor) -> Kept {
    match t {
        TextFor::Preset(_) | TextFor::Zone(_) | TextFor::Channel(_) | TextFor::ContactName => Tried,
        TextFor::ChannelName => Exempt("on the slot's channel (theme_1.rs)"),
        TextFor::SaveName | TextFor::ContactCall | TextFor::GridWaypoint => Exempt("a new one"),
        TextFor::DtmfName(_) => Exempt("a fixed place"),
        TextFor::Callsign | TextFor::PowerOn | TextFor::GridFixed | TextFor::Capcode | TextFor::Clock | TextFor::AprsPath | TextFor::ReplyTo => Exempt("a setting"),
    }
}

fn entry(e: EntryFor) -> Kept {
    match e {
        EntryFor::Setting(FreqSet::RangeStart(_) | FreqSet::RangeEnd(_)) => Tried,
        EntryFor::Setting(FreqSet::Aprs | FreqSet::Pager) => Exempt("a setting"),
        EntryFor::ChannelFreq | EntryFor::SplitTx | EntryFor::OffsetAmount => Exempt("on the slot's channel (theme_1.rs)"),
        EntryFor::Vfo | EntryFor::Channel | EntryFor::Repeater | EntryFor::ScopeCentre => Exempt("typed whole, no item"),
    }
}
