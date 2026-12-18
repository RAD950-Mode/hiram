//! The drawing profile (bench builds, the `prof` feature; Oct 23, 2026): cycles each stage of a redraw took, and
//! the big fonts' glyph rows decoded against drawn, summed until the UI task's draw log takes them. Without the
//! feature every call is empty and the clock reads 0.
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

/// A region's drawing run into its recording (DISP-29).
pub const REC: usize = 0;
/// Text in a run-length encoded (big) font, to a band or the panel.
pub const BIG: usize = 1;
/// Text in the other fonts.
pub const TEXT: usize = 2;
/// Masks (the logo, icons).
pub const MASK: usize = 3;
/// A new screen's background (DISP-29's cover).
pub const COVER: usize = 4;
/// Counts, not cycles: the big fonts' glyph rows decoded, and drawn.
pub const ROWS_DECODED: usize = 5;
pub const ROWS_DRAWN: usize = 6;
/// Recorded fills, rounded fills and frames replayed (into bands, or straight to the panel).
pub const FILL: usize = 7;
/// Each band's clear to its background and its send to the panel (the bus).
pub const PUSH: usize = 8;
/// Whole regions drawn in bands, everything in them included.
pub const BANDS: usize = 9;
/// The status bar: its state built, compared, and drawn when it changed.
pub const SBAR: usize = 10;
/// The screen's own drawing (its regions built, compared, drawn), everything under it included.
pub const SCREEN: usize = 11;
/// The hint bar, the quick menu and a popup after the screen.
pub const HINT: usize = 12;
/// Home's cards, each one's whole turn (inside SCREEN): A's, B's and C's, from CARD on.
pub const CARD: usize = 13;
/// Of those, the APRS card's own part below its header (inside CARD).
pub const APRS: usize = 16;
pub const N: usize = 17;

static P: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
/// The cycle counter, a `fn() -> u32` (0: none).
static CLOCK: AtomicUsize = AtomicUsize::new(0);

/// The firmware's cycle counter.
pub fn set_clock(f: fn() -> u32) {
    if cfg!(feature = "prof") {
        CLOCK.store(f as usize, Relaxed);
    }
}

#[inline(always)]
pub fn now() -> u32 {
    if !cfg!(feature = "prof") {
        return 0;
    }
    match CLOCK.load(Relaxed) {
        0 => 0,
        // SAFETY: only `set_clock` stores here, a `fn() -> u32`.
        f => unsafe { core::mem::transmute::<usize, fn() -> u32>(f)() },
    }
}

/// Cycles since `t0` into stage `i`.
#[inline(always)]
pub fn add(i: usize, t0: u32) {
    if cfg!(feature = "prof") {
        P[i].fetch_add(now().wrapping_sub(t0), Relaxed);
    }
}

/// `n` more into count `i`.
#[inline(always)]
pub fn count(i: usize, n: u32) {
    if cfg!(feature = "prof") {
        P[i].fetch_add(n, Relaxed);
    }
}

/// Everything so far, zeroed.
pub fn take() -> [u32; N] {
    core::array::from_fn(|i| P[i].swap(0, Relaxed))
}

/// The draw table (bench builds, Dec 16, 2026): each screen's redraws, its first one after a change of screen apart
/// from its live updates: count, longest and total in microseconds, for the terminal's `draws`. Kept by name (the
/// screen's `&'static str`), [`DRAW_SCREENS`] of them (a screen past the last isn't counted); the UI task is the
/// only writer. 48 rows (1.5 KB of RAM): at 64, Ferrite XL's bench build was 176 B over its stack budget
/// (tools/stackcheck.py).
pub const DRAW_SCREENS: usize = 48;
struct DrawRow {
    name: core::sync::atomic::AtomicPtr<u8>,
    len: AtomicU32,
    /// [new, live] x [count, longest us, total us]
    t: [[AtomicU32; 3]; 2],
}
static DRAWS: [DrawRow; DRAW_SCREENS] = [const {
    DrawRow { name: core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()), len: AtomicU32::new(0), t: [const { [const { AtomicU32::new(0) }; 3] }; 2] }
}; DRAW_SCREENS];

/// One redraw of screen `name` that took `us`; `new`: the first after a change of screen.
pub fn draw_note(name: &'static str, new: bool, us: u32) {
    if !cfg!(feature = "prof") {
        return;
    }
    let p = name.as_ptr() as *mut u8;
    let Some(r) = DRAWS.iter().find(|r| r.name.load(Relaxed) == p).or_else(|| {
        let r = DRAWS.iter().find(|r| r.name.load(Relaxed).is_null())?;
        r.len.store(name.len() as u32, Relaxed);
        r.name.store(p, Relaxed);
        Some(r)
    }) else { return };
    let t = &r.t[!new as usize];
    t[0].fetch_add(1, Relaxed);
    t[1].fetch_max(us, Relaxed);
    t[2].fetch_add(us, Relaxed);
}

/// Row `i` of the draw table: its screen, and [new, live] x [count, longest us, total us]; None past the last.
pub fn draw_row(i: usize) -> Option<(&'static str, [[u32; 3]; 2])> {
    let r = DRAWS.get(i)?;
    let p = r.name.load(Relaxed);
    if p.is_null() {
        return None;
    }
    // SAFETY: `draw_note` stores only a `&'static str`'s pointer, its length first.
    let name = unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(p, r.len.load(Relaxed) as usize)) };
    Some((name, core::array::from_fn(|k| core::array::from_fn(|j| r.t[k][j].load(Relaxed)))))
}

/// The draw table emptied.
pub fn draw_clear() {
    for r in &DRAWS {
        r.name.store(core::ptr::null_mut(), Relaxed);
        r.t.iter().flatten().for_each(|a| a.store(0, Relaxed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cycles() -> u32 {
        1_000
    }

    /// With the feature (bench builds), cycles since a start and counts are summed per stage until taken, then
    /// start again from 0; without it the clock reads 0 and nothing is kept. (Other tests draw at the same time
    /// and may add to the sums, never take from them.)
    #[test]
    fn stages_sum_until_taken() {
        set_clock(cycles);
        let t0 = now();
        add(COVER, t0.wrapping_sub(7));
        count(ROWS_DECODED, u32::MAX / 4);
        count(ROWS_DECODED, 3);
        let p = take();
        if cfg!(feature = "prof") {
            assert_eq!(t0, 1_000);
            assert!(p[COVER] >= 7 && p[ROWS_DECODED] >= u32::MAX / 4 + 3);
            assert!(take()[ROWS_DECODED] < u32::MAX / 4, "taking zeroes them");
        } else {
            assert_eq!((t0, p), (0, [0; N]));
        }
    }
}
