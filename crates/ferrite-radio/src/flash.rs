//! The SPI flash driver's guard (SAFE-1, SAFE-2): which program and erase requests reach the chip. The firmware's
//! storage driver asks these before any command goes out; reads are never limited.

use core::ops::Range;

/// The chip's program page and erase sector (ferrite-store's `PAGE` and `SECTOR`).
pub const PAGE: u32 = 256;
pub const SECTOR: u32 = 4096;

/// Wholly inside one of the writable ranges (`ferrite_core::layout::WRITABLE`, or none in the bring-up build).
pub fn writable(ok: &[Range<u32>], addr: u32, len: u32) -> bool {
    addr.checked_add(len).is_some_and(|end| ok.iter().any(|r| r.start <= addr && end <= r.end))
}

/// A page program: not empty, writable, and inside one page (writable first: its sum can't overflow).
pub fn program_ok(ok: &[Range<u32>], addr: u32, len: u32) -> bool {
    len != 0 && len <= PAGE && writable(ok, addr, len) && addr / PAGE == (addr + len - 1) / PAGE
}

/// A 4 KB sector erase, the only erase there is: sector-aligned, and the whole sector writable (the check is on the
/// erase unit, never the range the caller meant).
pub fn erase_ok(ok: &[Range<u32>], addr: u32) -> bool {
    addr.is_multiple_of(SECTOR) && writable(ok, addr, SECTOR)
}

const READ_STATUS1: u8 = 0x05;
const READ_STATUS2: u8 = 0x35;
const SUSPEND: u8 = 0x75;
const RESUME: u8 = 0x7A;
/// tSUS: the longest a suspend takes (Winbond and Zbit alike).
const T_SUS_US: u32 = 20;
/// The longest a read waits for a program or erase it can't suspend (several times a slow sector erase).
const WAIT_READ_US: u32 = 2_000_000;

/// SAFE-1.3: how a maker's chip shows a suspend, and how long after a resume the next suspend may come.
#[derive(Clone, Copy)]
pub struct Sus {
    /// Status 2's suspend bits.
    pub mask: u8,
    /// tRS: the least time from a resume to the next suspend.
    pub t_rs_us: u32,
}

/// SAFE-1.3: the chips whose suspend we know, by JEDEC maker byte. Winbond keeps one SUS bit, status 2's bit 7, for
/// both; Zbit has two, SUS1 (bit 7) for an erase and SUS2 (bit 2) for a program, and wants 200 us from a resume to
/// the next suspend (ZB25VQ32D sections 6.2.8 and 8.5; Winbond's is 20 us). Zbit is every one of Alex's radios.
pub fn sus_of(maker: u8) -> Option<Sus> {
    match maker {
        0xEF => Some(Sus { mask: 0x80, t_rs_us: 20 }),
        0x5E => Some(Sus { mask: 0x84, t_rs_us: 200 }),
        _ => None,
    }
}

/// The chip as the read's rules see it: a command, a status register, a plain read, and time passing.
pub trait Wire {
    fn command(&mut self, op: u8);
    fn status(&mut self, op: u8) -> u8;
    fn data(&mut self, addr: u32, buf: &mut [u8]);
    fn delay_us(&mut self, us: u32);
}

/// SAFE-1.3: until the chip's program or erase ends (busy-polled, as stock does): how long it took, or None past
/// [`WAIT_READ_US`].
pub fn wait_idle(w: &mut impl Wire) -> Option<u32> {
    let mut t = 0;
    while w.status(READ_STATUS1) & 1 != 0 {
        if t >= WAIT_READ_US {
            return None;
        }
        w.delay_us(20);
        t += 20;
    }
    Some(t)
}

/// What a read did about a program or erase under way: suspended it, and how long it waited.
pub struct Did {
    pub suspended: bool,
    pub waited_us: u32,
}

/// SAFE-1.3: a read, whatever the chip is doing. `active`: a program or erase was started and hasn't been seen to
/// finish. None when the chip stays busy (nothing read).
///
/// A suspend can show after the wait for it gave up: the chip then looks idle, but only until the resume. So once a
/// suspend is sent, `active` stays: taken for finished, the erase would run on unsuspended under the reads that
/// follow, and a busy chip answers 0xFF (LINK-41's deletes found "no channel" and were lost: black, Dec 22, 2026).
pub fn read(w: &mut impl Wire, sus: Option<Sus>, active: &mut bool, addr: u32, buf: &mut [u8]) -> Option<Did> {
    let busy = *active && w.status(READ_STATUS1) & 1 != 0;
    let mut waited_us = 0;
    // Another maker's chip: wait for the program or erase to end (stock's way), then read.
    if busy && sus.is_none() {
        waited_us = wait_idle(w)?;
        *active = false;
    }
    // Once a suspend is sent a resume always follows, whatever the status bits said: a chip that finished by itself
    // ignores it, and one whose suspend bit we misread is never left suspended.
    let sus = sus.filter(|_| busy);
    let mut idle = true;
    if let Some(k) = sus {
        w.command(SUSPEND);
        let mut t = 0;
        while w.status(READ_STATUS2) & k.mask == 0 && w.status(READ_STATUS1) & 1 != 0 && t < 4 * T_SUS_US {
            w.delay_us(2);
            t += 2;
        }
        // Never read a busy chip (it answers 0xFF or garbage): the suspend is late, or didn't take.
        match wait_idle(w) {
            Some(t) => waited_us = t,
            None => idle = false,
        }
    }
    if idle {
        w.data(addr, buf);
    }
    if let Some(k) = sus {
        w.command(RESUME);
        w.delay_us(k.t_rs_us);
    }
    idle.then_some(Did { suspended: sus.is_some(), waited_us })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Zbit chip in an erase: it stops `late_us` after the suspend, runs on after the resume, and answers 0xFF
    /// while busy.
    struct Fake {
        now: u32,
        /// The erase's time left, while it runs.
        left: u32,
        late_us: u32,
        stop_at: Option<u32>,
        stopped: bool,
        /// The suspend bit shows from the command on, before the chip is ready.
        flag_first: bool,
        /// A chip that never suspends.
        deaf: bool,
    }

    impl Fake {
        fn new(late_us: u32, flag_first: bool, deaf: bool) -> Self {
            Fake { now: 0, left: 45_000, late_us, stop_at: None, stopped: false, flag_first, deaf }
        }
        fn pass(&mut self, us: u32) {
            for _ in 0..us {
                self.now += 1;
                if self.stop_at.is_some_and(|t| self.now >= t) {
                    (self.stop_at, self.stopped) = (None, self.left > 0);
                }
                if !self.stopped {
                    self.left = self.left.saturating_sub(1);
                }
            }
        }
        fn busy(&self) -> bool {
            self.left > 0 && !self.stopped
        }
    }

    impl Wire for Fake {
        fn command(&mut self, op: u8) {
            self.pass(1);
            match op {
                SUSPEND if self.busy() && !self.deaf => self.stop_at = Some(self.now + self.late_us),
                RESUME => (self.stop_at, self.stopped) = (None, false),
                _ => {}
            }
        }
        fn status(&mut self, op: u8) -> u8 {
            self.pass(2);
            match op {
                READ_STATUS1 => self.busy() as u8,
                _ => (self.stopped || self.flag_first && self.stop_at.is_some()) as u8 * 0x80,
            }
        }
        fn data(&mut self, _: u32, buf: &mut [u8]) {
            buf.fill(if self.busy() { 0xFF } else { 0x5A });
            self.pass(40);
        }
        fn delay_us(&mut self, us: u32) {
            self.pass(us);
        }
    }

    /// SAFE-1.3: every read during an erase gets the chip's bytes, never a busy chip's 0xFF, however late the
    /// suspend shows; and the erase still ends.
    #[test]
    fn reads_through_an_erase_are_never_a_busy_chips() {
        for late in [0, 3, 19, 40, 79, 85, 100, 150, 400] {
            for flag_first in [false, true] {
                for deaf in [false, true] {
                    let mut w = Fake::new(late, flag_first, deaf);
                    let mut active = true;
                    for n in 0..400 {
                        let mut b = [0u8; 4];
                        assert!(read(&mut w, sus_of(0x5E), &mut active, 0, &mut b).is_some());
                        assert_eq!(b, [0x5A; 4], "read {n}, suspend {late} us late, flag first {flag_first}, deaf {deaf}");
                    }
                    assert!(wait_idle(&mut w).is_some() && w.left == 0, "the erase ends");
                }
            }
        }
    }

    /// SAFE-1.3: another maker's chip is waited for, never suspended.
    #[test]
    fn an_unknown_chip_is_waited_for() {
        let mut w = Fake::new(0, false, false);
        let (mut active, mut b) = (true, [0u8; 4]);
        let did = read(&mut w, sus_of(0xC2), &mut active, 0, &mut b).unwrap();
        assert!(!did.suspended && did.waited_us > 40_000 && !active && w.stop_at.is_none());
        assert_eq!(b, [0x5A; 4]);
    }
}
