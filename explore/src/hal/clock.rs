//! rm08-explore's clock: the internal 8 MHz (HICK / 6), AHB and both APBs undivided, no PLL, no crystal. The
//! RM-08's crystal isn't checked yet (port-plan.md), so this image never starts it. The same API as the firmware's
//! `hal::clock` for the shared HAL files, with one tree only: [`CRYSTAL`]'s numbers (8 MHz, APBs /1) are exactly
//! HICK's.
//!
//! [`CRYSTAL`]: ferrite_core::clocktree::CRYSTAL
use super::regs::*;
use super::{modify, rd};
use ferrite_core::clocktree::Tree;

pub const NORMAL: Tree = ferrite_core::clocktree::CRYSTAL;
pub const LOW: Tree = NORMAL;
pub const TOP: Tree = NORMAL;
const _: () = assert!(NORMAL.sysclk() == 8_000_000 && NORMAL.apb_div() == 1);

/// CRM_MISC3 (RM 4.3.14, offset 0x54; firmware/src/hal/clock.rs calls it MISC2): AUTO_STEP_EN bits 4-5, and
/// HICK_TO_SCLK bit 9 (1: SCLK from HICK may be 48 MHz, by HICKDIV).
const CRM_MISC3: u32 = CRM + 0x54;
const AUTO_STEP: u32 = 3 << 4;
const HICK_TO_SCLK: u32 = 1 << 9;

#[inline]
pub fn tree() -> Tree {
    NORMAL
}
#[inline]
pub fn sysclk_hz() -> u32 {
    NORMAL.sysclk()
}
#[inline]
pub fn mhz() -> u32 {
    NORMAL.mhz()
}
#[inline]
pub fn apb_hz() -> u32 {
    NORMAL.apb_hz()
}
#[inline]
pub fn tmr_hz() -> u32 {
    NORMAL.tmr_hz()
}

/// Whatever the bootloader left (its USB may run the core faster): SCLK back to HICK at a fixed 8 MHz, AHB and
/// APBs undivided, the PLL off. The crystal is never touched. HICK's USB settings (HICKDIV, HICK_TO_USB) are left
/// as they are.
pub fn init() {
    modify(CRM_CTRL, 0, CRM_CTRL_HICKEN);
    while rd(CRM_CTRL) & CRM_CTRL_HICKSTBL == 0 {}
    modify(CRM_CFG, CRM_CFG_SCLKSEL_MASK, 0);
    while rd(CRM_CFG) & CRM_CFG_SCLKSTS_MASK != 0 {}
    modify(CRM_MISC3, HICK_TO_SCLK | AUTO_STEP, 0);
    modify(CRM_CFG, CRM_CFG_DIV_MASK, 0);
    modify(CRM_CTRL, CRM_CTRL_PLLEN, 0);
}
