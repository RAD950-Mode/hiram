//! The BK4829 register shadow (PWR-26.16, decision 391): a RAM copy of a chip's setting registers, kept by the one
//! write op every register write goes through ([`Radio::chip`]), so a write of the value the chip already holds is
//! skipped. Only plain settings are kept (a write to a trigger register does something each time); a soft reset
//! (REG_00) forgets them all. The chips keep their registers through sleep (`Bk4829::sleep`). Never a per-caller
//! cache of register state: those go stale when another path writes the same register (Alex, Nov 12, 2026).
//! The same op keeps a dry-only radio's chips out of transmit (`ferrite_radio::dry::Held`, zero-sized elsewhere).

use bk4829::{reg, Bus};
use uradio_bus::Delay;

/// The registers kept: settings only, whose value is all a write does. REG_47, the audio route, is written for
/// each tuned chip on every receive tick (10 ms): about 75 us a write on the bus at its fixed speed.
const KEPT: [u8; 1] = [reg::AF_OUT];

/// One chip's copy: None until written (after boot or a reset).
#[derive(Default)]
pub(super) struct Shadow([Option<u16>; KEPT.len()], ferrite_radio::dry::Held);

impl Shadow {
    /// SQL-18.10 (decision 494): REG_47's route as last written is open (not muted): the chip's audio is heard.
    pub(super) fn route_open(&self) -> bool {
        self.0[0].is_some_and(|v| v >> 8 & 15 != 0)
    }
}

/// Bench builds: the bus's reads and writes, and the writes skipped, since boot (the cable log's `bk bus` line).
#[cfg(feature = "bench")]
pub static COUNTS: [core::sync::atomic::AtomicU32; 3] = [const { core::sync::atomic::AtomicU32::new(0) }; 3];

#[cfg(feature = "bench")]
fn count(i: usize) {
    COUNTS[i].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}
#[cfg(not(feature = "bench"))]
fn count(_: usize) {}

/// One chip's bus through its shadow. The wires are one pair for both chips, but each chip has its own `ThreeWire`
/// (the same pins; the speed and the read alignment are all it keeps), so a chip is one pointer wherever the task
/// passes it, not three put together at each of its 90 uses.
pub(super) struct ChipBus {
    pub(super) wire: super::Wire,
    pub(super) cs: super::Out,
    pub(super) shadow: Shadow,
}

impl ChipBus {
    /// Both chips on `wire`, not found yet.
    pub(super) fn both(wire: super::Wire) -> [bk4829::Bk4829<Self>; 2] {
        let chip = |wire, n: usize| bk4829::Bk4829::new(ChipBus { wire, cs: super::Out(super::BK_CS[n]), shadow: Shadow::default() });
        [chip(wire.clone(), 0), chip(wire, 1)]
    }

    /// The chip looked for ([`super::ThreeWire::detect`]): it answered.
    pub(super) fn detect(&mut self) -> bool {
        self.wire.detect(&mut self.cs).is_some()
    }
}

impl Bus for ChipBus {
    fn write(&mut self, r: u8, value: u16) {
        // A dry-only radio (the RM-08): REG_30's transmit enables never reach the chip (`ferrite_radio::dry`). Every
        // register write, the Radio task's and the bench's, comes through here. Nothing on a radio that keys.
        let value = if ferrite_radio::dry::ON { self.shadow.1.write(r, value) } else { value };
        if r == reg::ID {
            self.shadow.0 = [None; KEPT.len()]; // soft reset: the chip's registers back to its own defaults
        } else if let Some(i) = KEPT.iter().position(|&k| k == r) {
            if self.shadow.0[i] == Some(value) {
                count(2);
                return;
            }
            self.shadow.0[i] = Some(value);
        }
        count(1);
        self.wire.write(&mut self.cs, r, value)
    }
    fn read(&mut self, r: u8) -> u16 {
        count(0);
        let v = self.wire.read(&mut self.cs, r);
        if ferrite_radio::dry::ON {
            return self.shadow.1.read(r, v);
        }
        v
    }
    fn delay_us(&mut self, us: u32) {
        super::BusyDelay.delay_us(us)
    }
}
