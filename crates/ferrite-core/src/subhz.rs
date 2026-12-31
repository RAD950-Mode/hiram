//! PHASED_IQ 8. The link accepts a request. Only Radio can confirm it took effect.
//! Existing requests keep their empty ACK. An optional trailing 1 requests a u16 LE
//! ticket. [8,1] reads [ticket LE, outcome, activity] atomically. One controller,
//! one outstanding tracked operation. A stop can supersede a pending start.

use crate::freq::Freq10;
use crate::link::Status;
use core::num::NonZeroU16;
use core::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, PartialEq, Eq)]
pub enum Operation {
    Stop,
    Start { freq: Freq10, m: u8, gain_flea: u8, pa: u8 },
}

#[derive(Debug)]
pub struct Request {
    pub ticket: NonZeroU16,
    pub op: Operation,
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Activity {
    Idle = 0,
    Keyed = 1,
    Flea = 2,
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum Outcome {
    Pending = 1,
    Applied = 2,
    Refused = 3,
}

pub static STATUS: Progress = Progress::IDLE;
pub struct Progress(AtomicU32);

impl Progress {
    pub(crate) const IDLE: Self = Self(AtomicU32::new(0));
    pub fn snapshot(&self) -> [u8; 4] {
        self.0.load(Ordering::Acquire).to_le_bytes()
    }

    // Both ports are processed on the single UI task. Radio can update activity
    // between the load and CAS. Never replace a newer activity with a stale one.
    pub fn admit(&self, op: Operation) -> Result<Request, Status> {
        self.reserve(op == Operation::Stop).map(|ticket| Request { ticket, op })
    }

    pub(crate) fn reserve(&self, stop: bool) -> Result<NonZeroU16, Status> {
        let mut old = self.0.load(Ordering::Acquire);
        loop {
            if old.to_le_bytes()[2] == Outcome::Pending as u8 && !stop {
                return Err(Status::Busy);
            }
            let ticket = NonZeroU16::new((old as u16).wrapping_add(1)).unwrap_or(NonZeroU16::MIN);
            let next = (old & 0xff00_0000) | ((Outcome::Pending as u32) << 16) | u32::from(ticket.get());
            match self.0.compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Ok(ticket),
                Err(actual) => old = actual,
            }
        }
    }

    #[inline(always)]
    pub fn pending(&self, ticket: NonZeroU16) -> bool {
        let [lo, hi, outcome, _] = self.snapshot();
        u16::from_le_bytes([lo, hi]) == ticket.get() && outcome == Outcome::Pending as u8
    }

    /// Activity is independent of admission. A failed stop must never imply idle.
    #[inline(never)]
    pub fn set_activity(&self, activity: Activity) {
        let _ = self
            .0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| Some((v & 0x00ff_ffff) | ((activity as u32) << 24)));
    }

    #[inline(never)]
    fn finish(&self, ticket: NonZeroU16, outcome: Outcome) {
        let _ = self.0.try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            (v as u16 == ticket.get() && v.to_le_bytes()[2] == Outcome::Pending as u8)
                .then_some((v & 0xff00_ffff) | ((outcome as u32) << 16))
        });
    }

    #[inline(always)]
    pub fn refuse(&self, ticket: NonZeroU16) {
        self.finish(ticket, Outcome::Refused);
    }

    #[inline(always)]
    pub fn applied(&self, ticket: NonZeroU16) {
        self.finish(ticket, Outcome::Applied);
    }
}

pub fn decode(p: &[u8], trusted: bool) -> Result<(Operation, bool), Status> {
    let (op, tail) = match p {
        [8, 0] | [8, 0, 1] => (Operation::Stop, &p[2..]),
        [8, a, b, c, d, m, gain, pa, flags, tail @ ..] => {
            let hz = u32::from_le_bytes([*a, *b, *c, *d]);
            let flea = flags & 2 != 0;
            if !flea && !trusted {
                return Err(Status::Refused);
            }
            if !(18_000_000..=520_000_000).contains(&hz) || *gain > 127 || *flags & !3 != 0 {
                return Err(Status::BadArg);
            }
            let gain_flea = gain | if flea { 0x80 } else { 0 };
            (Operation::Start { freq: hz / 10, m: *m, gain_flea, pa: *pa }, tail)
        }
        _ => return Err(Status::BadArg),
    };
    match tail {
        [] => Ok((op, false)),
        [1] => Ok((op, true)),
        _ => Err(Status::BadArg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correlated_and_legacy_requests() {
        let mut p = [8, 0, 0, 0, 0, 2, 3, 4, 1, 1];
        p[1..5].copy_from_slice(&435_850_000u32.to_le_bytes());
        assert_eq!(decode(&p, false), Err(Status::Refused));
        assert_eq!(decode(&p, true), Ok((Operation::Start { freq: 43_585_000, m: 2, gain_flea: 3, pa: 4 }, true)));
        assert!(!decode(&p[..9], true).unwrap().1);
        p[9] = 2;
        assert_eq!(decode(&p, true), Err(Status::BadArg));
        assert_eq!(decode(&[8, 0], false), Ok((Operation::Stop, false)));
        assert_eq!(decode(&[8, 0, 1], false), Ok((Operation::Stop, true)));
    }

    #[test]
    fn delayed_key_cannot_complete_stop_or_certify_idle() {
        let status = Progress(AtomicU32::new(0xffff));
        let start = || Operation::Start { freq: 43_585_000, m: 0, gain_flea: 0, pa: 0 };
        let key = status.admit(start()).unwrap();
        assert_eq!(status.snapshot(), [1, 0, 1, 0]);
        assert!(matches!(status.admit(start()), Err(Status::Busy)));
        let stop = status.admit(Operation::Stop).unwrap();
        status.set_activity(Activity::Keyed);
        status.applied(key.ticket);
        assert_eq!(status.snapshot(), [2, 0, 1, 1]);
        status.refuse(stop.ticket);
        status.applied(stop.ticket);
        assert_eq!(status.snapshot(), [2, 0, 3, 1]);
        let next = status.admit(Operation::Stop).unwrap();
        status.set_activity(Activity::Idle);
        status.applied(next.ticket);
        assert_eq!(status.snapshot(), [3, 0, 2, 0]);
    }
}
