//! Dual scan (SCAN-15, SCAN-30, MENU 0 1 6): a channel scan whose list spans both bands walks its stops below
//! 300 MHz on chip 0 and those above on chip 1 at the same time.
//!
//! The slot's own [`Scan`] is the *lead*: it walks one band's stops, and everything outside the scan (the card, the
//! watch, the audio, the keys, PTT) knows only it. A [`Walker`], the *mate*, walks the other band's on the other chip
//! ([`ChanScans::mate_tick`]). When the mate stops on a call the two change places: the slot's scan is then on that
//! call exactly as if it had walked there, and the band it left waits, its chip asleep, until the scan goes on.
//!
//! Which chip a position belongs to is learned from the UI's answers (two bits a position, [`Dual`]); until every
//! position is known the scan is the ordinary one. Only while no other slot is listened to ([`slots_allow`]).

use super::*;
use crate::msg::RadioCmd;
use crate::path::{Hold, Path, Steps};

/// The longest list a dual scan walks: two whole zones' worth. A longer one is scanned the ordinary way.
pub const DUAL_MAX: u16 = 512;
const WORDS: usize = DUAL_MAX as usize / 32;

/// The chip a frequency is on; None where it needs the band relay (18-64 MHz: SCAN-14 keeps those to themselves).
fn chip_of(f: Freq10) -> Option<u8> {
    (!crate::path::Sel::rx(f).relay()).then(|| crate::freq::band(f).1)
}

/// The place of the band the slot isn't on: what a [`Scan`] has of its own while two share the rest (the resume rule,
/// the direction, the skips).
#[derive(Clone, Copy, Debug)]
struct Walker {
    st: St,
    pos: u16,
    again: bool,
}

impl Walker {
    fn of(s: &Scan) -> Walker {
        Walker { st: s.st, pos: s.pos, again: s.again }
    }

    /// As a whole engine, with what `s` shares. No priority looks: they are the lead's (SCAN-12).
    fn scan(&self, s: &Scan) -> Scan {
        Scan { st: self.st, pos: self.pos, again: self.again, quiet: false, prio_ms: 0, look: None, back: NO_WANT, ..*s }
    }
}

/// What the dual scan keeps (152 bytes): for one slot's list at a time.
#[derive(Clone, Debug)]
pub struct Dual {
    /// The setting (0 1 6).
    on: bool,
    /// The slot whose list the map is, plus one; 0 none.
    slot: u8,
    /// Not for a dual scan whatever the map: a stop needing the relay, or a channel received on one band whose
    /// transmit frequency, scanned too (SCAN-22), is on the other.
    unfit: bool,
    /// The chip the lead walks; the mate walks the other.
    lead: u8,
    mate: Option<Walker>,
    /// Each position's bit: a stop on chip 0, on chip 1; both: no stop; neither: not answered yet.
    map: [[u32; WORDS]; 2],
}

impl Dual {
    pub const fn new() -> Self {
        Dual { on: false, slot: 0, unfit: false, lead: 0, mate: None, map: [[0; WORDS]; 2] }
    }

    fn reset(&mut self, slot: u8) {
        (self.slot, self.unfit, self.mate) = (slot, false, None);
        for w in self.map.iter_mut().flatten() {
            *w = 0;
        }
    }

    fn bits(&self, p: u16) -> (bool, bool) {
        let (w, b) = (p as usize / 32, p % 32);
        let of = |c: usize| self.map[c].get(w).is_some_and(|x| x >> b & 1 != 0);
        (of(0), of(1))
    }

    /// The chip position `p` is a stop on.
    fn chip(&self, p: u16) -> Option<u8> {
        match self.bits(p) {
            (true, false) => Some(0),
            (false, true) => Some(1),
            _ => None,
        }
    }

    /// The UI's answer for a position (0: no stop).
    fn learn(&mut self, p: u16, rx: Freq10) {
        if p >= DUAL_MAX {
            return;
        }
        let c = (rx != 0).then(|| chip_of(rx));
        self.unfit |= c == Some(None);
        for (n, m) in self.map.iter_mut().enumerate() {
            let on = c.is_none_or(|c| c == Some(n as u8));
            let (w, b) = (p as usize / 32, 1 << (p % 32));
            m[w] = if on { m[w] | b } else { m[w] & !b };
        }
    }

    /// The first position not answered yet.
    fn unknown(&self, len: u16) -> Option<u16> {
        (0..WORDS).find_map(|w| {
            let gaps = !(self.map[0][w] | self.map[1][w]);
            (gaps != 0).then(|| (w * 32) as u16 + gaps.trailing_zeros() as u16)
        }).filter(|&p| p < len)
    }

    /// Every position known, and each chip with a stop left that isn't skipped for this scan (`div`: 2 when the
    /// scan's positions are doubled, SCAN-22).
    fn ready(&self, len: u16, s: &Scan, div: u16) -> bool {
        if self.unfit || len > DUAL_MAX || self.unknown(len).is_some() {
            return false;
        }
        let skipped = |p: u16| s.nuisance[..s.nn as usize].iter().any(|&x| x.is_multiple_of(div) && x / div == p);
        (0..2u8).all(|c| (0..len).any(|p| self.chip(p) == Some(c) && !skipped(p)))
    }
}

/// One chip's share of a slot's list: the whole list (its priority channels are looked at whatever their band), of
/// which the scan goes only to this chip's stops ([`List::walks`]).
#[derive(Clone, Copy, Debug)]
pub struct Half<'a> {
    l: ChanList<'a>,
    tx: bool,
    dual: &'a Dual,
    chip: u8,
}

impl List for Half<'_> {
    fn len(&self) -> u16 {
        if self.tx { WithTx(self.l).len() } else { self.l.len() }
    }
    fn at(&self, i: u16) -> Option<Freq10> {
        if self.tx { WithTx(self.l).at(i) } else { self.l.at(i) }
    }
    fn priority(&self, k: u8) -> Option<u16> {
        if self.tx { WithTx(self.l).priority(k) } else { self.l.priority(k) }
    }
    fn walks(&self, i: u16) -> bool {
        self.dual.chip(if self.tx { i / 2 } else { i }) == Some(self.chip)
    }
}

/// What the mate's chip read, on the frequency it was read on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    /// The stop the chip was tuned to: a reading of another stop is none of the mate's (SCAN-29.4).
    pub stop: Freq10,
    /// Since when the chip and its receive path have had it (SCAN-21.3).
    pub at: u32,
    pub open: bool,
    pub tone: Tone,
    /// SCAN-29: it reads empty.
    pub quiet: bool,
}

/// The other chip while a dual scan runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lend {
    pub chip: u8,
    /// The stop to tune, and how it receives; None while its frequency is awaited (the chip stays as it is).
    pub tune: Option<(Freq10, Option<Look>)>,
}

/// SCAN-30.3: whether the slots' set-up leaves the second chip to the active slot's scan: no other slot listened to
/// (`set` less those turned `off`) and no priority slot (`prio`: APRS's). Each stop comes round twice as often on both
/// chips, and so do its waits for a tone, which hold the scan's turn: beside a channel with a standing carrier of
/// another tone, a watched slot had two fifths less listening than with one chip.
pub fn slots_allow(set: u8, active: u8, off: u8, prio: u8) -> bool {
    prio | set & !off & !(1 << active) == 0
}

/// SAFE-24: both band receive selects on for the mate (`want`), or the dual scan's hold let go (the broadcast's and the
/// bench's `rx both` are their own, `path::Hold`). True when both are on; never while keyed or with the relay energised.
pub fn hold(path: &mut Path, want: bool, out: &mut Steps) -> bool {
    let _ = path.hold_both(Hold::Dual, want, out);
    want && path.both()
}

impl ChanScans {
    /// 0 1 6 is on.
    pub fn dual_on(&self) -> bool {
        self.dual.on
    }

    /// The commands' share: the setting, and what the answers say about each position's chip.
    pub(super) fn dual_cmd(&mut self, c: &RadioCmd) {
        let d = &mut self.dual;
        match *c {
            RadioCmd::DualScan(on) if on != d.on => {
                d.on = on;
                d.reset(0);
            }
            RadioCmd::ScanTx(_) => d.reset(0),
            RadioCmd::ScanSet { slot, .. } if d.on => d.reset(slot % 3 + 1),
            RadioCmd::ScanEntry { slot, pos, rx } if d.slot == slot % 3 + 1 => d.learn(pos, rx),
            RadioCmd::ScanEntryTx { slot, pos, tx } if d.slot == slot % 3 + 1 && self.tx => {
                // the input of a channel received on one band and sent on the other: a stop on the wrong chip
                d.unfit |= d.chip(pos).is_some_and(|c| chip_of(tx) != Some(c));
            }
            _ => {}
        }
    }

    /// The slot's scan runs on both chips now.
    pub fn dual_live(&self, slot: usize) -> bool {
        self.dual.mate.is_some() && self.dual.slot as usize == slot % 3 + 1
    }

    /// One chip's share, as the scan's own list type: the engine is built for one list type only.
    fn half(&self, i: usize, chip: u8) -> Walk<'_> {
        let l = ChanList { slot: i as u8, span: &self.spans[i], cache: &self.cache };
        Walk::Half(Half { l, tx: self.tx, dual: &self.dual, chip })
    }

    /// The lead's share of `slot`'s list, while its scan runs on both chips.
    pub(super) fn lead_walk(&self, slot: usize) -> Option<Walk<'_>> {
        self.dual_live(slot).then(|| self.half(slot, self.dual.lead))
    }

    /// Before the scans step: whether `slot`'s scan runs on both chips from here. `allowed`: the radio can give it the
    /// second one (SCAN-30.4). It can once every position's band is known, with stops left on both.
    #[inline(never)]
    pub fn dual_plan(&mut self, slot: usize, scan: &Scan, now: u32, allowed: bool) {
        let i = slot % 3;
        let alone = self.on.iter().filter(|&&o| o).count() == 1;
        if !(self.dual.on && allowed && alone && self.on[i] && scan.running()) {
            self.dual.mate = None;
            return;
        }
        if self.dual.slot as usize != i + 1 {
            self.dual.reset(i as u8 + 1); // another slot's list, or 0 1 6 just turned on
        }
        let div = 1 + self.tx as u16;
        if !self.dual.ready(self.spans[i].len, scan, div) {
            self.dual.mate = None;
        } else if self.dual.mate.is_none() {
            // The lead goes on where it is, on its band; the mate starts at the other band's next stop from there.
            let Some(c) = self.dual.chip(scan.pos / div) else { return };
            let m = Walker { st: St::Step(now), pos: scan.pos, again: false };
            if let Some(pos) = m.scan(scan).next(&self.half(i, c ^ 1), None) {
                (self.dual.lead, self.dual.mate) = (c, Some(Walker { pos, ..m }));
            }
        }
    }

    /// \* on `slot`'s call: with that stop skipped a band may have none left, and then the scan is an ordinary one over
    /// the rest (its own band's end isn't the scan's).
    pub(super) fn dual_skip(&mut self, i: usize, scan: &Scan) {
        let mut s = *scan;
        if let (true, Some(x)) = (s.on_hit(), s.nuisance.get_mut(s.nn as usize)) {
            (*x, s.nn) = (s.pos, s.nn + 1);
            if self.dual_live(i) && !self.dual.ready(self.spans[i].len, &s, 1 + self.tx as u16) {
                self.dual.mate = None;
            }
        }
    }

    /// The mate's step, after the lead's in the same tick (so a call on each is the lead's first). `r`: what its chip
    /// read, if it was on the air. Some when it stops on a call: it is the slot's scan now, on that stop.
    #[inline(never)]
    pub fn mate_tick(&mut self, slot: usize, scan: &mut Scan, now: u32, r: Option<Read>) -> Option<Out> {
        let i = slot % 3;
        let w = self.dual.mate.filter(|_| self.dual_live(i) && scan.running() && !scan.on_hit())?;
        let mut m = w.scan(scan);
        let l = self.half(i, self.dual.lead ^ 1);
        let mut o = match l.at(w.pos) {
            None => m.pass(&l, now),
            Some(_) if m.skipped(&l, w.pos) => m.pass(&l, now), // skipped since, from a priority look's call
            Some(PENDING) => return None,
            Some(f) => {
                let r = r.filter(|r| r.stop == f)?;
                m.heard_from(r.at);
                if matches!(m.st, St::Tone(t) if (r.at.wrapping_sub(t) as i32) > 0) {
                    m.st = St::Step(r.at); // the chip was away (a priority look): the tone is waited for afresh
                }
                m.quiet = r.quiet;
                let o = m.tick_toned(&l, now, r.open, r.tone);
                Out { tune: if o.hit.is_some() { Some(f) } else { o.tune }, ..o }
            }
        };
        if o.hit.is_none() {
            self.dual.mate = m.running().then(|| Walker::of(&m));
            scan.wrong = m.wrong; // SCAN-20.5: what it learned of its stops' tones
            return None;
        }
        let was = Walker::of(scan);
        *scan = Scan { prio_ms: scan.prio_ms, ..m };
        self.pending[i] = false;
        (self.dual.lead, self.dual.mate) = (self.dual.lead ^ 1, Some(was));
        o.tune = o.tune.filter(|&f| f != PENDING);
        Some(o)
    }

    /// After the watch turn: what the other chip does while `slot`'s scan runs on both. None: nothing, it is as in an
    /// ordinary scan (asleep while the scan holds on a call; the scan's own, for a priority look on its band).
    #[inline(never)]
    pub fn lend(&self, slot: usize, scan: &Scan, path: Option<u8>) -> Option<Lend> {
        let i = slot % 3;
        let w = self.dual.mate.filter(|_| self.dual_live(i) && scan.running() && !scan.on_hit())?;
        let chip = self.dual.lead ^ 1;
        path.filter(|&p| p != chip)?;
        let at = self.half(i, chip).at(w.pos).filter(|&f| f != PENDING);
        let look = self.cache.get(i as u8, w.pos / (1 + self.tx as u16)).and_then(|e| e.look_at(self.tx && !w.pos.is_multiple_of(2)));
        Some(Lend { chip, tune: at.map(|f| (f, look)) })
    }

    /// The next stops ahead of the lead or the mate on its own chip, into every second place of `out`: in one pass, a
    /// long list with few stops on one band being walked once a tick, not once a stop.
    fn ahead(&self, i: usize, up: bool, from: u16, chip: u8, out: &mut [Option<u16>]) {
        let n = self.spans[i].len;
        let mut out = out.iter_mut().step_by(2);
        let mut p = from;
        for _ in 1..n {
            p = match up {
                true if p + 1 >= n => 0,
                true => p + 1,
                false if p == 0 => n - 1,
                false => p - 1,
            };
            if self.dual.chip(p) == Some(chip) {
                let Some(x) = out.next() else { return };
                *x = Some(p);
            }
        }
    }

    /// The positions a dual scan wants in the cache, the priority channels and where the two are, then the
    /// next [`EACH`] stops of each in turn. While its list is being learned: the ordinary scan's.
    fn wanted(&self, i: usize, s: &Scan) -> [Option<u16>; DUAL_KEEP] {
        let mut k = [None; DUAL_KEEP];
        let here = chan_at(s, self.tx);
        // the priority channels first, as [`want`]
        for (j, x) in k[..PRIO_MAX].iter_mut().enumerate() {
            *x = self.spans[i].prio(j as u8);
        }
        let mate = self.dual.mate.filter(|_| self.dual_live(i));
        k[PRIO_MAX] = Some(here);
        let n = self.spans[i].len as u32;
        if let Some(w) = mate {
            let m = w.pos / (1 + self.tx as u16);
            k[PRIO_MAX + 1] = Some(m);
            let far = &mut k[2 + PRIO_MAX..];
            self.ahead(i, s.up, here, self.dual.lead, far);
            self.ahead(i, s.up, m, self.dual.lead ^ 1, &mut far[1..]);
        } else {
            for (d, x) in (1..=(AHEAD as u32).min(n.saturating_sub(1))).zip(&mut k[2 + PRIO_MAX..]) {
                *x = Some((if s.up { here as u32 + d } else { here as u32 + n - d % n } % n) as u16);
            }
        }
        k
    }

    /// The slot a dual scan is for, or is being learned for: it scans alone.
    fn dual_slot(&self) -> Option<usize> {
        let i = (self.dual.slot as usize).checked_sub(1)?;
        (self.dual.on && self.on[i] && self.on.iter().filter(|&&o| o).count() == 1).then_some(i)
    }

    /// The next position to ask the UI for, for the dual scan's slot: what it wants soon, then its list's positions not
    /// known yet. None for any other scan (outer), or with nothing to ask.
    pub(super) fn dual_want(&self, scans: &[Scan; 3]) -> Option<Option<(u8, u16)>> {
        let i = self.dual_slot()?;
        let (s, span) = (&scans[i], &self.spans[i]);
        if !s.running() || span.is_empty() {
            return Some(None);
        }
        let missing = |p: &u16| span.valid(*p) && self.cache.get(i as u8, *p).is_none();
        let soon = self.wanted(i, s).into_iter().flatten().find(missing);
        let learn = || self.dual.unknown(span.len).filter(|_| span.len <= DUAL_MAX && !self.dual.unfit);
        Some(soon.or_else(learn).map(|p| (i as u8, p)))
    }

    /// SCAN-30: [`ChanScans::want`], and while both chips walk the next position after it wanted soon: asked for with it,
    /// or a list longer than the cache was walked only as fast as one answer a tick (90 channels a second, not 125). An
    /// ordinary scan asks for two as well: a list of 512 went at 42 to 49 a second, a short one at 62.
    pub fn wants(&self, scans: &[Scan; 3]) -> [Option<(u8, u16)>; 2] {
        let Some(i) = self.dual_slot().filter(|&i| scans[i].running() && self.dual_live(i)) else {
            let first = self.want(scans);
            return [first, first.and_then(|_| self.want_but(scans, first))];
        };
        let mut missing = self.wanted(i, &scans[i]).into_iter().flatten().filter(|&p| self.spans[i].valid(p) && self.cache.get(i as u8, p).is_none()).map(|p| (i as u8, p));
        let first = missing.next();
        [first, missing.find(|&w| Some(w) != first)]
    }

    /// What of the dual scan's slot stays in the cache, over [`ChanScans::keeps`]: with two walking, one that waits for
    /// a tone would lose its next stops to the other.
    pub(super) fn dual_keep(&self, scans: &[Scan; 3], k: &mut [(u8, u16)]) {
        if let Some(i) = self.dual_slot() {
            for (x, p) in k.iter_mut().zip(self.wanted(i, &scans[i])) {
                *x = p.map_or(*x, |p| (i as u8, p));
            }
        }
    }
}

/// The positions [`ChanScans::wanted`] names: the two walkers', the priority channels and each one's next stops.
pub(super) const DUAL_KEEP: usize = 2 + PRIO_MAX + 2 * EACH as usize;
/// How many stops ahead each of the two is asked for: [`AHEAD`], or what the cache holds for both beside the rest, or
/// they push each other's next stops out for ever.
const EACH: u16 = {
    let room = (CACHE - 2 - PRIO_MAX) / 2;
    if room < AHEAD as usize { room as u16 } else { AHEAD }
};

#[cfg(test)]
mod tests;
