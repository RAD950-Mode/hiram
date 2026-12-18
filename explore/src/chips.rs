//! The BK4829s' chip ID, read only: REG_00 through the bit-banged 3-wire bus (CS PE8 / PE15, SCK PE10, SDATA PE11).
//!
//! A read is CS low, the address byte with bit 7 set (0x80 for REG_00) clocked out by the MCU, then 16 bits clocked
//! in from the chip: no register write is needed or made (`ThreeWire::write` and the `Bk4829` driver aren't
//! used). `detect` reads REG_00 once to find the bit alignment; one more read shows the value as aligned.
use crate::board::{BK_CS, BK_SCK, BK_SDA};
use crate::bus::{BusyDelay, Io, Out};
use bk4829::wire::{Align, ThreeWire};
use ferrite_explore::snap::Bk;

pub fn read_ids() -> [Bk; 2] {
    let mut out = [Bk::default(); 2];
    for (i, o) in out.iter_mut().enumerate() {
        let mut w = ThreeWire::new(Out(BK_SCK), Io(BK_SDA), BusyDelay);
        let mut cs = Out(BK_CS[i]);
        let found = w.detect(&mut cs);
        *o = Bk {
            read: true,
            reg00: w.read(&mut cs, 0x00),
            id_found: found.is_some(),
            after_fall: found == Some(Align::AfterFall),
        };
    }
    // the bus as the safe state leaves it: SCK low, SDATA released, both deselected
    BK_SCK.write(false);
    out
}
