//! The Status page (# on home, or MENU 0 0; manual chapter 8, SBAR-13 to SBAR-18; StatusPage mock-up): one
//! row per radio-wide state; OK on a row opens its setting.

use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use super::table::{self, Act, Ctx, Go, Table, Val};
use crate::hints;
use crate::keys::KeyEvent;
use crate::slot::band_name;
use crate::{App, Screen, MENU_TIMEOUT_MS};
use ferrite_core::gpspower::GpsPhase;
use ferrite_core::msg::GpsState;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;
use crate::screens::geometry::status::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Status {
    pub row: u8,
    /// Opened from advanced settings (MENU 0 0; BACK returns there by the BACK stack).
    pub from_menu: bool,
}

/// HF-6: everything else pauses in HF mode.
fn paused(c: &Ctx<()>, b: &mut Buf<40>) -> bool {
    let hf = super::hf::in_hf(c.app);
    if hf {
        b.set(b"Paused: HF mode");
    }
    hf
}

fn on_off(b: &mut Buf<40>, on: bool) -> u16 {
    b.set(if on { b"On".as_slice() } else { b"Off" });
    TEXT
}

/// The rows' names in order (tests).
#[cfg(test)]
pub(crate) fn row_names() -> impl Iterator<Item = &'static str> {
    ROWS.iter().map(|r| r.0)
}

/// One row less on the RM-08, which has no Battery Save and no Low Power Mode.
const N: usize = ALL.len() - crate::NO_BSAVE as usize;
/// The Battery Save row, the one left out there.
const BSAVE: usize = 8;

/// `all` without [`BSAVE`] where there is no Battery Save.
const fn shown<T: Copy>(all: &[T; ALL.len()]) -> [T; N] {
    let mut out = [all[0]; N];
    let mut i = 0;
    while i < N {
        out[i] = all[i + (crate::NO_BSAVE && i >= BSAVE) as usize];
        i += 1;
    }
    out
}

const ROWS: [(&str, Val<()>); N] = shown(&ALL);
const GO: [Go; N] = shown(&GO_ALL);

/// The Status page's rows (SBAR-14) and where OK on each goes (SBAR-15).
const ALL: [(&str, Val<()>); 20] = [
    // SBAR-14: why transmit is locked, if it is (BOOT-11).
    ("Transmit", |c, b| match super::info::tx_lock(c.dev) {
        None => {
            b.set(b"Ready");
            GREEN
        }
        Some(why) => {
            b.set(why.as_bytes());
            AMBER
        }
    }),
    ("Region", |c, b| {
        b.set(c.app.set.region_name().as_bytes());
        TEXT
    }),
    ("Extend TX", |c, b| on_off(b, c.app.set.extend_tx)),
    ("Inbox", |c, b| {
        if c.app.badge() == 0 {
            b.set(b"Empty");
        } else {
            let _ = uwrite!(b, "{} unread", c.app.badge());
        }
        TEXT
    }),
    ("Scan", |c, b| {
        if paused(c, b) {
            return AMBER;
        }
        // Decision 63: where each scan is now.
        let n = c.live.slots.iter().filter(|l| l.scanning).count();
        for (s, l) in c.live.slots.iter().enumerate().filter(|(_, l)| l.scanning) {
            if !b.is_empty() {
                b.push(b", ");
            }
            if n == 3 {
                b.push(&w::LETTERS[s..s + 1]); // the row holds two frequencies
                continue;
            }
            let _ = uwrite!(b, "{}: ", w::LETTERS[s] as char);
            b.push(w::freq3(l.freq).as_bytes());
            if n == 1 {
                b.push(" \u{b7} ".as_bytes());
                b.push(band_name(l.freq).as_bytes());
            }
        }
        if b.is_empty() {
            b.set(b"Off");
        }
        TEXT
    }),
    ("Watch", |c, b| {
        if paused(c, b) {
            return AMBER;
        }
        if c.app.relay_mask != 0 {
            b.set(b"Off: HF needs the relay"); // SBAR-17, WATCH-11.3
            return TEXT;
        }
        b.set(WATCH_TEXT[c.app.watch as usize % 3].as_bytes());
        if c.app.paused_until.is_some() {
            b.push(" \u{b7} paused".as_bytes());
        }
        TEXT
    }),
    ("Jobs", |c, b| {
        if paused(c, b) {
            return AMBER;
        }
        b.set(b"None");
        TEXT
    }),
    // SBAR-14: the beacon's mode as 0 5 6 1 names it ("Off", "Manual", "Every 10 min", "Smart"); it said "Off"
    // whatever the mode until 0.8.2 (a stub from before beacons were built).
    ("Beacon", |c, b| {
        if paused(c, b) {
            return AMBER;
        }
        c.app.beacon_mode_text(b);
        TEXT
    }),
    ("Battery Save", |c, b| {
        if c.app.low_power() {
            b.set(b"Low Power Mode"); // PWR-24.6: its own cycle in place of the level
            return TEXT;
        }
        let mut t = Buf::<16>::new();
        c.app.item_text(crate::slot::Item::BatterySave, true, &mut t);
        b.set(t.as_bytes());
        TEXT
    }),
    ("GPS", |c, b| {
        // GPS-26: the module asleep between fixes, and when it wakes (the row is short: "Fix · sleep 42 s").
        match (c.app.gps_shown(c.dev), c.dev.gps_phase) {
            (GpsState::Off, _) => b.set(b"Off"),
            (GpsState::Fix, GpsPhase::Standby(s)) => {
                let _ = uwrite!(b, "Fix \u{b7} sleep {} s", s);
            }
            (_, GpsPhase::Standby(s)) => {
                let _ = uwrite!(b, "Sleep {} s", s);
            }
            (_, GpsPhase::Waking) => b.set(b"Waking"),
            (GpsState::Searching, _) => b.set(b"Searching"),
            (GpsState::Fix, _) => {
                let _ = uwrite!(b, "Fix \u{b7} {} sats", c.dev.sats);
            }
        }
        TEXT
    }),
    // Decision 63: the broadcast receiver's state.
    ("Broadcast", |c, b| {
        if c.app.radio.fm_on {
            let f = c.app.fm_freq() as u32;
            let _ = uwrite!(b, "WFM {}.{}", f / 100, f % 100 / 10);
            if let Some(s) = c.app.bcast_slot() {
                let _ = uwrite!(b, " on {}", w::LETTERS[s as usize % 3] as char); // BCR-27
            }
        } else if c.app.radio.mode == super::activity::Mode::Hf {
            b.set(b"HF mode");
        } else {
            b.set(b"Off");
        }
        TEXT
    }),
    // Decision 63: where the clock comes from.
    ("Clock", |c, b| {
        match c.dev.clock_min {
            None => b.set(b"Not set"),
            Some(_) if c.app.set.clock_gps && c.dev.gps == GpsState::Fix => b.set(b"From GPS"),
            Some(_) => b.set(b"Set by hand"),
        }
        TEXT
    }),
    ("Bluetooth", |c, b| {
        if c.app.set.kiss_waits_bt() {
            b.set(b"Off: KISS needs it"); // KISS-6.3: OK opens 0 9 2, where it is turned on
            return AMBER;
        }
        b.set(if c.dev.bt { b"Connected".as_slice() } else if c.app.bt_on() { b"On" } else { b"Off" });
        TEXT
    }),
    // SND-12: a speaker mic in the side connector (the internal speaker and mic are off).
    ("Speaker mic", |c, b| {
        b.set(if c.dev.spkmic { b"Connected".as_slice() } else { b"None" });
        TEXT
    }),
    // On a fixed supply (the RM-08): the supply's volts, no % (`supply_row`).
    (if ferrite_core::model::FIXED_SUPPLY { "Supply" } else { "Battery" }, |c, b| {
        if const { ferrite_core::model::FIXED_SUPPLY } {
            return supply_row(c, b);
        }
        let d = c.dev;
        if d.battery_settling {
            b.set(b"--"); // SBAR-9.3 (#658): the power-up reading is still climbing
        } else {
            let _ = uwrite!(b, "{}%", d.battery_pct); // volts are on About
        }
        if d.battery_cutoff {
            RED
        } else if d.battery_low {
            AMBER
        } else {
            TEXT
        }
    }),
    // Decision 63: where the battery's warning and cut-off levels come from.
    (if ferrite_core::model::FIXED_SUPPLY { "Supply levels" } else { "Battery levels" }, |_, b| {
        if const { ferrite_core::model::FIXED_SUPPLY } {
            return supply_levels(b);
        }
        b.set(b"As calibrated"); // PWR-20: this radio's own gauge (0xF200)
        SUB
    }),
    // KEY-14: locked, what the lock covers
    ("Key lock", |c, b| {
        match c.app.lock_mode() {
            None => on_off(b, false),
            Some(m) => {
                b.set(m.name().as_bytes());
                TEXT
            }
        }
    }),
    // VOX-1: VOX shows here when on.
    ("VOX", |c, b| on_off(b, c.app.set.vox)),
    // SBAR-18: paused in HF mode; WX-3: US and Canada only.
    ("Weather alerts", |c, b| {
        if !c.app.set.wx_region() {
            b.set(b"Not in region");
            SUB
        } else if !c.app.set.same {
            on_off(b, false)
        } else if paused(c, b) {
            AMBER
        } else {
            on_off(b, true)
        }
    }),
    // Chapter 38: the packet mailbox (no menu number: it is reached from here).
    ("Mailbox", |_, b| on_off(b, false)),
];

const GO_ALL: [Go; ALL.len()] = [
    Go::Open(Dest::Group(8)),
    Go::Open(Dest::Group(9)),
    Go::Open(Dest::Group(8)),
    Go::Open(Dest::EventLog),
    Go::Open(Dest::Group(2)), // Scan: scanning's own group
    Go::Quick(6),
    Go::Later, // Jobs: nothing to set
    Go::Open(Dest::Sub(5, 6)),
    Go::Quick(8),
    Go::Open(Dest::GpsPosition),
    Go::Open(Dest::Sub(2, 6)), // the broadcast's settings (decision 352: no FM screen)
    Go::Open(Dest::Group(6)),
    Go::Open(Dest::Sub(9, 2)),
    Go::Later, // Speaker mic: nothing to set
    Go::Open(Dest::Sub(7, 7)),
    Go::Open(Dest::Calibration), // the levels come from it (PWR-20)
    Go::Open(Dest::Sub(9, 1)),
    Go::Open(Dest::Sub(8, 2)),
    Go::Open(Dest::Sub(4, 5)),
    Go::Open(Dest::Mailbox),
];

pub(crate) const PAGE: Table<()> = Table { rows: &ROWS, go: &GO, y: 20 + w::TOP_DY as i16, h: ROW_H, style: STYLE }; // (the RM-08: 17 px rows keep eleven in sight under its taller bars)

impl View for Status {
    fn name(self) -> &'static str {
        "Status"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("StatusPage.png")
    }

    fn timeout(self) -> Option<u32> {
        Some(MENU_TIMEOUT_MS)
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        match table::key(app, &PAGE, self.row, e) {
            Act::Move(row) => app.screen = Screen::Status(Status { row, ..self }),
            Act::Back => app.back(),
            Act::Opened | Act::None => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        app.screen = Screen::Status(Status { row: table::knob(&PAGE, self.row, d), ..self });
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.table(lcd, &PAGE, cx.live, cx.dev, &(), Some(self.row));
    }

    fn hints(self, _: &App) -> Hints {
        hints!(UD "Move", "OK" "Open", "BACK" "Back")
    }
}


/// The Supply row on a fixed supply (the RM-08): its volts, amber at or below the amber level, red under the red.
#[inline(always)]
fn supply_row(c: &Ctx<()>, b: &mut Buf<40>) -> u16 {
    let mv = c.dev.battery_mv;
    if ferrite_core::model::supply_above(mv) {
        above_text(b); // PA1 at full scale: no number
        return TEXT;
    }
    let dv = ferrite_core::model::decivolts(mv);
    let _ = uwrite!(b, "{}.{} V", dv / 10, dv % 10);
    match ferrite_core::model::MODEL.supply.tier(mv) {
        0 => TEXT,
        1 => AMBER,
        _ => RED,
    }
}

/// A fixed supply above its sense's range: "OK (above 12.3 V)" (`ferrite_core::model::SUPPLY_TOP_MV`).
#[inline(always)]
pub(crate) fn above_text<const N: usize>(b: &mut Buf<N>) {
    let dv = ferrite_core::model::decivolts(ferrite_core::model::SUPPLY_TOP_MV);
    let _ = uwrite!(b, "OK (above {}.{} V)", dv / 10, dv % 10);
}

/// The Supply levels row on a fixed supply: where the volts turn amber and red (`ferrite_core::model`).
#[inline(always)]
fn supply_levels(b: &mut Buf<40>) -> u16 {
    if let ferrite_core::model::Supply::Fixed13v8 { amber_mv, red_mv } = ferrite_core::model::MODEL.supply {
        let (a, r) = (ferrite_core::model::decivolts(amber_mv), ferrite_core::model::decivolts(red_mv));
        if SHORT_LEVELS {
            // (the RM-08's 16 px row: the amber and red levels alone, "11.7 / 10.6 V")
            let _ = uwrite!(b, "{}.{} / {}.{} V", a / 10, a % 10, r / 10, r % 10);
        } else {
            let _ = uwrite!(b, "Amber {}.{} V \u{b7} red <{}.{} V", a / 10, a % 10, r / 10, r % 10);
        }
    }
    SUB
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_core::msg::{Device, LiveAll};
    use ferrite_core::txplan::Region;

    fn region_row(app: &App) -> Buf<40> {
        let mut b = Buf::new();
        let (live, dev) = (LiveAll::default(), Device::default());
        (ROWS[1].1)(&Ctx { app, live: &live, dev: &dev, x: &() }, &mut b);
        b
    }

    /// The Region row is the one radio-wide setting (setup, MENU 0 9 4), never a copy of its own.
    #[test]
    fn region_row_reads_the_settings() {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        assert_eq!(ROWS[1].0, "Region");
        assert_eq!(region_row(&app).as_bytes(), b"Not set");
        app.settings_mut().set_region(Some(Region::Uk));
        assert_eq!(region_row(&app).as_bytes(), app.settings().region_name().as_bytes());
        assert_ne!(region_row(&app).as_bytes(), b"Not set");
    }

    /// SBAR-15: OK on a row with a setting opens it; only those with none say so.
    #[test]
    fn every_row_with_a_setting_opens_it() {
        let later: std::vec::Vec<_> = ROWS.iter().zip(&GO).filter(|(_, g)| matches!(g, Go::Later)).map(|(r, _)| r.0).collect();
        assert_eq!(later, ["Jobs", "Speaker mic"]);
    }

    /// SBAR-14: Bluetooth on with nothing connected says On, not Off.
    #[test]
    fn bluetooth_on_with_nobody_connected() {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        let i = ROWS.iter().position(|r| r.0 == "Bluetooth").unwrap();
        for (bt, dev_bt, want) in [(false, false, "Off"), (true, false, "On"), (true, true, "Connected")] {
            app.settings_mut().bt = bt;
            let (mut b, live, dev) = (Buf::<40>::new(), LiveAll::default(), Device { bt: dev_bt, ..Device::default() });
            (ROWS[i].1)(&Ctx { app: &app, live: &live, dev: &dev, x: &() }, &mut b);
            assert_eq!(b.as_bytes(), want.as_bytes());
        }
    }

    /// KISS-6.3 (ferrite#885): KISS on Bluetooth with Bluetooth off waits, and the Bluetooth row says so in amber
    /// (OK opens 0 9 2, where it is turned on); with KISS off or on the cable, or Bluetooth on, the row is as before.
    #[test]
    fn bluetooth_row_says_kiss_waits_for_it() {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        let i = ROWS.iter().position(|r| r.0 == "Bluetooth").unwrap();
        assert!(matches!(GO[i], Go::Open(Dest::Sub(9, 2))), "OK opens Bluetooth's settings");
        for (bt, port, want, colour) in [
            (false, 2, "Off: KISS needs it", AMBER),
            (false, 0, "Off", TEXT),
            (false, 1, "Off", TEXT),
            (true, 2, "On", TEXT),
        ] {
            (app.settings_mut().bt, app.settings_mut().kiss_port) = (bt, port);
            let (mut b, live, dev) = (Buf::<40>::new(), LiveAll::default(), Device::default());
            let c = (ROWS[i].1)(&Ctx { app: &app, live: &live, dev: &dev, x: &() }, &mut b);
            assert_eq!((b.as_bytes(), c), (want.as_bytes(), colour), "Bluetooth {bt}, KISS port {port}");
        }
    }

    /// SND-12.6: the speaker mic row follows the input task's detect.
    #[test]
    fn speaker_mic_row() {
        let app = App::new(crate::tests::set(), crate::tests::alert());
        let i = ROWS.iter().position(|r| r.0 == "Speaker mic").expect("a Speaker mic row");
        assert!(matches!(GO[i], Go::Later));
        let row = |on: bool| {
            let mut b = Buf::<40>::new();
            let live = LiveAll::default();
            let dev = Device { spkmic: on, ..Device::default() };
            (ROWS[i].1)(&Ctx { app: &app, live: &live, dev: &dev, x: &() }, &mut b);
            b
        };
        assert_eq!(row(false).as_bytes(), b"None");
        assert_eq!(row(true).as_bytes(), b"Connected");
    }

    /// VOX-1: VOX is off by default; when on, it shows on the Status page.
    #[test]
    fn vox_row() {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        let i = ROWS.iter().position(|r| r.0 == "VOX").expect("a VOX row");
        let row = |app: &App| {
            let mut b = Buf::<40>::new();
            let (live, dev) = (LiveAll::default(), Device::default());
            (ROWS[i].1)(&Ctx { app, live: &live, dev: &dev, x: &() }, &mut b);
            b
        };
        assert_eq!(row(&app).as_bytes(), b"Off");
        app.settings_mut().vox = true;
        assert_eq!(row(&app).as_bytes(), b"On");
    }
}
