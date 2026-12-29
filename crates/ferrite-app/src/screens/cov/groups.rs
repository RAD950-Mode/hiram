//! The settings groups (chapter 11 and appendix A): rows that show their state (the power-on text, the pager's
//! frequency, the log's new count), OK on the power-on text, the calibration's names, Dry TX from the link.

use super::*;
use crate::screens::groups::{self, Group};
use ferrite_core::msg::CalState;
use ferrite_ui::text::Buf;

fn row(t: &T, path: &[u8]) -> String {
    let mut b = Buf::<24>::new();
    groups::wired(&t.app, &t.dev, path, &mut b);
    String::from_utf8_lossy(b.as_bytes()).into_owned()
}

/// BOOT-9: the power-on message row shows its text when Text is chosen; OK on it edits the text.
#[test]
fn power_on_text() {
    let mut t = T::new();
    t.app.set.pon = 2;
    t.app.set.pon_text = crate::settings::Text::EMPTY;
    for &c in b"HELLO" {
        t.app.set.pon_text.push(c);
    }
    assert_eq!(row(&t, &[7, 3, 2]), "HELLO");
    t.open(Dest::Sub(7, 3));
    t.tap(Key::Digit(2));
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Text(x) if x.to == crate::screens::text::TextFor::PowerOn), "{}", t.name());
    assert_eq!(t.app.text.as_bytes(), b"HELLO");
}

/// DEC-4, DEC-18, INBOX-6: the pager row shows its frequency while decoding; the log's row its new count.
#[test]
fn rows_with_state() {
    let mut t = T::new();
    t.app.set.pocsag_on = true;
    t.app.set.pocsag_freq = ferrite_core::freq::mhz(439) + 98_750;
    assert_eq!(row(&t, &[4, 2]), "439.987");
    t.app.log_unread = 3;
    t.open(Dest::Group(4));
    t.shows("3 new");
    assert_eq!(t.screen().mockup(), Some("MenuGroup.png"));
    assert_eq!(Screen::Group(Group { g: 4, sub: 2, row: 0 }).mockup(), None, "a third-level list has none");
}

/// MENU-12.2 (ferrite#907): More's rows say what is new under them: decodes and alerts on Decoders and alerts, messages on
/// APRS. The log's 115 entries once showed on APRS, where nothing was new.
#[test]
fn new_counts_on_their_own_groups() {
    let mut t = T::new();
    let v = |t: &T, i| crate::screens::advanced::group_value(&t.app, 0, &t.dev, i).as_bytes().to_vec();
    (t.app.log_unread, t.app.inbox, t.app.pages_unread) = (115, 0, 0);
    assert_eq!((v(&t, 3), v(&t, 4)), (b"New".to_vec(), std::vec![]), "log entries only: nothing on APRS");
    (t.app.log_unread, t.app.inbox, t.app.pages_unread) = (5, 2, 1);
    assert_eq!((v(&t, 3), v(&t, 4)), (b"New".to_vec(), b"3 new".to_vec()), "the messages, as the envelope counts them");
    t.app.log_unread = 0;
    (t.app.inbox, t.app.pages_unread) = (0, 0);
    assert_eq!((v(&t, 3), v(&t, 4)), (b"Off".to_vec(), std::vec![]), "all read");
}

/// DISP-18: the Colour row's help names colours that are in its list (it once offered Teal, Purple, Pink and White).
#[test]
fn colour_help_names_real_colours() {
    let e = Group { g: 7, sub: 1, row: 1 }.items().get(1).unwrap();
    assert_eq!(e.name(), "Colour");
    let text = groups::Help::Note(e.help()).load();
    let text = core::str::from_utf8(text.as_bytes()).unwrap();
    let list = text.split(": ").nth(1).expect("the colours after the colon").trim_end_matches('.');
    let (names, more) = list.split_once(" and ").unwrap();
    let names: std::vec::Vec<_> = names.split(", ").map(|n| n.split(' ').next().unwrap()).collect();
    for n in &names {
        assert!(crate::settings::COLORS.iter().any(|c| c == *n), "{n} isn't a colour of 0 7 1 2");
    }
    assert_eq!((more, crate::settings::COLORS.iter().count()), ("six more", names.len() + 6));
}

/// CAL-5, CAL-6: the calibration state's names.
#[test]
fn calibration_names() {
    for (c, want) in [
        (CalState::Unknown, "Not checked"),
        (CalState::Ok, "Valid"),
        (CalState::Blank, "Blank: TX locked"),
        (CalState::Invalid, "Invalid: TX locked"),
        (CalState::CrcMismatch, "Changed: TX locked"),
    ] {
        assert_eq!(groups::cal_text(c), want);
    }
}

/// TX-48: Dry TX changes from the radio's own keys only, never the link's remote keys.
#[test]
fn dry_tx_not_from_the_link() {
    let mut t = T::ready();
    if ferrite_core::model::DRY_ONLY {
        // A dry-only radio (the RM-08): on, and neither the link's keys nor the radio's turn it off.
        for remote in [true, false] {
            t.app.remote_in = remote;
            assert!(!groups::change(&mut t.app, &[8, 8, 5], 1));
            groups::reset(&mut t.app, &[8, 8, 5]);
            assert!(t.app.dry_tx());
        }
        return;
    }
    t.app.remote_in = true;
    assert!(!groups::change(&mut t.app, &[8, 8, 5], 1));
    assert!(!t.app.dry_tx());
    t.app.remote_in = false;
    assert!(groups::change(&mut t.app, &[8, 8, 5], 1));
    assert!(t.app.dry_tx());
}

/// MENU-14, TX-48: 8 8 5's two greyed reasons fit: on the help line with the row picked, in the toast a turn
/// shows, and as its value with another row picked.
#[test]
fn dry_tx_reasons_fit() {
    // (a dry-only radio's transmit build: always on)
    let built_why = if ferrite_core::model::DRY_ONLY { groups::DRY_ONLY_WHY } else { "on the radio only" };
    for (built, remote, why) in [(false, false, "not in this build"), (true, true, built_why)] {
        let mut t = T::ready();
        t.dev.tx_built = built; // the app's copy follows the device's each tick
        t.app.radio.tx_built = built;
        t.app.remote_in = remote;
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row: 4 });
        t.draw();
        t.shows(why);
        t.knob(1);
        assert!(t.toast().ends_with(why), "{}", t.toast());
        t.draw();
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row: 0 }); // another row picked: the reason as 5's value
        t.draw();
        // (the RM-08's menus: the reason's start beside the name, all of it beside the help when the row is picked)
        if crate::screens::groups::layout_groups::REASON_ON_ROW {
            t.shows(if ferrite_ui::panel::W > ferrite_ui::panel::H { &why[..6] } else { why });
        }
    }
}

/// SND-15.1: 0 8 8 6 and 0 8 8 7, the transmit filters, are greyed in a receive-only build (UI-RULES 2: shown, not
/// hidden): the reason on the help line, a turn only toasts it and leaves them on; the receive ones still turn.
#[test]
fn snd_15_transmit_filters_greyed_without_transmit() {
    let mut t = T::ready();
    t.dev.tx_built = false; // the app's copy follows the device's each tick
    t.app.radio.tx_built = false;
    // (the rows reached with the keys: the RM-08's menu shows five at a time and follows the focus)
    let land = ferrite_ui::panel::W > ferrite_ui::panel::H;
    for row in [5, 6] {
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row: 0 });
        t.draw();
        for _ in 0..row {
            t.tap(Key::Down);
        }
        t.draw();
        t.shows("receive only");
        t.knob(1);
        assert!(t.toast().ends_with("receive only"), "{}", t.toast());
        t.tap(Key::Up); // another row picked: the reason as the value
        t.draw();
        // (the RM-08's menus: the reason's start beside the name)
        if crate::screens::groups::layout_groups::REASON_ON_ROW {
            t.shows(if land { "receiv" } else { "receive only" });
        }
    }
    assert!(t.app.set.tx_hpf && t.app.set.preemph, "still on");
    for row in [7, 8] {
        t.app.screen = Screen::Group(Group { g: 8, sub: 8, row });
        t.knob(1);
    }
    assert!(!t.app.set.rx_hpf && !t.app.set.deemph, "the receive filters turn");
}

/// DISP-15.9: 0 7 4 7 is greyed while Dim (0 7 4 6) is off, and turns once it is on.
#[test]
fn disp_15_9_dark_after_greyed_without_dim() {
    let mut t = T::ready();
    t.app.screen = Screen::Group(Group { g: 7, sub: 4, row: 6 });
    t.draw();
    t.shows("Dim is off");
    t.knob(1);
    assert_eq!(t.app.set.dim_off, 0, "greyed: Never kept");
    t.app.set.dim = true;
    t.knob(1);
    assert_eq!(t.app.set.dim_off, 1, "1 min");
}

/// SBAR-5: with one unread message in the bar, every screen's title is whole, or a short form of its own: never the
/// start of a word ("My statio") and never missing.
#[test]
fn titles_fit_beside_the_mail_badge() {
    use crate::slot::Item::{self, *};
    use ferrite_ui::fonts::{BODY_B, SBAR_GAP, SBAR_SQUEEZE};
    use ferrite_ui::gfx::text4_width;
    use ferrite_ui::widgets::{CLOCK_HALF, squeeze_name};
    const W: i32 = ferrite_ui::panel::W;
    let gap = if SBAR_SQUEEZE { SBAR_GAP } else { 2 };
    // (the RM-08's landscape bar: `draw_left_land`'s marks, 7 px apart)
    let mail = if W > ferrite_ui::panel::H { 15 + text4_width(b"2", &ferrite_ui::assets::UI_16B) + 7 + 7 } else { 14 + text4_width(b"2", &BODY_B) + SBAR_GAP + gap };
    let room = W / 2 - CLOCK_HALF - 8 - mail;
    let mut to: Vec<Dest> = crate::screens::nav::ALL.to_vec();
    to.extend((1..=9).flat_map(|g| (1..=9).map(move |k| (g, k))).filter(|&(g, k)| !groups::items(g, k).is_empty()).map(|(g, k)| Dest::Sub(g, k)));
    let items: [Item; 13] = [Squelch, Power, RxTone, Tones, Offset, Step, Watch, Channel, BatterySave, Advanced, Mode, BusyLock, Reverse];
    to.extend(items.map(Dest::Value));
    let mut bad = std::collections::BTreeSet::new();
    for d in to {
        let mut t = T::new();
        t.app.open(d);
        let mut b = Buf::<10>::new();
        t.app.screen.title(&t.app, &mut b);
        let name = b.as_bytes();
        if name.is_empty() {
            continue; // home
        }
        let whole = match d {
            Dest::Sub(g, k) => groups::items(g, 0).get(k as usize - 1).map_or("", |e| e.name()),
            Dest::Value(i) => i.label(),
            _ => "",
        };
        let cut = whole.as_bytes().strip_prefix(name).is_some_and(|r| r.first().is_some_and(|&c| c != b' '));
        if cut || squeeze_name(name, room).is_empty() {
            bad.insert(std::format!("{:?}: {:?}", d, String::from_utf8_lossy(name)));
        }
    }
    assert!(bad.is_empty(), "{room} px: {bad:#?}");
}
