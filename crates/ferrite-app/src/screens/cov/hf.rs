//! HF mode (chapter 20a): the SSB patch's load, the modes it brings, typing a frequency, the options page, chip
//! 1's range, and the readback.

use super::*;
use crate::screens::hf::{self, Hf};
use ferrite_core::freq::mhz;
use ferrite_core::msg::ModeLive;

fn hf_live(t: &mut T, loading: u8) {
    let f = t.app.set.hf.freq;
    t.live.mode = ModeLive::Hf { freq: f, rssi: -80, snr: 12, si4732: true, loading };
}

/// The Radio task's patch load after a sideband from AM (HF-19): its progress, then in.
fn patch_in(t: &mut T) {
    hf_live(t, 0);
    t.wait(100);
    hf_live(t, 255);
    t.wait(100);
}

/// HF mode open, with the SSB patch (loaded unless `loading` < 100).
fn open(loading: u8) -> T {
    let mut t = T::ready();
    t.dev.selftest.ssb_patch = true;
    t.draw();
    hf_live(&mut t, loading);
    t.open(Dest::HfMode);
    t.wait(100);
    assert_eq!(t.name(), "HF mode");
    t
}

/// HF-3, HF-19: the SSB patch streams in behind a bar; the knob waits; BACK cancels, one level back.
#[test]
fn patch_loading() {
    let mut t = open(40);
    assert!(matches!(t.screen(), Screen::Hf(Hf { loaded: false, .. })));
    t.shows("Loading SSB patch");
    t.shows("40 %");
    t.reads("hints \"BACK\" \"Cancel\"");
    t.reads("hf");
    let f = t.app.set.hf.freq;
    t.knob(1);
    t.tap(Key::Up);
    assert_eq!(t.app.set.hf.freq, f, "nothing until it has loaded");
    t.tap(Key::Exit);
    assert_eq!(t.screen(), Screen::Home);
}

/// HF-3, HF-19: entering HF in a sideband with the patch shows the load from the first frame (`hf loading=0`),
/// before the Radio task's first report, and through the power-up and the crystal's wait, until the patch is in
/// (on black the tuned screen showed for a second first: the screen waited for the task's progress). The first
/// sideband after AM loads too; entering in AM, and USB, LSB and CW between them, don't. A load the task never
/// reports gives way after a few seconds.
#[test]
fn sideband_entry_loads_from_the_first_frame() {
    let mut t = T::ready();
    t.dev.selftest.ssb_patch = true;
    t.draw();
    (t.app.set.hf.freq, t.app.set.hf.mode) = (707_400, 4); // 7.074 MHz LSB
    t.live.mode = ModeLive::Off; // the Radio task hasn't had the command yet
    t.open(Dest::HfMode);
    t.reads("hf loading=0");
    t.shows("Loading SSB patch");
    hf_live(&mut t, 0); // the task's 0 as the power-up starts
    t.wait(500);
    t.reads("hf loading=0");
    hf_live(&mut t, 84);
    t.wait(100);
    t.reads("hf loading=84");
    hf_live(&mut t, 255); // in
    t.wait(100);
    t.reads("hf freq=7.07400");
    // USB, LSB, CW between them: no load
    t.tap(Key::Side(2)); // CW
    assert_eq!(hf::mode_name(t.app.set.hf.mode), "CW");
    t.wait(100);
    t.reads("hf freq=7.07400");
    // AM, then the first sideband after it loads, the stale "in" from before still reported
    t.tap(Key::Side(2));
    assert_eq!(hf::mode_name(t.app.set.hf.mode), "AM");
    t.wait(100);
    t.reads("hf freq=");
    t.tap(Key::Side(2));
    assert_eq!(hf::mode_name(t.app.set.hf.mode), "USB");
    t.reads("hf loading=0");
    t.wait(3_000);
    t.reads("hf freq="); // never reported: the tuned screen after the wait
    // entering in AM: no load
    t.hold(Key::Exit);
    t.live.mode = ModeLive::Off;
    t.app.set.hf.mode = hf::AM;
    t.open(Dest::HfMode);
    t.reads("hf freq=");
}

/// HF-3, HF-19: the readback taken right after the key that opens HF mode in a sideband (MENU 0 3, then 3), before
/// any tick or draw, already says the load (`hf loading=0`), and keeps saying it while the Radio task's last
/// report is still the previous session's "in" (on black the readback 0.05 s after the key showed the tuned screen
/// with that report's S3); a progress report from before the command (a load left part way) doesn't end it either:
/// only the task's progress seen, then its end.
#[test]
fn sideband_entry_reads_loading_before_any_tick() {
    for stale in [255, 40] {
        let mut t = T::ready();
        t.dev.selftest.ssb_patch = true;
        t.draw();
        (t.app.set.hf.freq, t.app.set.hf.mode) = (707_400, 4); // 7.074 MHz LSB
        t.live.mode = ModeLive::Off;
        t.taps(&[Key::Menu, Key::Digit(0), Key::Digit(3)]);
        hf_live(&mut t, stale); // the task's last word, from before this entry
        t.app.key_down(Key::Digit(3), t.t, &t.s);
        t.app.key_up(Key::Digit(3), t.t + 50, &t.s);
        let u = t.ui();
        assert!(u.contains("screen Hf"), "{u}");
        let want = if stale < 100 { "hf loading=40" } else { "hf loading=0" };
        assert!(u.contains(want), "stale {stale}, before any tick: {u}");
        t.wait(500);
        t.reads(want);
        hf_live(&mut t, 0); // the task's 0 as the power-up starts
        t.wait(1000);
        t.reads("hf loading=0");
        hf_live(&mut t, 255);
        t.wait(100);
        t.reads("hf freq=7.07400");
    }
}

/// HF-20: with the patch, * goes through AM, USB, LSB, CW (FM only from 18 MHz); SSB shows its BFO, steps and
/// filters.
#[test]
fn ssb_modes() {
    let mut t = open(255);
    assert_eq!(t.screen().mockup(), Some("HfMode.png"));
    t.reads("title=\"HF\"");
    t.shows("SI4732");
    t.shows("SNR 12");
    // HF-12 (decision 349): SIDE2 steps the mode, its row shown a moment
    for (m, step) in [("USB", "100 Hz"), ("LSB", "100 Hz"), ("CW", "100 Hz")] {
        t.tap(Key::Side(2));
        if m == "USB" {
            patch_in(&mut t); // HF-19: the first sideband after AM loads the patch
        }
        assert_eq!(hf::mode_name(t.app.set.hf.mode), m);
        t.shows(m);
        t.shows(by_radio!("MODE   SIDE2 next", rm08 = "MODE   P2 next"));
        t.shows(step);
        t.shows("3 kHz");
        t.reads(m);
    }
    t.tap(Key::Side(2));
    assert_eq!(hf::mode_name(t.app.set.hf.mode), "AM", "no FM below 18 MHz");
}

/// VFO-24, HF-12: digits type a frequency in kHz, * puts a point (MHz), * again after a digit past it enters;
/// out of range says so.
#[test]
fn typing_a_frequency() {
    let mut t = open(255);
    for d in [7, 0, 7, 4] {
        t.tap(Key::Digit(d));
    }
    t.shows("Go to 7074 kHz");
    t.reads("hints \"*\" \"Point\" \"OK\" \"Go\" \"BACK\" \"Cancel\"");
    t.tap(Key::Menu);
    assert_eq!(t.app.set.hf.freq, 707_400);
    t.tap(Key::Digit(1));
    t.tap(Key::Digit(4));
    t.tap(Key::Star);
    t.tap(Key::Digit(2));
    t.tap(Key::Digit(5));
    t.shows("Go to 14.25 MHz");
    t.reads("hints \"*/OK\" \"Go\" \"BACK\" \"Cancel\"");
    t.tap(Key::Star);
    assert_eq!(t.app.set.hf.freq, mhz(14) + 25_000);
    t.tap(Key::Digit(9));
    t.tap(Key::Digit(9));
    t.tap(Key::Star);
    t.tap(Key::Menu); // 99. : out of range
    assert_eq!(t.toast(), "HF mode / 0.15 to 64 MHz");
    t.tap(Key::Digit(3));
    t.tap(Key::Left); // cancels
    assert!(matches!(t.screen(), Screen::Hf(Hf { n: 0, .. })));
}

/// HF-14: the options page: step, bandwidth and AGC turn with \u{25c0}\u{25b6} or OK, and the knob moves the selection as
/// \u{25b2}\u{25bc} do (KEY-24.1); the recent list opens with OK and # clears it; 0 is the full menu.
#[test]
fn options_page() {
    let mut t = open(255);
    t.hold(Key::Menu);
    assert!(matches!(t.screen(), Screen::Hf(Hf { menu: true, row: 0, .. })));
    t.shows("Full menu");
    t.reads("hints \"<>\" \"Change\" \"0\" \"Full menu\" \"BACK\" \"Back\"");
    let h0 = t.app.set.hf;
    t.tap(Key::Menu); // the step, one on
    assert_eq!(t.app.set.hf.step, (h0.step + 1) % 4);
    t.tap(Key::Down);
    t.tap(Key::Right);
    assert_eq!(t.app.set.hf.bw, (h0.bw + 1) % 4);
    t.shows("4 kHz");
    t.knob(1); // KEY-24.1: the knob moves to AGC, changing nothing
    assert!(matches!(t.screen(), Screen::Hf(Hf { row: 2, .. })));
    assert_eq!(t.app.set.hf.agc, h0.agc);
    t.tap(Key::Right);
    assert_eq!(t.app.set.hf.agc, (h0.agc + 1) % (crate::settings::AGC_MAX + 1));
    t.knob(-1);
    assert!(matches!(t.screen(), Screen::Hf(Hf { row: 1, .. })));
    t.knob(1);
    t.tap(Key::Up);
    t.tap(Key::Up);
    t.tap(Key::Up); // wraps to the recent list
    assert!(matches!(t.screen(), Screen::Hf(Hf { row: 3, .. })));
    t.tap(Key::Right); // nothing to turn
    t.app.set.hf.recent[0] = 707_400 | 3 << 28;
    t.tap(Key::Hash);
    assert!(matches!(t.screen(), Screen::Confirm(_)), "HF-28.1: asked first");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Recent list / cleared");
    assert!(hf::recent(&t.app.set.hf).next().is_none());
    t.tap(Key::Menu);
    assert_eq!(t.name(), Dest::HfRecent.name());
    t.tap(Key::Exit);
    t.hold(Key::Menu);
    t.tap(Key::Digit(0));
    assert_eq!(t.name(), Dest::Advanced.name());
}

/// HF-9, HF-10: from 18 MHz in FM, chip 1 receives: its tag, an S-meter; PTT transmits there; the bandwidth is
/// wide or narrow.
#[test]
fn chip1_range() {
    let mut t = open(255);
    t.app.set.hf.freq = mhz(29) + 60_000;
    t.app.set.hf.mode = hf::FM;
    t.app.set.hf.bw = 0;
    t.wait(100);
    t.shows("chip 1"); // on the step line (HF-15, decision 349)
    t.shows("Wide");
    t.reads("CHIP 1");
    t.hold(Key::Menu);
    t.tap(Key::Down);
    t.tap(Key::Right);
    t.tap(Key::Right); // two bandwidths: back to wide
    assert_eq!(t.app.set.hf.bw, 0);
}

/// HF-10.1 (decision 446): on 15 m, SIDE2 reaches USB on the SI4732 past 18 MHz; going into it says it's an
/// experiment, and the receiver shows as one; PTT refuses there (receive only); past 30 MHz USB isn't offered.
#[test]
fn ssb_past_18_mhz_is_the_si4732_experiment() {
    let mut t = open(255);
    t.app.set.hf.freq = 2_107_400;
    t.app.set.hf.mode = hf::AM;
    t.wait(100);
    t.reads("CHIP 1");
    for _ in 0..4 {
        if t.app.set.hf.mode == hf::USB {
            break;
        }
        t.tap(Key::Side(2));
    }
    assert_eq!(t.app.set.hf.mode, hf::USB, "SIDE2 offers USB on 15 m");
    assert_eq!(t.toast(), "Experimental / please report");
    patch_in(&mut t); // HF-19: the SI4732 in a sideband after chip 1
    t.shows("SI4732 exp");
    t.reads("SI4732 EXP");
    // 1 MHz steps up (SIDE2 held, the knob) to 30 MHz: USB drops to FM on standard Ferrite, or stays USB via BK-BFO on Hiram
    t.app.key_down(Key::Side(2), t.t, &t.s);
    t.knob(9);
    t.app.key_up(Key::Side(2), t.t, &t.s);
    assert!(t.app.set.hf.freq >= mhz(30));
    #[cfg(not(feature = "flavour-hiram"))]
    {
        assert_eq!(t.app.set.hf.mode, hf::FM);
        t.wait(100);
        t.reads("CHIP 1");
    }
    #[cfg(feature = "flavour-hiram")]
    {
        assert_eq!(t.app.set.hf.mode, hf::USB);
        t.wait(100);
        t.reads("BK-BFO");
    }
}

/// NAV-3: SIDE2 held, the knob steps 1 MHz in HF mode too.
#[test]
fn side2_knob_big_step() {
    let mut t = open(255);
    let f = t.app.set.hf.freq;
    t.app.key_down(Key::Side(2), t.t, &t.s);
    t.knob(1);
    t.app.key_up(Key::Side(2), t.t, &t.s);
    assert_eq!(t.app.set.hf.freq, f + 100_000);
}

/// HF-32: hold SIDE1 outside any band in USB goes to the amateur band below.
#[test]
fn band_down_from_outside_the_bands() {
    let mut t = open(255);
    t.tap(Key::Side(2)); // USB
    t.app.set.hf.freq = mhz(16);
    t.hold(Key::Side(1));
    assert_eq!(t.app.set.hf.freq, 1_407_400, "20 m's start");
}

/// CHAN-26: an HF channel recalled while in HF mode tunes there and says so.
#[test]
fn recall_in_hf_mode() {
    let mut t = open(255);
    let c = crate::chan::channel(40, 0, 707_400, "FT8 40", crate::slot::DEFAULT_CFG);
    hf::recall(&mut t.app, &c);
    assert_eq!(t.app.set.hf.freq, 707_400);
    assert_eq!(t.name(), "HF mode");
    assert!(t.toast().starts_with("HF mode / "), "{}", t.toast());
}

/// SAFE-22.1 (decision 510, ferrite#94): the relay guard refused a switch: the screen says so, once per refusal,
/// and nothing is sent again on its own.
#[test]
fn relay_guard_says_why() {
    let mut t = open(255);
    t.cmds();
    t.live.relay_held = t.live.relay_held.wrapping_add(1);
    t.wait(100);
    assert_eq!(t.toast(), by_radio!("Relay / wait a moment, then retune", rm08 = "Relay / wait, then retune"));
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Hf { .. })), "no retune of its own");
    t.wait(4000);
    assert_ne!(t.toast(), by_radio!("Relay / wait a moment, then retune", rm08 = "Relay / wait, then retune"), "shown once");
}

/// HF-3, HF-19: every entry on a sideband shows the load from the first readback, before any tick or draw: enter
/// in LSB, the load, leave (hold BACK, as the link presses it), enter again in LSB. On black (bbf98b6) the second
/// entry's first readback showed the tuned screen while the Radio task streamed the patch.
#[test]
fn sideband_reentry_reads_loading_before_any_tick() {
    use crate::remote::Press;
    let mut t = T::ready();
    t.dev.selftest.ssb_patch = true;
    t.draw();
    (t.app.set.hf.freq, t.app.set.hf.mode) = (710_000, 4); // 7.1 MHz LSB
    for round in 0..3 {
        t.live.mode = ModeLive::Off;
        t.taps(&[Key::Menu, Key::Digit(0), Key::Digit(3)]);
        t.app.key_down(Key::Digit(3), t.t, &t.s);
        t.app.key_up(Key::Digit(3), t.t + 50, &t.s);
        let u = t.ui();
        assert!(u.contains("hf loading=0"), "entry {round}, before any tick: {u}");
        patch_in(&mut t);
        t.wait(500);
        t.reads("hf freq=7.10000");
        t.app.remote_press(9, Press::Long, 1, t.t, &t.s).unwrap(); // hold BACK over the link
        for _ in 0..15 {
            t.t += 100;
            let l = t.live;
            t.app.tick(t.t, &l, &t.s);
        }
        assert_eq!(t.screen(), Screen::Home, "round {round}: home");
        t.draw();
    }
}

/// HF-15: the RM-08's mode badge is whole: its colour runs unbroken over and under the letters (they touched its top).
#[test]
fn badge_letters_inside() {
    if ferrite_ui::panel::W < ferrite_ui::panel::H {
        return; // the RM-08's 16 px badge
    }
    let t = open(100);
    let c = hf::mode_colour(t.app.set.hf.mode);
    let rows = (24..46).map(|y| t.px(y, y + 1, c)).collect::<Vec<_>>();
    let wide = *rows.iter().max().unwrap();
    let full = |y: &usize| rows[*y] == wide;
    let (first, last) = ((0..22).find(|y| rows[*y] > 0).unwrap(), (0..22).rfind(|y| rows[*y] > 0).unwrap());
    // the rounded corners take the first and last rows
    assert!(full(&(first + 1)) && full(&(first + 2)) && full(&(last - 1)), "{rows:?}");
}

/// HF-15: the band strip's edges and parts are written clear of it: nothing cuts its last rows (the 16 px text's
/// background did).
#[test]
fn band_strip_uncut() {
    let mut t = open(100);
    t.app.set.hf.freq = mhz(14) + 10_000;
    hf_live(&mut t, 255);
    t.wait(9_000); // no message over it
    t.shows("data");
    let bg = |t: &T, y| t.px(y, y + 1, ferrite_ui::gfx::BG);
    assert_eq!((bg(&t, 126), bg(&t, 130), bg(&t, 131)), (24, 24, 24), "the strip runs edge to edge");
    // the RM-08's line of held keys starts under the meter's segments
    if ferrite_ui::panel::W > ferrite_ui::panel::H {
        assert_eq!(bg(&t, 161), ferrite_ui::panel::W as usize, "a clear row under the meter");
    }
}

/// HF-12, HF-19: the mode row's box and the SSB patch's have whole borders, with nothing of the band strip's marker
/// left over them; the patch's bar is clear of the line under it.
#[test]
fn boxes_whole() {
    let w = ferrite_ui::panel::W as usize;
    let blue = |t: &T| t.px(121, 122, ferrite_ui::gfx::BLUE);
    let mut t = open(100);
    t.app.set.hf.freq = mhz(14) + 10_000;
    hf_live(&mut t, 255);
    t.wait(9_000);
    t.tap(Key::Side(2));
    t.shows("USB");
    assert!(blue(&t) >= w - 24, "the mode row's top edge: {}", blue(&t));
    assert_eq!(t.px(119, 120, ferrite_ui::gfx::BG), w, "the marker's top gone");
    let t = open(40);
    assert!(matches!(t.screen(), Screen::Hf(Hf { loaded: false, .. })));
    assert!(blue(&t) >= w - 24, "the patch box's top edge: {}", blue(&t));
    if ferrite_ui::panel::W > ferrite_ui::panel::H {
        assert_eq!(t.px(158, 159, ferrite_ui::gfx::SURFACE), w - 18, "a clear row under the bar");
    }
}
