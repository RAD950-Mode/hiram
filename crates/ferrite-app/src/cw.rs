//! CW heard (DEC-25): whether the CW decoder may run, and a callsign it heard into the event log.

use crate::data::{Event, Src};
use crate::App;
use ferrite_core::msg::CwDone;
use ferrite_ui::text::Buf;

/// DEC-25.3: the same callsign on the same frequency is logged once in this long (s): a repeater IDs every 10
/// minutes or so.
pub const RELOG_S: u32 = 30 * 60;

impl App {
    /// DEC-25, DEC-25.4: the CW decoder wanted: 0 4 6 on, not in Low Power Mode, and nothing else needs the one
    /// audio capture: the APRS decoder (APRS mode, KISS, an APRS channel, a satellite's APRS) or Pager mode.
    pub fn cw_wanted(&self) -> bool {
        self.set.cw_rx && !self.low_power() && !self.aprs_decoding() && self.aprs_holder() != Some(crate::aprs::Holder::Pager)
    }

    /// DEC-25.3: a slot's CW text once finished (5 s after its last character): the event log record to keep when
    /// it holds a callsign (the callsign as the record's name, the text heard as its text), stored read (no toast, no
    /// inbox count: the card showed it). None for no callsign, or the same one on the same frequency within
    /// [`RELOG_S`].
    pub fn cw_done(&mut self, d: &CwDone) -> Option<Event> {
        let text = d.text.text();
        let call = ferrite_core::cwrx::callsign(text.as_bytes())?;
        let now = self.now / 1000;
        // FNV-1a over the callsign, then the frequency: 8 bytes of RAM, not the text's 13
        let h = call.iter().chain(&d.freq.to_le_bytes()).fold(0x811C_9DC5u32, |h, &b| (h ^ b as u32).wrapping_mul(0x0100_0193));
        let (last, at) = self.cw_logged;
        if last == h && at != 0 && now.wrapping_sub(at) < RELOG_S {
            return None;
        }
        self.cw_logged = (h, now.max(1));
        Some(Event { part: 0, src: Src::Cw, ago_s: 0, freq: d.freq, slot: d.slot, unread: false, id: 0, x: 0, y: 0, pos: None, name: Buf::from(call), text: Buf::from(text.as_bytes()) })
    }
}

#[cfg(test)]
mod tests {
    use crate::App;
    use ferrite_core::cwrx::Heard;
    use ferrite_core::msg::CwDone;

    fn app() -> App {
        App::new(crate::tests::set(), crate::tests::alert())
    }

    fn done(text: &[u8], freq: u32) -> CwDone {
        let mut h = Heard::NONE;
        text.iter().for_each(|&c| h.push(c));
        CwDone { slot: 1, freq, text: h }
    }

    /// DEC-25 (0 4 6): off by default; on, it is wanted, never in Low Power Mode.
    #[test]
    fn dec_25_off_by_default() {
        let mut a = app();
        assert!(!a.settings().cw_rx && !a.cw_wanted(), "off by default");
        a.set.cw_rx = true;
        assert!(a.cw_wanted());
        a.set_lpm_mode(1); // Low Power Mode On (PWR-24; the RM-08 has none)
        assert_eq!(a.cw_wanted(), ferrite_core::model::NO_LPM, "never in Low Power Mode");
    }

    /// DEC-25 (0 4 6): the menu item flips it, and it is saved with the settings (a flag bit: a record from before
    /// reads Off).
    #[test]
    fn dec_25_menu_0_4_6_and_saved() {
        use crate::persist::{Count, Persist, SliceSource};
        struct V(std::vec::Vec<u8>);
        impl crate::persist::Sink for V {
            fn put(&mut self, b: &[u8]) {
                self.0.extend_from_slice(b);
            }
        }
        let mut a = app();
        crate::screens::groups::change(&mut a, &[4, 6], 1);
        assert!(a.set.cw_rx, "0 4 6 on");
        let mut v = V(std::vec::Vec::new());
        a.set.save(&mut v);
        let mut b = crate::settings::Settings::DEFAULT;
        b.load(&mut SliceSource(&v.0));
        assert!(b.cw_rx, "saved and loaded");
        let mut n = Count(0);
        crate::settings::Settings::DEFAULT.save(&mut n);
        assert_eq!(n.0, v.0.len(), "no new byte: a bit in the flag byte");
        crate::screens::groups::change(&mut a, &[4, 6], 1);
        assert!(!a.set.cw_rx, "and off again");
    }

    /// DEC-25.4: CW yields the one audio capture to APRS mode, KISS and Pager mode.
    #[test]
    fn dec_25_4_yields_to_aprs_kiss_and_pager() {
        let mut a = app();
        a.set.cw_rx = true;
        assert!(a.cw_wanted());
        a.set_aprs_select(2); // APRS mode On
        assert!(!a.cw_wanted(), "APRS mode");
        a.set_aprs_select(0);
        assert!(a.cw_wanted());
        a.set.kiss_port = 1; // KISS on the cable
        assert!(!a.cw_wanted(), "KISS");
        a.set.kiss_port = 0;
        a.set_pager(true);
        assert!(!a.cw_wanted(), "Pager mode");
        a.set_pager(false);
        assert!(a.cw_wanted(), "back when they're off");
    }

    /// DEC-25.3: a callsign heard goes to the event log (the callsign, the text, the slot and frequency), read; text
    /// with no callsign doesn't; the same callsign on the same frequency again within RELOG_S doesn't either.
    #[test]
    fn dec_25_3_a_callsign_is_logged() {
        let mut a = app();
        let e = a.cw_done(&done(b"DE PI3UTR", 43_085_000)).expect("a record");
        assert_eq!(e.src, crate::data::Src::Cw);
        assert_eq!((e.name.as_bytes(), e.text.as_bytes()), (&b"PI3UTR"[..], &b"DE PI3UTR"[..]));
        assert_eq!((e.slot, e.freq, e.unread), (1, 43_085_000, false));
        assert!(a.cw_done(&done(b"EEE TT", 43_085_000)).is_none(), "no callsign");
        a.now += 60_000;
        assert!(a.cw_done(&done(b"PI3UTR", 43_085_000)).is_none(), "the same ID again a minute later");
        assert!(a.cw_done(&done(b"PI3UTR", 14_575_000)).is_some(), "on another frequency");
        assert!(a.cw_done(&done(b"PI2NOS", 14_575_000)).is_some(), "another callsign");
        a.now += super::RELOG_S * 1000;
        assert!(a.cw_done(&done(b"PI2NOS", 14_575_000)).is_some(), "after RELOG_S");
    }
}
