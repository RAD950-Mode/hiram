//! Bugs found reading files drawn at random (Dec 29, 2026): a picture
//! heard while another was about to be sent, one starting as SSTV closes, the active slot changed under a tool.

use super::*;
use crate::screens::nav::Dest;
#[cfg(not(feature = "flavour-hiram"))]
use crate::sstv::VIEW_CARD;
use ferrite_core::sstv::Event;
#[cfg(not(feature = "flavour-hiram"))]
use ferrite_core::sstv::TEST_CARD;

/// Hiram has satellite SSTV reception but no standalone SSTV tool.
#[cfg(feature = "flavour-hiram")]
#[test]
fn hiram_rejects_standalone_sstv_without_changing_the_receiver() {
    let mut t = T::new();
    let screen = t.app.screen();
    let watch = t.app.watch_mask();
    t.cmds();
    t.open(Dest::Sstv);
    assert_eq!(t.app.screen(), screen);
    assert!(t.app.toast.is_some_and(|v| v.body.as_bytes() == b"Not in this build"));
    assert!(!t.app.sstv_wanted() && t.app.sstv.send.is_none());
    assert_eq!(t.app.watch_mask(), watch);
    assert!(!t.cmds().iter().any(|cmd| matches!(cmd, RadioCmd::Watch(_) | RadioCmd::TransmitData { on: true, .. })));
}

/// SSTV-5: the Send page is open on the test card when a picture's header is heard: OK sends the test card, the
/// picture that was shown. (The view moved to the slot being received: its erased rows went on the air.)
#[cfg(not(feature = "flavour-hiram"))]
#[test]
fn a_picture_heard_on_the_send_page_isnt_sent() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    t.app.sstv_prepare(&store());
    assert_eq!(t.app.sstv.view, VIEW_CARD);
    t.tap(Key::Menu);
    t.app.sstv_event(Event::Start(8), &store());
    assert_eq!(t.app.sstv.view, VIEW_CARD, "the picture picked stays");
    t.tap(Key::Menu);
    assert_eq!(t.app.sstv.send.map(|s| s.src), Some(TEST_CARD));
    // keying up, a header doesn't change the picture shown either
    t.app.sstv_event(Event::Start(8), &store());
    assert_eq!(t.app.sstv.view, VIEW_CARD);
}

/// SSTV-3: BACK from the Send page shows the picture that began meanwhile.
#[cfg(not(feature = "flavour-hiram"))]
#[test]
fn back_from_send_shows_the_picture_coming_in() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    t.app.sstv_prepare(&store());
    t.tap(Key::Menu);
    t.app.sstv_event(Event::Start(8), &store());
    t.tap(Key::Exit);
    assert_eq!(t.app.sstv.view, t.app.sstv.rx.unwrap().slot);
}

/// SSTV-1, SSTV-2.6: a picture's start still in the DSP task's queue as the screen closes is dropped. (It held the
/// active slot's squelch open with no decoder left to end it: noise on home until SSTV was opened and closed again.)
#[test]
fn a_start_after_closing_holds_no_squelch() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    t.app.sstv_prepare(&store());
    t.tap(Key::Exit);
    t.app.sstv_sat_tick(&store());
    assert!(!t.app.sstv_wanted());
    t.cmds();
    t.app.sstv_event(Event::Start(8), &store());
    let c = t.cmds();
    assert!(!c.iter().any(|c| matches!(c, RadioCmd::Monitor { on: true, .. })), "{c:?}");
    assert!(t.app.sstv.rx.is_none() && t.app.sstv.held == 0);
}

/// Slot `s` made the active one by the link, CAT or the terminal.
fn link_active(t: &mut T, s: u8) {
    t.app.slot_apply(s, &crate::slotctl::SlotChange { active: true, ..Default::default() }, &store()).unwrap();
}

/// SAT-25 (LINK-68): the link makes another slot active under the satellite screen: the downlink stays open (the
/// Radio task reads the latch of the active slot), and leaving takes it off that slot.
#[test]
fn the_downlink_stays_open_when_the_active_slot_changes() {
    let mut t = T::new();
    t.open(Dest::Satellites);
    assert_eq!(t.app.monitor, 1);
    t.cmds();
    link_active(&mut t, 1);
    let c = t.cmds();
    assert!(c.contains(&RadioCmd::Monitor { slot: 0, on: false }) && c.contains(&RadioCmd::Monitor { slot: 1, on: true }), "{c:?}");
    t.app.go_home();
    assert!(t.cmds().contains(&RadioCmd::Monitor { slot: 1, on: false }));
    assert_eq!(t.app.monitor, 0, "home isn't left open");
}

/// SSTV-1 (LINK-68): the link makes another slot active under the SSTV screen: the watch is that slot alone. (The
/// Radio task was left watching the slot before, and hopping to it cuts a picture.)
#[cfg(not(feature = "flavour-hiram"))]
#[test]
fn sstv_listens_on_the_new_active_slot_alone() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    t.cmds();
    link_active(&mut t, 1);
    assert!(t.cmds().contains(&RadioCmd::Watch(0b010)));
}

/// SSTV-5: the picture picked was written over while the Send page was open: OK says so and sends nothing. (It keyed
/// up and sent an erased slot.)
#[test]
fn a_picture_gone_from_the_send_page_isnt_sent() {
    let mut t = T::new();
    t.open(Dest::Sstv);
    t.app.sstv_prepare(&store());
    t.app.sstv.view = ferrite_core::sstv::FIRST_RX; // an empty slot in this store
    t.app.screen = Screen::Sstv(crate::screens::sstv::Sstv { send: Some(0) });
    t.tap(Key::Menu);
    assert!(t.app.sstv.send.is_none(), "nothing goes out");
    assert!(t.app.toast.is_some_and(|x| x.head.as_bytes() == b"Nothing to send"));
}
