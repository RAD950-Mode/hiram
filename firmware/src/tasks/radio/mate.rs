//! Dual scan's second chip (SCAN-30, MENU 0 1 6): the active slot's channel scan on both bands at once. What it walks
//! and when is `ferrite_core::scan::dual`; here is what its chip hears and gets.

use super::*;
use ferrite_core::scan::dual::{self, Read};

/// `tuned`'s slot number for the chip a dual scan's mate has: no slot's (the counter's number: never both at once).
pub(super) const MATE_SLOT: u8 = COUNTER_SLOT;

/// The dual scan's chip while both receive paths are on.
#[derive(Clone, Copy, Default)]
pub(super) struct Mate {
    /// The chip and the stop it was last tuned to, on the air; None: nothing of the mate's is read.
    air: Option<(u8, Freq10)>,
}

impl Mate {
    pub(super) const fn new() -> Self {
        Mate { air: None }
    }
}

/// What the mate's chip heard this tick.
#[derive(Clone, Copy)]
pub(super) struct Seen {
    pub(super) chip: u8,
    pub(super) read: Read,
    pub(super) rssi: i16,
    /// SQL-13.1: a carrier, apart from level 0's always-open.
    pub(super) carrier: bool,
    pub(super) toned: bool,
}

impl Radio {
    /// SCAN-30.4: whether the second chip can be the active slot's scan's now: both chips there, nothing else using
    /// them, the relay released, and no other slot listened to (`dual::slots_allow`).
    #[inline(never)]
    pub(super) fn mate_allowed(&self) -> bool {
        let a = self.active as usize;
        self.chans.dual_on()
            && self.has(0)
            && self.has(1)
            && self.scans.iter().enumerate().all(|(i, s)| i == a || !s.running())
            && self.swap == 0
            && dual::slots_allow(self.watch_set, self.active, self.user_off, self.aprs_slots | self.keep)
            && !(self.path.relay() || self.path.keyed().is_some() || self.save.asleep())
            && !self.exclusive()
            && self.fm.is_none()
            && self.si.mode().is_none()
    }

    /// When the mate's chip was tuned, while it is read (SCAN-29.1: the tick comes as it settles).
    pub(super) fn mate_settles(&self) -> Option<u32> {
        self.mate.air.map(|(n, _)| self.tuned_at[n as usize])
    }

    /// Something of the dual scan's is on: its chip read, or both receive paths held.
    pub(super) fn mate_on(&self) -> bool {
        self.mate.air.is_some() || self.path.holds(Hold::Dual)
    }

    /// The other chip's receive path off if the dual scan has it (a mode taking the chips, a key-up).
    pub(super) fn mate_drop(&mut self, s: &mut Steps) {
        self.mate.air = None;
        dual::hold(&mut self.path, false, s);
    }

    /// `s` in `tuned` is the mate's (the counter and satellite mode have the same number, but never with a scan).
    pub(super) fn is_mate(&self, s: u8) -> bool {
        #[cfg(not(feature = "flavour-hiram"))]
        let no_cnt = self.counter.is_none();
        #[cfg(feature = "flavour-hiram")]
        let no_cnt = true;
        s == MATE_SLOT && no_cnt && self.sat.is_none()
    }

    /// What the mate's chip receives a stop with: the scanning slot's settings and the stop's own mode, bandwidth and
    /// tone (SCAN-28).
    pub(super) fn mate_rx(&self, f: Freq10) -> SlotRx {
        let (narrow, am, rx_tone) = self.mate_look;
        SlotRx { freq: f, narrow, am, rx_tone, ..self.slots[self.active as usize] }
    }

    /// The mate's chip read, as [`Radio::rx_heard`] reads a scanning slot's: the squelch's own decision (SQL-18.7 or
    /// SQL-18), the empty reading (SCAN-29) and the stop's tone (SCAN-20.4).
    #[inline(never)]
    pub(super) fn mate_heard(&mut self, now: u32) -> Option<Seen> {
        let (n, stop) = self.mate.air?;
        let i = n as usize;
        self.tuned[i].filter(|t| t.0 == MATE_SLOT)?;
        let sl = self.mate_rx(stop);
        let regs = self.sq_regs[i];
        let soft = regs.filter(|_| !ferrite_core::softsq::chip_decides() && !sl.am);
        let bk = self.chip(n);
        let (raw, st) = (bk.rssi(), bk.status());
        let noise = if sl.am { 0 } else { bk.noise() };
        if self.sq_key[i] != self.tuned[i] {
            (self.soft_sq[i], self.sq_key[i], self.sq_at[i]) = (Default::default(), self.tuned[i], now);
            (self.chip_sq[i], self.tone_hold[i]) = (Default::default(), Default::default());
        }
        let dt = now.wrapping_sub(self.sq_at[i]).min(1000) as u16;
        self.sq_at[i] = now;
        let carrier = match soft {
            Some(r) => self.soft_sq[i].step(&ferrite_core::softsq::Limits::from_regs(r), raw, noise, true, dt),
            None => {
                let close = ferrite_core::softsq::chip_close_ms(stop);
                self.chip_sq[i].step(st.squelch_open, true, dt, close)
            }
        };
        let open = carrier || sl.sq == 0;
        let settled = now.wrapping_sub(self.tuned_at[i]) >= scan::QUIET_MS;
        let quiet = !open && !sl.am && settled && regs.is_some_and(|r| ferrite_core::softsq::Limits::from_regs(r).quiet(raw, noise));
        let toned = self.tone_hold[i].step(sl.toned(open, &st), open, dt);
        let tone = scan::Tone::of(sl.rx_tone, radio_chip::tone_heard(sl.rx_tone, &st));
        let read = Read { stop, at: self.tuned_at[i], open, tone, quiet };
        Some(Seen { chip: n, read, rssi: raw as i16 / 2 - 160, carrier, toned })
    }

    /// The mate's step (SCAN-30.2), after slot `i`'s own: on a call its chip becomes the slot's as it is, no retune, so
    /// the call isn't cut. The answer is then the scan's.
    #[inline(never)]
    pub(super) fn mate_step(&mut self, i: usize, now: u32, seen: Option<Seen>) -> Option<scan::Out> {
        if i != self.active as usize {
            return None;
        }
        let o = self.chans.mate_tick(i, &mut self.scans[i], now, seen.map(|s| s.read))?;
        let (s, n) = (seen?, seen?.chip as usize);
        let f = s.read.stop;
        let sl = &mut self.slots[i];
        (sl.narrow, sl.am, sl.rx_tone) = self.mate_look;
        sl.freq = f;
        self.tuned[n] = Some((i as u8, sl.rx_freq()));
        self.sq_key[n] = self.tuned[n];
        self.carrier = self.carrier & !(1 << i) | (s.carrier as u8) << i;
        (self.live.slots[i].rssi, self.live.slots[i].rssi_raw) = (s.rssi, s.rssi);
        self.watcher.moved(now, n as u8, i as u8);
        self.mate.air = None;
        Some(o)
    }

    /// After the hop chose `path`: the chip the mate has, and what to tune it to (None: left as it is).
    #[inline(never)]
    pub(super) fn mate_lend(&mut self, path: Option<u8>) -> Option<(dual::Lend, Option<(u8, Freq10)>)> {
        let i = self.active as usize;
        let l = self.chans.lend(i, &self.scans[i], path)?;
        let want = match l.tune {
            Some((f, look)) => {
                let rx = self.scan_own.at_stop(i, look)?;
                if self.mate_look != rx {
                    // the same frequency with another tone or mode is a new tune
                    self.mate_look = rx;
                    self.retune(MATE_SLOT);
                }
                Some((MATE_SLOT, self.mate_rx(f).rx_freq()))
            }
            None => self.tuned[l.chip as usize].filter(|t| t.0 == MATE_SLOT),
        };
        Some((l, want))
    }

    /// Both receive paths on while the mate has its chip, else one (SAFE-24). A chip just given its path starts its
    /// stop's listen and its squelch afresh.
    pub(super) async fn mate_air(&mut self, now: u32, l: Option<dual::Lend>) {
        let on = l.filter(|l| self.tuned[l.chip as usize].is_some_and(|t| t.0 == MATE_SLOT));
        let mut s = Steps::default();
        let both = dual::hold(&mut self.path, on.is_some(), &mut s);
        self.run(&s).await;
        let was = self.mate.air;
        self.mate.air = match on.filter(|_| both) {
            // a stop still awaited: the chip is on the one before, whose readings count for nothing
            Some(l) => l.tune.map(|t| t.0).or(was.map(|w| w.1)).map(|f| (l.chip, f)),
            None => None,
        };
        if let (Some((n, _)), None) = (self.mate.air, was) {
            self.sq_key[n as usize] = None;
            let at = &mut self.tuned_at[n as usize];
            if now.wrapping_sub(*at) as i32 > 0 {
                *at = now_ms() as u32;
            }
        }
    }
}
