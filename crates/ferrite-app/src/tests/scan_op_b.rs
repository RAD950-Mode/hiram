//! What is scanned, changing under the scan (manual chapter 14), as an operator does it: keys in, the scan's own
//! engine ([`ChanScans`], the Radio task's) on made-up air, and what the slot stops on.

use super::*;
use crate::chan::{channel, Channel, ChannelStore, Name, ZoneId, FLAG_PRIORITY, FLAG_SKIP, NO_ZONE};
use crate::data::{Data, Fix, Op, Pos, RangePreset, ZoneCfg, SKIP_CHUNK};
use crate::local::LOCAL;
use crate::slot::{SlotCfg, DEFAULT_CFG};
use core::cell::{Cell, RefCell};
use ferrite_core::msg::Param;
use ferrite_core::scan::{ChanScans, Out, Scan, Tone};

const Z: u32 = 14_600_000;

/// A store as the radio's: channels in number order, zone settings and presets, the channels' version moving only with a
/// channel record.
struct St {
    ch: RefCell<Vec<Channel>>,
    cfg: RefCell<Vec<ZoneCfg>>,
    presets: RefCell<Vec<(RangePreset, Vec<Freq10>)>>,
    pos: RefCell<Vec<(u16, Pos)>>,
    fix: Cell<Option<Fix>>,
    cver: Cell<u32>,
    reads: Cell<u32>,
}

static NAMES: [&str; 12] = ["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "Eleven", "Twelve"];

impl St {
    fn new(ch: &[Channel]) -> St {
        St { ch: RefCell::new(ch.to_vec()), cfg: RefCell::new(std::vec![ZoneCfg { shown: true, dwell: 255, ..Default::default() }; 12]), presets: Default::default(), pos: Default::default(), fix: Cell::new(None), cver: Cell::new(1), reads: Cell::new(0) }
    }
    /// A channel as an edit, Console or the terminal writes it.
    fn put(&self, c: Channel) {
        self.del(c.num);
        self.ch.borrow_mut().push(c);
        self.ch.borrow_mut().sort_by_key(|c| c.num);
        self.cver.set(self.cver.get() + 1);
    }
    fn del(&self, n: u16) {
        self.ch.borrow_mut().retain(|c| c.num != n);
        self.cver.set(self.cver.get() + 1);
    }
    fn write(&self, w: ChanWrite) {
        match w {
            ChanWrite::Put { ch, from } => {
                if let Some(n) = from {
                    self.del(n);
                }
                self.put(ch);
            }
            ChanWrite::Delete(n) => self.del(n),
            w => panic!("{w:?}"),
        }
    }
}

impl ChannelStore for St {
    fn zones(&self) -> ZoneId {
        NAMES.len() as ZoneId
    }
    fn zone_name(&self, z: ZoneId) -> Option<Name> {
        NAMES.get(z as usize).map(|n| Name::from(n.as_bytes()))
    }
    fn zone_len(&self, z: ZoneId) -> u16 {
        self.ch.borrow().iter().filter(|c| c.zone == z).count() as u16
    }
    fn zone_at(&self, z: ZoneId, i: u16) -> Option<Channel> {
        self.reads.set(self.reads.get() + 1);
        self.ch.borrow().iter().filter(|c| c.zone == z).nth(i as usize).copied()
    }
    fn count(&self) -> u16 {
        self.ch.borrow().len() as u16
    }
    fn get(&self, n: u16) -> Option<Channel> {
        self.ch.borrow().iter().find(|c| c.num == n).copied()
    }
    fn position(&self, n: u16) -> Option<Pos> {
        self.pos.borrow().iter().find(|p| p.0 == n).map(|p| p.1)
    }
    fn chan_version(&self) -> u32 {
        self.cver.get()
    }
    fn data(&self) -> &dyn Data {
        self
    }
}

impl Data for St {
    fn fix(&self) -> Option<Fix> {
        self.fix.get()
    }
    fn zone_cfg(&self, z: ZoneId) -> ZoneCfg {
        self.cfg.borrow().get(z as usize).copied().unwrap_or_default()
    }
    fn presets(&self) -> u8 {
        self.presets.borrow().len() as u8
    }
    fn preset(&self, i: u8) -> Option<RangePreset> {
        self.presets.borrow().get(i as usize).map(|p| RangePreset { skips: p.1.len() as u8, ..p.0 })
    }
    fn preset_skip(&self, i: u8, j: u8) -> Option<Freq10> {
        self.presets.borrow().get(i as usize)?.1.get(j as usize).copied()
    }
    fn request(&self, op: Op) -> bool {
        match op {
            Op::PresetSkips { preset, at, f, .. } => {
                let _: [Freq10; SKIP_CHUNK] = f;
                let mut p = self.presets.borrow_mut();
                assert_eq!(p[preset as usize].1.len(), at as usize);
                p[preset as usize].1.push(f[0]);
            }
            Op::DeletePreset(i) => _ = self.presets.borrow_mut().remove(i as usize),
            Op::DeleteChannel(n) => self.del(n),
            _ => return false,
        }
        true
    }
}

/// The radio: the App, and the Radio task's channel scans on the air given.
struct Rig {
    t: T,
    st: St,
    chans: ChanScans,
    scans: [Scan; 3],
    /// Who is on the air: a frequency and the tone sent.
    air: Vec<(Freq10, u16)>,
    /// Each stop: the channel the scan screen gives for it, and the frequency.
    stops: Vec<(u16, Freq10)>,
    /// Each frequency the slot listened on.
    heard: Vec<Freq10>,
    /// What went to the Radio task.
    sent: Vec<RadioCmd>,
}

impl Rig {
    fn new(ch: &[Channel]) -> Rig {
        let t = T::new();
        t.app.set.scan_resume = 11; // on when the carrier drops: 2 s after
        Rig { t, st: St::new(ch), chans: ChanScans::new(), scans: [Scan::new(); 3], air: Vec::new(), stops: Vec::new(), heard: Vec::new(), sent: Vec::new() }
    }

    fn out(&mut self, i: usize, o: Out) {
        let s = &mut self.t.live.slots[i];
        if let Some(f) = o.tune {
            s.freq = f;
            self.heard.push(f);
        }
        s.held = self.scans[i].on_hit();
        s.chan = if self.chans.is_on(i) { self.chans.shown(i, &self.scans[i]) + 1 } else { 0 };
        if o.hit.is_some() {
            (s.hits, s.last_hit, s.hit_chan) = (s.hits.wrapping_add(1), s.freq, s.chan);
        }
        if o.ended {
            (s.scanning, s.held) = (false, o.hit.is_some());
            self.chans.off(i);
        }
    }

    /// As firmware/src/tasks/radio/cmd.rs does it.
    fn cmd(&mut self, c: RadioCmd) {
        let now = self.t.t;
        self.sent.push(c);
        if let Some((i, f)) = self.chans.cmd(&c, &mut self.scans, now) {
            self.t.live.slots[i].freq = f;
            self.heard.push(f);
        }
        match c {
            RadioCmd::ScanChans { slot, .. } => {
                let s = &mut self.t.live.slots[slot as usize];
                (s.scanning, s.held, s.hits) = (true, false, 0);
            }
            RadioCmd::TuneSlot { slot, freq } => {
                let i = slot as usize;
                self.scans[i].stop();
                self.chans.off(i);
                let s = &mut self.t.live.slots[i];
                (s.freq, s.scanning, s.held) = (freq, false, false);
            }
            RadioCmd::Scan { slot, on } => {
                let i = slot as usize;
                (self.t.live.slots[i].scanning, self.t.live.slots[i].held) = (on, false);
                self.scans[i].stop();
                self.chans.off(i);
            }
            RadioCmd::ScanSkip { slot, hits } if self.chans.is_on(slot as usize) && self.scans[slot as usize].hits == hits => {
                let o = self.chans.skip_once(slot as usize, &mut self.scans[slot as usize], now);
                self.out(slot as usize, o);
            }
            RadioCmd::ScanDir { slot, up, .. } if self.chans.is_on(slot as usize) => {
                let o = self.chans.dir(slot as usize, &mut self.scans[slot as usize], up, now);
                self.out(slot as usize, o);
            }
            _ => {}
        }
    }

    fn drain(&mut self) {
        while let Some(w) = self.t.app.pop_write() {
            self.st.write(w);
        }
        while let Some(c) = self.t.app.pop_cmd() {
            self.cmd(c);
        }
    }

    /// 10 ms: the app's tick, its commands, the Radio task's.
    fn step(&mut self) {
        self.t.t += 10;
        let live = self.t.live;
        self.t.app.tick(self.t.t, &live, &self.st);
        self.drain();
        for i in 0..3 {
            if !self.chans.is_on(i) {
                continue;
            }
            let f = self.t.live.slots[i].freq;
            let on = self.air.iter().find(|a| a.0 == f).copied();
            let want = self.chans.look(i, &self.scans[i]).map_or(0, |l| l.rx_tone);
            let o = self.chans.tick(i, &mut self.scans[i], self.t.t, on.is_some(), Tone::of(want, on.is_some_and(|a| a.1 == want)));
            let hit = o.hit;
            self.out(i, o);
            let s = &mut self.t.live.slots[i];
            (s.squelch_open, s.carrier) = (on.is_some() && s.held, on.is_some() && s.held);
            if let Some(p) = hit {
                let p = if self.chans.tx { p / 2 } else { p };
                let c = crate::chanscan::at(&self.t.app, i as u8, p, &self.st).map_or(0xFFFF, |c| c.num);
                self.stops.push((c, f));
            }
        }
        self.t.live.set_wants(self.chans.wants(&self.scans));
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.step();
        }
    }

    fn tap(&mut self, k: Key) {
        self.t.app.key_down(k, self.t.t, &self.st);
        self.run(60);
        self.t.app.key_up(k, self.t.t, &self.st);
        self.run(60);
    }

    /// Slot A on the zone's first channel, SIDE2.
    fn scan(&mut self, z: ZoneId) {
        self.t.app.set_channel(0, z, 0, &self.st);
        self.run(50);
        self.tap(Key::Side(2));
        // the longest list is read a part a tick: a third of a second at most
        for _ in 0..30 {
            if !self.t.live.slots[0].scanning {
                self.run(10);
            }
        }
        assert!(self.t.live.slots[0].scanning, "scanning");
        assert!(matches!(self.t.app.screen(), Screen::Scan(_)));
    }

    fn held(&self) -> bool {
        self.t.live.slots[0].held
    }

    /// Until the scan stops somewhere, 10 s at most.
    fn stop(&mut self) {
        for _ in 0..1000 {
            if self.held() {
                self.run(20);
                return;
            }
            self.step();
        }
        panic!("no stop: heard {:?}", &self.heard[self.heard.len().saturating_sub(12)..]);
    }

    fn toast(&self) -> std::string::String {
        self.t.app.toast.map_or(Default::default(), |t| std::format!("{} / {}", core::str::from_utf8(t.head.as_bytes()).unwrap(), core::str::from_utf8(t.body.as_bytes()).unwrap()))
    }
}

/// Channel `n` in zone index `z` on 146.000 MHz + n x 20 kHz.
fn c(n: u16, z: ZoneId) -> Channel {
    channel(n, z, f(n), "Ch", DEFAULT_CFG)
}

fn f(n: u16) -> Freq10 {
    Z + n as u32 * 2_000
}

/// Zones 1, 2 and 3 with three channels each: numbers 0-2, 10-12, 20-22.
fn three() -> Rig {
    Rig::new(&[c(0, 0), c(1, 0), c(2, 0), c(10, 1), c(11, 1), c(12, 1), c(20, 2), c(21, 2), c(22, 2)])
}

// ---- what fails ----

/// SCAN-11, SCAN-3: scanning zone 1 with zone 3 added, stopped on a noisy channel of zone 3, the operator adds zone 2
/// (its channels go in front of zone 3's) and then presses \* on the noise. The noisy channel is what is skipped, and
/// nothing else is.
#[test]
fn star_after_a_zone_was_added_skips_the_call_it_is_on() {
    let mut r = three();
    r.scan(0);
    r.tap(Key::Digit(3));
    r.air.push((f(20), 0));
    r.stop();
    r.tap(Key::Digit(2));
    r.run(100);
    assert!(r.held(), "still on it");
    r.tap(Key::Star);
    r.stops.clear();
    r.heard.clear();
    r.run(5_000);
    assert_eq!(r.stops, [], "skipped for this scan");
    assert!([10, 11, 12, 21, 22].iter().all(|&n| r.heard.contains(&f(n))), "the others are scanned: {:?}", r.heard);
}

/// SCAN-12, SCAN-25: the same, or a channel stored below the call's by Console: the scan holds the call and looks at the
/// priority channel; after the look it is on the call again, not on whatever has its old place in the list.
#[test]
fn a_look_after_the_list_moved_comes_back_to_the_call() {
    let mut r = Rig::new(&[Channel { flags: FLAG_PRIORITY, ..c(0, 0) }, c(2, 0), c(5, 0), c(6, 0)]);
    r.t.app.set.scan_prio = 1;
    r.scan(0);
    r.air.push((f(5), 0));
    r.stop();
    r.st.put(c(3, 0));
    r.heard.clear();
    r.run(3_000);
    assert!(r.heard.contains(&f(0)), "it looked at the priority channel");
    let rest: Vec<_> = r.heard.iter().filter(|&&x| x != f(0) && x != f(5)).collect();
    assert!(rest.is_empty(), "the call was left for {rest:?} while it was still there");
}

/// SCAN-3, impatience: the zone added has a channel that never shuts up, so its digit again takes the zone out. The
/// scan isn't left listening to it.
#[test]
fn removing_the_zone_leaves_its_call() {
    let mut r = three();
    r.scan(0);
    r.tap(Key::Digit(3));
    r.air.push((f(21), 0));
    r.stop();
    r.tap(Key::Digit(3));
    r.run(1_000);
    assert!(!r.held(), "zone 3 was removed and the scan still sits on its channel");
}

/// SCAN-17, SCAN-10: a range preset's scan ended by OK on one of its hits (or PTT); later SIDE2 scans the VFO's band.
/// That is a band scan: # on its hit says there is no list, and no preset gets it.
#[test]
fn hash_on_a_later_band_scan_isnt_the_old_presets() {
    let mut wrong = Vec::new();
    for by_ptt in [false, true] {
        let mut r = Rig::new(&[]);
        let p = RangePreset { name: ferrite_ui::text::Buf::from(b"Marine"), start: 15_600_000, end: 16_200_000, step: 7, mode: 0, narrow: false, skips: 0, resume: 0 };
        r.st.presets.borrow_mut().push((p, Vec::new()));
        crate::screens::scan::preset(&mut r.t.app, 0, &r.st);
        r.run(300);
        let call = |r: &mut Rig, f: Freq10| {
            r.t.live.slots[0] = SlotLive { freq: f, scanning: true, held: true, hits: r.t.live.slots[0].hits + 1, last_hit: f, squelch_open: true, carrier: true, ..Default::default() };
            r.run(100);
        };
        call(&mut r, 15_680_000);
        if by_ptt {
            r.tap(Key::Ptt(0));
        } else {
            r.tap(Key::Menu); // the hits
            r.tap(Key::Menu); // OK: the VFO there
        }
        r.run(5_000);
        assert!(!r.t.live.slots[0].scanning);
        r.t.app.go_home();
        r.t.app.set_vfo(0, 14_652_000); // on 2 m now
        r.run(100);
        r.tap(Key::Side(2));
        call(&mut r, 14_700_000);
        r.tap(Key::Hash);
        if !r.st.presets.borrow()[0].1.is_empty() {
            wrong.push((by_ptt, r.toast()));
        }
    }
    assert!(wrong.is_empty(), "147 MHz went into Marine's skipped list (by PTT, toast): {wrong:?}");
}

/// SCAN-17: a range preset deleted (from the menus or Console) while another one's scan runs: # adds the hit to the one
/// being scanned, not to the one that took its place.
#[test]
fn hash_after_a_preset_was_deleted_goes_to_the_one_scanned() {
    let mut r = Rig::new(&[]);
    for (n, lo, hi) in [("Air", 11_800_000, 13_600_000), ("Marine", 15_600_000, 16_200_000), ("UHF", 44_000_000, 45_000_000)] {
        r.st.presets.borrow_mut().push((RangePreset { name: ferrite_ui::text::Buf::from(n.as_bytes()), start: lo, end: hi, step: 7, mode: 0, narrow: false, skips: 0, resume: 0 }, Vec::new()));
    }
    crate::screens::scan::preset(&mut r.t.app, 1, &r.st);
    r.run(300);
    assert!(r.st.request(Op::DeletePreset(0)));
    r.t.live.slots[0] = SlotLive { freq: 15_680_000, scanning: true, held: true, hits: 1, last_hit: 15_680_000, squelch_open: true, carrier: true, ..Default::default() };
    r.run(100);
    r.tap(Key::Hash);
    let p = r.st.presets.borrow();
    assert_eq!((&p[0].1[..], &p[1].1[..]), (&[15_680_000][..], &[][..]), "Marine's, not UHF's");
}

/// SCAN-20.3: eight *nuisance* skips are held. Channels skipped for good with # have their flag and take none of those
/// places: \* after a good clean-up still skips.
#[test]
fn hashes_dont_use_up_the_stars() {
    let mut r = Rig::new(&(0..14).map(|n| c(n, 0)).collect::<Vec<_>>());
    r.scan(0);
    for n in 1..=8 {
        r.air = std::vec![(f(n), 0)];
        r.stop();
        r.tap(Key::Hash);
    }
    r.run(500);
    r.air = std::vec![(f(10), 0)];
    r.stop();
    r.tap(Key::Star);
    assert!(r.toast().contains("Skipped"), "{}", r.toast());
    r.stops.clear();
    r.run(5_000);
    assert_eq!(r.stops, [], "the first * of this scan");
}

/// SCAN-17: # pressed by mistake; the operator clears the channel's Skip flag in its settings: the running scan stops on
/// it again.
#[test]
fn a_skip_flag_taken_back_is_heard_again() {
    let mut r = three();
    r.scan(0);
    r.air.push((f(1), 0));
    r.stop();
    r.tap(Key::Hash);
    r.run(500);
    assert!(!r.held() && r.st.get(1).unwrap().skip());
    r.st.put(c(1, 0)); // Skip off again
    r.stops.clear();
    r.run(5_000);
    assert_eq!(r.stops.first(), Some(&(1, f(1))));
}

/// SCAN-11, CHAN-34.2: on Local with one of its channels' own zone added, a channel is in the list twice. \* skips the
/// channel, both times.
#[test]
fn star_skips_a_channel_listed_twice() {
    let mut r = three();
    let here = Pos { lat: 490_000_000, lon: -1_230_000_000 };
    r.st.pos.borrow_mut().extend([(0, here), (1, here), (2, here)]);
    r.st.fix.set(crate::sample::Sample::sample_fix().map(|x| Fix { pos: here, ..x }));
    r.run(100);
    r.scan(LOCAL);
    r.tap(Key::Digit(1));
    r.air.push((f(1), 0));
    r.stop();
    r.tap(Key::Star);
    r.stops.clear();
    r.run(5_000);
    assert_eq!(r.stops, [], "skipped for this scan");
}

/// SCAN-11, SCAN-12: the zone's priority channel is one of another zone, and it is busy: \* skips it. Adding a zone
/// afterwards doesn't bring it back.
#[test]
fn a_priority_channel_skipped_stays_skipped_when_a_zone_is_added() {
    let mut r = three();
    r.t.app.set.scan_prio = 1;
    r.st.cfg.borrow_mut()[0].pri[0] = Some(20);
    r.scan(0);
    r.air.push((f(20), 0));
    r.stop();
    r.tap(Key::Star);
    r.stops.clear();
    r.run(3_000);
    assert_eq!(r.stops, [], "before");
    r.tap(Key::Digit(2));
    r.run(3_000);
    assert_eq!(r.stops, [], "after the zone was added");
}

/// SCAN-22, SCAN-11: with Scan inputs on, \* on a noisy repeater input. A zone added after that leaves the skip on the
/// input, not on the repeater's output.
#[test]
fn a_skipped_input_stays_the_input() {
    let rpt = channel(1, 0, f(1), "Rpt", SlotCfg { offset: 60_000, ..DEFAULT_CFG });
    let mut r = Rig::new(&[c(0, 0), rpt, c(2, 0), c(10, 1)]);
    r.t.app.set.scan_tx = true;
    r.t.app.send_radio_settings();
    r.scan(0);
    r.air.push((f(1) + 60_000, 0));
    r.stop();
    r.tap(Key::Star);
    r.stops.clear();
    r.run(3_000);
    assert_eq!(r.stops, [], "before");
    r.tap(Key::Digit(2));
    r.heard.clear();
    r.run(3_000);
    assert!(r.heard.contains(&f(1)), "the repeater itself is still scanned");
    assert_eq!(r.stops, [], "and its input still skipped");
}

/// SCAN-3: slot A scans with zone 3 added; the operator goes to slot B and scans there too. A's scan keeps its zones.
#[test]
fn a_second_slots_scan_leaves_the_firsts_zones() {
    let mut r = three();
    r.scan(0);
    r.tap(Key::Digit(3));
    r.t.app.go_home();
    r.t.app.active = 1;
    r.t.app.set_channel(1, 1, 0, &r.st);
    r.run(50);
    r.tap(Key::Side(2));
    assert!(r.t.live.slots[0].scanning && r.t.live.slots[1].scanning);
    r.st.put(c(23, 2)); // anything stored, for the list to go again (at most once a second)
    r.run(1_200);
    let lens: Vec<_> = r.sent.iter().filter_map(|c| if let RadioCmd::ScanSet { slot: 0, len } = c { Some(*len) } else { None }).collect();
    assert_eq!(lens.last(), Some(&7), "zone 1's 3 and zone 3's 4: {lens:?}");
}

/// CHAN-34.5: MENU 0 2 5 Off while a slot scans Local: the slot goes to its channel's own zone, and the scan has that
/// zone's list, not Local's old length and answers.
#[test]
fn local_turned_off_under_its_scan() {
    let mut r = three();
    let here = Pos { lat: 490_000_000, lon: -1_230_000_000 };
    r.st.pos.borrow_mut().extend([(0, here), (10, here)]);
    r.st.fix.set(crate::sample::Sample::sample_fix().map(|x| Fix { pos: here, ..x }));
    r.run(100);
    r.scan(LOCAL);
    assert_eq!(r.t.app.slot(0).zone, LOCAL);
    r.run(500);
    r.t.app.set.local = 0;
    r.run(500);
    assert_eq!(r.t.app.slot(0).zone, 0);
    r.heard.clear();
    r.run(2_000);
    r.heard.sort();
    r.heard.dedup();
    assert_eq!(r.heard, [f(0), f(1), f(2)], "zone One's channels");
}

/// CHAN-34.4: the fix is lost under a scan of Local (a tunnel): Local is empty, so the scan doesn't go on over a list
/// that isn't there with the screen showing none; it ends or keeps the channels it had, and says what it does.
#[test]
fn the_fix_lost_under_a_local_scan() {
    let mut r = three();
    let here = Pos { lat: 490_000_000, lon: -1_230_000_000 };
    r.st.pos.borrow_mut().extend([(0, here), (10, here), (20, here)]);
    r.st.fix.set(crate::sample::Sample::sample_fix().map(|x| Fix { pos: here, ..x }));
    r.run(100);
    r.scan(LOCAL);
    r.run(500);
    r.st.fix.set(None);
    r.run(3_000);
    if r.t.live.slots[0].scanning {
        r.air.push((f(10), 0));
        r.stop();
        assert_eq!(r.t.app.scan_hit[0].ch, 11, "a call heard is that channel's, for the screen, * and PTT");
    }
}

/// SCAN-23.2: a hit whose channel has been deleted since: OK puts the VFO there, and the toast says so, not the name of
/// the channel the slot was on.
#[test]
fn a_hit_of_a_deleted_channel() {
    let mut r = Rig::new(&[channel(0, 0, f(0), "Home rptr", DEFAULT_CFG), c(1, 0), c(2, 0)]);
    r.scan(0);
    r.air.push((f(1), 0));
    r.stop();
    r.air.clear();
    r.run(3_000);
    r.st.del(1);
    r.run(100);
    r.tap(Key::Menu);
    r.tap(Key::Menu);
    assert_eq!(r.t.app.slot(0).freq(), f(1));
    assert!(!r.t.app.slot(0).on_channel());
    assert!(!r.toast().contains("Home rptr"), "{}", r.toast());
}

/// SCAN-11, MENU 0 1 5 ("Frequencies * skipped in this scan"): after \* the Skip list isn't empty.
#[test]
fn the_skip_list_has_what_star_skipped() {
    let mut r = three();
    r.scan(0);
    r.air.push((f(1), 0));
    r.stop();
    r.tap(Key::Star);
    r.run(200);
    // the store here answers as the radio's: FlashStore and RadioData leave Data::skips at its default
    let grp = crate::screens::groups::Group { g: 1, sub: 0, row: 255 };
    let (name, v, _, _) = grp.row(&r.t.app, &Device::default(), &r.st, 4);
    assert_eq!((name, core::str::from_utf8(v.as_bytes()).unwrap()), ("Skip list", "1 skipped"));
}

/// SCAN-25: Console changes the tone of the channel the scan was started from: the scan goes on, as it does for any other
/// channel.
#[test]
fn the_start_channels_tone_changed_from_console() {
    let mut r = three();
    r.scan(0);
    r.run(500);
    let n = channel(0, 0, f(0), "Ch", SlotCfg { tx_tone: 885, ..DEFAULT_CFG });
    r.t.app.put_channel(n);
    r.run(1_000);
    assert!(r.t.live.slots[0].scanning, "stopped: {}", r.toast());
}

/// CHAN-13: a VFO's band scan runs; the channel the slot was on before V/M is deleted: the scan is not that channel's
/// business.
#[test]
fn a_band_scan_goes_on_when_the_slots_old_channel_is_deleted() {
    let mut r = three();
    r.t.app.set_channel(0, 0, 0, &r.st);
    r.t.app.set_vfo(0, 14_652_000);
    r.run(100);
    r.tap(Key::Side(2));
    r.run(300);
    assert!(r.t.live.slots[0].scanning);
    r.t.app.delete_channel(0, &r.st);
    r.run(300);
    assert!(r.t.live.slots[0].scanning, "{}", r.toast());
}

/// CHAN-34.6's reason, for the scan's list: Console writes a few hundred channels while a zone is scanned. Each write
/// mustn't cost passes over the whole list (a flash read a channel on the radio), or the keys stand still.
#[test]
fn a_console_write_isnt_a_pass_over_the_list_each() {
    let mut r = Rig::new(&(0..200).map(|n| c(n, 0)).collect::<Vec<_>>());
    r.scan(0);
    r.run(1_000);
    r.st.reads.set(0);
    r.run(1_000);
    let calm = r.st.reads.get();
    r.st.reads.set(0);
    for n in 0..100 {
        r.st.put(c(1_000 + n, 5));
        r.step();
    }
    assert!(r.st.reads.get() < calm + 20 * 200, "{} reads for 100 writes to another zone, {calm} in a calm second", r.st.reads.get());
}

// ---- what holds ----

/// SCAN-25: channels stored, deleted and renamed under a running scan: it goes on, hears the new one and not the gone.
#[test]
fn the_channels_change_under_the_scan() {
    let mut r = three();
    r.scan(0);
    r.run(700);
    r.st.put(c(5, 0));
    r.st.del(1);
    r.run(100);
    r.heard.clear();
    r.run(2_000);
    r.heard.sort();
    r.heard.dedup();
    assert_eq!(r.heard, [f(0), f(2), f(5)]);
    r.air.push((f(5), 0));
    r.stop();
    assert_eq!(r.stops, [(5, f(5))]);
    r.tap(Key::Side(2));
    assert_eq!(r.t.app.slot(0).ch.map(|c| c.num), Some(5));
}

/// SCAN-3, SCAN-7.1: zones by digit: an empty one, zone 10 by 0, one twice, all of them: the scan goes round them all.
#[test]
fn zones_come_and_go() {
    let mut ch: Vec<_> = (0..10u16).filter(|&z| z != 4).flat_map(|z| (0..20).map(move |k| c(z * 30 + k, z))).collect();
    ch.push(c(900, 11));
    let mut r = Rig::new(&ch);
    r.scan(11); // zone 12, one channel
    r.tap(Key::Digit(5));
    assert_eq!(r.toast(), "Zone 5 added / no channels in it");
    r.tap(Key::Digit(0));
    r.air.push((f(9 * 30 + 19), 0));
    r.stop();
    assert_eq!(r.stops, [(9 * 30 + 19, f(9 * 30 + 19))]);
    r.tap(Key::Digit(0));
    r.air.clear();
    r.run(3_000);
    r.stops.clear();
    for d in [1, 2, 3, 4, 6, 7, 8, 9, 0] {
        r.tap(Key::Digit(d));
    }
    r.air.push((f(8 * 30 + 7), 0));
    for _ in 0..3 {
        r.stop();
        if r.stops.last().unwrap().0 == 8 * 30 + 7 {
            break;
        }
    }
    assert_eq!(r.stops.last(), Some(&(8 * 30 + 7, f(8 * 30 + 7))));
}

/// SCAN-20.4, SCAN-19: two channels of two zones on one frequency with their own tones: the stop is the tone's channel,
/// and PTT goes to it.
#[test]
fn one_frequency_in_two_zones() {
    let tone = |n, z, t| channel(n, z, f(1), "T", SlotCfg { rx_tone: t, ..DEFAULT_CFG });
    let mut r = Rig::new(&[c(0, 0), tone(1, 0, 885), tone(10, 1, 1000)]);
    r.scan(0);
    r.tap(Key::Digit(2));
    r.air.push((f(1), 1000));
    r.stop();
    assert_eq!(r.stops, [(10, f(1))]);
    r.tap(Key::Ptt(0));
    assert_eq!(r.t.app.slot(0).ch.map(|c| (c.num, c.cfg.rx_tone)), Some((10, 1000)));
}

/// SCAN-11: skips follow their channels when a zone goes in front of them, more than once.
#[test]
fn skips_follow_their_channels() {
    let mut r = three();
    r.scan(0);
    r.tap(Key::Digit(3));
    for n in [1, 21] {
        r.air = std::vec![(f(n), 0)];
        r.stop();
        r.tap(Key::Star);
    }
    r.air = std::vec![(f(1), 0), (f(21), 0)];
    r.stops.clear();
    for d in [2, 2, 2] {
        r.tap(Key::Digit(d));
        r.run(3_000);
        assert_eq!(r.stops, []);
    }
}

/// SCAN-28: the radio's own knob on the slot's settings under a scan leaves the scan running.
#[test]
fn a_setting_turned_under_the_scan() {
    let mut r = three();
    r.scan(0);
    r.sent.clear();
    r.t.app.change(crate::slot::Item::Power, 1);
    r.run(500);
    assert!(r.t.live.slots[0].scanning);
    assert!(r.sent.iter().any(|c| matches!(c, RadioCmd::SlotParam { param: Param::Power, .. })));
}

/// SCAN-9, SCAN-14.1: a mixed list: HF mode's, CB, Skip and out-of-band channels are passed, the airband one is heard
/// as AM.
#[test]
fn a_mixed_list_stops_only_where_it_can() {
    let am = channel(5, 0, 11_890_000, "Tower", SlotCfg { mode: 2, ..DEFAULT_CFG });
    let mut r = Rig::new(&[
        c(0, 0),
        channel(1, 0, 710_000, "40 m", DEFAULT_CFG),
        channel(2, 0, 2_706_500, "CB 9", DEFAULT_CFG),
        Channel { flags: FLAG_SKIP, ..c(3, 0) },
        am,
        channel(6, NO_ZONE, f(9), "Loose", DEFAULT_CFG),
    ]);
    r.scan(0);
    assert_eq!(r.toast(), "CB channels skipped / ");
    r.air.push((11_890_000, 0));
    r.stop();
    assert!(r.chans.look(0, &r.scans[0]).unwrap().am());
    r.air.clear();
    r.run(2_500);
    r.heard.clear();
    r.run(2_000);
    r.heard.sort();
    r.heard.dedup();
    assert_eq!(r.heard, [11_890_000, f(0)]);
}

/// SCAN-23: the call's channel is deleted under the call: # and \* do no harm, the scan goes on, PTT keys no other
/// channel's settings.
#[test]
fn the_calls_channel_is_deleted() {
    let mut r = three();
    r.scan(0);
    r.air.push((f(1), 0));
    r.stop();
    r.st.del(1);
    r.run(200);
    r.tap(Key::Hash);
    r.air.clear();
    r.run(3_000);
    assert!(r.t.live.slots[0].scanning && !r.held());
    assert!(r.st.get(1).is_none(), "not written back");
}

// ---- several slots scanning, and the longest list ----

/// Slot `i` on zone `z`'s first channel, SIDE2 with it active: its scan runs, the others' as they were.
fn also(r: &mut Rig, i: usize, z: ZoneId) {
    r.t.app.go_home();
    r.t.app.active = i as u8;
    r.t.app.set_channel(i as u8, z, 0, &r.st);
    r.run(50);
    let was = r.t.live.slots.map(|s| s.scanning);
    r.tap(Key::Side(2));
    for (k, s) in r.t.live.slots.iter().enumerate() {
        assert_eq!(s.scanning, k == i || was[k], "slot {k} after {i} started: {}", r.toast());
    }
}

/// The channels each slot's scan stood on in `ms`.
fn walked(r: &mut Rig, ms: u32) -> [std::collections::BTreeSet<Freq10>; 3] {
    let mut on: [std::collections::BTreeSet<Freq10>; 3] = Default::default();
    for _ in 0..ms / 10 {
        r.step();
        for (o, s) in on.iter_mut().zip(&r.t.live.slots) {
            o.insert(s.freq);
        }
    }
    on
}

/// SCAN-19: two slots scan, then three: each walks its own zone only, whole; a call stops the slot that scans it and no
/// other; \* skips it for that slot; and stopping one leaves the rest going.
#[test]
fn two_then_three_slots_scan_at_once() {
    let zone = |z: u16| (0..3).map(|k| f(z * 10 + k)).collect::<std::collections::BTreeSet<_>>();
    for slots in [2usize, 3] {
        let mut r = three();
        for i in 0..slots {
            also(&mut r, i, i as ZoneId);
        }
        r.run(500);
        let on = walked(&mut r, 3_000);
        for (i, o) in on.iter().enumerate().take(slots) {
            assert_eq!(*o, zone(i as u16), "{slots} scans: slot {i}");
        }
        for i in 0..slots {
            r.air = std::vec![(f(i as u16 * 10 + 1), 0)];
            r.run(1_500);
            for (k, s) in r.t.live.slots.iter().enumerate().take(slots) {
                assert_eq!(s.held, k == i, "{slots} scans, a call for {i}: slot {k}");
            }
            r.air.clear();
            r.run(3_000);
            assert!((0..slots).all(|k| !r.t.live.slots[k].held), "all on again");
        }
        // the last one's call skipped: it goes on, and never stands there again
        let last = slots - 1;
        r.air = std::vec![(f(last as u16 * 10 + 1), 0)];
        r.run(1_500);
        r.tap(Key::Star);
        r.stops.clear();
        r.run(2_500);
        assert_eq!(r.stops, [], "{slots} scans: skipped");
        r.air.clear();
        for i in (0..slots).rev() {
            r.t.app.go_home();
            r.t.app.active = i as u8;
            r.run(50);
            r.tap(Key::Side(2));
            for (k, s) in r.t.live.slots.iter().enumerate().take(slots) {
                assert_eq!(s.scanning, k < i, "{slots} scans, {i} stopped: slot {k}");
            }
        }
    }
}

/// `n` channels in zone index `z` from number `from`, 10 kHz apart.
fn many(from: u16, n: u16, z: ZoneId) -> Vec<Channel> {
    (from..from + n).map(|k| channel(k, z, Z + k as u32 * 1_000, "Ch", DEFAULT_CFG)).collect()
}

/// SCAN-25: the radio full, 4000 channels, all in one zone: every one is listened to, a call on the last is found and named
/// right, \* skips it, and the walk starts over at the first.
#[test]
fn the_longest_list_is_scanned_whole() {
    let max = crate::chan::MAX_CHANNELS;
    let mut r = Rig::new(&many(0, max, 0));
    r.scan(0);
    assert_eq!(crate::chanscan::len(&r.t.app, 0, &r.st), max);
    let mut seen = std::collections::BTreeSet::new();
    let mut ms = 0;
    while seen.len() < max as usize && ms < 600_000 {
        r.run(100);
        ms += 100;
        seen.extend(r.heard.drain(..));
    }
    assert_eq!(seen.len(), max as usize, "every channel in {ms} ms");
    r.air.push((Z + (max as u32 - 1) * 1_000, 0));
    while !r.held() && ms < 1_200_000 {
        r.run(100);
        ms += 100;
    }
    assert_eq!(r.stops, [(max - 1, Z + (max as u32 - 1) * 1_000)]);
    r.heard.clear();
    r.tap(Key::Star);
    r.run(1_000);
    assert!(!r.held() && r.heard.contains(&Z), "over again from the first");
}

/// Three slots with 1333 channels each: each still walks its own.
#[test]
fn three_long_lists_at_once() {
    let mut r = Rig::new(&(0..3).flat_map(|z| many(z * 1_333, 1_333, z)).collect::<Vec<_>>());
    for i in 0..3 {
        also(&mut r, i, i as ZoneId);
    }
    let on = walked(&mut r, 5_000);
    for (i, o) in on.iter().enumerate() {
        let (lo, hi) = (Z + i as u32 * 1_333_000, Z + (i as u32 + 1) * 1_333_000);
        assert!(o.iter().all(|x| (lo..hi).contains(x)), "slot {i} stays in its zone");
        assert!(o.len() > 20, "slot {i} gets on: {} channels in 5 s", o.len());
    }
}

/// SCAN-30.1: over [`DUAL_MAX`] channels a scan is an ordinary one: Watch isn't paused for nothing, no toast says it is, and
/// it isn't a flash read a channel more to find that out.
#[test]
fn a_list_too_long_for_a_dual_scan() {
    use ferrite_core::scan::dual::DUAL_MAX;
    for n in [DUAL_MAX, DUAL_MAX + 1] {
        let mut ch = many(0, n - 1, 0);
        ch.push(channel(n, 0, 44_600_000, "U", DEFAULT_CFG));
        let mut r = Rig::new(&ch);
        r.t.app.set.dual_scan = true;
        r.scan(0);
        r.run(200);
        assert_eq!(r.t.app.radio.dual_pause.is_some(), n <= DUAL_MAX, "{n} channels: {}", r.toast());
        assert_eq!(r.toast().contains("Watch paused"), n <= DUAL_MAX, "{n} channels: {}", r.toast());
    }
}

/// SCAN-30.1, SCAN-25: Dual scan switched on and a list of the whole radio, on both bands: an ordinary scan that keeps going.
#[test]
fn the_longest_list_with_dual_scan_on_keeps_going() {
    let max = crate::chan::MAX_CHANNELS;
    let mut ch = many(0, max, NO_ZONE);
    for (k, c) in ch.iter_mut().enumerate().skip(max as usize / 2) {
        c.rx = 44_200_000 + (k as u32 - max as u32 / 2) * 1_250;
    }
    let mut r = Rig::new(&ch);
    r.t.app.set.dual_scan = true;
    r.t.app.set_watch(1);
    r.scan(NO_ZONE);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..6_000 {
        r.run(100);
        assert!(!r.heard.is_empty(), "stands still after {} channels", seen.len());
        seen.extend(r.heard.drain(..));
    }
    assert_eq!(seen.len(), max as usize);
}

/// CHAN-37, CHAN-27, SAFE-8: the radio full and no zones, so every channel is in the one list. What a key or a draw reads
/// of it is bounded: each is a flash read of about 0.2 ms with the keys waiting, and past 4.4 s the watchdog restarts the
/// radio.
#[test]
fn a_full_radio_without_zones_is_not_read_over_and_over() {
    let max = crate::chan::MAX_CHANNELS;
    let mut r = Rig::new(&many(0, max, NO_ZONE));
    let reads = |r: &Rig| r.st.reads.replace(0);
    reads(&r);
    let p = crate::screens::zones::preview_zone(&r.t.app, &r.st, NO_ZONE);
    let n = reads(&r);
    assert!(n <= 300, "the Zones page's preview: {n}");
    let shown = p.rows.iter().flatten().count();
    assert_eq!(p.foot.as_bytes(), std::format!("+{} more", max as usize - shown).as_bytes(), "and still says how many");
    r.t.app.set_channel(0, NO_ZONE, 0, &r.st);
    r.run(50);
    reads(&r);
    r.t.app.key_down(Key::Side(2), r.t.t, &r.st);
    r.t.app.key_up(Key::Side(2), r.t.t + 50, &r.st);
    let key = reads(&r);
    let mut worst = 0;
    for _ in 0..300 {
        r.step();
        worst = worst.max(reads(&r));
    }
    assert!(r.t.live.slots[0].scanning);
    std::println!("SIDE2 {key}, a tick {worst}");
    assert!(key <= 300 && worst <= 600, "SIDE2 {key}, a tick {worst}");
}
