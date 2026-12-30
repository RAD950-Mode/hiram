//! WATCH-2.2 (ferrite#600): both receive paths on beside a kept slot, as the Radio task's receive tick runs it: what
//! the chips heard since the last tick (each only through its own receive select), the scan's step, the watch turn, the
//! hold on both selects, the hop, the tuning, the path. The select pins follow the path machine's steps.

extern crate std;
use super::*;
use crate::freq::mhz;
use crate::path::{Act, Cause, Hold, Path, Rx, Steps};
use crate::scan::{self, List, Resume, Scan};
use std::vec::Vec;

const APRS: Freq10 = mhz(144) + 39_000;
const V1: Freq10 = mhz(146) + 52_000;
const V2: Freq10 = mhz(147);
const U1: Freq10 = mhz(446) + 47_500;
const U2: Freq10 = mhz(446) + 90_000;
/// The watch's tick.
const TICK: u32 = 10;
const C: u8 = 2;

struct Stops([Freq10; 8]);

impl List for Stops {
    fn len(&self) -> u16 {
        8
    }
    fn at(&self, i: u16) -> Option<Freq10> {
        self.0.get(i as usize).copied()
    }
    /// The first stop is the priority channel (looked at with `Scan::prio_ms` on).
    fn priority(&self, k: u8) -> Option<u16> {
        (k == 0).then_some(0)
    }
}

/// One tick, as it left the radio.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    t: u32,
    /// The slot listened to on each chip: tuned, its receive select on.
    on: [Option<u8>; 2],
    /// And for long enough to hear a carrier ([`OPEN_MS`]).
    live: [bool; 2],
    open: u8,
    audio: Option<u8>,
    path: Option<u8>,
    sel: [bool; 2],
    tuned: [Option<(u8, Freq10)>; 2],
    /// Receive selects moved this tick.
    moves: usize,
}

struct Radio {
    c: Cfg,
    /// Both paths may be held (off: refused, or the radio of before).
    allow: bool,
    asleep: bool,
    air: Vec<(Freq10, u32, u32)>,
    w: Watch,
    hop: Hop,
    path: Path,
    /// The two receive selects, VHF and UHF.
    sel: [bool; 2],
    tuned: [Option<(u8, Freq10)>; 2],
    at: [u32; 2],
    t: u32,
    scan: Option<(Scan, Stops)>,
    /// The ms each of the scan's stops was listened to, and its steps.
    heard: [u32; 8],
    steps: u32,
    log: Vec<Step>,
}

/// A chip reads a carrier open this long after it has the slot and the path (decision 166), empty after `QUIET_MS`.
const OPEN_MS: u32 = 40;

fn cfg(freq: [Freq10; 3]) -> Cfg {
    Cfg { set: 0b111, freq, prio: 1 << C, aprs: 1 << C, first: true, ..Cfg::default() }
}

impl Radio {
    fn new(c: Cfg, allow: bool) -> Radio {
        Radio { c, allow, asleep: false, air: Vec::new(), w: Watch::new(), hop: Hop::new(), path: Path::new(), sel: [false; 2], tuned: [None; 2], at: [0; 2], t: 0, scan: None, heard: [0; 8], steps: 0, log: Vec::new() }
    }

    fn both(&self) -> bool {
        self.path.holds(Hold::Kept) && self.path.both_live()
    }

    /// The pins as a plan leaves them, checked at each step; how many receive selects moved.
    fn pins(&mut self, s: &Steps) -> usize {
        let mut n = 0;
        for a in s.as_slice() {
            if let Act::Sel(x, on) = a {
                match x {
                    Sel::VhfRx => self.sel[0] = *on,
                    Sel::UhfRx => self.sel[1] = *on,
                    x if *on => assert!(x.is_tx() && self.sel == [false; 2], "{x:?} with a receive select on: {:?}", s.as_slice()),
                    _ => {}
                }
                n += !x.is_tx() as usize;
            }
        }
        n
    }

    fn scan(mut self, bands: &str) -> Radio {
        let stops: [Freq10; 8] = core::array::from_fn(|i| if bands.as_bytes()[i] == b'V' { V1 } else { U1 } + i as Freq10 * 2_500);
        let mut s = Scan::new();
        s.resume = Resume::Time(5);
        s.start(0, 0);
        self.c.freq[0] = stops[0];
        self.c.steps = 1;
        self.scan = Some((s, Stops(stops)));
        self
    }

    fn tick(&mut self) {
        let now = self.t;
        let (listening, both) = (self.hop.chip(), self.both());
        let (mut sq, mut heard, mut empty) = ([false; 2], [false; 2], 0u8);
        let mut step = None;
        for n in 0..2usize {
            let Some((s, f)) = self.tuned[n] else { continue };
            if !both && listening != Some(n as u8) {
                continue;
            }
            assert!(self.sel[n], "chip {n} read without its receive path at {now}");
            let carrier = self.air.iter().any(|&(g, from, to)| g == f && (from..to).contains(&now));
            (heard[n], sq[n]) = (true, carrier && now - self.at[n] >= OPEN_MS);
            let quiet = !carrier && now - self.at[n] >= scan::QUIET_MS;
            if let (0, Some((sc, stops))) = (s, &mut self.scan) {
                if let Some(i) = stops.0.iter().position(|&x| x == f) {
                    self.heard[i] += TICK;
                }
                sc.quiet = quiet;
                sc.heard_from(self.at[n]);
                step = sc.tick(stops, now, sq[n]).tune;
            } else if quiet && self.c.aprs & 1 << s == 0 {
                empty |= 1 << n;
            }
        }
        if let Some(f) = step {
            self.steps += 1;
            self.c.freq[0] = f;
        }
        let c = Cfg { both, off: if self.asleep { !self.c.prio } else { self.c.off }, ..self.c };
        self.w.quiet(empty);
        let out = self.w.turn(now, &c, sq, heard, false);
        let mut st = Steps::default();
        let was = self.path.holds(Hold::Kept);
        let want = self.allow && both_wanted(&out, was, self.scan.is_some() && !self.asleep);
        let _ = self.path.hold_both(Hold::Kept, want, &mut st);
        if !was && want {
            self.at = [now; 2];
        }
        let mut moves = self.pins(&st);
        let path = self.hop.next(now, &out, c.active);
        let awake = awake(&out, path, c.prio);
        for n in 0..2 {
            let to = out.chip[n].filter(|_| awake[n]).map(|s| (s, c.freq[s as usize]));
            if self.tuned[n] != to {
                (self.tuned[n], self.at[n]) = (to, now);
            }
        }
        if let Some((_, f)) = path.and_then(|n| self.tuned[n as usize]) {
            let mut st = Steps::default();
            if self.path.rx_now() != Rx::Bk(Sel::rx(f)) {
                self.path.rx(Rx::Bk(Sel::rx(f)), Cause::Auto, now, &mut st).unwrap();
                if !self.path.holds(Hold::Kept) {
                    self.at = [now; 2];
                }
            }
            moves += self.pins(&st);
        }
        let open = (0..3).fold(0, |m, s| m | (self.w.open(s) as u8) << s);
        let on = core::array::from_fn(|n| self.tuned[n].filter(|_| self.sel[n]).map(|x| x.0));
        let live = core::array::from_fn(|n| self.sel[n] && self.tuned[n].is_some() && now - self.at[n] >= OPEN_MS);
        self.log.push(Step { t: now, on, live, open, audio: out.audio, path, sel: self.sel, tuned: self.tuned, moves });
        self.t += TICK;
    }

    fn run(&mut self, ms: u32) -> &mut Radio {
        let to = self.t + ms;
        while self.t < to {
            self.tick();
        }
        self
    }

    /// How much of the run past its first half second slot `s` was listened to, in percent, and its longest gap (ms).
    fn share(&self, s: u8) -> (usize, u32) {
        let l: Vec<bool> = self.log[50..].iter().map(|x| x.on.contains(&Some(s))).collect();
        let gap = l.split(|&x| x).map(|g| g.len() as u32 * TICK).max().unwrap_or(0);
        (l.iter().filter(|&&x| x).count() * 100 / l.len(), gap)
    }

    /// When `s` first read open at or after `from`, after that long.
    fn caught(&self, s: u8, from: u32) -> Option<u32> {
        self.log.iter().find(|x| x.t >= from && x.open & 1 << s != 0).map(|x| x.t - from)
    }
}

/// WATCH-2.2: C alone on its chip listens all the time, whatever A and B are on; A and B sharing the other chip take the
/// turns they would without C, with nothing lost to it. Taking turns (the hold refused), as before.
#[test]
fn each_chip_listens_all_the_time() {
    for (name, freq, set) in [("A, B 70 cm", [U1, U2, APRS], 0b111), ("A 70 cm", [U1, U2, APRS], 0b101), ("A 2 m, B 70 cm", [V1, U1, APRS], 0b111), ("A 70 cm, B 2 m", [U1, V1, APRS], 0b111)] {
        for first in [true, false] {
            let go = |allow| {
                let mut r = Radio::new(Cfg { set, first, ..cfg(freq) }, allow);
                r.run(20_000);
                [0, 1, C].map(|s| r.share(s))
            };
            let (turns, both) = (go(false), go(true));
            std::println!("{name}, APRS first {first}: (% listened, longest gap ms) A, B, C: turns {turns:?}, both {both:?}");
            let shared = [0, 1].iter().any(|&s| set & 1 << s != 0 && band(freq[s]).1 == 0);
            if !shared {
                assert_eq!(both[2], (100, 0), "{name}: C alone on its chip");
                assert!(turns[2].0 < 95, "{name}: it waited for the path");
            }
            for s in [0, 1, 2].into_iter().filter(|&s| set & 1 << s != 0) {
                assert!(both[s].0 >= turns[s].0, "{name}: slot {s} listened less: {turns:?} {both:?}");
                assert!(both[s].1 <= turns[s].1.max(ACTIVE_DWELL_MS), "{name}: slot {s} deaf longer: {turns:?} {both:?}");
            }
        }
    }
    // A and B on 70 cm: their own chip's turns are exactly the ordinary watch's
    let mut r = Radio::new(cfg([U1, U2, APRS]), true);
    let mut alone = Radio::new(Cfg { set: 0b011, prio: 0, aprs: 0, ..cfg([U1, U2, APRS]) }, true);
    r.run(6_000);
    alone.run(6_000);
    let turn = |r: &Radio, s: u8| r.log[60..].split(|x| x.on[1] != Some(s)).map(|g| g.len()).max().unwrap();
    assert_eq!([turn(&r, 0), turn(&r, 1)], [turn(&alone, 0), turn(&alone, 1)]);
}

/// WATCH-17.3: C sharing its chip with A and B (all on 2 m) is as it was, tick for tick: no second path, no change.
#[test]
fn a_shared_chip_is_as_before() {
    for first in [true, false] {
        let (mut a, mut b) = (Radio::new(Cfg { first, ..cfg([V1, V2, APRS]) }, false), Radio::new(Cfg { first, ..cfg([V1, V2, APRS]) }, true));
        for r in [&mut a, &mut b] {
            r.air = std::vec![(APRS, 2_000, 2_900), (V2, 4_000, 6_000), (APRS, 8_000, 8_700)];
            r.run(10_000);
        }
        assert_eq!(a.log, b.log);
        assert!(b.log.iter().all(|x| x.sel != [true; 2]));
    }
}

/// Decision 111: without a kept slot the watch keeps one chip awake and one path on, whatever the slots are on.
#[test]
fn an_ordinary_watch_keeps_one_path() {
    for set in [0b011, 0b101, 0b111] {
        let mut r = Radio::new(Cfg { set, prio: 0, aprs: 0, ..cfg([V1, U1, U2]) }, true);
        r.air = std::vec![(U1, 3_000, 4_000)];
        r.run(8_000);
        assert!(r.log.iter().all(|x| x.sel != [true; 2] && x.tuned.iter().flatten().count() == 1), "set {set:03b}");
    }
}

/// A packet on C is caught at once wherever it starts in A's and B's turns, and a call on A or B no later than without
/// C at all.
#[test]
fn calls_are_caught_wherever_they_start() {
    let worst = |f: Freq10, s: u8, c: Cfg, allow| {
        (0..40).map(|k| {
            let mut r = Radio::new(c, allow);
            let from = 2_000 + k * 10;
            r.air = std::vec![(f, from, from + 1_500)];
            r.run(5_000);
            r.caught(s, from).unwrap_or(9_999)
        }).max().unwrap()
    };
    let c = cfg([U1, U2, APRS]);
    let alone = Cfg { set: 0b011, prio: 0, aprs: 0, ..c };
    let (a, b, p) = (worst(U1, 0, c, true), worst(U2, 1, c, true), worst(APRS, C, c, true));
    let old = (worst(U1, 0, c, false), worst(U2, 1, c, false), worst(APRS, C, c, false));
    std::println!("caught at worst (A, B, C) ms: turns {old:?}, both {:?}", (a, b, p));
    assert_eq!(p, 0, "C is on the air already");
    assert!(a <= old.0 && b <= old.1 && old.2 > 0, "{old:?}");
    assert!(a <= worst(U1, 0, alone, false) && b <= worst(U2, 1, alone, false));
}

/// APRS-21.1, WATCH-3 with both chips open: the one that opened first is heard until it closes, as it kept the path; so a
/// packet isn't cut by a call, nor a call by a packet. The path (and so the unmuted chip, `audioout`) goes with it.
#[test]
fn who_opened_first_keeps_the_audio() {
    use crate::audioout::{home, Home};
    let out = |x: &Step| {
        let on = |n: usize| x.tuned[n].map(|t| t.0);
        let hold = (x.open & 1 << C != 0).then_some(0);
        home(&Home { tuned: [on(0), on(1)], toned: [true; 2], watch_audio: x.audio, hold, ..Home::default() })
    };
    for muted in [0, 1 << C] {
        // the packet first
        let mut r = Radio::new(Cfg { muted, ..cfg([U1, U2, APRS]) }, true);
        r.air = std::vec![(APRS, 2_000, 3_000), (U1, 2_400, 5_000)];
        r.run(6_000);
        for x in r.log.iter().filter(|x| (2_000..3_000).contains(&x.t)) {
            assert_eq!((x.audio, x.path, out(x).decode_chip), ((muted == 0).then_some(C), Some(0), Some(0)), "{x:?}");
        }
        assert!(r.log.iter().any(|x| x.t < 3_000 && x.open == 0b101), "A open meanwhile");
        let a = r.log.iter().find(|x| x.audio == Some(0)).unwrap().t;
        assert!((3_000..=3_000 + PRIO_TAIL_MS + 2 * TICK).contains(&a), "A heard at {a}, the packet and its tail over");
        assert_eq!(r.log.iter().find(|x| x.t == 4_000).map(|x| (x.path, out(x).decode_chip)), Some((Some(1), Some(1))));
        // the call first: C muted (its route shut) to the end, then C heard
        let mut r = Radio::new(Cfg { muted, ..cfg([U1, U2, APRS]) }, true);
        r.air = std::vec![(U1, 2_000, 4_000), (APRS, 2_500, 5_000)];
        r.run(6_000);
        for x in r.log.iter().filter(|x| (2_500..4_000).contains(&x.t)) {
            assert_eq!((x.audio, x.path, out(x).decode_chip), (Some(0), Some(1), Some(1)), "{x:?}");
        }
        assert_eq!(r.log.iter().find(|x| x.t == 4_500).map(|x| out(x).decode_chip), Some(Some(0)));
    }
    // C the active slot, the call on A first: A still keeps it
    let mut r = Radio::new(Cfg { active: C, ..cfg([U1, U2, APRS]) }, true);
    r.air = std::vec![(U1, 2_000, 4_000), (APRS, 2_500, 3_500)];
    r.run(5_000);
    assert!(r.log.iter().filter(|x| (2_600..4_000).contains(&x.t)).all(|x| x.audio == Some(0)));
    // A muted: it takes nothing from C
    let mut r = Radio::new(Cfg { muted: 1, ..cfg([U1, U2, APRS]) }, true);
    r.air = std::vec![(U1, 2_000, 5_000), (APRS, 2_500, 3_500)];
    r.run(5_000);
    assert!(r.log.iter().filter(|x| (2_500..3_500).contains(&x.t)).all(|x| x.audio == Some(C)));
}

/// APRS-21.2 with both paths on: A deferring to C on its frequency is heard through C's chip, and a call on B meanwhile
/// waits for the packet's end.
#[test]
fn a_deferring_slot_is_heard_through_c() {
    let mut r = Radio::new(cfg([APRS, U1, APRS]), true);
    r.air = std::vec![(APRS, 2_000, 3_000), (U1, 2_300, 5_000)];
    r.run(5_000);
    assert!(r.log.iter().filter(|x| (2_000..3_000).contains(&x.t)).all(|x| x.audio == Some(C) && x.open & 0b101 == 0b101));
    assert!(r.log.iter().any(|x| x.audio == Some(1)));
}

/// PWR-4, PWR-19: Battery Save's sleep leaves C's chip alone: the other chip asleep, its receive select off, C's never;
/// awake, both again.
#[test]
fn battery_save_drops_the_second_path() {
    let mut r = Radio::new(cfg([U1, U2, APRS]), true);
    r.run(3_000);
    assert_eq!(r.log.last().unwrap().sel, [true; 2]);
    for _ in 0..5 {
        r.asleep = true;
        r.run(300);
        let l = &r.log[r.log.len() - 30..];
        assert!(l.iter().all(|x| x.sel == [true, false] && x.tuned[1].is_none() && x.on[0] == Some(C)), "{:?}", l[0]);
        assert!(l.iter().map(|x| x.moves).sum::<usize>() == 1);
        r.asleep = false;
        r.run(300);
        let l = &r.log[r.log.len() - 30..];
        assert!(l.iter().all(|x| x.sel == [true; 2] && x.on[0] == Some(C)), "{:?}", l[0]);
    }
}

/// While it holds, no receive select moves, through turns, a packet and a call: nothing to click.
#[test]
fn no_select_moves_while_held() {
    let mut r = Radio::new(cfg([U1, U2, APRS]), true);
    r.air = std::vec![(APRS, 2_000, 3_000), (U2, 2_500, 5_000), (APRS, 4_000, 4_500)];
    r.run(8_000);
    assert_eq!(r.log[5..].iter().map(|x| x.moves).sum::<usize>(), 0);
}

/// SAFE-24, TX-23: a key-up while C's hold is on clears both receive selects before any transmit select; nothing changes
/// the hold while keyed; the unkey has both back. Let go first (as the Radio task does), one comes back, and the next
/// tick has both.
#[test]
fn a_key_up_clears_both_and_the_unkey_restores() {
    for tx in [Sel::VhfTx, Sel::UhfTx] {
        let mut r = Radio::new(cfg([U1, U2, APRS]), true);
        r.run(1_000);
        assert_eq!(r.sel, [true; 2], "held");
        let mut s = Steps::default();
        r.path.key_up(tx, r.t, &mut s).unwrap();
        r.pins(&s); // no transmit select beside a receive one, checked at each step
        assert!(s.as_slice().contains(&Act::Sel(tx, true)) && r.sel == [false; 2] && !r.both());
        let mut s = Steps::default();
        for on in [false, true] {
            let _ = r.path.hold_both(Hold::Kept, on, &mut s);
        }
        assert!(s.is_empty() && r.path.holds(Hold::Kept));
        let mut s = Steps::default();
        r.path.unkey(r.t, &mut s);
        r.pins(&s);
        assert!(r.sel == [true; 2] && r.both(), "back");
        let mut s = Steps::default();
        r.path.hold_both(Hold::Kept, false, &mut s).unwrap();
        r.path.key_up(tx, r.t, &mut s).unwrap();
        r.pins(&s);
        assert!(r.sel == [false; 2] && !r.path.both());
        let mut s = Steps::default();
        r.path.unkey(r.t, &mut s);
        r.pins(&s);
        assert!(r.sel == [true, false], "C's path alone");
        r.tuned[tx.chip() as usize] = None; // as the Radio task leaves it
        r.run(1_000);
        assert!(r.log[r.log.len() - 100..].iter().all(|x| x.sel == [true; 2]));
        assert_eq!(r.log.last().unwrap().on[0], Some(C));
    }
}

/// SAFE-24: each owner's hold is its own: the watch's leaves the bench's, the broadcast's and the dual scan's as they
/// were, and they its; the pins move with the first and the last. HF and the safe state drop them all.
#[test]
fn each_hold_is_its_own() {
    let up = || {
        let (mut p, mut s) = (Path::new(), Steps::default());
        p.rx(Rx::Bk(Sel::VhfRx), Cause::ActiveSlot, 0, &mut s).unwrap();
        p
    };
    let who = [Hold::Bench, Hold::Bcast, Hold::Dual, Hold::Kept, Hold::Counter];
    for a in who {
        for b in who.into_iter().filter(|&b| b != a) {
            let (mut p, mut s) = (up(), Steps::default());
            p.hold_both(a, true, &mut s).unwrap();
            assert_eq!(s.as_slice(), [Act::Sel(Sel::UhfRx, true)]);
            p.hold_both(b, true, &mut s).unwrap();
            p.hold_both(a, false, &mut s).unwrap();
            assert!(s.as_slice().len() == 1 && p.both_live() && p.holds(b) && !p.holds(a), "{a:?} gone, {b:?} stays");
            p.hold_both(b, false, &mut s).unwrap();
            assert_eq!(s.as_slice()[1..], [Act::Sel(Sel::UhfRx, false)]);
        }
        let (mut p, mut s) = (up(), Steps::default());
        p.hold_both(a, true, &mut s).unwrap();
        p.rx(Rx::Bk(Sel::HfRx), Cause::ActiveSlot, 0, &mut s).unwrap();
        assert!(!p.both());
        assert_eq!(p.hold_both(a, true, &mut s), Err(crate::path::Blocked::NeedsRelay));
        let mut p = up();
        p.hold_both(a, true, &mut s).unwrap();
        p.safe(0, &mut Steps::default());
        assert!(!p.both());
    }
}

/// SCAN-21.3, SCAN-21.4: a channel scan on A beside C (and B on 70 cm) steps faster with both paths on whatever the
/// order of its bands, hears every stop, catches a call on each, and leaves C and B no worse off; C is never without its
/// chip longer than a look.
#[test]
fn a_scan_beside_c_only_gets_faster() {
    for bands in ["VUVUVUVU", "VVVVUUUU", "UUUUUUUU", "VVVVVVVV"] {
        for (first, set) in [(true, 0b111), (false, 0b111), (true, 0b101)] {
            let go = |allow| {
                let mut r = Radio::new(Cfg { set, first, ..cfg([V1, U2, APRS]) }, allow).scan(bands);
                r.run(20_000);
                (r.steps / 20, r.share(1), r.share(C), *r.heard.iter().min().unwrap(), r.log[50..].iter().map(|x| x.moves).sum::<usize>())
            };
            let (old, new) = (go(false), go(true));
            std::println!("{bands} APRS first {first}, set {set:03b}: steps/s, B, C, least heard stop ms, select moves: turns {old:?}, both {new:?}");
            assert!(new.0 >= old.0 && (bands == "VVVVVVVV" || new.0 > old.0), "{bands}: {old:?} {new:?}");
            assert!(new.3 >= old.3 * 9 / 10, "{bands}: every stop still heard: {old:?} {new:?}");
            // (A·B first, a list of bands in blocks: C 60 % before, 55 now, its longest gap shorter)
            assert!(new.2 .0 + if first { 0 } else { 5 } >= old.2 .0, "{bands}: C: {old:?} {new:?}");
            assert!(new.2 .1 <= if first { LOOK_MS } else { ACTIVE_DWELL_MS } + 2 * TICK, "{bands}: C deaf {new:?}");
            assert_eq!(new.4, 0, "{bands}: no select moves at a step to the other band");
            if set & 2 != 0 {
                assert!(new.1 .0 >= old.1 .0 && new.1 .1 <= old.1 .1.max(200), "{bands}: B: {old:?} {new:?}");
            }
            for i in 0..8 {
                let mut r = Radio::new(Cfg { set, first, ..cfg([V1, U2, APRS]) }, true).scan(bands);
                let f = r.scan.as_ref().unwrap().1 .0[i];
                r.air = std::vec![(f, 1_000, 6_000)];
                r.run(6_000);
                assert!(r.caught(0, 1_000).is_some_and(|ms| ms < 2_000), "{bands}: a call on stop {i}: {:?}", r.caught(0, 1_000));
            }
        }
    }
}

/// SCAN-12: a scan stopped on a 70 cm call still looks at its priority channel on 2 m, C's chip, and takes a call there,
/// no later than when they took turns; C keeps its turns.
#[test]
fn priority_looks_go_on_beside_c() {
    let go = |allow| {
        let mut r = Radio::new(Cfg { set: 0b101, ..cfg([V1, U2, APRS]) }, allow).scan("VUUUUUUU");
        let (sc, stops) = r.scan.as_mut().unwrap();
        (sc.prio_ms, sc.resume) = (1_000, Resume::Drop);
        let (prio, call) = (stops.0[0], stops.0[3]);
        r.air = std::vec![(call, 1_000, 20_000), (prio, 9_500, 12_000)];
        r.run(9_000);
        assert_eq!(r.c.freq[0], call, "stopped on the call");
        r.run(3_000);
        let at = r.log.iter().find(|x| x.t >= 9_500 && x.open & 1 != 0 && x.tuned[0] == Some((0, prio))).map(|x| x.t - 9_500);
        (at.expect("the priority call taken"), r.log[200..900].iter().filter(|x| x.on.contains(&Some(C))).count())
    };
    let (old, new) = (go(false), go(true));
    std::println!("priority call taken after ms, C's ticks of 700: turns {old:?}, both {new:?}");
    assert!(new.0 <= old.0 + 2 * TICK && new.0 <= 1_300 && new.1 > old.1, "{old:?} {new:?}");
}

/// SCAN-21 beside C on the other band: a range scan keeps its chip to itself and C its own, all the time.
#[test]
fn a_range_scan_and_c_each_have_their_chip() {
    let mut r = Radio::new(Cfg { set: 0b101, ..cfg([U1, U2, APRS]) }, true).scan("UUUUUUUU");
    r.c.scan = 1;
    r.run(10_000);
    assert_eq!((r.share(0), r.share(C)), ((100, 0), (100, 0)));
}

/// The hold refused (the relay, a key-up): the turns of before, tick for tick, and the path on one chip.
#[test]
fn refused_it_takes_turns() {
    let mut r = Radio::new(cfg([U1, U2, APRS]), false);
    r.run(5_000);
    assert!(r.log.iter().all(|x| x.sel != [true; 2]) && r.share(C).0 >= 70 && r.share(0).0 >= 5 && r.share(1).0 >= 5);
}

/// WATCH-2.2, SAFE-24, TX-23 with an operator who does anything at any moment: slots retuned, turned off, muted and made
/// active, APRS mode on and off, Battery Save, scans, key-ups in a packet, the hold refused, calls on every frequency.
/// Always: no chip read without its receive select, no receive select beside a transmit one, who has the audio keeps it
/// until that closes (but for the active slot over a watched one, WATCH-3), and left alone the radio comes back to both paths with C heard all the time.
#[test]
fn a_random_operator_never_leaves_it_deaf() {
    let seeds = std::env::var("BOTH_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(300u64);
    let from = std::env::var("BOTH_FROM").ok().and_then(|s| s.parse().ok()).unwrap_or(1u64);
    for seed in from..from + seeds {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rnd = move |n: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 24) % n as u64) as u32
        };
        let all = [U1, U2, V1, V1 + 40_000, APRS];
        let mut r = Radio::new(cfg([U1, U2, APRS]), true);
        for _ in 0..60 {
            let now = r.t;
            let what = rnd(13);
            match what {
                0 | 1 => r.c.freq[rnd(2) as usize] = all[rnd(5) as usize],
                2 => r.c.active = rnd(2) as u8,
                3 => r.c.off = if rnd(2) == 0 { 0 } else { 1 << rnd(2) } & !(1 << r.c.active),
                4 => r.c.set = 1 << C | 1 << r.c.active | rnd(4) as u8,
                5 => (r.c.prio, r.c.aprs) = if rnd(3) == 0 { (0, 0) } else { (1 << C, 1 << C) },
                6 => r.asleep = r.scan.is_none() && r.c.aprs != 0 && rnd(2) == 0,
                7 => r.allow = rnd(4) != 0,
                8 if r.scan.is_none() => {
                    (r.asleep, r.c.active) = (false, 0);
                    r = r.scan(["VVVVUUUU", "VUVUVUVU", "UUUUUUUU", "VVVVVVVV"][rnd(4) as usize]);
                }
                8 => (r.scan, r.c.steps) = (None, 0),
                9 | 10 => {
                    // a key-up, as the Radio task does it: its hold let go, keyed, no receive tick, the unkey
                    let tx = [Sel::VhfTx, Sel::UhfTx][rnd(2) as usize];
                    let mut s = Steps::default();
                    let _ = r.path.hold_both(Hold::Kept, false, &mut s);
                    r.path.key_up(tx, now, &mut s).unwrap();
                    r.pins(&s);
                    assert!(r.sel == [false; 2], "seed {seed}: keyed at {now} with {:?}", r.sel);
                    r.t += 10 * (1 + rnd(300));
                    let mut s = Steps::default();
                    r.path.unkey(r.t, &mut s);
                    r.pins(&s);
                    r.tuned[tx.chip() as usize] = None;
                }
                _ => {
                    let (f, from) = (all[rnd(5) as usize], now + rnd(400));
                    r.air.push((f, from, from + 100 + rnd(3_000)));
                }
            }
            let k = r.log.len();
            r.run(10 * (1 + rnd(120)));
            // left alone since `what`: the audio stays with its slot while that is open
            for w in r.log[(k + 1).min(r.log.len())..].windows(2) {
                if let (Some(a), true) = (w[0].audio, r.scan.is_none() && !r.asleep) {
                    let first = a != C && w[1].audio == Some(r.c.active); // WATCH-3: the active slot's before a watched one's
                    assert!(first || w[1].open & 1 << a == 0 || w[1].audio == Some(a), "seed {seed}: slot {a} cut at {} for {:?}", w[1].t, w[1].audio);
                }
            }
        }
        // left alone, awake, A and B on 70 cm beside C: both paths, C never without its chip, a packet and a call heard
        r.air.clear();
        (r.scan, r.asleep, r.allow) = (None, false, true);
        r.c = cfg([U1, U2, APRS]);
        r.run(2_000);
        let (k, t) = (r.log.len(), r.t);
        r.air = std::vec![(APRS, t + 500, t + 1_200), (U1, t + 3_000, t + 5_000)];
        r.run(6_000);
        assert!(r.log[k..].iter().all(|s| s.sel == [true; 2] && s.on[0] == Some(C)), "seed {seed}: C lost its chip");
        assert!(r.log[k..].iter().any(|s| s.audio == Some(C)) && r.log[k..].iter().any(|s| s.audio == Some(0)), "seed {seed}: deaf");
    }
}
