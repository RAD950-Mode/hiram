//! The AT32F403A side: the real [`Regs`], the 48 MHz USB clock, the D+ disconnect pulse, the unique ID and the
//! interrupt numbers. Only this module touches hardware; nothing here runs in the host tests.
//!
//! **The USB clock, as stock V0.14 does it** (`usb_clock48m_select`, 0x08023604, called with 1 from 0x08009C6C):
//! from the PLL, divided to 48 MHz by CRM_CFG's USBDIV for the core clock in `SystemCoreClock` (0x20000000, 120 MHz
//! in V0.14's `.data`): 120 MHz / 2.5, USBDIV = 0x0080_0000. Stock's PLL is HEXT (8 MHz crystal) x 15
//! (0x08023548: HEXTEN, 0x3000 polls for HEXTSTBL, CFG = 0x8035_0000), so stock's USB depends on the crystal:
//! the same code has the other branch, the 48 MHz HICK trimmed by the ACC against the host's SOF (0x08023680), but
//! V0.14 never takes it (its ACC interrupt, IRQ 72, only clears flags). [`clock_hick48_acc`] is that branch, for an
//! image that runs without the PLL (the explore image stays on the 8 MHz HICK, HW.md rule 7); [`clock_pll`] is
//! stock's. Ferrite's firmware uses [`clock_hick48_acc`] too: its clock governor moves the PLL between 24, 120 and
//! 240 MHz (and through the 8 MHz crystal while it switches), and no USBDIV gives 48 MHz from 24 or 240 MHz.
//!
//! **Leaving the bus** ([`disconnect`]): the block reset and powered down, D+ (PA12) held low as a GPIO (as stock's
//! start-up pulse does, so the host sees the device go whether the pull-up is the chip's or the board's), the block's
//! registers reset and its clock off. For the fault path, the power-off and the way to the bootloader.
//!
//! **The enlarged packet memory** (LINK-79): the whole composite ([`crate::Usbd::new_full`]) needs more than the
//! 512 bytes, so the firmware sets CRM_MISC1's USBBUFS ([`big_buffer`], before the block's clock) and addresses the
//! buffer at its own window through [`At32Ex`]. Stock (its app and its bootloader) runs with USBBUFS clear, so
//! [`leave`], every way out of Ferrite's USB, ends by clearing it: the sound card's streams off first (both
//! isochronous endpoints disabled), the block reset, powered down and off the bus, its clock off, then USBBUFS back
//! to 0, and only then whatever comes next ([`leave_then`]: the bootloader's jump). A system reset clears it too.

use crate::device::Regs;
use crate::regs::{PMA_BASE, PMA_BASE_EX, USB_BASE};
use core::ptr::{read_volatile, write_volatile};

/// The block itself.
pub struct At32;

impl Regs for At32 {
    #[inline(always)]
    fn read(&self, off: u32) -> u16 {
        // SAFETY: the USB device registers (0x40005C00-0x40005C50), 32-bit wide, upper half reserved.
        unsafe { read_volatile((USB_BASE + off) as *const u32) as u16 }
    }
    #[inline(always)]
    fn write(&mut self, off: u32, v: u16) {
        // SAFETY: as above.
        unsafe { write_volatile((USB_BASE + off) as *mut u32, v as u32) }
    }
    #[inline(always)]
    fn pma_read(&self, addr: u16) -> u16 {
        // SAFETY: packet memory, 16 bits in each 32-bit word ("2 x 16-bit" access, as stock and the STM32F103).
        unsafe { read_volatile((PMA_BASE + 2 * addr as u32) as *const u32) as u16 }
    }
    #[inline(always)]
    fn pma_write(&mut self, addr: u16, v: u16) {
        // SAFETY: as above.
        unsafe { write_volatile((PMA_BASE + 2 * addr as u32) as *mut u32, v as u32) }
    }
}

/// The block with CRM_MISC1's USBBUFS set ([`big_buffer`]): its packet memory in the enlarged window at
/// [`PMA_BASE_EX`], the same 16 bits in each 32-bit word (Artery's `g_usb_packet_address`).
pub struct At32Ex;

impl Regs for At32Ex {
    #[inline(always)]
    fn read(&self, off: u32) -> u16 {
        At32.read(off)
    }
    #[inline(always)]
    fn write(&mut self, off: u32, v: u16) {
        At32.write(off, v)
    }
    #[inline(always)]
    fn pma_read(&self, addr: u16) -> u16 {
        // SAFETY: the enlarged packet memory, 16 bits in each 32-bit word; only addressed with USBBUFS set.
        unsafe { read_volatile((PMA_BASE_EX + 2 * addr as u32) as *const u32) as u16 }
    }
    #[inline(always)]
    fn pma_write(&mut self, addr: u16, v: u16) {
        // SAFETY: as above.
        unsafe { write_volatile((PMA_BASE_EX + 2 * addr as u32) as *mut u32, v as u32) }
    }
}

/// Interrupts (AT32F403A numbering, as the vector table of V0.14 has them).
pub const IRQ_USB_HP: u16 = 19; // USB high priority / CAN1 TX (stock: an empty handler)
pub const IRQ_USB_LP: u16 = 20; // USB low priority / CAN1 RX0 (stock: the whole USB interrupt routine)
pub const IRQ_USB_WAKEUP: u16 = 42; // EXINT line 18 (stock: clears the line)
pub const IRQ_ACC: u16 = 72; // the HICK auto clock calibration

const CRM: u32 = 0x4002_1000;
const CRM_CTRL: u32 = CRM;
const CRM_CFG: u32 = CRM + 0x04;
const CRM_APB1RST: u32 = CRM + 0x10;
const CRM_APB2EN: u32 = CRM + 0x18;
const CRM_APB1EN: u32 = CRM + 0x1C;
const CRM_MISC1: u32 = CRM + 0x30;
/// Called CRM_MISC2 in Ferrite's HAL (its auto-step bits 4-5); Artery's headers name the HICK_TO_USB bit here.
const CRM_MISC2: u32 = CRM + 0x54;
const CTRL_HICKEN: u32 = 1 << 0;
const CTRL_HICKSTBL: u32 = 1 << 1;
/// USB's bit in CRM_APB1EN and CRM_APB1RST (stock V0.14: 0x00800000 through its APB1 clock and reset helpers,
/// 0x0801DCEC and 0x0801DD08).
const APB1EN_USB: u32 = 1 << 23;
const APB2EN_ACC: u32 = 1 << 22;
const APB2EN_GPIOA: u32 = 1 << 2;
const MISC1_HICKDIV: u32 = 1 << 25; // HICK to USB / SCLK switch undivided (48 MHz)
/// USB packet memory size (Artery's `misc1_bit.usbbufs`, bit 24): 0 the 512 bytes at 0x40006000 (stock's), 1 the
/// enlarged window at 0x40007800 (768 bytes with both CANs on, 1024 with one, 1280 with none).
pub const MISC1_USBBUFS: u32 = 1 << 24;
pub const CRM_MISC1_ADDR: u32 = CRM_MISC1;
pub const CRM_APB1EN_ADDR: u32 = CRM_APB1EN;
const MISC2_HICK_TO_USB: u32 = 1 << 8;
const CFG_USBDIV_MASK: u32 = 0x08C0_0000;

/// USBDIV for a 120 MHz PLL: / 2.5 (stock's value).
pub const USBDIV_120MHZ: u32 = 0x0080_0000;
/// USBDIV for a 48 MHz PLL: / 1.
pub const USBDIV_48MHZ: u32 = 0x0040_0000;
/// USBDIV for 72 MHz: / 1.5; 96: / 2; 144: / 3; 192: / 4 (stock's table).
pub const USBDIV_72MHZ: u32 = 0;
pub const USBDIV_96MHZ: u32 = 0x00C0_0000;
pub const USBDIV_144MHZ: u32 = 0x0840_0000;
pub const USBDIV_192MHZ: u32 = 0x0880_0000;

const ACC: u32 = 0x4001_5800;
const ACC_CTRL1: u32 = ACC + 0x04;
const ACC_C1: u32 = ACC + 0x0C;
const ACC_C2: u32 = ACC + 0x10;
const ACC_C3: u32 = ACC + 0x14;
const ACC_CALON: u32 = 1 << 0;
const ACC_ENTRIM: u32 = 1 << 1;

const GPIOA_CRH: u32 = 0x4001_0804;
const GPIOA_BRR: u32 = 0x4001_0814;

#[inline(always)]
fn rd(a: u32) -> u32 {
    // SAFETY: only the CRM, ACC, GPIOA, USB and UID addresses above.
    unsafe { read_volatile(a as *const u32) }
}
#[inline(always)]
fn wr(a: u32, v: u32) {
    // SAFETY: as above.
    unsafe { write_volatile(a as *mut u32, v) }
}

/// 32-bit register access for [`leave`]: [`Hw`] on the chip, a recording model in the host tests.
pub trait Mmio {
    fn rd(&mut self, a: u32) -> u32;
    fn wr(&mut self, a: u32, v: u32);
}

/// The chip's registers.
pub struct Hw;

impl Mmio for Hw {
    #[inline(always)]
    fn rd(&mut self, a: u32) -> u32 {
        rd(a)
    }
    #[inline(always)]
    fn wr(&mut self, a: u32, v: u32) {
        wr(a, v)
    }
}

/// CRM_MISC1's USBBUFS set: the enlarged packet memory ([`At32Ex`]). Before the block's clock comes on; [`leave`]
/// clears it again.
pub fn big_buffer() {
    wr(CRM_MISC1, rd(CRM_MISC1) | MISC1_USBBUFS);
}

/// The USB clock from the PLL: `usbdiv` one of the `USBDIV_*` for the PLL's frequency. Then the USB block's clock.
pub fn clock_pll(usbdiv: u32) {
    wr(CRM_CFG, rd(CRM_CFG) & !CFG_USBDIV_MASK | usbdiv);
    wr(CRM_MISC2, rd(CRM_MISC2) & !MISC2_HICK_TO_USB);
    wr(CRM_APB1EN, rd(CRM_APB1EN) | APB1EN_USB);
}

/// The USB clock from the HICK at 48 MHz, kept within USB's tolerance by the ACC against the host's 1 ms SOF (no
/// crystal needed; the core clock is untouched: with HICK_TO_SCLK clear SCLK stays on HICK / 6 = 8 MHz when it runs
/// from HICK, and an image on the PLL from the crystal stays there). Stock's dormant branch (0x08023680, through
/// `crm_usb_clock_source_select` at 0x0801DE7C: MISC1 bit 25, MISC2 bit 8), with its window: C1 7990, C2 8000,
/// C3 8010. Its ACC interrupts are left off. HICK is turned on first if an image turned it off (Ferrite's clock set-up
/// does, PWR-23); stock's branch relies on it running from reset.
pub fn clock_hick48_acc() {
    wr(CRM_CTRL, rd(CRM_CTRL) | CTRL_HICKEN);
    let mut n = 0u32;
    while rd(CRM_CTRL) & CTRL_HICKSTBL == 0 && n < 0x10_0000 {
        n += 1;
    }
    wr(CRM_MISC1, rd(CRM_MISC1) | MISC1_HICKDIV);
    wr(CRM_MISC2, rd(CRM_MISC2) | MISC2_HICK_TO_USB);
    wr(CRM_APB2EN, rd(CRM_APB2EN) | APB2EN_ACC);
    wr(ACC_C1, 7990);
    wr(ACC_C2, 8000);
    wr(ACC_C3, 8010);
    wr(ACC_CTRL1, rd(ACC_CTRL1) | ACC_ENTRIM | ACC_CALON);
    wr(CRM_APB1EN, rd(CRM_APB1EN) | APB1EN_USB);
}

/// D+ (PA12) held low for `hold`, then let go (input floating): a host that still had the bootloader's device sees
/// it leave, and enumerates ours when the block comes on. Stock does it at start (pinmap.md, PA12). Call before
/// [`crate::Usbd::power_on`]; never touches PA11.
pub fn disconnect_pulse(hold: impl FnOnce()) {
    pa12_low();
    hold();
    pa12_release();
}

/// D+ (PA12) driven low as a GPIO: output push-pull, 2 MHz.
#[inline(always)]
fn pa12_low() {
    pa12_low_on(&mut Hw)
}

#[inline(always)]
fn pa12_low_on(m: &mut impl Mmio) {
    let v = m.rd(CRM_APB2EN);
    m.wr(CRM_APB2EN, v | APB2EN_GPIOA);
    let crh = m.rd(GPIOA_CRH) & !(0xF << 16);
    m.wr(GPIOA_BRR, 1 << 12);
    m.wr(GPIOA_CRH, crh | (0x2 << 16));
}

/// PA12 back to input floating: the USB block owns the pin.
#[inline(always)]
fn pa12_release() {
    let crh = rd(GPIOA_CRH) & !(0xF << 16);
    wr(GPIOA_CRH, crh | (0x4 << 16));
}

/// Off the bus, at once and from any state (registers only, no driver state: the fault path calls it with
/// interrupts off): the block reset and powered down if it was clocked, D+ (PA12) held low so the host sees the
/// device leave, then the block's registers reset and its clock off. PA12 stays low until the chip resets (a reset
/// makes it an input again) or [`disconnect_pulse`]'s release; PA11 is never touched. The caller disables IRQ 20 first
/// if a driver may still be running from it.
///
/// It is [`leave`] on the chip: the streams off first and USBBUFS back to stock's 0 last.
#[inline(always)]
pub fn disconnect() {
    leave(&mut Hw)
}

/// Every way out of Ferrite's USB (LINK-79), registers only: (1) if the block is clocked, the sound card's streams
/// stopped (EP2 IN's and EP3 OUT's status to disabled) and the block reset and powered down; (2) D+ held low; (3) the
/// block's registers reset and its clock off; (4) CRM_MISC1's USBBUFS back to 0, stock's value, so the stock
/// bootloader (and stock's app) find the packet memory where they expect it. A host test checks the order.
#[inline(always)]
pub fn leave(m: &mut impl Mmio) {
    if m.rd(CRM_APB1EN) & APB1EN_USB != 0 {
        use crate::regs::{epr, with_stat_rx, with_stat_tx, Stat, CNTR, CNTR_FRES, CNTR_PDWN, ISTR};
        let e = m.rd(USB_BASE + epr(2)) as u16;
        m.wr(USB_BASE + epr(2), with_stat_tx(e, Stat::Disabled) as u32);
        let e = m.rd(USB_BASE + epr(3)) as u16;
        m.wr(USB_BASE + epr(3), with_stat_rx(e, Stat::Disabled) as u32);
        m.wr(USB_BASE + CNTR, CNTR_FRES as u32);
        m.wr(USB_BASE + ISTR, 0);
        m.wr(USB_BASE + CNTR, (CNTR_FRES | CNTR_PDWN) as u32);
    }
    pa12_low_on(m);
    let v = m.rd(CRM_APB1RST);
    m.wr(CRM_APB1RST, v | APB1EN_USB);
    m.wr(CRM_APB1RST, v & !APB1EN_USB);
    let v = m.rd(CRM_APB1EN);
    m.wr(CRM_APB1EN, v & !APB1EN_USB);
    let v = m.rd(CRM_MISC1);
    m.wr(CRM_MISC1, v & !MISC1_USBBUFS);
}

/// [`leave`], then `next` (the bootloader's jump, the power hold let go): nothing comes after the jump, so nothing
/// can come between it and USBBUFS restored either.
#[inline(always)]
pub fn leave_then<M: Mmio, R>(m: &mut M, next: impl FnOnce(&mut M) -> R) -> R {
    leave(m);
    next(m)
}

/// The chip's unique ID, three words.
pub fn uid() -> [u32; 3] {
    let a = crate::desc::UID_ADDR;
    [rd(a), rd(a + 4), rd(a + 8)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regs::{epr, CNTR, CNTR_FRES, CNTR_PDWN, EP_STAT_RX, EP_STAT_TX};

    /// Registers as a map, every write logged; a write to [`JUMP`] stands for the bootloader's jump.
    struct Rec {
        mem: std::collections::HashMap<u32, u32>,
        log: Vec<(u32, u32)>,
    }
    const JUMP: u32 = 0x0800_0000;

    impl Mmio for Rec {
        fn rd(&mut self, a: u32) -> u32 {
            *self.mem.get(&a).unwrap_or(&0)
        }
        fn wr(&mut self, a: u32, v: u32) {
            let v = if a == USB_BASE + epr(2) || a == USB_BASE + epr(3) {
                // the endpoint register's toggle bits: a 1 flips
                let c = self.rd(a);
                let tog = (EP_STAT_RX | EP_STAT_TX) as u32;
                (c & tog ^ v & tog) | v & !tog
            } else {
                v
            };
            self.mem.insert(a, v);
            self.log.push((a, v));
        }
    }

    fn at(log: &[(u32, u32)], f: impl Fn(&(u32, u32)) -> bool) -> usize {
        log.iter().position(f).expect("the write happened")
    }

    /// LINK-79: the way out of Ferrite's USB, in order: both streams disabled, the block reset and powered down, D+
    /// low, the clock off, USBBUFS back to stock's 0 (the other MISC1 bits kept), then the jump.
    #[test]
    fn leave_order_streams_disconnect_usbbufs_then_jump() {
        let mut m = Rec { mem: Default::default(), log: Vec::new() };
        m.mem.insert(CRM_APB1EN, APB1EN_USB | 1);
        m.mem.insert(CRM_MISC1, MISC1_USBBUFS | MISC1_HICKDIV);
        // EP2 IN streaming (STAT_TX valid), EP3 OUT streaming (STAT_RX valid)
        m.mem.insert(USB_BASE + epr(2), 0x0032 | 2);
        m.mem.insert(USB_BASE + epr(3), 0x3000 | 0x0400 | 3);
        let r = leave_then(&mut m, |m| {
            m.wr(JUMP, 1);
            7
        });
        assert_eq!(r, 7);
        let l = &m.log;
        let ep2 = at(l, |w| w.0 == USB_BASE + epr(2));
        let ep3 = at(l, |w| w.0 == USB_BASE + epr(3));
        let pdwn = at(l, |w| w.0 == USB_BASE + CNTR && w.1 == (CNTR_FRES | CNTR_PDWN) as u32);
        let clk = at(l, |w| w.0 == CRM_APB1EN && w.1 & APB1EN_USB == 0);
        let bufs = at(l, |w| w.0 == CRM_MISC1);
        let jump = at(l, |w| w.0 == JUMP);
        assert!(ep2 < pdwn && ep3 < pdwn, "streams off before the block goes");
        assert!(pdwn < clk && clk < bufs && bufs < jump, "{l:x?}");
        assert_eq!(jump, l.len() - 1);
        assert_eq!(m.mem[&(USB_BASE + epr(2))] as u16 & EP_STAT_TX, 0, "EP2 IN disabled");
        assert_eq!(m.mem[&(USB_BASE + epr(3))] as u16 & EP_STAT_RX, 0, "EP3 OUT disabled");
        assert_eq!(m.mem[&CRM_MISC1], MISC1_HICKDIV, "USBBUFS 0, the rest kept");
        assert_eq!(m.mem[&CRM_APB1EN], 1);
    }

    /// With the block already off (unclocked: never started, or left before), its registers aren't touched, and
    /// USBBUFS is still cleared.
    #[test]
    fn leave_when_already_off_still_restores_usbbufs() {
        let mut m = Rec { mem: Default::default(), log: Vec::new() };
        m.mem.insert(CRM_MISC1, MISC1_USBBUFS);
        leave(&mut m);
        assert!(m.log.iter().all(|w| w.0 < USB_BASE || w.0 >= USB_BASE + 0x400));
        assert_eq!(m.mem[&CRM_MISC1], 0);
        assert_eq!(m.log.last().unwrap().0, CRM_MISC1);
    }
}
