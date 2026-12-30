//! The dual scan on a model of the Radio task: its tick order (`firmware/src/tasks/radio/tick.rs`), the engines
//! themselves, and chips that read as measured on black (an empty stop from 13 ms after the retune, a carrier from
//! 40 ms, a tone 120 ms). The UI answers one position each tick.

extern crate std;
mod found;
use super::*;
use crate::freq::mhz;
use crate::msg::{RadioCmd as C, SLOTS};
use crate::path::{Act, Cause, Rx as PathRx, Sel};
use crate::watch::{self, Cfg, Hop, Watch};
use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

const OPEN_MS: u32 = 40;
const TONE_MS: u32 = 120;
/// The slot number of the mate's chip.
const MATE: u8 = 4;

#[derive(Clone, Copy)]
struct Chan {
    rx: Freq10,
    tone: u16,
    tx: Freq10,
}

/// A carrier on `f` from `from` to `to`, with a tone (0: none).
#[derive(Clone, Copy)]
struct Call {
    f: Freq10,
    from: u32,
    to: u32,
    tone: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    t: u32,
    pos: u16,
    f: Freq10,
}

struct Radio {
    zone: Vec<Chan>,
    prio: Vec<u16>,
    calls: Vec<Call>,
    cs: ChanScans,
    scans: [Scan; 3],
    watcher: Watch,
    hop: Hop,
    path: Path,
    set: u8,
    prio_slots: u8,
    freq: [Freq10; SLOTS],
    /// Slot 0's stop's tone, and the mate's.
    tone: u16,
    mate_tone: u16,
    tuned: [Option<(u8, Freq10)>; 2],
    at: [u32; 2],
    air: Option<(u8, Freq10)>,
    now: u32,
    /// Each chip's ends of steps: when it was given a stop of the scan's, and which.
    tunes: Vec<(u32, u8, Freq10)>,
    hits: Vec<Hit>,
    /// The time each slot has been listened to, its turns' starts, and the ms both paths were on.
    heard: [u32; SLOTS],
    turns: [Vec<u32>; SLOTS],
    both_ms: u32,
    /// the UI looks this often (ms; 0: at once each tick), answering each new ask once.
    ui_ms: u32,
    ui_at: u32,
    ui_seen: [Option<(u8, u16)>; 2],
}

fn zone(v: u16, u: u16) -> Vec<Chan> {
    let v = (0..v).map(|i| mhz(144) + 10_000 + i as u32 * 1_250);
    let u = (0..u).map(|i| mhz(446) + i as u32 * 1_250);
    v.chain(u).map(|rx| Chan { rx, tone: 0, tx: rx }).collect()
}

impl Radio {
    fn new(zone: Vec<Chan>, dual: bool, prio: &[u16]) -> Radio {
        let mut r = Radio {
            zone, prio: prio.to_vec(), calls: Vec::new(), cs: ChanScans::new(), scans: [Scan::new(); 3], watcher: Watch::new(), hop: Hop::new(), path: Path::new(),
            set: 1, prio_slots: 0, freq: [mhz(144) + 10_000, mhz(145), mhz(144) + 39_000], tone: 0, mate_tone: 0, tuned: [None; 2], at: [0; 2], air: None,
            now: 1_000, tunes: Vec::new(), hits: Vec::new(), heard: [0; SLOTS], turns: Default::default(), both_ms: 0, ui_ms: 0, ui_at: 0, ui_seen: [None; 2],
        };
        r.cmd(C::DualScan(dual));
        r
    }

    fn start(&mut self, from: u16, resume: u8) {
        self.freq[0] = self.zone[from as usize].rx;
        self.tone = self.zone[from as usize].tone;
        self.feed();
        self.cmd(C::ScanResume { slot: 0, code: resume });
        self.cmd(C::ScanChans { slot: 0, from, prio_s: if self.prio.is_empty() { 0 } else { 2 } });
    }

    fn feed(&mut self) {
        self.cmd(C::ScanSet { slot: 0, len: self.zone.len() as u16 });
        for (k, pos) in self.prio.clone().into_iter().enumerate() {
            self.cmd(C::ScanPrio { slot: 0, k: k as u8, pos });
        }
    }

    fn cmd(&mut self, c: C) {
        if let Some((0, f)) = self.cs.cmd(&c, &mut self.scans, self.now) {
            self.stop(f);
        }
    }

    fn stop(&mut self, f: Freq10) {
        self.freq[0] = f;
        self.tone = self.cs.look(0, &self.scans[0]).map_or(0, |l| l.rx_tone);
    }

    fn call(&self, f: Freq10) -> Option<Call> {
        self.calls.iter().copied().find(|c| c.f == f && (c.from..c.to).contains(&self.now))
    }

    /// Chip `n` as read now: open, empty, the stop's tone heard. It hears only through its own receive select.
    fn read(&self, n: usize, tone: u16) -> (bool, bool, Tone) {
        let f = self.tuned[n].unwrap().1;
        let for_ms = self.now - self.at[n];
        let sel = Sel::rx(f);
        assert!(self.path.rx_now() == PathRx::Bk(sel) || self.path.both(), "chip {n} read without its receive path");
        let c = self.call(f);
        (c.is_some() && for_ms >= OPEN_MS, c.is_none() && for_ms >= QUIET_MS, Tone::of(tone, c.is_some_and(|c| c.tone == tone) && for_ms >= TONE_MS))
    }

    fn tune(&mut self, n: usize, want: Option<(u8, Freq10)>) {
        if self.tuned[n] != want {
            self.tuned[n] = want;
            self.at[n] = self.now + 1;
            if let Some((s, f)) = want.filter(|w| w.0 == 0 || w.0 == MATE) {
                let _ = s;
                self.tunes.push((self.now, n as u8, f));
            }
        }
    }

    fn select(&mut self, f: Freq10) {
        let want = PathRx::Bk(Sel::rx(f));
        if self.path.rx_now() != want {
            self.path.rx(want, Cause::Auto, self.now, &mut Steps::default()).unwrap();
            self.at = [self.now + 1; 2];
        }
    }

    fn tick(&mut self) {
        let now = self.now;
        let listening = self.hop.chip();
        // what each chip heard
        let (mut sq, mut heard, mut empty) = ([false; 2], [false; 2], 0);
        let mut lead = (false, Tone::Off);
        for n in 0..2 {
            let Some((s, f)) = self.tuned[n].filter(|t| listening == Some(n as u8) && t.0 != MATE) else { continue };
            let (open, quiet, tone) = self.read(n, if s == 0 { self.tone } else { 0 });
            (sq[n], heard[n]) = (open, true);
            if s == 0 && self.scans[0].running() {
                lead = (open, tone);
                self.scans[0].read(f, self.freq[0], quiet);
            } else if self.prio_slots & 1 << s == 0 {
                empty |= (quiet as u8) << n;
            }
        }
        let mate = self.air.filter(|&(n, _)| self.tuned[n as usize].is_some_and(|t| t.0 == MATE)).map(|(n, stop)| {
            let (open, quiet, tone) = self.read(n as usize, self.mate_tone);
            (n as usize, Read { stop, at: self.at[n as usize], open, tone, quiet })
        });
        // the scans' steps
        self.cs.dual_plan(0, &self.scans[0], now, slots_allow(self.set, 0, 0, self.prio_slots));
        if self.scans[0].running() && listening.is_some_and(|n| self.tuned[n as usize].is_some_and(|t| t.0 == 0)) {
            self.scans[0].heard_from(self.at[listening.unwrap() as usize]);
            let mut o = self.cs.tick(0, &mut self.scans[0], now, lead.0, lead.1);
            if let Some(m) = self.cs.mate_tick(0, &mut self.scans[0], now, mate.map(|m| m.1)) {
                let (n, r) = mate.expect("a hit from a reading");
                o = m;
                self.tuned[n] = Some((0, r.stop));
                (sq[n], heard[n]) = (true, true);
                self.watcher.moved(now, n as u8, 0);
                self.air = None;
            }
            if let Some(f) = o.tune {
                self.stop(f);
            }
            if let Some(pos) = o.hit {
                self.hits.push(Hit { t: now, pos, f: self.freq[0] });
            }
        }
        // the watch turn
        self.watcher.quiet(empty);
        let c = Cfg { set: self.set, active: 0, freq: self.freq, prio: self.prio_slots, steps: self.scans[0].running() as u8, first: true, ..Cfg::default() };
        let out = self.watcher.turn(now, &c, sq, heard, false);
        let ask = self.cs.wants(&self.scans);
        // the chips and the path
        let was = self.hop.chip().and_then(|n| self.tuned[n as usize]).map(|t| t.0);
        let path = self.hop.next(now, &out, 0);
        let awake = watch::awake(&out, path, self.prio_slots);
        let lend = self.cs.lend(0, &self.scans[0], path);
        for n in 0..2 {
            let mut want = out.chip[n].filter(|_| awake[n]).map(|s| (s, self.freq[s as usize]));
            if let Some(l) = lend.filter(|l| l.chip as usize == n) {
                want = match l.tune {
                    Some((f, look)) => {
                        self.mate_tone = look.map_or(0, |l| l.rx_tone);
                        Some((MATE, f))
                    }
                    None => self.tuned[n].filter(|t| t.0 == MATE).or(want),
                };
            }
            self.tune(n, want);
        }
        if let Some((_, f)) = path.and_then(|n| self.tuned[n as usize]) {
            self.select(f);
        }
        let on = lend.filter(|l| self.tuned[l.chip as usize].is_some_and(|t| t.0 == MATE));
        let both = hold(&mut self.path, on.is_some(), &mut Steps::default());
        let air = self.air;
        self.air = on.filter(|_| both).and_then(|l| l.tune.map(|t| t.0).or(air.map(|a| a.1)).map(|f| (l.chip, f)));
        if let (Some((n, _)), None) = (self.air, air) {
            self.at[n as usize] = self.at[n as usize].max(now + 1);
        }
        // the clock on: the tick's own time, then the next one as the stop settles (SCAN-29.1)
        let ended = now + 3;
        let of = |n: Option<u8>| n.map(|n| self.at[n as usize]);
        let look = self.hop.chip().filter(|_| self.scans[0].listening());
        let p = step_period(10, now, ended, of(look)).min(step_period(10, now, ended, of(self.air.map(|a| a.0))));
        let next = ended + p as u32;
        let s = self.hop.chip().and_then(|n| self.tuned[n as usize]).map(|t| t.0);
        if let Some(s) = s.filter(|&s| (s as usize) < SLOTS) {
            self.heard[s as usize] += next - now;
            if was != Some(s) {
                self.turns[s as usize].push(now);
            }
        }
        self.both_ms += if self.path.both() { next - now } else { 0 };
        self.now = next;
        // the UI answers
        if self.ui_ms > 0 {
            if self.now < self.ui_at || ask == self.ui_seen {
                return;
            }
            (self.ui_seen, self.ui_at) = (ask, self.now + self.ui_ms);
        }
        for (_, pos) in ask.into_iter().flatten() {
            let c = self.zone[pos as usize];
            self.cmd(C::ScanEntryLook { slot: 0, pos, mode: Look::byte(0, false), rx_tone: c.tone });
            if self.cs.tx && c.tx != c.rx {
                self.cmd(C::ScanEntryTx { slot: 0, pos, tx: c.tx });
            }
            self.cmd(C::ScanEntry { slot: 0, pos, rx: c.rx });
        }
    }

    fn run(&mut self, ms: u32) {
        let end = self.now + ms;
        while self.now < end {
            self.tick();
        }
    }

    /// The scan's stops in the next `ms`, both chips'.
    fn rate(&mut self, ms: u32) -> u32 {
        let n = self.tunes.len();
        self.run(ms);
        ((self.tunes.len() - n) as u32 * 1_000) / ms
    }
}

/// SCAN-15, SCAN-30.1: a zone on both bands is walked on both chips at once: more than half as many stops again a second
/// as with 0 1 6 off (here with one answer a tick from the UI), every channel of both in the same time; in a zone that
/// fits the cache nearly twice as many.
#[test]
fn a_zone_on_both_bands_is_walked_faster() {
    for (v, u, times) in [(8, 8, 170), (30, 30, 150), (120, 80, 150)] {
        let (mut off, mut on) = (Radio::new(zone(v, u), false, &[]), Radio::new(zone(v, u), true, &[]));
        for r in [&mut off, &mut on] {
            r.start(0, 5);
            r.run(12_000); // the first round learns the zone
        }
        let (a, b) = (off.rate(20_000), on.rate(20_000));
        assert!(b >= 100, "{v}+{u}: {b}: a chip that settles during the other's tick is read at once (SCAN-29.1)");
        assert!(b * 100 >= a * times, "{v}+{u}: {a} stops a second off, {b} on");
        assert!(on.cs.dual_live(0) && !off.cs.dual_live(0) && off.both_ms == 0);
        // with nothing known ahead, two different positions are asked for at once, and with it off
        for r in [&mut off, &mut on] {
            r.cs.cache.clear();
        }
        let [w, t] = on.cs.wants(&on.scans);
        assert_eq!(w, on.cs.want(&on.scans));
        assert!(w.is_some() && t.is_some() && t != w, "{w:?} {t:?}");
        let [w, t] = off.cs.wants(&off.scans);
        assert!(w.is_some() && t.is_some() && t != w, "off as well: {w:?} {t:?}");
        let round = (v.max(u) as u32 * 2_000 / b.max(1)) * 3 / 2;
        let from = on.now - round;
        let seen: BTreeSet<Freq10> = on.tunes.iter().filter(|t| t.0 >= from).map(|t| t.2).collect();
        assert_eq!(seen.len(), (v + u) as usize, "{v}+{u}: every channel within {round} ms");
        assert!(on.tunes.iter().rev().take(200).all(|t| crate::freq::band(t.2).1 == t.1), "each stop on its own chip");
    }
}

/// SCAN-30.2: a call on either band stops the scan there, whichever chip hears it: the slot is on it, that chip with
/// the receive path alone, the other asleep; it goes on by the resume rule and hears the next, on the other band.
#[test]
fn a_call_on_either_band_is_a_hit() {
    let z = zone(20, 20);
    let mut r = Radio::new(z.clone(), true, &[]);
    r.start(0, 11);
    r.run(3_000);
    assert!(r.cs.dual_live(0));
    for (k, pos) in [25u16, 7, 33, 39, 0].into_iter().enumerate() {
        let f = z[pos as usize].rx;
        r.calls = std::vec![Call { f, from: r.now, to: r.now + 1_500, tone: 0 }];
        let t = r.now;
        r.run(1_400);
        let h = *r.hits.last().expect("heard");
        assert_eq!((r.hits.len(), h.pos, h.f, r.freq[0]), (k + 1, pos, f, f));
        assert!(h.t - t < 700, "within a round: {} ms", h.t - t);
        assert!(r.scans[0].on_hit());
        let n = crate::freq::band(f).1 as usize;
        assert_eq!((r.tuned[n], r.tuned[n ^ 1]), (Some((0, f)), None), "one chip on the call, the other asleep");
        assert!(!r.path.both() && r.path.rx_now() == PathRx::Bk(Sel::rx(f)));
        assert_eq!(r.cs.chan(&r.scans[0]), pos, "the position shown");
        r.run(2_500); // the carrier drops, 2 s (SCAN-20.2)
        assert!(!r.scans[0].on_hit() && r.path.both(), "both go on");
    }
}

/// SCAN-20.5: a standing wrong tone is known after two waits, whichever chip finds it.
#[test]
fn each_chip_remembers_a_wrong_tone() {
    let mut z = zone(20, 20);
    for p in [5, 28] {
        z[p].tone = 885;
    }
    for p in [5usize, 28] {
        let mut r = Radio::new(z.clone(), true, &[]);
        r.start(0, 11);
        r.run(3_000);
        r.calls = std::vec![Call { f: z[p].rx, from: r.now, to: r.now + 9_000, tone: 1_000 }];
        let (from, n) = (r.now, crate::freq::band(z[p].rx).1);
        r.run(8_000);
        // from the stop it is on as the call begins
        let t: Vec<_> = r.tunes.iter().filter(|t| t.0 + QUIET_MS >= from && t.1 == n).collect();
        let waits = t.windows(2).filter(|w| w[0].2 == z[p].rx && w[1].0 - w[0].0 >= TONE_WAIT_CTCSS_MS).count();
        let laps = t.iter().filter(|t| t.2 == z[p].rx).count();
        assert!(laps > 4 && waits == 2, "stop {p}: {waits} waits in {laps} laps");
        // The price: with no gap for the scan to see, the right tone on that carrier waits for the next look at it.
        r.calls = std::vec![Call { f: z[p].rx, from: r.now, to: r.now + 12_000, tone: 885 }];
        let t = r.now;
        r.run(11_500);
        let h = r.hits.last().expect("heard in the end");
        assert!(h.pos == p as u16 && h.t - t < WRONG_TONE_MS + 1_000, "{} ms", h.t - t);
    }
}

/// SCAN-30.2: while one chip waits for a stop's tone the other goes on; the wrong tone is no hit, the right one is.
#[test]
fn a_tone_wait_on_one_chip_leaves_the_other_going() {
    let mut z = zone(20, 20);
    for p in [5, 28] {
        z[p].tone = 885;
    }
    for p in [5usize, 28] {
        let mut r = Radio::new(z.clone(), true, &[]);
        r.start(0, 11);
        r.run(3_000);
        // another group's tone: held for the tone's time on its chip only
        r.calls = std::vec![Call { f: z[p].rx, from: r.now, to: r.now + 6_000, tone: 1_000 }];
        let (from, n) = (r.now, crate::freq::band(z[p].rx).1);
        r.run(5_900);
        assert!(r.hits.is_empty(), "the wrong tone is no hit");
        let t = r.tunes.iter().filter(|t| t.0 >= from).collect::<Vec<_>>();
        let i = t.iter().position(|t| t.2 == z[p].rx).unwrap();
        let left = t[i..].iter().find(|x| x.1 == n && x.2 != z[p].rx).unwrap().0;
        assert!(left - t[i].0 >= TONE_WAIT_CTCSS_MS, "waited for its tone");
        let other = t.iter().filter(|x| x.1 != n && (t[i].0..left).contains(&x.0)).count();
        assert!(other >= 8, "the other chip's stops meanwhile: {other}");
        r.run(1_500); // the other group's carrier ends: seen once, the next one is a new call (SCAN-20.5)
        r.calls = std::vec![Call { f: z[p].rx, from: r.now, to: r.now + 3_000, tone: 885 }];
        r.run(2_900);
        assert_eq!(r.hits.last().map(|h| h.pos), Some(p as u16));
    }
}

/// SCAN-30.2: calls on both chips in the same tick: the slot's own chip's is the hit; the other is heard when the scan
/// goes on, if it is still there.
#[test]
fn calls_on_both_at_once_are_the_slots_own_first() {
    let z = zone(1, 1);
    let mut r = Radio::new(z.clone(), true, &[]);
    r.start(0, 11);
    r.run(1_000);
    assert!(r.cs.dual_live(0));
    r.calls = std::vec![Call { f: z[0].rx, from: r.now, to: r.now + 1_000, tone: 0 }, Call { f: z[1].rx, from: r.now, to: r.now + 6_000, tone: 0 }];
    r.run(5_000);
    assert_eq!(r.hits.iter().map(|h| h.pos).collect::<Vec<_>>(), [0, 1]);
    assert!(r.hits[1].t - r.hits[0].t >= RESUME_WAIT_MS);
}

/// SCAN-29.4, SCAN-30: what one chip read says nothing about the other's stop, nor about its own next one: a reading of
/// another stop, however empty or open, neither ends the mate's step nor is a hit; its own does.
#[test]
fn no_reading_ends_another_stop() {
    let mut r = Radio::new(zone(20, 20), true, &[]);
    r.start(0, 11);
    r.run(3_000);
    let now = r.now;
    let w = r.cs.dual.mate.unwrap();
    let f = r.zone[w.pos as usize].rx;
    let read = |stop, open, quiet| Some(Read { stop, at: now - 60, open, tone: Tone::Off, quiet });
    let (cs, s) = (&mut r.cs, &mut r.scans[0]);
    cs.dual.mate = Some(Walker { st: St::Step(now - 60), ..w });
    for other in [r.freq[0], r.zone[w.pos as usize - 1].rx] {
        for (open, quiet) in [(false, true), (true, false)] {
            assert_eq!(cs.mate_tick(0, s, now, read(other, open, quiet)), None);
            assert_eq!(cs.dual.mate.unwrap().pos, w.pos, "another stop's reading");
        }
    }
    assert_eq!(cs.mate_tick(0, s, now, None), None);
    assert_eq!(cs.dual.mate.unwrap().pos, w.pos, "no reading at all, though its time ran out");
    // the lead leaves an empty stop without the mate's
    let lead = s.pos();
    s.quiet = true;
    cs.tick(0, s, now, false, Tone::Off);
    assert!(s.pos() != lead && cs.dual.mate.unwrap().pos == w.pos);
    assert_eq!(cs.mate_tick(0, s, now, read(f, false, true)), None);
    assert_ne!(cs.dual.mate.unwrap().pos, w.pos, "its own empty reading leaves it");
}

/// SCAN-21.3, SCAN-20.4, SCAN-30: a stop of the mate's that waited for its chip (a priority look, a call on the
/// other band) has its whole listen from when the chip has it, and its whole wait for the tone.
#[test]
fn a_stop_that_waited_for_its_chip_starts_afresh() {
    let mut r = Radio::new(zone(20, 20), true, &[]);
    r.start(0, 11);
    r.run(3_000);
    let now = r.now;
    let w = r.cs.dual.mate.unwrap();
    let stop = r.zone[w.pos as usize].rx;
    let (cs, s) = (&mut r.cs, &mut r.scans[0]);
    // an AM stop reads neither open nor empty: only its time ends it
    cs.dual.mate = Some(Walker { st: St::Step(now - 500), ..w });
    for (t, stays) in [(0, true), (STEP_MS - 11, true), (STEP_MS, false)] {
        let read = Some(Read { stop, at: now, open: false, tone: Tone::Off, quiet: false });
        assert_eq!(cs.mate_tick(0, s, now + t, read), None);
        assert_eq!(cs.dual.mate.unwrap().pos == w.pos, stays, "{t} ms");
    }
    cs.dual.mate = Some(Walker { st: St::Tone(now - TONE_WAIT_CTCSS_MS - 100), ..w });
    let read = |open, heard| Some(Read { stop, at: now, open, tone: Tone::Ctcss(heard), quiet: false });
    cs.mate_tick(0, s, now, read(false, false)); // just back: its squelch not settled yet
    cs.mate_tick(0, s, now + 40, read(true, false));
    assert_eq!(cs.mate_tick(0, s, now + 120, read(true, false)), None);
    assert_eq!(cs.dual.mate.unwrap().pos, w.pos, "still waiting for the tone");
    assert_eq!(cs.mate_tick(0, s, now + 130, read(true, true)).and_then(|o| o.hit), Some(w.pos));
}

/// SCAN-25, SCAN-30.2: the mate stops on a call while the slot's own stop still waits for its frequency: the scan holds
/// on the call and goes on from it; the band that waited goes on when its frequency has come.
#[test]
fn a_call_while_the_slots_own_stop_is_awaited() {
    let mut r = Radio::new(zone(20, 20), true, &[]);
    r.start(0, 11);
    r.run(3_000);
    let now = r.now;
    let w = r.cs.dual.mate.unwrap();
    let stop = r.zone[w.pos as usize].rx;
    let (cs, s) = (&mut r.cs, &mut r.scans[0]);
    cs.pending[0] = true;
    cs.dual.mate = Some(Walker { st: St::Step(now - 80), ..w });
    let read = Some(Read { stop, at: now - 80, open: true, tone: Tone::Off, quiet: false });
    let o = cs.mate_tick(0, s, now, read).unwrap();
    assert_eq!((o.hit, o.tune), (Some(w.pos), Some(stop)));
    cs.tick(0, s, now + 10, false, Tone::Off);
    let o = cs.tick(0, s, now + 10 + RESUME_WAIT_MS, false, Tone::Off);
    assert!(o.tune.is_some() && !s.on_hit(), "the scan goes on");
}

/// SCAN-30.2, WATCH-2: from the tick the other chip finds a call the slot has that chip and the receive path, with no
/// retune and nothing else on, while the call lasts.
#[test]
fn a_call_keeps_the_chip_that_found_it() {
    for p in [10usize, 30] {
        let mut r = Radio::new(zone(20, 20), true, &[]);
        r.start(0, 11);
        r.run(3_000);
        let f = r.zone[p].rx;
        let n = crate::freq::band(f).1 as usize;
        r.calls = std::vec![Call { f, from: r.now, to: r.now + 3_000, tone: 0 }];
        while r.hits.is_empty() {
            r.tick();
        }
        let tunes = r.tunes.len();
        for _ in 0..100 {
            assert_eq!((r.tuned[n], r.tuned[n ^ 1], r.hop.chip(), r.watcher.open(0)), (Some((0, f)), None, Some(n as u8), true));
            assert!(!r.path.both() && r.tunes.len() == tunes);
            r.tick();
        }
    }
}

/// SCAN-21.3, SCAN-30: every stop of either chip is left no sooner than it can be read: its time runs from when its own
/// chip was tuned, whatever the other does.
#[test]
fn each_chip_gives_a_stop_its_whole_time() {
    let mut r = Radio::new(zone(40, 25), true, &[]);
    r.start(0, 5);
    r.run(20_000);
    let mut last: [Option<(u32, Freq10)>; 2] = [None; 2];
    for &(t, n, f) in r.tunes.iter().filter(|t| t.0 > 5_000) {
        if let Some((from, was)) = last[n as usize].replace((t, f)) {
            assert!(t - from >= QUIET_MS, "chip {n} left {was} after {} ms", t - from);
        }
    }
    assert!(last.iter().all(Option::is_some));
}

/// SCAN-30.4: a zone on one band scans the same to the millisecond with 0 1 6 on and off, and never has both receive
/// paths on; so does one that mixes in 18-64 MHz stops.
#[test]
fn a_single_band_zone_is_the_same_on_and_off() {
    for z in [zone(30, 0), zone(0, 30), zone(9, 0)] {
        let go = |dual| {
            let mut r = Radio::new(z.clone(), dual, &[2]);
            r.calls = std::vec![Call { f: z[6].rx, from: 9_000, to: 12_000, tone: 0 }];
            r.start(0, 11);
            r.run(30_000);
            assert_eq!(r.both_ms, 0);
            (r.tunes, r.hits)
        };
        let (off, on) = (go(false), go(true));
        assert!(!off.1.is_empty());
        assert_eq!(off.1.iter().map(|h| h.pos).collect::<Vec<_>>(), on.1.iter().map(|h| h.pos).collect::<Vec<_>>());
        assert_eq!(off.0, on.0);
    }
    let mut z = zone(6, 6);
    z[3].rx = mhz(27) + 18_500;
    let mut r = Radio::new(z, true, &[]);
    r.start(0, 11);
    for pos in 0..12 {
        let rx = r.zone[pos as usize].rx;
        r.cmd(C::ScanEntry { slot: 0, pos, rx });
    }
    r.cs.dual_plan(0, &r.scans[0], 0, true);
    assert!(!r.cs.dual_live(0), "a stop through the relay");
    assert_eq!(r.cs.want(&r.scans), None, "and nothing more to ask");
}

/// SCAN-22, SCAN-30.4: scan inputs doubles each share's positions; a channel received on one band and sent on the other
/// has its input on the wrong chip, so such a zone is scanned the ordinary way.
#[test]
fn scan_inputs_on_both_chips() {
    let mut z = zone(12, 12);
    z[4].tx = z[4].rx + 60_000;
    z[20].tx = z[20].rx + 500_000;
    let run = |z: &Vec<Chan>| {
        let mut r = Radio::new(z.clone(), true, &[]);
        r.cmd(C::ScanTx(true));
        r.start(0, 11);
        r.run(3_000);
        r
    };
    let mut r = run(&z);
    assert!(r.cs.dual_live(0));
    for p in [4usize, 20] {
        r.calls = std::vec![Call { f: z[p].tx, from: r.now, to: r.now + 1_500, tone: 0 }];
        r.run(4_000);
        assert_eq!(r.hits.last().map(|h| h.f), Some(z[p].tx), "the input of {p}");
    }
    z[4].tx = z[20].rx + 3;
    assert!(!run(&z).cs.dual_live(0));
}

/// SCAN-12, SCAN-30.2: the priority channels are looked at at their interval whichever band they are on, the mate's too,
/// and a call there is a hit; the mate goes on after a look on its chip.
#[test]
fn priority_channels_on_either_band() {
    for p in [3u16, 24] {
        let z = zone(20, 60);
        let mut r = Radio::new(z.clone(), true, &[p]);
        r.start(0, 11);
        r.run(6_000);
        assert!(r.cs.dual_live(0) && r.hits.is_empty());
        let n = r.tunes.iter().filter(|t| t.0 >= 4_000 && t.2 == z[p as usize].rx).count();
        assert!(n >= 1);
        r.calls = std::vec![Call { f: z[p as usize].rx, from: r.now, to: r.now + 3_000, tone: 0 }];
        let t = r.now;
        r.run(2_500);
        let h = r.hits[0];
        assert!(h.pos == p && h.t - t <= 2_100, "{h:?} after {}", h.t - t);
        r.run(4_000);
        let from = r.now - 1_000;
        for n in 0..2 {
            assert!(r.tunes.iter().filter(|t| t.0 >= from && t.1 == n).count() > 20, "chip {n} goes on");
        }
    }
}

/// SCAN-11, SCAN-16, SCAN-18, SCAN-30.2: \* and ▲▼ on a call the other chip found, as on any: \* leaves it for this scan,
/// ▲▼ turn both chips. With every stop of one band skipped the scan is the ordinary one over the rest.
#[test]
fn skips_and_direction_turn_both() {
    let z = zone(12, 3);
    let mut r = Radio::new(z.clone(), true, &[]);
    r.start(0, 5);
    r.run(2_000);
    r.calls = (12..15).map(|p| Call { f: z[p].rx, from: 0, to: u32::MAX, tone: 0 }).collect();
    for k in 1..=3 {
        r.run(1_000);
        assert!(r.scans[0].on_hit() && r.hits.len() == k);
        let o = r.cs.skip_once(0, &mut r.scans[0], r.now);
        assert!(!o.ended);
        if let Some(f) = o.tune {
            r.stop(f);
        }
    }
    r.run(4_000);
    assert_eq!((r.hits.len(), r.scans[0].skips), (3, 3), "none of them again");
    assert!(!r.cs.dual_live(0) && !r.path.both(), "one band left");
    let seen: BTreeSet<_> = r.tunes.iter().filter(|t| t.0 > r.now - 2_000).map(|t| t.2).collect();
    assert_eq!(seen.len(), 12);

    let mut r = Radio::new(zone(12, 12), true, &[]);
    r.start(0, 5);
    r.run(2_000);
    r.cs.dir(0, &mut r.scans[0], false, r.now);
    r.run(200); // the steps under way
    let n = r.tunes.len();
    r.run(1_000);
    let mut down: BTreeMap<u8, Vec<Freq10>> = BTreeMap::new();
    for t in &r.tunes[n..] {
        down.entry(t.1).or_default().push(t.2);
    }
    for (n, f) in down {
        assert!(f.windows(2).filter(|w| w[1] > w[0]).count() <= f.len() / 10, "chip {n} goes down but for the wraps");
    }
}

/// SCAN-5, SCAN-30.2: resume "Stop" ends the scan on a call the other chip found, with that channel the slot's.
#[test]
fn stop_on_hit_ends_on_either_chip() {
    let z = zone(12, 12);
    let mut r = Radio::new(z.clone(), true, &[]);
    r.start(0, 12);
    r.run(2_000);
    r.calls = std::vec![Call { f: z[17].rx, from: r.now, to: u32::MAX, tone: 0 }];
    r.run(2_000);
    assert!(!r.scans[0].running() && !r.cs.dual_live(0));
    assert_eq!((r.freq[0], r.scans[0].pos(), r.hits.len()), (z[17].rx, 17, 1));
    assert!(!r.path.both());
}

/// SCAN-25, SCAN-30.1: the channels changed under a dual scan: it goes on as an ordinary one until the new list is
/// known, then on both again; no stop is lost to the other walker's in the cache.
#[test]
fn a_changed_list_is_learned_again() {
    let mut r = Radio::new(zone(30, 30), true, &[1, 40]);
    r.start(10, 5);
    r.run(4_000);
    assert!(r.cs.dual_live(0));
    r.zone = zone(10, 50);
    r.feed();
    r.run(20);
    assert!(!r.cs.dual_live(0));
    r.run(4_000);
    assert!(r.cs.dual_live(0));
    let from = r.now;
    r.run(4_000);
    let seen: BTreeSet<_> = r.tunes.iter().filter(|t| t.0 >= from).map(|t| t.2).collect();
    assert_eq!(seen.len(), 60);
}

/// SCAN-30.3: with another slot watched, on either band, the scan is the ordinary one, so that slot is listened to as
/// long and as often as with 0 1 6 off, a channel with a standing carrier of another tone in the zone too (its waits
/// hold the scan's turn, and on two chips came twice as often). A watched slot turned off is none.
#[test]
fn a_watched_slot_keeps_its_share() {
    for (set, b, p) in [(0b011, mhz(145), 3), (0b011, mhz(433), 12), (0b111, mhz(433), 3)] {
        let go = |dual| {
            let mut z = zone(8, 8);
            z[p].tone = 885;
            let mut r = Radio::new(z.clone(), dual, &[]);
            (r.set, r.freq[1]) = (set, b);
            r.start(0, 11);
            r.run(3_000);
            r.calls = std::vec![Call { f: z[p].rx, from: r.now, to: u32::MAX, tone: 1_000 }];
            r.run(20_000);
            (r.heard, r.turns, r.tunes.len(), r.both_ms)
        };
        let (off, on) = (go(false), go(true));
        assert!(off.0[1] > 1_000 && on.3 == 0);
        assert_eq!(off, on);
    }
    assert!(slots_allow(0b111, 0, 0b110, 0), "both turned off (HOME-15.1)");
    assert!(slots_allow(0b001, 0, 0, 0) && slots_allow(0, 2, 0, 0) && !slots_allow(0b001, 1, 0, 0) && !slots_allow(0b001, 0, 0, 0b100));
}

/// SCAN-30.3: beside an APRS slot (here a priority slot on 2 m) the scan is the ordinary one, to the millisecond, so that
/// slot has every ms it has today.
#[test]
fn an_aprs_slot_keeps_the_scan_on_one_chip() {
    let go = |dual| {
        let mut r = Radio::new(zone(15, 15), dual, &[]);
        // a zone already learned, so the two runs ask the UI the same
        (r.set, r.prio_slots) = (0b101, 0b100);
        r.start(0, 5);
        r.run(20_000);
        assert_eq!(r.both_ms, 0);
        r.heard[2]
    };
    let (off, on) = (go(false), go(true));
    assert!(on.abs_diff(off) * 100 <= off, "C listened to {off} ms off, {on} ms on");
}

/// SCAN-30.5, SAFE-24, TX-23: a key-up during a dual scan clears both receive selects before any transmit select, held or
/// let go first (as the Radio task does); after the unkey only one comes back.
#[test]
fn key_up_clears_both_paths() {
    for released in [false, true] {
        for tx in [Sel::VhfTx, Sel::UhfTx] {
            let mut r = Radio::new(zone(12, 12), true, &[]);
            r.start(0, 5);
            r.run(2_000);
            assert!(r.path.holds(Hold::Dual));
            let mut s = Steps::default();
            if released {
                assert!(!hold(&mut r.path, false, &mut s));
                assert!(!r.path.both());
            }
            r.path.key_up(tx, r.now, &mut s).unwrap();
            let a = s.as_slice();
            let key = a.iter().position(|x| matches!(x, Act::Sel(s, true) if s.is_tx())).expect("the TX select");
            for sel in [Sel::VhfRx, Sel::UhfRx] {
                assert!(a[..key].contains(&Act::Sel(sel, false)), "{sel:?} off before {tx:?}: {a:?}");
                assert!(!a.contains(&Act::Sel(sel, true)));
            }
            let mut s = Steps::default();
            assert!(!hold(&mut r.path, true, &mut s) || !released, "never taken while keyed");
            assert!(s.as_slice().is_empty());
            if released {
                r.path.unkey(r.now, &mut s);
                assert!(!r.path.both());
                assert!(s.as_slice().iter().filter(|x| matches!(x, Act::Sel(_, true))).count() <= 1);
            }
        }
    }
}

/// SAFE-24: the dual scan lets go only of a hold it took: the bench's or the broadcast's stays; the relay refuses it.
#[test]
fn only_its_own_hold_is_let_go() {
    let (mut p, mut s) = (Path::new(), Steps::default());
    p.rx(PathRx::Bk(Sel::VhfRx), Cause::ActiveSlot, 0, &mut s).unwrap();
    p.set_both(true, &mut s).unwrap();
    assert!(hold(&mut p, true, &mut s));
    assert!(!hold(&mut p, false, &mut s) && p.both());
    p.set_both(false, &mut s).unwrap();
    assert!(!p.both() && hold(&mut p, true, &mut s));
    p.rx(PathRx::Bk(Sel::HfRx), Cause::ActiveSlot, 0, &mut s).unwrap();
    assert!(!hold(&mut p, true, &mut s) && !p.both(), "never with the relay energised");
}

/// SCAN-19: an ordinary scan of 512 channels, its answers a drawing screen apart (20 ms), is about as fast as one of 20,
/// all of whose channels the cache holds.
#[test]
fn a_long_list_scans_as_fast_as_a_short_one() {
    let [short, long] = [20, DUAL_MAX].map(|n| {
        let mut r = Radio::new(zone(0, n), false, &[]);
        r.ui_ms = 20;
        r.start(0, 0);
        r.run(5_000);
        r.rate(20_000)
    });
    assert!(long * 100 >= short * 95, "20 channels: {short} a second, 512: {long}");
}
