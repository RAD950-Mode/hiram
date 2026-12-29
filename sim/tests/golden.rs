//! Screenshot regression: every screen the simulator's jump list offers, and home in each layout and theme,
//! drawn by the firmware's own UI code at 240 x 320 and compared pixel for pixel with the goldens in
//! `sim/golden/`. Each screen starts from a fresh radio at a fixed time, so the fake radio's traffic and the clock
//! are the same on every run.
//!
//! A difference fails the test and writes `target/golden-diff/<name>.png`: the new screen dimmed, with the
//! changed pixels in magenta. When a change is meant, bless it:
//!
//! ```text
//! FERRITE_BLESS=1 cargo test -p ferrite-sim --test golden
//! ```
//!
//! which rewrites the goldens that changed (and adds new ones); review them in the commit like any other change.

mod common;

use common::Radio;
use ferrite_sim::simcore::{jump_names, Event};
use std::path::{Path, PathBuf};

const W: usize = ferrite_ui::panel::W as usize;
const H: usize = ferrite_ui::panel::H as usize;

/// `sim/golden/` for the RT-950 Pro's UI; `sim/golden/<ui>/` for every other UI (screens/UI-LAYERS.md).
fn golden_dir() -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("golden");
    match ui_slug() { "rt950" => base, s => base.join(s) }
}

fn diff_dir() -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/golden-diff");
    match ui_slug() { "rt950" => base, s => base.join(s) }
}

/// This build's UI (ferrite_ui::fonts::UI: "rt950", "rm08", "rt950xl"): each has its own goldens.
fn ui_slug() -> &'static str {
    ferrite_ui::fonts::UI
}

fn bless() -> bool {
    std::env::var_os("FERRITE_BLESS").is_some_and(|v| v != "0")
}

/// A name for a file: "D6 Status page" -> "d6-status-page".
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn write_png(path: &Path, px: &[u32]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let data: Vec<u8> = px.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_compression(png::Compression::Best);
    enc.write_header().unwrap().write_image_data(&data).unwrap();
}

fn read_png(path: &Path) -> Option<Vec<u32>> {
    let dec = png::Decoder::new(std::fs::File::open(path).ok()?);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    assert_eq!((info.width as usize, info.height as usize, info.color_type), (W, H, png::ColorType::Rgb), "{}", path.display());
    Some(buf[..info.buffer_size()].chunks(3).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect())
}

/// Compares `px` with the golden `name`; returns a failure line, or None. Blessing writes the golden instead.
fn check(name: &str, px: &[u32]) -> Option<String> {
    let path = golden_dir().join(format!("{name}.png"));
    let old = read_png(&path);
    if old.as_deref() == Some(px) {
        return None;
    }
    if bless() {
        write_png(&path, px);
        println!("blessed {name}");
        return None;
    }
    let Some(old) = old else {
        return Some(format!("{name}: no golden (run with FERRITE_BLESS=1 to add it)"));
    };
    let changed = old.iter().zip(px).filter(|(a, b)| a != b).count();
    let diff: Vec<u32> = old.iter().zip(px).map(|(&a, &b)| if a != b { 0xFF00FF } else { (b >> 2) & 0x3F3F3F }).collect();
    let out = diff_dir().join(format!("{name}.png"));
    write_png(&out, &diff);
    write_png(&diff_dir().join(format!("{name}.new.png")), px);
    Some(format!("{name}: {changed} pixels differ (see {})", out.display()))
}

/// A screen of the jump list on a fresh radio, a second after it opened. Four of them need more than opening: the
/// emergency prompt (TX-3) lasts 5 s from a refused PTT, the squelch (SQL-10) as long as SIDE1 is held, the alert
/// (WX-5) is about a warning heard, and HF mode loads its patch first.
fn shot_jump(i: usize) -> Vec<u32> {
    let mut r = Radio::new();
    let name = jump_names().nth(i).unwrap();
    let is = |n: &str| name.split_once(' ').is_some_and(|(_, t)| t == n);
    if is("Emergency frequency") {
        // simplex, and Extend TX on: a distress beacon's 406.025 asks instead of being refused as out of band
        r.run("hold 7; knob -2; press OK; wait 300ms");
        r.sim.app_mut().set_region(Some(ferrite_core::txplan::Region::Canada), true);
        r.sim.app_mut().set_vfo(0, 40_602_500);
        r.run("home; wait 500ms; down PTT; wait 100ms; up PTT; wait 1s; expect screen \"Emergency frequency\"");
    } else if is("Squelch") {
        // B, idle: the noise floor read (with a station on it: `squelch_with_a_station_fits`)
        r.run("press SLOT; down SIDE1; wait 300ms; knob 1; wait 1s; expect screen \"Squelch\"");
    } else if is("Alert") {
        r.event(Event::Alert);
        r.wait(1000).expect_screen("Alert");
    } else {
        r.sim.jump(i);
        r.wait(if is("HF mode") { 9000 } else { 1000 });
    }
    r.sim.screen_rgb()
}

/// Home in layout `layout` (0-2) and theme `theme` (0 dark, 1 daylight, 2 night red, 3 cyberpunk, 4 Colour in
/// colour `color`).
fn shot_home(layout: u8, theme: u8, color: u8) -> Vec<u32> {
    let mut r = Radio::new();
    r.sim.app_mut().settings_mut().theme = theme;
    r.sim.app_mut().settings_mut().theme_color = color;
    for _ in 0..layout {
        r.event(Event::Layout);
    }
    r.home();
    r.wait(1000);
    r.sim.screen_rgb()
}

/// Every file in this UI's golden folder is one a test here writes: a renamed or dropped picture otherwise stays, and is
/// reviewed as if it were the screen. The names come from this file's own calls of [`check`], a `{..}` in them any text.
#[test]
fn every_golden_has_its_test() {
    let me = include_str!("golden.rs");
    let mut known: Vec<String> = jump_names().enumerate().map(|(i, n)| format!("{:03}-{}", i, slug(&n))).collect();
    let mut globs: Vec<Vec<&str>> = Vec::new();
    for line in me.lines().filter(|l| l.contains("check(") || l.contains("let name = ")) {
        for lit in line.split('"').skip(1).step_by(2) {
            if !lit.contains('{') {
                known.push(lit.to_string());
            } else if !lit.starts_with('{') {
                globs.push(lit.split(['{', '}']).step_by(2).collect());
            }
        }
    }
    let fits = |n: &str, g: &[&str]| {
        let Some(mut rest) = n.strip_prefix(g[0]) else { return false };
        for part in &g[1..] {
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
        g.last().is_none_or(|l| n.ends_with(l))
    };
    let stray: Vec<String> = std::fs::read_dir(golden_dir())
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().unwrap().strip_suffix(".png").map(str::to_string))
        .filter(|n| !known.contains(n) && !globs.iter().any(|g| fits(n, g)))
        .collect();
    assert!(stray.is_empty(), "goldens no test writes (delete them): {stray:?}");
}

/// Setup's pages (MENU 0 9 7 1, OK through them): each as reviewed, the owner card's (page 4) and the summary's
/// among them. The jump list reaches only the first; on the RM-08 each page is laid out for its screen (SETUP-1).
#[test]
fn setup_pages_match_their_goldens() {
    let mut r = Radio::new();
    r.menu("0 9 7 1").wait(500);
    let pages = if ferrite_core::model::MODEL.id == 2 { 7 } else { 8 }; // the RM-08: no Battery Save page
    let mut failures = Vec::new();
    for p in 1..=pages {
        failures.extend(check(&format!("setup-page-{p}"), &r.sim.screen_rgb()));
        r.press(common::key("OK")).wait(500);
    }
    assert!(failures.is_empty(), "{} of {pages} setup pages changed:\n{}", failures.len(), failures.join("\n"));
}

/// Every screen as reviewed, pixel for pixel: the goldens hold the approved look, so a change to the fonts and
/// sizes (DISP-6), the corners (DISP-19) or the centring of text in boxes (DISP-20) fails here until it is
/// reviewed and blessed.
#[test]
fn every_screen_matches_its_golden() {
    let names: Vec<String> = jump_names().collect();
    let mut failures = Vec::new();
    let home = shot_jump(0);
    for (i, n) in names.iter().enumerate() {
        let name = format!("{:03}-{}", i, slug(n));
        let px = shot_jump(i);
        // a screen that closed again before its picture: a golden of home says nothing about it
        if i > 0 && px == home {
            failures.push(format!("{name}: the picture is home, not the screen"));
            continue;
        }
        failures.extend(check(&name, &px));
    }
    assert!(failures.is_empty(), "{} of {} screens changed:\n{}", failures.len(), names.len(), failures.join("\n"));
}

#[test]
fn home_layouts_and_themes_match_their_goldens() {
    let mut failures = Vec::new();
    for layout in 0..3u8 {
        // DISP-18.2: the Colour theme (4) in each of its colours
        let all = [(0, 0, "dark"), (1, 0, "daylight"), (2, 0, "night"), (3, 0, "cyber"), (4, 0, "phosphor"), (4, 1, "amber"), (4, 2, "aurora"), (4, 3, "ice"), (4, 4, "plasma"), (4, 5, "neon"), (4, 6, "xenon"), (4, 7, "sodium"), (4, 8, "radium"), (4, 9, "ultraviolet")];
        for (theme, color, tname) in all {
            let name = format!("home-layout{layout}-{tname}");
            failures.extend(check(&name, &shot_home(layout, theme, color)));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// HOME-6.2 on the RM-08's watch rows: B selected and receiving, its S-meter lit between the digits and the second line,
/// A's empty, in each theme.
#[test]
fn rm08_home_receiving_matches_its_goldens() {
    if !ferrite_app::C_DATA_ONLY {
        return; // the RT-950's active card has its own meter goldens
    }
    let mut failures = Vec::new();
    for (theme, tname) in [(0, "dark"), (1, "daylight"), (2, "night"), (3, "cyber")] {
        let mut r = Radio::new();
        r.sim.app_mut().settings_mut().theme = theme;
        r.home();
        r.press(ferrite_core::keys::Key::Slot);
        // B's fake carrier: 20-22 s of every 25.
        while !r.sim.radio().live.slots[1].squelch_open {
            r.wait(20);
        }
        r.wait(1000);
        failures.extend(check(&format!("home-rx-{tname}"), &r.sim.screen_rgb()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// No text on the goldens' screens is cut off unasked (ferrite-ui's `clipcheck`): every screen of the jump
/// list and home in each layout and theme, all the cuts listed at once. (Every [`Radio`] also checks its own when
/// dropped, so each journey checks the screens it passes through.)
#[test]
fn no_text_is_cut_off() {
    let mut all = Vec::new();
    for (i, n) in jump_names().enumerate() {
        let mut r = Radio::new();
        r.sim.jump(i);
        r.wait(1000);
        all.extend(ferrite_ui::clipcheck::take().into_iter().map(|c| format!("{n}: {c}")));
    }
    for layout in 0..3u8 {
        for theme in 0..5u8 {
            let mut r = Radio::new();
            r.sim.app_mut().settings_mut().theme = theme;
            for _ in 0..layout {
                r.event(Event::Layout);
            }
            r.home();
            r.wait(1000);
            all.extend(ferrite_ui::clipcheck::take().into_iter().map(|c| format!("home layout {layout} theme {theme}: {c}")));
        }
    }
    all.dedup();
    assert!(all.is_empty(), "{} texts cut off:\n{}", all.len(), all.join("\n"));
}

/// HELP-1 to HELP-6, SELF-9: About's pages, ▶ by ▶ from About: System, the manual's QR code and the key card pages.
/// The RM-08 has no LEDs page (HELP-6 is the RT-950's battery LED colours): ▶ passes it over there.
#[test]
fn help_pages_match_their_goldens() {
    let about = jump_names().position(|n| n.ends_with("About")).expect("About in the jump list");
    let mut failures = Vec::new();
    // the RM-08 and Ferrite XL: the key cards take pages in 16 px (◀▶ go through each card's parts): every page from System to
    // the self-test by its title, a part after the first numbered ("help-home-keys-2")
    if ferrite_ui::fonts::LARGE {
        let mut r = Radio::new();
        r.sim.jump(about);
        r.wait(200);
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..20 {
            r.press(ferrite_core::keys::Key::Right);
            r.wait(1000);
            let title = r.sim.screen_name();
            if title == "Self-test" || title.starts_with("Checks") {
                break;
            }
            let slug: String = title.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let k = seen.iter().filter(|s| **s == slug).count();
            seen.push(slug.clone());
            let name = if k == 0 { format!("help-{slug}") } else { format!("help-{slug}-{}", k + 1) };
            failures.extend(check(&name, &r.sim.screen_rgb()));
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        return;
    }
    let pages = ["system", "manual", "home-keys", "side-keys", "shortcuts", "menu-numbers", "leds"];
    for (i, name) in pages.iter().enumerate() {
        let mut r = Radio::new();
        r.sim.jump(about);
        r.wait(200);
        for _ in 0..=i {
            r.press(ferrite_core::keys::Key::Right);
        }
        r.wait(1000);
        failures.extend(check(&format!("help-{name}"), &r.sim.screen_rgb()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// TSRCH-13, TSRCH-16: the tone hint on the active slot's card (the T event: a station sending 88.5 where the
/// slot has 100.0), and quick settings' Tones row offering it.
#[test]
fn tone_hint_matches_its_goldens() {
    let mut r = Radio::new();
    r.home();
    r.event(Event::ToneHint);
    r.wait(1000);
    let mut failures = Vec::new();
    failures.extend(check("tone-hint-home", &r.sim.screen_rgb()));
    r.press(ferrite_core::keys::Key::Menu);
    r.press(ferrite_core::keys::Key::Digit(4));
    r.wait(1000);
    failures.extend(check("tone-hint-quick", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// BCR-26.1, BCR-26.2, BCR-26.3, BCR-26.6, BCR-27, BCR-28: slot A tuned to 100.5 MHz plays broadcast FM: its card with
/// the full radio text, stereo and SNR; 99.1 (no radio text: the station name); slot B tuned in too takes it ("WFM on B"
/// on A); quick settings and the other two layouts with the broadcast slot.
#[test]
fn broadcast_slot_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    let mut r = Radio::new();
    r.home();
    r.event(Event::FmStation);
    r.wait(3000);
    failures.extend(check("bcast-home", &r.sim.screen_rgb()));
    r.press(Key::Menu).wait(1000);
    failures.extend(check("bcast-quick", &r.sim.screen_rgb()));
    r.home();
    r.event(Event::FmStation); // 99.1: the station name only
    r.wait(3000);
    failures.extend(check("bcast-home-ps", &r.sim.screen_rgb()));
    r.press(Key::Slot);
    r.event(Event::FmStation); // B to 100.5: the broadcast moves to B
    r.wait(3000);
    failures.extend(check("bcast-home-handover", &r.sim.screen_rgb()));
    for l in 1..3 {
        r.event(Event::Layout);
        r.home().wait(1000);
        failures.extend(check(&format!("bcast-layout{l}"), &r.sim.screen_rgb()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// MODE-5 (decision 115): single + scope with B playing broadcast and A active: the strip sweeps around A.
#[test]
fn strip_beside_broadcast_matches_its_golden() {
    use ferrite_core::keys::Key;
    let mut r = Radio::new();
    r.event(Event::Layout);
    r.press(Key::Slot).event(Event::FmStation).wait(1000);
    // (back to A: over C, or straight there on a radio whose key goes round two slots)
    while r.sim.app().active() != 0 {
        r.press(Key::Slot);
    }
    r.wait(2000);
    if let Some(f) = check("bcast-strip", &r.sim.screen_rgb()) {
        panic!("{f}");
    }
}

/// HOME-15: quick mute's state word in each layout: A (active, the large card) muted with \*, and B muted while
/// its fake carrier is on ("RX muted" on a compact card or line).
#[test]
fn quick_mute_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    for l in 0..3u8 {
        let mut r = Radio::new();
        for _ in 0..l {
            r.event(Event::Layout);
        }
        r.home();
        if ferrite_app::C_DATA_ONLY {
            r.press(Key::Slot).press(Key::Star).press(Key::Slot).press(Key::Star); // (the RM-08: A/B toggles A and B)
        } else {
            r.press(Key::Slot).press(Key::Star).press(Key::Slot).press(Key::Slot).press(Key::Star);
        }
        // B's fake carrier: 20-22 s of every 25.
        while !r.sim.radio().live.slots[1].squelch_open {
            r.wait(20);
        }
        r.wait(1000);
        failures.extend(check(&format!("mute-layout{l}"), &r.sim.screen_rgb()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// HOME-17: the quick menu over home (hold *), in dark and in night red (PTT B in the menu turns it on).
#[test]
fn quick_menu_matches_its_goldens() {
    use ferrite_core::keys::{Key, PTT_B};
    let mut r = Radio::new();
    r.home();
    r.hold(Key::Star).wait(300);
    let mut failures: Vec<String> = check("quick-menu", &r.sim.screen_rgb()).into_iter().collect();
    r.press(Key::Ptt(PTT_B)).wait(300);
    failures.extend(check("quick-menu-night-red", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// BOOT-9, BOOT-18 (#672): the still logo screen, its logo the standard part's (the simulator's own). Not on
/// Ferrite XL: its logo is only in its update file's part (tools/xllogo.py), which the simulator doesn't draw.
#[cfg(not(feature = "ui-rt950xl"))]
#[test]
fn boot_screen_matches_its_golden() {
    use ferrite_ui::boot::{draw, BootInfo, Check, State};
    let checks = [Check { label: "MCU", value: "AT32F403A", state: State::Ok }];
    let info = BootInfo { version: "v1.0.0", callsign: None, line: Some(b"VA7FER"), owner: None, checks: &checks, note: None };
    let mut fb = ferrite_ui::fb::FrameBuffer::new();
    ferrite_ui::widgets::clip_frame(); // a frame of its own: the boot screen has no hint bar
    draw(&mut fb, &info);
    let px: Vec<u32> = (0..H as i32).flat_map(|y| (0..W as i32).map(move |x| (x, y))).map(|(x, y)| ferrite_sim::simcore::rgb565_to_rgb(fb.at(x, y))).collect();
    if let Some(f) = check("boot", &px) {
        panic!("{f}");
    }
}

/// The same screen drawn twice from scratch is the same: the goldens can only change when the code does.
#[test]
fn shots_are_deterministic() {
    let names: Vec<_> = jump_names().collect();
    for i in [0, names.len() / 2] {
        assert_eq!(shot_jump(i), shot_jump(i));
    }
}

/// CHAN-27 to CHAN-30: the zones page with location (B active on Repeaters: its chip, the places in the preview),
/// on the Nearby row (its preview), and with the GPS off and no fixed position (the plain list, no places); CHAN-34.1,
/// CHAN-34.4: on Local (its nearest four), home with B on Local, and Local without a position.
#[test]
fn zones_page_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    let mut r = Radio::new();
    r.home();
    r.press(Key::Slot); // B, on "Club repeater" in Repeaters
    r.menu("0 2 3").press(Key::Down).wait(1000);
    failures.extend(check("zones-located", &r.sim.screen_rgb()));
    r.press(Key::Up).press(Key::Up).wait(1000);
    failures.extend(check("zones-nearby", &r.sim.screen_rgb()));
    // CHAN-34: Local, the last row (▲ from Nearby), and home with B on it (OK)
    r.press(Key::Up).wait(1000);
    failures.extend(check("zones-local", &r.sim.screen_rgb()));
    r.press(Key::Menu).wait(1000);
    failures.extend(check("home-on-local", &r.sim.screen_rgb()));
    r.sim.app_mut().settings_mut().gps = ferrite_app::settings::GPS_OFF; // no fix, no fixed position: no location anywhere
    r.home();
    r.menu("0 2 3").press(Key::Down).wait(1000);
    failures.extend(check("zones-no-fix", &r.sim.screen_rgb()));
    r.press(Key::Up).press(Key::Up).wait(1000);
    failures.extend(check("zones-local-no-position", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// APRS-60: the map: both (the APRS list's Map), a channel picked, APRS alone from the heard list, the rings turned in
/// so the one picked is beyond them, the channels, night red, crowded, and without a position; the question which slot; the APRS list with its row.
#[test]
fn map_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    let mut r = Radio::new();
    r.home();
    r.menu("0 5 1").wait(1000);
    r.hold(Key::Menu).press(Key::Up).wait(1000); // round to Map, the last row
    failures.extend(check("map-list", &r.sim.screen_rgb()));
    r.press(Key::Menu).wait(1000);
    failures.extend(check("map-both", &r.sim.screen_rgb()));
    r.press(Key::Right).press(Key::Right).press(Key::Right).press(Key::Right).wait(1000);
    failures.extend(check("map-channel", &r.sim.screen_rgb()));
    r.sim.app_mut().settings_mut().theme = ferrite_ui::theme::NIGHT_RED;
    r.wait(1000);
    failures.extend(check("map-night", &r.sim.screen_rgb()));
    r.sim.app_mut().settings_mut().theme = ferrite_ui::theme::DAYLIGHT;
    r.wait(1000);
    failures.extend(check("map-daylight", &r.sim.screen_rgb()));
    r.sim.app_mut().settings_mut().theme = ferrite_ui::theme::DARK;
    r.press(Key::Exit).press(Key::Hash).knob(3).press(Key::Left).press(Key::Left).press(Key::Left).wait(1000);
    failures.extend(check("map-beyond", &r.sim.screen_rgb()));
    r.press(Key::Hash).wait(1000);
    failures.extend(check("map-channels", &r.sim.screen_rgb()));
    let gps = std::mem::replace(&mut r.sim.app_mut().settings_mut().gps, ferrite_app::settings::GPS_OFF);
    r.wait(1000);
    failures.extend(check("map-no-position", &r.sim.screen_rgb()));
    // APRS-60.4: the APRS slot active: OK on a channel asks which slot
    r.sim.app_mut().settings_mut().gps = gps;
    r.sim.app_mut().settings_mut().aprs_mode = true;
    r.sim.app_mut().select_slot(2);
    r.wait(5000).press(Key::Menu).press(Key::Down).wait(1000);
    failures.extend(check("map-slot", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// HOME-19: the active channel's distance and direction on home, B active on "Club repeater" (it has a position,
/// the sim a fixed one): right of the small frequency on the watch and single layouts, on the value line on the
/// activity layout.
#[test]
fn home_place_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    for layout in 0..3u8 {
        let mut r = Radio::new();
        for _ in 0..layout {
            r.event(Event::Layout);
        }
        r.home();
        r.press(Key::Slot).wait(1000); // B, on "Club repeater" in Repeaters
        failures.extend(check(&format!("home-place-layout{layout}"), &r.sim.screen_rgb()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// PWR-24.7: Low Power Mode's own home (0 7 7 2 On): quiet, receiving (B's fake carrier, B active), and the
/// "Leaving" box half way through the SIDE1 + SIDE2 hold.
#[test]
fn low_power_home_matches_its_goldens() {
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode
    }
    use ferrite_core::keys::Key;
    let mut r = Radio::new();
    r.home();
    r.menu("0 7 7 2").knob(1).wait(6000); // Auto (the default) to On (PWR-24.1); the entering toast gone
    let mut failures: Vec<String> = check("lowpower-quiet", &r.sim.screen_rgb()).into_iter().collect();
    r.press(Key::Slot);
    while !r.sim.radio().live.slots[1].squelch_open {
        r.wait(20);
    }
    r.wait(1500);
    failures.extend(check("lowpower-rx", &r.sim.screen_rgb()));
    r.down(Key::Side(1)).down(Key::Side(2)).wait(500);
    failures.extend(check("lowpower-leaving", &r.sim.screen_rgb()));
    r.up(Key::Side(2)).up(Key::Side(1));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// KEY-11, VFO-26: hold 7 opens the shift's options; hold 8 the offset's amount, typed (7.6 here), all text uncut.
#[test]
fn offset_editors_match_their_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    let mut r = Radio::new();
    r.home();
    r.hold(Key::Digit(7)).wait(1500);
    failures.extend(check("offset-hold7", &r.sim.screen_rgb()));
    r.press(Key::Exit).home();
    r.hold(Key::Digit(8)).wait(1500);
    failures.extend(check("offset-hold8", &r.sim.screen_rgb()));
    r.type_("7.6").wait(300);
    failures.extend(check("offset-hold8-typed", &r.sim.screen_rgb()));
    r.press(Key::Menu).wait(1500);
    failures.extend(check("offset-home-7m6", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// VFO-4, TX-20.6: the Mode picker's help names FM 25 kHz, NFM 12.5 kHz and WFM broadcast; PTT on a WFM
/// slot says it's broadcast, receive only (the toast, then the refused screen), all text uncut.
#[test]
fn wfm_mode_and_refusal_match_their_goldens() {
    use ferrite_core::keys::Key;
    let mut failures = Vec::new();
    let mut r = Radio::new();
    r.home();
    r.press(Key::Menu).press(Key::Digit(3)).wait(500);
    failures.extend(check("wfm-mode-help", &r.sim.screen_rgb()));
    r.knob(4).wait(300); // FM, NFM, AM, NAM, WFM
    failures.extend(check("wfm-mode-set", &r.sim.screen_rgb()));
    r.home().wait(1500);
    r.sim.key(Key::Ptt(0), true);
    r.wait(300);
    failures.extend(check("wfm-ptt-refused", &r.sim.screen_rgb()));
    r.sim.key(Key::Ptt(0), false);
    r.wait(300);
    failures.extend(check("wfm-ptt-released", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// APRS-6.6: the message card over home (Popups on): the sender, its distance and direction from the heard list, and
/// a full-length message wrapped.
#[test]
fn message_card_matches_its_golden() {
    let mut r = Radio::new();
    r.home();
    r.wait(500);
    r.sim.app_mut().notify_message(b"VE3KPW-9", b"Are you on the net tonight? I can bring a spare mast for Field Day");
    r.wait(1000);
    assert_eq!(r.sim.screen_name(), "Message");
    let failures: Vec<String> = check("msg-card", &r.sim.screen_rgb()).into_iter().collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// APRS-61: Messages with the longest of everything: a 9-character callsign with a 12-character contact name, 67-character
/// texts with and without spaces, each state of ours; the list, the conversation at its end, further up with a new
/// message below, its options, and Delete chat asking.
#[test]
fn aprs_chat_matches_its_goldens() {
    use ferrite_app::data::{Contact, Data, MsgState, Op};
    use ferrite_core::keys::Key;
    use ferrite_ui::text::Buf;
    let mut failures = Vec::new();
    let mut r = Radio::new();
    let them = b"VE3ABC-10";
    let long = b"Are you on the net tonight? I can bring a spare mast for Field Day!";
    let solid = b"https://www.example.com/a/very/long/link/with/no/space/in/it/67char";
    assert_eq!((long.len(), solid.len()), (67, 67));
    {
        let s = r.sim.store();
        assert!(s.request(Op::SaveContact(Contact { call: Buf::from(them), name: Buf::from(b"Christopher.") })));
        assert!(s.message_in(true, them, b"Hello from the hill", 9000));
        assert!(s.message_in(false, them, b"Copy", 8000) && s.message_state(them, b"Copy", MsgState::Acked));
        assert!(s.message_in(true, them, solid, 5000));
        assert!(s.message_in(false, them, b"No link here, too long", 4000) && s.message_state(them, b"No link here, too long", MsgState::Failed));
        assert!(s.message_in(true, them, long, 600));
        assert!(s.message_in(true, b"VE7GPL-7", b"QRV on the island", 300) && s.message_in(true, b"VE7GPL-7", b"Until 4", 240));
        assert!(s.message_in(false, them, long, 60) && s.message_state(them, long, MsgState::Retrying(5)));
    }
    r.menu("0 5 2").wait(500);
    failures.extend(check("chat-list", &r.sim.screen_rgb()));
    r.press(Key::Menu).wait(500);
    assert_eq!(r.sim.screen_name(), "APRS chat");
    failures.extend(check("chat-end", &r.sim.screen_rgb()));
    r.press(Key::Up).wait(300);
    r.press(Key::Up).wait(300);
    assert!(r.sim.store().message_in(true, them, b"73", 0));
    r.sim.app_mut().notify_message(them, b"73");
    r.wait(500);
    failures.extend(check("chat-new-below", &r.sim.screen_rgb()));
    r.hold(Key::Menu).wait(500);
    failures.extend(check("chat-options", &r.sim.screen_rgb()));
    r.press(Key::Digit(3)).press(Key::Menu).wait(500);
    failures.extend(check("chat-delete", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// DEC-20.1: C's pager card, small (A active) and large (C active), after the fake system's first page; DEC-21's
/// hint bar says "OK Pages".
#[test]
fn pager_card_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let mut r = Radio::new();
    r.run("menu 0 4 2 2; press OK; home");
    r.wait(26_000);
    let mut failures: Vec<String> = check("pager-card-small", &r.sim.screen_rgb()).into_iter().collect();
    if ferrite_app::C_DATA_ONLY {
        r.sim.app_mut().select_slot(2); // the RM-08: A/B doesn't go to C
    }
    while r.sim.app().active() != 2 {
        r.press(Key::Slot).wait(300);
    }
    r.wait(4000); // the page's toast gone
    failures.extend(check("pager-card-large", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// ACARS-4, ACARS-5, ACARS-7: the ACARS list with slot B's strip (#), and one message's page: the two-block message
/// from Air Canada (its airline from the fixture table), then the uplink, and the one with a bad CRC.
#[test]
fn acars_matches_its_goldens() {
    use ferrite_core::keys::Key;
    let at = jump_names().position(|n| n.ends_with("ACARS")).expect("ACARS in the jump list");
    let mut failures = Vec::new();
    let mut r = Radio::new();
    r.sim.jump(at);
    r.wait(200);
    r.press(Key::Hash);
    r.wait(1000);
    failures.extend(check("acars-strip", &r.sim.screen_rgb()));
    r.press(Key::Hash);
    for _ in 0..7 {
        r.press(Key::Down);
    }
    r.press(Key::Menu);
    r.wait(1000);
    failures.extend(check("acars-message", &r.sim.screen_rgb()));
    // ACARS-7.2: Ferrite XL's second page, the text in 16 px (▼ from the rows); ◀ below starts the next at its rows
    #[cfg(feature = "ui-rt950xl")]
    {
        r.press(Key::Down);
        r.wait(1000);
        failures.extend(check("acars-message-text", &r.sim.screen_rgb()));
    }
    r.press(Key::Left);
    r.press(Key::Left);
    r.wait(1000);
    failures.extend(check("acars-uplink", &r.sim.screen_rgb()));
    for _ in 0..3 {
        r.press(Key::Left);
    }
    r.wait(1000);
    failures.extend(check("acars-crc-bad", &r.sim.screen_rgb()));
    // ACARS-7.1: the oldest, a ground station's squitter: its airport, station and other frequency
    r.press(Key::Exit);
    for _ in 0..3 {
        r.press(Key::Up);
    }
    r.press(Key::Menu);
    r.wait(1000);
    failures.extend(check("acars-squitter", &r.sim.screen_rgb()));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// States a person meets that opening a screen from the jump list doesn't show: warnings, errors, a long name, an empty
/// list, a mode running. HOME-9 (a toast), KEY-14 (locked), SBAR-9 (the battery or supply low), TX-1.1 (half a minute
/// into a transmission), SQL-9.2 (monitor), XB-2 and XB-19 (the crossband repeater refused, passing, and an alert's
/// banner on it), SCAN-1 (a scan on a hit), CHAN-5 (a 16-character name in each layout and the browser), HF-14 and
/// HF-20 (HF options; no SSB patch), HF-37 (HF mode's memories, one's editor, none), LINK-9 (a write part way), GPS-3 (no fix), APRS-18 (typing a message), SAT-17.1
/// (a pass, before and while it's up), and empty lists on a radio just installed.
#[test]
fn states_match_their_goldens() {
    use ferrite_app::chan::ChannelStore;
    use ferrite_core::keys::Key;
    let sat = jump_names().position(|n| n.ends_with("Satellites")).unwrap();
    let gps = jump_names().position(|n| n.ends_with("GPS position")).unwrap();
    let mut failures = Vec::new();
    let mut shot = |name: &str, r: &Radio| failures.extend(check(&format!("state-{name}"), &r.sim.screen_rgb()));

    for (name, script) in [
        ("toast", "press SLOT; hold 9; press OK"),
        ("locked", "hold HASH; wait 4s; press OK; wait 300ms"),
        ("battery-low", "event battery; wait 1s"),
        ("transmit-30s", "down PTT; wait 30s; expect screen \"Transmit\""),
        ("monitor", "press SIDE1; wait 1s"),
        ("crossband-passing", "event crossband; press HASH; wait 2s"),
        ("crossband-alert", "event crossband; press HASH; wait 2s; event alert; wait 1s"),
        ("crossband-one-chip", "press SLOT; press VM; type 14694; press OK; wait 500ms; event crossband; wait 1s"),
        ("channel-editor", "press SLOT; hold SLOT; wait 1s; expect screen \"Channel editor\""),
        ("hf-options", "menu 0 3 3; wait 9s; hold OK; wait 1s"),
    ] {
        let mut r = Radio::new();
        r.run(script);
        shot(name, &r);
        if name == "transmit-30s" {
            r.run("up PTT; wait 500ms");
        }
    }

    let mut r = Radio::new();
    r.run("press SIDE2; wait 500ms; expect screen \"Scan\"");
    while !r.sim.radio().live.slots[0].squelch_open {
        r.wait(20);
    }
    r.wait(500);
    shot("scan-hit", &r);

    let mut r = Radio::new();
    r.sim.term_feed(b"\x1b"); // the terminal, from its menu
    r.wait(200);
    r.sim.term_feed(b"\r:ch 50 \"Westside Repeat1\" 146.94 zone=1\r");
    r.wait(500).home();
    r.press(Key::VfoMem).wait(300);
    r.run("type 50; press OK; wait 1s");
    for l in 0..3 {
        shot(&format!("long-name-layout{l}"), &r);
        r.event(Event::Layout);
        r.home().wait(1000);
    }
    r.run("menu 0 2 1; press OK; wait 300ms");
    for _ in 0..40 {
        if r.has("Westside") {
            break;
        }
        r.press(Key::Down);
    }
    r.wait(500);
    shot("long-name-browser", &r);

    // HF-37, EDIT-8: HF mode's memories on V/M, one's editor from ABC, and the list with none
    let mut r = Radio::new();
    r.run("menu 0 3 3; wait 9s; press VM; wait 500ms; expect screen \"Channel browser\"");
    for n in (0..r.sim.store().count()).filter_map(|i| r.sim.store().by_number(i)).filter(|c| c.is_hf()).map(|c| c.num).collect::<Vec<_>>() {
        assert!(r.sim.store().data().request(ferrite_app::data::Op::DeleteChannel(n)));
    }
    r.wait(500).expect_text("No HF memories");
    shot("hf-memories-none", &r);
    for (num, zone, rx, mode, name) in [(100, 0, 707_400, 3, "FT8 40 m"), (101, 1, 1_000_000, 2, "WWV"), (102, 1, 2_718_500, 1, "CB 19"), (103, 0, 2_960_000, 0, "10 m calling")] {
        let mut c = ferrite_app::chan::channel(num, zone, rx, name, ferrite_app::slot::DEFAULT_CFG);
        (c.cfg.mode, c.cfg.narrow) = (mode, mode == 1);
        assert!(r.sim.store().put_with_position(c, None));
    }
    r.run("wait 500ms; press DOWN; press DOWN; wait 500ms");
    shot("hf-memories", &r);
    r.run("press SLOT; press OK; wait 500ms; expect screen \"Channel editor\"");
    shot("hf-memory-editor", &r);

    let mut r = Radio::new();
    r.sim.device_mut().selftest.ssb_patch = false;
    r.run("menu 0 3 3; wait 9s; expect screen \"HF mode\"");
    shot("hf-no-ssb-patch", &r);

    let mut r = Radio::new();
    r.event(Event::LinkWrite).wait(400); // the fake link's 2 % a frame
    r.expect_screen("Writing");
    shot("writing-part-way", &r);

    let mut r = Radio::new();
    r.event(Event::Gps).event(Event::Gps); // fix, off, searching
    r.sim.jump(gps);
    r.wait(1000);
    shot("gps-searching", &r);

    let mut r = Radio::new();
    r.run("menu 0 5 3; press OK; home; wait 3s");
    r.sim.app_mut().select_slot(2);
    r.run("down PTT; wait 300ms; up PTT; wait 300ms; expect screen \"Compose message\"; type 43; press DOWN; type 43; wait 1s");
    shot("compose-typed", &r);

    let mut r = Radio::new();
    r.sim.jump(sat);
    r.wait(1000).press(Key::Menu).wait(1000);
    shot("sat-pass", &r);
    r.press(Key::Exit).wait(500);
    r.wait(64 * 60_000).press(Key::Menu).wait(1000); // the ISS up
    shot("sat-pass-up", &r);
    r.press(Key::Digit(0)).wait(1000);
    shot("sat-pointing", &r);

    #[cfg(feature = "radio-rm08")]
    {
        // MENU 0 7 3 6: the drive view, on
        let mut r = Radio::new();
        r.menu("0 7 3 6").knob(1).wait(300);
        r.expect_text("Always").home().wait(1000);
        shot("drive-view", &r);
        // SBAR-9.4: the supply very low, in red (the RT-950's battery is in Low Power Mode by then)
        let mut r = Radio::new();
        r.event(Event::Battery).event(Event::Battery).wait(1000);
        shot("supply-very-low", &r);
    }

    let mut r = Radio::blank();
    r.run("press HASH; press OK; wait 1s; home; wait 4s");
    shot("new-radio-home", &r);
    for (name, title) in [("empty-zones", "Zones"), ("empty-messages", "APRS messages"), ("empty-event-log", "Event log"), ("empty-waypoints", "Waypoints")] {
        r.sim.jump(jump_names().position(|n| n.ends_with(title)).unwrap());
        r.wait(1000);
        shot(name, &r);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// SQL-12: squelch from home while a station is heard: "Noise floor -121 dBm, signal +28 dB" and "Open: you hear it"
/// fit whole (the drop checks the cuts).
#[test]
fn squelch_with_a_station_fits() {
    let mut r = Radio::new();
    r.run("press SLOT; wait 15s; down SIDE1; wait 300ms; knob 1");
    while !r.sim.radio().live.slots[1].squelch_open {
        r.wait(20);
    }
    r.wait(1000).expect_screen("Squelch");
    if let Some(f) = check("state-squelch-open", &r.sim.screen_rgb()) {
        panic!("{f}");
    }
}

/// BOOT-9: the boot screen with a check that failed and its note (not on Ferrite XL: see the boot golden).
#[cfg(not(feature = "ui-rt950xl"))]
#[test]
fn boot_screen_with_a_failed_check_matches_its_golden() {
    use ferrite_ui::boot::{draw, BootInfo, Check, State};
    let checks = [Check { label: "MCU", value: "AT32F403A", state: State::Ok }, Check { label: "BK4829 UHF", value: "no answer", state: State::Fail }];
    let info = BootInfo { version: "v1.0.0", callsign: None, line: None, owner: None, checks: &checks, note: None };
    let mut fb = ferrite_ui::fb::FrameBuffer::new();
    ferrite_ui::widgets::clip_frame();
    draw(&mut fb, &info);
    let px: Vec<u32> = (0..H as i32).flat_map(|y| (0..W as i32).map(move |x| (x, y))).map(|(x, y)| ferrite_sim::simcore::rgb565_to_rgb(fb.at(x, y))).collect();
    if let Some(f) = check("boot-failed-check", &px) {
        panic!("{f}");
    }
}

/// The RM-08's Bluetooth group (MENU 0 3 9) and its device pages, with the module on and two devices found and one
/// saved (the simulator has no module: its state is set as the firmware's UI task would set it).
#[cfg(feature = "bt-audio")]
#[test]
fn bluetooth_screens_match_their_goldens() {
    use ferrite_core::rm08bt::{Dev, Phase, Status, NAME_MAX};
    fn dev(addr: &[u8; 12], name: &[u8]) -> Dev {
        let mut n = [0u8; NAME_MAX];
        n[..name.len()].copy_from_slice(name);
        Dev { addr: *addr, name: n, name_n: name.len() as u8 }
    }
    let shot = |path: &str, knob: i32| {
        let mut r = Radio::new();
        r.home();
        let st = Status { phase: Phase::Ready, found: 2, peer: Some(*b"0A1B2C3D4E5F"), audio: true, ..Status::OFF };
        let a = r.sim.app_mut();
        a.settings_mut().bt = true;
        ferrite_app::z_bluetooth::remember(a.settings_mut(), *b"0A1B2C3D4E5F");
        a.bt_update(st, &[dev(b"0A1B2C3D4E5F", b"Helmet BT"), dev(b"112233445566", b"Car speaker")]);
        r.menu(path);
        if knob != 0 {
            r.knob(knob);
        }
        r.wait(4000); // past the request's toast
        r.sim.screen_rgb()
    };
    let mut failures = Vec::new();
    failures.extend(check("bt-menu-0-3-9", &shot("0 3 9", 0)));
    failures.extend(check("bt-search-devices", &shot("0 3 9 2", 0)));
    failures.extend(check("bt-devices", &shot("0 3 9 3", 0)));
    failures.extend(check("bt-devices-forget", &shot("0 3 9 3", 1)));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
