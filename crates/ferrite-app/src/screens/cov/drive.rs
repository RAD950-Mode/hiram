//! 0 7 3 5, the RM-08's drive view (UI-RULES rule 5's exception): home drawn for driving comes up by itself while
//! the GPS says the car moves and goes when it stops; Always and Never; home's keys unchanged; the RT-950 shows the
//! item greyed and never draws it.

use super::*;

/// Whether this build has the drive view (the `drive-view` feature: the RM-08's), so these tests expect it.
const HAS: bool = cfg!(feature = "drive-view");

pub(crate) fn speed(t: &mut T, kmh: u16) {
    let mut f = Sample::sample_fix().unwrap();
    f.speed_kmh = kmh;
    t.s.fix.set(Some(f));
}

/// Auto: up after 5 s at speed, drawn as the big card (green all over while the active slot receives) with the
/// other slot as a row; home's keys as ever; gone after a minute stopped. Always and Never. HOME-20.1.
#[test]
fn drive_view_comes_and_goes() {
    let land = HAS;
    let mut t = T::new();
    assert_eq!(t.app.set.drive(), crate::drive::AUTO, "Auto by default");
    speed(&mut t, 0);
    t.wait(2000);
    assert!(!t.app.drive_view(), "parked: home's own layout");
    speed(&mut t, 50);
    t.wait(3000);
    assert!(!t.app.drive_view(), "3 s moving: not yet");
    t.wait(2500);
    assert_eq!(t.app.drive_view(), land, "5 s moving: the drive view, on the RM-08 only");
    assert_eq!(t.screen(), Screen::Home, "it is home");
    // home's keys are home's: A·B·C moves the active slot, the drive view stays
    let was = t.app.active;
    t.tap(Key::Slot);
    assert_ne!(t.app.active, was, "the slot key still changes the active slot");
    assert_eq!(t.screen(), Screen::Home);
    assert_eq!(t.app.drive_view(), land);
    // a stop at the lights keeps it; a minute stopped takes it away
    speed(&mut t, 0);
    t.wait(30_000);
    assert_eq!(t.app.drive_view(), land, "30 s stopped: still up");
    t.wait(31_000);
    assert!(!t.app.drive_view(), "a minute stopped: home's own layout again");
    // Always and Never
    t.app.set.set_drive(crate::drive::ALWAYS);
    t.wait(100);
    assert_eq!(t.app.drive_view(), land, "Always: parked too");
    t.app.set.set_drive(crate::drive::NEVER);
    speed(&mut t, 80);
    t.wait(10_000);
    assert!(!t.app.drive_view(), "Never: not even moving");
}

/// HOME-20.3: the RM-08's 0 7 3 5 steps Auto, Always, Never; the RT-950 (no `drive-view`) has no such item.
#[test]
fn drive_view_item() {
    let mut t = T::new();
    if !cfg!(feature = "drive-view") {
        assert_eq!(crate::screens::groups::items(7, 3).len(), 4, "0 7 3 4 is the last");
        return;
    }
    t.open(Dest::Sub(7, 3));
    t.tap(Key::Up); // the list wraps (rule 3): the last item
    t.shows("Drive view");
    t.knob(1);
    assert_eq!(t.app.set.drive(), crate::drive::ALWAYS);
    t.knob(1);
    assert_eq!(t.app.set.drive(), crate::drive::NEVER);
    t.knob(1);
    assert_eq!(t.app.set.drive(), crate::drive::AUTO, "round and round");
    assert!(crate::screens::groups::greyed(&t.app, &[7, 3, 5]).is_none());
}

/// A passenger's way out: front MENU and EXIT held together on home hide the drive view (the hint bar says how) until
/// the car next stops, and bring it back; neither key does its own thing (hold MENU's V/M, hold EXIT's A/B). Parked,
/// or on the RT-950, the two keys are what they always were. HOME-20.2, HOME-21.1, HOME-21.2, HOME-21.3, KEY-27.1.
#[test]
fn menu_and_exit_hide_the_drive_view() {
    let land = HAS;
    let mut t = T::new();
    speed(&mut t, 50);
    t.wait(6000);
    assert_eq!(t.app.drive_view(), land);
    if !land {
        return; // no front keys and no drive view on the RT-950
    }
    assert_eq!(t.app.screen.hints(&t.app).as_slice()[0], ("MENU+EXIT", "Hide"), "the hint bar says how");
    let (slot, ch) = (t.app.active, t.app.slots[t.app.active as usize].on_channel());
    // MENU first, held past its long press would be (V/M) once EXIT joins it, then EXIT
    t.down(Key::FrontMenu, true);
    t.down(Key::FrontExit, true);
    t.wait(1500);
    t.down(Key::FrontExit, false);
    t.down(Key::FrontMenu, false);
    t.wait(100);
    assert!(!t.app.drive_view(), "hidden: home's own layout while moving");
    assert_eq!(t.app.screen.hints(&t.app).as_slice()[0], ("Hold ABC", "Edit"), "home's own hints");
    assert_eq!(t.screen(), Screen::Home, "no menu opened");
    assert_eq!((t.app.active, t.app.slots[t.app.active as usize].on_channel()), (slot, ch), "no A/B, no V/M");
    assert_eq!(t.app.toast.map(|x| x.head), Some(crate::Buf::from(b"Drive view hidden")), "a toast says so");
    // a stop at the lights keeps it hidden; the other order brings it back
    speed(&mut t, 0);
    t.wait(30_000);
    assert!(!t.app.drive_view(), "30 s stopped: still hidden");
    speed(&mut t, 50);
    t.wait(2000);
    t.down(Key::FrontExit, true);
    t.down(Key::FrontMenu, true);
    t.down(Key::FrontMenu, false);
    t.down(Key::FrontExit, false);
    assert!(t.app.drive_view(), "EXIT then MENU: back");
    assert_eq!(t.app.screen.hints(&t.app).as_slice()[0].0, "MENU+EXIT");
    assert_eq!(t.screen(), Screen::Home);
    // hidden again, then a minute stopped ends the hide: the next drive brings it up by itself
    t.down(Key::FrontMenu, true);
    t.down(Key::FrontExit, true);
    t.down(Key::FrontExit, false);
    t.down(Key::FrontMenu, false);
    assert!(!t.app.drive_view());
    speed(&mut t, 0);
    t.wait(61_000);
    speed(&mut t, 50);
    t.wait(6000);
    assert!(t.app.drive_view(), "the next drive: up again");
    // parked under Auto the two keys together change nothing; MENU alone is home's own (OK: Quick)
    speed(&mut t, 0);
    t.wait(61_000);
    t.tap(Key::FrontExit); // the screen went dark meanwhile: a key wakes it first, as ever
    t.down(Key::FrontExit, true);
    t.down(Key::FrontMenu, true);
    t.down(Key::FrontMenu, false);
    t.down(Key::FrontExit, false);
    assert!(!t.app.drive_view() && !t.app.drive.hidden(), "parked: nothing to hide");
    t.tap(Key::FrontMenu);
    assert!(matches!(t.screen(), Screen::Quick(_)), "MENU as ever");
}
