//! Home, watch layout (manual chapter 6; HomeA mock-up): the slots stacked A, B, C, the active one large.
//! Tuning, bands and zones, SLOT, V/M, scan, squelch and the hold-digit shortcuts ([`super::nav::hold_digit`]).
//! The other two layouts (single + scope, watch + activity: HOME-3) are drawn by [`super::layouts`].

use super::nav::Dest;
use super::shared::*;
use super::{Cx, HintList, Hints, View};
use crate::chan::{ChannelStore, ZoneId};
use crate::hints;
use crate::local::LOCAL;
use crate::keys::{KeyEvent, Press};
use crate::slot::{band_near, BANDS, STEPS};
use crate::{App, Screen};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, RadioCmd, SLOTS};
use ferrite_ui::fonts::*;
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Home has no state of its own: everything it shows is the App's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Home;

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render(app, band, cx)` draws the page (after
// [`render`]'s page change), `uncover(app, lcd, rect)` redraws what a closing popup covered, `hint_strip(app, lcd,
// cx)` may draw in the hint bar's place (true: no hints), and for tests `slot_rect(s, active)` says where slot `s`
// is drawn.
super::layout!("home");
pub(crate) use layout::{hint_strip, uncover};
#[cfg(test)]
pub(crate) use layout::slot_rect;

/// What a card shows: a slot's own (0), the APRS card (1, APRS-17), the broadcast card (2, BCR-26) or an off
/// slot's (3, HOME-15.2). A change redraws the card whole.
pub(crate) fn card_kind(app: &App, s: u8) -> u8 {
    if app.slot_off(s) {
        3
    } else if app.aprs_slot(s) {
        1
    } else if app.in_bcast_band(s) {
        2
    } else {
        0
    }
}

/// How long the S-meter holds a peak after the signal falls back from it.
pub(crate) const PEAK_HOLD_MS: u32 = 2_000;
/// How long a new signal's readings are left out of the peak: the Radio task reads the level, then retunes (a scan's
/// step, a turn of the knob) and publishes both together, so the first snapshots on a new frequency or channel can
/// still carry the old one's level and squelch. Four of its 50 ms polls; a scan's 70 ms steps never settle, a scan
/// held on a hit does.
const PEAK_SETTLE_MS: u32 = 200;

/// What the active slot is on, for the held peak: a change lets the peak go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MeterOn {
    Vfo,
    /// A memory channel, by its number.
    Channel(u16),
    /// A scan's step, by its position in the scan's list (`SlotLive::chan`, 1-based; 0 a VFO range step).
    ScanStep(u16),
}

/// The signal a held peak belongs to: the slot, the frequency it shows and what it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MeterSource {
    slot: u8,
    freq: Freq10,
    on: MeterOn,
}

/// [`Home`]'s drawing, on the panel or in a band: a new page cleared, then the UI's layout.
fn render(app: &mut App, lcd: &mut canvas::Band, cx: &Cx<impl ChannelStore>) {
    // HOME-3.1: the layout changed while home is up (from the terminal or Console: the menu's way goes through a
    // screen change, which clears): the whole area cleared and every region forgotten, as a new page. The cards
    // stayed behind under the strip's one card before. On a fresh screen (regions all forgotten) nothing more.
    // Low Power Mode's home keeps its own page state in R_PAGE (lowpower.rs); leaving it clears once from here.
    let key = Mix::new().h(&app.home_layout()).get() | 1;
    // 0 7 3 6: the drive view coming or going is a new page too (never on a UI without it: a constant false)
    let key = if app.drive_view() { key ^ 2 } else { key };
    let was = app.drawn.hash[R_PAGE];
    if was != key && !app.low_power() {
        if was != 0 {
            lcd.fill(0, w::SBAR_H, ferrite_ui::panel::W, w::HINT_Y - w::SBAR_H, BG);
            app.drawn.hash[R_HINT + 1..R_PAGE].fill(0);
            app.drawn.meter = [None; SLOTS];
        }
        app.drawn.hash[R_PAGE] = key;
    }
    layout::render(app, lcd, cx);
}

/// The S-meter's held peak: the active slot's bars on home, watch and single layouts (not the activity layout, the
/// dBm number, a broadcast, APRS or off slot's card). The highest level the open squelch showed stays marked above
/// the live bar until [`PEAK_HOLD_MS`] pass without the level reaching it again (a level as high renews the hold, a
/// higher one takes over); then it goes, and the next peak starts from the level then (lower ones in between
/// aren't kept). A new signal's first [`PEAK_SETTLE_MS`] make none. A [`MeterSource`] laid out flat, 16 bytes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeterPeak {
    /// The slot it is held for, [`MeterPeak::NO_SLOT`] for none; what that slot is on and the frequency it shows.
    slot: u8,
    /// Segments, as [`w::meter_level`] gives (0: none).
    level: u8,
    on: MeterOn,
    freq: Freq10,
    /// When it was last reached; with no level, when its signal took over (or, settled, [`PEAK_SETTLE_MS`] before the
    /// last one ran out) (ms, the App's clock).
    at: u32,
}

impl MeterPeak {
    const NO_SLOT: u8 = 0xFF;
    pub(crate) const NONE: MeterPeak = MeterPeak { slot: Self::NO_SLOT, level: 0, on: MeterOn::Vfo, freq: 0, at: 0 };

    fn source(&self) -> Option<MeterSource> {
        (self.slot != Self::NO_SLOT).then_some(MeterSource { slot: self.slot, freq: self.freq, on: self.on })
    }

    /// Held for `source`, which took over at `now`: none reached yet, settling.
    fn new(source: Option<MeterSource>, now: u32) -> Self {
        match source {
            Some(src) => MeterPeak { slot: src.slot, level: 0, on: src.on, freq: src.freq, at: now },
            None => MeterPeak { at: now, ..Self::NONE },
        }
    }
}

/// HOME-19: the active channel's distance and direction from here, as the zones page writes it, and what it was
/// found for (key 0: not yet). Found again only when the fix moves about 100 m, the channel changes or a record
/// does (as Nearby, CHAN-15): one record read then, never one a frame. 12 bytes.
#[derive(Clone, Copy, Debug)]
pub struct PlaceCache {
    key: u32,
    m: u32,
    deg: u16,
    has: bool,
}

impl PlaceCache {
    pub const NONE: PlaceCache = PlaceCache { key: 0, m: 0, deg: 0, has: false };
}

/// HOME-19: the key and the place of slot `s`'s channel (metres, bearing), from the cache when it is current; None
/// where none shows: not the active slot, not on a channel at rest (a VFO, a scan, the APRS or broadcast card), or
/// no fix and no fixed position.
fn place_get(app: &App, s: u8, live: &LiveAll, store: &impl ChannelStore) -> Option<(u32, Option<(u32, u16)>)> {
    let sl = &app.slots[s as usize];
    let num = sl.ch.filter(|_| s == app.active && sl.on_channel() && !live.slots[s as usize].scanning && card_kind(app, s) == 0)?.num;
    let here = super::zones::here(store)?;
    let key = Mix::new().h(&(here.lat / 10_000)).h(&(here.lon / 10_000)).h(&store.chan_version()).h(&num).get() | 1;
    let c = app.place;
    let p = if c.key == key { c.has.then_some((c.m, c.deg)) } else { store.position(num).map(|p| super::lists::dist_bearing(here, p)) };
    Some((key, p))
}

fn place_buf(p: Option<(u32, u16)>, units: u8) -> Buf<12> {
    let mut b = Buf::new();
    if let Some((m, deg)) = p {
        super::lists::place_text(m, deg, units, &mut b);
    }
    b
}

/// HOME-19: "NE 2.3km" for slot `s`'s card, empty where none shows; kept in the App's cache.
pub(crate) fn place(app: &mut App, s: u8, live: &LiveAll, store: &impl ChannelStore) -> Buf<12> {
    let got = place_get(app, s, live, store);
    if let Some((key, p)) = got {
        let (m, deg) = p.unwrap_or((0, 0));
        app.place = PlaceCache { key, m, deg, has: p.is_some() };
    }
    place_buf(got.and_then(|g| g.1), app.set.units)
}

/// [`place`] without the App's cache (the readback, LINK-19).
pub(crate) fn place_now(app: &App, s: u8, live: &LiveAll, store: &impl ChannelStore) -> Buf<12> {
    place_buf(place_get(app, s, live, store).and_then(|g| g.1), app.set.units)
}

/// The big card's line under a channel's name (HOME-4, HOME-19): the frequency small from x 15 (baseline
/// `f_base`), a split's TX frequency beside it ("145.115 00  TX 144.510", as the compact cards show it: ferrite#682),
/// and the channel's place right-aligned to `right` where it fits after both (the TX frequency wins).
#[inline(never)]
// pub: the RT-950 and XL home cards draw it (ui/rt950*/home.rs), the RM-08's doesn't, and its build mustn't call it unused
pub fn name_freq_line(lcd: &mut canvas::Band, right: i32, (y0, y1, base): (i32, i32, i32), f_base: i32, fl: Freq10, tx: &[u8], pl: &[u8]) {
    let d17 = &ferrite_ui::assets::DIG_17;
    let pl = if place_beside(fl, tx, pl, right) { pl } else { b"" };
    let pw = place_field(lcd, right, y0, y1, base, pl, SURFACE);
    let fe = w::freq(lcd, 15, (15 + w::freq_width(fl, d17, d17)).min(right - pw), f_base, fl, d17, d17, SUB, SUB, SURFACE);
    // the rest of the row up to the place: the TX frequency 8 px after the digits (whole, or not at all), or cleared
    let tx = if fe + 8 + text4_width(tx, &BODY) <= right - pw { tx } else { b"" };
    lcd.fill(fe, y0, (right - pw - fe).clamp(0, 8), y1 - y0, SURFACE);
    let tx_x = (fe + 8).min(right - pw);
    w::field(lcd, tx_x, right - pw - tx_x, y0, y1, base, tx, const { &w::st(&BODY, SUB, SURFACE, Align::Left) });
}

/// Whether [`name_freq_line`] draws the place: always beside the frequency alone (as before), beside a split's TX
/// only where both fit whole (the readback asks too).
pub(crate) fn place_beside(fl: Freq10, tx: &[u8], pl: &[u8], right: i32) -> bool {
    let d17 = &ferrite_ui::assets::DIG_17;
    tx.is_empty() || 15 + w::freq_width(fl, d17, d17) + 8 + text4_width(tx, &BODY) + 8 + text4_width(pl, &BODY) <= right
}

/// The big card's "TX 144.510" beside the small frequency under a channel's name (ferrite#682): a split, not scanning.
pub(crate) fn split_tx(cfg: &crate::slot::SlotCfg, scanning: bool) -> Buf<16> {
    let mut t = Buf::new();
    if cfg.split && !scanning {
        t.set(b"TX ");
        t.push(crate::slot::mhz3(cfg.offset.max(0) as Freq10).as_bytes());
    }
    t
}

/// HOME-19: the place right-aligned to `right` on rows `y0..y1`, 8 px clear left of it; the width taken (0: none).
pub(crate) fn place_field(lcd: &mut impl Panel, right: i32, y0: i32, y1: i32, base: i32, t: &[u8], bg: u16) -> i32 {
    if t.is_empty() {
        return 0;
    }
    let pw = text4_width(t, &BODY) + 8;
    w::field(lcd, right - pw, pw, y0, y1, base, t, &w::st(&BODY, SUB, bg, Align::Right));
    pw
}

impl App {
    /// The signal the meter's peak is held for now, or None where the meter holds none.
    fn meter_source(&self, live: &LiveAll) -> Option<MeterSource> {
        let s = self.active;
        let lv = &live.slots[s as usize];
        let freq = self.shown_freq(s, live);
        if !matches!(self.screen, Screen::Home) || self.home_layout() > 1 || self.set.smeter_dbm || card_kind(self, s) != 0 {
            return None;
        }
        // keyed, waiting for the other band relay (WATCH-11), or a retune the radio hasn't confirmed yet
        if live.tx.keyed || self.radio.keyed.is_some() || lv.relay || lv.freq == 0 || lv.freq != freq {
            return None;
        }
        let slot = self.slot(s);
        let on = match slot.ch.filter(|_| slot.on_channel()) {
            _ if lv.scanning => MeterOn::ScanStep(lv.chan),
            Some(c) => MeterOn::Channel(c.num),
            None => MeterOn::Vfo,
        };
        Some(MeterSource { slot: s, freq, on })
    }

    /// The held peak, each tick: let go when its signal changed or its hold ran out, then raised (or renewed) by
    /// the level now. Only a level the open squelch shows counts (the closed meter is empty, SQL-12.4), so noise
    /// under the threshold never leaves a mark; a receiver asleep (Battery Save) adds nothing either, nor does a new
    /// signal until it has settled ([`PEAK_SETTLE_MS`]). A hold running out on the same signal leaves it settled, so
    /// a burst right then is taken.
    pub(crate) fn meter_peak_tick(&mut self, now: u32, live: &LiveAll) {
        let source = self.meter_source(live);
        let p = &mut self.meter_peak;
        if p.source() != source {
            *p = MeterPeak::new(source, now);
        } else if now.wrapping_sub(p.at) >= PEAK_HOLD_MS {
            (p.level, p.at) = (0, now.wrapping_sub(PEAK_SETTLE_MS));
        }
        let Some(src) = source else { return };
        let lv = &live.slots[src.slot as usize];
        if live.rx_asleep || !lv.squelch_open || p.level == 0 && now.wrapping_sub(p.at) < PEAK_SETTLE_MS {
            return;
        }
        let level = w::meter_level(lv.rssi);
        if level > 0 && level >= p.level {
            (p.level, p.at) = (level, now);
        }
    }

    /// The peak to mark on slot `s`'s meter showing `lit` segments: the held one while it is above the bar, its
    /// hold hasn't run out and it is this slot's signal still; 0 none.
    pub(crate) fn meter_peak(&self, s: u8, live: &LiveAll, lit: u8) -> u8 {
        let p = &self.meter_peak;
        let held = p.slot == s && p.level > lit && self.now.wrapping_sub(p.at) < PEAK_HOLD_MS;
        if held && p.source() == self.meter_source(live) {
            p.level
        } else {
            0
        }
    }
}

/// BCR-26: a slot in the broadcast band: the frequency with the stereo pilot and SNR, the RDS text (the radio text
/// whole, wrapped on the large card; else the station name) and the signal. A slot in the band while another has
/// the broadcast says where it plays instead (BCR-22).
/// A broadcast card's report (BCR-26), as drawn and read back (LINK-19): the stereo pilot, the signal (dBuV) and
/// SNR while this slot plays, the RDS text (or, while another slot has the broadcast, where it plays), whether
/// that is radio text, and whether it is that note.
pub(crate) fn bcast_shown(app: &App, live: &LiveAll, s: u8) -> (bool, u8, u8, Buf<64>, bool, bool) {
    use crate::bcast::{rds_text, trim};
    let mine = app.bcast_slot() == Some(s);
    let (ps, rt, rssi, snr, stereo) = match live.mode {
        ModeLive::Fm { ps, rt, rssi, snr, stereo, .. } if mine && app.radio.fm_on => (ps, rt, rssi, snr, stereo),
        _ => ([b' '; 8], [0; 64], 0, 0, false),
    };
    match app.bcast_slot().filter(|_| !mine) {
        Some(b) => {
            let mut note = Buf::<64>::new();
            let _ = uwrite!(note, "Broadcast plays on {}", w::LETTERS[b as usize % 3] as char);
            (stereo, rssi, snr, note, true, true)
        }
        None => (stereo, rssi, snr, Buf::from(rds_text(&ps, &rt)), !trim(&rt).is_empty(), false),
    }
}

impl View for Home {
    fn own_side1(self) -> bool {
        true
    }

    /// KEY-19: ◀▶ step the band or zone (NAV-2).
    fn own_arrows(self) -> bool {
        true
    }

    fn own_hold_menu(self) -> bool {
        true // MENU-2: advanced settings
    }

    fn name(self) -> &'static str {
        "Home"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("HomeA.png")
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.clear(); // home's status bar shows no screen name
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        use Press::*;
        let big = app.keys.is_held(Key::Side(2));
        // PIN-5: channel-only mode: no V/M, editing, settings or MENU 0 (hold V/M, the zone list, still opens).
        // A digit on a VFO slot would open frequency entry, which channel-only mode hides too.
        if (matches!(
            (e.key, e.press),
            (Key::VfoMem, Short) | (Key::Slot | Key::Menu, Long) | (Key::Menu, Short) | (Key::Star, Long) | (Key::Side(2), LongUp)
        ) || matches!((e.key, e.press), (Key::Digit(_), Short)) && !app.slots[app.active as usize].on_channel())
            && app.chan_only_refuse()
        {
            return;
        }
        // APRS-19: the APRS slot can be looked at, not changed; APRS-17: hold MENU on it is its options.
        if app.aprs_slot(app.active) {
            match (e.key, e.press) {
                // APRS-17.3 (decisions 181, 257): OK (MENU) or hold MENU on the APRS slot opens the APRS list on the
                // row the hint bar names, one more OK runs it; a digit opens its row (OK 1: messages); 0 there is
                // still the full menu (MENU-25), so MENU 0 paths work as ever.
                // DEC-21: in Pager mode the pager list, on Pages
                (Key::Menu, Short | Long) if app.pager_on() => {
                    return app.open_screen(Screen::Options(super::opts::Options { of: super::opts::Of::PagerCard, row: 0, confirm: false }));
                }
                // APRS-17.3.1: OK is what the hint bar says, the heard list at once (APRS mode, KISS); hold MENU is
                // the APRS list. With beacons alone OK still opens the list on Beacon now, so a tap never transmits.
                (Key::Menu, Short) if app.aprs_holder() != Some(crate::aprs::Holder::Beacon) => return app.open(Dest::AprsHeard),
                (Key::Menu, Short | Long) => {
                    let row = if app.aprs_holder() == Some(crate::aprs::Holder::Beacon) { super::opts::APRS_ROW_BEACON_NOW } else { super::opts::APRS_ROW_HEARD };
                    return app.open_screen(Screen::Options(super::opts::Options { of: super::opts::Of::AprsCard, row, confirm: false }));
                }
                // the shortcuts that don't touch the slot (scope, watch) still run, and power, which is the APRS
                // power there (APRS-19.1)
                (Key::Digit(1 | 2 | 4), Long) => {}
                // MENU-34: hold ABC on the APRS slot opens its quick page, whatever holds C
                (Key::Slot, Long) => return app.open_screen(super::qgrid::Page::Aprs.screen()),
                // APRS-17.8: hold V/M on the APRS slot sends a beacon (a hold, so a bump never transmits)
                (Key::VfoMem, Long) if !app.pager_on() => return super::opts::beacon_now(app, store),
                // a tap says how (KISS and Pager hold C with no beacons: their refusal, below)
                (Key::VfoMem, Short) if !matches!(app.aprs_holder(), Some(crate::aprs::Holder::Kiss | crate::aprs::Holder::Frames | crate::aprs::Holder::Pager)) => {
                    app.show_toast(b"Hold V/M", b"to send a beacon", false);
                    return;
                }
                // APRS-19.2: SIDE1 + ▲▼ is C's own squelch, which still changes (below)
                (Key::Up | Key::Down, Short | Repeat) if app.keys.is_held(Key::Side(1)) => {}
                (Key::Up | Key::Down | Key::Left | Key::Right, Short | Repeat)
                | (Key::Digit(_), Long)
                | (Key::VfoMem | Key::Side(2) | Key::Digit(_), Short) => {
                    app.aprs_refuse(app.active);
                    return;
                }
                _ => {}
            }
        }
        match (e.key, e.press) {
            (Key::Up | Key::Down, Short | Repeat) if app.keys.is_held(Key::Side(1)) => {
                super::squelch::step(app, if e.key == Key::Up { 1 } else { -1 })
            }
            (Key::Up | Key::Down, Short | Repeat) => {
                if big {
                    app.keys.used(Key::Side(2));
                }
                step(app, if e.key == Key::Up { 1 } else { -1 }, big, store);
            }
            // VFO-22: SIDE1 + ◀▶ is the clarifier (SIDE1 + ▲▼ the squelch: SIDE1 holds the receive side)
            (Key::Left | Key::Right, Short | Repeat) if app.keys.is_held(Key::Side(1)) => {
                app.keys.used(Key::Side(1));
                app.step_clarifier(if e.key == Key::Right { 1 } else { -1 });
            }
            // BCR-25: ◀▶ seek on the broadcast slot's VFO
            (Key::Left | Key::Right, Short) if app.bcast_slot() == Some(app.active) && !app.slots[app.active as usize].on_channel() => {
                app.fm_seek(e.key == Key::Right)
            }
            // BCR-25.1 (ferrite#154, #95): a hold that starts on the broadcast VFO steps one band, to the neighbour,
            // and its further repeats do nothing; a hold elsewhere repeats through the bands as ever (KEY-4)
            (Key::Left | Key::Right, Repeat) if !app.slots[app.active as usize].on_channel() => {
                let m = app.keys.mark(e.key);
                if m != HOLD_OFF_BCAST {
                    let off = m == 0 && app.bcast_slot() == Some(app.active);
                    group(app, if e.key == Key::Right { 1 } else { -1 }, store);
                    app.keys.set_mark(e.key, if off { HOLD_OFF_BCAST } else { HOLD_STEPPED });
                }
            }
            (Key::Left | Key::Right, Short | Repeat) => group(app, if e.key == Key::Right { 1 } else { -1 }, store),
            (Key::Slot, Short) => {
                // NAV-5
                let old = app.active;
                // the RM-08: A/B toggles A and B; C is its data receiver (APRS, the pager), not a slot to select
                app.active = if const { crate::C_DATA_ONLY } { (app.active == 0) as u8 } else { (app.active + 1) % SLOTS as u8 };
                app.out.push(RadioCmd::Active(app.active));
                app.monitor_off_leaving(old); // SQL-14.1
            }
            (Key::Slot, Long) if app.slots[app.active as usize].on_channel() => app.screen = Screen::ChEdit(super::chedit::ChEdit::slot(0)), // EDIT-2
            (Key::Slot, Long) => app.screen = Screen::Edit(super::edit::Edit { cell: 0 }), // EDIT-1
            (Key::VfoMem, Short) => toggle_vfo(app, store),
            (Key::VfoMem, Long) => app.open(Dest::Zones), // KEY-26: the zone list, in VFO and channel mode alike
            (Key::Hash, Short) => {
                // ferrite#134: with the strip paused and a watched slot receiving, # is the watch's pause (WATCH-6)
                if app.strip_pausable() && !(app.strip_paused && app.watched_rx()) {
                    // MODE-5.1 (ferrite#120): single + scope: # pauses the strip, so the watch and APRS have the
                    // receiver; # again sweeps (this view's # is the pause, not the quick help)
                    app.strip_paused = !app.strip_paused;
                    if app.strip_paused {
                        app.toast_t(b"Scope paused", txt!("APRS, watch on"));
                    } else {
                        app.toast_t(b"Scope on", txt!("# pauses it"));
                    }
                } else if app.watched_rx() {
                    // HOME-10, WATCH-6
                    let pause = app.set.pause_s(); // 0 1 7 1
                    app.paused_until = Some(app.now.wrapping_add(pause as u32 * 1000));
                    app.out.push(RadioCmd::PauseWatch(pause));
                    // WATCH-6: the time 0 1 7 1 set, not always a minute
                    let mut t = Buf::<12>::from(b"for ");
                    t.push(app.set.pause_name().as_bytes());
                    app.show_toast(b"Watch paused", t.as_bytes(), false);
                } else {
                    // HOME-10: the quick help, its first page the holds; # goes on through the help pages,
                    // BACK home (the Status page is MENU 0 0 since decision 376)
                    app.push_back();
                    if super::help::SPLIT {
                        app.help_part = 0; // the holds' first part
                    }
                    app.screen = Screen::Info(super::info::Info { page: super::info::Page::Help(super::help::Help::Digits) });
                }
            }
            (Key::Menu, Short) => app.screen = Screen::Quick(super::quick::Quick { row: 0 }), // MENU-1
            (Key::Menu, Long) => app.screen = Screen::Advanced(super::advanced::Advanced { row: 0, from_quick: false }), // MENU-2
            (Key::Side(2), Short) => super::scan::side2(app, store), // SCAN-1
            // SCAN-1.1: BACK returns to a running scan's screen, without stopping it (it does nothing otherwise)
            (Key::Exit, Short) if super::scan::reopen(app) => {}
            // KEY-22: SIDE2 held alone opens the frequency counter when it comes up; SIDE2 + knob or ▲▼ (big
            // steps) never does, whenever the knob turns.
            (Key::Side(2), LongUp) => app.open(Dest::Counter),
            (Key::Side(1), Short | Long) => app.monitor_key(e.press), // SQL-9
            // KEY-18, SCAN-11: on a scanning slot \* skips the hit, as on the scan screen; otherwise quick mute.
            (Key::Star, Short) if app.scan_mask & 1 << app.active != 0 => super::scan::skip(app, app.active, store),
            (Key::Star, Short) => quick_mute(app), // HOME-15
            // HOME-17: hold \* is the quick menu (reverse is its PTT A); not while the active slot scans (KEY-18)
            (Key::Star, Long) if app.scan_mask & 1 << app.active != 0 => {}
            (Key::Star, Long) => super::qmenu::open(app),
            #[cfg(feature = "flavour-hiram")]
            (Key::Exit, Short) if app.hiram_boot || app.back.iter().flatten().any(|s| matches!(s, Screen::HiramHub(_))) => {
                #[cfg(feature = "hiram-sat-flight")]
                {
                    if app.tx_busy() || app.low_power() {
                        return;
                    }
                    app.screen = super::hiram_sat::open(app);
                }
                #[cfg(not(feature = "hiram-sat-flight"))]
                {
                    app.screen = Screen::HiramHub(super::hiram::HiramHubScr::default());
                }
                app.back = [None; crate::BACK_DEPTH];
                app.reconcile_mode();
            }
            (Key::Digit(d), Short) => app.open(Dest::Entry(d)), // NAV-4, VFO-11
            // HOME-8: the shortcut runs at the long press, a popup names it (KEY-11).
            (Key::Digit(d), Long) => super::nav::hold_digit(app, d, store),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        if app.keys.is_held(Key::Side(1)) {
            return super::squelch::step(app, d); // on the APRS slot too: C's own squelch (APRS-19.2)
        }
        if app.aprs_refuse(app.active) {
            return; // APRS-19
        }
        let big = app.keys.is_held(Key::Side(2));
        if big {
            app.keys.used(Key::Side(2));
        }
        step(app, d, big, store);
    }

    /// Home is drawn on the panel and, under a closing quick menu, in a canvas's bands (qmenu::repaint): through a
    /// [`canvas::direct`] band both ways, so its drawing (the cards, the other two layouts) is compiled once.
    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        render(app, &mut canvas::direct(lcd), cx);
    }

    fn hints(self, _: &App) -> Hints {
        Hints::NONE // built by hint_list (Screen::hints)
    }
}

impl Home {
    /// The hint bar (KEY-9): built at run time, so not a packed set ([`super::Screen::hints`]).
    pub(crate) fn hint_list(self, app: &App) -> HintList {
        if app.locked() {
            return hints!("#" "Hold: unlock").list();
        }
        let group = if app.slots[app.active as usize].on_channel() { "Zone" } else { "Band" };
        // MODE-5.1: in single + scope # is the strip's pause and says which way it goes
        let mid = if app.strip_pausable() && !(app.strip_paused && app.watched_rx()) {
            ("#", if app.strip_paused { "Scope" } else { "Pause" })
        } else if app.watched_rx() {
            ("#", "Pause")
        } else {
            ("OK", layout::OK_QUICK)
        };
        if app.aprs_slot(app.active) {
            // APRS-17 (decision 181): OK leads to the heard list, or with beacons alone to Beacon now; # pauses
            // watch while a watched slot is receiving (WATCH-6), else hold MENU is the APRS page.
            let ok = match app.aprs_holder() {
                Some(crate::aprs::Holder::Beacon) => ("OK", "Send"),
                Some(crate::aprs::Holder::Pager) => ("OK", "Pages"), // DEC-21
                _ => ("OK", "Heard"),
            };
            let third = if app.watched_rx() {
                ("#", "Pause")
            } else if app.pager_on() {
                ("Hold MENU", "Pager")
            } else {
                ("Hold MENU", "APRS")
            };
            return HintList::new(&[("ABC", "Next"), ok, third]); // the key as it is marked
        }
        let a = app.active;
        let group = if app.bcast_slot() == Some(a) && !app.slots[a as usize].on_channel() { "Seek" } else { group }; // BCR-25
        // HOME-10.1: hold ABC (the SLOT key, as marked), the slot's settings (EDIT-1, EDIT-2), where a tap's A·B·C
        // told nothing new
        // 0 7 3 6: on the RM-08's drive view the passenger's way out leads, editing is no driving thing
        if app.drive_view() {
            return HintList::new(&[("MENU+EXIT", "Hide"), mid, (ARROWS_LR, group)]);
        }
        #[cfg(feature = "flavour-hiram")]
        if app.hiram_boot || app.back.iter().flatten().any(|s| matches!(s, Screen::HiramHub(_))) {
            return HintList::new(&[("BACK", "Hub"), mid, (ARROWS_LR, group)]);
        }
        HintList::new(&[("Hold ABC", "Edit"), mid, (ARROWS_LR, group)])
    }
}

/// HOME-15, HOME-15.1: \* cycles the active slot Normal, Muted, Off, Normal. Muted: it still receives (state,
/// S-meter, the green LED), but its audio never reaches the speaker and never holds it from a watched slot. Off: no
/// chip listens to it at all, so its watch turns go to the other slots. The APRS slot: \* toggles Muted, \* \* from
/// either turns it off and \* back on as it was (HOME-15.3, ferrite#691). RAM only; each stays with its slot until
/// \* again.
/// HOME-15.1: how quickly a second \* must follow the first to turn the slot off.
pub(crate) const STAR_OFF_MS: u32 = 1000;

fn quick_mute(app: &mut App) {
    let a = app.active;
    let bit = 1 << a;
    // HOME-15.1: \* \* within a second turns a slot off; a later \* only unmutes
    // (this slot's own first \*: `star_at` carries the slots in its low bits)
    let recent = app.star_at != 0 && ((app.now as u16).wrapping_sub(app.star_at & !7) as u32) < STAR_OFF_MS;
    let armed = if recent { app.star_at as u8 & 7 } else { 0 };
    let quick = armed & bit != 0;
    app.star_at = if armed & !bit != 0 { app.star_at & !(bit as u16) } else { 0 };
    let aprs = app.aprs_slot(a);
    let (word, then): (&[u8], &[u8]) = if app.off & bit != 0 {
        app.off &= !bit;
        (b" on", b"")
    } else if quick && (app.mute & bit != 0 || aprs) {
        // muted to off; a latched monitor goes with it. HOME-15.3: the APRS slot from either, its mute back as it
        // was before the first \*, for \* to bring it back so
        app.mute = if aprs { app.mute ^ bit } else { app.mute & !bit };
        app.off |= bit;
        if app.monitor & bit != 0 {
            app.monitor &= !bit;
            app.out.push(RadioCmd::Monitor { slot: a, on: false });
        }
        (b" off", b"* turns it back on")
    } else {
        app.mute ^= bit;
        if app.mute & bit != 0 || aprs {
            app.star_at = app.now as u16 & !7 | (armed | bit) as u16;
        }
        if app.mute & bit != 0 {
            (b" muted", b"* unmutes, ** off")
        } else {
            (b" unmuted", if aprs { b"** turns it off".as_slice() } else { b"" })
        }
    };
    quiet_sent(app, a, word, then);
}

/// LINK-68: slot `s` straight to `want` (0 on, 1 muted, 2 off) with \*'s effects, from the link: the APRS slot is
/// never off (checked by the caller); off ends a latched monitor. Nothing changes, nothing is said.
pub(crate) fn set_quiet(app: &mut App, s: u8, want: u8) {
    let bit = 1 << s;
    let was = if app.off & bit != 0 { 2 } else if app.mute & bit != 0 { 1 } else { 0 };
    if want == was {
        return;
    }
    app.star_at = 0;
    (app.mute, app.off) = match want {
        0 => (app.mute & !bit, app.off & !bit),
        1 => (app.mute | bit, app.off & !bit),
        _ => (app.mute & !bit, app.off | bit),
    };
    if want == 2 && app.monitor & bit != 0 {
        app.monitor &= !bit;
        app.out.push(RadioCmd::Monitor { slot: s, on: false });
    }
    let word: &[u8] = match (want, was) {
        (1, _) => b" muted",
        (2, _) => b" off",
        (_, 2) => b" on",
        _ => b" unmuted",
    };
    quiet_sent(app, s, word, b"");
}

/// HOME-15: a slot's new mute and off to the Radio task and the watch, and the toast.
fn quiet_sent(app: &mut App, s: u8, word: &[u8], then: &[u8]) {
    app.send_mute();
    app.out.push(RadioCmd::SlotOff(app.off));
    app.out.push(RadioCmd::Watch(app.watch_mask())); // WATCH-2.1: an off slot's turns go to the others
    if s == crate::aprs::APRS_SLOT && app.c_packets() {
        app.set.aprs_mute = app.mute & 1 << s != 0; // APRS-2: \* on C held for packets is 0 5 9 6
    }
    let mut t = Buf::<16>::new();
    t.set(b"Slot ");
    t.push(&[b'A' + s]);
    t.push(word);
    app.show_toast(t.as_bytes(), then, false);
}

/// Knob or ▲▼ on home: a step in VFO mode (NAV-2), a channel in channel mode (NAV-1); big with SIDE2 (NAV-3).
pub(crate) fn step(app: &mut App, d: i32, big: bool, store: &impl ChannelStore) {
    let a = app.active as usize;
    // BCR-25: a VFO in the broadcast band steps by the FM step (0 2 6 1)
    let fm_step = (!big && app.in_bcast_band(a as u8)).then(|| crate::settings::FM_STEPS[app.set.fm_step as usize % 3].0 as i32 * 1000);
    if app.slots[a].on_channel() {
        let (z, pos) = (app.slots[a].zone, app.slots[a].pos);
        let n = app.zlen(store, z) as i32; // CHAN-34: Local's from its list
        if n == 0 {
            return;
        }
        // channels before it deleted, or its zone, moved it in the list: the step is from the channel, not its old place
        let pos = match app.slots[a].ch {
            Some(c) if z != LOCAL && app.zat(store, z, pos).is_none_or(|o| o.num != c.num) => store.by_num(c.num).filter(|(o, _)| o.zone == z).map_or(pos, |o| o.1),
            _ => pos,
        };
        let mut p = (pos as i32 + d * if big { 10 } else { 1 }).rem_euclid(n);
        // CHAN-26: channels below 18 MHz are HF mode's; stepping goes past them
        for _ in 0..n {
            if app.zat(store, z, p as u16).is_some_and(|c| !c.hf_mode_only()) {
                break;
            }
            p = (p + d.signum()).rem_euclid(n);
        }
        let ch = app.zat(store, z, p as u16);
        (app.slots[a].pos, app.slots[a].ch) = (p as u16, ch);
        app.send_slot(a as u8);
    } else {
        let s = &mut app.slots[a];
        let step = if big { 100_000 } else { fm_step.unwrap_or(STEPS[s.cfg.step as usize % STEPS.len()].0 as i32) };
        // Plain steps from where it is (146.520 stays on its 5 kHz raster with a 12.5 kHz step); snapping to
        // the step is for typed entry (VFO-12). Kept inside what the chips tune.
        // VFO-18.1: the 8.33 kHz step moves channel to channel on its grid (25 kHz / 3), not by a flat 8.330 kHz
        let to = if !big && fm_step.is_none() && s.cfg.step == crate::slot::STEP_833 {
            crate::slot::step_833(s.vfo, d) as i32
        } else {
            s.vfo as i32 + d * step
        };
        // VFO-14, VFO-21: from 18 MHz (below is HF mode's), over the gap no chip receives
        let f = ferrite_core::freq::over_gap(to.clamp(mhz(18) as i32, mhz(1300) as i32) as Freq10, d > 0);
        let from = s.vfo;
        (s.vfo, s.clar) = (f, 0); // VFO-22: a retune clears the clarifier
        s.mem[band_near(f)] = f;
        if app.hf_starts_low(a as u8, from) {
            app.send_slot(a as u8); // TX-36: the power went to Low with it
        } else {
            // VFO-7: reversed, the receiver goes with the input (a step put it back on the output)
            let freq = app.slots[a].cfg.rx_of(f);
            app.out.push(RadioCmd::TuneSlot { slot: a as u8, freq });
        }
    }
}

/// BCR-25.1: an ◀▶ hold on a home VFO that has stepped a band (its mark on the key tracker)...
const HOLD_STEPPED: u8 = 1;
/// ...and one that started on the broadcast VFO and stepped off it: its further repeats do nothing.
const HOLD_OFF_BCAST: u8 = 2;

/// ◀▶ on home: next band in VFO mode (NAV-2), next zone with channels in channel mode (NAV-1, CHAN-11); Local,
/// when on, after the last stored zone (CHAN-34).
pub(crate) fn group(app: &mut App, d: i32, store: &impl ChannelStore) {
    let a = app.active as usize;
    let region = app.set.region();
    if app.slots[a].on_channel() {
        let from = app.slots[a].zone;
        // CHAN-37: with no zones, the implicit one ("No zone") stands in their place, so Local and it take turns
        let implicit = crate::chan::implicit_zone(store);
        let zones = if implicit { 1 } else { store.zones() as i32 };
        let ring = zones + crate::local::on(app) as i32;
        let zone = |r: i32| match r {
            _ if r == zones => LOCAL,
            0 if implicit => crate::chan::NO_ZONE,
            _ => r as ZoneId,
        };
        let mut r = match from {
            LOCAL => zones,
            crate::chan::NO_ZONE if implicit => 0,
            _ => from as i32,
        };
        let mut round = (0..ring).map(|_| {
            r = (r + d).rem_euclid(ring);
            zone(r)
        });
        // CHAN-11 (ferrite#494): a zone not marked "Shown on home" is passed over; Local and the implicit zone
        // have no such setting
        let shown = |z| z == LOCAL || z == crate::chan::NO_ZONE || store.data().zone_cfg(z).shown;
        let Some((z, first)) = next_zone(app, store, &mut round, &shown).filter(|&(z, _)| z != from) else { return };
        // CHAN-11.1: the zone left keeps its channel; the zone reached comes back on its own, else its first
        if let Some(c) = app.slots[a].ch {
            app.remember_zone(from, app.slots[a].pos, c.num);
        }
        if let Some(p) = last_slot_channel(app, store, z).or(Some(first)) {
            let ch = app.zat(store, z, p);
            let s = &mut app.slots[a];
            (s.zone, s.pos, s.ch) = (z, p, ch);
            app.send_slot(a as u8);
        }
    } else {
        let s = &mut app.slots[a];
        let (b, from) = (band_near(s.vfo), s.vfo);
        s.mem[b] = s.vfo;
        let nb = (b as i32 + d).rem_euclid(BANDS.len() as i32) as usize;
        // VFO-14: a place kept below 18 MHz (releases up to 0.9.18 tuned there) isn't home's: the band's start
        s.vfo = if ferrite_core::freq::receivable(s.mem[nb]) { s.mem[nb] } else { BANDS[nb].start };
        s.band_mode_change(b, nb, region); // VFO-1.1, VFO-1.2: the mode and step last used there come back
        if s.cfg.offset != 0 && !s.cfg.split {
            s.cfg.offset = s.cfg.offset.signum() * crate::slot::shift_at(s.vfo, region); // a split's TX stays where it is
        }
        app.hf_starts_low(a as u8, from); // TX-36
        app.send_slot(a as u8);
    }
}

/// V/M: VFO <-> channel (only with channels stored).
/// VFO-23 (nicFW's "Chan 2 VFO"): hold 9 on a channel, then OK, puts the slot's VFO on it, frequency and settings
/// (shift or split, tones, mode, power, step, busy lock), and switches to the VFO. The channel is untouched.
pub(crate) fn copy_to_vfo(app: &mut App) {
    let a = app.active as usize;
    let s = &mut app.slots[a];
    let Some(c) = s.ch.filter(|_| !s.vfo_mode) else { return };
    let mut cfg = c.cfg;
    if cfg.squelch == crate::slot::SQ_GLOBAL {
        cfg.squelch = s.cfg.squelch; // "Global" means the VFO's own level (SQL-6)
    }
    (s.vfo, s.cfg, s.vfo_mode) = (c.rx, cfg, true);
    app.send_slot(a as u8);
    app.toast_t(b"Copied to VFO", txt!("V/M: channel"));
}

/// HOME-15.3: the word muted while receiving shows beside the RX tag.
const MUTED: &[u8] = b"Muted";

/// A compact card's header state: the clarifier (or APRS-21's priority) in its colour `cc` when idle with one, else the
/// state (RX in bold; muted while receiving the bold RX, with "Muted" left of it, HOME-15.3).
fn compact_state<'a>(state: &'a str, clr: &'a Buf<16>, sc: u16, cc: u16) -> (&'a [u8], u16, &'static ferrite_ui::font4::Font4) {
    if state == "RX muted" {
        return (b"RX", GREEN, &BODY_B);
    }
    let f = if matches!(state, "RX" | "TX") { &BODY_B } else { &BODY };
    if state == "idle" && !clr.is_empty() { (clr.as_bytes(), cc, f) } else { (state.as_bytes(), sc, f) }
}

/// The green receive border (HOME-15.3, DEC-6.1.1), for the cards of both watch layouts: receiving, muted while
/// receiving, or DTMF heard (DEC-6.1) or a tone hint (TSRCH-13) holding the state word while the squelch is open.
pub(crate) fn rx_border(state: &str, squelch_open: bool) -> bool {
    matches!(state, "RX" | "RX muted") || matches!(state, "DTMF" | "CW" | "heard") && squelch_open
}

/// How wide the header's right side draws (HOME-4.3): the state (a tag on the large card for RX, MON, FM; idle shows
/// nothing there) and the clarifier or APRS note beside it, so the header can take the rest.
pub(crate) fn head_right_w(big: bool, state: &str, clr: &Buf<16>) -> i32 {
    let cw = if clr.is_empty() { 0 } else { text4_width(clr.as_bytes(), &BODY) };
    // the note beside a state word (the APRS priority, APRS-21): the word, 8 px, the note
    let beside = |w: i32| if cw > 0 { w + 8 + cw } else { w };
    let muted = if state == "RX muted" { text4_width(MUTED, &BODY) + 8 } else { 0 };
    if !big {
        let (t, _, f) = compact_state(state, clr, 0, 0);
        let w = text4_width(t, f) + muted;
        return if state == "idle" { w } else { beside(w) };
    }
    match state {
        "RX muted" => beside(32 + TAG_EXTRA + muted - 8), // HOME-15.3: the RX tag and "Muted" left of it
        "RX" | "TX" | "MON" | "WFM" => (text4_width(state.as_bytes(), &BODY_B) + 10).max(if cw > 0 { 32 + TAG_EXTRA + cw } else { 0 }),
        "idle" => cw,
        _ => beside(text4_width(state.as_bytes(), &BODY)),
    }
}

/// CHAN-11.1: how many zones remember the channel last used in them (RAM: 6 bytes each).
pub(crate) const ZONE_LAST: usize = 8;

impl App {
    /// CHAN-11.1: a slot leaving `zone` from channel `num` at `pos`: the zone keeps it, newest first, the oldest of
    /// [`ZONE_LAST`] dropped. Local isn't kept (its order follows where you are, CHAN-34).
    pub(crate) fn remember_zone(&mut self, zone: ZoneId, pos: u16, num: u16) {
        if zone == LOCAL {
            return;
        }
        let l = &mut self.zone_last;
        let i = l.iter().position(|e| e.0 == zone && e.2 != u16::MAX).unwrap_or(ZONE_LAST - 1);
        l.copy_within(0..i, 1);
        l[0] = (zone, pos, num);
    }
}

/// CHAN-11.1: the place of the channel last used in zone `z`, when that channel is still there and a home slot can
/// sit on it (not below 18 MHz, CHAN-26). None: not remembered, or the zone changed since.
pub(crate) fn last_slot_channel(app: &App, store: &impl ChannelStore, z: ZoneId) -> Option<u16> {
    let &(_, pos, num) = app.zone_last.iter().find(|e| e.0 == z && e.2 != u16::MAX)?;
    app.zat(store, z, pos).filter(|c| c.num == num && !c.hf_mode_only()).map(|_| pos)
}

/// The first channel in a zone a home slot can sit on: not one below 18 MHz (CHAN-26); Local's nearest (CHAN-34).
pub(crate) fn first_slot_channel(app: &App, store: &impl ChannelStore, z: ZoneId) -> Option<u16> {
    (0..app.zlen(store, z)).find(|&i| app.zat(store, z, i).is_some_and(|c| !c.hf_mode_only()))
}

/// The first of `zones` that `shown` lets by and holds a channel a home slot can sit on, and that channel's place.
/// Zones of channels below 18 MHz alone (shortwave stations) are each a walk through the records, and V/M went through all
/// of them: after one, a pass over the channels tells the rest.
#[inline(never)]
fn next_zone(app: &App, store: &impl ChannelStore, zones: &mut dyn Iterator<Item = ZoneId>, shown: &dyn Fn(ZoneId) -> bool) -> Option<(ZoneId, u16)> {
    const N: usize = crate::chan::MAX_ZONES as usize / 8;
    let mut usable: Option<[u8; N]> = None;
    let mut missed = false;
    for z in zones {
        if app.zlen(store, z) == 0 || !shown(z) {
            continue;
        }
        if missed && z < crate::chan::MAX_ZONES {
            let u = usable.get_or_insert_with(|| {
                let mut u = [0; N];
                for c in (0..store.count()).filter_map(|i| store.by_number(i)).filter(|c| !c.hf_mode_only()) {
                    if let Some(b) = u.get_mut(c.zone as usize / 8) {
                        *b |= 1 << (c.zone % 8);
                    }
                }
                u
            });
            if u[z as usize / 8] & 1 << (z % 8) == 0 {
                continue;
            }
        }
        if !missed {
            // the store's list of it now: the slot goes there, and the search for its first channel was a pass besides
            let mut on = app.slots.each_ref().map(|s| s.zone);
            on[app.active as usize] = z;
            store.slot_zones(on);
        }
        if let Some(p) = first_slot_channel(app, store, z) {
            return Some((z, p));
        }
        missed = true;
    }
    None
}

fn toggle_vfo(app: &mut App, store: &impl ChannelStore) {
    let a = app.active as usize;
    let need = app.slots[a].vfo_mode && app.slots[a].ch.is_none();
    // CHAN-37: with no zones, the implicit one ("No zone") holds every channel
    let implicit = crate::chan::implicit_zone(store).then_some(crate::chan::NO_ZONE);
    let first = if need { next_zone(app, store, &mut (0..store.zones()).chain(implicit), &|_| true) } else { None };
    let s = &mut app.slots[a];
    if s.vfo_mode {
        if s.ch.is_none() {
            match first {
                Some((z, p)) => {
                    (s.zone, s.pos) = (z, p);
                    s.ch = store.zone_at(z, p);
                }
                None => return app.show_toast(b"No channels yet", b"", false),
            }
        }
        s.vfo_mode = false;
    } else {
        s.vfo_mode = true;
    }
    app.send_slot(a as u8);
}

#[cfg(test)]
#[path = "home_place_tests.rs"]
mod place_tests;
