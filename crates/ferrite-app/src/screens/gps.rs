//! GPS and waypoints (manual chapter 28, GPS-2, GPS-10 to GPS-12): the position page (MENU 0 6 2; fix,
//! satellites, accuracy (from HDOP), fix age, position, grid square, altitude, speed, heading, UTC) and its satellites page
//! (C16, C17); the waypoint list with distance and bearing from the fix (MENU 0 6 7, C14) and going to one,
//! with the compass (C15). # marks a waypoint here on every page; hold MENU for the options.

use super::lists::*;
use super::opts::Of;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::data::{Data, Fix, Op, Waypoint, WpSrc};
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{Device, GpsState};
use ferrite_ui::assets::*;
use ferrite_ui::fonts::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::{Buf, Zero};
use ufmt::uwrite;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Position,
    Satellites,
    Waypoints,
    Go,
}

crate::screens::shared::mix_enum!(Page);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Gps {
    pub page: Page,
    /// The waypoint list's position.
    pub cur: Cursor,
}

crate::screens::shared::mix_fields!(Gps { page, cur });

impl Gps {
    pub fn new(page: Page) -> Self {
        Gps { page, cur: Cursor::default() }
    }
}

const ALL: fn(u16) -> bool = |_| true;

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: (see below).
super::layout!("gps");
pub(crate) use layout::{go, position, satellites};

impl App {
    /// GPS-12: the waypoint the Go to page is on, for the arrival alarm: that waypoint wherever one marked, added or
    /// deleted has moved it (the store may have written since the last tick). The outer None: the page isn't up.
    pub fn going_to(&mut self, store: &impl ChannelStore) -> Option<Option<Waypoint>> {
        super::held::follow(self, store);
        match self.screen {
            Screen::Gps(Gps { page: Page::Go, cur }) => Some(store.data().waypoint(cur.sel)),
            _ => None,
        }
    }
}

impl View for Gps {
    /// KEY-19: ◀▶ switch position and satellites; elsewhere they are the knob.
    fn own_arrows(self) -> bool {
        true
    }

    fn options(self, app: &mut App) -> bool {
        app.open_screen(if matches!(self.page, Page::Waypoints | Page::Go) { Of::Waypoints } else { Of::Gps }.screen());
        true
    }

    fn name(self) -> &'static str {
        match self.page {
            Page::Position => "GPS position",
            Page::Satellites => "GPS satellites",
            Page::Waypoints => "Waypoints",
            Page::Go => "Go to waypoint",
        }
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(match self.page {
            Page::Position => b"GPS".as_slice(),
            Page::Satellites => b"Sky",
            Page::Waypoints => b"Waypoint",
            Page::Go => b"Go to",
        });
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let d = store.data();
        let to = |page| Screen::Gps(Gps { page, ..self });
        match (e.key, e.press, self.page) {
            (Key::Left | Key::Right, Short, Page::Position) => app.screen = to(Page::Satellites),
            (Key::Left | Key::Right, Short, Page::Satellites) => app.screen = to(Page::Position),
            (Key::Left | Key::Right, Short | Repeat, _) => self.knob(app, if e.key == Key::Right { 1 } else { -1 }, store),
            (Key::Up | Key::Down, Short | Repeat, Page::Waypoints | Page::Go) => self.knob(app, if e.key == Key::Up { -1 } else { 1 }, store),
            (Key::Menu, Short, Page::Waypoints) if d.waypoints() > 0 => app.screen = to(Page::Go),
            (Key::Menu, Short, Page::Position | Page::Satellites) => app.screen = to(if self.page == Page::Position { Page::Satellites } else { Page::Position }),
            (Key::Hash, Short, _) => {
                // GPS-10: a waypoint at this fix
                if d.request(Op::MarkHere) {
                    app.toast_t(b"Waypoint marked", txt!("here"));
                } else if d.waypoints() >= crate::link::lists::WAYPOINTS_MAX {
                    app.toast_t(b"2032 waypoints", txt!("delete one first"));
                } else {
                    app.toast_t(b"No GPS fix", txt!("can't mark here"));
                }
            }
            (Key::Exit, Short, Page::Go) => app.screen = to(Page::Waypoints),
            (Key::Exit, Short, _) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        if matches!(self.page, Page::Waypoints | Page::Go) {
            let cur = self.cur.step(d, store.data().waypoints(), ROWS2, &ALL);
            app.screen = Screen::Gps(Gps { cur, ..self });
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let data = cx.store.data();
        // DISP-31: "No such waypoint" and "No satellites in view" are pages of their own, not drawn between the rows
        let gone = match self.page {
            Page::Go => data.waypoint(self.cur.sel).is_none(),
            Page::Satellites => data.sats() == 0,
            _ => false,
        };
        app.page(lcd, (self.page, gone));
        let fix = data.fix().filter(|_| cx.dev.gps == GpsState::Fix);
        let set = (app.set.units, app.set.coord_fmt, app.set.tz, app.set.clock);
        if !app.gate((self, data.version(), cx.dev.gps as u8, cx.dev.clock_min, fix, set)) {
            return;
        }
        match self.page {
            Page::Position => position(app, lcd, data, fix, cx.dev),
            Page::Satellites => satellites(app, lcd, data, fix),
            Page::Waypoints => waypoints(app, lcd, data, fix, self.cur),
            Page::Go => go(app, lcd, data, fix, self.cur.sel),
        }
    }

    fn hints(self, _: &App) -> Hints {
        match self.page {
            Page::Position => hints!(LR "Sats", "#" "Mark", "Hold MENU" "More"),
            Page::Satellites => hints!(LR "Position", "#" "Mark", "BACK" "Back"),
            Page::Waypoints => hints!("OK" "Go to", "#" "Mark", "Hold MENU" "More"),
            Page::Go => hints!(UD "Next", "BACK" "List"),
        }
    }
}

// ---- units and formats (GPS-16) ----

/// A distance in the units of 0 6 4: metric "850 m", "4.2 km"; imperial "300 ft", "2.6 mi"; nautical "1.84 nmi".
pub(crate) fn dist_u(m: u32, units: u8, b: &mut Buf<16>) {
    b.clear();
    // u32 throughout: m × 100 stays in range to 42,000 km, past the longest distance a position pair gives
    let _ = match units {
        1 => {
            let tenths = m * 10 / 1609;
            match tenths {
                0 => uwrite!(b, "{} ft", m * 3281 / 1000),
                1..=99 => uwrite!(b, "{}.{} mi", tenths / 10, tenths % 10),
                _ => uwrite!(b, "{} mi", (tenths + 5) / 10),
            }
        }
        2 => {
            let h = m * 100 / 1852; // hundredths of a nautical mile
            if h < 1000 { uwrite!(b, "{}.{} nmi", h / 100, Zero(h % 100, 2)) } else { uwrite!(b, "{} nmi", (h + 50) / 100) }
        }
        _ => match m {
            0..=999 => uwrite!(b, "{} m", m),
            1000..=9_949 => uwrite!(b, "{}.{} km", (m + 50) / 1000, (m + 50) % 1000 / 100),
            _ => uwrite!(b, "{} km", (m + 500) / 1000),
        },
    };
}

/// A speed in the units of 0 6 4: km/h, mph or kn.
pub(crate) fn speed_u(kmh: u16, units: u8, b: &mut Buf<40>) {
    let _ = match units {
        1 => uwrite!(b, "{} mph", (kmh as u32 * 621 + 500) / 1000),
        2 => uwrite!(b, "{} kn", (kmh as u32 * 540 + 500) / 1000),
        _ => uwrite!(b, "{} km/h", kmh),
    };
}

/// An altitude: feet in imperial, metres otherwise. (In 64 bits: a compressed report carries up to 4,670 km.)
pub(crate) fn alt_u(m: i32, units: u8, b: &mut Buf<40>) {
    let _ = if units == 1 { uwrite!(b, "{} ft", (m as i64 * 3281 / 1000) as i32) } else { uwrite!(b, "{} m", m) };
}

/// A time of day from seconds: "14:32", or "2:32 pm" with the 12 h clock.
fn hhmm(t: u32, h12: bool, b: &mut Buf<40>) {
    let (h, m) = (t / 3600 % 24, t / 60 % 60);
    let _ = if h12 { uwrite!(b, "{}:{} {}", (h + 11) % 12 + 1, Zero(m, 2), if h < 12 { "am" } else { "pm" }) } else { uwrite!(b, "{}:{}", Zero(h, 2), Zero(m, 2)) };
}

/// GPS-17: below this, the GPS course is noise (no magnetic compass), so it reads "stopped".
const MOVING_KMH: u16 = 3;

// ---- the position page (C16, GPS-15) ----

/// The status line (GPS-15) and the fix's age.
fn status_line(gps: GpsState, fix: Option<Fix>, seen: u8) -> (Buf<40>, Buf<12>) {
    let mut l = Buf::<40>::new();
    let mut age = Buf::<12>::new();
    match (gps, fix) {
        (GpsState::Off, _) => l.set(b"GPS off"),
        (_, None) => {
            let _ = uwrite!(l, "Searching \u{b7} {} in view", seen);
        }
        (_, Some(f)) => {
            let m = ((f.hdop_x10 as u32 * 5 + 5) / 10).max(1);
            let _ = uwrite!(l, "{} \u{b7} {}/{} sats \u{b7} \u{b1}{} m", layout::FIX[f.three_d as usize], f.used, seen, m);
            let _ = uwrite!(age, "{} s", f.age_s);
        }
    }
    (l, age)
}

/// The position large (GPS-15.2), in 0 6 3's format: latitude and longitude; with Grid square the square, and
/// both coordinates (degrees and minutes) small under it.
fn position_lines(f: Fix, fmt: u8) -> (Buf<48>, Buf<48>) {
    let (mut la, mut lo) = (Buf::<24>::new(), Buf::<24>::new());
    if fmt == 3 {
        coord(f.pos.lat, "N", "S", 1, &mut la);
        coord(f.pos.lon, "E", "W", 1, &mut lo);
        let mut both = Buf::<48>::from(la.as_bytes());
        both.push(b"  ");
        both.push(lo.as_bytes());
        (Buf::from(&grid(f.pos)), both)
    } else {
        coord(f.pos.lat, "N", "S", fmt, &mut la);
        coord(f.pos.lon, "E", "W", fmt, &mut lo);
        (Buf::from(la.as_bytes()), Buf::from(lo.as_bytes()))
    }
}

/// The six tiles (GPS-15.3): label and which.
const TILES: [(&[u8], u8); 6] = [(b"Grid", 0), (b"Altitude", 1), (b"Speed", 2), (b"Course", 3), (b"Local time", 4), (b"UTC", 5)];

fn tile_value(app: &App, f: Fix, dev: &Device, what: u8) -> Buf<40> {
    let (units, h12) = (app.set.units, app.set.clock == 1);
    let mut v = Buf::<40>::new();
    match what {
        0 => v.set(&grid(f.pos)),
        1 => alt_u(f.alt_m, units, &mut v),
        2 => speed_u(f.speed_kmh, units, &mut v),
        3 if f.speed_kmh < MOVING_KMH => v.set(b"stopped"),
        3 => {
            let _ = uwrite!(v, "{} {}\u{b0}", compass_name(f.heading), f.heading);
        }
        // the radio's clock, as the status bar shows it (GPS-7: local time from GPS and the time zone)
        4 => match dev.clock_min {
            Some(m) => hhmm(m as u32 * 60, h12, &mut v),
            None => v.set(b"--:--"),
        },
        _ => {
            hhmm(f.utc_s, false, &mut v);
            v.push(b" Z");
        }
    }
    v
}

/// The nearest waypoint's number, and the fix and records it was found for.
#[derive(Clone, Copy)]
pub(crate) struct NearWp {
    at: crate::data::Pos,
    ver: u32,
    i: u16,
}

impl NearWp {
    pub(crate) const NONE: NearWp = NearWp { at: crate::data::Pos { lat: i32::MAX, lon: 0 }, ver: 0, i: u16::MAX };
}

/// The nearest waypoint (GPS-15.4): its distance and bearing, and the waypoint. Searched once per fix, not at every
/// redraw and every line of the readback (2,000 waypoints: 0.26 s each, seconds a pass with Live View open).
fn nearest(app: &App, data: &dyn Data, f: Fix) -> Option<((u32, u16), crate::data::Waypoint)> {
    let c = app.near_wp.get();
    if (c.at, c.ver) != (f.pos, data.version()) {
        let i = (0..data.waypoints()).filter_map(|i| Some((dist_bearing(f.pos, data.waypoint(i)?.pos).0, i))).min();
        app.near_wp.set(NearWp { at: f.pos, ver: data.version(), i: i.map_or(u16::MAX, |(_, i)| i) });
    }
    let wp = data.waypoint(Some(app.near_wp.get().i).filter(|&i| i != u16::MAX)?)?;
    Some((dist_bearing(f.pos, wp.pos), wp))
}

/// "1.2 km NE".
fn near_text(m: u32, deg: u16, units: u8) -> Buf<16> {
    let mut d = Buf::<16>::new();
    dist_u(m, units, &mut d);
    let _ = uwrite!(d, " {}", compass_name(deg));
    d
}

/// The position page for the UI readback (LINK-19): the status line and age; with a fix the position's two
/// lines, the six tiles and the nearest waypoint (its name, "1.2 km NE" and the bearing), as drawn.
#[allow(dead_code)]
pub(crate) struct PosShown {
    pub status: Buf<40>,
    pub age: Buf<12>,
    pub fix: Option<(Buf<48>, Buf<48>, [Buf<40>; 6])>,
    pub near: Option<(Buf<16>, Buf<16>, u16)>,
}

#[allow(dead_code)]
pub(crate) fn position_shown(app: &App, data: &dyn Data, dev: &Device) -> PosShown {
    let fix = data.fix().filter(|_| dev.gps == GpsState::Fix);
    let (status, age) = status_line(dev.gps, fix, data.sats());
    let fix_lines = fix.map(|f| {
        let (a, b) = position_lines(f, app.set.coord_fmt);
        let mut t = [Buf::<40>::new(); 6];
        for (i, (_, what)) in TILES.iter().enumerate() {
            t[i] = tile_value(app, f, dev, *what);
        }
        (a, b, t)
    });
    let near = fix.and_then(|f| nearest(app, data, f)).map(|((m, deg), wp)| (Buf::from(wp.name.as_bytes()), near_text(m, deg, app.set.units), deg));
    PosShown { status, age, fix: fix_lines, near }
}

/// Streaming variant of [`position_shown`] that avoids holding a 450 B `PosShown` on the UI stack.
/// Calls `emit(kind, a, b, deg)` with `kind`: 0=status/age, 1=pos(a,b), 2=tile(name,val), 3=near(name,dist,deg), 4=no-near.
#[inline(never)]
#[allow(clippy::type_complexity)]
pub(crate) fn visit_position_shown(
    app: &App,
    data: &dyn Data,
    dev: &Device,
    emit: &mut dyn FnMut(u8, &[u8], &[u8], u16),
) {
    let fix = data.fix().filter(|_| dev.gps == GpsState::Fix);
    {
        let (status, age) = status_line(dev.gps, fix, data.sats());
        emit(0, status.as_bytes(), age.as_bytes(), 0);
    }
    if let Some(f) = fix {
        {
            let (a, b) = position_lines(f, app.set.coord_fmt);
            emit(1, a.as_bytes(), b.as_bytes(), 0);
        }
        for &(name, what) in &TILES {
            let v = tile_value(app, f, dev, what);
            emit(2, name, v.as_bytes(), 0);
        }
        match nearest(app, data, f) {
            Some(((m, deg), wp)) => {
                let d = near_text(m, deg, app.set.units);
                emit(3, wp.name.as_bytes(), d.as_bytes(), deg);
            }
            None => emit(4, b"", b"", 0),
        }
    }
}

/// The tiles' labels.
#[allow(dead_code)]
pub(crate) fn tile_names() -> impl Iterator<Item = &'static [u8]> {
    TILES.iter().map(|t| t.0)
}

// ---- the satellites page (C17, GPS-18) ----

/// GPS-18.3: the widest a satellite's signal bar gets with its gaps (pixels): a few satellites keep a bar's shape.
pub(crate) const BAR_MAX: i32 = 32;

/// GPS-18: what the filled marks' colours mean, a dot in each one's own colour before its name: a theme maps the
/// colours, so naming them was wrong in most (ferrite#874). The line's rows are `y0..y1`.
#[inline(never)]
pub(crate) fn sat_key(lcd: &mut impl Panel, y0: i32, y1: i32, base: i32, f: &'static ferrite_ui::font4::Font4) {
    let used = b"Used:";
    ferrite_ui::widgets::field(lcd, 8, ferrite_ui::panel::W - 16, y0, y1, base, used, &ferrite_ui::widgets::st(f, DIM, BG, Align::Left));
    let mut x = 8 + text4_width(used, f) + 8;
    for (c, name) in [(BLUE, b"GPS".as_slice()), (VIOLET, b"BeiDou")] {
        lcd.fill_r(x, base - 9, 9, 9, 4, c);
        lcd.text4(x + 14, base, name, f, DIM, BG);
        x += 14 + text4_width(name, f) + 14;
    }
}

fn src_name(s: WpSrc) -> &'static [u8] {
    match s {
        WpSrc::Marked => b"Mark",
        WpSrc::Aprs => b"APRS",
        WpSrc::Link => b"Link",
        WpSrc::Grid => b"Grid",
    }
}

/// C14: the waypoints with distance and bearing from the fix (GPS-11).
fn waypoints(app: &mut App, lcd: &mut impl Panel, data: &dyn Data, fix: Option<Fix>, cur: Cursor) {
    let n = data.waypoints();
    let mut l = Buf::<24>::new();
    let _ = uwrite!(l, "{} {}", n, if n == 1 { "waypoint" } else { "waypoints" });
    app.list_head(lcd, l.as_bytes(), if fix.is_some() { b"from here" } else { b"no GPS fix" });
    let units = app.set.units;
    let rows = cur.rows(n, ROWS2, &ALL, |row, i| {
        if let Some(wp) = data.waypoint(i) {
            let (mut d, mut p) = (Buf::<16>::new(), Buf::<32>::new());
            // (Ferrite XL: the grid square, so the distance has room beside it; the coordinates are on its page)
            pos_text(wp.pos, if const { ferrite_ui::fonts::SBAR_SQUEEZE } { 3 } else { app.set.coord_fmt }, &mut p);
            let arrow = fix.map(|f| {
                let (m, deg) = dist_bearing(f.pos, wp.pos);
                dist_u(m, units, &mut d);
                Some(deg)
            });
            let r = Row2 { tag: src_name(wp.src), title: wp.name.as_bytes(), right: d.as_bytes(), arrow, sub: p.as_bytes(), selected: i == cur.sel, ..Row2::default() };
            app.row2(lcd, row, &r);
        }
    });
    app.rows_end(lcd, rows, ROWS2, ROW2_H);
    app.list_cue(lcd, cur, n, ROWS2, ROW2_H, rows, &ALL);
    if n == 0 {
        app.empty(lcd, b"No waypoints", b"# marks one here");
    }
}

/// The go-to dial (GPS-19): a ring with N; course up while moving (the ring turns so the direction of travel is
/// up and N moves round it, a tick marks "ahead"), north up when stopped; the arrow points to the waypoint.
fn dial(lcd: &mut impl Panel, cx: i32, cy: i32, r: i32, course: Option<u16>, bearing: Option<u16>) {
    ferrite_ui::canvas::banded(lcd, cx - r - 7, cy - r - 9, 2 * r + 15, 2 * r + 17, BG, move |lcd| {
        let _dial = ferrite_ui::widgets::overlap_ok(); // the N in the ring's gap and the needle
        ring(lcd, cx, cy, r, 2, LINE);
        let up = course.unwrap_or(0) as i32;
        let a = (360 - up) * 10; // where north sits, clockwise from up
        // N sits on the ring, like a compass bezel: a gap is cleared in the ring behind it
        let (nx, ny) = (cx + r * sin10(a) / 4096, cy - r * cos10(a) / 4096);
        lcd.fill(nx - 6, ny - 7, 13, 14, BG);
        lcd.text4(nx - 3, ny + 5, b"N", &BODY_B, if course.is_some() { AMBER } else { SUB }, BG);
        if course.is_some() {
            lcd.tri(cx - 4, cy - r - 9, 9, 1, TEXT); // ahead
        }
        match bearing {
            Some(b) => {
                arrow(lcd, cx, cy, r / 2, (b as i32 - up).rem_euclid(360), BLUE, BG);
                lcd.fill_r(cx - 2, cy - 2, 5, 5, 2, TEXT);
            }
            None => lcd.fill(cx - 6, cy, 13, 2, SUB),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;

    fn d(m: u32, u: u8) -> std::string::String {
        let mut b = Buf::<16>::new();
        dist_u(m, u, &mut b);
        std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap()
    }

    /// GPS-16: distances in the units of 0 6 4.
    #[test]
    fn distances_follow_units() {
        assert_eq!(d(599, 0), "599 m");
        assert_eq!(d(3_300, 0), "3.3 km");
        assert_eq!(d(25_400, 0), "25 km");
        assert_eq!(d(100, 1), "328 ft");
        assert_eq!(d(3_300, 1), "2.0 mi");
        assert_eq!(d(40_000, 1), "25 mi");
        assert_eq!(d(3_300, 2), "1.78 nmi");
        assert_eq!(d(40_000, 2), "22 nmi");
        // the far end (a position pair gives at most about 31,400 km): no overflow in any unit
        assert_eq!(d(31_400_000, 0), "31400 km");
        assert_eq!(d(31_400_000, 1), "19515 mi");
        assert_eq!(d(31_400_000, 2), "16955 nmi");
    }

    /// GPS-16: speed and altitude in the chosen units.
    #[test]
    fn speed_and_altitude() {
        let s = |k, u| {
            let mut b = Buf::<40>::new();
            speed_u(k, u, &mut b);
            std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap()
        };
        assert_eq!(s(46, 0), "46 km/h");
        assert_eq!(s(46, 1), "29 mph");
        assert_eq!(s(46, 2), "25 kn");
        let mut b = Buf::<40>::new();
        alt_u(74, 1, &mut b);
        assert_eq!(b.as_bytes(), b"242 ft");
    }

    /// GPS-15.2: the coordinate formats of 0 6 3.
    #[test]
    fn coordinate_formats() {
        let c = |v, f| {
            let mut b = Buf::<24>::new();
            coord(v, "N", "S", f, &mut b);
            std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap()
        };
        let lat = 454_215_000; // 45.4215 degrees
        assert_eq!(c(lat, 0), "45.42150\u{b0} N");
        assert_eq!(c(lat, 1), "45\u{b0}25.290' N");
        assert_eq!(c(lat, 2), "45\u{b0}25'17.4\" N");
        assert_eq!(c(-lat, 1), "45\u{b0}25.290' S");
        assert_eq!(c(10_000_000 + 500_000, 1), "1\u{b0}03.000' N");
    }
}
