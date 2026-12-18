//! The way into the stock bootloader after a reset, for the RM-08's images that answer 'U' over USB (the firmware's
//! link task, `rm08_link.rs`, and the reader image, `reader/src/rm08.rs`): a flag in RAM the start-up doesn't clear,
//! a reset, then at the next start, before anything else, stock's jump.

/// Set in RAM the start-up doesn't clear, then a reset: the next start jumps to the bootloader before anything else
/// ([`bootloader_if_asked`]). Two words, the second the first's complement, so a power-on's random RAM can't match.
#[link_section = ".uninit.USBBOOT"]
static mut BOOT_FLAG: core::mem::MaybeUninit<[u32; 2]> = core::mem::MaybeUninit::uninit();
const BOOT_MAGIC: u32 = 0x5542_4F4F; // "UBOO"

/// The flag set, then a reset: the next start jumps to the bootloader ([`bootloader_if_asked`]). The caller has the
/// radio quiet and off the USB bus first, interrupts off.
#[allow(dead_code)] // the reader jumps without a reset (jump_into_bootloader)
pub fn reset_into_bootloader() -> ! {
    // SAFETY: interrupts are off and nothing else touches the flag; volatile so the write is made before the reset.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(BOOT_FLAG).cast::<[u32; 2]>(), [BOOT_MAGIC, !BOOT_MAGIC]) };
    crate::hal::sys::reboot()
}

/// The two front keys the bootloader reads at its start (its 0x080007EC): both low (held) and it stays for an update;
/// otherwise it starts the app again. It has no other way in (no RAM flag; stock's own 'U' jump comes straight back).
const UPDATE_KEYS: [crate::hal::gpio::Pin; 2] =
    [crate::hal::gpio::pin(crate::hal::gpio::GPIOC, 1), crate::hal::gpio::pin(crate::hal::gpio::GPIOC, 3)];
/// GPIOx_WPR, the port's configuration lock: once set, a pin's mode can't change until the next reset.
const GPIO_WPR: u32 = 0x18;

/// The first thing `board::init` does: after [`reset_into_bootloader`]'s reset, the flag cleared, the two update keys
/// set to analog and locked as in [`jump_into_bootloader`], then [`jump`]. Returns at once on any other start. On the
/// RM-08 that reset already drops the power hold (the bootloader runs first and sets PC15 only ~100 ms later), so the
/// radio switches off unless the knob is held: kept for the firmware, whose watchdog only a reset stops (a decision
/// for the RM-08's 'U'); the reader jumps without a reset. The bootloader itself is never written: it is only started.
pub fn bootloader_if_asked() {
    // SAFETY: start-up, interrupts masked, nothing else running; the flag's RAM is never initialised, so it is read
    // as plain words (any value is valid).
    let asked = unsafe {
        let f = core::ptr::addr_of_mut!(BOOT_FLAG).cast::<[u32; 2]>();
        let v = core::ptr::read_volatile(f);
        core::ptr::write_volatile(f, [0, 0]);
        v == [BOOT_MAGIC, !BOOT_MAGIC]
    };
    if !asked {
        return;
    }
    // After a reset the radio is already losing power (PC15 dropped while the bootloader ran first): this path is
    // kept for the firmware, whose watchdog only a reset stops; the reader uses [`jump_into_bootloader`].
    for k in UPDATE_KEYS {
        k.config(crate::hal::gpio::Mode::Analog);
    }
    let mask = UPDATE_KEYS.iter().fold(0u32, |m, k| m | 1 << k.n);
    let wpr = (crate::hal::gpio::GPIOC + GPIO_WPR) as *mut u32;
    // SAFETY: GPIOC's lock key sequence; it freezes PC1 and PC3 as just set.
    unsafe {
        core::ptr::write_volatile(wpr, 1 << 16 | mask);
        core::ptr::write_volatile(wpr, mask);
        core::ptr::write_volatile(wpr, 1 << 16 | mask);
        let _ = core::ptr::read_volatile(wpr);
        let _ = core::ptr::read_volatile(wpr);
    }
    jump()
}

/// The reader's way into the bootloader, with no reset: a reset on the RM-08 drops PC15, the power hold, until the
/// bootloader sets it ~100 ms later, and the radio switches off unless the knob is held (bench, Dec 7, 2026; the
/// bootloader's hand-off to the app, 0x08002680, resets every GPIO port the same way, which is why stock's own 'U'
/// switches the radio off). So this jumps straight from the running image, with the GPIO ports (PC15 high) kept:
///
/// 1. interrupts and SysTick off, every NVIC line cleared (`sys::quiesce`), DMA1/DMA2 clocks off;
/// 2. every APB1 peripheral and every APB2 one but IOMUX and GPIOA-E reset (the bootloader starts what it uses);
/// 3. D+ (PA12) released to an input, the USB block taking it again when the bootloader starts it;
/// 4. PC1 and PC3, the two update keys, set to analog and locked (GPIOx_WPR): in analog mode a pin's input register
///    reads 0 and nothing is driven, so the bootloader's key check (0x080007EC) reads both keys held, while its own
///    port set-up (pulled-up inputs, 0x08001D24) can't change their mode; its pull-up write to the output register
///    does nothing in analog mode. The lock lasts until the next reset (the one after the update);
/// 5. the jump as a power-on leaves the core (VTOR, CONTROL, MSP, interrupts unmasked).
///
/// Only for an image that never started the independent watchdog (the reader): nothing stops it but a reset, and the
/// bootloader doesn't feed it. The bootloader is only started, never written.
#[allow(dead_code)]
pub fn jump_into_bootloader() -> ! {
    use crate::hal::gpio::{pin, Mode, GPIOA, GPIOC};
    const CRM: u32 = 0x4002_1000;
    const APB2RST: u32 = CRM + 0x0C;
    const APB1RST: u32 = CRM + 0x10;
    const AHBEN: u32 = CRM + 0x14;
    const KEEP_APB2: u32 = 0x7D; // IOMUX (bit 0) and GPIOA-E (bits 2-6)
    cortex_m::interrupt::disable();
    crate::hal::sys::quiesce();
    // SAFETY: CRM registers on this MCU; interrupts are off and nothing else runs.
    unsafe {
        let w = |a: u32, v: u32| core::ptr::write_volatile(a as *mut u32, v);
        let r = |a: u32| core::ptr::read_volatile(a as *const u32);
        w(AHBEN, r(AHBEN) & !0b11);
        w(APB1RST, 0xFFFF_FFFF);
        w(APB1RST, 0);
        w(APB2RST, !KEEP_APB2);
        w(APB2RST, 0);
    }
    pin(GPIOA, 12).config(Mode::InFloat);
    for k in UPDATE_KEYS {
        k.config(Mode::Analog);
    }
    let mask = UPDATE_KEYS.iter().fold(0u32, |m, k| m | 1 << k.n);
    let wpr = (GPIOC + GPIO_WPR) as *mut u32;
    // SAFETY: GPIOC's lock key sequence (1+mask, 0+mask, 1+mask, read, read); it freezes PC1 and PC3 as just set.
    unsafe {
        core::ptr::write_volatile(wpr, 1 << 16 | mask);
        core::ptr::write_volatile(wpr, mask);
        core::ptr::write_volatile(wpr, 1 << 16 | mask);
        let _ = core::ptr::read_volatile(wpr);
        let _ = core::ptr::read_volatile(wpr);
    }
    jump()
}

/// The jump itself, as a power-on leaves the core: VTOR at the bootloader's table (0x08000000), CONTROL cleared, MSP
/// and the reset vector from that table, interrupts unmasked (every NVIC line and SysTick are already off). Out of
/// line, so an image holds it once (tools/reader_check.py looks for exactly one).
#[inline(never)]
fn jump() -> ! {
    // SAFETY: the jump never returns; the vector table at 0x08000000 is the bootloader's (MSP, reset vector).
    unsafe {
        core::arch::asm!(
            "cpsid i",
            "mov.w r2, #0x08000000",
            "ldr r3, =0xE000ED08",
            "str r2, [r3]",
            "dsb",
            "isb",
            "ldr r0, [r2, #4]",
            "movs r1, #0",
            "msr CONTROL, r1",
            "ldr r1, [r2, #0]",
            "msr MSP, r1",
            "cpsie i",
            "blx r0",
            "2:",
            "b 2b",
            options(noreturn)
        )
    }
}
