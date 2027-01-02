//! Hardware paddle source selection and ultra-low-latency 1-byte serial paddle protocol.
//!
//! Supported paddle inputs on the RT-950 Pro:
//! - **Built-in side buttons (`PF1`/`PE5` = Dit, `PF2`/`PA12` = Dah):** zero external hardware.
//! - **Passive side pogo-pin accessory port adapter (`PE6` external PTT = Dit, `PC11` UART4-RX GPIO = Dah):**
//!   connects a passive CW paddle via the RT-950 Pro's Motorola-style multi-pin pogo-pin side accessory
//!   connector (referencing signal GND only; leave BTL `EXT SPK +/-` unconnected) with no batteries or MCU.
//! - **USB-serial paddle / CW keyboard (`UART4` via RT-950 pogo-pin CH340 USB cable at 115200/230400 baud):**
//!   1-byte state packets (`0x80 | (dah << 1) | dit`) give `< 0.2 ms` latency from a PC or tiny
//!   USB-paddle dongle, while printable ASCII bytes (`0x20..=0x7E`) queue straight into the keyer!

use crate::keyer::PaddleInput;

/// Which physical input(s) drive the RTCW keyer.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum PaddleSource {
    /// Built-in radio side buttons (`PF1` = Dit, `PF2` = Dah) + wireless BLE paddle (does not claim the pogo port).
    #[default]
    Auto,
    /// Built-in radio side buttons only (`PF1` = Dit, `PF2` = Dah).
    SideButtons,
    /// Passive CW paddle on the side pogo-pin accessory port (`PE6` + `PC11` with internal pull-ups).
    AccPort,
    /// Serial paddle/keyboard over the RT-950 pogo-pin CH340 USB programming cable (`UART4`).
    Serial,
}

/// Decoded event from the 1-byte serial CW protocol.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SerialCwEvent {
    /// Live paddle state update (`0x80..=0x83`).
    Paddle(PaddleInput),
    /// Printable ASCII character to send via the keyer (`0x20..=0x7E`).
    Char(u8),
    /// Abort any active text transmission (`0x18` Ctrl-X / `0x1B` Esc).
    Abort,
}

/// Encode a live paddle state into a single serial byte (`0x80 | (dah << 1) | dit`).
#[inline]
pub const fn encode_paddle_byte(p: PaddleInput) -> u8 {
    0x80 | ((p.dah as u8) << 1) | (p.dit as u8)
}

/// Decode a single byte received over `UART4` in RTCW Serial mode.
#[inline]
pub const fn decode_serial_byte(b: u8) -> Option<SerialCwEvent> {
    if (b & 0xFC) == 0x80 {
        Some(SerialCwEvent::Paddle(PaddleInput {
            dit: (b & 0x01) != 0,
            dah: (b & 0x02) != 0,
        }))
    } else if b == 0x18 || b == 0x1B {
        Some(SerialCwEvent::Abort)
    } else if b >= 0x20 && b <= 0x7E {
        Some(SerialCwEvent::Char(b))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_paddle_byte_roundtrip() {
        for dit in [false, true] {
            for dah in [false, true] {
                let p = PaddleInput { dit, dah };
                let b = encode_paddle_byte(p);
                assert_eq!(decode_serial_byte(b), Some(SerialCwEvent::Paddle(p)));
            }
        }
        assert_eq!(decode_serial_byte(b'A'), Some(SerialCwEvent::Char(b'A')));
        assert_eq!(decode_serial_byte(0x1B), Some(SerialCwEvent::Abort));
    }
}
