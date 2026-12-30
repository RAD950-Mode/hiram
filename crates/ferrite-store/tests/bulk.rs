//! ferrite#779, ferrite#780: bulk deletes and bulk channel writes over the link on a full radio, on a simulated clock:
//! the chip takes the time the radio's does, and the link is polled from inside every wait for it, as the firmware's
//! `thread_pause` polls the UI task. So a test sees what Ferrite Console sees: how long each frame takes, how long the
//! radio says nothing, and the reads, programs and erases it all costs. Times are estimates: the read and transfer
//! times are the bus's (15 MHz), a page program 0.7 ms and a sector erase 75 ms (a 4 KB rewrite then takes the 0.2 s
//! measured on the bench radio, two erases and 32 programs).

use ferrite_app::chan::{channel, ChanWrite, ChannelStore, ZoneId, MAX_CHANNELS, NO_ZONE};
use ferrite_app::data::{Contact, Data, NoData, Op, Pos, Waypoint, WpSrc, ZoneCfg};
use ferrite_app::link::Session;
use ferrite_app::screens::alert::AlertInfo;
use ferrite_app::settings::Settings;
use ferrite_app::slot::DEFAULT_CFG;
use ferrite_app::term::Sink;
use ferrite_app::App;
use ferrite_core::link::{self as wire, msg, what, Status, ADD, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core::msg::{Device, LiveAll};
use ferrite_store::sim::SimFlash;
use ferrite_store::{FlashStore, Nor, Result};
use ferrite_ui::text::Buf;
use std::cell::{Cell, RefCell};

const PROGRAM_US: u64 = 700;
const ERASE_US: u64 = 75_000;
/// A frame of 240 bytes at 230400 baud, and the PC's side.
const WIRE_US: u64 = 13_000;
/// What Console waits for an answer on the cable, and how long and how often it asks again while told `busy`
/// (console `core/src/timing.rs`).
const CONSOLE_US: u64 = 2_000_000;
const BUSY_RETRY_US: u64 = 3_000_000;
const BUSY_SLEEP_US: u64 = 50_000;

thread_local! {
    static CLOCK: Cell<u64> = const { Cell::new(0) };
    /// When the radio's first answer since this was cleared went out.
    static ANSWERED: Cell<Option<u64>> = const { Cell::new(None) };
    /// The radio polled from inside a flash wait.
    static HOOK: Cell<Option<*const Radio>> = const { Cell::new(None) };
}

fn now() -> u64 {
    CLOCK.with(Cell::get)
}

fn pass(us: u64) {
    CLOCK.with(|c| c.set(c.get() + us));
}

/// The simulated chip, with the radio's times.
struct Timed {
    f: SimFlash,
    until: u64,
    /// `SimFlash::ops` after each program and erase, while a power-cut sweep asks for them.
    marks: Option<Vec<u64>>,
}

impl Timed {
    fn new(f: SimFlash) -> Self {
        Timed { f, until: 0, marks: None }
    }
    fn mark(&mut self) {
        let n = self.f.ops;
        self.marks.iter_mut().for_each(|m| m.push(n));
    }
}

impl Nor for Timed {
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result {
        pass(2 + (4 + buf.len() as u64) * 8 / 15);
        self.f.read(addr, buf)
    }
    fn start_program(&mut self, addr: u32, data: &[u8]) -> Result {
        pass((4 + data.len() as u64) * 8 / 15);
        self.until = now() + PROGRAM_US;
        let r = self.f.start_program(addr, data);
        self.mark();
        r
    }
    fn start_erase(&mut self, addr: u32) -> Result {
        self.until = now() + ERASE_US;
        let r = self.f.start_erase(addr);
        self.mark();
        r
    }
    fn busy(&mut self) -> Result<bool> {
        self.f.busy().map(|b| b || now() < self.until)
    }
    fn pause() {
        pass(1000 - now() % 1000);
        if let Some(r) = HOOK.with(Cell::get) {
            // SAFETY: set in `Radio::turn` around the store's work only, while the radio is borrowed shared
            unsafe { &*r }.poll();
        }
    }
    async fn pause_async() {}
}

type Store = FlashStore<Timed, NoData>;

struct Out(Vec<u8>);

impl Sink for Out {
    fn room(&self) -> usize {
        1 << 16
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
        ANSWERED.with(|a| a.set(a.get().or(Some(now()))));
    }
}

type Rec = (u16, Vec<u8>);

/// Ferrite Console writing records of one kind (`Link.writeRecords`, `writeMany`): as many to a frame as fit, the next
/// one once the last is answered, `busy` asked again from the first record not applied.
#[derive(Default)]
struct Console {
    what: u8,
    recs: Vec<Rec>,
    /// Records applied; those in the frame out now.
    at: usize,
    run: usize,
    /// When the frame out went, and when the next one goes.
    sent: Option<u64>,
    next: u64,
    /// When `busy` stops being asked again.
    end: u64,
    /// The PC's side and the wire, between an answer and the next frame.
    gap: u64,
    seq: u8,
    /// The longest a frame waited for its answer; `busy` answers; what stopped it.
    silent: u64,
    busy: u32,
    frames: u32,
    stopped: Option<(u8, String)>,
}

struct Ui {
    app: App,
    link: Session,
    out: Out,
    pc: Console,
}

struct Radio {
    st: Store,
    ui: RefCell<Ui>,
}

/// The flash's work, and the time it took.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Work {
    reads: u64,
    programs: u64,
    erases: u64,
    us: u64,
}

/// What a bulk write cost: its work until the last answer, then until the store was quiet; Console's side.
struct Cost {
    all: Work,
    us: u64,
    silent: u64,
    busy: u32,
    done: usize,
    stopped: Option<(u8, String)>,
}

impl Radio {
    fn ui() -> RefCell<Ui> {
        let set: &'static mut Settings = Box::leak(Box::new(Settings::DEFAULT));
        let alert: &'static mut AlertInfo = Box::leak(Box::new(AlertInfo::NONE));
        RefCell::new(Ui { app: App::new(set, alert), link: Session::new(true), out: Out(Vec::new()), pc: Console::default() })
    }

    fn new(f: SimFlash) -> Self {
        let r = Radio { st: FlashStore::mount(Timed::new(f), NoData), ui: Self::ui() };
        r.st.mark_saved(&r.ui.borrow().app);
        r.st.set_deferred(true);
        r
    }

    fn chip(self) -> SimFlash {
        self.st.into_parts().0.f
    }

    fn work(&self) -> Work {
        let n = self.st.nor();
        Work { reads: n.f.reads, programs: n.f.programs, erases: n.f.erases.iter().map(|&e| e as u64).sum(), us: now() }
    }

    /// A pass of the UI task, and Console at the other end of the cable.
    fn poll(&self) {
        let ms = (now() / 1000) as u32;
        let ui = &mut *self.ui.borrow_mut();
        ui.pc.turn(&mut ui.link, &mut ui.out);
        ui.link.poll(&mut ui.app, &self.st, &Device::default(), &LiveAll::default(), ms, &mut ui.out);
        while let Some(w) = ui.app.pop_write() {
            assert!(self.st.apply(w));
        }
        self.st.autosave(ms, &ui.app);
    }

    /// The main loop once: the tasks, then one piece of the store's work with the tasks polled in its waits.
    fn turn(&self) {
        self.poll();
        match self.st.next_job() {
            Some(j) => {
                HOOK.with(|h| h.set(Some(self)));
                assert!(self.st.run(j));
                HOOK.with(|h| h.set(None));
            }
            None => pass(1000),
        }
    }

    /// Console writes `recs` of `what`, the first `gap` from now, until it is done or stopped.
    fn send(&self, what: u8, recs: Vec<Rec>, gap: u64) {
        let next = now() + gap;
        self.ui.borrow_mut().pc = Console { what, recs, gap, next, end: next + BUSY_RETRY_US, ..Console::default() };
        while !self.ui.borrow().pc.done() {
            self.turn();
        }
    }

    /// [`Radio::send`], then the radio is left until its store has been quiet for 5 s.
    fn write(&self, what: u8, recs: Vec<Rec>, gap: u64) -> Cost {
        let w0 = self.work();
        self.send(what, recs, gap);
        let us = now() - w0.us;
        let (mut quiet, limit) = (now(), now() + 120_000_000);
        while now() - quiet < 5_000_000 {
            if self.st.has_jobs() {
                quiet = now();
            }
            self.turn();
            assert!(now() < limit, "the store never goes quiet");
        }
        let w = self.work();
        let ui = self.ui.borrow();
        Cost {
            all: Work { reads: w.reads - w0.reads, programs: w.programs - w0.programs, erases: w.erases - w0.erases, us: w.us - w0.us },
            us,
            silent: ui.pc.silent,
            busy: ui.pc.busy,
            done: ui.pc.at,
            stopped: ui.pc.stopped.clone(),
        }
    }
}

impl Console {
    fn done(&self) -> bool {
        self.stopped.is_some() || self.at == self.recs.len()
    }

    fn turn(&mut self, link: &mut Session, out: &mut Out) {
        if let (Some(t), false) = (self.sent, out.0.is_empty()) {
            let mut a = std::mem::take(&mut out.0);
            let k = a.len() - 1;
            let f = wire::parse(&mut a[..k]).unwrap();
            assert_eq!((f.ty, f.seq), (msg::WRITE_MANY | wire::ANSWER, self.seq));
            self.silent = self.silent.max(now() - t);
            self.sent = None;
            let ok = f.payload[0] == Status::Ok as u8;
            let applied = f.payload.get(1).map_or(0, |&n| n as usize);
            assert!(!ok || applied == self.run, "{applied} of {} applied", self.run);
            self.at += applied;
            self.next = now() + self.gap;
            if ok {
                self.end = now() + BUSY_RETRY_US;
            } else if f.payload[0] == Status::Busy as u8 && now() < self.end {
                self.busy += 1;
                self.next = now() + BUSY_SLEEP_US;
            } else {
                self.stopped = Some((f.payload[0], String::from_utf8_lossy(f.payload.get(2..).unwrap_or_default()).into()));
            }
        }
        if self.sent.is_none() && !self.done() && now() >= self.next && link.ready() {
            let mut p = vec![self.what];
            self.run = 0;
            while let Some((i, r)) = self.recs.get(self.at + self.run).filter(|(_, r)| p.len() + 3 + r.len() <= MAX_PAYLOAD) {
                p.extend_from_slice(&i.to_le_bytes());
                p.push(r.len() as u8);
                p.extend_from_slice(r);
                self.run += 1;
            }
            self.seq = self.seq.wrapping_add(1);
            self.frames += 1;
            let mut w = [0u8; MAX_WIRE];
            let n = wire::build(msg::WRITE_MANY, self.seq, &p, &mut w).unwrap();
            w[..n].iter().for_each(|&b| link.feed(b, (now() / 1000) as u32));
            self.sent = Some(now());
        }
    }
}

fn show(name: &str, c: &Cost) {
    println!(
        "{name}: {:.1} s to the last answer, {:.1} s in all; longest silence {:.2} s, {} busy; {} reads, {} programs, {} erases",
        c.us as f64 / 1e6,
        (c.all.us as f64 - 5e6) / 1e6,
        c.silent as f64 / 1e6,
        c.busy,
        c.all.reads,
        c.all.programs,
        c.all.erases
    );
}

// ---- the lists: ferrite#779 ----

const WPS: u16 = 1874;
const CONTACTS: u16 = 980;

fn wp(n: u32) -> Waypoint {
    Waypoint { name: Buf::from(format!("WP{n:05}").as_bytes()), pos: Pos { lat: n as i32 * 1000, lon: -(n as i32) }, src: WpSrc::Link }
}

fn call(n: u16) -> String {
    let l = |k: u16| (b'A' + (k % 26) as u8) as char;
    format!("VA7{}{}{}", l(n / 676), l(n / 26), l(n))
}

/// A radio with `w` waypoints (`wp(0)` the oldest) and `c` contacts.
fn lists(w: u16, c: u16) -> SimFlash {
    let s: FlashStore<SimFlash, NoData> = FlashStore::mount(SimFlash::new(), NoData);
    for n in 0..w {
        assert!(s.add_waypoint(&wp(n as u32)));
    }
    for n in 0..c {
        assert!(s.request(Op::SaveContact(Contact { call: Buf::from(call(n).as_bytes()), name: Buf::from(b"Pat") })));
    }
    s.into_parts().0
}

fn wps(d: &dyn Data) -> Vec<String> {
    (0..d.waypoints()).map(|i| d.waypoint(i).map_or("?".into(), |w| String::from_utf8_lossy(w.name.as_bytes()).into())).collect()
}

fn calls(d: &dyn Data) -> Vec<String> {
    (0..d.contacts()).map(|i| d.contact(i).map_or("?".into(), |w| String::from_utf8_lossy(w.call.as_bytes()).into())).collect()
}

fn gone(c: &str) -> Rec {
    let mut r = vec![0u8; 23];
    r[..c.len()].copy_from_slice(c.as_bytes());
    r[22] = 1;
    (ADD, r)
}

/// ferrite#779: a frame of the 79 oldest waypoints of 1,874 costs what one delete does: each sector after them written
/// once (15: 30 erases), not once a waypoint (2,370 erases, 4 minutes); and the next frame isn't left without an answer
/// for as long as Console waits.
#[test]
fn a_frame_of_waypoint_deletes_is_one_rewrite() {
    let f = lists(WPS, 0);
    let r = Radio::new(f.clone());
    let one = r.write(what::WAYPOINT, vec![(WPS - 1, vec![])], WIRE_US);
    show("1 oldest waypoint", &one);
    let r = Radio::new(f);
    // from the highest index down, as Console does; then an add, so a second frame waits behind the first's work
    let mut recs: Vec<Rec> = (WPS - 79..WPS).rev().map(|i| (i, vec![])).collect();
    let mut add = b"New".to_vec();
    add.resize(24, 0);
    add.push(2);
    recs.push((ADD, add));
    let c = r.write(what::WAYPOINT, recs, WIRE_US);
    show("79 oldest waypoints", &c);
    assert_eq!((c.done, c.stopped), (80, None));
    let left = wps(&r.st);
    assert_eq!((left.len(), left[0].as_str(), left[1].as_str()), (WPS as usize - 78, "New", "WP01873"));
    assert_eq!(left.last().map(String::as_str), Some("WP00079"));
    assert_eq!(wps(&FlashStore::mount(r.chip(), NoData)), left, "as stored");
    assert!(c.all.erases <= one.all.erases, "{} erases, one delete {}", c.all.erases, one.all.erases);
    assert!(c.silent < CONSOLE_US, "silent for {} us", c.silent);
}

/// ferrite#779: nine contacts from the start of 980 (a frame's worth): one rewrite of the 8 sectors.
#[test]
fn a_frame_of_contact_deletes_is_one_rewrite() {
    let f = lists(0, CONTACTS);
    let r = Radio::new(f.clone());
    let one = r.write(what::CONTACT, vec![gone(&call(0))], WIRE_US);
    show("1 first contact", &one);
    let r = Radio::new(f);
    let c = r.write(what::CONTACT, (0..18).map(|n| gone(&call(n))).collect(), WIRE_US);
    show("18 first contacts", &c);
    assert_eq!((c.done, c.stopped), (18, None));
    let want: Vec<String> = (18..CONTACTS).map(call).collect();
    assert_eq!(calls(&r.st), want);
    assert_eq!(calls(&FlashStore::mount(r.chip(), NoData)), want, "as stored");
    assert!(c.all.erases <= 2 * one.all.erases, "two frames: {} erases, one delete {}", c.all.erases, one.all.erases);
    assert!(c.silent < CONSOLE_US, "silent for {} us", c.silent);
}

/// LINK-38.1: a request that comes just as a 3 s rewrite begins is told `busy` after 1.4 s, a `WRITE_MANY` with no record
/// written; a `KEY` doesn't wait; a `STREAM` and a `HELLO` wait for the store, as before, and are done then.
#[test]
fn a_request_kept_waiting_is_told_busy() {
    let f = lists(WPS, 0);
    let ask = |ty: u8, p: &[u8]| {
        let r = Radio::new(f.clone());
        assert!(r.st.request(Op::DeleteWaypoint(WPS - 1)));
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, 9, p, &mut w).unwrap();
        w[..n].iter().for_each(|&b| r.ui.borrow_mut().link.feed(b, (now() / 1000) as u32));
        let t = now();
        ANSWERED.with(|a| a.set(None));
        while ANSWERED.with(Cell::get).is_none() {
            r.turn();
        }
        let mut a = std::mem::take(&mut r.ui.borrow_mut().out.0);
        let k = a.iter().position(|&b| b == 0).unwrap();
        let f = wire::parse(&mut a[..k]).unwrap();
        (f.payload[..f.payload.len().min(2)].to_vec(), ANSWERED.with(Cell::get).unwrap() - t)
    };
    let busy = Status::Busy as u8;
    let (a, us) = ask(msg::READ_MANY, &[what::WAYPOINT, 0, 0, 1, 0]);
    assert!(a == [busy] && (1_398_000..1_600_000).contains(&us), "{a:?} after {us} us");
    let (a, us) = ask(msg::WRITE_MANY, &[what::WAYPOINT, 0, 0, 0]);
    assert!(a == [busy, 0] && (1_398_000..1_600_000).contains(&us), "{a:?} after {us} us");
    for (ty, p) in [(msg::STREAM, &[msg::READ_MANY, what::WAYPOINT, 0, 0, 1, 0][..]), (msg::HELLO, b"\x01\x01test")] {
        let (a, us) = ask(ty, p);
        assert!(a[0] != busy && us > 2_000_000, "{ty:#x}: {a:?} after {us} us");
    }
    let (_, us) = ask(msg::KEY, &[1, 0]);
    assert!(us < 100_000, "KEY after {us} us");
}

/// ferrite#779: every waypoint and every contact deleted by Console, most of them or all: nothing is left, and Console
/// is never left waiting.
#[test]
fn deleting_everything() {
    let r = Radio::new(lists(WPS, CONTACTS));
    let c = r.write(what::WAYPOINT, (0..WPS).rev().map(|i| (i, vec![])).collect(), WIRE_US);
    show("all 1,874 waypoints", &c);
    assert_eq!((c.done, c.stopped, r.st.waypoints()), (WPS as usize, None, 0));
    assert!(c.silent < CONSOLE_US, "silent for {} us", c.silent);
    let c = r.write(what::CONTACT, (0..CONTACTS).map(|n| gone(&call(n))).collect(), WIRE_US);
    show("all 980 contacts", &c);
    assert_eq!((c.done, c.stopped, r.st.contacts()), (CONTACTS as usize, None, 0));
    assert!(c.silent < CONSOLE_US, "silent for {} us", c.silent);
    let s = FlashStore::mount(r.chip(), NoData);
    assert_eq!((s.waypoints(), s.contacts()), (0, 0));
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

/// LINK-55, APRS-42: whatever a frame holds, it leaves the list as its records applied one after another do: each index
/// means the list as the ones before it left it, in any order; adds and replaces among the deletes; one that can't be
/// (an index past the end by then, a callsign deleted earlier in the frame) stops it there, those before it done.
#[test]
fn a_frame_does_what_its_records_say_in_order() {
    let mut r = Rng(0x0779_0001);
    for round in 0..150 {
        let (n, k) = (r.below(300) as u16, r.below(300) as u16);
        let radio = Radio::new(lists(n, k));
        let mut want = wps(&radio.st);
        let (mut recs, mut done, mut stop) = (Vec::new(), 0, false);
        for j in 0..1 + r.below(100) {
            let add = r.below(12) == 0;
            let past = (r.below(40) == 0) as u64;
            let i = if add { ADD } else { r.below(want.len() as u64 + past) as u16 };
            let rec = if add || r.below(12) == 0 {
                let mut b = format!("N{round}-{j}").into_bytes();
                b.resize(24, 0);
                b.push(2);
                b
            } else {
                vec![]
            };
            if !stop {
                match (i, rec.is_empty()) {
                    (ADD, false) => want.insert(0, format!("N{round}-{j}")),
                    (i, _) if i as usize >= want.len() => stop = true,
                    (i, true) => _ = want.remove(i as usize),
                    (i, false) => want[i as usize] = format!("N{round}-{j}"),
                }
                done += !stop as usize;
            }
            recs.push((i, rec));
        }
        let c = radio.write(what::WAYPOINT, recs, WIRE_US);
        assert_eq!((c.done, c.stopped.map(|s| s.0)), (done, stop.then_some(Status::NotFound as u8)), "round {round}");
        assert_eq!(wps(&radio.st), want, "round {round}");
        // the contacts: random ones, some twice, some not there
        let mut want = calls(&radio.st);
        let (mut recs, mut done, mut stop) = (Vec::new(), 0, false);
        for _ in 0..1 + r.below(20) {
            let c = call(r.below(k as u64 + 1) as u16);
            if !stop {
                match want.iter().position(|w| *w == c) {
                    Some(i) => _ = want.remove(i),
                    None => stop = true,
                }
                done += !stop as usize;
            }
            recs.push(gone(&c));
        }
        let c = radio.write(what::CONTACT, recs, WIRE_US);
        assert_eq!((c.done, c.stopped.map(|s| s.0)), (done, stop.then_some(Status::NotFound as u8)), "round {round}");
        assert_eq!(calls(&radio.st), want, "round {round}");
        let s = FlashStore::mount(radio.chip(), NoData);
        assert_eq!(calls(&s), want, "round {round}: as stored");
    }
}

// ---- the channels: ferrite#780 ----

const ZONES: ZoneId = 510;

/// 510 zones, no channels.
fn zoned() -> SimFlash {
    let s: FlashStore<SimFlash, NoData> = FlashStore::mount(SimFlash::new(), NoData);
    for _ in 0..ZONES {
        assert!(s.add_zone(b"Z", &ZoneCfg { shown: true, ..ZoneCfg::default() }));
    }
    s.into_parts().0
}

fn chan(n: u16, z: ZoneId) -> Rec {
    let mut b = [&n.to_le_bytes()[..], &z.to_le_bytes(), &(43_000_000 + n as u32 * 250).to_le_bytes(), format!("CH{n:04}").as_bytes()].concat();
    b.resize(41, 0);
    (n, b)
}

/// Each zone's count: as the store gives it, as a fresh count of the records says, and as the records keep it.
fn counts_agree(s: &Store, what: &str) {
    let mut per = vec![0u16; ZONES as usize];
    for n in 0..MAX_CHANNELS {
        if let Some(c) = s.get(n).filter(|c| c.zone != NO_ZONE) {
            per[c.zone as usize] += 1;
        }
    }
    for z in 0..s.zones() {
        assert_eq!(s.zone_len(z), per[z as usize], "{what}: zone {z}");
        let mut b = [0u8; ferrite_store::records::ZONE_LEN];
        s.nor().read(ferrite_store::records::zone_addr(z), &mut b).unwrap();
        assert_eq!(ferrite_store::records::zone_count(&b), Some(per[z as usize]), "{what}: zone {z}'s record");
    }
}

/// ferrite#780: 4,000 channels, neighbours in different zones or grouped by zone, cost the same: no pass over every
/// channel for a zone's count (3,490 of them, 170 s), and the counts written after it take one rewrite a zone sector
/// (5), with the link answered in time all along.
#[test]
fn channel_writes_dont_depend_on_the_zones_order() {
    let mut took = Vec::new();
    for (name, zone) in [("grouped by zone", (|n| n / 8) as fn(u16) -> ZoneId), ("every one in another zone", |n| n % ZONES)] {
        let r = Radio::new(zoned());
        let c = r.write(what::CHANNEL, (0..MAX_CHANNELS).map(|n| chan(n, zone(n))).collect(), 1000);
        show(&format!("4,000 channels, {name}"), &c);
        assert_eq!((c.done, c.stopped), (4000, None));
        assert!(c.silent < CONSOLE_US, "silent for {} us", c.silent);
        assert!(!r.st.counts_pending());
        counts_agree(&r.st, name);
        assert!(!FlashStore::mount(r.chip(), NoData).counts_pending(), "{name}: a mount finds them right");
        took.push(c.all);
    }
    let (g, s) = (took[0], took[1]);
    assert!(s.us < g.us * 11 / 10 && s.reads < g.reads * 11 / 10, "{s:?} against {g:?}");
    assert!(g.erases <= 15 && s.erases <= 15, "5 zone sectors: {} and {} erases", g.erases, s.erases);
}

/// ferrite#780: what Console asks right after a bulk write that touched every zone is answered while it still waits:
/// the zone counts are being written then.
#[test]
fn the_link_answers_while_the_counts_are_written() {
    let r = Radio::new(zoned());
    r.send(what::CHANNEL, (0..MAX_CHANNELS).map(|n| chan(n, n % ZONES)).collect(), 1000);
    // the counts' write begins 2 s after the last channel's; the next request comes just after that
    let c = r.write(what::CHANNEL, vec![chan(3, 9)], 2_300_000);
    show("one more while the counts are written", &c);
    assert!(c.silent > 100_000, "it did come while the store worked");
    assert!(c.silent < CONSOLE_US && c.stopped.is_none(), "silent for {} us", c.silent);
    counts_agree(&r.st, "after");
}

/// CHAN-35, CHAN-36: random channel writes and deletes in a few hundred zones, over the link and off it: after each lot
/// the counts are what a fresh count of the records gives, and full zones stay at 256.
#[test]
fn counts_follow_every_write() {
    let mut r = Rng(0x0780_0002);
    let radio = Radio::new(zoned());
    for round in 0..12 {
        let recs: Vec<Rec> = (0..400)
            .map(|_| {
                let n = r.below(MAX_CHANNELS as u64) as u16;
                match r.below(5) {
                    0 => (n, vec![]),
                    1 => chan(n, NO_ZONE),
                    2 => chan(n, r.below(3) as u16),
                    _ => chan(n, r.below(ZONES as u64) as u16),
                }
            })
            .collect();
        let c = radio.write(what::CHANNEL, recs, 1000);
        assert!(c.stopped.is_none_or(|s| s.1.contains("full")), "round {round}");
        counts_agree(&radio.st, &format!("round {round}"));
    }
    let s = radio.st;
    s.set_deferred(false);
    assert!(s.apply(ChanWrite::Put { ch: channel(1, 5, 14_400_000, "x", DEFAULT_CFG), from: None }));
}

/// Decision 227, LINK-53: two queued writes to one channel that share its sector's rewrite land in order: a position
/// sent right behind its channel's own write lands on that channel as written (it was put on the record before it, and
/// the write lost), and the zones' counts and the slots' lists follow both.
#[test]
fn two_writes_to_one_channel_in_one_rewrite() {
    let s: FlashStore<SimFlash, NoData> = FlashStore::mount(zoned(), NoData);
    let put = |z, name| ChanWrite::Put { ch: channel(70, z, 14_500_000, name, DEFAULT_CFG), from: None };
    let pos = Pos { lat: 490_000_000, lon: -1_230_000_000 };
    assert!(s.apply(put(1, "Old")));
    s.slot_zones([1, 2, 3]);
    s.set_deferred(true);
    // the first of each lot runs, the ones behind it are merged into its rewrite
    let lots: [(&[ChanWrite], ZoneId, &str); 3] = [
        (&[put(2, "New"), ChanWrite::Pos { num: 70, pos: Some(pos) }], 2, "New"),
        (&[put(3, "A"), ChanWrite::Delete(71), put(1, "B")], 1, "B"),
        (&[ChanWrite::Delete(70), ChanWrite::Delete(71), put(3, "C")], 3, "C"),
    ];
    for (k, (lot, zone, name)) in lots.into_iter().enumerate() {
        let erases = s.nor().erases.iter().sum::<u32>();
        assert!(lot.iter().all(|&w| s.apply(w)));
        while let Some(j) = s.next_job() {
            assert!(s.run(j));
        }
        assert_eq!(s.nor().erases.iter().sum::<u32>() - erases, 2, "lot {k}: one rewrite");
        let c = s.get(70).unwrap();
        assert_eq!((c.zone, c.name()), (zone, name.as_bytes()), "lot {k}");
        assert_eq!(s.position(70), (k < 2).then_some(pos), "lot {k}");
        for z in 1..4 {
            assert_eq!((s.zone_len(z), s.zone_at(z, 0).map(|c| c.num)), ((z == zone) as u16, (z == zone).then_some(70)), "lot {k}: zone {z}");
        }
    }
}

// ---- power cuts ----

fn done(s: &Store) {
    while let Some(j) = s.next_job() {
        s.run(j);
    }
}

/// `op` with the power cut at every program and erase it makes (its first byte, its middle, its last), and at every one
/// the mount after each of a few of those cuts makes: what `see` sees is always as before or as after, whole, and the
/// store takes a write afterwards. How many cuts left it before, and after.
fn cuts<T: PartialEq + std::fmt::Debug>(base: &SimFlash, warm: &dyn Fn(&Store), op: &dyn Fn(&Store), see: &dyn Fn(&Store) -> T) -> (u32, u32) {
    let run = |cut: Option<u64>| {
        let s = FlashStore::mount(Timed::new(base.clone()), NoData);
        s.set_deferred(true);
        warm(&s);
        done(&s);
        let was = see(&s);
        let mut n = s.nor();
        (n.marks, n.f.cut_at) = (Some(vec![n.f.ops]), cut);
        n.f.seed(cut.unwrap_or(1) * 0x9E37_79B9);
        drop(n);
        op(&s);
        done(&s);
        let mut n = s.into_parts().0;
        n.f.power_on();
        (was, n.f, n.marks.unwrap())
    };
    // where to cut between two marks: a command's first, middle and last byte
    let points = |m: &[u64]| -> Vec<u64> {
        let mut p: Vec<u64> = m.windows(2).flat_map(|w| [w[0] + 1, (w[0] + w[1]).div_ceil(2), w[1]]).collect();
        p.dedup();
        p
    };
    let (before, f, marks) = run(None);
    let after = see(&FlashStore::mount(Timed::new(f), NoData));
    assert!(before != after);
    let (mut old, mut new) = (0, 0);
    let mut check = |f: SimFlash, at: &str| {
        let got = see(&FlashStore::mount(Timed::new(f), NoData));
        assert!(got == before || got == after, "{at}: {got:?}\nbefore {before:?}\nafter {after:?}");
        if got == before { old += 1 } else { new += 1 }
    };
    for (k, cut) in points(&marks).into_iter().enumerate() {
        let (_, f, _) = run(Some(cut));
        check(f.clone(), &format!("cut at {cut}"));
        if k % 9 != 0 {
            continue;
        }
        // the power goes again while the mount puts it right
        let mut t = Timed::new(f.clone());
        t.marks = Some(vec![t.f.ops]);
        let again = FlashStore::mount(t, NoData).into_parts().0.marks.unwrap();
        for c in points(&again).into_iter().step_by(5) {
            let mut t = Timed::new(f.clone());
            t.f.cut_at = Some(c);
            let mut t = FlashStore::mount(t, NoData).into_parts().0;
            t.f.power_on();
            check(t.f, &format!("cut at {cut}, then at {c} in the mount"));
        }
    }
    (old, new)
}

/// ferrite#779, INBOX-13: a cut at any program or erase of several waypoints' or contacts' delete, or of the mount after
/// one, leaves the whole list as it was or without all of them: none twice, none of the others lost. With the scratch
/// ring wrapping in the run, a last sector left empty, and the whole list deleted.
#[test]
fn a_cut_leaves_all_the_deletes_or_none() {
    let many = |contacts, at: &[u16]| {
        let mut a = [0; ferrite_app::data::DELETE_CHUNK];
        a[..at.len()].copy_from_slice(at);
        Op::DeleteMany { contacts, n: at.len() as u8, at: a }
    };
    let base = lists(3 * 127 + 20, 2 * 127 + 9);
    let still = |_: &Store| {};
    // 31 rewrites before it: the run starts on the ring's last sectors
    let warm = |s: &Store| {
        for n in 0..31 {
            assert!(s.request(Op::SaveContact(Contact { call: Buf::from(call(262).as_bytes()), name: Buf::from(format!("n{}", n % 2).as_bytes()) })));
            done(s);
        }
    };
    let see = |s: &Store| (wps(s), calls(s));
    let two = |s: &Store| {
        assert!(s.request(many(false, &[400, 390, 300, 131])) && s.request(many(false, &[130, 7, 0])));
    };
    let (old, new) = cuts(&base, &still, &two, &see);
    println!("waypoints: {old} before, {new} after");
    assert!(old > 50 && new > 50);
    let tail: Vec<u16> = (0..24).map(|k| 250 - k * 10).collect();
    let (old, new) = cuts(&base, &warm, &|s| assert!(s.request(many(true, &tail))), &see);
    println!("contacts, the ring wrapping: {old} before, {new} after");
    assert!(old > 30 && new > 30);
    let all: Vec<u16> = (0..140u16).rev().collect();
    let whole = |s: &Store| all.chunks(32).for_each(|c| assert!(s.request(many(false, c))));
    let (old, new) = cuts(&lists(140, 0), &still, &whole, &see);
    println!("all of them: {old} before, {new} after");
    assert!(old > 2 && new > 2);
}

/// ferrite#780, CHAN-36: a cut at any program or erase of the counts' write (every zone's, all 5 sectors) loses no zone
/// and no channel, and the next mount has every count right.
#[test]
fn a_cut_in_the_counts_write_loses_nothing() {
    let r = Radio::new(zoned());
    r.send(what::CHANNEL, (0..700).map(|n| chan(n, n % ZONES)).collect(), 1000);
    done(&r.st);
    let base = r.chip();
    let fresh = |f: SimFlash| {
        let s = FlashStore::mount(Timed::new(f), NoData);
        s.set_deferred(true);
        s
    };
    let run = |cut: Option<u64>| {
        let s = fresh(base.clone());
        assert!(s.counts_pending());
        let mut n = s.nor();
        (n.marks, n.f.cut_at) = (Some(vec![n.f.ops]), cut);
        drop(n);
        settle(&s);
        let mut n = s.into_parts().0;
        n.f.power_on();
        (n.f, n.marks.unwrap())
    };
    let marks = run(None).1;
    assert!(marks.len() > 5 * 28, "all 5 sectors: {} commands", marks.len());
    for w in marks.windows(2).step_by(3) {
        let s = fresh(run(Some((w[0] + w[1]).div_ceil(2))).0);
        assert_eq!((s.zones(), s.count()), (ZONES, 700), "cut at {}", w[0]);
        settle(&s);
        assert!(!s.counts_pending());
        for z in (0..ZONES).step_by(7) {
            assert_eq!(s.zone_len(z), 1 + (z < 190) as u16, "zone {z}, cut at {}", w[0]);
        }
        counts_agree(&s, "after the cut");
    }
}

/// CHAN-12, SAFE-1: a cut at any program or erase of a zone's delete (its channels go 64 to a rewrite) loses no channel
/// and changes none but for its zone: each of the zone's is still in it or in none, the other zones' stay, every count is
/// right after the next mount, and asked again the delete finishes. The last zone, whose record goes, and an earlier one.
#[test]
fn a_cut_in_a_zones_delete_loses_no_channel() {
    let r = Radio::new(zoned());
    r.send(what::CHANNEL, (0..300).map(|n| chan(n, if n % 3 == 0 { ZONES - 1 } else { n % 3 })).collect(), 1000);
    done(&r.st);
    settle(&r.st);
    let base = r.chip();
    let all = |s: &Store| (0..310).map(|n| s.get(n)).collect::<Vec<_>>();
    for z in [ZONES - 1, 1] {
        let last = z == ZONES - 1;
        let run = |cut: Option<u64>| {
            let s = FlashStore::mount(Timed::new(base.clone()), NoData);
            s.set_deferred(true);
            let was = all(&s);
            let mut n = s.nor();
            (n.marks, n.f.cut_at) = (Some(vec![n.f.ops]), cut);
            drop(n);
            assert!(s.request(Op::DeleteZone(z)));
            done(&s);
            let mut n = s.into_parts().0;
            n.f.power_on();
            (was, n.f, n.marks.unwrap())
        };
        let marks = run(None).2;
        assert!(marks.len() > 40, "zone {z}: {} commands", marks.len());
        let (mut part, mut whole) = (0, 0);
        for w in marks.windows(2) {
            for cut in [w[0] + 1, (w[0] + w[1]).div_ceil(2), w[1]] {
                let (was, f, _) = run(Some(cut));
                let s = FlashStore::mount(Timed::new(f), NoData);
                s.set_deferred(true);
                let mut left = 0;
                for (a, b) in was.iter().zip(all(&s)) {
                    let mut want = *a;
                    if let (Some(w), Some(b)) = (&mut want, &b) {
                        if w.zone == z && b.zone == NO_ZONE {
                            w.zone = NO_ZONE;
                        }
                        left += (b.zone == z) as u16;
                    }
                    assert!(want == b, "zone {z}, cut at {cut}: {a:?} became {b:?}");
                }
                if left == 0 { whole += 1 } else { part += 1 }
                assert!(left == 0 || s.zones() == ZONES, "zone {z} gone with {left} channels still in it, cut at {cut}");
                assert!(s.zones() >= ZONES - last as u16);
                settle(&s);
                counts_agree(&s, "after the cut");
                if s.zones() > z {
                    assert!(s.request(Op::DeleteZone(z)));
                    done(&s);
                }
                assert_eq!((s.zones(), s.count()), (ZONES - last as u16, 300), "zone {z}, cut at {cut}, deleted again");
                assert!(all(&s).iter().flatten().all(|c| c.zone != z));
            }
        }
        println!("zone {z}: {part} with channels left in it, {whole} without");
        assert!(part > 10 && whole > 0);
    }
}

/// The store alone until its counts are written.
fn settle(s: &Store) {
    let ui = Radio::ui();
    for ms in (0..20_000).step_by(1000) {
        s.autosave(ms, &ui.borrow().app);
        done(s);
    }
}
