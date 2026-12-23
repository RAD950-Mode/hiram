//! Changing bytes that are already written: NOR can only clear bits, so the record's 4 KB sector is rewritten,
//! through a scratch sector so that a power cut leaves the old sector or the new one, never half of each.
//!
//! 1. A scratch sector gets the sector's new content (its first [`FOOTER_AT`] bytes), then a footer: where it
//!    goes and the content's CRC. The footer goes last, so a cut before it leaves the target untouched.
//! 2. The target is erased and the scratch copied into it.
//! 3. The scratch sector is erased.
//!
//! Sectors in a row whose records move from one into the next go together ([`rewrite_run`]): every scratch copy, then
//! every footer, then every sector copied back. A cut leaves them all as they were or all new ([`recover`]).
//!
//! The scratch sectors are a ring of 32 (`SCRATCH_RING`, decision 227), each rewrite taking the next, so each
//! takes a 32nd of the erases one sector used to take; where the ring starts moves on every power-on. At mount,
//! [`recover`] finds a valid footer in the ring and finishes step 2 (it can be repeated any number of times),
//! then erases that sector. A scratch sector a cut left
//! half filled, without its footer, is erased when its turn comes. Every data sector leaves its last 32 bytes
//! free, which is where the footer fits.

use crate::io::Flash;
use crate::{crc16, u16_at, u32_at, Crc32, Nor, Result, PAGE, SECTOR};
use ferrite_core::layout::{APRS, CHANNELS, CONTACTS, EVENT_LOG, HEARD, MESSAGES, PAGER_NAMES, PRESETS, SATELLITES, SCRATCH_RING, TRIMS, WAYPOINTS, ZONES};

/// The content a sector can hold; the footer sits after it in the scratch sector.
pub const FOOTER_AT: u32 = SECTOR - 32;
const MAGIC: u32 = 0x5243_5346; // "FSCR"

/// Rewrites `target`'s sector: `edit(offset, bytes)` changes each piece of its current content.
pub fn rewrite<N: Nor>(f: &Flash<N>, target: u32, edit: &dyn Fn(u32, &mut [u8])) -> Result {
    let s = f.scratch_next();
    let crc = fill(f, s, target, edit)?;
    foot(f, s, target, crc)?;
    // From here the scratch copy is the sector: readers see it while the target is erased and refilled.
    copy_shown(f, s, target)?;
    f.erase(s)
}

/// Rewrites the `n` sectors from `target` on (fewer than the ring has, ending with the last of its list that holds
/// anything) as one: `edit(offset from target, bytes)`, called in address order. The same erases and programs as `n`
/// rewrites; the old content stays readable until every new one is in the ring.
pub fn rewrite_run<N: Nor>(f: &Flash<N>, target: u32, n: u32, edit: &dyn Fn(u32, &mut [u8])) -> Result {
    let first = f.scratch_next();
    for k in 0..n {
        let s = if k == 0 { first } else { f.scratch_next() };
        fill(f, s, target + k * SECTOR, &|o, piece| edit(k * SECTOR + o, piece))?;
    }
    // The k-th's scratch sector: the ring's places in a row, wrapping
    let at = |k: u32| SCRATCH_RING.start + (first - SCRATCH_RING.start + k * SECTOR) % SCRATCH_RING.len() as u32;
    for k in 0..n {
        foot(f, at(k), target + k * SECTOR, f.crc(at(k), FOOTER_AT)?)?;
    }
    for k in 0..n {
        copy_shown(f, at(k), target + k * SECTOR)?;
    }
    for k in 0..n {
        f.erase(at(k))?;
    }
    Ok(())
}

/// Step 1's content: scratch sector `s` gets `target`'s, as `edit` changes it; its CRC.
#[inline(never)] // the page buffer isn't kept while the copy back (with its own) runs
fn fill<N: Nor>(f: &Flash<N>, s: u32, target: u32, edit: &dyn Fn(u32, &mut [u8])) -> Result<u32> {
    if !f.blank(s, SECTOR)? {
        f.erase(s)?;
    }
    let mut crc = Crc32::new();
    let mut buf = [0u8; PAGE as usize];
    let mut off = 0;
    while off < FOOTER_AT {
        let n = (FOOTER_AT - off).min(PAGE) as usize;
        f.raw_read(target + off, &mut buf[..n])?;
        edit(off, &mut buf[..n]);
        crc.update(&buf[..n]);
        f.program(s + off, &buf[..n])?;
        off += n as u32;
    }
    Ok(crc.get())
}

/// Step 1's footer.
fn foot<N: Nor>(f: &Flash<N>, s: u32, target: u32, crc: u32) -> Result {
    let mut foot = [0u8; 14];
    foot[..4].copy_from_slice(&MAGIC.to_le_bytes());
    foot[4..8].copy_from_slice(&target.to_le_bytes());
    foot[8..12].copy_from_slice(&crc.to_le_bytes());
    let c = crc16(&foot[..12]);
    foot[12..14].copy_from_slice(&c.to_le_bytes());
    f.program(s + FOOTER_AT, &foot)
}

/// Step 2, readers sent to the scratch copy meanwhile.
fn copy_shown<N: Nor>(f: &Flash<N>, s: u32, target: u32) -> Result {
    f.redirect(target, s);
    let r = copy_back(f, s, target);
    f.end_redirect();
    r
}

fn copy_back<N: Nor>(f: &Flash<N>, from: u32, target: u32) -> Result {
    f.erase(target)?;
    f.copy(from, target, FOOTER_AT)
}

/// A sector the scratch copy may go to.
fn data_sector(t: u32) -> bool {
    t.is_multiple_of(SECTOR) && [CHANNELS, ZONES, PRESETS, TRIMS, APRS, EVENT_LOG, WAYPOINTS, CONTACTS, HEARD, MESSAGES, SATELLITES, PAGER_NAMES].iter().any(|r| r.contains(&t))
}

/// Where scratch sector `s`'s copy goes, if it is whole (its footer and its content's CRC good).
fn pending<N: Nor>(f: &Flash<N>, s: u32) -> Result<Option<u32>> {
    let mut foot = [0u8; 14];
    f.raw_read(s + FOOTER_AT, &mut foot)?;
    let target = u32_at(&foot, 4);
    let valid = u32_at(&foot, 0) == MAGIC && u16_at(&foot, 12) == crc16(&foot[..12]) && data_sector(target) && f.crc(s, FOOTER_AT)? == u32_at(&foot, 8);
    Ok(valid.then_some(target))
}

/// Finishes a rewrite a power cut stopped (before anything else is read): any scratch sector with a valid footer is
/// copied to its target if they differ; then they are erased, so a cut in here finds them all again.
///
/// A run ([`rewrite_run`]) cut between its footers isn't finished: it is left undone. It is told by its list (a run
/// ends with the list) going on in the sector after the last one with a footer, and the sector it would change still
/// whole: nothing was copied yet. (A lone rewrite that looks so hadn't begun its erase: undone just as well.)
pub fn recover<N: Nor>(f: &Flash<N>) -> Result {
    let mut found = 0u32; // a bit a scratch sector
    let mut last = [0u32; PACKED.len()];
    for s in SCRATCH_RING.step_by(SECTOR as usize) {
        if let Some(t) = pending(f, s)? {
            found |= bit(s);
            for (l, _) in last.iter_mut().zip(PACKED).filter(|(_, r)| r.contains(&t)) {
                *l = t.max(*l);
            }
        }
    }
    // Plain loops: tools/stackcheck.py follows the waits by function name
    for s in SCRATCH_RING.step_by(SECTOR as usize) {
        if found & bit(s) == 0 {
            continue;
        }
        let Some(t) = pending(f, s)? else { continue };
        if f.same(s, t, FOOTER_AT)? {
            continue;
        }
        let mut undone = false;
        for (&l, r) in last.iter().zip(PACKED) {
            undone |= r.contains(&t) && l + SECTOR < r.end && crate::logs::holds(f, l + SECTOR, 1)? && crate::logs::holds(f, t, crate::logs::WP_PER)?;
        }
        if !undone {
            copy_back(f, s, t)?;
        }
    }
    for s in SCRATCH_RING.step_by(SECTOR as usize) {
        if found & bit(s) != 0 {
            f.erase(s)?;
        }
    }
    Ok(())
}
/// Scratch sector `s`'s bit in `recover`'s `found`.
const fn bit(s: u32) -> u32 {
    1 << ((s - SCRATCH_RING.start) / SECTOR)
}
const PACKED: [core::ops::Range<u32>; 2] = [WAYPOINTS, CONTACTS];
const _: () = assert!(SCRATCH_RING.end - SCRATCH_RING.start == 32 * SECTOR); // `found`'s bits; a run fits (16 at most)
