//! Bugs found reading files at random (rod 6): a refused key in a full text, the satellites page when the number in
//! view changes, the zone preview's bands.

use super::*;
use crate::chan::{ChannelStore, Name, ZoneId};
use crate::data::{Data, Fix, Sat};
use crate::screens::gps::{Gps, Page};
use crate::screens::msgs::Compose;
use crate::screens::text::{self, TextFor};
use std::cell::Cell;

/// KEY-12: a key a full name has no room for is refused every time it is tapped. Tapped twice within the second it
/// took the last character's place: "ABCDEFGHIJKLMNOP" became "ABCDEFGHIJKLMNOA".
#[test]
fn a_full_name_keeps_its_last_character() {
    let mut t = T::new();
    t.open(Dest::Status);
    text::open(&mut t.app, TextFor::PowerOn, &t.s);
    t.app.text.set(b"ABCDEFGHIJKLMNOP");
    for _ in 0..3 {
        t.tap(Key::Digit(2));
        assert_eq!(t.app.text.as_bytes(), b"ABCDEFGHIJKLMNOP");
    }
    // with the cursor inside, the character before it stays too
    t.tap(Key::Left);
    t.tap(Key::Digit(2));
    t.tap(Key::Digit(2));
    assert_eq!(t.app.text.as_bytes(), b"ABCDEFGHIJKLMNOP");
    // the last letter typed still changes by tapping its key again when it filled the text
    t.app.text.set(b"ABCDEFGHIJKLMNO");
    t.tap(Key::Right);
    t.tap(Key::Digit(2));
    t.tap(Key::Digit(2));
    assert_eq!(t.app.text.as_bytes(), b"ABCDEFGHIJKLMNOB");
}

/// TEXT-5: the same in a message: a key past 67 characters is refused every time, and a recipient of 9 keeps its last.
#[test]
fn a_full_message_keeps_its_last_character() {
    let mut t = T::new();
    t.app.set.predictive = false;
    let mut d = t.s.draft();
    d.to.set(b"VE3KPW-10");
    d.text.set(&[b'x'; 67]);
    t.s.request(crate::data::Op::Draft(d));
    for (field, case) in [(1, 0), (0, 1)] {
        t.open(Dest::Compose);
        t.app.screen = Screen::Compose(Compose { field, case, ..Compose::new() });
        for _ in 0..3 {
            t.tap(Key::Digit(2));
        }
        let d = t.s.draft();
        assert_eq!(d.text.as_bytes(), &[b'x'; 67], "field {field}");
        assert_eq!(d.to.as_bytes(), b"VE3KPW-10", "field {field}");
    }
}

/// A sky of the first `n` satellites.
struct Sky(Cell<u8>);

impl Data for Sky {
    fn version(&self) -> u32 {
        self.0.get() as u32
    }
    fn fix(&self) -> Option<Fix> {
        Sample::sample_fix()
    }
    fn sats(&self) -> u8 {
        self.0.get()
    }
    fn sat(&self, i: u8) -> Option<Sat> {
        (i < self.0.get()).then(|| Sat { prn: 21 + i, snr: 45, used: i % 2 == 0, beidou: i % 3 == 0, elev: 20 + 5 * i, azim: 29 * i as u16, placed: true })
    }
}

impl ChannelStore for Sky {
    fn zones(&self) -> ZoneId {
        0
    }
    fn zone_name(&self, _: ZoneId) -> Option<Name> {
        None
    }
    fn zone_len(&self, _: ZoneId) -> u16 {
        0
    }
    fn zone_at(&self, _: ZoneId, _: u16) -> Option<crate::chan::Channel> {
        None
    }
    fn count(&self) -> u16 {
        0
    }
    fn data(&self) -> &dyn Data {
        self
    }
}

/// GPS-18, DISP-31: from any number of satellites in view to any other, the page is the one drawn from blank: no
/// strip of the old last bar at the right (8 to 12 left 6 px of it), no old number under the RM-08's bars.
#[test]
fn satellite_bars_leave_nothing_behind() {
    let show = |ns: &[u8]| {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        app.screen = Screen::Gps(Gps::new(Page::Satellites));
        let dev = Device { gps: GpsState::Fix, sats: 9, ..Default::default() };
        let (sky, mut fb) = (Sky(Cell::new(0)), FrameBuffer::new());
        for &n in ns {
            sky.0.set(n);
            app.render(&mut fb, &LiveAll::default(), &dev, &sky);
        }
        fb.px
    };
    let mut bad = Vec::new();
    for to in 1..=12 {
        let fresh = show(&[to]);
        for from in 1..=12 {
            let left = show(&[from, to]).iter().zip(&fresh).filter(|(a, b)| a != b).count();
            if left > 0 {
                bad.push((from, to, left));
            }
        }
    }
    assert!(bad.is_empty(), "(from, to, pixels left): {bad:?}");
}

/// One satellite, number 9, used, at 0/0: its place known or not.
struct One(bool);

impl Data for One {
    fn sats(&self) -> u8 {
        1
    }
    fn sat(&self, _: u8) -> Option<Sat> {
        Some(Sat { prn: 9, snr: 23, used: true, beidou: false, elev: 0, azim: 0, placed: self.0 })
    }
}

/// GPS-18.2: a satellite whose place isn't known is counted and has its bar and number, but no dot over the plot's N;
/// one really at 0/0 is drawn there, and the plot is drawn again once the place is known.
/// GPS-18.3: one satellite's bar is a bar, not the page's width.
#[test]
fn a_satellite_without_a_place_has_only_its_bar() {
    let nines = |placed| {
        let (mut app, mut rec) = (App::new(crate::tests::set(), crate::tests::alert()), super::Texts(Vec::new()));
        crate::screens::gps::satellites(&mut app, &mut rec, &One(placed), None);
        assert!(rec.0.iter().any(|t| t.contains("1 in view")), "{:?}", rec.0);
        rec.0.iter().filter(|t| *t == "9").count()
    };
    assert_eq!((nines(true), nines(false)), (2, 1), "the plot's and the bar's; the bar's alone");

    let (mut app, mut fb) = (App::new(crate::tests::set(), crate::tests::alert()), FrameBuffer::new());
    crate::screens::gps::satellites(&mut app, &mut fb, &One(false), None);
    let without = fb.px.clone();
    let blue = |y: i32| (0..ferrite_ui::panel::W).filter(|&x| fb.at(x, y) == ferrite_ui::gfx::BLUE).count() as i32;
    let widest = (0..ferrite_ui::panel::H).map(blue).max().unwrap();
    assert!((12..=crate::screens::gps::BAR_MAX).contains(&widest), "the bar is {widest} px wide");
    crate::screens::gps::satellites(&mut app, &mut fb, &One(true), None);
    assert!(without != fb.px, "its dot comes with its place");
}

/// SAT-5: with no position the tracker says how to give one, and the menu number isn't broken over two lines.
#[test]
fn the_tracker_without_a_position_keeps_the_menu_number_whole() {
    let mut t = T::new();
    t.app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(ferrite_core::sat::data::Live::new(crate::sat::SimSats::new(crate::sat::sample())))));
    t.app.sat_clock(Some(crate::sat::SatUtc::Gps(crate::sat::SIM_T0)), None);
    t.app.open(crate::screens::nav::Dest::Satellites);
    t.app.sat_tick();
    let mut rec = super::Texts(Vec::new());
    t.app.render_texts(&mut rec, &t.live, &t.dev, &t.s);
    assert!(rec.0.iter().any(|s| s == "No position"), "{:?}", rec.0);
    assert!(rec.0.iter().any(|s| s.contains("0 6 9")), "{:?}", rec.0);
}

/// CHAN-27: a zone over four bands with long names says "+1" whole: the count was cut off.
#[test]
fn the_preview_counts_every_band() {
    let t = T::new();
    assert!(t.s.request(crate::data::Op::NewZone));
    let z = t.s.zones() - 1;
    for (i, f) in [12_150_000, 15_680_000, 22_350_000, 44_600_000].into_iter().enumerate() {
        let c = crate::chan::channel(900 + i as u16, z, f, "X", crate::slot::DEFAULT_CFG);
        t.s.apply(crate::chan::ChanWrite::Put { ch: c, from: None });
    }
    let p = crate::screens::zones::preview_zone(&t.app, &t.s, z);
    assert_eq!(String::from_utf8_lossy(p.state.as_bytes()), "air \u{b7} marine \u{b7} 1.25m +1");
}
