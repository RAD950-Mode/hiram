//! settings.json (LINK-85, decision 641): the settings record (LINK-3's `what` 1, `Settings` in its `Persist`
//! layout) described for apps that can't run Ferrite's code (Ferrite Pocket: Swift and Kotlin). Each setting the
//! record holds comes with its menu number, name and help line, its choices as the radio words them, and where its
//! bits are: an app reads a value by masking the record's bytes and matching a choice, and changes one by writing
//! that choice's bits under the mask, then writes the record back (`WRITE` what 1).
//!
//! Nothing about the settings is copied here; ferrite's own code answers, as Ferrite Console's core does it
//! (`console/core/src/settings.rs`): a scratch radio (ferrite-app's `App` over the sample store) is asked
//! - for the tree, names and help lines: the menu's own lists (`screens::groups`, `Group::items`);
//! - for each value: what the terminal's `get` shows;
//! - for each setting's choices: the knob turned on its menu row (`change`), and its kind by what the stepping does
//!   (round and round: a pick; stopping at the ends: a level; typed with `set`: text, read only here for now);
//! - for its bits: the record after each choice against the record before (the union of what changed is the mask);
//! - whether the link writes it (LINK-5): each choice's record through the link's own write rule
//!   (`link::settings_written`), the value read back.
//!
//! A setting whose choices move another setting's bits too, or whose bits don't say which choice it is, is read only
//! with a note: an app never guesses. Settings kept elsewhere (Watch, Battery Save, the APRS record's) are left out;
//! their names go in the group's note.

use ferrite_app::link::settings_written;
use ferrite_app::persist::{Persist, Sink, Source};
use ferrite_app::sample::Sample;
use ferrite_app::screens::groups::{Entry, Group};
use ferrite_app::screens::nav::Dest;
use ferrite_app::settings::{Settings, OWNER_MAX};
use ferrite_app::term::cmd::{self, Done};
use ferrite_app::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::Device;
use ferrite_ui::text::Buf;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The file's format name.
pub const FORMAT: &str = "ferrite-settings-1";
/// The note on a setting the link never writes (LINK-5); Console's words.
pub const RADIO_ONLY: &str = "changes only on the radio";
/// The most values a knob walk collects before the setting counts as typed (a frequency in 6.25 kHz steps).
const MANY: usize = 64;
/// What `set` is given to make it list a setting's values (or say why it can't).
const NOT_A_VALUE: &str = "~~~";
/// UI rule 13: a feature one radio lacks keeps its number, greyed with the radio that has it.
const OTHER_RADIO_ONLY: [&str; 2] = ["RT-950 only", "RM-08 only"];

/// This build's radio as the file names it.
pub fn radio_key() -> &'static str {
    if ferrite_core::model::MODEL.id == 2 { "rm08" } else { "rt950pro" }
}

/// How a setting is changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One of `choices`, round and round as the knob goes (a dropdown).
    Pick,
    /// One of `choices` in order, the knob stopping at the ends (a stepper).
    Level,
    /// Not changed from the file: `note` (or `hint`, for typed text) says why.
    Readonly,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Pick => "pick",
            Kind::Level => "level",
            Kind::Readonly => "readonly",
        }
    }
}

/// One choice: as the radio shows it, and its bits under the item's masks (one byte per mask, in `bytes` order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub value: Vec<u8>,
    /// Set only on the radio (LINK-5: the link's write keeps the radio's): a record may hold it, an app doesn't
    /// offer it (0 5 3's KISS, KISS-7).
    pub radio_only: bool,
}

/// One setting.
#[derive(Clone, Debug)]
pub struct Item {
    /// The menu number ("0 7 1"), or a text field's name ("owner.name").
    pub id: String,
    /// The menu number shown; empty for a field with none of its own.
    pub path: String,
    pub name: String,
    /// The third-level list it is in ("Sounds"), empty for a group's own row.
    pub sub: String,
    pub help: String,
    pub kind: Kind,
    pub note: String,
    /// What a typed value takes (the radio's own words).
    pub hint: String,
    /// Where its bits are: (record offset, mask).
    pub bytes: Vec<(usize, u8)>,
    pub choices: Vec<Choice>,
    /// The default record's choice.
    pub default: Option<usize>,
}

impl Item {
    fn new(id: &str, path: &str, name: &str, sub: &str, help: &str) -> Self {
        Item {
            id: id.into(),
            path: path.into(),
            name: name.into(),
            sub: sub.into(),
            help: help.into(),
            kind: Kind::Readonly,
            note: String::new(),
            hint: String::new(),
            bytes: Vec::new(),
            choices: Vec::new(),
            default: None,
        }
    }

    /// The choice a record holds: its bits under the masks matched against each choice's.
    pub fn choice_in(&self, rec: &[u8]) -> Option<usize> {
        let v: Vec<u8> = self.bytes.iter().map(|&(o, m)| rec.get(o).map_or(0, |b| b & m)).collect();
        self.choices.iter().position(|c| c.value == v)
    }

    /// `rec` with choice `i`'s bits written under the masks.
    pub fn write(&self, rec: &mut [u8], i: usize) {
        for (&(o, m), v) in self.bytes.iter().zip(&self.choices[i].value) {
            rec[o] = rec[o] & !m | v & m;
        }
    }
}

/// A settings group (MENU 0 n), or the owner card.
#[derive(Clone, Debug)]
pub struct GroupOut {
    pub path: String,
    pub name: String,
    pub note: String,
    pub items: Vec<Item>,
}

/// One radio's part of the file.
#[derive(Clone, Debug)]
pub struct Radio {
    pub key: &'static str,
    pub record_len: usize,
    pub layout: u16,
    pub default: Vec<u8>,
    pub groups: Vec<GroupOut>,
}

struct Bytes(Vec<u8>);

impl Sink for Bytes {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

struct Rd<'a> {
    b: &'a [u8],
    n: usize,
}

impl Source for Rd<'_> {
    fn take(&mut self, out: &mut [u8]) -> bool {
        match self.b.get(self.n..self.n + out.len()) {
            Some(s) => {
                out.copy_from_slice(s);
                self.n += out.len();
                true
            }
            None => false,
        }
    }
}

/// The record as the link reads it (`settings_record`): the PIN and its counters as zeros (LINK-7).
pub fn record_of(s: &Settings) -> Vec<u8> {
    let m = Settings { pin: 0, pin_misses: 0, pin_wait: 0, ..*s };
    let mut b = Bytes(Vec::new());
    m.save(&mut b);
    b.0
}

/// The settings a record holds, over the defaults, as the radio loads one.
pub fn settings_of(rec: &[u8]) -> Settings {
    let mut s = Settings::DEFAULT;
    s.load(&mut Rd { b: rec, n: 0 });
    s
}

/// A callsign for walks: CW ID (0 8 6 2) won't step without one (VOX-10).
fn with_call(mut s: Settings) -> Settings {
    if s.callsign.is_empty() {
        s.set_callsign(b"N0CALL");
    }
    s
}

/// "0 7 1".
pub fn path_text(p: &[u8]) -> String {
    let mut s = String::from("0");
    for x in p {
        let _ = write!(s, " {x}");
    }
    s
}

fn items(g: u8, sub: u8) -> ferrite_app::screens::groups::Items {
    Group { g, sub, row: 0 }.items()
}

fn help_text(e: &Entry) -> String {
    e.help().map(|t| ferrite_app::text::load(t).as_str().to_string()).unwrap_or_default()
}

/// The menu's leaves in menu order: path, name, help, and the third-level list's name.
fn leaves() -> Vec<(Vec<u8>, &'static str, String, &'static str)> {
    let mut out = Vec::new();
    for g in 1..=9u8 {
        for (i, e) in items(g, 0).iter().enumerate() {
            let m = i as u8 + 1;
            let sub = items(g, m);
            if sub.is_empty() {
                out.push((vec![g, m], e.name(), help_text(&e), ""));
            } else {
                for (j, s) in sub.iter().enumerate() {
                    out.push((vec![g, m, j as u8 + 1], s.name(), help_text(&s), e.name()));
                }
            }
        }
    }
    out
}

fn group_name(g: u8) -> String {
    let mut b = Buf::<32>::new();
    Dest::Group(g).heading(&mut b);
    String::from_utf8_lossy(b.as_bytes()).into_owned()
}

/// A dump's `set` lines (TERM-13) as values by id.
fn dump_values(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("set ") else { continue };
        let clean = |v: &str| v.rfind("  # ").map_or(v, |i| &v[..i]).trim_end().to_string();
        // the id is "0" then two or three numbers; the value follows
        let w: Vec<&str> = rest.split(' ').collect();
        for n in [4usize, 3] {
            if w.len() > n && w[..n].iter().all(|x| x.parse::<u8>().is_ok()) && w[0] == "0" {
                out.insert(w[..n].join(" "), clean(&w[n..].join(" ")));
                break;
            }
        }
    }
    out
}

/// A radio in memory to ask: ferrite's App over the sample store, driven by the terminal's commands and the keys
/// and knob as a person would (Console's scratch radio, without the link session).
pub struct Scratch {
    app: App,
    store: Sample,
    dev: Device,
    t: u32,
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

impl Scratch {
    pub fn new() -> Self {
        let set = Box::leak(Box::new(Settings::DEFAULT));
        let alert = Box::leak(Box::new(ferrite_app::screens::alert::AlertInfo::NONE));
        let mut sc = Scratch { app: App::new(set, alert), store: Sample::new(), dev: Device { tx_built: true, ..Device::default() }, t: 1000 };
        let dev = sc.dev;
        sc.app.note_device(&dev); // a tx build's menu (0 8 8 6 and 0 8 8 7 are greyed on a receive build)
        sc.drain();
        sc
    }

    fn drain(&mut self) {
        while self.app.pop_cmd().is_some() {}
        while let Some(w) = self.app.pop_write() {
            self.store.apply(w);
        }
    }

    pub fn load(&mut self, s: &Settings) {
        *self.app.settings_mut() = *s;
        self.app.go_home();
        self.drain();
    }

    /// For row `p`'s menu: channel-only mode (PIN-5) off, and the row's gate open ([`gate`]).
    fn load_for_row(&mut self, s: &Settings, p: &[u8]) {
        self.load(&gate(&Settings { chan_only: false, ..*s }, p));
    }

    pub fn settings(&self) -> Settings {
        *self.app.settings()
    }

    /// One terminal line: what it said, or its refusal.
    pub fn run(&mut self, line: &str) -> Result<String, String> {
        let r = cmd::run(&mut self.app, &self.store, &self.dev, line.as_bytes(), false);
        self.drain();
        match r {
            Ok(Done::Said(m)) => Ok(String::from_utf8_lossy(m.as_bytes()).into_owned()),
            Ok(_) => Ok(String::new()),
            Err(m) => Err(String::from_utf8_lossy(m.as_bytes()).into_owned()),
        }
    }

    fn dump(&mut self) -> BTreeMap<String, String> {
        let mut pos = cmd::DumpPos::default();
        let mut l = cmd::Line::new();
        let mut text = String::new();
        while cmd::dump_line(&self.app, &self.store, &self.dev, &mut pos, &mut l) {
            let line = String::from_utf8_lossy(l.as_bytes());
            if line.starts_with("# Zones") {
                break;
            }
            text.push_str(&line);
            text.push('\n');
        }
        dump_values(&text)
    }

    /// What `get` shows for a setting (None for a page), the dump's words for one with a byte outside ASCII.
    pub fn get(&mut self, p: &[u8], name: &str) -> Option<String> {
        let line = self.run(&format!("get {}", path_text(p))).unwrap_or_default();
        let head = format!("{} {}: ", path_text(p), name);
        let mut v = line.strip_prefix(&head).unwrap_or(&line).to_string();
        if v == "a page on the radio, not a setting" {
            return None;
        }
        if let Some(n) = v.strip_suffix(" (not the default)") {
            v = n.to_string();
        }
        if v.contains('?') {
            v = self.dump().remove(&path_text(p)).unwrap_or_else(|| v.replace("??", "\u{b0}"));
        }
        Some(v)
    }

    /// `set`, from home (TERM-17 refuses a setting open on the menu).
    pub fn set(&mut self, p: &[u8], value: &str) -> Result<String, String> {
        self.app.go_home();
        self.run(&format!("set {} {}", path_text(p), value))
    }

    fn tap(&mut self, k: Key) {
        self.app.key_down(k, self.t, &self.store);
        self.t += 20;
        self.app.key_up(k, self.t, &self.store);
        self.t += 20;
        self.drain();
    }

    fn knob(&mut self, d: i8) {
        self.app.knob(d, self.t, &self.store);
        self.t += 20;
        self.drain();
    }

    /// The menu open on this setting's row, as ▼ gets there.
    fn open_row(&mut self, p: &[u8]) -> bool {
        self.app.go_home();
        let (dest, row) = match *p {
            [g, m] => (Dest::Group(g), m - 1),
            [g, m, i] => (Dest::Sub(g, m), i - 1),
            _ => return false,
        };
        self.app.open(dest);
        self.drain();
        for _ in 0..row {
            self.tap(Key::Down);
        }
        matches!(self.app.screen(), Screen::Group(gr) if gr.row == row)
    }

    fn value(&mut self, p: &[u8], name: &str) -> String {
        self.get(p, name).unwrap_or_default()
    }

    /// The values the knob steps through on this row, and whether it stops at its ends (a level, lowest first;
    /// a round list from where the knob was).
    fn walk(&mut self, s: &Settings, p: &[u8], name: &str) -> (Vec<String>, bool) {
        self.load_for_row(s, p);
        let start = self.value(p, name);
        if !self.open_row(p) {
            return (vec![start], false);
        }
        let mut seen = vec![start.clone()];
        let mut level = false;
        for _ in 0..MANY {
            self.knob(1);
            let v = self.value(p, name);
            if Some(&v) == seen.last() {
                level = true;
                break;
            }
            if v == start {
                break;
            }
            seen.push(v);
        }
        if level {
            let mut down = vec![seen.last().cloned().unwrap_or_default()];
            for _ in 0..MANY {
                self.knob(-1);
                let v = self.value(p, name);
                if Some(&v) == down.last() {
                    break;
                }
                down.push(v);
            }
            down.reverse();
            seen = down;
        }
        (seen, level)
    }

    /// The knob on the row until it shows `want` (up, then down): the settings then (the theme and channel-only
    /// mode as `s` has them), or None.
    fn step_to(&mut self, s: &Settings, p: &[u8], name: &str, want: &str) -> Option<Settings> {
        self.load_for_row(s, p);
        if !self.open_row(p) {
            return None;
        }
        for d in [1, -1] {
            let begin = self.value(p, name);
            for _ in 0..MANY {
                let v = self.value(p, name);
                if v == want {
                    return Some(ungate(&self.settings(), s, p));
                }
                self.knob(d);
                let w = self.value(p, name);
                if w == v || w == begin {
                    break;
                }
            }
        }
        None
    }

    /// What row `p` shows on a radio holding record `rec`.
    fn shows(&mut self, rec: &[u8], p: &[u8], name: &str) -> Option<String> {
        self.load(&settings_of(rec));
        self.get(p, name)
    }

    /// Whether what the row shows follows the record (each bit k flipped in every byte, for k in 0..8).
    fn in_record(&mut self, rec: &[u8], p: &[u8], name: &str) -> bool {
        let base = self.shows(rec, p, name);
        (0..8).any(|k| {
            let flipped: Vec<u8> = rec.iter().map(|b| b ^ (1 << k)).collect();
            self.shows(&flipped, p, name) != base
        })
    }
}

/// Rows the menu greys until another setting allows them, turned with it on (the other put back after: Console's
/// Radio Settings sets them in any state): 0 7 1 2 Colour (the theme Colour, DISP-18.3), 0 7 4 7 Dark after (Dim on,
/// DISP-15.9).
fn gate(s: &Settings, p: &[u8]) -> Settings {
    match p {
        [7, 1, 2] => Settings { theme: ferrite_ui::theme::COLOR, ..*s },
        [7, 4, 7] => Settings { dim: true, ..*s },
        _ => *s,
    }
}

/// Settings `n` reached on a gated row, with the gate and channel-only mode as `s` had them.
fn ungate(n: &Settings, s: &Settings, p: &[u8]) -> Settings {
    let mut o = Settings { chan_only: s.chan_only, ..*n };
    match p {
        [7, 1, 2] => o.theme = s.theme,
        [7, 4, 7] => o.dim = s.dim,
        _ => {}
    }
    o
}

/// A text field (typed, read only here for now), with the radio's rules as its hint.
fn text_item(id: &str, path: &str, name: &str, sub: &str, help: &str, hint: String) -> Item {
    let mut it = Item::new(id, path, name, sub, help);
    it.hint = hint;
    it.note = "typed: its encoding is not described yet".into();
    it
}

fn chars_hint(max: usize) -> String {
    format!("Up to {max} characters")
}

/// What became of one menu row (one at a time: its size doesn't matter).
#[allow(clippy::large_enum_variant)]
enum Row {
    Item(Item),
    /// Shown on the menu, kept outside the settings record.
    Elsewhere,
}

/// One menu row described, from the default record `def`.
fn describe_row(sc: &mut Scratch, def: &[u8], p: &[u8], name: &str, help: &str, sub: &str) -> Option<Row> {
    let id = path_text(p);
    let ds = settings_of(def);
    let base = with_call(ds);
    sc.load(&base);
    sc.get(p, name)?; // a page, not a setting
    let mut it = Item::new(&id, &id, name, sub, help);
    let strip = |e: &str| e.strip_prefix(&format!("{name}: ")).unwrap_or(e).to_string();
    sc.load(&gate(&base, p));
    let refusal = sc.set(p, NOT_A_VALUE);
    let listed: Option<Vec<String>> =
        refusal.as_ref().err().and_then(|e| e.split(": one of ").nth(1)).map(|l| l.split(", ").map(str::to_string).collect());
    let refusal = match refusal {
        Err(e) if OTHER_RADIO_ONLY.iter().any(|w| e.ends_with(w)) => {
            it.note = OTHER_RADIO_ONLY.iter().find(|w| e.ends_with(**w)).copied().unwrap_or_default().into();
            return Some(Row::Item(it));
        }
        r => r,
    };
    if !sc.in_record(def, p, name) {
        return Some(Row::Elsewhere);
    }
    match refusal {
        Ok(_) => {
            sc.load(&base);
            it.hint = sc.set(p, &"~".repeat(200)).err().map(|e| strip(&e)).unwrap_or_default();
            it.note = "typed: its encoding is not described yet".into();
            return Some(Row::Item(it));
        }
        Err(e) if e.contains(RADIO_ONLY) || e.contains("can't be set yet") => {
            it.note = RADIO_ONLY.into();
            return Some(Row::Item(it));
        }
        Err(e) if e.contains(": one of ") => {}
        Err(e) => {
            sc.load(&base);
            let cur = sc.value(p, name);
            match sc.set(p, &cur) {
                Ok(_) => {
                    it.hint = strip(&e);
                    it.note = "typed: its encoding is not described yet".into();
                }
                Err(why) => it.note = strip(&why),
            }
            return Some(Row::Item(it));
        }
    }
    let (mut vals, mut level) = sc.walk(&base, p, name);
    if vals.len() >= MANY {
        sc.load(&base);
        it.hint = sc.set(p, &"~".repeat(200)).err().map(|e| strip(&e)).unwrap_or_default();
        it.note = "typed: its encoding is not described yet".into();
        return Some(Row::Item(it));
    }
    if !level {
        // a round list from its own first (what a record of zeros shows), as the menu lists it
        let zero = with_call(settings_of(&vec![0u8; def.len()]));
        if let Some(i) = sc.walk(&zero, p, name).0.first().and_then(|f| vals.iter().position(|v| v == f)) {
            vals.rotate_left(i);
        }
    }
    // Each choice's record, from the same base record (the row's own: 0 7 1 2 with the theme put back).
    sc.load_for_row(&base, p);
    let r0 = record_of(&ungate(&sc.settings(), &base, p));
    let mut recs = Vec::new();
    sc.load(&base);
    let now = sc.value(p, name);
    if vals.len() < 2 || !vals.contains(&now) {
        // The knob left the row on the way (0 7 7 2's On starts Low Power Mode at once): the values `set` lists,
        // each set from the defaults with the terminal's `set` (the knob walked to it, TERM-12).
        let Some(l) = listed.filter(|l| l.len() >= 2) else {
            return Some(Row::Item(readonly(it, "its menu row can't be walked here")));
        };
        for v in &l {
            sc.load(&base);
            let ok = sc.set(p, v).is_ok() && sc.value(p, name) == *v;
            if !ok {
                return Some(Row::Item(readonly(it, &format!("{v} can't be set from the defaults"))));
            }
            recs.push(record_of(&Settings { chan_only: base.chan_only, ..sc.settings() }));
        }
        vals = l;
        level = false; // the knob's ends weren't seen: a list
    } else {
        for v in &vals {
            match sc.step_to(&base, p, name, v) {
                Some(n) => recs.push(record_of(&n)),
                None => return Some(Row::Item(readonly(it, &format!("the knob never shows {v} from the defaults")))),
            }
        }
    }
    let mut mask = vec![0u8; def.len()];
    for r in &recs {
        for (m, (a, b)) in mask.iter_mut().zip(r.iter().zip(&r0)) {
            *m |= a ^ b;
        }
    }
    if mask.iter().all(|m| *m == 0) {
        return Some(Row::Elsewhere); // the knob changes what shows, not the record (APRS's frequency)
    }
    it.bytes = mask.iter().enumerate().filter(|(_, m)| **m != 0).map(|(o, m)| (o, *m)).collect();
    it.choices = vals
        .iter()
        .zip(&recs)
        .map(|(v, r)| Choice { label: v.clone(), value: it.bytes.iter().map(|&(o, m)| r[o] & m).collect(), radio_only: false })
        .collect();
    it.default = it.choice_in(def);
    it.kind = if level { Kind::Level } else { Kind::Pick };
    for (i, a) in it.choices.iter().enumerate() {
        if it.choices[..i].iter().any(|b| b.value == a.value) {
            return Some(Row::Item(readonly(it, "the record's bits don't tell its choices apart")));
        }
    }
    // Each choice written into the default record: loaded as the radio loads one, and through the link's write
    // rule (LINK-5) onto a radio with the defaults, the row must show it.
    let mut linked = Vec::new();
    for i in 0..it.choices.len() {
        let mut rec = def.to_vec();
        it.write(&mut rec, i);
        let label = it.choices[i].label.clone();
        if sc.shows(&rec, p, name).as_deref() != Some(label.as_str()) {
            return Some(Row::Item(readonly(it, "it follows other settings too: its bits alone don't give it")));
        }
        let back = record_of(&settings_written(&ds, &rec));
        linked.push(sc.shows(&back, p, name).as_deref() == Some(label.as_str()));
    }
    let others: Vec<usize> = (0..it.choices.len()).filter(|i| Some(*i) != it.default).collect();
    if others.iter().all(|&i| !linked[i]) {
        return Some(Row::Item(readonly(it, RADIO_ONLY)));
    }
    let kept: Vec<String> = others.iter().filter(|&&i| !linked[i]).map(|&i| it.choices[i].label.clone()).collect();
    for &i in &others {
        it.choices[i].radio_only = !linked[i];
    }
    if !kept.is_empty() {
        // APRS-29.2, KISS-7: KISS goes on only on the radio. Such choices stay (a record may hold one) and are
        // named in the note; an app doesn't offer them.
        it.note = format!("{} {RADIO_ONLY}: shown, not offered", kept.join(", "));
    }
    Some(Row::Item(it))
}

/// Two rows of one setting: the same bits and the same choices, both changeable.
pub fn is_same(a: &Item, b: &Item) -> bool {
    a.kind != Kind::Readonly && b.kind != Kind::Readonly && a.bytes == b.bytes && a.choices == b.choices
}

fn readonly(mut it: Item, why: &str) -> Item {
    it.kind = Kind::Readonly;
    it.note = why.into();
    it
}

/// This build's radio described.
pub fn describe() -> Radio {
    let def = record_of(&Settings::DEFAULT);
    let mut sc = Scratch::new();
    let mut groups: Vec<GroupOut> = (1..=9)
        .map(|g| GroupOut { path: format!("0 {g}"), name: group_name(g), note: String::new(), items: Vec::new() })
        .collect();
    let mut elsewhere: Vec<Vec<&str>> = vec![Vec::new(); 9];
    for (p, name, help, sub) in leaves() {
        let g = p[0] as usize - 1;
        let id = path_text(&p);
        if id == "0 8 6 1" {
            groups[g].items.push(text_item(&id, &id, name, sub, &help, "Capitals, digits and /; up to 10".into()));
            continue;
        }
        match describe_row(&mut sc, &def, &p, name, &help, sub) {
            Some(Row::Item(it)) => groups[g].items.push(it),
            Some(Row::Elsewhere) => elsewhere[g].push(name),
            None => {}
        }
        if p == [7, 3, 2] {
            groups[g].items.push(text_item("pon_text", "", "Power-on text", sub, "Shown at power on when the message is Text.", chars_hint(16)));
        }
    }
    // Choices that move another setting's bits too: both read only (an app never writes one over the other). Two
    // rows of one setting (the RM-08's Bluetooth in 0 3 9 1 and 0 9 2 1: the same bits, the same choices) stay as
    // they are, each with a note naming the other.
    let all: Vec<(usize, usize)> = groups.iter().enumerate().flat_map(|(g, gr)| (0..gr.items.len()).map(move |i| (g, i))).collect();
    let mut shared: Vec<((usize, usize), String)> = Vec::new();
    for (n, &(ga, ia)) in all.iter().enumerate() {
        for &(gb, ib) in &all[n + 1..] {
            let (a, b) = (&groups[ga].items[ia], &groups[gb].items[ib]);
            let overlap = a.bytes.iter().any(|&(o, m)| b.bytes.iter().any(|&(p, k)| o == p && m & k != 0));
            if !overlap {
                continue;
            }
            let (same, na, nb) = (is_same(a, b), format!("{} {}", b.id, b.name), format!("{} {}", a.id, a.name));
            if same {
                groups[ga].items[ia].note = format!("the same setting as {na}");
                groups[gb].items[ib].note = format!("the same setting as {nb}");
            } else {
                shared.push(((ga, ia), na));
                shared.push(((gb, ib), nb));
            }
        }
    }
    for ((g, i), other) in shared {
        let it = &mut groups[g].items[i];
        it.kind = Kind::Readonly;
        let why = format!("changes with {other}");
        it.note = if it.note.is_empty() || !it.note.starts_with("changes with") { why } else { format!("{}, {}", it.note, other) };
    }
    for (g, names) in elsewhere.iter().enumerate() {
        if !names.is_empty() {
            groups[g].note = format!("Not in the settings record: {}.", names.join(", "));
        }
    }
    let owner = [("owner.name", "Name", "On the owner card (boot screen)."), ("owner.phone", "Phone", "On the owner card."), ("owner.email", "E-mail", "On the owner card.")];
    groups.push(GroupOut {
        path: "owner".into(),
        name: "Owner card".into(),
        note: "Setup's page 4 (SETUP-11); shown at boot when 0 7 3 3 Boot screen is Owner card.".into(),
        items: owner.iter().enumerate().map(|(i, (id, n, h))| text_item(id, "", n, "", h, chars_hint(OWNER_MAX[i]))).collect(),
    });
    groups.retain(|g| !g.items.is_empty() || !g.note.is_empty());
    Radio { key: radio_key(), record_len: def.len(), layout: ferrite_core::layout::LAYOUT_VERSION, default: def, groups }
}

// ---- JSON (written by hand: the workspace has no serde) ----

fn js(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// This radio's entry in `radios`: `"key": { ... }`, as one part file holds it.
pub fn radio_json(r: &Radio) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "    {}: {{", js(r.key));
    let _ = writeln!(o, "      \"recordLength\": {},", r.record_len);
    let _ = writeln!(o, "      \"layout\": {},", r.layout);
    let _ = writeln!(o, "      \"default\": {},", js(&hex(&r.default)));
    o.push_str("      \"groups\": [\n");
    for (gi, g) in r.groups.iter().enumerate() {
        let _ = writeln!(o, "        {{ \"path\": {}, \"name\": {}, \"note\": {}, \"items\": [", js(&g.path), js(&g.name), js(&g.note));
        for (ii, it) in g.items.iter().enumerate() {
            let bytes: Vec<String> = it.bytes.iter().map(|(off, m)| format!("{{\"offset\": {off}, \"mask\": {m}}}")).collect();
            let choices: Vec<String> =
                it.choices
                .iter()
                .map(|c| {
                    let ro = if c.radio_only { ", \"radioOnly\": true" } else { "" };
                    format!("{{\"label\": {}, \"value\": {}{ro}}}", js(&c.label), js(&hex(&c.value)))
                })
                .collect();
            let _ = write!(
                o,
                "          {{ \"id\": {}, \"path\": {}, \"name\": {}, \"sub\": {}, \"help\": {}, \"kind\": {}, \"note\": {}, \"hint\": {},\n            \"bytes\": [{}],\n            \"choices\": [{}],\n            \"default\": {} }}",
                js(&it.id),
                js(&it.path),
                js(&it.name),
                js(&it.sub),
                js(&it.help),
                js(it.kind.word()),
                js(&it.note),
                js(&it.hint),
                bytes.join(", "),
                choices.join(", "),
                it.default.map_or("null".into(), |d| d.to_string())
            );
            o.push_str(if ii + 1 < g.items.len() { ",\n" } else { "\n" });
        }
        o.push_str(if gi + 1 < r.groups.len() { "        ] },\n" } else { "        ] }\n" });
    }
    o.push_str("      ]\n    }");
    o
}

/// The whole file from the radios' parts (each `radio_json`'s text).
pub fn file_json(parts: &[String]) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "{{");
    let _ = writeln!(o, "  \"format\": {},", js(FORMAT));
    let _ = writeln!(o, "  \"firmware\": {},", js(ferrite_core::VERSION));
    o.push_str("  \"radios\": {\n");
    o.push_str(&parts.iter().map(|p| p.trim_end().to_string()).collect::<Vec<_>>().join(",\n"));
    o.push_str("\n  }\n}\n");
    o
}
