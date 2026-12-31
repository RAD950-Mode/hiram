//! The UI transfers exclusive access to the static burst to DSP. The guard remains
//! locked through playback, including across awaits. No critical section spans audio work.
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::mutex::{Mutex, MutexGuard};
use embassy_sync::signal::Signal;
use ferrite_core::audio::BURST_MAX;

/// KISS-14 (decision 516): what one key-up sends: one frame (ours, or a KISS client's), or a KISS client's frames
/// back to back, each after its 2-byte length (`ferrite_core::audio::burst_push`), [`BURST_MAX`] bytes at most.
pub struct Burst {
    pub len: u16,
    /// The flags ahead of it, in 10 ms (the TX delay: KISS's, or 0 5 9 3's).
    pub txdelay_10ms: u8,
    /// FX.25 check bytes (16, 32, 64) for a frame alone, or 0 for plain AX.25 (APRS-45).
    pub fx25: u8,
    /// The AFSK level (APRS-49: 0 Low, 1 Mid, 2 High).
    pub level: u8,
    pub b: [u8; BURST_MAX],
}

pub struct BurstSlot {
    data: Mutex<M, Burst>,
    pub(super) go: Signal<M, MutexGuard<'static, M, Burst>>,
}

impl BurstSlot {
    pub fn free(&self) -> bool {
        self.data.try_lock().is_ok()
    }

    /// Assemble a candidate for later transmission, without starting playback.
    pub fn write<R>(&self, f: impl FnOnce(&mut Burst) -> R) -> Option<R> {
        let mut guard = self.data.try_lock().ok()?;
        Some(f(&mut guard))
    }

    /// Launch only after a successful fill. A queued guard also excludes all
    /// writers, so a second submission cannot overwrite a pending signal.
    pub fn publish<R>(&'static self, fill: impl FnOnce(&mut Burst) -> Option<R>) -> Option<R> {
        let mut guard = self.data.try_lock().ok()?;
        let result = fill(&mut guard)?;
        self.go.signal(guard);
        Some(result)
    }
}

pub static AFSK_TX: BurstSlot = BurstSlot {
    data: Mutex::new(Burst { len: 0, txdelay_10ms: 0, fx25: 0, level: 0, b: [0; BURST_MAX] }),
    go: Signal::new(),
};
