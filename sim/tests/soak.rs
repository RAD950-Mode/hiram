//! The soak: long random sessions on a radio filled to its limits, with everything arriving at once, for the random
//! restarts users see. Where `monkey.rs` drives the simulator (sample data, writes done at once), this drives the
//! firmware's own UI pass over the radio's own records (`soak_rig`): 4,000 channels with positions in 512 zones, full
//! logs, messages, heard list, waypoints and contacts; APRS packets, pages, ACARS, alerts and a moving GPS; a link
//! session reading and writing and one on Bluetooth; keys fast, held and together; every screen and mode, PTT at any
//! moment; UI passes inside the store's writes; power cuts in the middle of them; the milliseconds' and the days' wraps.
//!
//! A failure prints the seed and the steps shrunk to a short list. `FERRITE_SOAK_SEED=S` runs one seed (printing its
//! steps), `FERRITE_SOAK=N` runs N sessions a test (default 1, the short soak), `FERRITE_SOAK_STEPS` their length,
//! `FERRITE_SOAK_SECS` when to stop. `FERRITE_SOAK_MAX_MS` is the longest pass that isn't a failure.
//! `FERRITE_SOAK_COST=1` prints the slow passes, worst first.

mod soak_rig;

use ferrite_app::chan::{Channel, ChannelStore, MAX_CHANNELS, MAX_ZONES};
use ferrite_app::data::{Contact, Data, Event, Op, Pos, Src, Waypoint, WpSrc, ZoneCfg};
use ferrite_app::screens::nav;
use ferrite_core::keys::{Key, PTT_A, PTT_B};
use ferrite_core::link::{self as wire, msg, what};
use ferrite_core::msg::{GpsFix, GpsSky, SkySat};
use ferrite_fuzzkit::{mutate, Rng};
use ferrite_sim::simcore::{SimCore, Stored};
use ferrite_store::sim::SimFlash;
use ferrite_ui::text::Buf;
use soak_rig::{frame, Rig, Slowp, Wake};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;

fn env(k: &str, d: u64) -> u64 {
    std::env::var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d)
}

const HERE: Pos = Pos { lat: 492_000_000, lon: -1_231_000_000 };

fn near(i: u32) -> Pos {
    Pos { lat: HERE.lat + ((i * 7919) % 4001) as i32 * 1_100 - 2_200_000, lon: HERE.lon + ((i * 104_729) % 4003) as i32 * 1_700 - 3_400_000 }
}

/// Every table at its limit, the rings full (built once): the sample's settings and slots, APRS on, a callsign.
fn full_flash() -> SimFlash {
    SimFlash::from_image(full_image())
}

/// The full image with stored bytes damaged all over (bits cleared as a cut write leaves them, or any value), each
/// used sector hit about `per` times.
fn damaged_flash(seed: u64, per: usize) -> SimFlash {
    let r = &mut Rng::new(seed ^ 0xDA3A);
    let mut img = full_image().to_vec();
    for s in img.chunks_mut(4096).filter(|s| s.iter().any(|&b| b != 0xFF)) {
        for _ in 0..r.below(2 * per + 1) {
            let at = r.below(s.len());
            let run = if r.one_in(4) { r.range(2, 200) } else { 1 };
            let any = r.one_in(2);
            for b in s[at..].iter_mut().take(run) {
                *b = if any { r.byte() } else { *b & r.byte() };
            }
        }
    }
    SimFlash::from_image(&img)
}

fn full_image() -> &'static [u8] {
    static IMG: OnceLock<Vec<u8>> = OnceLock::new();
    IMG.get_or_init(|| {
        let mut sim = SimCore::with_flash(1, false, Stored::Sample);
        for t in 0..200 {
            sim.step(t * 20);
        }
        {
            let s = sim.app_mut().settings_mut();
            s.set_callsign(b"VE7ABC");
            s.aprs_mode = true;
            s.popups = true;
        }
        let s = sim.store();
        while s.zones() < MAX_ZONES {
            let i = s.zones();
            assert!(s.add_zone(format!("Zone {i:03} WXYZWXYZ").as_bytes(), &ZoneCfg { shown: true, scan_all: i % 3 == 0, by_distance: i % 5 == 0, ..ZoneCfg::default() }), "zone {i}");
        }
        for num in 0..MAX_CHANNELS {
            if s.get(num).is_some() {
                continue;
            }
            // zone 20 full, the rest spread
            let zone = if num % 16 == 0 { 20 } else { 21 + num % (MAX_ZONES - 21) };
            let mut c = Channel { num, zone, rx: 14_400_000 + (num as u32 % 160) * 1_250, name: [0; 16], cfg: ferrite_app::slot::DEFAULT_CFG, flags: 0, tones: 0 };
            c.set_name(format!("CH{num:04} WXYZWXYZW").as_bytes());
            assert!(s.put_with_position(c, Some(near(num as u32))), "channel {num}");
        }
        let mut n = 0u32;
        while s.request(Op::PutWaypoint(wire::ADD, Waypoint { name: Buf::from(format!("WP{n:05} WXYZWXYZ").as_bytes()), pos: near(n), src: WpSrc::Link })) && n < 3000 {
            n += 1;
        }
        n = 0;
        while s.request(Op::SaveContact(Contact { call: Buf::from(format!("V{}7{}{}{}-9", (b'A' + (n / 676 % 26) as u8) as char, (b'A' + (n / 26 % 26) as u8) as char, (b'A' + (n % 26) as u8) as char, (b'A' + (n % 7) as u8) as char).as_bytes()), name: Buf::from(&b"Contact name"[..]) })) && n < 1016 {
            n += 1;
        }
        for i in 0..1200u32 {
            s.log(&Event { part: 0, src: [Src::Aprs, Src::Same, Src::Aprs][i as usize % 3], ago_s: 60, freq: 14_439_000, slot: 2, unread: i % 4 == 0, id: 0, x: 0, y: 0, pos: None, name: Buf::from(format!("VE7X{}-{}", (b'A' + (i % 26) as u8) as char, i % 16).as_bytes()), text: Buf::from(&b"The quick brown fox jumps over the lazy dog 0123456789 and back"[..]) });
        }
        for i in 0..600u32 {
            s.message_in(i % 3 != 0, format!("VE7M{}-{}", (b'A' + (i % 26) as u8) as char, i % 16).as_bytes(), b"Sixty-seven characters of a message, the longest one APRS can carry..", 600);
        }
        sim.flush();
        sim.flash_image()
    })
}

/// The packets heard: positions near here from 70 stations, Mic-E, messages to us and to all, acks, objects.
fn packet(r: &mut Rng) -> Vec<u8> {
    let call = format!("VE7{}{}-{}", (b'A' + r.below(7) as u8) as char, (b'A' + r.below(10) as u8) as char, r.below(16));
    let (la, lo) = (r.below(6000), r.below(6000));
    let id = r.below(1000);
    let info: String = match r.below(12) {
        0..=3 => format!("!49{:02}.{:02}N/123{:02}.{:02}W>{:03}/{:03}comment {id}", la / 100, la % 100, lo / 100, lo % 100, r.below(361), r.below(200)),
        4 => format!("=49{:02}.{:02}N/123{:02}.{:02}W-PHG2360/A=000{:03} the quick brown fox jumps over it all", la / 100, la % 100, lo / 100, lo % 100, r.below(1000)),
        5 | 6 => format!(":VE7ABC   :message number {id} with some words in it{{{id}"),
        7 => format!(":CQ       :anyone about {id}"),
        8 => format!(":VE7ABC   :{}{}", ["ack", "rej"][r.below(2)], r.below(100)),
        9 => format!(";OBJ{:03}   *092345z49{:02}.{:02}N/123{:02}.{:02}W-object", id, la / 100, la % 100, lo / 100, lo % 100),
        10 => ">status text, the longest that a status report has room for 0123456789".into(),
        _ => format!(":VE7ABC   :?APRS{}", ["P", "D", "S", "H", "T"][r.below(5)]),
    };
    let dest = ["APRS", "APAT81", "T7SVWP", "APDR16"][r.below(4)];
    let f = frame(format!("{call}>{dest},WIDE1-1,WIDE2-{}:{info}", 1 + r.below(2)).as_bytes()).unwrap_or_default();
    let mut f = f;
    if r.one_in(5) {
        mutate(r, &mut f, 340, &[]);
    }
    f
}

fn page(r: &mut Rng) -> ferrite_core::decoders::Page {
    let mut p = ferrite_core::decoders::Page { capcode: 1_234_560 + r.below(20) as u32, baud: [512, 1200, 2400][r.below(3)], function: r.below(4) as u8, numeric: r.one_in(3), len: 0, text: [0; ferrite_core::decoders::PAGE_TEXT] };
    let n = r.len(p.text.len());
    for b in p.text.iter_mut().take(n) {
        *b = if r.one_in(30) { r.byte() } else { 32 + r.below(95) as u8 };
    }
    p.len = n as u8;
    p
}

fn acars(r: &mut Rng) -> Vec<u8> {
    let f = &ferrite_app::acars::sample::FRAMES[r.below(12)].1;
    let text: Vec<u8> = (0..r.len(200)).map(|_| 32 + r.below(95) as u8).collect();
    let mut out = [0u8; 256];
    let n = ferrite_core::acars::encode(&ferrite_core::acars::Fields { text: &text, more: r.one_in(3), ..*f }, &mut out);
    let mut v = out[..n].to_vec();
    if r.one_in(5) {
        mutate(r, &mut v, 250, &[]);
    }
    v
}

/// A request to the radio's link, as a PC or a phone sends it (some damaged).
fn request(r: &mut Rng, seq: u8) -> Vec<u8> {
    let mut p: Vec<u8> = Vec::new();
    let num = r.below(4100) as u16;
    let ty = match r.below(16) {
        0 | 1 => {
            p.extend([*r.pick(&[what::CHANNEL, what::ZONE, what::POSITION, what::WAYPOINT, what::CONTACT, what::PRESET, what::SAT, what::LIST_HASH, what::PRESET_SKIPS, what::DTMF]), num as u8, (num >> 8) as u8, 0, 16]);
            msg::READ_MANY
        }
        2 | 3 => {
            p.extend([*r.pick(&[msg::READ_MANY, msg::HEARD, msg::MSGS, msg::LOG_READ, msg::UI])]);
            p.extend(if p[0] == msg::READ_MANY { vec![what::CHANNEL, num as u8, (num >> 8) as u8, 0, 16] } else if p[0] == msg::UI { vec![r.below(4) as u8] } else { vec![0xFF; 4] });
            msg::STREAM
        }
        4 | 5 => {
            // a few channels, or positions, or waypoints
            let w = *r.pick(&[what::CHANNEL, what::POSITION, what::WAYPOINT]);
            p.push(w);
            for k in 0..1 + r.below(4) as u16 {
                let n = num.saturating_add(k);
                let rec: Vec<u8> = match w {
                    what::CHANNEL if r.one_in(6) => vec![],
                    what::CHANNEL => {
                        let mut v = [&n.to_le_bytes()[..], &(r.below(513) as u16).to_le_bytes(), &(14_400_000 + r.below(400) as u32 * 1000).to_le_bytes(), format!("LINK{n:04}").as_bytes()].concat();
                        v.resize(41, 0);
                        v
                    }
                    what::POSITION => [near(n as u32).lat.to_le_bytes(), near(n as u32).lon.to_le_bytes()].concat(),
                    _ if r.one_in(3) => vec![],
                    _ => [b"NEW WAYPOINT 123".as_slice(), &near(n as u32).lat.to_le_bytes(), &near(n as u32).lon.to_le_bytes(), &[2]].concat(),
                };
                p.extend((if w == what::WAYPOINT && r.one_in(2) { wire::ADD } else { n }).to_le_bytes());
                p.push(rec.len() as u8);
                p.extend(rec);
            }
            msg::WRITE_MANY
        }
        6 => {
            p.extend([what::CHANNEL, num as u8, (num >> 8) as u8]);
            msg::DELETE
        }
        7 | 8 => {
            p.push(r.below(4) as u8);
            msg::UI
        }
        9 => msg::STATE,
        10 => {
            p.extend(r.pick(&[&b"slot A 146.52"[..], b"slot B 446.0", b"dump", b"ui", b"set 0 5 3 On", b"set 0 6 1 On", b"set 0 7 2 Watch", b"zone 5", b"ch 12", b"slot C 162.55", b"set 0 1 1 A+B+C", b"xb start", b"xb stop", b"set 0 7 7 3 On", b"set 0 7 7 3 Off", b"set 0 7 1 Daylight", b"gps"]).iter());
            msg::CMD
        }
        11 => msg::MORE,
        12 => {
            p.extend([0xFF, 0xFF, 0xFF, 0xFF]);
            *r.pick(&[msg::LOG_READ, msg::MSGS, msg::HEARD, msg::ACARS])
        }
        13 => {
            p.extend([r.byte(), r.byte()]);
            msg::SUBSCRIBE
        }
        14 => {
            p.push(r.below(3) as u8);
            msg::SLOT
        }
        _ => {
            p.extend([1, b'p', b'c']);
            msg::HELLO
        }
    };
    if r.one_in(12) {
        mutate(r, &mut p, 250, &[]);
    }
    let mut out = [0u8; wire::MAX_WIRE];
    let n = wire::build(ty, seq, &p, &mut out).unwrap_or(0);
    let mut v = out[..n].to_vec();
    if r.one_in(30) {
        mutate(r, &mut v, 300, &[]);
    }
    v
}

const KEYS: [Key; 22] = [
    Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Left, Key::Right, Key::Slot, Key::VfoMem, Key::Star, Key::Hash,
    Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5), Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9), Key::Side(1), Key::Side(2),
];

#[derive(Clone, Debug)]
enum Step {
    /// Down for this long, ms.
    Key(Key, u32),
    /// Two keys at once: the first down, the second down and up, the first up.
    Two(Key, Key, u32),
    /// Keys as fast as they come, a pass apart.
    Fast(Vec<Key>),
    Knob(i8, u8),
    PttDown(bool),
    PttUp(bool),
    Open(usize),
    Home,
    Wait(u32),
    Frames(Vec<Vec<u8>>),
    Page(Box<ferrite_core::decoders::Page>),
    Acars(Vec<u8>),
    Alert,
    /// The GPS's: moving by this each second, or none (a fix lost), or its time moved.
    Gps { fix: bool, dlat: i32, dlon: i32 },
    Clock(i64),
    /// Bytes on the cable or Bluetooth.
    Link { bt: bool, bytes: Vec<u8> },
    Deaf(bool),
    Carriers(u8),
    Battery(u8, u16),
    Refuse(usize),
    Off,
    /// The power goes after this many flash operations.
    Cut(u64),
    Erase(u32),
}

fn steps(seed: u64, n: usize) -> Vec<Step> {
    let r = &mut Rng::new(seed ^ 0x50AC_0000);
    let mut v = vec![Step::Gps { fix: true, dlat: 900, dlon: 700 }];
    let mut seq = 0u8;
    let mut held = [false; 2];
    while v.len() < n {
        v.push(match r.below(100) {
            0..=17 => Step::Key(*r.pick(&KEYS), 60),
            18..=23 => Step::Key(*r.pick(&KEYS), 800 + r.below(1500) as u32),
            24..=26 => Step::Two(*r.pick(&KEYS), *r.pick(&KEYS), r.below(900) as u32),
            27..=30 => Step::Fast((0..r.range(3, 12)).map(|_| *r.pick(&KEYS)).collect()),
            31..=36 => Step::Knob(*r.pick(&[1, -1, 1, -1, 3, -3, 40, -40, 127, -128]), r.range(1, 12) as u8),
            37..=41 => {
                let b = r.one_in(4);
                held[b as usize] = !held[b as usize];
                if held[b as usize] { Step::PttDown(b) } else { Step::PttUp(b) }
            }
            42..=52 => Step::Open(r.below(nav::ALL.len())),
            53 | 54 => Step::Home,
            55..=60 => Step::Wait(*r.pick(&[100, 1000, 3000, 6000, 20_000])),
            61..=67 => Step::Frames((0..r.range(1, 6)).map(|_| packet(r)).collect()),
            68 | 69 => Step::Page(Box::new(page(r))),
            70 | 71 => Step::Acars(acars(r)),
            72 => Step::Alert,
            73 | 74 => Step::Gps { fix: !r.one_in(4), dlat: r.below(20_000) as i32 - 10_000, dlon: r.below(20_000) as i32 - 10_000 },
            75 => Step::Clock(*r.pick(&[-86_400, 86_400, -3600, 40 * 86_400, 5400])),
            76..=89 => {
                let bt = r.one_in(3);
                let mut bytes = Vec::new();
                for _ in 0..r.range(1, 5) {
                    seq = seq.wrapping_add(1);
                    bytes.extend(request(r, seq));
                }
                Step::Link { bt, bytes }
            }
            90 => Step::Deaf(r.one_in(3)),
            91 | 92 => Step::Carriers(r.below(8) as u8),
            93 => Step::Battery(*r.pick(&[100, 60, 20, 9, 3, 0]), *r.pick(&[8400, 7600, 7000, 6600, 6000])),
            94 => Step::Refuse(r.below(20)),
            95 => Step::Off,
            96 => Step::Cut(r.below(6000) as u64),
            97 => Step::Erase(*r.pick(&[1, 12, 45, 300])),
            _ => Step::Wait(300),
        });
    }
    v
}

/// The refusals (`crash`'s list, by number).
fn refusal(i: usize) -> ferrite_core::txplan::Refusal {
    use ferrite_core::txplan::Refusal::*;
    [OutOfBand, NotCalibrated, RxOnlyChannel, Busy, Battery, Locked, InProgress, NoCallsign, RxOnlyBuild, ReceiveOnlyHere, Crossband, RelayMismatch, AmRxOnly, WfmRxOnly, Emergency, ReleasePtt, PttAtBoot, Hot, Broadcast, Cable][i % 20]
}

/// A session: the rig and the world around it.
struct World {
    rig: Option<Box<Rig>>,
    gps: Option<(Pos, i32, i32)>,
    unix: i64,
    fixed_at: u64,
}

impl World {
    fn new(seed: u64) -> World {
        // one in three starts near the milliseconds' wrap (49.7 days), one near its half
        let t0 = match seed % 3 {
            0 => (1u64 << 32) - 60_000,
            1 => (1u64 << 31) - 60_000,
            _ => 1000,
        };
        // near a new year, a leap day, or no clock yet
        let unix = [1_798_761_500, 1_835_394_900, 1_792_000_000][(seed / 3) as usize % 3];
        // one session in four on damaged records (the replays' seed 1 isn't one)
        let flash = if seed % 4 == 3 { damaged_flash(seed, 1 << (seed / 4 % 5)) } else { full_flash() };
        World { rig: Some(Rig::new(flash, t0)), gps: None, unix, fixed_at: 0 }
    }

    fn rig(&self) -> &Rig {
        self.rig.as_deref().unwrap()
    }

    /// A turn, the GPS's sentence once a second, and a power cycle when the power went.
    fn turn(&mut self, w: Option<Wake>) {
        let t = self.rig().ui.borrow().t;
        if t / 1000 != self.fixed_at {
            self.fixed_at = t / 1000;
            self.unix += 1;
            let f = match &mut self.gps {
                Some((p, a, b)) => {
                    (p.lat, p.lon) = ((p.lat + *a).clamp(-900_000_000, 900_000_000), p.lon.wrapping_add(*b).clamp(-1_800_000_000, 1_800_000_000));
                    GpsFix { on: true, fix: 3, used: 9, view: 14, lat: p.lat, lon: p.lon, alt_dm: 700, speed_kn10: 300, course10: (self.unix % 3600) as u16, hdop10: 9, unix: self.unix as u32, at_ms: t as u32 }
                }
                None => GpsFix { on: true, at_ms: t as u32, ..GpsFix::default() },
            };
            let mut u = self.rig().ui.borrow_mut();
            u.fix = Some(f);
            u.sky = Some(GpsSky { n: 16, sat: std::array::from_fn(|i| SkySat { prn: i as u8 + 1, snr: 30, elev: (i * 5) as u8, azim_2: (i * 11) as u8, flags: 1 }) });
        }
        self.rig().turn(w);
        let (dead, off) = (self.rig().dead(), self.rig().ui.borrow().off);
        if dead || off {
            let t0 = self.rig().ui.borrow().t;
            self.rig = Some(self.rig.take().unwrap().power_cycle(t0));
        }
        let mut u = self.rig().ui.borrow_mut();
        if !u.deaf {
            u.cable_out.clear();
        }
        u.bt_out.clear();
    }

    fn wait(&mut self, ms: u32) {
        let end = self.rig().ui.borrow().t + ms as u64;
        while self.rig().ui.borrow().t < end {
            self.turn(None);
        }
    }

    fn run(&mut self, s: &Step) {
        let ptt = |b: &bool| Key::Ptt(if *b { PTT_B } else { PTT_A });
        match s {
            Step::Key(k, ms) => {
                self.turn(Some(Wake::Down(*k)));
                self.wait(*ms);
                self.turn(Some(Wake::Up(*k)));
                self.wait(40);
            }
            Step::Two(a, b, ms) => {
                self.turn(Some(Wake::Down(*a)));
                self.turn(Some(Wake::Down(*b)));
                self.wait(*ms);
                self.turn(Some(Wake::Up(*b)));
                self.turn(Some(Wake::Up(*a)));
            }
            Step::Fast(ks) => {
                for k in ks {
                    self.turn(Some(Wake::Down(*k)));
                    self.turn(Some(Wake::Up(*k)));
                }
            }
            Step::Knob(d, n) => {
                for _ in 0..*n {
                    self.turn(Some(Wake::Knob(*d)));
                }
            }
            Step::PttDown(b) => {
                self.turn(Some(Wake::Down(ptt(b))));
                self.wait(100);
            }
            Step::PttUp(b) => self.turn(Some(Wake::Up(ptt(b)))),
            Step::Open(i) => {
                self.rig().ui.borrow_mut().app.open(nav::ALL[*i]);
                self.wait(100);
            }
            Step::Home => {
                self.rig().ui.borrow_mut().app.go_home();
                self.wait(100);
            }
            Step::Wait(ms) => self.wait(*ms),
            Step::Frames(f) => {
                self.rig().ui.borrow_mut().frames.extend(f.iter().cloned());
                self.turn(None);
            }
            Step::Page(p) => {
                self.rig().ui.borrow_mut().pages.push_back(**p);
                self.turn(None);
            }
            Step::Acars(a) => {
                self.rig().ui.borrow_mut().acars.push_back(a.clone());
                self.turn(None);
            }
            Step::Alert => {
                if let Some(header) = ferrite_core::same::parse(ferrite_sim::fake::SAME_HEADER) {
                    self.turn(Some(Wake::Alert(ferrite_core::msg::SameDecoded { header, slot: 2, freq: 16_255_000 })));
                }
            }
            Step::Gps { fix, dlat, dlon } => {
                let p = self.gps.map_or(HERE, |g| g.0);
                self.gps = fix.then_some((p, *dlat, *dlon));
            }
            Step::Clock(d) => self.unix += d,
            Step::Link { bt, bytes } => {
                let mut u = self.rig().ui.borrow_mut();
                if *bt { u.bt.extend(bytes) } else { u.cable.extend(bytes) }
                drop(u);
                self.wait(60);
            }
            Step::Deaf(on) => self.rig().ui.borrow_mut().deaf = *on,
            Step::Carriers(m) => self.rig().ui.borrow_mut().radio.carrier_on = *m,
            Step::Battery(pct, mv) => {
                let mut u = self.rig().ui.borrow_mut();
                (u.dev.battery_pct, u.dev.battery_mv, u.dev.battery_settling) = (*pct, *mv, false);
                (u.dev.battery_low, u.dev.battery_cutoff) = (*pct < 15, *pct < 4);
            }
            Step::Refuse(i) => {
                let mut u = self.rig().ui.borrow_mut();
                let tx = &mut u.radio.live.tx;
                (tx.keyed, tx.refused, tx.refusals) = (false, Some(refusal(*i)), tx.refusals.wrapping_add(1));
            }
            Step::Off => {
                self.rig().ui.borrow_mut().app.power_off();
                let u = self.rig().ui.borrow();
                self.rig().store.flush(&u.app);
                drop(u);
                self.wait(100);
                self.rig().ui.borrow_mut().off = true;
                self.turn(None);
            }
            Step::Cut(k) => self.rig().cut_in.set(Some(*k)),
            Step::Erase(ms) => self.rig().erase_ms.set(*ms),
        }
    }
}

thread_local! {
    static WHERE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

struct Found {
    at: usize,
    why: String,
}

/// A session's failure, and its slow passes.
fn session(seed: u64, steps: &[Step], show: bool) -> (Option<Found>, Vec<Slowp>, (f64, String)) {
    let mut w = World::new(seed);
    for (i, s) in steps.iter().enumerate() {
        let name: String = format!("{s:?}").chars().take(70).collect();
        if show {
            eprintln!("{i:5} {:<18} {name}", w.rig().ui.borrow().app.screen().name());
        }
        w.rig().name_step(name);
        if let Err(e) = catch_unwind(AssertUnwindSafe(|| w.run(s))) {
            let m = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            let why = if m.starts_with("a pass of") { m } else { format!("{m} at {}", WHERE.with(|w| w.borrow().clone())) };
            std::mem::forget(w); // half a pass: nothing of it is used again
            return (Some(Found { at: i, why }), Vec::new(), (0.0, String::new()));
        }
    }
    let slow = std::mem::take(&mut w.rig().ui.borrow_mut().slow);
    let job = w.rig().job_worst.borrow().clone();
    (None, slow, job)
}

/// The panic's place kept for the report, the message not printed while shrinking.
fn hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let old = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |i| {
            WHERE.with(|w| *w.borrow_mut() = i.location().map_or(String::new(), |l| l.to_string()));
            if std::env::var("FERRITE_SOAK_TRACE").is_ok() || i.location().is_some_and(|l| l.file().ends_with("tests/soak.rs")) {
                old(i);
            }
        }));
    });
}

fn shrink(seed: u64, mut steps: Vec<Step>, why: &str) -> Vec<Step> {
    let place = |s: &str| s.rsplit(" at ").next().unwrap_or("").to_string();
    let want = place(why);
    let (mut chunk, mut budget) = (steps.len() / 2, 250);
    while chunk >= 1 && budget > 0 {
        let mut at = 0;
        while at < steps.len() && budget > 0 {
            let mut t = steps.clone();
            t.drain(at..(at + chunk).min(t.len()));
            budget -= 1;
            match session(seed, &t, false).0 {
                Some(f) if place(&f.why) == want => {
                    t.truncate(f.at + 1);
                    steps = t;
                }
                _ => at += chunk,
            }
        }
        chunk /= 2;
    }
    steps
}

fn soak(first: u64) {
    hook();
    let len = env("FERRITE_SOAK_STEPS", 250) as usize;
    let only = std::env::var("FERRITE_SOAK_SEED").ok().map(|s| s.parse::<u64>().expect("a seed"));
    let seeds: Vec<u64> = match only {
        Some(s) if s % 8 == first => vec![s],
        Some(_) => vec![],
        None => (0..env("FERRITE_SOAK", 1)).map(|k| first + k * 8).collect(),
    };
    let (mut bad, mut slow, mut job) = (Vec::new(), Vec::new(), (0.0, String::new()));
    let mut places: Vec<String> = Vec::new();
    let (began, secs) = (std::time::Instant::now(), env("FERRITE_SOAK_SECS", 3600));
    let mut ran = 0;
    for seed in seeds {
        if began.elapsed().as_secs() > secs {
            break;
        }
        ran += 1;
        let all = steps(seed, len);
        let (f, s, j) = session(seed, &all, only.is_some());
        slow.extend(s);
        if j.0 > job.0 {
            job = j;
        }
        if let Some(f) = f {
            let place = f.why.rsplit(" at ").next().unwrap_or("").to_string();
            if places.contains(&place) {
                bad.push(format!("seed {seed}, step {}: {} (as above)", f.at, f.why));
                continue;
            }
            places.push(place);
            let short = shrink(seed, all[..=f.at].to_vec(), &f.why);
            println!("FOUND seed {seed} step {}: {}", f.at, f.why);
            let lines: Vec<String> = short.iter().map(|s| format!("{s:?}").chars().take(300).collect()).collect();
            bad.push(format!("seed {seed}, step {}: {}\n  {} steps:\n    {}", f.at, f.why, short.len(), lines.join("\n    ")));
        }
    }
    if env("FERRITE_SOAK_COST", 0) != 0 {
        println!("RAN {ran} sessions of {len} steps from seed {first}");
        costs(slow, &job);
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

/// The slow passes, the worst of each screen and part first; the store's longest stretch in a job.
fn costs(mut slow: Vec<Slowp>, job: &(f64, String)) {
    slow.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for s in &slow {
        let part = (0..8).max_by(|&a, &b| s.parts[a].total_cmp(&s.parts[b])).unwrap();
        if s.cpu_us < 20_000 && seen.contains(&(s.screen, part)) {
            continue;
        }
        seen.push((s.screen, part));
        let n = slow.iter().filter(|o| o.screen == s.screen).count();
        println!("SLOW {:6.0} ms {:<18} {:<6} {:6} reads, host {:6} us, {n} passes: {}", s.ms, s.screen, soak_rig::PARTS[part], s.reads, s.cpu_us, s.step);
    }
    println!("JOB {:6.0} ms without a turn for the UI: {}", job.0, job.1);
}

/// A named session on the full radio, no pass over `max_ms` on the radio.
fn replay(steps: &[Step], max_ms: f64) {
    hook();
    let (f, slow, _) = session(1, steps, false);
    assert!(f.is_none(), "step {}: {}", f.as_ref().unwrap().at, f.as_ref().unwrap().why);
    let worst = slow.iter().max_by(|a, b| a.ms.total_cmp(&b.ms));
    assert!(worst.is_none_or(|w| w.ms <= max_ms), "{:?}", worst.unwrap());
}

/// Live View on over the cable, as Console asks for it (LINK-48).
fn live_view(flags: u8) -> Step {
    let mut bytes = vec![0]; // the cable from the terminal to the link
    for (i, (ty, p)) in [(msg::HELLO, &[1u8][..]), (msg::SUBSCRIBE, &[wire::event::SUB_UI, 2, flags])].into_iter().enumerate() {
        let mut b = [0u8; wire::MAX_WIRE];
        let n = wire::build(ty, i as u8, p, &mut b).unwrap();
        bytes.extend(&b[..n]);
    }
    Step::Link { bt: false, bytes }
}

fn dest(d: nav::Dest) -> Step {
    Step::Open(nav::ALL.iter().position(|&x| x == d).unwrap())
}

/// CHAN-29.2: Live View on the Zones page while driving: the search for the nearest channel once per 100 m, not once
/// per line of the readback (4 to 13 s a pass, a watchdog restart).
#[test]
fn live_view_on_zones_while_moving() {
    replay(&[Step::Gps { fix: true, dlat: 9000, dlon: 9000 }, live_view(0), Step::Wait(1000), Step::Key(Key::Digit(7), 60), Step::Key(Key::VfoMem, 1910), Step::Wait(3000)], 1000.0);
}

/// GPS-15.4: Live View on the position page with 2,000 waypoints: one search per fix.
#[test]
fn live_view_on_position_while_moving() {
    replay(&[Step::Gps { fix: true, dlat: 9000, dlon: 9000 }, live_view(0), Step::Wait(1000), dest(nav::Dest::GpsPosition), Step::Wait(10_000)], 1000.0);
}

/// LINK-47: Live View of every screen on a full radio, as lines and as the screen's texts (LINK-19.5), while moving.
#[test]
fn live_view_on_every_screen() {
    hook();
    let mut bad = Vec::new();
    for flags in [0, wire::event::TEXTS] {
        for i in 0..nav::ALL.len() {
            let v = [Step::Gps { fix: true, dlat: 9000, dlon: 9000 }, live_view(flags), Step::Wait(1000), Step::Open(i), Step::Wait(1500), Step::Key(Key::Down, 60), Step::Wait(1500)];
            let (f, slow, _) = session(1, &v, false);
            let w = slow.iter().map(|s| (s.ms, s.screen, s.parts[1])).fold((0.0, "", 0.0), |a, b| if b.0 > a.0 { b } else { a });
            if f.is_some() || w.0 > 1500.0 {
                bad.push(format!("texts={flags} {:?}: {:?} {}", nav::ALL[i], w, f.map_or(String::new(), |f| f.why)));
            }
        }
    }
    assert!(bad.is_empty(), "{} screens:\n{}", bad.len(), bad.join("\n"));
}

/// KEY-4: an arrow held where a step is slow never makes the next pass slower still.
#[test]
fn a_held_arrow_on_slow_lists() {
    for k in [Key::Up, Key::Down, Key::Right] {
        replay(&[Step::Wait(3000), dest(nav::Dest::AprsMessages), Step::Key(k, 6000), dest(nav::Dest::SaveChannel), Step::Key(k, 6000)], 2500.0);
    }
}

/// CHAN-36: hundreds of zones waiting for a count that comes out as it was (channels moved out and back, a codeplug
/// written over itself): the counting lets the UI run between its passes over the channels. With nothing to write it
/// never waited for the chip, and a full radio restarted.
#[test]
fn zone_counts_let_the_ui_run() {
    hook();
    let r = Rig::new(full_flash(), 1000);
    r.wait(3000);
    let put = |ch| r.store.apply(ferrite_app::chan::ChanWrite::Put { ch, from: None });
    for z in 21..MAX_ZONES {
        let c = r.store.zone_at(z, 0).unwrap();
        while !put(Channel { zone: 0, ..c }) {
            r.turn(None);
        }
        r.storage(100);
        while !put(c) {
            r.turn(None);
        }
        r.storage(100);
    }
    *r.job_worst.borrow_mut() = (0.0, String::new());
    let passes = r.ui.borrow().passes;
    r.wait(30_000);
    let worst = r.job_worst.borrow().clone();
    assert!(worst.0 < 2000.0, "{:.0} ms without a turn for the UI: {}, {} passes", worst.0, worst.1, r.ui.borrow().passes - passes);
    assert_eq!(worst.1, "zone counts", "the counts were written in this time");
}

/// APRS-46: every message read at once, the logs full: the search of the event log for each one's entry lets the UI
/// run between messages (a one-byte write is over before the chip is asked, so it waits for nothing).
#[test]
fn reading_every_message_lets_the_ui_run() {
    hook();
    let r = Rig::new(full_flash(), 1000);
    r.wait(3000);
    *r.job_worst.borrow_mut() = (0.0, String::new());
    assert!(r.store.data().request(Op::MessagesReadAll));
    r.wait(5000);
    let worst = r.job_worst.borrow().clone();
    assert!(worst.0 < 500.0, "{:.0} ms without a turn for the UI: {}", worst.0, worst.1);
    let d = r.store.data();
    assert!((0..d.messages()).all(|i| d.message(i).is_none_or(|m| m.state != ferrite_app::data::MsgState::Unread)));
}

#[test]
fn soak_0() {
    soak(0);
}
#[test]
fn soak_1() {
    soak(1);
}
#[test]
fn soak_2() {
    soak(2);
}
#[test]
fn soak_3() {
    soak(3);
}
#[test]
fn soak_4() {
    soak(4);
}
#[test]
fn soak_5() {
    soak(5);
}
#[test]
fn soak_6() {
    soak(6);
}
#[test]
fn soak_7() {
    soak(7);
}
