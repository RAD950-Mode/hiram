//! # rm08-explore
//!
//! The first image for a real RM-08 (port-plan.md, "The first image"): read only, on-screen pages, no link. It
//! starts as the reader does (`__pre_init` -> the board's safe state, the bootloader's interrupts off), stays on
//! the internal 8 MHz clock, and then only looks:
//!
//! - **Inputs**: GPIOA-E's input registers, the five front keys and the knob's push, PTT PE2 / PE3, the encoder.
//! - **Mic**: UART4 at 9600 on PC11 (PC10 driven only for the reply): bursts in hex, stock's frame
//!   check, error counts. The mic gets stock's reply (`MIC_REPLY` below).
//! - **Analog**: PA0, PA1, PA2, the MCU's temperature and VREFINT.
//! - **SPI flash**: JEDEC ID, size, CRC-32 of every 64 KB block (read only: [`flash`]).
//! - **Chips**: both BK4829s' REG_00 (a read only, [`chips`]); the SI4732 stays in reset.
//! - **Serial**: GPS on USART3 (powered, PA8 low), Bluetooth on USART1 only once turned on from the page; both
//!   receive only ([`listen`]).
//! - **About**, and the exits on every page and in the fault path ([`exits`]).
//!
//! What it never does, by construction: write SPI flash (w25q without `write`, and [`flash::Guard`]), touch the
//! MCU's flash controller, transmit (RF pins, PE6 and PA5 stay as the safe state leaves them), send a byte on any
//! serial port ([`listen`] enables receivers only), power the SI4732. tools/explore_check.py checks the built
//! image for the first and the serial part.
//!
//! One thread and a poll loop, no executor; SysTick (1 kHz) samples the keys and the encoder, three receive
//! interrupts fill rings.
#![no_std]
#![no_main]

#[allow(dead_code, unexpected_cfgs)]
#[path = "../../firmware/src/board/rm08.rs"]
mod board;
mod analog;
mod bringup;
mod chips;
mod exits;
mod flash;
mod listen;
mod screen;
/// The firmware's restart after a fault isn't this image's: a fault stops in the safe state with the exits.
mod restart {
    pub fn fault(_pc: Option<u32>) -> bool {
        false
    }
    pub fn settled() {}
    #[allow(dead_code)]
    pub fn by_hand() {}
}
/// The firmware's USB link isn't this image's (no USB here): the board file's hooks into it do nothing.
mod tasks {
    pub mod link {
        /// No 'U' over USB here: the bootloader is entered by holding EXIT (`exits`).
        pub fn bootloader_if_asked() {}
        /// USB is never turned on here.
        pub fn usb_off() {}
        /// Never enabled here (the board's `LINK_IRQ`).
        pub unsafe extern "C" fn usb_isr() {}
        /// No USB sound card here (the board's `RX_TAP`): nothing.
        pub fn uac_rx(_: &[i16]) {}
        /// The board's `rx_tap_on`: never.
        pub fn uac_in_on() -> bool {
            false
        }
    }
}
/// The way into the stock bootloader that keeps the radio on (no reset; the update keys read as held): the firmware's.
#[allow(dead_code)]
#[path = "../../firmware/src/board/rm08_boot.rs"]
mod boot;
#[allow(dead_code)]
#[path = "../../firmware/src/bus.rs"]
mod bus;
#[allow(dead_code, unexpected_cfgs)]
mod hal;
#[path = "../../firmware/src/report.rs"] // allows its own dead code
mod report;

use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, Ordering::Relaxed};
use cortex_m_rt::{entry, exception, ExceptionFrame};
use ferrite_explore::nav::{Action, Nav};
use ferrite_explore::pages::{self, View};
use ferrite_explore::snap::{self, Snap, BLOCK};
use hal::gpio::{port_input, Mode, GPIOA, GPIOB, GPIOC, GPIOD, GPIOE};
use hal::{clock, sys, wr};

/// The mic's reply (`ferrite_core::mic::reply`, status idle): sent as stock does, once per good frame after its burst
/// has ended, with stock's half duplex on PC10 (`listen::mic_reply`). The user, Dec 7, 2026: "for the test image you
/// can answer the mic keypad". The only bytes this image ever sends.
const MIC_REPLY: bool = true;

// ---- start-up (as the reader) ----

core::arch::global_asm!(
    ".global __pre_init",
    ".type __pre_init,%function",
    ".thumb_func",
    "__pre_init:",
    "cpsid i",
    "movs r0, #0",
    "msr control, r0",
    "isb",
    "b before_ram",
);

#[no_mangle]
extern "C" fn before_ram() {
    board::before_ram();
}

/// The model tag at image offset 0x3E0 (0x080043E0): the stock updater checks it.
#[link_section = ".model_tag"]
#[used]
#[no_mangle]
static MODEL_TAG: [u8; 16] = ferrite_core::model::MODEL.tag;

/// The same tag at image offset 0x7E0 (0x080047E0): the bootloader compares it at every power-on.
#[link_section = ".model_tag_boot"]
#[used]
#[no_mangle]
static MODEL_TAG_BOOT: [u8; 16] = ferrite_core::model::MODEL.tag;

const _: () = assert!(ferrite_core::model::MODEL.id == 2 && ferrite_core::model::MODEL.app_base == 0x0800_4000);

type Vector = unsafe extern "C" fn();

/// 96 peripheral vectors: the three receivers, every other one the fault path.
#[link_section = ".vector_table.interrupts"]
#[no_mangle]
#[used]
static __INTERRUPTS: [Vector; 96] = {
    let mut v: [Vector; 96] = [stray; 96];
    v[hal::irq::UART4 as usize] = uart4;
    v[hal::irq::USART3 as usize] = usart3;
    v[hal::irq::USART1 as usize] = usart1;
    v
};

extern "C" fn stray() {
    board::fault()
}
extern "C" fn uart4() {
    listen::isr::<{ listen::MIC }>()
}
extern "C" fn usart3() {
    listen::isr::<{ listen::GPS }>()
}
extern "C" fn usart1() {
    listen::isr::<{ listen::BT }>()
}

#[exception]
unsafe fn HardFault(ef: &ExceptionFrame) -> ! {
    board::fault_at(Some(ef.pc()))
}

#[exception]
unsafe fn DefaultHandler(_: i16) {
    board::fault()
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    board::fault()
}

// ---- SysTick: ms, keys, encoder ----

pub const SYST_CSR: u32 = 0xE000_E010;
const SYST_RVR: u32 = 0xE000_E014;
const SYST_CVR: u32 = 0xE000_E018;

static MS: AtomicU32 = AtomicU32::new(0);
/// Debounced keys, all "down" until SysTick has seen otherwise: a key only arms ([`Nav`]) once it is really seen
/// up, never from the first moments before the first debounced read.
static KEYS: AtomicU8 = AtomicU8::new(0x3F);
static ENC: AtomicI32 = AtomicI32::new(0);
static ENC_BAD: AtomicU32 = AtomicU32::new(0);
/// Debounce: the same raw keys for this many ms.
const DEBOUNCE_MS: u8 = 20;

fn systick_start() {
    wr(SYST_RVR, clock::sysclk_hz() / 1000 - 1);
    wr(SYST_CVR, 0);
    wr(SYST_CSR, 0b111); // core clock, interrupt, on
}

/// The six keys, raw (bit i: key i low = pressed): PC0-PC4, PE0.
fn keys_raw() -> u8 {
    let c = !port_input(GPIOC) & 0x1F;
    let e = !port_input(GPIOE) & 1;
    (c | e << 5) as u8
}

#[exception]
fn SysTick() {
    static mut LAST_RAW: u8 = 0;
    static mut SAME: u8 = 0;
    static mut AB: u8 = 0xFF;
    MS.fetch_add(1, Relaxed);
    let raw = keys_raw();
    if raw == *LAST_RAW {
        if *SAME < DEBOUNCE_MS {
            *SAME += 1;
            if *SAME == DEBOUNCE_MS {
                KEYS.store(raw, Relaxed);
            }
        }
    } else {
        *LAST_RAW = raw;
        *SAME = 0;
    }
    let ab = (board::ENC_A.read() as u8) << 1 | board::ENC_B.read() as u8;
    if *AB == 0xFF {
        *AB = ab;
    }
    // Gray code: one line changed is a count; both at once was missed (counted as bad).
    const STEP: [i8; 16] = [0, -1, 1, 9, 1, 0, 9, -1, -1, 9, 0, 1, 9, 1, -1, 0];
    match STEP[(*AB << 2 | ab) as usize] {
        9 => {
            ENC_BAD.fetch_add(1, Relaxed);
        }
        d => {
            ENC.fetch_add(d as i32, Relaxed);
        }
    }
    *AB = ab;
}

fn now() -> u32 {
    MS.load(Relaxed)
}

// ---- the pages ----

/// The SPI flash's running CRCs (2 KB a pass of the loop, so the keys stay live).
struct Crc {
    addr: u32,
    block: u32,
    whole: u32,
}

const STEP: usize = 2048;

fn bt(on: bool, s: &mut Snap) {
    if on {
        // as stock (0x0800A080): module power PB9 and its control line PA3 high; nothing is ever sent to it
        board::BT_PWR.output(true, Mode::OutPp);
        board::BT_CTL.output(true, Mode::OutPp);
        listen::start::<{ listen::BT }>();
    } else {
        listen::stop::<{ listen::BT }>();
        board::BT_CTL.output(false, Mode::OutPp);
        board::BT_PWR.output(false, Mode::OutPp);
    }
    s.bt_on = on;
}

#[entry]
fn main() -> ! {
    board::init(); // this image's clock::init: HICK 8 MHz; then the pins as rm08.rs sets them
    systick_start();
    // SAFETY: start-up is done; SysTick and the receivers may run from here.
    unsafe { cortex_m::interrupt::enable() };
    let mut lcd = screen::Screen::new();
    let mut view = View::new();
    let mut sc = pages::Screen::default();
    pages::message(b"rm08-explore", &[b"Starting: reading the chips (read only)."], &mut sc);
    view.draw(&mut lcd, &sc);
    view.invalidate();

    static mut SNAP: Option<Snap> = None;
    // SAFETY: taken once, here (a 2 KB snapshot kept off the stack).
    let s: &mut Snap = unsafe { (*core::ptr::addr_of_mut!(SNAP)).insert(Snap::default()) };
    s.sys = snap::Sys {
        idcode: sys::idcode(),
        flash_kb: sys::flash_kb(),
        uid: sys::uid(),
        reset_cause: sys::reset_cause(),
        mhz: clock::mhz(),
    };
    analog::init();
    s.bk = chips::read_ids();
    let mut fl = flash::ReadOnly::new();
    s.flash.jedec = fl.jedec();
    s.flash.size = ferrite_core::chipid::flash_bytes(s.flash.jedec);
    s.flash.status = fl.status();
    s.flash.uid = fl.unique_id();
    let mut crc = Crc { addr: 0, block: 0, whole: 0 };
    let mut buf = [0u8; STEP];

    // GPS powered and heard; the mic heard; Bluetooth off until asked for.
    board::GPS_PWR_N.output(false, Mode::OutPp);
    s.gps_on = true;
    listen::start::<{ listen::GPS }>();
    listen::start::<{ listen::MIC }>();

    let mut nav = Nav::new();
    let mut page = 0usize;
    let (mut drawn_at, mut analog_at, mut win_at) = (0u32, 0u32, 0u32);
    let (mut lo, mut hi) = (u16::MAX, 0u16);
    loop {
        let t = now();
        s.now_ms = t;
        // keys and the knob
        s.keys = KEYS.load(Relaxed);
        s.enc = ENC.load(Relaxed);
        s.enc_bad = ENC_BAD.load(Relaxed);
        let n = pages::count(s);
        let ptt = [s.idr[4] >> 2 & 1 == 0, s.idr[4] >> 3 & 1 == 0];
        s.grid.update(t, s.keys, ptt, s.enc);
        match nav.step(t, s.keys, s.enc, page == pages::SERIAL, page == pages::KEYS) {
            Action::Next => page = (page + 1) % n,
            Action::Prev => page = (page + n - 1) % n,
            Action::ToggleBt => bt(!s.bt_on, s),
            Action::PowerOff => {
                s.note = Some(exits::power_off(Some(&mut lcd)));
                view.invalidate();
            }
            Action::Bootloader => exits::bootloader(Some(&mut lcd)),
            Action::None => {}
        }
        s.armed = nav.armed();
        s.hold = nav.hold(t);
        // pins
        for (i, p) in [GPIOA, GPIOB, GPIOC, GPIOD, GPIOE].into_iter().enumerate() {
            s.idr[i] = port_input(p);
        }
        // serial bytes
        while let Some((b, gap)) = listen::pop(listen::MIC) {
            if let Some(f) = s.mic.push(b, gap) {
                s.grid.mic(f, t);
            }
        }
        if listen::idle_ms(listen::MIC) >= snap::MIC_GAP_MS {
            s.mic.close();
            if MIC_REPLY && s.mic.take_reply() {
                listen::mic_reply(ferrite_core::mic::reply(ferrite_core::mic::Status::Idle));
            }
        }
        s.mic.uart = listen::stats(listen::MIC);
        while let Some((b, _)) = listen::pop(listen::GPS) {
            s.gps.push(b);
        }
        s.gps.uart = listen::stats(listen::GPS);
        while let Some((b, _)) = listen::pop(listen::BT) {
            s.bt.push(b);
        }
        s.bt.uart = listen::stats(listen::BT);
        // analog: PA2 every pass (its swing), the rest five times a second
        let pa2 = analog::read(analog::PA2);
        (lo, hi) = (lo.min(pa2), hi.max(pa2));
        if t.wrapping_sub(win_at) >= 1000 {
            (s.analog.pa2_min, s.analog.pa2_max, lo, hi, win_at) = (lo, hi, u16::MAX, 0, t);
        }
        if t.wrapping_sub(analog_at) >= 200 {
            analog_at = t;
            s.analog.pa0 = analog::avg(analog::PA0, 4);
            s.analog.pa1 = analog::avg(analog::PA1, 4);
            s.analog.pa2 = pa2;
            s.analog.temp = analog::avg(analog::TEMP, 4);
            s.analog.vref = analog::avg(analog::VREF, 4);
            s.analog.valid = true;
        }
        // the SPI flash's CRCs
        if s.flash.size > 0 && s.flash.whole.is_none() {
            fl.read(crc.addr, &mut buf);
            crc.block = ferrite_core::reader::crc32(crc.block, &buf);
            crc.whole = ferrite_core::reader::crc32(crc.whole, &buf);
            crc.addr += STEP as u32;
            if crc.addr.is_multiple_of(BLOCK) {
                let b = (crc.addr / BLOCK - 1) as usize;
                if b < snap::MAX_BLOCKS {
                    s.flash.crcs[b] = crc.block;
                }
                s.flash.done = (crc.addr / BLOCK) as u16;
                crc.block = 0;
                if crc.addr >= s.flash.size {
                    s.flash.whole = Some(crc.whole);
                }
            }
        }
        // the screen, at most every 150 ms (rows that changed only)
        if t.wrapping_sub(drawn_at) >= 150 {
            drawn_at = t;
            if page >= pages::count(s) {
                page = 0;
            }
            pages::compose(page, s, &mut sc);
            view.draw(&mut lcd, &sc);
        }
    }
}

// Unused pins of the board this image never drives stay as rm08.rs leaves them (GPIOD only for the panel).
const _: u32 = GPIOD;
