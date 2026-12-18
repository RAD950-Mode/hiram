//! # at32-usbd
//!
//! The Radtel RM-08's link to a PC: the AT32F403A's USB full-speed device block, with stock's HID identity
//! (2E3C:5745, 64-byte reports with ID 0xF0), Radtel's report framing (CRC-16/XMODEM) and a console byte pipe over
//! it. `no_std`, no allocation, no dependencies.
//!
//! | Module | What | Host-tested |
//! | --- | --- | --- |
//! | [`crc`], [`frame`] | CRC-16/XMODEM; Radtel's report layout both ways | yes |
//! | [`desc`] | stock V0.14's descriptors byte for byte; its serial number from the chip's UID; the composite device with a USB Audio Class 1 function beside the HID (LINK-78) | yes |
//! | [`control`] | endpoint 0: standard and HID requests | yes |
//! | [`console`] | the reader console's bytes in [`frame::CONSOLE`] reports, the handshake that names us | yes |
//! | [`regs`], [`device`] | the STM32F103-style register block, bus reset, EP0 and EP1; EP2 IN and EP3 OUT isochronous (the audio function); EP4 bulk and EP5 interrupt (the CDC-ACM serial port, LINK-79) in the enlarged packet memory | yes, against a model of the block |
//! | [`screen`] | the screen mirror's stream: the panel's windows and pixels coded small for a PC viewer (LINK-80) | yes |
//! | [`uac`] | the sound card's samples: 24 to 16 kHz, the ring between the DSP task and the interrupt, the packet sizes | yes |
//! | [`at32`] | the real registers, the 48 MHz clock, the D+ pulse, the UID; the way out of the bus with USBBUFS restored ([`at32::leave`]) | the way out's order, against a recording model |
//!
//! An image uses it like this (`examples/rm08_console.rs` is the whole thing, checked for thumbv7em):
//!
//! ```ignore
//! at32_usbd::at32::clock_hick48_acc();             // or clock_pll(USBDIV_120MHZ) on stock's 120 MHz tree
//! at32_usbd::at32::disconnect_pulse(|| delay_ms(10));
//! let mut usb = at32_usbd::Usbd::new(at32_usbd::at32::At32, at32_usbd::at32::uid());
//! usb.power_on();
//! let mut con = at32_usbd::Console::new();
//! loop {
//!     usb.poll();                    // or from IRQ 20, the same calls inside a critical section
//!     usb.pump(&mut con);
//!     while let Some(c) = con.read() { line.push(c) }   // the reader's console: `sys`, `flash`, `fdump`, ...
//!     con.write(b"> ");
//! }
//! ```
//!
//! Ferrite's RM-08 firmware runs it as its link to a PC (`firmware/src/board/rm08_link.rs`: interrupt-driven on IRQ 20,
//! the pipe being the RM-08's programming cable); the host side is `tools/rm08.py` (`console`, `link-hello`) and
//! `tools/ferrite_link.py usb:`, the protocol notes `tools/RM08-USB.md`.

#![cfg_attr(not(test), no_std)]

pub mod at32;
pub mod console;
pub mod control;
pub mod crc;
pub mod desc;
pub mod device;
pub mod frame;
pub mod regs;
pub mod screen;
pub mod uac;

pub use console::{Console, Pipe};
pub use device::{AudioHooks, Regs, Usbd};
