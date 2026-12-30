//! The scan with everything else the radio does: a dual scan's pause of the watch (SCAN-30.5) against a small model of
//! the Radio task (its commands as `firmware/src/tasks/radio/cmd.rs` does them, the real scan and watch engines, a 10 ms
//! tick, the UI's tick after it).

use super::*;
use crate::chan::{channel, Channel, Table, FLAG_SKIP};
use crate::sample::Sample;
use crate::slot::DEFAULT_CFG;
use ferrite_core::scan::dual::{slots_allow, Read};
use ferrite_core::scan::{range_pos, band_range, ChanScans, Scan, Tone, Walk};
use ferrite_core::watch::{self, Watch};
use std::collections::BTreeSet;

struct Rig<'a, S: ChannelStore> {
    t: T,
    st: &'a S,
    cs: ChanScans,
    scans: [Scan; 3],
    watcher: Watch,
    /// As the Radio task has them.
    set: u8,
    active: u8,
    off: u8,
    aprs: u8,
    prio: u8,
    keyed: bool,
    tx_slot: u8,
    fm: bool,
    bcast: Option<u8>,
    chip: [Option<u8>; 2],
    /// When the mate's chip got its stop, and which.
    mate: (Freq10, u32),
    /// The slots a chip listened to since [`Rig::listened`].
    ears: u8,
    /// A dual scan ran on both chips since then.
    both: bool,
    /// The scan's stops since then, both chips'.
    stops: BTreeSet<Freq10>,
    /// A carrier here.
    call: Freq10,
}

impl<'a, S: ChannelStore> Rig<'a, S> {
    /// Slot A on zone `z`'s first channel, B and C on 2 m VFOs, Dual scan on, Watch `watch`.
    fn new(st: &'a S, z: u16, watch: u8) -> Self {
        let mut t = T::new();
        t.app.radio.tx_built = true;
        t.app.set_region(Some(ferrite_core::txplan::Region::Us), false);
        t.app.set.dual_scan = true;
        for (s, f) in [(1, 14_550_000), (2, 14_560_000)] {
            t.app.set_vfo(s, f);
        }
        t.app.set_watch(watch);
        t.app.set_channel(0, z, 0, st);
        let mut cs = ChanScans::new();
        cs.cmd(&RadioCmd::DualScan(true), &mut [Scan::new(); 3], 0);
        let mut r = Rig { t, st, cs, scans: [Scan::new(); 3], watcher: Watch::new(), set: 0, active: 0, off: 0, aprs: 0, prio: 0, keyed: false, tx_slot: 0, fm: false, bcast: None, chip: [None; 2], mate: (0, 0), ears: 0, both: false, stops: BTreeSet::new(), call: 0 };
        r.run(5_000);
        r
    }

    fn cmd(&mut self, c: RadioCmd) {
        let now = self.t.t;
        let live = &mut self.t.live.slots;
        if let Some((i, f)) = self.cs.cmd(&c, &mut self.scans, now) {
            live[i].freq = f;
        }
        match c {
            RadioCmd::TuneSlot { slot, freq } => {
                let i = slot as usize;
                self.scans[i].stop();
                self.cs.off(i);
                (live[i].freq, live[i].scanning, live[i].held) = (freq, false, false);
            }
            RadioCmd::Active(a) => self.active = a,
            RadioCmd::Watch(m) => self.set = m,
            RadioCmd::SlotOff(m) => self.off = m,
            RadioCmd::AprsSlot(m) => self.aprs = m,
            RadioCmd::Awake(m) => self.prio = m,
            RadioCmd::PauseWatch(s) => self.watcher.pause(now, s, 1 << self.tx_slot),
            RadioCmd::Transmit { slot, on } => {
                if on {
                    self.tx_slot = slot;
                }
                self.keyed = on;
            }
            RadioCmd::Broadcast(b) => self.fm = b != ferrite_core::msg::BroadcastCmd::Off,
            RadioCmd::BcastSlot(s) => self.bcast = s,
            RadioCmd::ScanChans { slot, .. } => (live[slot as usize].scanning, live[slot as usize].held) = (true, false),
            RadioCmd::Scan { slot, on } => {
                let i = slot as usize;
                (live[i].scanning, live[i].held) = (on, false);
                self.scans[i].stop();
                self.cs.off(i);
                if on {
                    let g = band_range(live[i].freq);
                    self.scans[i].fast = true;
                    self.scans[i].start(range_pos(&g, live[i].freq), now);
                }
            }
            RadioCmd::ScanSkip { slot, hits } if self.scans[slot as usize].hits == hits => {
                let i = slot as usize;
                let o = self.cs.skip_once(i, &mut self.scans[i], now);
                self.out(i, o);
            }
            _ => {}
        }
    }

    fn out(&mut self, i: usize, o: ferrite_core::scan::Out) {
        let s = &mut self.t.live.slots[i];
        if let Some(f) = o.tune {
            s.freq = f;
            self.stops.insert(f);
        }
        s.held = self.scans[i].on_hit();
        s.chan = if self.cs.is_on(i) { self.cs.shown(i, &self.scans[i]) + 1 } else { 0 };
        if o.hit.is_some() {
            (s.hits, s.last_hit, s.hit_chan) = (s.hits + 1, s.freq, s.chan);
        }
        if o.ended {
            (s.scanning, s.held) = (false, o.hit.is_some());
            self.cs.off(i);
        }
    }

    /// One tick of the Radio task, then the UI's.
    fn step(&mut self) {
        while let Some(c) = self.t.app.pop_cmd() {
            self.cmd(c);
        }
        self.t.t += 10;
        let now = self.t.t;
        if !self.keyed {
            let a = self.active as usize;
            // mate.rs `mate_allowed`
            let alone = (0..3).all(|i| i == a || !self.scans[i].running());
            let allowed = alone && !self.fm && slots_allow(self.set, self.active, self.off, self.aprs | self.prio);
            self.cs.dual_plan(a, &self.scans[a], now, allowed);
            self.both |= self.cs.dual_live(a);
            for i in 0..3 {
                if !self.scans[i].running() || !self.chip.contains(&Some(i as u8)) {
                    continue;
                }
                let open = self.t.live.slots[i].freq == self.call;
                let o = if self.cs.is_on(i) {
                    let mut o = self.cs.tick(i, &mut self.scans[i], now, open, Tone::Off);
                    if i == a {
                        let r = (self.mate.0 != 0).then_some(Read { stop: self.mate.0, at: self.mate.1, open: self.mate.0 == self.call, tone: Tone::Off, quiet: false });
                        o = self.cs.mate_tick(i, &mut self.scans[i], now, r).unwrap_or(o);
                    }
                    o
                } else {
                    let g = band_range(self.t.live.slots[i].freq);
                    self.scans[i].tick(&Walk::Range(g), now, open)
                };
                self.out(i, o);
            }
        }
        let freq = [0, 1, 2].map(|i| self.t.live.slots[i].freq);
        let steps = (0..3).fold(0, |m, i| m | (self.scans[i].running() as u8) << i);
        let off = self.off | self.bcast.map_or(0, |b| 1 << b);
        let c = watch::Cfg { set: self.set, active: self.active, freq, off, prio: self.prio, aprs: self.aprs, steps, ..Default::default() };
        let sq = self.chip.map(|s| s.is_some_and(|s| self.call != 0 && freq[s as usize] == self.call));
        let out = self.watcher.turn(now, &c, sq, [true; 2], self.keyed);
        self.chip = out.chip;
        for s in out.chip.into_iter().flatten() {
            self.ears |= 1 << s;
        }
        let a = self.active as usize;
        let lead = ferrite_core::freq::band(freq[a]).1;
        let m = self.cs.lend(a, &self.scans[a], Some(lead)).and_then(|l| l.tune).map_or(0, |x| x.0);
        if m != self.mate.0 {
            self.mate = (m, now);
            if m != 0 {
                self.stops.insert(m);
            }
        }
        for i in 0..3 {
            self.t.live.slots[i].squelch_open = self.watcher.open(i as u8);
            self.t.live.slots[i].carrier = self.t.live.slots[i].squelch_open;
        }
        self.t.live.set_wants(self.cs.wants(&self.scans));
        let live = self.t.live;
        self.t.app.tick(now, &live, self.st);
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.step();
        }
    }

    /// Which slots a chip listens to over the next 3 s.
    fn listened(&mut self) -> u8 {
        self.run(200);
        (self.ears, self.both) = (0, false);
        self.stops.clear();
        self.run(3_000);
        self.ears
    }

    fn down(&mut self, k: Key) {
        self.t.app.key_down(k, self.t.t, self.st);
    }

    fn up(&mut self, k: Key) {
        self.t.app.key_up(k, self.t.t, self.st);
    }

    fn tap(&mut self, k: Key) {
        self.down(k);
        self.run(80);
        self.up(k);
        self.run(100);
    }

    /// SIDE2 on home: the scan started, and home again with it running.
    fn scan(&mut self) {
        self.tap(Key::Side(2));
        assert!(matches!(self.t.app.screen(), Screen::Scan(_)));
        self.run(3_000);
        self.tap(Key::Exit);
        assert_eq!(self.t.app.screen(), Screen::Home);
        assert!(self.t.live.slots[self.active as usize].scanning);
    }

    fn state(&self, s: u8) -> &'static str {
        self.t.app.state(s, &self.t.live).0
    }

    /// What the UI says is watched is what the Radio task was told.
    fn agree(&self) -> (u8, u8) {
        (self.set | 1 << self.active, self.t.app.watch_mask() | 1 << self.t.app.active)
    }
}

static ZONES: [&[u8]; 2] = [b"Both", b"UHF"];
static CH: [Channel; 7] = [
    channel(0, 0, 14_652_000, "V1", DEFAULT_CFG),
    channel(1, 0, 14_700_000, "V2", DEFAULT_CFG),
    channel(2, 0, 14_710_000, "V3", DEFAULT_CFG),
    channel(3, 0, 44_600_000, "U1", DEFAULT_CFG),
    channel(4, 1, 44_610_000, "U2", DEFAULT_CFG),
    channel(5, 1, 44_620_000, "U3", DEFAULT_CFG),
    channel(6, 1, 44_630_000, "U4", DEFAULT_CFG),
];
static ST: Table<'static> = Table { zones: &ZONES, channels: &CH };

fn rig(watch: u8) -> Rig<'static, Table<'static>> {
    Rig::new(&ST, 0, watch)
}

// ---- what turned out right ----

/// SCAN-30.5: you start a dual scan with Watch A+B, and stop it with SIDE2, V/M, ◀▶ or PTT: B is paused while it runs on
/// both chips, and heard again after each of them.
#[test]
fn the_watch_comes_back_however_the_active_slots_scan_ends() {
    for k in [Key::Side(2), Key::VfoMem, Key::Right, Key::PTT] {
        let mut r = rig(1);
        assert_eq!(r.listened(), 0b011);
        r.scan();
        assert_eq!((r.listened(), r.both, r.state(1)), (0b001, true, "paused"));
        r.tap(k);
        r.run(1_500);
        r.tap(Key::Exit); // WATCH-16: a key ends the pause after a transmission
        assert!(!r.t.live.slots[0].scanning, "{k:?}");
        assert_eq!((r.listened(), r.state(1)), (0b011, "idle"), "{k:?}");
    }
}

/// SCAN-30.5, 0 1 6: Watch changed while it is paused is what comes back; Dual scan turned off gives it back at once.
#[test]
fn watch_and_dual_scan_changed_while_paused() {
    let mut r = rig(1);
    r.scan();
    r.t.app.set_watch(2);
    assert_eq!((r.listened(), r.state(2)), (0b001, "paused"));
    r.tap(Key::Side(2));
    assert_eq!(r.listened(), 0b111);
    let mut r = rig(1);
    r.scan();
    assert!(crate::screens::groups::change(&mut r.t.app, &[1, 6], 1));
    assert_eq!((r.listened(), r.both, r.state(1)), (0b011, false, "idle"));
    assert!(r.t.live.slots[0].scanning);
}

/// PWR-24.4, APRS-16, SSTV-1: Low Power Mode, APRS mode and the SSTV screen while the watch is paused: C has its receiver
/// at once, and the watch is back after each.
#[test]
fn low_power_aprs_and_sstv_while_paused() {
    let mut r = rig(1);
    r.scan();
    r.t.app.set.aprs_mode = true;
    r.t.app.c_follow();
    assert_eq!((r.listened(), r.both), (0b111, false));
    if !ferrite_core::model::NO_LPM {
        let mut r = rig(1);
        r.scan();
        r.t.app.set_lpm_mode(1);
        assert_eq!(r.listened(), 0b001);
        r.t.app.set_lpm_mode(0);
        assert_eq!((r.listened(), r.agree()), (0b011, (0b011, 0b011)));
    }
    let mut r = rig(1);
    r.scan();
    r.t.app.sstv_open(&ST);
    assert_eq!(r.listened(), 0b001);
    r.t.app.sstv_close(&ST);
    assert_eq!((r.listened(), r.agree()), (0b011, (0b011, 0b011)));
}

/// SCAN-17: # on the only UHF channel's call leaves one band: the watch is back at once, the scan going on.
#[test]
fn a_lasting_skip_of_a_bands_last_channel_gives_the_watch_back() {
    static ONE_LEFT: [Channel; 4] = [CH[0], CH[1], CH[2], Channel { flags: FLAG_SKIP, ..CH[3] }];
    let st = Table { zones: &ZONES, channels: &ONE_LEFT };
    let mut r = rig(1);
    r.scan();
    let mut r = Rig { st: &st, ..r }; // the store with the flag saved
    crate::chanscan::again(&mut r.t.app, 0);
    assert_eq!((r.listened(), r.both, r.state(1)), (0b011, false, "idle"));
}

/// NAV-5: SLOT all the way round to A while its dual scan runs: it is a dual scan again, and the watch still comes back.
#[test]
fn slot_all_the_way_round_and_back() {
    let mut r = rig(1);
    r.scan();
    for _ in 0..if crate::C_DATA_ONLY { 2 } else { 3 } {
        r.tap(Key::Slot);
    }
    assert_eq!((r.active, r.listened(), r.both), (0, 0b001, true));
    r.tap(Key::Side(2));
    assert_eq!(r.listened(), 0b011);
}

// ---- what didn't ----

/// SCAN-30.5: you dual scan on A, press SLOT to use B for a while, and the scan on A ends meanwhile (here SIDE2 on its scan
/// screen, BACK's way there). Back on A, with Watch A+B, B must be heard: its card says so.
#[test]
fn the_watch_comes_back_when_the_scan_ends_with_another_slot_active() {
    let mut r = rig(1);
    r.scan();
    r.tap(Key::Slot);
    r.tap(Key::Exit); // SCAN-1.1: A's scan screen
    assert!(matches!(r.t.app.screen(), Screen::Scan(s) if s.slot == 0));
    r.tap(Key::Side(2));
    r.run(2_000);
    assert!(!r.t.live.slots[0].scanning);
    while r.active != 0 {
        r.tap(Key::Slot);
    }
    let (state, ears) = (r.state(1), r.listened());
    assert_eq!((state, ears), ("idle", 0b011), "B's card says it is watched, and it is listened to");
}

/// WATCH-1: Watch A+B+C, a dual scan on A, SLOT to B: C is watched again (its card no longer says paused).
#[test]
fn a_watched_slot_is_heard_after_slot_leaves_the_dual_scan() {
    let mut r = rig(2);
    r.scan();
    r.tap(Key::Slot);
    let (state, ears) = (r.state(2), r.listened());
    assert_eq!((state, ears), ("idle", 0b111), "C's card says it is watched, and it is listened to");
}

/// WATCH-1: Watch off, a dual scan on A, SLOT to B: only B is listened to, as with Dual scan off; A's card says off.
#[test]
fn watch_off_stays_off_after_slot_leaves_the_dual_scan() {
    for dual in [false, true] {
        let mut r = rig(0);
        r.t.app.set.dual_scan = dual;
        r.t.app.out.push(RadioCmd::DualScan(dual));
        r.scan();
        r.tap(Key::Slot);
        assert_eq!((r.state(0), r.listened()), ("off", 0b010), "dual {dual}");
    }
}

/// SCAN-27, SCAN-30.5: a dual scan running, you start a range preset (SIDE2 in 0 1 4) on the same slot. That is an ordinary
/// scan on one chip: the watch comes back.
#[test]
fn a_range_preset_started_over_a_dual_scan_gives_the_watch_back() {
    let st = Sample::new();
    let z = (0..st.zones())
        .find(|&z| {
            let c = |hi| (0..st.zone_len(z)).filter_map(|i| st.zone_at(z, i)).any(|c| !c.skip() && !c.hf_mode_only() && c.rx > 6_400_000 && (c.rx > 30_000_000) == hi);
            c(false) && c(true) && st.zone_at(z, 0).is_some_and(|c| c.rx > 6_400_000)
        })
        .expect("a zone on both bands");
    let mut r = Rig::new(&st, z, 1);
    r.scan();
    assert_eq!((r.listened(), r.state(1)), (0b001, "paused"));
    crate::screens::scan::preset(&mut r.t.app, 0, &st);
    r.run(3_000);
    assert!(r.t.live.slots[0].scanning && !r.cs.is_on(0), "the preset's scan");
    let ears = r.listened();
    assert_eq!((r.both, r.state(1), ears), (false, "idle", 0b011));
}

/// WATCH-16.3: a dual scan on A, you call on B with PTT B: the reply on B is heard, as it is with Dual scan off.
#[test]
fn the_reply_to_a_ptt_b_call_is_heard() {
    for dual in [false, true] {
        let mut r = rig(1);
        r.t.app.set.dual_scan = dual;
        r.t.app.out.push(RadioCmd::DualScan(dual));
        r.scan();
        r.down(Key::Ptt(ferrite_core::keys::PTT_B));
        r.run(1_000);
        assert!(r.keyed && r.tx_slot == 1, "dual {dual}");
        r.up(Key::Ptt(ferrite_core::keys::PTT_B));
        r.run(500);
        assert!(!r.keyed);
        assert_ne!(r.listened() & 0b010, 0, "dual {dual}: B is listened to for the reply");
    }
}

/// SCAN-30.4, SCAN-30.5: \* on the only UHF channel's call: an ordinary scan of 2 m from there, so the watch comes back.
#[test]
fn a_skip_of_a_bands_last_channel_gives_the_watch_back() {
    let mut r = rig(1);
    r.scan();
    r.call = CH[3].rx;
    r.run(1_000);
    assert!(r.t.live.slots[0].held && r.t.live.slots[0].freq == CH[3].rx);
    r.tap(Key::Star);
    r.call = 0;
    let ears = r.listened();
    assert!(r.t.live.slots[0].scanning && !r.both, "an ordinary scan now");
    assert_eq!((ears, r.state(1)), (0b011, "idle"));
}

/// SCAN-30.4: broadcast FM on B, a dual scan on A with Watch A+B+C: the scan is an ordinary one, so C stays watched.
#[test]
fn a_scan_beside_broadcast_fm_leaves_the_watch() {
    let mut r = rig(2);
    r.t.app.set_vfo(1, 9_850_000);
    r.run(3_000);
    assert!(r.fm && r.bcast == Some(1));
    assert_eq!(r.listened() & 0b100, 0b100);
    r.scan();
    let ears = r.listened();
    assert!(!r.both, "one chip");
    assert_eq!((ears & 0b100, r.state(2)), (0b100, "idle"));
}

/// 0 1 6 turned on while a scan runs takes effect now, as turning it off does (and as 0 1 2 does).
#[test]
fn dual_scan_turned_on_during_a_scan() {
    let mut r = rig(1);
    r.t.app.set.dual_scan = false;
    r.t.app.out.push(RadioCmd::DualScan(false));
    r.scan();
    assert!(crate::screens::groups::change(&mut r.t.app, &[1, 6], 1));
    assert!(r.t.app.set.dual_scan);
    r.run(3_000);
    let ears = r.listened();
    assert_eq!((r.both, ears, r.state(1)), (true, 0b001, "paused"));
}

/// APRS-16, SCAN-30.5: a scan started with APRS mode on is an ordinary one; APRS mode off, it is a dual scan.
#[test]
fn aprs_turned_off_during_a_scan() {
    let mut r = rig(1);
    r.t.app.set.aprs_mode = true;
    r.t.app.c_follow();
    r.scan();
    assert_eq!((r.listened(), r.both), (0b111, false));
    r.t.app.set.aprs_mode = false;
    r.t.app.c_follow();
    r.run(3_000);
    assert_eq!((r.listened(), r.both), (0b001, true));
}

/// WATCH-10, SCAN-14: a scan on A with B on CB (27 MHz, the band relay). You press SLOT to B, listen for a moment, and press it
/// round to A: back on A the scan still stops on every channel of its zone.
#[test]
fn a_look_at_a_cb_slot_loses_no_channels() {
    let many: Vec<Channel> = (0..60u16).map(|i| channel(i, 0, if i < 30 { 14_400_000 } else { 44_000_000 } + i as u32 * 2_500, "C", DEFAULT_CFG)).collect();
    let st = Table { zones: &ZONES, channels: &many };
    for dual in [false, true] {
        let mut r = Rig::new(&st, 0, 0);
        r.t.app.set_vfo(1, 2_718_500);
        r.t.app.set.dual_scan = dual;
        r.t.app.out.push(RadioCmd::DualScan(dual));
        r.scan();
        r.run(12_000);
        r.stops.clear();
        r.run(12_000);
        assert_eq!(r.stops.len(), 60, "dual {dual}: every channel before");
        r.tap(Key::Slot);
        r.run(1_000);
        while r.active != 0 {
            r.tap(Key::Slot);
        }
        r.run(12_000);
        r.stops.clear();
        r.run(12_000);
        assert!(r.t.live.slots[0].scanning && r.both == dual, "dual {dual}");
        assert_eq!(r.stops.len(), 60, "dual {dual}: every channel after");
    }
}
