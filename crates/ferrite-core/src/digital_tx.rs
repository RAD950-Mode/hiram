//! One outstanding digital burst between UI and Radio. The caller serializes submit/take
//! with the same critical section, including the nonblocking queue send.
use crate::{freq::Freq10, txplan::Region, uft8, uwspr};

const _: () = assert!(uft8::N_SYMBOLS <= uwspr::N_SYMBOLS);
#[cfg(feature = "hiram-exp")]
const _: () = assert!(crate::rad950::urad950::N_SYMBOLS <= uwspr::N_SYMBOLS);

pub enum Tones<'a> {
    #[cfg(feature = "hiram-exp")]
    Rad950(&'a [u8; crate::rad950::urad950::N_SYMBOLS], bool),
    Ft8(&'a [u8; uft8::N_SYMBOLS], u8),
    Wspr(&'a [u8; uwspr::N_SYMBOLS], u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    #[cfg(feature = "hiram-exp")]
    Rad950 { hold_path: bool },
    Ft8 { m0: u8 },
    Wspr { m0: u8 },
}

pub struct Plan {
    pub freq: Freq10,
    pub power: u8,
    pub region: Region,
    pub extend: bool,
    pub mode: Mode,
}

/// The zero tag keeps idle tone storage in .bss. A staged plan includes both modulation and policy.
#[repr(u8)]
enum State {
    Empty,
    Staged(Plan),
}

pub struct Slot {
    generation: u32,
    plan: State,
    tones: [u8; uwspr::N_SYMBOLS],
}

impl Slot {
    pub const EMPTY: Self = Self { generation: 0, plan: State::Empty, tones: [0; uwspr::N_SYMBOLS] };

    #[must_use]
    pub fn submit(&mut self, freq: Freq10, power: u8, region: Region, extend: bool, tones: Tones<'_>,
                  enqueue: impl FnOnce(u32) -> bool) -> bool {
        if matches!(self.plan, State::Staged(_)) {
            return false;
        }
        let (mode, src): (_, &[u8]) = match tones {
            #[cfg(feature = "hiram-exp")]
            Tones::Rad950(t, hold_path) => (Mode::Rad950 { hold_path }, t),
            Tones::Ft8(t, m0) => (Mode::Ft8 { m0 }, t),
            Tones::Wspr(t, m0) => (Mode::Wspr { m0 }, t),
        };
        self.generation = self.generation.wrapping_add(1);
        if !enqueue(self.generation) {
            return false;
        }
        self.tones[..src.len()].copy_from_slice(src);
        self.plan = State::Staged(Plan { freq, power, region, extend, mode });
        true
    }

    pub fn refuse(&mut self, ticket: u32) {
        if ticket == self.generation {
            self.plan = State::Empty;
        }
    }

    pub fn take(&mut self, ticket: u32, dst: &mut [u8; uwspr::N_SYMBOLS]) -> Option<Plan> {
        if ticket != self.generation {
            return None;
        }
        let State::Staged(plan) = core::mem::replace(&mut self.plan, State::Empty) else { return None };
        *dst = self.tones;
        Some(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_full_collision_and_stale_ticket_cannot_mix_bursts() {
        let mut slot = Slot::EMPTY;
        let mut dst = [0; uwspr::N_SYMBOLS];
        let ft = [7; uft8::N_SYMBOLS];
        let ws = [2; uwspr::N_SYMBOLS];
        let mut id = 0;
        assert!(!slot.submit(10, 0, Region::Other, false, Tones::Ft8(&ft, 10), |i| { id = i; false }));
        assert!(slot.take(id, &mut dst).is_none());
        assert!(slot.submit(20, 1, Region::Other, true, Tones::Wspr(&ws, 8), |i| { id = i; true }));
        assert!(!slot.submit(30, 2, Region::Other, false, Tones::Ft8(&ft, 9), |_| panic!()));
        assert!(slot.take(id - 1, &mut dst).is_none());
        let p = slot.take(id, &mut dst).unwrap();
        assert_eq!((p.freq, p.power, p.extend, p.mode), (20, 1, true, Mode::Wspr { m0: 8 }));
        assert_eq!(dst, ws);
        assert!(slot.take(id, &mut dst).is_none());
        assert!(slot.submit(40, 2, Region::Other, false, Tones::Ft8(&ft, 9), |i| { id = i; true }));
        assert!(slot.take(id - 1, &mut dst).is_none());
        assert_eq!(slot.take(id, &mut dst).unwrap().mode, Mode::Ft8 { m0: 9 });
        assert_eq!(&dst[..ft.len()], &ft);
    }
}
