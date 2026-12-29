//! The Status page (SBAR-14): each row's states, the lower rows scrolled to, and HF mode pausing the rest.

use super::*;
use crate::screens::status::Status;
use ferrite_core::gpspower::GpsPhase;
use ferrite_core::msg::{CalState, SlotLive};

fn status(t: &mut T, row: u8) -> String {
    t.app.screen = Screen::Status(Status { row, from_menu: false });
    t.draw();
    t.texts()
}

/// The page with the row of this name selected (the RM-08 has one row less).
fn status_at(t: &mut T, name: &str) -> String {
    let row = super::super::status::row_names().position(|n| n == name).unwrap_or_else(|| panic!("no {name} row"));
    status(t, row as u8)
}

fn open() -> T {
    let mut t = T::ready();
    t.open(Dest::Status);
    assert_eq!(t.name(), "Status");
    assert_eq!(t.screen().mockup(), Some("StatusPage.png"));
    t
}

#[track_caller]
fn has(s: &str, want: &str) {
    assert!(s.contains(want), "{want:?} not on the page: {s}");
}

/// SBAR-14, BOOT-11: transmit Ready once the checks pass; the inbox's count; each scanning slot where it is
/// (one alone with its band); the watch paused; Low Power Mode in Battery Save's place.
#[test]
fn upper_rows() {
    let mut t = open();
    t.dev.selftest.mcu_ok = true;
    t.dev.selftest.cal = CalState::Ok;
    t.app.inbox = 3;
    t.live.slots[1] = SlotLive { freq: ferrite_core::freq::mhz(446), scanning: true, ..Default::default() };
    t.wait(100);
    let s = status(&mut t, 0);
    has(&s, "Ready");
    has(&s, "3 unread");
    has(&s, "B: 446.000 \u{b7} UHF");
    t.live.slots[0] = SlotLive { freq: ferrite_core::freq::mhz(146), scanning: true, ..Default::default() };
    t.wait(100);
    let s = status(&mut t, 0);
    has(&s, "A: 146.000, B: 446.000");
    t.app.paused_until = Some(t.app.now + 60_000);
    has(&status(&mut t, 0), "\u{b7} paused");
    if ferrite_core::model::NO_LPM {
        return; // the RM-08 has no Low Power Mode: `rm08_has_no_power_saving_row`
    }
    t.app.set.lpm = 1; // On
    t.wait(100);
    has(&status_at(&mut t, "Battery Save"), "Low Power Mode");
}

/// SBAR-14 on the RM-08: no Battery Save and no Low Power Mode (PWR-24), so no row for either, whatever is stored.
/// The page showed "Low Power Mode" with 0 7 7 2's stored setting, which does nothing there.
#[test]
fn rm08_has_no_power_saving_row() {
    let mut t = open();
    t.app.set.lpm = 2;
    let saving = |n: &str| n == "Low Power Mode" || n == "Battery Save";
    let on_page = super::super::status::row_names().any(saving);
    assert_eq!(on_page, !ferrite_core::model::NO_LPM);
    if ferrite_core::model::NO_LPM {
        let s = status_at(&mut t, "Beacon");
        assert!(!s.contains("Low Power Mode") && !s.contains("Battery Save"), "{s}");
        // each row still opens its own setting: GPS follows Beacon now
        status_at(&mut t, "GPS");
        t.tap(Key::Menu);
        assert_eq!(t.name(), "GPS position", "{:?}", t.screen());
    }
}

/// GPS-26, BCR-27, SBAR-14: GPS off, asleep, waking; broadcast FM on its slot; the clock not set; the battery's
/// low and cut-off in colour; the key lock; the weather alerts by region and setting.
#[test]
fn lower_rows() {
    let mut t = open();
    t.dev.gps = ferrite_core::msg::GpsState::Off;
    has(&status_at(&mut t, "GPS"), "GPS Off");
    t.dev.gps = ferrite_core::msg::GpsState::Searching;
    t.dev.gps_phase = GpsPhase::Standby(42);
    has(&status_at(&mut t, "GPS"), "Sleep 42 s");
    t.dev.gps_phase = GpsPhase::Waking;
    has(&status_at(&mut t, "GPS"), "Waking");
    t.app.set_vfo(0, ferrite_core::freq::mhz(100) + 50_000);
    t.wait(100);
    has(&status_at(&mut t, "Broadcast"), "WFM 100.5 on A");
    t.dev.clock_min = None;
    has(&status_at(&mut t, "Clock"), "Not set");
    t.dev.battery_low = true;
    t.dev.battery_mv = if ferrite_core::model::FIXED_SUPPLY { 11_400 } else { t.dev.battery_mv }; // the RM-08: 11.4 V
    let s = status_at(&mut t, "Mailbox");
    if ferrite_core::model::FIXED_SUPPLY {
        // the RM-08: the supply's volts and where they turn amber and red
        has(&s, "Supply 11.4 V");
        has(&s, "Supply levels");
        has(&s, if ferrite_ui::fonts::LARGE { "11.7 / 10.6 V" } else { "Amber 11.7 V \u{b7} red <10.6 V" });
        assert!(!s.contains('%'), "no %: {s}");
    } else {
        has(&s, "Battery levels");
        has(&s, "As calibrated");
    }
    has(&s, "Key lock");
    has(&s, "Mailbox");
    assert!(t.px(20, 300, ferrite_ui::gfx::AMBER) > 0, "a low battery in amber");
    t.dev.battery_cutoff = true;
    t.dev.battery_mv = if ferrite_core::model::FIXED_SUPPLY { 10_400 } else { t.dev.battery_mv }; // under 10.6 V
    status_at(&mut t, "Mailbox");
    assert!(t.px(20, 300, ferrite_ui::gfx::RED) > 0, "at the cut-off in red");
    if ferrite_core::model::FIXED_SUPPLY {
        // above the supply sense's range (PA1 at full scale): no number
        t.dev.battery_mv = ferrite_core::model::SUPPLY_ABOVE;
        has(&status_at(&mut t, "Mailbox"), "Supply OK (above 12.3 V)");
    }
    // Weather alerts: US with SAME on; then off; then outside the US and Canada.
    t.app.set.same = true;
    has(&status_at(&mut t, "Weather alerts"), "Weather alerts On");
    t.app.set.same = false;
    has(&status_at(&mut t, "Weather alerts"), "Weather alerts Off");
    t.app.set_region(Some(ferrite_core::txplan::Region::Europe), false);
    has(&status_at(&mut t, "Weather alerts"), "Not in region");
}

/// HF-6, SBAR-18: in HF mode scan, watch, jobs, beacon and weather alerts say they are paused; Broadcast says HF
/// mode.
#[test]
fn hf_mode_pauses() {
    let mut t = open();
    t.app.set.same = true;
    t.open(Dest::HfMode);
    t.wait(100);
    let s = status(&mut t, 0);
    assert!(s.matches("Paused: HF mode").count() >= 4, "{s}");
    has(&status_at(&mut t, "Broadcast"), "HF mode");
    has(&status_at(&mut t, "Weather alerts"), "Paused: HF mode");
}

/// SBAR-14: the Beacon row names the beacon's mode as 0 5 6 1 does: Off, Manual, Every N min, Smart (it read
/// "Off" whatever the mode until 0.8.2).
#[test]
fn beacon_row_follows_the_mode() {
    let mut t = open();
    for (mode, want) in [(0u8, "Off"), (1, "Manual"), (5, "Every 10 min"), (crate::aprs::SMART as u8, "Smart")] {
        let c = crate::aprs::AprsCfg { beacon: mode, ..*t.app.aprs_cfg() };
        t.app.set_aprs(c);
        let s = status_at(&mut t, "Beacon");
        has(&s, want);
    }
}
