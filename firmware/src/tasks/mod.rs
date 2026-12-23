//! The six tasks (`docs/firmware-design.md`, "Software architecture"), each the only owner of its hardware, plus
//! the input sampler that feeds the UI.

#[cfg(not(feature = "flavour-hiram"))]
pub mod aprs;
#[cfg(not(feature = "flavour-hiram"))]
pub mod decode;
#[cfg(not(feature = "flavour-hiram"))]
pub mod dsp;
#[cfg(feature = "flavour-hiram")]
#[path = "dsp_hiram.rs"]
pub mod dsp;
pub mod gps;
// The input sampler and the link are the board's: the RM-08 has no keypad matrix and no cable (its UART4 is the mic),
// so its own files stand in for them, picked by path as `mod board` is (the module paths stay `tasks::input` and
// `tasks::link` on every radio).
#[cfg(all(not(feature = "radio-rm08"), not(feature = "flavour-hiram")))]
pub mod input;
#[cfg(all(not(feature = "radio-rm08"), feature = "flavour-hiram"))]
#[path = "input_hiram.rs"]
pub mod input;
#[cfg(feature = "radio-rm08")]
#[path = "../board/rm08_input.rs"]
pub mod input;
#[cfg_attr(feature = "radio-rm08", path = "../board/rm08_link.rs")]
pub mod link;
/// The RM-08's Bluetooth module (its own task: the RT-950's BT513 is the link task's).
#[cfg(feature = "bt-audio")]
#[path = "../board/rm08_bt.rs"]
pub mod bt08;
pub mod radio;
pub mod restore;
#[cfg(not(feature = "flavour-hiram"))]
pub mod acars;
#[cfg(not(feature = "flavour-hiram"))]
pub mod sstv;
#[cfg(feature = "flavour-hiram")]
pub(crate) mod hiram_ui;
#[cfg(not(feature = "flavour-hiram"))]
pub mod ui;
#[cfg(feature = "flavour-hiram")]
#[path = "ui_hiram.rs"]
pub mod ui;

use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// Boot checks, in the order the boot screen lists them.
pub const CHECK_MCU: u8 = 0;
pub const CHECK_FLASH: u8 = 1;
pub const CHECK_BK0: u8 = 2;
pub const CHECK_BK1: u8 = 3;
pub const CHECK_SI: u8 = 4;
pub const CHECK_CAL: u8 = 5;
/// Six, as the boot screen lists them (decided Oct 6, 2026): MCU, SPI flash, both BK4829s, SI4732, calibration.
pub const CHECKS: usize = 6;

pub const PENDING: u8 = 0;
pub const PASSED: u8 = 1;
pub const FAILED: u8 = 2;
/// Not tested at boot (the SI4732 stays in reset until FM broadcast or HF mode starts it): shown greyed.
pub const UNTESTED: u8 = 3;

/// SELF-5: the SI4732's revision from the boot probe (`SelfTest::si_rev`), written once by the Radio task before
/// its check passes.
pub static SI_REV: [AtomicU8; 5] = [const { AtomicU8::new(0) }; 5];

/// Each check's state, for the boot screen and the self-test (decision 519: the only record of it).
pub static CHECK_STATE: [AtomicU8; CHECKS] = [const { AtomicU8::new(PENDING) }; CHECKS];


/// SAFE-8.3: `make`'s value built in this function's frame, once, and written to `slot` (a static). Built in a
/// task's body instead, a value the task keeps is made on the stack and then moved into the task: that temporary
/// stayed in the task's frame, under every pass and every interrupt level nested on it (the UI task's App and
/// ports: tx-bench's stack check over by 2.3 KB, Dec 20, 2026).
#[inline(never)]
pub fn emplace<T>(slot: &'static mut core::mem::MaybeUninit<T>, make: impl FnOnce() -> T) -> &'static mut T {
    slot.write(make())
}

/// A boot check result, kept for the boot screen ([`CHECK_STATE`]).
pub fn check(index: u8, ok: bool) {
    CHECK_STATE[index as usize].store(if ok { PASSED } else { FAILED }, Relaxed);
}

/// `run` (which never ends) in `room`, whose own value is given up: a task's last act doesn't size its future.
pub fn last<'a, T, F: core::future::Future<Output = !> + 'a>(room: &'static mut T, run: F) -> core::pin::Pin<&'a mut F> {
    const { assert!(size_of::<F>() + align_of::<F>() <= size_of::<T>()) };
    let p = (room as *mut T).cast::<u8>();
    let p = p.wrapping_add(p.align_offset(align_of::<F>())).cast::<F>();
    // SAFETY: `room` is ours for good and holds F with room to align it; its T is forgotten, never dropped or read again;
    // the future is written before it is used and never moves.
    unsafe {
        p.write(run);
        core::pin::Pin::new_unchecked(&mut *p)
    }
}
