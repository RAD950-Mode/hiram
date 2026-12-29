//! The boot picture (BOOT-20) from power-on, through the simulator: how long it stays, what takes it away, and the
//! radio running under it.

mod common;

use common::{Radio, FRAME};
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;
use ferrite_core::{bootpic, part};
use ferrite_sim::simcore::{Event, SimCore, Stored};
use ferrite_app::chan::ChannelStore;
use ferrite_app::data::DataWrite;
use ferrite_ui::panel::{H, W};

const RED: u16 = 0xF800;

/// The sample radio switched off with 0 7 3 3 at Picture, 0 7 3 4 at `time`, `more` set too, and a red picture in its
/// flash; switched on again, up to the first frame with the picture on it.
fn on(time: u8, more: impl Fn(&mut ferrite_app::settings::Settings)) -> Radio {
    let mut r = Radio::new();
    let s = r.sim.app_mut().settings_mut();
    (s.boot_card, s.picture_time) = (ferrite_app::settings::BOOT_PICTURE, time);
    more(s);
    r.sim.flush();
    let mut body = bootpic::head(W as u16, H as u16).to_vec();
    body.extend((0..W * H).flat_map(|_| RED.to_le_bytes()));
    let at = ferrite_core::layout::BOOT_PICTURE.start;
    let mut img = part::header(&bootpic::KIND, "", &body).to_vec();
    img.extend(body);
    let mut sim = SimCore::with_flash(1, false, Stored::Image(r.sim.flash_image()));
    sim.set_clock(1_791_400_000);
    sim.log_cmds(true);
    let mut r = Radio { sim, t: 0, rec: None };
    // (the simulator's flash image leaves the pictures out: written again while the logo screen shows)
    for (i, c) in img.chunks(64).enumerate() {
        let mut bytes = [0u8; 64];
        bytes[..c.len()].copy_from_slice(c);
        assert!(r.sim.store().data().picture_write(DataWrite::Program { addr: at + 64 * i as u32, len: c.len() as u8, bytes }));
    }
    while !red(&mut r) {
        assert!(r.t < 5000, "the picture never came");
        r.wait(FRAME);
    }
    r
}

fn red(r: &mut Radio) -> bool {
    r.sim.screen_rgb().iter().all(|&c| c == 0xFF0000)
}

/// A line typed at the cable's terminal, and what came back.
fn term(r: &mut Radio, line: &str) -> String {
    r.sim.term_take();
    r.sim.term_feed(b"\x1b");
    r.wait(100);
    r.sim.term_feed(format!("\r{line}\r").as_bytes());
    r.wait(200);
    String::from_utf8_lossy(&r.sim.term_take()).into_owned()
}

/// BOOT-20.3: each Picture time: up for all of it, home right after, and the logo screen came first (BOOT-18.3).
#[test]
fn each_time_is_kept() {
    for (i, ms) in [2500, 5000, 10_000].into_iter().enumerate() {
        let mut r = on(i as u8, |s| s.backlight = 1); // the shortest backlight time: the picture holds it lit
        assert!(r.t > 1000, "after the logo screen, not instead of it: {} ms", r.t);
        r.wait(ms - 100);
        assert!(red(&mut r) && !r.sim.dark(), "{ms} ms: still up");
        r.wait(200);
        assert!(!red(&mut r), "{ms} ms: over");
        r.expect_screen("Home");
    }
}

/// BOOT-20.4: any key, the knob too, takes the picture away at once and does nothing else, held or let go; the next
/// press acts.
#[test]
fn an_input_skips_it_and_does_nothing_else() {
    for k in [Key::Menu, Key::Exit, Key::Digit(5), Key::Side(1), Key::Side(2), Key::Star, Key::Hash, Key::Up] {
        for held in [100, 1500] {
            let mut r = on(2, |_| {});
            let before = r.sim.app().slot(0).freq();
            r.down(k);
            r.wait(2 * FRAME);
            assert!(!red(&mut r), "{k:?} skips it");
            r.wait(held);
            r.up(k);
            r.wait(300);
            r.expect_screen("Home");
            assert_eq!(r.sim.app().slot(0).freq(), before, "{k:?}");
            assert!(!r.sim.app().toast_up(), "{k:?} held {held} ms did something");
        }
    }
    let mut r = on(2, |_| {});
    let before = r.sim.app().slot(0).freq();
    r.sim.knob(1);
    r.wait(2 * FRAME);
    assert!(!red(&mut r), "the knob skips it");
    assert_eq!(r.sim.app().slot(0).freq(), before, "and doesn't tune");
    r.press(Key::Menu);
    assert_ne!(r.screen(), "Home", "the next key acts");
}

/// BOOT-20.4 (safety): a PTT, any of the three, skips the picture and doesn't key until it is let go and pressed
/// again; a picture on screen never hides a transmission.
#[test]
fn ptt_skips_it_and_keys_only_when_pressed_again() {
    let keyed = |r: &mut Radio| r.take_cmds().iter().any(|c| matches!(c, RadioCmd::Transmit { on: true, .. }));
    for k in [Key::Ptt(ferrite_core::keys::PTT_A), Key::Ptt(ferrite_core::keys::PTT_B), Key::PTT] {
        let mut r = on(2, |_| {});
        r.take_cmds();
        r.down(k);
        r.wait(1500);
        assert!(!red(&mut r) && !keyed(&mut r), "{k:?} held: no picture, no transmission");
        r.up(k);
        r.wait(300);
        assert!(!keyed(&mut r));
        r.down(k);
        r.wait(300);
        assert!(keyed(&mut r), "{k:?} pressed again keys");
        r.up(k);
        r.wait(300);
    }
}

/// BOOT-20.6: the radio runs under the picture: tuned within a moment of it coming up, the link answering, and an
/// alert takes the screen.
#[test]
fn the_radio_runs_under_it() {
    let mut r = on(2, |_| {});
    r.take_cmds();
    assert!(term(&mut r, "get 0 7 3 4").contains("10 s"), "the link answers");
    term(&mut r, "slot A 146.550");
    let cmds = r.take_cmds();
    assert!(cmds.iter().any(|c| matches!(c, RadioCmd::TuneSlot { slot: 0, .. })), "and tunes the radio: {cmds:?}");
    assert!(red(&mut r), "under the picture");
    assert!(r.sim.readback().contains(" picture=1"), "the readback says so");
    r.event(Event::Alert);
    r.wait(200);
    assert!(!red(&mut r), "an alert isn't hidden");
}

/// BOOT-20.6, BOOT-13: a PIN lies under the picture: skipping it shows the PIN, not home.
#[test]
fn a_pin_comes_after_it() {
    let mut r = on(0, |s| (s.pin, s.pin_len, s.pin_mode) = (1234, 4, 1));
    r.press(Key::Digit(1));
    r.expect_screen("PIN entry");
}

/// BOOT-20.2: set from the terminal, Picture is refused with the reason while none is stored; the time is kept either
/// way, and its menu row says the picture is off.
#[test]
fn the_terminal_refuses_a_picture_that_is_not_there() {
    let mut r = Radio::new();
    let said = term(&mut r, "set 0 7 3 3 Picture");
    assert!(said.contains("no picture stored, send one in Console"), "{said}");
    assert_eq!(r.sim.app().settings().boot_card, 0, "as it was");
    term(&mut r, "set 0 7 3 4 5 s");
    assert_eq!(r.sim.app().settings().picture_time, 1);
    r.menu("0 7 3").press(Key::Down).press(Key::Down).press(Key::Down);
    r.expect_text("Picture time").expect_text("Picture off"); // (Ferrite XL: the reason in the help line)
    let mut r = on(0, |_| {});
    r.wait(3000);
    term(&mut r, "set 0 7 3 3 Logo");
    term(&mut r, "set 0 7 3 3 Picture");
    assert_eq!(r.sim.app().settings().boot_card, ferrite_app::settings::BOOT_PICTURE);
}
