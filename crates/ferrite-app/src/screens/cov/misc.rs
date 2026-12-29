//! Smaller screens' less-travelled paths: the contacts' options, the link status and write progress, HF mode's
//! recent list, and the advanced menu's recent settings and state words.

use super::*;
use crate::data::Data;
use crate::screens::opts::Of;

fn contact_options(t: &mut T, sel: u16) {
    t.open(Dest::Contacts);
    t.app.screen = Screen::Contacts(crate::screens::contacts::Contacts { cur: crate::screens::lists::Cursor { sel, top: 0 } });
    t.draw();
    t.app.open_screen(Of::Contacts.screen());
    t.draw();
}

/// APRS-40: a contact's Station opens its page when it is heard, else says it isn't; Message writes to it.
#[test]
fn contact_options_run() {
    let mut t = T::new();
    let heard = (0..t.s.contacts()).find(|&i| {
        let c = t.s.contact(i).unwrap();
        (0..t.s.stations()).any(|k| t.s.station(k).unwrap().call.as_bytes() == c.call.as_bytes())
    });
    let unheard = (0..t.s.contacts()).find(|&i| {
        let c = t.s.contact(i).unwrap();
        !(0..t.s.stations()).any(|k| t.s.station(k).unwrap().call.as_bytes() == c.call.as_bytes())
    });
    if let Some(i) = heard {
        contact_options(&mut t, i);
        t.tap(Key::Digit(3));
        t.tap(Key::Menu);
        assert!(matches!(t.screen(), Screen::Aprs(a) if a.station), "{}", t.name());
    }
    if let Some(i) = unheard {
        contact_options(&mut t, i);
        t.tap(Key::Digit(3));
        t.tap(Key::Menu);
        assert!(t.toast().ends_with("/ not in the heard list"), "{}", t.toast());
    }
    assert!(heard.is_some() || unheard.is_some());
    // Message: compose to it
    contact_options(&mut t, 0);
    t.app.screen = Screen::Contacts(crate::screens::contacts::Contacts { cur: Default::default() });
    crate::screens::contacts::sel(&mut t.app, crate::screens::contacts::Sel::Message, &t.s);
    assert_eq!(t.name(), "Compose message");
    assert_eq!(t.s.draft().to.as_bytes(), t.s.contact(0).unwrap().call.as_bytes());
}

/// GPS-36: Use as fixed position with no waypoint under it says none is selected.
#[test]
fn fixed_from_no_waypoint() {
    let mut t = T::new();
    t.app.screen = Screen::Gps(crate::screens::gps::Gps::new(crate::screens::gps::Page::Waypoints));
    let st = crate::chan::Table { zones: &[], channels: &[] };
    crate::screens::contacts::sel(&mut t.app, crate::screens::contacts::Sel::Fixed, &st);
    assert_eq!(t.toast(), "Waypoint / none selected");
}

/// LINK-7, LINK-9: the link status with Bluetooth and the cable connected; the write progress; PTT transmits
/// from the status page.
#[test]
fn link_pages() {
    let mut t = T::ready();
    t.dev.bt = true;
    t.dev.link.cable = true;
    t.dev.link.write_pct = Some(40);
    t.open(Dest::LinkStatus);
    assert_eq!(t.name(), "Link status");
    t.shows("Connected");
    t.shows("Writing, 40 %");
    t.shows("connects by cable or Bluetooth."); // the note whole
    t.ptt(true);
    assert!(matches!(t.screen(), Screen::Transmit(_)), "{}", t.name());
    t.ptt(false);
    t.open(Dest::WriteProgress);
    assert_eq!(t.name(), "Writing");
    t.shows("40 %");
    t.ptt(true);
    assert_eq!(t.name(), "Writing", "no PTT while writing");
    t.ptt(false);
}

/// HF-28, HF-28.1: HF mode's recent list: each frequency in MHz with its mode; # clears it after a confirm.
#[test]
fn hf_recent_list() {
    let mut t = T::new();
    t.open(Dest::HfRecent);
    t.shows("Nothing yet");
    t.app.set.hf.recent[0] = 707_400 | 3 << 28;
    t.app.set.hf.recent[1] = 958_000 | 2 << 28;
    t.draw();
    t.shows("7.074 MHz");
    t.shows("USB");
    t.tap(Key::Hash);
    assert!(matches!(t.screen(), Screen::Confirm(_)), "asked first");
    assert!(crate::screens::hf::recent(&t.app.set.hf).next().is_some(), "nothing cleared yet");
    t.tap(Key::Menu);
    assert_eq!(t.toast(), "Recent list / cleared");
    assert!(crate::screens::hf::recent(&t.app.set.hf).next().is_none());
}

/// MENU-8: the advanced menu's recent settings: \u{25c0}\u{25b6} pick among them, the help names the one picked, OK
/// opens its editor; the group rows' state words (scanning, new events, GPS searching).
#[test]
fn advanced_recent_and_states() {
    let mut t = T::ready();
    t.tap(Key::Menu);
    t.knob(1); // squelch: now a recent setting
    t.tap(Key::Down);
    t.knob(1); // power
    t.tap(Key::Exit);
    t.hold(Key::Menu);
    assert_eq!(t.screen().mockup(), Some("MenuTop.png"));
    t.tap(Key::Up); // onto the recent row
    t.tap(Key::Right);
    t.tap(Key::Left);
    t.shows_start(by_radio!("Changed lately. OK opens ", rm08 = "Changed lately. Push or MENU opens "));
    t.tap(Key::Menu);
    assert!(matches!(t.screen(), Screen::Value(_)), "{}", t.name());
    t.tap(Key::Exit);
    t.app.scan_mask = 1;
    t.app.inbox = 2; // MENU-12.2: APRS counts the unread messages
    t.dev.gps = ferrite_core::msg::GpsState::Searching;
    t.draw();
    if crate::screens::advanced::layout_advanced::VALUE_IN_HELP {
        // the RM-08's menus and Ferrite XL's: a value the row has no room for shows with the help, the selected row's
        t.app.screen = Screen::Advanced(crate::screens::advanced::Advanced { row: 0, from_quick: false });
        t.draw();
    }
    t.shows("Scanning"); // decision 372: the watch beside it no longer fit
    if ferrite_ui::fonts::LARGE {
        // (the RM-08's four rows under Recent: APRS, the fifth, in sight from it)
        t.app.screen = Screen::Advanced(crate::screens::advanced::Advanced { row: 4, from_quick: false });
        t.draw();
    }
    t.shows("2 new");
    if ferrite_ui::panel::W < ferrite_ui::panel::H {
        if crate::screens::advanced::layout_advanced::VALUE_IN_HELP {
            // (Ferrite XL: GPS's value beside its help, selected)
            t.app.screen = Screen::Advanced(crate::screens::advanced::Advanced { row: 5, from_quick: false });
            t.draw();
        }
        t.shows("Searching"); // (the RM-08's menus: five rows at a time, GPS the sixth)
    }
}

/// TX-12.6 (ferrite#549): keyed on the speaker mic, the Transmit screen is drawn once and then left still (its
/// meter, mic level and timeout bar redrawing were heard as noise in the speaker mic's audio); on the radio's own
/// mic it keeps drawing; at the unkey it draws again.
#[test]
fn speaker_mic_key_up_keeps_the_screen_still() {
    use ferrite_core::msg::{MIC_SRC_RADIO, MIC_SRC_SPK};
    for src in [MIC_SRC_SPK, MIC_SRC_RADIO] {
        let mut t = T::ready();
        t.ptt(true);
        assert!(matches!(t.screen(), Screen::Transmit(_)), "{}", t.name());
        t.live.tx.keyed = true;
        t.live.tx.slot = t.app.active;
        t.live.tx.mic_src = src;
        t.live.tx.mic = 20;
        t.draw();
        let first = t.fb.px.clone();
        t.live.tx.mic = 95; // the mic level moves
        t.t += 500;
        t.app.tick(t.t, &t.live, &t.s);
        t.draw();
        let moved = t.fb.px != first;
        assert_eq!(moved, src == MIC_SRC_RADIO, "src {src}: the screen moved {moved}");
        // the unkey: drawn again
        t.live.tx.keyed = false;
        t.ptt(false);
        t.draw();
        assert!(t.fb.px != first, "src {src}: drawn again after the unkey");
    }
}

/// SAT-1.1, ACARS-11.3 (ferrite#758): with the active slot on 18-64 MHz the band relay is on the HF side and these two
/// would hear nothing: refused, saying why, and nothing is sent. With the slot on 2 m they open; the slot going to
/// 18-64 MHz under one closes it the same way.
#[test]
fn no_satellites_or_acars_on_the_hf_side_of_the_relay() {
    use ferrite_core::freq::mhz;
    for (d, name, on, off) in [
        (Dest::Satellites, "Satellites", RadioCmd::SatRx(ferrite_core::msg::SAT_IDLE), RadioCmd::SatRx(0)),
        (Dest::Acars, "ACARS", RadioCmd::AcarsRx(13_155_000), RadioCmd::AcarsRx(0)),
    ] {
        for hf in [mhz(18), 2_840_000, mhz(64) - 500] {
            let mut t = T::ready();
            t.tune(hf);
            t.cmds();
            t.open(d);
            t.wait(200);
            assert_eq!(t.screen(), Screen::Home, "{name} at {hf}");
            assert_eq!(t.toast(), std::format!("{name} / {}", by_radio!("slot is under 64 MHz", rm08 = "slot under 64 MHz")));
            assert!(!t.cmds().contains(&on), "{name} at {hf}: not started");
        }
        let mut t = T::ready();
        t.tune(mhz(145));
        t.open(d);
        t.wait(200);
        assert!(t.cmds().contains(&on), "{name} starts on 2 m");
        t.app.set_vfo(t.app.active, 2_840_000);
        t.wait(200);
        assert_eq!(t.screen(), Screen::Home, "{name}: closed under it");
        assert_eq!(t.toast(), std::format!("{name} / {}", by_radio!("slot is under 64 MHz", rm08 = "slot under 64 MHz")));
        assert!(t.cmds().contains(&off), "{name} stopped");
    }
}

/// ACARS-3.1, ACARS-4.2: on the active slot's frequency with only the messages with text, the heading is the longest it
/// gets: what is shown of it is whole.
#[test]
fn acars_heading_on_the_slot_with_text_only() {
    let mut t = T::ready();
    t.tune(14_653_500);
    t.app.set.acars_freq = crate::acars::SLOT;
    t.app.set.acars_text = true;
    t.open(Dest::Acars);
    t.draw();
    t.shows("Slot A 146.535 AM");
}
