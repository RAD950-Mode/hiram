//! Satellite mode's data on the radio (chapter 28a): the satellites from the store's SPI flash region (SAT-2,
//! written by Console over the link or by the terminal's `:sat`; `ferrite_store::sats`) and their passes: predicted
//! here with `sat-predict` (SGP4 and the pass predictor, SAT-4, SAT-6), else Console's interpolated tracks (none
//! yet).

use crate::store::Store;
use ferrite_core::sat::data::SatData;
use ferrite_store::sats::StoreSats;

/// The App's satellite data, once at start-up, on the store (a singleton: the store is only read through it).
/// SAFE-8.3: made in this frame and `emplace`d into its static, never in the UI task's: `singleton!` with the value
/// built it there and moved it in, held in the task's frame under every pass (Dec 21, 2026; Hiram's finding).
#[allow(clippy::mut_from_ref)]
#[inline(never)]
pub fn data(store: &'static Store) -> &'static mut dyn SatData {
    use core::mem::MaybeUninit;
    let sats = StoreSats(store);
    #[cfg(feature = "sat-predict")]
    {
        use ferrite_core::sat::data::Live;
        let slot = cortex_m::singleton!(: MaybeUninit<Live<StoreSats<'static, crate::store::Chip, ferrite_app::radio_data::RadioData>>> = MaybeUninit::uninit()).unwrap();
        crate::tasks::emplace(slot, || Live::new(sats))
    }
    #[cfg(not(feature = "sat-predict"))]
    {
        use ferrite_core::sat::track::{NoTracks, Tracks};
        let slot = cortex_m::singleton!(: MaybeUninit<Tracks<StoreSats<'static, crate::store::Chip, ferrite_app::radio_data::RadioData>, NoTracks>> = MaybeUninit::uninit()).unwrap();
        crate::tasks::emplace(slot, || Tracks::new(sats, NoTracks))
    }
}
