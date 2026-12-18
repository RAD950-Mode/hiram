//! Home's cov tests of Ferrite XL's cards (`ui-rt950xl`): run in this UI's build only (screens::cov's `ui` module, build.rs).


// ---- probes the shared cov tests ask of whichever UI this is (`ui::home::...`) ----

/// Where the held peak's meter sits (cov/home.rs's peak tests): layout 0's on the active card, layout 1's under its
/// settings. Its left and top.
pub(crate) fn meter_at(layout: u8, active: u8) -> (i32, i32) {
    if layout == 0 { (10, crate::screens::home::slot_rect(active, active).0 + 104) } else { (8, 182) }
}

/// HOME-4.1 (cov/home.rs's scanning card): whether a compact card scanning shows its last hit (Ferrite XL's compact cards have no value line: the large card and the Scan screen show it).
pub(crate) const LAST_HIT_ON_COMPACT: bool = false;

/// The held peak's meter's segment pitch (cov/home.rs's peak tests): its segments `pitch` px apart.
pub(crate) fn meter_pitch(layout: u8) -> i32 {
    if layout == 0 { 9 } else { 10 }
}

/// Whether a VFO's header too long beside the state drops its "VFO · " (cov/fm.rs: a broadcast slot's programme type).
pub(crate) const HEAD_DROPS_VFO: bool = true;
