//! The GPS as the screens read it (manual chapter 28): the GPS task's latest [`GpsFix`] and [`GpsSky`] turned
//! into the [`Data`] answers the GPS pages, Nearby, waypoints and APRS use, with the fix's age (GPS-2), the
//! fixed position when there is no fix (GPS-3), the clock from GPS time (GPS-7), and the arrival alarm
//! (GPS-12). The radio's UI task fills one from the `POSITION` and `SKY` watches; it holds about 160 bytes.
//! With the power manager (GPS-26) the module sleeps between fixes, so the last fix is kept with its age and is
//! the position for [`RECENT_MS`] (GPS-25); [`demand`] says who needs the module awake.

use crate::data::{Data, Fix, Pos, Sat, Waypoint};
use crate::sat::SatUtc;
use crate::settings::TIME_ZONES;
use core::cell::Cell;
use ferrite_core::gpspower::GpsDemand;
use ferrite_core::msg::{GpsFix, GpsSky, GpsState};

/// The age a stand-in fix from the fixed position carries (GPS-3): "Mark here" refuses it, as it isn't a fix.
pub const FIXED_AGE: u16 = u16::MAX;
/// GPS-3.1 (decision 388): the phone's position counts while younger than this (Pocket sends one about every 30 s).
pub const PHONE_FRESH_MS: u32 = 120_000;

/// A fix older than this is not shown as current (the position page turns its age amber past 10 s, GPS-15).
pub const STALE_MS: u32 = 10_000;

/// The last fix is the position this long after the module reported it (GPS-25): the status bar's icon solid,
/// Nearby and APRS taking it, its age shown. The module wakes once a minute (GPS-26), so this spans a couple of
/// wakes that found no sky.
pub const RECENT_MS: u32 = 180_000;

/// What the GPS task is asked to do (GPS-1, GPS-4): the module on or off, and off around signals
/// (0 always on, 1 off while receiving, 2 off while transmitting, 3 both).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpsCfg {
    pub on: bool,
    pub rxtx: u8,
}

impl GpsCfg {
    pub const DEFAULT: GpsCfg = GpsCfg { on: true, rxtx: 0 };

    /// Whether the module is powered now, given what the radio is doing.
    pub fn powered(&self, receiving: bool, keyed: bool) -> bool {
        self.on && !(receiving && self.rxtx & 1 != 0) && !(keyed && self.rxtx & 2 != 0)
    }
}

/// What the settings ask of the GPS task (0 6 1, 0 6 8): on for On; for Auto, `auto` (whether a need, or the
/// minute after one, has it powered: [`GpsAuto`], GPS-1.5).
pub fn cfg(set: &crate::settings::Settings, auto: bool) -> GpsCfg {
    use crate::settings::{GPS_AUTO, GPS_ON};
    GpsCfg { on: set.gps == GPS_ON || set.gps == GPS_AUTO && auto, rxtx: set.gps_rxtx & 3 }
}

/// GPS-1.5: in Auto the module stays powered this long after the last need ends, so a screen closed and opened
/// again doesn't cycle it.
pub const AUTO_HOLD_S: u16 = 60;

/// What needs a position now, for Auto (GPS-1.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// (a) APRS mode on with position beacons (any beacon mode, or a beacon after voice), unless they send the
    /// fixed position (0 5 5 4 on Fixed, APRS-31).
    pub aprs: bool,
    /// (b) The active screen needs continuous onboard fixes.
    pub screen: bool,
    /// (c) The arrival alarm armed on the waypoint being gone to (a stored waypoint alone is not a need).
    pub alarm: bool,
    /// (d) The clock from GPS (0 6 6): one fix after power-on ([`GpsAuto`] drops it once taken).
    pub clock: bool,
    /// (e) RAD950 needs GPS UTC time discipline while active.
    #[cfg(feature = "flavour-hiram")]
    pub rad950_time: bool,
    /// (f) RAD950 needs an onboard GPS position fix while active with GPS grid enabled.
    #[cfg(feature = "flavour-hiram")]
    pub rad950_pos: bool,
    /// (g) The satellite screens open (or under their options) with no fixed position: passes need one.
    pub sat: bool,
}

impl Needs {
    pub fn any(&self) -> bool {
        #[cfg(feature = "flavour-hiram")]
        let hiram = self.rad950_time || self.rad950_pos;
        #[cfg(not(feature = "flavour-hiram"))]
        let hiram = false;
        self.aprs || self.screen || self.alarm || self.clock || hiram || self.sat
    }
}

/// A screen requesting continuous fixes must both power Auto and wake a receiver
/// already in standby. A cached grid or clock lock cannot satisfy this request.
fn watches_position(app: &crate::App) -> bool {
    match &app.screen {
        crate::Screen::Gps(_) => true,
        #[cfg(feature = "flavour-hiram")]
        crate::Screen::Phased(_) => true,
        #[cfg(feature = "hiram-exp")]
        crate::Screen::Rad950(s) => s.page == crate::screens::rad950::PAGE_DISTRESS,
        _ => false,
    }
}

/// What needs a position now (GPS-1.5), from the App: `alarm` the arrival alarm armed ([`Arrival::armed`]).
pub fn needs(app: &crate::App, alarm: bool, phone_send: bool) -> Needs {
    let set = app.settings();
    let c = app.aprs_cfg();
    #[cfg(feature = "flavour-hiram")]
    let rad950 = app.rad950_open();
    Needs {
        // APRS-31: the fixed position stands in only as the source Fixed: with the source GPS a beacon waits for the
        // receiver, so Auto keeps it (ferrite#954); decision 549: so does a phone position beacons may send
        aprs: app.aprs_positions() && (c.mode() != 0 || c.after_voice) && !(set.aprs_fixed && set.fixed_on) && !phone_send,
        screen: watches_position(app),
        alarm,
        clock: set.clock_gps,
        #[cfg(feature = "flavour-hiram")]
        rad950_time: rad950 && app.rad950_needs_gps_time(),
        #[cfg(feature = "flavour-hiram")]
        rad950_pos: rad950 && app.rad950_wants_gps_grid(),
        sat: app.sat_open() && !set.fixed_on,
    }
}

/// GPS-1.5: Auto's power, kept by the App: on while something needs a position and for [`AUTO_HOLD_S`] after;
/// never in Low Power Mode (PWR-24.4); the clock's one fix after power-on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpsAuto {
    powered: bool,
    /// When a need was last seen, in seconds (wrapping: only the minute after it counts; the App's RAM budget).
    need_at: u16,
    /// The power-on clock fix is taken, or won't be: Low Power Mode came first (GPS-1.5, PWR-24.4).
    clock_done: bool,
}

impl GpsAuto {
    pub const fn new() -> Self {
        GpsAuto { powered: false, need_at: 0, clock_done: false }
    }

    /// One look: 0 6 1's stored value, Low Power Mode, the needs, whether there is a real fix (not the fixed
    /// position), and the time. True while Auto has the module powered.
    pub fn step(&mut self, now: u32, mode: u8, low_power: bool, mut n: Needs, fix: bool) -> bool {
        // The clock takes one fix after power-on; in Low Power Mode it takes none, and none on leaving.
        self.clock_done |= fix || low_power;
        n.clock &= !self.clock_done;
        let auto = mode == crate::settings::GPS_AUTO && !low_power;
        if auto && n.any() {
            (self.powered, self.need_at) = (true, (now / 1000) as u16);
        } else if !auto || ((now / 1000) as u16).wrapping_sub(self.need_at) >= AUTO_HOLD_S {
            self.powered = false;
        }
        self.powered
    }

    /// Whether Auto has the module powered (the status-bar icon follows the module, GPS-6).
    pub fn powered(&self) -> bool {
        self.powered
    }

    /// Whether the power-on clock fix is still to come.
    pub fn clock_pending(&self) -> bool {
        !self.clock_done
    }

    /// Satisfy the one-shot power-on clock fix when another trusted time source (USB NTP, WWV/CHU, OTA) locks UTC.
    #[cfg(feature = "flavour-hiram")]
    pub fn mark_clock_done(&mut self) {
        self.clock_done = true;
    }
}

/// GPS-1.5: Auto's look, once a turn of the UI loop (the firmware's and the simulator's): the needs from the App
/// and the alarm, a real fix from `data`; [`crate::App::gps_cfg`] then says what the GPS task does.
pub fn auto_step(app: &mut crate::App, data: &dyn Data, alarm: bool, now: u32) {
    // LINK-72.1: asked apart from the fix, which hides the phone's behind the radio's own (else, once the module had
    // a fix, APRS would keep it awake for good)
    #[cfg(feature = "flavour-hiram")]
    if app.rad950_host().is_some_and(|h| h.utc_ready()) {
        app.gps_auto.mark_clock_done();
    }
    let mut n = needs(app, alarm, data.phone_send());
    n.aprs |= app.aprs_positions() && data.beacon().fix_wait; // GPS-33.1: Beacon now waiting powers Auto too
    let fix = data.fix().is_some_and(|f| f.age_s != FIXED_AGE && !f.phone); // the radio's own fix (GPS-3.1)
    let (mode, lpm) = (app.settings().gps, app.low_power());
    app.gps_auto.step(now, mode, lpm, n, fix);
}

/// GPS-26 to GPS-28. The power manager considers the GPS setting, continuous
/// position watches, the arrival alarm and beacon timing. Only the position
/// and satellites pages request sky data from GSV and GSA (GPS-34).
pub fn demand(app: &crate::App, data: &dyn Data, alarm: bool, now_ms: u32) -> GpsDemand {
    use crate::screens::gps::Page;
    let mut watch = alarm || watches_position(app);
    let sky = matches!(app.screen(), crate::Screen::Gps(g) if matches!(g.page, Page::Position | Page::Satellites));
    let (mut track, mut beacon_at) = (false, None);
    if app.aprs_positions() {
        let c = data.aprs_cfg();
        let b = data.beacon();
        track = c.smart();
        // GPS-33.1: a beacon waiting for a fresh fix keeps the module awake (a wake now, not the next planned one)
        watch |= b.fix_wait;
        // Due now or overdue (waiting for a fix, the relay or a callsign) holds nothing: the minute wakes bring the fix.
        beacon_at = b.next_s.filter(|&s| s > 0).map(|s| now_ms.wrapping_add(s.saturating_mul(1000)));
    }
    GpsDemand {
        on: app.gps_cfg().on,
        watch,
        track,
        beacon_at,
        sky,
        #[cfg(feature = "flavour-hiram")]
        stationary: matches!(app.screen(), crate::Screen::Phased(_)),
    }
}

/// The arrival alarm's radius in metres, 0 when off (0 6 7, GPS-12).
pub fn arrival_radius_m(set: &crate::settings::Settings) -> u32 {
    crate::settings::ARRIVAL_M[set.arrival as usize % crate::settings::ARRIVAL_M.len()] as u32
}

/// An onboard position with its age class. A satellite observer, phone position
/// or a clock lock cannot by itself supply either variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardPosition {
    Fresh(Pos),
    LastKnown(Pos),
}

impl OnboardPosition {
    pub fn at_age(pos: Pos, age_ms: u32) -> Self {
        if age_ms < STALE_MS { Self::Fresh(pos) } else { Self::LastKnown(pos) }
    }
}

/// The GPS's latest, read by the screens through the store (the radio's [`Data`] owner).
pub struct GpsData {
    fix: Cell<GpsFix>,
    /// The last report with a position (kept while the module sleeps or searches again; gone with GPS off).
    good: Cell<Option<GpsFix>>,
    /// GPS-7: UTC seconds (0 none yet) as the module last gave them, and when. Kept apart from the fix: a wake's first
    /// report has the position before the date.
    time: Cell<(u32, u32)>,
    sky: Cell<GpsSky>,
    /// Milliseconds now, the same clock as [`GpsFix::at_ms`].
    now: Cell<u32>,
    /// The fixed position (0 6 9), used when there is no fix (GPS-3).
    fixed: Cell<Option<Pos>>,
    /// GPS-25: the GPS is on or Auto (not Off, not Low Power Mode): the last fix is kept while the module is
    /// powered down (Auto's sleep, GPS-4's), and dropped only when this goes false.
    enabled: Cell<bool>,
    /// GPS-3.1: the phone's last position and when it was taken (the [`GpsData::now`] clock).
    phone: Cell<Option<(crate::data::PhonePos, u32)>>,
    ver: Cell<u32>,
}

impl Default for GpsData {
    fn default() -> Self {
        Self::new()
    }
}

/// How far [`aged`] moves a time: 23 days.
const AGED_S: u32 = 2_000_000;

/// A time `at_ms` 24.8 days ago or more: where it moves to.
fn aged(at_ms: u32, now_ms: u32) -> Option<u32> {
    (now_ms.wrapping_sub(at_ms) >= 1 << 31).then(|| at_ms.wrapping_add(AGED_S * 1000))
}

/// The clock's owner's (GPS-23): UTC `clock.0` at `clock.1` (ms), read at `now`: the same clock with its start moved up to
/// now by whole seconds. Kept so, it goes on past the millisecond clock's 49.7 days; a clock set by hand went back that far.
pub fn clock_now(clock: (u32, u32), now: u32) -> (u32, u32) {
    let s = now.wrapping_sub(clock.1) / 1000;
    (clock.0.wrapping_add(s), clock.1.wrapping_add(s * 1000))
}

impl GpsData {
    pub const fn new() -> Self {
        GpsData {
            fix: Cell::new(GpsFix { on: false, fix: 0, used: 0, view: 0, lat: 0, lon: 0, alt_dm: 0, speed_kn10: 0, course10: 0, hdop10: 0, unix: 0, at_ms: 0 }),
            good: Cell::new(None),
            time: Cell::new((0, 0)),
            sky: Cell::new(GpsSky { n: 0, sat: [ferrite_core::msg::SkySat { prn: 0, snr: 0, elev: 0, azim_2: 0, flags: 0 }; 16] }),
            now: Cell::new(0),
            fixed: Cell::new(None),
            enabled: Cell::new(true),
            phone: Cell::new(None),
            ver: Cell::new(0),
        }
    }

    /// A new fix from the GPS task. The module powered down (`on` false) keeps the last fix (GPS-25: Auto's sleep
    /// too, ferrite#749; until 0.9.18 Auto's sleep dropped it, and Beacon now had to wake the module for a fix
    /// seconds old); [`GpsData::set_enabled`] drops it.
    pub fn set_fix(&self, f: GpsFix) {
        if f != self.fix.get() {
            self.fix.set(f);
            if self.enabled.get() && f.unix != 0 {
                self.time.set((f.unix, f.at_ms));
            }
            if self.enabled.get() && f.has_fix() {
                self.good.set(Some(f));
            }
            self.bump();
        }
    }

    /// GPS-25: whether the GPS is on or Auto (from the settings, each turn of the UI loop): off (GPS Off, or Low
    /// Power Mode) drops the last fix.
    pub fn set_enabled(&self, on: bool) {
        if on != self.enabled.get() {
            self.enabled.set(on);
            if !on {
                self.good.set(None);
                self.time.set((0, 0));
            }
            self.bump();
        }
    }

    pub fn set_sky(&self, s: GpsSky) {
        if s != self.sky.get() {
            self.sky.set(s);
            self.bump();
        }
    }

    /// GPS-3.1 (LINK-72): the phone's position, taken `age_s` before now.
    pub fn set_phone(&self, p: crate::data::PhonePos) {
        let at = self.now.get().wrapping_sub(p.age_s as u32 * 1000);
        self.phone.set(Some((p, at)));
        self.bump();
    }

    /// GPS-3.1: the phone's position while fresh ([`PHONE_FRESH_MS`]), and its age now (s).
    fn phone_fresh(&self) -> Option<(crate::data::PhonePos, u32)> {
        self.phone.get().map(|(p, at)| (p, self.now.get().wrapping_sub(at))).filter(|&(_, ms)| ms < PHONE_FRESH_MS).map(|(p, ms)| (p, ms / 1000))
    }

    /// LINK-72.1: a fresh phone position sent with `SEND`, the radio's own fix or not.
    pub fn phone_send(&self) -> bool {
        self.phone_fresh().is_some_and(|(p, _)| p.send)
    }

    /// The fixed position from the settings (None: none set).
    pub fn set_fixed(&self, p: Option<Pos>) {
        if p != self.fixed.get() {
            self.fixed.set(p);
            self.bump();
        }
    }

    /// Time passes: a fix going stale is a change the screens see.
    pub fn tick(&self, now_ms: u32) {
        let was = self.current();
        self.now.set(now_ms);
        // A report 24.8 days old moves on, and the clock's time: once the millisecond clock came round to it (49.7 days)
        // it was a fresh fix again, and the clock went back to it. A phone's position is let go once it is stale.
        let f = self.fix.get();
        if let Some(at) = aged(f.at_ms, now_ms) {
            self.fix.set(GpsFix { at_ms: at, ..f });
        }
        if let Some(f) = self.good.get() {
            if let Some(at) = aged(f.at_ms, now_ms) {
                self.good.set(Some(GpsFix { at_ms: at, ..f }));
            }
        }
        let (u, at) = self.time.get();
        if let Some(at) = aged(at, now_ms).filter(|_| u != 0) {
            self.time.set((u.wrapping_add(AGED_S), at));
        }
        if self.phone.get().is_some_and(|(_, at)| (PHONE_FRESH_MS..1 << 31).contains(&now_ms.wrapping_sub(at))) {
            self.phone.set(None);
        }
        if self.current() != was {
            self.bump();
        }
    }

    fn bump(&self) {
        self.ver.set(self.ver.get().wrapping_add(1));
    }

    /// The raw fix as the GPS task sent it.
    pub fn raw(&self) -> GpsFix {
        self.fix.get()
    }

    /// The last fix while it is recent (GPS-25): reported within [`RECENT_MS`].
    fn recent(&self) -> Option<GpsFix> {
        self.good.get().filter(|f| self.enabled.get() && self.now.get().wrapping_sub(f.at_ms) < RECENT_MS)
    }

    /// Whether there is a recent fix (what a tick watches change).
    fn current(&self) -> bool {
        self.recent().is_some()
    }

    /// The status bar's GPS state (GPS-6): solid with a fix in the last [`RECENT_MS`], not while the module
    /// merely runs; and the satellites the fix used.
    pub fn state(&self) -> (GpsState, u8) {
        let f = self.fix.get();
        match (f.on, self.recent()) {
            (false, _) => (GpsState::Off, 0),
            (true, None) => (GpsState::Searching, f.used),
            (true, Some(g)) => (GpsState::Fix, g.used),
        }
    }

    /// UTC seconds since 1970 now from GPS time (None until the module has sent a time and date): the report's
    /// time plus how long ago it came (it runs on while the module sleeps or has no date yet).
    pub fn utc_now(&self) -> Option<u32> {
        let (u, at) = self.time.get();
        (u != 0).then(|| u.wrapping_add(self.now.get().wrapping_sub(at) / 1000))
    }

    /// SAT-5 always prefers dated GPS time, regardless of the display clock setting.
    pub fn sat_time(&self, clock: Option<u32>) -> Option<SatUtc> {
        self.utc_now().map(SatUtc::Gps).or_else(|| clock.map(SatUtc::Clock))
    }

    /// Resolve calendar time here, independently of which digital decoder is open.
    pub fn update_navigation(&self, app: &mut crate::App, clock: Option<u32>) {
        app.sat_clock(self.sat_time(clock), self.observer());
        #[cfg(feature = "hiram-exp")]
        if let Some(h) = app.rad950_host_mut() {
            h.chat.distress.update_positions(self.onboard_position(), self.fixed.get());
        }
    }

    /// Use GPS-2's stale threshold for a precise location. GPS-25's longer
    /// retention window for APRS and the status icon is independent.
    pub fn onboard_position(&self) -> Option<OnboardPosition> {
        let f = self.good.get()?;
        Some(OnboardPosition::at_age(Pos { lat: f.lat, lon: f.lon }, self.now.get().wrapping_sub(f.at_ms)))
    }

    /// The digital modes keep a station grid through Auto sleep and signal loss.
    /// Use the same GPS-25 cache so Off and Low Power Mode forget it too.
    pub fn onboard_grid(&self) -> Option<[u8; 4]> {
        self.good.get().map(|f| pos_to_grid4(f.lat, f.lon))
    }

    /// SAT-5: where satellite mode predicts from (latitude, longitude in 1e-7°, height in m): the position users take
    /// ([`Data::fix`]), else the last fix of this power-on whatever its age: a pass hardly changes over the distance
    /// gone since. Only satellite mode's: everyone else lets the fix go after [`RECENT_MS`] (GPS-25).
    pub fn observer(&self) -> Option<(i32, i32, i32)> {
        let last = || self.good.get().map(|f| (f.lat, f.lon, f.alt_dm / 10));
        self.fix().map(|f| (f.pos.lat, f.pos.lon, f.alt_m)).or_else(last)
    }

    /// The position users take (GPS-3): a recent fix, else the fixed position, else none.
    pub fn position(&self) -> Option<Pos> {
        if let Some(f) = self.recent() {
            return Some(Pos { lat: f.lat, lon: f.lon });
        }
        self.fixed.get()
    }

    /// Explicit onboard GPS fix only (never returns the fixed position `0 6 9` or phone position).
    /// Used by RAD950 for `GPS` grid source and UTC discipline.
    pub fn onboard_fix(&self) -> Option<GpsFix> {
        self.recent()
    }
}

/// Convert WGS-84 latitude/longitude in `1e-7` degrees to a 4-character Maidenhead locator (`GRID4`).
/// Wraps `+180.0°` longitude to `-180.0°` (`'A'`, `'0'`) and clamps `+90.0°` northern latitude to `'R'`, `'9'`.
pub fn pos_to_grid4(lat_1e7: i32, lon_1e7: i32) -> [u8; 4] {
    const SCALE: i64 = 10_000_000;
    const LON_SPAN: i64 = 360 * SCALE;
    let lon_u = (lon_1e7 as i64 + 180 * SCALE).rem_euclid(LON_SPAN);
    let lat_u = (lat_1e7 as i64 + 90 * SCALE).clamp(0, 180 * SCALE - 1);
    let lon_field = (lon_u / (20 * SCALE)) as u8;
    let lat_field = (lat_u / (10 * SCALE)) as u8;
    let lon_sq = ((lon_u % (20 * SCALE)) / (2 * SCALE)) as u8;
    let lat_sq = ((lat_u % (10 * SCALE)) / SCALE) as u8;
    [b'A' + lon_field, b'A' + lat_field, b'0' + lon_sq, b'0' + lat_sq]
}

/// Minutes since local midnight for UTC seconds `utc` in time zone `tz` (an index into [`TIME_ZONES`]), and
/// whether that is UTC itself (the bar shows `Z`, GPS-8).
pub fn local_clock(utc: u32, tz: u8) -> (u16, bool) {
    let q = TIME_ZONES[tz as usize % TIME_ZONES.len()] as i32;
    let min = (utc / 60) as i64 + q as i64 * 15;
    (min.rem_euclid(1440) as u16, q == 0)
}

/// A clock typed by hand (GPS-23): 12 digits YYYYMMDDhhmm, years 2000-2099, as seconds since 1970 in the
/// same time it was typed in (local); None if it isn't a real date and time.
pub fn parse_clock(t: &[u8]) -> Option<u32> {
    if t.len() != 12 || !t.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = |a: usize, b: usize| t[a..b].iter().fold(0u32, |v, &c| v * 10 + (c - b'0') as u32);
    let (y, m, d, hh, mm) = (n(0, 4), n(4, 6), n(6, 8), n(8, 10), n(10, 12));
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(2000..=2099).contains(&y) || !(1..=12).contains(&m) || d == 0 || d > days[m as usize - 1] {
        return None;
    }
    ferrite_core::gps::unix_time(d * 10_000 + m * 100 + y % 100, hh * 10_000 + mm * 100)
}

/// Local seconds (as [`parse_clock`] gives them) back to UTC for time zone `tz` (an index into [`TIME_ZONES`]).
pub fn local_to_utc(local: u32, tz: u8) -> u32 {
    let q = TIME_ZONES[tz as usize % TIME_ZONES.len()] as i32;
    (local as i64 - q as i64 * 900) as u32
}

/// Metres between two positions: the lists' flat-earth distance ([`dist_bearing`], within 0.5 % to a few hundred
/// km; plenty for the arrival radii of 50 m to 1 km). One distance in the firmware, not a float copy beside it.
///
/// [`dist_bearing`]: crate::screens::lists::dist_bearing
pub fn metres(a: Pos, b: Pos) -> u32 {
    crate::screens::lists::dist_bearing(a, b).0
}

/// The arrival alarm (GPS-12): fires once when a current fix comes within `radius_m` of the waypoint being
/// gone to, and is armed again by a new target or by leaving twice the radius. It keeps the waypoint itself, not its
/// place in the list: the list is newest first, so one marked on the way moves every other down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Arrival {
    target: Option<Waypoint>,
    fired: bool,
}

impl Arrival {
    /// The waypoint being gone to; None stops watching. Another position is a new target.
    pub fn target(&mut self, t: Option<Waypoint>) {
        self.fired &= t.map(|t| t.pos) == self.target.map(|t| t.pos);
        self.target = t;
    }

    /// Watching a waypoint: the module stays awake (GPS-28) while the radius is on.
    pub fn armed(&self, radius_m: u32) -> bool {
        self.target.is_some() && radius_m > 0
    }

    /// A new position: Some(waypoint, metres) when the alarm fires.
    pub fn check(&mut self, here: Pos, radius_m: u32) -> Option<(Waypoint, u32)> {
        let w = self.target?;
        if radius_m == 0 {
            return None;
        }
        let d = metres(here, w.pos);
        if !self.fired && d <= radius_m {
            self.fired = true;
            return Some((w, d));
        }
        if self.fired && d > radius_m * 2 {
            self.fired = false;
        }
        None
    }
}

impl Data for GpsData {
    fn version(&self) -> u32 {
        self.ver.get()
    }

    fn fix(&self) -> Option<Fix> {
        if let Some(f) = self.recent() {
            let age = self.now.get().wrapping_sub(f.at_ms) / 1000;
            return Some(Fix {
                pos: Pos { lat: f.lat, lon: f.lon },
                three_d: f.fix >= 3,
                alt_m: f.alt_dm / 10,
                speed_kmh: ((f.speed_kn10 as u32 * 1852 + 5000) / 10_000) as u16,
                heading: f.course10 / 10,
                hdop_x10: f.hdop10,
                used: f.used,
                age_s: age.min(u16::MAX as u32) as u16,
                utc_s: self.utc_now().map_or(0, |u| u % 86_400),
                phone: false,
                phone_send: false,
            });
        }
        // GPS-3.1 (decision 388): then the phone's, while fresh, marked as the phone's (beaconed only if sent so: LINK-72.1)
        if let Some((p, age)) = self.phone_fresh() {
            return Some(Fix { pos: p.pos, three_d: p.alt_m.is_some(), alt_m: p.alt_m.unwrap_or(0) as i32, speed_kmh: 0, heading: 0, hdop_x10: 0, used: 0, age_s: age.min(u16::MAX as u32 - 1) as u16, utc_s: 0, phone: true, phone_send: p.send });
        }
        // GPS-3: the fixed position stands in, as an old 2D fix with nothing heard.
        self.fixed.get().map(|pos| Fix { pos, three_d: false, alt_m: 0, speed_kmh: 0, heading: 0, hdop_x10: 0, used: 0, age_s: FIXED_AGE, utc_s: 0, phone: false, phone_send: false })
    }

    fn fix_alt_dm(&self) -> Option<i32> {
        if let Some(f) = self.recent() {
            return (f.fix >= 3).then_some(f.alt_dm);
        }
        self.phone_fresh().and_then(|(p, _)| p.alt_m.map(|m| m as i32 * 10))
    }

    fn sats(&self) -> u8 {
        if self.fix.get().on { self.sky.get().n } else { 0 }
    }

    fn sat(&self, i: u8) -> Option<Sat> {
        let sky = self.sky.get();
        if i >= sky.n || !self.fix.get().on {
            return None;
        }
        let s = sky.sat[i as usize];
        Some(Sat { prn: s.prn, snr: s.snr, used: s.flags & 1 != 0, beidou: s.flags & 2 != 0, elev: s.elev, azim: s.azim_2 as u16 * 2, placed: s.flags & 4 == 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(pos: Pos) -> Waypoint {
        Waypoint { name: ferrite_ui::text::Buf::from(b"Camp"), pos, src: crate::data::WpSrc::Grid }
    }

    fn fix_at(at_ms: u32) -> GpsFix {
        GpsFix { on: true, fix: 3, used: 9, view: 15, lat: 454_215_833, lon: -756_976_667, alt_dm: 712, speed_kn10: 126, course10: 873, hdop10: 9, unix: 1_791_383_530, at_ms }
    }

    #[test]
    fn late_report_after_off() {
        let g = GpsData::new();
        g.set_enabled(false);
        // A queued report reaches the UI before the power-down acknowledgement.
        g.set_fix(fix_at(1000));
        g.tick(1000);
        g.set_enabled(false);
        g.set_fix(GpsFix { on: false, at_ms: 1100, ..GpsFix::default() });
        g.tick(1100);
        g.set_enabled(false);
        assert_eq!(g.observer(), None);
        assert_eq!(g.onboard_grid(), None);
        assert_eq!(g.utc_now(), None);
        g.set_enabled(true);
        assert_eq!(g.onboard_fix(), None);
        assert_eq!(g.utc_now(), None);
        g.set_fix(fix_at(2000));
        g.tick(2000);
        assert!(g.onboard_fix().is_some());
    }

    #[cfg(feature = "flavour-hiram")]
    #[test]
    fn satellite_calendar_time_is_independent_of_decoder_phase() {
        use crate::rad950::{ClockSource, OtaSlotSync, Rad950Host};
        let mut app = auto_app();
        app.rad950_attach(std::boxed::Box::leak(std::boxed::Box::new(Rad950Host::new())));
        app.start_hiram_hub();
        app.open(crate::screens::nav::Dest::Satellites);
        assert!(app.sat_open() && !app.rad950_open());
        let g = GpsData::new();
        for (src, t) in [(ClockSource::Ota, OtaSlotSync::SYNTH_EPOCH), (ClockSource::Wwv, 60_000)] {
            app.rad950_host_mut().unwrap().update_clock(crate::rad950::SlotTime::new(t, 0, 10, src), None);
            g.update_navigation(&mut app, None);
            assert_eq!(app.sat_now(), None);
        }
        let manual = crate::sat::SIM_T0;
        g.update_navigation(&mut app, Some(manual));
        assert_eq!(app.sat_now(), Some(manual));
        assert!(!app.sat.by_gps());
        // A dated RMC supplies time without proving a position.
        g.set_fix(GpsFix { on: true, unix: manual + 42, ..GpsFix::default() });
        g.update_navigation(&mut app, Some(manual));
        assert_eq!(app.sat_now(), Some(manual + 42));
        assert!(app.sat.by_gps());
        assert_eq!(g.onboard_position(), None);
    }

    #[cfg(feature = "hiram-exp")]
    #[test]
    fn distress_freshness_follows_position_only() {
        use crate::data::PhonePos;
        use crate::rad950::Rad950Host;
        let mut app = auto_app();
        app.rad950_attach(std::boxed::Box::leak(std::boxed::Box::new(Rad950Host::new())));
        let g = GpsData::new();
        let preview = |app: &crate::App| app.rad950_host().unwrap().chat.distress.preview();
        g.set_fixed(Some(Pos { lat: 1, lon: 2 }));
        g.set_fix(GpsFix { on: true, unix: crate::sat::SIM_T0, ..GpsFix::default() });
        g.update_navigation(&mut app, None);
        assert!(app.sat.by_gps());
        assert_eq!(app.sat.here, Some((1, 2, 0)));
        assert_eq!(preview(&app).1, None);
        let phone = Pos { lat: 3, lon: 4 };
        g.set_phone(PhonePos { pos: phone, alt_m: None, acc_m: 5, age_s: 0, send: true });
        g.update_navigation(&mut app, None);
        assert_eq!(app.sat.here, Some((3, 4, 0)));
        assert_eq!(preview(&app).1, None);

        g.set_fix(fix_at(1000));
        g.tick(1000 + STALE_MS - 1);
        g.update_navigation(&mut app, None);
        assert_eq!(preview(&app).0, "Fresh GPS");
        g.tick(1000 + STALE_MS);
        g.update_navigation(&mut app, None);
        assert_eq!(preview(&app).0, "Last known GPS");
        g.tick(601_000);
        g.update_navigation(&mut app, None);
        assert!(app.sat.by_gps());
        assert_eq!(app.sat.here, Some((1, 2, 0)));
        assert_eq!(preview(&app).0, "Last known GPS");
        assert_eq!(preview(&app).1.unwrap().lat_e4, 454_215);
        g.set_enabled(false);
        g.update_navigation(&mut app, None);
        assert_eq!(preview(&app).1, None);
        assert_eq!(app.sat.here, Some((1, 2, 0)));
    }

    /// GPS-25: a fix is the position for 3 minutes after the module last reported it, with its age; after that the
    /// state reads searching and no fix is offered. A report without a fix (the module waking, searching) keeps
    /// the last one; GPS off drops it.
    #[test]
    fn fix_age_and_state() {
        let g = GpsData::new();
        assert_eq!(g.state().0, GpsState::Off);
        assert!(g.fix().is_none());
        g.set_fix(fix_at(1000));
        g.tick(3000);
        let f = g.fix().unwrap();
        assert_eq!((f.age_s, f.alt_m, f.speed_kmh, f.heading, f.used, f.three_d), (2, 71, 23, 87, 9, true));
        assert_eq!(f.utc_s, (1_791_383_530 + 2) % 86_400);
        assert_eq!(g.state(), (GpsState::Fix, 9));
        g.tick(61_000); // the module asleep a minute: the fix stands, a minute old
        assert_eq!(g.fix().unwrap().age_s, 60);
        assert_eq!(g.state(), (GpsState::Fix, 9));
        g.set_fix(GpsFix { on: true, used: 2, at_ms: 62_000, ..GpsFix::default() }); // awake, no fix yet
        g.tick(62_000);
        assert_eq!(g.fix().unwrap().age_s, 61, "the last fix kept");
        assert_eq!(g.utc_now(), Some(1_791_383_530 + 61), "the clock from the last fix's time");
        let v = g.version();
        g.tick(181_500); // past RECENT_MS: no longer current, and the screens hear of it
        assert_ne!(g.version(), v);
        assert!(g.fix().is_none());
        assert_eq!(g.state(), (GpsState::Searching, 2));
        g.set_fix(fix_at(182_000));
        g.tick(182_000);
        assert!(g.fix().is_some());
        g.set_fix(GpsFix::default()); // GPS off
        g.set_enabled(false);
        assert!(g.fix().is_none());
        assert_eq!(g.state().0, GpsState::Off);
    }

    /// GPS-25 (ferrite#749, Discord): Auto powering the module down (nothing needs it) keeps the last fix current
    /// for its 3 minutes, so Beacon now sends it at once rather than waiting to wake the module; the icon goes, as
    /// GPS-6 has Auto's show only while the module is powered. GPS Off (or Low Power Mode) drops the fix.
    #[test]
    fn auto_sleep_keeps_the_fix() {
        let g = GpsData::new();
        g.set_fix(fix_at(1000));
        g.tick(5000);
        g.set_fix(GpsFix { on: false, at_ms: 5000, ..GpsFix::default() }); // Auto: the module off
        g.tick(30_000);
        let f = g.fix().expect("the fix 29 s old, kept");
        assert_eq!(f.age_s, 29);
        assert_eq!(g.position(), Some(Pos { lat: f.pos.lat, lon: f.pos.lon }));
        assert_eq!(g.state().0, GpsState::Off, "GPS-6: Auto's icon only while powered");
        g.tick(182_000);
        assert!(g.fix().is_none(), "past 3 minutes: no longer current");
        g.set_fix(fix_at(190_000));
        g.tick(191_000);
        g.set_enabled(false);
        assert!(g.fix().is_none(), "GPS Off drops it");
        g.set_enabled(true);
        assert!(g.fix().is_none(), "and it stays dropped");
    }

    /// GPS-3.1 (decision 388): the phone's position comes after the radio's own fix and before the fixed position,
    /// marked as the phone's, while younger than 2 minutes (its age when sent counts); it never counts as the radio's
    /// own fix for GPS Auto; the beacon never takes it (the fixed position instead, or none).
    #[test]
    fn phone_position_between_the_fix_and_the_fixed() {
        use crate::data::PhonePos;
        let g = GpsData::new();
        g.tick(100_000);
        let fixed = Pos { lat: 1, lon: 2 };
        g.set_fixed(Some(fixed));
        let ph = Pos { lat: 491_000_000, lon: -1_231_000_000 };
        g.set_phone(PhonePos { pos: ph, alt_m: Some(40), acc_m: 8, age_s: 10, send: false });
        let f = g.fix().unwrap();
        assert_eq!((f.pos, f.phone, f.age_s, f.alt_m, f.three_d), (ph, true, 10, 40, true), "the phone's before the fixed");
        g.tick(209_000); // 119 s old
        assert!(g.fix().unwrap().phone);
        g.tick(211_000); // 121 s old: stale
        assert_eq!(g.fix().unwrap().pos, fixed, "stale: the fixed position again");
        g.set_phone(PhonePos { pos: ph, alt_m: None, acc_m: 8, age_s: 0, send: false });
        g.set_fix(fix_at(211_000));
        g.tick(211_000);
        assert!(!g.fix().unwrap().phone, "the radio's own fix wins");
        // the beacon: never the phone's
        let app = crate::App::new(crate::tests::set(), crate::tests::alert());
        let phone_fix = Some(crate::data::Fix { phone: true, ..g.fix().unwrap() });
        assert!(app.beacon_fix(phone_fix).is_none(), "no fixed position: no position to beacon");
        app.set.fixed_on = true;
        app.set.fixed = fixed;
        assert_eq!(app.beacon_fix(phone_fix).map(|f| (f.pos, f.phone)), Some((fixed, false)), "the fixed position instead");
    }

    /// LINK-72.1 (decision 549): a phone position sent with SEND is beaconed, ahead of the fixed position (APRS-31's
    /// Fixed source still sends the fixed one), until it goes stale.
    #[test]
    fn phone_position_sent_in_beacons() {
        use crate::data::PhonePos;
        let g = GpsData::new();
        g.tick(100_000);
        let fixed = Pos { lat: 1, lon: 2 };
        g.set_fixed(Some(fixed));
        let ph = Pos { lat: 491_000_000, lon: -1_231_000_000 };
        g.set_phone(PhonePos { pos: ph, alt_m: None, acc_m: 8, age_s: 0, send: true });
        let f = g.fix().unwrap();
        assert!(f.phone && f.phone_send);
        let app = crate::App::new(crate::tests::set(), crate::tests::alert());
        assert_eq!(app.beacon_fix(Some(f)).map(|f| f.pos), Some(ph), "the phone's, no fixed position");
        app.set.fixed_on = true;
        app.set.fixed = fixed;
        assert_eq!(app.beacon_fix(Some(f)).map(|f| f.pos), Some(ph), "the phone's, ahead of the fixed");
        app.set.aprs_fixed = true;
        assert_eq!(app.beacon_fix(Some(f)).map(|f| f.pos), Some(fixed), "APRS-31's Fixed source: the fixed");
        g.set_fix(fix_at(100_000));
        assert!(!g.fix().unwrap().phone && g.phone_send(), "the radio's own fix wins, the phone's still counts for GPS-1.5");
        g.tick(221_000);
        assert!(!g.phone_send(), "stale");
    }

    /// GPS-7, SAT-5 (ferrite#955, ferrite#959): a wake's first report has the position but no date yet (GGA before
    /// RMC): GPS time runs on from the last one, so the pass page doesn't flash "time ±1 min" every minute. With "Time
    /// from GPS" off (the clock not set from it) satellite mode still takes it. GPS off drops it.
    #[test]
    fn time_runs_on_through_an_undated_fix() {
        let g = GpsData::new();
        assert_eq!(g.sat_time(None), None);
        assert_eq!(g.sat_time(Some(5)), Some(SatUtc::Clock(5)), "by hand");
        g.set_fix(fix_at(1_000));
        for at in (61_000..70_000).step_by(999) {
            g.tick(at);
            g.set_fix(GpsFix { unix: 0, ..fix_at(at) });
            assert_eq!(g.utc_now(), Some(1_791_383_530 + (at - 1_000) / 1000), "at {at}");
            assert_eq!(g.sat_time(None), g.utc_now().map(SatUtc::Gps), "no clock set: GPS time");
            assert_eq!(g.sat_time(Some(5)), g.utc_now().map(SatUtc::Gps), "before one set by hand");
        }
        g.set_enabled(false);
        assert_eq!(g.sat_time(None), None, "GPS off");
    }

    /// GPS-3: with no current fix, position users take the fixed position, or none; a current fix wins.
    #[test]
    fn fixed_position_stands_in() {
        let g = GpsData::new();
        assert_eq!(g.position(), None, "no fix and no fixed position: none");
        let p = Pos { lat: 1, lon: 2 };
        g.set_fixed(Some(p));
        assert_eq!(g.position(), Some(p));
        assert_eq!(g.fix().unwrap().pos, p);
        assert_eq!(g.fix().unwrap().age_s, u16::MAX, "marked as old");
        g.set_fix(fix_at(0));
        g.tick(0);
        assert_eq!(g.position(), Some(Pos { lat: 454_215_833, lon: -756_976_667 }), "a current fix wins");
    }

    #[test]
    fn clock_before_a_fix() {
        let g = GpsData::new();
        g.set_fix(GpsFix { on: true, unix: 1_791_383_400, at_ms: 500, ..GpsFix::default() });
        g.tick(60_500);
        assert_eq!(g.utc_now(), Some(1_791_383_460));
        assert_eq!(local_clock(1_791_383_460, crate::settings::TZ_DEFAULT), ((14 * 60 + 31), true));
        // UTC-4 (index 9 = -16 quarter hours): 10:31, not UTC
        assert_eq!(TIME_ZONES[9], -16);
        assert_eq!(local_clock(1_791_383_460, 9), ((10 * 60 + 31), false));
        // across midnight
        assert_eq!(local_clock(60, 9).0, 20 * 60 + 1);
    }

    /// GPS-4: GPS during RX/TX powers the module off for the chosen cases (receiving, transmitting, both) and
    /// on otherwise.
    #[test]
    fn powered_around_signals() {
        let c = GpsCfg { on: true, rxtx: 1 };
        assert!(c.powered(false, true));
        assert!(!c.powered(true, false));
        assert!(!GpsCfg { on: true, rxtx: 3 }.powered(false, true));
        assert!(!GpsCfg { on: false, rxtx: 0 }.powered(false, false));
        assert!(GpsCfg::DEFAULT.powered(true, true));
    }

    /// GPS-12: the arrival alarm fires once inside the radius, and again only after leaving it.
    #[test]
    fn arrival_fires_once() {
        let wp = Pos { lat: 454_215_833, lon: -756_976_667 };
        let mut a = Arrival::default();
        assert_eq!(a.check(wp, 100), None, "no target");
        a.target(Some(place(wp)));
        let far = Pos { lat: wp.lat + 50_000, lon: wp.lon }; // about 556 m north
        assert_eq!(a.check(far, 100), None);
        let near = Pos { lat: wp.lat + 5_000, lon: wp.lon }; // about 56 m
        let (w, d) = a.check(near, 100).unwrap();
        assert_eq!(w.pos, wp);
        assert!((50..=62).contains(&d), "{d}");
        assert_eq!(a.check(near, 100), None, "once");
        assert_eq!(a.check(far, 100), None); // beyond twice the radius: armed again
        assert!(a.check(near, 100).is_some());
        assert_eq!(a.check(near, 0), None, "radius off");
        let east = Pos { lat: wp.lat, lon: wp.lon + 10_000 }; // 0.001 deg at 45.4 N is about 78 m
        assert!((74..=82).contains(&metres(wp, east)), "{}", metres(wp, east));
    }

    /// GPS-12: the alarm fires for a waypoint just across the date line (Taveuni, Fiji: the 180th meridian crosses
    /// the island): 0.0002 degrees of longitude at 16.8 S is about 21 m, not most of the way round the world.
    #[test]
    fn arrival_across_the_date_line() {
        let wp = Pos { lat: -168_000_000, lon: 1_799_999_000 };
        let mut a = Arrival::default();
        a.target(Some(place(wp)));
        let (w, d) = a.check(Pos { lat: -168_000_000, lon: -1_799_999_000 }, 50).expect("within 50 m");
        assert_eq!(w.pos, wp);
        assert!((19..=23).contains(&d), "{d}");
    }

    /// GPS-26 to GPS-28: who needs the module: GPS off, a GPS screen or the alarm, smart beaconing, the next
    /// timed beacon (APRS mode on only); GPS-34.3: the position or satellites page asks for GSV every fix.
    #[test]
    fn demand_from_the_app() {
        struct D(crate::aprs::AprsCfg, Option<u32>, bool);
        impl Data for D {
            fn version(&self) -> u32 {
                0
            }
            fn aprs_cfg(&self) -> crate::aprs::AprsCfg {
                self.0
            }
            fn beacon(&self) -> crate::data::Beacon {
                crate::data::Beacon { waiting: false, next_s: self.1, fix_wait: self.2, ..Default::default() }
            }
        }
        let mut app = crate::App::new(crate::tests::set(), crate::tests::alert());
        app.settings_mut().gps = crate::settings::GPS_ON; // Auto by default (GPS-1.4)
        let timed = D(crate::aprs::AprsCfg { beacon: 2 + 3, ..crate::aprs::AprsCfg::DEFAULT }, Some(400), false); // 10 minutes
        let d = demand(&app, &timed, false, 1000);
        assert_eq!(
            d,
            GpsDemand {
                on: true,
                watch: false,
                track: false,
                beacon_at: None,
                sky: false,
                #[cfg(feature = "flavour-hiram")]
                stationary: false,
            },
            "APRS mode off: no beacon"
        );
        app.set_aprs_mode(true);
        assert_eq!(demand(&app, &timed, false, 1000).beacon_at, Some(401_000));
        assert!(demand(&app, &timed, true, 1000).watch, "the arrival alarm");
        // GPS-33.1: a beacon waiting for a fresh fix keeps the module awake
        let waiting = D(crate::aprs::AprsCfg { beacon: 2 + 3, ..crate::aprs::AprsCfg::DEFAULT }, Some(0), true);
        assert!(demand(&app, &waiting, false, 1000).watch, "a beacon waiting for a fix");
        assert!(!demand(&app, &timed, false, 1000).watch);
        let smart = D(crate::aprs::AprsCfg { beacon: crate::aprs::SMART as u8, ..crate::aprs::AprsCfg::DEFAULT }, None, false);
        assert!(demand(&app, &smart, false, 0).track);
        app.open(crate::screens::nav::Dest::GpsPosition);
        assert!(demand(&app, &smart, false, 0).watch, "the GPS screen");
        // GPS-34.3: the position and satellites pages show satellites in view: GSV every fix; the waypoints don't.
        assert!(demand(&app, &smart, false, 0).sky, "the position page");
        app.screen = crate::Screen::Gps(crate::screens::gps::Gps::new(crate::screens::gps::Page::Satellites));
        assert!(demand(&app, &smart, false, 0).sky, "the satellites page");
        app.open(crate::screens::nav::Dest::Waypoints);
        let d = demand(&app, &smart, false, 0);
        assert!(d.watch && !d.sky, "the waypoints: running, GSV every 5th");
        app.settings_mut().gps = crate::settings::GPS_OFF;
        assert!(!demand(&app, &smart, false, 0).on);
    }

    /// GPS-1.4: Auto by default (decision 268), off until something needs it; GPS-14: always on when on.
    #[test]
    fn settings_reach_the_gps() {
        use crate::settings::{GPS_AUTO, GPS_OFF, GPS_ON};
        let mut set = crate::settings::Settings::DEFAULT;
        assert_eq!(set.gps, GPS_AUTO, "Auto by default (GPS-1.4)");
        assert_eq!(cfg(&set, false), GpsCfg { on: false, ..GpsCfg::DEFAULT }, "Auto, nothing needing it: off");
        assert_eq!(cfg(&set, true), GpsCfg::DEFAULT, "Auto, needed: on, always on (GPS-14)");
        assert_eq!(arrival_radius_m(&set), 0, "arrival alarm off by default");
        (set.gps, set.gps_rxtx, set.arrival) = (GPS_OFF, 2, 2);
        assert_eq!(cfg(&set, true), GpsCfg { on: false, rxtx: 2 }, "Off: off whatever Auto says");
        set.gps = GPS_ON;
        assert_eq!(cfg(&set, false), GpsCfg { on: true, rxtx: 2 }, "On: on whatever Auto says");
        assert_eq!(arrival_radius_m(&set), 100);
    }

    fn auto_app() -> crate::App {
        let mut app = crate::App::new(crate::tests::set(), crate::tests::alert());
        app.settings_mut().gps = crate::settings::GPS_AUTO;
        app.settings_mut().clock_gps = false; // the clock's need tested on its own
        app
    }

    /// A Data with a real fix or none.
    struct F(bool);
    impl Data for F {
        fn version(&self) -> u32 {
            0
        }
        fn fix(&self) -> Option<Fix> {
            self.0.then_some(Fix { pos: Pos { lat: 1, lon: 2 }, three_d: true, alt_m: 0, speed_kmh: 0, heading: 0, hdop_x10: 0, used: 6, age_s: 1, utc_s: 0, phone: false, phone_send: false })
        }
    }

    /// GPS-1.5 (a), APRS-31 (ferrite#954): with the position source GPS, a fixed position set doesn't stand in for the
    /// receiver, as beacons wait for its fix: smart beaconing keeps Auto's module on long after the GPS page closed.
    #[test]
    fn auto_stays_on_for_gps_beacons_with_a_fixed_position_set() {
        let mut app = auto_app();
        app.settings_mut().fixed_on = true;
        for beacon in [1, 2, crate::aprs::SMART as u8] {
            app.set_aprs(crate::aprs::AprsCfg { beacon, ..crate::aprs::AprsCfg::DEFAULT });
            app.set_aprs_mode(true);
            app.open(crate::screens::nav::Dest::GpsPosition);
            auto_step(&mut app, &F(true), false, 0);
            app.go_home();
            for s in [1, 59, 61, 600] {
                auto_step(&mut app, &F(true), false, s * 1000);
                assert!(app.gps_cfg().on, "beacon mode {beacon}: off {s} s after the GPS page");
            }
        }
    }

    /// GPS-1.5 (a): APRS mode on with position beacons needs it; beacons off, the source Fixed with a fixed
    /// position set, or APRS mode off don't. A beacon after voice is a position beacon too.
    #[test]
    fn auto_needs_aprs_beacons() {
        let mut app = auto_app();
        let timed = crate::aprs::AprsCfg { beacon: 2 + 3, ..crate::aprs::AprsCfg::DEFAULT };
        app.set_aprs(timed);
        assert!(!needs(&app, false, false).any(), "APRS mode off: no need");
        app.set_aprs_mode(true);
        assert!(needs(&app, false, false).aprs, "timed beacons, no fixed position");
        auto_step(&mut app, &F(false), false, 0);
        assert!(app.gps_cfg().on, "Auto powers the module (GPS-1.5)");
        app.settings_mut().fixed_on = true;
        app.settings_mut().aprs_fixed = true;
        assert!(!needs(&app, false, false).aprs, "the source Fixed: beacons send the fixed position (APRS-31)");
        app.settings_mut().fixed_on = false;
        assert!(needs(&app, false, false).aprs, "the source Fixed with none set sends the fix");
        app.settings_mut().aprs_fixed = false;
        assert!(!needs(&app, false, true).aprs, "a phone position beacons may send stands in (LINK-72.1)");
        app.set_aprs(crate::aprs::AprsCfg { beacon: 0, ..timed });
        assert!(!needs(&app, false, false).aprs, "beacons off");
        app.set_aprs(crate::aprs::AprsCfg { beacon: 0, after_voice: true, ..timed });
        assert!(needs(&app, false, false).aprs, "a beacon after voice");
    }

    /// GPS-1.5 (b), (c): a GPS screen open (position, satellites, waypoints, go to) or the arrival alarm armed
    /// needs it; home doesn't, nor a stored waypoint alone.
    #[test]
    fn auto_needs_a_gps_screen_or_the_alarm() {
        use crate::screens::nav::Dest;
        let mut app = auto_app();
        assert!(!needs(&app, false, false).any(), "home, nothing needs a position");
        for d in [Dest::GpsPosition, Dest::Waypoints] {
            app.open(d);
            assert!(needs(&app, false, false).screen);
        }
        for p in [crate::screens::gps::Page::Satellites, crate::screens::gps::Page::Go] {
            app.screen = crate::Screen::Gps(crate::screens::gps::Gps::new(p));
            assert!(needs(&app, false, false).screen);
        }
        app.go_home();
        assert!(!needs(&app, false, false).any());
        assert!(needs(&app, true, false).alarm, "the arrival alarm armed (Arrival::armed)");
        let mut a = Arrival::default();
        assert!(!a.armed(100), "no waypoint being gone to: a stored waypoint alone is not a need");
        a.target(Some(place(Pos { lat: 0, lon: 0 })));
        assert!(a.armed(100));
    }

    /// GPS-1.5 (e): the satellite tracker open needs a position unless a fixed one stands in; Auto then powers
    /// the module (a Discord report, ferrite#98: Auto never searched with the tracker open).
    #[test]
    fn auto_needs_the_satellite_tracker_without_a_fixed_position() {
        use crate::screens::nav::Dest;
        let mut app = auto_app();
        app.open(Dest::Satellites);
        assert!(app.sat_open());
        assert!(needs(&app, false, false).sat, "the tracker, no fixed position");
        auto_step(&mut app, &F(false), false, 0);
        assert!(app.gps_cfg().on, "Auto powers the module for the tracker");
        app.settings_mut().fixed_on = true;
        assert!(!needs(&app, false, false).sat, "the fixed position stands in (GPS-3)");
        app.settings_mut().fixed_on = false;
        app.go_home();
        assert!(!needs(&app, false, false).any(), "the tracker closed");
    }

    /// SAT-5: indoors, 10 minutes after the last fix, the tracker still predicts from it, after a fresh fix, the
    /// phone's position and the fixed one; GPS off drops it. Auto goes on powering the module for a new one.
    #[test]
    fn the_satellite_tracker_keeps_the_last_fix() {
        use crate::screens::nav::Dest;
        use ferrite_core::sat::data::{Live, State};
        let (last, fixed, phone) = ((454_215_833, -756_976_667, 71), Pos { lat: 1, lon: 2 }, Pos { lat: 3, lon: 4 });
        let g = GpsData::new();
        assert_eq!(g.observer(), None, "never a fix");
        g.set_fix(GpsFix { alt_dm: 712, ..fix_at(1_000) });
        g.tick(1_000);
        assert_eq!(g.observer(), Some(last), "the current fix");
        g.set_fix(GpsFix { on: true, at_ms: 601_000, ..GpsFix::default() }); // searching
        g.tick(601_000);
        assert_eq!(g.observer(), Some(last), "the old one");
        assert_eq!(g.onboard_grid(), Some(pos_to_grid4(last.0, last.1)));

        let mut app = auto_app();
        app.sat_attach(std::boxed::Box::leak(std::boxed::Box::new(Live::new(crate::sat::SimSats::new(crate::sat::sample())))));
        app.open(Dest::Satellites);
        auto_step(&mut app, &g, false, 601_000);
        assert!(app.gps_cfg().on, "GPS-1.5 (e): still looking for a new fix");
        app.sat_clock(Some(crate::sat::SatUtc::Gps(crate::sat::SIM_T0)), g.observer());
        app.sat_tick();
        assert_ne!(app.sat_data().state(), State::NoPosition);

        g.set_fixed(Some(fixed));
        assert_eq!(g.observer(), Some((1, 2, 0)), "the fixed position before it");
        g.set_phone(crate::data::PhonePos { pos: phone, alt_m: Some(40), acc_m: 8, age_s: 0, send: false });
        assert_eq!(g.observer(), Some((3, 4, 40)), "the phone's before the fixed");
        g.set_fixed(None);
        g.tick(1_000_000);
        assert_eq!(g.observer(), Some(last), "the phone's stale, no fixed one");
        g.set_enabled(false);
        assert_eq!(g.observer(), None, "GPS off (GPS-25)");
        assert_eq!(g.onboard_grid(), None);
    }

    /// GPS-25, GPS-3, GPS-33: the old fix satellite mode goes on with (SAT-5) is nobody else's: from 3 minutes on a
    /// beacon, Nearby and the status icon have no fix, and a beacon due waits, then is skipped.
    #[test]
    fn a_beacon_never_gets_the_trackers_old_fix() {
        use crate::aprs_live::{AprsLive, Sending, FRAME_MAX};
        let g = GpsData::new();
        g.set_fix(fix_at(1_000));
        g.set_fix(GpsFix { on: true, at_ms: 2_000, ..GpsFix::default() }); // searching
        let app = auto_app();
        let (a, cfg, mut out) = (AprsLive::new(), crate::aprs::AprsCfg { beacon: 2, ..crate::aprs::AprsCfg::DEFAULT }, [0u8; FRAME_MAX]);
        for s in 181..900 {
            g.tick(s * 1000);
            assert!(g.observer().is_some(), "satellite mode has it");
            assert!(g.fix().is_none() && g.position().is_none(), "at {s} s");
            assert_eq!(g.state().0, GpsState::Searching);
            let f = app.beacon_fix(g.fix()); // as the APRS task asks
            assert!(f.is_none());
            assert_ne!(a.tick(s, Sending::All, true, b"VE3XYZ", f, &cfg, &mut out).what, "Beacon", "at {s} s");
        }
    }

    /// GPS-1.5 (a), APRS-29.2: Tracker (beacons only, APRS mode itself off) needs a position like APRS mode does,
    /// so Auto powers the module for its beacons, unless they send the fixed position.
    #[test]
    fn auto_needs_a_position_for_tracker() {
        let mut app = auto_app();
        app.set_aprs_select(1);
        assert!(!app.aprs_on() && app.aprs_positions(), "Tracker: APRS mode off, beacons on");
        assert!(needs(&app, false, false).aprs, "Tracker's beacons need a position");
        (app.settings_mut().fixed_on, app.settings_mut().aprs_fixed) = (true, true);
        assert!(!needs(&app, false, false).aprs, "the source Fixed sends the fixed position (APRS-31)");
        app.settings_mut().fixed_on = false;
        app.set_aprs_select(0);
        assert!(!needs(&app, false, false).aprs, "Off needs nothing");
    }

    /// GPS-33.1: with beacons Off (no GPS-1.5 need), a Beacon now waiting for a fresh fix powers Auto's module.
    #[test]
    fn auto_powers_for_a_beacon_waiting() {
        struct W;
        impl Data for W {
            fn version(&self) -> u32 {
                0
            }
            fn beacon(&self) -> crate::data::Beacon {
                crate::data::Beacon { fix_wait: true, ..Default::default() }
            }
        }
        let mut app = auto_app();
        app.set_aprs(crate::aprs::AprsCfg { beacon: 0, ..crate::aprs::AprsCfg::DEFAULT });
        app.set_aprs_mode(true);
        auto_step(&mut app, &F(false), false, 0);
        assert!(!app.gps_cfg().on, "beacons off: no need");
        auto_step(&mut app, &W, false, 1_000);
        assert!(app.gps_cfg().on, "a beacon waiting for a fix");
    }

    /// GPS-1.5: when the last need ends the module powers off a minute later, and a screen closed and opened
    /// again inside the minute doesn't cycle it. Off and On don't follow the needs; Auto doesn't power the module
    /// with nothing needing it.
    #[test]
    fn auto_holds_a_minute() {
        use crate::screens::nav::Dest;
        let mut app = auto_app();
        let none = F(false);
        auto_step(&mut app, &none, false, 0);
        assert!(!app.gps_cfg().on, "Auto, no need: off (PA8, as Off)");
        app.open(Dest::GpsPosition);
        auto_step(&mut app, &none, false, 1_000);
        assert!(app.gps_cfg().on && app.gps_auto().powered());
        app.go_home();
        auto_step(&mut app, &none, false, 30_000);
        assert!(app.gps_cfg().on, "held after the screen closed");
        app.open(Dest::Waypoints); // opened again inside the minute: the module stayed on
        auto_step(&mut app, &none, false, 40_000);
        app.go_home();
        auto_step(&mut app, &none, false, 99_000);
        assert!(app.gps_cfg().on, "a minute from the last need (40 s), not the first");
        auto_step(&mut app, &none, false, 100_000);
        assert!(!app.gps_cfg().on, "off a minute after the last need");
        // Off and On
        app.open(Dest::GpsPosition);
        app.settings_mut().gps = crate::settings::GPS_OFF;
        auto_step(&mut app, &none, false, 101_000);
        assert!(!app.gps_cfg().on, "Off: off with a GPS screen open (GPS-1.1)");
        app.go_home();
        app.settings_mut().gps = crate::settings::GPS_ON;
        auto_step(&mut app, &none, false, 102_000);
        assert!(app.gps_cfg().on, "On: on with nothing needing it (GPS-1.2)");
    }

    /// GPS-1.5 (d): the clock from GPS (0 6 6) takes one fix after power-on, then nothing more for the clock; with
    /// the clock not from GPS it needs nothing.
    #[test]
    fn auto_power_on_clock_fix() {
        let mut app = auto_app();
        app.settings_mut().clock_gps = true;
        assert!(app.gps_auto().clock_pending());
        auto_step(&mut app, &F(false), false, 0);
        assert!(app.gps_cfg().on, "power-on: the clock's fix");
        auto_step(&mut app, &F(false), false, 300_000);
        assert!(app.gps_cfg().on, "still waiting for the fix");
        auto_step(&mut app, &F(true), false, 310_000);
        assert!(!app.gps_auto().clock_pending(), "the fix taken");
        auto_step(&mut app, &F(false), false, 359_000);
        assert!(app.gps_cfg().on, "the minute's hold, from the last look that needed it");
        auto_step(&mut app, &F(false), false, 360_000);
        assert!(!app.gps_cfg().on, "then nothing more for the clock");
        let mut app = auto_app(); // 0 6 6 not from GPS: no need
        auto_step(&mut app, &F(false), false, 0);
        assert!(!app.gps_cfg().on);
    }

    /// GPS-1.5, PWR-24.4: in Low Power Mode GPS is off whatever the setting and whatever needs it; a power-on in the
    /// mode takes no clock fix, nor does leaving it.
    #[test]
    fn auto_off_in_low_power_mode() {
        if ferrite_core::model::NO_LPM {
            return; // the RM-08 has no Low Power Mode
        }
        let mut app = auto_app();
        app.settings_mut().clock_gps = true;
        app.set_lpm_mode(1); // On: in at once
        assert!(app.low_power());
        app.open(crate::screens::nav::Dest::GpsPosition);
        auto_step(&mut app, &F(false), false, 0);
        assert!(!app.gps_cfg().on, "Auto: off in the mode");
        assert!(!app.gps_auto().clock_pending(), "a power-on in the mode takes no clock fix");
        app.settings_mut().gps = crate::settings::GPS_ON;
        assert!(!app.gps_cfg().on, "On: off in the mode too");
        app.settings_mut().gps = crate::settings::GPS_AUTO;
        app.set_lpm_mode(0);
        assert!(!app.low_power());
        app.go_home();
        auto_step(&mut app, &F(false), false, 1_000);
        assert!(!app.gps_cfg().on, "left: no clock fix taken on leaving");
    }

    /// GPS-6: the status-bar icon shows while the module is powered: in Auto the GPS task is told off with nothing
    /// needing it, so it publishes "off" and the bar shows no icon; powered, searching.
    #[test]
    fn auto_icon_follows_the_module() {
        let mut app = auto_app();
        auto_step(&mut app, &F(false), false, 0);
        let g = GpsData::new();
        g.set_fix(GpsFix { on: app.gps_cfg().on, ..GpsFix::default() });
        assert_eq!(g.state().0, GpsState::Off, "Auto, unneeded: no icon");
        app.open(crate::screens::nav::Dest::GpsPosition);
        auto_step(&mut app, &F(false), false, 1_000);
        g.set_fix(GpsFix { on: app.gps_cfg().on, at_ms: 1_000, ..GpsFix::default() });
        assert_eq!(g.state().0, GpsState::Searching, "powered: the icon, searching");
    }

    /// GPS-1: 0 6 1 turns Off, Auto, On in turn (stored 0, 2, 1); # resets it to Auto (GPS-1.4).
    #[test]
    fn menu_off_auto_on() {
        use crate::settings::{GPS_AUTO, GPS_OFF, GPS_ON};
        let mut app = crate::App::new(crate::tests::set(), crate::tests::alert());
        app.settings_mut().gps = GPS_OFF;
        let shown = |app: &crate::App| {
            let mut b = ferrite_ui::text::Buf::<24>::new();
            crate::screens::groups::wired(app, &ferrite_core::msg::Device::default(), &[6, 1], &mut b);
            std::string::String::from_utf8_lossy(b.as_bytes()).into_owned()
        };
        assert_eq!(shown(&app), "Off");
        for (want, name) in [(GPS_AUTO, "Auto"), (GPS_ON, "On"), (GPS_OFF, "Off")] {
            crate::screens::groups::change(&mut app, &[6, 1], 1);
            assert_eq!((app.settings().gps, shown(&app).as_str()), (want, name));
        }
        crate::screens::groups::change(&mut app, &[6, 1], -1);
        assert_eq!(app.settings().gps, GPS_ON);
        crate::screens::groups::reset(&mut app, &[6, 1]);
        assert_eq!(app.settings().gps, GPS_AUTO);
    }

    /// GPS-23: a typed clock: real dates only, and back to UTC by the zone.
    #[test]
    fn clock_by_hand() {
        let t = parse_clock(b"202610081430").expect("a real date");
        assert_eq!(t, ferrite_core::gps::unix_time(81_026, 143_000).unwrap());
        assert!(parse_clock(b"202602300000").is_none(), "no 30 February");
        assert!(parse_clock(b"202402290000").is_some(), "2024 is a leap year");
        assert!(parse_clock(b"202613010000").is_none());
        assert!(parse_clock(b"202610082460").is_none());
        assert!(parse_clock(b"2026100814").is_none(), "12 digits");
        let utc0 = TIME_ZONES.iter().position(|&q| q == 0).unwrap() as u8;
        assert_eq!(local_to_utc(t, utc0), t);
        if let Some(east) = TIME_ZONES.iter().position(|&q| q == 4) {
            assert_eq!(local_to_utc(t, east as u8), t - 3600, "UTC+1: local is an hour ahead");
        }
    }

    /// GPS-18: the satellites page's list, from the GPS task's sky: used and BeiDou marks, azimuth in degrees;
    /// none while the module is off; a new sky is a change the screens see, the same one again isn't.
    #[test]
    fn satellites() {
        use ferrite_core::msg::{GpsSky, SkySat};
        let g = GpsData::default();
        let mut sky = GpsSky { n: 3, sat: [SkySat::default(); 16] };
        sky.sat[0] = SkySat { prn: 5, snr: 40, elev: 60, azim_2: 90, flags: 1 };
        sky.sat[1] = SkySat { prn: 21, snr: 0, elev: 10, azim_2: 170, flags: 2 };
        sky.sat[2] = SkySat { prn: 9, snr: 23, elev: 0, azim_2: 0, flags: 4 };
        let v = g.version();
        g.set_sky(sky);
        assert_eq!(g.version(), v + 1);
        g.set_sky(sky);
        assert_eq!(g.version(), v + 1, "the same sky: no change");
        assert_eq!(g.sats(), 0, "the module off: none");
        assert!(g.sat(0).is_none());
        g.set_fix(GpsFix { on: true, ..GpsFix::default() });
        assert_eq!(g.sats(), 3);
        let s = g.sat(0).unwrap();
        assert_eq!((s.prn, s.snr, s.used, s.beidou, s.elev, s.azim), (5, 40, true, false, 60, 180));
        let s = g.sat(1).unwrap();
        assert_eq!((s.used, s.beidou, s.azim), (false, true, 340));
        assert!(g.sat(0).unwrap().placed && g.sat(1).unwrap().placed && !g.sat(2).unwrap().placed, "GPS-18.2");
        assert!(g.sat(3).is_none());
        assert!(g.raw().on);
    }

    /// GPS-12, GPS-28: the arrival alarm keeps the module awake only while it watches a waypoint with a radius.
    #[test]
    fn arrival_armed() {
        let mut a = Arrival::default();
        assert!(!a.armed(100));
        a.target(Some(place(Pos { lat: 0, lon: 0 })));
        assert!(a.armed(100));
        assert!(!a.armed(0), "the alarm off");
        assert_eq!(a.check(Pos { lat: 0, lon: 0 }, 0), None, "no radius: never fires");
    }

    #[test]
    fn pos_to_grid4_boundaries() {
        // W1AW / Newington CT ~ 41.7147 N, 72.7272 W -> FN31
        assert_eq!(&pos_to_grid4(417_147_000, -727_272_000), b"FN31");
        // Origin (0, 0) -> JJ00
        assert_eq!(&pos_to_grid4(0, 0), b"JJ00");
        // -90, -180 -> AA00
        assert_eq!(&pos_to_grid4(-900_000_000, -1_800_000_000), b"AA00");
        // +180 wraps to -180 (lon field A, square 0)
        assert_eq!(&pos_to_grid4(0, 1_800_000_000), b"AJ00");
        // +90 northern pole clamps to lat field R, square 9 (never overflows past 'R'/'9')
        assert_eq!(&pos_to_grid4(900_000_000, 1_799_999_999), b"RR99");
        assert_eq!(&pos_to_grid4(900_000_000, 1_800_000_000), b"AR09");
    }

    #[test]
    fn onboard_fix_ignores_fixed_position() {
        let g = GpsData::new();
        g.set_fixed(Some(Pos { lat: 417_147_000, lon: -727_272_000 }));
        assert!(g.position().is_some(), "general position falls back to fixed");
        assert!(g.onboard_fix().is_none(), "onboard_fix must never return fixed position");
        g.set_fix(GpsFix { on: true, fix: 2, used: 6, lat: 417_147_000, lon: -727_272_000, unix: 1_700_000_000, at_ms: 1000, ..GpsFix::default() });
        g.tick(2000);
        assert!(g.onboard_fix().is_some(), "recent onboard fix returned");
    }

    #[cfg(feature = "hiram-exp")]
    #[test]
    fn distress_wakes_standby_but_respects_off_and_low_power() {
        use crate::screens::rad950::{Rad950Scr, PAGE_DISTRESS};
        use ferrite_core::gpspower::{GpsManager, EPH_HOLD_MS};

        let mut app = auto_app();
        app.set.gps = crate::settings::GPS_ON;
        app.set.fixed_on = true;
        let g = GpsData::new();
        let mut mgr = GpsManager::new();
        mgr.powered(0, true);
        mgr.fix(0, 0, true);
        let now = EPH_HOLD_MS;
        assert!(mgr.step(now, &demand(&app, &g, false, now), false).standby_s.is_some());

        app.screen = crate::Screen::Rad950(Rad950Scr { page: PAGE_DISTRESS, ..Rad950Scr::OPERATE });
        let d = demand(&app, &g, false, now + 1);
        assert!(mgr.step(now + 1, &d, false).poke);
        mgr.fix(now + 2, 0, true);
        assert_eq!(mgr.step(now + 3, &d, false).standby_s, None);

        app.set.gps = crate::settings::GPS_OFF;
        auto_step(&mut app, &g, false, now + 4);
        assert!(!mgr.step(now + 4, &demand(&app, &g, false, now + 4), false).power);
        if !ferrite_core::model::NO_LPM {
            app.set.gps = crate::settings::GPS_AUTO;
            app.set_lpm_mode(1);
            auto_step(&mut app, &g, false, now + 5);
            assert!(!demand(&app, &g, false, now + 5).on);
        }
    }

    #[cfg(feature = "flavour-hiram")]
    #[test]
    fn smart_gps_auto_sleeps_when_utc_and_grid_ready() {
        let mut app = auto_app();
        app.rad950_attach(std::boxed::Box::leak(std::boxed::Box::new(crate::rad950::Rad950Host::new())));
        app.set.gps = crate::settings::GPS_AUTO;
        app.set.clock_gps = true;
        app.set.fixed_on = true;
        app.open(crate::screens::nav::Dest::Rad950);
        let g = GpsData::new();

        // Off-grid with no UTC lock yet: rad950_time demands GPS, but demand.watch stays false so indoor backoff works.
        let n0 = needs(&app, false, false);
        assert!(n0.rad950_time, "needs GPS time before any UTC lock");
        assert!(!n0.rad950_pos, "fixed_on satisfies grid");
        assert!(!demand(&app, &g, false, 1000).watch, "FT8/RAD950 must not bypass indoor NO_SKY_MS backoff");

        // USB NTP clock arrives -> satisfies one-shot clock_gps and, once Rad950Host has utc_ready, clears rad950_time.
        app.set_clock_by_link(1_798_490_000);
        assert!(!app.gps_auto().clock_pending(), "USB NTP clock marks power-on clock fix done");
        let h = app.rad950_host_mut().unwrap();
        h.utc_sec = 1_798_490_000;
        h.utc_uncert_ms = 50;
        let n1 = needs(&app, false, false);
        assert!(!n1.rad950_time, "trusted UTC lock clears rad950_time demand");
        assert!(!n1.rad950_pos, "fixed_on clears rad950_pos demand");

        // On WWV sync screen without UTC lock: don't burn GPS power while syncing WWV/CHU.
        let h = app.rad950_host_mut().unwrap();
        h.utc_sec = 0;
        h.wwv_active = true;
        assert!(!needs(&app, false, false).rad950_time, "WWV sync screen should not wake GPS");
    }
}
