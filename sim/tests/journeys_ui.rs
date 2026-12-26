//! End-to-end checks of the look and the keys that hold on every screen: the status bar, the hint bar, the
//! screen layout, redraws and key timing (manual chapters 6, 7, 8, 11 and 31). The harness is `common`; a rule
//! counts as covered when its ID is in a test's doc comment.

mod common;

use common::Radio;
use ferrite_core::keys::Key;
use ferrite_sim::simcore::{rgb565_to_rgb, Event, TextItem};
use ferrite_ui::gfx::RED;

/// The text items drawn in the status bar (rows 0-19).
fn bar(r: &mut Radio) -> Vec<TextItem> {
    r.sim.screen_texts().into_iter().filter(|t| t.y1 < ferrite_ui::widgets::SBAR_H).collect()
}

/// Every screen of the jump list in turn (0 = home), from a fresh radio each time.
fn each_screen(mut f: impl FnMut(&mut Radio, &str)) {
    let n = ferrite_app::screens::nav::ALL.len() + 1;
    for i in 0..n {
        let mut r = Radio::new();
        r.sim.jump(i);
        r.wait(400);
        let name = r.screen();
        f(&mut r, name);
    }
}

/// The bar is 20 px tall (the RM-08's 23) and holds device-wide state only: no slot's power, tones, shift or mode
/// (SBAR-1).
#[test]
fn bar_is_device_wide() {
    let mut r = Radio::new();
    for t in r.sim.screen_texts() {
        let sb = ferrite_ui::widgets::SBAR_H;
        assert!(t.y1 < sb || t.y0 >= sb, "{:?} straddles the bar's edge", t.s);
    }
    for t in bar(&mut r) {
        for slot_word in ["LOW", "MID", "HIGH", "FM", "NFM", "AM", "T 100.0", "-600k", "+5M"] {
            assert_ne!(t.s, slot_word, "per-slot state in the bar");
        }
    }
}

/// The clock sits in the middle of the bar, `Z` after it while the zone is UTC, local time without it
/// otherwise; the Status page names the clock's source (SBAR-2, GPS-8).
#[test]
fn bar_clock() {
    let mut r = Radio::new();
    let clock = bar(&mut r).into_iter().find(|t| t.s.contains(':')).expect("a clock");
    assert_eq!(clock.s, "19:06Z", "UTC by default (decision 71)");
    let mid = (clock.x0 + clock.x1) / 2;
    assert!((mid - ferrite_ui::panel::W / 2).abs() <= 3, "centred: {mid}");
    r.sim.app_mut().settings_mut().tz = 9; // UTC-4
    r.wait(1500);
    assert!(bar(&mut r).iter().any(|t| t.s == "15:06"), "local time, no Z: {:?}", bar(&mut r).iter().map(|t| &t.s).collect::<Vec<_>>());
    // (a short screen's Status page shows the Clock row once the selection goes down to it)
    r.run("menu 0 0");
    for _ in 0..20 {
        if r.text().contains("Clock") {
            break;
        }
        r.press(Key::Down);
    }
    r.run("expect text \"Clock\"");
    let src = r.text();
    assert!(src.contains("From GPS") || src.contains("Manual"), "the clock's source on Status:\n{src}");
}

/// Items appear only when they apply and keep their places: turning Bluetooth on doesn't move the clock or the
/// left side (SBAR-4).
#[test]
fn bar_items_keep_their_places() {
    let mut r = Radio::new();
    let before = bar(&mut r);
    r.event(Event::Bluetooth).wait(300);
    let after = bar(&mut r);
    for t in &before {
        assert!(after.iter().any(|a| a.s == t.s && a.x0 == t.x0), "{:?} moved or went when Bluetooth came on", t.s);
    }
}

/// The bar names the screen in 8 characters or fewer, and nothing on home (SBAR-5).
#[test]
fn bar_screen_name() {
    let mut r = Radio::new();
    assert!(bar(&mut r).iter().all(|t| t.x0 > 8 || t.s == "TW" || t.s == "SCN" || t.s == "DW"), "a name on home");
    each_screen(|r, name| {
        if name == "Home" {
            return;
        }
        if let Some(first) = bar(r).into_iter().find(|t| t.x0 == 8) {
            if !first.s.contains(':') {
                assert!(first.s.chars().count() <= 8, "{name}: bar name {:?} longer than 8", first.s);
            }
        }
    });
}

/// One envelope with the count of unread messages to us (INBOX-3.1); the count turns red while an alert waits,
/// and goes when nothing is unread (SBAR-6, INBOX-3, WX-8).
#[test]
fn bar_inbox() {
    let mut r = Radio::new();
    let count = |r: &mut Radio| bar(r).into_iter().find(|t| t.s.chars().all(|c| c.is_ascii_digit()) && t.x0 < 100);
    let c = count(&mut r).expect("the sample has unread messages");
    assert_eq!(c.s, "2", "the sample's one unread message and its one unread page (DEC-22), not its other log entries");
    let red = |r: &mut Radio, t: &TextItem| {
        let px = r.sim.screen_rgb();
        (t.y0..=t.y1).any(|y| (t.x0..=t.x1).any(|x| px[(y * 240 + x) as usize] == rgb565_to_rgb(RED)))
    };
    assert!(!red(&mut r, &c), "not red without an alert");
    r.event(Event::Alert).wait(300);
    r.press(Key::Menu).wait(300); // OK acknowledges the alert screen
    r.home();
    let c = count(&mut r).expect("count after the alert");
    assert_eq!(c.s, "2", "an alert is the log's: the count stays the messages' and pages'");
    assert!(red(&mut r, &c), "red while the alert is unread");
}

/// OK on a Status row opens that row's setting (SBAR-15).
#[test]
fn status_row_opens_its_setting() {
    let mut r = Radio::new();
    r.run("menu 0 0; expect screen \"Status\"; press DOWN; press OK; wait 300ms");
    assert_ne!(r.screen(), "Status", "OK on Region opened nothing");
    r.expect_text("Region");
}

/// A toast takes the hint bar's place for 3 s and never covers the frequency (HOME-9).
#[test]
fn toast_replaces_the_hint_bar() {
    let mut r = Radio::new();
    r.press(Key::Slot); // B, on a channel
    r.hold(Key::Digit(9)); // copy to VFO: asked, then a toast (KEY-23)
    r.press(Key::Menu);
    let items = r.sim.screen_texts();
    let toast = items.iter().find(|t| t.s.contains("Copied")).expect("the toast");
    // (Ferrite XL: a toast too long for the hint bar's line takes the line above it too)
    let up = if ferrite_ui::fonts::TOAST_TALL { ferrite_ui::widgets::TOAST_UP } else { 0 };
    assert!(toast.y0 >= ferrite_ui::widgets::HINT_Y - up, "the toast is in the hint bar's rows: {}", toast.y0);
    assert!(items.iter().any(|t| t.s.contains("443.475") || t.s.contains("146.520")), "frequencies still shown");
    r.wait(3200);
    if ferrite_ui::panel::W > ferrite_ui::panel::H {
        // the RM-08's home has no hint bar: C's strip back in its rows
        r.expect_no_text("Copied");
        assert!(r.sim.screen_texts().iter().any(|t| t.y0 >= ferrite_ui::widgets::HINT_Y), "C's strip back");
        return;
    }
    r.expect_no_text("Copied").expect_text(ferrite_ui::widgets::shown_key("Hold ABC")); // the hint bar back
}

/// A short press fires on release before 700 ms; a long press fires while held at 700 ms, and its release does
/// nothing more (KEY-3).
#[test]
fn short_and_long_press() {
    let mut r = Radio::new();
    r.down(Key::Digit(1)).wait(600);
    r.expect_screen("Home");
    r.up(Key::Digit(1)).wait(100);
    r.expect_screen("Frequency entry");
    r.home();
    r.down(Key::Digit(1)).wait(760);
    r.expect_screen("Scope");
    r.up(Key::Digit(1)).wait(200);
    r.expect_screen("Scope");
}

/// The quick menu (HOME-17): hold * on home brings the box up over home naming each key and its state; PTT A,
/// PTT B, PF1, PF2 and the knob act at once and the rows follow; PTT never keys while it is up, nor a PTT held
/// through its close; BACK closes it; it closes by itself after 5 s; afterwards PTT keys as usual.
#[test]
fn quick_menu_on_hold_star() {
    use ferrite_core::msg::RadioCmd;
    let mut r = Radio::new();
    r.home();
    let keyed = |r: &mut Radio| r.take_cmds().iter().any(|c| matches!(c, RadioCmd::Transmit { on: true, .. }));
    r.hold(Key::Star);
    // the RM-08 names its own keys: one PTT (PTT A's), P1 and P2; no PTT B, so no Night/day
    let rm08 = ferrite_core::model::MODEL.id == 2;
    let keys = if rm08 { ["PTT", "Reverse", "P1", "P2"] } else { ["PTT A", "PTT B", "PF1", "PF2"] };
    for t in keys.into_iter().chain(["Reverse", if rm08 { "GPS" } else { "Night/day" }, "GPS", "Bluetooth", "Knob", "Brightness"]) {
        r.expect_text(t);
    }
    let rows = |r: &mut Radio| {
        // the box's state column (170..200 by 100..220 on the RT-950's 240 x 320), from the screen's size
        let (w, h) = (ferrite_ui::panel::W, ferrite_ui::panel::H);
        // (the RM-08's 16 px values start 10 px further left)
        // (Ferrite XL's box is the screen's width: its values end 8 px in)
        let xl = ferrite_ui::fonts::LARGE && w < h;
        let x0 = if xl { w - 64 } else if ferrite_ui::fonts::LARGE { w - 80 } else { w - 70 };
        let x1 = if xl { w - 8 } else { w - 40 };
        let mut v: Vec<_> = r.sim.screen_texts().into_iter().filter(|t| t.y0 > h / 2 - 60 && t.y1 < h / 2 + 60 && t.x0 >= x0 && t.x1 <= x1).collect();
        v.sort_by_key(|t| t.y0);
        v.into_iter().map(|t| t.s).collect::<Vec<_>>()
    };
    // brightness starts at 7 on the RT-950 Pro, at 10 (the top) on the RM-08
    let same = |got: Vec<String>, mut want: Vec<&str>| {
        if rm08 {
            want.remove(2); // no Night/day row
        }
        assert_eq!(got, want, "brightness, reverse, night red, GPS, Bluetooth (HOME-17.1)");
    };
    same(rows(&mut r), vec![if rm08 { "10" } else { "7" }, "off", "off", "on", "off"]);
    r.take_cmds();
    r.down(Key::Ptt(ferrite_core::keys::PTT_A)).wait(1500);
    r.expect_screen("Home");
    assert!(!keyed(&mut r), "PTT A in the menu never keys");
    r.up(Key::Ptt(ferrite_core::keys::PTT_A)).wait(100);
    r.press(Key::Side(1)).press(Key::Side(2)).knob(2).wait(300);
    same(rows(&mut r), vec![if rm08 { "10" } else { "9" }, "on", "off", "off", "on"]);
    // PTT B: night red, then daylight, then back (HOME-17).
    if !rm08 {
        r.down(Key::Ptt(ferrite_core::keys::PTT_B)).wait(300);
        assert_eq!(r.sim.app().settings().theme, 2, "night red");
        r.up(Key::Ptt(ferrite_core::keys::PTT_B)).press(Key::Ptt(ferrite_core::keys::PTT_B)).wait(300);
        assert_eq!(r.sim.app().settings().theme, 1, "daylight");
        r.press(Key::Ptt(ferrite_core::keys::PTT_B)).wait(300);
        assert_eq!(r.sim.app().settings().theme, 0);
    }
    assert!(!keyed(&mut r));
    // BACK closes it and does nothing else; the card shows the reverse.
    r.press(Key::Exit).wait(300);
    r.expect_no_text("Brightness").expect_screen("Home").expect_text("R-600k");
    // Held through the 5 s close: never keys; pressed again: keys.
    r.hold(Key::Star).down(Key::Ptt(ferrite_core::keys::PTT_A)).wait(7000);
    r.expect_no_text("Brightness");
    assert!(!keyed(&mut r), "held through the close: never keys");
    r.up(Key::Ptt(ferrite_core::keys::PTT_A)).wait(200);
    r.down(Key::Ptt(ferrite_core::keys::PTT_A)).wait(300);
    assert!(keyed(&mut r), "after the menu: PTT A keys");
    r.up(Key::Ptt(ferrite_core::keys::PTT_A)).wait(1000);
}

/// Keys typed faster than a frame are all taken, in order (KEY-6).
#[test]
fn typed_ahead_keys_are_kept() {
    let mut r = Radio::new();
    for d in [4, 4, 6, 1] {
        r.sim.key(Key::Digit(d), true);
        r.sim.key(Key::Digit(d), false);
    }
    r.wait(300);
    r.expect_screen("Frequency entry").expect_text("446.1");
}

/// # on home opens the quick help (decision 376); while a watched slot is heard it pauses watch instead (KEY-17,
/// HOME-10, WATCH-6).
#[test]
fn hash_on_home() {
    let mut r = Radio::new();
    r.run("press HASH; expect screen \"Holds\"; home");
    r.wait(17_000); // B is heard from 20 to 22 s
    assert!(r.sim.radio().live.slots[1].squelch_open, "B heard");
    r.press(Key::Hash);
    r.expect_screen("Home");
}

/// Every screen keeps the layout grid: the status bar in rows 0-19, the hint bar in 300-319, content between,
/// text inside the 8 px side margins (DISP-2), and a hint bar that says what keys do (DISP-3).
#[test]
fn layout_grid_on_every_screen() {
    // (the hint bar's top, 300 on the RT-950 Pro's 240 x 320, 220 on the RM-08's 320 x 240)
    use ferrite_ui::panel::{H, W};
    use ferrite_ui::widgets::HINT_Y;
    each_screen(|r, name| {
        let texts = r.sim.screen_texts();
        for t in &texts {
            let band = |a: i32, b: i32| t.y0 >= a && t.y1 <= b;
            let sb = ferrite_ui::widgets::SBAR_H;
            assert!(band(0, sb - 1) || band(sb, HINT_Y - 1) || band(HINT_Y, H - 1), "{name}: {:?} at y {}-{} crosses a band", t.s, t.y0, t.y1);
            // (the RM-08's home: a row's slot letter is in its tab at the screen's edge, a mark like the RT-950's
            // selection bar, the user's pick of Dec 8, 2026)
            let tab = W > H && name == "Home" && matches!(t.s.as_str(), "A" | "B") && t.x0 >= 2 && t.x1 <= 18;
            assert!(tab || (t.x0 >= 8 && t.x1 <= W - 8), "{name}: {:?} at x {}-{} outside the margins", t.s, t.x0, t.x1);
        }
        // The power-off and empty-battery screens take no keys, so their hint bar is rightly empty.
        assert!(name == "Power" || texts.iter().any(|t| t.y0 >= HINT_Y), "{name}: an empty hint bar");
    });
}

/// Nothing moves on a quiet, idle screen: no decorative animation, and only changed rectangles are redrawn
/// (DISP-13, DISP-4).
#[test]
fn idle_screen_is_still() {
    let mut r = Radio::new();
    r.sim.radio_mut().quiet = true;
    if ferrite_app::C_DATA_ONLY {
        r.sim.app_mut().select_slot(2); // the RM-08: A/B doesn't go to C
    } else {
        r.press(Key::Slot).press(Key::Slot); // C, scanning
    }
    r.press(Key::Side(2)).wait(500); // stop its scan
    if ferrite_app::C_DATA_ONLY {
        r.home();
        r.sim.app_mut().select_slot(0);
        r.wait(2000);
    } else {
        r.home().press(Key::Slot).wait(2000);
    }
    let a = r.sim.screen_rgb();
    r.wait(2000);
    let b = r.sim.screen_rgb();
    let changed = a.iter().zip(&b).filter(|(x, y)| x != y).count();
    assert_eq!(changed, 0, "{changed} pixels changed on an idle screen");
    r.knob(1).wait(100); // tune: only the frequency's rectangles are redrawn
    assert!(r.sim.last_px() < 240 * 320 / 4, "a tuning step redrew {} pixels", r.sim.last_px());
}

/// A key's meaning doesn't depend on a setting, the theme or the layout: hold 1 opens the band scope and #
/// the quick help whatever the look (DISP-14, NAV-6, KEY-1), but for single + scope, where # pauses and resumes
/// the strip, as its hint says (MODE-5.1, decision 441).
#[test]
fn keys_mean_the_same_whatever_the_look() {
    let mut r = Radio::new();
    r.sim.radio_mut().quiet = true; // nothing heard, so # always means the quick help
    for layout in 0..3 {
        for theme in 0..3 {
            r.sim.app_mut().settings_mut().theme = theme;
            r.wait(200);
            if layout == 1 {
                r.run("hold 1; expect screen \"Scope\"; home; press HASH; expect screen \"Home\"; expect text \"Scope paused\"; press HASH; home");
            } else {
                r.run("hold 1; expect screen \"Scope\"; home; press HASH; expect screen \"Holds\"; home");
            }
        }
        let _ = layout;
        r.event(Event::Layout);
    }
}

/// A number path means one thing whatever slot is active or what it's on: 0 8 2 is VOX from a VFO slot and
/// from a channel slot (MENU-6).
#[test]
fn numbers_mean_one_thing() {
    let mut r = Radio::new();
    r.run("menu 0 8 2; expect text \"VOX\"; expect text \"Tail\"; home; press SLOT");
    r.run("menu 0 8 2; expect text \"VOX\"; expect text \"Tail\"");
}

/// A change in quick settings is kept at once, offered for undo (* Undo) for 5 s, and saved to flash within
/// 2 s, surviving a power cycle (MENU-21, MENU-22).
#[test]
fn change_undo_and_save() {
    let mut r = Radio::new();
    let sq = |r: &Radio| r.sim.app().slot(0).cfg().squelch;
    let before = sq(&r);
    r.run("press OK; knob 1; expect text \"Undo\"");
    assert_eq!(sq(&r), before + 1);
    r.press(Key::Star).wait(200);
    assert_eq!(sq(&r), before, "* undid it");
    r.knob(1).wait(5200);
    r.expect_no_text("Undo");
    r.home().wait(2100);
    r.event(Event::PowerSwitch).wait(2000).event(Event::PowerSwitch).wait(4000);
    assert_eq!(sq(&r), before + 1, "kept across a power cycle");
}

/// DISP-28: a knob step in compose's address book and quick messages repaints about as much as one in the
/// channel list (two rows and the position line), not the whole box (34,560 px a step until Oct 22, 2026).
#[test]
fn compose_lists_repaint_by_row() {
    let per_step = |r: &mut Radio| {
        r.wait(500);
        r.sim.watch_passes(true);
        r.sim.passes.clear();
        for _ in 0..4 {
            r.knob(1).wait(200);
        }
        let px: u64 = r.sim.passes.drain(..).map(|h| h.report.writes).sum();
        r.sim.watch_passes(false);
        px / 4
    };
    let mut r = Radio::new();
    r.run("menu 0 2 1; wait 300ms");
    let channels = per_step(&mut r);
    let mut r = Radio::new();
    r.run("menu 0 5 2; press HASH; wait 300ms; expect text \"Address book\"");
    let book = per_step(&mut r);
    r.run("press OK; wait 300ms; expect text \"Quick messages\"");
    let quick = per_step(&mut r);
    // A landscape screen's channel list is a narrow column beside its detail, while compose's lists keep the whole
    // width and its header (where in the book) changes every step: there the bound is what a step by row costs at
    // most, two rows and the header line across the width (12,680 px at 240 wide), far under the whole box.
    use ferrite_ui::panel::{H, W};
    let most = if W > H { (2 * (W - 20) * 19 + W * 18) as u64 } else { channels * 5 / 4 };
    assert!(book <= most && quick <= most, "book {book}, quick {quick}, channels {channels} px a step");
}

/// SAT-12.1, SAT-17.1: the alarm picker stays whole while the page under it ticks (the countdown before the rise, the live
/// values while up), and closing it leaves the page exactly as a radio that never opened it; with the pass up the
/// list's time to set and, over an hour away, the pointing page's rise fit their fields (the drop checks the cuts).
#[test]
fn sat_alarm_picker_stays_whole() {
    use ferrite_core::keys::Key;
    let box_px = |r: &Radio| -> Vec<u32> {
        let px = r.sim.screen_rgb();
        (84..234).flat_map(|y| (40..200).map(move |x| (x, y))).map(|(x, y)| px[y * 240 + x]).collect()
    };
    let (mut a, mut b) = (Radio::new(), Radio::new());
    for r in [&mut a, &mut b] {
        r.sim.jump(ferrite_sim::simcore::jump_names().position(|n| n == "B22 Satellites").expect("the satellites page"));
        r.wait(1000);
        r.press(Key::Menu).wait(800); // the pass page, ISS an hour away
        r.press(Key::Digit(0)).wait(800); // the pointing page: "rises 1h02"
        r.press(Key::Digit(0)).wait(800); // the plot again
    }
    for up in [false, true] {
        if up {
            for r in [&mut a, &mut b] {
                r.press(Key::Exit).wait(500);
                r.wait(64 * 60_000); // ISS up
                r.press(Key::Menu).wait(800);
            }
        }
        a.press(Key::Hash).wait(300); // a press is 200 ms: the twin waits the same 500
        b.wait(500);
        let open = box_px(&a);
        for _ in 0..5 {
            a.wait(1000);
            b.wait(1000);
            assert!(box_px(&a) == open, "up={up}: the picker changed while the page ticked");
        }
        a.press(Key::Exit).wait(300);
        b.wait(500);
        let (pa, pb) = (a.sim.screen_rgb(), b.sim.screen_rgb());
        let w = ferrite_ui::panel::W as usize;
        let rows: Vec<usize> = (0..pa.len()).filter(|&i| pa[i] != pb[i]).map(|i| i / w).collect();
        assert!(rows.is_empty(), "up={up}: closing it left something behind (rows {:?}..{:?})", rows.first(), rows.last());
    }
}

/// The RM-08's panel sits behind its bezel with about 5 px of each edge hidden (the user, Dec 8, 2026): no text's
/// ink within 5 px of any edge on any screen (its backgrounds may run to the edge). A text's ink: the pixels in its
/// box not of the box's own ground (its most common colour).
#[test]
fn rm08_text_clear_of_the_bezel() {
    use ferrite_ui::panel::{H, W};
    if W < H {
        return;
    }
    const EDGE: i32 = 5;
    let mut bad = Vec::new();
    each_screen(|r, name| {
        let rgb = r.sim.screen_rgb();
        let at = |x: i32, y: i32| rgb[(y * W + x) as usize];
        for t in r.sim.screen_texts() {
            let (x0, y0, x1, y1) = (t.x0.max(0), t.y0.max(0), t.x1.min(W - 1), t.y1.min(H - 1));
            let mut count = std::collections::HashMap::new();
            for y in y0..=y1 {
                for x in x0..=x1 {
                    *count.entry(at(x, y)).or_insert(0u32) += 1;
                }
            }
            let Some((&ground, _)) = count.iter().max_by_key(|(_, &n)| n) else { continue };
            let inked = |x: i32, y: i32| at(x, y) != ground;
            let near = (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).filter(|&(x, y)| x < EDGE || y < EDGE || x >= W - EDGE || y >= H - EDGE);
            if let Some((x, y)) = near.into_iter().find(|&(x, y)| inked(x, y)) {
                bad.push(format!("{name}: {:?} has ink at ({x}, {y})", t.s));
            }
        }
    });
    bad.dedup();
    assert!(bad.is_empty(), "text under the RM-08's bezel:\n{}", bad.join("\n"));
}
