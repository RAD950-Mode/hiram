//! CAT control's tie to the App (LINK-81; the protocol is `ferrite_core::cat`): the RM-08's USB serial port reads
//! and sets slots A and B through the same calls the link's `SLOT` request makes (`App::slot_state`,
//! `App::slot_apply`: the keypad's rules, so a refusal there is a `?;` here). Nothing here can transmit: the
//! protocol refuses every transmit command, and no call below keys anything.

use crate::chan::ChannelStore;
use crate::slotctl::SlotChange;
use crate::App;
use ferrite_core::cat::{self, Rig, MD_AM, MD_FM};
use ferrite_core::msg::LiveAll;

/// The App as the protocol's radio, for one command's turn.
pub struct AppRig<'a, S: ChannelStore> {
    pub app: &'a mut App,
    pub st: &'a S,
    pub live: &'a LiveAll,
}

/// Ferrite's modes (CHAN-23: FM 0, NFM 1, AM 2, WFM 6, NAM 7) as Kenwood's digit.
fn md(mode: u8) -> u8 {
    if matches!(mode, 2 | 7) {
        MD_AM
    } else {
        MD_FM
    }
}

impl<S: ChannelStore> AppRig<'_, S> {
    fn apply(&mut self, vfo: u8, c: SlotChange) -> bool {
        self.app.slot_apply(vfo.min(1), &c, self.st).is_ok()
    }
}

impl<S: ChannelStore> Rig for AppRig<'_, S> {
    fn freq(&self, vfo: u8) -> u32 {
        self.app.slot_state(vfo.min(1)).freq.saturating_mul(10)
    }
    fn set_freq(&mut self, vfo: u8, hz: u32) -> bool {
        self.apply(vfo, SlotChange { freq: Some(hz / 10), vfo: true, ..Default::default() })
    }
    fn mode(&self, vfo: u8) -> u8 {
        md(self.app.slot_state(vfo.min(1)).mode)
    }
    fn set_mode(&mut self, vfo: u8, want: u8) -> bool {
        if self.mode(vfo) == want {
            return true; // FM asked of NFM or WFM, AM of NAM: as it is
        }
        let mode = if want == MD_AM { 2 } else { 0 };
        self.apply(vfo, SlotChange { mode: Some(mode), ..Default::default() })
    }
    fn active(&self) -> u8 {
        self.app.slot_state(1).active as u8
    }
    fn set_active(&mut self, vfo: u8) -> bool {
        self.apply(vfo, SlotChange { active: true, ..Default::default() })
    }
    fn smeter(&self) -> u8 {
        cat::smeter(self.live.slots[self.active() as usize].rssi)
    }
    fn squelch(&self) -> u8 {
        (self.app.sq_level(self.active()).min(9) as u32 * 255 / 9) as u8
    }
}

/// The port's bytes through the protocol; each answer to `out`. Changes made go through the App, which saves and
/// sends them as for any other.
pub fn feed<S: ChannelStore>(cat: &mut cat::Cat, app: &mut App, st: &S, live: &LiveAll, b: u8, out: &mut impl FnMut(&[u8])) {
    cat.feed(b, &mut AppRig { app, st, live }, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::Table;
    use std::{string::String, vec::Vec};

    struct T {
        app: App,
        live: LiveAll,
    }

    impl T {
        fn new() -> Self {
            let mut app = App::new(crate::tests::set(), crate::tests::alert());
            while app.pop_cmd().is_some() {}
            T { app, live: LiveAll::default() }
        }
    }

    fn run(t: &mut T, s: &str) -> String {
        let st = Table { zones: &[], channels: &[] };
        let mut c = cat::Cat::new();
        let mut o = Vec::new();
        for b in s.bytes() {
            feed(&mut c, &mut t.app, &st, &t.live, b, &mut |a| o.extend_from_slice(a));
        }
        String::from_utf8(o).unwrap()
    }

    /// FA/FB set the slot as the link's `SLOT` does (its VFO, the frequency in 10 Hz), FR moves the active slot, MD
    /// sets the mode; reads come back from the App.
    #[test]
    fn sets_and_reads_through_the_app() {
        let mut t = T::new();
        assert_eq!(run(&mut t, "ID;"), "ID019;");
        assert_eq!(run(&mut t, "FA00145520000;FA;"), "FA00145520000;");
        assert_eq!(t.app.slot_state(0).freq, 14_552_000);
        assert_eq!(run(&mut t, "FB00446006250;FB;"), "FB00446006250;");
        assert_eq!(run(&mut t, "FR1;FR;IF;").get(..4), Some("FR1;"));
        assert!(t.app.slot_state(1).active);
        assert_eq!(run(&mut t, "MD5;MD;"), "MD5;");
        assert_eq!(t.app.slot_state(1).mode, 2);
        assert_eq!(run(&mut t, "MD4;MD;"), "MD4;");
        assert_eq!(t.app.slot_state(1).mode, 0);
        // out of every band: the App refuses, nothing changes
        assert_eq!(run(&mut t, "FA00000001000;FA;"), "?;FA00145520000;");
    }

    /// TX through CAT is refused and the radio stays receiving (the App never sees a key).
    #[test]
    fn no_transmit() {
        let mut t = T::new();
        assert_eq!(run(&mut t, "TX;TX1;"), "?;?;");
        assert!(t.app.radio.keyed.is_none());
    }
}
