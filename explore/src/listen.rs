//! Receive-only serial ports: UART4 (the mic, PC11), USART3 (GPS, PB11), USART1 (Bluetooth, PA10).
//!
//! Listen only, by construction, with one exception: the ports are enabled with the receiver alone (CTRL1 UEN | REN |
//! RDBFIEN, never TEN), the TX pins (PB10, PA9) are never given to a UART, and nothing writes a data register, except
//! [`mic_reply`]: the 3-byte answer stock gives the hand mic after each good frame (the user, Dec 7, 2026: "for the
//! test image you can answer the mic keypad"), sent with stock's half duplex on PC10. tools/explore_check.py checks
//! the built image: a data-register store or a transmitter-on CTRL1 anywhere else fails it.
use crate::hal::gpio::{pin, Mode, Pin, GPIOA, GPIOB, GPIOC};
use crate::hal::regs::*;
use crate::hal::{irq, modify, rd, time, wr};
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
use ferrite_explore::snap::{Uart, MIC_GAP_MS};

pub const MIC: usize = 0;
pub const GPS: usize = 1;
pub const BT: usize = 2;

struct Port {
    base: u32,
    en_reg: u32,
    en_bit: u32,
    irq: u16,
    rx: Pin,
    baud: u32,
}

/// A `const`, used only with a constant index (the functions below are generic over the port): every register
/// address is then a constant in the code, which tools/explore_check.py follows to each store.
const PORTS: [Port; 3] = [
    Port { base: UART4, en_reg: CRM_APB1EN, en_bit: CRM_APB1_UART4, irq: irq::UART4, rx: pin(GPIOC, 11), baud: 9600 },
    Port { base: USART3, en_reg: CRM_APB1EN, en_bit: CRM_APB1_USART3, irq: irq::USART3, rx: pin(GPIOB, 11), baud: 9600 },
    Port { base: USART1, en_reg: CRM_APB2EN, en_bit: CRM_APB2_USART1, irq: irq::USART1, rx: pin(GPIOA, 10), baud: 115_200 },
];

/// USART_STS noise flag (the other two error bits are in regs.rs).
const STS_NERR: u32 = 1 << 2;
const N: usize = 256;
/// Each entry: the byte, bit 8 = a gap of [`MIC_GAP_MS`] or more before it.
static RING: [[AtomicU16; N]; 3] = [const { [const { AtomicU16::new(0) }; N] }; 3];
static HEAD: [AtomicU16; 3] = [const { AtomicU16::new(0) }; 3];
static TAIL: [AtomicU16; 3] = [const { AtomicU16::new(0) }; 3];
static LAST: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static BYTES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static FRAMING: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static OVERRUN: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static NOISE: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// The receiver on: RX pin input with pull-up, 8N1 at the port's rate, receive interrupt.
pub fn start<const ID: usize>() {
    let id = ID;
    let p = &PORTS[ID];
    irq::disable(p.irq);
    modify(p.en_reg, 0, p.en_bit);
    port_off::<ID>();
    p.rx.config(Mode::InPu);
    wr(p.base + USART_BAUDR, crate::hal::clock::tree().baudr(p.baud));
    rd(p.base + USART_STS);
    rd(p.base + USART_DT);
    LAST[id].store(time::cycles(), Relaxed);
    receiver_on::<ID>();
    irq::enable(p.irq, 3);
}

/// CTRL1, the only register that could turn a transmitter on: written only here, with constants, so
/// tools/explore_check.py sees each value. Receiver only: no TEN, so the TX pin is never driven by the port.
#[inline(never)]
fn receiver_on<const ID: usize>() {
    wr(PORTS[ID].base + USART_CTRL1, USART_CTRL1_UEN | USART_CTRL1_REN | USART_CTRL1_RDBFIEN);
}

#[inline(never)]
fn port_off<const ID: usize>() {
    wr(PORTS[ID].base + USART_CTRL1, 0);
}

/// The receiver off, its clock gated, the RX pin analog (a powered-down module isn't fed through it).
pub fn stop<const ID: usize>() {
    let p = &PORTS[ID];
    irq::disable(p.irq);
    port_off::<ID>();
    p.rx.config(Mode::Analog);
    modify(p.en_reg, p.en_bit, 0);
}

/// Every port off (before the bootloader); the RX pins analog.
pub fn stop_all() {
    stop::<MIC>();
    stop::<GPS>();
    stop::<BT>();
}

/// The port's interrupt: one byte (and its error flags) into the ring.
#[inline(always)]
pub fn isr<const ID: usize>() {
    let id = ID;
    let base = PORTS[ID].base;
    let sts = rd(base + USART_STS);
    if sts & (USART_STS_RDBF | USART_STS_ERR) == 0 {
        return;
    }
    let b = rd(base + USART_DT) as u8; // STS then DT: clears the flags
    if sts & USART_STS_FERR != 0 {
        FRAMING[id].fetch_add(1, Relaxed);
    }
    if sts & USART_STS_ROERR != 0 {
        OVERRUN[id].fetch_add(1, Relaxed);
    }
    if sts & STS_NERR != 0 {
        NOISE[id].fetch_add(1, Relaxed);
    }
    BYTES[id].fetch_add(1, Relaxed);
    let now = time::cycles();
    let gap = now.wrapping_sub(LAST[id].swap(now, Relaxed)) >= MIC_GAP_MS * 1000 * crate::hal::clock::mhz();
    let h = HEAD[id].load(Relaxed);
    let next = (h + 1) % N as u16;
    if next != TAIL[id].load(Relaxed) {
        RING[id][h as usize].store(b as u16 | (gap as u16) << 8, Relaxed);
        HEAD[id].store(next, Relaxed);
    }
}

/// The next byte and whether a gap came before it.
pub fn pop(id: usize) -> Option<(u8, bool)> {
    let t = TAIL[id].load(Relaxed);
    if t == HEAD[id].load(Relaxed) {
        return None;
    }
    let e = RING[id][t as usize].load(Relaxed);
    TAIL[id].store((t + 1) % N as u16, Relaxed);
    Some((e as u8, e & 0x100 != 0))
}

/// ms since the port's last byte.
pub fn idle_ms(id: usize) -> u32 {
    time::cycles().wrapping_sub(LAST[id].load(Relaxed)) / (1000 * crate::hal::clock::mhz())
}

pub fn stats(id: usize) -> Uart {
    Uart {
        bytes: BYTES[id].load(Relaxed),
        framing: FRAMING[id].load(Relaxed),
        overrun: OVERRUN[id].load(Relaxed),
        noise: NOISE[id].load(Relaxed),
    }
}

/// Stock's answer to a good mic frame (`ferrite_core::mic::reply`), with stock's half duplex (0x08026420, putc
/// 0x0802BB2C; `analysis/keypad.md`): the receiver off (PC10 and PC11 are joined at jack pin 6, so it would hear the
/// radio's own bytes), PC10 from input pull-up to the UART's push-pull output, each byte written and its last stop bit
/// waited for, then PC10 back to input pull-up and the receiver on again. Only UART4, only from here, only these three
/// bytes; every wait is bounded (a byte at 9600 is ~1 ms), so a stuck flag can't hang the image.
#[inline(never)]
pub fn mic_reply(frame: [u8; 3]) {
    const BASE: u32 = UART4;
    const PC10: Pin = pin(GPIOC, 10);
    const SEND: u32 = USART_CTRL1_UEN | USART_CTRL1_TEN;
    let limit = 3 * 1000 * crate::hal::clock::mhz(); // 3 ms in cycles
    let wait = |flag: u32| {
        let t = time::cycles();
        while rd(BASE + USART_STS) & flag == 0 && time::cycles().wrapping_sub(t) < limit {}
    };
    wr(BASE + USART_CTRL1, SEND);
    PC10.config(Mode::AfPp);
    for b in frame {
        wait(USART_STS_TDBE);
        wr(BASE + USART_DT, b as u32);
        wait(USART_STS_TDC);
    }
    PC10.config(Mode::InPu);
    receiver_on::<MIC>();
}
