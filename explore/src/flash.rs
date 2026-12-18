//! The SPI flash, read only. Three locks:
//! - w25q is built without its `write` feature: page program, sector erase and write enable aren't compiled
//!   (the assert stops the build if feature unification ever turns it back on);
//! - the driver only gets [`Guard`]: the first byte of every command must be one of [`ALLOWED`] (read, JEDEC ID,
//!   unique ID, status read, wake) or the chip is never even selected and nothing is clocked out;
//! - [`Guard::transfer`] is the only code that reaches SPI2's data register (tools/explore_check.py checks it).
use crate::board::FLASH_CS;
use crate::bus::BusyDelay;
use crate::hal::gpio::Mode;
use crate::hal::{spi, time};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use uradio_bus::Spi;
use w25q::W25q;

const _: () = assert!(!w25q::WRITES, "rm08-explore must be built without w25q's write feature");

/// Read data, JEDEC ID, unique ID, status register 1, release from power-down.
pub const ALLOWED: [u8; 5] = [0x03, 0x9F, 0x4B, 0x05, 0xAB];
/// Commands refused by the guard (should stay 0).
pub static REFUSED: AtomicU32 = AtomicU32::new(0);

#[derive(PartialEq, Clone, Copy)]
enum St {
    Idle,
    /// Asked to select: the chip select waits for the command byte.
    Armed,
    Live,
    Refused,
}

pub struct Guard(St);

impl Guard {
    fn new() -> Self {
        spi::spi2_init();
        FLASH_CS.output(true, Mode::OutPp);
        Guard(St::Idle)
    }
}

impl Spi for Guard {
    fn select(&mut self, on: bool) {
        if on {
            self.0 = St::Armed;
        } else {
            if self.0 == St::Live {
                FLASH_CS.write(true);
                time::delay_us(1);
            }
            self.0 = St::Idle;
        }
    }

    #[inline(never)]
    fn transfer(&mut self, byte: u8) -> u8 {
        match self.0 {
            St::Armed if ALLOWED.contains(&byte) => {
                FLASH_CS.write(false);
                time::delay_us(1);
                self.0 = St::Live;
            }
            St::Armed => {
                REFUSED.fetch_add(1, Relaxed);
                self.0 = St::Refused;
                return 0xFF;
            }
            St::Live => {}
            St::Idle | St::Refused => return 0xFF,
        }
        spi::spi2_xfer(byte)
    }
}

pub struct ReadOnly {
    chip: Option<W25q<Guard>>,
}

impl ReadOnly {
    pub fn new() -> Self {
        ReadOnly { chip: W25q::new(Guard::new(), &mut BusyDelay, &[]).ok() }
    }

    /// The JEDEC ID, read again (0 when nothing answered at start).
    pub fn jedec(&mut self) -> u32 {
        self.chip.as_mut().map_or(0, |c| c.jedec_id())
    }

    pub fn unique_id(&mut self) -> [u8; 8] {
        self.chip.as_mut().map_or([0; 8], |c| c.unique_id())
    }

    pub fn status(&mut self) -> u8 {
        self.chip.as_mut().map_or(0, |c| c.status())
    }

    /// Fills `buf` from `addr`; 0xFF where the chip can't be read.
    pub fn read(&mut self, addr: u32, buf: &mut [u8]) {
        if !self.chip.as_mut().is_some_and(|c| c.read(addr, buf).is_ok()) {
            buf.fill(0xFF);
        }
    }
}
