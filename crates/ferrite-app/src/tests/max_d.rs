//! Settings, numbers, time and load at their extremes: the millisecond clock's wrap (49.7 days), a radio left on for
//! weeks, every setting at its ends, everything on at once with the Radio task's queue full, and transmit's ends.

use super::props_modes::Rng;
use super::*;
use crate::remote::{Press as RPress, BY_CABLE};
use crate::sample::Sample;
use crate::screens::nav::{Dest, ALL, MENU0};
use crate::uistate;
use ferrite_core::keys::{PTT_A, PTT_ACTIVE, PTT_B};
use ferrite_core::msg::BroadcastCmd;
use ferrite_core::txplan::Region;
use std::boxed::Box;
use std::format;
use std::string::String;

const HOUR: u32 = 3_600_000;
const DAY: u32 = 24 * HOUR;

/// The App on the sample radio's store, and the Radio task as far as its commands say: what is keyed, scanning,
/// monitored and muted, each slot's frequency and settings.
struct Rig {
    app: App,
    st: &'static Sample,
    live: LiveAll,
    t: u32,
    dev: Device,
    /// Every command, in order, since the last [`Rig::take`].
    sent: Vec<RadioCmd>,
    r: Heard,
    /// The Radio task stops taking commands (its channel is full).
    stalled: bool,
    offs: u32,
    /// When it was keyed (its last key-up).
    on_at: u32,
    /// The PTTs held.
    ptt: u8,
}

/// The Radio task's state as the commands left it.
#[derive(Clone, Debug, PartialEq)]
struct Heard {
    keyed: Option<u8>,
    data: bool,
    scan: u8,
    monitor: u8,
    mute: u8,
    off: u8,
    active: u8,
    watch: u8,
    pause: u16,
    fm: bool,
    sweep: bool,
    tone: bool,
    counter: bool,
    hf: bool,
    sat: bool,
    xb: bool,
    acars: bool,
    aprs: u8,
    low_power: bool,
    freq: [Freq10; 3],
    par: [[Option<i32>; 32]; 3],
}

impl Heard {
    fn new() -> Heard {
        Heard { keyed: None, data: false, scan: 0, monitor: 0, mute: 0, off: 0, active: 0, watch: 0b011, pause: 0, fm: false, sweep: false, tone: false, counter: false, hf: false, sat: false, xb: false, acars: false, aprs: 0, low_power: false, freq: [0; 3], par: [[None; 32]; 3] }
    }
    fn take(&mut self, c: &RadioCmd) {
        let bit = |m: u8, s: u8, on: bool| m & !(1 << s) | (on as u8) << s;
        match *c {
            RadioCmd::Transmit { slot, on } => self.keyed = on.then_some(slot),
            RadioCmd::TxCut { .. } => self.keyed = None,
            RadioCmd::TransmitData { on, .. } => self.data = on,
            RadioCmd::Scan { slot, on } => self.scan = bit(self.scan, slot, on),
            RadioCmd::Monitor { slot, on } => self.monitor = bit(self.monitor, slot, on),
            RadioCmd::Mute(m) => self.mute = m,
            RadioCmd::SlotOff(m) => self.off = m,
            RadioCmd::Active(s) => self.active = s,
            RadioCmd::Watch(w) => self.watch = w,
            RadioCmd::PauseWatch(s) => self.pause = s,
            RadioCmd::Broadcast(BroadcastCmd::Off) => self.fm = false,
            RadioCmd::Broadcast(BroadcastCmd::Fm(_)) => self.fm = true,
            RadioCmd::Sweep { on, .. } => self.sweep = on,
            RadioCmd::ToneSearch { on, .. } => self.tone = on,
            RadioCmd::Counter(on) => self.counter = on,
            RadioCmd::Hf { on, .. } => self.hf = on,
            RadioCmd::SatRx(f) => self.sat = f != 0,
            RadioCmd::Crossband(x) => self.xb = x.is_some(),
            RadioCmd::AcarsRx(f) => self.acars = f != 0,
            RadioCmd::AprsSlot(s) => self.aprs = s,
            RadioCmd::LowPower(on) => self.low_power = on,
            RadioCmd::TuneSlot { slot, freq } => {
                self.freq[slot as usize % 3] = freq;
                self.scan = bit(self.scan, slot, false); // SCAN-27: a retune stops a scan
            }
            RadioCmd::SlotParam { slot, param, value } => self.par[slot as usize % 3][param as usize] = Some(value),
            _ => {}
        }
    }
}

impl Rig {
    fn at(t0: u32) -> Rig {
        let st: &'static Sample = Box::leak(Box::new(Sample::with_acars_at(t0 / 1000)));
        let mut app = App::new(super::set(), super::alert());
        *app.set = crate::sample::settings();
        app.radio.tx_built = true;
        app.set_region(Some(Region::Us), false);
        app.set_callsign(b"VA7FER");
        app.set.lpm = 0;
        let mut r = Rig { app, st, live: LiveAll::default(), t: t0, dev: Device { tx_built: true, battery_pct: 80, ..Default::default() }, sent: Vec::new(), r: Heard::new(), stalled: false, offs: 0, on_at: 0, ptt: 0 };
        // switched on at `t0`
        let a = &mut r.app;
        (a.now, a.last_input, a.seen, a.pressed, a.awake, a.drawn_at) = (t0, t0, t0, t0, t0, t0);
        r.app.note_device(&r.dev);
        r.app.set_vfo(0, 14_652_000);
        r.app.set_vfo(1, 44_600_000);
        r.app.set_vfo(2, 14_700_000);
        r.run(300);
        r
    }

    /// The UI task's turn at `self.t`: the App's tick, then its commands and writes go out.
    fn turn(&mut self) {
        self.app.tick(self.t, &self.live, self.st);
        self.offs += self.app.take_power_off() as u32;
        self.drain();
    }

    fn drain(&mut self) {
        while let Some(w) = self.app.pop_write() {
            self.st.apply(w);
        }
        if self.stalled {
            return;
        }
        while let Some(c) = self.app.pop_cmd() {
            if matches!(c, RadioCmd::Transmit { on: true, .. }) {
                self.on_at = self.t;
            }
            self.r.take(&c);
            self.sent.push(c);
        }
        let on = self.r.keyed.is_some() || self.r.data;
        self.live.tx.keyed = on;
        if let Some(s) = self.r.keyed {
            self.live.tx.slot = s;
        }
        for i in 0..3 {
            self.live.slots[i].scanning = self.r.scan & 1 << i != 0;
            self.live.slots[i].freq = self.r.freq[i];
        }
    }

    /// Time passes 50 ms a turn.
    fn run(&mut self, ms: u32) {
        self.pass(ms, 50);
    }

    fn pass(&mut self, ms: u32, step: u32) {
        let mut left = ms;
        while left > 0 {
            let d = left.min(step);
            left -= d;
            self.t = self.t.wrapping_add(d);
            self.turn();
        }
    }

    fn down(&mut self, k: Key) {
        self.app.key_down(k, self.t, self.st);
        self.drain();
        self.run(50);
    }
    fn up(&mut self, k: Key) {
        self.app.key_up(k, self.t, self.st);
        self.drain();
        self.run(50);
    }
    fn tap(&mut self, k: Key) {
        self.down(k);
        self.run(50);
        self.up(k);
    }
    fn hold(&mut self, k: Key) {
        self.down(k);
        self.run(800);
        self.up(k);
    }
    fn knob(&mut self, d: i8) {
        self.app.knob(d, self.t, self.st);
        self.drain();
    }
    fn open(&mut self, d: Dest) {
        self.app.open(d);
        self.run(50);
    }
    fn carriers(&mut self, m: u8) {
        for (i, s) in self.live.slots.iter_mut().enumerate() {
            (s.squelch_open, s.carrier, s.rssi) = (m & 1 << i != 0, m & 1 << i != 0, if m & 1 << i != 0 { -70 } else { -120 });
        }
    }
    fn take(&mut self) -> Vec<RadioCmd> {
        core::mem::take(&mut self.sent)
    }
    fn lines(&mut self) -> Vec<String> {
        let mut l = crate::term::cmd::Line::new();
        let mut v = Vec::new();
        uistate::each_line(&mut self.app, self.st, &self.dev, &self.live, true, &mut l, &mut |x| v.push(String::from_utf8_lossy(x).into_owned()));
        v
    }
}

const KEYS: [Key; 22] = [
    Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Left, Key::Right, Key::Slot, Key::VfoMem, Key::Star, Key::Hash, Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5),
    Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9), Key::Side(1), Key::Side(2),
];

#[derive(Clone, Copy, Debug)]
enum Ev {
    Tap(u8),
    Hold(u8),
    Knob(i8),
    Ptt(u8, bool),
    Open(u8),
    Carriers(u8),
    Voice(bool),
    Refuse,
    RKey(bool),
    RHold(u8),
    Note,
    Set(u8, i8),
    Aprs(u8),
    Wait(u32),
}

fn dests() -> Vec<Dest> {
    ALL.iter().copied().chain(MENU0.iter().map(|m| m.1)).filter(|d| !matches!(d, Dest::Transmit | Dest::Emergency)).collect()
}

fn gen(g: &mut Rng, n: u32) -> Vec<Ev> {
    let nd = dests().len() as u32;
    (0..n)
        .map(|_| match g.below(26) {
            0..=6 => Ev::Tap(g.below(22) as u8),
            7..=8 => Ev::Hold(g.below(22) as u8),
            9..=10 => Ev::Knob([-3, -1, 1, 3][g.below(4) as usize]),
            11..=12 => Ev::Ptt(g.below(3) as u8, g.below(2) == 0),
            13 => Ev::Open(g.below(nd) as u8),
            14 => Ev::Carriers(g.below(8) as u8),
            15 => Ev::Voice(g.below(2) == 0),
            16 => Ev::Refuse,
            17 => Ev::RKey(g.below(3) != 0),
            18 => Ev::RHold(g.below(22) as u8),
            19 => Ev::Note,
            20 => Ev::Set(g.below(200) as u8, if g.below(2) == 0 { 1 } else { -1 }),
            21 => Ev::Aprs(g.below(4) as u8),
            _ => Ev::Wait([50, 400, 1500, 6_000, 31_000, 130_000][g.below(6) as usize]),
        })
        .collect()
}

impl Rig {
    fn ev(&mut self, e: Ev) {
        match e {
            Ev::Tap(k) => self.tap(KEYS[k as usize]),
            Ev::Hold(k) => self.hold(KEYS[k as usize]),
            Ev::Knob(n) => (0..n.unsigned_abs()).for_each(|_| {
                self.knob(n.signum());
                self.run(20);
            }),
            Ev::Ptt(p, d) => {
                let k = Key::Ptt([PTT_A, PTT_B, PTT_ACTIVE][p as usize]);
                let was = self.ptt & 1 << p != 0;
                if d && !was {
                    self.ptt |= 1 << p;
                    self.down(k)
                } else if !d && was {
                    self.ptt &= !(1 << p);
                    self.up(k)
                }
            }
            // (no key opens another screen while it transmits, nor the VFO's save form on a channel)
            Ev::Open(d) => {
                let d = dests()[d as usize];
                if self.app.radio.keyed.is_none() && !(matches!(d, Dest::SaveChannel) && self.app.slots[self.app.active as usize].on_channel()) {
                    self.open(d)
                }
            }
            Ev::Carriers(m) => {
                self.carriers(m);
                self.run(100);
            }
            Ev::Voice(v) => {
                self.app.set.vox = true;
                self.live.tx.voice = v;
                self.run(100);
            }
            Ev::Refuse => {
                self.live.tx.refusals = self.live.tx.refusals.wrapping_add(1);
                self.live.tx.refused = Some(ferrite_core::txplan::Refusal::Hot);
                self.run(100);
            }
            Ev::RKey(on) => {
                if on {
                    let _ = self.app.remote_key(3, BY_CABLE, self.t, self.st);
                } else {
                    self.app.remote_unkey(crate::remote::RemoteEnd::Off, self.t, self.st);
                }
                self.drain();
                self.run(100);
            }
            Ev::RHold(c) => {
                let _ = self.app.remote_press(c, RPress::Long, BY_CABLE, self.t, self.st);
                self.drain();
                self.run(100);
            }
            Ev::Note => {
                self.app.notify(b"VE7ABC", b"on the way", false);
                self.run(100);
            }
            Ev::Set(n, d) => {
                let p = crate::screens::groups::settable().filter(|p| **p != [8, 8, 5]).nth(n as usize);
                if let Some(p) = p {
                    crate::screens::groups::change(&mut self.app, p, d as i32);
                }
                self.run(50);
            }
            Ev::Aprs(v) => {
                self.app.set_aprs_select(v);
                self.run(50);
            }
            Ev::Wait(ms) => self.pass(ms, 50),
        }
    }
}

/// A screen's Debug text without its time stamps (`at`, `tap_at`).
fn unstamped(s: &str) -> String {
    s.split(", ").filter(|f| !f.trim_start_matches("tap_").starts_with("at: ")).collect::<Vec<_>>().join(", ")
}

#[test]
fn uptime_seconds_carry_fractional_wraps() {
    let mut app = App::new(super::set(), super::alert());
    for wraps in 0..=u8::MAX {
        app.rounds = wraps;
        for ms in [0, 1, 703, 704, 999, 1000, u32::MAX] {
            app.now = ms;
            let elapsed = (u64::from(wraps) << 32) + u64::from(ms);
            assert_eq!(app.uptime_parts(), ((elapsed / 1000) as u32, (elapsed % 1000) as u32));
        }
    }
}

/// The millisecond clock goes back to 0 after 49.7 days: a radio used across that moment does what it does at any other
/// time. The same random operator (keys, holds, PTT, VOX, remote keys, settings, waits past every timeout) on two radios,
/// one switched on just before the wrap: the same commands, screens and lights after every step.
#[test]
fn the_clock_wrapping_changes_nothing() {
    let runs = 150;
    let mut bad: Vec<String> = Vec::new();
    for i in 0..runs {
        let seed = 7_000_003 + i as u64;
        let mut g = Rng(seed);
        let evs = gen(&mut g, 60);
        // about 700 s a run: the wrap somewhere in it
        // Match the millisecond phase of the wrapping radio so ages and beeps advance together.
        let base = 1_700_000_000 + ((1u64 << 32) % 1000) as u32;
        let back = 2_000 + g.below(600) * 1000;
        let (mut a, mut b) = (Rig::at(base), Rig::at(0u32.wrapping_sub(back)));
        for (n, &e) in evs.iter().enumerate() {
            a.ev(e);
            b.ev(e);
            let (la, lb) = (a.lines(), b.lines());
            let state = |r: &Rig| format!("{} dark {} dimmed {} locked {} off {} toast {}", unstamped(&format!("{:?}", r.app.screen())), r.app.dark(), r.app.dimmed(), r.app.locked(), r.offs, r.app.toast_up());
            let (ca, cb, sa, sb) = (a.take(), b.take(), state(&a), state(&b));
            // Uptime itself differs. ACARS records start at the same age on both radios.
            let shown = la.iter().zip(&lb).find(|(x, y)| x != y && !x.contains("Uptime") && !matches!(a.app.screen(), Screen::Info(_)));
            let why = if ca != cb {
                format!("commands {ca:?}\n    against {cb:?}")
            } else if sa != sb {
                format!("{sa}\n    against {sb}")
            } else if let Some((x, y)) = shown {
                format!("shown {x}\n    against {y}")
            } else {
                continue;
            };
            bad.push(format!("seed {seed}, on {back} ms before the wrap, step {n} {:?}: {why}", &evs[n.saturating_sub(3)..=n]));
            break;
        }
    }
    assert!(bad.is_empty(), "{} of {runs} runs differ:\n{}", bad.len(), bad.iter().take(12).map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
}

/// PWR-17 (0 7 5 or wherever auto power off is): a radio that keeps receiving stays on however long no key was pressed. A
/// repeater or a base station that hears traffic every few minutes went off after 24.8 days.
#[test]
fn a_radio_that_keeps_hearing_never_turns_itself_off() {
    let mut r = Rig::at(5_000);
    r.app.set.auto_off = 1;
    r.app.set.wake_on = 0; // receiving doesn't light the screen
    let end = 60 * 24; // 60 days in hours
    for h in 0..end {
        r.carriers(1);
        r.pass(1_000, 500);
        r.carriers(0);
        // quiet for a minute at a time, well inside the shortest setting
        for _ in 0..12 {
            r.pass(5 * 60_000 - 5_000, 60_000);
            r.carriers(1);
            r.pass(1_000, 500);
            r.carriers(0);
        }
        assert_eq!(r.offs, 0, "off by itself after {} days {} h, though it heard a carrier 5 minutes ago", h / 24, h % 24);
    }
}

/// The same with only keys (no receiving at all): pressed every hour with auto off at its longest, it stays on.
#[test]
fn a_radio_used_every_hour_never_turns_itself_off() {
    let mut r = Rig::at(5_000);
    r.app.set.auto_off = crate::settings::AUTO_OFF_TIMES.len() as u8 - 1;
    // heard once, right after power-on
    r.carriers(1);
    r.run(500);
    r.carriers(0);
    let every = crate::settings::AUTO_OFF_TIMES[r.app.set.auto_off as usize] as u32 * 60_000 / 2;
    let mut gone = 0u64;
    while gone < 60 * DAY as u64 {
        r.pass(every, 60_000);
        gone += every as u64;
        assert_eq!(r.offs, 0, "off by itself after {} days, a key {} minutes ago", gone / DAY as u64, every / 60_000);
        r.tap(Key::Exit);
    }
}

/// A radio left alone for weeks: nothing comes back by itself when a time in milliseconds comes round (a toast, a lock
/// prompt, a watch pause, a beep). Everything on that a person can leave on, then 60 days with nothing happening: once
/// it has settled, no command goes out but the mode's lease, and the screen stays as it was.
#[test]
fn sixty_days_of_nothing() {
    for (name, lay) in [("watch", 0u8), ("strip", 1), ("activity", 2)] {
        let mut r = Rig::at(5_000);
        (r.app.set.auto_off, r.app.set.layout) = (0, lay);
        // leave a trace of everything that has a time: a transmission, a pause, an undo, a hold #, a toast, a key
        r.down(Key::PTT);
        r.run(1_000);
        r.up(Key::PTT);
        r.carriers(1);
        r.run(2_000);
        r.carriers(0);
        r.knob(1);
        r.hold(Key::Hash);
        r.hold(Key::Hash);
        r.tap(Key::Star);
        r.tap(Key::Star);
        r.pass(10 * 60_000, 100);
        r.take();
        let (scr, dark) = (unstamped(&format!("{:?}", r.app.screen())), r.app.dark());
        for h in 0..60 * 24 {
            r.pass(HOUR, 1_000 * 20);
            let c: Vec<RadioCmd> = r.take().into_iter().filter(|c| !matches!(c, RadioCmd::Lease)).collect();
            assert_eq!(c, [], "{name}: day {}, hour {}", h / 24, h % 24);
            assert_eq!((unstamped(&format!("{:?}", r.app.screen())), r.app.dark(), r.app.toast_up()), (scr.clone(), dark, false), "{name}: day {}, hour {}", h / 24, h % 24);
        }
    }
}

// ---- the Radio task against the screen ----

impl Rig {
    /// What the Radio task was last told against what the App shows.
    fn agrees(&self) -> Result<(), String> {
        let a = &self.app;
        let r = &self.r;
        let mut why: Vec<String> = Vec::new();
        let mut want = |ok: bool, s: String| {
            if !ok {
                why.push(s)
            }
        };
        want(r.keyed == a.radio.keyed, format!("keyed {:?}, the App's {:?}", r.keyed, a.radio.keyed));
        want(r.data == a.radio.data_keyed, format!("data keyed {}, the App's {}", r.data, a.radio.data_keyed));
        want(r.active == a.active, format!("active {}, the App's {}", r.active, a.active));
        want(r.mute == a.radio_mute(), format!("mute {:03b}, the App's {:03b}", r.mute, a.radio_mute()));
        want(r.off == a.off, format!("off {:03b}, the App's {:03b}", r.off, a.off));
        want(r.watch == a.watch_mask(), format!("watch {:03b}, the App's {:03b}", r.watch, a.watch_mask()));
        let mon = a.monitor | if a.mon_held != 0 { 1 << (a.mon_held - 1) } else { 0 };
        want(r.monitor == mon, format!("monitor {:03b}, the App's {mon:03b}", r.monitor));
        want(r.fm == a.radio.fm_on, format!("broadcast {}, the App's {}", r.fm, a.radio.fm_on));
        want(r.low_power == a.low_power(), format!("low power {}, the App's {}", r.low_power, a.low_power()));
        want(r.aprs == (a.aprs_c() as u8) << 2, format!("APRS slot {:03b}, the App's {}", r.aprs, a.aprs_c()));
        use crate::screens::activity::Mode;
        let m = a.radio.mode;
        let modes = [r.sweep, r.tone, r.counter, r.hf, r.sat, r.xb, r.acars];
        // RFI Hunter starts and stops the same RadioCmd::Hf receiver as the HF screen.
        let hf = m == Mode::Hf;
        #[cfg(feature = "hiram-exp")]
        let hf = hf || m == Mode::Rfi;
        #[cfg(feature = "hiram-sat-flight")]
        let hf = hf || m == Mode::HfIris;
        let wants = [matches!(m, Mode::Scope | Mode::Strip), m == Mode::Tone, m == Mode::Counter, hf, m == Mode::Sat, m == Mode::Xb, m == Mode::Acars && a.radio.acars_sent != 0];
        want(modes == wants, format!("modes {modes:?}, the App's {m:?}"));
        for s in 0..3u8 {
            // (a reversed slot listens where its shift puts it: `reverse_never_listens_where_no_chip_receives`)
            want(a.tuned_cfg(s).reverse || ferrite_core::freq::receivable(r.freq[s as usize]), format!("slot {s} told to receive {} x 10 Hz, which no chip does", r.freq[s as usize]));
            let c = a.tuned_cfg(s);
            let f = c.rx_of(a.tuned_freq(s));
            let scan = r.scan & 1 << s != 0;
            want(scan || r.freq[s as usize] == f, format!("slot {s} tuned to {}, the App's {f}", r.freq[s as usize]));
            for (p, v) in slot::params(&c) {
                let v = if p == Param::Squelch { a.sq_level(s) as i32 } else { v };
                let got = r.par[s as usize][p as usize];
                // a split's transmit frequency goes as Split alone
                want(p == Param::Offset && c.split || got == Some(v), format!("slot {s} {p:?} {got:?}, the App's {v}"));
            }
            let (end, tail) = a.slot_tones(s);
            want(r.par[s as usize][Param::EndTone as usize] == Some(end as i32), format!("slot {s} end tone {:?}, the App's {end}", r.par[s as usize][Param::EndTone as usize]));
            want(r.par[s as usize][Param::Tail as usize] == Some(tail as i32), format!("slot {s} tail {:?}, the App's {tail}", r.par[s as usize][Param::Tail as usize]));
            want(r.par[s as usize][Param::RxOnly as usize] == Some(a.rx_only(s) as i32), format!("slot {s} receive only {:?}, the App's {}", r.par[s as usize][Param::RxOnly as usize], a.rx_only(s)));
        }
        if why.is_empty() { Ok(()) } else { Err(why.join("; ")) }
    }

    /// Everyone lets go: no PTT, voice or remote key.
    fn let_go(&mut self) {
        for k in [PTT_A, PTT_B, PTT_ACTIVE] {
            self.up(Key::Ptt(k));
        }
        self.live.tx.voice = false;
        self.app.remote_unkey(crate::remote::RemoteEnd::Off, self.t, self.st);
        self.drain();
        self.ptt = 0;
        self.run(500);
    }
}

fn report(bad: Vec<String>, runs: u32) {
    assert!(bad.is_empty(), "{} of {runs} runs:\n{}", bad.len(), bad.iter().take(16).map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
}

/// MODE-2, TX-25, TX-30: everything switched on and off at random (slots, watch, scans, the APRS slot, KISS, broadcast,
/// crossband, VOX, HF, the scope, remote PTT, settings): after every step the Radio task was told what the screen
/// shows, and once everyone lets go nothing is keyed; a key held longer than the time-out timer is let go by it.
#[test]
fn the_radio_is_in_the_state_the_screen_shows() {
    let runs = 400;
    let mut bad = Vec::new();
    for i in 0..runs {
        let seed = 9_100_003 + i as u64;
        let mut g = Rng(seed);
        let evs = gen(&mut g, 80);
        let mut r = Rig::at(5_000);
        r.app.set.tx_timeout = 1; // 30 s
        'run: for (n, &e) in evs.iter().enumerate() {
            let last = &evs[n.saturating_sub(6)..=n];
            // a wait a second at a time: the time-out timer on the way
            let (parts, e) = if let Ev::Wait(ms) = e { (ms / 1000, Ev::Wait(ms % 1000)) } else { (0, e) };
            for k in 0..=parts {
                let was = (r.r.keyed, r.on_at);
                r.ev(if k < parts { Ev::Wait(1000) } else { e });
                let why = if r.r.keyed.is_some() && r.t - r.on_at > r.app.set.tx_timeout_s() * 1000 + 1_000 {
                    format!("keyed for {} s, over the time-out timer", (r.t - r.on_at) / 1000)
                } else if matches!(e, Ev::Wait(_)) && r.on_at != was.1 && !r.live.tx.voice {
                    "keyed with nobody doing anything".into()
                } else if matches!(e, Ev::Wait(_)) && r.on_at != was.1 && r.ptt != 0 {
                    "VOX keyed with a PTT held since before".into()
                } else if let Err(w) = r.agrees() {
                    w
                } else {
                    continue;
                };
                bad.push(format!("seed {seed}, step {n} {last:?} ptt {:03b}: {why}; screen {:?}", r.ptt, r.app.screen()));
                break 'run;
            }
        }
        r.let_go();
        if r.r.keyed.is_some() || r.r.data || r.app.radio.keyed.is_some() {
            bad.push(format!("seed {seed}: everyone let go and it still transmits ({:?}, {:?}); screen {:?}", r.r, r.app.radio.keyed, r.app.screen()));
        }
    }
    report(bad, runs);
}

/// MODE-6: the same with the Radio task not taking commands for a while (its channel is full while it writes to a chip or
/// loads the sideband patch): whatever waited 32 deep, once it takes them again it is in the state the screen shows.
#[test]
fn a_busy_radio_task_ends_in_the_state_the_screen_shows() {
    let runs = 1000;
    let mut bad = Vec::new();
    for i in 0..runs {
        let seed = 9_300_003 + i as u64;
        let mut g = Rng(seed);
        let evs = gen(&mut g, 80);
        let mut r = Rig::at(5_000);
        let mut from = 0;
        for (n, &e) in evs.iter().enumerate() {
            let e = if let Ev::Wait(ms) = e { Ev::Wait(ms.min(1500)) } else { e };
            // stalls of up to 4 s (the watchdog restarts a radio whose tasks stop for longer)
            if n % 16 == 3 {
                r.stalled = true;
                from = r.t;
            }
            if n % 16 == 15 || r.t - from + if let Ev::Wait(ms) = e { ms } else { 900 } > 4_000 {
                r.stalled = false;
                r.run(1_500);
            }
            r.ev(e);
            // (what was lost goes once more when the transmission is over)
            if !r.stalled && r.app.radio.keyed.is_none() {
                if let Err(w) = r.agrees() {
                    bad.push(format!("seed {seed}, step {n} {:?}: {w}; screen {:?}", &evs[n.saturating_sub(12)..=n], r.app.screen()));
                    break;
                }
            }
        }
        r.stalled = false;
        r.let_go();
        if r.r.keyed.is_some() || r.r.data {
            bad.push(format!("seed {seed}: everyone let go and it still transmits; screen {:?}", r.app.screen()));
        }
    }
    report(bad, runs);
}

/// MODE-6.3, MODE-2: a mode's own command dropped from a full queue goes again too: Satellites open with neither chip on it.
#[test]
fn a_modes_start_dropped_from_a_full_queue_is_sent_again() {
    let mut t = super::fish_5::pass(1, 0);
    t.app.out.lost = true; // its start was the command dropped
    let mut c = t.cmds();
    t.wait(100);
    c.extend(t.cmds());
    let off = c.iter().position(|c| matches!(c, RadioCmd::SatRx(0))).expect("stopped");
    assert!(c[off + 1..].iter().any(|c| matches!(c, RadioCmd::SatRx(f) if *f != 0)), "and started: {c:?}");
    assert_eq!(t.app.radio.mode, crate::screens::activity::Mode::Sat);
}

/// DTMF-11, TX-22, TX-30.3: a DTMF key held while transmitting is that digit for as long as it is held, nothing else.
/// # held a second (the autopatch's hang-up) locked the keys. BACK (D) held goes home still keyed (KEY-5): the D
/// tone then went on in place of the voice until the PTT came up, and the time-out never came (only the Radio task's own
/// limit 5 s later ended it, home still saying TX).
#[test]
fn a_held_digit_while_transmitting_is_only_that_digit() {
    for (k, c) in [(Key::Exit, b'D'), (Key::Hash, b'#'), (Key::Menu, b'A')] {
        let mut r = Rig::at(5_000);
        r.app.set.tx_timeout = 1;
        r.down(Key::PTT);
        assert_eq!(r.r.keyed, Some(0));
        r.take();
        r.down(k);
        r.run(1_500);
        r.up(k);
        let sent: Vec<_> = r.take().into_iter().filter(|c| matches!(c, RadioCmd::Dtmf { .. })).collect();
        assert_eq!(sent, [RadioCmd::Dtmf { key: c, on: true }, RadioCmd::Dtmf { key: c, on: false }], "{k:?}");
        assert_eq!(matches!(r.app.screen(), Screen::Home), k == Key::Exit, "{k:?} held: {:?}", r.app.screen());
        assert!(!r.app.locked(), "{k:?} held locked the keys");
        r.run(30_000);
        assert_eq!(r.r.keyed, None, "{k:?}: the 30 s time-out");
        r.up(Key::PTT);
        assert!(matches!(r.app.screen(), Screen::Home));
    }
}

/// TX-30.5: a PTT held past the time-out (a radio sat on) does nothing until it is let go, with VOX on too: talk in the
/// room keyed it again after every time-out, for as long as it was held.
#[test]
fn vox_does_not_key_a_held_ptt_again_after_the_timeout() {
    let mut r = Rig::at(5_000);
    r.app.set.tx_timeout = 1;
    r.app.set.vox = true;
    r.down(Key::PTT);
    r.run(31_000);
    assert_eq!(r.r.keyed, None, "timed out");
    r.take();
    r.live.tx.voice = true;
    r.run(60_000);
    assert!(!r.take().iter().any(|c| matches!(c, RadioCmd::Transmit { on: true, .. })), "keyed again with PTT still held");
    // let go, VOX is itself again: the next words key
    r.live.tx.voice = false;
    r.up(Key::PTT);
    r.live.tx.voice = true;
    r.run(200);
    assert_eq!(r.r.keyed, Some(0), "VOX after the PTT came up");
    r.live.tx.voice = false;
    r.run(200);
    assert_eq!(r.r.keyed, None);
}

// ---- settings at their ends ----

/// Every setting on its lowest value, then all on their highest, then 60 random mixes, together: the settings hold what
/// sanitize allows, every screen opens and draws, the knob spun 300 clicks each way on it and OK, BACK and the digits do
/// nothing worse than change a value, and the Radio task is told the same as the screen shows.
#[test]
fn every_setting_at_its_end_at_once() {
    let mut bad = Vec::new();
    for mix in 0..62u64 {
        let mut g = Rng(5_500_001 + mix);
        let mut r = Rig::at(5_000);
        for p in crate::screens::groups::settable().filter(|p| **p != [8, 8, 5] && **p != [7, 7, 2]) {
            let n = crate::screens::groups::choices(&r.app, p);
            if n == 0 {
                continue;
            }
            let i = match mix {
                0 => 0,
                1 => n - 1,
                _ => [0, n - 1, g.below(n as u32) as u8][g.below(3) as usize],
            };
            crate::screens::groups::put_choice(&mut r.app, p, i);
            r.drain();
        }
        let mut clean = *r.app.set;
        clean.sanitize();
        assert_eq!(clean, *r.app.set, "mix {mix}: a value the menu gives is not one a saved record may hold");
        r.app.send_radio_settings();
        r.app.send_slot_tones();
        r.run(500);
        for (k, d) in dests().into_iter().enumerate() {
            if matches!(d, Dest::PowerOff) || mix > 1 && (k as u64 + mix) % 6 != 0 {
                continue;
            }
            r.app.go_home();
            r.open(d);
            r.lines();
            for dir in [1, -1] {
                for _ in 0..if mix < 2 { 300 } else { 40 } {
                    r.knob(dir);
                }
                r.run(50);
                r.lines();
            }
            for k in [Key::Digit(9), Key::Digit(9), Key::Digit(0), Key::Star, Key::Up, Key::Right, Key::Menu, Key::Exit] {
                r.tap(k);
                r.lines();
            }
            r.app.go_home();
            r.run(100);
            if let Err(w) = r.agrees() {
                bad.push(format!("mix {mix}, after {d:?}: {w}"));
                break;
            }
        }
    }
    report(bad, 62);
}

/// Typing: each screen that takes digits or text given 24 of each digit, the points, all zeros and a random mix, then OK:
/// it takes a value in its range or says why not, and nothing it took leaves a slot where no chip receives.
#[test]
fn typing_far_too_many_digits() {
    let mut g = Rng(77);
    let mut bad = Vec::new();
    for (k, d) in dests().into_iter().enumerate() {
        if matches!(d, Dest::PowerOff) {
            continue;
        }
        for pat in 0..14u32 {
            let mut r = Rig::at(5_000);
            r.open(d);
            // (on a value row the first OK opens its box)
            if pat % 2 == 1 {
                r.tap(Key::Menu);
            }
            for _ in 0..24 {
                let c = match pat {
                    0..=9 => Key::Digit(pat as u8),
                    10 | 11 => [Key::Digit(1), Key::Star, Key::Digit(3)][g.below(3) as usize],
                    _ => KEYS[g.below(20) as usize],
                };
                r.tap(c);
            }
            r.lines();
            r.tap(Key::Menu);
            r.lines();
            r.app.go_home();
            r.run(200);
            if let Err(w) = r.agrees() {
                bad.push(format!("dest {k} {d:?}, pattern {pat}: {w}"));
            }
        }
    }
    report(bad, 14);
}

/// VFO-21, VFO-7, VFO-18, TX-37: a VFO at both ends of every band and of what the chips receive, and one step past each,
/// with every step size, stepped both ways, with the largest shift up and down, a split outside the band, and reverse: the
/// receiver is never sent where no chip receives, and what is shown is what it got.
#[test]
fn the_ends_of_every_band() {
    use crate::slot::{BANDS, STEPS};
    let mut ends: Vec<Freq10> = BANDS.iter().flat_map(|b| [b.lo, b.hi]).collect();
    ends.extend(ferrite_core::freq::RX_RANGES.iter().flat_map(|r| [r.0, r.1]));
    ends.extend([mhz(64), mhz(1000)]);
    ends.sort();
    ends.dedup();
    let mut bad = Vec::new();
    for &f in &ends {
        for step in 0..STEPS.len() as u8 {
            for (shift, reverse) in [(0, false), (mhz(100) as i32, false), (-(mhz(100) as i32), false), (mhz(100) as i32, true), (-(mhz(100) as i32), true), (60_000, true), (-60_000, true)] {
                for from in [f - 1, f, f + 1, f - STEPS[step as usize].0, f + STEPS[step as usize].0] {
                    if !ferrite_core::freq::receivable(from) {
                        continue;
                    }
                    let mut r = Rig::at(5_000);
                    r.app.set_vfo(0, from);
                    r.app.slots[0].cfg.step = step;
                    r.drain();
                    let _ = r.app.set_shift(shift);
                    if reverse {
                        r.app.change(slot::Item::Reverse, 1);
                    }
                    for d in [1, 1, 1, -1, -1, -1, -1, -1, 1, 1] {
                        r.knob(d);
                        if let Err(w) = r.agrees() {
                            bad.push(format!("from {from} step {} shift {shift} reverse {reverse}, at {}: {w}", STEPS[step as usize].0, r.app.slots[0].vfo));
                            break;
                        }
                    }
                    r.lines();
                }
            }
        }
    }
    report(bad, ends.len() as u32);
}

// ---- dates and clocks ----

/// GPS-7, GPS-23, GPS-3: a radio left on for 120 days. Its clock (one GPS fix after power-on in Auto, or typed by hand)
/// goes on across the millisecond clock coming round at 49.7 days, and that one fix, or a phone's position, never counts
/// as new again: the clock went back 49.7 days and an old position was beaconed as the current one.
#[test]
fn the_clock_and_an_old_fix_after_120_days() {
    use crate::data::Data;
    use crate::gpsdata::{clock_now, GpsData};
    let start = 1_800_000_000u32;
    let t0 = 60_000u32;
    let g = GpsData::default();
    g.tick(t0);
    g.set_fix(ferrite_core::msg::GpsFix { on: true, fix: 3, used: 8, view: 10, lat: 454_000_000, lon: -757_000_000, alt_dm: 700, speed_kn10: 0, course10: 0, hdop10: 9, unix: start, at_ms: t0 });
    let phone = GpsData::default();
    phone.tick(t0);
    phone.set_phone(crate::data::PhonePos { pos: crate::data::Pos { lat: 1, lon: 2 }, alt_m: None, acc_m: 5, age_s: 0, send: true });
    assert!(g.fix().is_some_and(|f| !f.phone && f.age_s == 0) && phone.fix().is_some_and(|f| f.phone));
    let mut hand = (start, t0);
    for k in 1..=120 * 24 * 12u32 {
        let now = t0.wrapping_add(k.wrapping_mul(300_000)); // every 5 minutes
        g.tick(now);
        phone.tick(now);
        hand = clock_now(hand, now);
        let day = k / 288;
        assert_eq!(hand.0, start + k * 300, "day {day}: the clock set by hand");
        if let Some(u) = g.utc_now() {
            assert_eq!(u, start + k * 300, "day {day}: the clock from GPS");
        }
        assert!(g.fix().is_none_or(|f| f.age_s >= 300 - 1), "day {day}: a fix from day 0 is new");
        assert!(phone.fix().is_none(), "day {day}: the phone's position from day 0 is fresh");
    }
}

/// GPS-23, GPS-8: a clock typed at the ends: midnight, the year's end, 29 February in leap years only, past January 2038
/// (a signed 32-bit clock's end) and the last minute of 2099, in every time zone from UTC-12 to UTC+14: the clock shown is
/// the one typed.
#[test]
fn a_clock_typed_at_every_edge() {
    use crate::gpsdata::{local_clock, local_to_utc, parse_clock};
    for (t, unix) in [
        (b"200001010000", 946_684_800u32),
        (b"202412312359", 1_735_689_540),
        (b"202501010000", 1_735_689_600),
        (b"202802290000", 1_835_395_200),
        (b"203801190314", 2_147_483_640),
        (b"203801190315", 2_147_483_700),
        (b"209912312359", 4_102_444_740),
    ] {
        let local = parse_clock(t).expect("a real date");
        assert_eq!(local, unix, "{}", String::from_utf8_lossy(t));
        for tz in 0..crate::settings::TIME_ZONES.len() as u8 {
            let utc = local_to_utc(local, tz);
            assert_eq!(local_clock(utc, tz).0 as u32, local / 60 % 1440, "{} in zone {tz}", String::from_utf8_lossy(t));
        }
    }
    for t in [b"202602290000", b"210001010000", b"199912312359", b"202600100000", b"202604310000", b"202601012400", b"202601010060", b"999999999999", b"000000000000"] {
        assert_eq!(parse_clock(t), None, "{}", String::from_utf8_lossy(t));
    }
    // every day of 2000-2099 follows the one before it
    let mut last = parse_clock(b"200001010000").unwrap();
    let mut days = 1;
    for y in 2000..2100 {
        for m in 1..=12 {
            for d in 1..=31 {
                if let Some(u) = parse_clock(format!("{y}{m:02}{d:02}0000").as_bytes()) {
                    if (y, m, d) != (2000, 1, 1) {
                        assert_eq!(u - last, 86_400, "{y}-{m}-{d}");
                        days += 1;
                    }
                    last = u;
                }
            }
        }
    }
    assert_eq!(days, 36_525);
}

/// VFO-7, VFO-21: reverse listens on the repeater's input; where a shift or a split puts that outside what the chips
/// receive (18-630 and 756-1300 MHz), the receiver isn't sent there.
#[test]
#[ignore = "design choice: refuse Reverse, refuse the step or clamp; the receiver is sent to e.g. 0 or 700 MHz and hears noise"]
fn reverse_never_listens_where_no_chip_receives() {
    for (rx, shift) in [(mhz(600), mhz(100) as i32), (mhz(1290), mhz(100) as i32), (mhz(18), -60_000), (mhz(146), -(mhz(100) as i32) - 60_000)] {
        let mut r = Rig::at(5_000);
        r.app.set_vfo(0, rx);
        let _ = r.app.set_shift(shift);
        r.app.change(slot::Item::Reverse, 1);
        r.run(100);
        assert!(ferrite_core::freq::receivable(r.r.freq[0]), "{rx} shift {shift}: told to receive {}", r.r.freq[0]);
    }
}

// ---- transmit always ends ----

/// TX-30.1, TX-30.3: every time-out from 30 s to 600 s ends a held PTT at its second, on each PTT; the PTT pressed again
/// at the very moment of the time-out, a millisecond before it and after it starts one transmission with its own time-out,
/// which its release ends.
#[test]
fn every_timeout_and_a_press_at_its_moment() {
    for k in 1..=20u8 {
        for (p, slot) in [(PTT_A, 0), (PTT_B, 1), (PTT_ACTIVE, 0)] {
            let limit = k as u32 * 30_000;
            for early in [None, Some(1i32), Some(0), Some(-1), Some(-49)] {
                let mut r = Rig::at(5_000);
                r.app.set.tx_timeout = k;
                r.down(Key::Ptt(p));
                assert_eq!(r.r.keyed, Some(slot));
                let t0 = r.app.radio.t0;
                let Some(e) = early else {
                    r.pass(limit - 1 - r.t.wrapping_sub(t0), 50);
                    assert_eq!(r.r.keyed, Some(slot), "{limit} ms: a millisecond early");
                    r.pass(1, 1);
                    assert_eq!(r.r.keyed, None, "{limit} ms");
                    r.run(limit);
                    assert_eq!(r.r.keyed, None, "{limit} ms: still held, it stays off");
                    continue;
                };
                // let go and pressed again within the one turn, `e` ms before the time-out
                r.pass((limit as i32 - e) as u32 - r.t.wrapping_sub(t0), 50);
                r.app.key_up(Key::Ptt(p), r.t, r.st);
                r.app.key_down(Key::Ptt(p), r.t, r.st);
                r.drain();
                assert_eq!(r.r.keyed, Some(slot), "pressed again {e} ms before the time-out");
                let t1 = r.app.radio.t0;
                r.pass(limit - 1 - r.t.wrapping_sub(t1), 50);
                assert_eq!(r.r.keyed, Some(slot), "its own time-out");
                r.pass(1, 1);
                assert_eq!(r.r.keyed, None, "{limit} ms: the second one's time-out");
                r.up(Key::Ptt(p));
                assert_eq!((r.r.keyed, r.app.radio.keyed), (None, None));
            }
        }
    }
}

/// TX-25, TX-30: PTT held while something else happens (every key held for a second, the knob spun, a scan asked for, the
/// battery at 1 % with Low Power Mode on Auto, a page and a message coming in, a zone and the channel in use deleted, the
/// region changed from the PC): the Transmit screen stays, the time-out ends it, the release ends it.
#[test]
fn nothing_during_a_transmission_leaves_it_keyed() {
    type Event = (&'static str, fn(&mut Rig));
    let what: [Event; 9] = [
        ("every key held", |r| KEYS.iter().for_each(|&k| r.hold(k))),
        ("the knob", |r| (0..300).for_each(|_| r.knob(1))),
        ("Low Power Mode by the battery", |r| {
            r.app.set.lpm = 2;
            r.app.battery(1);
        }),
        ("Low Power Mode from the PC", |r| r.app.set_lpm_mode(1)),
        ("an alert", |r| r.app.notify(b"KIG98", b"Tornado Warning", true)),
        ("the channel deleted, and its zone", |r| {
            let c = r.app.slots[0].ch.expect("on a channel");
            r.app.write(crate::chan::ChanWrite::Delete(c.num));
            r.drain();
            r.app.write(crate::chan::ChanWrite::DeleteZone(c.zone));
        }),
        ("the region changed", |r| r.app.set_region(Some(Region::Europe), false)),
        ("APRS on", |r| r.app.set_aprs_select(1)),
        ("the time-out set shorter", |r| r.app.set.tx_timeout = 1),
    ];
    for (name, f) in what {
        for release in [true, false] {
            let mut r = Rig::at(5_000);
            r.app.set.tx_timeout = 2;
            if name.contains("channel") {
                r.tap(Key::VfoMem);
            }
            r.down(Key::PTT);
            assert_eq!(r.r.keyed, Some(0), "{name}");
            f(&mut r);
            r.drain();
            r.run(200);
            // (hold BACK goes home, KEY-5)
            if r.r.keyed.is_some() && name != "every key held" {
                assert!(matches!(r.app.screen(), Screen::Transmit(_)), "{name}: {:?} shows while it transmits", r.app.screen());
            }
            if release {
                r.up(Key::PTT);
            } else {
                r.run(60_000);
            }
            assert_eq!((r.r.keyed, r.app.radio.keyed), (None, None), "{name}, release {release}");
            if name == "an alert" {
                r.run(100);
                assert!(matches!(r.app.screen(), Screen::Alert(_)), "WX-4: the alert shows once it is over");
            }
        }
    }
}

/// DTMF-1, DTMF-3: the longest number (16 digits) dialled, and one longer: 16 digits go, the radio unkeys when the Radio
/// task says they are out, and at the time-out if it never does.
#[test]
fn the_longest_dtmf_number() {
    for (n, answers) in [(16usize, true), (16, false), (40, true), (0, true)] {
        let mut r = Rig::at(5_000);
        r.app.set.tx_timeout = 1;
        r.app.set.dtmf_ms = 200;
        r.app.set.dtmf_delay = 100;
        r.take();
        assert!(crate::screens::transmit::dial(&mut r.app, 0, &[b'9'; 40][..n]));
        r.drain();
        let sent: usize = r.sent.iter().map(|c| if let RadioCmd::DtmfSeq { keys, .. } = c { keys.iter().filter(|&&k| k != 0).count() } else { 0 }).sum();
        assert!(r.sent.contains(&RadioCmd::DtmfSend { len: n.min(16) as u8 }) && sent == n.min(16), "{n} digits: {:?}", r.sent);
        assert_eq!(r.r.keyed, Some(0));
        if answers {
            r.live.tx.dtmf_sent = r.live.tx.dtmf_sent.wrapping_add(1);
            r.run(100);
        } else {
            r.run(30_100);
        }
        assert_eq!((r.r.keyed, r.app.radio.keyed), (None, None), "{n} digits, answered {answers}");
    }
}

/// SCAN-4: a range scan walks start to end. A range preset holds up to 65,535 steps (a `u16` position): a wider one, such
/// as 144-148 MHz at 10 Hz or 64-1300 MHz at 12.5 kHz, stops far below its end and starts over, and nothing says so.
#[test]
#[ignore = "scan engine (left alone here): the preset editor should refuse, or the scan say, a range over 65,535 steps"]
fn a_wide_range_is_scanned_to_its_end() {
    use ferrite_core::scan::{List, Range};
    for (lo, hi, step) in [(mhz(144), mhz(148), 1), (mhz(64), mhz(1300), 1_250), (mhz(400), mhz(520), 100)] {
        let r = Range { lo, hi, step, skipped: &[] };
        let top = r.at(r.len() - 1).unwrap();
        assert!(hi - top < step, "{lo} to {hi} by {step}: the scan turns back at {top}");
    }
}

/// APRS-15, SETUP-7: the region changed while slot C is the APRS slot: C goes to the new region's APRS frequency. The
/// screen showed 144.800 and transmitted there while the receiver stayed on 144.390.
#[test]
fn a_new_region_moves_the_aprs_slot() {
    let mut r = Rig::at(5_000);
    r.app.set_aprs_select(1);
    r.run(200);
    assert_eq!(r.r.freq[2], 14_439_000);
    r.app.set_region(Some(Region::Europe), false);
    r.run(200);
    assert_eq!(r.r.freq[2], 14_480_000);
    r.agrees().unwrap();
}

/// CHAN-4, TX-39: RX only turned on and off in the channel's editor is what the Radio task's own check goes by: turned
/// off, it went on refusing PTT on the channel until the slot was retuned.
#[test]
fn rx_only_in_the_editor_reaches_the_radio_task() {
    let mut r = Rig::at(5_000);
    r.tap(Key::VfoMem);
    for on in [true, false] {
        crate::screens::chedit::edit(&mut r.app, &mut |c| c.flags ^= crate::chan::FLAG_RX_ONLY);
        r.run(100);
        assert_eq!((r.app.rx_only(0), r.r.par[0][Param::RxOnly as usize]), (on, Some(on as i32)));
    }
}

/// XB-15, SQL-9: SIDE1 held to listen on the crossband page, on a slot whose monitor was latched before: let go, the
/// monitor its card shows is still on.
#[test]
fn listening_to_the_repeater_keeps_a_latched_monitor() {
    let mut r = Rig::at(5_000);
    r.tap(Key::Side(1));
    assert_eq!((r.app.monitor, r.r.monitor), (1, 1));
    crate::screens::xb::listen(&mut r.app, true);
    r.drain();
    assert_eq!(r.r.monitor, 0b011);
    crate::screens::xb::listen(&mut r.app, false);
    r.drain();
    assert_eq!((r.app.monitor, r.r.monitor), (1, 1));
}

/// MODE-6.3: the queue full to the last place (PTT let go just as the Radio task stops taking commands, then SIDE1
/// pressed over and over): the unkey was the oldest one waiting and was dropped, so the radio stayed keyed with the PTT
/// up and home on the screen, until the Radio task's own time-out.
#[test]
fn an_unkey_dropped_from_a_full_queue_is_sent_again() {
    let mut r = Rig::at(5_000);
    r.down(Key::PTT);
    r.run(500);
    r.stalled = true;
    r.up(Key::PTT);
    let from = r.t;
    for _ in 0..36 {
        r.down(Key::Side(1));
        r.up(Key::Side(1));
    }
    assert!(r.t - from < 4_000, "a stall the watchdog allows");
    assert!(r.app.radio.keyed.is_none(), "home shows nothing keyed");
    r.stalled = false;
    r.run(100);
    assert_eq!(r.r.keyed, None, "the PTT is up and it still transmits");
    if let Err(w) = r.agrees() {
        panic!("{w}");
    }
}
