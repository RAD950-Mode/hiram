//! The map (APRS-60): where the marks go, the scale, the units, each key, the filter, what is said when there is no
//! position or nothing to show, and the page at its fullest.

use super::*;
use crate::chan::{ChanWrite, Channel, ChannelStore, Name, ZoneId};
use crate::data::{Data, Fix, Pos, Station, Sym};
use crate::screens::geometry::map::R;
use crate::screens::map::{Map, Page};
use crate::screens::zones::NearList;
use crate::screens::View;
use ferrite_ui::text::Buf;

/// A store of its own: any stations and channels, around (0, 0) where a degree is as long either way.
struct Around {
    at: Option<Pos>,
    stations: Vec<Station>,
    chans: Vec<(Channel, Pos)>,
}

/// `east`, `north` metres from (0, 0).
fn off(east: i32, north: i32) -> Pos {
    let f = |m: i32| (m as i64 * 10_000_000 / 111_195) as i32;
    Pos { lat: f(north), lon: f(east) }
}

fn station(call: &str, ago_s: u32, pos: Pos) -> Station {
    Station { call: Buf::from(call.as_bytes()), sym: Sym::Car, pos: Some(pos), ago_s, via: Buf::new(), course: None, alt_m: None, times: 1, device: None, mic_e: 0, comment: Buf::new(), msg: Buf::new(), msg_min: None, msg_to: Default::default(), fx25: None }
}

fn chan(num: u16, name: &str, pos: Pos) -> (Channel, Pos) {
    let mut n = [0; 16];
    n[..name.len()].copy_from_slice(name.as_bytes());
    (Channel { num, zone: 0, rx: 14_694_000, name: n, cfg: crate::slot::DEFAULT_CFG, flags: 0, tones: 0 }, pos)
}

impl Data for Around {
    fn fix(&self) -> Option<Fix> {
        self.at.map(|pos| Fix { pos, ..Sample::sample_fix().unwrap() })
    }
    fn stations(&self) -> u16 {
        self.stations.len() as u16
    }
    fn station(&self, i: u16) -> Option<Station> {
        self.stations.get(i as usize).copied()
    }
}

impl ChannelStore for Around {
    fn data(&self) -> &dyn Data {
        self
    }
    fn zones(&self) -> ZoneId {
        1
    }
    fn zone_name(&self, _: ZoneId) -> Option<Name> {
        None
    }
    fn zone_len(&self, _: ZoneId) -> u16 {
        self.chans.len() as u16
    }
    fn zone_at(&self, z: ZoneId, i: u16) -> Option<Channel> {
        self.chans.get(i as usize).filter(|_| z == 0).map(|c| c.0)
    }
    fn count(&self) -> u16 {
        self.chans.len() as u16
    }
    fn position(&self, num: u16) -> Option<Pos> {
        self.chans.iter().find(|c| c.0.num == num).map(|c| c.1)
    }
}

fn around(stations: Vec<Station>, chans: Vec<(Channel, Pos)>) -> Around {
    Around { at: Some(off(0, 0)), stations, chans }
}

/// The page `m` makes in `s`.
fn page(t: &T, m: Map, s: &Around) -> Page {
    let mut p = Page::empty();
    let mut near = NearList::NONE;
    let near = near.fresh_km(s, false);
    m.page(&t.app, s, &near, s.at.unwrap(), &mut p);
    p
}

/// The readback's map line.
fn line(t: &T) -> String {
    t.readback().into_iter().find(|l| l.starts_with("map ")).unwrap_or_else(|| panic!("no map line in {}", t.ui()))
}

/// The value of `k="..."` on the map line.
fn said(t: &T, k: &str) -> String {
    let l = line(t);
    let at = l.find(&std::format!("{k}=\"")).unwrap_or_else(|| panic!("no {k} in {l}")) + k.len() + 2;
    l[at..].split('"').next().unwrap().into()
}

/// APRS-60.1: north is up and east right, at the distance the rings say: 15 km rings, a station 15 km away on the
/// outer ring, 5 km on the inner one.
#[test]
fn placed_by_bearing_and_distance() {
    let t = T::new();
    let r = R as i8;
    for (e, n, want) in [(0, 14_990, (0, r)), (14_990, 0, (r, 0)), (0, -14_990, (0, -r)), (-14_990, 0, (-r, 0)), (0, 5_000, (0, (R as f32 / 3.0).round() as i8))] {
        let s = around(std::vec![station("VE3AAA", 60, off(e, n)), station("VE3FAR", 60, off(10_600, 10_600))], Vec::new());
        let p = page(&t, Map::at_station(b"VE3AAA"), &s);
        let ((x, y, _), beyond) = p.placed().0.unwrap();
        assert_eq!((x, y, beyond), (want.0, want.1, None), "{e} m east, {n} m north");
        let (x, y, _) = p.placed().1[0];
        assert!(x > 0 && x == y, "north-east: right and up alike, {x} {y}");
    }
}

/// APRS-60.2: the scale starts at the closest that holds the farthest one, in round steps of the user's units; the
/// knob and up/down zoom a step (clockwise and up in) and it stays; the ends stop, 150 at most.
#[test]
fn scale_fits_then_the_knobs() {
    let mut t = T::ready();
    t.open(Dest::Map);
    assert_eq!(said(&t, "rings"), "30 60 90 km", "the sample's farthest is 63 km off");
    t.shows("90 km");
    t.reads(r##""^v" "Zoom""##);
    t.knob(1);
    assert_eq!(said(&t, "rings"), "20 40 60 km");
    t.tap(Key::Up);
    assert_eq!(said(&t, "rings"), "10 20 30 km", "up zooms in, as clockwise");
    t.tap(Key::Down);
    assert_eq!(said(&t, "rings"), "20 40 60 km");
    (0..20).for_each(|_| t.knob(1));
    assert_eq!(said(&t, "rings"), "0.5 1 1.5 km");
    (0..20).for_each(|_| t.knob(-1));
    assert_eq!(said(&t, "rings"), "50 100 150 km", "150 at most");
    t.shows("150 km");
}

/// APRS-60.2: miles and nautical miles: round numbers in them, the places at the same true distance.
#[test]
fn scale_in_each_unit() {
    let mut t = T::ready();
    let s = around(std::vec![station("VE3AAA", 60, off(0, 24_000))], Vec::new());
    for (u, unit, ring) in [(0, "km", 30_000), (1, "mi", 24_140), (2, "nmi", 27_780)] {
        t.app.settings_mut().units = u;
        t.open(Dest::Map);
        assert!(said(&t, "rings").ends_with(&std::format!(" {unit}")), "{}", line(&t));
        let ((_, y, _), _) = page(&t, Map::new(), &s).placed().0.unwrap();
        assert!((y as i32 - 24_000 * R / ring).abs() <= 1, "{unit}: {y} px of {R}");
        t.tap(Key::Exit);
    }
}

/// APRS-60.3: ◀▶ go from the nearest out and round, each with its name, distance and bearing; the one picked stays
/// picked when the scale or the list's order changes.
#[test]
fn arrows_step_nearest_to_farthest() {
    let mut t = T::ready();
    t.open(Dest::Map);
    let metres = |s: &str| {
        let n: f32 = s.trim_end_matches("km").trim_end_matches('m').trim().parse().unwrap();
        if s.ends_with("km") { n * 1000.0 } else { n }
    };
    let mut seen = Vec::new();
    for _ in 0..15 {
        seen.push((said(&t, "name"), metres(&said(&t, "dist"))));
        t.tap(Key::Right);
    }
    assert_eq!(said(&t, "name"), seen[0].0, "round after 10 stations and 5 channels: {seen:?}");
    assert!(seen.windows(2).all(|w| w[0].1 <= w[1].1 + 51.0), "nearest to farthest: {seen:?}");
    let mut names: Vec<_> = seen.iter().map(|s| &s.0).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 15, "each once: {seen:?}");
    t.tap(Key::Left);
    assert_eq!(said(&t, "name"), "VE3TOS-5", "round to the farthest");
    t.shows("VE3TOS-5");
    t.shows("63 km");
    t.knob(1);
    t.s.aprs_tick(3600, true, true);
    t.wait(100);
    assert_eq!(said(&t, "name"), "VE3TOS-5", "still, with the scale and the list changed");
}

/// APRS-60.4: OK on a station opens its page, BACK returns to the map with it picked; on a channel it goes on the
/// active slot, then home with a toast.
#[test]
fn ok_opens_or_tunes() {
    let mut t = T::ready();
    t.open(Dest::Map);
    t.app.screen = Screen::Map(Map::at_station(b"VA3RTX"));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!(t.name(), "APRS station");
    t.shows("VA3RTX");
    t.app.screen = Screen::Map(Map::at_channel(14));
    t.wait(100);
    let (name, a) = (said(&t, "name"), t.app.active as usize);
    assert!(said(&t, "more").ends_with(" MHz"), "{}", line(&t));
    t.tap(Key::Menu);
    assert_eq!(t.app.active as usize, a, "the active slot never changes by itself");
    assert_eq!(t.name(), "Home");
    assert_eq!(t.toast(), std::format!("Slot {} / {name}", ["A", "B", "C"][a]));
    assert_eq!(t.app.slots[a].freq(), t.s.get(14).unwrap().rx);
}

/// APRS-60.4, APRS-60.5, KEY-9: the hint bar has OK's hint first, at the left where the key is, and # named, whatever is
/// picked, on every radio; ◀▶'s hint is on the page. With nothing to pick only the keys that do something.
#[test]
fn hints_name_ok_first_and_hash() {
    let mut t = T::ready();
    t.open(Dest::Map);
    for (m, word) in [(Map::at_station(b"VA3RTX"), "Open"), (Map::at_channel(14), "Tune")] {
        t.app.screen = Screen::Map(m);
        t.wait(100);
        let line = t.readback().into_iter().find(|l| l.starts_with("hints ")).unwrap();
        let ok = ferrite_ui::widgets::shown_key("OK");
        assert_eq!(line, std::format!("hints \"{ok}\" \"{word}\" \"^v\" \"Zoom\" \"#\" \"Filter\""));
        t.shows("Next");
    }
    t.s.hide_positions(true);
    t.taps(&[Key::Hash, Key::Hash]);
    t.app.screen = Screen::Map(Map { show: crate::screens::map::CHANNELS, ..Map::new() });
    t.wait(100);
    t.reads(r##"hints "^v" "Zoom" "#" "Filter""##);
    t.hides("Next");
}

/// The map on channel 14 with C the active APRS slot, A on 146.52 and B on a channel; OK pressed, so it asks.
fn asking() -> T {
    let mut t = T::ready();
    t.app.set_vfo(0, 14_652_000);
    t.app.set_channel(1, 0, 0, &t.s);
    t.app.set_aprs_mode(true);
    t.app.select_slot(2);
    assert!(t.app.aprs_slot(2));
    t.open(Dest::Map);
    t.app.screen = Screen::Map(Map::at_channel(14));
    t.wait(100);
    t.cmds();
    t.tap(Key::Menu);
    assert!(line(&t).ends_with(" ask=A"), "{}", line(&t));
    assert_eq!((t.name(), t.app.active), ("Map", 2), "asked, nothing changed");
    t
}

/// The slots' own settings, to see that nothing changed.
fn slots(t: &T) -> Vec<(u32, bool, u8)> {
    (0..3).map(|s| (t.app.slots[s].freq(), t.app.slots[s].on_channel(), t.app.active)).collect()
}

/// APRS-60.4, decision 81 (ferrite#905): OK on a channel with the APRS slot active asks "Slot A or B?", with what each
/// is on; OK tunes the one marked and makes it the active one, then home with the toast.
#[test]
fn from_the_aprs_slot_it_asks_which() {
    let rx = T::ready().s.get(14).unwrap().rx;
    for (keys, slot) in [(&[][..], 0u8), (&[Key::Down], 1), (&[Key::Up, Key::Up], 0), (&[Key::Digit(2)], 1), (&[Key::Digit(2), Key::Digit(1)], 0), (&[Key::Slot], 1), (&[Key::Right], 1)] {
        let mut t = asking();
        t.shows("Slot A or B?");
        t.shows("A  146.52");
        let b = t.app.slots[1].ch.unwrap();
        t.shows(core::str::from_utf8(b.name()).unwrap());
        t.reads(r##"hints "OK" "Tune" "^v" "Choose" "BACK" "Cancel""##);
        let before = slots(&t);
        t.taps(keys);
        assert!(line(&t).ends_with([" ask=A", " ask=B"][slot as usize]), "{keys:?}: {}", line(&t));
        assert_eq!(slots(&t), before, "{keys:?}: marking changes nothing");
        t.tap(Key::Menu);
        assert_eq!((t.name(), t.app.active), ("Home", slot), "{keys:?}");
        assert_eq!(t.app.slots[slot as usize].freq(), rx);
        assert_eq!(t.app.slots[1 - slot as usize].freq(), before[1 - slot as usize].0, "the other as it was");
        assert!(t.toast().starts_with(["Slot A / ", "Slot B / "][slot as usize]), "{}", t.toast());
        let c = t.cmds();
        assert!(c.contains(&RadioCmd::Active(slot)) && c.contains(&RadioCmd::TuneSlot { slot, freq: rx }), "{c:?}");
    }
    // the knob, a click a row, round at the ends
    let mut t = asking();
    t.knob(1);
    assert!(line(&t).ends_with(" ask=B"));
    t.knob(1);
    assert!(line(&t).ends_with(" ask=A"));
    assert_eq!(said(&t, "rings"), said(&asking(), "rings"), "not the zoom");
}

/// APRS-60.4: BACK closes the question with nothing changed, the map as it was before it (every pixel); the map under
/// it waits meanwhile, and # and the zoom do nothing.
#[test]
fn back_cancels_the_question() {
    let mut t = asking();
    let before = slots(&t);
    let l = line(&t);
    t.taps(&[Key::Hash, Key::Star, Key::Digit(3)]);
    assert_eq!(line(&t), l);
    let boxed = t.fb.px.clone();
    t.dev.clock_min = Some(15 * 60); // what redraws the map
    t.wait(200);
    let content = ferrite_ui::panel::W as usize * ferrite_ui::widgets::SBAR_H as usize;
    assert!(t.fb.px[content..] == boxed[content..], "still under the box");
    t.tap(Key::Exit);
    assert_eq!((t.name(), slots(&t)), ("Map", before));
    assert!(!line(&t).contains("ask="), "{}", line(&t));
    assert!(!t.cmds().iter().any(|c| matches!(c, RadioCmd::Active(_) | RadioCmd::TuneSlot { .. })));
    let after = t.fb.px.clone();
    t.app.redraw_all();
    t.draw();
    assert!(after == t.fb.px, "the map whole where the box was");
}

/// APRS-60.4 at its edges: an off slot is tuned and stays off, and the toast says so (HOME-15.1); a scan on the one
/// picked ends; while transmitting nothing changes; locked keys do nothing (KEY-14); a channel deleted meanwhile, or the
/// position lost, closes the question; an HF-only channel opens HF mode without asking (CHAN-26).
#[test]
fn the_question_at_its_edges() {
    let rx = T::ready().s.get(14).unwrap().rx;
    // off
    let mut t = asking();
    t.app.off = 0b010;
    t.draw();
    t.shows("B  Off");
    t.taps(&[Key::Down, Key::Menu]);
    assert_eq!((t.app.active, t.app.slots[1].freq(), t.app.slot_off(1)), (1, rx, true));
    assert_eq!(t.toast(), "Slot B is off / * turns it back on");
    // scanning, with "Last hit" on: the channel asked for, not the hit
    let mut t = asking();
    t.app.set.scan_return_hit = true;
    t.live.slots[0].scanning = true;
    t.wait(100);
    t.app.last_hit[0].f = 14_700_000;
    t.shows("A  Scanning");
    t.cmds();
    t.tap(Key::Menu);
    let c = t.cmds();
    let (off, tune) = (c.iter().position(|c| *c == RadioCmd::Scan { slot: 0, on: false }), c.iter().rposition(|c| *c == RadioCmd::TuneSlot { slot: 0, freq: rx }));
    assert!(off.is_some() && off < tune, "{c:?}");
    assert_eq!((t.app.active, t.app.slots[0].freq()), (0, rx));
    // transmitting
    let mut t = asking();
    let before = slots(&t);
    t.app.radio.keyed = Some(0);
    let s = t.s.get(14).unwrap();
    let Screen::Map(m) = t.app.screen else { panic!() };
    m.key(&mut t.app, crate::keys::KeyEvent { key: Key::Menu, press: crate::keys::Press::Short }, &t.s);
    assert_eq!((slots(&t), t.toast().as_str()), (before, "Slot A / not while transmitting"));
    t.draw(); // (the toast whole)
    t.app.radio.keyed = None;
    // locked
    let mut t = asking();
    let before = slots(&t);
    t.app.lock_keys(false);
    t.taps(&[Key::Down, Key::Menu, Key::Exit]);
    t.knob(1);
    assert_eq!((t.name(), slots(&t)), ("Map", before));
    assert!(line(&t).ends_with(" ask=A"));
    // deleted
    let mut t = asking();
    let before = slots(&t);
    t.s.apply(ChanWrite::Delete(s.num));
    t.tap(Key::Menu);
    assert_eq!((t.name(), slots(&t)), ("Map", before));
    assert!(!line(&t).contains("ask="));
    // no position now
    let mut t = asking();
    let before = slots(&t);
    t.s.fix.set(None);
    t.wait(100);
    t.reads("hints \"BACK\" \"Back\"");
    t.tap(Key::Menu);
    assert_eq!((t.name(), slots(&t)), ("Map", before));
    // an HF-only channel
    let mut t = asking();
    t.tap(Key::Exit);
    let mut hf = Channel { rx: 720_000, ..t.s.get(9).unwrap() };
    hf.cfg.mode = 4; // LSB
    assert!(hf.hf_mode_only());
    let here = Sample::sample_fix().unwrap().pos;
    t.s.apply(ChanWrite::PutPos { ch: hf, pos: Some(here) });
    t.app.screen = Screen::Map(Map::at_channel(hf.num));
    t.wait(100);
    t.tap(Key::Menu);
    assert_eq!((t.name(), t.app.active), ("HF mode", 2));
}

/// APRS-60.5: # shows both, APRS alone, channels alone; the counts follow, and the one picked when it is no longer
/// shown is the nearest of what is.
#[test]
fn hash_filters() {
    let mut t = T::ready();
    t.open(Dest::Map);
    assert!(line(&t).contains("show=both"), "{}", line(&t));
    assert!(line(&t).contains("aprs=10 channels=5"), "{}", line(&t));
    t.tap(Key::Hash);
    assert!(line(&t).contains("show=aprs") && line(&t).contains("aprs=10 channels=0"), "{}", line(&t));
    t.shows("10 APRS");
    t.hides("channels");
    t.tap(Key::Hash);
    assert!(line(&t).contains("show=channels") && line(&t).contains("aprs=0 channels=5"), "{}", line(&t));
    t.shows("5 channels");
    t.reads(r##""OK" "Tune""##);
    t.tap(Key::Hash);
    assert!(line(&t).contains("show=both"), "{}", line(&t));
}

/// APRS-60.6: those beyond the outer ring are counted, not drawn; the one picked is, at the ring with its bearing.
#[test]
fn beyond_the_rings_counted() {
    let mut t = T::ready();
    let s = around(std::vec![station("VE3NEAR", 60, off(0, 1_000)), station("VE3FAR", 60, off(40_000, 0)), station("VE3FAR-2", 60, off(0, -80_000))], Vec::new());
    let m = Map { zoom: 4, ..Map::at_station(b"VE3FAR") }; // 5, 10, 15 km
    let p = page(&t, m, &s);
    let (sel, rest) = p.placed();
    assert_eq!(sel, Some(((R as i8, 0, 0), Some(90))), "at the outer ring, due east");
    assert_eq!(rest.len(), 1, "only the near one's mark");
    t.app.screen = Screen::Map(m);
    let d = t.texts_in(&s);
    assert!(d.contains("2 farther"), "{d}");
}

/// APRS-60.6: stations older than an hour, or of unknown age, are dimmed (their own kind of mark); channels never.
#[test]
fn old_ones_dimmed() {
    let t = T::new();
    let s = around(std::vec![station("A", 60, off(0, 900)), station("B", 3_600, off(0, 1_000)), station("C", 3_601, off(0, 1_100)), station("D", crate::data::AGO_UNKNOWN, off(0, 1_200))], std::vec![chan(3, "RPT", off(0, 1_300))]);
    let p = page(&t, Map::at_station(b"A"), &s);
    assert_eq!(p.placed().1.iter().map(|m| m.2).collect::<Vec<_>>(), [0, 1, 1, 2]);
}

/// APRS-60.7: without a fix or a fixed position the page says so and where to set one; the keys do nothing but BACK.
#[test]
fn no_position_says_so() {
    let mut t = T::ready();
    t.s.fix.set(None);
    t.open(Dest::Map);
    t.shows("No position yet");
    t.shows("0 6 9 sets a fixed one");
    assert_eq!(line(&t), "map position=0");
    t.reads("hints \"BACK\" \"Back\"");
    t.app.settings_mut().gps = crate::settings::GPS_OFF;
    t.wait(100);
    t.shows("No position: GPS is off");
    t.shows("0 6 1 GPS, 0 6 9 fixed");
    t.taps(&[Key::Menu, Key::Right, Key::Up]);
    assert_eq!(t.name(), "Map");
    t.tap(Key::Exit);
    assert_ne!(t.name(), "Map");
}

/// APRS-60.7: nothing to show: the rings at 5, 10 and 15, and it says so; the arrows and OK do nothing.
#[test]
fn nothing_to_map() {
    let mut t = T::ready();
    t.s.hide_positions(true);
    t.open(Dest::Map);
    t.tap(Key::Hash);
    t.tap(Key::Hash);
    t.shows("Nothing to map");
    t.shows("0 channels");
    assert_eq!(said(&t, "rings"), "5 10 15 km");
    t.taps(&[Key::Right, Key::Left, Key::Menu]);
    assert_eq!(t.name(), "Map");
}

/// APRS-60.8: it opens from the APRS list (9), from the heard list and Nearby with # on the one picked there.
#[test]
fn opens_from_the_lists() {
    let mut t = T::ready();
    t.open(Dest::AprsHeard);
    t.reads(r##""#" "Map""##);
    t.tap(Key::Down);
    t.tap(Key::Hash);
    assert_eq!((t.name(), said(&t, "name").as_str()), ("Map", "VA3RTX"));
    assert!(line(&t).contains("show=aprs"), "{}", line(&t));
    t.tap(Key::Exit);
    assert_eq!(t.name(), "APRS heard");
    t.hold(Key::Menu);
    t.tap(Key::Digit(9));
    assert_eq!(t.name(), "Map");
    assert!(line(&t).contains("show=both"), "{}", line(&t));
}

/// APRS-60.6: 50 stations and 32 channels in one place, the longest names, each picked in turn at every scale: drawn
/// whole (the clip check in [`T`]'s drop), the name inside the map.
#[test]
fn crowded_with_long_names() {
    let mut t = T::ready();
    let at = |k: i32| off((k * 7_919 % 60_000) - 30_000, (k * 6_311 % 60_000) - 30_000);
    let s = around(
        (0..crate::aprs::HEARD_MAX as i32).map(|k| station(&std::format!("WW{k:02}WWW-15"), k as u32 * 200, at(k))).collect(),
        (0..40).map(|k| chan(k as u16, &std::format!("WWWWWWW WWWWWW{k:02}"), at(k + 60))).collect(),
    );
    t.app.screen = Screen::Map(Map::new());
    let d = t.texts_in(&s);
    assert!(d.contains("50 APRS") && d.contains("32 channels"), "{d}");
    for z in [0, 6, 1, 11] {
        t.app.screen = Screen::Map(Map { zoom: z, ..Map::new() });
        for _ in 0..82 {
            t.tap_in(Key::Right, &s);
        }
    }
    for u in [1, 2] {
        t.app.settings_mut().units = u;
        t.tap_in(Key::Right, &s);
    }
}

/// APRS-60.1, APRS-60.4: picked on the outer ring, at every bearing, near its edge or an arrow for one beyond it, the
/// pick stays clear of the counts, the rules and the lines beside the rings (the render check judges each).
#[test]
fn picked_all_round_the_outer_ring() {
    let mut t = T::ready();
    for deg in (0..360).step_by(5) {
        let (sin, cos) = (deg as f64).to_radians().sin_cos();
        let to = |m: f64| off((m * sin) as i32, (m * cos) as i32);
        let far = (0..45).map(|k| chan(k, "Far", off(140_000, k as i32 * 50))).collect::<Vec<_>>();
        for (s, zoom) in [
            (around(std::vec![station("VE3AAA-15", 60, to(14_900.0))], Vec::new()), 0),
            (around(std::vec![station("VE3AAA-15", 60, to(80_000.0))], far), 1),
        ] {
            t.app.screen = Screen::Map(Map { zoom, ..Map::at_station(b"VE3AAA-15") });
            t.draw_in(&s);
            let d = t.texts_in(&s);
            assert!(d.contains("VE3AAA-15"), "{deg}: {d}");
        }
    }
}

/// APRS-60.1: a channel put north of here through the records shows on the map where it is said to be.
#[test]
fn a_channel_just_placed() {
    let mut t = T::ready();
    let here = Sample::sample_fix().unwrap().pos;
    let ch = t.s.get(9).unwrap();
    t.s.apply(ChanWrite::PutPos { ch, pos: Some(Pos { lat: here.lat + 89_930, lon: here.lon }) });
    t.app.screen = Screen::Map(Map::at_channel(9));
    t.wait(100);
    assert_eq!((said(&t, "dist").as_str(), said(&t, "dir").as_str()), ("999 m", "N 0\u{b0}"), "{}", line(&t));
}

/// APRS-60.6: the label goes under the picked one when that covers fewer of the others, and over the top row never.
#[test]
fn label_keeps_off_the_others() {
    let t = T::new();
    let base = |others: &[(i32, i32)], north: i32| {
        let mut v = std::vec![station("VE3AAA", 60, off(0, north)), station("FAR", 60, off(-14_900, 0))];
        v.extend(others.iter().map(|&(e, n)| station("X", 60, off(e, n))));
        let p = page(&t, Map::at_station(b"VE3AAA"), &around(v, Vec::new()));
        let y = crate::screens::geometry::map::CY - p.placed().0.unwrap().0.1 as i32;
        p.label_at(crate::screens::geometry::map::CX, y, b"VE3AAA").1 - y
    };
    assert!(base(&[], 0) < 0, "over it");
    assert!(base(&[(0, 2_500), (500, 2_500)], 0) > 0, "two over it: under");
    assert!(base(&[], 14_900) > 0, "at the top: under");
}

/// APRS-60.6: a ring's distance the label would cut in half is left out; the widest one stays inside the map.
#[test]
fn ring_numbers_whole_or_not_at_all() {
    let mut t = T::ready();
    let inner = R / 3 * 71 / 100;
    let at = off(inner * 15_000 / R, -(inner + 18) * 15_000 / R); // its label on the 5
    let s = around(std::vec![station("VE3AAA", 60, at)], Vec::new());
    t.app.screen = Screen::Map(Map { zoom: 5, ..Map::new() });
    let d = t.texts_in(&s);
    assert!(d.contains("15 km") && !d.contains(" 5 "), "{d}");
    let far = around(std::vec![station("VE3AAA", 60, off(-5_000, 5_000))], Vec::new());
    assert!(t.texts_in(&far).contains(" 5 "), "drawn when nothing is over it");
}
