//! The scan engine (manual chapter 14): one slot walking a [`List`] (channels in number order, or a range at
//! its step, SCAN-4), stopping on a carrier and going on by the resume rule (SCAN-5), skipping what is flagged
//! (SCAN-9, SCAN-10) or skipped for this scan (SCAN-11, SCAN-18), looking at the priority channels at their
//! interval (SCAN-12), turned by ▲▼ (SCAN-16) and ended by PTT (SCAN-19). The Radio task tunes the frequency
//! it names and reports the squelch back on the next [`Scan::tick`].
//!
//! Range scans take a fast pass (SCAN-21): each step reads the RSSI only for [`FAST_STEP_MS`], and a step over
//! the floor is held for a full squelch check before it counts as a hit. [`Scan::check`] tells the Radio task
//! which of the two its `open` answers. [`WithTx`] adds a channel's transmit frequency after its receive one
//! (SCAN-22).
//!
//! Channel scans (the slot's zone and the zones added with digits) run in the Radio task from [`ChanSpan`] and
//! [`FreqCache`] (see there): the UI sends how many positions the scan's list has and the Radio task asks it for
//! what is at a position, a few steps ahead, so it never holds a copy of the channels, nor a bit per channel.
//!
//! Timings without a rule of their own are written into the manual as "to confirm on the bench" (SCAN-20).

use crate::freq::Freq10;

pub mod dual;

/// How long each step listens before going on (SCAN-20.1, decision 166): stock's 70 ms watch dwell. A carrier
/// counts as a hit from half of it on, the chip's squelch settled after the retune: with 50 ms (a hit from 25 ms)
/// the radio never stopped on a 70 cm channel a band away (Oct 15, 2026).
pub const STEP_MS: u32 = 70;
/// A range scan's fast pass: how long each step reads the RSSI before going on (to confirm on the bench; the
/// target is at least nicFW's 30 steps a second, SCAN-21).
pub const FAST_STEP_MS: u32 = 15;
/// SCAN-29: how long after a retune the RSSI and noise tell an empty stop from a carrier. Measured on black (Dec 27,
/// 2026): a carrier at the squelch's edge reads under the noise threshold from 12 ms, an empty channel never within 10
/// of it by then, also after a change of chip; the chip's squelch bit needs about 40 ms.
pub const QUIET_MS: u32 = 13;
/// SCAN-21.3: a stop tuned this much later than the scan chose it waited for its chip ([`Scan::heard_from`]).
const WAITED_MS: i32 = 10;
/// A carrier-drop resume: after the carrier drops on a hit, it waits this long before going on (SCAN-20.2; a timed
/// resume waits its own time instead, SCAN-5.1).
pub const RESUME_WAIT_MS: u32 = 2_000;
/// How long a priority look listens on each priority channel (SCAN-20.1: a step's).
pub const PRIO_DWELL_MS: u32 = STEP_MS;
/// Nuisance skips held for one scan (SCAN-11).
pub const NUISANCE: usize = 8;
/// SCAN-20.5: a stop (or priority channel) whose carrier twice had its whole wait and not the right tone is passed
/// without one for this long, unless the tone is there or the carrier went in between: a repeater that is always up with
/// another group's tone cost 0.25 s a lap (longer than a call and its resume wait, or every search starts anew), and on the priority channel that much of the call being heard.
pub const WRONG_TONE_MS: u32 = 10_000;
/// A stop that had one such wait: its tone may only have been missed (a mobile's flutter), so it gets another.
const ONCE: u16 = 0x8000;
/// How many such stops are remembered (4 B each).
const WRONG: usize = 8;
/// SCAN-20.4 (decision 585): how long a carrier on a stop with a receive CTCSS tone holds the step for the tone, from
/// the moment it counted (SCAN-20.1). The chip's CTCSS response time is 75–125 ms (BK4829 datasheet, CTRES); twice
/// its worst, to confirm on the bench.
pub const TONE_WAIT_CTCSS_MS: u32 = 250;
/// SCAN-20.4: likewise for a receive DCS code: the chip's CDCSS response time is 171 ms typical (CDRES).
pub const TONE_WAIT_DCS_MS: u32 = 400;

/// What a scan walks: positions 0..len, each a frequency or skipped.
pub trait List {
    fn len(&self) -> u16;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The frequency at `i`; None when it is never stopped on (a channel's Skip flag, an empty channel, a
    /// preset's skipped frequency).
    fn at(&self, i: u16) -> Option<Freq10>;
    /// The `k`th priority position (SCAN-12), None past the last.
    fn priority(&self, _k: u8) -> Option<u16> {
        None
    }
    /// The transmit frequency at `i` when it differs from the receive one (a shift or split), for [`WithTx`].
    fn tx_at(&self, _i: u16) -> Option<Freq10> {
        None
    }
    /// Whether the scan goes to `i` in its turn (a dual scan's other chip has the rest, SCAN-30); a priority look goes
    /// anywhere.
    fn walks(&self, _i: u16) -> bool {
        true
    }
    /// Whether a skip of position `x` (SCAN-11) is one of `i` too.
    fn skips(&self, x: u16, i: u16) -> bool {
        x == i
    }
}

/// SCAN-22: a list with each channel's transmit frequency after its receive one, for channels with a shift or
/// split (the others' odd positions are never stopped on). Positions are doubled: channel `i` is `2 * i`.
#[derive(Clone, Copy, Debug)]
pub struct WithTx<L>(pub L);

impl<L: List> List for WithTx<L> {
    fn len(&self) -> u16 {
        self.0.len().saturating_mul(2)
    }

    fn at(&self, i: u16) -> Option<Freq10> {
        if i.is_multiple_of(2) {
            self.0.at(i / 2)
        } else {
            match self.0.at(i / 2) {
                Some(PENDING) => Some(PENDING), // not known to have none: going down, a slow UI's inputs were passed by
                rx => rx.and(self.0.tx_at(i / 2)).filter(|&t| Some(t) != rx),
            }
        }
    }

    fn priority(&self, k: u8) -> Option<u16> {
        self.0.priority(k).map(|p| p * 2)
    }

    /// A repeater skipped is skipped whole; its input skipped (noise there) leaves the repeater in the scan (SCAN-22).
    fn skips(&self, x: u16, i: u16) -> bool {
        x == i || x.is_multiple_of(2) && x / 2 == i / 2
    }
}

/// A range preset: `lo` to `hi` at `step` (SCAN-4), its skipped frequencies never stopped on (SCAN-10).
#[derive(Clone, Copy, Debug)]
pub struct Range<'a> {
    pub lo: Freq10,
    pub hi: Freq10,
    pub step: Freq10,
    pub skipped: &'a [Freq10],
}

/// The 8.33 kHz step in 10 Hz units as a range stores it: walked as 25 kHz / 3 (VFO-18.1), not a flat 8.330 kHz.
pub const STEP_833: Freq10 = 833;

impl Range<'_> {
    /// Position `i`'s offset from `lo`: `i` steps, the 8.33 kHz step on its grid (0, 833, 1667, 2500 in each 25 kHz:
    /// ferrite#616, a flat 8.330 kHz drifted 3.3 Hz a step, 7.6 kHz across the airband).
    fn offset(&self, i: u32) -> u32 {
        if self.step == STEP_833 { (i * 2_500 + 1) / 3 } else { i * self.step.max(1) }
    }

    /// The last position at or below `d` above `lo`.
    fn index(&self, d: u32) -> u32 {
        if self.step == STEP_833 { (d * 3 + 1) / 2_500 } else { d / self.step.max(1) }
    }
}

impl List for Range<'_> {
    fn len(&self) -> u16 {
        (self.index(self.hi.saturating_sub(self.lo)) + 1).min(u16::MAX as u32) as u16
    }

    fn at(&self, i: u16) -> Option<Freq10> {
        let f = self.lo + self.offset(i as u32);
        (f <= self.hi && !self.skipped.contains(&f)).then_some(f)
    }
}

/// SCAN-4.1 (ferrite#735): a VFO's band scan at the slot's own step: the band `f` is in ([`band_range`]'s edges)
/// walked at `step` (10 Hz units; [`STEP_833`] on the 8.33 kHz grid), its last position the last one inside the band.
/// A step under 2.5 kHz keeps the band's usual step: 2 m at 10 Hz would take hours a pass.
pub fn band_range_at(f: Freq10, step: Freq10) -> Range<'static> {
    let b = band_range(f);
    if step < 250 || step == b.step {
        return b;
    }
    Range { lo: b.lo, hi: b.hi + b.step - 1, step, skipped: &[] }
}

/// The band a range scan walks when it isn't given a preset: the band `f` is in, at its usual step (the Radio
/// task's band scan, as the simulators' fake radio scans). Outside these, a window of 1 MHz each side at 12.5 kHz.
pub fn band_range(f: Freq10) -> Range<'static> {
    use crate::freq::mhz;
    // lo, hi, step (10 Hz units): HF, 6 m, airband, 2 m and VHF, marine, 1.25 m, UHF. 5 kHz on the VHF bands
    // covers both the 15 kHz and 12.5 kHz channel plans' usual frequencies (146.520, 145.500).
    // A `static`: the Radio task reads it, and only named statics stay in the firmware's fast flash (memory.x).
    static BANDS: [(Freq10, Freq10, Freq10); 7] = [
        (mhz(1) + 80_000, mhz(30), 500),
        (mhz(50), mhz(54), 500),
        (mhz(108), mhz(137), 2_500),
        (mhz(137), mhz(156), 500),
        (mhz(156), mhz(163), 2_500),
        (mhz(220), mhz(225), 500),
        (mhz(400), mhz(520), 1_250),
    ];
    let (lo, hi, step) = BANDS
        .iter()
        .copied()
        .find(|&(lo, hi, _)| (lo..hi).contains(&f))
        .unwrap_or((f.saturating_sub(mhz(1)), f + mhz(1), 1_250));
    Range { lo, hi: hi - step, step, skipped: &[] }
}

/// Where `f` is in `r` (its nearest step at or below).
pub fn range_pos(r: &Range<'_>, f: Freq10) -> u16 {
    r.index(f.saturating_sub(r.lo)).min(r.len().saturating_sub(1) as u32) as u16
}

/// SCAN-5's resume rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    /// This many seconds after the carrier drops (SCAN-5.1, decision 562): the wait starts again at each drop, and
    /// a carrier back before it runs out keeps the scan on the hit.
    Time(u8),
    /// [`RESUME_WAIT_MS`] after the carrier drops.
    Drop,
    /// Stop on the hit: the scan ends there.
    Never,
}

impl Resume {
    /// The settings' encoding (0 1 2, a zone's, a preset's): 1-10 seconds, 11 carrier drop, 12 stop on hit;
    /// anything else is 5 s.
    pub const fn from_code(c: u8) -> Resume {
        match c {
            1..=10 => Resume::Time(c),
            11 => Resume::Drop,
            12 => Resume::Never,
            _ => Resume::Time(5),
        }
    }

    /// A zone's or a preset's rule over the radio's: 0 (Global) takes `global`'s (SCAN-5, SCAN-24).
    pub const fn code_over(own: u8, global: u8) -> u8 {
        if own == 0 {
            global
        } else {
            own
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    Off,
    /// Listening at `pos` since.
    Step(u32),
    /// The fast pass found the RSSI over the floor at `pos` since: listening with the squelch to confirm.
    Confirm(u32),
    /// On a hit at `pos`; the carrier dropped at this time, if it has (and not come back since).
    Hit(Option<u32>),
    /// SCAN-20.4: a carrier at `pos` since, on a stop with a receive tone not heard yet: waiting for it.
    Tone(u32),
}

/// SCAN-20.4 (decision 585): the receive tone of the stop tuned now, as the Radio task reads it for
/// [`Scan::tick_toned`]: none (a range scan, or a channel without one), or a CTCSS tone or DCS code with whether the
/// chip hears it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Off,
    Ctcss(bool),
    Dcs(bool),
}

impl Tone {
    /// From the slot's receive tone as the Radio task keeps it (0 none, bit 15 a DCS code) and whether the chip hears
    /// it now.
    pub fn of(rx_tone: u16, heard: bool) -> Tone {
        match rx_tone {
            0 => Tone::Off,
            t if t & 0x8000 == 0 => Tone::Ctcss(heard),
            _ => Tone::Dcs(heard),
        }
    }

    /// The carrier may count as a hit: no tone wanted, or it is heard.
    fn heard(self) -> bool {
        !matches!(self, Tone::Ctcss(false) | Tone::Dcs(false))
    }

    fn wait_ms(self) -> u32 {
        match self {
            Tone::Dcs(_) => TONE_WAIT_DCS_MS,
            _ => TONE_WAIT_CTCSS_MS,
        }
    }
}

/// What [`Scan::tick`]'s `open` should answer for the step tuned now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// The RSSI is over the noise floor (the fast pass: no squelch wait).
    Rssi,
    /// The squelch is open (a carrier, SQL-1).
    Squelch,
}

/// What to do now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Out {
    /// Tune here (only when it changes).
    pub tune: Option<Freq10>,
    /// A new hit at this position (count it, log it).
    pub hit: Option<u16>,
    /// The scan ended (stop on hit, or nothing left to scan).
    pub ended: bool,
}

/// The engine (60 bytes).
#[derive(Clone, Copy, Debug)]
pub struct Scan {
    st: St,
    pos: u16,
    start: u16,
    up: bool,
    pub resume: Resume,
    /// The priority look's interval (0 1 3; 0 = off).
    pub prio_ms: u32,
    prio_at: u32,
    /// Looking at priority `k` since, coming back to `pos` after.
    look: Option<(u8, u32)>,
    /// Where the scan was when a priority channel's call took it (`pos` is that channel meanwhile): it goes on from there,
    /// or a busy priority channel kept it from the rest of a long list. [`NO_WANT`]: none.
    back: u16,
    nuisance: [u16; NUISANCE],
    nn: u8,
    /// Nuisance skips this scan (SCAN-7's count).
    pub skips: u8,
    pub hits: u8,
    /// A range scan: steps take the fast pass (SCAN-21).
    pub fast: bool,
    /// SCAN-29: the stop tuned now is empty (its RSSI or noise says so, [`QUIET_MS`] or more after its retune): the
    /// next tick leaves it. Set by the Radio task before the tick, which takes it.
    pub quiet: bool,
    /// SCAN-29.2: this step already started again once.
    again: bool,
    /// SCAN-20.5: the stops whose carrier hadn't their tone, and when that was (64 ms units).
    wrong: [(u16, u16); WRONG],
}

impl Default for Scan {
    fn default() -> Self {
        Self::new()
    }
}

impl Scan {
    pub const fn new() -> Self {
        Scan {
            st: St::Off,
            pos: 0,
            start: 0,
            up: true,
            resume: Resume::Time(5),
            prio_ms: 0,
            prio_at: 0,
            look: None,
            back: NO_WANT,
            nuisance: [0; NUISANCE],
            wrong: [(u16::MAX, 0); WRONG],
            nn: 0,
            skips: 0,
            hits: 0,
            fast: false,
            quiet: false,
            again: false,
        }
    }

    pub fn running(&self) -> bool {
        self.st != St::Off
    }

    /// Stopped on a hit, or in the resume wait after one.
    pub fn on_hit(&self) -> bool {
        matches!(self.st, St::Hit(..))
    }

    pub fn pos(&self) -> u16 {
        self.pos
    }

    /// Scanning upward (SCAN-16).
    pub fn up(&self) -> bool {
        self.up
    }

    /// The step at the position starts again now: its frequency arrived late (a channel scan's [`PENDING`]),
    /// so it gets its full listen once tuned.
    pub fn restep(&mut self, now: u32) {
        self.quiet = false; // SCAN-29.4: read on the stop before
        if let St::Step(_) | St::Confirm(_) | St::Tone(_) = self.st {
            self.st = St::Step(now);
        }
    }

    /// SCAN-29.2: the stop's chip comes back to it after a watched slot's turn: a step under way starts
    /// again, once, so it gets its listen; without it the step's time ran out while the chip was away.
    pub fn back(&mut self, now: u32) {
        if let St::Step(since) | St::Confirm(since) = self.st {
            if !self.again && self.look.is_none() && now.wrapping_sub(since) > QUIET_MS {
                (self.st, self.again) = (St::Step(now), true);
            }
        }
    }

    /// Start at position `from` (the slot's channel or frequency, already tuned), upwards ([`Scan::dir`]
    /// after it for down, SCAN-26: an arrow in the scan before isn't this one's): it listens there a step first.
    pub fn start(&mut self, from: u16, now: u32) {
        *self = Scan { resume: self.resume, prio_ms: self.prio_ms, fast: self.fast, ..Scan::new() };
        (self.pos, self.start, self.st, self.prio_at) = (from, from, St::Step(now), now);
    }

    /// What `open` answers on the next tick: the RSSI on a fast step, the squelch otherwise.
    pub fn check(&self) -> Check {
        if self.fast && self.look.is_none() && matches!(self.st, St::Step(_)) {
            Check::Rssi
        } else {
            Check::Squelch
        }
    }

    /// SCAN-21: when the fast step now on ends (`FAST_STEP_MS` after it began), for the Radio task to tick on that
    /// moment rather than at its next 10 ms tick, which cost up to a whole tick and the tick's own time a step (27
    /// steps a second on the radio, Oct 15, 2026). None when no fast step runs.
    pub fn due(&self) -> Option<u32> {
        match self.st {
            St::Step(since) if self.fast && self.look.is_none() => Some(since.wrapping_add(FAST_STEP_MS)),
            _ => None,
        }
    }

    pub fn stop(&mut self) {
        self.st = St::Off;
    }

    /// SQL-17: a step or a priority look listens now (the chip's squelch open delay at 0); false off, and on a
    /// hit or in its resume wait (ordinary receive, the open delay stock's).
    pub fn listening(&self) -> bool {
        self.look.is_some() || matches!(self.st, St::Step(_) | St::Confirm(_) | St::Tone(_))
    }

    /// SCAN-29, SCAN-29.4: what the chip reads, for the next tick: `quiet` on `tuned`. It counts only when that is the
    /// scan's own stop (`stop`): a frequency that came between two ticks is tuned at the end of the next one, which
    /// still read the stop before.
    pub fn read(&mut self, tuned: Freq10, stop: Freq10, quiet: bool) {
        self.quiet = quiet && tuned == stop;
    }

    /// SCAN-21.3: the chip and the receive path have had this stop since `at`: a step or a priority look that waited
    /// for them (another slot's turn, a chip's wake) counts from there, not from when the scan chose it. A tune's own
    /// few ms aren't a wait.
    pub fn heard_from(&mut self, at: u32) {
        let late = |since: u32| (at.wrapping_sub(since) as i32) > WAITED_MS;
        match (&mut self.look, &mut self.st) {
            (Some((_, since)), _) | (None, St::Step(since) | St::Confirm(since)) if late(*since) => *since = at,
            _ => {}
        }
    }

    /// SCAN-20.5: how long the carrier at `pos` may keep the scan waiting for its tone now.
    fn wait_ms(&self, pos: u16, tone: Tone, now: u32) -> u32 {
        let known = self.wrong.iter().any(|&(p, at)| p == pos && (((now >> 6) as u16).wrapping_sub(at) as u32) << 6 < WRONG_TONE_MS);
        if known { 0 } else { tone.wait_ms() }
    }

    /// The carrier at `pos` had its whole wait and not its tone: known from the second time in a row.
    fn wrong_tone(&mut self, pos: u16, now: u32) {
        let t = (now >> 6) as u16;
        let old = |w: &(u16, u16)| w.0 == u16::MAX || (t.wrapping_sub(w.1) as u32) << 6 >= 2 * WRONG_TONE_MS;
        let (i, again) = match self.wrong.iter().position(|w| w.0 & !ONCE == pos) {
            Some(i) => (i, !old(&self.wrong[i])),
            // full of ones still true: this one waits each lap, rather than all of them in turn
            None => match self.wrong.iter().position(old) {
                Some(i) => (i, false),
                None => return,
            },
        };
        self.wrong[i] = (if again { pos } else { pos | ONCE }, t);
    }

    /// Nothing at `pos` now: the next carrier there is a new one.
    fn forget(&mut self, pos: u16) {
        self.wrong.iter_mut().filter(|w| w.0 & !ONCE == pos).for_each(|w| w.0 = u16::MAX);
    }

    fn skipped(&self, l: &impl List, i: u16) -> bool {
        self.nuisance[..self.nn as usize].iter().any(|&x| l.skips(x, i))
    }

    /// A position stopped on: it has a frequency (not a channel's Skip flag, an empty channel or a preset's skipped
    /// frequency, SCAN-9, SCAN-10) and isn't skipped for this scan (SCAN-11).
    fn stops_at(&self, l: &impl List, i: u16) -> bool {
        l.at(i).is_some() && !self.skipped(l, i)
    }

    /// The first priority channel from the `k`th on to look at (SCAN-12): a stop (a priority channel with its
    /// Skip flag or skipped with \* is passed over, never looked at: the look heard the squelch of the frequency
    /// still tuned and took it as a hit there), not the position the scan is on (it ends at one that is), nor one whose
    /// frequency hasn't come: the scan then waited for ever, or took the stop's own call for the priority channel's.
    fn prio_from(&self, l: &impl List, k: u8) -> Option<(u8, u16)> {
        (k..=u8::MAX).map_while(|k| l.priority(k).map(|q| (k, q))).take_while(|&(_, q)| q != self.pos).find(|&(_, q)| self.stops_at(l, q) && l.at(q) != Some(PENDING))
    }

    /// The next position from `pos` in the scan's direction that is stopped on; None if there is none.
    /// `but`: a position left out too (one \# skips for good, not yet stored in the list).
    fn next(&self, l: &impl List, but: Option<u16>) -> Option<u16> {
        let n = l.len();
        (1..=n).map(|k| if self.up { (self.pos as u32 + k as u32) % n as u32 } else { (self.pos as u32 + n as u32 * 2 - k as u32) % n as u32 } as u16)
            .find(|&i| Some(i) != but && l.walks(i) && l.at(i).is_some() && !self.skipped(l, i))
    }

    /// Off the hit and on to the next position (counted as no skip).
    fn leave(&mut self, l: &impl List, now: u32, out: &mut Out) {
        self.leave_but(l, now, out, None);
    }

    fn leave_but(&mut self, l: &impl List, now: u32, out: &mut Out, but: Option<u16>) {
        self.look = None; // \* or ▲▼ during a look from a call: what is heard next is the new stop's
        let back = core::mem::replace(&mut self.back, NO_WANT);
        let first = (back != NO_WANT && Some(back) != but && back < l.len() && l.walks(back) && self.stops_at(l, back)).then_some(back);
        if back != NO_WANT {
            self.pos = back;
        }
        match first.or_else(|| self.next(l, but)) {
            Some(i) => {
                self.pos = i;
                self.st = St::Step(now);
                self.again = false;
                out.tune = l.at(i);
            }
            None => {
                self.st = St::Off;
                out.ended = true;
            }
        }
    }

    /// On from a position that turned out not to be a stop (a channel scan's answer, SCAN-25): the next one now,
    /// as a step that ended.
    pub fn pass(&mut self, l: &impl List, now: u32) -> Out {
        let mut out = Out::default();
        if self.running() {
            self.leave(l, now, &mut out);
        }
        out
    }

    /// ▲▼ (SCAN-16): the direction from here; on a hit they leave it now, without counting a skip.
    pub fn dir(&mut self, up: bool, l: &impl List, now: u32) -> Out {
        self.up = up;
        let mut out = Out::default();
        if self.on_hit() {
            self.leave(l, now, &mut out);
        }
        out
    }

    /// \* (SCAN-11, SCAN-18): skip the hit for the rest of this scan, counted.
    pub fn skip_once(&mut self, l: &impl List, now: u32) -> Out {
        let mut out = Out::default();
        if self.on_hit() {
            if (self.nn as usize) < NUISANCE {
                self.nuisance[self.nn as usize] = self.pos;
                self.nn += 1;
            }
            self.skips = self.skips.saturating_add(1);
            self.leave(l, now, &mut out);
        }
        out
    }

    /// \# (SCAN-17): the hit to skip for good, for the caller to store (the channel's Skip flag, the preset's
    /// skipped list) before the next tick; the scan leaves it.
    pub fn skip_lasting(&mut self, l: &impl List, now: u32) -> (Option<u16>, Out) {
        let mut out = Out::default();
        if !self.on_hit() {
            return (None, out);
        }
        let p = self.pos;
        // SCAN-17: never back to it, though the list still has it: the last stop skipped for good ends the scan.
        self.leave_but(l, now, &mut out, Some(p));
        (Some(p), out)
    }

    /// 0 1 7 3 turned `on` or off during a scan: the same channels at their places in the other list ([`WithTx`]).
    fn inputs(&mut self, on: bool) {
        let to = |p: u16| if p == NO_WANT { p } else if on { p.saturating_mul(2) } else { p / 2 };
        (self.pos, self.start, self.back) = (to(self.pos), to(self.start), to(self.back));
        self.nuisance.iter_mut().for_each(|p| *p = to(*p));
        self.wrong = [(u16::MAX, 0); WRONG];
    }

    /// PTT (SCAN-19): the scan ends; the position to transmit on: the hit, or where the scan started.
    pub fn ptt(&mut self) -> u16 {
        let p = if self.on_hit() { self.pos } else { self.start };
        self.st = St::Off;
        p
    }

    /// A hit at `pos`: counted; the scan ends there with resume "Stop" (SCAN-5).
    fn hit(&mut self, out: &mut Out) {
        self.forget(self.pos); // SCAN-20.5: it has its tone
        self.hits = self.hits.saturating_add(1);
        out.hit = Some(self.pos);
        if self.resume == Resume::Never {
            self.st = St::Off;
            out.ended = true;
        } else {
            self.st = St::Hit(None);
        }
    }

    /// A tick: `open` is the squelch where the last tune put it (a stop without a receive tone).
    pub fn tick(&mut self, l: &impl List, now: u32, open: bool) -> Out {
        self.tick_toned(l, now, open, Tone::Off)
    }

    /// A tick with the stop's receive tone (SCAN-20.4): a carrier on a stop with one counts as a hit only once the
    /// tone is heard, waiting for it up to [`TONE_WAIT_CTCSS_MS`] or [`TONE_WAIT_DCS_MS`]; the scan goes on when it
    /// doesn't come or the carrier drops. [`Tone::Off`] is [`Scan::tick`].
    pub fn tick_toned(&mut self, l: &impl List, now: u32, open: bool, tone: Tone) -> Out {
        let mut out = Out::default();
        let quiet = core::mem::take(&mut self.quiet) && !open;
        // A priority look: open there is a hit there; otherwise back where it was.
        if let Some((k, since)) = self.look {
            let p = l.priority(k).filter(|&q| self.stops_at(l, q));
            // the tick that hears it may still read the squelch of the stop before: SCAN-20.1's settle here too
            let counts = open && p.is_some() && now.wrapping_sub(since) >= STEP_MS / 2;
            // SCAN-20.4 here too: another group's signal on the priority channel isn't a hit
            if counts && !tone.heard() {
                let q = p.unwrap_or(self.pos);
                let wait = self.wait_ms(q, tone, now);
                if now.wrapping_sub(since) < STEP_MS / 2 + wait {
                    return out;
                }
                if wait > 0 {
                    self.wrong_tone(q, now);
                }
            }
            if counts && tone.heard() {
                self.look = None;
                if self.back == NO_WANT {
                    self.back = self.pos;
                }
                self.pos = p.unwrap_or(self.pos);
                self.hit(&mut out); // SCAN-5: Resume "Stop" ends it here too
                return out;
            }
            if now.wrapping_sub(since) < PRIO_DWELL_MS && p.is_some() && !quiet && !counts {
                return out;
            }
            // the look's end, not its first ticks: the squelch opens a while after the retune
            if let (false, Some(q)) = (open, p) {
                self.forget(q);
            }
            match self.prio_from(l, k + 1) {
                Some((k, q)) => {
                    self.look = Some((k, now));
                    out.tune = l.at(q);
                }
                None => {
                    self.look = None;
                    out.tune = l.at(self.pos);
                    if let St::Step(_) | St::Confirm(_) | St::Tone(_) = self.st {
                        self.st = St::Step(now);
                    }
                }
            }
            return out;
        }
        match self.st {
            St::Off => {}
            // SCAN-9: started on a channel with its Skip flag, or one changed since: no stop, whatever is heard
            St::Step(_) | St::Confirm(_) | St::Tone(_) if l.at(self.pos).is_none() => self.leave(l, now, &mut out),
            St::Step(_) if self.fast && open => self.st = St::Confirm(now),
            St::Step(since) if self.fast => {
                if now.wrapping_sub(since) >= FAST_STEP_MS {
                    self.leave(l, now, &mut out);
                }
            }
            // SCAN-20.4: a carrier on a stop whose receive tone isn't heard yet holds the step for it
            St::Step(since) | St::Confirm(since) if open && now.wrapping_sub(since) >= STEP_MS / 2 && !tone.heard() => {
                self.st = St::Tone(now);
            }
            St::Tone(since) if !open || !tone.heard() => {
                let wait = self.wait_ms(self.pos, tone, now);
                if open && now.wrapping_sub(since) >= wait && wait > 0 {
                    self.wrong_tone(self.pos, now);
                }
                if !open {
                    self.forget(self.pos);
                }
                if !open || now.wrapping_sub(since) >= wait {
                    self.leave(l, now, &mut out);
                }
            }
            St::Tone(_) => self.hit(&mut out),
            St::Step(since) | St::Confirm(since) if open && now.wrapping_sub(since) >= STEP_MS / 2 => self.hit(&mut out),
            St::Step(since) | St::Confirm(since) => {
                if quiet || now.wrapping_sub(since) >= STEP_MS {
                    self.forget(self.pos);
                    self.leave(l, now, &mut out);
                }
            }
            St::Hit(dropped) => {
                let dropped = if open { None } else { dropped.or(Some(now)) };
                self.st = St::Hit(dropped);
                // SCAN-5.1 (decision 562): a timed resume counts from the drop, not from the hit.
                let wait = match self.resume {
                    Resume::Time(s) => s as u32 * 1000,
                    _ => RESUME_WAIT_MS,
                };
                if dropped.is_some_and(|d| now.wrapping_sub(d) >= wait) {
                    self.leave(l, now, &mut out);
                }
            }
        }
        // SCAN-12: the priority channels at their interval, from a step or a hit.
        // Not in the tick of a hit: it was taken for the priority channel's.
        if self.running() && out.hit.is_none() && self.prio_ms > 0 && now.wrapping_sub(self.prio_at) >= self.prio_ms {
            self.prio_at = now;
            if let Some((k, q)) = self.prio_from(l, 0) {
                self.look = Some((k, now));
                out.tune = l.at(q);
            }
        }
        out
    }
}

/// The least time the Radio task leaves between the end of a tick and the next one woken by a scan step's end
/// ([`tick_wake`]): the tasks below it (the UI, the link) always get this much.
pub const MIN_GAP_MS: u64 = 2;

/// SCAN-21 (decision 165): when the Radio task ticks next, in its ms clock. `period` after the last tick ended
/// (`ticked`), or sooner at a fast step's end (`due`: [`Scan::due`] in the same clock), but only while that due
/// time is still ahead of the last tick's start (`started`). A due time the last tick had already reached and left
/// where it was is stale: that tick returned before stepping the scan (HF mode, Battery Save asleep, the scope,
/// the counter, keyed, the crossband repeater, or any other early return), and waking on it again ran a whole tick
/// every 1 ms on the Radio task's interrupt executor, above the UI and the link (the radio hung in a range scan,
/// Oct 15, 2026). Never sooner than [`MIN_GAP_MS`] after the last tick ended.
pub fn tick_wake(started: u64, ticked: u64, period: u64, due: Option<u64>) -> u64 {
    let next = ticked + period.max(MIN_GAP_MS);
    match due {
        Some(d) if d > started => next.min(d.max(ticked + MIN_GAP_MS)),
        _ => next,
    }
}

/// SCAN-29.1: how long after a tick that began at `started` and ended at `ticked` the next one comes: `period`, but
/// while a scan's stop tuned at `tuned` settles, the moment it can be read. One that settled during the tick, after its
/// readings, is read at once: with a dual scan's two chips that is every step (taken as read, it waited out the whole
/// period, 10 ms of a 24 ms step). Settled before the tick began, it is `period` again, so a tick that doesn't step the
/// scan is never woken on it twice.
pub fn step_period(period: u64, started: u32, ticked: u32, tuned: Option<u32>) -> u64 {
    let Some(at) = tuned.map(|t| t.wrapping_add(QUIET_MS)) else { return period };
    if at.wrapping_sub(started) as i32 <= 0 {
        return period;
    }
    (at.wrapping_sub(ticked) as i32).max(MIN_GAP_MS as i32) as u64
}

/// Whether the Radio task ticks at its fast 10 ms rather than its 50 ms poll. `wanted`: what asks for it outside
/// satellite mode (a watch of more than one slot, the APRS slot, a scan, the counter, the scope, a seek,
/// the crossband repeater). SAT-14, SAT-14.1: satellite mode runs none of those, so there only a key-up (the
/// sequencer's checks): the downlink is polled as one slot listening alone, as on the SSTV screen, which pauses the
/// watch (SSTV-1). With the watch set's A+B kept, satellite mode ticked every 10 ms, each tick's downlink level
/// woke a pass of the UI task (KEY-25), and the pass page's redraws took the main loop's time from the store: an
/// SSTV picture from the pass page lost a row pair about once a second, and its end (black, Dec 20, 2026).
pub fn fast_tick(sat: bool, keyed: bool, wanted: bool) -> bool {
    keyed || wanted && !sat
}

/// Channel numbers 0-3999 (shown 1-4000; CHAN-1, decision 333).
pub const MAX_CHANNELS: u16 = 4000;
/// Priority channels a channel scan looks at (SCAN-12: the zone's priority 1 and 2, then flagged ones).
pub const PRIO_MAX: usize = 4;
/// Frequencies held for the channel scans, shared by the slots.
pub const CACHE: usize = 32;
/// How many stops ahead the Radio task asks for: 0.3 s of empty ones (SCAN-29, about 18 ms each), so a screen being drawn
/// doesn't hold the scan up.
pub const AHEAD: u16 = 16;
/// What [`ChanList::at`] answers for a stop whose frequency hasn't arrived: don't tune yet.
pub const PENDING: Freq10 = 0;
/// No position wanted, no priority channel.
pub const NO_WANT: u16 = u16::MAX;
/// A channel scan's positions fit 12 bits (SCAN-25: the slot's zone and the zones added with digits, 256 channels
/// each at most, CHAN-35, then the zone's two priority channels outside it).
pub const POS_MAX: u16 = 0x0FFF;
/// In [`crate::msg::RadioCmd::ScanSkipAt`]'s position: the channel's input is skipped (SCAN-22), not the channel.
pub const SKIP_INPUT: u16 = 0x8000;

/// One slot's channel scan as the Radio task holds it (SCAN-25, decision 333): how many positions its list has
/// (the UI's list: the slot's zone's channels in number order, then those of the zones added with digits; Local's
/// nearest first) and the positions of its priority channels (a zone priority channel outside the list has a
/// position after it). 10 bytes: which channel is at a position, and its frequency, the UI answers when asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChanSpan {
    len: u16,
    prio: [u16; PRIO_MAX],
}

impl Default for ChanSpan {
    fn default() -> Self {
        Self::new()
    }
}

impl ChanSpan {
    pub const fn new() -> Self {
        ChanSpan { len: 0, prio: [NO_WANT; PRIO_MAX] }
    }

    /// Positions in the list (the priority channels after them not counted).
    pub fn len(&self) -> u16 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// A position the UI can be asked about: the list's, or a priority channel's after it.
    pub fn valid(&self, p: u16) -> bool {
        p < self.len || self.prio.contains(&p) && p != NO_WANT
    }

    /// Priority `k` (SCAN-12) at position `p`, [`NO_WANT`] for none.
    pub fn set_prio(&mut self, k: u8, p: u16) {
        if let Some(x) = self.prio.get_mut(k as usize) {
            *x = if p <= POS_MAX { p } else { NO_WANT };
        }
    }

    /// The `k`th priority channel's position, in order, skipping empty places.
    pub fn prio(&self, k: u8) -> Option<u16> {
        self.prio.iter().copied().filter(|&p| p != NO_WANT).nth(k as usize)
    }
}

/// One answer kept: under slot `slot - 1` (0: an empty place, so an empty cache is all zeros and is set up without
/// a table from slow flash: tools/slowcheck.py), position `pos` receives on `rx` (0: not a stop: a Skip-flagged, HF
/// or empty channel) and transmits on `tx` (0: the same).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    slot: u8,
    /// SCAN-28: how it receives ([`Look`]'s `mode` byte; [`Look::UNKNOWN`] when none came).
    look_mode: u8,
    pub pos: u16,
    pub rx: Freq10,
    pub tx: Freq10,
    look_tone: u16,
    /// The tone sent on `tx` (SCAN-22).
    tx_tone: u16,
}

/// SCAN-28: how a channel receives: its mode (as [`crate::msg::Param::Mode`]), bandwidth and receive tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub mode: u8,
    pub narrow: bool,
    pub rx_tone: u16,
}

impl Look {
    /// No look came for the entry (the scan leaves the slot's settings as they are).
    pub const UNKNOWN: u8 = 0;
    const NARROW: u8 = 0x80;

    /// The `mode` byte of [`crate::msg::RadioCmd::ScanEntryLook`]: the mode, bit 7 narrow. Mode numbers are kept
    /// below 0x7F; one past it carries no look.
    pub fn byte(mode: u8, narrow: bool) -> u8 {
        (mode.wrapping_add(1) & 0x7F) | if narrow { Self::NARROW } else { 0 }
    }

    fn of(b: u8, rx_tone: u16) -> Option<Look> {
        (b & 0x7F != 0).then(|| Look { mode: (b & 0x7F) - 1, narrow: b & Self::NARROW != 0, rx_tone })
    }

    /// AM receive (AM, or NAM: AM through the narrow filter), as the Radio task's [`crate::msg::Param::Mode`].
    pub fn am(&self) -> bool {
        self.mode == 2 || self.mode == 7
    }
}

/// SCAN-28: what a channel scan changes on its slot: (narrow, AM, receive tone), as the Radio task keeps them.
pub type Rx = (bool, bool, u16);

impl Look {
    /// As the Radio task's slot settings.
    pub fn rx(&self) -> Rx {
        (self.narrow, self.am(), self.rx_tone)
    }
}

/// `rx` with a [`crate::msg::Param`] the UI sent applied: Mode (NFM and NAM narrow, AM and NAM AM: VFO-4.2),
/// Bandwidth or RxTone; `None` for any other.
pub fn rx_param(rx: Rx, param: crate::msg::Param, value: i32) -> Option<Rx> {
    use crate::msg::Param as P;
    let (narrow, am, tone) = rx;
    match param {
        P::Mode => Some((value == 1 || value == 7, value == 2 || value == 7, tone)),
        P::Bandwidth => Some((value == 1, am, tone)),
        P::RxTone => Some((narrow, am, value as u16)),
        _ => None,
    }
}

/// SCAN-28: each slot's own (narrow, AM, receive tone), kept while its channel scan listens on each stop as that
/// stop's channel is set up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanOwn([Option<Rx>; 3]);

impl ScanOwn {
    pub const fn new() -> Self {
        ScanOwn([None; 3])
    }

    /// A channel scan starts on `slot`, set to `rx`: kept (a scan started again keeps the first).
    pub fn start(&mut self, slot: usize, rx: Rx) {
        let o = &mut self.0[slot % 3];
        *o = o.or(Some(rx));
    }

    /// What a stop of `slot`'s channel scan receives with: its channel's look, or the slot's own when the look
    /// didn't come (a lost or interleaved [`crate::msg::RadioCmd::ScanEntryLook`]), never the stop before's.
    /// `None`: no channel scan on the slot.
    pub fn at_stop(&self, slot: usize, look: Option<Look>) -> Option<Rx> {
        let own = self.0[slot % 3]?;
        Some(look.map_or(own, |l| l.rx()))
    }

    /// A Mode, Bandwidth or RxTone change for `slot` while its channel scan runs (the UI's): the own copy takes it,
    /// so the scan's end doesn't undo it. False when no scan keeps the slot's own, or for another setting (the
    /// change is then the slot's).
    pub fn param(&mut self, slot: usize, param: crate::msg::Param, value: i32) -> bool {
        let Some(own) = &mut self.0[slot % 3] else { return false };
        rx_param(*own, param, value).map(|rx| *own = rx).is_some()
    }

    /// `slot`'s channel scan ends: the settings to put back, the slot's own; none when it ended on a hit
    /// (Resume "Stop"): the slot stays there, and keeps that channel's (SCAN-5, SCAN-6).
    pub fn end(&mut self, slot: usize, on_hit: bool) -> Option<Rx> {
        self.0[slot % 3].take().filter(|_| !on_hit)
    }
}

impl Entry {
    const NONE: Entry = Entry { slot: 0, look_mode: 0, pos: 0, rx: 0, tx: 0, look_tone: 0, tx_tone: 0 };

    /// How it receives, when its look came (SCAN-28).
    pub fn look(&self) -> Option<Look> {
        Look::of(self.look_mode, self.look_tone)
    }

    /// The same for its input (SCAN-22): a station there sends the channel's transmit tone, not the repeater's.
    fn look_at(&self, input: bool) -> Option<Look> {
        Look::of(self.look_mode, if input { self.tx_tone } else { self.look_tone })
    }

    /// The slot it is for.
    pub fn slot(&self) -> u8 {
        self.slot.wrapping_sub(1)
    }

    fn is(&self, slot: u8, pos: u16) -> bool {
        self.slot == slot.wrapping_add(1) && self.pos == pos
    }
}

/// The channel scans' frequencies by (slot, position), shared by the slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreqCache {
    e: [Entry; CACHE],
    /// The next place to replace.
    next: u8,
}

impl Default for FreqCache {
    fn default() -> Self {
        Self::new()
    }
}

impl FreqCache {
    pub const fn new() -> Self {
        FreqCache { e: [Entry::NONE; CACHE], next: 0 }
    }

    pub fn get(&self, slot: u8, pos: u16) -> Option<Entry> {
        self.e.iter().find(|e| e.is(slot, pos)).copied()
    }

    /// A position's receive frequency arrived (0: not a stop). `keep` are (slot, position) pairs not to be
    /// replaced (the stops being listened on and the priority channels).
    pub fn put_rx(&mut self, slot: u8, pos: u16, rx: Freq10, keep: &[(u8, u16)]) {
        self.put_rx_look(slot, pos, rx, (0, 0), keep);
    }

    /// [`FreqCache::put_rx`] with how it receives (SCAN-28: [`Look::byte`] and the receive tone; `(0, 0)` none).
    pub fn put_rx_look(&mut self, slot: u8, pos: u16, rx: Freq10, (look_mode, look_tone): (u8, u16), keep: &[(u8, u16)]) {
        if let Some(e) = self.e.iter_mut().find(|e| e.is(slot, pos)) {
            (e.rx, e.tx, e.look_mode, e.look_tone) = (rx, 0, look_mode, look_tone);
            return;
        }
        for _ in 0..CACHE {
            let i = self.next as usize % CACHE;
            self.next = ((i + 1) % CACHE) as u8;
            let x = self.e[i];
            if x.slot == 0 || !keep.contains(&(x.slot(), x.pos)) {
                self.e[i] = Entry { slot: slot.wrapping_add(1), look_mode, pos, rx, tx: 0, look_tone, tx_tone: 0 };
                return;
            }
        }
    }

    /// The position's transmit frequency (SCAN-22), after its receive one.
    pub fn put_tx(&mut self, slot: u8, pos: u16, tx: Freq10, tone: u16) {
        if let Some(e) = self.e.iter_mut().find(|e| e.is(slot, pos)) {
            (e.tx, e.tx_tone) = (tx, tone);
        }
    }

    /// Forget one slot's (its scan starts again: the list may have changed).
    pub fn clear_slot(&mut self, slot: u8) {
        // field by field: a whole `Entry::NONE` would be copied from a constant in slow flash, read here from the
        // Radio task's interrupt context (tools/slowcheck.py)
        for e in self.e.iter_mut().filter(|e| e.slot == slot.wrapping_add(1)) {
            (e.slot, e.pos, e.rx, e.tx, e.look_mode, e.look_tone) = (0, 0, 0, 0, 0, 0);
        }
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        *self = FreqCache::new();
    }
}

/// A channel scan's [`List`]: positions in the slot's list; a stop not yet in the cache is [`PENDING`], a position
/// the UI answered as not a stop is passed.
#[derive(Clone, Copy, Debug)]
pub struct ChanList<'a> {
    pub slot: u8,
    pub span: &'a ChanSpan,
    pub cache: &'a FreqCache,
}

impl List for ChanList<'_> {
    fn len(&self) -> u16 {
        self.span.len
    }

    fn at(&self, i: u16) -> Option<Freq10> {
        if !self.span.valid(i) {
            return None;
        }
        match self.cache.get(self.slot, i) {
            Some(e) => (e.rx != 0).then_some(e.rx),
            None => Some(PENDING),
        }
    }

    fn priority(&self, k: u8) -> Option<u16> {
        self.span.prio(k)
    }

    fn tx_at(&self, i: u16) -> Option<Freq10> {
        self.cache.get(self.slot, i).map(|e| e.tx).filter(|&t| t != 0)
    }
}

/// The position a channel scan is on in its list: the engine's, halved when it walks [`WithTx`] (`tx`).
pub fn chan_at(scan: &Scan, tx: bool) -> u16 {
    if tx {
        scan.pos() / 2
    } else {
        scan.pos()
    }
}

/// The position the Radio task asks for next for slot `slot`'s channel scan (`tx`: walking [`WithTx`]), if any:
/// its priority channels (or a UI just keeping up never came to them), then the stop it is on, then the next [`AHEAD`] positions in the scan's direction; the
/// first not yet answered.
pub fn want(scan: &Scan, slot: u8, span: &ChanSpan, cache: &FreqCache, tx: bool) -> Option<u16> {
    want_ahead(AHEAD, scan, slot, span, cache, tx, NO_WANT)
}

/// (`but`: asked for already.)
fn want_ahead(ahead: u16, scan: &Scan, slot: u8, span: &ChanSpan, cache: &FreqCache, tx: bool, but: u16) -> Option<u16> {
    if !scan.running() || span.is_empty() {
        return None;
    }
    let missing = |p: u16| p != but && span.valid(p) && cache.get(slot, p).is_none();
    let here = chan_at(scan, tx);
    if let Some(p) = (0..PRIO_MAX as u8).filter_map(|k| span.prio(k)).find(|&p| missing(p)) {
        return Some(p);
    }
    if missing(here) {
        return Some(here);
    }
    let n = span.len as u32;
    let mut at = here as u32 % n;
    for _ in 0..ahead {
        at = if scan.up() { (at + 1) % n } else { (at + n - 1) % n };
        if at == here as u32 {
            return None;
        }
        if missing(at as u16) {
            return Some(at as u16);
        }
    }
    None
}

/// The (slot, position) pairs a slot's channel scan wants kept in the cache: where it is and its priority channels.
pub fn keep(scan: &Scan, slot: u8, span: &ChanSpan, tx: bool) -> [(u8, u16); 1 + PRIO_MAX] {
    let mut k = [(0xFF, NO_WANT); 1 + PRIO_MAX];
    k[0] = (slot, chan_at(scan, tx));
    for (i, p) in (0..PRIO_MAX as u8).filter_map(|j| span.prio(j)).enumerate() {
        k[1 + i] = (slot, p);
    }
    k
}

/// What a slot's scan walks: [`ChanList`], or with each channel's transmit frequency after its receive one
/// (SCAN-22), or a band or range ([`Range`]). One type for all, so the Radio task builds each scan step once, not
/// once per list type (ferrite#470).
#[derive(Clone, Copy, Debug)]
pub enum Walk<'a> {
    Plain(ChanList<'a>),
    Tx(WithTx<ChanList<'a>>),
    Range(Range<'a>),
    /// SCAN-30: one chip's share of a dual scan's list.
    Half(dual::Half<'a>),
}

impl List for Walk<'_> {
    fn len(&self) -> u16 {
        match self {
            Walk::Plain(l) => l.len(),
            Walk::Tx(l) => l.len(),
            Walk::Range(l) => l.len(),
            Walk::Half(l) => l.len(),
        }
    }
    fn at(&self, i: u16) -> Option<Freq10> {
        match self {
            Walk::Plain(l) => l.at(i),
            Walk::Tx(l) => l.at(i),
            Walk::Range(l) => l.at(i),
            Walk::Half(l) => l.at(i),
        }
    }
    fn priority(&self, k: u8) -> Option<u16> {
        match self {
            Walk::Plain(l) => l.priority(k),
            Walk::Tx(l) => l.priority(k),
            Walk::Range(l) => l.priority(k),
            Walk::Half(l) => l.priority(k),
        }
    }
    fn walks(&self, i: u16) -> bool {
        match self {
            Walk::Half(l) => l.walks(i),
            _ => true,
        }
    }
    fn skips(&self, x: u16, i: u16) -> bool {
        match self {
            Walk::Plain(_) | Walk::Range(_) => x == i,
            Walk::Tx(l) => l.skips(x, i),
            Walk::Half(l) => l.skips(x, i),
        }
    }
}

/// The Radio task's channel scans, for the three slots (the firmware's and the simulators' fake radio's): the
/// slots' lists as lengths and the shared frequency cache, the commands that fill them, and the engine run on them.
/// About 300 bytes (decision 333: no bitmap of channel numbers).
#[derive(Clone, Debug)]
pub struct ChanScans {
    spans: [ChanSpan; 3],
    cache: FreqCache,
    /// The slot's scan is a channel scan (not a band or range scan).
    on: [bool; 3],
    /// Waiting for the frequency of the stop the scan is on: not ticked until it arrives.
    pending: [bool; 3],
    /// How many positions in a row were no stop: a list of nothing else ends (they fall out of the cache, so the scan
    /// asked for them for ever).
    dry: [u16; 3],
    /// SCAN-22 (0 1 7 3): channel scans walk [`WithTx`].
    pub tx: bool,
    /// SCAN-28: the look that came just before its [`crate::msg::RadioCmd::ScanEntry`]: (slot + 1, position,
    /// [`Look::byte`], receive tone); slot 0 none.
    staged: (u8, u16, u8, u16),
    /// And its transmit frequency (SCAN-22), likewise: (slot + 1, position, frequency, tone).
    staged_tx: (u8, u16, Freq10, u16),
    /// SCAN-30: the scan on both chips (0 1 6).
    dual: dual::Dual,
}

impl Default for ChanScans {
    fn default() -> Self {
        Self::new()
    }
}

impl ChanScans {
    pub const fn new() -> Self {
        ChanScans { spans: [ChanSpan::new(); 3], cache: FreqCache::new(), on: [false; 3], pending: [false; 3], dry: [0; 3], tx: false, staged: (0, 0, 0, 0), staged_tx: (0, 0, 0, 0), dual: dual::Dual::new() }
    }

    /// The slot runs a channel scan.
    pub fn is_on(&self, slot: usize) -> bool {
        self.on[slot % 3]
    }

    /// The slot's scan ended or was replaced (a band scan, a tune, stop).
    pub fn off(&mut self, slot: usize) {
        (self.on[slot % 3], self.pending[slot % 3]) = (false, false);
    }

    fn walk(&self, slot: usize) -> Walk<'_> {
        if let Some(h) = self.lead_walk(slot % 3) {
            return h;
        }
        let l = ChanList { slot: (slot % 3) as u8, span: &self.spans[slot % 3], cache: &self.cache };
        if self.tx {
            Walk::Tx(WithTx(l))
        } else {
            Walk::Plain(l)
        }
    }

    /// The position `slot`'s scan is on in its list (whatever [`WithTx`] position it is at).
    pub fn chan(&self, scan: &Scan) -> u16 {
        chan_at(scan, self.tx)
    }

    /// The position tuned now: [`ChanScans::chan`], or the priority channel being looked at.
    pub fn shown(&self, slot: usize, scan: &Scan) -> u16 {
        scan.look.and_then(|(k, _)| self.spans[slot % 3].prio(k)).unwrap_or_else(|| self.chan(scan))
    }

    /// A command for the channel scans: the list's length, priorities, resume rule, start, and the frequencies the
    /// UI sends. A frequency the stopped scan waited for comes back as `(slot, frequency)` to tune.
    pub fn cmd(&mut self, c: &crate::msg::RadioCmd, scans: &mut [Scan; 3], now: u32) -> Option<(usize, Freq10)> {
        use crate::msg::RadioCmd as C;
        self.dual_cmd(c);
        match *c {
            C::ScanSet { slot, len } => {
                let i = slot as usize % 3;
                self.spans[i] = ChanSpan { len: len.min(POS_MAX), ..ChanSpan::new() };
                // waiting for a channel past the new end: a dual scan never asks for it
                self.pending[i] &= chan_at(&scans[i], self.tx) < self.spans[i].len;
                self.cache.clear_slot(i as u8);
            }
            C::ScanPrio { slot, k, pos } => self.spans[slot as usize % 3].set_prio(k, pos),
            C::ScanResume { slot, code } => scans[slot as usize % 3].resume = Resume::from_code(code),
            C::ScanTx(on) if on != self.tx => {
                // a position is another one now: the scans keep their channels
                self.tx = on;
                for (i, s) in scans.iter_mut().enumerate().filter(|(i, _)| self.on[*i]) {
                    s.inputs(on);
                    self.cache.clear_slot(i as u8); // the transmit frequencies weren't asked for
                }
            }
            C::ScanHeldAt { slot, pos, hits } => {
                let i = slot as usize % 3;
                if scans[i].on_hit() && scans[i].hits == hits {
                    let half = scans[i].pos % 2; // a repeater's input stays the input
                    scans[i].back = NO_WANT;
                    if pos != NO_WANT {
                        scans[i].pos = if self.tx { pos * 2 + half } else { pos };
                    } else {
                        scans[i].pos = 0;
                        let o = scans[i].pass(&self.walk(i), now);
                        return self.tune(i, o).tune.map(|f| (i, f));
                    }
                }
            }
            C::ScanSkipAt { slot, pos } => {
                let s = &mut scans[slot as usize % 3];
                if pos == NO_WANT {
                    (s.nn, s.wrong) = (0, [(u16::MAX, 0); WRONG]);
                } else if (s.nn as usize) < NUISANCE && (self.tx || pos & SKIP_INPUT == 0) {
                    let p = pos & POS_MAX;
                    s.nuisance[s.nn as usize] = if self.tx { p * 2 + (pos & SKIP_INPUT != 0) as u16 } else { p };
                    s.nn += 1;
                }
            }
            C::ScanChans { slot, from, prio_s } => {
                let i = slot as usize % 3;
                let sc = &mut scans[i];
                (sc.fast, sc.prio_ms) = (false, prio_s as u32 * 1000);
                sc.start(if self.tx { from.saturating_mul(2) } else { from }, now);
                (self.on[i], self.pending[i], self.dry[i]) = (true, false, 0);
                self.cache.clear_slot(i as u8); // the list may have changed since the last scan
            }
            C::ScanEntryTx { slot, pos, tx } => {
                self.staged_tx = (slot % 3 + 1, pos, tx, 0);
            }
            C::ScanEntryTxTone { slot, pos, tone } if (slot % 3 + 1, pos) == (self.staged_tx.0, self.staged_tx.1) => self.staged_tx.3 = tone,
            C::ScanEntryTxTone { .. } => {}
            C::ScanEntryLook { slot, pos, mode, rx_tone } => self.staged = ((slot % 3).wrapping_add(1), pos, mode, rx_tone),
            C::ScanEntry { slot, pos, rx } => {
                let i = slot as usize % 3;
                let keep = self.keeps(scans);
                let st = core::mem::take(&mut self.staged);
                let look = if st.0 == (i as u8).wrapping_add(1) && st.1 == pos && rx != 0 { (st.2, st.3) } else { (0, 0) };
                self.cache.put_rx_look(i as u8, pos, rx, look, &keep);
                // its transmit frequency, there before the scan steps on it: with a slow UI an input was passed by
                let (s, p, tx, tone) = core::mem::take(&mut self.staged_tx);
                if s == i as u8 + 1 && p == pos && rx != 0 {
                    self.cache.put_tx(i as u8, pos, tx, tone);
                    self.dual_cmd(&C::ScanEntryTx { slot: i as u8, pos, tx });
                }
                let sc = &mut scans[i];
                if rx != 0 {
                    self.dry[i] = 0;
                }
                if self.on[i] && self.pending[i] && chan_at(sc, self.tx) == pos {
                    self.pending[i] = false;
                    if rx == 0 {
                        // not a stop after all (Skip, HF, gone): on to the next, as a step that ended
                        self.dry[i] = self.dry[i].saturating_add(1);
                        if self.dry[i] > self.spans[i].len {
                            sc.stop(); // its end is the next tick's
                            return None;
                        }
                        let o = sc.pass(&self.walk(i), now);
                        let o = self.tune(i, o);
                        return o.tune.map(|f| (i, f));
                    }
                    sc.restep(now);
                    let f = self.walk(i).at(sc.pos()).filter(|&f| f != PENDING);
                    if let Some(f) = f {
                        return Some((i, f));
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn keeps(&self, scans: &[Scan; 3]) -> [(u8, u16); 3 * (1 + PRIO_MAX) + dual::DUAL_KEEP] {
        let mut k = [(0xFF, NO_WANT); 3 * (1 + PRIO_MAX) + dual::DUAL_KEEP];
        self.dual_keep(scans, &mut k[3 * (1 + PRIO_MAX)..]);
        for i in (0..3).filter(|&i| self.on[i]) {
            k[i * (1 + PRIO_MAX)..(i + 1) * (1 + PRIO_MAX)].copy_from_slice(&keep(&scans[i], i as u8, &self.spans[i], self.tx));
        }
        k
    }

    /// The tune a step asks for: a [`PENDING`] one waits for its frequency (the scan isn't ticked meanwhile).
    fn tune(&mut self, slot: usize, mut out: Out) -> Out {
        if out.tune == Some(PENDING) {
            out.tune = None;
            self.pending[slot] = true;
        }
        out
    }

    /// A tick of `slot`'s channel scan: `open` and `tone` as [`Scan::tick_toned`]. Nothing while its frequency is
    /// awaited.
    pub fn tick(&mut self, slot: usize, scan: &mut Scan, now: u32, open: bool, tone: Tone) -> Out {
        let i = slot % 3;
        if !scan.running() {
            return Out { ended: self.on[i], ..Out::default() }; // an answer ended it: nothing left to stop on
        }
        if self.pending[i] {
            return Out::default();
        }
        let o = scan.tick_toned(&self.walk(i), now, open, tone);
        self.tune(i, o)
    }

    /// \* on a hit (SCAN-11).
    pub fn skip_once(&mut self, slot: usize, scan: &mut Scan, now: u32) -> Out {
        self.dual_skip(slot % 3, scan);
        let o = scan.skip_once(&self.walk(slot % 3), now);
        self.tune(slot % 3, o)
    }

    /// ▲▼ (SCAN-16).
    pub fn dir(&mut self, slot: usize, scan: &mut Scan, up: bool, now: u32) -> Out {
        let o = scan.dir(up, &self.walk(slot % 3), now);
        self.tune(slot % 3, o)
    }

    /// SCAN-28: how the stop `slot`'s channel scan is on receives, when its look came.
    pub fn look(&self, slot: usize, scan: &Scan) -> Option<Look> {
        if !self.on[slot % 3] {
            return None;
        }
        // SCAN-28: a priority look receives as the priority channel does, not as the stop it left
        let at = match scan.look {
            Some((k, _)) => self.spans[slot % 3].prio(k)?,
            None => self.chan(scan),
        };
        let input = self.tx && scan.look.is_none() && !scan.pos().is_multiple_of(2);
        self.cache.get((slot % 3) as u8, at).and_then(|e| e.look_at(input))
    }

    /// The (slot, position) to ask the UI for next ([`crate::msg::LiveAll::want`]), over the slots' channel scans.
    pub fn want(&self, scans: &[Scan; 3]) -> Option<(u8, u16)> {
        self.dual_want(scans).unwrap_or_else(|| self.want_but(scans, None))
    }

    /// [`ChanScans::want`] for ordinary scans, past what is asked for already.
    pub(super) fn want_but(&self, scans: &[Scan; 3], but: Option<(u8, u16)>) -> Option<(u8, u16)> {
        let on = || (0..3).filter(|&i| self.on[i]);
        // a scan waiting for its stop first, whichever slot's; and what is fetched ahead shared, or three lists pushed one
        // another's out of the cache and the last slot stood still
        let waits = |i: &usize| scans[*i].running() && self.pending[*i] && self.cache.get(*i as u8, self.chan(&scans[*i])).is_none() && but != Some((*i as u8, self.chan(&scans[*i])));
        // (the one waiting longest)
        let since = |i: usize| match scans[i].st {
            St::Step(t) | St::Confirm(t) | St::Tone(t) => t,
            _ => 0,
        };
        if let Some(i) = on().filter(waits).reduce(|a, b| if (since(b).wrapping_sub(since(a)) as i32) < 0 { b } else { a }) {
            return Some((i as u8, self.chan(&scans[i])));
        }
        let ahead = [AHEAD, AHEAD, 11, 5][on().count()];
        on().find_map(|i| want_ahead(ahead, &scans[i], i as u8, &self.spans[i], &self.cache, self.tx, but.filter(|b| b.0 == i as u8).map_or(NO_WANT, |b| b.1)).map(|p| (i as u8, p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freq::mhz;

    /// Ten channels; 3 has its Skip flag; 7 is priority.
    struct Chans;
    impl List for Chans {
        fn len(&self) -> u16 {
            10
        }
        fn at(&self, i: u16) -> Option<Freq10> {
            (i != 3 && i < 10).then(|| mhz(146) + i as u32 * 1_250)
        }
        fn priority(&self, k: u8) -> Option<u16> {
            (k == 0).then_some(7)
        }
    }

    fn walk(s: &mut Scan, l: &impl List, from: u32, to: u32, open: impl Fn(u16) -> bool) -> u32 {
        let mut t = from;
        while t < to {
            s.tick(l, t, open(s.pos));
            t += 10;
        }
        t
    }

    /// SCAN-20.1 (decision 166): a step listens 70 ms and a carrier counts from 35 ms after its retune, the chip's
    /// squelch settled; SQL-17: `listening` (the open delay at 0) on a step and a priority look, not on a hit.
    /// SCAN-4, VFO-18.1 (ferrite#616): a range at the 8.33 kHz step walks the airband's grid (25 kHz / 3), not a
    /// flat 8.330 kHz: every third step a whole 25 kHz, the top of 118–137 MHz exactly on 137.000, and a frequency
    /// finds its own position.
    #[test]
    fn a_range_at_833_walks_the_grid() {
        let r = Range { lo: mhz(118), hi: mhz(137), step: STEP_833, skipped: &[] };
        assert_eq!([r.at(1), r.at(2), r.at(3)], [Some(mhz(118) + 833), Some(mhz(118) + 1_667), Some(mhz(118) + 2_500)]);
        assert_eq!(r.len(), 19 * 1_000 / 25 * 3 + 1, "every 8.33 kHz channel, both ends");
        assert_eq!(r.at(r.len() - 1), Some(mhz(137)), "no drift by the top");
        for i in [0u16, 1, 2, 3, 1_000, 2_280] {
            assert_eq!(range_pos(&r, r.at(i).unwrap()), i);
        }
        let flat = Range { lo: mhz(146), hi: mhz(147), step: 1_250, skipped: &[] };
        assert_eq!((flat.at(3), flat.len()), (Some(mhz(146) + 3_750), 81), "other steps as before");
    }

    #[test]
    fn step_listens_70_ms_and_open_delay_follows() {
        let mut s = Scan { resume: Resume::Drop, prio_ms: 1_000, ..Scan::new() };
        assert!(!s.listening(), "off");
        s.start(0, 0);
        assert!(s.listening(), "a step");
        assert_eq!(s.tick(&Chans, 30, true), Out::default(), "open 30 ms after the retune: not yet a hit");
        assert_eq!(s.tick(&Chans, 60, false), Out::default(), "still listening at 60 ms");
        assert_eq!(s.tick(&Chans, 70, false).tune, Some(mhz(146) + 1_250), "on after 70 ms");
        assert_eq!(s.tick(&Chans, 100, true).hit, None);
        assert_eq!(s.tick(&Chans, 105, true).hit, Some(1), "open 35 ms after its retune: a hit");
        assert!(!s.listening(), "on a hit: ordinary receive");
        s.tick(&Chans, 1_000, true);
        assert!(s.listening(), "a priority look from the hit");
    }

    /// SCAN-20.4 (decision 585, ferrite#585): on a stop with a receive tone, a carrier without it is no hit: the step
    /// waits for the tone a bounded time and goes on; with it, a hit as soon as it is heard.
    #[test]
    fn a_toned_stop_hits_only_on_its_tone() {
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        let (wrong, right) = (Tone::Ctcss(false), Tone::Ctcss(true));
        // a carrier without the tone, all along: held past the 70 ms step, never a hit, on after the wait
        let mut t = 0;
        while t < 35 + TONE_WAIT_CTCSS_MS {
            let o = s.tick_toned(&Chans, t, true, wrong);
            assert_eq!((o.hit, o.tune), (None, None), "{t} ms: waiting for the tone");
            assert!(s.listening(), "the tone wait listens as a step");
            t += 10;
        }
        let o = s.tick_toned(&Chans, t, true, wrong);
        assert_eq!((o.hit, o.tune), (None, Some(mhz(146) + 1_250)), "the wait bounded: on to the next stop");
        assert_eq!(s.hits, 0);
        // the tone comes during the wait: a hit then
        let t0 = t;
        assert_eq!(s.tick_toned(&Chans, t0 + 40, true, wrong).hit, None, "the carrier counts, the tone not yet");
        assert_eq!(s.tick_toned(&Chans, t0 + 150, true, wrong).hit, None, "past the 70 ms step, still waiting");
        assert_eq!(s.tick_toned(&Chans, t0 + 160, true, right).hit, Some(1), "its tone heard: a hit");
        assert!(s.on_hit());
        // the tone heard when the carrier counts: a hit at once, as without a tone
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        assert_eq!(s.tick_toned(&Chans, 35, true, Tone::Dcs(true)).hit, Some(0));
    }

    /// SCAN-20.4: the carrier drops during the tone wait: on at once; a DCS code waits longer than a CTCSS tone.
    #[test]
    fn the_tone_wait_ends_on_a_drop_and_dcs_waits_longer() {
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        assert_eq!(s.tick_toned(&Chans, 40, true, Tone::Ctcss(false)).tune, None);
        assert_eq!(s.tick_toned(&Chans, 50, false, Tone::Ctcss(false)).tune, Some(mhz(146) + 1_250), "dropped: on");
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        s.tick_toned(&Chans, 40, true, Tone::Dcs(false));
        assert_eq!(s.tick_toned(&Chans, 40 + TONE_WAIT_CTCSS_MS, true, Tone::Dcs(false)).tune, None, "DCS still waiting");
        assert_eq!(s.tick_toned(&Chans, 40 + TONE_WAIT_DCS_MS, true, Tone::Dcs(false)).tune, Some(mhz(146) + 1_250));
    }

    // SCAN-20.4: the tone waits are bounded, DCS's the longer
    const _: () = assert!(TONE_WAIT_DCS_MS > TONE_WAIT_CTCSS_MS && TONE_WAIT_DCS_MS <= 500);

    /// SCAN-29: an empty stop is left on the first tick that reads it quiet; a stop that isn't quiet
    /// keeps SCAN-20.1's timing, so a carrier still counts by the chip's squelch alone, and an open one is never left.
    #[test]
    fn an_empty_stop_is_left_at_once() {
        let next = Some(mhz(146) + 1_250);
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        assert_eq!(s.tick(&Chans, 20, false).tune, None, "nothing said: SCAN-20.1's 70 ms");
        s.quiet = true;
        assert_eq!(s.tick(&Chans, 24, false).tune, next, "quiet: on at once");
        assert_eq!(s.tick(&Chans, 34, false).tune, None, "the reading is used once");
        s.start(0, 0);
        s.quiet = true;
        assert_eq!(s.tick(&Chans, 40, true).hit, Some(0), "an open squelch wins over the reading");
        s.quiet = true;
        assert_eq!(s.tick(&Chans, 50, false).tune, None, "a hit waits its resume");
    }

    /// SCAN-29.1: the tick after a retune comes when the stop can be read, then the usual period.
    #[test]
    fn the_tick_waits_for_the_stop_to_settle() {
        assert_eq!(step_period(10, 98, 100, None), 10);
        assert_eq!(step_period(10, 98, 100, Some(99)), 12);
        assert_eq!(step_period(10, 98, 100, Some(88)), MIN_GAP_MS);
        assert_eq!(step_period(10, 98, 100, Some(86)), MIN_GAP_MS, "settled during the tick, after its readings");
        assert_eq!(step_period(10, 98, 100, Some(85)), 10, "read: the usual period");
        assert_eq!(step_period(10, u32::MAX, 1, Some(u32::MAX)), 11, "across the clock's wrap");
    }

    /// SCAN-12, SCAN-20.1: a priority look's first tick, its squelch still the last stop's, is no hit.
    #[test]
    fn a_priority_look_waits_for_the_squelch_to_settle() {
        let mut s = Scan { look: Some((0, 100)), st: St::Step(90), ..Scan::new() };
        assert_eq!(s.tick(&Chans, 110, true).hit, None);
        assert_eq!(s.tick(&Chans, 135, true).hit, Some(7));
    }

    /// SCAN-29.3: a priority channel with a receive tone stops the scan only when that tone is heard: another group's
    /// signal there is waited on for the tone, then left.
    #[test]
    fn a_priority_look_wants_its_tone() {
        let looking = || Scan { look: Some((0, 100)), st: St::Step(90), ..Scan::new() };
        for (tone, wait) in [(Tone::Ctcss(false), TONE_WAIT_CTCSS_MS), (Tone::Dcs(false), TONE_WAIT_DCS_MS)] {
            let mut s = looking();
            let left = (101..1_000).find(|&t| {
                assert_eq!(s.tick_toned(&Chans, t, true, tone).hit, None, "not its tone");
                s.look.is_none()
            });
            assert_eq!(left, Some(100 + STEP_MS / 2 + wait), "it had its time for the tone");
        }
        let mut s = looking();
        assert_eq!(s.tick_toned(&Chans, 250, true, Tone::Ctcss(false)).hit, None);
        assert_eq!(s.tick_toned(&Chans, 260, true, Tone::Ctcss(true)).hit, Some(7), "its tone, 160 ms in");
    }

    /// SCAN-20.5: a stop whose carrier always has the wrong tone gets its whole wait once in [`WRONG_TONE_MS`], not every
    /// lap; a carrier that went and came back gets it again, and the right tone stops the scan at any time.
    #[test]
    fn a_steady_wrong_tone_costs_one_wait_a_while() {
        let at = |s: &mut Scan, t: u32, open: bool, tone: Tone| {
            (s.pos, s.st, s.look) = (4, St::Step(t), None);
            let hit = (t + 1..t + 1_000).find_map(|n| {
                let o = s.tick_toned(&Chans, n, open && n - t > 20, tone);
                (o.hit.is_some() || s.pos != 4).then_some((n - t, o.hit.is_some()))
            });
            hit.expect("left or stopped")
        };
        let (long, short) = (STEP_MS / 2 + TONE_WAIT_CTCSS_MS, STEP_MS / 2 + 1);
        let mut s = Scan::new();
        assert_eq!(at(&mut s, 500, true, Tone::Ctcss(false)), (long, false));
        assert_eq!(at(&mut s, 1_000, true, Tone::Ctcss(false)), (long, false), "it may have been missed");
        for t in [2_500, 4_000, 5_500] {
            assert_eq!(at(&mut s, t, true, Tone::Ctcss(false)), (short, false), "known at {t}");
        }
        let t = 1_000 + WRONG_TONE_MS;
        assert_eq!(at(&mut s, t + 500, true, Tone::Ctcss(false)), (long, false), "asked again");
        assert!(at(&mut s, t + 1_500, true, Tone::Ctcss(true)).1, "its tone");
        assert!(!at(&mut s, t + 2_000, false, Tone::Ctcss(false)).1);
        assert_eq!(at(&mut s, t + 3_000, true, Tone::Ctcss(false)), (long, false), "a new carrier");
    }

    /// SCAN-20.5: one wait without the tone isn't proof: a mobile's flutter hides its own tone from the chip, and passed
    /// for 10 s its whole call was missed. The second in a row is.
    #[test]
    fn a_call_whose_tone_was_missed_once_is_waited_for_again() {
        let mut s = Scan::new();
        let mut at = |t: u32, heard_at: u32| {
            (s.pos, s.st) = (4, St::Step(t));
            (t + 1..t + 1_000).find_map(|n| {
                let o = s.tick_toned(&Chans, n, n - t > 20, Tone::Ctcss(n - t >= heard_at));
                (o.hit.is_some() || s.pos != 4).then_some(o.hit.is_some())
            })
        };
        assert_eq!(at(1_000, 900), Some(false), "its tone didn't come through");
        assert_eq!(at(2_500, 160), Some(true), "it does the next lap");
    }

    /// SCAN-20.5, SCAN-29.3: and a priority channel's: the next looks take a step's half from the call being heard.
    #[test]
    fn a_priority_look_knows_a_wrong_tone_again() {
        let mut s = Scan::new();
        let mut look = |t: u32| {
            (s.look, s.st) = (Some((0, t)), St::Hit(None));
            (t + 1..t + 1_000).find(|&n| {
                s.tick_toned(&Chans, n, n - t > 20, Tone::Ctcss(false)); // the squelch opens a while after the retune
                s.look.is_none()
            }).map(|n| n - t)
        };
        assert_eq!(look(100), Some(STEP_MS / 2 + TONE_WAIT_CTCSS_MS));
        assert_eq!(look(1_100), Some(STEP_MS / 2 + TONE_WAIT_CTCSS_MS));
        assert_eq!(look(2_100), Some(STEP_MS / 2));
        assert_eq!(look(4_100), Some(STEP_MS / 2));
        assert_eq!(look(1_100 + WRONG_TONE_MS + 300), Some(STEP_MS / 2 + TONE_WAIT_CTCSS_MS), "asked again");
    }

    /// SCAN-29: a priority look at an empty channel ends as soon as it reads quiet, and the scan goes on where it was.
    #[test]
    fn an_empty_priority_look_ends_at_once() {
        let mut s = Scan { look: Some((0, 100)), st: St::Step(90), ..Scan::new() };
        s.quiet = true;
        s.tick(&Chans, 120, false);
        assert_eq!((s.look, s.st), (None, St::Step(120)));
    }

    /// SCAN-29.2: a step whose chip was away listens again in full when it comes back, but only once, so a stop that
    /// never opens and never reads quiet can't hold the scan.
    #[test]
    fn a_step_cut_short_listens_again_once() {
        let mut s = Scan::new();
        s.start(0, 0);
        s.back(5);
        assert_eq!(s.st, St::Step(0), "tuned by its own step: nothing to redo");
        s.back(140);
        assert_eq!(s.tick(&Chans, 150, false).tune, None, "its listen, though 70 ms have gone by");
        s.back(280);
        assert!(s.tick(&Chans, 290, false).tune.is_some(), "once");
        s.st = St::Hit(None);
        s.back(900);
        assert!(s.on_hit());
    }

    /// SCAN-20.4: a stop without a receive tone keeps SCAN-20.1's timing exactly; `Tone::of` reads the slot's code.
    #[test]
    fn an_untoned_stop_is_unchanged() {
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        assert_eq!(s.tick_toned(&Chans, 30, true, Tone::Off).hit, None);
        assert_eq!(s.tick_toned(&Chans, 35, true, Tone::Off).hit, Some(0), "a hit 35 ms after the retune");
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        assert_eq!(s.tick_toned(&Chans, 70, false, Tone::Ctcss(false)).tune, Some(mhz(146) + 1_250), "quiet: 70 ms as ever");
        assert_eq!((Tone::of(0, false), Tone::of(885, false), Tone::of(0x8000 | 0o23, true)), (Tone::Off, Tone::Ctcss(false), Tone::Dcs(true)));
    }

    #[test]
    fn range_list() {
        let skipped = [mhz(146) + 2_500];
        let r = Range { lo: mhz(146), hi: mhz(146) + 5_000, step: 1_250, skipped: &skipped };
        assert_eq!(r.len(), 5);
        assert_eq!(r.at(1), Some(mhz(146) + 1_250));
        assert_eq!(r.at(2), None, "a skipped frequency");
        assert_eq!(r.at(5), None);
    }

    #[test]
    fn walks_in_order_past_flagged_channels() {
        let mut s = Scan::new();
        s.start(2, 0);
        let mut seen = std::vec::Vec::new();
        for t in (0..400).step_by(10) {
            if let Some(f) = s.tick(&Chans, t, false).tune {
                seen.push(((f - mhz(146)) / 1_250) as u16);
            }
        }
        assert_eq!(seen[..4], [4, 5, 6, 7]);
        s.dir(false, &Chans, 400);
        let mut down = std::vec::Vec::new();
        for t in (400..600).step_by(10) {
            if let Some(f) = s.tick(&Chans, t, false).tune {
                down.push(((f - mhz(146)) / 1_250) as u16);
            }
        }
        assert!(down.windows(2).all(|w| w[1] == (w[0] + 9) % 10 || w[1] == 2 && w[0] == 4), "down, past 3: {down:?}");
    }

    #[test]
    fn hit_resume_on_drop_and_time() {
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        let t = walk(&mut s, &Chans, 0, 200, |p| p == 2);
        assert!(s.on_hit() && s.pos() == 2 && s.hits == 1);
        let t = walk(&mut s, &Chans, t, t + 10_000, |p| p == 2);
        assert!(s.on_hit(), "carrier still there: stays (Drop)");
        let t2 = walk(&mut s, &Chans, t, t + RESUME_WAIT_MS - 20, |_| false);
        assert!(s.on_hit(), "in the resume wait");
        walk(&mut s, &Chans, t2, t2 + 40, |_| false);
        assert!(!s.on_hit() && s.pos() == 4);

        let mut s = Scan { resume: Resume::Time(5), ..Scan::new() };
        s.start(0, 0);
        let t = walk(&mut s, &Chans, 0, 200, |p| p == 2);
        walk(&mut s, &Chans, t, t + 10_000, |p| p == 2);
        assert!(s.on_hit() && s.pos() == 2, "a timed resume stays while the carrier is on (SCAN-5.1)");

        let mut s = Scan { resume: Resume::Never, ..Scan::new() };
        s.start(0, 0);
        walk(&mut s, &Chans, 0, 200, |p| p == 2);
        assert!(!s.running() && s.pos() == 2);
    }

    /// SCAN-5.1, SCAN-20.2 (decision 562, ferrite#493): a 5 s resume waits 5 s after the carrier drops, not
    /// [`RESUME_WAIT_MS`]; a carrier back inside the wait keeps the scan on the hit, and the wait starts again at
    /// the next drop.
    #[test]
    fn timed_resume_waits_its_time_after_the_drop() {
        for secs in [5u8, 10] {
            let wait = secs as u32 * 1000;
            let mut s = Scan { resume: Resume::Time(secs), ..Scan::new() };
            s.start(0, 0);
            let t = walk(&mut s, &Chans, 0, 200, |p| p == 2);
            assert!(s.on_hit() && s.pos() == 2);
            // A short transmission: 1 s of carrier, then it drops.
            let t = walk(&mut s, &Chans, t, t + 1_000, |p| p == 2);
            let t2 = walk(&mut s, &Chans, t, t + RESUME_WAIT_MS + 500, |_| false);
            assert!(s.on_hit(), "{secs} s: still on the hit past the 2 s carrier-drop wait");
            // The carrier comes back inside the wait, then drops again: the wait starts over.
            let t3 = walk(&mut s, &Chans, t2, t2 + 500, |p| p == 2);
            let t4 = walk(&mut s, &Chans, t3, t3 + wait - 20, |_| false);
            assert!(s.on_hit() && s.pos() == 2, "{secs} s: in the wait from the second drop");
            walk(&mut s, &Chans, t4, t4 + 40, |_| false);
            assert!(!s.on_hit() && s.pos() == 4, "{secs} s: on {secs} s after the drop");
        }
    }

    #[test]
    fn keys_on_a_hit() {
        let mut s = Scan::new();
        s.start(0, 0);
        let t = walk(&mut s, &Chans, 0, 200, |p| p == 2 || p == 5);
        assert_eq!(s.pos(), 2);
        // * : skipped for this scan, counted.
        let o = s.skip_once(&Chans, t);
        assert_eq!((s.skips, o.tune), (1, Some(mhz(146) + 4 * 1_250)));
        // Round again: 2 is passed over.
        let t = walk(&mut s, &Chans, t, t + 2_000, |p| p == 5);
        assert_eq!(s.pos(), 5);
        // # : handed back to store; not counted.
        let (p, _) = s.skip_lasting(&Chans, t);
        assert_eq!((p, s.skips), (Some(5), 1));
        // ▲▼ off a hit: no skip counted.
        let t = walk(&mut s, &Chans, t, t + 2_000, |p| p == 8);
        assert!(s.on_hit() && s.pos() == 8);
        s.dir(false, &Chans, t);
        assert_eq!((s.pos(), s.skips), (7, 1));
        // Not on a hit: the keys only turn.
        assert_eq!(s.skip_lasting(&Chans, t).0, None);
    }

    #[test]
    fn ptt_ends_on_the_hit_or_the_start() {
        let mut s = Scan::new();
        s.start(1, 0);
        walk(&mut s, &Chans, 0, 200, |p| p == 4);
        assert_eq!(s.ptt(), 4);
        assert!(!s.running());
        s.start(1, 0);
        walk(&mut s, &Chans, 0, 100, |_| false);
        assert_eq!(s.ptt(), 1);
    }

    /// The Radio task's main loop over [`tick_wake`] for 1 s of time: each tick takes `cost` ms and steps the scan
    /// only when `steps(t)` (the tick returned early otherwise); `setup` runs on the scan first. Returns (ticks,
    /// steps, the least gap between a tick's end and the next tick).
    fn run_loop(cost: u64, steps: impl Fn(u64) -> bool, setup: impl FnOnce(&mut Scan)) -> (u32, u32, u64) {
        let skipped = [];
        let r = Range { lo: mhz(430), hi: mhz(450), step: 1_250, skipped: &skipped };
        let mut s = Scan { fast: true, resume: Resume::Drop, ..Scan::new() };
        s.start(0, 1_000);
        setup(&mut s);
        let (mut started, mut ticked) = (1_000u64, 1_000u64);
        let (mut ticks, mut stepped, mut gap) = (0u32, 0u32, u64::MAX);
        while ticked < 2_000 {
            let due = s.due().map(|d| d as u64);
            // The firmware's floor (never a wait on a time already past) is 1 ms after now = `ticked`.
            let t = tick_wake(started, ticked, 10, due).max(ticked + 1);
            gap = gap.min(t - ticked);
            (started, ticks) = (t, ticks + 1);
            if steps(t) {
                stepped += s.tick(&r, t as u32, false).tune.is_some() as u32;
            }
            ticked = t + cost;
        }
        (ticks, stepped, gap)
    }

    /// SCAN-21: a Radio task ticking every 10 ms (its tick taking 2 ms) and also at each fast step's end (`due`)
    /// steps every FAST_STEP_MS plus the tick's own time (about 58 a second); on the 10 ms tick alone a step waits
    /// for the second tick past its 15 ms (24 ms, 41 a second, before any false alarm's 70 ms confirm).
    #[test]
    fn fast_pass_ticks_on_its_due_time() {
        let (_, with, gap) = run_loop(2, |_| true, |_| {});
        assert!(with >= 1_000 / (FAST_STEP_MS + 2) - 1, "{with} steps a second ticking on the due time");
        assert!(gap >= MIN_GAP_MS);
        assert_eq!(Scan::new().due(), None, "nothing running: nothing due");
        assert_eq!(tick_wake(0, 2, 10, None), 12, "no scan: the 10 ms tick");
    }

    /// SAT-14.1: the pass page's decoder gets the SSTV screen's receive tick (one slot listening, the 50 ms poll),
    /// whatever the watch set asks for outside satellite mode; a key-up keeps the fast tick everywhere.
    #[test]
    fn satellite_mode_polls_as_one_slot() {
        assert!(fast_tick(false, false, true), "watch A+B, the APRS slot or a scan: 10 ms");
        assert!(!fast_tick(false, false, false), "one slot listening: the poll");
        assert!(!fast_tick(true, false, true), "satellite mode with the watch set's A+B: the poll");
        assert!(!fast_tick(true, false, false));
        assert!(fast_tick(true, true, true) && fast_tick(true, true, false), "the uplink keyed: 10 ms");
        assert!(fast_tick(false, true, false));
    }

    /// SCAN-21, decision 165: whatever the tick does, the loop never runs it more often than its period, plus once per
    /// fast step the tick takes; a due time the tick didn't move is never woken on twice. The 1 ms loop this
    /// replaced (a due time in the past, `min`ed into every wait) is checked to spin in the same model.
    #[test]
    fn scan_due_never_spins_the_radio_task() {
        // The tick never steps the scan (HF mode, Battery Save asleep, scope, counter, keyed, crossband): the
        // 10 ms tick alone, not one tick a ms.
        let (ticks, steps, gap) = run_loop(1, |_| false, |_| {});
        assert_eq!(steps, 0);
        assert!(ticks <= 1_000 / 11 + 2, "{ticks} ticks a second with a stale due time");
        assert!(gap >= MIN_GAP_MS);
        // The same with the earlier wake (the due time `min`ed in whether or not it was past): a tick every 2 ms.
        let (mut ticked, mut ticks) = (1_000u64, 0);
        let due = 1_015u64;
        while ticked < 2_000 {
            let t = (ticked + 10).min(due).max(ticked + 1);
            (ticked, ticks) = (t + 1, ticks + 1);
        }
        assert!(ticks >= 450, "{ticks}: the old wake spins");
        // Excluded for a while (keyed for 300 ms, say), then stepped again: the scan goes on at full speed after.
        let (_, steps, gap) = run_loop(2, |t| !(1_200..1_500).contains(&t), |_| {});
        assert!(steps >= 700 / (FAST_STEP_MS + 2) - 2, "{steps} steps in the 700 ms it ran");
        assert!(gap >= MIN_GAP_MS);
        // A due time already in the past when the loop starts (the step began 1 s ago, the slot only now has a
        // chip): one tick steps it, then the usual pace.
        let (ticks, steps, _) = run_loop(2, |_| true, |s| s.restep(0));
        assert!(steps >= 1_000 / (FAST_STEP_MS + 2) - 1 && ticks <= 2 * steps + 2, "{ticks} ticks, {steps} steps");
        // The scan stops: nothing due, the 10 ms tick.
        let (ticks, steps, _) = run_loop(2, |_| true, |s| s.stop());
        assert_eq!(steps, 0);
        assert!(ticks <= 1_000 / 12 + 1, "{ticks}");
        // A tick slower than a fast step (20 ms): the next one still waits MIN_GAP_MS.
        let (_, steps, gap) = run_loop(20, |_| true, |_| {});
        assert!(steps >= 1_000 / 23 - 1 && gap >= MIN_GAP_MS, "{steps} steps, gap {gap}");
    }

    /// SCAN-21 as built (`SCAN_WAKE_OFF` in the Radio task: the step-end wake hung the radio, decision 165), re-
    /// measured Oct 15, 2026 with the 70 ms step (decision 166): the 10 ms tick alone, counted from each tick's end,
    /// the scan's time its start. A step leaves on the first tick at least FAST_STEP_MS after the tick that tuned
    /// it: with a tick costing under 5 ms that is the second tick, 20 ms plus two ticks' cost (2 ms: 24 ms, 41 a
    /// second); 5 ms or more, the first (10 + cost). A false alarm (over the floor, no carrier) holds its step for
    /// the 70 ms squelch check. Watch off, so the scan has its chip throughout: with a watched slot on the other
    /// band the hop takes the chip away (150 ms of A's, 70 ms of B's) and the rate falls to 24-30 a second, which
    /// is what the radio measured (27.2, 27.5).
    #[test]
    fn fast_pass_on_the_ten_ms_tick() {
        let skipped = [];
        let r = Range { lo: mhz(430), hi: mhz(450), step: 1_250, skipped: &skipped };
        let rate = |cost: u64, every: u32| {
            let mut s = Scan { fast: true, resume: Resume::Drop, ..Scan::new() };
            s.start(0, 0);
            let (mut started, mut ticked, mut steps) = (0u64, 0u64, 0u32);
            while ticked < 10_000 {
                let t = tick_wake(started, ticked, 10, None).max(ticked + 1);
                started = t;
                let over = s.check() == Check::Rssi && every > 0 && steps % every == every - 1;
                steps += s.tick(&r, t as u32, over).tune.is_some() as u32;
                ticked = t + cost;
            }
            steps / 10
        };
        for (cost, want) in [(1, 45), (2, 41), (3, 38), (4, 35), (5, 66)] {
            assert_eq!(rate(cost, 0), want, "a quiet band, a tick of {cost} ms");
        }
        // One false alarm in 20 steps: each costs a 70 ms step, still over 30 a second at 2 ms a tick.
        let fa = rate(2, 20);
        assert!((30..41).contains(&fa), "{fa} steps a second with a false alarm in 20");
    }

    #[test]
    fn fast_pass_confirms_with_the_squelch() {
        let skipped = [];
        let r = Range { lo: mhz(146), hi: mhz(147), step: 1_250, skipped: &skipped };
        let mut s = Scan { fast: true, resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        // An empty band: one step per FAST_STEP_MS (about 4x the 70 ms dwell).
        let mut t = 0;
        let mut steps = 0;
        while t < 1_000 {
            assert_eq!(s.check(), Check::Rssi);
            steps += s.tick(&r, t, false).tune.is_some() as u32;
            t += 5;
        }
        assert!(steps >= 1_000 / FAST_STEP_MS - 2, "{steps} steps a second");
        // Noise over the floor at 30 but no carrier: held for the squelch check, then on.
        let p = s.pos();
        s.tick(&r, t, true);
        assert_eq!((s.check(), s.pos()), (Check::Squelch, p));
        let t2 = walk(&mut s, &r, t + 5, t + STEP_MS + 10, |_| false);
        assert!(s.pos() != p && !s.on_hit() && s.hits == 0, "a false alarm costs one full step");
        // A real carrier: the RSSI, then the squelch, then a hit.
        let target = (s.pos() + 3) % r.len();
        walk(&mut s, &r, t2, t2 + 400, |q| q == target);
        assert!(s.on_hit() && s.pos() == target && s.hits == 1);
        assert_eq!(s.check(), Check::Squelch);
    }

    /// Ten channels, each with a 600 kHz shift but 4 (simplex).
    struct Shifted;
    impl List for Shifted {
        fn len(&self) -> u16 {
            10
        }
        fn at(&self, i: u16) -> Option<Freq10> {
            Chans.at(i)
        }
        fn priority(&self, k: u8) -> Option<u16> {
            Chans.priority(k)
        }
        fn tx_at(&self, i: u16) -> Option<Freq10> {
            Chans.at(i).map(|f| if i == 4 { f } else { f + 60_000 })
        }
    }

    #[test]
    fn with_tx_adds_the_inputs() {
        let l = WithTx(Shifted);
        assert_eq!(l.len(), 20);
        assert_eq!(l.at(4), Shifted.at(2));
        assert_eq!(l.at(5), Shifted.at(2).map(|f| f + 60_000), "channel 2's input");
        assert_eq!(l.at(9), None, "4 is simplex: nothing more to hear");
        assert_eq!((l.at(6), l.at(7)), (None, None), "3 is flagged Skip: neither side");
        assert_eq!(l.priority(0), Some(14));
        // A scan stops on an input.
        let mut s = Scan::new();
        s.start(0, 0);
        walk(&mut s, &l, 0, 600, |p| p == 5);
        assert!(s.on_hit() && s.pos() == 5);
    }

    #[test]
    fn priority_look() {
        let mut s = Scan { prio_ms: 1_000, resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        // On a hit at 1; at the interval it looks at 7, finds nothing, comes back.
        let t = walk(&mut s, &Chans, 0, 100, |p| p == 1);
        assert_eq!(s.pos(), 1);
        let mut tuned = std::vec::Vec::new();
        let mut t = t;
        while t < 1_200 {
            if let Some(f) = s.tick(&Chans, t, s.pos() == 1 && s.look.is_none()).tune {
                tuned.push(f);
            }
            t += 10;
        }
        assert_eq!(tuned, [mhz(146) + 7 * 1_250, mhz(146) + 1_250]);
        assert!(s.on_hit() && s.pos() == 1);
        // Next interval: 7 is open, it becomes the hit.
        while s.look.is_none() {
            s.tick(&Chans, t, true);
            t += 10;
        }
        for _ in 0..4 {
            s.tick(&Chans, t, true); // SCAN-20.1: once the squelch has settled there
            t += 10;
        }
        assert_eq!((s.pos(), s.hits), (7, 2));
    }

    /// SCAN-4.1 (ferrite#735): the airband at 8.33 kHz walks its grid to the band's top (118.00833, not 118.00830;
    /// the last 136.99167); at 25 kHz it is the band's own range; a 10 Hz step keeps the band's.
    #[test]
    fn band_scan_at_the_slots_step() {
        let r = band_range_at(mhz(121) + 50_000, STEP_833);
        assert_eq!((r.lo, r.step), (mhz(108), STEP_833));
        assert_eq!((r.at(1), r.at(2), r.at(3)), (Some(mhz(108) + 833), Some(mhz(108) + 1_667), Some(mhz(108) + 2_500)));
        assert_eq!(r.len(), 29 * 120, "three channels in each 25 kHz, 108 to 137 MHz");
        assert_eq!(r.at(r.len() - 1), Some(mhz(137) - 833), "the last inside the band");
        assert_eq!(r.at(range_pos(&r, mhz(121) + 50_833)), Some(mhz(121) + 50_833), "starts where the VFO is");
        let own = band_range_at(mhz(121), 2_500);
        assert_eq!((own.lo, own.hi, own.step), (mhz(108), mhz(137) - 2_500, 2_500), "the band's own step: its range");
        let fine = band_range_at(mhz(146), 1);
        assert_eq!(fine.step, 500, "under 2.5 kHz: the band's step");
        let r = band_range_at(mhz(446), 625);
        assert_eq!((r.lo, r.step, r.at(r.len() - 1)), (mhz(400), 625, Some(mhz(520) - 625)), "6.25 kHz on UHF");
    }

    #[test]
    fn band_ranges() {
        let r = band_range(mhz(146) + 52_000);
        assert_eq!((r.lo, r.step), (mhz(137), 500));
        assert_eq!(r.at(range_pos(&r, mhz(146) + 52_000)), Some(mhz(146) + 52_000));
        let r = band_range(mhz(121) + 50_000);
        assert_eq!((r.lo, r.step), (mhz(108), 2_500));
        let r = band_range(mhz(300) + 10_000);
        assert_eq!((r.lo, r.hi), (mhz(299) + 10_000, mhz(301) + 10_000 - 1_250), "no band: a window around it");
        assert_eq!(range_pos(&r, mhz(400)), r.len() - 1, "clamped to the range");
    }

    /// SCAN-25: a slot's list as the Radio task holds it: a length and the priority positions (empty places
    /// skipped; one past [`POS_MAX`] is none); a position is one to ask about when it is the list's or a priority's.
    #[test]
    fn chan_span_positions_and_priorities() {
        let mut a = ChanSpan::default();
        assert!(a.is_empty() && a == ChanSpan::new());
        a.len = 5;
        a.set_prio(1, 7);
        a.set_prio(0, NO_WANT);
        a.set_prio(2, POS_MAX + 1);
        a.set_prio(PRIO_MAX as u8, 3);
        assert_eq!((a.prio(0), a.prio(1), a.len()), (Some(7), None, 5), "empty places are skipped");
        assert!(a.valid(0) && a.valid(4) && !a.valid(5) && a.valid(7) && !a.valid(NO_WANT));
    }

    /// Fills a slot's cache with answers to its wants until none is left: position p answers `f(p)`.
    fn answer_all(cs: &mut ChanScans, scans: &mut [Scan; 3], f: &dyn Fn(u16) -> Freq10, t: u32, tuned: &mut std::vec::Vec<(usize, Freq10)>) {
        while let Some((slot, p)) = cs.want(scans) {
            if let Some(x) = cs.cmd(&crate::msg::RadioCmd::ScanEntry { slot, pos: p, rx: f(p) }, scans, t) {
                tuned.push(x);
            }
        }
    }

    /// SCAN-25: the Radio task's channel scan asks what is at each position as it needs it (one answer per tick
    /// here, as the UI answers); every stop is listened on for its full step once tuned, in order, wrapping; a
    /// position the UI says is no stop (rx 0: a Skip-flagged or HF channel) is passed.
    #[test]
    fn chan_scan_fetches_ahead() {
        let span = ChanSpan { len: 6, ..ChanSpan::new() };
        let mut cache = FreqCache::new();
        let f = |p: u16| if p == 2 { 0 } else { mhz(146) + p as u32 * 500 };
        let mut s = Scan::new();
        s.start(0, 0);
        let mut tuned = std::vec::Vec::new();
        let mut pending = false;
        let mut asked = 0;
        let mut t = 0;
        while t < 3_000 {
            // the UI's answer to last tick's want
            if let Some(p) = want(&s, 0, &span, &cache, false) {
                cache.put_rx(0, p, f(p), &keep(&s, 0, &span, false));
                asked += 1;
                if pending && p == s.pos() {
                    pending = false;
                    s.restep(t);
                    tuned.push((t, p));
                }
            }
            if !pending {
                let o = s.tick(&ChanList { slot: 0, span: &span, cache: &cache }, t, false);
                match o.tune {
                    Some(PENDING) => pending = true,
                    Some(fr) => tuned.push((t, ((fr - mhz(146)) / 500) as u16)),
                    None => {}
                }
            }
            t += 10;
        }
        let order: std::vec::Vec<u16> = tuned.iter().map(|x| x.1).take(6).collect();
        assert_eq!(order, [1, 3, 4, 5, 0, 1], "in list order, wrapping, position 2 passed");
        for w in tuned.windows(2) {
            assert!(w[1].0 - w[0].0 >= STEP_MS, "each stop listened a full step: {:?}", w);
        }
        assert!(asked >= 6, "fetched as needed");
    }

    /// The cache keeps what is being listened on and the priority channels when it fills; it is by slot.
    #[test]
    fn cache_keeps_what_is_in_use() {
        let mut c = FreqCache::new();
        for p in 0..CACHE as u16 {
            c.put_rx(1, p, 1_000 + p as u32, &[]);
        }
        c.put_tx(1, 2, 77, 0);
        for p in 100..100 + CACHE as u16 {
            c.put_rx(1, p, 2_000, &[(1, 2), (1, 5)]);
        }
        assert_eq!(c.get(1, 2).map(|e| (e.rx, e.tx)), Some((1_002, 77)));
        assert_eq!(c.get(1, 5).map(|e| (e.rx, e.tx)), Some((1_005, 0)));
        assert_eq!(c.get(1, 0), None);
        assert_eq!(c.get(0, 2), None, "another slot's position 2 is another channel");
        c.clear_slot(1);
        assert_eq!(c.get(1, 2), None);
        assert_eq!(Resume::from_code(11), Resume::Drop);
        assert_eq!(Resume::from_code(Resume::code_over(0, 3)), Resume::Time(3));
        assert_eq!(Resume::from_code(Resume::code_over(12, 3)), Resume::Never);
    }

    /// The Radio task's side end to end, as the UI and the firmware drive it: the list's length, priorities, start,
    /// then answering wants; a tune comes as soon as the awaited frequency arrives.
    #[test]
    fn chan_scans_driven_by_commands() {
        use crate::msg::RadioCmd as C;
        let mut cs = ChanScans::new();
        let mut scans = [Scan::new(); 3];
        cs.cmd(&C::ScanSet { slot: 1, len: 3 }, &mut scans, 0);
        cs.cmd(&C::ScanResume { slot: 1, code: 11 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 1, from: 0, prio_s: 0 }, &mut scans, 0);
        assert!(cs.is_on(1) && scans[1].running() && scans[1].resume == Resume::Drop);
        let f = |p: u16| mhz(446) + p as u32 * 1_250;
        let mut tuned = std::vec::Vec::new();
        let mut t = 0;
        while t < 1_000 {
            if let Some((slot, p)) = cs.want(&scans) {
                if let Some(x) = cs.cmd(&C::ScanEntry { slot, pos: p, rx: f(p) }, &mut scans, t) {
                    tuned.push(x);
                }
            }
            if let Some(fr) = cs.tick(1, &mut scans[1], t, false, Tone::Off).tune {
                tuned.push((1, fr));
            }
            t += 10;
        }
        assert_eq!(&tuned[..3], &[(1, f(1)), (1, f(2)), (1, f(0))]);
        assert!(tuned.iter().all(|&(_, fr)| fr != PENDING));
        assert_eq!(cs.chan(&scans[1]), scans[1].pos());
    }

    /// Nothing to stop on.
    struct Empty;
    impl List for Empty {
        fn len(&self) -> u16 {
            0
        }
        fn at(&self, _i: u16) -> Option<Freq10> {
            None
        }
    }

    /// A list's defaults: no priority, no transmit side; a scan with no stop ends at its first tick.
    #[test]
    fn empty_list_ends_the_scan() {
        assert!(Empty.is_empty());
        assert_eq!((Empty.at(0), Empty.priority(0), Empty.tx_at(0)), (None, None, None));
        let r = Range { lo: mhz(146), hi: mhz(146), step: 1_250, skipped: &[] };
        assert!(!r.is_empty());
        assert_eq!((r.len(), r.priority(0), r.tx_at(0)), (1, None, None));
        let mut s = Scan::default();
        assert!(!s.running() && s.up() && s.resume == Resume::Time(5) && s.due().is_none());
        s.start(0, 0);
        assert_eq!(s.tick(&Empty, 10, false), Out { tune: None, hit: None, ended: true });
        assert!(!s.running());
    }

    /// SCAN-5: the settings' resume codes; anything out of range is the 5 s default.
    #[test]
    fn resume_codes() {
        for c in 1..=10 {
            assert_eq!(Resume::from_code(c), Resume::Time(c));
        }
        assert_eq!(Resume::from_code(12), Resume::Never);
        for c in [0, 13, 255] {
            assert_eq!(Resume::from_code(c), Resume::Time(5), "{c}");
        }
    }

    /// SCAN-20.3: eight nuisance skips are held; a ninth \* still leaves the hit and counts, but the scan stops on
    /// it again next time round.
    #[test]
    fn nuisance_skips_held_up_to_eight() {
        let r = Range { lo: mhz(146), hi: mhz(146) + 11 * 1_250, step: 1_250, skipped: &[] };
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        let mut t = 0;
        let mut hits = std::vec::Vec::new();
        for _ in 0..12 {
            t = walk(&mut s, &r, t, t + 50, |_| true);
            assert!(s.on_hit());
            hits.push(s.pos());
            s.skip_once(&r, t);
        }
        assert_eq!(hits, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
        assert_eq!(s.skips, 12);
        assert_eq!(s.pos(), 8, "0-7 held as skipped; 8 (the ninth) stopped on again");
        // A skip off the only stop left: the scan ends.
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        let one = Range { lo: mhz(146), hi: mhz(146), step: 1_250, skipped: &[] };
        s.start(0, 0);
        let t = walk(&mut s, &one, 0, 50, |_| true);
        assert!(s.on_hit());
        assert!(s.skip_once(&one, t).ended && !s.running());
        // Not on a hit: * and ▲▼ change nothing but the direction.
        s.start(0, 0);
        assert_eq!(s.skip_once(&r, 0), Out::default());
        assert_eq!(s.dir(false, &r, 0), Out::default());
        assert!(!s.up() && s.skips == 0 && s.pos() == 0);
    }

    /// Chans with a second priority channel (2).
    struct TwoPrio;
    impl List for TwoPrio {
        fn len(&self) -> u16 {
            10
        }
        fn at(&self, i: u16) -> Option<Freq10> {
            Chans.at(i)
        }
        fn priority(&self, k: u8) -> Option<u16> {
            [7, 2].get(k as usize).copied()
        }
    }

    /// SCAN-12: from a step, the look goes through each priority channel a dwell each, then back to the step,
    /// which listens a full step again; a priority channel that is the stop itself isn't looked at.
    #[test]
    fn priority_look_from_a_step() {
        let mut s = Scan { prio_ms: 1_000, resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        walk(&mut s, &TwoPrio, 0, 1_000, |_| false);
        let p = s.pos();
        assert!(p != 7 && p != 2);
        let mut tuned = std::vec::Vec::new();
        let mut t = 1_000;
        while tuned.len() < 3 {
            if let Some(f) = s.tick(&TwoPrio, t, false).tune {
                tuned.push((t, f));
            }
            t += 10;
        }
        let f = |i: u32| mhz(146) + i * 1_250;
        assert_eq!(tuned, [(1_000, f(7)), (1_000 + PRIO_DWELL_MS, f(2)), (1_000 + 2 * PRIO_DWELL_MS, f(p as u32))]);
        assert!(s.listening() && s.pos() == p && s.hits == 0);
        // Back on the step for a full STEP_MS from its return.
        assert_eq!(s.tick(&TwoPrio, t + STEP_MS - 30, false).tune, None);
        assert!(s.tick(&TwoPrio, t + STEP_MS, false).tune.is_some());

        // On a hit at the priority channel itself: no look at the interval.
        let mut s = Scan { prio_ms: 1_000, resume: Resume::Drop, ..Scan::new() };
        s.start(7, 0);
        let t = walk(&mut s, &Chans, 0, 100, |p| p == 7);
        assert!(s.on_hit() && s.pos() == 7);
        let mut t = t;
        while t < 2_100 {
            assert_eq!(s.tick(&Chans, t, true).tune, None, "at {t}");
            t += 10;
        }
        assert!(!s.listening());
    }

    /// SCAN-9, SCAN-11, SCAN-12: a priority channel with its Skip flag, or skipped with \* this scan, is never looked
    /// at: the look tuned nothing there, heard the squelch still open on the step's frequency and stopped on the
    /// skipped channel as a hit. The next priority channel is still looked at.
    #[test]
    fn priority_look_passes_skipped_channels() {
        /// Ten channels, 3 with its Skip flag; priority 3 then 7.
        struct SkipPrio;
        impl List for SkipPrio {
            fn len(&self) -> u16 {
                10
            }
            fn at(&self, i: u16) -> Option<Freq10> {
                Chans.at(i)
            }
            fn priority(&self, k: u8) -> Option<u16> {
                [3, 7].get(k as usize).copied()
            }
        }
        let mut s = Scan { prio_ms: 1_000, resume: Resume::Drop, ..Scan::new() };
        s.start(1, 0);
        // A carrier on 1 throughout: a hit there, then the looks with the squelch still open.
        let mut tuned = std::vec::Vec::new();
        let mut t = 0;
        while t < 1_500 {
            let o = s.tick(&SkipPrio, t, true);
            assert_ne!(o.hit, Some(3), "a hit on the skipped channel at {t}");
            tuned.extend(o.tune);
            t += 10;
        }
        assert!(tuned.contains(&(mhz(146) + 7 * 1_250)), "7 is still looked at: {tuned:?}");
        assert!(!tuned.contains(&(mhz(146) + 3 * 1_250)));
        // \* on a hit at the priority channel 7: no look stops there again this scan.
        let mut s = Scan { prio_ms: 1_000, resume: Resume::Drop, ..Scan::new() };
        s.start(7, 0);
        let mut t = walk(&mut s, &SkipPrio, 0, 100, |p| p == 7);
        assert!(s.on_hit() && s.pos() == 7);
        s.skip_once(&SkipPrio, t);
        let end = t + 5_000;
        while t < end {
            assert_ne!(s.tick(&SkipPrio, t, true).hit, Some(7), "a priority look stopped on 7 again at {t}");
            t += 10;
        }
    }

    /// SCAN-17: \# on the last stop left (here the only channel) ends the scan: it skips it for good, so the scan
    /// never steps back onto it (it went back, the list not yet stored, and then stopped on it again as a hit).
    #[test]
    fn skip_for_good_on_the_last_stop_ends() {
        let r = Range { lo: mhz(146), hi: mhz(146), step: 1_250, skipped: &[] };
        let mut s = Scan { resume: Resume::Drop, ..Scan::new() };
        s.start(0, 0);
        let t = walk(&mut s, &r, 0, 100, |_| true);
        assert!(s.on_hit());
        let (p, o) = s.skip_lasting(&r, t);
        assert_eq!((p, o.tune, o.ended), (Some(0), None, true));
        assert!(!s.running());
    }

    /// The list's edges: a length past [`POS_MAX`] is held to it; a list of none ends the scan at its first step.
    #[test]
    fn chan_span_edges() {
        use crate::msg::RadioCmd as C;
        let mut cs = ChanScans::new();
        let mut scans = [Scan::new(); 3];
        cs.cmd(&C::ScanSet { slot: 0, len: u16::MAX }, &mut scans, 0);
        assert_eq!(cs.spans[0].len(), POS_MAX);
        cs.cmd(&C::ScanSet { slot: 0, len: 0 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 0, from: 0, prio_s: 0 }, &mut scans, 0);
        assert_eq!(cs.want(&scans), None, "nothing to ask");
        assert!(cs.tick(0, &mut scans[0], STEP_MS, false, Tone::Off).ended);
    }

    /// A position already cached is updated in place (its transmit side forgotten until it comes again); a cache
    /// full of kept positions takes no new one.
    #[test]
    fn cache_updates_and_full_of_kept() {
        let mut c = FreqCache::new();
        c.put_rx(0, 4, 100, &[]);
        c.put_tx(0, 4, 7, 0);
        c.put_rx(0, 4, 200, &[]);
        assert_eq!(c.get(0, 4).map(|e| (e.rx, e.tx)), Some((200, 0)));
        c.put_tx(0, 9, 5, 0);
        assert_eq!(c.get(0, 9), None, "a transmit side for a position not cached is dropped");
        let keep: std::vec::Vec<(u8, u16)> = (0..CACHE as u16).map(|p| (2, p)).collect();
        let mut c = FreqCache::new();
        for &(sl, p) in &keep {
            c.put_rx(sl, p, 1_000 + p as u32, &keep);
        }
        c.put_rx(2, 50, 2, &keep);
        assert_eq!(c.get(2, 50), None);
        assert!(keep.iter().all(|&(sl, p)| c.get(sl, p).map(|e| e.rx) == Some(1_000 + p as u32)));
        c.clear();
        assert_eq!(c, FreqCache::new());
    }

    /// What a channel scan asks for: nothing when stopped; a priority channel (here one outside
    /// the list, after it), the stop it is on, then the next stops; nothing when all it would look at is cached.
    #[test]
    fn want_order_and_none() {
        let mut span = ChanSpan { len: 3, ..ChanSpan::new() };
        span.set_prio(0, 3);
        let mut cache = FreqCache::new();
        let mut s = Scan::new();
        assert_eq!(want(&s, 0, &span, &cache, false), None, "not running");
        s.start(1, 0);
        assert_eq!(want(&s, 0, &span, &cache, false), Some(3), "the priority channel first");
        cache.put_rx(0, 3, 1, &[]);
        assert_eq!(want(&s, 0, &span, &cache, false), Some(1));
        cache.put_rx(0, 1, 1, &[]);
        assert_eq!(want(&s, 0, &span, &cache, false), Some(2));
        cache.put_rx(0, 2, 1, &[]);
        assert_eq!(want(&s, 0, &span, &cache, false), Some(0));
        cache.put_rx(0, 0, 1, &[]);
        assert_eq!(want(&s, 0, &span, &cache, false), None, "round to where it is");
        assert_eq!(keep(&s, 0, &span, false), [(0, 1), (0, 3), (0xFF, NO_WANT), (0xFF, NO_WANT), (0xFF, NO_WANT)]);
        // Walking WithTx: engine position 2 is list position 1.
        s.start(2, 0);
        assert_eq!((chan_at(&s, true), keep(&s, 0, &span, true)[0]), (1, (0, 1)));
        // A single stop: nothing ahead of it.
        let one = ChanSpan { len: 1, ..ChanSpan::new() };
        s.start(0, 0);
        assert_eq!(want(&s, 0, &one, &cache, false), None);
        // More stops than AHEAD, all those ahead cached: no further look.
        let many = ChanSpan { len: AHEAD + 7, ..ChanSpan::new() };
        let mut cache = FreqCache::new();
        for p in 0..=AHEAD {
            cache.put_rx(0, p, 1, &[]);
        }
        s.start(0, 0);
        assert_eq!(want(&s, 0, &many, &cache, false), None, "only AHEAD stops ahead are fetched");
    }

    /// SCAN-22 through the Radio task's walk: a shifted channel's input right after it, a priority as its
    /// doubled position, and the transmit side arriving by its own command.
    #[test]
    fn chan_scans_walk_the_inputs() {
        use crate::msg::RadioCmd as C;
        let mut cs = ChanScans::default();
        let mut scans = [Scan::new(); 3];
        cs.cmd(&C::ScanTx(true), &mut scans, 0);
        cs.cmd(&C::ScanSet { slot: 0, len: 2 }, &mut scans, 0);
        cs.cmd(&C::ScanPrio { slot: 0, k: 0, pos: 1 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 0, from: 0, prio_s: 0 }, &mut scans, 0);
        assert!(cs.tx && cs.is_on(0) && !cs.is_on(1));
        assert_eq!((scans[0].pos(), cs.chan(&scans[0])), (0, 0));
        let f = |p: u16| mhz(446) + p as u32 * 1_250;
        assert_eq!(cs.want(&scans), Some((0, 1)));
        cs.cmd(&C::ScanEntryTx { slot: 0, pos: 1, tx: f(1) + 60_000 }, &mut scans, 0);
        cs.cmd(&C::ScanEntry { slot: 0, pos: 1, rx: f(1) }, &mut scans, 0);
        assert_eq!(cs.want(&scans), Some((0, 0)));
        assert_eq!(cs.cmd(&C::ScanEntry { slot: 0, pos: 0, rx: f(0) }, &mut scans, 0), None, "not waited for");
        assert_eq!(cs.want(&scans), None);
        assert_eq!(cs.walk(0).len(), 4);
        assert_eq!(cs.walk(0).priority(0), Some(2));
        let mut tuned = std::vec::Vec::new();
        let mut t = 0;
        while tuned.len() < 3 {
            if let Some(fr) = cs.tick(0, &mut scans[0], t, false, Tone::Off).tune {
                tuned.push(fr);
            }
            t += 10;
        }
        assert_eq!(tuned, [f(1), f(1) + 60_000, f(0)], "0 is simplex: no input of its own");
        cs.tx = false;
        assert_eq!(cs.walk(0).priority(0), Some(1));
        assert_eq!(cs.cmd(&C::Activity, &mut scans, t), None, "not a scan command");
        cs.off(0);
        assert!(!cs.is_on(0));
        assert_eq!(cs.want(&scans), None);
    }

    /// SCAN-28: each stop carries how its channel receives (mode, bandwidth, receive tone): the look sent just
    /// before a stop's frequency is kept with it, one for another position or a non-stop is not, and none is
    /// given once the scan ends.
    #[test]
    fn chan_scan_stops_carry_their_look() {
        use crate::msg::RadioCmd as C;
        let mut cs = ChanScans::new();
        let mut scans = [Scan::new(); 3];
        cs.cmd(&C::ScanSet { slot: 1, len: 4 }, &mut scans, 0);
        cs.cmd(&C::ScanResume { slot: 1, code: 11 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 1, from: 0, prio_s: 0 }, &mut scans, 0);
        let f = |p: u16| mhz(118) + p as u32 * 2_500;
        // position 0: an AM airband channel, no tone; it is tuned as its frequency comes
        cs.cmd(&C::ScanEntryLook { slot: 1, pos: 0, mode: Look::byte(2, false), rx_tone: 0 }, &mut scans, 0);
        cs.cmd(&C::ScanEntry { slot: 1, pos: 0, rx: f(0) }, &mut scans, 0);
        assert_eq!(scans[1].pos(), 0);
        let am = cs.look(1, &scans[1]).expect("its look");
        assert_eq!((am.mode, am.narrow, am.rx_tone, am.am()), (2, false, 0, true));
        // position 1: narrow FM with a tone
        cs.cmd(&C::ScanEntryLook { slot: 1, pos: 1, mode: Look::byte(1, true), rx_tone: 885 }, &mut scans, 0);
        cs.cmd(&C::ScanEntry { slot: 1, pos: 1, rx: f(1) }, &mut scans, 0);
        assert_eq!(cs.cache.get(1, 1).and_then(|e| e.look()), Some(Look { mode: 1, narrow: true, rx_tone: 885 }));
        // a look for another position isn't taken; nor one for a position that is no stop
        cs.cmd(&C::ScanEntryLook { slot: 1, pos: 3, mode: Look::byte(0, false), rx_tone: 0 }, &mut scans, 0);
        cs.cmd(&C::ScanEntry { slot: 1, pos: 2, rx: f(2) }, &mut scans, 0);
        assert_eq!(cs.cache.get(1, 2).and_then(|e| e.look()), None);
        cs.cmd(&C::ScanEntryLook { slot: 1, pos: 3, mode: Look::byte(0, false), rx_tone: 0 }, &mut scans, 0);
        cs.cmd(&C::ScanEntry { slot: 1, pos: 3, rx: 0 }, &mut scans, 0);
        assert_eq!(cs.cache.get(1, 3).and_then(|e| e.look()), None);
        // NAM (7) is AM through the narrow filter; FM (0) with no look byte set is still a look
        let nam = Look::of(Look::byte(7, true), 0).unwrap();
        assert!(nam.am() && nam.narrow);
        assert_eq!(Look::of(Look::byte(0, false), 0), Some(Look { mode: 0, narrow: false, rx_tone: 0 }));
        assert_eq!(Look::of(Look::UNKNOWN, 885), None);
        cs.off(1);
        assert_eq!(cs.look(1, &scans[1]), None, "no scan, no look");
    }

    /// SCAN-28 (a review of Nov 29, 2026): a channel scan with Resume "Stop" ends on a hit and the slot stays
    /// there, so the hit keeps its own channel's mode and tone: the start channel's put back would mute a call
    /// whose tone differs, or play an AM hit as FM.
    #[test]
    fn chan_scan_ended_on_a_hit_keeps_the_stops_look() {
        use crate::msg::RadioCmd as C;
        let mut cs = ChanScans::new();
        let mut scans = [Scan::new(); 3];
        let own: Rx = (true, false, 885); // the start channel: NFM, 88.5 Hz
        let mut kept = ScanOwn::new();
        cs.cmd(&C::ScanSet { slot: 0, len: 2 }, &mut scans, 0);
        cs.cmd(&C::ScanResume { slot: 0, code: 12 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 0, from: 0, prio_s: 0 }, &mut scans, 0);
        kept.start(0, own);
        let air = mhz(118);
        cs.cmd(&C::ScanEntryLook { slot: 0, pos: 0, mode: Look::byte(2, false), rx_tone: 0 }, &mut scans, 0);
        cs.cmd(&C::ScanEntry { slot: 0, pos: 0, rx: air }, &mut scans, 0);
        let at = kept.at_stop(0, cs.look(0, &scans[0]));
        assert_eq!(at, Some((false, true, 0)), "the stop receives as its AM channel");
        let mut t = 0;
        let o = loop {
            t += 10;
            let o = cs.tick(0, &mut scans[0], t, true, Tone::Off);
            if o.ended || t > 10_000 {
                break o;
            }
        };
        assert!(o.ended && o.hit.is_some(), "stopped on the hit");
        assert_eq!(scans[0].pos(), 0);
        assert_eq!(kept.end(0, o.hit.is_some()), None, "the hit's look stays");
        // a scan that ends without a hit (nothing left, or stopped) gives the slot its own back
        kept.start(0, own);
        assert_eq!(kept.end(0, false), Some(own));
    }

    /// SCAN-28: a stop whose look didn't come receives with the slot's own settings, not the stop before's.
    #[test]
    fn chan_scan_stop_without_a_look_gets_the_slots_own() {
        let own: Rx = (false, false, 1000);
        let mut kept = ScanOwn::new();
        assert_eq!(kept.at_stop(0, None), None, "no channel scan: nothing to set");
        kept.start(0, own);
        let am = Look { mode: 2, narrow: false, rx_tone: 0 };
        assert_eq!(kept.at_stop(0, Some(am)), Some((false, true, 0)));
        assert_eq!(kept.at_stop(0, None), Some(own), "the slot's own, not the AM stop's");
    }

    /// SCAN-28: a mode, bandwidth or tone change made during a channel scan is the slot's own at the scan's end.
    #[test]
    fn chan_scan_keeps_a_change_made_during_it() {
        use crate::msg::Param as P;
        let mut kept = ScanOwn::new();
        assert!(!kept.param(1, P::RxTone, 670), "no scan: the change is the slot's own");
        kept.start(1, (false, false, 0));
        assert!(kept.param(1, P::RxTone, 670));
        assert!(kept.param(1, P::Bandwidth, 1));
        assert!(!kept.param(1, P::Squelch, 3), "not a setting the scan keeps");
        assert_eq!(kept.at_stop(1, None), Some((true, false, 670)));
        assert_eq!(kept.end(1, false), Some((true, false, 670)), "not undone at the end");
        assert_eq!(rx_param((true, false, 5), P::Mode, 7), Some((true, true, 5)), "NAM: AM through the narrow filter");
        assert_eq!(rx_param((true, true, 5), P::Mode, 0), Some((false, false, 5)));
        assert_eq!(rx_param((true, true, 5), P::Power, 1), None);
    }

    /// A step onto a position whose frequency hasn't arrived waits (not ticked) and tunes when it comes; * and ▲▼
    /// onto one wait the same way (SCAN-11, SCAN-16); an answer that it is no stop moves on at once (SCAN-25).
    #[test]
    fn chan_scan_waits_for_a_pending_stop() {
        use crate::msg::RadioCmd as C;
        let mut cs = ChanScans::new();
        let mut scans = [Scan::new(); 3];
        cs.cmd(&C::ScanSet { slot: 2, len: 4 }, &mut scans, 0);
        cs.cmd(&C::ScanResume { slot: 2, code: 11 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 2, from: 0, prio_s: 0 }, &mut scans, 0);
        let f = |p: u16| mhz(446) + p as u32 * 1_250;
        assert_eq!(cs.tick(2, &mut scans[2], 0, false, Tone::Off), Out::default());
        assert_eq!(cs.tick(2, &mut scans[2], STEP_MS, false, Tone::Off), Out::default(), "PENDING never reaches the chip");
        assert_eq!(scans[2].pos(), 1);
        assert_eq!(cs.tick(2, &mut scans[2], STEP_MS + 50, true, Tone::Off), Out::default(), "not ticked while waiting");
        assert!(!scans[2].on_hit());
        assert_eq!(cs.cmd(&C::ScanEntry { slot: 2, pos: 1, rx: f(1) }, &mut scans, 90), Some((2, f(1))));
        let mut t = 100;
        while !scans[2].on_hit() {
            cs.tick(2, &mut scans[2], t, true, Tone::Off);
            t += 10;
        }
        assert!(t - 90 >= STEP_MS / 2, "a full listen from when it was tuned");
        assert_eq!(cs.skip_once(2, &mut scans[2], t), Out::default());
        assert_eq!((scans[2].pos(), scans[2].skips), (2, 1));
        // position 2 is no stop (a Skip-flagged channel): on to 3 at once, which waits in turn
        assert_eq!(cs.cmd(&C::ScanEntry { slot: 2, pos: 2, rx: 0 }, &mut scans, t), None);
        assert_eq!(scans[2].pos(), 3);
        assert_eq!(cs.cmd(&C::ScanEntry { slot: 2, pos: 3, rx: f(3) }, &mut scans, t), Some((2, f(3))));
        while !scans[2].on_hit() {
            t += 10;
            cs.tick(2, &mut scans[2], t, true, Tone::Off);
        }
        assert_eq!(cs.dir(2, &mut scans[2], false, t), Out::default());
        assert_eq!(scans[2].pos(), 0, "down past 2 (no stop) and 1 (skipped for this scan)");
        assert_eq!(cs.cmd(&C::ScanEntry { slot: 2, pos: 0, rx: f(0) }, &mut scans, t), Some((2, f(0))));
        let mut tuned = std::vec::Vec::new();
        answer_all(&mut cs, &mut scans, &|_| f(0), t, &mut tuned);
    }

    /// SCAN-29.4: "empty" read on the last stop while the next one's frequency was awaited says nothing about the next:
    /// it was left at once, unheard, so a scan of more than [`CACHE`] channels missed every call on such a stop (0 of
    /// 9 calls of 3 s in a zone of 76, black, Dec 28, 2026).
    #[test]
    fn a_stop_that_was_awaited_isnt_left_on_the_last_ones_reading() {
        use crate::msg::RadioCmd as C;
        let (mut cs, mut scans) = (ChanScans::new(), [Scan::new(); 3]);
        cs.cmd(&C::ScanSet { slot: 0, len: 40 }, &mut scans, 0);
        cs.cmd(&C::ScanChans { slot: 0, from: 0, prio_s: 0 }, &mut scans, 0);
        cs.tick(0, &mut scans[0], STEP_MS, false, Tone::Off);
        assert_eq!(scans[0].pos(), 1);
        scans[0].quiet = true; // the chip is still on stop 0, which is empty
        cs.tick(0, &mut scans[0], STEP_MS + 10, false, Tone::Off);
        assert!(cs.cmd(&C::ScanEntry { slot: 0, pos: 1, rx: mhz(446) }, &mut scans, 90).is_some());
        // the next tick: the chip is on stop 0 until its end, and reads that empty again
        scans[0].read(mhz(145), mhz(446), true);
        cs.tick(0, &mut scans[0], 100, false, Tone::Off);
        assert_eq!(scans[0].pos(), 1, "nothing is known of stop 1 yet");
        scans[0].read(mhz(446), mhz(446), true);
        cs.tick(0, &mut scans[0], 115, false, Tone::Off);
        assert_eq!(scans[0].pos(), 2, "its own reading ends it");
    }
}
