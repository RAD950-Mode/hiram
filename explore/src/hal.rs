//! The firmware's HAL files (firmware/src/hal), shared by path, minus three: this image's own [`clock`] (HICK
//! 8 MHz, no PLL: the RM-08's crystal is unchecked), and no `uart` and no `adc` (the image's [`crate::listen`] and
//! [`crate::analog`] are receive-only and plain). Nothing else of the HAL is built in: no audio, no backlight PWM
//! (PB3 is an audio gate on the RM-08), no time driver.
use core::ptr::{read_volatile, write_volatile};

pub mod clock;
#[path = "../../firmware/src/hal/gpio.rs"]
pub mod gpio;
#[path = "../../firmware/src/hal/i2c.rs"]
pub mod i2c;
#[path = "../../firmware/src/hal/irq.rs"]
pub mod irq;
#[path = "../../firmware/src/hal/regs.rs"]
pub mod regs;
#[path = "../../firmware/src/hal/spi.rs"]
pub mod spi;
#[path = "../../firmware/src/hal/sys.rs"]
pub mod sys;
#[path = "../../firmware/src/hal/time.rs"]
pub mod time;
#[path = "../../firmware/src/hal/tone.rs"]
pub mod tone;
#[path = "../../firmware/src/hal/wdt.rs"]
pub mod wdt;

// SAFETY (all five): only called with the address of a memory-mapped peripheral or core register; a volatile
// access there cannot alias any Rust object. (As firmware/src/hal/mod.rs.)
pub fn rd(a: u32) -> u32 {
    unsafe { read_volatile(a as *const u32) }
}
pub fn wr(a: u32, v: u32) {
    unsafe { write_volatile(a as *mut u32, v) }
}
fn rd16(a: u32) -> u16 {
    unsafe { read_volatile(a as *const u16) }
}
fn wr8(a: u32, v: u8) {
    unsafe { write_volatile(a as *mut u8, v) }
}
pub fn modify(a: u32, clear: u32, set: u32) {
    wr(a, rd(a) & !clear | set);
}
/// The firmware's [`modify`] of a register an interrupt also changes (APRS-56.7): inside a critical section.
pub fn modify_shared(a: u32, clear: u32, set: u32) {
    critical_section::with(|_| modify(a, clear, set));
}
