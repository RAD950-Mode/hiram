//! The channel store full in every shape an owner can fill it (4000 channels in 512 zones, in none, in 16, one zone full and
//! the rest loose, all hidden, all below 18 MHz, all with a position), on the real flash store. Every screen is opened, every
//! key pressed short and long on it, the knob turned and spun, the screen drawn and read back, and the flash reads of each
//! single step counted: a read of a record holds the keys about 0.1 to 0.2 ms, and the watchdog restarts the radio after
//! 4.4 s (SAFE-8, LICK's slowest) without the main loop turning.

use ferrite_app::chan::{channel, Channel, ChannelStore, FLAG_HIDDEN, FLAG_SKIP, MAX_CHANNELS, MAX_ZONES, NO_ZONE, ZONE_CAP};
use ferrite_app::data::{Data, Fix, Op, Pos, RangePreset, ZoneCfg};
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::screens::nav::{Dest, ALL};
use ferrite_app::settings::Settings;
use ferrite_app::slot::DEFAULT_CFG;
use ferrite_app::term::cmd::Line;
use ferrite_app::{uistate, App};
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, LiveAll, RadioCmd};
use ferrite_store::sim::SimFlash;
use ferrite_store::{block, FlashStore};
use ferrite_ui::fb::FrameBuffer;
use std::cell::Cell;
use std::collections::BTreeMap;

const HERE: Pos = Pos { lat: 492_000_000, lon: -1_231_000_000 };

/// The rest of the radio's data: a position, moved by the test, and a GPS that sends all the while.
struct Gps(Cell<u32>, Cell<Pos>);

impl Data for Gps {
    fn version(&self) -> u32 {
        self.0.set(self.0.get() + 1);
        self.0.get()
    }
    fn fix(&self) -> Option<Fix> {
        Some(Fix { pos: self.1.get(), three_d: true, alt_m: 70, speed_kmh: 0, heading: 0, hdop_x10: 9, used: 8, age_s: 1, utc_s: 0, phone: false, phone_send: false })
    }
}

type Store = FlashStore<SimFlash, Gps>;

fn mount(img: SimFlash) -> Store {
    FlashStore::mount(img, Gps(Cell::new(0), Cell::new(HERE)))
}

/// One way to fill the radio.
#[derive(Clone, Copy)]
struct Fill {
    name: &'static str,
    zones: u16,
    /// Channel n's zone, flags and frequency.
    zone: fn(u16) -> u16,
    flags: fn(u16) -> u8,
    rx: fn(u16) -> u32,
    shown: bool,
    /// The passes over the channels one step may take.
    passes: u64,
    /// The reads with nothing pressed.
    idle: u64,
    /// Local on (MENU 0 2 5), hidden channels shown.
    local: u8,
}

fn vhf(n: u16) -> u32 {
    14_400_000 + n as u32 * 250
}

const PLAIN: Fill = Fill { name: "", zones: 0, zone: |_| NO_ZONE, flags: |_| 0, rx: vhf, shown: true, passes: 1, idle: IDLE, local: 0 };

const NONE: Fill = Fill { name: "no zones", ..PLAIN };
const Z512: Fill = Fill { name: "512 zones", zones: 512, zone: |n| n % 512, ..PLAIN };
const Z16: Fill = Fill { name: "16 zones of 250", zones: 16, zone: |n| n / 250, ..PLAIN };
const ONE: Fill = Fill { name: "a full zone, the rest loose", zones: 1, zone: |n| if n < 256 { 0 } else { NO_ZONE }, ..PLAIN };
const HIDDEN: Fill = Fill { name: "all hidden, no zones", flags: |_| FLAG_HIDDEN, ..PLAIN };
const HIDDEN_1: Fill = Fill { name: "all hidden but the last, no zones", flags: |n| if n == 3999 { 0 } else { FLAG_HIDDEN }, ..PLAIN };
const HIDDEN_16: Fill = Fill { name: "all hidden, 16 zones", flags: |_| FLAG_HIDDEN, ..Z16 };
const NOT_SHOWN: Fill = Fill { name: "512 zones, none shown on home", shown: false, ..Z512 };
const SKIPPED: Fill = Fill { name: "all skipped", flags: |_| FLAG_SKIP, ..Z16 };
const LOCAL: Fill = Fill { name: "Local on, no zones", local: 4, ..PLAIN };
const LOCAL_512: Fill = Fill { name: "Local on, 512 zones", local: 4, ..Z512 };
const HF: Fill = Fill { name: "all below 18 MHz, no zones", rx: |n| 700_000 + n as u32 * 10, passes: 2, ..PLAIN };
const HF_16: Fill = Fill { name: "all below 18 MHz, 16 zones", passes: 2, rx: |n| 700_000 + n as u32 * 10, ..Z16 };
const HF_512: Fill = Fill { name: "all below 18 MHz, 512 zones", passes: 2, rx: |n| 700_000 + n as u32 * 10, ..Z512 };

fn wide(n: u16) -> [u8; 16] {
    let mut b = [b'W'; 16];
    b[..4].copy_from_slice(format!("{n:04}").as_bytes());
    b
}

fn full(f: &Fill) -> Store {
    let s = mount(SimFlash::new());
    let cfg = ZoneCfg { shown: f.shown, ..ZoneCfg::default() };
    for z in 0..f.zones {
        assert!(s.add_zone(&wide(z), &cfg));
    }
    for n in 0..MAX_CHANNELS {
        let c = Channel { name: wide(n), flags: (f.flags)(n), ..channel(n, (f.zone)(n), (f.rx)(n), "", DEFAULT_CFG) };
        let d = (n as i32 * 7919) % 4000;
        // within about 45 km, no two alike
        let p = Pos { lat: HERE.lat + (d - 2000) * 1_500, lon: HERE.lon + (d % 97) * 3_000 };
        assert!(s.put_with_position(c, Some(p)), "channel {n}");
    }
    while s.data().presets() < 16 {
        let k = s.data().presets() as u32;
        assert!(s.add_preset(&RangePreset { name: ferrite_ui::text::Buf::from(&wide(k as u16)[..10]), start: 14_400_000 + k * 1000, end: 14_800_000, step: 0, mode: 0, narrow: false, skips: 0, resume: 0 }));
    }
    assert_eq!((s.count(), s.zones()), (MAX_CHANNELS, f.zones));
    s
}

/// One pass over the channels, and a zone's list: the most any one step may read.
const PASS: u64 = MAX_CHANNELS as u64 + 2 * ZONE_CAP as u64;
/// Nothing pressed, nothing changed: the most a screen's draw or readback may read, however often it is asked.
const IDLE: u64 = 800;

struct Rig {
    app: App,
    st: Store,
    now: u32,
    fb: FrameBuffer,
    live: LiveAll,
    /// The most reads of one step, by what it was.
    worst: BTreeMap<String, u64>,
    /// The same of a tick, a draw and two readbacks with nothing pressed.
    idle: BTreeMap<String, u64>,
    what: String,
}

fn app_on(f: &Fill, st: &Store, chan: Option<u16>) -> App {
    let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
    set.local = f.local;
    let mut a = App::new(set, Box::leak(Box::new(AlertInfo::NONE)));
    a.tick(900, &LiveAll::default(), st);
    if let Some((c, pos)) = chan.and_then(|n| st.by_num(n)) {
        a.set_channel(0, c.zone, pos, st);
    }
    a
}

impl Rig {
    fn new(f: &Fill, st: Store, chan: Option<u16>) -> Rig {
        Rig { app: app_on(f, &st, chan), st, now: 1000, fb: FrameBuffer::new(), live: LiveAll::default(), worst: BTreeMap::new(), idle: BTreeMap::new(), what: String::new() }
    }

    fn reads(&self) -> u64 {
        self.st.nor().reads
    }

    fn step(&mut self, part: &str, f: impl FnOnce(&mut Rig)) -> u64 {
        let r0 = self.reads();
        f(self);
        let n = self.reads() - r0;
        if n > 300 {
            let e = self.worst.entry(format!("{} {part}", self.what)).or_default();
            *e = n.max(*e);
        }
        n
    }

    fn id(&self) -> &'static str {
        uistate::id(self.app.screen())
    }

    fn tick(&mut self, ms: u32) {
        self.now += ms;
        self.step("tick", |r| r.app.tick(r.now, &r.live, &r.st));
        while let Some(c) = self.app.pop_cmd() {
            let _: RadioCmd = c;
        }
        while let Some(w) = self.app.pop_write() {
            self.step("write", |r| _ = r.st.apply(w));
        }
        while let Some(j) = self.st.next_job() {
            block(self.st.run(j));
        }
    }

    /// The screen drawn, and read back both ways.
    fn look(&mut self) {
        let dev = Device::default();
        self.step("draw", |r| r.app.render(&mut r.fb, &r.live, &dev, &r.st));
        self.step("draw again", |r| r.app.render(&mut r.fb, &r.live, &dev, &r.st));
        for texts in [false, true] {
            let mut l = Line::new();
            self.step(if texts { "read back as drawn" } else { "read back" }, |r| uistate::each_line(&mut r.app, &r.st, &dev, &r.live, texts, &mut l, &mut |_| {}));
        }
        // nothing pressed since: the GPS standing still (its fix moves a few metres), Live View asking again
        self.st.extra.1.set(Pos { lat: self.st.extra.1.get().lat ^ 1, ..self.st.extra.1.get() });
        let r0 = self.reads();
        self.tick(100);
        self.app.render(&mut self.fb, &self.live, &dev, &self.st);
        for texts in [false, true] {
            uistate::each_line(&mut self.app, &self.st, &dev, &self.live, texts, &mut Line::new(), &mut |_| {});
        }
        let n = self.reads() - r0;
        if matches!(self.id(), "Compose" | "QuickMsgs") {
            return; // the quick messages' own reads, the same with no channels (about 1,200 for nine of them)
        }
        let e = self.idle.entry(self.what.clone()).or_default();
        *e = n.max(*e);
    }

    fn press(&mut self, k: Key, hold: u32) {
        self.step("key down", |r| r.app.key_down(k, r.now, &r.st));
        let end = self.now + hold;
        while self.now < end {
            self.tick(50);
        }
        self.step("key up", |r| r.app.key_up(k, r.now, &r.st));
        self.tick(10);
    }

    fn knob(&mut self, d: i8) {
        self.step("knob", |r| r.app.knob(d, r.now, &r.st));
        self.tick(10);
    }

    /// The worst steps listed; fails past the limits.
    fn judge(&self, f: &Fill) {
        let name = f.name;
        for (what, list, most) in [("a step", &self.worst, PASS * f.passes), ("idle", &self.idle, f.idle)] {
            let mut v: Vec<_> = list.iter().collect();
            v.sort_by_key(|x| std::cmp::Reverse(x.1));
            println!("== {name}: {what}");
            for (k, n) in v.iter().take(40) {
                println!("{n:7}  {k}");
            }
            let bad: Vec<_> = v.iter().filter(|x| *x.1 > most).collect();
            assert!(bad.is_empty(), "{name}: {what} of more than {most} flash reads, {} of them: {:?}", bad.len(), &bad[..bad.len().min(5)]);
        }
    }
}

const KEYS: [Key; 21] = [
    Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Left, Key::Right, Key::Slot, Key::VfoMem, Key::Star, Key::Hash, Key::Side(1),
    Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5), Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9),
];

/// Every screen, every key short and long, the knob one step and spun, each from a new App.
fn sweep(f: &Fill) {
    let img = full(f).nor().image();
    let mut r = Rig::new(f, mount(SimFlash::from_image(&img)), Some(3999));
    for d in std::iter::once(None).chain(ALL.iter().map(Some)) {
        for case in 0..KEYS.len() * 2 + 4 {
            if r.st.count() != MAX_CHANNELS || r.st.zones() != f.zones {
                r.st = mount(SimFlash::from_image(&img));
            }
            r.app = app_on(f, &r.st, if case % 2 == 0 { Some(3999) } else { Some(0) });
            r.now = 1000;
            let at = d.map_or("home".to_string(), |d| format!("{d:?}"));
            r.what = format!("{at}: opened,");
            if let Some(d) = d {
                r.step("open", |r| r.app.open(*d));
            }
            r.tick(10);
            r.look();
            let t = match case.checked_sub(KEYS.len() * 2) {
                Some(k) => format!("knob {}", [1, -1, 20, -20][k]),
                None => format!("{:?}{}", KEYS[case / 2], if case % 2 == 1 { " held" } else { "" }),
            };
            r.what = format!("{at}: {t},");
            match case.checked_sub(KEYS.len() * 2) {
                Some(k) => r.knob([1, -1, 20, -20][k]),
                None => r.press(KEYS[case / 2], if case % 2 == 1 { 900 } else { 60 }),
            }
            r.what = format!("{at}: {t} -> {},", r.id());
            r.look();
        }
    }
    r.judge(f)
}

macro_rules! sweeps {
    ($($(#[$m:meta])* $n:ident $f:ident;)*) => {$(
        /// SAFE-8, CHAN-29.2: no key, tick, draw or readback reads more than a pass over the channels.
        #[test]
        $(#[$m])*
        fn $n() {
            sweep(&$f);
        }
    )*};
}

sweeps! {
    sweep_no_zones NONE;
    sweep_512_zones Z512;
    sweep_16_zones Z16;
    sweep_one_full_zone ONE;
    sweep_all_hidden HIDDEN;
    sweep_all_hidden_but_one HIDDEN_1;
    sweep_local LOCAL;
    sweep_all_hf HF;
    sweep_all_hf_512 HF_512;
    #[ignore = "ten seconds each and near the others: --run-ignored all, after a change to the store's lists"]
    sweep_all_hidden_in_zones HIDDEN_16;
    #[ignore = "as sweep_all_hidden_in_zones"]
    sweep_no_zone_shown NOT_SHOWN;
    #[ignore = "as sweep_all_hidden_in_zones"]
    sweep_all_skipped SKIPPED;
    #[ignore = "as sweep_all_hidden_in_zones"]
    sweep_local_512 LOCAL_512;
    #[ignore = "as sweep_all_hidden_in_zones"]
    sweep_all_hf_16 HF_16;
}

/// CHAN-29.2: the Nearby row and its view with the radio standing still beside a line of the 0.001 degree grid they used:
/// each fix fell on the other side of it, and every channel was read again for each, nearly half the radio's time.
#[test]
fn a_radio_standing_still_is_not_searched_again() {
    let f = NONE;
    let mut r = Rig::new(&f, full(&f), None);
    for (d, name) in [(Dest::Zones, "Zones"), (Dest::Map, "Map")] {
        r.app.go_home();
        r.app.open(d);
        r.tick(10);
        r.look();
        let mut fb = FrameBuffer::new();
        let r0 = r.reads();
        for k in 0..20 {
            // a metre north of the line, then a metre south
            r.st.extra.1.set(Pos { lat: 492_000_000 - 100 + (k % 2) * 200, ..HERE });
            r.tick(100);
            r.app.render(&mut fb, &r.live, &Device::default(), &r.st);
        }
        let n = r.reads() - r0;
        println!("{name}: {n} reads for 20 fixes");
        assert!(n < 20 * IDLE, "{name}: {n} flash reads for 20 fixes a metre apart");
    }
}

/// CHAN-12: a full zone deleted, its channels in a row and spread over the whole radio: a rewrite for each sector they
/// are in, not for each channel (512 erases, about half a minute of the chip and a flash sector's life in 1,500 of them).
#[test]
fn a_full_zone_is_deleted_a_sector_at_a_time() {
    for (spread, f) in [(false, ONE), (true, Fill { zone: |n| if n % 15 == 0 && n < 3840 { 0 } else { NO_ZONE }, ..ONE })] {
        let s = full(&f);
        assert_eq!(s.zone_len(0), ZONE_CAP);
        let before: Vec<_> = (0..MAX_CHANNELS).map(|n| s.located(n).unwrap()).collect();
        let e0: u32 = s.nor().erases.iter().sum();
        assert!(s.data().request(Op::DeleteZone(0)));
        let e = s.nor().erases.iter().sum::<u32>() - e0;
        println!("spread {spread}: {e} erases");
        assert!(e <= 64 * 2 + 4, "{e} erases to delete a zone (spread {spread})");
        let s = mount(SimFlash::from_image(&s.nor().image()));
        assert_eq!((s.zones(), s.count(), s.zone_len(NO_ZONE)), (0, MAX_CHANNELS, MAX_CHANNELS));
        for (n, (c, p)) in before.iter().enumerate() {
            assert_eq!(s.located(n as u16), Some((Channel { zone: NO_ZONE, ..*c }, *p)), "channel {n}");
        }
    }
}

/// The active slot's channel after a key.
fn on(r: &Rig) -> Option<u16> {
    r.app.slot(0).ch.map(|c| c.num)
}

/// CHAN-12.1, NAV-1: the slot's zone deleted: the next step goes to the channel after (or before) the one it is on, in the
/// list it is in now, not to whatever has its old place there.
#[test]
fn a_step_after_the_zone_is_deleted_starts_from_the_channel() {
    for (k, want) in [(Key::Down, 1999), (Key::Up, 2001)] {
        // zones 0 and 8 deleted: channels 0-249 and 2000-2249 in none
        let f = Z16;
        let mut r = Rig::new(&f, full(&f), Some(2000));
        for z in [0, 8] {
            assert!(r.st.data().request(Op::DeleteZone(z)));
            r.app.zone_deleted(z);
        }
        r.tick(10);
        assert_eq!(on(&r), Some(2000));
        r.press(k, 60);
        let next = if want == 1999 { 249 } else { 2001 };
        assert_eq!(on(&r), Some(next), "{k:?} from channel 2000");
    }
}

/// CHAN-13, NAV-1: the same for channels deleted below the slot's (by Console, or in the browser).
#[test]
fn a_step_after_lower_channels_are_deleted_starts_from_the_channel() {
    let f = NONE;
    let mut r = Rig::new(&f, full(&f), Some(3000));
    for n in 0..10 {
        assert!(r.st.data().request(Op::DeleteChannel(n)));
    }
    r.tick(10);
    r.press(Key::Up, 60);
    assert_eq!(on(&r), Some(3001));
}

/// NAV-1, VFO-11, CHAN-10: channel 4000 typed on a full radio, the step past the last to the first and back, and a fast knob,
/// each a handful of reads but the first (its place is counted once).
#[test]
fn channel_4000_by_number_and_round_the_end() {
    for f in [NONE, Z16, Z512, ONE] {
        let mut r = Rig::new(&f, full(&f), Some(0));
        for d in [4, 0, 0, 0] {
            r.press(Key::Digit(d), 60);
        }
        if on(&r) != Some(3999) {
            r.press(Key::Menu, 60);
        }
        assert_eq!(on(&r), Some(3999), "{}", f.name);
        let (z, pos) = (r.app.slot(0).zone, r.app.slot(0).pos);
        assert_eq!(r.st.zone_at(z, pos).map(|c| c.num), Some(3999));
        let first = r.st.zone_at(z, 0).unwrap().num;
        r.what = f.name.into();
        for (k, want) in [(Key::Up, Some(first)), (Key::Down, Some(3999)), (Key::Up, Some(first))] {
            let r0 = r.reads();
            r.press(k, 60);
            assert_eq!(on(&r), want, "{} {k:?}", f.name);
            assert!(r.reads() - r0 < 100, "{} {k:?}: {} reads", f.name, r.reads() - r0);
        }
        let len = r.st.zone_len(z);
        for d in [20, 127, -127, -20] {
            let (at, r0) = (r.app.slot(0).pos, r.reads());
            r.knob(d);
            let want = (at as i32 + d as i32).rem_euclid(len as i32) as u16;
            assert_eq!(on(&r), r.st.zone_at(z, want).map(|c| c.num), "{} knob {d}", f.name);
            assert!(r.reads() - r0 < 600, "{} knob {d}: {} reads", f.name, r.reads() - r0);
        }
        println!("{:?}", r.worst);
    }
}

/// CHAN-35.1: a move into a zone of 256 from the browser is refused and changes nothing; from one of 255 it goes, and the
/// next is refused.
#[test]
fn moves_into_a_full_zone() {
    let f = Fill { zones: 2, zone: |n| match n { 0..256 => 0, 256..511 => 1, _ => NO_ZONE }, ..NONE };
    let s = full(&f);
    assert!(!s.data().request(Op::Move(600, 0)));
    assert!(s.data().request(Op::Move(600, 1)));
    assert!(!s.data().request(Op::Move(601, 1)));
    assert!(s.data().request(Op::Move(0, NO_ZONE)) && s.data().request(Op::Move(601, 0)) && !s.data().request(Op::Move(0, 0)));
    let s = mount(SimFlash::from_image(&s.nor().image()));
    assert_eq!((s.zone_len(0), s.zone_len(1), s.zone_len(NO_ZONE)), (256, 256, 4000 - 512));
    assert_eq!((s.zone_of(600), s.zone_of(601), s.zone_of(0)), (Some(1), Some(0), Some(NO_ZONE)));
}

/// CHAN-6, CHAN-14: with 3999 channels a save finds the one free number wherever it is; with 4000 none, at once; and the
/// knob on Number stays there.
#[test]
fn the_last_free_number() {
    let s = full(&NONE);
    assert_eq!((s.free_num(0, 1), s.free_num(3999, -1)), (None, None));
    for free in [0, 1, 2000, 3999] {
        let c = s.get(free).unwrap();
        assert!(s.data().request(Op::DeleteChannel(free)));
        let r0 = rd(&s);
        for from in [0, 1, 1999, 2001, 3999] {
            assert_eq!((s.free_num(from, 1), s.free_num(from, -1)), (Some(free), Some(free)));
        }
        assert!(rd(&s) - r0 <= 10 * MAX_CHANNELS as u64, "{} reads for 10 looks", rd(&s) - r0);
        assert!(s.queue_write(ferrite_app::chan::ChanWrite::Put { ch: c, from: None }));
    }
}

fn rd(s: &Store) -> u64 {
    s.nor().reads
}

/// SCAN-17.1: eight channels at the end of a full radio skipped with \* and the Skip list opened (0 1 5): each row names the
/// channel skipped, from its record, not the first with its frequency after reading every channel for each row, at each fix
/// the GPS sent (32,000 reads a draw, and the watchdog).
#[test]
fn the_skip_list_on_a_full_radio() {
    // every frequency on two channels
    let f = Fill { rx: |n| vhf(n % 2000), ..NONE };
    let mut r = Rig::new(&f, full(&f), Some(0));
    r.press(Key::Side(2), 60);
    for _ in 0..30 {
        r.tick(10);
    }
    r.live.slots[0].scanning = true;
    r.tick(10);
    for k in 0..8u16 {
        let s = &mut r.live.slots[0];
        let n = 3990 + k;
        (s.freq, s.last_hit, s.chan, s.hit_chan, s.held, s.squelch_open) = (vhf(n % 2000), vhf(n % 2000), n + 1, n + 1, true, true);
        s.hits += 1;
        r.tick(10);
        r.press(Key::Star, 60);
        let s = &mut r.live.slots[0];
        (s.held, s.squelch_open) = (false, false);
        r.tick(10);
    }
    r.app.open(Dest::SkipList);
    r.tick(10);
    let dev = Device::default();
    for turn in 0..5 {
        let r0 = r.reads();
        r.app.render(&mut r.fb, &r.live, &dev, &r.st);
        let n = r.reads() - r0;
        println!("draw {turn}: {n} reads");
        assert!(n < IDLE, "draw {turn} of the Skip list: {n} flash reads");
        r.tick(100);
    }
    let mut t = String::new();
    uistate::each_line(&mut r.app, &r.st, &dev, &r.live, true, &mut Line::new(), &mut |l| t += &String::from_utf8_lossy(l));
    assert!(t.contains("8 skipped") && t.contains("3991") && !t.contains("1991"), "{t}");
}

/// Keys at random (a fixed seed) on each full radio, 1,500 of them: no step reads more than two passes, none panics, and the
/// store is as it was after a power cycle.
#[test]
fn keys_at_random() {
    for (i, f) in [NONE, Z512, Z16, ONE, HIDDEN_1, LOCAL, HF_16].iter().enumerate() {
        let img = full(f).nor().image();
        let mut r = Rig::new(f, mount(SimFlash::from_image(&img)), Some(3999));
        let mut x = 0x9E37_79B9u32.wrapping_mul(i as u32 + 1);
        let mut rnd = |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x % n
        };
        let mut last = Vec::new();
        for _ in 0..1_500 {
            if r.app.locked() || rnd(60) == 0 || r.st.count() < 3_900 {
                if r.st.count() < 3_900 {
                    r.st = mount(SimFlash::from_image(&img));
                }
                r.app = app_on(f, &r.st, Some(rnd(4000) as u16));
                last.clear();
            }
            let from = r.id();
            let d = ALL[rnd(ALL.len() as u32) as usize];
            let what = match rnd(12) {
                0 => format!("open {d:?}"),
                1 | 2 => "knob".into(),
                _ => format!("{:?}", KEYS[rnd(KEYS.len() as u32) as usize]),
            };
            last.push(format!("{from}/{what}"));
            r.what = last[last.len().saturating_sub(6)..].join(", ");
            if what.starts_with("open") {
                r.step("open", |r| r.app.open(d));
                r.tick(10);
            } else if what == "knob" {
                r.knob([1, -1, 5, -30][rnd(4) as usize]);
            } else {
                let k = *KEYS.iter().find(|k| format!("{k:?}") == what).unwrap();
                r.press(k, if rnd(4) == 0 { 900 } else { 60 });
            }
            r.look();
        }
        // (a zone's few channels spread over the radio: each readback of its list walks the records between them)
        r.judge(&Fill { passes: 2, idle: PASS, ..*f });
        let again = mount(SimFlash::from_image(&r.st.nor().image()));
        assert_eq!((again.count(), again.zones(), again.zone_len(NO_ZONE)), (r.st.count(), r.st.zones(), r.st.zone_len(NO_ZONE)));
    }
}

/// SCAN-12, CHAN-35: the priority pickers of a full zone (Zones, ABC, Priority 1 and 2) on its last channels: a step of the
/// knob, and the editor drawn and read back, each look through its 256 channels and no further.
#[test]
fn priority_pickers_in_a_full_zone() {
    let f = ONE;
    let mut r = Rig::new(&f, full(&f), Some(3999));
    r.app.open(Dest::ZoneEdit);
    r.tick(10);
    r.look();
    r.worst.clear();
    for row in 0..2 {
        for _ in 0..if row == 0 { 6 } else { 1 } {
            r.press(Key::Down, 60);
        }
        r.what = format!("Priority {}", row + 1);
        for (d, want) in [(-1, Some(255)), (-1, Some(254)), (1, Some(255)), (1, None), (1, Some(0)), (-20, Some(237)), (18, Some(255))] {
            r.knob(d);
            assert_eq!(r.st.data().zone_cfg(0).pri[row], want, "priority {} after {d}", row + 1);
            r.look();
        }
    }
    println!("{:?}\n{:?}", r.worst, r.idle);
    assert!(r.worst.values().all(|&n| n <= 2_000) && r.idle.values().all(|&n| n < IDLE), "{:?} {:?}", r.worst, r.idle);
}

/// CHAN-6, CHAN-14: hold 9 on a VFO and OK with 4000 channels: refused, nothing written. With one free, wherever it is, it is
/// saved there, and it is there after a power cycle.
#[test]
fn a_vfo_saved_on_a_full_radio() {
    for f in [NONE, Z512] {
        let mut r = Rig::new(&f, full(&f), None);
        let hold9 = |r: &mut Rig| {
            r.press(Key::Digit(9), 900);
            r.look();
            assert_eq!(r.id(), "Save");
            r.press(Key::Up, 60); // the last row, Save
            r.press(Key::Menu, 60);
        };
        let p0 = r.st.nor().programs;
        hold9(&mut r);
        assert!(r.app.toast_up(), "{}: says why", f.name);
        assert_eq!((r.st.count(), r.st.nor().programs), (MAX_CHANNELS, p0), "{}: nothing written", f.name);
        r.app.go_home();
        assert!(r.st.data().request(Op::DeleteChannel(3999)));
        r.what = f.name.into();
        hold9(&mut r);
        let vfo = r.app.slot(0).vfo;
        assert_eq!(r.st.get(3999).map(|c| c.rx), Some(vfo), "{}", f.name);
        let s = mount(SimFlash::from_image(&r.st.nor().image()));
        assert_eq!((s.count(), s.get(3999).map(|c| c.rx)), (MAX_CHANNELS, Some(vfo)));
    }
}

/// CHAN-6: # on the Zones page with 512 zones: refused with a toast, at once; with 511 the last is made.
#[test]
fn a_zone_past_the_last() {
    let f = Z512;
    let mut r = Rig::new(&f, full(&f), Some(3999));
    r.app.open(Dest::Zones);
    r.tick(10);
    let p0 = r.st.nor().programs;
    r.press(Key::Hash, 60);
    assert!(r.app.toast_up() && r.st.zones() == MAX_ZONES && r.st.nor().programs == p0);
    assert!(r.st.data().request(Op::DeleteZone(511)));
    r.app.zone_deleted(511);
    assert_eq!((r.st.zones(), r.st.zone_len(NO_ZONE)), (511, 7));
    r.press(Key::Hash, 60);
    assert_eq!((r.st.zones(), r.st.zone_len(511)), (MAX_ZONES, 0));
    r.look();
}

/// CHAN-34: Local over 4000 channels with positions while driving: found again once a kilometre, one pass each, and the slot on
/// it keeps its channel.
#[test]
fn local_while_driving_on_a_full_radio() {
    let f = LOCAL;
    let mut r = Rig::new(&f, full(&f), None);
    r.app.open(Dest::Zones);
    r.tick(10);
    r.press(Key::Down, 60); // past "No zone", to Local
    while !matches!(r.app.screen(), ferrite_app::Screen::Zones(z) if z.cur.sel == 1 && !z.on_nearby()) {
        r.press(Key::Down, 60);
    }
    r.press(Key::Menu, 60);
    assert_eq!(r.app.slot(0).zone, ferrite_app::local::LOCAL);
    let ch = on(&r);
    let r0 = r.reads();
    // 20 km, a fix each 30 m
    for k in 0..667 {
        r.st.extra.1.set(Pos { lat: HERE.lat + k * 2_700, ..HERE });
        r.tick(1000);
        assert_eq!(on(&r), ch, "fix {k}");
    }
    let n = r.reads() - r0;
    println!("{n} reads, local {}", r.app.local().len());
    assert!(n < 24 * PASS, "{n} reads for 20 km");
}
