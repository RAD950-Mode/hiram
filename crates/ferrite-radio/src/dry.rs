//! Dry only (TX-48 on a radio whose power control isn't known yet, [`ferrite_core::model::DRY_ONLY`]: the RM-08).
//!
//! The RT-950's Dry TX holds the PA drive (DAC2) at 0 while the chip and the TX path still key. The RM-08's stock
//! never drives DAC2 but to 0, so that would not keep it off the air. On a dry-only radio the whole transmit flow runs
//! (PTT, the sequencer and its timing, the screens, the timeouts, the logs) but nothing that keys reaches the radio,
//! at two places every transmit step passes through:
//! - the pins: [`run`](crate::run) never raises a TX path select ([`sel_may_rise`]), and the firmware's GPIO layer
//!   refuses to raise the board's transmit pins at all (the transmit enable PE6, the TX selects PB1, PE7, PE14);
//! - the chips: every register write goes through [`Held`] (the firmware's chip bus), which keeps REG_30's transmit
//!   enables off the chip: a REG_30 value with the PA gain or the transmit DSP enabled is held back and the chip gets
//!   REG_30 = 0 (everything off, as between stock's two key-up writes); its read-back (TX-7) sees the value the
//!   firmware asked for, so the key-up goes on as it would keyed. Any other REG_30 write lets it go.
//!
//! The PA drive stays at 0: `run`'s ramp is all zeros on a dry-only radio (its waits kept).
//!
//! On every other radio [`ON`] is false and all of this folds away.

use ferrite_core::path::Sel;

/// This radio transmits dry, always ([`ferrite_core::model::DRY_ONLY`]).
pub const ON: bool = ferrite_core::model::DRY_ONLY;

/// REG_30 (`bk4829::reg::POWER`): bit 3 enables the PA gain, bit 1 the transmit DSP. Receive (0xBFF1), the AF DAC on
/// its own (0x0200) and off (0) have neither; both of stock's transmit values (0xC1FE with the microphone, 0xC3FA with
/// tones) have both.
pub const REG30_TX_BITS: u16 = 1 << 3 | 1 << 1;

/// Whether a path select may go high: a TX select never does on a dry-only radio.
#[inline(always)]
pub fn sel_may_rise(s: Sel) -> bool {
    !(ON && s.is_tx())
}

/// One chip's REG_30 as the firmware asked for it while it was held back. Zero-sized on a radio that keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held([Option<u16>; ON as usize]);

impl Default for Held {
    fn default() -> Self {
        Held([None; ON as usize])
    }
}

impl Held {
    /// A register write on its way to the chip: what the chip gets. REG_30 with a transmit enable is held back (the
    /// chip gets 0); any other REG_30 write, or a soft reset (REG_00), lets it go.
    #[inline(always)]
    pub fn write(&mut self, reg: u8, v: u16) -> u16 {
        let Some(h) = self.0.first_mut() else { return v };
        match reg {
            bk4829::reg::POWER if v & REG30_TX_BITS != 0 => {
                *h = Some(v);
                0
            }
            bk4829::reg::POWER | bk4829::reg::ID => {
                *h = None;
                v
            }
            _ => v,
        }
    }

    /// A register read from the chip: REG_30 reads as the firmware wrote it while held back.
    #[inline(always)]
    pub fn read(&self, reg: u8, v: u16) -> u16 {
        match self.0.first() {
            Some(&Some(h)) if reg == bk4829::reg::POWER => h,
            _ => v,
        }
    }

    /// The chip would be transmitting now, but isn't.
    pub fn holding(&self) -> bool {
        matches!(self.0.first(), Some(Some(_)))
    }
}

/// A chip's bus through [`Held`]: what the firmware's chip bus does, for the tests and the simulator.
pub struct DryBus<'a, B: bk4829::Bus> {
    pub bus: B,
    pub held: &'a mut Held,
}

impl<B: bk4829::Bus> bk4829::Bus for DryBus<'_, B> {
    fn write(&mut self, reg: u8, value: u16) {
        let v = self.held.write(reg, value);
        self.bus.write(reg, v)
    }
    fn read(&mut self, reg: u8) -> u16 {
        let v = self.bus.read(reg);
        self.held.read(reg, v)
    }
    fn delay_us(&mut self, us: u32) {
        self.bus.delay_us(us)
    }
}
