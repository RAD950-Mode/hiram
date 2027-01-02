//! `urtcw` — Radtel CW (`no_std`, zero heap allocation)
//!
//! Pure-Rust CW transceiver core designed for the Radtel RT-950 Pro running Ferrite:
//! - [`morse`]: International Morse Code encoder/decoder (bit-packed 1-byte patterns)
//! - [`keyer`]: Iambic Mode B / Mode A / Ultimatic / Straight / Bug keyer with semi-break-in & macros
//! - [`decoder`]: `24 kHz` integer Goertzel CW decoder + zero-beat tuning indicator (~160 B RAM)
//! - [`bands`]: Calibrated RT-950 Pro HF CW bands (17m, 15m, 12m, 10m), VFO, RIT, and SI4732 USB dial math
//! - [`protocol`]: Paddle source config (PF1/PF2 side buttons, passive side pogo-pin accessory port, or 1-byte serial bridge)

#![cfg_attr(not(any(feature = "std", test)), no_std)]

pub mod bands;
pub mod decoder;
pub mod keyer;
pub mod morse;
pub mod paddle;
pub mod protocol;

pub use bands::{CwBand, CwVfo, Freq10, CW_BANDS, TUNE_STEPS_HZ};
pub use decoder::{CwDecoder, CwMeter, SAMPLE_RATE_HZ};
pub use keyer::{IambicKeyer, KeyerConfig, KeyerMode, KeyerOutput, PaddleInput};
pub use morse::{decode_pattern, encode_char, Pattern};
pub use paddle::{
    AccDetPinMode, PaddleEdgeTracker, PaddleEdges, PaddlePortOwner, PendingKeying, PendingTick,
    PogoPortDecoder, PogoSample,
};
pub use protocol::{decode_serial_byte, encode_paddle_byte, PaddleSource, SerialCwEvent};
