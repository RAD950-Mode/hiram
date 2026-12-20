//! UI: the only task that draws. The boot screen with the self-test as the other tasks report it, then the app
//! (`ferrite-app`, the same state machine the simulator runs): keys and the knob in, the Radio task's snapshot
//! in, its commands out to the Radio task, and the screen redrawn where it changed.

use crate::board::{LED_ACTIVE_HIGH, LED_GREEN, LED_RED, POWER_HOLD, POWER_SW};
use crate::hal::backlight;
use crate::bringup;
use crate::chan::{Input, ALERTS, BT_IN, BT_LINK_ON, BT_ON, BT_OUT, CABLE_BAUD, INPUT, LINK_BAUD, LINK_HELLOS, LINK_ON, LIVE, RADIO, TERM_IN, TERM_OUT, TERM_WAKE};
#[cfg(feature = "bench")]
use crate::chan::{DEBUG_ANS, DEBUG_REQ};
use crate::display::Screen;
use crate::store;
use crate::tasks::{check, CHECK_CAL, CHECK_FLASH, CHECK_MCU, CHECK_STATE, FAILED, PASSED, UNTESTED};
use core::sync::atomic::Ordering::Relaxed;
use embassy_futures::select::{select, select4, Either, Either4};
use embassy_time::{Duration, Instant, Timer};
use ferrite_app::ports::{Port, Ports};
use ferrite_app::term::Sink;
use ferrite_app::App;
use ferrite_core::chipid;
use ferrite_core::keys;
use ferrite_core::msg::{Device, LiveAll, RadioCmd};
use ferrite_core::VERSION;
use ferrite_ui::boot::{self, BootInfo, Check, State};
use ferrite_ui::gfx::BG;
use ferrite_ui::panel::{H, W};

/// How often the app is ticked: often while a key is held (long presses fire at 700 ms, repeats every 100 ms:
/// KEY-3, KEY-4), rarely otherwise (toasts, undo, timeouts, the clock), so the MCU sleeps.
const TICK_HELD_MS: u64 = 20;
const TICK_IDLE_MS: u64 = 250;
/// PWR-26.15: the idle tick while the screen is dark (nothing on it to update), and the housekeeping's turn (battery,
/// APRS, decoders, GPS, autosave, an idle link) at any speed.
const TICK_DARK_MS: u64 = 1000;
const HOUSE_MS: u32 = 1000;
/// PWR-26.1: how long after the panel wakes the build's speed holds for its whole redraw.
const WAKE_FAST_MS: u32 = 1_000;

/// A port's output for the terminal and the link: its transmit ring, emptied by the Link task (the cable's
/// `TERM_OUT`, Bluetooth's `BT_OUT`). `Out(ring, false)`: held (the cable while its log has it, TERM-28): no
/// room, so nothing is written and the cable's terminal and session wait.
struct Out(&'static crate::ring::Ring<'static>, bool);

impl Sink for Out {
    fn room(&self) -> usize {
        if !self.1 {
            return 0;
        }
        self.0.room() as usize
    }
    /// One whole frame (or a terminal's bytes). Into `TERM_OUT` with [`crate::chan::TERM_OUT_LOCK`] held for the copy
    /// only (decision 331): the DSP task's audio frames go in between, never while the session works out an answer
    /// or the Live View draws.
    fn put(&mut self, b: &[u8]) {
        let r = self.0;
        let copy = || {
            for &c in b {
                r.put(c);
            }
        };
        if core::ptr::eq(r, &TERM_OUT) {
            crate::chan::term_out_locked(copy);
        } else {
            copy();
        }
    }
}

/// The milliseconds the app counts in (wrapping).
/// BOOT-18: the boot animation's frame period, ms (30 a second).
const FRAME_MS: u64 = 33;

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

/// MENU pressed or released: whether it is held, for the settings reset at power on (BOOT-14).
fn menu_state(i: &Input, held: &mut bool) {
    if let Input::Key(keypad::Event::Press(c) | keypad::Event::Release(c)) = *i {
        if keys::key(c) == Some(ferrite_core::keys::Key::Menu) {
            *held = matches!(i, Input::Key(keypad::Event::Press(_)));
        }
    }
}

/// TERM-27: a `bt` query in progress (a bench build's, TERM-38). The link task keeps USART1 and PB9; this only borrows the module's rings
/// (`BT_OUT`, `BT_IN`) for the query, and holds 0 9 2 1 on for it when Bluetooth is off.
#[cfg(feature = "bench")]
struct BtQuery {
    text: [u8; 16],
    n: u8,
    /// Bluetooth was off: powered for the query, off again after.
    forced: bool,
    sent: bool,
    at: Instant,
    buf: [u8; 48],
    got: u8,
}

/// MODE-6: the App's commands to the Radio task, as many as its channel has room for, without waiting; the one
/// refused is kept in `held` and goes first next time (the Radio task ignores what it doesn't run yet).
/// TX-48: Dry TX's switch goes to the PA's choke point first, so no key-up reaches the Radio task ahead of it.
#[inline(never)]
fn to_radio(app: &mut App, held: &mut Option<RadioCmd>) {
    crate::chan::DRY_TX.store(app.dry_tx(), core::sync::atomic::Ordering::SeqCst);
    while let Some(c) = held.take().or_else(|| app.pop_cmd()) {
        if RADIO.try_send(c).is_err() {
            *held = Some(c);
            break;
        }
        // HF-19 (TERM-28): an HF start as handed over, with what the screen makes of it (App::hf_load_bits)
        if let RadioCmd::Hf { on: true, mode, .. } = c {
            let bits = app.hf_load_bits();
            bringup::linef(|b| {
                let _ = ufmt::uwrite!(b, "ui: hf on sent, mode {}, load bits {}", mode, bits);
            });
        }
    }
}

/// MODE-6, TX-33: power off and reboot: what is waiting, then Shutdown, given at most 1 s (the Radio task takes a
/// command at least every half second, MODE-7); the power goes regardless.
/// PWR-17, TX-33: a power-off step in the cable log: `power off: saving at 123456 ms`.
#[inline(never)]
fn power_log(what: &str) {
    bringup::linef(|b| {
        let _ = ufmt::uwrite!(b, "power off: {} at {} ms", what, now_ms());
    });
}

/// Wake reason returned by [`wait_ui_event`] without carrying a 416 B `LiveAll` temporary inside `ui_loop`'s stack frame.
enum UiWake {
    Input(Input),
    Live,
    Tick,
    Alert,
}

async fn wait_ui_event(
    deadline: Instant,
    live_rx: &mut embassy_sync::watch::Receiver<'_, embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex, LiveAll, 2>,
    live: &mut LiveAll,
) -> UiWake {
    loop {
        let wait = select(Timer::at(deadline), TERM_WAKE.wait());
        match select4(INPUT.receive(), live_rx.changed(), wait, ALERTS.ready_to_receive()).await {
            Either4::Second(l) if l.levels_only(live) => *live = l,
            Either4::Second(l) => {
                *live = l;
                return UiWake::Live;
            }
            Either4::First(inp) => return UiWake::Input(inp),
            Either4::Third(_) => return UiWake::Tick,
            Either4::Fourth(()) => return UiWake::Alert,
        }
    }
}

async fn send_shutdown(app: &mut App, held: &mut Option<RadioCmd>) {
    let t = Instant::now();
    loop {
        to_radio(app, held);
        if held.is_none() && RADIO.try_send(RadioCmd::Shutdown).is_ok() || t.elapsed() >= Duration::from_secs(1) {
            return;
        }
        Timer::after_millis(5).await;
    }
}

/// The calibration sector's tables for the Radio task and the battery gauge, from one read (read only, chapter
/// 35): the squelch tables (SQL-1, every build), the PA curves, TX windows and battery gauge (the `tx` build; the
/// cable log says why transmit is locked, if it is), and the gauge for the percentage (PWR-22). Its own frame
/// (never inlined), so the sector's copy isn't held in the UI task's frame for the whole power-on (SBAR-23).
/// CAL-20 (issue #40): the transmit calibration's verdict for About and the refusal, as [`cal_code`] encodes a
/// [`ferrite_core::msg::CalState`]. About said "Valid" whenever the sector wasn't blank, while the gate below had
/// locked transmit (a sector changed since install): the owner saw "Ready" and couldn't transmit.
static CAL_VERDICT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// CAL-20.4: the check that failed ([`ferrite_core::msg::CalFault`] as a byte) and where, bytes 1-3.
static CAL_FAULT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// CAL-20.4: the failed check and where, from [`CAL_FAULT`].
fn cal_fault() -> (ferrite_core::msg::CalFault, [u8; 3]) {
    use ferrite_core::msg::CalFault::*;
    let v = CAL_FAULT.load(Relaxed).to_le_bytes();
    let f = match v[0] {
        1 => PaCurve,
        2 => LevelOrder,
        3 => Windows,
        4 => Trim,
        5 => ToneGain,
        6 => Unchecked,
        _ => None,
    };
    (f, [v[1], v[2], v[3]])
}

#[cfg(feature = "tx")]
fn cal_code(c: ferrite_core::msg::CalState) -> u8 {
    use ferrite_core::msg::CalState::*;
    match c {
        Unknown => 0,
        Ok => 1,
        Blank => 2,
        Invalid => 3,
        CrcMismatch => 4,
    }
}

/// The calibration's state for About: the gate's verdict in a transmit build, the boot check's otherwise.
fn cal_state() -> ferrite_core::msg::CalState {
    use ferrite_core::msg::CalState::*;
    if cfg!(feature = "tx") {
        return match CAL_VERDICT.load(Relaxed) {
            1 => Ok,
            2 => Blank,
            3 => Invalid,
            4 => CrcMismatch,
            _ => Unknown,
        };
    }
    if CHECK_STATE[CHECK_CAL as usize].load(Relaxed) == PASSED { Ok } else { Blank }
}

#[inline(never)]
fn read_calibration(store: &store::Store, flash: bool, cal_ok: bool, mcu_ok: bool, cal_crc: ferrite_core::txcal::CalCrc) -> ferrite_core::txcal::Gauge {
    use ferrite_core::sqcal::{self, SqCal};
    use ferrite_core::txcal::{Gauge, READ_LEN};
    const { assert!(sqcal::READ_LEN <= READ_LEN) };
    let mut b = [0xFFu8; READ_LEN];
    let read = flash && ferrite_store::Nor::read(&mut *store.nor(), ferrite_core::layout::CALIBRATION.start, &mut b).is_ok();
    let sq: &[u8; sqcal::READ_LEN] = b[..sqcal::READ_LEN].try_into().unwrap_or(&[0xFF; sqcal::READ_LEN]);
    crate::chan::SQ_CAL.signal(if read { SqCal::parse(sq) } else { SqCal::DEFAULT });
    #[cfg(feature = "tx")]
    {
        use ferrite_core::txcal::{gate, Fault, TxCal};
        // TX-13 to TX-15 (TX audit F8): the MCU check, the CRC since install, then the sector itself.
        let mut tx = gate(if read && cal_ok { TxCal::read(&b) } else { Err(Fault::Blank) }, mcu_ok, cal_crc);
        // CAL-21.3: the RM-08's chip gain rows, a level at a time (a small buffer: the store path's stack)
        if let (true, Ok(c)) = (ferrite_core::txcal::OWN_GAIN, tx.as_mut()) {
            use ferrite_core::txcal::{GAIN_AT, GAIN_LEVEL_LEN};
            for l in 0..3 {
                let mut rows = [0u8; GAIN_LEVEL_LEN];
                let at = ferrite_core::layout::CALIBRATION.start + GAIN_AT + (l * GAIN_LEVEL_LEN) as u32;
                if ferrite_store::Nor::read(&mut *store.nor(), at, &mut rows).is_ok() {
                    c.set_gain(l, &rows);
                }
            }
        }
        if let Err(f) = tx {
            bringup::line(match f {
                Fault::Blank => b"tx calibration: locked, sector blank or unread",
                Fault::PaCurve => b"tx calibration: locked, a PA curve byte is 0x00 or 0xFF",
                Fault::Windows => b"tx calibration: locked, TX windows blank or invalid",
                Fault::Trim => b"tx calibration: locked, factory crystal trim over 20 ppm",
                Fault::ToneGain => b"tx calibration: locked, a sub-tone gain byte is over 0x7F",
                Fault::LevelOrder => b"tx calibration: locked, PA curves not Low < Mid < High",
                Fault::Mcu => b"tx calibration: locked, the MCU isn't an AT32F403AVGT7",
                Fault::Changed => b"tx calibration: locked, the sector changed since recorded (or unchecked)",
            });
        }
        // CAL-20.4: what About shows, the sector's own checks first (a sector failing one and changed too reads
        // Invalid, with which check and where); the MCU shows on its own row.
        use ferrite_core::msg::CalState;
        use ferrite_core::txcal::CalCrc;
        let sector = if read && cal_ok { TxCal::read(&b) } else { Err(Fault::Blank) };
        let (state, mut fault) = match (&sector, cal_crc) {
            (Err(Fault::Blank), _) => (CalState::Blank, 0),
            (Err(Fault::Windows), _) => (CalState::Invalid, 3),
            (Err(Fault::Trim), _) => (CalState::Invalid, 4),
            (Err(Fault::ToneGain), _) => (CalState::Invalid, 5),
            (Err(_), _) => (CalState::Invalid, 0),
            (Ok(_), CalCrc::Changed) => (CalState::CrcMismatch, 0),
            (Ok(_), CalCrc::Unknown) => (CalState::CrcMismatch, 6),
            (Ok(_), CalCrc::Same | CalCrc::Recorded) => (CalState::Ok, 0),
        };
        // CAL-6.1: a curve fault locks its band only: the sector stands (Valid), the fault and where for About
        let mut at = [0; 3];
        if fault == 0 && sector.is_ok() {
            if let Some((f, w)) = TxCal::curve_fault_at(&b) {
                (fault, at) = (if f == Fault::PaCurve { 1 } else { 2 }, w);
            }
        }
        CAL_FAULT.store(u32::from_le_bytes([fault, at[0], at[1], at[2]]), Relaxed);
        CAL_VERDICT.store(cal_code(state), Relaxed);
        crate::chan::TX_CAL.signal((tx.ok(), Gauge::parse(&b)));
    }
    #[cfg(not(feature = "tx"))]
    let _ = (cal_ok, mcu_ok, cal_crc);
    if read { Gauge::parse(&b) } else { Gauge::defaults() }
}

/// SBAR-23: a future polled from a function never inlined, so its locals (a start-up step's buffers) live in that
/// frame while it runs, not in the UI task's frame for the whole power-on.
pub(crate) struct OwnFrame<F>(F);

impl<F: core::future::Future> core::future::Future for OwnFrame<F> {
    type Output = F::Output;
    #[inline(never)]
    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
        // SAFETY: a plain projection to the only field, which is never moved out of the pinned wrapper.
        unsafe { self.map_unchecked_mut(|s| &mut s.0) }.poll(cx)
    }
}

pub(crate) fn own_frame<F: core::future::Future>(f: F) -> OwnFrame<F> {
    OwnFrame(f)
}

/// DISP-27: the ST7789's wait after sleep out before drawing, and between sleep in and sleep out.
const PANEL_SLEEP_MS: u32 = 120;
/// DISP-32: how often an awake panel's mode registers (colour format, orientation, inversion), with sleep out and
/// display on (DISP-32.1), are sent again.
const PANEL_MODES_MS: u32 = 10_000;
/// DISP-32.1: the ST7789's wait after sleep out before the next command.
const PANEL_SLPOUT_MS: u64 = 5;

/// PWR-24.5: the shortest gap between redraws for live changes in Low Power Mode.
const LPM_FRAME_MS: u32 = 1000;

/// PWR-24.9: how long Low Power Mode has been on before the core drops to 24 MHz: the Radio and DSP tasks have
/// stopped what the mode stops (decoders, capture, the second VFO), GPS and Bluetooth are off. Leaving goes back to
/// the build's speed at once.
const LPM_CLOCK_MS: u32 = 1000;

/// PWR-24.10: after a key or the knob, Low Power Mode runs at the build's speed this long, so menus and the knob
/// keep up; then 24 MHz again. The screen going dark ends it at once.
const LPM_BOOST_MS: u32 = 3000;

/// LINK-38: the shortest gap between two redraws driven by live changes alone (20 a second).
const FRAME_MIN_MS: u32 = 50;
/// PWR-26.10: the live-change redraw cap at rest (24 MHz).
const IDLE_FRAME_MS: u32 = 250;
/// PWR-26.1: a key this recent raises the clock before its commands (and beep) go to the Radio task.
const KEY_RAISE_MS: u32 = 300;

/// SELF-9.4 (bench builds): the UI pass's cycles by section (the cable log's `ui pass` line every 10 s).
#[cfg(feature = "bench")]
static PASS: [core::sync::atomic::AtomicU32; 8] = [const { core::sync::atomic::AtomicU32::new(0) }; 8];
/// SELF-9.4 (bench builds): the UI task's wakes by what woke it (input, the Radio task's snapshot, its timer, an
/// alert), counted for the cable log's 10 s line.
#[cfg(feature = "bench")]
static WAKES: [core::sync::atomic::AtomicU32; 4] = [const { core::sync::atomic::AtomicU32::new(0) }; 4];
/// SELF-9.4: the cycles of the UI task's passes (interrupts in them too).
#[cfg(feature = "bench")]
static UI_CYCLES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

struct BootOut {
    flash: Option<(u32, u32)>,
    store: &'static store::Store,
    set: &'static mut ferrite_app::settings::Settings,
    gauge: ferrite_core::txcal::Gauge,
    ssb_ok: bool,
    cal_ok: bool,
    mcu_ok: bool,
    checks_failed: bool,
    menu_held: bool,
    key_seen: bool,
}

async fn boot_sequence(lcd: &mut Screen) -> BootOut {
    // Start-up as awaited steps (up to 150 ms each), then black, then the panel on.
    // the radio's orientation; the RT-950 Pro's is the driver's own sequence
    let startup: &[st7789::Step] = if crate::display::MADCTL[0] == st7789::MADCTL_RT950 { st7789::STARTUP } else { &crate::display::STARTUP };
    for &s in startup {
        if let Some(ms) = lcd.0.step(s) {
            Timer::after_millis(ms as u64).await;
        }
    }
    let c0 = crate::hal::time::cycles();
    lcd.0.fill(0, 0, W as u16, H as u16, BG);
    let fill_us = crate::hal::time::cycles().wrapping_sub(c0) / crate::hal::clock::mhz();
    lcd.0.on(true);
    // The screen and keypad lights by PWM (DISP-22, DISP-23), full until the settings are read.
    backlight::init();
    backlight::set(1000);
    backlight::keypad(1000);
    // Bring-up: the panel bus speed, from the whole-screen clear (153,600 bytes).
    bringup::linef(|b| {
        let _ = ufmt::uwrite!(b, "panel: full-screen fill {} us, {} ns a byte", fill_us, fill_us * 1000 / 153_600);
    });

    // The MCU check is ours to make: transmit (in the tx build) needs the expected part (TX-15); receive runs
    // regardless.
    let mcu_ok = crate::hal::sys::idcode() == chipid::EXPECTED_PID;
    check(CHECK_MCU, mcu_ok);
    let mut checks = [
        Check { label: "MCU", value: "", state: State::Pending },
        Check { label: "SPI flash", value: "", state: State::Pending },
        Check { label: "BK4829 VHF", value: "", state: State::Pending },
        Check { label: "BK4829 UHF", value: "", state: State::Pending },
        Check { label: "SI4732", value: "not tested", state: State::Pending },
        Check { label: "Calibration", value: "", state: State::Pending },
    ];
    // The store: mounted before the boot screen, as the settings (callsign, owner card: BOOT-9, MENU 0 7 3 3)
    // are in it. A first boot formats the chip here (about a second, once). Its writes go to the store writer.
    // The bring-up build never mounts it: nothing on the chip is taken as ours or written, and the settings
    // are the defaults, in RAM for this power-on.
    let (flash, store) = store::make();
    if !store::READ_ONLY {
        store::mount().await;
        // APRS-4: the heard list from its stored rows (their times unknown until GPS time: the GPS task gives
        // them again then).
        store.heard_rows(ferrite_app::aprs::HEARD_MAX as usize, &mut |s, seq| store.extra.aprs.restore(&s, seq, now_ms() / 1000));
        // APRS-13.8: our message numbers go on from the last one stored, not from 1 again.
        if let Some(n) = store.last_sent_id() {
            store.extra.aprs.after_id(n);
        }
    }
    // The SPI parts (decision 335: the text pack, the logo, the terminal's templates): each checked once here (its
    // build ID and CRC, about 30 KB read), before the boot screen draws the logo.
    if flash.is_some() {
        ferrite_core::part::set_reader(store::part_read);
        let ok = ferrite_core::part::mount();
        bringup::linef(|l| {
            let _ = ufmt::uwrite!(l, "spi parts: {} of {} for this build", ok.count_ones(), ferrite_core::part::KINDS.len());
        });
    }
    check(CHECK_FLASH, flash.is_some());
    // Calibration present: the factory sector isn't blank (read only, CAL-1). Its CRC check comes with 1b.
    let mut cal = [0u8; 32];
    let cal_ok = flash.is_some()
        && ferrite_store::Nor::read(&mut *store.nor(), ferrite_core::layout::CALIBRATION.start, &mut cal).is_ok()
        && cal.iter().any(|&b| b != 0xFF)
        && cal.iter().any(|&b| b != 0);
    check(CHECK_CAL, cal_ok);
    // CAL-7: the sector's CRC against the one the layout header recorded (recorded on the first boot that checks).
    let cal_crc = if cal_ok && !store::READ_ONLY { store::check_cal().await } else { ferrite_core::txcal::CalCrc::Unknown };
    bringup::line(match cal_crc {
        ferrite_core::txcal::CalCrc::Same => b"calibration crc: same as recorded",
        ferrite_core::txcal::CalCrc::Recorded => b"calibration crc: recorded now",
        ferrite_core::txcal::CalCrc::Changed => b"calibration crc: CHANGED since recorded",
        ferrite_core::txcal::CalCrc::Unknown => b"calibration crc: not checked",
    });
    let gauge = read_calibration(store, flash.is_some(), cal_ok, mcu_ok, cal_crc);
    let set = store::settings();
    store.load_settings(set);
    let level = ferrite_app::lights::BRIGHTNESS[set.brightness() as usize - 1]; // 0 7 4 2 from here on
    backlight::set(level);
    backlight::keypad(level);
    // D13: the owner card instead of the logo when 0 7 3 3 picks it and the card has something on it (BOOT-9).
    // The bring-up build never mounts the store, so its settings are the defaults: always the logo there.
    let card = set.boot_owner().is_some();
    // The logo for at least 1.5 s (the owner card 8 s, decision 531; any key skips it), until every check has
    // reported (at most 5 s: a check still pending then counts as failed): boot::ends. Only this screen waits: the
    // store is mounted and the other tasks run their checks meanwhile.
    let (mut menu_held, mut skip) = (false, false);
    // Bring-up: a key pressed during the boot screen opens the key test (the key map isn't trusted yet).
    let mut key_seen = false;
    ferrite_ui::theme::set(set.theme); // the boot screen in the saved theme (0 7 1)
    ferrite_ui::theme::set_color(set.theme_color);
    let start = Instant::now();
    // BOOT-18 (decision 321): the logo screen animates for its first ANIM_MS, about 30 frames a second, redrawing
    // only the logo and the wordmark, the self-test running underneath; the Radio task plays the boot sound timed
    // from the same start. The owner card stays as it is. The logo shows 1.5 s at least anyway, so the animation
    // never makes a boot longer.
    let mut animating = !card;
    if animating {
        let _ = RADIO.try_send(RadioCmd::BootSound { at: start.as_millis() as u32 });
    }
    // The boot screen is drawn whole once, then only its progress as checks finish (BOOT-9; a whole redraw per
    // check flashed the logo on the radio). Whole again only if a failure turns the owner card into the logo.
    let mut shown: Option<(bool, [u8; 8])> = None;
    loop {
        for (c, s) in checks.iter_mut().zip(&CHECK_STATE) {
            c.state = match s.load(Relaxed) {
                PASSED => State::Ok,
                FAILED => State::Fail,
                UNTESTED => State::Off,
                _ => State::Pending,
            };
        }
        // BOOT-9 (decision 215): the screen names a check only once start-up has taken half a second.
        let mut note = ferrite_ui::text::Buf::<31>::new();
        if start.elapsed() >= Duration::from_millis(500) {
            if let Some(c) = checks.iter().find(|c| c.state == State::Pending) {
                let _ = ufmt::uwrite!(note, "Checking {}\u{2026}", c.label);
            }
        }
        let info = BootInfo {
            version: VERSION,
            callsign: set.boot_callsign(),
            line: set.boot_line(),
            owner: set.boot_owner(),
            checks: &checks,
            note: (!note.is_empty()).then_some(note.as_bytes()),
        };
        let mut states = [0u8; 8];
        for (d, c) in states.iter_mut().zip(checks.iter()) {
            *d = c.state as u8 + 1;
        }
        states[7] = !note.is_empty() as u8; // the note's coming and going redraws the line
        let now = (boot::shows_card(&info), states);
        let ms = start.elapsed().as_millis() as u32;
        match shown {
            Some((card_shown, _)) if card_shown == now.0 && shown != Some(now) => boot::update(lcd, &info),
            Some(_) if shown == Some(now) => {}
            _ if animating => boot::draw_at(lcd, &info, ms),
            _ => boot::draw(lcd, &info),
        }
        // BOOT-18: the next frame (the last one, at ANIM_MS or after, is the still screen's logo and wordmark).
        if animating && shown.is_some() {
            boot::frame(lcd, &info, ms);
            animating = ms < boot::ANIM_MS;
        }
        shown = Some(now);
        let done = checks.iter().all(|c| c.state != State::Pending);
        if boot::ends(start.elapsed().as_millis() as u32, now.0, done, skip, animating) {
            break;
        }
        // A frame every 33 ms while animating, on the start's grid (a slow frame skips ahead, never queues up).
        let wait = if animating {
            let next = (start.elapsed().as_millis() / FRAME_MS + 1) * FRAME_MS;
            Timer::at(start + Duration::from_millis(next))
        } else {
            Timer::after_millis(100)
        };
        if card || cfg!(feature = "bringup") {
            // Keys while the card shows: any press skips the rest of it; MENU's state still counts (BOOT-14).
            if let Either::First(i) = select(INPUT.receive(), wait).await {
                skip |= card && front_key(&i);
                key_seen |= front_key(&i);
                log_input(&i);
                menu_state(&i, &mut menu_held);
            }
        } else {
            wait.await;
        }
    }
    for c in checks.iter_mut().filter(|c| c.state == State::Pending) {
        c.state = State::Fail;
    }
    if checks.iter().any(|c| c.state == State::Fail) {
        // The failed check stays on screen until a key.
        boot::draw(lcd, &BootInfo { version: VERSION, callsign: set.boot_callsign(), line: set.boot_line(), owner: None, checks: &checks, note: None });
        while !matches!(INPUT.receive().await, Input::Key(keypad::Event::Press(_))) {}
    }

    // Keys pressed during the boot screen: only whether MENU is still held counts (BOOT-14); the rest are
    // dropped, as a PTT held at power on is (KEY-8).
    while let Ok(i) = INPUT.try_receive() {
        key_seen |= front_key(&i);
        log_input(&i);
        menu_state(&i, &mut menu_held);
    }
    // BOOT-14.6: MENU still down here may be a tap that skipped the owner card (OK is MENU), its release not in yet:
    // the boot screen ends as soon as its checks are done (ferrite#62: the tap opened the reset prompt). A hold from
    // power on is the reset's: it is still down after a long press's time, so wait that long for a release.
    if menu_held {
        let until = Instant::now() + Duration::from_millis(ferrite_app::keys::LONG_MS as u64);
        while menu_held {
            match select(INPUT.receive(), Timer::at(until)).await {
                Either::First(i) => {
                    key_seen |= front_key(&i);
                    log_input(&i);
                    menu_state(&i, &mut menu_held);
                }
                Either::Second(()) => break,
            }
        }
    }
    boot_report(flash, &checks, key_seen);
    // HF-18: a patch the flasher bundled goes into SPI flash (normal build; once: the same patch again writes
    // nothing). The bring-up build stores nothing and only says whether one is there.
    match (ssb_bundle(), store::READ_ONLY) {
        (None, _) => bringup::line(b"ssb: no patch bundled with this image"),
        (Some(_), true) => bringup::line(b"ssb: patch bundled; not installed (bring-up build stores nothing)"),
        (Some((p, patch)), false) => {
            // BOOT-9 (decision 215): an install that takes a while is named on the boot screen, still up; one that
            // finds the patch already there is over in a moment and shows nothing.
            let mut install = core::pin::pin!(store::ssb_install(p, patch));
            let r = match select(&mut install, Timer::after_millis(300)).await {
                Either::First(r) => r,
                Either::Second(()) => {
                    let failed = checks.iter().any(|c| c.state == State::Fail);
                    let owner = if failed { None } else { set.boot_owner() };
                    let note = Some(b"Installing SSB patch".as_slice());
                    boot::update(lcd, &BootInfo { version: VERSION, callsign: set.boot_callsign(), line: set.boot_line(), owner, checks: &checks, note });
                    install.await
                }
            };
            bringup::line(match r {
                Ok(true) => b"ssb: patch installed and verified",
                Ok(false) => b"ssb: patch already installed",
                Err(_) => b"ssb: install FAILED",
            })
        }
    }
    let ssb_ok = !store::READ_ONLY && store.ssb_check().is_ok_and(|p| p.is_some());
    if ssb_ok {
        bringup::line(b"ssb: stored patch verified");
    }
    // The store's state (the first normal boot formats Ferrite's areas: only layout::WRITABLE, never calibration).
    bringup::line(match (store::READ_ONLY, store.mounted()) {
        (true, _) => b"store: not mounted (bring-up build)",
        (false, ferrite_store::store::Mounted::Ok) => b"store: mounted",
        (false, ferrite_store::store::Mounted::FirstBoot) => b"store: first boot (Ferrite's areas formatted)",
        (false, ferrite_store::store::Mounted::Failed) => b"store: FAILED (nothing is saved this power-on)",
        // UPD-16: another layout's data, left alone for Console (the App shows D25 from its first tick)
        (false, ferrite_store::store::Mounted::Update(_)) => b"store: another layout's data: finish the update in Ferrite Console",
    });
    let checks_failed = checks.iter().any(|c| c.state == State::Fail);
    BootOut { flash, store, set, gauge, ssb_ok, cal_ok, mcu_ok, checks_failed, menu_held, key_seen }
}

#[embassy_executor::task]
pub async fn task() {
    ferrite_ui::prof::set_clock(crate::hal::time::cycles); // bench builds: the drawing profile
    ferrite_ui::canvas::set_band_hook(band_done); // decision 360, #559
    let mut lcd = Screen::new();
    let boot = own_frame(boot_sequence(&mut lcd)).await;
    own_frame(ui_loop(&mut lcd, boot)).await;
}

#[inline(never)]
fn drain_writes(app: &mut App, store: &crate::store::Store) {
    while let Some(w) = app.pop_write() {
        store.apply(w);
    }
}

#[inline(never)]
fn init_live_snapshot(
    live_rx: &mut embassy_sync::watch::Receiver<'static, embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex, LiveAll, 2>,
    live: &mut LiveAll,
) {
    if let Some(l) = live_rx.try_get() {
        *live = l;
    }
}

#[inline(never)]
fn poll_log_live(
    live_rx: &mut embassy_sync::watch::Receiver<'static, embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex, LiveAll, 2>,
    logged: &mut (LiveAll, Instant),
) {
    if let Some(l) = live_rx.try_get() {
        if l != logged.0 {
            log_live(&l);
            logged.0 = l;
        }
    }
    logged.1 = Instant::now();
}

#[inline(never)]
fn step_ports_in(
    ports: &mut Ports,
    app: &mut App,
    store: &crate::store::Store,
    dev: &Device,
    live: &LiveAll,
    bt_busy: bool,
) -> bool {
    let mut fed = false;
    #[cfg(feature = "tx")]
    ferrite_app::link::aux_dig_set_radio_full(crate::chan::RADIO.is_full());
    for (port, ring) in [(Port::Cable, &TERM_IN), (Port::Bt, &BT_IN)] {
        // While a `bt` query waits, the module's bytes are its answer, not a session's.
        let held = port == Port::Cable && bringup::ON.load(Relaxed) || port == Port::Bt && bt_busy;
        while !held && ports.ready_for(port) {
            let Some(b) = ring.get() else { break };
            fed = true;
            if port == Port::Bt
                && app.rtcw_open()
                && !ports.bt_link_active(now_ms())
                && app.rtcw.feed_bt_byte(b, now_ms())
            {
                continue;
            }
            match ports.route(app, port, b, now_ms()) {
                ferrite_app::ports::To::Kiss => {} // APRS/KISS evicted on Hiram ARM build
                to => ports.feed(app, store, dev, live, to, b, now_ms()),
            }
            drain_writes(app, store);
        }
    }
    fed
}

#[inline(never)]
fn step_phased_iq(
    ports: &mut Ports,
    app: &mut App,
    store: &crate::store::Store,
    dev: &Device,
    live: &LiveAll,
    phased_port: &mut Option<Port>,
    cable_free: bool,
) {
    if let Some((port, on, center_hz, rate_hz)) = ports.take_phased() {
        if on && center_hz != 0 {
            crate::chan::BFO_CENTER_HZ.store(center_hz, Relaxed);
        }
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Phased { center_hz, rate_hz, on });
        *phased_port = on.then_some(port);
        if on {
            super::dsp::PHASED_DROPS.store(0, Relaxed);
        }
    }
    if phased_port.is_some() && !app.phased.streaming {
        // User pressed BACK on Phased Node screen -> stop DSP cleanly
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Phased { center_hz: 0, rate_hz: 0, on: false });
        *phased_port = None;
    }
    if let Some(pace) = ports.take_bt_pace() {
        crate::chan::BT_PACE_FAST.store(pace.pack(), Relaxed);
    }
    if let Some((freq_hz, off_hz, reg36, on)) = ports.take_bfo() {
        let packed = (off_hz as u16 as u32) | ((reg36 as u32) << 16);
        crate::chan::BFO_PARAMS.store(packed, Relaxed);
        let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Bfo { freq: freq_hz / 10, on });
    }
    if let Some((freq_hz, packed)) = ports.take_subhz_tx() {
        let f10 = freq_hz / 10;
        let on = ((packed >> 24) & 1) != 0;
        let flea = ((packed >> 24) & 2) != 0;
        if on && !flea {
            let region = app.settings().region;
            let extend = app.settings().extend_tx;
            let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::TxPlan {
                tx: f10,
                region,
                extend,
                confirmed: false,
            });
        }
        let m = (packed & 0xFF) as u8;
        let gain_flea = (((packed >> 8) & 0x7F) as u8) | if flea { 0x80 } else { 0 };
        let pa = ((packed >> 16) & 0xFF) as u8;
        let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::SubHzTx {
            freq: if on { f10 } else { 0 },
            m,
            gain_flea,
            pa,
        });
    }
    #[cfg(feature = "tx")]
    if let Some((req, reserved_gen)) = ports.take_aux_dig_tx_reserved() {
        stage_aux_dig_tx_reserved(app, req, reserved_gen);
    }
    if let Some(f_hz) = ports.take_hf_prealign() {
        let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::HfSelfCal { freq: f_hz / 10 });
    }
    if let Some(drift) = ports.take_wspr_drift() {
        crate::chan::WSPR_DRIFT_MHPM.store(drift, Relaxed);
    }
    if let Some(on) = ports.take_tone_cal() {
        if on {
            crate::chan::TONE_CAL_LIVE_DHZ.store(0, Relaxed);
        }
        let kind = if on { ferrite_core::msg::DecoderKind::ToneCal } else { ferrite_core::msg::DecoderKind::Off };
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Decoder(kind));
    }
    {
        let s0 = crate::chan::BFO_STAT0.load(Relaxed);
        let s1 = crate::chan::BFO_STAT1.load(Relaxed);
        app.phased.bfo_stat = [
            (s0 & 0xFF) as u8,
            ((s0 >> 8) & 0xFF) as u8,
            ((s0 >> 16) & 0xFF) as u8,
            (s1 & 0xFF) as u8,
            ((s1 >> 8) & 0xFF) as u8,
            ((s1 >> 16) & 0xFF) as u8,
            ((s1 >> 24) & 0xFF) as u8,
        ];
        let sl = crate::chan::REG40_SLOPE_1E4.load(Relaxed).to_le_bytes();
        let td = crate::chan::TONE_CAL_LIVE_DHZ.load(Relaxed).to_le_bytes();
        let wd = crate::chan::WSPR_DRIFT_MHPM.load(Relaxed).to_le_bytes();
        app.phased.cal_stat = [sl[0], sl[1], td[0], td[1], wd[0], wd[1]];
    }
    if *phased_port == Some(Port::Bt) && !ports.bt_connected(app, now_ms()) {
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Phased { center_hz: 0, rate_hz: 0, on: false });
        app.phased.streaming = false;
        *phased_port = None;
        // Restore safe macOS/Android default fast pacing whenever Bluetooth disconnects.
        crate::chan::BT_PACE_FAST.store(ferrite_core::link::BtPace::FAST.pack(), Relaxed);
    }
    if let Some(pp) = *phased_port {
        let (pnt_fix, pnt_sats) = match store.extra.gps.onboard_fix() {
            Some(g) if g.fix >= 2 => (g.fix.min(3), g.used),
            Some(g) if g.on => (1, g.used),
            _ => (if app.gps_cfg().on { 1 } else { 0 }, 0),
        };
        let meta = ferrite_core::phased::pack_flags(
            pnt_fix,
            pnt_sats,
            app.settings().hf.agc > 0,
            false,
            app.phased.muted,
            app.phased.ref_state == 2,
            live.tx.keyed,
            matches!(app.screen(), ferrite_app::Screen::Phased(_)),
            dev.battery_pct,
        );
        super::dsp::PHASED_META.store(meta, Relaxed);
        while let Ok(pkt) = super::dsp::PHASED_IQ.try_receive() {
            ports.push_phased(pp, &pkt, &mut Out(&TERM_OUT, cable_free), &mut Out(&BT_OUT, true));
            app.phased.pkts = app.phased.pkts.wrapping_add(1);
            if pp == Port::Cable && cable_free {
                crate::hal::uart::tx_ring(crate::report::UART_CPS, &TERM_OUT);
            }
        }
        app.phased.iq_rms = super::dsp::PHASED_RMS.load(Relaxed);
        app.phased.drops = super::dsp::PHASED_DROPS.load(Relaxed).min(u16::MAX as u32) as u16;
    }
}

/// Out-of-line auxiliary digital TX encoder writing directly into static `chan::AUX_DIG_BUF` (zero stack bloat).
/// Local/UI producers call `stage_aux_dig_tx` (`reserved_gen = 0`), which reserves `AUX_DIG_OWNER_GEN` atomically
/// before touching `AUX_DIG_BUF`. Cable/BT link requests already hold `reserved_gen != 0` from `handle_phased_iq`.
#[cfg(feature = "tx")]
#[inline(never)]
fn stage_aux_dig_tx(app: &App, req: ferrite_app::link::AuxDigReq) {
    stage_aux_dig_tx_reserved(app, req, 0);
}

#[cfg(feature = "tx")]
#[inline(never)]
fn stage_aux_dig_tx_reserved(app: &App, req: ferrite_app::link::AuxDigReq, reserved_gen: u32) {
    if req.freq_hz == 0 {
        // Durable priority stop: invalidate all staged/queued/in-progress generations <= current,
        // latch non-droppable stop generation, and wake Radio immediately without touching `RADIO`.
        let cur = ferrite_app::link::aux_dig_gen_load();
        crate::chan::AUX_DIG_CANCEL_GEN.store(cur, core::sync::atomic::Ordering::Release);
        let reason = if req.m0 != 0 { req.m0 } else { 1 };
        crate::chan::AUX_DIG_STOP_REASON.store(reason, core::sync::atomic::Ordering::Release);
        crate::chan::AUX_DIG_STOP_REQ.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        super::radio::afskbk::EDGE.signal(());
        return;
    }
    let text = &req.text[..(req.text_len as usize).min(32)];
    let f10 = req.freq_hz / 10;
    let region = app.settings().region;
    let extend = app.settings().extend_tx;
    // Reserve exclusive ownership of `AUX_DIG_BUF` BEFORE touching any payload, length, plan,
    // generation, or voice state (or verify the link's pre-ACK reservation `reserved_gen != 0`).
    let next = if reserved_gen != 0 {
        if ferrite_app::link::aux_dig_owner_load() != reserved_gen {
            return;
        }
        reserved_gen
    } else {
        let Some(g) = ferrite_app::link::aux_dig_try_reserve() else {
            return;
        };
        g
    };
    let gen = crate::chan::AUX_DIG_BUF.lock(|cell| {
        let mut buf = cell.borrow_mut();
        buf.len = 0;
        buf.param = req.param;
        match req.mode {
            0 => buf.len = ferrite_core::uft8::encode_varicode(text, &mut buf.data) as u16,
            1 => {
                // FT4: parse standard `TO DE EXTRA` (e.g. `CQ K2LAB EN61`) or fall back to 13-char free text
                let mut parts: [&[u8]; 3] = [&[]; 3];
                let mut np = 0usize;
                for tok in text.split(|&b| b == b' ').filter(|s| !s.is_empty()) {
                    if np < 3 {
                        parts[np] = tok;
                        np += 1;
                    }
                }
                let pl = if np >= 2 {
                    ferrite_core::uft8::pack_standard(parts[0], parts[1], if np >= 3 { parts[2] } else { b"" })
                        .unwrap_or_else(|| ferrite_core::uft8::pack_free_text(text))
                } else {
                    ferrite_core::uft8::pack_free_text(text)
                };
                let tones = ferrite_core::uft8::encode_ft4_tones(&pl);
                buf.data[..tones.len()].copy_from_slice(&tones);
                buf.len = tones.len() as u16;
            }
            2 => buf.len = ferrite_core::uft8::encode_fmhell_pixels(text, &mut buf.data) as u16,
            3 => buf.len = ferrite_core::uft8::encode_rtty_halfbits(text, &mut buf.data) as u16,
            4 => {
                buf.len = ferrite_core::uft8::encode_qrss_dfcw(text, &mut buf.data) as u16;
                if buf.param == 0 {
                    buf.param = 3;
                }
            }
            5 => {
                buf.data[0] = text.first().copied().unwrap_or(0);
                buf.len = 1;
                if buf.param == 0 {
                    buf.param = 4_000;
                }
            }
            6 => {
                // Live Mic Polar EER SSB: data[0]=lsb, data[1]=gain, data[2]=gate, data[3]=inj_hz/10, data[4]=flags|lvl
                buf.data[0] = text.first().copied().unwrap_or(0);
                buf.data[1] = text.get(1).copied().unwrap_or(10);
                buf.data[2] = text.get(2).copied().unwrap_or(10);
                buf.data[3] = text.get(3).copied().unwrap_or(0);
                buf.data[4] = text.get(4).copied().unwrap_or(4);
                buf.len = 5;
            }
            7 => {
                // MSK144 meteor scatter: parse standard `TO DE EXTRA` (e.g. `CQ NQ6N EM10`) or free text -> 18-byte FSK tones
                let mut parts: [&[u8]; 3] = [&[]; 3];
                let mut np = 0usize;
                for tok in text.split(|&b| b == b' ').filter(|s| !s.is_empty()) {
                    if np < 3 {
                        parts[np] = tok;
                        np += 1;
                    }
                }
                let pl = if np >= 2 {
                    ferrite_core::uft8::pack_standard(parts[0], parts[1], if np >= 3 { parts[2] } else { b"" })
                        .unwrap_or_else(|| ferrite_core::uft8::pack_free_text(text))
                } else {
                    ferrite_core::uft8::pack_free_text(text)
                };
                let fsk = ferrite_core::uft8::msk144_encode_fsk_tones(&pl);
                buf.data[..18].copy_from_slice(&fsk);
                buf.len = 18;
                if buf.param == 0 {
                    buf.param = 14;
                }
            }
            8 => {
                // ISCAT-A / ISCAT-B: store `@<MSG>` tone indices (1..=29 bytes)
                let mut tones = [36u8; 29];
                let n = ferrite_core::uft8::iscat_encode_msg(text, &mut tones);
                buf.data[..n].copy_from_slice(&tones[..n]);
                buf.len = n as u16;
                if (buf.param & 0x7FFF) == 0 {
                    buf.param |= if (buf.param & 0x8000) != 0 { 600 } else { 300 };
                }
            }
            9 => {
                // JT4A / JT4F / JT4G: 207 symbols packed 4-per-byte MSB-first into 52 bytes
                let syms = ferrite_core::uft8::jt4_encode_plaintext(text);
                buf.data[..52].fill(0);
                for (i, &s) in syms.iter().enumerate() {
                    buf.data[i >> 2] |= (s & 3) << (6 - 2 * (i & 3));
                }
                buf.len = 52;
            }
            10 => {
                // HSCW high-speed CW meteor scatter: packed dit cells
                buf.len = ferrite_core::uft8::hscw_encode_dits(text, &mut buf.data[..64]) as u16;
                if (buf.param & 0x7FFF) == 0 {
                    buf.param |= 14;
                }
            }
            _ => {}
        }
        if buf.len > 0 {
            buf.gen = next;
            buf.freq = f10;
            buf.power_flea = req.power_flea;
            buf.mode = req.mode;
            buf.m0 = req.m0;
            buf.region = region;
            buf.extend = extend;
            ferrite_app::link::aux_dig_gen_store(next);
            next
        } else {
            0
        }
    });
    if gen == 0 {
        ferrite_app::link::aux_dig_release_owner(next);
        return;
    }
    let usb_voice = req.mode == 6 && text.get(4).is_some_and(|&fl| (fl & 0x40) != 0);
    // Single atomic 1-slot transaction carrying `gen` (RF plan + payload bound together in `AUX_DIG_BUF`):
    // a higher-priority producer (e.g. `input::Accessory`) can never split plan from start.
    if crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::AuxDigTx(gen)).is_err() {
        crate::chan::AUX_DIG_BUF.lock(|cell| {
            let mut buf = cell.borrow_mut();
            if buf.gen == gen {
                buf.len = 0;
            }
        });
        ferrite_app::link::aux_dig_release_owner(gen);
        if usb_voice {
            ferrite_app::link::voice_tx_finish_and_clear(0, 5); // explicit queue_full failure
        }
        crate::chan::RAD950_TX_DONE.signal(10);
    }
    ferrite_app::link::aux_dig_set_radio_full(crate::chan::RADIO.is_full());
}

#[inline(never)]
fn log_ten_sec(
    dev: &mut Device,
    s: ferrite_core::battery::Shown,
    raw: u16,
    idle_mark: &mut (u32, Instant),
    idle_low_mark: &mut u32,
    low_us: &mut u64,
    speed_at: &mut Instant,
) {
    // SBAR-23: the stack's high-water mark (a walk of up to its whole size, so only every 10 s).
    dev.stack_free = crate::hal::sys::stack_free();
    // SELF-9.1: CPU = the share of these 10 s the thread executor wasn't asleep (the interrupt executors
    // and handlers run in its waking time, so they count as busy).
    let idle = crate::IDLE_US.load(Relaxed);
    let us = idle_mark.1.elapsed().as_micros().max(1) as u32;
    let asleep = idle.wrapping_sub(idle_mark.0).min(us);
    dev.cpu_pct = Some((100 - asleep as u64 * 100 / us as u64) as u8);
    *idle_mark = (idle, Instant::now());
    // SELF-9.3: awake at each speed, and the share of the window at 24 MHz
    if crate::hal::clock::is_low() {
        *low_us += speed_at.elapsed().as_micros();
        *speed_at = Instant::now();
    }
    let low = (*low_us as u32).min(us);
    let idle_low = crate::IDLE_LOW_US.load(Relaxed);
    let asleep_low = idle_low.wrapping_sub(*idle_low_mark).min(low).min(asleep);
    let pct = |slept: u32, of: u32| (of >= 100_000).then(|| (100 - slept as u64 * 100 / of as u64) as u8);
    dev.cpu_speeds = [pct(asleep_low, low), pct(asleep - asleep_low, us - low), Some((low as u64 * 100 / us as u64) as u8)];
    (*idle_low_mark, *low_us) = (idle_low, 0);
    bringup::linef(|b| {
        let _ = ufmt::uwrite!(b, "stack free {} B, cpu {}%", dev.stack_free, dev.cpu_pct.unwrap_or(0));
    });
    // SELF-9.4 (bench builds): who used it, ms of these 10 s (the thread's includes interrupts in it)
    #[cfg(feature = "bench")]
    {
        use core::sync::atomic::AtomicU32;
        static LAST: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
        let now = [&crate::RADIO_CYCLES, &crate::DSP_CYCLES, &crate::INPUT_CYCLES, &crate::THREAD_CYCLES, &UI_CYCLES].map(|a| a.load(Relaxed));
        let ms = |i: usize| now[i].wrapping_sub(LAST[i].swap(now[i], Relaxed)) / (crate::hal::clock::mhz() * 1000);
        let wk = WAKES.each_ref().map(|w| w.swap(0, Relaxed));
        bringup::linef(|b| {
            let _ = ufmt::uwrite!(b, "cpu ms/10s: radio {} dsp {} input {} thread {} (ui {}), at {} MHz", ms(0), ms(1), ms(2), ms(3), ms(4), crate::hal::clock::mhz());
        });
        bringup::linef(|b| {
            let _ = ufmt::uwrite!(b, "ui woke: input {} live {} timer {} alert {}", wk[0], wk[1], wk[2], wk[3]);
        });
        if crate::tasks::dsp::RAD950_SYM_BLOCKS.load(Relaxed) != 0
            || crate::tasks::dsp::RAD950_DIAG[0].load(Relaxed) != 0
        {
            use crate::tasks::dsp::{
                RAD950_DIAG, RAD950_FINISH_MAX_US, RAD950_FINISH_MHZ,
                RAD950_FINISH_OVERRUNS, RAD950_FINISH_US, RAD950_INGEST_OVERRUNS,
                RAD950_STATS, RAD950_WORK_MAX_US_24M, RAD950_WORK_MAX_US_HI,
            };
            let st = RAD950_STATS.each_ref().map(|a| a.load(Relaxed));
            bringup::linef(|b| {
                let _ = ufmt::uwrite!(
                    b,
                    "rad950-60: work24={}us workHi={}us lateIn={} lateFin={} | fin={}ms max={}ms @{}MHz n={} p={}/{}/{} c={}/{}/{} | ram={}B stack={}B",
                    RAD950_WORK_MAX_US_24M.load(Relaxed),
                    RAD950_WORK_MAX_US_HI.load(Relaxed),
                    RAD950_INGEST_OVERRUNS.load(Relaxed),
                    RAD950_FINISH_OVERRUNS.load(Relaxed),
                    RAD950_FINISH_US.load(Relaxed) / 1000,
                    RAD950_FINISH_MAX_US.load(Relaxed) / 1000,
                    RAD950_FINISH_MHZ.load(Relaxed),
                    RAD950_DIAG[0].load(Relaxed),
                    st[0], st[1], st[2],
                    st[3], st[4], st[5],
                    crate::hal::sys::statics(),
                    dev.stack_free,
                );
            });
        }
        // PWR-26.16: the BK4829 bus's reads, writes and writes skipped by the shadow, in these 10 s
        static BK_LAST: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
        let bk = core::array::from_fn::<u32, 3, _>(|i| {
            let n = crate::tasks::radio::shadow::COUNTS[i].load(Relaxed);
            n.wrapping_sub(BK_LAST[i].swap(n, Relaxed))
        });
        bringup::linef(|b| {
            let _ = ufmt::uwrite!(b, "bk bus /10s: reads {} writes {} skipped {}", bk[0], bk[1], bk[2]);
        });
        let ps = PASS.each_ref().map(|a| a.swap(0, Relaxed) / (crate::hal::clock::mhz() * 1000));
        bringup::linef(|b| {
            let _ = ufmt::uwrite!(b, "ui pass ms/10s: in {} link {} aprs {} store {} gps {} draw {} rest {} tick {}", ps[0], ps[1], ps[2], ps[3], ps[4], ps[5], ps[6], ps[7]);
        });
    }
    bringup::linef(|b| {
        let avg = ferrite_core::txcal::battery_mv(s.raw);
        let _ = ufmt::uwrite!(b, "battery {} mV, avg {} mV, {}%, PA1 {} avg {}", ferrite_core::txcal::battery_mv(raw), avg, s.pct, raw, s.raw);
    });
    // SBAR-20: the MCU temperature's raw counts and what they give.
    let t = crate::chan::MCU_TEMP.load(Relaxed);
    let r = crate::chan::MCU_TEMP_RAW.load(Relaxed);
    if t != i16::MIN {
        bringup::linef(|b| {
            let (s, a) = (if t < 0 { "-" } else { "" }, t.unsigned_abs());
            let _ = ufmt::uwrite!(b, "mcu temp {}{}.{} C, TS {}, VREFINT {}", s, a / 10, a % 10, r >> 16, r & 0xFFFF);
        });
    }
}

#[inline(never)]
fn log_clock_switch(why: u16) {
    let (mhz, us) = (crate::hal::clock::mhz(), crate::hal::clock::LAST_SWITCH_US.load(Relaxed));
    bringup::linef(|b| {
        let _ = ufmt::uwrite!(b, "clock: {} MHz (interrupts held {} us", mhz, us);
        for (i, n) in ferrite_core::clocktree::why::NAMES.iter().enumerate() {
            if why & 1 << i != 0 {
                b.push(b", ");
                b.push(n.as_bytes());
            }
        }
        b.push(b")");
    });
}

#[inline(never)]
fn log_draw_slow(app: &App, c0: u32, b0: u32, i0: u32) {
    // Redraw timing (Oct 12, 2026: large redraws were slow): total, and how many bytes went to the panel.
    let mhz = crate::hal::clock::mhz();
    let us = crate::hal::time::cycles().wrapping_sub(c0) / mhz;
    if us >= 5_000 {
        let n = crate::bus::LCD_BYTES.load(Relaxed).wrapping_sub(b0);
        // DISP-29: and how much of it the interrupt executors had, at which clock
        let irq = crate::IRQ_CYCLES.load(Relaxed).wrapping_sub(i0) / mhz;
        bringup::linef(|b| {
            let _ = ufmt::uwrite!(b, "draw {} ms, {} KB to the panel, {}, interrupts {} ms, {} MHz", us / 1000, n / 1024, app.screen().name(), irq / 1000, mhz);
        });
        #[cfg(feature = "bench")]
        {
            // the drawing profile (ferrite_ui::prof), in tenths of a ms; the bus is in text and masks
            // drawn straight to the panel, and alone in the bands
            let p = ferrite_ui::prof::take();
            let t = |i: usize| p[i] / (mhz * 100);
            bringup::linef(|b| {
                let _ = ufmt::uwrite!(b, "  prof /10ms: rec {} big {} text {} mask {} cover {}; rows {}/{}",
                    t(ferrite_ui::prof::REC), t(ferrite_ui::prof::BIG), t(ferrite_ui::prof::TEXT), t(ferrite_ui::prof::MASK),
                    t(ferrite_ui::prof::COVER), p[ferrite_ui::prof::ROWS_DECODED], p[ferrite_ui::prof::ROWS_DRAWN]);
            });
            bringup::linef(|b| {
                let _ = ufmt::uwrite!(b, "  prof2 /10ms: fill {} push {} bands {}", t(ferrite_ui::prof::FILL), t(ferrite_ui::prof::PUSH), t(ferrite_ui::prof::BANDS));
            });
            bringup::linef(|b| {
                let c = ferrite_ui::prof::CARD;
                let _ = ufmt::uwrite!(b, "  prof3 /10ms: sbar {} screen {} (cards {} {} {}, aprs {}) hint {}", t(ferrite_ui::prof::SBAR),
                    t(ferrite_ui::prof::SCREEN), t(c), t(c + 1), t(c + 2), t(ferrite_ui::prof::APRS), t(ferrite_ui::prof::HINT));
            });
        }
    }
}

#[inline(never)]
fn handle_ui_wake(woke: UiWake, app: &mut App, store: &crate::store::Store, down: &mut u32, urgent: &mut bool) {
    match woke {
        UiWake::Live => {}
        // WX-4: a decoded SAME header opens the alert over any screen.
        UiWake::Alert => {
            *urgent = true;
            super::decode::Decode::take_alert(app, store)
        }
        UiWake::Input(Input::Key(keypad::Event::Press(code))) => {
            *urgent = true;
            log_input(&Input::Key(keypad::Event::Press(code)));
            app.raw_key(code, true); // every code, mapped or not: the key test names them (KEY-2)
            if let Some(k) = keys::key(code) {
                *down |= 1 << code;
                app.key_down(k, now_ms(), store);
            }
        }
        UiWake::Input(Input::Key(keypad::Event::Release(code))) => {
            *urgent = true;
            log_input(&Input::Key(keypad::Event::Release(code)));
            app.raw_key(code, false);
            if let Some(k) = keys::key(code) {
                *down &= !(1 << code);
                app.key_up(k, now_ms(), store);
            }
        }
        UiWake::Input(Input::Key(_)) => {} // the sampler's own long press and repeat are off
        UiWake::Input(Input::Knob(d)) => {
            *urgent = true;
            log_input(&Input::Knob(d));
            app.knob(d, now_ms(), store)
        }
        UiWake::Tick => {} // the tick, or bytes for the terminal
    }
}

#[inline(never)]
fn setup_ui_boot(
    app: &mut App,
    store: &'static crate::store::Store,
    dev: &mut Device,
    flash: Option<(u32, u32)>,
    ssb_ok: bool,
    checks_failed: bool,
    menu_held: bool,
    key_seen: bool,
) {
    // The slots as they were saved (frequencies, VFO settings, the channel each is on, watch, Battery Save).
    store.restore(app);
    // After the self-test: setup on first boot (BOOT-12); MENU held: the settings reset (PIN-6, BOOT-14), which
    // asks before the PIN; else the PIN if one is set (BOOT-13), then the tool open at power off, unless a check
    // failed or this start follows a fault or a hang (BOOT-19: a tool that faults doesn't reopen in a loop).
    if cfg!(feature = "bringup") {
        // No setup, reset or PIN: nothing is stored. A key at boot: straight to the key test (hold BACK leaves).
        if key_seen {
            app.open(ferrite_app::screens::nav::Dest::KeyTest);
        }
        app.notice(b"Bring-up build", b"nothing is saved");
    } else if store.first_boot() {
        app.first_boot();
    } else if menu_held {
        app.power_on_reset();
    } else {
        app.power_on(!checks_failed && crate::restart::RESTARTED.load(Relaxed) == 0);
    }
    app.redraw_all();
    if cfg!(all(feature = "tx", feature = "bench")) {
        app.dry_at_boot(); // TX-48.1: the bench build starts every power-on with Dry TX on
    }
    // SAFE-8.2 (decision 364): a start after a fault or a hang says so, on the screen and the cable log.
    match crate::restart::RESTARTED.load(Relaxed) {
        0 => {}
        r => {
            app.notice(b"Radio restarted", if r == crate::restart::HANG { b"after a hang" } else { b"after a fault" });
            let n = crate::restart::IN_A_ROW.load(Relaxed);
            crate::bringup::linef(|l| {
                let _ = if r == crate::restart::HANG {
                    // SAFE-8.4: where it was
                    let at = crate::restart::hung_at().unwrap_or(0);
                    let [t, s, i, rs] = ferrite_core::hangmark::names(at);
                    let _ = ufmt::uwrite!(l, "restart: after a hang, {} in a row, at {}.{}, irq {}, radio {}", n, t, s, i, rs);
                    // #559: how far a redraw got
                    let b = at.to_le_bytes();
                    if b[ferrite_core::hangmark::THREAD] == ferrite_core::hangmark::task::UI && b[ferrite_core::hangmark::STEP] == ferrite_core::hangmark::ui::DRAW_RENDER {
                        let _ = ufmt::uwrite!(l, ", band {}", crate::restart::HUNG_BAND.load(Relaxed));
                    }
                    Ok(())
                } else {
                    ufmt::uwrite!(l, "restart: after a fault (pc 0x{:x}), {} in a row", r, n)
                };
            });
        }
    }
    dev.battery_settling = true;
    dev.ram_statics = crate::hal::sys::statics(); // SELF-9.2
    // About and Self-test (SELF-5 to SELF-7): what the boot checks found. The BK4829s from the Radio task's
    // snapshot below; the SI4732 isn't tested at boot; the SSB patch's state is the store's (kept up below:
    // the link's SSB_WRITE changes it).
    {
        let t = &mut dev.selftest;
        t.idcode = crate::hal::sys::idcode();
        t.uid = crate::hal::sys::uid(); // SELF-8
        t.mcu_ok = t.idcode == chipid::EXPECTED_PID;
        if let Some((id, size)) = flash {
            (t.flash_id, t.flash_mb) = (id, (size >> 20) as u8);
        }
        t.si4732 = CHECK_STATE[crate::tasks::CHECK_SI as usize].load(Relaxed) == PASSED;
        t.si_rev = core::array::from_fn(|i| crate::tasks::SI_REV[i].load(Relaxed)); // SELF-5
        t.ssb_patch = ssb_ok;
        // LINK-19.6: the store's mount, for Console's debug info
        t.store = match store.mounted() {
            _ if store::READ_ONLY => 0,
            ferrite_store::store::Mounted::Ok => 1,
            ferrite_store::store::Mounted::FirstBoot => 2,
            ferrite_store::store::Mounted::Failed => 3,
            ferrite_store::store::Mounted::Update(_) => 4,
        };
        t.cal = cal_state(); // CAL-20: the gate's verdict, not only "not blank"
        (t.cal_fault, t.cal_at) = cal_fault(); // CAL-20.4
    }
}

#[inline(never)]
fn log_xb(app: &mut App) {
    if let Some(e) = app.take_xb_log() {
        // XB-20.6: every crossband start and stop, with who and why, in the cable log
        bringup::linef(|b| {
            b.push(b"xb: ");
            e.text(b);
        });
    }
}

async fn ui_loop(lcd: &mut Screen, boot: BootOut) {
    let BootOut { flash, store, set, gauge, ssb_ok, cal_ok, mcu_ok, checks_failed, menu_held, key_seen } = boot;
    // TERM-28: after the boot report the normal build logs only with Cable log on (0 9 9 5); the bring-up build
    // always. Either way the first byte from the PC ends it.
    let mut cable_log = cfg!(feature = "bringup") || set.cable_log;
    let mut cable_burst: u8 = 0;
    if !cable_log {
        bringup::ON.store(false, Relaxed);
    }

    // Hand-off: the whole screen cleared, then the app draws everything once (HOME-2).
    lcd.0.fill(0, 0, 240, 320, BG);
    let mut app = init_app(set);
    app.sat_attach(crate::sat::data(store)); // chapter 28a: the satellites (the store's, SAT-2) and their passes
    app.rad950_attach(rad950_host()); // RAD950 10 m weak-signal mode host
    app.rfi_attach(rfi_host()); // HF/VHF RFI Hunter static host (0 B stack)
    let mut rad950_journal = rad950_mount_flash(store, app);
    let mut rad950_dec_on = false;
    let mut rtcw_dec_on = false;
    // Radio-wide state for the status bar and Status page; GPS, battery and the link fill it in later.
    let UiState { dev, live, logged, gps } = init_ui_state();
    setup_ui_boot(&mut app, store, dev, flash, ssb_ok, checks_failed, menu_held, key_seen);
    app.start_hiram_hub();
    // SELF-9.1: the idle time counted by the thread executor's sleep, and when it was last read.
    let mut idle_mark = (crate::IDLE_US.load(Relaxed), Instant::now());
    // SELF-9.3: the same at 24 MHz: its sleep's mark, the time at 24 MHz this window, and when the speed last changed
    let mut idle_low_mark = crate::IDLE_LOW_US.load(Relaxed);
    let (mut low_us, mut speed_at) = (0u64, Instant::now());
    let mut bat_logged = 0u32;
    let mut battery = ferrite_core::battery::Battery::default();
    let mut live_rx = LIVE.receiver().unwrap();
    init_live_snapshot(&mut live_rx, live);
    // Key codes down (mapped ones only): the app is ticked often while any is held.
    let mut down = 0u32;
    #[cfg(feature = "bench")]
    let mut bt_q: Option<BtQuery> = None;
    // DISP-27: the panel asleep while the screen is dark, and when it last changed.
    let (mut panel_asleep, mut panel_at) = (false, now_ms());
    // DISP-32: when the panel's mode registers were last sent.
    let mut modes_at = panel_at;
    // TERM-40: the display's bench state (the power bench); default is normal.
    #[cfg(feature = "bench")]
    let mut lcdb = ferrite_core::msg::LcdBench::default();
    // The terminal over the cable (chapter 37): it reads and edits the same App, so it runs here.
    // ... and over Bluetooth (roadmap 3d): one terminal, held by one port at a time, and a link session on each
    // port (LINK-28). The link protocol on the cable (chapter 29) is trusted as the cable is (LINK-7); TERM-2
    // routes the bytes.
    let ports = init_ports();
    let fastest = ferrite_core::link::RATES.iter().copied().filter(|&r| crate::hal::uart::rate_ok(crate::report::UART_CPS, r)).max();
    ports.set_cable_max_baud(fastest.unwrap_or(115_200));
    // APRS and SAME/pager decoders evicted on Hiram ARM builds.
    // MODE-6: the command taken from the App that the Radio task's channel had no room for; it goes first.
    let mut held: Option<RadioCmd> = None;
    // LINK-38: when the screen was last drawn, and whether input since wants it drawn now.
    let (mut last_draw, mut urgent) = (0u32, true);
    // PWR-26.11: the slots' squelch as last seen (a change is an urgent redraw). WATCH-17.4 (bench): when it changed
    // until the screen next drew, the cable log's "squelch to screen".
    let mut sq_was = 0u8;
    #[cfg(feature = "bench")]
    let mut sq_at = None::<u32>;
    // PWR-24.9: since when Low Power Mode has been on (None: off).
    let mut lpm_since: Option<u32> = None;
    // PWR-26.3: when the governor last had a reason for the build's speed.
    let mut clock_high_at = 0u32;
    // LINK-80: since when a draw has waited for a bulk round to drain the ring (at most HOLD_MS: never a stalled
    // panel for a viewer that stopped reading)
    #[cfg(feature = "screen-mirror")]
    let mut mirror_hold_at: Option<u32> = None;
    let mut house_at = 0u32; // PWR-26.15
    // SAFE-8.4 (#559): when a redraw at 24 MHz was last slow (the governor's slow reason), and the switches put off
    // by a port still sending, last seen.
    let mut slow_at: Option<u32> = None;
    let mut flush_timeouts = 0u32;
    // Ferrite XL: the screen last drawn, so a new one with no key behind it (a menu's timeout back to home) is drawn
    // at full speed too (its 16 px text took visibly long at 24 MHz on black, Dec 16, 2026)
    let mut drawn_screen = core::mem::discriminant(&app.screen());
    // SAT-6: a prediction under way: when it started (ms) and the slices' time so far (us), for its log line.
    let mut predict_at: Option<(u32, u64)> = None;
    // LINK-13.4: the DSP task codes receive audio for the PC (the cable's session listens).
    let mut listening = 0u8;
    // Phased-array I/Q stream target port (Cable or Bluetooth) while active.
    let mut phased_port: Option<Port> = None;
    loop {
        #[cfg(feature = "bench")]
        let pass_c0 = crate::hal::time::cycles();
        #[cfg(feature = "bench")]
        let mut sec_c = pass_c0;
        #[cfg(feature = "bench")]
        macro_rules! sec { ($i:expr) => {{ let c = crate::hal::time::cycles(); PASS[$i].fetch_add(c.wrapping_sub(sec_c), Relaxed); sec_c = c; ui_mark($i + 2); }} }
        #[cfg(not(feature = "bench"))]
        macro_rules! sec { ($i:expr) => { ui_mark($i + 2) } }
        ui_mark(ferrite_core::hangmark::ui::PORTS); // SAFE-8.4: the pass's sections from here, each `sec!` the next
        // CAL-20: the owner accepted the calibration as it is now: checked again, the Radio task given it, About told.
        match store.take_cal_accepted() {
            Some(true) => {
                let crc = store::check_cal().await;
                read_calibration(store, flash.is_some(), cal_ok, mcu_ok, crc);
                dev.selftest.cal = cal_state();
                (dev.selftest.cal_fault, dev.selftest.cal_at) = cal_fault();
                bringup::line(b"calibration accepted by the owner");
            }
            // it fails a CAL-6 check: invalid, not only changed, and transmit stays locked
            Some(false) => dev.selftest.cal = ferrite_core::msg::CalState::Invalid,
            None => {}
        }
        // Bring-up: the first byte from the PC ends the log; the terminal has the cable from then on.
        if bringup::ON.load(Relaxed) && TERM_IN.count() > 0 {
            bringup::line(b"log off: the terminal has the cable");
            bringup::ON.store(false, Relaxed);
        }
        if bringup::ON.load(Relaxed) && logged.1.elapsed() >= Duration::from_secs(1) {
            poll_log_live(&mut live_rx, logged);
        }
        // PWR-26.15: the housekeeping's turn, once a second
        let house = now_ms().wrapping_sub(house_at) >= HOUSE_MS;
        if house {
            house_at = now_ms();
        }
        // A whole line waits until the store has caught up (TERM-13): the bytes after it stay in the ring.
        // The cable first, then Bluetooth (its bytes only while 0 9 2 1 has the module on). The cable's wait while
        // its log has it (TERM-28: the first byte ends the log, above); Bluetooth's never do.
        #[cfg(feature = "bench")]
        let (bt_forced, bt_busy) = (bt_q.as_ref().is_some_and(|q| q.forced), bt_q.is_some());
        #[cfg(not(feature = "bench"))]
        let (bt_forced, bt_busy) = (false, false);
        BT_ON.store(app.bt_on() || bt_forced, Relaxed); // PWR-24: off in Low Power Mode
        let fed = step_ports_in(ports, &mut app, store, dev, live, bt_busy);
        // Every pass, bring-up log or not (inside the `!bringup::ON` branch they never updated About). PWR-20: the battery from the Radio task's PA1 reading, with the user trim (10 mV steps).
        let raw = crate::chan::BATTERY_RAW.load(Relaxed);
        // PWR-22: the percentage on this radio's gauge, averaged, held while keyed and after, slow to rise
        // (sampled every 2 s: PWR-26.15's once a second is enough; keyed always, for the hold).
        let shown = if house || live.tx.keyed { battery.update(&gauge, raw, now_ms(), live.tx.keyed) } else { None };
        if let Some(s) = shown {
            // SBAR-9.4: a fixed supply's reading held while keyed: the RM-08's sense drops under transmit current
            // (11.x V shown at 12.28 V on its input, Dec 17, 2026), the supply doesn't
            if const { ferrite_core::model::FIXED_SUPPLY } && live.tx.keyed {
            } else if const { ferrite_core::model::FIXED_SUPPLY } {
                // A fixed supply (the RM-08): its volts on PA1 (`ferrite_core::model::supply_mv`, measured Dec 7, 2026),
                // with the user trim; no percentage, low warning or cut-off. Low Power Mode's Auto by volts. PA1 at full
                // scale: above the measurable range (about 12.3 V), `SUPPLY_ABOVE`, never a number.
                let mv = ferrite_core::model::supply_mv(raw) as i32 + dev.selftest.battery_trim as i32 * 10;
                dev.battery_mv = if raw >= ferrite_core::model::SUPPLY_TOP_RAW { ferrite_core::model::SUPPLY_ABOVE } else { mv.clamp(0, ferrite_core::model::SUPPLY_ABOVE as i32 - 1) as u16 };
                app.supply(dev.battery_mv);
            } else {
                let mv = ferrite_core::txcal::battery_mv(raw) as i32 + dev.selftest.battery_trim as i32 * 10;
                dev.battery_mv = mv.max(0) as u16;
                (dev.battery_pct, dev.battery_low, dev.battery_cutoff, dev.battery_settling) = (s.pct, s.low, s.cutoff, s.settling);
                app.battery_shown(s.pct, s.settling); // PWR-24.3: Low Power Mode's Auto
            }
            // The cable log (TERM-28): the battery every 10 s (no charger-detect input is known on this board):
            // the reading now, the averaged one the % comes from, and the %.
            if now_ms().wrapping_sub(bat_logged) >= 10_000 {
                bat_logged = now_ms();
                log_ten_sec(dev, s, raw, &mut idle_mark, &mut idle_low_mark, &mut low_us, &mut speed_at);
            }
        }
        sec!(0); // ports in, battery
        dev.selftest.chips = live.chips;
        // HF-20, LINK-73: the patch held now: one written over the link shows USB, LSB and CW without a restart
        dev.selftest.ssb_patch = ferrite_app::data::Data::ssb(store).is_some();
        // SBAR-20: the Radio task's MCU temperature reading, in whole degrees.
        let t = crate::chan::MCU_TEMP.load(Relaxed);
        dev.mcu_temp = (t != i16::MIN).then(|| ferrite_core::mcutemp::whole(t));
        // SND-12: the speaker mic, as the input task debounced it.
        dev.spkmic = crate::chan::ACCESSORY.load(Relaxed) & ferrite_core::acc::ON != 0;
        {
            // Debug commands (TERM-21): memory here, registers by the Radio task (it signals TERM_WAKE).
            #[cfg(feature = "bench")]
            if let Ok(a) = DEBUG_ANS.try_receive() {
                ports.debug_answer(a);
            }
            // The terminal redrawn and one waiting link request answered when the port and the store have room
            // (LINK-1), on the port that holds them.
            // The cable's output waits while its log has it (TERM-28); Bluetooth's sessions run regardless.
            let cable_free = !bringup::ON.load(Relaxed);
            // LINK-19.5: Bluetooth at its unlocked rate carries a faster Live View
            ports.set_bt_fast(crate::hal::uart::rate(crate::report::UART_BT) >= ferrite_core::link::BT_FAST);
            // Decisions 290, 331: the DSP task, which preempts this one, puts its audio frames into TERM_OUT only while
            // no frame of the session's is half written: `Out` holds the flag for each frame's copy, not the poll.
            // PWR-26.15: an idle link (no bytes, no session, nothing waiting) once a second
            if fed || house || ports.busy() || ports.live(&app, now_ms()) {
                let (fe, ov) = crate::hal::uart::errors(crate::report::UART_CPS);
                let ust = crate::hal::uart::stats(crate::report::UART_CPS);
                ferrite_app::link::voice_tx_update_hw_diag(
                    fe,
                    ov,
                    ust.line_errors,
                    ust.dropped,
                    crate::hal::uart::lost_marks(crate::report::UART_CPS),
                    crate::chan::CABLE_STALLS.load(Relaxed),
                );
                ports.poll(&mut app, store, &dev, &live, now_ms(), &mut Out(&TERM_OUT, cable_free), &mut Out(&BT_OUT, true));
                // Stamp sub-second `CLOCK 0x63` anchor immediately on receipt (zero 1 Hz `GpsUi::poll` lag!).
                if let Some(u) = app.take_clock_link_set() {
                    crate::tasks::gps::set_link_utc(u);
                }
            }
            if fed
                && cable_free
                && crate::hal::uart::rx_count(crate::report::UART_CPS) > 0
                && TERM_IN.room() > 0
                && ports.ready_for(Port::Cable)
            {
                crate::chan::CABLE_SPACE.signal(());
            }
            // Bounded fast-ingress loop during USB polar voice streaming: lets Link refill TERM_IN
            // (preserving strict SPSC ownership) and completes straddling frames without running a full
            // UI/render/housekeeping pass per fragment. Caps turns & wall time, yields on keys or backpressure.
            let mut fast_turns = 0u8;
            let fast_t0 = now_ms();
            while fast_turns < 4
                && now_ms().wrapping_sub(fast_t0) < 2
                && crate::chan::VOICE_TX_STREAMING.load(Relaxed)
                && cable_free
                && INPUT.is_empty()
                && ports.ready_for(Port::Cable)
                && (TERM_IN.count() > 0 || crate::hal::uart::rx_count(crate::report::UART_CPS) > 0)
            {
                fast_turns += 1;
                if crate::hal::uart::rx_count(crate::report::UART_CPS) > 0 && TERM_IN.room() > 0 {
                    crate::chan::CABLE_SPACE.signal(());
                    embassy_futures::yield_now().await;
                }
                let got_more = step_ports_in(ports, &mut app, store, dev, live, bt_busy);
                if got_more || ports.busy() {
                    ports.poll(&mut app, store, &dev, &live, now_ms(), &mut Out(&TERM_OUT, cable_free), &mut Out(&BT_OUT, true));
                } else {
                    break;
                }
            }
            if cable_free {
                crate::hal::uart::tx_ring(crate::report::UART_CPS, &TERM_OUT); // decision 290: the interrupt sends it
            }
            // LINK-13.4, LINK-13.5: receive audio only while the cable's session listens; its blocks to the cable.
            let listen = ports.audio_wanted(now_ms());
            if listen != listening && crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Audio(listen)).is_ok() {
                listening = listen;
            }
            dev.restart = [crate::restart::RESTARTED.load(Relaxed), crate::restart::IN_A_ROW.load(Relaxed)]; // SAFE-8.2
            dev.hung_at = crate::restart::hung_at(); // SAFE-8.4
            dev.hung_band = crate::restart::HUNG_BAND.load(Relaxed); // #559
            // Decision 290: the DSP task frames and sends the audio itself; here only its counters, for the readback.
            {
                use crate::tasks::dsp::{AUDIO_CLIPS, AUDIO_DROPS, AUDIO_GAIN, AUDIO_MADE, AUDIO_PEAK, AUDIO_WAITS};
                dev.audio = [AUDIO_MADE.load(Relaxed), AUDIO_DROPS.load(Relaxed), AUDIO_WAITS.load(Relaxed), AUDIO_CLIPS.load(Relaxed), AUDIO_PEAK.load(Relaxed), AUDIO_GAIN.load(Relaxed)];
                use crate::tasks::dsp::{CAPTURE_RESTARTS, DROPPED, FRAMES, FX25_FAILED, MISSED, NOISE};
                // APRS-56.1's counts in every build; APRS-56.4's stages and timings in bench builds (decision 363)
                #[cfg(not(feature = "bench"))]
                {
                    dev.decode[..5].copy_from_slice(&[FRAMES.load(Relaxed), MISSED.load(Relaxed), NOISE.load(Relaxed), FX25_FAILED.load(Relaxed), DROPPED.load(Relaxed)]);
                }
                #[cfg(feature = "bench")]
                use crate::tasks::dsp::{CAPTURES, CAPTURE_MAX_MS, CAPTURE_MS, FIRST_DATA_MS, HEARD, SQ_LAG_MS, TICK_PERIOD_MS, WAKE_MAX_US, WORK_MAX_US};
                #[cfg(feature = "bench")]
                {
                    dev.decode = [FRAMES.load(Relaxed), MISSED.load(Relaxed), NOISE.load(Relaxed), FX25_FAILED.load(Relaxed), DROPPED.load(Relaxed), CAPTURE_MS.load(Relaxed), CAPTURE_MAX_MS.load(Relaxed), CAPTURES.load(Relaxed), HEARD.load(Relaxed), crate::hal::audio::ADC_LATE.load(Relaxed), WAKE_MAX_US.load(Relaxed), WORK_MAX_US.load(Relaxed), crate::RADIO_RUN_MAX_US.load(Relaxed), crate::INPUT_RUN_MAX_US.load(Relaxed), crate::LONG_RUNS.load(Relaxed), SQ_LAG_MS.load(Relaxed), TICK_PERIOD_MS.load(Relaxed), FIRST_DATA_MS.load(Relaxed), 0]; // APRS-56, PWR-26.9.1, APRS-56.4
                }
                dev.decode[18] = CAPTURE_RESTARTS.load(Relaxed); // APRS-56.7: in every build
            }
            step_phased_iq(ports, &mut app, store, dev, live, &mut phased_port, cable_free);
            if let Some(r) = ports.take_baud() {
                LINK_BAUD.signal(r); // the Link task switches once this answer has gone (LINK-11)
            }
            if let Some(r) = ports.take_bt_baud() {
                crate::chan::BT_LINK_BAUD.signal(r); // LINK-15.1: Bluetooth's, likewise
            }
            // BACKUP-7 (decision 261): the way back to stock has the cable from here until it resets.
            if let Some(seq) = ports.take_restore() {
                send_shutdown(&mut app, &mut held).await;
                while !store.idle() {
                    Timer::after_millis(10).await;
                }
                super::restore::run(store, lcd, seq, app.settings().leds != 0); // DISP-30: LEDs per 0 7 6
            }
            if ports.take_reboot() {
                // LINK-24: the radio quiet, everything written (at most 3 s; 15 s after raw writes, whose queue
                // can hold 8 erases and the stamp: LINK-62, decision 339), the answer out, then a system reset: the
                // stock bootloader listens for the updater first, as after hwtest's `reboot`.
                send_shutdown(&mut app, &mut held).await;
                store.flush(&app);
                let t = Instant::now();
                let most = Duration::from_secs(if store.raw() { 15 } else { 3 });
                // PWR-17.1: a save already under way made the flush wait: flushed again once it is done
                while (!store.idle() || store.unsaved(&app)) && t.elapsed() < most {
                    if store.unsaved(&app) {
                        store.flush(&app);
                    }
                    Timer::after_millis(10).await;
                }
                Timer::after_millis(50).await; // the answer's bytes leave the UART
                crate::tasks::link::restart();
            }
            LINK_HELLOS.store(ports.hellos(), Relaxed);
            crate::chan::BT_HELLOS.store(ports.bt_hellos(), Relaxed);
            // KISS-6.2: no XON/XOFF into a link's frames or KISS
            LINK_ON.store(ports.binary(&app, Port::Cable, now_ms()), Relaxed);
            BT_LINK_ON.store(ports.binary(&app, Port::Bt, now_ms()), Relaxed);
            dev.bt = ports.bt_connected(&app, now_ms());
            // The RM-08's module: where it is, and its audio connected (the status bar's Bluetooth connected).
            #[cfg(feature = "bt-audio")]
            {
                let s = super::bt08::status();
                (dev.bt08, dev.bt) = (s.phase, s.audio);
                super::bt08::ui_turn(&mut app);
            }
            dev.link = ferrite_core::msg::LinkLive {
                cable: ports.link_on(Port::Cable, now_ms()),
                baud_100: (CABLE_BAUD.load(Relaxed) / 100) as u16,
                write_pct: ports.progress(),
            };
            app.cable_link = dev.link.cable; // TX-52
            crate::chan::LINK_SESSION.store(dev.link.cable, Relaxed); // SND-14: with this session's answers
            // TERM-27: the `bt` query: send once the module has power (20 ms after PB9, then the UART), collect for
            // 500 ms, answer.
            #[cfg(feature = "bench")]
            if let Some(q) = bt_q.as_mut() {
                if !q.sent && (!q.forced || q.at.elapsed() >= Duration::from_millis(150)) {
                    BT_IN.clear();
                    for &c in q.text[..q.n as usize].iter().chain(b"\r\n") {
                        BT_OUT.put(c);
                    }
                    (q.sent, q.at) = (true, Instant::now());
                } else if q.sent {
                    while let Some(c) = BT_IN.get() {
                        if (q.got as usize) < q.buf.len() {
                            q.buf[q.got as usize] = c;
                            q.got += 1;
                        }
                    }
                    if q.at.elapsed() >= Duration::from_millis(500) {
                        ports.debug_answer(ferrite_core::msg::DebugAns::Bt { data: q.buf, n: q.got });
                        bt_q = None;
                    }
                }
            }
            #[cfg(feature = "bench")]
            if let Some(a) = crate::chan::GPS_ANS.try_take() {
                ports.debug_answer(a);
            }
            if let Some(r) = ports.debug_req() {
                match r {
                    #[cfg(feature = "bench")]
                    ferrite_core::msg::DebugReq::Mem { .. } => ports.debug_answer(crate::debug::mem(r)),
                    ferrite_core::msg::DebugReq::Gga => ports.debug_answer(crate::debug::gga()),
                    #[cfg(all(feature = "line-cmds", feature = "bt-audio"))]
                    ferrite_core::msg::DebugReq::Bt08 { ask, i } => ports.debug_answer(super::bt08::answer(ask, i)),
                    #[cfg(all(not(feature = "line-cmds"), feature = "bt-audio"))]
                    ferrite_core::msg::DebugReq::Bt08 { .. } => {}
                    // TERM-36: the GPS task sends it and answers through GPS_ANS (checked again there).
                    #[cfg(feature = "bench")]
                    ferrite_core::msg::DebugReq::Gps { id, arg, quiet } => crate::chan::GPS_SEND.signal((id, arg, quiet)),
                    #[cfg(feature = "bench")]
                    ferrite_core::msg::DebugReq::Linkz => ports.debug_answer(ferrite_core::msg::DebugAns::Linkz(linkz_bench())),
                    #[cfg(feature = "bench")]
                    ferrite_core::msg::DebugReq::BtStat { baud, pace } => {
                        if baud != 0 {
                            crate::chan::BT_RATE.store(baud, Relaxed); // the Link task restarts USART1 at it
                        }
                        let fast = crate::hal::uart::rate(crate::report::UART_BT) >= ferrite_core::link::BT_FAST;
                        let slot = if fast { &crate::chan::BT_PACE_FAST } else { &crate::chan::BT_PACE }; // LINK-36.1
                        if let Some(p) = pace {
                            slot.store(p.pack(), Relaxed); // LINK-36: the Link task's next turn
                        }
                        let st = crate::hal::uart::stats(crate::report::UART_BT);
                        let (framing, overrun) = crate::hal::uart::errors(crate::report::UART_BT);
                        let rate = if baud != 0 { baud } else { crate::hal::uart::rate(crate::report::UART_BT) };
                        let on = crate::board::BT_PWR.out_level();
                        ports.debug_answer(ferrite_core::msg::DebugAns::BtStat(ferrite_core::msg::BtStats {
                            rx: st.rx_bytes,
                            tx: st.tx_bytes,
                            framing,
                            overrun,
                            dropped: st.dropped,
                            baud: rate,
                            on,
                            pace: ferrite_core::link::BtPace::unpack(slot.load(Relaxed)),
                        }));
                    }
                    #[cfg(feature = "bench")]
                    ferrite_core::msg::DebugReq::Lcd(set) => {
                        let mut new = lcdb.apply(set); // `sleep` goes through DISP-27's panel sleep below
                        if set == ferrite_core::msg::LcdSet::Bus && !panel_asleep {
                            // The panel bus speed: the boot's timed fill again, at the clock draws run at now.
                            let c0 = crate::hal::time::cycles();
                            lcd.0.fill(0, 0, W as u16, H as u16, BG);
                            let mhz = crate::hal::clock::mhz();
                            new.bus = Some((crate::hal::time::cycles().wrapping_sub(c0) / mhz, mhz as u16));
                            app.redraw_all();
                        }
                        if new.idle != lcdb.idle {
                            lcd.0.idle(new.idle);
                        }
                        if new.partial != lcdb.partial {
                            lcd.0.partial(new.partial.then_some(ferrite_core::msg::LCD_PARTIAL));
                        }
                        if (new.hz, new.dither) != (lcdb.hz, lcdb.dither) {
                            // DISP-23.1 on the fly: the screen light's PWM frequency and dither.
                            use ferrite_core::screenpwm::{DITHER_TENTHS, SCREEN_HZ};
                            backlight::tune(new.hz.map_or(SCREEN_HZ, u32::from), new.dither.unwrap_or(DITHER_TENTHS));
                        }
                        (new.dithering, new.dither_hw) = backlight::dithering();
                        new.light = backlight::level();
                        lcdb = new;
                        ports.debug_answer(ferrite_core::msg::DebugAns::Lcd(lcdb));
                    }
                    #[cfg(feature = "bench")]
                    ferrite_core::msg::DebugReq::Bt { text, n } => {
                        let forced = !app.settings().bt;
                        bt_q = Some(BtQuery { text, n, forced, sent: false, at: Instant::now(), buf: [0; 48], got: 0 });
                    }
                    #[cfg(feature = "bench")]
                    _ if DEBUG_REQ.try_send(r).is_err() => ports.debug_answer(ferrite_core::msg::DebugAns::Refused("the Radio task is busy")),
                    #[cfg(feature = "bench")]
                    _ => {}
                }
                TERM_WAKE.signal(()); // print the answer, or wait for it, on the next turn
            }
        }
        sec!(1); // link poll
        // APRS + SAME/DTMF/POCSAG decoders evicted on Hiram ARM builds to free ~80 KB flash.
        app.rfi_tick(&live);
        sec!(2); // aprs, decode
        // PWR-26.1: a key just in raises the clock here, before its commands go: its beep, started by the Radio task
        // at once, holds any switch until it ends (PWR-26.4), so the governor below found audio busy and the key's
        // redraw ran at 24 MHz (HF mode's open about 800 ms on black, Nov 4, 2026). Not in Fixed (always the
        // build's speed) and not while audio already runs.
        if crate::hal::clock::is_low()
            && crate::hal::clock::AUDIO_RAISES.load(Relaxed) // Dynamic, out of Low Power Mode
            && now_ms().wrapping_sub(app.last_input()) < KEY_RAISE_MS
            && !crate::hal::audio::busy()
            && crate::hal::clock::set_tree(crate::hal::clock::NORMAL)
        {
            clock_high_at = now_ms();
        }
        // MODE-6: never waiting on the Radio task: what its channel has no room for waits in the App's queue (and
        // `held`), in order, and goes on the next turn (every 10 ms meanwhile).
        to_radio(&mut app, &mut held);
        // Channel writes (save as channel, the channel editor, the browser) and the settings and slots (2 s after
        // their last change) queue for the Storage task.
        drain_writes(&mut app, store);
        if house {
            store.autosave(now_ms(), &app); // PWR-26.15: its 2 s delay doesn't need more
        }
        // PWR-17: the power switch off (PE0 high, twice 50 ms apart): "Saving...", the radio off, the pending
        // writes, then the power hold released; if the switch is back on by then, a reset, as stock does.
        // Auto power off (0 7 8) runs out like the switch going off.
        let auto_off = app.take_power_off();
        if POWER_SW.read() || auto_off {
            if !auto_off {
                Timer::after_millis(50).await;
            }
            if auto_off || POWER_SW.read() {
                // TX-33, PWR-17: each step in the cable log with the time (ms since boot; the Radio task's
                // "shutdown" lines carry the same clock), so the order and the 3 s can be judged off the radio.
                power_log(if auto_off { "auto off" } else { "switch off" });
                app.power_off();
                app.render(lcd, &live, &dev, store);
                send_shutdown(&mut app, &mut held).await;
                power_log("radio told");
                // TX-33: power is released only after the safe state; the Radio task clears its keyed flag when
                // its unkey is done (at most 1 s: the unkey wait is far shorter).
                let t = Instant::now();
                if crate::chan::RF_STATE.load(Relaxed) & crate::chan::RF_BUSY_KEYED != 0 {
                    while crate::chan::RF_STATE.load(Relaxed) & crate::chan::RF_BUSY_KEYED != 0 && t.elapsed() < Duration::from_secs(1) {
                        Timer::after_millis(5).await;
                    }
                    power_log("radio unkeyed");
                }
                // Everything queued, then the settings, written before the power goes (at most 3 s).
                store.flush(&app);
                power_log("saving");
                let t = Instant::now();
                // PWR-17.1: a save already under way refused the flush (the settings changed since, in the last
                // seconds before the switch went off): flushed again once it is done, within the same 3 s
                while (!store.idle() || store.unsaved(&app)) && t.elapsed() < Duration::from_secs(3) {
                    if store.unsaved(&app) {
                        store.flush(&app);
                    }
                    Timer::after_millis(10).await;
                }
                power_log(if store.idle() && !store.unsaved(&app) { "saved" } else { "save cut at 3 s" });
                power_log("off");
                if bringup::ON.load(Relaxed) {
                    Timer::after_millis(20).await; // the last lines out on the cable before the power goes
                }
                POWER_HOLD.write(false);
                Timer::after_millis(500).await;
                if auto_off && !POWER_SW.read() {
                    // Still powered: the switch is on, and only it cuts the power. Standby until a key: the
                    // chips are off (Shutdown above), the screen, keypad light and LEDs too; then start again.
                    backlight::set(0);
                    backlight::keypad(0);
                    LED_RED.write(!LED_ACTIVE_HIGH);
                    LED_GREEN.write(!LED_ACTIVE_HIGH);
                    while !matches!(INPUT.receive().await, Input::Key(keypad::Event::Press(_))) && !POWER_SW.read() {}
                }
                cortex_m::peripheral::SCB::sys_reset();
            }
        }
        sec!(3); // radio cmds, store
        if house {
            gps.step(&mut app, store, dev); // PWR-26.15: fixes come once a second
        }
        if store.idle() && !cfg!(feature = "bringup")
            && app.rad950_host().is_some_and(|h| h.profile_dirty || h.pending_save.is_some())
        {
            own_frame(rad950_flash_step(&mut app, store, &mut rad950_journal)).await;
        }
        rad950_sync_step(&mut app, store, &mut rad950_dec_on);
        rtcw_step(&mut app, &mut rtcw_dec_on);
        sec!(4); // gps
        ui_mark(ferrite_core::hangmark::ui::DRAW_PANEL); // SAFE-8.4 (#559): the draw section by part
        // LINK-38: a redraw for live changes alone at most every FRAME_MIN_MS. During a scan the Radio task reports
        // every step and each scan page redraw is ~14 KB (12-17 ms): back to back they left the Link task (same
        // executor) a turn only between draws, too little to answer the link or carry the cable log. Keys and the
        // knob still draw at once.
        // DISP-27: the panel sleeps (display off, sleep in) while the screen is dark, and isn't drawn; it wakes
        // (sleep out, its 120 ms, display on, a whole redraw) before the backlight comes back. The bench's
        // `lcd sleep` (TERM-40) asks the same.
        #[cfg(feature = "bench")]
        let want_sleep = app.backlight_duty() == 0 || lcdb.sleep;
        #[cfg(not(feature = "bench"))]
        let want_sleep = app.backlight_duty() == 0;
        if want_sleep != panel_asleep {
            // The panel needs 120 ms between sleep in and sleep out, either way.
            let gap = now_ms().wrapping_sub(panel_at);
            if gap < PANEL_SLEEP_MS {
                Timer::after_millis((PANEL_SLEEP_MS - gap) as u64).await;
            }
            if want_sleep {
                lcd.0.on(false);
                lcd.0.sleep(true);
            } else {
                lcd.0.sleep(false);
                Timer::after_millis(PANEL_SLEEP_MS as u64).await;
                crate::display::modes(&mut lcd.0); // DISP-32: lost while dark (#182), set again before anything shows
                lcd.0.on(true);
                app.redraw_all();
                urgent = true;
            }
            (panel_asleep, panel_at) = (want_sleep, now_ms());
            modes_at = panel_at;
            crate::chan::SCREEN_DARK.store(want_sleep, Relaxed); // PWR-26.17
        } else if !panel_asleep && now_ms().wrapping_sub(modes_at) >= PANEL_MODES_MS {
            // DISP-32 (#182: every colour inverted after hours with the APRS tracker on, until a restart): the
            // panel's mode registers again now and then while it is awake. Six bytes, a few microseconds.
            // DISP-32.1: sleep out and display on with them, so a panel that reset itself (black until a power
            // cycle, Dec 1, 2026) wakes again; both change nothing on a panel that is awake. The ST7789 takes no
            // command for 5 ms after sleep out.
            lcd.0.sleep(false);
            Timer::after_millis(PANEL_SLPOUT_MS).await;
            crate::display::modes(&mut lcd.0);
            lcd.0.on(true);
            modes_at = now_ms();
            panel_at = modes_at; // a sleep in waits 120 ms after a sleep out, as after a wake
        }
        ui_mark(ferrite_core::hangmark::ui::DRAW_CLOCK);
        // PWR-24.9, PWR-26: the MCU clock. In Low Power Mode 24 MHz after LPM_CLOCK_MS (and the boost after
        // input, PWR-24.10; transmit stays at 24 MHz); otherwise the governor: 24 MHz at rest, the build's speed
        // while anything needs it (the App's reasons, a live link, audio) and a second after (PWR-26.3); Fixed
        // (0 9 9 3) the build's speed always. Never while audio runs (PWR-26.4). Here, in thread mode between
        // awaits, nothing is mid-transfer (hal::clock::set_low). Before the draw, so a redraw after a key is at
        // full speed.
        let now = now_ms();
        lpm_since = if app.low_power() { Some(lpm_since.unwrap_or(now)) } else { None };
        let since_input = now.wrapping_sub(app.last_input());
        // RAD950, RTCW, and RTSSB run real-time HF DSP + waterfalls; never throttle to 24 MHz while open.
        let hf_dsp_on = app.rad950_open() || app.rtcw_open() || app.rtssb_open();
        let lpm_wait = if hf_dsp_on {
            None
        } else {
            lpm_since.map(|t| ferrite_core::clocktree::lpm_low_in(now.wrapping_sub(t), since_input, panel_asleep, LPM_CLOCK_MS, LPM_BOOST_MS))
        };
        let fixed = app.settings().mcu_fixed;
        let audio = crate::hal::audio::busy();
        let mut why = app.clock_reasons(&live, now);
        if ports.live(&app, now) {
            why |= ferrite_core::clocktree::why::LINK;
        }
        if audio || hf_dsp_on || phased_port.is_some() || crate::hal::clock::AUDIO_WAITING.load(Relaxed) != 0 {
            why |= ferrite_core::clocktree::why::AUDIO;
        }
        // PWR-26.1: the panel just woke (a key, or a signal with 0 7 4 4's wake on receive): its whole redraw at full
        // speed (at 24 MHz it took 880 ms on black, Nov 4, 2026)
        if !panel_asleep && now_ms().wrapping_sub(panel_at) < WAKE_FAST_MS {
            why |= ferrite_core::clocktree::why::INPUT;
        }
        // Ferrite XL: a new screen (a timeout, a signal's screen): its whole redraw at full speed, as a key's
        if ferrite_ui::fonts::LARGE && core::mem::discriminant(&app.screen()) != drawn_screen {
            why |= ferrite_core::clocktree::why::INPUT;
        }
        // SAFE-8.4 (#559): a redraw at 24 MHz over half a second raises the clock for the next ones
        if slow_at.is_some_and(|t| ferrite_core::clocktree::slow_holds(now.wrapping_sub(t))) {
            why |= ferrite_core::clocktree::why::SLOW;
        }
        if why != 0 {
            clock_high_at = now;
        }
        crate::hal::clock::AUDIO_RAISES.store(!fixed && lpm_wait.is_none(), Relaxed);
        let target = ferrite_core::clocktree::clock_target(fixed, lpm_wait, why, clock_high_at, now, audio);
        // PWR-26.8: satellite passes & real-time Polar EER OLA-128 SSB (RTSSB / USB voice TX) run at 240 MHz
        // (APBs at /4 so every timer, UART, ADC, and DAC runs identically to 120 MHz while giving 2x DSP margin).
        let polar_voice_top = app.rtssb_open()
            || ferrite_app::link::voice_tx_armed_idle()
            || ferrite_app::link::voice_tx_is_pending_start()
            || ferrite_app::link::voice_tx_consuming()
            || crate::chan::VOICE_TX_STREAMING.load(Relaxed);
        let top = ferrite_core::clocktree::top_wanted(fixed, lpm_wait, why, audio)
            || (!fixed && lpm_wait.is_none() && !audio && polar_voice_top);
        if let Some(low) = target {
            // The RM-08, a mobile on a fixed supply: never the 24 MHz step, its build speed (240 MHz) always (the user, Dec 7, 2026:
            // "48 and up"; a home redraw took 36 ms at 24 MHz, 6 ms at 120, and the first key after idle met it)
            let low = low && !ferrite_core::model::FIXED_SUPPLY;
            use crate::hal::clock::{LOW, NORMAL, TOP};
            let switched = crate::hal::clock::set_tree(if low { LOW } else if top { TOP } else { NORMAL });
            // SAFE-8.5 (#559): a switch put off by a port that didn't finish sending: noted (tried again later)
            let timeouts = crate::hal::clock::FLUSH_TIMEOUTS.load(Relaxed);
            if timeouts != flush_timeouts {
                flush_timeouts = timeouts;
                if bringup::ON.load(Relaxed) {
                    bringup::linef(|b| {
                        let _ = ufmt::uwrite!(b, "clock: switch put off, a port still sending ({} so far)", timeouts);
                    });
                }
            }
            if switched {
                // SELF-9.3: a stay at 24 MHz ended (or began)
                if !crate::hal::clock::is_low() {
                    low_us += speed_at.elapsed().as_micros();
                }
                speed_at = Instant::now();
            }
            if switched && bringup::ON.load(Relaxed) {
                log_clock_switch(why);
            }
        }
        // PWR-26.6: for System and the readback.
        dev.mcu = ferrite_core::msg::McuClock {
            mhz: crate::hal::clock::mhz() as u16,
            switches: crate::hal::clock::SWITCHES.load(Relaxed),
            held_us: crate::hal::clock::MAX_SWITCH_US.load(Relaxed),
            why,
            stuck: crate::hal::clock::STUCK.load(Relaxed) as u8,
        };
        let since = now_ms().wrapping_sub(last_draw);
        // TERM-40 (bench): a lower redraw cap.
        #[cfg(feature = "bench")]
        let frame_min = if lcdb.fps == 0 { FRAME_MIN_MS } else { 1000 / lcdb.fps as u32 };
        #[cfg(not(feature = "bench"))]
        let frame_min = FRAME_MIN_MS;
        // PWR-24.5: Low Power Mode redraws live changes once a second (keys and the knob still at once).
        let keys_wait = frame_min != FRAME_MIN_MS; // only the bench's cap holds keys back too (TERM-40)
        let frame_min = if app.low_power() { frame_min.max(LPM_FRAME_MS) } else { frame_min };
        // PWR-26.10: at rest (24 MHz) live changes alone redraw at most every IDLE_FRAME_MS: a level jittering by a
        // dB woke a whole-screen check 5-6 times a second, 25 ms each with nothing to send (14 % of the CPU, black,
        // Nov 4, 2026); keys and the knob raise the clock and draw at once
        let frame_min = if crate::hal::clock::is_low() { frame_min.max(IDLE_FRAME_MS) } else { frame_min };
        // LINK-80: the screen mirror. A viewer's start sends the whole screen again, a strip at a time; while one
        // watches the screen is drawn even with the panel asleep (for the viewer alone: the wake redraws the panel
        // whole), so a start on a dark radio shows its screen too (Dec 9, 2026: only the SYNC came).
        #[cfg(feature = "screen-mirror")]
        let mirror = lcd.1.pass(crate::tasks::link::mirror_take_repaint());
        #[cfg(feature = "screen-mirror")]
        let asleep = panel_asleep && !mirror.live;
        #[cfg(not(feature = "screen-mirror"))]
        let asleep = panel_asleep;
        let draw = !asleep && (urgent && !keys_wait || since >= frame_min);
        // a strip for the viewer follows a draw in the same pass, so the panel shows the App's state before the
        // strip's whole redraw (for the viewer alone) marks everything drawn
        #[cfg(feature = "screen-mirror")]
        let draw = {
            const HOLD_MS: u32 = 100;
            let hold = draw && mirror.hold && now_ms().wrapping_sub(*mirror_hold_at.get_or_insert(now_ms())) < HOLD_MS;
            if !hold {
                mirror_hold_at = None;
            }
            draw && !hold || mirror.strip
        };
        let (c0, b0, i0) = (crate::hal::time::cycles(), crate::bus::LCD_BYTES.load(Relaxed), crate::IRQ_CYCLES.load(Relaxed));
        ferrite_ui::prof::take(); // bench builds: this draw's profile alone
        ui_mark(ferrite_core::hangmark::ui::DRAW_RENDER);
        if draw {
            crate::restart::mark_band(0); // #559: its bands counted from here (`band_done`)
            let (r0, low) = (now_ms(), crate::hal::clock::is_low());
            app.render(lcd, &live, &dev, store);
            (last_draw, urgent) = (now_ms(), false);
            // bench builds: each screen's redraw times, for the terminal's `draws`
            #[cfg(feature = "bench")]
            ferrite_ui::prof::draw_note(app.screen().name(), core::mem::discriminant(&app.screen()) != drawn_screen,
                crate::hal::time::cycles().wrapping_sub(c0) / crate::hal::clock::mhz());
            drawn_screen = core::mem::discriminant(&app.screen());
            // SAFE-8.4 (#559): a slow redraw at 24 MHz
            if ferrite_core::clocktree::slow_draw(low, last_draw.wrapping_sub(r0)) {
                slow_at = Some(last_draw);
            }
            #[cfg(feature = "bench")]
            if let Some(at) = sq_at.take() {
                bringup::linef(|b| {
                    let _ = ufmt::uwrite!(b, "squelch to screen {} ms, at {} MHz", now_ms().wrapping_sub(at), crate::hal::clock::mhz());
                });
            }
        }
        sec!(5); // clock, draw
        // SQL-18.3: who decides the squelch (0 9 5), for the Radio task's tick.
        ferrite_core::softsq::set_chip_decides(!app.settings().sq_soft);
        ferrite_core::watch::set_aprs_first(app.settings().aprs_share == 0); // WATCH-17.3
        // Cable log turned on or off in the menu (0 9 9 4; the bring-up build ignores it: always on).
        if !cfg!(feature = "bringup") && app.settings().cable_log != cable_log {
            cable_log = app.settings().cable_log;
            bringup::ON.store(cable_log, Relaxed);
        }
        if bringup::ON.load(Relaxed) {
            log_draw_slow(&app, c0, b0, i0);
        }
        // The lights (decision 63): screen and keypad, and the LEDs with their next change.
        #[cfg(not(feature = "bench"))]
        let (bl, keys) = (app.backlight_duty(), app.keypad_duty());
        // TERM-40 (bench): a fixed % over the settings', and dark while the panel sleeps.
        #[cfg(feature = "bench")]
        let (bl, keys) = (
            if panel_asleep { 0 } else { lcdb.bl.map_or(app.backlight_duty(), |p| p as u16 * 10) },
            lcdb.keys.map_or(app.keypad_duty(), |p| p as u16 * 10),
        );
        backlight::set(bl); // DISP-16, DISP-23: 0 while dark
        backlight::keypad(keys); // DISP-22: the same level, 0 while off
        let leds = app.leds(&live, &dev);
        LED_RED.write(leds.red == LED_ACTIVE_HIGH);
        LED_GREEN.write(leds.green == LED_ACTIVE_HIGH);
        let mut period = if down != 0 || ports.busy() { TICK_HELD_MS } else if asleep { TICK_DARK_MS } else { TICK_IDLE_MS };
        if !draw && !asleep {
            period = period.min(frame_min.saturating_sub(since).max(1) as u64); // the frame held back, drawn on time
        }
        if let Some(w) = app.rad950_next_wake_ms() {
            period = period.min(w as u64);
        }
        if app.rtcw_open() {
            period = period.min(2);
        } else if app.rtssb_open() {
            period = period.min(40);
        }
        if leds.next_ms != 0 {
            period = period.min(leds.next_ms as u64);
        }
        if let Some(ms @ 1..) = lpm_wait {
            period = period.min(ms as u64); // PWR-24.9: down to 24 MHz on time
        }
        if held.is_some() {
            period = period.min(10); // MODE-6: commands waiting for room on the Radio task's channel
        }
        if app.sat_busy() {
            period = period.min(1); // SAT-6: the next slice of the prediction at once
        }
        // Bounded cable drain rescheduling: if bytes remain in TERM_IN after polling a frame and the
        // cable port can advance (`ready_for`), reschedule promptly (with a bounded burst quota while
        // keeping `yield_now` and `wait_ui_event` priority for keys, live state, alerts and aborts).
        // If blocked by backpressure (store busy or output full), count the stall and use a bounded
        // 5 ms timed wake rather than spinning or sleeping 250-1000 ms.
        let cable_waiting = !bringup::ON.load(Relaxed) && TERM_IN.count() > 0;
        let cable_backlog = !bringup::ON.load(Relaxed)
            && (TERM_IN.count() > 0 || crate::hal::uart::rx_count(crate::report::UART_CPS) > 0);
        if cable_backlog && ports.ready_for(Port::Cable) {
            if crate::hal::uart::rx_count(crate::report::UART_CPS) > 0 && TERM_IN.room() > 0 {
                crate::chan::CABLE_SPACE.signal(());
            }
            if cable_burst < 8 {
                cable_burst += 1;
                period = 0;
            } else {
                cable_burst = 0;
                period = period.min(1);
            }
        } else if cable_waiting {
            cable_burst = 0;
            crate::chan::CABLE_STALLS.fetch_add(1, Relaxed);
            period = period.min(5);
        } else {
            cable_burst = 0;
        }
        #[cfg(feature = "bench")]
        if bt_q.is_some() {
            period = period.min(10); // a `bt` query: send and collect on time (a timer, so the link task runs too)
        }
        // LINK-38: one yield a pass. During a scan the Radio task publishes on every step, so `live_rx.changed()` is
        // ready at once and an await on it never gives up the CPU: the Link task (same executor) starved, the cable
        // and Bluetooth stopped answering and the cable log stopped, until the scan ended (Oct 20, 2026).
        sec!(6); // lights, period
        #[cfg(feature = "bench")]
        let _ = sec_c;
        #[cfg(feature = "bench")]
        UI_CYCLES.fetch_add(crate::hal::time::cycles().wrapping_sub(pass_c0), Relaxed);
        ui_mark(ferrite_core::hangmark::ui::WAIT);
        embassy_futures::yield_now().await;
        // SBAR-23: the alerts' arm waits for one to be there, and the alert (~3 KB) is taken in its handler: carried
        // in this select's result it sized a temporary in the UI task's frame for every pass.
        // KEY-25: input first. The select returns the first ready arm, and the Radio task republishes the snapshot
        // on every tick its values change (satellite mode's downlink level: every 10 ms), so with the snapshot first
        // a UI pass longer than a tick never reached the keys: they waited for a quiet tick, then a press and its
        // release came together, a hold read as a short press (hold MENU opened the pass, not the options) and
        // arrows lagged and jumped (black, Nov 1, 2026). Keys are few; the snapshot is read on the next pass.
        // PWR-26.15: a snapshot where only the levels moved (nothing open, scanning or keyed) is kept, not a pass:
        // the levels draw on the next timed pass. Before, RSSI jitter woke 3-4 passes a second at rest.
        let deadline = Instant::now() + Duration::from_millis(period);
        let woke = own_frame(wait_ui_event(deadline, &mut live_rx, live)).await;
        ui_mark(ferrite_core::hangmark::ui::INPUT);
        #[cfg(feature = "bench")]
        WAKES[match woke { UiWake::Input(_) => 0, UiWake::Live => 1, UiWake::Tick => 2, UiWake::Alert => 3 }].fetch_add(1, Relaxed);
        handle_ui_wake(woke, &mut app, store, &mut down, &mut urgent);
        // PWR-26.11: a squelch opening or closing on any slot draws at once; at rest still at 24 MHz (receiving is
        // common, the speed costs battery): before, it waited for PWR-26.10's 250 ms cap, so RX showed late.
        let m = live.slots.iter().enumerate().fold(0u8, |m, (i, s)| m | (s.squelch_open as u8) << i);
        if m != sq_was {
            sq_was = m;
            urgent = true;
            #[cfg(feature = "bench")]
            sq_at.get_or_insert(now_ms());
        }
        #[cfg(feature = "bench")]
        let tc = crate::hal::time::cycles();
        ui_mark(ferrite_core::hangmark::ui::TICK);
        app.tick(now_ms(), &live, store); #[cfg(feature = "usb-audio")] crate::tasks::link::link_pass(app.head_audio(live.tx.keyed), app.speaker_off()); // LINK-13.2, LINK-82
        #[cfg(feature = "bench")]
        PASS[7].fetch_add(crate::hal::time::cycles().wrapping_sub(tc), Relaxed);
        // SAT-6: satellite passes predicted in time slices of SAT_SLICE_US between keys and redraws (CPU-bound, not
        // one small slice a tick); the cable log's speed line when it ends.
        if app.sat_busy() {
            ui_mark(ferrite_core::hangmark::ui::SAT);
            let (c0, mhz) = (crate::hal::time::cycles(), crate::hal::clock::mhz());
            let at = predict_at.get_or_insert((now_ms(), 0));
            let busy = app.sat_work(&mut || crate::hal::time::cycles().wrapping_sub(c0) < SAT_SLICE_US * mhz);
            at.1 += (crate::hal::time::cycles().wrapping_sub(c0) / mhz) as u64;
            if !busy {
                sat_log(&app, now_ms().wrapping_sub(at.0), at.1);
                predict_at = None;
                // The finished list drawn now: a last slice within FRAME_MIN_MS of a draw had no draw of its own, and
                // with nothing else to wake it the screen kept the half-filled list until a key (black, Nov 3, 2026).
                urgent = true;
            }
        } else if let Some(at) = predict_at.take() {
            sat_log(&app, now_ms().wrapping_sub(at.0), at.1);
        }
        log_xb(&mut app);
    }
}

/// SAT-6: the slice of each UI pass given to satellite pass prediction while it runs (a key waits at most this
/// long, plus a redraw).
const SAT_SLICE_US: u32 = 8_000;

/// SAT-6: the prediction's speed in the cable log: satellites, propagations, the time it took and the time it ran
/// (the on-radio check of SAT-6's estimate).
#[inline(never)]
fn sat_log(app: &ferrite_app::App, ms: u32, busy_us: u64) {
    let (sats, props) = app.sat_stats();
    let each = if props == 0 { 0 } else { (busy_us * 10 / props as u64) as u32 };
    bringup::linef(|b| {
        let _ = ufmt::uwrite!(b, "sat: {} satellites predicted, {} propagations in {} ms ({} ms working, {}.{} us each, {} MHz)",
            sats, props, ms, (busy_us / 1000) as u32, each / 10, each % 10, crate::hal::clock::mhz());
    });
}

/// Bring-up log: a key code down or up (with the key it maps to, if any), or a knob step.
#[inline(never)]
fn log_input(i: &Input) {
    bringup::linef(|b| match *i {
        Input::Key(keypad::Event::Press(c) | keypad::Event::Release(c)) => {
            let down = matches!(i, Input::Key(keypad::Event::Press(_)));
            let _ = ufmt::uwrite!(b, "key {} {}", c, if down { "down" } else { "up" });
            match keys::key(c) {
                Some(k) => {
                    let mut n = ferrite_ui::text::Buf::<16>::new();
                    ferrite_app::screens::keytest::key_name(k, &mut n);
                    b.push(b" = ");
                    b.push(n.as_bytes());
                }
                None => b.push(b" (not mapped)"),
            }
        }
        Input::Knob(d) => {
            let _ = ufmt::uwrite!(b, "knob {}", d);
        }
        Input::Key(_) => b.push(b"key event"),
    });
}

/// Bring-up log: the receivers' snapshot, a line per slot.
#[inline(never)]
fn log_live(l: &LiveAll) {
    for (i, s) in l.slots.iter().enumerate() {
        bringup::linef(|b| {
            let f = s.freq % 100_000;
            let _ = ufmt::uwrite!(b, "{} rx {}.", ["A", "B", "C"][i], s.freq / 100_000);
            for d in [10_000, 1_000, 100, 10, 1] {
                b.push(&[b'0' + (f / d % 10) as u8]); // five decimals, zeros kept: 146.05200
            }
            let _ = ufmt::uwrite!(b, " MHz  rssi {} dBm  squelch {}", s.rssi, if s.squelch_open { "open" } else { "closed" });
            if s.scanning {
                let _ = ufmt::uwrite!(b, "  scanning, {} hits", s.hits);
            }
            if i == 0 {
                b.push(b"  chips ");
                bringup::hex(b, l.chips as u32);
                if l.rx_asleep {
                    b.push(b"  asleep");
                }
            }
        });
    }
}

/// A front-panel key pressed (BOOT-14, the bring-up key test): a PTT held at power on is not one (SAFE-14: it is
/// ignored until released, and never opens the key test or skips the owner card).
fn front_key(i: &Input) -> bool {
    matches!(i, Input::Key(keypad::Event::Press(c)) if !matches!(keys::key(*c), Some(keys::Key::Ptt(_))))
}

/// Bring-up log: what the boot found.
fn boot_report(flash: Option<(u32, u32)>, checks: &[Check], key_seen: bool) {
    bringup::linef(|b| {
        if cfg!(feature = "bringup") {
            let _ = ufmt::uwrite!(b, "Ferrite {} bring-up build: nothing is written to the SPI flash", VERSION);
        } else {
            let _ = ufmt::uwrite!(b, "Ferrite {} {}", VERSION, ferrite_core::build());
            if !ferrite_core::OFFICIAL {
                b.push(b" (unofficial build)"); // SELF-5.1
            }
        }
    });
    if cfg!(all(feature = "tx", feature = "bench")) {
        bringup::line(b"TX BENCH: Dry TX on at power-on"); // TX-48.1; bench.py --flash looks for it in the image
    }
    bringup::linef(|b| {
        b.push(b"MCU idcode ");
        bringup::hex(b, crate::hal::sys::idcode());
        b.push(b" (expected ");
        bringup::hex(b, chipid::EXPECTED_PID);
        b.push(b")");
    });
    bringup::linef(|b| match flash {
        Some((id, size)) => {
            b.push(b"SPI flash JEDEC ");
            bringup::hex(b, id);
            let _ = ufmt::uwrite!(b, ", {} KB", size / 1024);
        }
        None => b.push(b"SPI flash: no answer"),
    });
    for c in checks {
        bringup::linef(|b| {
            b.push(c.label.as_bytes());
            b.push(match c.state {
                State::Ok => b": ok",
                State::Fail => b": FAILED",
                State::Off => b": not tested at boot",
                State::Pending => b": no report",
            });
        });
    }
    bringup::line(match (key_seen, cfg!(feature = "bringup")) {
        (true, true) => b"key at boot: opening the key test (hold BACK leaves)",
        (true, false) => b"key at boot",
        (false, _) => b"no key at boot",
    });
    bringup::line(b"keys, knob and receiver follow; send any byte for the terminal");
}

/// HF-18: the SSB patch the flasher bundled after the image (`--ssb-from`, tools/ssbpatch.py): its header and the
/// patch, at the first 1 KB boundary after the image's last bytes (the end of `.data`'s load image, or a boundary
/// just below it when the image ends in erased bytes).
fn ssb_bundle() -> Option<(ferrite_core::ssb::Patch, &'static [u8])> {
    extern "C" {
        static __sidata: u32;
        static __sdata: u32;
        static __edata: u32;
    }
    // Linker symbols: only their addresses are used.
    let end = core::ptr::addr_of!(__sidata) as u32 + (core::ptr::addr_of!(__edata) as u32 - core::ptr::addr_of!(__sdata) as u32);
    let top = end.div_ceil(1024) * 1024;
    for at in (0..8).map(|k| top + 4096 - 1024 * k) {
        let h = crate::hal::sys::mcu_flash(at, ferrite_core::ssb::HEADER as u32)?;
        if let Some(p) = ferrite_core::ssb::bundle(h.try_into().ok()?) {
            return Some((p, crate::hal::sys::mcu_flash(at + ferrite_core::ssb::HEADER as u32, p.len)?));
        }
    }
    None
}

/// LINK-51 (`bt linkz`): the link codec over the sample frames, timed with the cycle counter: the radio-to-PC
/// direction (encode here, decode there) and the PC-to-radio one, each in one session.
#[cfg(feature = "bench")]
#[inline(never)]
fn linkz_bench() -> [u32; 11] {
    use ferrite_core::linkz::{LzDec, LzEnc, DOWN, UP};
    use ferrite_core::linkz_data::SAMPLES;
    let mut v = [0u32; 11];
    v[0] = crate::hal::clock::mhz();
    v[1] = SAMPLES.iter().map(|s| s.len() as u32).sum();
    let (mut b, mut back) = ([0u8; 600], [0u8; 600]);
    {
        let (mut e, mut d) = (LzEnc::<DOWN>::new(), LzDec::<DOWN>::new());
        for s in SAMPLES {
            let c0 = crate::hal::time::cycles();
            let n = e.encode(s, &mut b).unwrap_or(0);
            let c1 = crate::hal::time::cycles();
            let _ = d.decode(&b[..n], &mut back);
            let c2 = crate::hal::time::cycles();
            (v[2], v[3], v[4]) = (v[2] + n as u32, v[3] + c1.wrapping_sub(c0), v[4] + c2.wrapping_sub(c1));
        }
    }
    let (mut e, mut d) = (LzEnc::<UP>::new(), LzDec::<UP>::new());
    for s in SAMPLES {
        let c0 = crate::hal::time::cycles();
        let n = e.encode(s, &mut b).unwrap_or(0);
        let c1 = crate::hal::time::cycles();
        let _ = d.decode(&b[..n], &mut back);
        let c2 = crate::hal::time::cycles();
        (v[5], v[6], v[7]) = (v[5] + n as u32, v[6] + c1.wrapping_sub(c0), v[7] + c2.wrapping_sub(c1));
    }
    v
}

/// Static storage for `App` (initialized once at boot out-of-line so `App::new`'s return temporary
/// does not inflate `ui::task`'s steady-state stack frame).
#[inline(never)]
fn init_app(set: &'static mut ferrite_app::settings::Settings) -> &'static mut App {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut APP: MaybeUninit<App> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe { App::init_in_place(core::ptr::addr_of_mut!(APP) as *mut App, set, store::last_alert()) }
}

/// Static storage for `Ports`, `Aprs`, and `Decode` so their construction temporaries
/// do not stay in `ui::task`'s steady-state poll stack frame.
#[inline(never)]
fn init_ports() -> &'static mut Ports {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut PORTS: MaybeUninit<Ports> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe { Ports::init_in_place(core::ptr::addr_of_mut!(PORTS) as *mut Ports) }
}

#[inline(never)]
fn init_aprs() -> &'static mut super::aprs::Aprs {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut APRS: MaybeUninit<super::aprs::Aprs> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe { (*core::ptr::addr_of_mut!(APRS)).write(super::aprs::Aprs::new()) }
}

#[inline(never)]
fn init_decode() -> &'static mut super::decode::Decode {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut DECODE: MaybeUninit<super::decode::Decode> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe { (*core::ptr::addr_of_mut!(DECODE)).write(super::decode::Decode::new()) }
}

struct UiState {
    dev: Device,
    live: LiveAll,
    logged: (LiveAll, Instant),
    gps: crate::tasks::gps::GpsUi,
}

#[inline(never)]
fn init_ui_state() -> &'static mut UiState {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut STATE: MaybeUninit<UiState> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe {
        (*core::ptr::addr_of_mut!(STATE)).write(UiState {
            dev: Device { tx_built: cfg!(feature = "tx"), bench: cfg!(feature = "bench"), battery_pct: 100, ..Default::default() },
            live: LiveAll::default(),
            logged: (LiveAll::default(), Instant::now()),
            gps: crate::tasks::gps::GpsUi::new(),
        })
    }
}

/// Static storage for the RAD950 runtime host (const-initialized in static RAM, 0 B stack frame).
#[inline(never)]
fn rad950_host() -> &'static mut ferrite_app::rad950::Rad950Host {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut HOST: MaybeUninit<ferrite_app::rad950::Rad950Host> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe { ferrite_app::rad950::Rad950Host::init_in_place(core::ptr::addr_of_mut!(HOST) as *mut ferrite_app::rad950::Rad950Host) }
}

/// Static storage for the HF/VHF RFI Hunter host (zero-initialized `.bss`, 0 B `.data` flash & 0 B stack frame).
#[inline(never)]
fn rfi_host() -> &'static mut ferrite_app::rfi::RfiHost {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut HOST: MaybeUninit<ferrite_app::rfi::RfiHost> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    unsafe { ferrite_app::rfi::RfiHost::init_in_place(core::ptr::addr_of_mut!(HOST) as *mut ferrite_app::rfi::RfiHost) }
}

/// Mount `RAD950_CFG` (A/B profile) and `RAD950_LOG` (64 KiB durable contact journal) at boot.
#[inline(never)]
fn rad950_mount_flash(store: &crate::store::Store, app: &mut App) -> ferrite_store::rad950::Rad950Journal {
    use ferrite_app::rad950::{GridSource, SavedContact, Rad950Store, MEM_LOG_CAP};
    use ferrite_store::rad950::{load_cfg, Rad950Journal};
    let mut nor = store.nor();
    if let Ok(Some(cfg)) = load_cfg(&mut *nor) {
        if let Some(h) = app.rad950_host_mut() {
            h.profile.base_call = cfg.base_call;
            h.profile.call_len = cfg.call_len;
            h.profile.prefix = cfg.prefix;
            h.profile.prefix_len = cfg.prefix_len;
            h.profile.suffix = cfg.suffix;
            h.profile.use_gps_grid = cfg.use_gps_grid;
            h.profile.manual_grid = cfg.manual_grid;
            h.profile.dial_idx = cfg.dial_idx;
            h.profile.rx_corr_hz = cfg.rx_corr_hz;
            h.profile.tx_power = cfg.tx_power;
            h.profile.coop_rx = ferrite_app::rad950::CoopRxMode::from_u8(cfg.coop_rx);
            h.profile.coop_link = ferrite_app::rad950::CoopLink::from_u8(cfg.coop_link);
            h.chat.station_card.rig = cfg.card_rig;
            h.chat.station_card.ant = cfg.card_ant;
            h.chat.station_card.height_m = cfg.card_height_m;
            h.chat.station_card.amp = cfg.card_amp;
            h.chat.station_card.pwr_dbm = match cfg.tx_power {
                0 => 30,
                1 => 34,
                _ => 37,
            };
            h.rdv.band_mask = cfg.rdv_band_mask;
            h.rdv.follow_schedule = cfg.rdv_follow;
            h.profile.alert_tones = cfg.alert_tones;
            h.profile.hext_ppm_x10 = cfg.hext_ppm_x10;
            h.profile.hext_cal_valid = cfg.hext_cal_valid;
            h.profile.tx_ppm = cfg.tx_ppm;
            h.profile.rx_ppm = cfg.rx_ppm;
            h.profile.freq_cal_done = cfg.freq_cal_done;
            h.clock_cal = ferrite_app::rad950::CrystalClockCal::from_saved(cfg.hext_ppm_x10, cfg.hext_cal_valid);
            h.sync_engine_config();
        }
    }
    let journal = Rad950Journal::mount(&mut *nor).unwrap_or_default();
    if journal.count > 0 {
        let mut recent = [None; MEM_LOG_CAP];
        if let Ok(n) = journal.read_newest(&mut *nor, 0, None, &mut recent) {
            if let Some(h) = app.rad950_host_mut() {
                for rec in recent[..n].iter().rev().flatten() {
                    let src = match rec.my_grid_src {
                        1 => GridSource::Gps,
                        2 => GridSource::Manual,
                        _ => GridSource::Unset,
                    };
                    let sc = SavedContact {
                        utc_sec: rec.utc_sec,
                        dial_hz10: rec.dial_hz10,
                        peer_id: rec.peer_id,
                        my_id: rec.my_id,
                        peer_grid: rec.peer_grid,
                        my_grid: rec.my_grid,
                        rx_snr_db: rec.rx_snr_db,
                        tx_snr_db: rec.tx_snr_db,
                        my_grid_src: src,
                        slot: rec.slot,
                        seq: rec.seq,
                    };
                    let _ = h.store.save_contact(&sc);
                }
                h.store.sync_from_journal(
                    journal.count,
                    journal.field_mask,
                    journal.best_rx_snr,
                    journal.best_tx_snr,
                    journal.has_snr,
                );
                h.log_full = journal.is_full();
            }
        }
    }
    journal
}

/// Drive RAD950 DSP decoder switching, GPS sub-second UTC slot timing, RX frames, TX dispatch,
/// and durable SPI flash persistence (`RAD950_CFG` / `RAD950_LOG`).
async fn rad950_flash_step(
    app: &mut App,
    store: &crate::store::Store,
    journal: &mut ferrite_store::rad950::Rad950Journal,
) {
    // Persist profile changes and completed contacts to SPI flash whenever the store queue is idle.
    if store.idle() && !cfg!(feature = "bringup") {
        let dirty_prof = app.rad950_host_mut().and_then(|h| {
            if h.profile_dirty {
                h.profile_dirty = false;
                Some((h.profile, h.chat.station_card, h.rdv.band_mask, h.rdv.follow_schedule))
            } else {
                None
            }
        });
        if let Some((p, sc, rdv_mask, rdv_follow)) = dirty_prof {
            let mut rec = ferrite_store::rad950::Rad950CfgRecord {
                gen: 0,
                base_call: p.base_call,
                call_len: p.call_len,
                prefix: p.prefix,
                prefix_len: p.prefix_len,
                suffix: p.suffix,
                use_gps_grid: p.use_gps_grid,
                manual_grid: p.manual_grid,
                dial_idx: p.dial_idx,
                rx_corr_hz: p.rx_corr_hz,
                tx_power: p.tx_power,
                coop_rx: p.coop_rx as u8,
                coop_link: p.coop_link as u8,
                card_rig: sc.rig,
                card_ant: sc.ant,
                card_height_m: sc.height_m,
                card_amp: sc.amp,
                rdv_band_mask: rdv_mask,
                rdv_follow,
                alert_tones: p.alert_tones,
                hext_ppm_x10: p.hext_ppm_x10,
                hext_cal_valid: p.hext_cal_valid,
                tx_ppm: p.tx_ppm,
                rx_ppm: p.rx_ppm,
                freq_cal_done: p.freq_cal_done,
            };
            let mut nor = store.rad950_nor();
            let _ = ferrite_store::rad950::save_cfg(&mut nor, &mut rec).await;
        }
        let pending_c = app.rad950_host_mut().and_then(|h| h.pending_save.take());
        if let Some(c) = pending_c {
            let fc = ferrite_store::rad950::Rad950Contact {
                utc_sec: c.utc_sec,
                dial_hz10: c.dial_hz10,
                peer_id: c.peer_id,
                my_id: c.my_id,
                peer_grid: c.peer_grid,
                my_grid: c.my_grid,
                rx_snr_db: c.rx_snr_db,
                tx_snr_db: c.tx_snr_db,
                my_grid_src: match c.my_grid_src {
                    ferrite_app::rad950::GridSource::Gps => 1,
                    ferrite_app::rad950::GridSource::Manual => 2,
                    ferrite_app::rad950::GridSource::Unset => 0,
                },
                flags: 0,
                slot: c.slot,
                seq: 0,
            };
            let outcome = {
                let mut nor = store.rad950_nor();
                journal.append(&mut nor, &fc).await
            };
            if let Some(h) = app.rad950_host_mut() {
                match outcome {
                    Ok(ferrite_store::rad950::AppendOutcome::Saved(_) | ferrite_store::rad950::AppendOutcome::Duplicate) => {
                        h.saved_ack = true;
                        h.log_full = journal.is_full();
                    }
                    Ok(ferrite_store::rad950::AppendOutcome::LogFull) => {
                        h.saved_ack = false;
                        h.log_full = true;
                        h.set_notice(b"Log full - not saved");
                    }
                    Err(_) => {
                        h.saved_ack = false;
                        h.set_notice(b"Flash write failed");
                    }
                }
            }
        }
    }
}

#[inline(never)]
fn rad950_sync_step(app: &mut App, store: &crate::store::Store, dec_on: &mut bool) {
    use ferrite_core::msg::{DecoderKind, DspCmd};

    let open = app.rad950_open();
    let mode60 = app.rad950_mode60();
    let ft8_on = app.rad950_ft8_mode();
    let wspr_on = app.rad950_wspr_mode();
    let scatter_on = app.rad950_scatter_mode();
    let scatter_sub = app.rad950_scatter_sub();
    let aux_rx_mode = app.rad950_aux_rx_mode();
    let cal_on = app.rad950_tone_cal_active();
    let doppler_on = app.rad950_doppler_active();
    let (wwv_on, wwv_preset, wwv_gen) = app
        .rad950_host()
        .map_or((false, 0u8, 0u8), |h| (h.wwv_active, h.wwv_preset, h.wwv_gen));
    let dec_tag: u8 = if !open {
        0
    } else if cal_on {
        4
    } else if doppler_on {
        6u8.wrapping_add((wwv_gen & 7) << 4)
    } else if wwv_on {
        10u8.wrapping_add(wwv_preset & 7).wrapping_add((wwv_gen & 15) << 3)
    } else if let Some(am) = aux_rx_mode {
        220u8.wrapping_add(am)
    } else if scatter_on {
        200u8.wrapping_add(scatter_sub % 7)
    } else if wspr_on {
        5
    } else if ft8_on {
        3
    } else if mode60 {
        2
    } else {
        1
    };
    static LAST_DEC_TAG: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
    let mode_changed = open && *dec_on && LAST_DEC_TAG.load(Relaxed) != dec_tag;
    if open != *dec_on || mode_changed {
        if open {
            // Raise MCU clock to full speed BEFORE waking the higher-priority DSP task, even if LPM is active.
            crate::hal::clock::AUDIO_RAISES.store(!app.settings().mcu_fixed, Relaxed);
            if crate::hal::clock::is_low() && !crate::hal::audio::busy() {
                crate::hal::clock::set_tree(crate::hal::clock::NORMAL);
            }
        }
        let cmd = if open {
            DspCmd::Decoder(if cal_on || doppler_on {
                DecoderKind::ToneCal
            } else if wwv_on {
                DecoderKind::Wwv
            } else if let Some(am) = aux_rx_mode {
                match am {
                    0 => DecoderKind::Ft4,
                    1 => DecoderKind::Bpsk31,
                    2 => DecoderKind::FmHell,
                    3 => DecoderKind::Rtty,
                    _ => DecoderKind::Rad950,
                }
            } else if scatter_on {
                match scatter_sub % 7 {
                    1 => DecoderKind::ScatterIscatA,
                    2 => DecoderKind::ScatterIscatB,
                    3 => DecoderKind::ScatterJt4,
                    _ => DecoderKind::ScatterMsk,
                }
            } else if wspr_on {
                DecoderKind::Wspr
            } else if ft8_on {
                DecoderKind::Ft8
            } else if mode60 {
                DecoderKind::Rad950_60
            } else {
                DecoderKind::Rad950
            })
        } else {
            DspCmd::Decoder(DecoderKind::Off)
        };
        if crate::chan::DSP.try_send(cmd).is_ok() {
            *dec_on = open;
            LAST_DEC_TAG.store(dec_tag, Relaxed);
            if doppler_on {
                crate::chan::TONE_CAL_LIVE_DHZ.store(0, Relaxed);
            }
        }
    }
    if !open {
        return;
    }
    // Sync standalone Aux Digital TX, WSPR thermal drift, REG_40 slope, and live Ionospheric Doppler samples.
    if let Some(d) = app.rad950_take_wspr_drift() {
        crate::chan::WSPR_DRIFT_MHPM.store(d, Relaxed);
    }
    #[cfg(feature = "tx")]
    if let Some(req) = app.rad950_take_aux_tx() {
        stage_aux_dig_tx(app, req);
    }
    if let Some(h) = app.rad950_host_mut() {
        h.reg40_slope_1e4 = crate::chan::REG40_SLOPE_1E4.load(Relaxed);
        if doppler_on {
            let live_dhz = crate::chan::TONE_CAL_LIVE_DHZ.swap(0, Relaxed);
            if live_dhz != 0 {
                h.on_doppler_sample(live_dhz);
            }
        }
    }

    // Automatic BK4829 -> Si4732 leakage self-calibration handoff (`ArmDsp` -> `HfSelfCal` -> `ToneCalFinish` -> retune).
    if let Some(cal_ok) = crate::chan::HF_CAL_DONE.try_take() {
        if cal_ok {
            if let Some(h) = app.rad950_host_mut() {
                h.ft8.cal_phase = ferrite_app::ft8::SelfCalPhase::Measuring;
            }
            let _ = crate::chan::DSP.try_send(DspCmd::ToneCalFinish);
        } else if let Some(h) = app.rad950_host_mut() {
            h.on_self_cal_result(None);
        }
    }
    if let Some(cal_res) = crate::chan::TONE_CAL_DONE.try_take() {
        let mut cal_retune: Option<(ferrite_core::freq::Freq10, i16)> = None;
        if let Some(h) = app.rad950_host_mut() {
            if h.on_self_cal_result(cal_res) {
                cal_retune = Some((h.active_dial(), h.active_rx_corr_hz()));
            }
        }
        if let Some((dial, rx_corr_hz)) = cal_retune {
            let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Rad950Rx {
                dial,
                rx_corr_hz,
                on: true,
            });
        }
    }
    #[cfg(feature = "tx")]
    if cal_on && LAST_DEC_TAG.load(Relaxed) == 4 {
        if let Some(cal_freq) = app.rad950_take_self_cal_tx() {
            let region = app.settings().region;
            let extend = app.settings().extend_tx;
            let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: cal_freq, region, extend, confirmed: false });
            let _ = crate::chan::RADIO.try_send(RadioCmd::HfSelfCal { freq: cal_freq });
        }
    }

    // Drain decoded FT8 / Scatter messages from the DSP task (lock OTA FT8 slot clock only in FT8 mode!).
    let ft8_now_tick = Instant::now().as_ticks() as u32;
    while let Ok(d) = crate::chan::FT8_RX.try_receive() {
        if let Some(h) = app.rad950_host_mut() {
            if !h.scatter_mode
                && matches!(
                    h.clock_src,
                    ferrite_app::rad950::ClockSource::None | ferrite_app::rad950::ClockSource::Ota
                )
            {
                let cal = h.clock_cal;
                if h.ota_sync.on_ft8_decode(d.dt_ds, ft8_now_tick, &cal) {
                    h.set_notice(b"OTA clock locked");
                }
            }
            h.on_ft8_rx(d);
        }
    }
    // Drain decoded WSPR-2 spots from the DSP task (and lock OTA 2m slot clock if unlocked!).
    while let Ok(d) = crate::chan::WSPR_RX.try_receive() {
        if let Some(h) = app.rad950_host_mut() {
            if matches!(
                h.clock_src,
                ferrite_app::rad950::ClockSource::None | ferrite_app::rad950::ClockSource::Ota
            ) {
                let cal = h.clock_cal;
                if h.ota_sync.on_wspr_decode(d.dt_ds, ft8_now_tick, &cal) {
                    h.set_notice(b"OTA clock locked");
                }
            }
            h.on_wspr_rx(d);
        }
    }

    // Drain WWV/CHU time-sync status from the DSP task when active.
    if let Some(st) = crate::chan::WWV_STATUS.try_take() {
        let mut locked_now = false;
        let mut retune: Option<(ferrite_core::freq::Freq10, i16)> = None;
        if let Some(h) = app.rad950_host_mut() {
            if h.wwv_active {
                h.wwv_status = Some(st);
                if st.minute_locked {
                    let now_tick = Instant::now().as_ticks() as u32;
                    h.wwv_anchor_tick = now_tick.wrapping_sub((st.minute_age_ms as u32) * 2);
                    h.wwv_anchor_sec = 60_000;
                    h.wwv_active = false;
                    h.set_notice(b"WWV clock locked");
                    let d = h.active_dial();
                    retune = Some((d, h.profile.effective_rx_corr_hz(d)));
                    locked_now = true;
                }
            }
        }
        if locked_now {
            if let Some((dial, rx_corr_hz)) = retune {
                let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Rad950Rx {
                    dial,
                    rx_corr_hz,
                    on: true,
                });
            }
            app.rad950_wwv_locked();
        }
    }

    // Drain any decoded RAD950 frames from the DSP task.
    let rx_now_tick = Instant::now().as_ticks() as u32;
    let mut rx_retune: Option<(ferrite_core::freq::Freq10, i16)> = None;
    let mut incoming_chat = false;
    while let Ok(d) = crate::chan::RAD950_RX.try_receive() {
        if let Some(h) = app.rad950_host_mut() {
            if matches!(
                h.clock_src,
                ferrite_app::rad950::ClockSource::None | ferrite_app::rad950::ClockSource::Ota
            ) {
                let cal = h.clock_cal;
                if h.ota_sync.on_decode(d.time_offset_ms, rx_now_tick, &cal) {
                    h.set_notice(b"OTA clock locked");
                }
            }
            let dial_before = h.active_dial();
            let was_chat_idle = h.chat.phase == ferrite_app::rad950_chat::ChatPhase::Idle;
            h.on_rx_frame(d);
            if was_chat_idle && h.chat.phase == ferrite_app::rad950_chat::ChatPhase::IncomingInvite {
                incoming_chat = true;
            }
            let dial_after = h.active_dial();
            if dial_after != dial_before {
                rx_retune = Some((dial_after, h.profile.effective_rx_corr_hz(dial_after)));
            }
        }
    }
    if let Some((dial, rx_corr_hz)) = rx_retune {
        let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Rad950Rx {
            dial,
            rx_corr_hz,
            on: true,
        });
    }
    if incoming_chat {
        app.rad950_open_incoming_chat();
    }
    if let Some(wf_col) = crate::chan::RAD950_WF.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            if !h.tx_in_flight {
                let slot_edge = h.utc_sec != 0 && (h.utc_sec % 10 == 0) && h.utc_ms_in_sec < 250;
                h.wf.push(wf_col, slot_edge, false);
            }
        }
    }
    if let Some(sc) = crate::chan::RAD950_SOFT.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            let slot = if h.last_slot == u32::MAX { 0 } else { h.last_slot };
            h.last_soft = Some((slot, sc));
        }
    }
    if let Some(report) = crate::chan::RAD950_COOP.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            h.last_coop = Some(report);
        }
    }
    // Check live TX completion from the Radio task.
    #[cfg(feature = "tx")]
    if let Some(code) = crate::chan::RAD950_TX_DONE.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            h.on_tx_done_code(code);
        }
    }

    // Update sub-second UTC & onboard GPS grid + Distress position from `store.extra.gps.onboard_fix()` + NMEA `$` burst tick.
    // Once locked, keep the last GPS anchor in RAM so the 8 MHz `HEXT` quartz crystal holds valid RAD950 time
    // (~50 ppm = 1 ms per 20 s -> ~33 min within `MAX_TX_UNCERT_MS = 150 ms`) if GPS signal drops indoors or sleeps.
    use core::sync::atomic::AtomicU32;
    use ferrite_app::rad950::{ClockSource, MAX_TX_UNCERT_MS};
    static GPS_ANCHOR_UNIX: AtomicU32 = AtomicU32::new(0);
    static GPS_ANCHOR_TICK: AtomicU32 = AtomicU32::new(0);
    static GPS_ANCHOR_GRID: AtomicU32 = AtomicU32::new(0);

    let g = &store.extra.gps;
    let now_tick = Instant::now().as_ticks() as u32;
    // Track onboard GPS grid & Distress position whenever a 2D/3D fix is available, independently of UTC sync.
    let gps_grid = if let Some(fix) = g.onboard_fix() {
        let grid_bytes = ferrite_app::gpsdata::pos_to_grid4(fix.lat, fix.lon);
        GPS_ANCHOR_GRID.store(u32::from_le_bytes(grid_bytes), Relaxed);
        if let Some(h) = app.rad950_host_mut() {
            h.chat.distress.update_gps_pos(fix.lat, fix.lon, true);
        }
        Some(grid_bytes)
    } else {
        let cached = GPS_ANCHOR_GRID.load(Relaxed);
        (cached != 0).then(|| cached.to_le_bytes())
    };

    // Read GPS UTC sync independently of `onboard_fix()`! The ATGM336H outputs valid `$GNRMC` UTC time
    // with 1–3 satellites near a window long before a 3D position fix arrives, and may also have locked
    // earlier on the Home/HF screen before RAD950 was opened.
    let gps_time = if let Some((sync_unix, sync_tick)) = crate::tasks::gps::latest_utc_sync() {
        let diff = now_tick.wrapping_sub(sync_tick);
        if diff < u32::MAX / 2 {
            GPS_ANCHOR_UNIX.store(sync_unix, Relaxed);
            GPS_ANCHOR_TICK.store(sync_tick, Relaxed);
            let cal = if let Some(h) = app.rad950_host_mut() {
                if h.clock_cal.observe_gps(sync_unix, sync_tick) {
                    h.profile.hext_ppm_x10 = h.clock_cal.ppm_x10;
                    h.profile.hext_cal_valid = h.clock_cal.valid;
                    h.profile_dirty = true;
                }
                h.clock_cal
            } else {
                ferrite_app::rad950::CrystalClockCal::new()
            };
            let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
            if unc <= MAX_TX_UNCERT_MS {
                let secs = elapsed_ms / 1000;
                let ms = (elapsed_ms % 1000) as u16;
                let src = if elapsed_ms < 5_000 { ClockSource::Gps } else { ClockSource::GpsHoldover };
                Some((sync_unix.wrapping_add(secs), ms, unc, src, gps_grid))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        let anchor_unix = GPS_ANCHOR_UNIX.load(Relaxed);
        let anchor_tick = GPS_ANCHOR_TICK.load(Relaxed);
        let diff = now_tick.wrapping_sub(anchor_tick);
        let cal = app
            .rad950_host()
            .map_or(ferrite_app::rad950::CrystalClockCal::new(), |h| h.clock_cal);
        if anchor_unix != 0 && anchor_tick != 0 && diff < u32::MAX / 2 {
            let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
            if unc <= MAX_TX_UNCERT_MS {
                let secs = elapsed_ms / 1000;
                let ms = (elapsed_ms % 1000) as u16;
                Some((anchor_unix.wrapping_add(secs), ms, unc, ClockSource::GpsHoldover, gps_grid))
            } else {
                None
            }
        } else {
            None
        }
    };

    let manual_time = crate::tasks::gps::latest_manual_utc().and_then(|(man_unix, man_tick)| {
        let diff = now_tick.wrapping_sub(man_tick);
        if diff >= u32::MAX / 2 {
            return None;
        }
        let cal = app
            .rad950_host()
            .map_or(ferrite_app::rad950::CrystalClockCal::new(), |h| h.clock_cal);
        let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
        if unc <= MAX_TX_UNCERT_MS {
            let secs = elapsed_ms / 1000;
            let ms = (elapsed_ms % 1000) as u16;
            Some((man_unix.wrapping_add(secs), ms, unc, ClockSource::Manual, gps_grid))
        } else {
            None
        }
    });

    let (utc_sec, ms_in_sec, uncert_ms, clock_src, gps_grid) = if let Some(t) = gps_time {
        t
    } else if let Some((sec, ms, unc)) = app.rad950_host().and_then(|h| h.wwv_clock(now_tick)) {
        (sec, ms, unc, ClockSource::Wwv, gps_grid)
    } else if let Some(t) = app.rad950_host_mut().and_then(|h| {
        if !h.ota_sync.locked {
            return None;
        }
        let cal = h.clock_cal;
        let (sec, ms, unc, src) = h.ota_sync.clock(now_tick, &cal);
        (src == ClockSource::Ota).then_some((sec, ms, unc, src, gps_grid))
    }) {
        t
    } else if let Some(t) = manual_time {
        t
    } else {
        // Bench builds only: provide a monotonic UTC fallback indoors when no GPS fix or holdover is present,
        // enabling on-MCU `DspCmd::Rad950Finish` and conducted `Rad950Tx` testing.
        #[cfg(feature = "bench")]
        {
            let ms_total = Instant::now().as_millis();
            let secs = (ms_total / 1000) as u32;
            let ms = (ms_total % 1000) as u16;
            (1_763_500_000u32.wrapping_add(secs), ms, 50, ClockSource::Bench, gps_grid)
        }
        #[cfg(not(feature = "bench"))]
        {
            if let Some(h) = app.rad950_host_mut() {
                let cal = h.clock_cal;
                let ft8_on = h.ft8_mode;
                let wspr_on = h.wspr_mode;
                let (sec, ms, unc, src) = h.ota_sync.clock_for_mode(now_tick, &cal, ft8_on, wspr_on);
                if src == ClockSource::None {
                    if wspr_on {
                        let cur_slot = sec / 120;
                        if h.wspr.last_slot != u32::MAX && cur_slot != h.wspr.last_slot {
                            let _ = crate::chan::DSP.try_send(DspCmd::WsprReset);
                        }
                    } else if ft8_on {
                        let cur_slot = sec / 15;
                        if h.ft8.last_slot != u32::MAX && cur_slot != h.ft8.last_slot {
                            let _ = crate::chan::DSP.try_send(DspCmd::Ft8Reset);
                        }
                    } else {
                        let cur_slot = sec / 10;
                        if h.last_slot != u32::MAX && cur_slot != h.last_slot {
                            // Start the new 10.35 s search slot with a clean DSP capture buffer
                            let _ = crate::chan::DSP.try_send(DspCmd::Rad950Reset);
                        }
                    }
                }
                (sec, ms, unc, src, gps_grid)
            } else {
                (0, 0, u16::MAX, ClockSource::None, gps_grid)
            }
        }
    };
    if let Some(h) = app.rad950_host_mut() {
        h.update_clock(utc_sec, ms_in_sec, uncert_ms, clock_src, gps_grid);
        for (dst, src) in h.diag.iter_mut().zip(&crate::tasks::dsp::RAD950_DIAG) {
            *dst = src.load(Relaxed);
        }
    }

    if app.rad950_take_reset() {
        if crate::chan::DSP.try_send(DspCmd::Rad950Reset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.reset_due = true;
            }
        }
    }
    if app.rad950_take_subslot() {
        if crate::chan::DSP.try_send(DspCmd::Rad950Subslot).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.subslot_due = true;
            }
        }
    }

    if let Some((utc_slot, dial_hz, coop_capture)) = app.rad950_take_finish() {
        if crate::chan::DSP.try_send(DspCmd::Rad950Finish { utc_slot, dial_hz, coop_capture }).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.finish_due = true;
            }
        }
    }
    if app.rad950_take_ft8_reset() {
        if crate::chan::DSP.try_send(DspCmd::Ft8Reset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft8.reset_due = true;
            }
        }
    }
    if app.rad950_take_ft8_finish() {
        // Renew the MODE-3 lease right before synchronous DSP decode so the ~600 ms decode never trips WINDOW_MS.
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        let cmd = if app.rad950_js8_mode() {
            DspCmd::Js8Finish
        } else {
            let (my_packed, peer_packed, meta) = app.rad950_host().map_or((0, 0, 0), |h| {
                let mut my_p = 0u32;
                if let Some(c) = h.profile.callsign() {
                    let mut cb = [0u8; 6];
                    let cn = c.decode(&mut cb);
                    my_p = ferrite_core::uft8::ApContext::pack_call(&cb[..cn]);
                }
                let peer_p = if h.ft8.peer_len > 0 && h.ft8.stage != ferrite_app::ft8::Ft8Stage::Idle && h.ft8.stage != ferrite_app::ft8::Ft8Stage::Cq {
                    ferrite_core::uft8::ApContext::pack_call(h.ft8.peer_bytes())
                } else {
                    0
                };
                let par = ((h.utc_sec / 15) & 1) as u16;
                let btag = (h.ft8.dial_idx as u16) & 0xFF;
                let is_cq = u16::from(h.ft8.stage == ferrite_app::ft8::Ft8Stage::Cq);
                let hz_q = ((h.ft8.tx_audio_hz / 50).clamp(6, 56) as u16) & 0x3F;
                (my_p, peer_p, par | (btag << 1) | (is_cq << 9) | (hz_q << 10))
            });
            DspCmd::Ft8Finish { my_packed, peer_packed, meta }
        };
        if crate::chan::DSP.try_send(cmd).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft8.finish_due = true;
            }
        }
    }
    if app.rad950_take_wspr_reset() {
        if crate::chan::DSP.try_send(DspCmd::WsprReset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.wspr.reset_due = true;
            }
        }
    }
    if app.rad950_take_wspr_finish() {
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        let btag = app.rad950_host().map_or(0, |h| h.wspr.dial_idx);
        if crate::chan::DSP.try_send(DspCmd::WsprFinish(btag)).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.wspr.finish_due = true;
            }
        }
    }
    if app.rad950_take_scatter_reset() {
        if crate::chan::DSP.try_send(DspCmd::ScatterReset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.scatter_reset_due = true;
            }
        }
    }
    // Free-running 15 s ISCAT-A/B decode cadence when UTC clock is not yet locked (works indoors with no GPS/USB!)
    static LAST_FREE_ISCAT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
    let free_iscat_due = if open && scatter_on && matches!(scatter_sub % 7, 1 | 2)
        && app.rad950_host().is_some_and(|h| !h.utc_ready() && !h.tx_in_flight)
    {
        let slot = now_ms() / 15_000;
        let prev = LAST_FREE_ISCAT.swap(slot, Relaxed);
        prev != u32::MAX && prev != slot
    } else {
        LAST_FREE_ISCAT.store(u32::MAX, Relaxed);
        false
    };
    // Drain live RTTY/BPSK31 decoded characters (0xFE) and FM-Hell 7-bit columns (0xFD) when in Digital QSO mode.
    if aux_rx_mode.is_some() {
        while let Ok((tag, val)) = crate::chan::RTCW_RX_CHAR.try_receive() {
            if let Some(h) = app.rad950_host_mut() {
                if tag == 0xFE {
                    h.on_aux_char(val);
                } else if tag == 0xFD {
                    h.on_hell_col(val);
                }
            }
        }
    }
    if app.rad950_take_ft4_reset() {
        if crate::chan::DSP.try_send(DspCmd::Ft4Reset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft4_reset_due = true;
            }
        }
    }
    static LAST_FREE_FT4: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
    let free_ft4_due = if open && aux_rx_mode == Some(0)
        && app.rad950_host().is_some_and(|h| !h.utc_ready() && !h.aux_tx_active)
    {
        let slot = now_ms() / 7_500;
        let prev = LAST_FREE_FT4.swap(slot, Relaxed);
        prev != u32::MAX && prev != slot
    } else {
        LAST_FREE_FT4.store(u32::MAX, Relaxed);
        false
    };
    if app.rad950_take_ft4_finish() || free_ft4_due {
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        if crate::chan::DSP.try_send(DspCmd::Ft4Finish).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft4_finish_due = true;
            }
        }
    }
    if app.rad950_take_scatter_finish() || free_iscat_due {
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        if crate::chan::DSP.try_send(DspCmd::ScatterFinish).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.scatter_finish_due = true;
            }
        }
    }

    #[cfg(feature = "tx")]
    if let Some((rf_freq, power, hold_path, tones)) = app.rad950_take_tx_tones() {
        let region = app.settings().region;
        let extend = app.settings().extend_tx;
        crate::chan::dig_tx_stage(1, &tones);
        let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: rf_freq, region, extend, confirmed: false });
        let _ = crate::chan::RADIO.try_send(RadioCmd::Rad950Tx { freq: rf_freq, power, hold_path });
    }
    #[cfg(feature = "tx")]
    if let Some((pll_freq, power, m0, tones)) = app.rad950_take_ft8_tx() {
        let region = app.settings().region;
        let extend = app.settings().extend_tx;
        crate::chan::dig_tx_stage(2, &tones);
        let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: pll_freq, region, extend, confirmed: false });
        let _ = crate::chan::RADIO.try_send(RadioCmd::Ft8Tx { freq: pll_freq, power, m0 });
    }
    #[cfg(feature = "tx")]
    if let Some((pll_freq, power, m0, tones)) = app.rad950_take_wspr_tx() {
        let region = app.settings().region;
        let extend = app.settings().extend_tx;
        crate::chan::dig_tx_stage(3, &tones);
        let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: pll_freq, region, extend, confirmed: false });
        let _ = crate::chan::RADIO.try_send(RadioCmd::WsprTx { freq: pll_freq, power, m0 });
    }
}

/// Drive RTCW ("Radtel CW") / RTSSB DSP decoder switching and sync UI config/macros/telemetry
/// with the real-time 1 ms CW keyer & `DAC1` sidetone engine in `input::task()` (`PRIO_INPUT = 5`).
#[inline(never)]
fn rtcw_step(app: &mut App, dec_on: &mut bool) {
    use core::sync::atomic::{AtomicBool, AtomicU16, Ordering::{Relaxed, Release}};
    use ferrite_core::msg::{DecoderKind, DspCmd};
    use ferrite_core::urtcw::{KeyerMode, PaddleSource};

    static SSB_CAL_ON: AtomicBool = AtomicBool::new(false);
    static LAST_SEND_SEQ: AtomicU16 = AtomicU16::new(0);
    static LAST_ABORT_SEQ: AtomicU16 = AtomicU16::new(0);
    static MACRO_SEEN_BUSY: AtomicBool = AtomicBool::new(false);

    // Always drain RTSSB Polar EER TX start/stop requests (even on immediate screen exit).
    #[cfg(feature = "tx")]
    if let Some(req) = app.take_rtssb_tx_req() {
        stage_aux_dig_tx(app, req);
    }

    let cw_open = app.rtcw_open();
    let ssb_open = app.rtssb_open();
    let open = cw_open || ssb_open;
    if !cw_open && crate::chan::RTCW_KEYER_ACTIVE.load(Relaxed) {
        crate::chan::RTCW_KEYER_ACTIVE.store(false, Release);
        crate::chan::RTCW_TX_READY.store(false, Release);
        crate::chan::RTCW_KEY_DOWN.store(false, Relaxed);
        crate::chan::RTCW_TX_HOLD.store(false, Relaxed);
        crate::chan::RTCW_SIDETONE_ON.store(false, Relaxed);
        crate::chan::RTCW_MACRO_BUSY.store(false, Relaxed);
        MACRO_SEEN_BUSY.store(false, Relaxed);
    }
    if open != *dec_on {
        if open {
            crate::hal::clock::AUDIO_RAISES.store(!app.settings().mcu_fixed, Relaxed);
            if crate::hal::clock::is_low() && !crate::hal::audio::busy() {
                crate::hal::clock::set_tree(crate::hal::clock::NORMAL);
            }
            LAST_SEND_SEQ.store(app.rtcw.keyer.send_seq, Relaxed);
            LAST_ABORT_SEQ.store(app.rtcw.keyer.abort_seq, Relaxed);
            MACRO_SEEN_BUSY.store(false, Relaxed);
        } else {
            SSB_CAL_ON.store(false, Relaxed);
            crate::chan::RTCW_KEYER_ACTIVE.store(false, Release);
            crate::chan::RTCW_TX_READY.store(false, Release);
            crate::chan::RTCW_KEY_DOWN.store(false, Relaxed);
            crate::chan::RTCW_TX_HOLD.store(false, Relaxed);
            crate::chan::RTCW_SIDETONE_ON.store(false, Relaxed);
            crate::chan::RTCW_MACRO_BUSY.store(false, Relaxed);
            crate::chan::SI_RF_ATTEN_REQ.store(0, Relaxed);
            crate::chan::RX_DSP_MODE.store(0, Relaxed);
            app.rtcw.bt_dit = false;
            app.rtcw.bt_dah = false;
            app.rtcw.bt_parser.reset();
        }
        let cmd = if open {
            DspCmd::Decoder(DecoderKind::Cw)
        } else {
            DspCmd::Decoder(DecoderKind::Off)
        };
        if crate::chan::DSP.try_send(cmd).is_ok() {
            *dec_on = open;
        }
    }
    if !open {
        return;
    }

    // Sync live UI RX parameters -> DSP/Radio atomics and pull back live telemetry
    crate::chan::CW_PITCH_HZ.store(app.rtcw.pitch_hz, Relaxed);
    app.rtcw.rf_atten_live = crate::chan::SI_RF_ATTEN_LIVE.load(Relaxed);
    app.rtcw.notch_hz = crate::chan::RX_NOTCH_HZ.load(Relaxed);
    if ssb_open && !cw_open {
        crate::chan::SI_RF_ATTEN_REQ.store(app.rtssb.rf_atten_db(), Relaxed);
        crate::chan::RX_DSP_MODE.store(u8::from(app.rtssb.auto_notch), Relaxed);
    } else {
        crate::chan::SI_RF_ATTEN_REQ.store(app.rtcw.rf_atten_db(), Relaxed);
        crate::chan::RX_DSP_MODE.store(app.rtcw.rx_dsp & 3, Relaxed);
        app.rtcw.tune_err_hz = crate::chan::CW_TUNE_ERR_HZ.load(Relaxed);
    }

    // RTSSB PA-off leakage self-cal handoff (`9: Self-Cal` -> ToneCal -> HfSelfCal -> retune -> Cw panafall).
    if ssb_open && !cw_open {
        #[cfg(feature = "tx")]
        if let Some(cal_freq) = app.rtssb_take_self_cal() {
            if crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::ToneCal)).is_ok() {
                SSB_CAL_ON.store(true, Relaxed);
                let region = app.settings().region;
                let extend = app.settings().extend_tx;
                let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: cal_freq, region, extend, confirmed: false });
                let _ = crate::chan::RADIO.try_send(RadioCmd::HfSelfCal { freq: cal_freq });
            }
        }
        if SSB_CAL_ON.load(Relaxed) {
            if let Some(cal_ok) = crate::chan::HF_CAL_DONE.try_take() {
                if cal_ok {
                    let _ = crate::chan::DSP.try_send(DspCmd::ToneCalFinish);
                } else {
                    SSB_CAL_ON.store(false, Relaxed);
                    let _ = crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::Cw));
                    app.rtssb_on_self_cal(None);
                }
            }
            if let Some(res) = crate::chan::TONE_CAL_DONE.try_take() {
                SSB_CAL_ON.store(false, Relaxed);
                let _ = crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::Cw));
                app.rtssb_on_self_cal(res);
            }
        }
        if let Some(wf_col) = crate::chan::RAD950_WF.try_take() {
            app.rtcw.push_wf(wf_col, app.rtssb.tx_active);
        }
        return;
    }

    // Drain CW decoder meter, decoded characters, and 24-bin audio spectrum from DSP.
    if let Some(m) = crate::chan::RTCW_METER.try_take() {
        app.rtcw.meter = m;
    }
    while let Ok((bin, ch)) = crate::chan::RTCW_RX_CHAR.try_receive() {
        // Ignore ADC leakage / relay click artifacts while our own CW TX or sidetone is active
        if app.rtcw.tx_hold || app.rtcw.sidetone_on {
            continue;
        }
        if bin == 0xFF {
            app.rtcw.push_rx_char(ch);
        } else {
            app.rtcw.push_skim_char(bin, ch);
        }
    }
    if let Some(wf_col) = crate::chan::RAD950_WF.try_take() {
        if app.rtcw.tx_hold || app.rtcw.sidetone_on {
            // Paint a clean synthetic TX carrier line at the CW pitch bin (`0..3,000 Hz`, 125 Hz/bin).
            let mut tx_col = [0u8; 12];
            if app.rtcw.rf_key_down || app.rtcw.sidetone_on {
                let bin = ((app.rtcw.pitch_hz as usize) / 125).min(23);
                if bin & 1 == 0 {
                    tx_col[bin >> 1] = 0xF0;
                } else {
                    tx_col[bin >> 1] = 0x0F;
                }
            }
            app.rtcw.push_wf(tx_col, true);
        } else {
            app.rtcw.push_wf(wf_col, false);
        }
    }

    // Safety deadman: release wireless BLE touch paddles if >1.5 s since last BLE paddle packet.
    let now_ms_u32 = Instant::now().as_millis() as u32;
    if (app.rtcw.bt_dit || app.rtcw.bt_dah) && now_ms_u32.wrapping_sub(app.rtcw.bt_at_ms) > 1500 {
        app.rtcw.bt_dit = false;
        app.rtcw.bt_dah = false;
    }

    // Publish packed keyer config & BLE/serial paddles -> `input::task()` (1 ms real-time keyer).
    let mode_n: u32 = match app.rtcw.keyer.cfg.mode {
        KeyerMode::Straight => 0,
        KeyerMode::IambicA => 1,
        KeyerMode::IambicB => 2,
        KeyerMode::Ultimatic => 3,
        KeyerMode::Bug => 4,
    };
    let psrc_n: u32 = match app.rtcw.paddle_src {
        PaddleSource::Auto => 0,
        PaddleSource::SideButtons => 1,
        PaddleSource::AccPort => 2,
        PaddleSource::Serial => 3,
    };
    let cat_usb = app.rtcw.cat_port == ferrite_app::rtcw::CatPort::Usb;
    let packed_cfg: u32 = (app.rtcw.keyer.cfg.wpm as u32 & 0xFF)
        | ((mode_n & 0x0F) << 8)
        | (u32::from(app.rtcw.keyer.cfg.practice) << 12)
        | (u32::from(app.rtcw.keyer.cfg.reverse_paddles) << 13)
        | ((psrc_n & 0x03) << 14)
        | (u32::from(cat_usb) << 16)
        | (u32::from(app.rtcw.vfo.band().tx_ok) << 17)
        | ((app.rtcw.sidetone_vol.min(11) as u32 & 0x0F) << 18)
        | ((app.rtcw.pitch_hz.clamp(400, 900) as u32 & 0x3FF) << 22);
    crate::chan::RTCW_KEYER_CFG.store(packed_cfg, Relaxed);

    let bt_bits: u8 = u8::from(app.rtcw.bt_dit)
        | (u8::from(app.rtcw.bt_dah) << 1)
        | (u8::from(app.rtcw.paddle_src == PaddleSource::Serial && app.rtcw.ext_dit) << 2)
        | (u8::from(app.rtcw.paddle_src == PaddleSource::Serial && app.rtcw.ext_dah) << 3);
    crate::chan::RTCW_BT_PADDLES.store(bt_bits, Relaxed);
    crate::chan::RTCW_KEYER_ACTIVE.store(true, Release);

    // Forward UI/CAT/BLE macro start & abort commands to `input::task()`'s real-time keyer (zero-copy).
    let s_seq = app.rtcw.keyer.send_seq;
    let a_seq = app.rtcw.keyer.abort_seq;
    if s_seq != LAST_SEND_SEQ.load(Relaxed) {
        LAST_SEND_SEQ.store(s_seq, Relaxed);
        LAST_ABORT_SEQ.store(a_seq, Relaxed);
        let src = app.rtcw.keyer.macro_bytes();
        let n = src.len().min(48);
        MACRO_SEEN_BUSY.store(false, Relaxed);
        critical_section::with(|_| {
            // SAFETY: protected by `critical_section` against `input::task()` reads.
            let dst = unsafe { &mut *core::ptr::addr_of_mut!(crate::chan::RTCW_MACRO_BUF) };
            dst[..n].copy_from_slice(&src[..n]);
            crate::chan::RTCW_MACRO_LEN.store(n as u8, Relaxed);
            let next = crate::chan::RTCW_MACRO_SEQ.load(Relaxed).wrapping_add(1);
            crate::chan::RTCW_MACRO_SEQ.store(next, Release);
        });
    } else if a_seq != LAST_ABORT_SEQ.load(Relaxed) {
        LAST_ABORT_SEQ.store(a_seq, Relaxed);
        MACRO_SEEN_BUSY.store(false, Relaxed);
        critical_section::with(|_| {
            crate::chan::RTCW_MACRO_LEN.store(0, Relaxed);
            let next = crate::chan::RTCW_MACRO_SEQ.load(Relaxed).wrapping_add(1);
            crate::chan::RTCW_MACRO_SEQ.store(next, Release);
        });
    }

    // Drain real-time echoed TX character and sync live status back into UI state.
    let ch = crate::chan::RTCW_TX_ECHO.swap(0, Relaxed);
    if ch != 0 {
        app.rtcw.push_tx_char(ch);
    }
    let rt_busy = crate::chan::RTCW_MACRO_BUSY.load(Relaxed);
    if rt_busy {
        MACRO_SEEN_BUSY.store(true, Relaxed);
    } else if MACRO_SEEN_BUSY.swap(false, Relaxed) {
        app.rtcw.keyer.clear_macro_mirror();
    }
    app.rtcw.rf_key_down = crate::chan::RTCW_KEY_DOWN.load(Relaxed);
    app.rtcw.sidetone_on = crate::chan::RTCW_SIDETONE_ON.load(Relaxed);

    // Semi-break-in TX hold transitions (latch/release BK4829 & band relay via ordered `app.out` queue).
    let tx_hold = crate::chan::RTCW_TX_HOLD.load(Relaxed);
    #[cfg(feature = "tx")]
    {
        if !tx_hold && app.rtcw.tx_hold {
            // Clear `RTCW_TX_READY` immediately as we queue `RtcwTx { on: false }` so any rapid re-key
            // waits cleanly for the new `RtcwTx { on: true }` latch before starting element #1.
            crate::chan::RTCW_TX_READY.store(false, Release);
        }
        app.rtcw_set_tx_hold(tx_hold);
    }
}

/// The canvas's band hook (`ferrite_ui::canvas::set_band_hook`): after each band reaches the panel. SAFE-8.4 (#559):
/// one more band for the restart record; decision 360: the clock raised for audio waiting.
fn band_done() {
    crate::restart::mark_band(crate::restart::band_mark().wrapping_add(1));
    crate::hal::clock::raise_for_audio();
}

/// SAFE-8.4: the UI task at `step` (`ferrite_core::hangmark::ui`).
#[inline(always)]
fn ui_mark(step: u8) {
    crate::restart::mark_task(ferrite_core::hangmark::task::UI, step);
}
