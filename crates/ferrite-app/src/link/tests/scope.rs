//! The band scope over the link (LINK-84) against the App and a stand-in for the Radio task's sweep.

use super::*;
use crate::sample::Sample;
use crate::screens::nav::Dest;
use ferrite_core::keys::{Key, PTT_A, PTT_B};
use ferrite_core::link::{self as wire, msg};
use ferrite_core::msg::{Device, RadioCmd, SCOPE_BARS};
use std::vec::Vec;

const CABLE: usize = 0;
const BT: usize = 1;

struct Wire(Vec<u8>);

impl Sink for Wire {
    fn room(&self) -> usize {
        4096
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// The radio with a head on each port.
struct Rig {
    app: App,
    st: Sample,
    links: [Session; 2],
    now: u32,
    live: LiveAll,
    bars: u8,
    /// The Radio task's commands since last looked at.
    cmds: Vec<RadioCmd>,
}

fn rig() -> Rig {
    let mut app = App::new(crate::tests::set(), crate::tests::alert());
    app.radio.tx_built = true;
    app.set_region(Some(ferrite_core::txplan::Region::Us), false);
    app.set_vfo(0, 14_652_000);
    let mut r = Rig { app, st: Sample::new(), links: [Session::new(true), Session::new(false)], now: 1000, live: LiveAll::default(), bars: 60, cmds: Vec::new() };
    r.pass(1000);
    r.cmds.clear();
    r
}

fn start(centre: u32, step: u16, bars: u8) -> Vec<u8> {
    let mut p = std::vec![ls::START];
    p.extend_from_slice(&centre.to_le_bytes());
    p.extend_from_slice(&step.to_le_bytes());
    p.push(bars);
    p
}

impl Rig {
    /// What the Radio task does with the App's commands: its sweep starts blank, at count 0.
    fn radio(&mut self) {
        while let Some(c) = self.app.pop_cmd() {
            match &c {
                RadioCmd::ScopeCfg { bars, .. } => self.bars = *bars,
                RadioCmd::Sweep { centre, on: true, .. } => {
                    self.live.mode = ModeLive::Scope { centre: *centre, bars: [0; SCOPE_BARS], n: self.bars, sweeps: 0, listen: 0, open: false }
                }
                RadioCmd::Sweep { on: false, .. } => self.live.mode = ModeLive::Off,
                RadioCmd::ScopeListen { freq, .. } => {
                    if let ModeLive::Scope { listen, .. } = &mut self.live.mode {
                        *listen = *freq;
                    }
                }
                _ => {}
            }
            self.cmds.push(c);
        }
    }

    /// A whole sweep comes in: 40 everywhere but `peak` at bar `at`.
    fn sweep(&mut self, at: usize, peak: u8) {
        self.radio();
        let ModeLive::Scope { bars, n, sweeps, .. } = &mut self.live.mode else { panic!("no scope runs") };
        bars[..*n as usize].fill(40);
        bars[at] = peak;
        *sweeps = sweeps.wrapping_add(1);
    }

    fn ask(&mut self, port: usize, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, 7, p, &mut w).unwrap();
        self.now += 10;
        for &c in &w[..n] {
            self.links[port].feed(c, self.now);
        }
        let mut out = Wire(Vec::new());
        self.links[port].poll(&mut self.app, &self.st, &Device::default(), &self.live, self.now, &mut out);
        self.radio();
        let k = out.0.len() - 1;
        let f = wire::parse(&mut out.0[..k]).unwrap();
        assert_eq!((f.ty, f.seq), (ty | wire::ANSWER, 7));
        (f.payload[0], f.payload[1..].to_vec())
    }

    fn scope(&mut self, port: usize, p: &[u8]) -> Head {
        let (s, a) = self.ask(port, msg::SCOPE, p);
        assert_eq!((s, a.len()), (0, ls::HEAD), "{:?}", std::string::String::from_utf8_lossy(&a));
        Head::parse(&a).unwrap()
    }

    fn refused(&mut self, port: usize, p: &[u8]) -> std::string::String {
        let (screen, set) = (self.app.screen, (self.app.set.scope_step, self.app.set.scope_bars));
        let (s, a) = self.ask(port, msg::SCOPE, p);
        assert_eq!(s, Status::Invalid as u8);
        assert!(self.app.screen == screen && set == (self.app.set.scope_step, self.app.set.scope_bars), "a refusal changes nothing");
        std::string::String::from_utf8(a).unwrap()
    }

    /// Time passes, the App ticking and both sessions served: (events of each port, the bytes on each wire).
    fn pass(&mut self, ms: u32) -> ([Vec<Vec<u8>>; 2], [usize; 2]) {
        let mut out = [Wire(Vec::new()), Wire(Vec::new())];
        let end = self.now + ms;
        while self.now < end {
            self.now += 20;
            self.app.tick(self.now, &self.live, &self.st);
            self.radio();
            for (l, o) in self.links.iter_mut().zip(&mut out) {
                l.poll(&mut self.app, &self.st, &Device::default(), &self.live, self.now, o);
                l.events(&mut self.app, &self.st, &Device::default(), &self.live, self.now, None, o);
            }
            self.radio();
        }
        let bytes = [out[0].0.len(), out[1].0.len()];
        let ev = out.map(|o| {
            o.0.split(|&b| b == 0)
                .filter(|f| !f.is_empty())
                .map(|f| {
                    let mut f = f.to_vec();
                    let p = wire::parse(&mut f).unwrap();
                    assert_eq!(p.ty, msg::EVENT);
                    assert!(p.payload.len() <= MAX_PAYLOAD, "LINK-16");
                    p.payload.to_vec()
                })
                .collect()
        });
        (ev, bytes)
    }

    fn tap(&mut self, k: Key) {
        self.now += 20;
        self.app.key_down(k, self.now, &self.st);
        self.now += 50;
        self.app.key_up(k, self.now, &self.st);
        self.radio();
    }

    fn ptt(&mut self, k: u8, down: bool) {
        self.now += 20;
        if down { self.app.key_down(Key::Ptt(k), self.now, &self.st) } else { self.app.key_up(Key::Ptt(k), self.now, &self.st) }
        self.radio();
    }

    fn on_scope(&self) -> bool {
        matches!(self.app.screen, Screen::Scope(_)) && self.app.radio.mode == Mode::Scope
    }

    fn keyed(&self) -> Option<u8> {
        self.cmds.iter().rev().find_map(|c| if let RadioCmd::Transmit { slot, on: true, .. } = c { Some(*slot) } else { None })
    }
}

/// A sweep's part: the count, bars in a group, first group, levels.
type Part = (u8, u8, u8, Vec<u8>);

/// An event taken apart: its head, then its part of a sweep when it has one.
fn event(e: &[u8]) -> (Head, Option<Part>) {
    assert_eq!(e[0], ev::SCOPE);
    let h = Head::parse(&e[1..]).unwrap();
    let l = &e[1 + ls::HEAD..];
    (h, (!l.is_empty()).then(|| (l[0], l[1], l[2], l[3..].to_vec())))
}

/// LINK-84, LINK-84.1: read says it is off and what it would start with; start opens the radio's own scope around the
/// active slot's frequency, one sweep started; the same start again changes nothing; a new centre, step and bars
/// sweep again (the settings with them, SCOPE-3); 0 keeps each; stop goes back home and the sweep stops.
#[test]
fn starts_changes_and_stops() {
    let mut r = rig();
    let h = r.scope(BT, &[]);
    assert_eq!((h.flags, h.centre, h.step, h.bars, h.listen), (0, 0, 2500, 60, 0), "off, and the settings");
    let h = r.scope(BT, &start(0, 0, 0));
    assert_eq!((h.flags, h.centre, h.step, h.bars), (ls::RUNNING | ls::YOURS, 14_652_000, 2500, 60));
    assert!(r.on_scope());
    let own = (r.app.set.scope_step, r.app.set.scope_bars);
    let sweeps = |r: &Rig| r.cmds.iter().filter(|c| matches!(c, RadioCmd::Sweep { on: true, .. })).count();
    assert_eq!(sweeps(&r), 1);
    assert_eq!(r.scope(BT, &start(0, 0, 0)), h);
    assert_eq!(r.scope(BT, &start(14_652_000, 2500, 60)), h);
    assert_eq!(sweeps(&r), 1, "the same again: a keepalive, nothing restarts");
    let h = r.scope(BT, &start(44_600_000, 1250, 120));
    assert_eq!((h.centre, h.step, h.bars), (44_600_000, 1250, 120));
    assert!(r.cmds.contains(&RadioCmd::Sweep { centre: 44_600_000, step: 1250, on: true }));
    assert_eq!((screen::step_of(&r.app), screen::bars_n(&r.app)), (1250, 120));
    assert_eq!((r.app.set.scope_step, r.app.set.scope_bars), own, "the radio's settings stay");
    let h = r.scope(BT, &start(44_610_000, 0, 0));
    assert_eq!((h.centre, h.step, h.bars), (44_610_000, 1250, 120), "0 keeps");
    let h = r.scope(BT, &[ls::STOP]);
    assert_eq!((h.flags, h.centre), (0, 0));
    assert!(matches!(r.app.screen, Screen::Home) && r.live.mode == ModeLive::Off);
    assert_eq!((h.step, h.bars), (2500, 60), "the radio's own again");
    assert_eq!(r.scope(BT, &[ls::STOP]).flags, 0, "stop twice is fine");
    let h = r.scope(BT, &start(0, 1250, 240));
    assert_eq!((h.step, h.bars), (1250, 240), "from the first sweep");
    assert!(r.cmds.contains(&RadioCmd::ScopeCfg { bars: 240, dwell: r.app.set.scope_dwell, strip: false }));
    let first = {
        r.cmds.clear();
        r.scope(BT, &start(14_500_000, 0, 0));
        r.cmds.iter().filter(|c| matches!(c, RadioCmd::Sweep { on: true, .. })).cloned().collect::<Vec<_>>()
    };
    assert_eq!(first, [RadioCmd::Sweep { centre: 14_500_000, step: 1250, on: true }], "one sweep, where it was asked");
}

/// LINK-84.1: the shapes and values taken: another length or op a bad argument; a centre no chip receives, a step
/// that isn't in the list or is under 5 kHz, another bar count refused with the reason, nothing changed.
#[test]
fn values_checked() {
    let mut r = rig();
    for p in [&[2u8][..], &[ls::STOP, 0], &[ls::START], &start(0, 0, 0)[..7], &[1; 9]] {
        assert_eq!(r.ask(CABLE, msg::SCOPE, p).0, Status::BadArg as u8, "{p:?}");
    }
    for (p, why) in [
        (start(1_000_000, 0, 0), "centre: 18-630 or 756-1300 MHz"),
        (start(u32::MAX, 0, 0), "centre: 18-630 or 756-1300 MHz"),
        (start(0, 1234, 0), "step: a tuning step from 5 kHz"),
        (start(0, 250, 0), "step: a tuning step from 5 kHz"),
        (start(0, 0, 61), "bars: 30, 60, 120 or 240"),
        (start(14_500_000, 1250, 1), "bars: 30, 60, 120 or 240"),
    ] {
        assert_eq!(r.refused(CABLE, &p), why);
    }
    r.scope(CABLE, &start(0, 0, 0));
    assert_eq!(r.refused(CABLE, &start(1_000_000, 1250, 30)), "centre: 18-630 or 756-1300 MHz", "while it runs too");
}

/// LINK-84.1: refused, with the reason and nothing changed: transmitting, channel-only mode, Low Power Mode, a scan on
/// any slot, another exclusive mode, FM broadcast playing, the radio in a menu.
#[test]
fn refusals() {
    let go = start(0, 0, 0);
    let mut r = rig();
    r.app.radio.keyed = Some(0);
    assert_eq!(r.refused(CABLE, &go), "transmitting: no scope while keyed");
    r.app.radio.keyed = None;
    r.app.radio.data_keyed = true;
    assert_eq!(r.refused(CABLE, &go), "transmitting: no scope while keyed");
    r.app.radio.data_keyed = false;
    r.live.tx.keyed = true;
    assert_eq!(r.refused(CABLE, &go), "transmitting: no scope while keyed");
    r.live.tx.keyed = false;
    r.app.set.chan_only = true;
    assert_eq!(r.refused(CABLE, &go), "channel-only mode: no scope (PIN-5)");
    r.app.set.chan_only = false;
    r.app.scan_mask = 1 << 1;
    assert_eq!(r.refused(CABLE, &go), "a scan is running: stop the scan first");
    r.app.scan_mask = 0;
    r.app.radio.fm_on = true; // FM broadcast on another slot
    assert_eq!(r.refused(CABLE, &go), "another mode has the receiver: leave it first");
    r.app.radio.fm_on = false;
    if !ferrite_core::model::NO_LPM {
        let mut r = rig();
        r.app.set.lpm = 1;
        r.app.lpm_tick();
        assert_eq!(r.refused(CABLE, &go), "Low Power Mode: no scope (PWR-24.4)");
    }
    for d in [Dest::HfMode, Dest::ToneSearch, Dest::Counter] {
        let mut r = rig();
        r.app.open(d);
        assert_eq!(r.refused(CABLE, &go), "another mode has the receiver: leave it first", "{d:?}");
    }
    let mut r = rig();
    r.app.open(Dest::Advanced);
    assert_eq!(r.refused(CABLE, &go), "the radio is in a menu: home first");
    r.app.go_home();
    r.scope(CABLE, &go);
    r.app.open_screen(crate::screens::opts::Of::Scope.screen());
    assert_eq!(r.refused(CABLE, &start(14_500_000, 0, 0)), "the radio is in a menu: home first", "someone is in its options");
}

/// LINK-84.1, LINK-30: Bluetooth with the PIN lock on can't start, read or stop it before `AUTH`; and the lock coming on
/// ends one that is running.
#[test]
fn needs_the_pin_on_bluetooth() {
    let mut r = rig();
    (r.app.set.pin, r.app.set.pin_len, r.app.set.pin_mode) = (1234, 4, 1);
    for p in [&start(0, 0, 0)[..], &[], &[ls::STOP]] {
        assert_eq!(r.ask(BT, msg::SCOPE, p).0, Status::NotAuthorised as u8);
    }
    assert!(matches!(r.app.screen, Screen::Home) && r.cmds.is_empty());
    assert_eq!(r.ask(BT, msg::AUTH, b"1234").0, 0);
    r.scope(BT, &start(0, 0, 0));
    assert!(r.on_scope());
    let mut r = rig();
    r.scope(BT, &start(0, 0, 0));
    (r.app.set.pin, r.app.set.pin_len, r.app.set.pin_mode) = (1234, 4, 1);
    assert!(r.pass(100).0[BT].is_empty());
    assert!(!r.on_scope(), "no longer allowed: closed");
}

/// LINK-84.2, LINK-84.3: each whole sweep goes to the session that started it, no other; every bar on the cable, a
/// sweep of 240 in two frames that join; groups' strongest on Bluetooth. A sweep not whole yet doesn't go.
#[test]
fn sweeps_are_pushed() {
    for n in [30u8, 60, 120, 240] {
        for (port, fast, max) in [(CABLE, false, 240), (BT, true, 120), (BT, false, 60)] {
            let mut r = rig();
            r.links[BT].fast = fast;
            r.scope(port, &start(0, 0, n));
            assert!(r.pass(3000).0.iter().all(|e| e.is_empty()), "nothing before a whole sweep");
            let at = n as usize - 3;
            r.sweep(at, 111);
            let (mut e, _) = r.pass(1000);
            assert!(e[1 - port].is_empty(), "only to the session that has it");
            let e = core::mem::take(&mut e[port]);
            assert_eq!(e.len(), if n == 240 && max == 240 { 2 } else { 1 }, "{n} bars");
            let mut got = Vec::new();
            for e in &e {
                let (h, l) = event(e);
                let (count, per, first, l) = l.unwrap();
                assert_eq!((h.flags, h.bars, h.centre, count, first as usize), (ls::RUNNING | ls::YOURS, n, 14_652_000, 1, got.len()));
                assert_eq!(per, n.div_ceil(max as u8));
                got.extend(l);
            }
            let per = n.div_ceil(max as u8) as usize;
            assert_eq!(got.len(), n as usize / per);
            for (g, &v) in got.iter().enumerate() {
                assert_eq!(v, if g == at / per { 111 } else { 40 }, "{n} bars, {max}: group {g}");
            }
            assert!(r.pass(3000).0[port].is_empty(), "the same sweep isn't sent twice");
        }
    }
}

/// LINK-84.2: the count wrapping to 0 is a sweep; the Radio task beginning again (a new centre) isn't, and no sweep
/// from before a change goes out under the new centre or step.
#[test]
fn only_sweeps_of_what_is_asked() {
    let mut r = rig();
    r.scope(CABLE, &start(0, 0, 30));
    for i in 1..=257u32 {
        r.sweep(3, 99);
        let (e, _) = r.pass(240);
        assert_eq!(e[CABLE].len(), 1, "sweep {i}");
        assert_eq!(event(&e[CABLE][0]).1.unwrap().0, i as u8);
        r.scope(CABLE, &[]); // the head's keepalive
    }
    // a sweep in just as the head asks for another step: it was swept with the old one
    r.sweep(3, 99);
    let h = r.scope(CABLE, &start(0, 1250, 0));
    assert_eq!(h.step, 1250);
    assert!(r.pass(1000).0[CABLE].is_empty(), "not the old step's sweep, nor the new one's blank start");
    r.sweep(5, 99);
    let (e, _) = r.pass(500);
    assert_eq!(e[CABLE].len(), 1);
    assert_eq!(event(&e[CABLE][0]).0.step, 1250);
    // the knob on the radio moves the centre: the head is told at once, then gets that centre's sweep
    r.app.knob(1, r.now, &r.st); // (dark after a minute: this click only wakes it)
    r.app.knob(1, r.now, &r.st);
    let (e, _) = r.pass(200);
    assert_eq!(e[CABLE].len(), 1);
    let (h, l) = event(&e[CABLE][0]);
    assert!(l.is_none() && h.centre == 14_652_000 + 1250);
}

/// LINK-84.3, LINK-36: the fastest sweeps on 9600 Bluetooth with the state, heard and Live View subscribed too: the
/// events keep to 200 bytes a second, a sweep goes about once a second, and it takes under half.
#[test]
fn bluetooth_keeps_its_budget() {
    for n in [30u8, 60, 120, 240] {
        let mut r = rig();
        assert_eq!(r.ask(BT, msg::SUBSCRIBE, &[ev::SUB_STATE | ev::SUB_HEARD]).0, 0);
        r.scope(BT, &start(0, 0, n));
        let (mut total, mut mine, mut sweeps) = (0, 0, 0);
        for i in 0..200 {
            r.sweep(i % n as usize, 90); // ten a second
            if i % 40 == 0 {
                r.ask(BT, msg::SUBSCRIBE, &[ev::SUB_STATE | ev::SUB_HEARD, 0, ev::RENEW]);
            }
            let (e, b) = r.pass(100);
            total += b[BT];
            for e in e[BT].iter().filter(|e| e[0] == ev::SCOPE) {
                mine += e.len() + 6;
                sweeps += event(e).1.is_some() as usize;
            }
        }
        assert!(total <= (20 * ev::RATE_BT + ev::BURST + 100) as usize, "{n} bars: {total} B in 20 s");
        assert!((17..=21).contains(&sweeps), "{n} bars: {sweeps} sweeps in 20 s");
        assert!(mine * 2 < 20 * ev::RATE_BT as usize, "{n} bars: {mine} B in 20 s for the scope");
    }
}

/// LINK-84.4: the scope a head opened closes when the head goes: 10 s with nothing from it, a new `HELLO`, a new
/// connection, `SUBSCRIBE` 0. Any request keeps it. MODE-1: the sweep stops with its screen.
#[test]
fn ends_with_the_head() {
    let mut r = rig();
    r.scope(BT, &start(0, 0, 0));
    for _ in 0..4 {
        r.pass(8000);
        assert!(r.on_scope());
        assert!(r.scope(BT, &[]).flags & ls::YOURS != 0, "a read keeps it");
    }
    r.pass(ev::QUIET_MS - 500);
    assert!(r.on_scope());
    r.pass(1000);
    assert!(matches!(r.app.screen, Screen::Home) && r.live.mode == ModeLive::Off, "quiet: closed");
    let ends: [fn(&mut Rig); 3] = [
        |r| assert_eq!(r.ask(BT, msg::HELLO, &[wire::PROTOCOL]).0, 0),
        |r| r.links[BT].set_port(false, 0),
        |r| assert_eq!(r.ask(BT, msg::SUBSCRIBE, &[0]).0, 0),
    ];
    for (i, end) in ends.iter().enumerate() {
        r.scope(BT, &start(0, 0, 0));
        r.sweep(1, 90);
        end(&mut r);
        let (e, _) = r.pass(100);
        assert!(!r.on_scope() && matches!(r.app.screen, Screen::Home), "end {i}");
        assert!(e[BT].is_empty(), "end {i}: nothing more is sent");
    }
    // another subscription leaves it running
    r.scope(BT, &start(0, 0, 0));
    assert_eq!(r.ask(BT, msg::SUBSCRIBE, &[ev::SUB_HEARD]).0, 0);
    r.pass(100);
    assert!(r.on_scope());
}

/// LINK-84.4: a scope someone opened at the radio stays theirs: a head joins it, gets its sweeps, and leaves it up. One
/// the head opened becomes theirs once they are in its options when the head goes.
#[test]
fn the_persons_scope_stays() {
    let mut r = rig();
    r.app.open(Dest::BandScope);
    r.radio();
    assert_eq!(r.scope(CABLE, &[]).flags, ls::RUNNING, "it runs, not this session's");
    r.sweep(1, 90);
    assert!(r.pass(500).0[CABLE].is_empty());
    assert_eq!(r.scope(CABLE, &start(0, 0, 0)).flags, ls::RUNNING | ls::YOURS);
    r.sweep(1, 90);
    assert_eq!(r.pass(500).0[CABLE].len(), 1);
    r.scope(CABLE, &[ls::STOP]);
    assert!(r.on_scope(), "still up");
    r.sweep(1, 90);
    assert!(r.pass(500).0[CABLE].is_empty(), "its sweeps no longer sent");
    r.app.go_home();
    r.scope(CABLE, &start(0, 0, 0));
    r.app.open_screen(crate::screens::opts::Of::Scope.screen());
    r.pass(ev::QUIET_MS + 1000);
    assert!(!matches!(r.app.screen, Screen::Home | Screen::Scope(_)), "not pulled from under them");
    r.app.back();
    r.pass(100);
    assert!(r.on_scope());
}

/// LINK-84.1: a head's step and bars are its own: a person's scope goes back to the radio's when the head goes, and a
/// value picked on the radio meanwhile (1, 3) is the radio's from then on.
#[test]
fn the_heads_step_and_bars_are_not_saved() {
    let mut r = rig();
    r.app.open(Dest::BandScope);
    r.radio();
    r.scope(CABLE, &start(0, 1250, 240));
    assert_eq!((screen::step_of(&r.app), screen::bars_n(&r.app)), (1250, 240));
    r.cmds.clear();
    r.scope(CABLE, &[ls::STOP]);
    assert!(r.on_scope());
    assert_eq!((screen::step_of(&r.app), screen::bars_n(&r.app)), (2500, 60));
    assert!(r.cmds.iter().any(|c| matches!(c, RadioCmd::ScopeCfg { bars: 60, .. })), "swept again with them");
    // from 30, one press of 1 is 60: the setting it had, and still the person's
    r.scope(CABLE, &start(0, 1250, 30));
    r.tap(Key::Digit(1));
    assert_eq!((r.app.set.scope_bars, screen::bars_n(&r.app), screen::step_of(&r.app)), (1, 60, 1250));
    r.scope(CABLE, &[ls::STOP]);
    assert_eq!((screen::step_of(&r.app), screen::bars_n(&r.app)), (2500, 60));
}

/// LINK-84.4, LINK-84.2: every key on the radio works: BACK leaves the scope and the head is told once that it stopped;
/// SIDE1 listens, told as it starts, as its squelch opens and as it ends, with no levels meanwhile.
#[test]
fn the_radios_keys_work() {
    let mut r = rig();
    r.scope(BT, &start(0, 0, 0));
    r.sweep(30, 90);
    assert_eq!(r.pass(1000).0[BT].len(), 1);
    r.tap(Key::Side(1));
    let (e, _) = r.pass(1000);
    assert_eq!(e[BT].len(), 1);
    let (h, l) = event(&e[BT][0]);
    assert_eq!((h.flags, h.listen, l), (ls::RUNNING | ls::YOURS | ls::LISTENING, 14_652_000, None));
    if let ModeLive::Scope { open, .. } = &mut r.live.mode {
        *open = true;
    }
    let (e, _) = r.pass(1000);
    assert_eq!(e[BT].iter().map(|e| event(e).0.flags).collect::<Vec<_>>(), [ls::RUNNING | ls::YOURS | ls::LISTENING | ls::OPEN]);
    r.tap(Key::Side(1));
    assert_eq!(event(&r.pass(1000).0[BT][0]).0.flags, ls::RUNNING | ls::YOURS);
    r.tap(Key::Exit);
    assert!(matches!(r.app.screen, Screen::Home));
    let (e, _) = r.pass(3000);
    assert_eq!(e[BT].len(), 1, "told once");
    let (h, l) = event(&e[BT][0]);
    assert_eq!((h.flags, h.centre, l), (0, 0, None));
    // opened again at the radio: not the head's
    r.app.open(Dest::BandScope);
    r.sweep(1, 90);
    assert!(r.pass(2000).0[BT].is_empty());
    r.pass(ev::QUIET_MS);
    assert!(r.on_scope(), "and the head going doesn't close it");
}

/// LINK-84.4 (beside SCOPE-12.2): PTT on a scope a head opened leaves it and transmits as from home, PTT A the active
/// slot and PTT B slot B; on one opened at the radio it still says to listen first.
#[test]
fn ptt_leaves_a_heads_scope() {
    for (k, slot) in [(PTT_A, 0), (PTT_B, 1)] {
        let mut r = rig();
        r.app.set_vfo(1, 14_655_000);
        r.scope(BT, &start(0, 0, 0));
        r.cmds.clear();
        r.ptt(k, true);
        assert_eq!(r.keyed(), Some(slot));
        let (off, tx) = (r.cmds.iter().position(|c| matches!(c, RadioCmd::Sweep { on: false, .. })), r.cmds.iter().position(|c| matches!(c, RadioCmd::Transmit { .. })));
        assert!(off.is_some() && off < tx, "the sweep stops before the key-up (MODE-1): {:?}", r.cmds);
        assert_eq!(event(&r.pass(300).0[BT][0]).0.flags, 0, "the head is told");
        assert_eq!(r.refused(BT, &start(0, 0, 0)), "transmitting: no scope while keyed");
        r.ptt(k, false);
        r.pass(500);
        assert!(!r.on_scope());
    }
    let mut r = rig();
    r.app.open(Dest::BandScope);
    r.scope(BT, &start(0, 0, 0));
    r.ptt(PTT_A, true);
    assert!(r.keyed().is_none() && r.on_scope(), "SCOPE-12.2");
}

/// LINK-84.1: one session at a time; free again once the first lets go.
#[test]
fn one_head_at_a_time() {
    let mut r = rig();
    r.scope(CABLE, &start(0, 0, 0));
    assert_eq!(r.refused(BT, &start(14_500_000, 0, 0)), "the scope is on the other port");
    assert_eq!(r.scope(BT, &[]).flags, ls::RUNNING);
    assert_eq!(r.scope(BT, &[ls::STOP]).flags, ls::RUNNING, "nor can it stop it");
    assert!(r.on_scope());
    r.scope(CABLE, &[ls::STOP]);
    assert!(r.scope(BT, &start(0, 0, 0)).flags & ls::YOURS != 0);
}

/// LINK-84.4, MODE-3: the lease is the App's own: the sweep keeps one renewal, however often the head asks.
#[test]
fn the_lease_is_the_screens() {
    let mut r = rig();
    r.scope(CABLE, &start(0, 0, 0));
    r.cmds.clear();
    for _ in 0..10 {
        r.pass(1000);
        r.scope(CABLE, &[]);
    }
    let n = r.cmds.iter().filter(|c| matches!(c, RadioCmd::Lease)).count();
    assert!((15..=25).contains(&n), "about two a second: {n}");
    r.scope(CABLE, &[ls::STOP]);
    r.cmds.clear();
    r.pass(3000);
    assert!(!r.cmds.iter().any(|c| matches!(c, RadioCmd::Lease)), "no mode, no lease");
}
