//! Channel scans in the Radio task (SCAN-3, SCAN-12, SCAN-22, SCAN-24, SCAN-25): the UI says how long a slot's
//! scan list is and answers for what is at each position; the Radio task's engine walks the positions
//! ([`ferrite_core::scan::ChanList`]).
//!
//! The list (decision 333) is the slot's zone's channels in number order (Local's nearest first, CHAN-34), then
//! those of the zones added with digits, each in turn: the store's member list of the slot's zone answers a
//! position at once, another zone is paged through flash from where the last position was found, so walking the
//! list costs a record read a stop. The Radio task holds no channel numbers at all, only the list's length and
//! the priority positions (the zone's priority 1 and 2: their place in the list, or after it when they are
//! outside it; then flagged ones). Starting a scan sends the length, the priority positions, the resume rule and
//! [`RadioCmd::ScanChans`]; when the channels change under a running scan, the length and priorities go again
//! (the scan goes on where it is, its frequencies asked again).

use crate::chan::{Channel, ChannelStore, ZoneId, FLAG_PRIORITY, NO_ZONE};
use crate::App;
use ferrite_core::msg::{LiveAll, RadioCmd};
use ferrite_core::scan::dual::DUAL_MAX;
use ferrite_core::scan::{SKIP_INPUT, Resume, NO_WANT, NUISANCE, POS_MAX, PRIO_MAX};

/// A channel scan being started (`full`: the resume rule and the start follow) or its list sent again after a
/// change (one at a time; starting another replaces it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feed {
    pub(crate) slot: u8,
    pub(crate) full: bool,
    /// Started by a key: a list the band relay splits is told (SCAN-14.1).
    mix: bool,
    /// Gone over once more already, for what changed meanwhile.
    twice: bool,
    /// The next position to read ([`Feed::read`]), and what the ones before it came to.
    p: u16,
    /// The channels in order as a sum, with the priority channels outside the list.
    sum: u16,
    /// Where those skipped for this scan are now (SCAN-11): twice for a channel listed twice (Local's, and its own zone's).
    places: [u16; NUISANCE],
    /// The call held as the pass began (its channel + 1), and where it is.
    hit: u16,
    held: u16,
    /// The zone's priority 1 and 2 in the list, then its flagged channels (SCAN-12).
    pri: [u16; 2],
    flagged: [u16; PRIO_MAX],
    /// Bits: a stop on chip 1, on chip 2, an input on the other chip than its channel's, a channel at 18-64 MHz, one above.
    seen: u8,
    /// The store's version as the pass began.
    ver: u32,
}

/// Positions read a tick: a zone's most, so a zone's list goes at once and one of the whole radio in a second or so with
/// the keys served between.
const READ: u16 = crate::chan::ZONE_CAP;

const CROSS: u8 = 4;
const CB: u8 = 8;
const OTHER: u8 = 16;

impl Feed {
    fn new(slot: u8, full: bool) -> Feed {
        let no = NO_WANT;
        Feed { slot, full, mix: false, twice: false, p: 0, sum: 0, places: [no; NUISANCE], hit: 0, held: no, pri: [no; 2], flagged: [no; PRIO_MAX], seen: 0, ver: 0 }
    }

    /// The pass over the list's `n` channels and the two priority places after it, a part a tick: true once at its end.
    #[inline(never)]
    fn read(&mut self, app: &App, n: u16, store: &impl ChannelStore) -> bool {
        if self.p == 0 {
            (self.sum, self.ver, self.hit) = (n, store.chan_version(), app.scan_hit[self.slot as usize % 3].ch);
        }
        let (r, pri) = (relay(app), zone_cfg(app, self.slot, store).pri);
        let chip = |f| ferrite_core::freq::band(f).1;
        // (a running scan's again in small parts: 256 channels are 0.2 s, and the keys wait for them)
        let part = if self.full { READ + 2 } else { READ / 4 };
        let to = (n + 2).min(self.p + part).max(self.p); // the list can get shorter meanwhile
        for p in self.p..to {
            let c = at(app, self.slot, p, store);
            let num = c.as_ref().map_or(0, |c| c.num + 1);
            self.sum = self.sum.rotate_left(5) ^ num.wrapping_mul(0x9E37);
            let Some(c) = c else { continue };
            let tag = (self.slot as u16) << 12 | num;
            for &x in app.radio.skipped.iter().filter(|&&x| x & !SKIP_INPUT == tag) {
                if let Some(e) = self.places.iter_mut().find(|e| **e == NO_WANT) {
                    *e = p | x & SKIP_INPUT;
                }
            }
            if num == self.hit && self.held == NO_WANT && !(c.skip() && p < n) {
                self.held = p;
            }
            if p >= n {
                continue; // a priority channel outside the list
            }
            let is_stop = stop(&c, r);
            if let Some(j) = pri.iter().position(|&x| x == Some(c.num)) {
                self.pri[j] = p;
            } else if c.flags & FLAG_PRIORITY != 0 && is_stop {
                if let Some(e) = self.flagged.iter_mut().find(|e| **e == NO_WANT) {
                    *e = p;
                }
            }
            if crate::chan::rx_ok(c.rx) && !c.hf_mode_only() {
                self.seen |= if ferrite_core::path::Sel::rx(c.rx).relay() { CB } else { OTHER };
            }
            if is_stop && !skips(app, self.slot, num) {
                self.seen |= 1 << chip(c.rx);
                if app.set.scan_tx && chip(c.cfg.tx_of(c.rx)) != chip(c.rx) {
                    self.seen |= CROSS;
                }
            }
        }
        self.p = to;
        to >= n + 2
    }

    /// The priority positions (SCAN-12): the zone's priority 1 and 2 (their place in the list, or its length + 0 or 1 when
    /// outside it), then the flagged ones, [`PRIO_MAX`] in all.
    fn priorities(&self, app: &App, n: u16, store: &impl ChannelStore) -> impl Iterator<Item = u16> {
        let set = zone_cfg(app, self.slot, store).pri;
        let own = [0, 1].map(|j| if set[j].is_none() { NO_WANT } else if self.pri[j] != NO_WANT { self.pri[j] } else { n + j as u16 });
        own.into_iter().chain(self.flagged).filter(|&p| p != NO_WANT).take(PRIO_MAX)
    }

    /// SCAN-30.1: whether both receivers can share the list: stops on both bands, none needing the relay, no channel received
    /// on one band whose input, scanned too, is on the other, and no more than [`DUAL_MAX`].
    fn both_bands(&self, app: &App, n: u16) -> bool {
        n <= DUAL_MAX && self.seen & (3 | CROSS) == 3 && !relay(app)
    }

    /// SCAN-14.1: the list mixes 18-64 MHz channels with ones above 64 MHz, so one side is passed (CHAN-26.3): the scan
    /// takes the 18-64 MHz ones only with the relay energised, else skips them. Below 18 MHz is HF mode's: neither side.
    fn split(&self) -> bool {
        self.seen & (CB | OTHER) == CB | OTHER
    }
}

/// Starts (or restarts, after the zone set changed) a channel scan on `slot` from its channel. Its list goes out
/// at the next tick with room in the outbox ([`feed`]).
pub fn start(app: &mut App, slot: u8) {
    app.radio.scan_over &= !(1 << slot);
    app.radio.skipped.iter_mut().filter(|x| **x >> 12 & 3 == slot as u16).for_each(|x| *x = 0);
    app.radio.feed = Some(Feed::new(slot, true));
}

/// [`start`] by a key: which side it takes of a list mixing CB and other channels is told with it (SCAN-14.1).
pub fn start_told(app: &mut App, slot: u8) {
    start(app, slot);
    app.radio.feed = app.radio.feed.map(|f| Feed { mix: true, ..f });
}

/// The list of a channel scan running on `slot` changed: sent again, the scan going on ([`feed`]).
pub fn again(app: &mut App, slot: u8) {
    app.radio.refresh |= 1 << slot;
}

/// A zone joined or left the set of the scan on `slot`, which runs or is just starting: the Radio task may not have reported it
/// yet, and [`again`]'s list is only for one that it has.
pub fn zones_changed(app: &mut App, slot: u8) {
    match app.radio.feed {
        None => app.radio.feed = Some(Feed::new(slot, false)),
        Some(f) if f.slot == slot => app.radio.feed = Some(Feed { mix: f.mix, ..Feed::new(slot, f.full) }), // read from its start
        Some(_) => again(app, slot),
    }
}

/// The zones a slot's channel scan walks, in order: its own, then those added with digits (SCAN-3, 0-9 here).
fn zones(app: &App, slot: u8) -> impl Iterator<Item = ZoneId> + '_ {
    let own = app.slot(slot).zone;
    core::iter::once(own).chain((0..10 as ZoneId).filter(move |&z| z != own && app.radio.zones[slot as usize % 3] & 1 << z != 0))
}

/// How many positions the slot's scan list has.
pub fn len(app: &App, slot: u8, store: &impl ChannelStore) -> u16 {
    zones(app, slot).map(|z| app.zlen(store, z) as u32).sum::<u32>().min(POS_MAX as u32) as u16
}

/// The channel at position `pos` of the slot's scan list: a list position, or a zone priority channel's after it
/// (the zone's priority `pos - len`, SCAN-12).
pub fn at(app: &App, slot: u8, pos: u16, store: &impl ChannelStore) -> Option<Channel> {
    let mut p = pos;
    for z in zones(app, slot) {
        let n = app.zlen(store, z);
        if p < n {
            return app.zat(store, z, p);
        }
        p -= n;
    }
    let k = p as usize;
    zone_cfg(app, slot, store).pri.get(k).copied().flatten().and_then(|n| store.get(n))
}

fn zone_cfg(app: &App, slot: u8, store: &impl ChannelStore) -> crate::data::ZoneCfg {
    match app.slot(slot).zone {
        NO_ZONE | crate::local::LOCAL => Default::default(),
        z => store.data().zone_cfg(z),
    }
}

/// Whether a channel is a stop: not Skip-flagged, a frequency a channel holds, and one this scan can tune
/// ([`tunable`]).
fn stop(c: &Channel, relay: bool) -> bool {
    !c.skip() && tunable(c, relay)
}

/// CHAN-26.3 (ferrite#61): whether a scan can tune a channel with the band relay as it is (`relay`: energised, the
/// active slot on 18-64 MHz): a scan never moves the relay (SAFE-20), so with it energised the 18-64 MHz channels
/// on chip 1 (a CB zone) are stops and the others are passed, and with it released the other way round. Below
/// 18 MHz is HF mode's (the SI4732), never a stop.
fn tunable(c: &Channel, relay: bool) -> bool {
    crate::chan::rx_ok(c.rx) && !c.hf_mode_only() && ferrite_core::path::Sel::rx(c.rx).relay() == relay
}

/// The band relay's state as a scan finds it: energised while the active slot is on 18-64 MHz (SAFE-20: only the
/// active slot moves it).
pub(crate) fn relay(app: &App) -> bool {
    ferrite_core::path::Sel::rx(app.tuned_freq(app.active)).relay()
}

/// A channel scan's resume rule: its zone's own, or the radio's (SCAN-5, SCAN-24).
pub fn resume(app: &App, slot: u8, store: &impl ChannelStore) -> u8 {
    Resume::code_over(zone_cfg(app, slot, store).resume, app.set.scan_resume)
}

/// 0 1 2 changed: the scans running take it now, a channel scan with its list sent again ([`feed`]), but a range
/// preset's own rule stays.
pub fn resume_changed(app: &mut App) {
    for s in (0..3u8).filter(|&s| app.scan_mask & 1 << s != 0) {
        if app.slot(s).on_channel() {
            app.radio.refresh |= 1 << s;
        } else if app.range_scan.is_none_or(|r| r.0 != s) {
            app.out.push(RadioCmd::ScanResume { slot: s, code: app.set.scan_resume });
        }
    }
}

/// Whether a slot's scan has a channel to stop on at all.
pub fn any(app: &App, slot: u8, store: &impl ChannelStore) -> bool {
    let r = relay(app);
    (0..len(app, slot, store)).any(|p| at(app, slot, p, store).is_some_and(|c| stop(&c, r)))
}

/// \* on a channel scan's hit: which channel, for [`Feed::read`].
pub fn skipped(app: &mut App, slot: u8, h: crate::screens::activity::ScanStop, store: &impl ChannelStore) {
    let input = app.set.scan_tx && h.ch != 0 && store.get(h.ch - 1).is_some_and(|c| c.rx != h.f);
    if let Some(x) = app.radio.skipped.iter_mut().find(|x| **x == 0).filter(|_| h.ch != 0) {
        *x = (slot as u16) << 12 | h.ch | if input { SKIP_INPUT } else { 0 };
    }
    // a pass under way may be past it
    app.radio.feed = app.radio.feed.map(|f| if f.slot == slot { Feed { mix: f.mix, ..Feed::new(slot, f.full) } } else { f });
}

/// Whether channel `ch` (its number + 1) is one of the zone's two priority channels, looked at whatever its Skip flag (SCAN-12).
pub fn zone_priority(app: &App, slot: u8, ch: u16, store: &impl ChannelStore) -> bool {
    zone_cfg(app, slot, store).pri.iter().flatten().any(|n| n + 1 == ch)
}

/// Whether slot `slot`'s scan has channel `ch` (its number + 1) skipped with \*.
fn skips(app: &App, slot: u8, ch: u16) -> bool {
    app.radio.skipped.contains(&((slot as u16) << 12 | ch))
}

/// The skips go to the Radio task again with the next list, by channel: a \* on a channel listed twice skips both, and a #,
/// the channel's own flag, gives back the place its skip took.
pub fn skips_again(app: &mut App, slot: u8) {
    app.radio.list_sum[slot as usize % 3] ^= 0x5555;
}

/// The active slot's scan's skips (MENU 0 1 5, SCAN-17.1), oldest first: slot, channel number + 1 and [`SKIP_INPUT`].
fn skip_list(app: &App) -> impl Iterator<Item = u16> + '_ {
    let a = app.active as u16;
    app.radio.skipped.iter().copied().filter(move |&x| app.scan_mask & 1 << a != 0 && x != 0 && x >> 12 & 3 == a)
}

/// How many the Skip list has, and the `i`th's frequency. (A store that lists its own is the simulators' sample.)
pub fn skipped_count(app: &App, store: &impl ChannelStore) -> u16 {
    match store.data().skips() {
        0 => skip_list(app).count() as u16,
        n => n,
    }
}

pub fn skipped_freq(app: &App, i: u16, store: &impl ChannelStore) -> Option<crate::Freq10> {
    skipped_at(app, i, store).map(|s| s.0)
}

/// The Skip list's `i`th: its frequency and its channel, the one skipped (not the first on its frequency, found by
/// reading every channel for each row at each draw: 32,000 reads on a full radio, and the watchdog).
pub fn skipped_at(app: &App, i: u16, store: &impl ChannelStore) -> Option<(crate::Freq10, Option<Channel>)> {
    if let Some(f) = store.data().skip(i) {
        return Some((f, (0..store.count()).filter_map(|k| store.by_number(k)).find(|c| c.rx == f)));
    }
    let x = skip_list(app).nth(i as usize)?;
    let c = store.get((x & 0x0FFF) - 1)?;
    Some((if x & SKIP_INPUT != 0 { c.cfg.tx_of(c.rx) } else { c.rx }, Some(c)))
}

/// OK on the Skip list lets the `i`th back in; None (#) lets them all.
pub fn unskip(app: &mut App, i: Option<u16>) {
    let one = i.map(|i| skip_list(app).nth(i as usize));
    let a = app.active;
    for x in app.radio.skipped.iter_mut().filter(|x| **x >> 12 & 3 == a as u16 && one.is_none_or(|o| o == Some(**x))) {
        *x = 0;
    }
    skips_again(app, a);
    again(app, a);
}

/// A running scan's list goes again for a changed channel at most this often, and 2 ms later for each channel in it: reading
/// 4000 again every second as Console wrote them took all of the UI's time.
const LIST_MS: u32 = 1_000;

/// Sends a channel scan's list when there is room in the outbox: its length, priority positions and resume rule, then (for a
/// start) the start at the slot's place in its zone. A running channel scan whose channels
/// changed gets its list again (the store's [`ChannelStore::chan_version`]).
#[inline(never)] // SBAR-23: its buffers in its own frame
pub fn feed(app: &mut App, store: &impl ChannelStore) {
    let ver = store.chan_version();
    if ver != app.radio.scan_ver && app.radio.feed.is_none() {
        // one list a second at most: Console writing a few hundred channels cost passes over the whole list for each
        if app.now.wrapping_sub(app.radio.listed_at) >= LIST_MS + 2 * app.radio.listed_len as u32 {
            app.radio.scan_ver = ver;
            app.radio.refresh = (0..3u8).filter(|&s| app.scan_mask & 1 << s != 0 && app.slot(s).on_channel()).fold(app.radio.refresh, |m, s| m | 1 << s);
        }
    }
    if app.radio.feed.is_none() && app.radio.refresh != 0 {
        let s = app.radio.refresh.trailing_zeros() as u8;
        app.radio.refresh &= !(1 << s);
        if app.scan_mask & 1 << s != 0 && app.slot(s).on_channel() {
            app.radio.feed = Some(Feed::new(s, false));
        }
    }
    let Some(mut f) = app.radio.feed else { return };
    if app.out.q.len() + 8 + PRIO_MAX + NUISANCE > app.out.q.capacity() {
        return; // next tick
    }
    let n = len(app, f.slot, store);
    let end = f.read(app, n, store);
    // (a long running list whose channels changed meanwhile goes as it is: it is read again for them later)
    let wrote = f.ver != store.chan_version() && (f.full || n <= READ);
    let stale = end && !f.twice && (wrote || f.hit != app.scan_hit[f.slot as usize % 3].ch);
    if stale {
        f = Feed { mix: f.mix, twice: true, ..Feed::new(f.slot, f.full) };
    }
    if !end || stale {
        app.radio.feed = Some(f); // the rest next tick
        return;
    }
    app.radio.want_seen = [0; 2]; // the Radio task forgets what it was told: the same ask is a new one
    app.out.push(RadioCmd::ScanSet { slot: f.slot, len: n });
    let (sum, places) = (f.sum, f.places);
    let moved = core::mem::replace(&mut app.radio.list_sum[f.slot as usize % 3], sum) != sum;
    if moved && !f.full {
        // SCAN-11: the channels are in other places: the skips follow theirs
        app.out.push(RadioCmd::ScanSkipAt { slot: f.slot, pos: NO_WANT });
        for pos in places.into_iter().filter(|&p| p != NO_WANT) {
            app.out.push(RadioCmd::ScanSkipAt { slot: f.slot, pos });
        }
        // and the call it is stopped on is where its channel is
        let crate::ScanStop { f: hit, ch, .. } = app.scan_hit[f.slot as usize % 3];
        if hit != 0 {
            // (none: its zone went out of the scan as it stopped, so the scan goes on)
            let pos = if ch != 0 && ch == f.hit { f.held } else { NO_WANT };
            app.out.push(RadioCmd::ScanHeldAt { slot: f.slot, pos, hits: app.hit_no[f.slot as usize % 3] });
        }
    }
    for (k, pos) in f.priorities(app, n, store).enumerate() {
        app.out.push(RadioCmd::ScanPrio { slot: f.slot, k: k as u8, pos });
    }
    app.out.push(RadioCmd::ScanResume { slot: f.slot, code: resume(app, f.slot, store) });
    let dual = app.set.dual_scan && f.slot == app.active && app.scan_mask & !(1 << f.slot) == 0 && f.both_bands(app, n);
    let paused = app.dual_pause((dual && !app.aprs_c() && !app.bcast_plays()).then_some((f.slot, app.now)));
    if f.mix && f.split() {
        app.show_toast(if relay(app) { b"CB channels only" } else { b"CB channels skipped" }, b"", false);
    }
    if f.full && dual && !app.toast_up() {
        // SCAN-30.5: what it costs, or why it is an ordinary scan
        if app.aprs_c() {
            app.show_toast(b"Dual scan off", b"slot C is in use", false);
        } else if paused {
            app.show_toast(b"Dual scan", b"Watch paused", false);
        }
    }
    if f.full {
        let sl = app.slot(f.slot);
        let from = if sl.ch.is_some() { sl.pos.min(n.saturating_sub(1)) } else { 0 };
        app.out.push(RadioCmd::ScanChans { slot: f.slot, from, prio_s: app.set.scan_prio });
        if app.set.scan_down {
            app.out.push(RadioCmd::ScanDir { slot: f.slot, up: false, resume: false }); // SCAN-26: 0 1 7 2, after the start
        }
    }
    app.radio.feed = None;
    if !f.full {
        (app.radio.listed_at, app.radio.listed_len) = (app.now, n); // counted from here: a long list takes a second itself
    }
}

/// An ask still up this long after its answer is answered again: the answer was lost, or crossed a list sent again.
const AGAIN_MS: u32 = 100;

/// The Radio task asks what is at a position of a slot's list ([`LiveAll::want`]): answered once per new ask with
/// the channel's receive frequency, or 0 when it is no stop, a stop's mode, bandwidth and receive tone first
/// (SCAN-28), and its transmit frequency while scan inputs are on
/// (SCAN-22). A zone priority channel is answered whatever its Skip flag (SCAN-12).
pub fn answer(app: &mut App, live: &LiveAll, store: &impl ChannelStore) {
    let asked = [live.want, live.want_too];
    if asked == app.radio.want_seen && app.now.wrapping_sub(app.radio.want_at) < AGAIN_MS {
        return;
    }
    (app.radio.want_seen, app.radio.want_at) = (asked, app.now);
    for (slot, pos) in [live.wanted(), live.wanted_too()].into_iter().flatten() {
        if ferrite_core::path::Sel::rx(app.tuned_freq(slot)).relay() != relay(app) {
            continue; // the active slot moved the relay: this scan waits (WATCH-11.1), its channels are still stops
        }
        answer_one(app, slot, pos, store);
    }
}

fn answer_one(app: &mut App, slot: u8, pos: u16, store: &impl ChannelStore) {
    let n = len(app, slot, store);
    let r = relay(app);
    let c = at(app, slot, pos, store).filter(|c| if pos < n { stop(c, r) } else { tunable(c, r) });
    // SCAN-28: how it receives, just before its frequency (the stop is tuned as that arrives)
    if let Some(c) = c {
        let mode = ferrite_core::scan::Look::byte(c.cfg.mode, c.cfg.narrow);
        app.out.push(RadioCmd::ScanEntryLook { slot, pos, mode, rx_tone: c.cfg.rx_tone });
    }
    if let Some(c) = c.filter(|_| app.set.scan_tx) {
        let tx = c.cfg.tx_of(c.rx);
        if tx != c.rx {
            app.out.push(RadioCmd::ScanEntryTx { slot, pos, tx });
            if c.cfg.tx_tone != 0 {
                app.out.push(RadioCmd::ScanEntryTxTone { slot, pos, tone: c.cfg.tx_tone });
            }
        }
    }
    app.out.push(RadioCmd::ScanEntry { slot, pos, rx: c.map_or(0, |c| c.rx) });
}

/// The resume rule a frequency scan takes: a range preset's own, or the radio's (SCAN-24).
pub fn preset_resume(app: &App, preset_resume: u8) -> u8 {
    Resume::code_over(preset_resume, app.set.scan_resume)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Sample;

    fn app() -> App {
        let set: &'static mut crate::settings::Settings = std::boxed::Box::leak(std::boxed::Box::new(crate::settings::Settings::DEFAULT));
        let alert = std::boxed::Box::leak(std::boxed::Box::new(crate::screens::alert::AlertInfo::NONE));
        App::new(set, alert)
    }

    /// The commands a feed sends.
    fn drain(app: &mut App, store: &Sample) -> std::vec::Vec<RadioCmd> {
        feed(app, store);
        core::iter::from_fn(|| app.pop_cmd()).collect()
    }

    /// The list a slot's scan walks, as the UI answers it position by position.
    fn walk(app: &App, slot: u8, store: &impl ChannelStore) -> std::vec::Vec<u16> {
        (0..len(app, slot, store)).filter_map(|p| at(app, slot, p, store)).map(|c| c.num).collect()
    }

    /// SCAN-25 (decision 333): a channel scan needs no copy of the channels in the Radio task, nor a bit per
    /// channel: the UI sends the list's length, the priority positions, the resume rule and the start; the list is
    /// the slot's zone's channels in number order, and the zone's priority channel is at its place in it.
    #[test]
    fn a_start_sends_the_length() {
        let store = Sample::new();
        let mut app = app();
        app.set_channel(0, 1, 0, &store);
        while app.pop_cmd().is_some() {}
        start(&mut app, 0);
        let cmds = drain(&mut app, &store);
        let zone = app.slot(0).zone;
        let want: std::vec::Vec<u16> = (0..store.zone_len(zone)).filter_map(|i| store.zone_at(zone, i)).map(|c| c.num).collect();
        assert!(!want.is_empty());
        assert_eq!(walk(&app, 0, &store), want, "the zone's channels in number order");
        assert_eq!(cmds[0], RadioCmd::ScanSet { slot: 0, len: want.len() as u16 });
        assert!(matches!(cmds.last(), Some(RadioCmd::ScanChans { slot: 0, .. })), "the start comes last");
        // the zone's priority channel (sample zone 1: channel 11) at its place in the list
        let pri = store.data().zone_cfg(zone).pri[0].unwrap();
        let p = want.iter().position(|&n| n == pri).unwrap() as u16;
        assert!(cmds.contains(&RadioCmd::ScanPrio { slot: 0, k: 0, pos: p }), "{cmds:?}");
        assert_eq!(app.radio.feed, None, "all sent in one go");
    }

    /// SCAN-3 through the list: zones added with digits follow the slot's own, each in number order.
    #[test]
    fn added_zones_follow_the_slots_own() {
        let store = Sample::new();
        let mut app = app();
        app.set_channel(0, 1, 0, &store);
        let other = (0..10).find(|&z| z != 1 && store.zone_len(z) > 0).unwrap();
        app.radio.zones[0] = 1 << other | 1 << 1; // 1 is the slot's own: not twice
        let own: std::vec::Vec<u16> = (0..store.zone_len(1)).filter_map(|i| store.zone_at(1, i)).map(|c| c.num).collect();
        let more: std::vec::Vec<u16> = (0..store.zone_len(other)).filter_map(|i| store.zone_at(other, i)).map(|c| c.num).collect();
        assert_eq!(walk(&app, 0, &store), [own, more].concat());
    }

    /// CHAN-34.2: a slot on Local scans Local's members, nearest first as the list is.
    #[test]
    fn local_scans_its_members() {
        let store = Sample::new();
        let mut app = app();
        crate::local::tick(&mut app, &store);
        app.set_channel(0, crate::local::LOCAL, 0, &store);
        let want: std::vec::Vec<u16> = (0..app.local().len()).filter_map(|i| app.local().num(i)).collect();
        assert!(!want.is_empty());
        assert_eq!(walk(&app, 0, &store), want);
    }

    /// SCAN-30: a dual scan's two asks are both answered, and once.
    #[test]
    fn two_wants_are_both_answered() {
        let store = Sample::new();
        let mut app = app();
        while app.pop_cmd().is_some() {}
        let mut live = LiveAll::default();
        live.set_wants([Some((0, 998)), Some((0, 999))]);
        answer(&mut app, &live, &store);
        answer(&mut app, &live, &store);
        let got: std::vec::Vec<_> = core::iter::from_fn(|| app.pop_cmd()).collect();
        assert_eq!(got, [998, 999].map(|pos| RadioCmd::ScanEntry { slot: 0, pos, rx: 0 }));
    }

    /// SCAN-25: each ask is answered once, with the receive frequency at that position, or 0 for a position that
    /// is no stop (a Skip-flagged channel, an HF one, none there).
    #[test]
    fn wants_are_answered_once() {
        let store = Sample::new();
        let mut app = app();
        app.set_channel(1, 1, 0, &store);
        while app.pop_cmd().is_some() {}
        let c = at(&app, 1, 0, &store).unwrap();
        let mut live = LiveAll::default();
        live.set_want(Some((1, 0)));
        answer(&mut app, &live, &store);
        answer(&mut app, &live, &store);
        let rx = if stop(&c, relay(&app)) { c.rx } else { 0 };
        let mut want = std::vec::Vec::new();
        if stop(&c, relay(&app)) {
            // SCAN-28: its look first
            want.push(RadioCmd::ScanEntryLook { slot: 1, pos: 0, mode: ferrite_core::scan::Look::byte(c.cfg.mode, c.cfg.narrow), rx_tone: c.cfg.rx_tone });
        }
        want.push(RadioCmd::ScanEntry { slot: 1, pos: 0, rx });
        assert_eq!(core::iter::from_fn(|| app.pop_cmd()).collect::<std::vec::Vec<_>>(), want, "once per ask");
        live.set_want(Some((1, 999)));
        answer(&mut app, &live, &store);
        assert_eq!(app.pop_cmd(), Some(RadioCmd::ScanEntry { slot: 1, pos: 999, rx: 0 }), "nothing there: 0");
        // a Skip-flagged channel is no stop
        let n = len(&app, 1, &store);
        if let Some(p) = (0..n).find(|&p| at(&app, 1, p, &store).is_some_and(|c| c.skip())) {
            live.set_want(Some((1, p)));
            answer(&mut app, &live, &store);
            assert_eq!(app.pop_cmd(), Some(RadioCmd::ScanEntry { slot: 1, pos: p, rx: 0 }));
        }
    }

    /// The answers to every position of slot 0's list: the frequency, or 0 for no stop.
    fn answers(app: &mut App, store: &impl ChannelStore) -> std::vec::Vec<ferrite_core::freq::Freq10> {
        let mut live = LiveAll::default();
        let mut out = std::vec::Vec::new();
        while app.pop_cmd().is_some() {}
        for p in 0..len(app, 0, store) {
            live.set_want(Some((0, p)));
            answer(app, &live, store);
            while let Some(c) = app.pop_cmd() {
                if let RadioCmd::ScanEntry { rx, .. } = c {
                    out.push(rx);
                }
            }
        }
        out
    }

    /// CHAN-26.3 (ferrite#61): a CB zone scans. With the active slot on an 18-64 MHz channel the band relay is
    /// energised, so the scan stops on the zone's 18-64 MHz channels (chip 1 through the relay) and passes the
    /// others; on a VHF or UHF channel it is the other way round; below 18 MHz (HF mode's) is never a stop. A scan
    /// never moves the relay (SAFE-20).
    #[test]
    fn a_cb_zone_scans_on_the_relay_it_has() {
        use crate::chan::{channel, Table};
        use crate::slot::DEFAULT_CFG;
        use ferrite_core::freq::mhz;
        let chans = [
            channel(1, 0, mhz(26) + 96_500, "CB 1", DEFAULT_CFG),
            channel(2, 0, mhz(27) + 5_500, "CB 9", DEFAULT_CFG),
            channel(3, 0, mhz(7) + 10_000, "40 m", DEFAULT_CFG),
            channel(4, 0, mhz(446) + 625, "PMR 1", DEFAULT_CFG),
            channel(5, 0, mhz(27) + 40_500, "CB 40", DEFAULT_CFG),
        ];
        let store = Table { zones: &[b"CB"], channels: &chans };
        let mut app = app();
        app.set_channel(0, 0, 0, &store);
        assert!(app.slot(0).on_channel());
        assert_eq!(answers(&mut app, &store), [chans[0].rx, chans[1].rx, 0, 0, chans[4].rx], "on CB: the CB channels");
        app.set_channel(0, 0, 3, &store);
        assert_eq!(answers(&mut app, &store), [0, 0, 0, chans[3].rx, 0], "on PMR: the relay released, CB passed");
    }

    /// SCAN-14.1: a zone mixing CB and other channels is found as mixed, saying which side the scan takes.
    #[test]
    fn a_mixed_zone_is_found() {
        use crate::chan::{channel, Table};
        use crate::slot::DEFAULT_CFG;
        use ferrite_core::freq::mhz;
        let mixed = [channel(1, 0, mhz(27) + 5_500, "CB 9", DEFAULT_CFG), channel(2, 0, mhz(446) + 625, "PMR 1", DEFAULT_CFG)];
        let store = Table { zones: &[b"Mix"], channels: &mixed };
        let mut app = app();
        app.set_channel(0, 0, 0, &store);
        let split = |app: &App, store: &Table| {
            let mut f = Feed::new(0, true);
            assert!(f.read(app, len(app, 0, store), store));
            f.split().then(|| relay(app))
        };
        assert_eq!(split(&app, &store), Some(true), "on CB: CB only");
        app.set_channel(0, 0, 1, &store);
        assert_eq!(split(&app, &store), Some(false), "on PMR: CB skipped");
        let plain = [channel(1, 0, mhz(7) + 10_000, "40 m", DEFAULT_CFG), channel(2, 0, mhz(446) + 625, "PMR 1", DEFAULT_CFG)];
        let store = Table { zones: &[b"Plain"], channels: &plain };
        app.set_channel(0, 0, 1, &store);
        assert_eq!(split(&app, &store), None, "below 18 MHz is neither side");
    }

    /// CHAN-37 (decision 506): with no zones, a slot on the implicit zone scans every channel.
    #[test]
    fn no_zones_scans_every_channel() {
        use crate::chan::{channel, Table};
        use crate::slot::DEFAULT_CFG;
        use ferrite_core::freq::mhz;
        let chans = [channel(3, NO_ZONE, mhz(446) + 625, "PMR 1", DEFAULT_CFG), channel(8, NO_ZONE, mhz(446) + 13_125, "PMR 2", DEFAULT_CFG)];
        let store = Table { zones: &[], channels: &chans };
        let mut app = app();
        app.set_channel(0, NO_ZONE, 1, &store);
        assert_eq!(walk(&app, 0, &store), [3, 8]);
        assert_eq!(answers(&mut app, &store), [chans[0].rx, chans[1].rx]);
    }

    /// SCAN-25: when the channels change under a running channel scan, its list goes again (no restart: no
    /// start).
    #[test]
    fn a_change_sends_the_list_again() {
        let store = Sample::new();
        let mut app = app();
        app.set_channel(0, 1, 0, &store);
        while app.pop_cmd().is_some() {}
        app.scan_mask = 1;
        app.now = LIST_MS;
        feed(&mut app, &store);
        while app.pop_cmd().is_some() {}
        app.now += LIST_MS + 100; // (2 ms more for each channel in it)
        app.radio.scan_ver = app.radio.scan_ver.wrapping_add(1); // as if the store's version moved
        let cmds = drain(&mut app, &store);
        assert!(matches!(cmds.first(), Some(RadioCmd::ScanSet { slot: 0, .. })), "{cmds:?}");
        assert!(!cmds.iter().any(|c| matches!(c, RadioCmd::ScanChans { .. })));
        let again = drain(&mut app, &store);
        assert!(again.is_empty(), "once: {again:?}");
    }
}
