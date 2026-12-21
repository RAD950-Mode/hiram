//! CW heard (DEC-25): which slot the DSP task's CW decoder listens to, and its characters onto that slot's card.

use super::*;
use ferrite_core::msg::{DspCmd, CW_NONE};

impl Radio {
    /// DEC-25: every tick, while 0 4 6 is on (and nothing needs the capture, DEC-25.4: the UI's `cw_wanted`), the
    /// first slot whose squelch is open (the one heard, as the PC's audio, LINK-13.4) goes to the DSP task, which
    /// decodes there: not an AM slot, not while transmitting, not in a mode that has the chips (HF, satellites,
    /// ACARS, the crossband repeater, the scope, the counter, tone search). Its characters go on that slot's text
    /// ([`ferrite_core::cwrx::Track`]), published for the card (30 s, or until a new transmission: DEC-25.1); a text finished 5 s after its last character goes to the UI task
    /// ([`crate::chan::CW_DONE`]), which logs a callsign (DEC-25.3).
    pub(super) fn cw_tick(&mut self, now: u32) {
        #[cfg(feature = "tx")]
        let xb = self.xb.is_some();
        #[cfg(not(feature = "tx"))]
        let xb = false;
        #[cfg(not(feature = "flavour-hiram"))]
        let acars = self.acars.is_some();
        #[cfg(feature = "flavour-hiram")]
        let acars = false;
        let mode = self.hf.is_some() || self.sat.is_some() || acars || xb || self.scope.is_some() || self.counter.is_some() || self.tsearch.is_some();
        let want = if !self.cw_on || mode || self.live.tx.keyed {
            CW_NONE
        } else {
            (0..SLOTS).find(|&s| self.live.slots[s].squelch_open && !self.slots[s].am).map_or(CW_NONE, |s| s as u8)
        };
        if want != self.cw_sent && crate::chan::DSP.try_send(DspCmd::Cw(want)).is_ok() {
            self.cw_sent = want;
            if want != CW_NONE {
                self.cw_last = want; // the characters that come after a stop (the one in progress) are still its
            }
        }
        while let Ok(c) = crate::tasks::dsp::CW_RX.try_receive() {
            if let Some(t) = self.cw.get_mut(self.cw_last as usize) {
                t.char(c, now);
            }
        }
        for s in 0..SLOTS {
            if let (Some(text), _) = self.cw[s].tick(now, self.live.slots[s].squelch_open) {
                let _ = crate::chan::CW_DONE.try_send(ferrite_core::msg::CwDone { slot: s as u8, freq: self.live.slots[s].freq, text });
            }
            self.live.slots[s].cw = self.cw[s].heard;
        }
    }
}
