//! 0 8 8 6 to 0 8 8 9, the BK4829's voice filters (SND-15, ferrite#377): on by default; a change tells the Radio
//! task; stored at the record's end. The CTCSS/DCS rule is the chip's (`ferrite_radio::chip`).

use super::*;
use ferrite_core::msg::AudioFilters;

/// SND-15: every filter on by default, as stock; start-up sends them; each change sends all four.
#[test]
fn snd_15_a_change_tells_the_radio() {
    let mut t = T::new();
    t.app.radio.tx_built = true;
    assert_eq!(t.app.set.audio_filters(), AudioFilters::STOCK, "on by default");
    let mut a = App::new(crate::tests::set(), crate::tests::alert());
    let mut start = Vec::new();
    while let Some(c) = a.pop_cmd() {
        start.push(c);
    }
    assert!(start.contains(&RadioCmd::AudioFilters(AudioFilters::STOCK)), "sent at start-up");
    let off = |n: u8| AudioFilters { tx_hpf: n < 1, preemph: n < 2, rx_hpf: n < 3, deemph: n < 4, rx_gate: true };
    for n in 1..=4u8 {
        t.cmds();
        assert!(crate::screens::groups::change(&mut t.app, &[8, 8, 5 + n], 1));
        assert!(t.cmds().contains(&RadioCmd::AudioFilters(off(n))), "0 8 8 {}", 5 + n);
    }
    let mut b = ferrite_ui::text::Buf::<24>::new();
    crate::screens::groups::wired(&t.app, &Device::default(), &[8, 8, 9], &mut b);
    assert_eq!(b.as_bytes(), b"Off");
}

/// SND-16 (decision 583, ferrite#468, ferrite#630): 0 7 5 9, the receive noise gate, is On by default (stock's) and
/// goes to the Radio task with the filters; Off is kept across a save and load at the record's end, and a record from
/// before it reads On.
#[test]
fn snd_16_noise_gate_setting() {
    use crate::persist::{Persist, SliceSource, Sink};
    struct V(Vec<u8>);
    impl Sink for V {
        fn put(&mut self, b: &[u8]) {
            self.0.extend_from_slice(b);
        }
    }
    let mut t = T::new();
    assert!(t.app.set.rx_gate && t.app.set.audio_filters().rx_gate, "On by default");
    t.cmds();
    assert!(crate::screens::groups::change(&mut t.app, &[7, 5, 9], 1));
    assert!(t.cmds().contains(&RadioCmd::AudioFilters(AudioFilters { rx_gate: false, ..AudioFilters::STOCK })), "Off told at once");
    let mut b = ferrite_ui::text::Buf::<24>::new();
    crate::screens::groups::wired(&t.app, &Device::default(), &[7, 5, 9], &mut b);
    assert_eq!(b.as_bytes(), b"Off");
    let mut v = V(Vec::new());
    t.app.set.save(&mut v);
    let mut back = crate::settings::Settings::DEFAULT;
    back.load(&mut SliceSource(&v.0));
    assert!(!back.rx_gate, "kept");
    let mut old = crate::settings::Settings::DEFAULT;
    old.load(&mut SliceSource(&v.0[..v.0.len() - crate::persist::BYTES_0915 - crate::persist::BYTES_0917 - crate::persist::BYTES_0920]));
    assert!(old.rx_gate, "an older record: On");
}
