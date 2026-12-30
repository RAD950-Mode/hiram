//! Zones without a zone map (decision 333, CHAN-35, CHAN-36): the store keeps no zone per channel in RAM. It keeps
//! the member list of each slot's zone ([`Members`]: up to [`ZONE_CAP`] channel numbers in number order, one list
//! shared by slots on the same zone), built by one pass over the channel records when a slot takes a zone no list
//! has, and kept right by every channel write after that. Everything else pages through flash:
//!
//! - Every zone's channel count is in RAM ([`Counts`], 576 bytes, CHAN-36.1), so no channel write counts a zone by
//!   a pass over the records, whatever order the zones come in (ferrite#780: 3,490 passes, about 3 minutes, for 4,000
//!   channels in 510 zones). It is in the zone's record too (bytes 24-25): a write that moves a channel in or out
//!   of a zone marks the zone's sector, and the marked sectors are rewritten with their zones' counts, once each,
//!   when the writes have stopped for [`crate::store::SAVE_DELAY_MS`] (and at power off).
//! - The mount counts every zone in one pass and marks the sectors that hold a wrong count, so one a power cut left
//!   behind is put right.
//! - The i-th channel of a zone with no list, of no zone, or of all channels ([`FlashStore::nth`]) is found by
//!   walking the records from a cursor kept per kind (the last one found), so a list drawn row by row, or stepped
//!   one at a time, reads only the records between. Each record is first looked at by its zone's low byte and its
//!   squelch byte (two bytes: erased reads 0xFF), and read whole only when it may be one.

use crate::records::*;
use crate::store::FlashStore;
use crate::{Nor, Result};
use core::cell::Cell;
use ferrite_app::chan::{ZoneId, MAX_CHANNELS, MAX_ZONES, NO_ZONE, ZONE_CAP};
use ferrite_app::data::Data;

/// A key for "every channel" (the All view): not a zone, not "no zone", not Local.
pub const ALL: ZoneId = 0xFFFD;
/// Channel records to a flash read in a pass over many ([`FlashStore::each_ch`]).
const CH_RUN: u16 = 6;
/// A list no zone has, and a record with no channel.
pub const FREE: ZoneId = 0xFFFC;

/// Every zone's channel count, 9 bits each (a zone holds up to 256, CHAN-35): the low 8, then the ninths, a bit a
/// zone. [`Counts::MANY`] stands for itself and anything above (a zone a damaged or foreign image overfilled): it
/// stays until the next mount, and that zone is counted by a pass when asked.
pub struct Counts {
    lo: [Cell<u8>; MAX_ZONES as usize],
    hi: [Cell<u8>; MAX_ZONES as usize / 8],
}

impl Counts {
    pub const MANY: u16 = 0x1FF;

    pub const fn new() -> Counts {
        Counts { lo: [const { Cell::new(0) }; MAX_ZONES as usize], hi: [const { Cell::new(0) }; MAX_ZONES as usize / 8] }
    }

    /// Zone `z`'s count (a zone there can be).
    pub fn get(&self, z: ZoneId) -> u16 {
        let z = z as usize;
        self.lo[z].get() as u16 | ((self.hi[z / 8].get() >> (z % 8)) as u16 & 1) << 8
    }

    pub fn set(&self, z: ZoneId, n: u16) {
        let (z, n) = (z as usize, n.min(Self::MANY));
        let (h, bit) = (&self.hi[z / 8], 1 << (z % 8));
        self.lo[z].set(n as u8);
        h.set(if n > 0xFF { h.get() | bit } else { h.get() & !bit });
    }

    /// A channel in (`true`) or out.
    fn step(&self, z: ZoneId, more: bool) {
        let n = self.get(z);
        if n != Self::MANY {
            self.set(z, if more { n + 1 } else { n.saturating_sub(1) });
        }
    }

    pub fn clear(&self) {
        self.lo.iter().chain(&self.hi).for_each(|c| c.set(0));
    }
}

impl Default for Counts {
    fn default() -> Self {
        Self::new()
    }
}

/// One slot zone's channel numbers, in number order. `over`: the zone had more than [`ZONE_CAP`] (only "no zone"
/// can), so the list isn't used and that zone pages through flash like any other.
#[derive(Clone, Copy)]
pub struct Members {
    pub zone: ZoneId,
    pub n: u16,
    pub over: bool,
    /// Two numbers in three bytes (a channel number is under 4,096).
    nums: [u8; ZONE_CAP as usize / 2 * 3],
}

impl Members {
    pub const EMPTY: Members = Members { zone: FREE, n: 0, over: false, nums: [0; ZONE_CAP as usize / 2 * 3] };

    /// An empty list for `zone`, built as all zeros and then given its zone: copied from [`Members::EMPTY`] it was a
    /// 518-byte constant in slow flash (flash audit, Nov 1, 2026).
    pub const fn empty(zone: ZoneId) -> Members {
        let mut m = Members { zone: 0, n: 0, over: false, nums: [0; ZONE_CAP as usize / 2 * 3] };
        m.zone = zone;
        m
    }

    /// The `i`th number, and `v` put there.
    fn at(&self, i: usize) -> u16 {
        let b = &self.nums[i / 2 * 3..][..3];
        if i.is_multiple_of(2) { b[0] as u16 | (b[1] as u16 & 15) << 8 } else { b[1] as u16 >> 4 | (b[2] as u16) << 4 }
    }

    fn put(&mut self, i: usize, v: u16) {
        const { assert!(MAX_CHANNELS <= 1 << 12 && ZONE_CAP.is_multiple_of(2)) };
        let b = &mut self.nums[i / 2 * 3..][..3];
        if i.is_multiple_of(2) {
            (b[0], b[1]) = (v as u8, b[1] & 0xF0 | (v >> 8) as u8);
        } else {
            (b[1], b[2]) = (b[1] & 15 | (v << 4) as u8, (v >> 4) as u8);
        }
    }

    fn find(&self, num: u16) -> core::result::Result<usize, usize> {
        let (mut lo, mut hi) = (0, self.n as usize);
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.at(mid) {
                v if v == num => return Ok(mid),
                v if v < num => lo = mid + 1,
                _ => hi = mid,
            }
        }
        Err(lo)
    }

    /// Whether it answers for `zone` now.
    pub fn holds(&self, zone: ZoneId) -> bool {
        self.zone == zone && !self.over
    }

    fn insert(&mut self, num: u16) {
        if let Err(i) = self.find(num) {
            if self.n == ZONE_CAP {
                self.over = true;
                return;
            }
            for k in (i..self.n as usize).rev() {
                self.put(k + 1, self.at(k));
            }
            self.put(i, num);
            self.n += 1;
        }
    }

    fn remove(&mut self, num: u16) {
        if let Ok(i) = self.find(num) {
            for k in i + 1..self.n as usize {
                self.put(k - 1, self.at(k));
            }
            self.n -= 1;
        }
    }

    /// Where `num` is in the list (its position in the zone, CHAN-10).
    pub fn pos(&self, num: u16) -> Option<u16> {
        self.find(num).ok().map(|i| i as u16)
    }

    pub fn get(&self, i: u16) -> Option<u16> {
        (i < self.n).then(|| self.at(i as usize))
    }
}

/// A cursor: under `key`, member number `i` is channel `num`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct At {
    pub key: ZoneId,
    pub i: u16,
    pub num: u16,
}

/// Cursors for the zones with no list: a scan asks for a channel on each band ahead of where it is while the screen shows
/// the one it is on, and one cursor went back and forth between them, a record read a step.
pub(crate) const CURSORS: usize = 3;

impl At {
    pub const NONE: At = At { key: FREE, i: 0, num: 0 };

    /// The cursor once channel `num` has gone from zone key `old` to `new`.
    fn after(self, num: u16, old: ZoneId, new: ZoneId) -> At {
        let on = |z: ZoneId| z == self.key || self.key == ALL && z != FREE;
        match (on(old), on(new)) {
            (a, b) if self.key == FREE || a == b || num > self.num => self,
            (true, _) if num == self.num => At::NONE,
            (true, _) => At { i: self.i - 1, ..self },
            _ => At { i: self.i + 1, ..self },
        }
    }
}

/// What a zone key means for a channel record's zone: a zone past the last there can be counts as none.
pub fn zkey(z: ZoneId) -> ZoneId {
    if z < MAX_ZONES { z } else { NO_ZONE }
}

impl<N: Nor, D: Data> FlashStore<N, D> {
    /// Bytes 18 and 19 of channel `num`'s record: its zone's low byte and its squelch (both 0xFF when erased; a
    /// channel's squelch is 0-10).
    fn peek(&self, num: u16) -> [u8; 2] {
        let mut b = [0xFFu8; 2];
        if self.ok() {
            let _ = self.f.read(ch_addr(num) + CH_ZONE_LO as u32, &mut b);
        }
        b
    }

    /// Nothing is stored at `num` (its squelch byte erased): no need to read the whole record.
    pub(crate) fn peek_empty(&self, num: u16) -> bool {
        self.peek(num)[1] == 0xFF
    }

    /// Few of the channel slots hold one, so a pass over them all looks before it reads a record; with most of them
    /// held the look is only a second read each (CHAN-29.2).
    pub(crate) fn sparse(&self) -> bool {
        self.count.get() < MAX_CHANNELS / 4
    }

    /// Channel `num`'s record, if it holds a channel under `key` (a zone, no zone, or [`ALL`]).
    pub(crate) fn member(&self, key: ZoneId, num: u16) -> Option<[u8; CH_LEN]> {
        // most of the records are this key's: the look would be a second read of nearly each
        let most = key == NO_ZONE && self.loose.get() > MAX_CHANNELS / 2;
        if key != ALL && !most || self.sparse() {
            let [lo, sq] = self.peek(num);
            if sq == 0xFF || key != ALL && lo != key as u8 {
                return None;
            }
        }
        let b = self.read_ch(num);
        (ch_valid(&b) && (key == ALL || zkey(ch_zone(&b)) == key)).then_some(b)
    }

    /// The zone key of the channel at `num` ([`FREE`]: none there).
    pub(crate) fn key_of(&self, num: u16) -> ZoneId {
        if self.peek(num)[1] == 0xFF {
            return FREE;
        }
        let b = self.read_ch(num);
        if ch_valid(&b) { zkey(ch_zone(&b)) } else { FREE }
    }

    /// Channels under `key` by one pass over the records (a zone of [`Counts::MANY`] or more).
    pub(crate) fn tally(&self, key: ZoneId) -> u16 {
        ferrite_core::flashstats::add(&ferrite_core::flashstats::PASSES, 1);
        (0..MAX_CHANNELS).filter(|&n| self.member(key, n).is_some()).count() as u16
    }

    /// The list holding `zone`, if one does.
    fn list_of(&self, zone: ZoneId) -> Option<usize> {
        self.lists.borrow().iter().position(|l| l.holds(zone))
    }

    /// The i-th channel under `key` (number order): from the slot list holding it, or found in flash from the
    /// nearest of its cursor, the first number and the last.
    pub(crate) fn nth(&self, key: ZoneId, i: u16) -> Option<(u16, [u8; CH_LEN])> {
        if let Some(k) = self.list_of(key) {
            let num = self.lists.borrow()[k].get(i)?;
            let b = self.read_ch(num);
            return ch_valid(&b).then_some((num, b));
        }
        let len = self.zone_len_of(key);
        if i >= len {
            return None;
        }
        // (index, number) to walk from, the nearest to `i`: index -1 before number 0, `len` after the last number,
        // or the cursor
        let dist = |p: (i32, i32)| (p.0 - i as i32).unsigned_abs();
        let mut from = (-1i32, -1i32);
        if dist((len as i32, 0)) < dist(from) {
            from = (len as i32, MAX_CHANNELS as i32);
        }
        // the nearest cursor on this key; one far off stays where it is
        let z = &self.at_zone;
        let far = |c: &Cell<At>| if c.get().key == key { dist((c.get().i as i32, 0)) } else { u32::MAX };
        let k = (0..CURSORS).min_by_key(|&k| far(&z[k])).unwrap_or(0);
        let c = if key == ALL { self.at_all.get() } else { z[k].get() };
        let cur = if key == ALL {
            &self.at_all
        } else {
            // to the front, the one used longest ago out when this isn't near any
            for j in (1..=if far(&z[k]) > 32 { CURSORS - 1 } else { k }).rev() {
                z[j].set(z[j - 1].get());
            }
            z[0].set(c);
            &z[0]
        };
        if c.key == key && c.num < MAX_CHANNELS && c.i < len && dist((c.i as i32, 0)) <= dist(from) {
            // (a tie is the cursor's: a list's last channel was as near its end, and that a walk from the last record)
            from = (c.i as i32, c.num as i32);
        }
        if from.0 == i as i32 {
            if let Some(b) = self.member(key, from.1 as u16) {
                return Some((from.1 as u16, b));
            }
            from = (-1, -1); // the cursor is stale: from the start
        }
        let (mut j, mut n) = from;
        let up = j < i as i32;
        loop {
            n += if up { 1 } else { -1 };
            if !(0..MAX_CHANNELS as i32).contains(&n) {
                cur.set(At::NONE);
                return None;
            }
            if let Some(b) = self.member(key, n as u16) {
                j += if up { 1 } else { -1 };
                if j == i as i32 {
                    cur.set(At { key, i, num: n as u16 });
                    return Some((n as u16, b));
                }
            }
        }
    }

    /// Where channel `num` (under `key`) is among `key`'s channels: from a list, else by counting those below it.
    pub(crate) fn rank(&self, key: ZoneId, num: u16) -> u16 {
        if let Some(k) = self.list_of(key) {
            if let Some(p) = self.lists.borrow()[k].pos(num) {
                return p;
            }
        }
        // from the nearer end when the total is known: a channel in no zone can have 3,999 before it (LINK-68)
        let known = key >= MAX_ZONES || self.counts.get(key) != Counts::MANY;
        let mut n = 0;
        let mut one = |_: u16, b: &[u8; CH_LEN]| n += (ch_valid(b) && (key == ALL || zkey(ch_zone(b)) == key)) as u16;
        if num <= MAX_CHANNELS / 2 || !known {
            self.each_ch(0, num, &mut one);
            n
        } else {
            self.each_ch(num, MAX_CHANNELS, &mut one);
            self.zone_len_of(key).saturating_sub(n)
        }
    }

    /// The channel records `from..to` (no higher than [`MAX_CHANNELS`]) to `f`, [`CH_RUN`] to a flash read: a read each
    /// is most of what a pass over a full table costs.
    #[inline(never)] // its buffer in its own frame
    pub(crate) fn each_ch(&self, from: u16, to: u16, f: &mut dyn FnMut(u16, &[u8; CH_LEN])) {
        let mut b = [[0xFFu8; CH_LEN]; CH_RUN as usize];
        let mut num = from;
        while num < to {
            // records are back to back only inside a sector
            let k = CH_RUN.min(to - num).min(CH_PER_SECTOR as u16 - num % CH_PER_SECTOR as u16);
            let run = &mut b[..k as usize];
            if !self.ok() || self.f.read(ch_addr(num), run.as_flattened_mut()).is_err() {
                run.fill([0xFF; CH_LEN]);
            }
            for (i, r) in run.iter().enumerate() {
                f(num + i as u16, r);
            }
            num += k;
        }
    }

    /// How many channels are under `key`: [`ALL`], no zone, or a zone.
    pub(crate) fn zone_len_of(&self, key: ZoneId) -> u16 {
        match key {
            ALL => self.count.get(),
            NO_ZONE => self.loose.get(),
            k if k >= MAX_ZONES => 0,
            k => match self.counts.get(k) {
                Counts::MANY => self.tally(k),
                n => n,
            },
        }
    }

    /// Zone `z`'s sector waits for its zones' counts to be written.
    fn mark_zone(&self, z: ZoneId) {
        self.dirty.set(self.dirty.get() | 1 << (z as u32 / ZONES_PER_SECTOR));
    }

    /// A channel in or out of zone `z`: its count in RAM now, in its record later.
    fn count_moves(&self, z: ZoneId, more: bool) {
        self.counts.step(z, more);
        self.mark_zone(z);
        self.counts_at.set(Some(self.now_ms.get()));
    }

    /// A channel record changed from zone key `old` to `new` ([`FREE`]: no channel): the totals, the zones' counts,
    /// the slot lists and the cursors follow.
    pub(crate) fn note(&self, num: u16, old: ZoneId, new: ZoneId) {
        // the cursors keep their channels, their places moved with it: dropped, each write had the next look walk the list
        // from its end, and Console's writes under a scan of 4000 took seconds (the link said busy)
        for c in self.at_zone.iter().chain([&self.at_all]) {
            c.set(c.get().after(num, old, new));
        }
        self.cver.set(self.cver.get().wrapping_add(1));
        if old == new {
            return;
        }
        if old == FREE {
            self.count.set(self.count.get() + 1);
        } else if new == FREE {
            self.count.set(self.count.get().saturating_sub(1));
        }
        if old == NO_ZONE {
            self.loose.set(self.loose.get().saturating_sub(1));
        }
        if new == NO_ZONE {
            self.loose.set(self.loose.get() + 1);
        }
        let mut lists = self.lists.borrow_mut();
        for l in lists.iter_mut() {
            if l.zone == old {
                l.remove(num);
            }
            if l.zone == new {
                l.insert(num);
            }
        }
        drop(lists);
        if old < MAX_ZONES {
            self.count_moves(old, false);
        }
        if new < MAX_ZONES {
            self.count_moves(new, true);
        }
    }

    /// Lists for the zones the slots are on (see the module comment): a list no slot's zone has is let go; a zone
    /// no list holds gets a free one, built by one pass ([`FlashStore::build`]).
    pub fn set_slot_zones(&self, zones: [ZoneId; 3]) {
        if zones == self.slot_zones.get() && self.lists.borrow().iter().all(|l| l.zone == FREE || zones.contains(&l.zone)) {
            return;
        }
        self.slot_zones.set(zones);
        {
            let mut lists = self.lists.borrow_mut();
            for l in lists.iter_mut().filter(|l| !zones.contains(&l.zone)) {
                l.zone = FREE;
            }
        }
        for z in zones {
            let have = self.lists.borrow().iter().any(|l| l.zone == z);
            if !have && (z < MAX_ZONES || z == NO_ZONE) {
                let free = self.lists.borrow().iter().position(|l| l.zone == FREE);
                if let Some(k) = free {
                    self.build(k, z);
                }
            }
        }
    }

    /// List `k` built for zone `z`: one pass over the channel records.
    #[inline(never)]
    pub(crate) fn build(&self, k: usize, z: ZoneId) {
        let mut l = Members::empty(z);
        // no pass for more loose channels than a list holds, and none past a zone's last channel
        let n = if z == NO_ZONE { self.loose.get() } else { self.counts.get(z) };
        l.over = z == NO_ZONE && n > ZONE_CAP;
        if self.ok() && !l.over {
            for num in 0..MAX_CHANNELS {
                if l.n == n {
                    break;
                }
                if self.member(z, num).is_some() {
                    l.insert(num);
                }
            }
        }
        self.lists.borrow_mut()[k] = l;
    }

    /// The mount's count (see the module comment): the totals, each zone's, and the sectors with a wrong stored count
    /// marked.
    #[inline(never)]
    pub(crate) fn mount_counts(&self) -> Result {
        self.counts.clear();
        let (mut all, mut loose) = (0u16, 0u16);
        let mut b = [0u8; CH_LEN];
        // LINK-71: each channel sector's hash from the same reads (as `rehash` makes it: `ch_held`)
        let mut h = [HASH0; CH_SECTORS];
        for num in 0..MAX_CHANNELS {
            let mut p = [0xFFu8; 2];
            self.f.raw_read(ch_addr(num) + CH_ZONE_LO as u32, &mut p)?;
            if p[1] == 0xFF {
                continue;
            }
            self.f.raw_read(ch_addr(num), &mut b)?;
            if !ch_valid(&b) {
                continue;
            }
            let k = num as usize / CH_PER_SECTOR as usize;
            h[k] = hash_mix(h[k], num, &b);
            all += 1;
            match zkey(ch_zone(&b)) {
                NO_ZONE => loose += 1,
                z => self.counts.step(z, true),
            }
        }
        self.count.set(all);
        self.loose.set(loose);
        // CHAN-12.2 (ferrite#170): a zone whose record is damaged or erased still owns its channels: the zone count
        // reaches the highest zone a channel names, so that zone lists them (unnamed) instead of hiding them in no
        // list at all. Nothing is written: renaming the zone writes its record, deleting it moves them to no zone.
        if let Some(top) = (self.zones.get()..MAX_ZONES).rev().find(|&z| self.counts.get(z) > 0) {
            self.zones.set(top + 1);
        }
        self.hashes.borrow_mut()[..CH_SECTORS].copy_from_slice(&h);
        self.f.fresh((1u128 << CH_SECTORS) - 1);
        self.dirty.set(0);
        let mut r = [0u8; ZONE_LEN];
        for z in 0..self.zones.get() {
            self.f.raw_read(zone_addr(z), &mut r)?;
            // A deleted zone's empty record holds no count, and the rewrite skips it: marking it would rewrite
            // the sector at every mount.
            if self.count_wrong(z, &r) {
                self.mark_zone(z);
            }
        }
        Ok(())
    }

    /// Zone `z`'s record `r` holds a zone, and not its count as it is now.
    pub(crate) fn count_wrong(&self, z: ZoneId, r: &[u8; ZONE_LEN]) -> bool {
        zone_decode(r).is_some() && zone_count(r) != Some(self.counts.get(z))
    }

    /// CHAN-35: room in `zone` for channel `num` (it is there already, or the zone has fewer than 256).
    pub fn room(&self, zone: ZoneId, num: u16) -> bool {
        zone == NO_ZONE || self.key_of(num) == zone || self.zone_len_of(zone) < ZONE_CAP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CHAN-29: the packed list keeps numbers as a plain sorted list does, up to the highest and to a full zone, each
    /// put in or taken out leaving its neighbours as they were.
    #[test]
    fn packed_numbers_as_a_plain_list() {
        let mut l = Members { zone: 3, ..Members::EMPTY };
        let mut plain = std::collections::BTreeSet::new();
        let mut x = 1u32;
        for step in 0..6_000 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let n = if step % 97 == 0 { MAX_CHANNELS - 1 } else { (x >> 16) as u16 % MAX_CHANNELS };
            // fills up first, then hovers about full
            if step % 3 != 0 && plain.len() < ZONE_CAP as usize {
                l.insert(n);
                plain.insert(n);
            } else if let Some(&m) = plain.iter().nth(n as usize % plain.len().max(1)) {
                l.remove(m);
                plain.remove(&m);
            }
            assert_eq!(l.n as usize, plain.len());
            if step % 50 == 0 || step > 5_900 {
                assert!((0..l.n).map(|i| l.get(i).unwrap()).eq(plain.iter().copied()), "step {step}");
                assert!(plain.iter().enumerate().all(|(i, &m)| l.pos(m) == Some(i as u16)), "step {step}");
            }
        }
        assert!(plain.len() > ZONE_CAP as usize / 2 && !l.over);
    }

    /// CHAN-36.1: a count keeps 0 to 256 and more, its neighbours untouched; past what it holds it stays at the most.
    #[test]
    fn counts_hold_nine_bits() {
        let c = Counts::new();
        for n in 1..=600u16 {
            c.step(9, true);
            assert_eq!((c.get(8), c.get(9), c.get(10)), (0, n.min(Counts::MANY), 0));
        }
        c.step(9, false);
        assert_eq!(c.get(9), Counts::MANY, "not known below it: counted at the next mount");
        c.set(9, 256);
        c.step(9, false);
        assert_eq!(c.get(9), 255);
        c.set(511, 256);
        c.step(0, false);
        assert_eq!((c.get(511), c.get(0)), (256, 0));
        c.clear();
        assert_eq!((c.get(9), c.get(511)), (0, 0));
    }

    /// A list keeps its numbers in order, once each; a 257th makes it over (no zone only: CHAN-35).
    #[test]
    fn a_list_stays_in_order() {
        let mut l = Members { zone: 3, ..Members::EMPTY };
        for n in [9, 2, 5, 2, 7] {
            l.insert(n);
        }
        assert_eq!((0..l.n).filter_map(|i| l.get(i)).collect::<std::vec::Vec<_>>(), [2, 5, 7, 9]);
        assert_eq!((l.pos(7), l.pos(8), l.get(0), l.get(4)), (Some(2), None, Some(2), None));
        l.remove(5);
        l.remove(6);
        assert_eq!((0..l.n).filter_map(|i| l.get(i)).collect::<std::vec::Vec<_>>(), [2, 7, 9]);
        let mut full = Members { zone: NO_ZONE, ..Members::EMPTY };
        for n in 0..ZONE_CAP {
            full.insert(n * 2);
        }
        assert!(!full.over && full.holds(NO_ZONE));
        full.insert(1);
        assert!(full.over && !full.holds(NO_ZONE));
    }
}
