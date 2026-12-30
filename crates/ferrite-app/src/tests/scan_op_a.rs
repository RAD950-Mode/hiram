//! Everyday scanning and talking, as an operator does it (a review before 0.9.20): each test says what the
//! operator does and what they expect.

use super::*;
use crate::chan::{channel, Channel, ChannelStore, Table};
use crate::sample::Sample;
use crate::screens::scan as scr;
use crate::screens::Screen;
use crate::slot::{SlotCfg, DEFAULT_CFG};
use ferrite_core::scan::{ChanScans, Scan, Tone};
use ferrite_core::txplan::{Refusal, Region};

static ZONES: [&[u8]; 3] = [b"Club", b"Town", b"Hills"];
static CH: [Channel; 8] = [
    channel(0, 0, 14_652_000, "Start", SlotCfg { tx_tone: 885, power: 2, ..DEFAULT_CFG }),
    channel(1, 0, 14_750_000, "Call", DEFAULT_CFG),
    channel(2, 0, 14_694_000, "Repeater", SlotCfg { offset: -60_000, ..DEFAULT_CFG }),
    channel(3, 1, 14_730_000, "Town 1", DEFAULT_CFG),
    channel(4, 1, 14_731_000, "Town 2", DEFAULT_CFG),
    channel(5, 2, 14_740_000, "Hill 1", DEFAULT_CFG),
    channel(6, 2, 14_741_000, "Hill 2", DEFAULT_CFG),
    channel(7, 2, 14_742_000, "Hill 3", DEFAULT_CFG),
];

fn st() -> Table<'static> {
    Table { zones: &ZONES, channels: &CH }
}

fn ready() -> T {
    let mut t = T::new();
    t.app.radio.tx_built = true;
    t.app.set_region(Some(Region::Us), false);
    t
}

fn go(t: &mut T, st: &impl ChannelStore, ms: u32) {
    t.t += ms;
    let live = t.live;
    t.app.tick(t.t, &live, st);
}

fn tap(t: &mut T, st: &impl ChannelStore, k: Key) {
    t.app.key_down(k, t.t, st);
    go(t, st, 80);
    t.app.key_up(k, t.t, st);
    go(t, st, 50);
}

/// Slot `s`'s scan passing step `p` (0-based) at `f`.
fn passes(s: &mut SlotLive, p: u16, f: Freq10) {
    *s = SlotLive { freq: f, scanning: true, chan: p + 1, hits: s.hits, last_hit: s.last_hit, hit_chan: s.hit_chan, ..Default::default() };
}

/// Slot `s`'s scan stopped on a call at `p`, as the Radio task reports it (`chans`: a channel scan).
fn stops(s: &mut SlotLive, p: u16, f: Freq10, chans: bool) {
    let c = if chans { p + 1 } else { 0 };
    *s = SlotLive { freq: f, scanning: true, held: true, chan: c, hit_chan: c, hits: s.hits + 1, last_hit: f, squelch_open: true, carrier: true, rssi: -80, ..Default::default() };
}

/// The app with the engines the Radio task runs, joined as `firmware/src/tasks/radio/cmd.rs` and `tick.rs` join them (one
/// chip, a stop readable from 40 ms, a tone from 120 ms), and calls on the air: (frequency, tone, from, to).
struct Rig {
    t: T,
    cs: ChanScans,
    sc: [Scan; 3],
    calls: Vec<(Freq10, u16, u32, u32)>,
    since: u32,
    /// The stops tuned, in order, and those that counted as hits.
    tuned: Vec<Freq10>,
    hits: Vec<Freq10>,
}

impl Rig {
    fn new() -> Rig {
        Rig { t: ready(), cs: ChanScans::new(), sc: [Scan::new(); 3], calls: Vec::new(), since: 0, tuned: Vec::new(), hits: Vec::new() }
    }

    fn tune(&mut self, f: Freq10) {
        self.t.live.slots[0].freq = f;
        self.since = self.t.t;
        self.tuned.push(f);
    }

    fn out(&mut self, o: ferrite_core::scan::Out) {
        if let Some(f) = o.tune {
            self.tune(f);
        }
        let shown = self.cs.shown(0, &self.sc[0]) + 1;
        let sl = &mut self.t.live.slots[0];
        (sl.held, sl.chan) = (self.sc[0].on_hit(), shown);
        if o.hit.is_some() {
            (sl.hits, sl.last_hit, sl.hit_chan) = (sl.hits + 1, sl.freq, shown);
            self.hits.push(sl.freq);
        }
        if o.ended {
            (sl.scanning, sl.held) = (false, o.hit.is_some());
            self.cs.off(0);
        }
    }

    fn cmds(&mut self) {
        while let Some(c) = self.t.app.pop_cmd() {
            let now = self.t.t;
            if let Some((_, f)) = self.cs.cmd(&c, &mut self.sc, now) {
                self.tune(f);
            }
            match c {
                RadioCmd::ScanChans { slot: 0, .. } => {
                    let sl = &mut self.t.live.slots[0];
                    (sl.scanning, sl.held, sl.hits, sl.skips) = (true, false, 0, 0);
                }
                RadioCmd::Scan { slot: 0, on: false } | RadioCmd::TuneSlot { slot: 0, .. } => {
                    self.sc[0].stop();
                    self.cs.off(0);
                    let sl = &mut self.t.live.slots[0];
                    (sl.scanning, sl.held, sl.squelch_open, sl.carrier) = (false, false, false, false);
                    if let RadioCmd::TuneSlot { freq, .. } = c {
                        sl.freq = freq;
                    }
                }
                RadioCmd::ScanSkip { slot: 0, hits } if self.sc[0].hits == hits => {
                    let o = self.cs.skip_once(0, &mut self.sc[0], now);
                    self.out(o);
                }
                RadioCmd::ScanDir { slot: 0, up, .. } => {
                    let o = self.cs.dir(0, &mut self.sc[0], up, now);
                    self.out(o);
                }
                _ => {}
            }
        }
    }

    fn run(&mut self, st: &impl ChannelStore, ms: u32) {
        for _ in 0..ms / 10 {
            self.cmds();
            let (now, f) = (self.t.t, self.t.live.slots[0].freq);
            let call = self.calls.iter().find(|c| c.0 == f && (c.2..c.3).contains(&now)).filter(|_| now - self.since >= 40).copied();
            let look = self.cs.look(0, &self.sc[0]).map_or(0, |l| l.rx_tone);
            let tone = Tone::of(look, call.is_some_and(|c| c.1 == look) && now - self.since >= 120);
            if self.cs.is_on(0) {
                let o = self.cs.tick(0, &mut self.sc[0], now, call.is_some(), tone);
                self.out(o);
            }
            let sl = &mut self.t.live.slots[0];
            (sl.squelch_open, sl.carrier) = (call.is_some(), call.is_some());
            let wants = self.cs.wants(&self.sc);
            self.t.live.set_wants(wants);
            go(&mut self.t, st, 10);
        }
    }
}

// ---- what fails today ----

/// SCAN-17, SCAN-17.1: scan the 2 m preset, answer a call with PTT (that ends the scan), then scan the slot's zone with
/// SIDE2 and press # on a data channel. That channel is to be skipped for good; the finished preset scan's list isn't to
/// be touched. (PTT, the hit list's OK and a retune end a preset's scan without forgetting it.)
#[test]
fn hash_after_a_preset_scan_ended_by_ptt_skips_the_channel() {
    let st = Sample::new();
    let mut t = ready();
    scr::preset(&mut t.app, 0, &st);
    let p = st.data().preset(0).unwrap();
    stops(&mut t.live.slots[0], 0, p.start + 52_000, false);
    go(&mut t, &st, 100);
    t.app.key_down(Key::Ptt(0), t.t, &st);
    t.live.slots[0] = SlotLive { freq: p.start + 52_000, ..Default::default() };
    go(&mut t, &st, 2_000);
    t.app.key_up(Key::Ptt(0), t.t, &st);
    go(&mut t, &st, 5_000);
    assert_eq!(t.app.screen(), Screen::Home);
    let z = (0..st.zones()).find(|&z| st.zone_len(z) > 1).unwrap();
    t.app.set_channel(0, z, 0, &st);
    let c = st.zone_at(z, 1).unwrap();
    go(&mut t, &st, 100);
    tap(&mut t, &st, Key::Side(2));
    stops(&mut t.live.slots[0], 1, c.rx, true);
    go(&mut t, &st, 100);
    while t.app.pop_write().is_some() {}
    tap(&mut t, &st, Key::Hash);
    assert_eq!(st.data().preset(0).unwrap().skips, p.skips, "the preset's skip list is as it was");
    let w = t.app.pop_write();
    assert!(matches!(w, Some(ChanWrite::Put { ch, .. }) if ch.num == c.num && ch.skip()), "the channel's Skip flag: {w:?}");
}

/// SCAN-7, SCAN-17: likewise for a band scan after a preset's: # says "\* skips it once"; it adds nothing to the preset
/// scanned before.
#[test]
fn hash_on_a_band_scan_after_a_preset_scan_adds_nothing_to_it() {
    let st = Sample::new();
    let mut t = ready();
    scr::preset(&mut t.app, 0, &st);
    let p = st.data().preset(0).unwrap();
    passes(&mut t.live.slots[0], 0, p.start);
    go(&mut t, &st, 100);
    t.app.key_down(Key::Ptt(0), t.t, &st);
    t.live.slots[0] = SlotLive { freq: p.start, ..Default::default() };
    go(&mut t, &st, 500);
    t.app.key_up(Key::Ptt(0), t.t, &st);
    go(&mut t, &st, 5_000);
    t.app.set_vfo(0, 44_600_000);
    go(&mut t, &st, 100);
    tap(&mut t, &st, Key::Side(2));
    stops(&mut t.live.slots[0], 0, 44_700_000, false);
    go(&mut t, &st, 100);
    tap(&mut t, &st, Key::Hash);
    assert_eq!(st.data().preset(0).unwrap().skips, p.skips, "447.000 MHz isn't the 2 m preset's");
}

/// SCAN-26: ▼ during one scan turns that scan. Stopped, then SIDE2 again with 0 1 7 2 at Up: the new scan goes up.
#[test]
fn a_new_scan_starts_in_the_set_direction() {
    let mut r = Rig::new();
    r.t.app.set_channel(0, 2, 0, &st());
    r.run(&st(), 200);
    tap(&mut r.t, &st(), Key::Side(2));
    r.run(&st(), 1_000);
    tap(&mut r.t, &st(), Key::Down);
    r.run(&st(), 1_000);
    assert!(!r.sc[0].up(), "▼ turned it");
    tap(&mut r.t, &st(), Key::Side(2));
    r.run(&st(), 1_000);
    assert_eq!(r.t.app.screen(), Screen::Home);
    tap(&mut r.t, &st(), Key::Side(2));
    r.run(&st(), 1_000);
    assert!(r.t.live.slots[0].scanning);
    assert!(r.sc[0].up(), "0 1 7 2 says Up: {:?}", &r.tuned[r.tuned.len() - 5..]);
}

/// SCAN-22: scan inputs on, a repeater that sends 100.0 and wants 123.0: a mobile heard direct on the input sends 123.0
/// (what the radio itself sends there). The scan must stop on it, as it does on a repeater without a receive tone.
#[test]
fn a_user_on_a_split_tone_repeaters_input_stops_the_scan() {
    for (rx_tone, tx_tone) in [(0, 1230), (1230, 1230), (1000, 1230)] {
        let chans = [CH[0], channel(1, 0, 14_694_000, "Repeater", SlotCfg { offset: -60_000, rx_tone, tx_tone, ..DEFAULT_CFG }), CH[1]];
        let chans = [chans[0], chans[1], Channel { num: 2, ..chans[2] }];
        let st = Table { zones: &ZONES, channels: &chans };
        let mut r = Rig::new();
        r.t.app.set.scan_tx = true;
        r.cs.cmd(&RadioCmd::ScanTx(true), &mut r.sc, 0);
        r.t.app.set_channel(0, 0, 0, &st);
        r.run(&st, 200);
        tap(&mut r.t, &st, Key::Side(2));
        r.calls.push((14_634_000, 1230, 3_000, 13_000));
        r.run(&st, 10_000);
        assert!(r.tuned.contains(&14_634_000));
        assert_eq!(r.hits.first(), Some(&14_634_000), "receive tone {rx_tone}, sent tone {tx_tone}: a 10 s over on the input");
    }
}

/// SCAN-11 with scan inputs (SCAN-22): \* on a busy repeater, whose user is heard on the input as well: "Skipped for this
/// scan" is the channel, so the scan doesn't stop on it again a step later.
#[test]
fn star_on_a_repeater_skips_its_input_too() {
    let mut r = Rig::new();
    r.t.app.set.scan_tx = true;
    r.cs.cmd(&RadioCmd::ScanTx(true), &mut r.sc, 0);
    r.t.app.set_channel(0, 0, 0, &st());
    r.run(&st(), 200);
    tap(&mut r.t, &st(), Key::Side(2));
    r.calls.push((14_694_000, 0, 2_500, 60_000));
    r.calls.push((14_634_000, 0, 2_500, 60_000));
    r.run(&st(), 3_000);
    assert_eq!(r.hits, [14_694_000]);
    tap(&mut r.t, &st(), Key::Star);
    r.run(&st(), 3_000);
    assert_eq!(r.hits, [14_694_000], "the repeater was skipped, both its frequencies");
}

/// SCAN-3, SCAN-19: slot A scans its zone and Town (added with 2); the operator goes to slot B and starts a scan there
/// too. A goes on scanning Town: stopped on "Town 1", PTT on A transmits on Town 1 (it stayed on "Start").
#[test]
fn a_second_slots_scan_leaves_the_firsts_added_zones() {
    let mut t = ready();
    t.app.set_channel(0, 0, 0, &st());
    t.app.set_channel(1, 2, 0, &st());
    go(&mut t, &st(), 100);
    tap(&mut t, &st(), Key::Side(2));
    passes(&mut t.live.slots[0], 0, CH[0].rx);
    go(&mut t, &st(), 100);
    tap(&mut t, &st(), Key::Digit(2));
    assert_eq!(crate::chanscan::len(&t.app, 0, &st()), 5);
    tap(&mut t, &st(), Key::Exit);
    tap(&mut t, &st(), Key::Slot);
    while t.app.pop_cmd().is_some() {}
    tap(&mut t, &st(), Key::Side(2));
    passes(&mut t.live.slots[1], 0, CH[5].rx);
    go(&mut t, &st(), 100);
    let again = core::iter::from_fn(|| t.app.pop_cmd()).any(|c| matches!(c, RadioCmd::ScanSet { slot: 0, .. }));
    assert_eq!((crate::chanscan::len(&t.app, 0, &st()), again), (5, false), "A's list, and the Radio task isn't told of another");
    tap(&mut t, &st(), Key::Exit);
    for _ in 0..2 {
        if t.app.active() != 0 {
            tap(&mut t, &st(), Key::Slot); // twice on the RT-950 Pro, once on the RM-08
        }
    }
    assert_eq!(t.app.active(), 0);
    stops(&mut t.live.slots[0], 3, CH[3].rx, true);
    go(&mut t, &st(), 100);
    t.app.key_down(Key::Ptt(0), t.t, &st());
    assert_eq!(t.app.slot(0).ch.map(|c| c.num), Some(3), "answered on the channel that called");
}

/// SCAN-23: the hit list open with the second row chosen, the scan stops somewhere new as OK is pressed: OK goes to the
/// row that was chosen, not to its neighbour that slid under the cursor.
#[test]
fn a_new_hit_doesnt_change_the_row_chosen() {
    let mut t = ready();
    t.app.set_channel(0, 0, 0, &st());
    go(&mut t, &st(), 100);
    tap(&mut t, &st(), Key::Side(2));
    for p in [1u16, 2] {
        stops(&mut t.live.slots[0], p, CH[p as usize].rx, true);
        go(&mut t, &st(), 100);
        passes(&mut t.live.slots[0], 0, CH[0].rx);
        go(&mut t, &st(), 100);
    }
    tap(&mut t, &st(), Key::Menu);
    tap(&mut t, &st(), Key::Down);
    let chosen = |t: &T| match t.app.screen() {
        Screen::Scan(s) if s.list => t.app.radio.hits[s.sel as usize].ch,
        s => panic!("{}", s.name()),
    };
    assert_eq!(chosen(&t), 2, "Call's row");
    stops(&mut t.live.slots[0], 0, CH[0].rx, true);
    go(&mut t, &st(), 100);
    assert_eq!(chosen(&t), 2, "still Call's row");
}

/// SCAN-6, SCAN-19 with reverse (VFO-7): a VFO band scan with reverse left on stops on a call, heard there. SIDE2 keeps
/// the last hit, PTT answers: the receiver stays on that frequency.
#[test]
fn a_hit_with_reverse_on_stays_on_the_call() {
    for ptt in [false, true] {
        let mut t = ready();
        t.app.set_vfo(0, 14_694_000);
        t.app.set_vfo_cfg(0, SlotCfg { offset: -60_000, reverse: true, ..DEFAULT_CFG });
        go(&mut t, &st(), 100);
        assert!(t.cmds().contains(&RadioCmd::TuneSlot { slot: 0, freq: 14_634_000 }), "listening on the input");
        tap(&mut t, &st(), Key::Side(2));
        stops(&mut t.live.slots[0], 0, 14_622_000, false);
        go(&mut t, &st(), 100);
        t.cmds();
        if ptt { t.app.key_down(Key::Ptt(0), t.t, &st()) } else { tap(&mut t, &st(), Key::Side(2)) }
        let tuned: Vec<_> = t.cmds().into_iter().filter_map(|c| if let RadioCmd::TuneSlot { freq, .. } = c { Some(freq) } else { None }).collect();
        assert_eq!(tuned.last(), Some(&14_622_000), "PTT {ptt}: on the call, not a shift away from it");
    }
}

/// TX-21, SCAN-19: busy lockout on the channel the scan began on. PTT while the scan waits for a tone on another channel's
/// carrier (SCAN-20.4, up to 0.4 s a lap): the key-up is for the start channel, which that carrier isn't on, so it isn't
/// refused as busy.
#[test]
fn a_carrier_on_a_passed_step_isnt_the_start_channel_busy() {
    let chans = [Channel { cfg: SlotCfg { busy: 1, ..DEFAULT_CFG }, ..CH[0] }, Channel { cfg: SlotCfg { rx_tone: 1000, ..DEFAULT_CFG }, ..CH[1] }];
    let st = Table { zones: &ZONES, channels: &chans };
    let mut t = ready();
    t.app.set_channel(0, 0, 0, &st);
    go(&mut t, &st, 100);
    tap(&mut t, &st, Key::Side(2));
    passes(&mut t.live.slots[0], 1, chans[1].rx);
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (true, true);
    go(&mut t, &st, 20);
    t.app.key_down(Key::Ptt(0), t.t, &st);
    assert_eq!(t.app.slot(0).ch.map(|c| c.num), Some(0));
    assert!(!matches!(t.app.screen(), Screen::TxRefused(r) if r.why == Refusal::Busy), "refused for a carrier on another channel");
    assert_eq!(t.app.radio.keyed, Some(0));
}

/// TX-35: VOX never answers on an emergency frequency, and says so in a toast; on any other stop it answers. What counts
/// is where it would transmit (SCAN-19: the hit), not where the scan began.
#[test]
fn vox_answers_a_hit_when_the_scan_began_on_an_emergency_channel() {
    vox_on_a_hit(0, 1);
}

/// TX-35, the other way round: the scan stopped on the emergency channel.
#[test]
fn vox_on_an_emergency_hit_says_no_vox() {
    vox_on_a_hit(1, 0);
}

fn vox_on_a_hit(from: u16, to: u16) {
    let chans = [channel(0, 0, 40_602_500, "Beacon", DEFAULT_CFG), channel(1, 0, 14_750_000, "Call", DEFAULT_CFG)];
    let st = Table { zones: &ZONES, channels: &chans };
    let mut t = ready();
    t.app.set.vox = true;
    t.app.set.extend_tx = true;
    t.app.set_channel(0, 0, from, &st);
    go(&mut t, &st, 100);
    tap(&mut t, &st, Key::Side(2));
    tap(&mut t, &st, Key::Exit);
    stops(&mut t.live.slots[0], to, chans[to as usize].rx, true);
    go(&mut t, &st, 100);
    (t.live.slots[0].squelch_open, t.live.slots[0].carrier) = (false, false);
    go(&mut t, &st, 1_500);
    assert_eq!(t.app.screen(), Screen::Home);
    t.live.tx.voice = true;
    go(&mut t, &st, 20);
    if to == 0 {
        assert_eq!(t.app.radio.keyed, None);
        assert!(!matches!(t.app.screen(), Screen::Emergency(_)), "VOX opened the emergency prompt");
        assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"No VOX"));
    } else {
        assert_eq!(t.app.radio.keyed, Some(0), "the call is on 147.500, not on the beacon's: {:?}", t.app.toast.map(|x| x.head));
    }
}

/// SCAN-6.1: slot A's scan opened from home with B the active slot (BACK, SCAN-1.1). It ends by itself and the hint says
/// "SIDE2 Scan": that is A's scan again, not one on B.
#[test]
fn side2_on_an_ended_scan_starts_that_slots() {
    let mut t = ready();
    t.app.set_channel(0, 0, 0, &st());
    t.app.set_channel(1, 2, 0, &st());
    go(&mut t, &st(), 100);
    tap(&mut t, &st(), Key::Side(2));
    passes(&mut t.live.slots[0], 0, CH[0].rx);
    go(&mut t, &st(), 100);
    tap(&mut t, &st(), Key::Exit);
    tap(&mut t, &st(), Key::Slot);
    tap(&mut t, &st(), Key::Exit);
    assert!(matches!(t.app.screen(), Screen::Scan(s) if s.slot == 0));
    stops(&mut t.live.slots[0], 1, CH[1].rx, true);
    t.live.slots[0].scanning = false; // Resume "Stop"
    go(&mut t, &st(), 100);
    t.cmds();
    tap(&mut t, &st(), Key::Side(2));
    let started: Vec<_> = t.cmds().into_iter().filter_map(|c| if let RadioCmd::ScanChans { slot, .. } = c { Some(slot) } else { None }).collect();
    assert_eq!(started, [0]);
}

/// SCAN-27, SCAN-19: SIDE2 on a preset with 48 skips, and PTT at once, while they still go out (8 a tick): the
/// transmission ends the scan before it began, and none starts under it.
#[test]
fn ptt_while_a_preset_scan_starts_ends_it() {
    use crate::data::{Op, SKIP_CHUNK};
    let st = Sample::new();
    let mut t = ready();
    let p = st.data().preset(0).unwrap();
    for at in p.skips..40 {
        assert!(st.data().request(Op::PresetSkips { preset: 0, at, count: at + 1, f: [p.start + at as u32 * 2_500; SKIP_CHUNK] }));
    }
    scr::preset(&mut t.app, 0, &st);
    go(&mut t, &st, 20);
    t.cmds();
    t.app.key_down(Key::Ptt(0), t.t, &st);
    assert_eq!(t.app.radio.keyed, Some(0));
    for _ in 0..10 {
        go(&mut t, &st, 20);
    }
    assert!(!t.cmds().contains(&RadioCmd::Scan { slot: 0, on: true }), "a scan started under the transmission");
}

// ---- what turned out right ----

/// SCAN-19: PTT answers in the last moment of the resume wait, on the call; pressed twice, the second over is there too.
#[test]
fn ptt_late_in_the_wait_and_twice() {
    let mut r = Rig::new();
    r.t.app.set_channel(0, 0, 0, &st());
    r.run(&st(), 200);
    tap(&mut r.t, &st(), Key::Side(2));
    r.calls.push((CH[1].rx, 0, 2_000, 4_000));
    r.run(&st(), 7_300);
    assert_eq!((r.hits.as_slice(), r.sc[0].on_hit()), (&[CH[1].rx][..], true), "still waiting, 4.5 s after the drop");
    for _ in 0..2 {
        r.t.app.key_down(Key::Ptt(0), r.t.t, &st());
        let c = r.t.cmds();
        let plan = c.iter().rposition(|c| matches!(c, RadioCmd::TxPlan { tx, .. } if *tx == CH[1].rx)).expect("on the call");
        assert!(c[plan..].contains(&RadioCmd::Transmit { slot: 0, on: true }));
        go(&mut r.t, &st(), 60);
        r.t.app.key_up(Key::Ptt(0), r.t.t, &st());
        go(&mut r.t, &st(), 60);
        assert!(r.t.cmds().contains(&RadioCmd::Transmit { slot: 0, on: false }));
        assert_eq!(r.t.app.screen(), Screen::Home);
    }
}

/// KEY-7.2, SCAN-19: PTT B answers on slot B while A stands on a call: A's scan isn't ended and A isn't moved.
#[test]
fn ptt_b_leaves_as_scan() {
    let mut t = ready();
    t.app.set_channel(0, 0, 0, &st());
    t.app.set_channel(1, 2, 0, &st());
    go(&mut t, &st(), 100);
    tap(&mut t, &st(), Key::Side(2));
    stops(&mut t.live.slots[0], 1, CH[1].rx, true);
    go(&mut t, &st(), 100);
    t.cmds();
    t.app.key_down(Key::Ptt(ferrite_core::keys::PTT_B), t.t, &st());
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::Transmit { slot: 1, on: true }) && !c.iter().any(|c| matches!(c, RadioCmd::Scan { .. } | RadioCmd::TuneSlot { .. })), "{c:?}");
    t.app.key_up(Key::Ptt(ferrite_core::keys::PTT_B), t.t, &st());
    go(&mut t, &st(), 100);
    assert!(scr::reopen(&mut t.app), "A still scans");
    assert_eq!(t.app.slot(0).ch.map(|c| c.num), Some(0));
}

/// SCAN-11: \* pressed twice in a hurry skips one channel, and the scan is on the next stop, not two further.
#[test]
fn a_double_star_skips_one() {
    let mut r = Rig::new();
    r.t.app.set_channel(0, 2, 0, &st());
    r.run(&st(), 200);
    tap(&mut r.t, &st(), Key::Side(2));
    r.calls.push((CH[6].rx, 0, 2_000, 60_000));
    r.run(&st(), 3_000);
    assert_eq!(r.hits, [CH[6].rx]);
    let from = r.tuned.len();
    for _ in 0..2 {
        r.t.app.key_down(Key::Star, r.t.t, &st());
        r.t.app.key_up(Key::Star, r.t.t, &st());
    }
    r.run(&st(), 1_000);
    assert_eq!(r.tuned[from], CH[7].rx);
    assert_eq!((r.sc[0].skips, r.hits.len()), (1, 1));
    assert!(!r.tuned[from..].contains(&CH[6].rx), "left out from here on");
}

/// SCAN-5: every resume rule holds through the call and waits its own time after it.
#[test]
fn every_resume_choice() {
    for (code, wait) in [(1u8, Some(1_000)), (5, Some(5_000)), (10, Some(10_000)), (11, Some(2_000)), (12, None)] {
        let mut r = Rig::new();
        r.t.app.set.scan_resume = code;
        r.t.app.set_channel(0, 2, 0, &st());
        r.run(&st(), 200);
        tap(&mut r.t, &st(), Key::Side(2));
        r.calls.push((CH[6].rx, 0, 2_000, 9_000));
        while r.t.t < 9_050 {
            r.run(&st(), 10);
        }
        assert_eq!(r.hits, [CH[6].rx]);
        let n = r.tuned.len();
        match wait {
            Some(w) => {
                r.run(&st(), w - 100);
                assert_eq!(r.tuned.len(), n, "code {code}: still there");
                r.run(&st(), 300);
                assert!(r.tuned.len() > n, "code {code}: gone on");
            }
            None => {
                r.run(&st(), 20_000);
                assert!(!r.t.live.slots[0].scanning);
                assert_eq!(r.t.app.slot(0).ch.map(|c| c.num), Some(6), "the slot is on the call");
            }
        }
    }
}

/// TX-20, SCAN-19: PTT on a receive-only channel's call: refused, on that channel, nothing sent, the scan ended.
#[test]
fn ptt_on_a_receive_only_hit_sends_nothing() {
    let chans = [CH[0], Channel { flags: crate::chan::FLAG_RX_ONLY, ..CH[1] }];
    let st = Table { zones: &ZONES, channels: &chans };
    let mut t = ready();
    t.app.set_channel(0, 0, 0, &st);
    go(&mut t, &st, 100);
    tap(&mut t, &st, Key::Side(2));
    stops(&mut t.live.slots[0], 1, chans[1].rx, true);
    go(&mut t, &st, 100);
    t.cmds();
    t.app.key_down(Key::Ptt(0), t.t, &st);
    assert!(matches!(t.app.screen(), Screen::TxRefused(r) if r.why == Refusal::RxOnlyChannel));
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::Scan { slot: 0, on: false }) && !c.iter().any(|c| matches!(c, RadioCmd::Transmit { .. })), "{c:?}");
}
