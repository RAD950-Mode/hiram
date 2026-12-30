//! The band scope over the link (manual chapter 29, LINK-84): a remote head starts, changes and stops the radio's own
//! scope screen (chapter 21) and is pushed its sweeps.
//!
//! The screen is the one owner of the sweep: the head opens it as hold 1 does, so the mode, its lease (MODE-1, MODE-3),
//! the pauses (SCOPE-13) and every key on the radio work as for a person's, and the head's `KEY` (LINK-19) listens and
//! moves the marker. [`App::link_scope`] says which session has it and whether it opened the screen: it goes with the
//! scope however that is left ([`App::reconcile_mode`]), and the screen it opened goes with the session.

use super::{Out, Session};
use crate::screens::activity::Mode;
use crate::screens::scope as screen;
use crate::settings::SCOPE_BAR_COUNTS;
use crate::slot::STEPS;
use crate::term::Sink;
use crate::text::Txt;
use crate::{App, Screen};
use ferrite_core::freq::receivable;
use ferrite_core::link::scope::{self as ls, Head};
use ferrite_core::link::{event as ev, Status, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core::liveview::{fnv, FNV0};
use ferrite_core::msg::{LiveAll, ModeLive};

/// [`App::link_scope`]: the session that has it ([`crate::remote::BY_CABLE`], [`crate::remote::BY_BT`]) + 1, 0 none,
/// and [`OPENED`]: it opened the screen (clear: a person had).
const WHO: u8 = 3;
const OPENED: u8 = 4;

/// What a session was last told of the scope (LINK-84.2).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Told {
    /// It has the scope, as far as it knows: events are due.
    pub(super) on: bool,
    /// The last sweep sent ([`ModeLive::Scope`]'s count), when an event last went, and the head's FNV-1a then.
    pub(super) seen: u8,
    pub(super) at: u32,
    pub(super) sig: u32,
}

impl App {
    fn link_scope_of(&self, by: u8) -> bool {
        self.link_scope & WHO == by + 1
    }

    /// The scope up was opened over the link, and nobody at the radio chose it: PTT leaves it (LINK-84.4).
    pub(crate) fn link_scope_opened(&self) -> bool {
        self.link_scope & OPENED != 0
    }

    /// The bars (`i` 0) or step (1) index in use: the session's while it has the scope and the radio's setting is still
    /// the one it stands over, else the setting (LINK-84.1).
    pub(crate) fn link_scope_over(&self, i: usize, set: u8) -> u8 {
        let [over, to] = self.link_scope_set[i];
        if self.link_scope != 0 && over == set { to } else { set }
    }

    /// LINK-84.4: `by`'s session lets the scope go: the screen it opened closes, unless a person has gone on from it
    /// (its options, a typed centre): then it is theirs. One a person had opened stays.
    pub(crate) fn link_scope_end(&mut self, by: u8) {
        if !self.link_scope_of(by) {
            return;
        }
        let close = self.link_scope_opened() && matches!(self.screen, Screen::Scope(_));
        let was = (screen::step_ix(self), screen::bars_n(self));
        self.link_scope = 0;
        if close {
            self.go_home();
        } else if self.radio.mode == Mode::Scope && was != (screen::step_ix(self), screen::bars_n(self)) {
            // the scope that stays goes on with the radio's own settings (LINK-84.1)
            match self.screen {
                Screen::Scope(s) => self.screen = screen::recentre(self, s, self.radio.centre),
                _ => screen::send_sweep(self, self.radio.centre),
            }
        }
    }

    /// LINK-84.1: the scope started for `by`, or changed while it runs; 0 keeps a value. Nothing changes when refused.
    fn link_scope_start(&mut self, by: u8, centre: u32, step: u16, bars: u8) -> Result<(), Txt> {
        if self.link_scope != 0 && !self.link_scope_of(by) {
            return Err(txt!("the scope is on the other port"));
        }
        if self.radio.keyed.is_some() || self.radio.data_keyed {
            return Err(txt!("transmitting: no scope while keyed"));
        }
        if self.set.chan_only {
            return Err(txt!("channel-only mode: no scope (PIN-5)"));
        }
        let running = self.radio.mode == Mode::Scope;
        if !running {
            if self.low_power() {
                return Err(txt!("Low Power Mode: no scope (PWR-24.4)"));
            }
            if self.scan_mask != 0 {
                return Err(txt!("a scan is running: stop the scan first"));
            }
            if !matches!(self.radio.mode, Mode::Off | Mode::Strip) || self.radio.fm_on {
                return Err(txt!("another mode has the receiver: leave it first"));
            }
        }
        if self.qmenu.is_some() || !matches!((self.screen, running), (Screen::Scope(_), true) | (Screen::Home, false)) {
            return Err(txt!("the radio is in a menu: home first"));
        }
        if centre != 0 && !receivable(centre) {
            return Err(txt!("centre: 18-630 or 756-1300 MHz"));
        }
        let steps = &STEPS[screen::STEP_MIN..];
        let step = match step {
            0 => None,
            s => Some(screen::STEP_MIN + steps.iter().position(|x| x.0 == s as u32).ok_or(txt!("step: a tuning step from 5 kHz"))?),
        };
        let bars = match bars {
            0 => None,
            b => Some(SCOPE_BAR_COUNTS.iter().position(|&x| x == b).ok_or(txt!("bars: 30, 60, 120 or 240"))?),
        };
        // only for this session's scope: the radio's settings stay as they are
        if self.link_scope == 0 {
            self.link_scope_set = [[255; 2]; 2];
        }
        let mut new = false;
        if let Some(i) = step.filter(|&i| i != screen::step_ix(self)) {
            (self.link_scope_set[1], new) = ([self.set.scope_step, i as u8], true);
        }
        if let Some(i) = bars.filter(|_| bars.map(|i| SCOPE_BAR_COUNTS[i] as usize) != Some(screen::bars_n(self))) {
            (self.link_scope_set[0], new) = ([self.set.scope_bars, i as u8], true);
        }
        if self.link_scope == 0 {
            self.link_scope = (by + 1) | if running { 0 } else { OPENED };
        }
        if let (Screen::Scope(s), true) = (self.screen, running) {
            let to = if centre != 0 { centre } else { self.radio.centre };
            if new || to != self.radio.centre {
                self.screen = screen::recentre(self, s, to); // as a centre typed there
            }
        } else {
            self.push_back();
            self.screen = screen::open(self); // as hold 1 does (SCOPE-1)
            if centre != 0 {
                self.radio.centre = centre;
            }
            self.reconcile_mode(); // MODE-2: its sweep starts, once
            self.toast_t(b"Scope", txt!("opened over the link"));
        }
        Ok(())
    }

    /// The scope as `by`'s session is told of it.
    fn link_scope_head(&self, by: u8, live: &LiveAll) -> Head {
        let (step, bars, dwell) = (screen::step_of(self), screen::bars_n(self) as u8, self.set.scope_dwell.clamp(1, 100));
        if self.radio.mode != Mode::Scope {
            return Head { step, bars, dwell, ..Head::default() };
        }
        let (listen, open) = match sweep(self, live) {
            Some((_, _, l, open)) => (l, open),
            None => (0, false),
        };
        let mut flags = ls::RUNNING;
        for (on, f) in [(listen != 0, ls::LISTENING), (listen != 0 && open, ls::OPEN), (self.link_scope_of(by), ls::YOURS)] {
            flags |= if on { f } else { 0 };
        }
        Head { flags, centre: self.radio.centre, step, bars, dwell, listen }
    }
}

/// The Radio task's scope once it is the one the app asked for (not home's strip's, nor one it hasn't changed yet): its
/// bars, sweeps, and what it listens to.
fn sweep<'a>(app: &App, live: &'a LiveAll) -> Option<(&'a [u8], u8, u32, bool)> {
    match &live.mode {
        ModeLive::Scope { centre, bars, n, sweeps, listen, open } if app.radio.mode == Mode::Scope && *centre == app.radio.centre && *n as usize == screen::bars_n(app) => {
            Some((&bars[..*n as usize], *sweeps, *listen, *open))
        }
        _ => None,
    }
}

impl Session {
    /// `SCOPE` (LINK-84): read, stop or start; the head as it is after.
    #[inline(never)]
    pub(super) fn scope(&mut self, app: &mut App, live: &LiveAll, now: u32, p: &[u8], o: &mut Out) -> Status {
        #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
        {
            let _ = (app, live, now, p);
            return o.invalid(txt!("not in this build"));
        }
        #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
        {
            match *p {
                [] => {}
                [ls::STOP] => app.link_scope_end(self.by),
                [ls::START, a, b, c, d, e, f, bars] => {
                    if live.tx.keyed {
                        return o.invalid(txt!("transmitting: no scope while keyed"));
                    }
                    if let Err(why) = app.link_scope_start(self.by, u32::from_le_bytes([a, b, c, d]), u16::from_le_bytes([e, f]), bars) {
                        return o.invalid(why);
                    }
                    if !self.scope.on {
                        self.scope.at = now.wrapping_sub(1000); // the first sweep doesn't wait for the port's gap
                    }
                }
                _ => return Status::BadArg,
            }
            let h = app.link_scope_head(self.by, live);
            self.scope_told(&h, app, live);
            o.put(&h.bytes());
            Status::Ok
        }
    }

    /// This head was sent. A sweep already in was with what came before it: the next one goes.
    fn scope_told(&mut self, h: &Head, app: &App, live: &LiveAll) {
        let sig = fnv(FNV0, &h.bytes());
        if sig != self.scope.sig {
            self.scope = Told { on: h.flags & ls::YOURS != 0, seen: sweep(app, live).map_or(0, |s| s.1), sig, ..self.scope };
        }
    }

    /// The scope's event when one is due (LINK-84.2): the head alone when it changed, or the head and the newest whole
    /// sweep, thinned and paced for the port (LINK-84.3).
    #[inline(never)] // its frame buffer in its own frame, not in `events`
    pub(super) fn scope_event(&mut self, app: &App, live: &LiveAll, now: u32, out: &mut dyn Sink) {
        #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
        {
            let _ = (app, live, now, out);
            return;
        }
        #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
        {
            let (max, gap) = ls::pace(self.by == crate::remote::BY_CABLE, self.fast);
            let h = app.link_scope_head(self.by, live);
            let on = h.flags & ls::YOURS != 0;
            let mut p = [0u8; MAX_PAYLOAD];
            p[0] = ev::SCOPE;
            p[1..1 + ls::HEAD].copy_from_slice(&h.bytes());
            let since = now.wrapping_sub(self.scope.at);
            let changed = fnv(FNV0, &p[1..1 + ls::HEAD]) != self.scope.sig;
            // the count back at 0: the Radio task began again (a new centre, step or bars): not a sweep yet
            let whole = sweep(app, live).filter(|s| {
                if s.1 == 0 && self.scope.seen != 255 {
                    self.scope.seen = 0;
                }
                on && s.2 == 0 && s.1 != self.scope.seen
            });
            if let Some((bars, sweeps, ..)) = whole.filter(|_| since >= gap && !changed) {
                let per = ls::group(h.bars, max);
                p[1 + ls::HEAD..ls::FIXED].copy_from_slice(&[sweeps, per, 0]);
                // two events for 240 bars whole: both or neither, so a sweep never arrives in halves of two
                if out.room() < 3 * MAX_WIRE && h.bars.div_ceil(per) as usize > ls::LEVELS {
                    return;
                }
                let mut first = 0;
                loop {
                    p[ls::FIXED - 1] = first as u8;
                    let n = ls::levels(bars, per, first, &mut p[ls::FIXED..]);
                    if n == 0 {
                        break;
                    }
                    if !self.emit(&p[..ls::FIXED + n], out) {
                        return; // no room: this sweep, or the next, at the next look
                    }
                    first += n;
                }
                (self.scope.seen, self.scope.at) = (sweeps, now);
            } else if changed && (since >= gap / 4 || !on) && self.emit(&p[..1 + ls::HEAD], out) {
                self.scope_told(&h, app, live);
                self.scope.at = now;
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/scope.rs"]
mod tests;
