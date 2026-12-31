//! Standalone internal BFO (PHASED_IQ 6). Legacy ACK means admitted.
//! Append 1 for a u16 LE ticket. [6,1] returns ticket LE + outcome
//! (1 pending, 2 applied, 3 refused). [7] still reports live measurements.
use crate::{freq::Freq10, link::Status, subhz::Progress};
use core::{cell::Cell, num::NonZeroU16};

pub static STATUS: Progress = Progress::IDLE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub freq: Freq10,
    pub off_hz: i16,
    pub reg36: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub ticket: NonZeroU16,
    pub set: Option<Settings>,
}

impl Request {
    pub fn admit(p: &[u8], progress: &Progress) -> Result<(Self, bool), Status> {
        let (set, tail) = match p {
            [6, 0] | [6, 0, 1] => (None, &p[2..]),
            [6, a, b, c, d, e, f, g, h, tail @ ..] => {
                let freq = u32::from_le_bytes([*a, *b, *c, *d]) / 10;
                let off_hz = i16::from_le_bytes([*e, *f]);
                let reg36 = u16::from_le_bytes([*g, *h]);
                if freq == 0 || freq.checked_add_signed(i32::from(off_hz) / 10).is_none_or(|v| v == 0) {
                    return Err(Status::BadArg);
                }
                (Some(Settings { freq, off_hz, reg36 }), tail)
            }
            _ => return Err(Status::BadArg),
        };
        let tracked = match tail {
            [] => false,
            [1] => true,
            _ => return Err(Status::BadArg),
        };
        let ticket = progress.reserve(set.is_none())?;
        Ok((Self { ticket, set }, tracked))
    }

    /// Under the same lock as take. A stop supersedes any queued start.
    #[must_use]
    pub fn dispatch(self, slot: &Cell<Option<Self>>, enqueue: impl FnOnce(NonZeroU16) -> bool) -> bool {
        if !enqueue(self.ticket) {
            return false;
        }
        slot.set(Some(self));
        true
    }

    pub fn take(slot: &Cell<Option<Self>>, ticket: NonZeroU16) -> Option<Self> {
        slot.get().filter(|r| r.ticket == ticket).and_then(|_| slot.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_supersedes_start_without_tearing_or_losing_the_stop() {
        let state = Progress::IDLE;
        let slot = Cell::new(None);
        let start = [6, 0x40, 0x55, 0x98, 0x08, 0x24, 0xfa, 0xbf, 0, 1];
        let (a, tracked) = Request::admit(&start, &state).unwrap();
        assert!(tracked);
        assert_eq!(a.set.unwrap().off_hz, -1500);
        assert_eq!(Request::admit(&start, &state), Err(Status::Busy));
        assert!(a.dispatch(&slot, |_| true));
        let (b, tracked) = Request::admit(&[6, 0], &state).unwrap();
        assert!(!tracked);
        assert!(!b.dispatch(&slot, |_| false));
        assert_eq!(slot.get(), Some(a));
        assert!(!state.pending(a.ticket));
        assert!(b.dispatch(&slot, |_| true));
        assert_eq!(Request::take(&slot, a.ticket), None);
        assert_eq!(Request::take(&slot, b.ticket), Some(b));
        state.applied(a.ticket);
        assert!(state.pending(b.ticket));
        state.refuse(b.ticket);
        assert_eq!(state.snapshot()[2], 3);
        let (c, tracked) = Request::admit(&start[..9], &state).unwrap();
        assert!(!tracked);
        state.applied(c.ticket);
        assert_eq!(state.snapshot()[2], 2);
    }
}
