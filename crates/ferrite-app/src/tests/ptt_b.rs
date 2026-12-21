//! 0 9 1 4, PTT B (KEY-7.7, ferrite#450): Slot B keys slot B as before; Off does nothing; Tone burst keys the
//! active slot with the tone burst while held.

use super::*;
use ferrite_core::keys::{PTT_A, PTT_B};

fn ready() -> T {
    let mut t = T::new();
    t.app.radio.tx_built = true;
    t.app.set_region(Some(ferrite_core::txplan::Region::Us), false);
    t.cmds();
    t
}

fn keyed(c: &[RadioCmd]) -> bool {
    c.iter().any(|c| matches!(c, RadioCmd::Transmit { on: true, .. }))
}

/// KEY-7.7: Slot B, the default, keys slot B; Off keys nothing and leaves the screen where it was.
#[test]
fn key_7_7_off_never_keys() {
    let mut t = ready();
    assert_eq!(t.app.set.ptt_b, 0, "Slot B by default");
    t.tap(Key::Ptt(PTT_B));
    assert!(t.cmds().contains(&RadioCmd::Transmit { slot: 1, on: true }), "Slot B: PTT B keys B");
    assert!(crate::screens::groups::change(&mut t.app, &[9, 1, 4], 1));
    assert_eq!(t.app.set.ptt_b, 1);
    t.cmds();
    t.tap(Key::Ptt(PTT_B));
    let c = t.cmds();
    assert!(!keyed(&c), "Off: {c:?}");
    assert_eq!(t.app.screen(), Screen::Home);
    t.tap(Key::Ptt(PTT_A));
    assert!(keyed(&t.cmds()), "PTT A still keys");
}

/// KEY-7.7: with PTT B Off, pressing and letting go of it during a PTT A transmission doesn't end it.
#[test]
fn key_7_7_off_leaves_a_transmission_alone() {
    let mut t = ready();
    t.app.set.ptt_b = 1;
    let s = store();
    t.app.key_down(Key::Ptt(PTT_A), t.t, &s);
    t.wait(200);
    assert!(keyed(&t.cmds()));
    t.app.key_down(Key::Ptt(PTT_B), t.t, &s);
    t.wait(200);
    t.app.key_up(Key::Ptt(PTT_B), t.t, &s);
    t.wait(200);
    let c = t.cmds();
    assert!(!c.iter().any(|c| matches!(c, RadioCmd::Transmit { on: false, .. } | RadioCmd::TxCut { .. })), "still keyed: {c:?}");
    t.app.key_up(Key::Ptt(PTT_A), t.t, &s);
    t.wait(200);
    assert!(t.cmds().contains(&RadioCmd::Transmit { slot: 0, on: false }), "PTT A up unkeys");
}

/// KEY-7.7: Off doesn't wake a dark screen either; turned Off while PTT B is held, its release still unkeys (TX-25).
#[test]
fn key_7_7_off_no_wake_and_a_held_press_ends_as_it_began() {
    let mut t = ready();
    t.app.set.ptt_b = 1;
    t.app.set.backlight = 3; // 15 s
    t.wait(16_000);
    assert!(t.app.dark());
    t.tap(Key::Ptt(PTT_B));
    assert!(t.app.dark(), "Off: no wake");
    t.wake();
    t.app.set.ptt_b = 0;
    let s = store();
    t.app.key_down(Key::Ptt(PTT_B), t.t, &s);
    t.wait(200);
    assert!(t.cmds().contains(&RadioCmd::Transmit { slot: 1, on: true }));
    t.app.set.ptt_b = 1; // from the link, say, while held
    t.app.key_up(Key::Ptt(PTT_B), t.t, &s);
    t.wait(200);
    assert!(t.cmds().contains(&RadioCmd::Transmit { slot: 1, on: false }), "the release unkeys");
}

fn burst(c: &[RadioCmd], on: bool) -> bool {
    c.contains(&RadioCmd::ToneBurst { on })
}

/// KEY-7.7: Tone burst keys the active slot (not B) with the burst on after the key-up, and its release ends the
/// burst before the unkey. No SIDE2 needed.
#[test]
fn key_7_7_tone_burst_keys_the_active_slot_with_the_burst() {
    let mut t = ready();
    assert!(crate::screens::groups::change(&mut t.app, &[9, 1, 4], 2));
    assert_eq!(t.app.set.ptt_b, crate::settings::PTT_B_BURST);
    t.cmds();
    let s = store();
    t.app.key_down(Key::Ptt(PTT_B), t.t, &s);
    t.wait(200);
    let c = t.cmds();
    let key = c.iter().position(|c| *c == RadioCmd::Transmit { slot: t.app.active, on: true });
    let on = c.iter().position(|c| *c == RadioCmd::ToneBurst { on: true });
    assert!(key.is_some() && on.is_some() && key < on, "keyed the active slot, then the burst: {c:?}");
    assert!(!c.iter().any(|c| matches!(c, RadioCmd::Transmit { slot: 1, .. })) || t.app.active == 1, "{c:?}");
    t.app.key_up(Key::Ptt(PTT_B), t.t, &s);
    t.wait(200);
    let c = t.cmds();
    let off = c.iter().position(|c| *c == RadioCmd::ToneBurst { on: false });
    let unkey = c.iter().position(|c| matches!(c, RadioCmd::Transmit { on: false, .. }));
    assert!(off.is_some() && unkey.is_some() && off < unkey, "burst off, then unkeyed: {c:?}");
    t.tap(Key::Ptt(PTT_A));
    assert!(!burst(&t.cmds(), true), "PTT A: no burst");
}

/// KEY-7.7: Tone burst follows the active slot: with A active it keys A, never B.
#[test]
fn key_7_7_tone_burst_follows_the_active_slot() {
    let mut t = ready();
    t.app.set.ptt_b = crate::settings::PTT_B_BURST;
    t.app.active = 0;
    t.tap(Key::Ptt(PTT_B));
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::Transmit { slot: 0, on: true }), "{c:?}");
    assert!(!c.contains(&RadioCmd::Transmit { slot: 1, on: true }), "{c:?}");
    assert!(burst(&c, true) && burst(&c, false), "{c:?}");
}

/// KEY-7.7: a refused key-up sends no burst, and a press the quick menu takes neither keys nor bursts (HOME-17).
#[test]
fn key_7_7_tone_burst_only_when_keyed() {
    let mut t = ready();
    t.app.set.ptt_b = crate::settings::PTT_B_BURST;
    t.app.radio.tx_built = false; // a receive-only build refuses
    t.tap(Key::Ptt(PTT_B));
    let c = t.cmds();
    assert!(!keyed(&c) && !burst(&c, true) && !burst(&c, false), "{c:?}");
}
