//! The reader's cable on the RM-08: USB, never UART4.
//!
//! UART4 is the RM-08's hand-mic line (PC10 / PC11, ~/Code/rm08/HW.md rule 4: never driven until it is measured), so
//! this build doesn't start it at all: its console is at32-usbd's console pipe over stock's HID identity (2E3C:5745,
//! 64-byte reports with ID 0xF0, CRC-16/XMODEM), the same pipe the RM-08 firmware's link task runs
//! (`firmware/src/board/rm08_link.rs`). A host opens it with the CPS handshake (`PROGRAMC8000U`, answered ACK +
//! `FERRITE`), then CONSOLE ('c') reports carry the console's bytes each way: `tools/rm08.py console --lines`,
//! `dump-mcu`, `dump-spi` (tools/RM08-USB.md).
//!
//! This module has the UART driver's shape (`hal::uart`'s calls, the port number ignored), so `main.rs` runs its
//! console, `mdump` and `fdump` unchanged, as `uart`:
//! - **Polled, no interrupt.** Every call moves the device along (`Usbd::poll`, then reports to and from the pipe);
//!   the reader's loop calls [`getc`] all the time. IRQ 20 stays disabled (`before_ram` cleared every NVIC line).
//! - **No rate.** `set_rate` and `set_stop2` do nothing; `fdump`'s baud only appears in its "ready" line.
//! - **Output without a host is dropped**, as a cable with nothing on its far end: before the handshake, or after
//!   [`WRITE_GIVE_UP_MS`] without room (the host stopped reading). A frame lost that way is resent by `fdump`.
//! - **The block comes on at the first call** (`main` draws the screen first: the panel's 400 ms start-up would
//!   otherwise leave the host's enumeration unanswered).
//! - **'U'** after the handshake (stock's update path): ACK, then the stock bootloader through a reset, as the
//!   firmware (`firmware/src/board/rm08_boot.rs`), so the stock app or Ferrite can be flashed straight after a dump.
//! - **The knob held for a second** is the power switch (`board::ask_power_off`, as the firmware's input task):
//!   the reader's power-off then releases PC15 once the knob is let go (`board::PowerHold`).
//!
//! The board file names `crate::tasks::link` for the bootloader check at start-up, the power-off's USB exit and the
//! link interrupt: `main.rs` maps it here.
use crate::board::{self, KNOB_SW};
use crate::report::UartStats;
use at32_usbd::{at32, Console, Usbd};
use core::cell::RefCell;
use critical_section::Mutex;

/// D+ held low this long before the block comes on (stock's start-up pulse), so the host sees the bootloader's
/// device, or a previous start's, leave.
const PULSE_MS: u32 = 10;
/// Output that can't be queued for this long is dropped: the host has stopped reading.
pub const WRITE_GIVE_UP_MS: u32 = 2000;
/// The ACK to 'U' gets this long to reach the host; the bootloader follows either way.
const ACK_WAIT_MS: u32 = 250;
/// Before the bootloader: off the bus this long first, so the host sees the device go.
const LEAVE_MS: u32 = 50;
/// The knob held this long asks for the power-off (the firmware's hold).
const KNOB_HOLD_MS: u32 = 1000;

struct Usb {
    dev: Usbd<at32::At32>,
    con: Console,
    /// Bus resets when last looked at: a new one starts the pipe over (no host until its handshake).
    resets: u32,
    /// When 'U''s ACK was first seen queued.
    boot_at: Option<u32>,
    rx_bytes: u32,
    tx_bytes: u32,
    dropped: u32,
}

static USB: Mutex<RefCell<Option<Usb>>> = Mutex::new(RefCell::new(None));

/// The knob as the power switch: released once (the press that switched the radio on doesn't count), then held
/// since this time.
struct Knob {
    armed: bool,
    held_since: Option<u32>,
}

static KNOB: Mutex<RefCell<Knob>> = Mutex::new(RefCell::new(Knob { armed: false, held_since: None }));

fn knob() {
    let t = crate::now_ms();
    let released = KNOB_SW.read();
    critical_section::with(|cs| {
        let mut k = KNOB.borrow_ref_mut(cs);
        if released {
            k.armed = true;
            k.held_since = None;
        } else if k.armed {
            let since = *k.held_since.get_or_insert(t);
            if t.wrapping_sub(since) >= KNOB_HOLD_MS {
                board::ask_power_off();
            }
        }
    });
}

/// The block on: the 48 MHz HICK trimmed by the ACC against the host's SOF (as the firmware: no dependence on the
/// PLL), the D+ pulse, stock's descriptors with this chip's serial number.
fn start() -> Usb {
    at32::clock_hick48_acc();
    at32::disconnect_pulse(|| crate::hal::time::delay_ms_busy(PULSE_MS));
    let mut dev = Usbd::new(at32::At32, crate::hal::sys::uid());
    dev.power_on();
    Usb { dev, con: Console::new(), resets: 0, boot_at: None, rx_bytes: 0, tx_bytes: 0, dropped: 0 }
}

/// One move of the device, and `f` on it (interrupts off: nothing else may touch it). Starts the block if this is
/// the first call; goes to the bootloader once 'U''s ACK has gone.
fn with<T>(f: impl FnOnce(&mut Usb) -> T) -> T {
    knob();
    let (r, boot) = critical_section::with(|cs| {
        let mut g = USB.borrow_ref_mut(cs);
        let u = g.get_or_insert_with(start);
        u.dev.poll();
        if u.dev.seen.resets != u.resets {
            u.resets = u.dev.seen.resets;
            u.con.reset();
        }
        u.dev.pump(&mut u.con);
        let r = f(u);
        u.dev.pump(&mut u.con);
        let mut boot = false;
        if u.con.boot_asked() {
            let at = *u.boot_at.get_or_insert_with(crate::now_ms);
            boot = (u.con.pending() == 0 && u.dev.can_send()) || crate::now_ms().wrapping_sub(at) >= ACK_WAIT_MS;
        }
        (r, boot)
    });
    if boot {
        to_bootloader();
    }
    r
}

fn host(u: &Usb) -> bool {
    u.dev.configured() && u.con.connected
}

/// 'U' acknowledged (or the restorer's `FINISH`): the radio quiet, off the bus, then straight into the stock bootloader
/// with no reset (a reset switches the RM-08 off: `boot::jump_into_bootloader`).
pub fn to_bootloader() -> ! {
    cortex_m::interrupt::disable();
    board::safe_state();
    usb_off();
    crate::hal::time::delay_ms_busy(LEAVE_MS);
    boot::jump_into_bootloader()
}

#[path = "../../firmware/src/board/rm08_boot.rs"]
mod boot;

// ---- what the board file names `crate::tasks::link` ----

pub use boot::bootloader_if_asked;

/// Off the bus now (the power-off, `board::PowerHold`, and the bootloader), the pipe dropped: if the radio is still
/// running after it (the `off` command with the power held through), the next call starts the block again and a
/// host can reconnect.
pub fn usb_off() {
    at32::disconnect();
    critical_section::with(|cs| USB.borrow(cs).replace(None));
}

/// `board::LINK_IRQ`'s handler. The reader polls and never enables IRQ 20: if it ever runs, it's a fault.
pub extern "C" fn usb_isr() {
    board::fault()
}

/// `board::RX_TAP`: the firmware's USB sound card (LINK-78). The reader and the restorer have none (their USB is the
/// HID pipe alone) and no DSP task to call it: nothing.
pub fn uac_rx(_: &[i16]) {}

/// `board::rx_tap_on`: no sound card, so never.
pub fn uac_in_on() -> bool {
    false
}

// ---- `hal::uart`'s calls, over the pipe ----

/// Nothing: the block comes on at the first call that moves it ([`with`]).
pub fn init(_: usize, _baud: u32) {}

/// UART4's interrupt: never enabled here; a fault if it ever comes.
pub fn isr(_: usize) {
    board::fault()
}

pub fn getc(_: usize) -> Option<u8> {
    with(|u| {
        let c = u.con.read();
        u.rx_bytes += c.is_some() as u32;
        c
    })
}

/// Queues `b` for the host, moving the device while the pipe is full; dropped without a host, or after
/// [`WRITE_GIVE_UP_MS`] without room.
pub fn write(_: usize, mut b: &[u8]) {
    let mut since = crate::now_ms();
    while !b.is_empty() {
        let (n, gone) = with(|u| {
            if !host(u) {
                u.dropped += b.len() as u32;
                return (0, true);
            }
            let n = u.con.write(b);
            u.tx_bytes += n as u32;
            (n, false)
        });
        if gone {
            return;
        }
        b = &b[n..];
        if n > 0 {
            since = crate::now_ms();
        } else if crate::now_ms().wrapping_sub(since) >= WRITE_GIVE_UP_MS {
            with(|u| u.dropped += b.len() as u32);
            return;
        }
    }
}

/// As [`write`]: the frames `fdumpz` sends are queued whole before this returns.
pub fn send_async(id: usize, data: &'static [u8]) {
    write(id, data)
}

/// Never busy: [`write`] returns once everything is queued.
pub fn tx_busy(_: usize) -> bool {
    false
}

/// Until the host has had everything queued (or no host, or [`WRITE_GIVE_UP_MS`]).
pub fn flush(_: usize) {
    let t0 = crate::now_ms();
    while with(|u| host(u) && (u.con.pending() > 0 || !u.dev.can_send())) {
        if crate::now_ms().wrapping_sub(t0) >= WRITE_GIVE_UP_MS {
            return;
        }
    }
}

pub fn clear_rx(_: usize) {
    with(|u| u.con.clear_rx())
}

/// No rate on USB.
pub fn set_rate(_: usize, _baud: u32) {}

/// No stop bits on USB.
pub fn set_stop2(_: usize, _two: bool) {}

/// (framing, overrun) on a UART: here (0, host reports that came out of sequence).
pub fn errors(_: usize) -> (u32, u32) {
    with(|u| (0, u.con.gaps))
}

/// What came and went; `dropped` is output dropped for want of a host.
pub fn stats(_: usize) -> UartStats {
    with(|u| UartStats { rx_bytes: u.rx_bytes, tx_bytes: u.tx_bytes, dropped: u.dropped, line_errors: u.con.gaps })
}
