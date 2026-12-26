//! SSTV-5.6 (TX-24.2): PTT while a picture goes out. A Discord report (0.9.9): PTT pressed by mistake during a
//! send went home and keyed; the Radio task refused it (a transmission under way), the Transmit screen answered
//! with an unkey that cut the picture's carrier, and the SSTV screen opened again stayed on "Sending" with BACK dead.

use super::*;
use crate::screens::nav::Dest;
use crate::screens::transmit::{data_unkey, sstv_key, TxRefused};
use ferrite_core::sstv::TEST_CARD;
use ferrite_core::txplan::{Refusal, Region};

/// A radio that transmits, a callsign, the SSTV screen open and the test card going out on A as the UI task sends
/// it (keyed for data, the picture handed over).
fn sending() -> T {
    let mut t = T::new();
    t.app.radio.tx_built = true;
    t.app.set_region(Some(Region::Us), false);
    for &b in b"VE7GPL" {
        t.app.set.callsign.push(b);
    }
    t.open(Dest::Sstv);
    assert!(matches!(t.app.screen(), Screen::Sstv(_)));
    t.app.sstv_send(8, TEST_CARD);
    let send = t.app.sstv.send.expect("a picture to send");
    assert!(sstv_key(&mut t.app, 0, 0), "keyed for data");
    t.app.sstv.send = None;
    t.app.sstv_sending(&send);
    t.live.tx.keyed = true;
    t.wait(200);
    t.cmds();
    t
}

fn transmits(c: &[RadioCmd]) -> bool {
    c.iter().any(|c| matches!(c, RadioCmd::Transmit { .. } | RadioCmd::TxCut { .. } | RadioCmd::TransmitData { on: false, .. }))
}

/// SSTV-5.6: on the SSTV screen PTT does nothing but say so: the screen stays, nothing keys or unkeys, and BACK
/// still stops the picture; once it has ended BACK leaves the screen.
#[test]
fn ptt_while_sending_leaves_the_picture_going() {
    let mut t = sending();
    t.press(Key::PTT, 300);
    assert!(matches!(t.app.screen(), Screen::Sstv(_)), "still on SSTV: {:?}", t.app.screen());
    assert_eq!(t.app.radio.keyed, None);
    let c = t.cmds();
    assert!(!transmits(&c), "PTT neither keys nor unkeys during a picture: {c:?}");
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"Sending SSTV"), "the toast says why");
    let (h, b) = (b"Sending SSTV", b"BACK stops it");
    assert!(ferrite_ui::widgets::toast_fits(h, b, false), "HOME-9: one line");
    // BACK stops it (the UI task's stop), and the picture's end frees the screen
    t.tap(Key::Exit);
    assert!(t.app.sstv.stop, "BACK still stops the picture");
    data_unkey(&mut t.app, 0);
    t.app.sstv_sent(false);
    t.live.tx.keyed = false;
    t.tap(Key::Exit);
    assert_eq!(t.app.screen(), Screen::Home, "BACK leaves once the picture has ended");
}

/// SSTV-5.6, TX-24.2: off the SSTV screen (any PTT path: KEY-7's from any screen, VOX, a remote key-up) a data
/// key-up under way refuses the key-up in the UI, before the Radio task hears of it, so nothing answers it with an
/// unkey that would cut the picture.
#[test]
fn ptt_during_a_data_key_up_is_refused_before_the_radio() {
    let mut t = sending();
    t.app.go_home();
    t.cmds();
    let s = store();
    t.app.key_down(Key::PTT, t.t, &s);
    assert_eq!(t.app.screen(), Screen::TxRefused(TxRefused { why: Refusal::InProgress, slot: 0 }));
    t.app.key_up(Key::PTT, t.t + 300, &s);
    t.wait(300);
    assert_eq!(t.app.radio.keyed, None);
    let c = t.cmds();
    assert!(!transmits(&c), "{c:?}");
    assert!(!c.iter().any(|x| matches!(x, RadioCmd::Beep { .. })), "no refusal beep while DAC1 plays the picture: {c:?}");
    // the picture's end: PTT keys again
    data_unkey(&mut t.app, 0);
    t.app.sstv_sent(true);
    t.live.tx.keyed = false;
    t.tap(Key::Exit);
    t.app.go_home();
    t.app.key_down(Key::PTT, t.t, &s);
    assert!(matches!(t.app.screen(), Screen::Transmit(_)), "{:?}", t.app.screen());
}

/// SSTV-1, KEY-5: hold BACK goes home from the SSTV screen and closes it: the watch comes back and the decoder stops
/// (found by tools/camera.py's walk, Dec 23, 2026: the watch stayed paused until SSTV was opened and left by BACK). A
/// screen over SSTV that goes back to it doesn't close it.
#[test]
fn hold_back_closes_sstv() {
    let mut t = T::new();
    t.app.set_watch(2);
    let watch = t.app.watch_mask();
    t.open(Dest::Sstv);
    t.app.sstv_sat_tick(&store());
    assert!(t.app.sstv_wanted() && t.app.watch_mask() != watch, "SSTV open, the watch paused");
    t.open(Dest::About);
    t.app.sstv_sat_tick(&store());
    assert!(t.app.sstv_wanted(), "About over it: BACK goes back to SSTV");
    t.tap(Key::Exit);
    t.cmds();
    t.press(Key::Exit, 900);
    assert_eq!(t.app.screen(), Screen::Home);
    t.app.sstv_sat_tick(&store());
    assert!(!t.app.sstv_wanted(), "the decoder stops");
    assert_eq!(t.app.watch_mask(), watch, "the watch as it was");
    assert!(t.cmds().iter().any(|c| matches!(c, RadioCmd::Watch(m) if *m == watch)), "and the Radio task told");
}
