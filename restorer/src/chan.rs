//! What the shared HAL and board (firmware/src) name of the firmware's channels: `clock::for_audio`'s wake, which
//! the restorer never calls, and on the RM-08 the radio's state for its audio gate (`board::speaker`), never keyed here.
//! Nothing else of the firmware's tasks is here.
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::signal::Signal;

pub static TERM_WAKE: Signal<M, ()> = Signal::new();

#[allow(dead_code)] // the RM-08's board file reads it
pub static RF_STATE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
#[allow(dead_code)] // the RM-08's board file reads it
pub const RF_BUSY_KEYED: u8 = 1;
