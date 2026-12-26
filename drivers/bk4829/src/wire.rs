//! The BK4829's 3-wire bus, bit-banged: SCK and SDATA shared by both chips, a chip select each.
//!
//! A transfer: CS low, 8 address bits (bit 7 = read), then 16 data bits, MSB first; the MCU drives SDATA and the
//! chip latches on SCK rising. For a read the MCU releases SDATA after the address and the chip drives it.
//!
//! The datasheet leaves open whether data bit 15 is valid before or after the first falling edge of the read.
//! Each read takes 17 samples, which hold both alignments; [`ThreeWire::detect`] picks the one where REG_00 reads
//! 0x4829 (the chip ID), and reads use it from then on.

use crate::Bus;
use uradio_bus::{Delay, IoPin, OutPin};

/// Where data bit 15 of a read is valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// With SCK still high after the last address bit (the BK4819 drivers' timing).
    BeforeFall,
    /// After the first falling edge.
    AfterFall,
}

/// SCK, SDATA and a delay; chip selects are passed per transfer, so both chips share one.
#[derive(Clone)]
pub struct ThreeWire<K: OutPin, S: IoPin, D: Delay> {
    sck: K,
    sda: S,
    delay: D,
    align: Align,
    /// Half an SCK period now, ns, while the chip drives SDATA: the turnaround and a read's 16 samples.
    rd: u32,
    /// Half an SCK period now, ns, while the MCU drives it: the select's set-up, the address, a write's data.
    wr: u32,
}

/// REG_00 holds the chip ID.
pub const ID: u16 = 0x4829;

/// Half an SCK period, in microseconds: stock's (V0.27 0x0801DE60 waits `delay(5)` between edges, 155 loop turns,
/// about 5 us at 120 MHz, so SCK runs near 100 kHz). 1 us worked on the 8 MHz bring-up clock only because call
/// overhead stretched it; at 120 MHz chip 0 stopped answering (Oct 12, 2026).
pub const HALF_US: u32 = 5;

/// Ferrite's read half period, ns (PWR-26.12): a read's bits come back about 2.25 us late on this board's data
/// line, so reads are every one wrong at 2.1-2.2 us and right at 2.3 us on all three radios measured (TERM-53, Nov
/// 12, 2026); 3 us leaves 30%.
pub const READ_NS: u32 = 3000;

/// Ferrite's write half period, ns (PWR-26.12): writes were right at every half period down to 1 us on all three
/// radios (TERM-53); 1.5 us leaves half again.
pub const WRITE_NS: u32 = 1500;

impl<K: OutPin, S: IoPin, D: Delay> ThreeWire<K, S, D> {
    /// Leaves SCK low and SDATA released. Reads use [`Align::BeforeFall`] until [`ThreeWire::detect`].
    pub fn new(mut sck: K, mut sda: S, delay: D) -> Self {
        sck.set(false);
        sda.drive(false);
        ThreeWire { sck, sda, delay, align: Align::BeforeFall, rd: HALF_US * 1000, wr: HALF_US * 1000 }
    }

    pub fn align(&self) -> Align {
        self.align
    }

    /// The half SCK periods now, ns: reads, writes. Stock's ([`HALF_US`]) from [`ThreeWire::new`].
    pub fn speeds(&self) -> (u32, u32) {
        (self.rd, self.wr)
    }

    /// The half SCK periods, ns, for reads and for writes (1 us at least; [`READ_NS`] and [`WRITE_NS`] are
    /// Ferrite's, [`HALF_US`] stock's).
    pub fn set_speeds(&mut self, rd: u32, wr: u32) {
        (self.rd, self.wr) = (rd.max(1000), wr.max(1000));
    }

    /// Lower the write half-period (`wr >= 250 ns`) for high-rate write-only modulation bursts (e.g. 12 kHz
    /// Polar EER `REG_40` updates, verified down to 400 ns); callers must restore [`WRITE_NS`] via [`set_speeds`]
    /// on burst halt. Read half-period is unchanged.
    pub fn set_fast_write_ns(&mut self, wr: u32) {
        self.wr = wr.max(250);
    }

    fn address(&mut self, out: u8) {
        self.sda.drive(true);
        for i in (0..8).rev() {
            self.sck.set(false);
            self.sda.set(out >> i & 1 != 0);
            self.delay.delay_ns(self.wr);
            self.sck.set(true);
            self.delay.delay_ns(self.wr);
        }
    }

    /// 17 samples: the first with SCK still high after the address, then one after each of 16 falling edges.
    fn samples(&mut self, cs: &mut impl OutPin, reg: u8) -> u32 {
        self.sck.set(false);
        cs.set(false);
        self.delay.delay_ns(self.wr);
        self.address(0x80 | (reg & 0x7F));
        self.sda.drive(false); // turnaround
        self.delay.delay_ns(self.rd);
        let mut bits = self.sda.is_high() as u32;
        for k in 1..=16 {
            self.sck.set(false);
            self.delay.delay_ns(if k == 1 { 2 * self.rd } else { self.rd });
            bits = bits << 1 | self.sda.is_high() as u32;
            if k < 16 {
                self.sck.set(true);
                self.delay.delay_ns(self.rd);
            }
        }
        cs.set(true);
        self.sck.set(false);
        bits
    }

    pub fn read(&mut self, cs: &mut impl OutPin, reg: u8) -> u16 {
        let bits = self.samples(cs, reg);
        match self.align {
            Align::BeforeFall => (bits >> 1) as u16,
            Align::AfterFall => bits as u16,
        }
    }

    pub fn write(&mut self, cs: &mut impl OutPin, reg: u8, value: u16) {
        self.sck.set(false);
        cs.set(false);
        self.delay.delay_ns(self.wr);
        self.address(reg & 0x7F);
        for i in (0..16).rev() {
            self.sck.set(false);
            self.sda.set(value >> i & 1 != 0);
            self.delay.delay_ns(self.wr);
            self.sck.set(true);
            self.delay.delay_ns(self.wr);
        }
        self.sck.set(false);
        cs.set(true);
        self.sda.drive(false);
    }

    /// Reads the chip ID with both alignments; keeps the one that gives it. None: no BK4829 answered.
    pub fn detect(&mut self, cs: &mut impl OutPin) -> Option<Align> {
        let bits = self.samples(cs, 0x00);
        let align = if bits as u16 == ID {
            Align::AfterFall
        } else if (bits >> 1) as u16 == ID {
            Align::BeforeFall
        } else {
            return None;
        };
        self.align = align;
        Some(align)
    }

    /// One chip on the bus, for the driver.
    pub fn chip<'a, C: OutPin>(&'a mut self, cs: &'a mut C) -> Chip<'a, K, S, D, C> {
        Chip { wire: self, cs }
    }

    pub fn release(self) -> (K, S, D) {
        (self.sck, self.sda, self.delay)
    }
}

/// A chip select with the bus: what [`crate::Bk4829`] talks through.
pub struct Chip<'a, K: OutPin, S: IoPin, D: Delay, C: OutPin> {
    wire: &'a mut ThreeWire<K, S, D>,
    cs: &'a mut C,
}

impl<K: OutPin, S: IoPin, D: Delay, C: OutPin> Bus for Chip<'_, K, S, D, C> {
    fn write(&mut self, reg: u8, value: u16) {
        self.wire.write(self.cs, reg, value)
    }
    fn read(&mut self, reg: u8) -> u16 {
        self.wire.read(self.cs, reg)
    }
    fn delay_us(&mut self, us: u32) {
        self.wire.delay.delay_us(us)
    }
}
