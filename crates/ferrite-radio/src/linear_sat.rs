//! Linear-satellite Dual-BK4829 Internal BFO receiver types and sliding-window tuning plan.
//!
//! Kept in `ferrite-radio` so the type invariants and tuning math are host-tested against
//! `bk4829::RfFilter` and `ferrite_core::path::Sel` without needing ARM hardware.

use bk4829::RfFilter;
use ferrite_core::freq::Freq10;
use ferrite_core::path::Sel;

/// Transponder operating mode: either FM (CTCSS + half-duplex) or Linear SSB/CW.
///
/// Separates FM's `half_duplex` boolean from Linear's `LinearMod::{SsbVoice, Cw}` at the type
/// level so one can never be aliased onto the other. Active keyed TX register snapshots live
/// on [`SatTx`] (tied to the active TX lifetime), never inside `SatMode`, so a mode
/// switch while keyed cannot discard saved hardware registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SatMode {
    Fm { tone: u16, half_duplex: bool },
    Linear { modulation: LinearMod, bw: LinearBw, sideband: Sideband },
}

/// The modulation actually installed at key-up. Changes to SatMode are requests for
/// the next key-up. Only a live FM transmitter can accept a CTCSS update.
///
/// A CW snapshot must move into the restore path exactly once.
///
/// ```compile_fail
/// use ferrite_radio::linear_sat::SatTx;
/// let tx = SatTx::Cw { chip: 1, base: 14500000, saved: 42u8 };
/// let first = tx.finish();
/// let second = tx.finish();
/// ```
#[must_use]
#[derive(Default)]
pub enum SatTx<S> {
    #[default]
    Idle,
    Fm {
        chip: u8,
        tone: u16,
    },
    PolarSsb,
    Cw {
        chip: u8,
        base: Freq10,
        saved: S,
    },
}

impl<S> SatTx<S> {
    /// A new downlink must not retune the microphone codec during a polar uplink.
    pub fn holds_receiver(&self) -> bool {
        matches!(self, Self::PolarSsb | Self::Cw { .. })
    }

    pub fn update_tone(&mut self, requested: SatMode) -> Option<(u8, u16)> {
        if let (Self::Fm { chip, tone }, SatMode::Fm { tone: next, .. }) = (self, requested) {
            if *tone != next {
                *tone = next;
                return Some((*chip, next));
            }
        }
        None
    }

    /// Consume the active state and return the chip and register image if primed for CW.
    pub fn finish(self) -> Option<(u8, S)> {
        match self {
            Self::Cw { chip, saved, .. } => Some((chip, saved)),
            Self::Idle | Self::Fm { .. } | Self::PolarSsb => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidSatConfig {
    Power,
    Bandwidth,
    Flags,
}

impl SatMode {
    /// Decode the legacy packed command once, before mutating either RX or TX.
    #[cfg(feature = "flavour-hiram")]
    pub fn decode(tone: u16, hd: bool, power: u8) -> Result<(Self, u8), InvalidSatConfig> {
        use ferrite_core::msg::{SAT_LINEAR_BW_MASK, SAT_LINEAR_BW_SHIFT, SAT_LINEAR_LSB, SAT_POWER_LINEAR};
        let level = power & 3;
        if level > 2 {
            return Err(InvalidSatConfig::Power);
        }
        let mode = if power & SAT_POWER_LINEAR != 0 {
            if power & !(SAT_POWER_LINEAR | SAT_LINEAR_LSB | SAT_LINEAR_BW_MASK | 3) != 0 {
                return Err(InvalidSatConfig::Flags);
            }
            Self::Linear {
                modulation: if hd { LinearMod::Cw } else { LinearMod::SsbVoice },
                bw: LinearBw::try_from((power & SAT_LINEAR_BW_MASK) >> SAT_LINEAR_BW_SHIFT)
                    .map_err(|_| InvalidSatConfig::Bandwidth)?,
                sideband: if power & SAT_LINEAR_LSB != 0 { Sideband::Lsb } else { Sideband::Usb },
            }
        } else {
            if power != level {
                return Err(InvalidSatConfig::Flags);
            }
            Self::Fm { tone, half_duplex: hd }
        };
        Ok((mode, level))
    }
}

/// Linear transponder receiver sideband.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sideband {
    /// Upper sideband (BFO placed on the lower passband skirt).
    Usb,
    /// Lower sideband (BFO placed on the upper passband skirt).
    Lsb,
}

/// Linear transponder modulation mode.
///
/// Explicitly separates SSB voice from CW so FM's `half_duplex` boolean can never be aliased
/// onto linear CW/SSB pitch logic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinearMod {
    /// SSB voice: suppressed carrier sits at the dial frequency (0 Hz BFO offset).
    SsbVoice,
    /// CW: BFO offset by ±700 Hz so a carrier at the dial yields a 700 Hz beat note.
    Cw,
}

impl LinearMod {
    /// BFO pitch offset from dial carrier in 10 Hz units: `0` for SSB voice, `70` (700 Hz) for CW.
    pub const fn bfo_pitch_10hz(self) -> Freq10 {
        match self {
            Self::SsbVoice => 0,
            Self::Cw => 70,
        }
    }
}

pub use ferrite_core::msg::LinearBw;

pub const fn linear_filter(bw: LinearBw) -> RfFilter {
    match bw {
        LinearBw::Ssb => RfFilter::SSB_12K5,
        LinearBw::Narrow => RfFilter::NAR_12K5,
        LinearBw::Wide => RfFilter::WID_12K5,
    }
}

/// RF dial in 10 Hz steps. The older Freq10 alias is still used outside the tuner.
///
/// ```compile_fail
/// use ferrite_radio::linear_sat::*;
/// linear_rx_plan(Hz(435640000), LinearMod::Cw, LinearBw::Ssb, Sideband::Usb, None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Dial10(pub Freq10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Hz(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct OffsetHz(pub i16);

impl Dial10 {
    pub const fn hz(self) -> Hz {
        Hz(self.0 as i64 * 10)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinearRxPlan {
    pub rx_freq: Dial10,
    pub offset: OffsetHz,
}

impl LinearRxPlan {
    pub const fn bfo_freq(self) -> Hz {
        Hz(self.rx_freq.hz().0 + self.offset.0 as i64)
    }
}

/// Park RX through small Doppler updates. Reject an unrepresentable dial instead of
/// saturating a signed IF offset or wrapping the synthesizer word.
pub fn linear_rx_plan(
    down: Dial10,
    modulation: LinearMod,
    bw: LinearBw,
    sideband: Sideband,
    prev_rx: Option<Dial10>,
) -> Option<LinearRxPlan> {
    let (center, half) = match bw {
        LinearBw::Ssb => (1400, 400),
        LinearBw::Narrow => (1100, 350),
        LinearBw::Wide => (1500, 900),
    };
    let pitch = modulation.bfo_pitch_10hz();
    let (want, signed) = match sideband {
        Sideband::Lsb => (down.0.checked_add(pitch)?, center),
        Sideband::Usb => (down.0.checked_sub(pitch)?, -center),
    };
    let rx = want.checked_add_signed(-signed / 10)?;
    if want == 0 || rx == 0 || rx.max(want) > u32::MAX / 10 {
        return None;
    }
    if let Some(prev) = prev_rx.filter(|d| d.0 > 0 && d.0 <= u32::MAX / 10) {
        // Compare in 10 Hz units before scaling to avoid overflow on a stale unrelated VFO.
        let slip = want as i32 - (prev.0 as i32);
        if ((signed - half) / 10..=(signed + half) / 10).contains(&slip) && Sel::rx(prev.0) == Sel::rx(rx) {
            return Some(LinearRxPlan { rx_freq: prev, offset: OffsetHz((slip * 10) as i16) });
        }
    }
    Some(LinearRxPlan { rx_freq: Dial10(rx), offset: OffsetHz(signed as i16) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bk4829::ChannelMode;

    #[test]
    fn ssb_voice_has_zero_bfo_offset_and_cw_has_700hz() {
        let down: Freq10 = 43_564_000; // 435.64000 MHz
        for bw in [LinearBw::Ssb, LinearBw::Narrow, LinearBw::Wide] {
            for sb in [Sideband::Usb, Sideband::Lsb] {
                let ssb = linear_rx_plan(Dial10(down), LinearMod::SsbVoice, bw, sb, None).unwrap();
                assert_eq!(ssb.bfo_freq().0, down as i64 * 10, "SSB voice must place BFO at exact dial carrier");
                assert_eq!(linear_filter(bw).mode(), ChannelMode::Khz12_5);
                assert_eq!(linear_filter(bw).strong(), linear_filter(bw).weak());

                let cw = linear_rx_plan(Dial10(down), LinearMod::Cw, bw, sb, None).unwrap();
                let expected_cw = match sb {
                    Sideband::Usb => down as i64 * 10 - 700,
                    Sideband::Lsb => down as i64 * 10 + 700,
                };
                assert_eq!(cw.bfo_freq().0, expected_cw, "CW must offset BFO by ±700 Hz");
            }
        }
    }

    #[test]
    fn sliding_window_parks_rx_chip_and_recenters_at_edge() {
        let base: Freq10 = 43_564_000;
        let first = linear_rx_plan(Dial10(base), LinearMod::SsbVoice, LinearBw::Ssb, Sideband::Usb, None).unwrap();
        assert_eq!(first.offset.0, -1400);
        assert_eq!(linear_filter(LinearBw::Ssb), RfFilter::SSB_12K5);
        assert_eq!(linear_filter(LinearBw::Ssb).to_raw(), 0x2408);

        // +350 Hz Doppler stays within ±400 Hz window -> rx_freq remains parked!
        let inside =
            linear_rx_plan(Dial10(base + 35), LinearMod::SsbVoice, LinearBw::Ssb, Sideband::Usb, Some(first.rx_freq))
                .unwrap();
        assert_eq!(inside.rx_freq, first.rx_freq);
        assert_eq!(inside.offset.0, -1050);
        assert_eq!(inside.bfo_freq().0, (base + 35) as i64 * 10);

        // +450 Hz crosses window edge -> rx_freq recenters cleanly to nominal -1400 Hz offset.
        let outside =
            linear_rx_plan(Dial10(base + 45), LinearMod::SsbVoice, LinearBw::Ssb, Sideband::Usb, Some(first.rx_freq))
                .unwrap();
        assert_ne!(outside.rx_freq, first.rx_freq);
        assert_eq!(outside.offset.0, -1400);
        assert_eq!(outside.bfo_freq().0, (base + 45) as i64 * 10);
    }

    #[test]
    fn filter_wire_decoding_matches_verified_regs() {
        let mut selected = LinearBw::Ssb;
        for (code, reg) in [(0, 0x2408), (1, 0x1208), (2, 0x4808)] {
            assert_eq!(selected as u8, code);
            assert_eq!(linear_filter(LinearBw::try_from(code).unwrap()).to_raw(), reg);
            selected = selected.next();
        }
        assert_eq!(selected, LinearBw::Ssb);
        for code in 3..=255 {
            assert!(LinearBw::try_from(code).is_err());
        }
    }

    #[cfg(feature = "flavour-hiram")]
    #[test]
    fn reserved_power_and_filter_bits_are_rejected() {
        for byte in 0..=255u8 {
            let valid = byte <= 2 || (byte & 0xe0 == 0x80 && byte & 3 < 3 && byte & 12 != 12);
            assert_eq!(SatMode::decode(670, false, byte).is_ok(), valid, "{byte:#04x}");
        }
    }

    #[test]
    fn only_keyed_fm_can_apply_live_tones() {
        let fm = |tone| SatMode::Fm { tone, half_duplex: false };
        let cw = SatMode::Linear { modulation: LinearMod::Cw, bw: LinearBw::Ssb, sideband: Sideband::Usb };
        let mut tx = SatTx::Cw { chip: 1, base: 14_590_000, saved: 123u16 };
        assert!(tx.holds_receiver());
        for requested in [cw, fm(885), fm(670), cw] {
            assert_eq!(tx.update_tone(requested), None);
        }
        assert_eq!(core::mem::take(&mut tx).finish(), Some((1, 123)));
        assert_eq!(core::mem::take(&mut tx).finish(), None);
        assert!(!tx.holds_receiver());
        assert!(SatTx::<u16>::PolarSsb.holds_receiver());
        for mut state in [SatTx::<u16>::Idle, SatTx::PolarSsb] {
            assert_eq!(state.update_tone(fm(885)), None);
            assert_eq!(state.update_tone(fm(670)), None);
        }
        tx = SatTx::Fm { chip: 0, tone: 744 };
        assert!(!tx.holds_receiver());
        assert_eq!(tx.update_tone(fm(744)), None);
        assert_eq!(tx.update_tone(fm(670)), Some((0, 670)));
        assert_eq!(tx.update_tone(cw), None);
        assert_eq!(tx.update_tone(fm(0)), Some((0, 0)));
    }

    #[test]
    fn invalid_dial_cannot_wrap() {
        for bad in [0, 69, u32::MAX] {
            assert_eq!(linear_rx_plan(Dial10(bad), LinearMod::Cw, LinearBw::Ssb, Sideband::Usb, None), None);
        }
    }
}
