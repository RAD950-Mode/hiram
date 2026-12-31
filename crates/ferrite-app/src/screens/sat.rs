//! Satellite mode (MENU 0 3 6; manual chapter 28a, SAT-1 to SAT-20; mock-ups
//! https://claude.ai/artifact/ScfAxNJLH8UHkU5tHd18zh): the pass list (B22), the pass page before the rise and
//! overhead, keyed up (B23), and the pointing page (B24). While it is open (or under the screen up) the
//! satellite mode runs on the Radio task ([`super::activity::Mode::Sat`]): both chips, the downlink retuned each
//! second ([`App::sat_retune`]). The passes come from the source the platform gives ([`App::sat_attach`]).
//!
//! Keys. List: ▲▼ or the knob a pass, OK the pass page, # the alarm picker (SAT-12), ◀▶ one satellite or all.
//! Pass page: ◀▶ (and the knob) trim the downlink 100 Hz (SAT-8), 1-5 the transponder, * full or half duplex
//! (SAT-11), # the alarm picker, 0 the pointing page (0 again: the plot, SAT-17), PTT the uplink, BACK the list.
//! While an SSTV picture comes in, # opens it (SAT-14.5), and # or BACK there goes back to the pass.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::sat::{LEADS, SAT_SLOT};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_core::sat::data::State;
use ferrite_core::sat::pass::Pass;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

const LIST: u8 = 0;
const PASS: u8 = 1;
const POINT: u8 = 2;
/// SAT-14.5: the SSTV picture coming in, drawn as the SSTV screen draws it.
const PIC: u8 = 3;
#[cfg(feature = "flavour-hiram")]
const COMP_TX: u8 = 4;
/// `page`'s bit while keyed (the keyed layout, the red bar for the status bar).
const TX: u8 = 0x80;
/// No satellite filter.
const ALL: u8 = 0xFF;

/// The screen's state (12 bytes): the page, the satellite filter, the alarm picker (0 closed, else 1 + the lead
/// highlighted), the options page (SAT-22: 0 closed, else 1 + the row selected), and the pass selected or open, by
/// identity (satellite and rise), so the selection stays on it while prediction adds rows (SAT-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SatScr {
    pub page: u8,
    pub filter: u8,
    pub picker: u8,
    pub opt: u8,
    pub sat: u8,
    pub aos: u32,
}

impl SatScr {
    pub const LIST: SatScr = SatScr { page: LIST, filter: ALL, picker: 0, opt: 0, sat: 0, aos: 0 };

    /// The pass page on a pass.
    pub fn pass_of(p: &Pass) -> SatScr {
        SatScr { page: PASS, sat: p.sat, aos: p.aos, ..Self::LIST }
    }

    fn page(self) -> u8 {
        self.page & !TX
    }

    /// A pass open (its page, pointing page, keyed, or their options): the downlink tuned (SAT-8). The list and its
    /// alarm picker or options tune none (SAT-1, decision 503).
    pub(crate) fn on_pass(self) -> bool {
        #[cfg(feature = "flavour-hiram")]
        if self.page() == COMP_TX {
            return false;
        }
        self.page() != LIST
    }

    #[cfg(feature = "flavour-hiram")]
    pub(crate) fn is_comp_tx(self) -> bool {
        self.page() == COMP_TX
    }
}

/// MENU 0 3 6 (SAT-1): the pass list; refused while transmitting or repeating, as HF mode,
/// and with the active slot on 18-64 MHz.
pub fn open(app: &mut App) -> Screen {
    if app.tx_busy() || app.radio.mode == super::activity::Mode::Xb {
        app.show_toast(b"Satellites", if app.tx_busy() { b"not keyed" } else { b"stop repeater first" }, false);
        return app.screen;
    }
    if app.relay_refuses(super::activity::Mode::Sat) {
        return app.screen; // SAT-1.1
    }
    Screen::Sat(SatScr::LIST)
}

// ---- the list's rows ----

/// The passes shown: the filter's satellite, or all; none under the minimum elevation (SAT-22; the predictor
/// leaves them out already, Console's tracks may not).
fn shown(app: &App, filter: u8) -> impl Iterator<Item = Pass> + '_ {
    let d = app.sat_data();
    let min = app.min_el();
    (0..d.passes()).filter_map(move |i| d.pass(i)).filter(move |p| (filter == ALL || p.sat == filter) && p.max_el >= min)
}

/// The row of the selected pass (by identity; the first when it is gone).
fn sel_row(app: &App, s: SatScr) -> usize {
    shown(app, s.filter).position(|p| same(&p, s.sat, s.aos)).unwrap_or(0)
}

fn nth(app: &App, s: SatScr, i: usize) -> Option<Pass> {
    shown(app, s.filter).nth(i)
}

/// Pass `i` in the unfiltered pass list above `min_el` (used by Web Remote direct pass picker & readback).
#[cfg(feature = "flavour-hiram")]
pub(crate) fn shown_all_nth(app: &App, i: usize) -> Option<Pass> {
    shown(app, ALL).nth(i)
}

/// The same pass (satellite and rise; a refined rise moves it under two minutes).
#[inline(never)]
fn same(p: &Pass, sat: u8, aos: u32) -> bool {
    p.sat == sat && p.aos.abs_diff(aos) < 120
}

/// The alarm is set on this pass (SAT-12).
#[inline(never)]
fn alarmed(app: &App, p: &Pass) -> bool {
    app.sat_data().alarm().is_some_and(|a| a.sat == p.sat && a.aos.abs_diff(p.aos) < 120)
}

/// The pass the list or the page acts on.
fn target(app: &App, s: SatScr) -> Option<Pass> {
    if s.page() == LIST { nth(app, s, sel_row(app, s)) } else { app.sat.cur }
}

/// SAT-14.5: the SSTV picture coming in from the satellite: its mode, the lines so far and in all.
pub(crate) fn receiving(app: &App) -> Option<(&'static str, u16, u16)> {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = app;
        None
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        let rx = app.sstv.rx.filter(|_| app.sstv.sat && !app.sstv.open)?;
        let total = ferrite_core::usstv::Mode::by_vis(rx.vis).map_or(ferrite_core::sstv::LINES as u16, |m| m.lines);
        Some((ferrite_core::sstv::mode_name(rx.vis), rx.lines, total))
    }
}

/// SAT-14.5: the pass page's words for it: "Scottie S1, 47%" (a percentage: the lines so far and in all don't fit the
/// RM-08's column).
pub(crate) fn rx_text(app: &App, b: &mut Buf<24>) -> bool {
    let Some((mode, n, all)) = receiving(app) else { return false };
    let _ = uwrite!(b, "{}, {}%", mode, n as u32 * 100 / all.max(1) as u32);
    true
}

/// SAT-14.5: the line under the picture: where the satellite is and when it sets, to keep the antenna on it.
#[inline(never)]
pub(crate) fn track(app: &App, b: &mut Buf<40>) {
    let look = app.sat.cur.zip(app.sat_now()).filter(|(p, n)| p.up(*n)).and_then(|(p, n)| Some((p, n, app.sat_data().look(p.sat, n)?)));
    let Some((p, now, l)) = look else { return b.set(b"Pass over") };
    let _ = uwrite!(b, "Az {}\u{b0} El {}\u{b0}, sets in ", (l.az + 0.5) as u32 % 360, l.el.max(0.0) as u32);
    mmss_after(b, p.los() - now);
}

/// The uplink's power levels as the options and the pass page name them.
const POWER: [&str; 3] = ["Low", "Mid", "High"];

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `list`, `point`, `pass_page`, `opts_page`, `picker`,
// and `ROWS` (the list's rows on a page: the readback's top row).
super::layout!("sat");
use layout::ROWS;

/// Local time of UTC seconds: "hh:mm", or "2:32p" with the 12 h clock (MENU 0 6 6, SBAR-2.1).
fn hhmm(app: &App, utc: u32, b: &mut Buf<8>) {
    let (m, z) = crate::gpsdata::local_clock(utc, app.settings().tz);
    let _ = uwrite!(b, "{}", ferrite_ui::text::Clock(m, app.settings().clock == 1 && !z));
}

fn name_of(app: &App, sat: u8) -> Buf<16> {
    let mut b = Buf::new();
    if let Some(s) = app.sat_data().sat(sat) {
        b.set(s.name());
    }
    b
}

/// `out` filled with the last digits of `v`, zero-padded.
fn pad(mut v: u32, out: &mut [u8]) {
    for c in out.iter_mut().rev() {
        *c = b'0' + (v % 10) as u8;
        v /= 10;
    }
}

/// "436.805" (3 decimals) or "437.8042" (4).
fn mhz(f: Freq10, four: bool, b: &mut Buf<12>) {
    let (m, r) = (f / 100_000, f % 100_000);
    let (m, r, n) = if four {
        (m, r / 10, 4)
    } else {
        let r = (r + 50) / 100;
        if r >= 1000 { (m + 1, 0, 3) } else { (m, r, 3) }
    };
    let mut d = [b'.'; 5];
    pad(r, &mut d[1..=n]);
    let _ = uwrite!(b, "{}", m);
    b.push(&d[..=n]);
}

/// A shift in 10 Hz as "+4.2k".
fn khz(d: i32, b: &mut Buf<12>) {
    let t = (d.abs() + 5) / 10;
    let _ = uwrite!(b, "{}{}.{}k", if d < 0 { "-" } else { "+" }, t / 10, t % 10);
}

/// A tone in 0.1 Hz as "67.0".
/// The downlink's S-meter (0-9, 6 dB a unit from -127 dBm) and whether its squelch is open, from the snapshot.
fn s_level(live: &LiveAll) -> (i16, bool) {
    let (rssi, open) = match live.mode {
        ModeLive::Sat { rssi, open } => (rssi, open),
        _ => (-127, false),
    };
    (((rssi + 127) / 6).clamp(0, 9), open)
}

/// `secs` as m:ss after what `b` holds.
#[inline(always)]
fn mmss_after<const N: usize>(b: &mut Buf<N>, secs: u32) {
    b.push(mmss_or_h(secs).as_bytes());
}

#[inline(never)]
fn mmss_or_h(secs: u32) -> Buf<8> {
    let mut m = Buf::<8>::new();
    if secs >= 3600 {
        // SAT-17.1: an hour or more as hours and minutes ("1h03"): "62:45" was cut off in the pointing page's field
        let mins = secs / 60;
        let _ = uwrite!(m, "{}h{}{}", mins / 60, (mins % 60) / 10, mins % 10);
    } else {
        crate::screens::activity::mmss(secs, &mut m);
    }
    m
}

fn tone(t: u16, b: &mut Buf<12>) {
    let _ = uwrite!(b, "{}.{}", t / 10, t % 10);
}

/// SAT-24: how long before a pass's rise and after its set the satellite screen keeps the display lit (s).
pub const AWAKE_S: u32 = 300;

impl App {
    /// SAT-24: the satellite screen is open and a pass it shows is up or within [`AWAKE_S`] of its rise or set:
    /// the display doesn't sleep. The list: any pass listed (its filter); the other pages: the open satellite's
    /// passes. The window's end is kept ([`SatUi::awake_until`]): the pass page moves on to the next pass 30 s
    /// after the set, and a prediction after the set (a clock change, a move) drops the pass.
    ///
    /// [`SatUi::awake_until`]: crate::sat::SatUi::awake_until
    #[inline(never)]
    pub(crate) fn sat_awake(&mut self) -> bool {
        let Screen::Sat(s) = self.screen else {
            self.sat.awake_until = 0;
            return false;
        };
        let Some(now) = self.sat_now() else { return false };
        let near = |p: &Pass| now.saturating_add(AWAKE_S) >= p.aos && now <= p.los().saturating_add(AWAKE_S);
        let d = self.sat_data();
        let p = if s.page() == LIST {
            shown(self, s.filter).find(near)
        } else {
            self.sat.cur.filter(near).or_else(|| (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| p.sat == s.sat && near(p)))
        };
        if let Some(p) = p {
            self.sat.awake_until = p.los() + AWAKE_S;
        }
        // none far ahead: a pass is up 20 minutes at most, so a clock set back lets it go
        let on = now <= self.sat.awake_until && self.sat.awake_until - now <= 3600;
        if !on {
            self.sat.awake_until = 0;
        }
        on
    }

    /// The satellite screen's pass, kept current: the selected pass from the list, refreshed from the source
    /// (its rise refined), and the same satellite's next pass once it has set.
    fn sat_follow(&mut self, s: SatScr) {
        if self.sat.on.is_some_and(|o| !o.held) {
            return; // the list hasn't its satellite now: its place may be another's
        }
        let now = self.sat_now().unwrap_or(0);
        let d = self.sat_data();
        let mut best = (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| same(p, s.sat, s.aos));
        if best.is_none_or(|p| p.los() + 30 < now) {
            if let Some(n) = (0..d.passes()).filter_map(|i| d.pass(i)).find(|p| p.sat == s.sat && p.los() > now) {
                best = Some(n);
            }
        }
        if let Some(p) = best {
            self.sat.cur = Some(p);
            if p.aos != s.aos {
                if let Screen::Sat(m) = &mut self.screen {
                    m.aos = p.aos;
                }
            }
        }
    }
}

impl View for SatScr {
    fn name(self) -> &'static str {
        "Satellites"
    }

    fn title(self, app: &App, b: &mut Buf<10>) {
        #[cfg(feature = "flavour-hiram")]
        if self.page() == COMP_TX {
            b.set(b"FDX TX");
            return;
        }
        if self.page() == LIST {
            b.set(b"Passes");
        } else {
            let n = name_of(app, self.sat);
            b.set(&n.as_bytes()[..n.len().min(8)]);
        }
    }

    fn bar(self) -> bool {
        self.page & TX == 0
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        // SAT-22.1: hold 2 on the pass or pointing page cycles the satellite's uplink power, as hold 2 cycles TX
        // power on home (KEY-11); the same value as the options page's, used from the next key-up.
        #[cfg(feature = "flavour-hiram")]
        if e.press == Press::Long && e.key == Key::Digit(2) && self.page() == COMP_TX {
            if app.sat.comp.peers.locked != 0 {
                let next = match app.sat.comp.tx_power_ovr {
                    None => Some(0),
                    Some(0) => Some(1),
                    Some(1) => Some(2),
                    _ => None,
                };
                app.sat.comp.tx_power_ovr = next;
                app.sat_comp_push_locked(true);
                let label: &[u8] = match next {
                    None => b"Auto (Master)",
                    Some(0) => b"Low",
                    Some(1) => b"Mid",
                    _ => b"High",
                };
                app.show_popup(b"FDX TX power", label);
            }
            return;
        }
        if e.press == Press::Long && e.key == Key::Digit(2) && self.opt == 0 && self.picker == 0 && self.page() != LIST {
            let mut pr = app.sat_data().prefs(self.sat);
            pr.power = (pr.power + 1) % 3;
            set_prefs(app, self.sat, pr);
            #[cfg(feature = "flavour-hiram")]
            app.sat_comp_mark_dirty();
            let name = POWER[pr.power as usize % 3].as_bytes();
            let body: &[u8] = if self.page & TX != 0 { b"from the next key-up" } else { name };
            let head: &[u8] = if self.page & TX != 0 { [&b"Uplink: Low"[..], b"Uplink: Mid", b"Uplink: High"][pr.power as usize] } else { b"Uplink power" };
            app.show_popup(head, body);
            return;
        }
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        let mut s = self;
        #[cfg(feature = "flavour-hiram")]
        if s.page() == COMP_TX {
            let tx = s.page & TX;
            if app.sat.comp.peers.locked == 0 {
                if tx != 0 {
                    return;
                }
                let n = app.sat.comp.peers.count();
                match e.key {
                    Key::Up if app.sat.comp.peers.sel > 0 => app.sat.comp.peers.sel -= 1,
                    Key::Down if (app.sat.comp.peers.sel as usize) + 1 < n => app.sat.comp.peers.sel += 1,
                    Key::Digit(d @ 1..=4) if (d as usize) <= n => app.sat.comp.peers.sel = d - 1,
                    Key::Menu if n > 0 => {
                        if app.sat.comp.peers.lock_selected().is_some() {
                            app.sat.comp.xit_10hz = 0;
                            app.sat_comp_push_locked(true);
                        }
                    }
                    Key::Exit => {
                        app.sat_comp_set_role(ferrite_core::sat::companion::CompanionRole::Off);
                        s.page = LIST;
                        app.screen = Screen::Sat(s);
                    }
                    _ => {}
                }
            } else {
                // Independent FDX TX XIT trim (works live while keyed too: ±50 Hz fine, ±500 Hz coarse, 0 reset).
                let dx: Option<i16> = match e.key {
                    Key::Left => Some(-5),
                    Key::Right => Some(5),
                    Key::Down => Some(-50),
                    Key::Up => Some(50),
                    _ => None,
                };
                if let Some(step) = dx {
                    app.sat.comp.xit_10hz = (app.sat.comp.xit_10hz + step).clamp(-500, 500);
                    app.sat_comp_push_locked(true);
                } else if e.key == Key::Digit(0) {
                    app.sat.comp.xit_10hz = 0;
                    app.sat_comp_push_locked(true);
                } else if tx == 0 && e.key == Key::Exit {
                    app.sat.comp.peers.unlock();
                    app.sat.comp.tx_power_ovr = None;
                    app.sat.comp.xit_10hz = 0;
                }
            }
            return;
        }
        if s.opt != 0 {
            return opts_key(app, s, e.key);
        }
        if s.picker != 0 {
            match e.key {
                Key::Up => s.picker = (s.picker - 1).max(1),
                Key::Down => s.picker = (s.picker + 1).min(LEADS.len() as u8),
                Key::Digit(d @ 1..=5) => s.picker = d,
                Key::Menu => {
                    if let Some(p) = target(app, s) {
                        app.sat_set_alarm(p, s.picker - 1);
                    }
                    s.picker = 0;
                }
                Key::Exit | Key::Hash => s.picker = 0,
                _ => {}
            }
            app.screen = Screen::Sat(s);
            return;
        }
        if s.page() == PIC {
            // SAT-14.5: only the ways out: a trim or a transponder changed unseen would spoil the picture
            match e.key {
                Key::Exit | Key::Hash => s.page = PASS,
                Key::Digit(0) => s.page = POINT,
                _ => return,
            }
            app.screen = Screen::Sat(s);
            return;
        }
        if e.key == Key::Hash && s.page & TX == 0 && receiving(app).is_some() {
            s.page = PIC;
            app.screen = Screen::Sat(s);
            return;
        }
        if e.key == Key::Hash {
            // SAT-12: the picker on the pass's own lead when it has the alarm, else the last choice
            let on = target(app, s).filter(|p| alarmed(app, p));
            let lead = if on.is_some() { LEADS.iter().position(|&m| m == app.sat.alarm_lead).unwrap_or(2) as u8 } else { app.sat.lead };
            if target(app, s).is_some() {
                s.picker = lead + 1;
            }
            app.screen = Screen::Sat(s);
            return;
        }
        if s.page() == LIST {
            let n = shown(app, s.filter).count();
            let row = sel_row(app, s);
            let pick = |app: &App, s: &mut SatScr, i: usize| {
                if let Some(p) = nth(app, *s, i) {
                    (s.sat, s.aos) = (p.sat, p.aos);
                }
            };
            match e.key {
                Key::Up if row > 0 => pick(app, &mut s, row - 1),
                Key::Down if row + 1 < n => pick(app, &mut s, row + 1),
                Key::Left | Key::Right => {
                    // ◀▶: from all, the selected pass's satellite (its passes, the selection kept on that pass);
                    // then one satellite at a time, and past either end all again (Alex, Nov 3: it always showed
                    // the first satellite)
                    let k = app.sat_data().sats();
                    let f = if s.filter == ALL { None } else { Some(s.filter) };
                    let next = match (e.key, f) {
                        (_, None) => nth(app, s, row).map(|p| p.sat),
                        (Key::Right, Some(f)) => (f + 1 < k).then_some(f + 1),
                        (_, Some(f)) => f.checked_sub(1),
                    };
                    let keep = (s.sat, s.aos);
                    s.filter = next.filter(|_| k > 0).unwrap_or(ALL);
                    // the same pass if the new list has it, else its first
                    if !shown(app, s.filter).any(|p| same(&p, keep.0, keep.1)) {
                        pick(app, &mut s, 0);
                    }
                }
                Key::Menu => {
                    if let Some(p) = nth(app, s, row) {
                        app.sat.cur = Some(p);
                        app.screen = Screen::Sat(SatScr { page: PASS, sat: p.sat, aos: p.aos, ..s });
                        return;
                    }
                }
                #[cfg(feature = "flavour-hiram")]
                Key::Star => {
                    app.sat_comp_set_role(ferrite_core::sat::companion::CompanionRole::FdxTx);
                    app.screen = Screen::Sat(SatScr { page: COMP_TX, ..s });
                    return;
                }
                // BACK on one satellite's passes: all of them again, the selection kept (Alex, Nov 3); then home
                Key::Exit if s.filter != ALL => s.filter = ALL,
                Key::Exit => return app.back(),
                _ => {}
            }
            app.screen = Screen::Sat(s);
            return;
        }
        // the pass page and the pointing page
        let tx = s.page & TX;
        let mut pr = app.sat_data().prefs(s.sat);
        let ntp = app.sat_data().sat(s.sat).map_or(0, |x| x.ntp);
        #[cfg(feature = "flavour-hiram")]
        let linear = app.sat_data().sat(s.sat).is_some_and(|x| x.tp(pr.tp).is_some_and(|t| t.kind == ferrite_core::sat::Kind::Linear));
        #[cfg(not(feature = "flavour-hiram"))]
        let linear = false;
        let lim = if linear { 5000i16 } else { 500i16 };
        match e.key {
            Key::Left | Key::Right => {
                // Linear SSB/CW transponders use 50 Hz fine trim (±5); FM transponders use 100 Hz (±10).
                let step = if linear { 5 } else { 10 };
                pr.trim = (pr.trim + if e.key == Key::Right { step } else { -step }).clamp(-lim, lim);
                #[cfg(feature = "flavour-hiram")]
                app.sat_comp_mark_dirty();
            }
            #[cfg(feature = "flavour-hiram")]
            Key::Up | Key::Down if linear => {
                // Coarse ±1 kHz passband jump across inverting linear transponders (up to ±50 kHz = 100 kHz).
                pr.trim = (pr.trim + if e.key == Key::Up { 100 } else { -100 }).clamp(-lim, lim);
                app.sat_comp_mark_dirty();
            }
            Key::Digit(d @ 1..=5) if d <= ntp => {
                pr.tp = d - 1;
                #[cfg(feature = "flavour-hiram")]
                app.sat_comp_mark_dirty();
            }
            #[cfg(feature = "flavour-hiram")]
            Key::Digit(6) if tx == 0 => {
                use ferrite_core::sat::companion::CompanionRole;
                if app.sat.comp.role == CompanionRole::FdxRx {
                    app.sat_comp_set_role(CompanionRole::Off);
                    app.show_toast(b"FDX RX off", b"Single-radio mode", false);
                } else {
                    app.sat_comp_set_role(CompanionRole::FdxRx);
                    app.show_toast(b"FDX RX active", b"433.920 FSK sync", false);
                }
            }
            #[cfg(feature = "flavour-hiram")]
            Key::Digit(7) if tx == 0 && linear => {
                use ferrite_core::msg::LinearBw;
                app.sat.linear_bw = app.sat.linear_bw.next();
                let (h, sub): (&[u8], &[u8]) = match app.sat.linear_bw {
                    LinearBw::Ssb => (b"IF Filter: SSB", b"2.5 kHz tight"),
                    LinearBw::Narrow => (b"IF Filter: NAR", b"2.0 kHz sharp"),
                    LinearBw::Wide => (b"IF Filter: WID", b"3.8 kHz wide"),
                };
                app.show_toast(h, sub, false);
                if let Some(now) = app.sat_now() {
                    app.sat_retune(now, true);
                }
            }
            #[cfg(feature = "flavour-hiram")]
            Key::Digit(8) if tx == 0 && linear => {
                app.sat.linear_lsb = !app.sat.linear_lsb;
                let (h, sub): (&[u8], &[u8]) = if app.sat.linear_lsb {
                    (b"Sideband: LSB", b"BFO upper skirt")
                } else {
                    (b"Sideband: USB", b"BFO lower skirt")
                };
                app.show_toast(h, sub, false);
                if let Some(now) = app.sat_now() {
                    app.sat_retune(now, true);
                }
            }
            #[cfg(feature = "flavour-hiram")]
            Key::Digit(9) if tx == 0 && app.sat.comp.role == ferrite_core::sat::companion::CompanionRole::FdxRx => {
                app.sat_comp_queue_burst();
                app.show_toast(b"FDX Sync", b"Sent to TX radio", false);
            }
            Key::Star => {
                pr.hd = !pr.hd; // SAT-11: even keyed
                #[cfg(feature = "flavour-hiram")]
                app.sat_comp_mark_dirty();
            }
            Key::Digit(0) => s.page = if s.page() == POINT { PASS } else { POINT } | tx,
            Key::Exit if tx == 0 => {
                #[cfg(feature = "flavour-hiram")]
                if app.sat.comp.role == ferrite_core::sat::companion::CompanionRole::FdxRx {
                    app.sat_comp_set_role(ferrite_core::sat::companion::CompanionRole::Off);
                }
                s.page = LIST;
            }
            _ => {}
        }
        if app.sat_cur().is_some() {
            set_prefs(app, s.sat, pr); // (no longer held: not the choices of the one now at its place)
        }
        app.screen = Screen::Sat(s);
    }

    /// SAT-22: hold MENU on the pass list, a pass page, the pointing page or the alarm picker (closing it) opens
    /// the satellite's options; not while keyed (a toast says so).
    fn options(self, app: &mut App) -> bool {
        #[cfg(feature = "flavour-hiram")]
        if self.page() == COMP_TX {
            return false;
        }
        if self.page & TX != 0 {
            app.show_toast(b"Options", b"after you release PTT", false);
            return true;
        }
        let Some(p) = target(app, self) else { return false };
        app.screen = Screen::Sat(SatScr { opt: 1, picker: 0, sat: p.sat, aos: if self.page() == LIST { p.aos } else { self.aos }, ..self });
        true
    }

    fn knob(self, app: &mut App, d: i32, store: &impl ChannelStore) {
        // the list, the options and the alarm picker: a row; the pages: the trim (as ◀▶)
        #[cfg(feature = "flavour-hiram")]
        let list_like = self.page() == LIST || (self.page() == COMP_TX && app.sat.comp.peers.locked == 0) || self.opt != 0 || self.picker != 0;
        #[cfg(not(feature = "flavour-hiram"))]
        let list_like = self.page() == LIST || self.opt != 0 || self.picker != 0;
        let key = match (list_like, d > 0) {
            (true, true) => Key::Down,
            (true, false) => Key::Up,
            (false, true) => Key::Right,
            (false, false) => Key::Left,
        };
        for _ in 0..d.unsigned_abs().min(5) {
            if let Screen::Sat(s) = app.screen {
                s.key(app, KeyEvent { key, press: Press::Short }, store);
            }
        }
    }

    fn ptt(self, app: &mut App, down: bool) {
        #[cfg(feature = "flavour-hiram")]
        if self.page() == COMP_TX {
            if down {
                app.sat_comp_ptt();
                if app.radio.keyed == Some(SAT_SLOT) {
                    if let Screen::Sat(s) = &mut app.screen {
                        s.page |= TX;
                    }
                }
            }
            return;
        }
        if !down || self.page() == LIST {
            if down {
                super::nav::transmit(app); // KEY-7 from the list: home, as any screen
            }
            return;
        }
        #[cfg(feature = "flavour-hiram")]
        if app.sat.comp.role == ferrite_core::sat::companion::CompanionRole::FdxRx {
            app.show_toast(b"FDX RX active", b"Key on TX radio", false);
            return;
        }
        app.sat_ptt();
        if app.radio.keyed == Some(SAT_SLOT) {
            if let Screen::Sat(s) = &mut app.screen {
                s.page |= TX;
            }
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        #[cfg(feature = "flavour-hiram")]
        let on_comp_tx = self.page() == COMP_TX;
        #[cfg(not(feature = "flavour-hiram"))]
        let on_comp_tx = false;
        if on_comp_tx {
            // FDX TX companion never follows local pass predictions.
        } else if self.page() != LIST {
            app.sat_follow(self);
        } else if self.opt == 0 {
            // SAT-6: the selection is a pass, not a row: once there is one, rows arriving above it don't move it
            let row = shown(app, self.filter).position(|p| same(&p, self.sat, self.aos));
            if let (None, Some(p)) = (row, nth(app, self, 0)) {
                if let Screen::Sat(m) = &mut app.screen {
                    (m.sat, m.aos) = (p.sat, p.aos);
                }
            }
        }
        let keyed = app.radio.keyed == Some(SAT_SLOT);
        if keyed {
            // the Radio task refused (calibration, read-back, battery under load)
            // TX-50: a refusal after this key-up; unkeyed all the same, in case it keyed
            if let Some(r) = live.tx.refused.filter(|_| live.tx.slot == SAT_SLOT && live.tx.refusals != app.radio.refusals_at_key) {
                app.out.push(ferrite_core::msg::RadioCmd::Transmit { slot: SAT_SLOT, on: false });
                app.radio.keyed = None;
                app.sat.armed = 0; // SAT-10: nothing went out: the next key-up is still the pass's first
                super::transmit::refuse(app, SAT_SLOT, r);
                return;
            }
        }
        if let Screen::Sat(s) = &mut app.screen {
            if (s.page & TX != 0) != keyed {
                s.page = if keyed { s.page | TX } else { s.page & !TX };
            }
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let fresh = {
            // (a prediction that moves on or ends under the picker changes the whole page: drawn again, once)
            let under = if self.picker != 0 { (app.sat_data().version(), predict_progress(app).0) } else { (0, 0) };
            app.page(lcd, (self.page, self.picker != 0, self.filter, self.opt != 0, under))
        };
        // SAT-12.1: while the alarm picker is up the page under it waits (drawn once as it opens, whole again as it
        // closes): its countdown and live values redrew every second over the box and tore it (Nov 18, 2026)
        if self.picker != 0 && !fresh {
            return layout::picker(app, lcd, self.picker - 1);
        }
        if self.opt != 0 {
            return layout::opts_page(app, lcd, self);
        }
        match self.page() {
            LIST => layout::list(app, lcd, self),
            #[cfg(feature = "flavour-hiram")]
            COMP_TX => comp_tx_render(app, lcd, self.page & TX != 0, cx.live),
            _ if self.page & TX != 0 => layout::keyed(app, lcd, cx.live),
            POINT => layout::point(app, lcd, self, cx.live),
            #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
            PIC if self.page & TX == 0 => super::sstv::Sstv { send: None }.render(app, lcd, cx),
            _ => layout::pass_page(app, lcd, self, cx.live),
        }
        if self.picker != 0 {
            layout::picker(app, lcd, self.picker - 1);
        }
    }

    fn hints(self, app: &App) -> Hints {
        let keyed = self.page & TX != 0;
        if self.opt != 0 {
            if self.opt == OPT_TRIM {
                hints!("OK" "Reset", "0" "Full menu", "BACK" "Back")
            } else {
                hints!("OK" "Change", "0" "Full menu", "BACK" "Back")
            }
        } else if self.picker != 0 {
            hints!("OK" "Set", UD "Choose", "BACK" "Cancel")
        } else if cfg!(feature = "flavour-hiram") && {
            #[cfg(feature = "flavour-hiram")]
            { self.page() == COMP_TX }
            #[cfg(not(feature = "flavour-hiram"))]
            { false }
        } {
            #[cfg(feature = "flavour-hiram")]
            {
                if keyed {
                    hints!("PTT" "Release", LR "XIT", "0" "Reset")
                } else if app.sat.comp.peers.locked != 0 {
                    hints!("PTT" "Talk", LR "XIT", "BACK" "Peers")
                } else {
                    hints!("OK" "Pair", UD "Peer", "BACK" "Back")
                }
            }
            #[cfg(not(feature = "flavour-hiram"))]
            {
                hints!("BACK" "Back")
            }
        } else if self.page() == LIST {
            if self.filter != ALL {
                hints!("OK" "Open", LR "Satellite", "BACK" "All")
            } else {
                #[cfg(feature = "flavour-hiram")]
                { hints!("OK" "Open", "*" "FDX TX", "#" "Alarm") }
                #[cfg(not(feature = "flavour-hiram"))]
                { hints!("OK" "Open", "#" "Alarm", LR "Satellite") }
            }
        } else if keyed {
            if app.sat_data().prefs(self.sat).hd {
                hints!("PTT" "Release", "*" "HD", LR "Trim")
            } else {
                hints!("PTT" "Release", "*" "FD", LR "Trim")
            }
        } else if self.page() == PIC {
            hints!("#" "Pass", "0" "Point", "BACK" "Back")
        } else if receiving(app).is_some() {
            if self.page() == POINT {
                hints!("#" "Picture", "0" "Plot", "BACK" "Back")
            } else {
                hints!("#" "Picture", "0" "Point", "BACK" "Back")
            }
        } else if self.page() == POINT {
            hints!("PTT" "Talk", "0" "Plot", "BACK" "Back")
        } else if app.sat.cur.zip(app.sat_now()).is_some_and(|(p, n)| p.up(n)) {
            #[cfg(feature = "flavour-hiram")]
            if app.sat_cur().is_some_and(|(_, _, t, _)| t.kind == ferrite_core::sat::Kind::Linear) {
                return hints!("PTT" "Talk", LR "100Hz", UD "1kHz");
            }
            hints!("PTT" "Talk", LR "Trim", "1-5" "Mode")
        } else {
            let on = app.sat.cur.is_some_and(|p| alarmed(app, &p));
            if on {
                hints!("1-5" "Mode", "#" "Alarm on", "BACK" "Back")
            } else {
                hints!("1-5" "Mode", "#" "Alarm", "BACK" "Back")
            }
        }
    }
}

/// The open pass for the pass and pointing pages, or None with "Pass gone" drawn. The record can go and come back (its
/// flash read fails while the flash is busy, as just after the SSTV screen), so the page is cleared each way: the
/// message stayed under the pass, and the pass under the message.
#[inline(never)]
pub(crate) fn pass_shown(app: &mut App, lcd: &mut impl Panel) -> Option<(Pass, ferrite_core::sat::Sat, ferrite_core::sat::Transponder, ferrite_core::sat::data::Prefs)> {
    const R_GONE: usize = 15;
    let cur = app.sat_cur();
    if cur.is_none() != (app.drawn.hash[R_GONE] != 0) {
        let key = core::mem::take(&mut app.drawn.hash[R_PAGE]);
        app.new_page(lcd, key);
    }
    if cur.is_none() && app.dirty(R_GONE, 1) {
        app.empty(lcd, b"Pass gone", b"BACK for the list");
    }
    cur
}

// ---- the satellite's options (SAT-22) ----

/// The rows: Doppler, the uplink's power, duplex, the transponder, the trim; 1 + the row in `SatScr::opt`.
pub(crate) const OPT_ROWS: [(&str, crate::text::Txt); 6] = [
    ("Doppler", txt!("Both sides, or the 70 cm side only")),
    ("Uplink power", txt!("Low to start: a Yagi needs little")),
    ("Duplex", txt!("Half mutes the downlink while you talk")),
    ("Transponder", txt!("Which mode PTT and the page use")),
    ("Trim", txt!("Downlink fine tune; OK sets it to 0", rm08 = "Downlink fine tune; Push or MENU sets it to 0")),
    ("Lowest pass", txt!("Every satellite: passes peaking lower aren't listed")),
];
const OPT_TRIM: u8 = 5;

/// A satellite's choices changed: kept (the store writes them, SAT-2) and the radio retuned.
pub(crate) fn set_prefs(app: &mut App, sat: u8, pr: ferrite_core::sat::data::Prefs) {
    if pr == app.sat_data().prefs(sat) {
        return;
    }
    if let Some(d) = app.sat_data_mut() {
        d.set_prefs(sat, pr);
    }
    // SAT-1: from the list's options nothing is tuned (the pass open last was, for a moment)
    if let Some(now) = app.sat_now().filter(|_| app.sat_on_pass()) {
        app.sat_retune(now, true);
    }
}

/// Row `i`'s value now.
pub(crate) fn opt_value(app: &App, sat: u8, i: u8, b: &mut Buf<16>) {
    let pr = app.sat_data().prefs(sat);
    match i {
        1 => b.set(if pr.uhf_only { b"70 cm only" } else { b"Both sides" }),
        2 => b.set(POWER[pr.power.min(2) as usize].as_bytes()),
        3 => {
            #[cfg(feature = "flavour-hiram")]
            let linear = app.sat_data().sat(sat).is_some_and(|s| s.tp(pr.tp).is_some_and(|t| t.kind == ferrite_core::sat::Kind::Linear));
            #[cfg(not(feature = "flavour-hiram"))]
            let linear = false;
            b.set(if linear {
                if pr.hd { b"CW" } else { b"SSB" }
            } else if pr.hd {
                b"Half"
            } else {
                b"Full"
            });
        }
        4 => {
            let kind = app.sat_data().sat(sat).map_or("none", |s| s.tp_name(pr.tp)); // SAT-14.1: "SSTV" too
            let _ = uwrite!(b, "{} {}", pr.tp + 1, kind);
        }
        5 => {
            let mut k = Buf::<12>::new();
            khz(pr.trim as i32, &mut k);
            b.set(k.as_bytes());
            b.push(b"Hz");
        }
        _ => {
            let _ = uwrite!(b, "{}\u{b0}", app.min_el());
        }
    }
}

fn opts_key(app: &mut App, mut s: SatScr, key: Key) {
    let n = OPT_ROWS.len() as u8;
    let mut pr = app.sat_data().prefs(s.sat);
    let ntp = app.sat_data().sat(s.sat).map_or(0, |x| x.ntp);
    let change = |app: &mut App, pr: &mut ferrite_core::sat::data::Prefs, row: u8| match row {
        1 => pr.uhf_only = !pr.uhf_only,
        2 => pr.power = (pr.power + 1) % 3,
        3 => pr.hd = !pr.hd,
        4 => pr.tp = if pr.tp + 1 < ntp { pr.tp + 1 } else { 0 },
        5 => pr.trim = 0,
        // SAT-22 (decision 341): the minimum elevation, round 0, 5, 10, 15, 20 degrees; the list predicts again
        _ => app.set.sat_min_el = (app.set.sat_min_el + 1) % crate::settings::SAT_MIN_EL.len() as u8,
    };
    match key {
        Key::Up => s.opt = if s.opt > 1 { s.opt - 1 } else { n },
        Key::Down => s.opt = if s.opt < n { s.opt + 1 } else { 1 },
        Key::Digit(0) => {
            app.screen = Screen::Sat(SatScr { opt: 0, ..s });
            return app.open(super::nav::Dest::Advanced);
        }
        // MENU-25: a digit picks its row; OK changes it (a press each, round the values)
        Key::Digit(d) if d <= n => s.opt = d,
        Key::Menu => change(app, &mut pr, s.opt),
        Key::Exit => s.opt = 0,
        _ => {}
    }
    set_prefs(app, s.sat, pr);
    app.screen = Screen::Sat(s);
}

/// SAT-6's progress: satellites done and in all (the source says nothing but busy: the list's own count then).
fn predict_progress(app: &App) -> (u8, u8) {
    let d = app.sat_data();
    let all = d.sats();
    let mut seen = [false; 32];
    for p in (0..d.passes()).filter_map(|i| d.pass(i)) {
        seen[p.sat as usize % 32] = true;
    }
    (d.progress().unwrap_or((seen.iter().filter(|&&x| x).count() as u8, all)).0, all)
}

/// The readback (LINK-19): what the page shows, as values. `page`, the source's state (SAT-6) and progress, the
/// passes and the selected row; on a pass, its corrected frequencies, tones and choices.
pub(crate) struct Shown {
    pub state: State,
    pub done: u8,
    pub all: u8,
    pub rows: u8,
    pub sel: u8,
    pub top: u8,
}

pub(crate) fn shown_list(app: &App, s: &SatScr) -> Shown {
    let (done, all) = predict_progress(app);
    let rows = shown(app, s.filter).count();
    let sel = sel_row(app, *s);
    Shown { state: app.sat_data().state(), done, all, rows: rows as u8, sel: sel as u8, top: sel.saturating_sub(ROWS - 1) as u8 }
}

/// A list row as the readback gives it: the name, and "rises max min" ("UP" and the time to set while up), the
/// alarm's bell and lead.
pub(crate) fn row_text(app: &App, s: &SatScr, i: usize, name: &mut Buf<16>, value: &mut Buf<32>) -> bool {
    let Some(p) = nth(app, *s, i) else { return false };
    let now = app.sat_now().unwrap_or(0);
    *name = name_of(app, p.sat);
    let mut t = Buf::<8>::new();
    if p.up(now) {
        crate::screens::activity::mmss(p.los() - now, &mut t);
        let _ = uwrite!(value, "UP {}\u{b0} {}", p.max_el, crate::screens::lists::Txt(t.as_bytes()));
    } else {
        hhmm(app, p.aos, &mut t);
        let _ = uwrite!(value, "{} {}\u{b0} {}", crate::screens::lists::Txt(t.as_bytes()), p.max_el, (p.dur as u32 + 30) / 60);
    }
    if alarmed(app, &p) {
        let _ = uwrite!(value, " bell={}", app.sat.alarm_lead);
    }
    true
}

/// The pass page's frequencies as shown (SAT-8): the downlink and uplink corrected now (at the rise before it).
pub(crate) fn pass_freqs(app: &App) -> Option<(Freq10, Freq10)> {
    let (p, _, t, pr) = app.sat_cur()?;
    let now = app.sat_now()?;
    let at = if p.up(now) || now > p.los() { now } else { p.aos };
    let l = app.sat_data().look(p.sat, at)?;
    Some(crate::sat::corrected(&t, &l, &pr))
}

/// The readback's screen id (LINK-19): the page open, keyed apart.
pub(crate) fn page_id(s: &SatScr) -> &'static str {
    match s.page() {
        _ if s.opt != 0 => "SatOptions",
        _ if s.picker != 0 => "SatAlarm",
        LIST => "SatList",
        #[cfg(feature = "flavour-hiram")]
        COMP_TX => if s.page & TX != 0 { "SatCompKeyed" } else { "SatCompTx" },
        _ if s.page & TX != 0 => "SatKeyed",
        POINT => "SatPoint",
        PIC => "SatPicture",
        _ => "SatPass",
    }
}

#[cfg(feature = "flavour-hiram")]
fn hex4(v: u16, b: &mut Buf<32>) {
    const H: &[u8; 16] = b"0123456789ABCDEF";
    b.push(&[b'#', H[((v >> 12) & 0xF) as usize], H[((v >> 8) & 0xF) as usize], H[((v >> 4) & 0xF) as usize], H[(v & 0xF) as usize]]);
}

#[cfg(feature = "flavour-hiram")]
fn comp_sat_name(app: &App, norad: u32, b: &mut Buf<16>) {
    let d = app.sat_data();
    for i in 0..d.sats() {
        if let Some(s) = d.sat(i) {
            if s.id == norad {
                b.set(s.name());
                return;
            }
        }
    }
    let _ = uwrite!(b, "SAT {}", norad);
}

/// Companion `FDX TX` screen: peer picker (unpaired), live TX dashboard (locked), or red keyed view (`TX`).
#[cfg(feature = "flavour-hiram")]
#[inline(never)]
fn comp_tx_render(app: &mut App, lcd: &mut impl Panel, keyed: bool, live: &LiveAll) {
    use ferrite_ui::widgets as w;
    let locked = app.sat.comp.peers.locked;
    if locked == 0 {
        let count = app.sat.comp.peers.count();
        let sel = app.sat.comp.peers.sel as usize;
        let rssi_now = match live.mode {
            ModeLive::Sat { rssi, .. } => rssi,
            _ => -127,
        };
        if app.dirty(1, Mix::new().n(count as u32).n((rssi_now as i32 + 200) as u32).get()) {
            ferrite_ui::canvas::banded(lcd, 0, 22, 240, 40, BG, |lcd| {
                lcd.text4(8, 38, b"FDX TX COMPANION", &UI_12B, GREEN, BG);
                let mut sub = Buf::<32>::new();
                let _ = uwrite!(sub, "433.920 FSK \u{b7} {} peer{}", count, if count == 1 { "" } else { "s" });
                lcd.text4(8, 55, sub.as_bytes(), &UI_12, SUB, BG);
                lcd.fill(6, 60, 228, 1, LINE);
            });
        }
        let mut h = Mix::new().n(count as u32).n(sel as u32);
        for i in 0..count {
            if let Some(p) = app.sat.comp.peers.nth(i) {
                h = h.n(p.pkt.sender_id as u32).n(p.pkt.seq as u32).n((p.rssi as i32 + 200) as u32).n(p.pkt.down_freq);
            }
        }
        if app.dirty(2, h.get()) {
            ferrite_ui::canvas::banded(lcd, 0, 64, 240, 228, BG, |lcd| {
                if count == 0 {
                    lcd.text4(12, 116, b"Listening for FDX RX radio...", &UI_12B, TEXT, BG);
                    lcd.text4(12, 138, b"On your RX radio:", &UI_12, SUB, BG);
                    lcd.text4(12, 156, b"1. Open any satellite pass", &UI_12, SUB, BG);
                    lcd.text4(12, 174, b"2. Press 6 to enable FDX RX", &UI_12, SUB, BG);
                    lcd.text4(12, 198, b"Zero cables \xc2\xb7 flea-power FSK", &UI_12, DIM, BG);
                    return;
                }
                for i in 0..count {
                    let Some(p) = app.sat.comp.peers.nth(i) else { continue };
                    let y = 68 + i as i32 * 52;
                    let bg = if i == sel { SURFACE } else { BG };
                    lcd.fill_r(6, y, 228, 46, 4, bg);
                    if i == sel {
                        lcd.frame_r(6, y, 228, 46, 4, GREEN);
                    }
                    let mut top = Buf::<32>::new();
                    let call = p.pkt.call_str();
                    if call.is_empty() {
                        top.set(b"HIRAM");
                    } else {
                        top.set(call);
                    }
                    top.push(b" ");
                    let mut idb = Buf::<32>::new();
                    hex4(p.pkt.sender_id, &mut idb);
                    top.push(idb.as_bytes());
                    lcd.text4(14, y + 19, top.as_bytes(), &UI_12B, TEXT, bg);
                    let mut rb = Buf::<12>::new();
                    let _ = uwrite!(rb, "{} dBm", p.rssi);
                    w::field(lcd, 152, 76, y + 4, y + 22, y + 19, rb.as_bytes(), &w::st(&UI_12, GREEN, bg, Align::Right));

                    let mut bot = Buf::<32>::new();
                    let mut sn = Buf::<16>::new();
                    comp_sat_name(app, p.pkt.norad, &mut sn);
                    bot.set(sn.as_bytes());
                    bot.push(b" \xc2\xb7 ");
                    let mut df = Buf::<12>::new();
                    mhz(p.pkt.down_freq, false, &mut df);
                    bot.push(df.as_bytes());
                    lcd.text4(14, y + 38, bot.as_bytes(), &UI_12, SUB, bg);
                    let mode_s: &[u8] = if p.pkt.linear() {
                        if p.pkt.cw() { b"CW" } else { b"SSB" }
                    } else {
                        b"FM"
                    };
                    w::field(lcd, 184, 44, y + 24, y + 42, y + 38, mode_s, &w::st(&UI_12B, AMBER, bg, Align::Right));
                }
            });
        }
        return;
    }

    let Some(peer) = app.sat.comp.peers.locked_peer().copied() else { return };
    let elapsed_ms = app.now.wrapping_sub(peer.last_ms);
    let age_s = elapsed_ms / 1000;
    let up = app.sat_comp_up(&peer);
    let xit = app.sat.comp.xit_10hz;
    let pwr = app.sat.comp.tx_power_ovr.unwrap_or(peer.pkt.power()).min(2);
    let mode_s: &[u8] = if peer.pkt.linear() {
        if peer.pkt.cw() { b"LINEAR CW" } else { b"POLAR SSB" }
    } else {
        b"FM SAT"
    };
    let mut sn = Buf::<16>::new();
    comp_sat_name(app, peer.pkt.norad, &mut sn);

    if keyed {
        let secs = app.now.wrapping_sub(app.radio.t0) / 1000;
        let to = app.settings().tx_timeout_s().saturating_sub(secs);
        if app.dirty(1, Mix::new().n(secs).n(up).n(xit as u16 as u32).n(pwr as u32).b(sn.as_bytes()).get()) {
            let bg = ferrite_ui::theme::ALERT_BG;
            ferrite_ui::canvas::banded(lcd, 0, 0, 240, 296, BG, |lcd| {
                lcd.frame_r(2, 2, 236, 292, 4, RED);
                lcd.fill(4, 4, 232, 28, RED);
                lcd.text4(12, 23, b"ON AIR \xc2\xb7 FDX TX", &UI_12B, BG, RED);
                let mut tmb = Buf::<8>::new();
                mmss_after(&mut tmb, secs);
                w::field(lcd, 160, 70, 6, 28, 23, tmb.as_bytes(), &w::st(&UI_12B, BG, RED, Align::Right));

                lcd.text4(12, 58, sn.as_bytes(), &UI_12B, TEXT, BG);
                w::field(lcd, 120, 108, 42, 62, 58, mode_s, &w::st(&UI_12B, AMBER, BG, Align::Right));

                lcd.fill_r(8, 72, 224, 58, 4, bg);
                let mut uf = Buf::<12>::new();
                mhz(up, true, &mut uf);
                lcd.text4(16, 106, uf.as_bytes(), &DIG_26, TEXT, bg);
                let mut sub = Buf::<32>::new();
                let _ = uwrite!(sub, "Power: {}  \u{b7}  {} Hz/s", POWER[pwr as usize], peer.pkt.up_rate / 10);
                lcd.text4(16, 124, sub.as_bytes(), &UI_12, ferrite_ui::theme::ALERT_TONE, bg);

                let mut df = Buf::<12>::new();
                mhz(peer.pkt.down_freq, true, &mut df);
                let mut dn = Buf::<32>::new();
                dn.set(b"RX radio: ");
                dn.push(df.as_bytes());
                lcd.text4(12, 160, dn.as_bytes(), &UI_12, GREEN, BG);
                let mut xb = Buf::<32>::new();
                let mut xk = Buf::<12>::new();
                khz(xit as i32, &mut xk);
                xb.set(b"TX XIT: ");
                xb.push(xk.as_bytes());
                lcd.text4(12, 182, xb.as_bytes(), &UI_12B, if xit != 0 { AMBER } else { SUB }, BG);
                lcd.text4(12, 202, b"Knob: XIT \xc2\xb150Hz \xc2\xb7 0: Reset", &UI_12, SUB, BG);

                let mut tb = Buf::<32>::new();
                tb.set(b"Timeout ");
                mmss_after(&mut tb, to);
                lcd.text4(12, 276, tb.as_bytes(), &UI_12, SUB, BG);
            });
        }
        return;
    }

    // Locked standby dashboard
    if app.dirty(
        3,
        Mix::new()
            .n(up)
            .n(xit as u16 as u32)
            .n(peer.pkt.down_freq)
            .n(peer.pkt.trim as u16 as u32)
            .n(age_s)
            .n(pwr as u32)
            .n((peer.rssi as i32 + 200) as u32)
            .n(peer.pkt.flags as u32)
            .get(),
    ) {
        ferrite_ui::canvas::banded(lcd, 0, 22, 240, 274, BG, |lcd| {
            let mut hdr = Buf::<32>::new();
            hdr.set(b"LOCKED ");
            let call = peer.pkt.call_str();
            hdr.push(if call.is_empty() { b"HIRAM" } else { call });
            hdr.push(b" ");
            let mut idb = Buf::<32>::new();
            hex4(peer.pkt.sender_id, &mut idb);
            hdr.push(idb.as_bytes());
            lcd.text4(8, 38, hdr.as_bytes(), &UI_12B, GREEN, BG);

            let mut link = Buf::<32>::new();
            let _ = uwrite!(link, "{}s \u{b7} {}dB", age_s.min(999), peer.rssi);
            let lcol = if age_s <= 15 { GREEN } else { AMBER };
            w::field(lcd, 146, 86, 22, 42, 38, link.as_bytes(), &w::st(&UI_12, lcol, BG, Align::Right));
            lcd.fill(6, 44, 228, 1, LINE);

            lcd.text4(8, 66, sn.as_bytes(), &UI_12B, TEXT, BG);
            w::field(lcd, 120, 112, 50, 70, 66, mode_s, &w::st(&UI_12B, AMBER, BG, Align::Right));

            lcd.fill_r(6, 78, 228, 68, 4, SURFACE);
            lcd.text4(14, 94, b"UPLINK (DOPPLER TRACKED)", &UI_12, SUB, SURFACE);
            let mut uf = Buf::<12>::new();
            mhz(up, true, &mut uf);
            lcd.text4(14, 124, uf.as_bytes(), &DIG_26, FREQ, SURFACE);
            let mut rate_b = Buf::<32>::new();
            let mut tr = Buf::<12>::new();
            khz(peer.pkt.trim as i32, &mut tr);
            let _ = uwrite!(rate_b, "Trim {}  \u{b7}  {} Hz/s", crate::screens::lists::Txt(tr.as_bytes()), peer.pkt.up_rate / 10);
            lcd.text4(14, 141, rate_b.as_bytes(), &UI_12, SUB, SURFACE);

            let mut df = Buf::<12>::new();
            mhz(peer.pkt.down_freq, true, &mut df);
            let mut dline = Buf::<32>::new();
            dline.set(b"Downlink: ");
            dline.push(df.as_bytes());
            lcd.text4(10, 170, dline.as_bytes(), &UI_12, GREEN, BG);

            let mut pline = Buf::<32>::new();
            let _ = uwrite!(pline, "TX Power: {} {}", POWER[pwr as usize], if app.sat.comp.tx_power_ovr.is_some() { "(local)" } else { "(sync)" });
            lcd.text4(10, 192, pline.as_bytes(), &UI_12, TEXT, BG);
            if peer.pkt.tone != 0 {
                let mut tn = Buf::<12>::new();
                tone(peer.pkt.tone, &mut tn);
                w::field(lcd, 166, 66, 176, 196, 192, tn.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Right));
            }

            let mut xline = Buf::<32>::new();
            let mut xk = Buf::<12>::new();
            khz(xit as i32, &mut xk);
            xline.set(b"TX XIT: ");
            xline.push(xk.as_bytes());
            lcd.text4(10, 214, xline.as_bytes(), &UI_12, if xit != 0 { AMBER } else { SUB }, BG);
            lcd.text4(10, 236, b"Knob: XIT \xc2\xb7 0: Reset \xc2\xb7 Hold 2: Pwr", &UI_12, DIM, BG);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SAT-8: the pass page's frequencies, 3 decimals rounded (carrying into the MHz) or 4 cut.
    #[test]
    fn mhz_text() {
        let m = |f: Freq10, four: bool| {
            let mut b = Buf::<12>::new();
            mhz(f, four, &mut b);
            std::string::String::from_utf8(b.as_bytes().to_vec()).unwrap()
        };
        assert_eq!(m(43_680_500, false), "436.805");
        assert_eq!(m(43_780_427, true), "437.8042");
        assert_eq!(m(14_599_960, false), "146.000");
        assert_eq!(m(14_500_004, true), "145.0000");
        assert_eq!(m(14_500_049, false), "145.000");
    }
}
