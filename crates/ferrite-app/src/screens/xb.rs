//! The crossband repeater (manual chapter 19, XB-1 to XB-16; XbStart, XbIdle and XbRunning mock-ups). One
//! screen in three states: the start page (each side's slot, the settings grid, the pre-flight checks: XB-2),
//! then, once # starts it, ready (listening both) and passing (one direction, its timeout), both with the last
//! 30 minutes of activity (XB-16). BACK stops (XB-14), and so does leaving by any route (hold BACK, a
//! timeout). Local PTT transmits on its own slot and the repeater carries on after (XB-14); each side is simplex
//! (XB-18). MENU 0 3 5. The radio side is the `tx` build's (`ferrite_core::xb`, decision 93); a refusal from the
//! radio comes back in `XbLive::stopped` and the screen goes back to its start page saying why.
//!
//! XB-20 (decision 161): the link starts and stops it too, in every build: `xb start` / `xb stop` (the terminal
//! and the link's `CMD`), and remote keys' # on the start page, through the same checks as the radio's #
//! ([`try_start`]). While it runs any key but PTT and SIDE1 stops it ([`key_stops`]), the radio's or a remote one,
//! and every start and stop is logged with who did it ([`XbLog`]: the cable log and the readback).

use super::activity::Mode;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::hints;
use crate::keys::{KeyEvent, Press};
use crate::slot::band_name;
use crate::{App, Screen};
use ferrite_core::freq::{band, mhz};
use ferrite_core::keys::Key;
use ferrite_core::msg::{ModeLive, RadioCmd, XbCfg, XbLive, SLOTS};
use ferrite_core::txplan;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// XB-10's duty limit, until the bench sets it.
pub const DUTY_LIMIT: u8 = 50;
const TIMEOUTS: [u8; 6] = [3, 6, 12, 18, 30, 60]; // 10 s units: 30 s to 10 min
const HANGS: [u8; 7] = [0, 5, 10, 15, 20, 25, 30]; // 0.1 s

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Crossband {
    /// Start page focus: 0 side 1, 1 side 2, then the grid 2-7 (power, timeout, hang, tone gate, ID, speaker).
    pub cell: u8,
}

/// The settings grid: label, and its value from the settings.
const GRID: [&str; 6] = ["Power", "Timeout", "Hang", "Tone gate", "ID", "Speaker"];

fn grid_value(c: &XbCfg, i: usize, b: &mut Buf<16>) {
    b.clear();
    match i {
        0 => b.set(if c.level() == 0 { b"Low" } else { b"Mid" }),
        1 => {
            let s = c.timeout_10s as u32 * 10;
            if s < 60 {
                let _ = uwrite!(b, "{} s", s);
            } else {
                let _ = uwrite!(b, "{} min", s / 60);
            }
        }
        2 => {
            let _ = uwrite!(b, "{}.{} s", c.hang_ds / 10, c.hang_ds % 10);
        }
        3 => b.set(if c.flags & XbCfg::TONE_GATE != 0 { b"On" } else { b"Off" }),
        4 => b.set(if c.flags & XbCfg::ID != 0 { b"CW 10 m" } else { b"Off" }),
        _ => b.set(if c.flags & XbCfg::SPEAKER != 0 { b"On" } else { b"Off" }),
    }
}

fn dir_value(c: &XbCfg) -> &'static [u8] {
    match c.dir() {
        1 => b"1 -> 2",
        2 => b"2 -> 1",
        _ => b"Both ways",
    }
}

fn step_in(list: &[u8], v: u8, d: i32) -> u8 {
    let i = list.iter().position(|&x| x >= v).unwrap_or(0) as i32;
    list[(i + d).clamp(0, list.len() as i32 - 1) as usize]
}

/// The knob on a cell.
fn change(app: &mut App, cell: u8, d: i32) {
    let c = &mut app.set.xb;
    match cell {
        0 | 1 => {
            // Each side's slot; never both on the same one.
            let other = if cell == 0 { c.side2 } else { c.side1 };
            let mine = if cell == 0 { &mut c.side1 } else { &mut c.side2 };
            let mut s = *mine as i32;
            loop {
                s = (s + d.signum()).rem_euclid(SLOTS as i32);
                if s as u8 != other {
                    break;
                }
            }
            *mine = s as u8;
        }
        2 => c.power = (c.level() as i32 + d).clamp(0, ferrite_core::model::XB_TOP_POWER as i32) as u8, // XB-3
        3 => c.timeout_10s = step_in(&TIMEOUTS, c.timeout_10s, d),
        4 => c.hang_ds = step_in(&HANGS, c.hang_ds, d),
        5 => c.flags ^= XbCfg::TONE_GATE,
        6 => c.flags ^= XbCfg::ID,
        7 => c.flags ^= XbCfg::SPEAKER,
        _ => {
            let nd = (c.dir() as i32 + d).clamp(0, 2) as u8;
            c.set_dir(nd);
        }
    }
}

/// One pre-flight line: passed (tick), a warning (amber "!"), or a refusal (red "x").
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Check {
    Ok,
    Warn,
    Fail,
}

crate::screens::shared::mix_enum!(Check);

/// XB-2's checks, in order, with their text; the first failure is why # refuses.
fn checks(app: &App, batt: u8, out: &mut [(Check, Buf<40>); 4]) -> Option<usize> {
    let c = app.set.xb;
    let (f1, f2) = (app.slot(c.side1).freq(), app.slot(c.side2).freq());
    let slots = [c.side1, c.side2];
    let one_way = c.rx_only_side().map(|side| {
        let side = side as usize;
        (side, super::transmit::tx_freq(app, slots[side]))
    });
    let (chip1, chip2) = (band(f1).1, band(f2).1);
    let mut fail = None;
    let mut put = |i: usize, ok: Check, s: &[u8], fail: &mut Option<usize>| {
        out[i] = (ok, Buf::from(s));
        if ok == Check::Fail && fail.is_none() {
            *fail = Some(i);
        }
    };
    let hf = f1 < mhz(64) || f2 < mhz(64) || one_way.is_some_and(|(_, tx)| tx < mhz(64));
    let mut b = Buf::<40>::new();
    // XB-13: on the slot APRS, KISS or Pager holds the radio has their frequency, not the one shown here: never a
    // side. HOME-15.4: nor is an off slot.
    let away = slots.into_iter().find(|&s| app.aprs_slot(s) || app.slot_off(s));
    if let Some(s) = away {
        b.clear();
        if app.aprs_slot(s) {
            b.push(app.aprs_holds().as_bytes());
        } else {
            let _ = uwrite!(b, "Slot {} is off", (b'A' + s) as char);
        }
        put(0, Check::Fail, b.as_bytes(), &mut fail);
    } else if hf {
        // the stop's own wording (XB-14's checks), without the bands: "6 m and UHF, HF needs the relay" ran past
        // the line's 206 px (ferrite#144); the longest band pair with "one chip" or "two chips" fits
        put(0, Check::Fail, ferrite_core::xb::Stop::Hf.text().as_bytes(), &mut fail);
    } else {
        let same_chip = chip1 == chip2 || one_way.is_some_and(|(side, tx)| [chip1, chip2][side ^ 1] == band(tx).1);
        let _ = uwrite!(b, "{} and {}, ", band_name(f1), band_name(f2));
        b.push(if same_chip { b"one chip" } else { b"two chips" });
        put(0, if same_chip { Check::Fail } else { Check::Ok }, b.as_bytes(), &mut fail);
    }
    // Simplex only in Both mode (XB-18); one-way mode allows the transmitting side's configured TX offset/split.
    let tx_at = |f| app.radio.tx_built && txplan::check(f, app.set.tx_region(), app.set.extend_tx).is_ok();
    // XB-2: what the Radio task would refuse every pass for, said before the start: the side that would transmit is a
    // receive-only channel, on AM, or on an emergency frequency (TX-3: only a person's second PTT goes there).
    let never = |side: usize, f: ferrite_core::freq::Freq10| -> Option<&'static [u8]> {
        let s = slots[side];
        if app.rx_only(s) {
            Some(b"receive only")
        } else if crate::slot::mode_am(app.slot(s).cfg().mode) {
            Some(b"AM, receive only")
        } else if txplan::emergency(f) {
            Some(b"emergency frequency")
        } else {
            None
        }
    };
    let blocked = match one_way {
        Some((side, tx)) => never(side, tx).map(|w| (side, w)),
        None => never(0, f1).map(|w| (0, w)).or_else(|| never(1, f2).map(|w| (1, w))),
    };
    if !app.radio.tx_built {
        // Decision 93: the repeater keys only in the `tx` build.
        put(1, Check::Fail, ferrite_core::xb::Stop::NoTx.text().as_bytes(), &mut fail);
    } else if let Some((side, why)) = blocked {
        b.clear();
        let _ = uwrite!(b, "Side {}: ", side + 1);
        b.push(why);
        put(1, Check::Fail, b.as_bytes(), &mut fail);
    } else if let Some((side, tx)) = one_way {
        if !tx_at(tx) {
            b.clear();
            let _ = uwrite!(b, "Side {} can't transmit there", side + 1);
            put(1, Check::Fail, b.as_bytes(), &mut fail);
        } else if app.sq_level(slots[side ^ 1]) == 0 {
            put(1, Check::Fail, b"Squelch is 0 on a side", &mut fail);
        } else {
            b.clear();
            let _ = uwrite!(b, "One-way TX {} MHz", super::activity::txt(w::freq3(tx).as_bytes()));
            put(1, Check::Ok, b.as_bytes(), &mut fail);
        }
    } else {
        let shifted = [c.side1, c.side2].iter().any(|&s| app.slot(s).cfg().offset != 0 || app.slot(s).cfg().split);
        let sq0 = app.sq_level(c.side1) == 0 || app.sq_level(c.side2) == 0;
        if !tx_at(f1) || !tx_at(f2) {
            let which = if !tx_at(f1) { 1 } else { 2 };
            b.clear();
            let _ = uwrite!(b, "Side {} can't transmit there", which);
            put(1, Check::Fail, b.as_bytes(), &mut fail);
        } else if sq0 {
            put(1, Check::Fail, b"Squelch is 0 on a side", &mut fail);
        } else if shifted {
            put(1, Check::Warn, b"Simplex: shifts are ignored", &mut fail);
        } else {
            put(1, Check::Ok, b"Transmit allowed on both", &mut fail);
        }
    }
    if c.flags & XbCfg::ID == 0 {
        put(2, Check::Ok, b"ID off", &mut fail);
    } else if app.set.callsign.as_bytes().is_empty() {
        put(2, Check::Fail, b"ID needs a callsign (setup)", &mut fail);
    } else {
        b.clear();
        b.push(b"ID as ");
        b.push(app.set.callsign.as_bytes());
        put(2, Check::Ok, b.as_bytes(), &mut fail);
    }
    // A rough figure: about 4 h on a full battery at low, 2.5 h at mid. A fixed supply (the RM-08): its volts
    // (`batt` in tenths), no hours.
    b.clear();
    if const { ferrite_core::model::FIXED_SUPPLY } {
        if batt == ferrite_core::model::DV_ABOVE {
            b.set(b"Supply OK, runs unattended"); // above the supply sense's range: no number
        } else {
            let _ = uwrite!(b, "Supply {}.{} V, unattended", batt / 10, batt % 10);
        }
        put(3, Check::Warn, b.as_bytes(), &mut fail);
        return fail;
    }
    let hours = batt as u32 * if c.level() == 0 { 40 } else { 25 } / 1000;
    let _ = uwrite!(b, "Battery {}%, ~{} h at {}", batt, hours.max(1), if c.level() == 0 { "Low" } else { "Mid" });
    // Always a warning: it runs unattended.
    put(3, Check::Warn, b.as_bytes(), &mut fail);
    fail
}

pub(crate) fn running(app: &App) -> bool {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = app;
        false
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        app.radio.mode == Mode::Xb
    }
}

/// Who started or stopped the repeater (XB-20.6), a byte: [`BY_KEYS`] the radio's own keys, or [`BY_REMOTE`] (remote
/// keys) or [`BY_CMD`] (`xb start` / `xb stop`) with the port in the low bits ([`crate::remote::BY_CABLE`],
/// [`crate::remote::BY_BT`], [`crate::remote::BY_TERM`]).
pub const BY_KEYS: u8 = 0;
pub const BY_REMOTE: u8 = 0x10;
pub const BY_CMD: u8 = 0x20;
/// In [`crate::screens::activity::RadioUi::xb_by`]: SIDE1 held, listening (XB-15).
pub const LISTEN: u8 = 0x80;

/// The readback's and the log's word for who: `radio`, `keys:cable`, `cmd:bt`, ...
pub fn by_word(by: u8) -> &'static str {
    match by & !LISTEN {
        0x10 => "keys:cable",
        0x11 => "keys:bt",
        0x12 => "keys:term",
        0x20 => "cmd:cable",
        0x21 => "cmd:bt",
        0x22 => "cmd:term",
        _ => "radio",
    }
}

/// Why it stopped, for the log: a key ([`XB_KEY`]), `xb stop` ([`XB_CMD`]), its screen closed ([`XB_SCREEN`]), or
/// the radio refused it (`XB_REFUSED | ferrite_core::xb::Stop` code).
pub const XB_KEY: u8 = 0;
pub const XB_CMD: u8 = 1;
pub const XB_SCREEN: u8 = 2;
/// APRS, KISS or Pager took a side's slot (XB-13).
pub const XB_HELD: u8 = 3;
pub const XB_REFUSED: u8 = 0x80;

/// A start or a stop for the cable log (XB-20.6): the firmware takes it with [`App::take_xb_log`] and prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XbLog {
    pub on: bool,
    pub by: u8,
    pub why: u8,
}

impl XbLog {
    /// The cable log's text after "xb: ".
    pub fn text(self, b: &mut Buf<96>) {
        if self.on {
            b.push(b"started by ");
        } else {
            b.push(b"stopped by ");
        }
        b.push(by_word(self.by).as_bytes());
        if !self.on {
            b.push(b": ");
            b.push(match self.why {
                XB_KEY => b"a key".as_slice(),
                XB_CMD => b"xb stop",
                XB_SCREEN => b"its screen closed",
                XB_HELD => b"APRS took slot C",
                w => ferrite_core::xb::Stop::from_code(w & !XB_REFUSED).map_or(b"refused".as_slice(), |s| s.text().as_bytes()),
            });
        }
    }
}

impl App {
    /// XB-20.6: the last start or stop of the crossband repeater not yet logged.
    pub fn take_xb_log(&mut self) -> Option<XbLog> {
        self.radio.xb_log.take()
    }
}

/// XB-20.5: while the repeater runs, any key but PTT (XB-14) and SIDE1 (XB-15) stops it, the radio's or a remote one,
/// lit or dark, locked or not; that press does nothing else (true: it was taken).
pub(crate) fn key_stops(app: &mut App, k: Key) -> bool {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = (app, k);
        false
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        if !running(app) || matches!(k, Key::Ptt(_) | Key::Side(1)) {
            return false;
        }
        let by = if app.remote_in { BY_REMOTE | app.rkeys_by() } else { BY_KEYS };
        stop(app, by, XB_KEY);
        true
    }
}

/// Stops the repeater (the reconciler unkeys first, XB-14), saying who and why for the log.
pub(crate) fn stop(app: &mut App, by: u8, why: u8) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = (app, by, why);
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        app.radio.xb_on = false;
        app.radio.xb_log = Some(XbLog { on: false, by, why }); // the reconciler's stop keeps it
        app.show_toast(b"Repeater stopped", if by & BY_REMOTE != 0 || by & BY_CMD != 0 { b"from the link" } else { b"" }, false);
        app.reconcile_mode();
    }
}

/// XB-13: APRS, KISS or Pager is taking slot C (the link can turn them on): a repeater with C as a side stops before C
/// is retuned, or its next pass would go out on their frequency.
pub(crate) fn held(app: &mut App) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = app;
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        let c = app.set.xb;
        if running(app) && (app.aprs_slot(c.side1) || app.aprs_slot(c.side2)) {
            stop(app, BY_KEYS, XB_HELD);
        }
    }
}

/// XB-2: the start's checks hold while it runs too (every tick): the link can turn a side off (HOME-15.4) or retune
/// it to the other side's band, a one-way side to another transmit frequency than the one it was started on.
pub(crate) fn still_ok(app: &mut App) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = app;
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        if app.radio.keyed.is_some() {
            return; // XB-14: held through local PTT
        }
        let mut out = [(Check::Ok, Buf::new()); 4];
        let why = match checks(app, 100, &mut out) {
            Some(i) => out[i].1,
            None if start_tx(app) != app.radio.xb_tx && app.set.xb.one_way() => Buf::from(b"side retuned"),
            None => return,
        };
        stop(app, BY_KEYS, XB_REFUSED);
        app.show_toast(b"", why.as_bytes(), false);
    }
}

/// The frequency the start plans: one way, its output side's transmit frequency, kept by the Radio task until it stops.
fn start_tx(app: &App) -> crate::Freq10 {
    let c = app.set.xb;
    match c.rx_only_side() {
        Some(side) => super::transmit::tx_freq(app, [c.side1, c.side2][side as usize]),
        None => app.slot(c.side1).freq(),
    }
}

impl View for Crossband {
    fn own_side1(self) -> bool {
        true
    }

    /// KEY-19: ◀▶▲▼ move between the start screen's cells.
    fn own_arrows(self) -> bool {
        true
    }

    fn name(self) -> &'static str {
        "Crossband repeater"
    }

    fn mockup(self) -> Option<&'static str> {
        Some("XbStart.png")
    }

    fn title(self, _: &App, b: &mut Buf<10>) {
        b.set(b"Repeater");
    }

    fn key(self, app: &mut App, e: KeyEvent, _: &impl ChannelStore) {
        use Press::*;
        if running(app) {
            return; // XB-20.5: every key but PTT and SIDE1 stopped it as it went down ([`key_stops`])
        }
        // Start page: ◀▶ along a row, ▲▼ between the sides, the 3x2 grid, and the Direction row (cell 8).
        const NEXT: [[u8; 4]; 9] = [
            // left, right, up, down
            [0, 1, 0, 2],
            [0, 1, 1, 4],
            [2, 3, 0, 5],
            [2, 4, 0, 6],
            [3, 4, 1, 7],
            [5, 6, 2, 8],
            [5, 7, 3, 8],
            [6, 7, 4, 8],
            [8, 8, 5, 8],
        ];
        let n = NEXT[self.cell as usize % 9];
        let to = |i: usize| Screen::Crossband(Crossband { cell: n[i] });
        match (e.key, e.press) {
            (Key::Left, Short | Repeat) => app.screen = to(0),
            (Key::Right, Short | Repeat) => app.screen = to(1),
            (Key::Up, Short | Repeat) => app.screen = to(2),
            (Key::Down, Short | Repeat) => app.screen = to(3),
            (Key::Hash, Short) => {
                // XB-20.2: remote keys start it as the radio's do (LINK-19's one exception to "never transmit")
                let by = if app.remote_in { BY_REMOTE | app.rkeys_by() } else { BY_KEYS };
                let _ = try_start(app, by);
            }
            (Key::Exit, Short) => app.back(),
            _ => {}
        }
    }

    fn knob(self, app: &mut App, d: i32, _: &impl ChannelStore) {
        if !running(app) {
            change(app, self.cell, d);
        }
    }

    /// XB-14: local PTT transmits on the slot it keys (KEY-7: PTT B slot B, PTT A the active slot), interrupting a
    /// pass; the Radio task holds the repeater meanwhile and it carries on after, back on this screen.
    fn ptt(self, app: &mut App, down: bool) {
        if down {
            super::nav::transmit(app);
        }
    }

    /// XB-15: SIDE1 held listens to the receiving side (the Radio task's monitor on both sides, its speaker
    /// whatever the Speaker setting); let go, off again.
    fn raw(self, app: &mut App, key: Option<Key>, _code: Option<u8>, down: bool) {
        if key == Some(Key::Side(1)) && (running(app) && down || !down && app.radio.xb_by & LISTEN != 0) {
            listen(app, down);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let run = running(app);
        if app.dirty(18, Mix::new().h(&run).get()) {
            lcd.fill(0, w::SBAR_H, W, w::HINT_Y - w::SBAR_H, BG);
            app.drawn.hash[1..18].fill(0);
        }
        if run {
            let x = match cx.live.mode {
                ModeLive::Xb(x) => x,
                _ => XbLive::default(),
            };
            layout::render_running(app, lcd, &x, &cx.live.slots);
        } else {
            layout::render_start(self, app, lcd, if const { ferrite_core::model::FIXED_SUPPLY } { ferrite_core::model::decivolts(cx.dev.battery_mv) } else { cx.dev.battery_pct });
        }
    }

    fn hints(self, app: &App) -> Hints {
        if running(app) {
            hints!("Any key" "Stop", "SIDE1" "Listen")
        } else {
            hints!("Knob" "Change", "#" "Start", "BACK" "Back")
        }
    }
}

/// XB-15: the monitor on both sides (the receiving one's audio to the speaker), or off.
pub(crate) fn listen(app: &mut App, on: bool) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = (app, on);
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        app.radio.xb_by = app.radio.xb_by & !LISTEN | if on { LISTEN } else { 0 };
        let c = app.set.xb;
        for slot in [c.side1, c.side2] {
            // (a monitor latched before the repeater started stays on: its card says MON)
            app.out.push(RadioCmd::Monitor { slot, on: on || app.monitor & 1 << slot != 0 });
        }
    }
}

/// # on the start page, remote keys' # or `xb start` (XB-20): refuse saying why (XB-2), or start; `by` is who, for
/// the log. The start page must be up.
pub(crate) fn try_start(app: &mut App, by: u8) -> Result<(), Buf<40>> {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = (app, by);
        Err(Buf::from(b"not in this build"))
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        let mut out = [(Check::Ok, Buf::new()); 4];
        // The battery line is a warning only; its level doesn't matter here.
        if let Some(i) = checks(app, 100, &mut out) {
            // the reason alone: after "Can't start:" most were cut (the page says "Can't start yet")
            app.show_toast(b"", out[i].1.as_bytes(), false);
            return Err(out[i].1);
        }
        // a beacon, a frame or a picture going out: not over it
        if app.tx_busy() {
            let why = Buf::from(b"not while transmitting");
            app.show_toast(b"Repeater", why.as_bytes(), false);
            return Err(why);
        }
        app.radio.xb_on = true; // MODE-2: the reconciler starts it
        app.radio.xb_by = by;
        app.reconcile_mode();
        Ok(())
    }
}

/// The repeater's start: the region and Extend TX for the Radio task's own checks on every pass (decision 93),
/// then the start.
pub(crate) fn send_start(app: &mut App) {
    #[cfg(all(target_os = "none", feature = "flavour-hiram"))]
    {
        let _ = app;
    }
    #[cfg(not(all(target_os = "none", feature = "flavour-hiram")))]
    {
        let region = txplan::Region::ALL.iter().position(|&r| r == app.set.tx_region()).unwrap_or(0) as u8;
        let tx = start_tx(app);
        app.radio.xb_tx = tx;
        app.out.push(RadioCmd::TxPlan { tx, region, extend: app.set.extend_tx, confirmed: false });
        app.out.push(RadioCmd::Crossband(Some(app.set.xb)));
    }
}

/// A side card's band beside its tag. Where the card hasn't its `room`: "Air" for "Airband", else "VHF" or "UHF" ("1.25 m",
/// "Marine").
#[allow(dead_code)] // (not every UI's card)
fn card_band(f: crate::Freq10, room: i32, font: &ferrite_ui::font4::Font4) -> &'static str {
    let name = crate::slot::band_name(f);
    if text4_width(name.as_bytes(), font) <= room {
        return name;
    }
    match name {
        "Airband" => "Air",
        _ if f < mhz(300) => "VHF",
        _ => "UHF",
    }
}

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `render_start`, `render_running`.
super::layout!("xb");

/// The running page's four cells (XB-17): their labels, then their values from the repeater's report.
pub(crate) const CELLS: [&[u8]; 4] = [b"Passes", b"Duty, 10 min", b"Next ID", b"Last pass"];

pub(crate) fn cells(c: &XbCfg, x: &XbLive) -> [Buf<16>; 4] {
    let passing = matches!(x.state, 1 | 2);
    let mut v = [Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new(), Buf::<16>::new()];
    // (hours from ten of them: "65535 \u{b7} 18 h")
    let (n, unit) = if x.busy_s < 36_000 { (x.busy_s / 60, "min") } else { (x.busy_s / 3600, "h") };
    let _ = uwrite!(v[0], "{} \u{b7} {} {}", x.passes, n, unit);
    let _ = uwrite!(v[1], "{}% of {}%", x.duty, DUTY_LIMIT);
    if c.flags & XbCfg::ID != 0 {
        let _ = uwrite!(v[2], "CW in {} min", x.next_id_s.div_ceil(60));
    } else {
        v[2].set(b"Off");
    }
    if passing {
        v[3].set(b"now");
    } else if x.last_dir != 0 {
        super::scan::ago(x.idle_s as u32 * 1000, &mut v[3]);
        if v[3].as_bytes() != b"now" {
            v[3].push(b" ago");
        }
    } else {
        v[3].set(b"none yet");
    }
    v
}

/// The start page for the readback (LINK-19): each side's slot, the grid's six settings and XB-2's four checks
/// (0 ok, 1 warning, 2 fails), as drawn.
pub(crate) fn start_shown(app: &App, batt: u8) -> ([u8; 2], [Buf<16>; 6], [(u8, Buf<40>); 4]) {
    let c = app.set.xb;
    let mut grid = [Buf::<16>::new(); 6];
    for (i, v) in grid.iter_mut().enumerate() {
        grid_value(&c, i, v);
    }
    let mut out = [(Check::Ok, Buf::new()); 4];
    checks(app, batt, &mut out);
    let checks = out.map(|(k, t)| (k as u8, t));
    ([c.side1, c.side2], grid, checks)
}

/// The grid's labels.
pub(crate) fn grid_names() -> &'static [&'static str; 6] {
    &GRID
}

