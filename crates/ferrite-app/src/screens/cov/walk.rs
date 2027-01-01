//! The walk: every screen and menu page the keys reach, found by pressing every key in every state found so far, and
//! each drawn over the extremes of what it can show. Nothing is asserted by hand: the harness fails on text cut off,
//! on one thing drawn over another and on pixels an earlier frame left (ferrite-ui's `clipcheck` and `overlap`).
//!
//! - **Found, not listed.** The roots are what the app itself lists: every destination ([`nav::ALL`], [`nav::MENU0`]),
//!   every settings list, every value editor. From there each key is tapped and held, the knob turned and PTT pressed;
//!   a state is new when its `Debug` text holds a pair of values not seen on that screen (`page: Edit`, `row: 3`). So a
//!   screen's new page is walked the day a key reaches it, and [`every_screen_and_page_is_reached`] reads the source's
//!   own enums to fail when none does.
//! - **Every key's redraw.** A key's frame is drawn over the one before it, so what it leaves behind shows ("left").
//! - **The world over it** ([`FACTORS`]): bands, signals, tags, records, units, clock, overlays, themes. Not the product:
//!   the rows of [`worlds`] hold every pair of two factors' values, and each state takes the next few.
//!
//! The same walk every run (the seeds are fixed). A failure prints the keys from the root (the shortest there is, the
//! search being breadth first) and the world's values that matter: the others are put back while it still fails.
//! `FERRITE_WALK_EVERY=1`: every key drawn from every state (default one in 4, others from the next state).
//! `FERRITE_WALK_WORLDS=N`: N worlds a state (default 2). `FERRITE_WALK_STATES=N`: N states a screen (default 40). `FERRITE_WALK_SHOTS=DIR`: a picture of each failure there.
//! `FERRITE_WALK_STATS=1`: what each test walked.

use super::*;
use crate::chan::{ChanWrite, Channel, ChannelStore};
use crate::screens::groups::{choices, put_choice, settable, SUBS};
use crate::screens::nav::{ALL, MENU0};
use crate::screens::confirm::Ask;
use crate::screens::entry::EntryFor;
use crate::screens::text::TextFor;
use crate::slot::{Item, SlotCfg, DCS_FLAG, GRID, QUICK};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::msg::{ModeLive, XbLive, SCOPE_BARS};
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet};
use std::format;

// ---- the steps ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Open(Dest),
    /// One of [`PLACES`].
    At(&'static str),
    Tap(Key),
    Hold(Key),
    Knob(i8),
    /// PTT down and left down.
    Ptt,
}

const KEYS: [Key; 22] = [
    Key::Menu,
    Key::Exit,
    Key::Up,
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Slot,
    Key::VfoMem,
    Key::Star,
    Key::Hash,
    Key::Digit(0),
    Key::Digit(1),
    Key::Digit(2),
    Key::Digit(3),
    Key::Digit(4),
    Key::Digit(5),
    Key::Digit(6),
    Key::Digit(7),
    Key::Digit(8),
    Key::Digit(9),
    Key::Side(1),
    Key::Side(2),
];

/// Every input from every state: the keys tapped and held (BACK's hold only goes home), the knob, PTT.
fn steps() -> impl Iterator<Item = Step> {
    let taps = KEYS.into_iter().map(Step::Tap);
    let holds = KEYS.into_iter().filter(|&k| k != Key::Exit).map(Step::Hold);
    taps.chain(holds).chain([Step::Knob(1), Step::Knob(-1), Step::Ptt])
}

/// A place's name and the way there.
type Place = (&'static str, fn(&mut T));

/// Where the walks start besides: what a key press alone doesn't lead to (a message comes, the tone hint, the slot on a
/// channel or on APRS), and pages so deep that the way there isn't walked. [`every_screen_and_page_is_reached`] says when
/// one is missing.
const PLACES: &[Place] = &[
    ("an emergency frequency", |t| {
        t.tune(mhz(121) + 50_000);
        t.app.screen = Screen::Emergency(crate::screens::transmit::Emergency { slot: 0, aprs: false });
        t.app.radio.t0 = t.app.now.wrapping_add(crate::screens::transmit::EMERGENCY_MS);
    }),
    ("the APRS frequency keyed by voice", |t| {
        t.tune(mhz(144) + 39_000);
        t.app.screen = Screen::Emergency(crate::screens::transmit::Emergency { slot: 0, aprs: true });
        t.app.radio.t0 = t.app.now.wrapping_add(crate::screens::transmit::EMERGENCY_MS);
    }),
    ("a message card", |t| t.app.notify_message(b"VE3WWW-15", b"Going by ferry (pier 7), please bring the big jacket, gloves, qpyj")),
    ("the APRS slot's page", |t| t.app.screen = crate::screens::qgrid::Page::Aprs.screen()),
    ("the APRS slot's options", |t| t.app.screen = options(crate::screens::opts::Of::AprsCard)),
    ("the pager slot's options", |t| t.app.screen = options(crate::screens::opts::Of::PagerCard)),
    ("a message on its way", |t| t.app.screen = options(crate::screens::opts::Of::MsgSending)),
    ("a message that failed", |t| t.app.screen = options(crate::screens::opts::Of::MsgEnded)),
    ("squelch held open", |t| {
        t.down(Key::Side(1), true);
        t.wait(700);
        t.knob(1);
    }),
    ("a key held on the key test", |t| {
        t.open(Dest::KeyTest);
        t.down(Key::Up, true);
        t.wait(1500);
    }),
    ("a split's frequency", |t| t.app.screen = Screen::Entry(crate::screens::entry::Entry::with_freq(EntryFor::SplitTx, mhz(1296) + 12_500))),
    ("a channel's frequency", |t| {
        t.open(Dest::ChannelEdit);
        t.app.screen = Screen::Entry(crate::screens::entry::Entry::new(EntryFor::ChannelFreq, None));
    }),
    ("the tone hint's question", |t| confirm(t, Ask::ToneTx(DCS_FLAG | 0o754))),
    ("the calibration's question", |t| confirm(t, Ask::AcceptCal)),
    ("the recent list's question", |t| confirm(t, Ask::ClearRecent)),
    ("the reset at power-on", |t| t.app.screen = Screen::Confirm(crate::screens::confirm::Confirm { ask: Ask::Reset { armed: false }, boot: true, since: 0 })),
    ("a tone found", |t| {
        t.open(Dest::ToneSearch);
        if let Screen::Probe(p) = &mut t.app.screen {
            (p.ask_tx, p.held, p.held_rssi, p.held_tone) = (true, mhz(1296) + 12_500, -33, DCS_FLAG | 0o754);
        }
    }),
    ("a scan's hits", |t| {
        t.open(Dest::Scan);
        if let Screen::Scan(s) = &mut t.app.screen {
            s.list = true;
        }
    }),
    (HEARD, |t| {
        t.open(Dest::BandScope);
        if let Screen::Scope(s) = &mut t.app.screen {
            (s.heard, s.listen) = (true, 3);
        }
    }),
    ("the SSB patch loading", |t| {
        t.app.radio.ssb_patch = true;
        t.open(Dest::HfMode);
        if let Screen::Hf(h) = &mut t.app.screen {
            h.loaded = false;
        }
    }),
    ("the map without a position", |t| {
        t.open(Dest::Map);
        t.app.screen = Screen::Map(crate::screens::map::Map { lost: true, ..crate::screens::map::Map::new() }); // (as its drawing sets it)
    }),
    ("a channel's name", |t| text(t, TextFor::ChannelName)),
    ("a stored channel's name", |t| text(t, TextFor::Channel(3))),
    ("a new channel's name", |t| text(t, TextFor::SaveName)),
    ("a contact's name", |t| text(t, TextFor::ContactName)),
    ("who auto reply answers", |t| text(t, TextFor::ReplyTo)),
];

const HEARD: &str = "the scope's trigger heard";

fn options(of: crate::screens::opts::Of) -> Screen {
    Screen::Options(crate::screens::opts::Options { of, row: 0, confirm: false })
}
fn confirm(t: &mut T, a: Ask) {
    crate::screens::confirm::ask(&mut t.app, a);
}
fn text(t: &mut T, f: TextFor) {
    crate::screens::text::open(&mut t.app, f, &t.s);
}

/// Where the walks start: every destination the app lists, each once.
fn roots() -> Vec<Dest> {
    let mut v: Vec<Dest> = ALL.to_vec();
    v.extend(MENU0.iter().map(|m| m.1));
    v.extend((1..=9).map(Dest::Group));
    v.extend(SUBS.iter().map(|s| Dest::Sub(s.0 .0, s.0 .1)));
    v.extend(QUICK.into_iter().chain(GRID).filter(|&i| i != Item::Advanced && !(crate::NO_BSAVE && i == Item::BatterySave)).map(Dest::value));
    v.extend([TextFor::PowerOn, TextFor::GridFixed, TextFor::GridWaypoint, TextFor::Capcode, TextFor::Clock, TextFor::AprsPath].map(Dest::Text));
    let mut seen = Vec::new();
    v.retain(|d| !seen.contains(d) && (seen.push(*d), true).1);
    v
}

// ---- the radio, kept and put back ----

/// A state of the whole test radio, to press the next key from. The App has no `Clone` (nothing on the radio copies
/// it), so its bytes are kept: it owns nothing on the heap (checked), and only one App ever runs.
struct Kept {
    app: Box<core::mem::MaybeUninit<App>>,
    set: crate::settings::Settings,
    alert: crate::screens::alert::AlertInfo,
    s: Box<core::mem::MaybeUninit<Sample>>,
    // Satellite data lives behind the App reference, outside the byte snapshot.
    alarm: Option<ferrite_core::sat::pass::Pass>,
    px: Vec<u16>,
    t: u32,
    live: LiveAll,
    dev: Device,
}

fn keep(t: &T) -> Kept {
    const { assert!(!core::mem::needs_drop::<App>() && !core::mem::needs_drop::<Sample>()) };
    let mut k = Kept { alarm: t.app.sat_data().alarm(), app: Box::new_uninit(), set: *t.app.set, alert: *t.app.alert_info, s: Box::new_uninit(), px: if t.blind { Vec::new() } else { t.fb.px.clone() }, t: t.t, live: t.live, dev: t.dev };
    // SAFETY: the bytes are kept, never used as an App or a Sample of their own; `put` copies them back over the one
    // they came from, and neither owns anything (above), so nothing is freed twice.
    unsafe {
        core::ptr::copy_nonoverlapping(&t.app, k.app.as_mut_ptr(), 1);
        core::ptr::copy_nonoverlapping(&t.s, k.s.as_mut_ptr(), 1);
    }
    k
}

fn put(t: &mut T, k: &Kept) {
    // SAFETY: as in `keep`: the same App and Sample, as they were.
    unsafe {
        core::ptr::copy_nonoverlapping(k.app.as_ptr(), &mut t.app, 1);
        core::ptr::copy_nonoverlapping(k.s.as_ptr(), &mut t.s, 1);
    }
    if t.app.sat_data().alarm() != k.alarm {
        t.app.sat_data_mut().expect("walk attaches satellite data").set_alarm(k.alarm);
    }
    *t.app.set = k.set;
    *t.app.alert_info = k.alert;
    if !k.px.is_empty() {
        t.fb.px.copy_from_slice(&k.px);
    }
    (t.t, t.live, t.dev) = (k.t, k.live, k.dev);
    ferrite_ui::theme::set(k.set.theme);
    ferrite_ui::theme::set_color(k.set.theme_color);
}

/// The radio the walks start from: it can transmit, the satellites are there and the clock is set. Its contrast isn't
/// looked at (six more drawings a state): the other tests and `contrast_walk` do that.
fn start() -> T {
    let mut t = T::ready();
    t.audit.off();
    t.app.set.set_callsign(b"VE3WWW");
    t.app.set.backlight = 0;
    let sats = ferrite_core::sat::data::Live::new(crate::sat::SimSats::new(crate::sat::sample()));
    t.app.sat_attach(Box::leak(Box::new(sats)));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(crate::sat::SIM_T0)), Some((454_000_000, -757_000_000, 70)));
    t.draw();
    t
}

/// The step taken, its frames drawn as the UI task draws them: while the key is down and once it is up.
fn go(t: &mut T, s: Step) {
    match s {
        Step::Open(d) => {
            t.app.open(d);
            t.wait(100);
            mode(t, false);
            t.wait(100);
        }
        Step::At(p) => {
            PLACES.iter().find(|x| x.0 == p).unwrap().1(t);
            t.wait(100);
            mode(t, p == HEARD);
            t.wait(100);
        }
        Step::Tap(k) => t.press(k, 100),
        Step::Hold(k) => t.press(k, 800),
        Step::Knob(d) => {
            t.knob(d);
            t.wait(500); // (past HOME-13's rest: what waits for the knob is drawn)
        }
        Step::Ptt => {
            t.ptt(true);
            (t.live.tx.keyed, t.live.tx.slot, t.live.tx.mic) = (t.app.radio.keyed.is_some(), t.app.active, 90);
            t.wait(200);
        }
    }
    while t.app.pop_cmd().is_some() {}
}

/// What the radio reports for the screen up (the modes only one screen runs), quiet or loud.
fn mode(t: &mut T, loud: bool) {
    let f = t.app.slots[t.app.active as usize].freq();
    let (rssi, tone) = if loud { (-33, DCS_FLAG | 0o754) } else { (-123, 0) };
    t.live.mode = match t.app.screen {
        Screen::Scope(_) => {
            let n = crate::screens::scope::bars_n(&t.app);
            let mut bars = [0u8; SCOPE_BARS];
            bars[..n].fill(37); // -123 dBm
            bars[n / 3] = if loud { 160 } else { 60 };
            ModeLive::Scope { centre: t.app.radio.centre, bars, n: n as u8, sweeps: 9, listen: if loud { f } else { 0 }, open: loud }
        }
        Screen::Probe(_) => ModeLive::Probe { freq: if loud { mhz(1296) + 12_500 } else { 0 }, rssi, tone },
        Screen::Hf(_) => ModeLive::Hf { freq: t.app.set.hf.freq, rssi, snr: loud as u8 * 45, si4732: true, loading: if loud { 255 } else { 47 } },
        Screen::Crossband(_) => ModeLive::Xb(XbLive { state: if loud { 1 } else { 0 }, run_s: 359_999, pass_s: 9999, idle_s: 9999, last_dir: 2, passes: 65_535, busy_s: 65_535, duty: 100, next_id_s: 600, rssi, reduced: loud, stopped: 0, strip: [9; ferrite_core::msg::XB_COLS] }),
        Screen::Sat(_) => ModeLive::Sat { rssi, open: loud },
        Screen::Acars(_) => ModeLive::Acars { freq: mhz(131) + 55_000, rssi, open: loud },
        _ if t.app.in_bcast_band(t.app.active) => ModeLive::Fm { freq: (f / 1000) as u16, ps: *b"Gypsy,Qj", rt: *b"Playing: Gypsy Queen, by Peggy Quigley (jazzy) [part 1/2], CJPQ!", rssi: if loud { 75 } else { 3 }, snr: loud as u8 * 45, stereo: loud, pty: 10, heard: true },
        _ => ModeLive::Off,
    };
}

// ---- what makes a state new ----

/// The state's values as its `Debug` text has them, by screen: `row: 3`, `page: Edit(0)` as `page: Edit`; a number
/// past 12 is "many" (a list scrolled, a time).
fn values(s: &str) -> Vec<String> {
    let screen = s.split(['(', ' ']).next().unwrap_or("");
    let mut v = std::vec![String::from(screen)];
    let mut field = "";
    for tok in s.split([' ', ',', '(', ')', '{', '}', '[', ']']).filter(|t| !t.is_empty()).skip(1) {
        if let Some(f) = tok.strip_suffix(':') {
            field = f;
        } else if let Ok(n) = tok.parse::<i64>() {
            v.push(if (0..=12).contains(&n) { format!("{field}: {n}") } else { format!("{field}: many") });
        } else {
            v.push(format!("{field}: {tok}"));
        }
    }
    v
}

#[derive(Default)]
struct Seen {
    pairs: BTreeSet<(String, String, String)>,
    /// States a screen, bounded ([`MAX_STATES`]).
    n: BTreeMap<String, usize>,
    max: usize,
}

/// States of one screen a test walks on from, at most: the text entries' letters would go on for ever.
/// (`FERRITE_WALK_STATES=N`: N.)
const MAX_STATES: usize = 40;

impl Seen {
    /// Whether the app's state is new (and now seen): a pair of values this screen didn't have yet, or a toast over it
    /// that no key gave there.
    fn new_state(&mut self, app: &App) -> bool {
        let v = values(&format!("{:?}", app.screen));
        let toast: String = app.toast.iter().flat_map(|t| t.head.as_bytes().iter().map(|&c| c as char)).filter(|c| !c.is_ascii_digit()).collect();
        let extra = format!("{toast}/{}", app.qmenu.is_some());
        let mut new = self.pairs.insert((v[0].clone(), String::from("toast"), extra));
        let mut first = false; // a value not seen at all is always kept
        for (i, a) in v.iter().enumerate().skip(1) {
            for b in &v[i..] {
                let n = self.pairs.insert((v[0].clone(), a.clone(), b.clone()));
                new |= n;
                first |= n && a == b;
            }
        }
        let n = self.n.entry(v[0].clone()).or_default();
        *n += new as usize;
        new && (first || *n <= self.max)
    }
}

// ---- the failures ----

#[derive(Default)]
struct Faults {
    lines: Vec<String>,
    seen: BTreeSet<String>,
}

fn digits_out(s: &str) -> String {
    s.chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// A clip's kind and place, the same for the same fault on other data (a help text too long for its box: each its own).
fn kind(c: &ferrite_ui::clipcheck::Clip) -> String {
    if matches!(c.kind, "lines" | "ended") {
        return format!("{} {}", c.kind, digits_out(&c.text));
    }
    format!("{} {} {}", c.context, c.kind, c.at.map_or_else(|| digits_out(&c.text), |a| format!("{}:{}", a.file(), a.line())))
}

impl Faults {
    /// The frames since the last look: each new kind of fault noted, with how to get there.
    fn look(&mut self, t: &mut T, how: impl Fn(&mut T, &str) -> String) {
        for c in ferrite_ui::clipcheck::take() {
            let k = kind(&c);
            if !self.seen.insert(k.clone()) {
                continue;
            }
            if let Some(dir) = std::env::var_os("FERRITE_WALK_SHOTS") {
                let name: String = format!("{}-{:03}-{}", ferrite_ui::fonts::UI, self.lines.len(), k).chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(110).collect();
                let test = String::from(std::thread::current().name().unwrap_or("")).replace("::", "-");
                let _ = t.fb.write_ppm(&std::path::Path::new(&dir).join(format!("{}-{name}.ppm", test.rsplit('-').next().unwrap_or(""))));
            }
            let at = how(t, &k);
            self.lines.push(format!("{c}\n      {at}"));
        }
    }

    fn done(self) {
        assert!(self.lines.is_empty(), "{} kinds of fault on the walk (each with the keys from its root):\n  {}", self.lines.len(), self.lines.join("\n  "));
    }
}

// ---- the walk ----

/// A state found: the root and the keys to it, and the radio in it (its panel not drawn).
struct State {
    path: Vec<Step>,
    kept: Kept,
}

fn path_text(p: &[Step]) -> String {
    p.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ")
}

/// Every state the keys reach, breadth first, the shortest way to each first. Nothing is drawn: a key costs microseconds,
/// so every test finds all of them and draws its share.
fn explore() -> Vec<State> {
    let mut t = start();
    t.blind = true;
    let home = keep(&t);
    let mut seen = Seen { max: env("FERRITE_WALK_STATES", MAX_STATES), ..Default::default() };
    let mut found: Vec<State> = Vec::new();
    for s in roots().into_iter().map(Step::Open).chain(PLACES.iter().map(|p| Step::At(p.0))) {
        put(&mut t, &home);
        go(&mut t, s);
        if seen.new_state(&t.app) {
            found.push(State { path: std::vec![s], kept: keep(&t) });
        }
    }
    let mut i = 0;
    while i < found.len() {
        for s in steps() {
            put(&mut t, &found[i].kept);
            go(&mut t, s);
            if seen.new_state(&t.app) {
                let path = found[i].path.iter().copied().chain([s]).collect();
                found.push(State { path, kept: keep(&t) });
            }
        }
        i += 1;
    }
    if std::env::var_os("FERRITE_WALK_STATS").is_some() {
        std::eprintln!("{} states: {:?}", found.len(), seen.n);
    }
    found
}

/// The state as a panel fresh from blank shows it, to draw the next step over.
fn drawn(t: &mut T, st: &State) -> Kept {
    put(t, &st.kept);
    t.app.redraw_all();
    t.draw();
    keep(t)
}

// ---- the world over a state ----

type Factor = (&'static str, u8, fn(&mut T, u8));

/// The widest name a channel has, letters down to the last row.
const NAME: &[u8; 16] = b"Glengarry Qpyj,g";

/// Settings that fill every tag: narrow, a DCS code both ways, a split, busy lockout.
fn full(rx: Freq10) -> SlotCfg {
    SlotCfg { mode: 1, narrow: true, rx_tone: DCS_FLAG | 0o754, tx_tone: DCS_FLAG | 0o754, offset: rx as i32 + 760_000, split: true, busy: 1, power: 2, ..crate::slot::DEFAULT_CFG }
}

/// What a screen shows besides its own state: each a name, how many values it has (0 the plain one) and how a value is
/// set. A new thing screens show is a line here; its pairs with all the others come by themselves.
const FACTORS: [Factor; 16] = [
    ("theme", 5, |t, v| t.app.set.theme = v),
    ("layout", 3, |t, v| t.app.set.layout = v),
    ("units", 3, |t, v| t.app.set.units = v),
    ("clock 12 h", 2, |t, v| (t.app.set.clock, t.dev.utc) = (v, v == 0)),
    ("coordinates", 4, |t, v| t.app.set.coord_fmt = v),
    ("band", 6, |t, v| {
        let f = match v {
            0 => return,
            1 => [mhz(1296) + 12_500, mhz(1240) + 98_750, mhz(1299) + 98_750],
            2 => [mhz(118) + 833, mhz(136) + 97_500, mhz(121) + 50_833],
            3 => [mhz(223) + 50_000, mhz(446) + 88_875, mhz(462) + 56_250],
            4 => [mhz(26) + 96_500, mhz(29) + 60_000, mhz(162) + 55_000],
            _ => [mhz(107) + 90_000, mhz(88) + 10_000, mhz(144) + 39_000],
        };
        for (s, f) in t.app.slots.iter_mut().zip(f) {
            s.vfo = f;
            s.cfg = full(f);
            s.vfo_mode = true;
            s.clar = -25;
        }
    }),
    ("channels", 2, |t, v| {
        for i in 0..if v == 0 { 0 } else { 3 } {
            let f = t.app.slots[i].freq();
            let ch = Channel { num: 3997 + i as u16, zone: 1, rx: f, name: *NAME, cfg: full(f), flags: 0xFF & !crate::chan::FLAG_APRS, ..t.s.get(9).unwrap() };
            t.s.apply(ChanWrite::Put { ch, from: None });
            let s = &mut t.app.slots[i];
            (s.vfo_mode, s.ch, s.zone, s.clar) = (false, Some(ch), 1, 0);
        }
    }),
    ("active slot", if crate::C_DATA_ONLY { 2 } else { 3 }, |t, v| t.app.active = v),
    ("signal", 5, |t, v| {
        for i in 0..3 {
            let f = t.app.slots[i].freq();
            let l = &mut t.live.slots[i];
            *l = Default::default();
            l.freq = f;
            l.rssi = [-123, -47, -100, -93, -20][v as usize];
            l.rssi_raw = l.rssi;
            (l.squelch_open, l.carrier) = (v == 1 || v == 4, v == 1 || v == 4);
            (l.scanning, l.held) = (v == 2, v == 2 && i == 0);
            (l.hits, l.last_hit, l.skips) = (99, f, 12);
            l.heard_tone = if v == 3 { DCS_FLAG | 0o754 } else { 0 };
        }
        mode(t, v == 1 || v == 4);
    }),
    // every mark of the status bar at once, or none
    ("tags", 3, |t, v| {
        (t.dev.bt, t.dev.spkmic, t.app.dry_tx, t.app.vox_on) = (v == 2, v == 2, v == 2, v == 2);
        t.dev.gps = [ferrite_core::msg::GpsState::Fix, ferrite_core::msg::GpsState::Off, ferrite_core::msg::GpsState::Searching][v as usize];
        (t.app.inbox, t.app.pages_unread, t.app.log_unread) = if v == 2 { (99, 99, 99) } else { (0, 0, 0) };
        if v == 2 {
            t.app.alert = crate::ALERT_UNREAD;
            t.app.set_watch(2);
        }
    }),
    ("battery", 4, |t, v| {
        (t.dev.battery_pct, t.dev.battery_low, t.dev.battery_cutoff) = [(80, false, false), (100, false, false), (15, true, false), (3, true, true)][v as usize];
        t.dev.battery_mv = if ferrite_core::model::FIXED_SUPPLY { [13_800, ferrite_core::model::SUPPLY_ABOVE, 11_400, 10_400] } else { [7700, 8400, 7000, 6600] }[v as usize];
        t.dev.mcu_temp = [Some(31), Some(-40), Some(105), None][v as usize];
    }),
    ("fix", 4, |t, v| {
        let Some(mut f) = Sample::sample_fix() else { return };
        if v >= 2 {
            f.pos = [crate::data::Pos { lat: -899_999_999, lon: -1_799_999_999 }, crate::data::Pos { lat: 899_999_999, lon: 1_799_999_999 }][v as usize - 2];
            (f.alt_m, f.speed_kmh, f.heading, f.hdop_x10, f.used, f.age_s) = [(-431, 0, 0, 999, 3, 9999), (18_000, 1850, 359, 5, 32, 0)][v as usize - 2];
        }
        t.s.fix.set((v != 1).then_some(f));
    }),
    ("records", 3, |t, v| t.s.extreme.set(v)),
    ("shown as", 6, |t, v| (t.app.set.smeter_dbm, t.app.set.ch_display, t.app.set.air_freq) = (v & 1 == 1, v / 2, v & 1 == 1)),
    ("lock", 2, |t, v| {
        if v == 1 {
            t.app.lock_keys(false);
        }
    }),
    ("over it", 5, |t, v| match v {
        0 => {}
        1 => t.app.show_toast(b"Beacon not sent:", b"no position yet", false),
        2 => t.app.show_popup(b"Squelch", b"Glengarry Qpyj,g"),
        3 => t.app.notify(b"VE3WWW-15", b"Going by ferry (pier 7), pls", false),
        _ => t.app.show_toast(b"Saved", b"", false),
    }),
];

type World = [u8; FACTORS.len()];

/// Rows of values that hold every pair of any two factors' values, the fewest a greedy search finds (the same every
/// run).
fn worlds() -> Vec<World> {
    let mut left: BTreeSet<(usize, u8, usize, u8)> = BTreeSet::new();
    for (a, fa) in FACTORS.iter().enumerate() {
        for (b, fb) in FACTORS.iter().enumerate().skip(a + 1) {
            left.extend((0..fa.1).flat_map(|x| (0..fb.1).map(move |y| (a, x, b, y))));
        }
    }
    let mut seed = 0xD15F_3131_u64;
    let mut below = |n: u8| {
        // xorshift64
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as u8
    };
    let mut rows = Vec::new();
    while let Some(&(a, x, b, y)) = left.iter().next() {
        let new = |w: &World| left.iter().filter(|&&(a, x, b, y)| w[a] == x && w[b] == y).count();
        let best = (0..30)
            .map(|_| {
                let mut w: World = core::array::from_fn(|i| below(FACTORS[i].1));
                (w[a], w[b]) = (x, y);
                w
            })
            .max_by_key(new)
            .unwrap();
        left.retain(|&(a, x, b, y)| !(best[a] == x && best[b] == y));
        rows.push(best);
    }
    rows
}

/// A state drawn whole in a world; then what changes by itself while a screen is up (the signal, the clock, the tags,
/// the battery, the fix), over that frame; then the records gone or come.
fn draw_in(t: &mut T, on: &Kept, w: &World) {
    put(t, on);
    for (f, &v) in FACTORS.iter().zip(w) {
        f.2(t, v);
    }
    t.app.redraw_all();
    t.wait(100);
    for i in LIVE {
        FACTORS[i].2(t, (w[i] + 1) % FACTORS[i].1);
    }
    t.dev.clock_min = Some(12 * 60 + 59);
    t.wait(500);
    t.s.extreme.set((w[RECORDS] + 1) % 3);
    t.wait(100);
}

const LIVE: [usize; 4] = [8, 9, 10, 11];
const RECORDS: usize = 12;

/// The world's values that matter to a fault: each put back to 0 while the fault still comes.
fn shrunk(t: &mut T, st: &State, on: &Kept, w: &World, k: &str) -> String {
    let mut w = *w;
    for i in 0..w.len() {
        let was = core::mem::replace(&mut w[i], 0);
        if was != 0 {
            let _ = ferrite_ui::clipcheck::take();
            draw_in(t, on, &w);
            if !ferrite_ui::clipcheck::take().iter().any(|c| kind(c) == k) {
                w[i] = was;
            }
        }
    }
    let with: Vec<String> = FACTORS.iter().zip(w).filter(|(_, v)| *v != 0).map(|(f, v)| format!("{} {v}", f.0)).collect();
    format!("{}; with {}", path_text(&st.path), if with.is_empty() { String::from("nothing else") } else { with.join(", ") })
}

fn env(name: &str, or: usize) -> usize {
    std::env::var(name).ok().and_then(|s| s.parse().ok()).unwrap_or(or)
}

/// Tests the roots are shared between, so the runner spreads them over its threads.
const PARTS: usize = 12;

/// Test `n`'s share of the states: each drawn, then steps from it over its own frame (one in `FERRITE_WALK_EVERY`,
/// spread so that every key is pressed on every kind of screen; 1: all of them), then the world over it.
fn part(n: usize) {
    let (per, every) = (env("FERRITE_WALK_WORLDS", 2), env("FERRITE_WALK_EVERY", 4));
    let worlds = worlds();
    let mut faults = Faults::default();
    let t0 = std::time::Instant::now();
    let states = explore();
    let found = t0.elapsed();
    let mut t = start();
    let mut presses = 0;
    for (i, st) in states.iter().enumerate().skip(n).step_by(PARTS) {
        let on = drawn(&mut t, st);
        faults.look(&mut t, |_, _| path_text(&st.path));
        for (_, s) in steps().enumerate().filter(|(k, _)| (i / PARTS + k).is_multiple_of(every)) {
            put(&mut t, &on);
            go(&mut t, s);
            presses += 1;
            faults.look(&mut t, |_, _| format!("{}, {s:?}", path_text(&st.path)));
        }
        for j in 0..per.min(worlds.len()) {
            let w = &worlds[(i * per + j) % worlds.len()];
            draw_in(&mut t, &on, w);
            faults.look(&mut t, |t, k| shrunk(t, st, &on, w, k));
        }
    }
    if std::env::var_os("FERRITE_WALK_STATS").is_some() {
        std::eprintln!("walk {n}: {presses} presses, {} worlds, found {found:?}, all {:?}", worlds.len(), t0.elapsed());
    }
    faults.done();
}

macro_rules! parts {
    ($($t:ident $n:literal),*) => {
        $(#[test] fn $t() { part($n); })*
        const _: () = assert!([$($n),*].len() == PARTS);
    };
}
parts!(walk_0 0, walk_1 1, walk_2 2, walk_3 3, walk_4 4, walk_5 5, walk_6 6, walk_7 7, walk_8 8, walk_9 9, walk_10 10, walk_11 11);

/// Every value of every setting (`groups::choice`), on its own row of the menu and on home, each drawn over the value
/// before it.
fn values_of(n: usize, of: usize) {
    let mut faults = Faults::default();
    let mut t = start();
    let home = keep(&t);
    for p in settable().skip(n).step_by(of) {
        let (g, sub, row) = if p.len() == 3 { (p[0], p[1], p[2]) } else { (p[0], 0, p[1]) };
        for i in 0..choices(&t.app, p) {
            put(&mut t, &home);
            t.open(if sub == 0 { Dest::Group(g) } else { Dest::Sub(g, sub) });
            t.app.screen = Screen::Group(crate::screens::groups::Group { g, sub, row: row - 1 });
            t.wait(100);
            put_choice(&mut t.app, p, i);
            t.wait(100);
            t.hold(Key::Exit);
            for f in [mhz(1296) + 12_500, mhz(107) + 90_000] {
                t.tune(f);
                hear_all(&mut t, f);
                t.wait(200);
            }
            faults.look(&mut t, |_, _| format!("setting {p:?} on value {i}"));
        }
    }
    faults.done();
}

fn hear_all(t: &mut T, f: Freq10) {
    let a = t.app.active as usize;
    (t.live.slots[a].freq, t.live.slots[a].rssi, t.live.slots[a].squelch_open) = (f, -47, true);
    mode(t, true);
}

#[test]
fn every_value_of_every_setting_0() {
    values_of(0, 2);
}
#[test]
fn every_value_of_every_setting_1() {
    values_of(1, 2);
}

// ---- nothing left out ----

/// What the walk's keys don't reach, each with why. An entry that is reached after all fails the test: shrink this list.
const NOT_REACHED: &[(&str, &str)] = &[
    #[cfg(feature = "flavour-hiram")]
    ("Sstv", "Hiram replaces the standalone SSTV tool. Dest::Sstv reports its absence."),
];

/// The source's files without comments, tests left out.
fn source(dir: &std::path::Path, out: &mut Vec<String>) {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        if f.is_dir() {
            if name != "cov" {
                source(&f, out);
            }
        } else if name.ends_with(".rs") && !name.contains("tests") {
            let text = std::fs::read_to_string(&f).unwrap();
            let mut s = String::new();
            for l in text.split("#[cfg(test)]\nmod tests {").next().unwrap().lines() {
                s.push_str(l.split("//").next().unwrap());
                s.push('\n');
            }
            out.push(s);
        }
    }
}

/// The body of `what name {...}` in the source, its top-level items (a variant, a field), those with a `cfg` left out
/// (another build's).
fn items(src: &str, what: &str, name: &str) -> Option<Vec<String>> {
    let head = format!("{what} {name}");
    let at = src.match_indices(&head).map(|(i, _)| i + head.len()).find(|&i| src[i..].trim_start().starts_with('{'))?;
    let mut depth = 0;
    let (mut out, mut item) = (Vec::new(), String::new());
    for c in src[at..].chars() {
        match c {
            '{' | '(' | '[' | '<' => depth += 1,
            '}' | ')' | ']' | '>' => depth -= 1,
            _ => {}
        }
        if depth == 0 || (depth == 1 && c == ',') {
            let mut s = item.trim().trim_start_matches('{').trim();
            let mut gated = false;
            while let Some(r) = s.strip_prefix("#[") {
                gated |= r.starts_with("cfg");
                s = r[r.find("]\n").map_or(r.len(), |i| i + 1)..].trim();
            }
            if !s.is_empty() && !gated {
                out.push(String::from(s));
            }
            item.clear();
            if depth == 0 && c == '}' {
                return Some(out);
            }
        } else {
            item.push(c);
        }
    }
    None
}

fn word(s: &str) -> &str {
    s.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap()
}

/// Every variant of [`Screen`], and of the pages and modes in each screen's state (its fields' own enums, its flags both
/// ways), is a state the walk draws: read from the source, so a new screen or page no key reaches fails here.
#[test]
fn every_screen_and_page_is_reached() {
    let mut src = Vec::new();
    source(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/screens"), &mut src);
    let mut seen: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for st in explore() {
        // SAFETY: `explore` kept a whole App there (see `keep`); its bytes are only read.
        let app = unsafe { &*st.kept.app.as_ptr() };
        let text = format!("{:?}", app.screen);
        let words = text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != ':').filter(|w| !w.is_empty()).map(String::from);
        let set = seen.entry(String::from(word(&text))).or_default();
        let mut field = String::new();
        for w in words {
            if let Some(f) = w.strip_suffix(':') {
                field = String::from(f);
            } else if w == "true" || w == "false" {
                set.insert(format!("{field}: {w}"));
            } else {
                set.insert(w);
            }
        }
    }
    let mut missing = BTreeSet::new();
    let mut all = 0;
    let mut want = |screen: &str, what: String| {
        all += 1;
        if !seen.get(screen).is_some_and(|s| what.is_empty() || s.contains(&what)) {
            missing.insert(if what.is_empty() { String::from(screen) } else { format!("{screen} {what}") });
        }
    };
    let find = |what: &str, name: &str| src.iter().enumerate().find_map(|(i, s)| Some((i, items(s, what, name)?)));
    for v in find("enum", "Screen").expect("enum Screen").1 {
        let screen = word(&v);
        want(screen, String::new());
        let Some(ty) = v.split("::").last().map(word).filter(|_| v.contains('(')) else { continue };
        // (in the file the variant's path names: `browse::Browse`; other screens have a `Page` or `Mode` too)
        let Some((file, fields)) = find("struct", ty) else {
            assert!(src.iter().any(|s| s.contains(&format!("struct {ty};"))), "{ty}: no such struct");
            continue;
        };
        for f in fields {
            let Some((name, t)) = f.split_once(':') else { continue };
            let name = name.trim().rsplit(' ').next().unwrap();
            for part in t.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|p| !p.is_empty()) {
                if part == "bool" {
                    want(screen, format!("{name}: true"));
                    want(screen, format!("{name}: false"));
                }
                for v in items(&src[file], "enum", part).or_else(|| find("enum", part).map(|e| e.1)).unwrap_or_default() {
                    want(screen, String::from(word(&v)));
                }
            }
        }
    }
    let known: BTreeSet<String> = NOT_REACHED.iter().map(|k| String::from(k.0)).collect();
    let new: Vec<_> = missing.difference(&known).collect();
    let stale: Vec<_> = known.difference(&missing).collect();
    assert!(new.is_empty(), "of {all} screens, pages and flags the source has, the walk's keys never reach {}: {new:#?}\n(a root in `roots`, or a world that leads there; with a reason in NOT_REACHED if no user can)", new.len());
    assert!(stale.is_empty(), "reached now, take them out of NOT_REACHED: {stale:?}");
}
