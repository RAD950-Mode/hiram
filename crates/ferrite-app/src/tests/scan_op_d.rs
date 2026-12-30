//! A random operator at a scanning radio (chapter 14): the real App (keys in, commands out) coupled to the real scan
//! engines ([`ChanScans`], [`Scan`], the watch, the hop, the path) in the order the Radio task runs them
//! (`firmware/src/tasks/radio/{tick,cmd,tune,mate}.rs`), with calls coming and going on random codeplugs. After every
//! step the rules a scan must keep are checked ([`World`]); a failure prints its seed and the shrunk sequence.
//! [`a_random_operator_scans`] runs a fixed set of seeds; `FERRITE_FUZZ_SCALE=N` and the ignored long run do more.

use super::props_modes::Rng;
use super::*;
use crate::chan::{channel, ChanWrite, Channel, ChannelStore, Name, ZoneId, FLAG_PRIORITY, FLAG_SKIP};
use crate::data::{Data, RangePreset, ZoneCfg};
use crate::slot::{SlotCfg, DEFAULT_CFG};
use ferrite_core::audioout;
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::msg::{self, Param, SLOTS};
use ferrite_core::path::{Cause, Path, Rx as PathRx, Sel, Steps};
use ferrite_core::scan::dual::{self, Read};
use ferrite_core::scan::{self, ChanScans, Check, Range, Scan, ScanOwn, Tone, Walk, QUIET_MS};
use ferrite_core::softsq::{chip_close_ms, ChipSq, ToneHold};
use ferrite_core::txplan::Region;
use ferrite_core::watch::{self, Cfg, Hop, Watch};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::format;
use std::string::String;
use std::vec::Vec;

/// A codeplug that can be written to (# sets a channel's Skip flag), its version moving with each write.
struct Plug {
    names: Vec<Vec<u8>>,
    cfgs: Vec<ZoneCfg>,
    ch: RefCell<Vec<Channel>>,
    idx: RefCell<Vec<Vec<usize>>>,
    ver: Cell<u32>,
    /// One range preset, for the tests that scan one.
    range: Option<RangePreset>,
}

impl Plug {
    fn new(names: &[&str], cfgs: Vec<ZoneCfg>, ch: Vec<Channel>) -> Plug {
        let p = Plug { names: names.iter().map(|n| n.as_bytes().to_vec()).collect(), cfgs, ch: RefCell::new(ch), idx: RefCell::default(), ver: Cell::new(1), range: None };
        p.index();
        p
    }
    fn index(&self) {
        let ch = self.ch.borrow();
        *self.idx.borrow_mut() = (0..self.names.len()).map(|z| (0..ch.len()).filter(|&i| ch[i].zone as usize == z).collect()).collect();
    }
    fn put(&self, c: Channel) {
        if let Some(x) = self.ch.borrow_mut().iter_mut().find(|x| x.num == c.num) {
            *x = c;
        }
        self.index();
        self.ver.set(self.ver.get() + 1);
    }
}

impl Data for Plug {
    fn version(&self) -> u32 {
        self.ver.get()
    }
    fn presets(&self) -> u8 {
        self.range.is_some() as u8
    }
    fn preset(&self, i: u8) -> Option<RangePreset> {
        self.range.filter(|_| i == 0)
    }
    fn zone_cfg(&self, z: ZoneId) -> ZoneCfg {
        self.cfgs.get(z as usize).copied().unwrap_or_default()
    }
}

impl ChannelStore for Plug {
    fn zones(&self) -> ZoneId {
        self.names.len() as ZoneId
    }
    fn zone_name(&self, z: ZoneId) -> Option<Name> {
        self.names.get(z as usize).map(|n| Name::from(n.as_slice()))
    }
    fn zone_len(&self, z: ZoneId) -> u16 {
        self.idx.borrow().get(z as usize).map_or(0, |v| v.len()) as u16
    }
    fn zone_at(&self, z: ZoneId, i: u16) -> Option<Channel> {
        let k = *self.idx.borrow().get(z as usize)?.get(i as usize)?;
        Some(self.ch.borrow()[k])
    }
    fn count(&self) -> u16 {
        self.ch.borrow().len() as u16
    }
    fn by_num(&self, num: u16) -> Option<(Channel, u16)> {
        let c = *self.ch.borrow().iter().find(|c| c.num == num)?;
        let ch = self.ch.borrow();
        let p = self.idx.borrow().get(c.zone as usize).and_then(|v| v.iter().position(|&k| ch[k].num == num)).unwrap_or(0);
        Some((c, p as u16))
    }
    fn data(&self) -> &dyn Data {
        self
    }
}

/// A carrier on `f` between two times, with a sub-tone (0 none), coming and going every `flutter` ms (0: steady).
#[derive(Clone, Copy, Debug)]
struct Call {
    f: Freq10,
    from: u32,
    to: u32,
    tone: u16,
    flutter: u32,
    /// The channel it is meant for (its number), when its tone is right.
    num: Option<u16>,
    /// How long the scan was free to find it, and whether it did.
    free: u32,
    found: bool,
}

impl Call {
    /// Whether it was on the air at `t` or up to 0.3 s before, its gaps included.
    fn lately(&self, t: u32) -> bool {
        t.wrapping_sub(self.from) < self.to.wrapping_sub(self.from).wrapping_add(300)
    }

    /// Since when the carrier has been up at `t`.
    fn up(&self, t: u32) -> Option<u32> {
        let d = t.wrapping_sub(self.from);
        if d >= self.to.wrapping_sub(self.from) {
            return None;
        }
        match self.flutter {
            0 => Some(self.from),
            p => (d / p % 4 != 3).then(|| self.from.wrapping_add(d / (4 * p) * 4 * p)),
        }
    }
}

const MATE: u8 = 4;

#[derive(Clone, Copy, Debug, Default)]
struct Rx {
    freq: Freq10,
    narrow: bool,
    am: bool,
    tone: u16,
}

/// A key-up as the Radio task would send it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Keyed {
    slot: u8,
    tx: Freq10,
    rx: Freq10,
    tone: i32,
    power: i32,
    narrow: bool,
}

#[derive(Clone, Copy, Debug)]
struct HitAt {
    pos: u16,
    f: Freq10,
    at: u32,
    rx: Rx,
}

/// The Radio task's receive side, function by function.
struct Radio {
    now: u32,
    calls: Vec<Call>,
    slots: [Rx; SLOTS],
    txp: [(i32, i32); SLOTS],
    plan: Freq10,
    live: LiveAll,
    chans: ChanScans,
    scans: [Scan; 3],
    own: ScanOwn,
    ranges: [Range<'static>; 3],
    /// Slots with a range preset's range set for their next scan.
    armed: u8,
    /// When another slot than A last heard something.
    other: u32,
    watcher: Watch,
    hop: Hop,
    path: Path,
    set: u8,
    off: u8,
    mute: u8,
    monitor: u8,
    active: u8,
    tuned: [Option<(u8, Freq10)>; 2],
    at: [u32; 2],
    sq_key: [Option<(u8, Freq10)>; 2],
    sq_at: [u32; 2],
    chip_sq: [ChipSq; 2],
    hold: [ToneHold; 2],
    air: Option<(u8, Freq10)>,
    /// Slots the watch leaves out for now (after a transmission).
    dropped: u8,
    mate_look: scan::Rx,
    keyed: bool,
    key_log: Vec<Keyed>,
    started: u32,
    ticked: u32,
    /// The slot whose audio is on the speaker.
    audio: Option<u8>,
    /// Hits since they were last taken, and stops listened to.
    hits: Vec<(u8, HitAt)>,
    stops: Vec<(Freq10, u16, bool)>,
    cmds: u32,
    dbg: String,
}

impl Radio {
    fn new(now: u32) -> Radio {
        let f = mhz(145);
        Radio {
            now, calls: Vec::new(), slots: [Rx { freq: f, ..Rx::default() }; SLOTS], txp: [(0, 0); SLOTS], plan: 0, live: LiveAll::default(), chans: ChanScans::new(), scans: [Scan::new(); 3],
            own: ScanOwn::new(), ranges: [scan::band_range(f); 3], armed: 0, other: now.wrapping_sub(10_000), watcher: Watch::new(), hop: Hop::new(), path: Path::new(), set: 0, off: 0, mute: 0, monitor: 0, active: 0,
            tuned: [None; 2], at: [now; 2], sq_key: [None; 2], sq_at: [now; 2], chip_sq: [ChipSq::DEFAULT; 2], hold: [ToneHold::DEFAULT; 2], air: None, dropped: 0, mate_look: Default::default(), keyed: false,
            key_log: Vec::new(), started: now, ticked: now, audio: None, hits: Vec::new(), stops: Vec::new(), cmds: 0, dbg: String::new(),
        }
    }

    fn after(&self, t: u32) -> i32 {
        self.now.wrapping_sub(t) as i32
    }

    /// (the chip's squelch bit, its tone match, reads empty) of chip `n` on `f`.
    fn read(&self, n: usize, f: Freq10, tone: u16) -> (bool, bool, bool) {
        let up = self.calls.iter().filter(|c| c.f == f).filter_map(|c| c.up(self.now).map(|u| (c, u))).next();
        let on = |u: u32| self.after(self.at[n]).min(self.after(u));
        let open = up.is_some_and(|(_, u)| on(u) >= 40);
        let want = if tone & 0x8000 == 0 { 110 } else { 171 };
        (open, up.is_some_and(|(c, u)| c.tone == tone && tone != 0 && on(u) >= want), up.is_none() && self.after(self.at[n]) >= QUIET_MS as i32)
    }

    fn retune(&mut self, slot: u8) {
        for t in &mut self.tuned {
            if t.is_some_and(|(s, _)| s == slot) {
                *t = Some((slot, 0));
            }
        }
    }

    fn select(&mut self, f: Freq10, cause: Cause) {
        let want = PathRx::Bk(Sel::rx(f));
        if self.path.rx_now() != want {
            let _ = self.path.rx(want, cause, self.now, &mut Steps::default());
            self.now = self.now.wrapping_add(1);
            self.at = [self.now; 2];
        }
    }

    fn slot_rx(&mut self, i: usize, (narrow, am, tone): scan::Rx) {
        let s = &mut self.slots[i];
        if (s.narrow, s.am, s.tone) != (narrow, am, tone) {
            (s.narrow, s.am, s.tone) = (narrow, am, tone);
            self.retune(i as u8);
        }
    }

    fn scan_look(&mut self, i: usize) {
        if let Some(rx) = self.own.at_stop(i, self.chans.look(i, &self.scans[i])) {
            self.slot_rx(i, rx);
        }
    }

    fn chans_end(&mut self, i: usize, on_hit: bool) {
        self.chans.off(i);
        if let Some(own) = self.own.end(i, on_hit) {
            self.slot_rx(i, own);
        }
    }

    fn scan_out(&mut self, i: usize, o: scan::Out) {
        let sl = &mut self.live.slots[i];
        if let Some(f) = o.tune {
            self.slots[i].freq = f;
            sl.freq = f;
        }
        sl.skips = self.scans[i].skips.max(sl.skips);
        if o.ended {
            (sl.scanning, sl.held) = (false, false);
            self.chans_end(i, false);
        } else if o.tune.is_some() {
            self.scan_look(i);
        }
    }

    /// `cmd.rs`, the commands a scan can meet.
    fn cmd(&mut self, c: RadioCmd) {
        use RadioCmd as C;
        self.cmds += 1;
        let now = self.now;
        if let Some((i, f)) = self.chans.cmd(&c, &mut self.scans, now) {
            self.slots[i].freq = f;
            self.live.slots[i].freq = f;
            self.scan_look(i);
        }
        match c {
            C::ScanChans { slot, .. } => {
                let i = slot as usize % SLOTS;
                let s = self.slots[i];
                self.own.start(i, (s.narrow, s.am, s.tone));
                let sl = &mut self.live.slots[i];
                (sl.scanning, sl.held, sl.hits, sl.skips) = (true, false, 0, 0);
            }
            C::SlotParam { slot, param, value } => {
                let i = slot as usize % SLOTS;
                if self.own.param(i, param, value) {
                    return self.scan_look(i);
                }
                match param {
                    Param::Mode => (self.slots[i].narrow, self.slots[i].am) = (value == 1 || value == 7, value == 2 || value == 7),
                    Param::Bandwidth => self.slots[i].narrow = value == 1,
                    Param::RxTone => self.slots[i].tone = value as u16,
                    Param::TxTone => return self.txp[i].0 = value,
                    Param::Power => return self.txp[i].1 = value,
                    _ => return,
                }
                self.retune(slot);
            }
            C::Watch(m) => self.set = m,
            C::Mute(m) => self.mute = m,
            C::SlotOff(m) => self.off = m,
            C::Monitor { slot, on } => self.monitor = self.monitor & !(1 << slot) | (on as u8) << slot,
            C::PauseWatch(secs) => self.watcher.pause(now, secs, 1 << (self.live.tx.slot as usize % SLOTS)),
            C::Scan { slot, on } => {
                let i = slot as usize % SLOTS;
                let sl = &mut self.live.slots[i];
                (sl.scanning, sl.held) = (on, false);
                if on {
                    (sl.hits, sl.skips) = (0, 0);
                    if self.armed & 1 << i == 0 {
                        self.ranges[i] = scan::band_range(self.slots[i].freq);
                    }
                    self.scans[i].fast = true;
                    self.scans[i].start(scan::range_pos(&self.ranges[i], self.slots[i].freq), now);
                } else {
                    self.scans[i].stop();
                }
                self.armed &= !(1 << i);
                self.chans_end(i, false);
            }
            C::ScanRangeSet { slot, what, f } => {
                let i = slot as usize % SLOTS;
                match what {
                    msg::RANGE_LO => {
                        self.ranges[i] = Range { lo: f, hi: f, step: 1, skipped: &[] };
                        self.armed |= 1 << i;
                    }
                    msg::RANGE_HI => self.ranges[i].hi = f.max(self.ranges[i].lo),
                    msg::RANGE_STEP => self.ranges[i].step = f.max(1),
                    _ => {}
                }
            }
            C::ScanSkip { slot, hits } => {
                let i = slot as usize % SLOTS;
                if self.scans[i].hits != hits {
                    return; // meant for the call before
                }
                let o = if self.chans.is_on(i) { self.chans.skip_once(i, &mut self.scans[i], now) } else { self.scans[i].skip_once(&Walk::Range(self.ranges[i]), now) };
                self.scan_out(i, o);
            }
            C::ScanDir { slot, up, .. } => {
                let i = slot as usize % SLOTS;
                let o = if self.chans.is_on(i) { self.chans.dir(i, &mut self.scans[i], up, now) } else { self.scans[i].dir(up, &Walk::Range(self.ranges[i]), now) };
                self.scan_out(i, o);
            }
            C::TuneSlot { slot, freq } => {
                let i = slot as usize % SLOTS;
                self.slots[i].freq = freq;
                self.scans[i].stop();
                self.chans_end(i, false);
                let sl = &mut self.live.slots[i];
                (sl.freq, sl.scanning, sl.held) = (freq, false, false);
                if slot == self.active {
                    self.select(freq, Cause::ActiveSlot);
                }
                self.retune(slot);
            }
            C::Active(a) => {
                self.active = a % SLOTS as u8;
                self.select(self.slots[self.active as usize].freq, Cause::ActiveSlot);
            }
            C::TxPlan { tx, .. } => self.plan = tx,
            C::Transmit { slot, on: true } => {
                let i = slot as usize % SLOTS;
                (self.air, self.audio) = (None, None);
                dual::hold(&mut self.path, false, &mut Steps::default());
                self.keyed = true;
                (self.live.tx.keyed, self.live.tx.slot) = (true, slot);
                self.key_log.push(Keyed { slot, tx: self.plan, rx: self.slots[i].freq, tone: self.txp[i].0, power: self.txp[i].1, narrow: self.slots[i].narrow });
            }
            C::Transmit { on: false, .. } => {
                (self.keyed, self.live.tx.keyed) = (false, false);
                (self.tuned, self.sq_key) = ([None; 2], [None; 2]);
            }
            _ => {}
        }
    }

    fn mate_allowed(&self) -> bool {
        let a = self.active as usize;
        self.chans.dual_on() && self.scans.iter().enumerate().all(|(i, s)| i == a || !s.running()) && dual::slots_allow(self.set, self.active, self.off, 0) && !self.path.relay() && !self.keyed
    }

    /// The squelch of chip `n` as the tick reads it: (open, toned, tone match, reads empty).
    fn squelch(&mut self, n: usize, f: Freq10, rx: Rx, fast: bool) -> (bool, bool, bool, bool) {
        let (bit, tone, quiet) = self.read(n, f, rx.tone);
        if self.sq_key[n] != self.tuned[n] {
            (self.sq_key[n], self.sq_at[n], self.chip_sq[n], self.hold[n]) = (self.tuned[n], self.now, ChipSq::DEFAULT, ToneHold::DEFAULT);
        }
        let dt = self.now.wrapping_sub(self.sq_at[n]).min(1_000) as u16;
        self.sq_at[n] = self.now;
        let open = self.chip_sq[n].step(bit, fast, dt, chip_close_ms(f));
        let toned = self.hold[n].step(open && (rx.tone == 0 || tone), open, dt);
        (open, toned, tone, quiet && !open && !rx.am)
    }

    /// `tick.rs`.
    fn tick(&mut self) {
        self.started = self.now;
        let now = self.now;
        if self.keyed {
            self.now = now.wrapping_add(1);
            self.ticked = self.now;
            return;
        }
        // rx_heard
        let listening = self.hop.chip();
        let (mut sq, mut heard, mut toned, mut rise, mut empty) = ([false; 2], [false; 2], [false; 2], [false; 2], 0u8);
        let mut lead = [(false, Tone::Off); SLOTS];
        for n in 0..2usize {
            let Some((s, f)) = self.tuned[n].filter(|t| listening == Some(n as u8) && t.0 != MATE) else { continue };
            let i = s as usize;
            let fast = self.scans[i].listening();
            let (open, td, tone, quiet) = self.squelch(n, f, self.slots[i], fast);
            (sq[n], heard[n], toned[n], rise[n]) = (open, true, td, self.chip_sq[n].rising());
            self.live.slots[i].rssi = if open { -80 } else { -121 };
            let rssi_over = self.after(self.at[n]) >= 5 && self.calls.iter().any(|c| c.f == f && c.up(now).is_some());
            lead[i].0 = if self.scans[i].check() == Check::Rssi { rssi_over } else { open };
            if fast {
                self.scans[i].read(f, self.slots[i].freq, quiet);
            } else if self.set & !(1 << s) != 0 {
                empty |= (quiet as u8) << n;
            }
            if self.chans.is_on(i) {
                lead[i].1 = Tone::of(self.slots[i].tone, tone);
            }
        }
        let mate = self.air.filter(|&(n, _)| self.tuned[n as usize].is_some_and(|t| t.0 == MATE)).map(|(n, stop)| {
            let i = n as usize;
            let (narrow, am, tone) = self.mate_look;
            let (open, td, match_, quiet) = self.squelch(i, self.tuned[i].unwrap().1, Rx { freq: stop, narrow, am, tone }, true);
            (i, td, Read { stop, at: self.at[i], open, tone: Tone::of(tone, match_), quiet })
        });
        // rx_turn: the scans
        let a = self.active as usize;
        let allowed = self.mate_allowed();
        self.chans.dual_plan(a, &self.scans[a], now, allowed);
        for i in 0..SLOTS {
            let over = self.chans.is_on(i) && !self.scans[i].running();
            if !over {
                if !self.scans[i].running() {
                    continue;
                }
                match listening.filter(|&n| self.tuned[n as usize].is_some_and(|(s, _)| s as usize == i)) {
                    Some(n) => self.scans[i].heard_from(self.at[n as usize]),
                    None => continue,
                }
            }
            let chans = self.chans.is_on(i);
            let mut o = if chans { self.chans.tick(i, &mut self.scans[i], now, lead[i].0, lead[i].1) } else { self.scans[i].tick(&Walk::Range(self.ranges[i]), now, lead[i].0) };
            if i == a {
                if let Some(m) = self.chans.mate_tick(i, &mut self.scans[i], now, mate.map(|m| m.2)) {
                    let (n, td, r) = mate.expect("a hit from a reading");
                    o = m;
                    let (narrow, am, tone) = self.mate_look;
                    self.slots[i] = Rx { freq: r.stop, narrow, am, tone };
                    self.tuned[n] = Some((i as u8, r.stop));
                    self.sq_key[n] = self.tuned[n];
                    self.watcher.moved(now, n as u8, i as u8);
                    self.air = None;
                    (sq[n], heard[n], toned[n]) = (true, true, td);
                }
            }
            let at = if chans { self.chans.shown(i, &self.scans[i]) + 1 } else { 0 };
            if o.ended {
                self.chans_end(i, o.hit.is_some());
            } else if o.tune.is_some() {
                self.scan_look(i);
            }
            let sl = &mut self.live.slots[i];
            if let Some(f) = o.tune {
                self.slots[i].freq = f;
                sl.freq = f;
            }
            sl.held = self.scans[i].on_hit();
            sl.chan = at;
            if o.hit.is_some() {
                sl.hits = sl.hits.saturating_add(1);
                (sl.last_hit, sl.hit_chan) = (sl.freq, sl.chan);
                self.hits.push((i as u8, HitAt { pos: at.wrapping_sub(1), f: sl.freq, at: now, rx: self.slots[i] }));
            }
            sl.skips = self.scans[i].skips.max(sl.skips);
            if o.ended {
                (sl.scanning, sl.held) = (false, o.hit.is_some());
            }
        }
        // the watch turn
        let range = (0..SLOTS).filter(|&i| self.scans[i].running() && self.scans[i].fast && !self.chans.is_on(i)).fold(0u8, |m, i| m | 1 << i);
        let steps = (0..SLOTS).fold(0, |m, i| m | (self.scans[i].running() as u8) << i);
        let c = Cfg { set: self.set, active: self.active, freq: self.slots.map(|s| s.freq), muted: self.mute, off: self.off, held: self.monitor, scan: range, steps, first: true, ..Cfg::default() };
        self.watcher.rising(rise);
        self.watcher.quiet(empty);
        let out = self.watcher.turn(now, &c, sq, heard, false);
        self.dbg = format!("{listening:?} sq {sq:?} open {:b} out {:?} audio {:?} hold {:?} toned {toned:?} running {}", (0..3).fold(0u8, |m, i| m | (self.watcher.open(i) as u8) << i), out.chip, out.audio, out.hold, self.scans[0].listening());
        self.live.set_wants(self.chans.wants(&self.scans));
        self.dropped = out.dropped;
        if (1..SLOTS as u8).any(|i| self.watcher.open(i)) {
            self.other = now;
        }
        // the chips and the path
        let path = self.hop.next(now, &out, self.active);
        let awake = watch::awake(&out, path, 0);
        let lend = self.chans.lend(a, &self.scans[a], path).and_then(|l| {
            let want = match l.tune {
                Some((f, look)) => {
                    let rx = self.own.at_stop(a, look)?;
                    if self.mate_look != rx {
                        self.mate_look = rx;
                        self.retune(MATE);
                    }
                    Some((MATE, f))
                }
                None => self.tuned[l.chip as usize].filter(|t| t.0 == MATE),
            };
            Some((l, want))
        });
        for listen in [true, false] {
            for n in 0..2u8 {
                let want = out.chip[n as usize].filter(|_| awake[n as usize]).map(|s| (s, self.slots[s as usize].freq));
                let want = lend.and_then(|(l, w)| w.filter(|_| l.chip == n)).or(want);
                if want.is_some() == listen && self.tuned[n as usize] != want {
                    self.tuned[n as usize] = want;
                    self.now = self.now.wrapping_add(1);
                    match want {
                        None => self.sq_key[n as usize] = None,
                        Some((s, f)) => {
                            self.at[n as usize] = self.now;
                            if let Some(sc) = self.scans.get_mut(s as usize) {
                                sc.back(self.now);
                            }
                            if s == MATE || self.scans[s as usize].listening() {
                                self.stops.push((f, if s == MATE { self.mate_look.2 } else { self.slots[s as usize].tone }, s == MATE));
                            }
                        }
                    }
                }
            }
        }
        if let Some((_, f)) = path.and_then(|n| self.tuned[n as usize]) {
            self.select(f, Cause::Auto);
        }
        if self.air.is_some() || self.path.holds(ferrite_core::path::Hold::Dual) || lend.is_some() {
            let on = lend.map(|l| l.0).filter(|l| self.tuned[l.chip as usize].is_some_and(|t| t.0 == MATE));
            let both = dual::hold(&mut self.path, on.is_some(), &mut Steps::default());
            let was = self.air;
            self.air = on.filter(|_| both).and_then(|l| l.tune.map(|t| t.0).or(was.map(|w| w.1)).map(|f| (l.chip, f)));
            if let (Some((n, _)), None) = (self.air, was) {
                self.sq_key[n as usize] = None;
                if now.wrapping_sub(self.at[n as usize]) as i32 > 0 {
                    self.at[n as usize] = self.now;
                }
            }
        }
        // rx_after
        for n in 0..2 {
            toned[n] &= self.sq_key[n] == self.tuned[n];
        }
        let home = audioout::Home { tuned: self.tuned.map(|t| t.map(|t| t.0)), toned, watch_audio: out.audio, hold: out.hold, aprs_arming: None, monitor: self.monitor, user_mute: self.mute, user_off: self.off, active: self.active, si_on: false };
        self.audio = audioout::home(&home).audio_chip.and_then(|n| self.tuned[n as usize]).map(|t| t.0);
        for i in 0..SLOTS {
            let open = self.watcher.open(i as u8);
            (self.live.slots[i].squelch_open, self.live.slots[i].carrier) = (open, open);
        }
        self.now = self.now.wrapping_add(2);
        self.ticked = self.now;
    }

    /// `mod.rs`'s wait: when the next tick comes.
    fn next_tick(&self) -> u32 {
        let busy = self.keyed || self.set.count_ones() > 1 || self.scans.iter().any(|s| s.running()) || self.live.slots.iter().any(|s| s.squelch_open);
        let period = if busy { 10 } else { 50 };
        let look = |s: u8| self.scans.get(s as usize).is_some_and(|sc| sc.listening()) || self.set & !(1 << s) != 0;
        let stop = self.hop.chip().filter(|&n| self.tuned[n as usize].is_some_and(|(s, _)| (s as usize) < SLOTS && look(s)));
        let p = scan::step_period(period, self.started, self.ticked, stop.map(|n| self.at[n as usize]));
        let p = self.air.map_or(p, |(n, _)| p.min(scan::step_period(period, self.started, self.ticked, Some(self.at[n as usize]))));
        self.ticked.wrapping_add(p as u32)
    }
}

#[derive(Clone, Copy, Debug)]
enum Ev {
    /// Nothing for so many ms.
    Wait(u32),
    /// A key down, and up so many ms later.
    Tap(Key, u32),
    /// A call on channel (index) `ch`: when from now, how long, and what of it.
    Call { ch: u16, after: u32, ms: u32, kind: Kind },
    Set(Opt),
    /// Until a scan is stopped on a call and shows it, at most so many ms.
    Hit(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Right,
    WrongTone,
    NoTone,
    Flutter(u32),
    /// On the channel's transmit frequency (SCAN-22).
    Input,
}

#[derive(Clone, Copy, Debug)]
enum Opt {
    Resume(u8),
    Prio(u8),
    Inputs(bool),
    Dual(bool),
    Down(bool),
    ReturnHit(bool),
    Watch(u8),
}

struct World {
    app: App,
    st: Plug,
    r: Radio,
    /// The Radio task's channel (8), and the command that didn't fit.
    ch: VecDeque<RadioCmd>,
    held: Option<RadioCmd>,
    /// The UI task's snapshot, its next pass, and how long its drawing takes.
    ui: LiveAll,
    ui_at: u32,
    ui_ms: u32,
    rng: Rng,
    clock0: u32,
    /// The scan's list, a setting or the direction changed then: what depends on them waits.
    changed: u32,
    last_input: u32,
    /// Slot 0's running scan: free listening time since each channel (by index) was last stopped on.
    seen: Vec<u32>,
    /// The channel (number + 1) the App showed at the last key.
    shown: u16,
    /// How long audio that isn't the slot's has been on.
    wrong: u32,
    truth: Option<(HitAt, Option<u16>)>,
    /// Channels skipped in this scan (numbers), since when.
    skipped: Vec<(u16, u32)>,
    /// Stopped on a channel with its Skip flag or skipped for this scan: since when, and what to say.
    left_out: Option<(u32, HitAt, String)>,
    counts: Vec<(u16, Freq10, u32)>,
    disagree: u32,
    off_since: u32,
    quiet_cmds: (u32, u32),
    stale: u32,
    stats: Stats,
    err: Option<String>,
    log: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Stats {
    ms: u64,
    hits: u32,
    keys: u32,
    ptt: u32,
    ptt_hit: u32,
    calls: u32,
    due: u32,
    dual: u64,
    scan: u64,
}

fn chan_of(st: &Plug, num: u16) -> Option<Channel> {
    st.get(num)
}

impl World {
    fn new(st: Plug, seed: u64, ui_ms: u32, start: (ZoneId, u16)) -> World {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        app.radio.tx_built = true;
        app.set_region(Some(Region::Us), false);
        // the clock starts anywhere, now and then a little before its wrap
        let clock0 = [1_000, 5_000_000, 0u32.wrapping_sub(40_000), 0u32.wrapping_sub(90_000), 0x7FFF_0000][seed as usize % 5];
        let n = st.ch.borrow().len();
        let mut w = World {
            app, st, r: Radio::new(clock0), ch: VecDeque::new(), held: None, ui: LiveAll::default(), ui_at: clock0, ui_ms, rng: Rng(seed ^ 0xD00D), clock0, changed: clock0, last_input: clock0, seen: std::vec![0; n], shown: 0, wrong: 0,
            truth: None, skipped: Vec::new(), left_out: None, counts: Vec::new(), disagree: 0, off_since: clock0, quiet_cmds: (clock0, 0), stale: 0, stats: Stats::default(), err: None, log: None,
        };
        w.app.set_channel(0, start.0, start.1, &w.st);
        w.app.set_vfo(1, mhz(146) + 52_000);
        w.app.set_vfo(2, mhz(446) + 50_000);
        w.app.send_radio_settings();
        w.wait(100);
        let watch = [0, 0, 1, 2][w.rng.below(4) as usize];
        w.app.set_watch(watch);
        w.wait(400);
        w
    }

    fn note(&mut self, f: impl FnOnce(&World) -> String) {
        let s = self.log.is_some().then(|| format!("{:8} {}", self.r.now.wrapping_sub(self.clock0), f(self)));
        if let (Some(log), Some(s)) = (self.log.as_mut(), s) {
            log.push(s);
        }
    }

    fn fail(&mut self, s: String) {
        if self.err.is_none() {
            let at = self.r.now.wrapping_sub(self.clock0);
            self.err = Some(format!("at {at} ms: {s}"));
        }
    }

    /// One UI pass with at most one input (KEY-25: an input is handled on the snapshot of the pass before).
    fn pass(&mut self, input: Option<(Key, bool)>) {
        let now = self.r.now;
        match input {
            None => self.ui = self.r.live,
            Some((k, true)) => self.down(k),
            Some((k, false)) => {
                self.shown = self.app.scan_hit[0].ch; // (a short press acts as it ends)
                self.app.key_up(k, now, &self.st);
            }
        }
        let feed = (self.app.radio.feed, self.app.radio.refresh, self.app.radio.zones);
        self.app.tick(now, &self.ui, &self.st);
        if feed != (self.app.radio.feed, self.app.radio.refresh, self.app.radio.zones) || self.app.radio.feed.is_some() {
            self.changed = now;
        }
        while let Some(w) = self.app.pop_write() {
            if let ChanWrite::Put { ch, .. } = w {
                self.st.put(ch);
            }
        }
        while let Some(c) = self.held.take().or_else(|| self.app.pop_cmd()) {
            if self.ch.len() >= 8 {
                self.held = Some(c);
                break;
            }
            self.ch.push_back(c);
        }
        let jitter = if self.ui_ms > 0 { self.rng.below(self.ui_ms) } else { 0 };
        self.ui_at = now.wrapping_add(4 + self.ui_ms / 2 + jitter);
        self.check_ui();
    }

    fn down(&mut self, k: Key) {
        let now = self.r.now;
        self.stats.keys += 1;
        self.last_input = now;
        if let Key::Ptt(p) = k {
            self.stats.ptt += 1;
            let s = self.app.ptt_target(p) as usize;
            let sl = self.app.slots[s];
            let hit = self.app.scan_hit[s];
            let scanning = self.app.scan_mask & 1 << s != 0;
            let want = if scanning && hit.f != 0 { hit.ch.checked_sub(1).and_then(|n| chan_of(&self.st, n)) } else { sl.ch.filter(|_| sl.on_channel()) };
            self.app.key_down(k, now, &self.st);
            if self.app.radio.keyed == Some(s as u8) {
                self.stats.ptt_hit += (scanning && hit.f != 0) as u32;
                // SCAN-19: until the Radio task keys, only the UI's commands run
                self.app.tick(now, &self.ui, &self.st);
                let keys = self.r.key_log.len();
                for _ in 0..200 {
                    while let Some(c) = self.held.take().or_else(|| self.app.pop_cmd()) {
                        self.ch.push_back(c);
                    }
                    if self.r.key_log.len() > keys || self.ch.is_empty() {
                        break;
                    }
                    self.radio_cmd();
                }
                let got = self.r.key_log.last().copied().filter(|_| self.r.key_log.len() > keys);
                if sl.on_channel() {
                    if let Some(c) = want {
                        let w = Keyed { slot: s as u8, tx: c.cfg.tx_of(c.rx), rx: c.rx, tone: c.cfg.tx_tone as i32, power: c.cfg.power as i32, narrow: c.cfg.narrow };
                        if got != Some(w) {
                            self.fail(format!("PTT keyed {got:?}, not {w:?} (scanning {scanning}, hit {hit:?})"));
                        }
                    }
                }
            }
            return;
        }
        // * skips what the screen shows; the radio may have gone on by then, and that is another matter
        self.shown = self.app.scan_hit[0].ch;
        self.app.key_down(k, now, &self.st);
        if self.app.radio.hits[0].what == 0 && self.app.radio.feed.is_some_and(|f| f.full) {
            self.counts.clear(); // a new scan's list (a digit on a scan that ended goes on with the old one)
        }
    }

    fn radio_cmd(&mut self) {
        let Some(c) = self.ch.pop_front() else { return };
        if self.log.is_some() && !matches!(c, RadioCmd::SlotParam { .. } | RadioCmd::ScanEntryLook { .. } | RadioCmd::Activity | RadioCmd::ScanEntry { .. } | RadioCmd::ScanEntryTx { .. }) {
            self.note(|_| format!("  cmd {c:?}"));
        }
        match c {
            RadioCmd::ScanChans { slot: 0, .. } => {
                self.seen.iter_mut().for_each(|x| *x = 0);
                (self.skipped, self.changed) = (Vec::new(), self.r.now);
            }
            RadioCmd::ScanSet { .. } | RadioCmd::ScanDir { .. } | RadioCmd::ScanTx(_) | RadioCmd::DualScan(_) => {
                self.changed = self.r.now;
                self.seen.iter_mut().for_each(|x| *x = 0);
                self.r.calls.iter_mut().for_each(|c| c.free = 0);
            }
            RadioCmd::ScanSkip { slot: 0, hits } if self.r.scans[0].on_hit() && self.r.scans[0].hits == hits => {
                if let Some((h, Some(n))) = self.truth {
                    // (an input skipped leaves its repeater in, SCAN-22)
                    let input = chan_of(&self.st, n).is_some_and(|c| c.rx != h.f);
                    if self.r.chans.is_on(0) && self.skipped.len() < 8 && self.shown == n + 1 && !input {
                        self.skipped.push((n, self.r.now));
                        self.note(|_| format!("skip of {n} at {h:?}"));
                    }
                }
            }
            _ => {}
        }
        self.r.cmd(c);
        self.r.now = self.r.now.wrapping_add(1);
    }

    /// The Radio task runs to `until`: commands as they come, its ticks on time.
    fn advance(&mut self, until: u32) {
        let from = self.r.now;
        let left = |w: &World| until.wrapping_sub(w.r.now) as i32;
        while left(self) > 0 && self.err.is_none() {
            if !self.ch.is_empty() {
                self.radio_cmd();
                if (self.r.now.wrapping_sub(self.r.next_tick()) as i32) < 0 {
                    continue;
                }
            }
            let at = self.r.next_tick();
            if (at.wrapping_sub(until) as i32) > 0 {
                self.r.now = until;
                break;
            }
            if (at.wrapping_sub(self.r.now) as i32) > 0 {
                self.r.now = at;
            }
            let t0 = self.r.started;
            self.r.tick();
            self.after_tick(self.r.started.wrapping_sub(t0));
        }
        self.stats.ms += self.r.now.wrapping_sub(from) as u64;
    }

    fn wait(&mut self, ms: u32) {
        let until = self.r.now.wrapping_add(ms);
        while self.err.is_none() && (until.wrapping_sub(self.ui_at) as i32) >= 0 {
            self.advance(self.ui_at);
            self.pass(None);
        }
        self.advance(until);
    }

    /// An input: the UI's next pass takes it.
    fn input(&mut self, k: Key, down: bool) {
        self.advance(self.ui_at);
        self.pass(Some((k, down)));
    }

    fn lap_bound(&self) -> u32 {
        let n = crate::chanscan::len(&self.app, 0, &self.st) as u32 * if self.r.chans.tx { 2 } else { 1 };
        // four laps, each stop as slow as the UI's answers may be, a wait of 0.4 s on up to 8 wrong tones, the watch's turns
        let each = 25 + self.ui_ms * 5 / 4;
        let turns = if self.app.watch_mask().count_ones() > 1 { 4 } else { 1 };
        // (and as much again: this is for a scan that stands still, not for a slow one)
        6_000 + 4 * n * each * turns + 4 * 450 * turns * self.r.calls.iter().filter(|c| c.up(self.r.now).is_some()).count() as u32
    }

    /// The channels a scan on slot 0 must visit now.
    fn stops_on(&self, c: &Channel) -> bool {
        let z = self.app.slots[0].zone;
        let in_list = c.zone == z || c.zone < 10 && self.app.radio.zones[0] & 1 << c.zone != 0;
        in_list && !c.skip() && !self.is_skipped(c.num)
    }

    /// Channel `num` skipped for this scan, as the engine took it or as the App has it (\* on what the screen still showed).
    fn is_skipped(&self, num: u16) -> bool {
        self.skipped.iter().any(|s| s.0 == num) || self.app.radio.skipped.contains(&(num + 1))
    }

    fn after_tick(&mut self, dt: u32) {
        let now = self.r.now;
        // A channel left out may be stopped on until its skip has come round with the list, a second at most.
        if let Some((since, h, what)) = self.left_out.take() {
            if self.r.scans[0].on_hit() && self.r.slots[0].freq == h.f && !self.r.keyed {
                if now.wrapping_sub(since) > 1_500 {
                    self.fail(what);
                } else {
                    self.left_out = Some((since, h, what));
                }
            }
        }
        let settled = now.wrapping_sub(self.changed) > 700;
        let scanning = self.r.scans[0].running() && self.r.chans.is_on(0);
        self.stats.scan += if scanning { dt as u64 } else { 0 };
        self.stats.dual += if self.r.chans.dual_live(0) { dt as u64 } else { 0 };
        for (s, h) in core::mem::take(&mut self.r.hits) {
            self.stats.hits += 1;
            self.note(|w| format!("hit slot {s} {h:?} held {} audio {:?}", w.r.scans[s as usize].on_hit(), w.r.audio));
            let calls: Vec<Call> = self.r.calls.iter().copied().filter(|c| c.f == h.f && c.lately(now)).collect();
            if calls.is_empty() {
                self.fail(format!("a hit with no call there: {h:?}"));
            }
            if s != 0 || !self.app.slots[0].on_channel() {
                continue;
            }
            for c in self.r.calls.iter_mut().filter(|c| c.f == h.f) {
                c.found = true;
            }
            let c = crate::chanscan::at(&self.app, 0, h.pos, &self.st);
            // (tuned from the list before a change that came as it stopped: the place is another channel's in this one)
            self.truth = c.is_none_or(|c| c.rx == h.f || c.cfg.tx_of(c.rx) == h.f).then_some((h, c.map(|c| c.num)));
            if let Some(c) = c {
                match self.counts.iter_mut().find(|x| (x.0, x.1) == (c.num, h.f)) {
                    Some(x) => x.2 += 1,
                    None => self.counts.push((c.num, h.f, 1)),
                }
            }
            if !settled {
                continue;
            }
            let Some(c) = c else {
                self.fail(format!("a hit at no channel's place: {h:?}"));
                return;
            };
            if c.rx != h.f && !(self.r.chans.tx && c.cfg.tx_of(c.rx) == h.f) {
                self.fail(format!("a hit at {h:?}, the list has {} there", c.rx));
            }
            // SCAN-22: on a repeater's input, the tone sent there
            let tone = if h.f == c.rx { c.cfg.rx_tone } else { c.cfg.tx_tone };
            if (h.rx.narrow, h.rx.am, h.rx.tone) != (c.cfg.narrow, c.cfg.mode == 2 || c.cfg.mode == 7, tone) {
                self.fail(format!("stopped on {} receiving as {:?}, not {:?}", c.num, h.rx, c.cfg));
            }
            if tone != 0 && !calls.iter().any(|x| x.tone == tone) {
                self.fail(format!("stopped on {} with another tone: {calls:?}", c.num));
            }
            if c.skip() && (h.pos as usize) < crate::chanscan::len(&self.app, 0, &self.st) as usize {
                self.left_out = Some((now, h, format!("held on {}, which has its Skip flag", c.num)));
            }
            if let Some(k) = self.skipped.iter().find(|k| k.0 == c.num) {
                self.left_out = Some((now, h, format!("held on {}, skipped for this scan at {}", c.num, k.1.wrapping_sub(self.clock0))));
            }
        }
        if self.log.is_some() && std::env::var("OP_D_TICKS").is_ok() {
            self.note(|w| format!("      tick {:?} {}", w.r.tuned, w.r.dbg));
        }
        // SCAN-25: the scan goes on, and comes to every channel
        let mut stops = core::mem::take(&mut self.r.stops);
        if !stops.is_empty() && self.log.is_some() {
            self.note(|w| format!("    on {stops:?} pos {}", w.r.scans[0].pos()));
        }
        stops.push((self.r.slots[0].freq, self.r.slots[0].tone, false));
        // (with another slot active and Watch off, slot A isn't listened to at all; muted, it holds nothing; and another
        // slot's scan takes turns with it, as a call on another watched slot does)
        let heard = (self.r.active == 0 || self.r.set & 1 != 0) && (self.r.off | self.r.mute | self.r.dropped) & 1 == 0 && !(1..SLOTS).any(|i| self.r.scans[i].running())
            && now.wrapping_sub(self.r.other) > 3_000;
        if let Some((_, f)) = self.r.air {
            stops.push((f, self.r.mate_look.2, true)); // the only stop of its band: never tuned anew
        }
        let looks = self.r.chans.shown(0, &self.r.scans[0]) != self.r.chans.chan(&self.r.scans[0]); // at a priority channel, from a call
        let free = scanning && heard && !looks && self.r.scans[0].listening() && !self.r.keyed;
        if free {
            let chans = self.st.ch.borrow();
            for (i, c) in chans.iter().enumerate() {
                if stops.iter().any(|s| s.0 == c.rx && s.1 == c.cfg.rx_tone) {
                    self.seen[i] = 0;
                } else {
                    self.seen[i] += dt;
                }
            }
            drop(chans);
            let bound = self.lap_bound();
            let missed = (0..self.seen.len()).find(|&i| self.seen[i] > bound && settled && { let c = self.st.ch.borrow()[i]; self.stops_on(&c) && self.shown_tones(&c) > 1 });
            if let Some(i) = missed {
                let c = self.st.ch.borrow()[i];
                self.fail(format!("channel {} at {} not visited in {} ms of scanning (bound {bound}); pos {}, wants {:?}, dual {} allowed {} air {:?} held {} path {:?}, {:?}", c.num, c.rx, self.seen[i], self.r.scans[0].pos(), self.r.chans.wants(&self.r.scans), self.r.chans.dual_live(0), self.r.mate_allowed(), self.r.air, self.r.path.holds(ferrite_core::path::Hold::Dual), self.r.path.rx_now(), self.r.tuned));
            }
            // a call the scan was free to find
            let mut lost = None;
            for c in self.r.calls.iter_mut() {
                let Some(n) = c.num.filter(|_| !c.found && c.up(now).is_some()) else { continue };
                let Some(ch) = self.st.ch.borrow().iter().find(|x| x.num == n).copied() else { continue };
                let z = self.app.slots[0].zone;
                let listed = (ch.zone == z || ch.zone < 10 && self.app.radio.zones[0] & 1 << ch.zone != 0) && !ch.skip() && !self.skipped.iter().any(|s| s.0 == n) && !self.app.radio.skipped.contains(&(n + 1));
                if !listed || !settled {
                    c.free = 0;
                    continue;
                }
                c.free += dt;
                if c.free > bound + 500 {
                    lost = Some(*c);
                }
            }
            if let Some(c) = lost {
                self.fail(format!("a call the scan never stopped on in {} ms: {c:?}, bound {bound}", c.free));
            }
        }
        self.stats.due += self.r.calls.iter().filter(|c| c.num.is_some() && c.found && c.up(now).is_none()).count() as u32;
        self.r.calls.retain(|c| now.wrapping_sub(c.from) as i32 <= 0 || now.wrapping_sub(c.from) < c.to.wrapping_sub(c.from).wrapping_add(300));
        // the audio: only ever a call's, with its tone
        if let Some(s) = self.r.audio.filter(|_| self.r.monitor == 0) {
            let rx = self.r.slots[s as usize];
            if !self.r.calls.iter().any(|c| c.f == rx.freq && (rx.tone == 0 || c.tone == rx.tone) && c.lately(now)) {
                self.wrong += dt; // (a stop on the frequency of the one before, with another tone: a moment of its audio)
                if self.wrong > 120 {
                    self.fail(format!("{} ms of audio from slot {s} with no call: {rx:?}", self.wrong));
                }
            } else {
                self.wrong = 0;
            }
        }
    }

    fn shown_tones(&self, _c: &Channel) -> usize {
        // a list of one channel stays on it, never tuned anew
        self.st.ch.borrow().iter().filter(|c| self.stops_on(c)).count()
    }

    fn check_ui(&mut self) {
        let now = self.r.now;
        let quiet = now.wrapping_sub(self.last_input) > 1_500 && self.ch.is_empty() && self.held.is_none();
        let radio = (0..3).fold(0u8, |m, i| m | (self.r.scans[i].running() as u8) << i);
        // the App and the engine on whether a scan runs
        // (an input's pass works on the snapshot of the pass before, so a burst of keys leaves the App behind)
        if radio == self.app.scan_mask && self.app.radio.feed.is_none() || now.wrapping_sub(self.last_input) < 400 {
            self.disagree = now;
        } else if now.wrapping_sub(self.disagree) > 2_000 {
            self.fail(format!("the App has scans {:b}, the radio {radio:b}", self.app.scan_mask));
        }
        if radio != 0 || self.app.scan_mask != 0 || self.r.keyed || !quiet {
            self.off_since = now;
            self.quiet_cmds = (now, self.r.cmds);
        }
        // the hit shown is the hit made
        let settled = now.wrapping_sub(self.changed) > 1_000;
        if let Some((h, Some(n))) = self.truth.filter(|_| settled && self.ch.is_empty() && self.r.scans[0].on_hit() && self.r.chans.is_on(0)) {
            if now.wrapping_sub(h.at) > 2 * self.ui_ms + 300 && now.wrapping_sub(self.last_input) > 2 * self.ui_ms + 300 {
                let a = self.app.scan_hit[0];
                if (a.f, a.ch) != (h.f, n + 1) {
                    self.fail(format!("on {n} ({h:?}) the App has {a:?}"));
                }
                if self.app.radio.hits_slot == 0 {
                    let got = self.app.radio.hits.iter().find(|x| (x.what, x.ch) == (h.f, n + 1)).map(|x| x.n as u32);
                    let want = self.counts.iter().find(|x| (x.0, x.1) == (n, h.f)).map(|x| x.2.min(255));
                    if self.counts.len() < 12 && got.is_none() {
                        self.fail(format!("{n} isn't in the hit list: {:?}", &self.app.radio.hits[..4]));
                    }
                    if got > want {
                        self.fail(format!("{n} hit {want:?} times, the list says {got:?}"));
                    }
                }
            }
        }
        // after a scan: everything put back
        if now.wrapping_sub(self.off_since) > 1_500 {
            for s in 0..SLOTS {
                let r = self.r.slots[s];
                let c = self.app.tuned_cfg(s as u8);
                let f = c.rx_of(self.app.tuned_freq(s as u8));
                if r.freq != f || self.r.live.slots[s].freq != f {
                    self.fail(format!("no scan: slot {s} shows {f}, the radio is on {} (live {})", r.freq, self.r.live.slots[s].freq));
                }
                if (r.narrow, r.am, r.tone) != (c.narrow, c.mode == 2 || c.mode == 7, c.heard_tone()) {
                    self.fail(format!("no scan: slot {s} is {c:?}, the radio has {r:?}"));
                }
                if self.r.own.at_stop(s, None).is_some() || self.r.chans.is_on(s) || self.r.live.slots[s].scanning {
                    self.fail(format!("no scan, but the radio still keeps one on slot {s}"));
                }
            }
            if self.r.set != self.app.watch_mask() || self.app.radio.dual_pause.is_some() {
                self.fail(format!("no scan: Watch {} (pause {:?}), the radio's set {:b}", self.app.watch, self.app.radio.dual_pause, self.r.set));
            }
            if self.r.path.holds(ferrite_core::path::Hold::Dual) || self.r.air.is_some() {
                self.fail(String::from("no scan, both receive paths still on"));
            }
            if now.wrapping_sub(self.quiet_cmds.0) > 3_000 {
                if self.r.cmds - self.quiet_cmds.1 > 12 {
                    self.fail(format!("{} commands in 3 s with nothing going on", self.r.cmds - self.quiet_cmds.1));
                }
                self.quiet_cmds = (now, self.r.cmds);
            }
        }
        self.stale = 0;
    }

    fn ev(&mut self, e: Ev) {
        self.note(|_| format!("{e:?}"));
        match e {
            Ev::Wait(ms) => self.wait(ms),
            Ev::Tap(k, ms) => {
                self.input(k, true);
                self.wait(ms);
                self.input(k, false);
            }
            Ev::Call { ch, after, ms, kind } => {
                let n = self.st.ch.borrow().len();
                // most calls are on what is scanned: an odd pick is a place in slot A's list
                let len = crate::chanscan::len(&self.app, 0, &self.st) as usize;
                let listed = if ch % 4 != 0 && len > 0 { crate::chanscan::at(&self.app, 0, ch / 4 % len as u16, &self.st) } else { None };
                let c = listed.unwrap_or_else(|| self.st.ch.borrow()[ch as usize % n]);
                let from = self.r.now.wrapping_add(after);
                let tone = match kind {
                    Kind::WrongTone => 1_413,
                    Kind::NoTone => 0,
                    Kind::Input => c.cfg.tx_tone,
                    _ => c.cfg.rx_tone,
                };
                let f = if kind == Kind::Input { c.cfg.tx_of(c.rx) } else { c.rx };
                if self.r.calls.iter().any(|x| x.f == f) {
                    return;
                }
                let right = (tone == c.cfg.rx_tone || c.cfg.rx_tone == 0) && matches!(kind, Kind::Right | Kind::WrongTone | Kind::NoTone);
                self.stats.calls += 1;
                self.r.calls.push(Call { f, from, to: from.wrapping_add(ms), tone, flutter: if let Kind::Flutter(p) = kind { p } else { 0 }, num: right.then_some(c.num), free: 0, found: false });
            }
            Ev::Hit(ms) => {
                let until = self.r.now.wrapping_add(ms);
                while self.err.is_none() && self.app.scan_hit[0].f == 0 && (until.wrapping_sub(self.r.now) as i32) > 0 {
                    self.advance(self.ui_at);
                    self.pass(None);
                }
            }
            Ev::Set(o) => {
                self.changed = self.r.now;
                self.last_input = self.r.now;
                self.seen.iter_mut().for_each(|x| *x = 0);
                let app = &mut self.app;
                match o {
                    Opt::Resume(v) => {
                        app.set.scan_resume = v;
                        crate::chanscan::resume_changed(app);
                    }
                    Opt::Prio(v) => app.set.scan_prio = v,
                    Opt::Inputs(v) => {
                        app.set.scan_tx = v;
                        app.out.push(RadioCmd::ScanTx(v));
                    }
                    Opt::Dual(v) => {
                        app.set.dual_scan = v;
                        app.out.push(RadioCmd::DualScan(v));
                    }
                    Opt::Down(v) => app.set.scan_down = v,
                    Opt::ReturnHit(v) => app.set.scan_return_hit = v,
                    Opt::Watch(v) => app.set_watch(v),
                }
            }
        }
    }
}

const TONES: [u16; 6] = [0, 0, 0, 885, 1_000, 0x8000 | 0o023];

/// A random codeplug: 1 to 200 channels in 1 to 4 zones, on 2 m, 70 cm and the airband, some skipped, some priority,
/// some on a frequency another has, shifts and splits, and each zone's own resume rule and priority channels.
fn codeplug(r: &mut Rng) -> Plug {
    const NAMES: [&str; 4] = ["Home", "Work", "Trip", "Air"];
    let n = match r.below(10) {
        0..=3 => 1 + r.below(8),
        4..=7 => 9 + r.below(32),
        _ => 41 + r.below(160),
    } as u16;
    let zones = 1 + r.below(4) as u8;
    let bands = [0b001, 0b010, 0b011, 0b011, 0b011, 0b111][r.below(6) as usize];
    let mut ch: Vec<Channel> = Vec::new();
    for num in 0..n {
        let b = loop {
            let b = r.below(3);
            if bands >> b & 1 != 0 {
                break b;
            }
        };
        let f = match b {
            0 => mhz(144) + 60_000 + r.below(540) * 500,
            1 => mhz(440) + r.below(700) * 1_250,
            _ => mhz(118) + r.below(700) * 2_500,
        };
        let f = if num > 0 && r.below(12) == 0 { ch[r.below(num as u32) as usize].rx } else { f };
        let air = f < mhz(137);
        let mode = if air { [2, 7][r.below(2) as usize] } else { [0, 0, 1][r.below(3) as usize] };
        let shift = if air { 0 } else { [0, 0, 0, 60_000, -60_000, 500_000][r.below(6) as usize] };
        let split = !air && r.below(30) == 0;
        let cfg = SlotCfg {
            mode,
            narrow: mode == 1 || mode == 7,
            rx_tone: if air { 0 } else { TONES[r.below(6) as usize] },
            tx_tone: if air { 0 } else { TONES[r.below(6) as usize] },
            power: r.below(3) as u8,
            split,
            offset: if split { (mhz(440) + 1_250) as i32 } else { shift },
            ..DEFAULT_CFG
        };
        let mut c = channel(num * 3 + r.below(3) as u16, r.below(zones as u32) as u8 as ZoneId, f, "", cfg);
        c.name[..4].copy_from_slice(&[b'c', b'0' + (num / 100) as u8, b'0' + (num / 10 % 10) as u8, b'0' + (num % 10) as u8]);
        c.flags |= if r.below(10) == 0 { FLAG_SKIP } else { 0 } | if r.below(20) == 0 { FLAG_PRIORITY } else { 0 };
        ch.push(c);
    }
    let any = |r: &mut Rng| (r.below(3) == 0).then(|| ch[r.below(n as u32) as usize].num);
    let cfgs = (0..zones)
        .map(|_| {
            let (a, b) = (any(r), any(r));
            ZoneCfg { shown: true, resume: if r.below(4) == 0 { 1 + r.below(12) as u8 } else { 0 }, pri: [a, b.filter(|_| b != a)], ..ZoneCfg::default() }
        })
        .collect();
    Plug::new(&NAMES[..zones as usize], cfgs, ch)
}

fn events(r: &mut Rng, len: u32) -> Vec<Ev> {
    let mut v = std::vec![Ev::Set(Opt::Dual(r.below(2) == 0)), Ev::Set(Opt::Resume([1, 1, 2, 5, 11, 12][r.below(6) as usize])), Ev::Set(Opt::Prio(r.below(4) as u8)), Ev::Wait(300), Ev::Tap(Key::Side(2), 80)];
    fn tap(r: &mut Rng, k: Key) -> Ev {
        Ev::Tap(k, 30 + r.below(120))
    }
    while v.len() < len as usize {
        match r.below(56) {
            0..=9 => v.push(Ev::Wait(match r.below(4) {
                0 => r.below(100),
                1 => r.below(1_000),
                2 => r.below(6_000),
                _ => r.below(30_000),
            })),
            10..=21 => {
                let kind = match r.below(8) {
                    0 => Kind::WrongTone,
                    1 => Kind::NoTone,
                    2 => Kind::Flutter(40 + r.below(300)),
                    3 => Kind::Input,
                    _ => Kind::Right,
                };
                let ms = [200 + r.below(800), 1_000 + r.below(5_000), 5_000 + r.below(30_000)][r.below(3) as usize];
                v.push(Ev::Call { ch: r.below(65_536) as u16, after: r.below(2_000), ms, kind });
            }
            22 | 23 => v.push(tap(r, Key::Star)),
            24 => v.push(tap(r, Key::Hash)),
            25 | 26 => {
                let k = [Key::Up, Key::Down][r.below(2) as usize];
                v.push(tap(r, k));
            },
            27 | 28 => {
                let k = Key::Digit(r.below(5) as u8);
                v.push(tap(r, k));
            },
            29 | 30 => v.push(tap(r, Key::Menu)),
            31 => v.push(tap(r, [Key::Side(2), Key::Exit][v.len() % 2])),
            32 => {}
            33 => {
                v.push(Ev::Tap(Key::Ptt((r.below(5) == 0) as u8), 100 + r.below(3_000)));
                v.push(Ev::Wait(400));
                v.push(tap(r, Key::Side(2)));
            }
            34 if v.len() % 4 != 0 => v.push(Ev::Wait(r.below(3_000))),
            34 | 35 => {
                // home, and something there
                v.push(Ev::Tap(Key::Exit, 900));
                let k = [Key::Up, Key::Down, Key::Left, Key::Right, Key::VfoMem, Key::Slot, Key::Star][r.below(7) as usize];
                v.push(tap(r, k));
            }
            36 => {
                // impatient: the same key over and over
                let k = [Key::Side(2), Key::Star, Key::Up, Key::Exit, Key::Digit(2), Key::Menu, Key::Ptt(0)][r.below(7) as usize];
                for _ in 0..2 + r.below(6) {
                    v.push(tap(r, k));
                    v.push(Ev::Wait(r.below(120)));
                }
            }
            37 => v.push(Ev::Set(match r.below(7) {
                0 => Opt::Resume(1 + r.below(12) as u8),
                1 => Opt::Prio(r.below(6) as u8),
                2 => Opt::Inputs(r.below(2) == 0),
                3 => Opt::Dual(r.below(2) == 0),
                4 => Opt::Down(r.below(2) == 0),
                5 => Opt::ReturnHit(r.below(2) == 0),
                _ => Opt::Watch(r.below(3) as u8),
            })),
            40..=49 => {
                // a call, and a hand on the radio as the scan stops there
                v.push(Ev::Call { ch: r.below(65_536) as u16 | 1, after: r.below(500), ms: 2_000 + r.below(15_000), kind: [Kind::Right, Kind::Right, Kind::Right, Kind::Flutter(60 + r.below(200))][r.below(4) as usize] });
                v.push(Ev::Hit(12_000));
                v.push(Ev::Wait([0, r.below(300), r.below(6_000)][r.below(3) as usize]));
                match r.below(10) {
                    0..=2 => v.push(Ev::Tap(Key::Ptt(0), 200 + r.below(3_000))),
                    3 | 4 => v.push(tap(r, Key::Star)),
                    5 => v.push(tap(r, Key::Hash)),
                    6 => v.push(tap(r, Key::Up)),
                    7 => v.push(tap(r, Key::Side(2))),
                    8 => v.push(tap(r, Key::Exit)),
                    _ => {}
                }
            }
            _ => {
                // back to scanning
                v.push(Ev::Tap(Key::Exit, 900));
                v.push(Ev::Wait(300));
                v.push(tap(r, Key::Side(2)));
            }
        }
    }
    // home, and some quiet
    v.extend([Ev::Tap(Key::Exit, 900), Ev::Wait(40_000)]);
    v
}

fn play(seed: u64, evs: &[Ev], log: bool) -> (Result<(), String>, Stats, Vec<String>) {
    let mut r = Rng(seed ^ 0xC0DE);
    let st = codeplug(&mut r);
    let ui = [0, 10, 30, 60, 150][r.below(5) as usize];
    let start = {
        let ch = st.ch.borrow();
        ch[r.below(ch.len() as u32) as usize]
    };
    let (_, pos) = st.by_num(start.num).unwrap();
    let mut w = World::new(st, seed, ui, (start.zone, pos));
    w.log = log.then(Vec::new);
    for &e in evs {
        w.ev(e);
        if w.err.is_some() {
            break;
        }
    }
    (w.err.take().map_or(Ok(()), Err), w.stats, w.log.take().unwrap_or_default())
}

fn one(seed: u64, len: u32, small: bool) -> Result<Stats, String> {
    let evs = events(&mut Rng(seed ^ 0xE7E7), len);
    let run = |e: &[Ev]| std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| play(seed, e, false))).unwrap_or_else(|p| {
        let s = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| String::from(*s))).unwrap_or_default();
        (Err(format!("panic: {s}")), Stats::default(), Vec::new())
    });
    let (e, stats, _) = run(&evs);
    let Err(e) = e else { return Ok(stats) };
    if !small {
        return Err(format!("seed {seed}: {e}"));
    }
    // shrunk, still failing the same way (its first words)
    let same = |x: &str| x.split(": ").nth(1).map(|x| x.split(' ').take(4).collect::<Vec<_>>().join(" "));
    let small = super::props_modes::shrink(evs, |t| run(t).0.is_err_and(|x| same(&x) == same(&e)));
    let why = run(&small).0.err().unwrap_or(e);
    let list: Vec<String> = small.iter().map(|e| format!("  {e:?}")).collect();
    Err(format!("seed {seed}: {why}\n{} events after shrinking:\n{}", small.len(), list.join("\n")))
}

/// SCAN-1 to SCAN-30: a random operator at a scanning radio, a fixed set of seeds (see the module's head for what is
/// checked).
#[test]
fn a_random_operator_scans() {
    let n = std::env::var("FERRITE_FUZZ_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1u64).max(1) * 60;
    many(1, n, 60);
}

/// The long run: `OP_D_FROM` and `OP_D_SEEDS` say which seeds.
#[test]
#[ignore]
fn a_random_operator_scans_for_days() {
    let v = |k: &str, d| std::env::var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d);
    many(v("OP_D_FROM", 1_000), v("OP_D_SEEDS", 2_000), 150);
}

fn many(from: u64, n: u64, len: u32) {
    let mut t = Stats::default();
    let mut bad: Vec<String> = Vec::new();
    for seed in from..from + n {
        match one(seed, len, bad.len() < 6) {
            Ok(s) => {
                (t.ms, t.scan, t.dual) = (t.ms + s.ms, t.scan + s.scan, t.dual + s.dual);
                (t.hits, t.keys, t.ptt, t.ptt_hit, t.calls) = (t.hits + s.hits, t.keys + s.keys, t.ptt + s.ptt, t.ptt_hit + s.ptt_hit, t.calls + s.calls);
            }
            Err(e) => bad.push(e),
        }
    }
    std::println!("{n} seeds: {} min of radio, {} scanning, {} dual; {} calls, {} hits, {} keys, {} PTTs ({} on a hit)", t.ms / 60_000, t.scan / 60_000, t.dual / 60_000, t.calls, t.hits, t.keys, t.ptt, t.ptt_hit);
    assert!(bad.is_empty(), "{} of {n} seeds fail; the first:\n{}", bad.len(), bad.iter().take(60).cloned().collect::<Vec<_>>().join("\n\n"));
    assert!(t.hits > n as u32 && t.dual > 0 && t.ptt_hit > 0, "the operator did too little: {t:?}");
}

/// One seed with its log: `OP_D_SEED`, for looking into a failure.
#[test]
#[ignore]
fn replay() {
    let Some(seed) = std::env::var("OP_D_SEED").ok().and_then(|s| s.parse().ok()) else { return };
    let len = std::env::var("OP_D_LEN").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let evs = events(&mut Rng(seed ^ 0xE7E7), len);
    let (e, _, _) = play(seed, &evs, false);
    let same = |x: &str| x.split(": ").nth(1).map(|x| x.split(' ').take(4).collect::<Vec<_>>().join(" "));
    let Err(e) = e else { return };
    let small = super::props_modes::shrink(evs, |t| play(seed, t, false).0.is_err_and(|x| same(&x) == same(&e)));
    let (e, _, log) = play(seed, &small, true);
    let st = codeplug(&mut Rng(seed ^ 0xC0DE));
    for c in st.ch.borrow().iter().take(60) {
        std::println!("{:4} z{} {} tx {} {:?} rt {} tt {} m{} f{:x}", c.num, c.zone, c.rx, c.cfg.tx_of(c.rx), core::str::from_utf8(&c.name[..4]), c.cfg.rx_tone, c.cfg.tx_tone, c.cfg.mode, c.flags);
    }
    for z in &st.cfgs {
        std::println!("zone resume {} pri {:?}", z.resume, z.pri);
    }
    for l in log.iter().rev().take(20_000).rev() {
        std::println!("{l}");
    }
    std::println!("{e:?}");
}

/// Six channels in two zones, slot A on the first of "Home", the UI's passes about `ui_ms` apart.
fn small(ui_ms: u32, range: Option<RangePreset>) -> World {
    small_at(ui_ms, range, 0)
}

/// The same with the UI's passes falling otherwise (`seed`).
fn small_at(ui_ms: u32, range: Option<RangePreset>, seed: u64) -> World {
    let on = |num: u16, zone: u8, f: Freq10| channel(num, zone as ZoneId, f, "", DEFAULT_CFG);
    let mut ch = std::vec![on(0, 0, mhz(145)), on(1, 0, mhz(145) + 10_000), on(2, 0, mhz(145) + 20_000), on(3, 1, mhz(146)), on(4, 1, mhz(146) + 10_000), on(5, 1, mhz(146) + 20_000)];
    (ch[1].cfg.tx_tone, ch[1].cfg.power) = (885, 2);
    let mut st = Plug::new(&["Home", "Work"], std::vec![ZoneCfg::default(); 2], ch);
    st.range = range;
    let mut w = World::new(st, seed, ui_ms, (0, 0));
    w.app.set_watch(0);
    w.wait(2_000);
    w
}

impl World {
    /// Keys pressed for so long with so long between them, then nothing wrong so far.
    fn keys(&mut self, keys: &[(Key, u32, u32)]) {
        for &(k, down, gap) in keys {
            self.ev(Ev::Tap(k, down));
            self.wait(gap);
        }
        assert_eq!(self.err, None);
    }

    fn call(&mut self, f: Freq10, ms: u32) {
        let from = self.r.now;
        self.r.calls.push(Call { f, from, to: from.wrapping_add(ms), tone: 0, flutter: 0, num: None, free: 0, found: false });
    }
}

/// SCAN-3: SIDE2 and then at once 2: the screen says "Zone 2 added", and the scan goes through zone 2 too. The digit came
/// before the Radio task had reported the scan, and the list with zone 2 was never sent: the scan stayed in zone 1 to its end.
#[test]
fn a_zone_added_as_the_scan_starts_is_scanned() {
    let mut w = small(100, None);
    w.keys(&[(Key::Side(2), 40, 20), (Key::Digit(2), 40, 3_000)]);
    assert_eq!(w.app.radio.zones[0], 0b10);
    w.call(mhz(146) + 10_000, 5_000);
    w.wait(3_000);
    assert_eq!(w.app.scan_hit[0].ch, 5, "zone 2's call");
}

/// SCAN-6, SCAN-11: a scan of a range preset whose only frequencies are skipped with \* ends itself, and the receiver is back
/// on the VFO the screen shows.
#[test]
fn a_preset_scan_that_skips_its_last_frequency_leaves_the_receiver_on_the_vfo() {
    let p = RangePreset { name: Buf::from(b"Two"), start: mhz(145), end: mhz(145) + crate::slot::STEPS[1].0, step: 1, mode: 0, narrow: false, skips: 0, resume: 0 };
    let mut w = small(30, Some(p));
    let lo = mhz(145);
    let hi = lo + crate::slot::STEPS[1].0;
    w.app.set_vfo(0, lo);
    w.wait(500);
    crate::screens::scan::preset(&mut w.app, 0, &w.st);
    w.wait(500);
    for f in [lo, hi] {
        w.call(f, 3_000);
        w.wait(1_500);
        assert_eq!(w.app.scan_hit[0].f, f);
        w.keys(&[(Key::Star, 60, 2_000)]);
    }
    assert_eq!((w.app.scan_mask, w.r.scans[0].running()), (0, false), "it ended");
    assert_eq!(w.r.slots[0].freq, w.app.tuned_freq(0), "the receiver is on what the card shows");
}

/// SCAN-6, SCAN-19: Return to is "Start"; SIDE2 stops the scan on a call, and PTT comes at once after it. The scan is over, so
/// it transmits on the slot's own channel, not on the call's: the App took the stale news of the call for a scan still on it.
#[test]
fn ptt_right_after_side2_keys_the_slots_own_channel() {
    let mut w = small(100, None);
    w.app.set.scan_return_hit = false;
    w.keys(&[(Key::Side(2), 60, 1_000)]);
    w.call(mhz(145) + 20_000, 5_000);
    w.wait(1_500);
    assert_eq!(w.app.scan_hit[0].ch, 3);
    w.keys(&[(Key::Side(2), 40, 0), (Key::Ptt(0), 1_000, 1_000)]);
    let k = w.r.key_log.last().expect("keyed");
    assert_eq!((k.tx, w.app.slots[0].ch.unwrap().num), (mhz(145), 0));
}

/// SCAN-5, SCAN-28: a band scan with Resume "Stop", and a call two steps up as it starts: it stops there and ends within one pass
/// of the UI, which never saw it run. The slot's VFO moves onto the call all the same: the receiver was on it with the start's
/// frequency on the screen, and a PTT answered there.
#[test]
fn a_band_scan_over_before_the_ui_looks_moves_the_vfo() {
    for seed in 0..20 {
        let mut w = small_at(150, None, seed * 5); // (the clock from 1 s: not asleep)
        w.app.set.scan_resume = 12;
        let call = mhz(146) + 53_000;
        w.app.set_vfo(0, call - 2 * scan::band_range(call).step);
        w.wait(1_000);
        w.call(call, 20_000);
        w.keys(&[(Key::Side(2), 40, 3_000)]);
        assert_eq!((w.r.scans[0].running(), w.r.slots[0].freq), (false, call), "it ended on the call");
        assert_eq!(w.app.tuned_freq(0), call, "and the slot is there ({seed})");
    }
}

/// SCAN-6, CHAN-6, TX-4: PTT ends a scan just started; let go, one step to the next channel and PTT again at once: it goes out at
/// that channel's power. The last channel the scan asked for was answered all through the transmission, so the Radio task's queue
/// filled before the channel's power, and the key-up went ahead of it: the power of the channel before.
#[test]
fn ptt_right_after_a_channel_step_has_the_channels_power() {
    for gap in 0..100 {
        let mut w = small(150, None);
        w.keys(&[(Key::Side(2), 40, gap * 10), (Key::Ptt(0), 500, 0), (Key::Up, 30, 0), (Key::Ptt(0), 500, 1_000)]);
        let k = w.r.key_log.last().expect("keyed");
        assert_eq!((w.r.key_log.len(), k.tx, k.tone, k.power), (2, mhz(145) + 10_000, 885, 2), "{gap}");
    }
}

/// SCAN-17, SCAN-25: calls on two channels: # on the first, and the scan stops on the second at once. The screen names the
/// second, and # there skips that one. The list sent again for the first one's flag put the scan back at the first's place.
#[test]
fn a_hash_with_a_call_on_the_next_channel_too() {
    for seed in 0..20 {
        let mut w = small_at(100, None, seed * 5);
        w.call(mhz(145) + 10_000, 60_000);
        w.call(mhz(145) + 20_000, 60_000);
        w.keys(&[(Key::Side(2), 40, 2_000), (Key::Hash, 40, 1_500)]);
        let lv = w.r.live.slots[0];
        assert_eq!((lv.held, lv.freq, lv.chan), (true, mhz(145) + 20_000, 3), "on the third channel ({seed})");
        w.keys(&[(Key::Hash, 40, 400)]);
        assert!(!w.r.scans[0].on_hit(), "both skipped ({seed})");
    }
}

/// SCAN-17, SCAN-22: scan inputs on, and a repeater in use: # on the call on its input sets the channel's Skip flag. The scan
/// stopped on its output before the new list was there, and stayed for the whole call.
#[test]
fn a_hash_on_a_repeaters_input_skips_its_output_too() {
    let mut held = Vec::new();
    for seed in 0..40 {
        let mut w = small_at(150, None, seed * 5);
        {
            let mut ch = w.st.ch.borrow_mut();
            (ch[1].cfg.offset, ch[1].cfg.tx_tone) = (60_000, 0);
        }
        w.app.set.scan_tx = true;
        w.app.send_radio_settings();
        w.wait(500);
        w.call(mhz(145) + 70_000, 60_000);
        w.keys(&[(Key::Side(2), 40, 2_000)]);
        assert_eq!((w.app.scan_hit[0].f, w.app.scan_hit[0].ch), (mhz(145) + 70_000, 2), "on the input");
        w.call(mhz(145) + 10_000, 60_000);
        w.ev(Ev::Tap(Key::Hash, 40));
        w.wait(3_000);
        if w.r.scans[0].on_hit() {
            held.push(seed);
        }
    }
    assert!(held.is_empty(), "still on the skipped channel: {held:?}");
}

/// SCAN-12, SCAN-17, SCAN-30: Dual scan, on a 70 cm call, and the priority look stops on a 2 m call: # goes on without it. The
/// other receiver was waiting on that same channel from before the look, and stopped on it again for the whole call.
#[test]
fn a_hash_after_a_dual_scans_priority_look_holds() {
    let (mut again, mut looks) = (Vec::new(), 0);
    for seed in 0..40 {
        let mut w = small_at(100, None, seed * 5);
        w.st.ch.borrow_mut()[1].rx = mhz(446);
        w.st.cfgs[0].pri = [Some(2), None];
        (w.app.set.scan_prio, w.app.set.dual_scan) = (1, true);
        w.app.send_radio_settings();
        w.wait(500);
        w.call(mhz(446), 4_500);
        w.keys(&[(Key::Side(2), 40, 1_500)]);
        w.call(mhz(145) + 20_000, 60_000);
        w.wait(4_000);
        if w.app.scan_hit[0].ch != 3 {
            continue;
        }
        looks += 1;
        w.ev(Ev::Tap(Key::Hash, 40));
        w.wait(1_500);
        if w.r.scans[0].on_hit() && w.r.slots[0].freq == mhz(145) + 20_000 {
            again.push(seed);
        }
    }
    assert!(looks > 10, "{looks} looks stopped on the call");
    assert!(again.is_empty(), "on the skipped channel again: {again:?} of {looks}");
}

/// SCAN-12, SCAN-17: # on a call on the zone's priority channel, which is another zone's: the scan has it no more. It said
/// "skipped for every scan" and stopped there again at the next priority look.
#[test]
fn a_hash_on_a_priority_channel_holds() {
    let mut w = small(30, None);
    w.st.cfgs[0].pri = [Some(4), None];
    w.app.set.scan_prio = 1;
    w.call(mhz(146) + 10_000, 60_000);
    w.keys(&[(Key::Side(2), 60, 2_500)]);
    assert_eq!(w.app.scan_hit[0].ch, 5, "the priority look stops there");
    w.keys(&[(Key::Hash, 60, 6_000)]);
    assert_eq!((w.app.scan_mask, w.app.scan_hit[0].ch), (1, 0), "not again");
}

/// SCAN-3, SCAN-19: a zone goes out of the scan with its digit just as the scan stops on a call; the stop is that call's channel,
/// whatever is at its place in the new list, or a PTT goes out on another.
#[test]
fn a_zone_taken_out_as_the_scan_stops_names_the_right_channel() {
    for gap in 0..60 {
        let mut w = small(150, None);
        w.st.cfgs[0].pri = [Some(5), None];
        w.app.set.scan_prio = 0;
        w.keys(&[(Key::Side(2), 40, 500), (Key::Digit(2), 40, 1_000)]);
        w.call(mhz(146), 20_000);
        w.wait(gap * 5);
        w.keys(&[(Key::Digit(2), 20, 600)]);
        let h = w.app.scan_hit[0];
        if h.f != 0 {
            assert_eq!((h.f, h.ch), (mhz(146), 4), "gap {gap}");
        }
    }
}

/// SCAN-3, SCAN-30: Dual scan is on, a zone was added with its digit, and the digit takes it out again while the scan waits for
/// a channel of it (the UI was drawing). The scan goes on in the rest of the list. It waited for that channel for good: the
/// place was past the list's end, so the Radio task never asked for it, and `SCN` stayed up over a radio that heard nothing.
#[test]
fn a_dual_scan_waiting_for_a_channel_of_a_zone_taken_out_goes_on() {
    let (mut c, mut s) = (ChanScans::new(), [Scan::new(); 3]);
    let f = |p: u16| mhz(145) + p as u32 * 1_250;
    let tell = |c: &mut ChanScans, s: &mut [Scan; 3], x: RadioCmd, t: u32| c.cmd(&x, s, t);
    for x in [RadioCmd::DualScan(true), RadioCmd::ScanSet { slot: 0, len: 3 }, RadioCmd::ScanChans { slot: 0, from: 0, prio_s: 0 }] {
        tell(&mut c, &mut s, x, 0);
    }
    for pos in 0..2 {
        tell(&mut c, &mut s, RadioCmd::ScanEntry { slot: 0, pos, rx: f(pos) }, 0);
    }
    let mut t = 0;
    while s[0].pos() != 2 {
        t += 10;
        assert!(t < 1_000, "the scan comes to the third channel, which the UI hasn't told yet");
        c.tick(0, &mut s[0], t, false, Tone::Off);
    }
    tell(&mut c, &mut s, RadioCmd::ScanSet { slot: 0, len: 2 }, t);
    let end = t + 2_000;
    let mut steps = 0;
    while t < end {
        t += 10;
        for (slot, pos) in c.wants(&s).into_iter().flatten() {
            let rx = if pos < 2 { f(pos) } else { 0 };
            steps += tell(&mut c, &mut s, RadioCmd::ScanEntry { slot, pos, rx }, t).is_some() as u32;
        }
        steps += c.tick(0, &mut s[0], t, false, Tone::Off).tune.is_some() as u32;
    }
    assert!(steps > 10, "{steps} steps in 2 s; at place {} of 2", s[0].pos());
}

/// SCAN-19, MODE-6: PTT while the Radio task is slow and the scan's list has just gone out again, eight skips and four priority
/// channels in it: the queue was full and the slot's own frequency, then its other settings, dropped out of it. The key-up went
/// out on the right channel, and the radio listened on the scan's last step after it.
#[test]
fn a_key_up_behind_a_scans_list_keeps_the_slots_settings() {
    use ferrite_core::msg::{Param, RadioCmd as C};
    for scanning in [1u8, 2] {
        let mut w = small(100, None);
        w.keys(&[(Key::Side(2), 60, 1_000)]);
        while w.app.pop_cmd().is_some() {}
        for pos in 0..7 {
            for s in 0..2 {
                w.app.out.push(C::ScanSkipAt { slot: s, pos });
                w.app.out.push(C::ScanPrio { slot: s, k: 0, pos });
            }
        }
        w.app.scan_mask |= scanning;
        w.app.send_slot(0);
        w.app.scan_ptt(0, &w.st);
        w.app.out.push(C::TxPlan { tx: 1, region: 0, extend: false, confirmed: false });
        w.app.out.push(C::Transmit { slot: 0, on: true });
        let q: Vec<C> = core::iter::from_fn(|| w.app.out.pop()).collect();
        assert!(q.iter().any(|c| matches!(c, C::TuneSlot { slot: 0, .. })), "{q:?}");
        for p in [Param::Mode, Param::Bandwidth, Param::TxTone, Param::Power] {
            assert!(q.iter().any(|c| matches!(c, C::SlotParam { slot: 0, param, .. } if *param == p)), "{p:?}: {q:?}");
        }
        assert!(w.app.radio.refresh & 2 != 0, "slot B's list goes again");
    }
}

/// SCAN-11, SCAN-17: # twice while the UI is behind: the scan had left the call after the first and stopped on the next, and the
/// second skipped that one, for the rest of the scan and with nothing to show it. A skip is for the call it was pressed on.
#[test]
fn a_second_skip_that_comes_late_leaves_the_next_call_alone() {
    let mut w = small(100, None);
    w.keys(&[(Key::Side(2), 60, 1_000)]);
    w.call(mhz(145) + 20_000, 9_000);
    w.wait(1_500);
    assert_eq!((w.app.scan_hit[0].ch, w.app.hit_no[0]), (3, w.r.scans[0].hits));
    let c = RadioCmd::ScanSkip { slot: 0, hits: w.app.hit_no[0] };
    w.call(mhz(145) + 10_000, 9_000);
    w.r.cmd(c);
    w.wait(1_500);
    let next = (w.r.scans[0].hits, w.r.scans[0].pos(), w.r.scans[0].on_hit());
    assert!(next.2, "stopped on the next call");
    w.r.cmd(c);
    assert_eq!((w.r.scans[0].hits, w.r.scans[0].pos(), w.r.scans[0].on_hit()), next, "still there");
}
