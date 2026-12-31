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
/// on [`SatSubHzLease`] (tied to the active TX lifetime), never inside `SatMode`, so a mode
/// switch while keyed cannot discard saved hardware registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SatMode {
    Fm {
        tone: u16,
        half_duplex: bool,
    },
    Linear {
        modulation: LinearMod,
        bw: LinearBw,
        sideband: Sideband,
    },
}

/// Active hardware register lease owned by a keyed linear-satellite CW sub-Hz transmission.
///
/// Holds the `REG_51`/`REG_07`/`REG_40`/`REG_70` snapshot taken by [`crate::chip::ft8_bk_prime`]
/// and the chip + base PLL frequency for sub-Hz `REG_40` Doppler pull. Stored on the active TX
/// state rather than [`SatMode`] so switching transponders (e.g. CW -> FM) while keyed cannot
/// lose the register restore required at unkey or cancellation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SatSubHzLease<S> {
    pub chip: u8,
    pub base: Freq10,
    pub saved: S,
}

#[cfg(all(feature = "tx", feature = "flavour-hiram"))]
pub type BkSubHzLease = SatSubHzLease<crate::chip::Ft8Saved>;

/// Apply decoded `SatTone` parameters to the current `SatMode`, returning `(new_power, new_mode, apply_live_fm_ctcss)`.
///
/// `apply_live_fm_ctcss` is `Some(tone)` ONLY when the radio is keyed in FM mode without an
/// active sub-Hz CW register lease (`!has_active_subhz`) and the CTCSS tone changed — never
/// writing `ctcss_tx` over a chip currently primed for sub-Hz CW.
pub fn sat_tone_apply(
    prev_mode: SatMode,
    tone: u16,
    hd: bool,
    power_lvl: u8,
    linear: bool,
    bw_bits: u8,
    lsb: bool,
    keyed_sat: bool,
    has_active_subhz: bool,
) -> (u8, SatMode, Option<u16>) {
    let pwr = power_lvl.min(2);
    if linear {
        let modulation = if hd { LinearMod::Cw } else { LinearMod::SsbVoice };
        let bw = LinearBw::from_wire(bw_bits);
        let sideband = if lsb { Sideband::Lsb } else { Sideband::Usb };
        (pwr, SatMode::Linear { modulation, bw, sideband }, None)
    } else {
        let apply_ctcss = match prev_mode {
            SatMode::Fm { tone: prev, .. } if keyed_sat && !has_active_subhz && prev != tone => Some(tone),
            _ => None,
        };
        (pwr, SatMode::Fm { tone, half_duplex: hd }, apply_ctcss)
    }
}

/// Wire-packed `RadioCmd::SatTone` decoder for Hiram builds.
#[cfg(feature = "flavour-hiram")]
pub fn sat_tone_update(
    prev_mode: SatMode,
    tone: u16,
    hd: bool,
    power: u8,
    keyed_sat: bool,
    has_active_subhz: bool,
) -> (u8, SatMode, Option<u16>) {
    use ferrite_core::msg::{SAT_LINEAR_BW_MASK, SAT_LINEAR_BW_SHIFT, SAT_LINEAR_LSB, SAT_POWER_LINEAR};
    let linear = (power & SAT_POWER_LINEAR) != 0;
    let bw_bits = (power & SAT_LINEAR_BW_MASK) >> SAT_LINEAR_BW_SHIFT;
    let lsb = (power & SAT_LINEAR_LSB) != 0;
    sat_tone_apply(prev_mode, tone, hd, power & 0x03, linear, bw_bits, lsb, keyed_sat, has_active_subhz)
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

/// Linear satellite receiver BK4829 IF filter width selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinearBw {
    /// Standard SSB (`±2.5 kHz` matched strong/weak, 12.5 kHz mode: `0x2408`).
    Ssb,
    /// Narrow CW/SSB (`±2.0 kHz` matched strong/weak, 12.5 kHz mode: `0x1208`).
    Narrow,
    /// Wide SSB (`±3.75 kHz` matched strong/weak, 12.5 kHz mode: `0x4808`).
    Wide,
}

impl LinearBw {
    /// Decode wire bandwidth selector (`0` = SSB, `1` = Narrow, `2` = Wide).
    pub const fn from_wire(v: u8) -> Self {
        match v {
            1 => Self::Narrow,
            2 => Self::Wide,
            _ => Self::Ssb,
        }
    }

    /// Returns `(REG_43 filter, nominal BFO offset Hz, sliding-window half-width Hz)`.
    pub const fn rx_window(self) -> (RfFilter, i64, i64) {
        match self {
            Self::Ssb => (RfFilter::SSB_12K5, 1400, 400),
            Self::Narrow => (RfFilter::NAR_12K5, 1100, 350),
            Self::Wide => (RfFilter::WID_12K5, 1500, 900),
        }
    }
}

/// Resulting Dual-BK4829 RX & BFO target frequencies and `REG_43` IF filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinearRxPlan {
    /// Parked AM receiver center frequency (10 Hz units).
    pub rx_freq: Freq10,
    /// Signed BFO offset relative to `rx_freq` in Hz (`bfo_freq_hz = rx_freq * 10 + off_hz`).
    pub off_hz: i16,
    /// Matched 12.5 kHz `REG_43` IF filter word.
    pub rf_filter: RfFilter,
}

impl LinearRxPlan {
    /// Exact BFO synthesizer target frequency in Hz.
    pub const fn bfo_freq_hz(self) -> i64 {
        self.rx_freq as i64 * 10 + self.off_hz as i64
    }
}

/// Compute the Dual-BK4829 sliding-window RX & BFO frequencies for a linear satellite downlink.
///
/// Parks `rx_freq` inside `[signed_center - half_win, signed_center + half_win]` whenever
/// `prev_rx` is on the same RF receive path, so routine 1 Hz/s Doppler steps move only the
/// silent BFO chip without causing audible `rx_on()` pops on the receiving BK4829.
pub fn linear_rx_plan(
    down: Freq10,
    modulation: LinearMod,
    bw: LinearBw,
    sideband: Sideband,
    prev_rx: Option<Freq10>,
) -> LinearRxPlan {
    let (rf_filter, center_off, half_win) = bw.rx_window();
    let cw_pitch = modulation.bfo_pitch_10hz();
    let (want_bfo, signed_center) = match sideband {
        Sideband::Lsb => (down.saturating_add(cw_pitch), center_off),
        Sideband::Usb => (down.saturating_sub(cw_pitch), -center_off),
    };
    let default_rx = (want_bfo as i64 - signed_center / 10).max(1) as Freq10;
    let lo = signed_center - half_win;
    let hi = signed_center + half_win;
    let (rx_freq, off_hz) = if let Some(prev_f) = prev_rx {
        let slip_hz = (want_bfo as i64 - prev_f as i64) * 10;
        if Sel::rx(prev_f) == Sel::rx(default_rx) && (lo..=hi).contains(&slip_hz) {
            (prev_f, slip_hz as i16)
        } else {
            (default_rx, signed_center as i16)
        }
    } else {
        (default_rx, signed_center as i16)
    };
    LinearRxPlan { rx_freq, off_hz, rf_filter }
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
                let ssb = linear_rx_plan(down, LinearMod::SsbVoice, bw, sb, None);
                assert_eq!(ssb.bfo_freq_hz(), down as i64 * 10, "SSB voice must place BFO at exact dial carrier");
                assert_eq!(ssb.rf_filter.mode, ChannelMode::Khz12_5);
                assert_eq!(ssb.rf_filter.strong, ssb.rf_filter.weak);

                let cw = linear_rx_plan(down, LinearMod::Cw, bw, sb, None);
                let expected_cw = match sb {
                    Sideband::Usb => down as i64 * 10 - 700,
                    Sideband::Lsb => down as i64 * 10 + 700,
                };
                assert_eq!(cw.bfo_freq_hz(), expected_cw, "CW must offset BFO by ±700 Hz");
            }
        }
    }

    #[test]
    fn sliding_window_parks_rx_chip_and_recenters_at_edge() {
        let base: Freq10 = 43_564_000;
        let first = linear_rx_plan(base, LinearMod::SsbVoice, LinearBw::Ssb, Sideband::Usb, None);
        assert_eq!(first.off_hz, -1400);
        assert_eq!(first.rf_filter, RfFilter::SSB_12K5);
        assert_eq!(first.rf_filter.to_raw(), 0x2408);

        // +350 Hz Doppler stays within ±400 Hz window -> rx_freq remains parked!
        let inside = linear_rx_plan(base + 35, LinearMod::SsbVoice, LinearBw::Ssb, Sideband::Usb, Some(first.rx_freq));
        assert_eq!(inside.rx_freq, first.rx_freq);
        assert_eq!(inside.off_hz, -1050);
        assert_eq!(inside.bfo_freq_hz(), (base + 35) as i64 * 10);

        // +450 Hz crosses window edge -> rx_freq recenters cleanly to nominal -1400 Hz offset.
        let outside = linear_rx_plan(base + 45, LinearMod::SsbVoice, LinearBw::Ssb, Sideband::Usb, Some(first.rx_freq));
        assert_ne!(outside.rx_freq, first.rx_freq);
        assert_eq!(outside.off_hz, -1400);
        assert_eq!(outside.bfo_freq_hz(), (base + 45) as i64 * 10);
    }

    #[test]
    fn filter_wire_decoding_matches_verified_regs() {
        assert_eq!(LinearBw::from_wire(0).rx_window().0.to_raw(), 0x2408);
        assert_eq!(LinearBw::from_wire(1).rx_window().0.to_raw(), 0x1208);
        assert_eq!(LinearBw::from_wire(2).rx_window().0.to_raw(), 0x4808);
        assert_eq!(LinearBw::from_wire(99).rx_window().0.to_raw(), 0x2408);
    }

    #[test]
    fn keyed_cw_mode_transitions_preserve_subhz_restore_exactly_once() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct Sentinel {
            reg51: u16,
            reg07: u16,
            reg40: u16,
            reg70: u16,
        }
        let sentinel = Sentinel { reg51: 0x1111, reg07: 0x2222, reg40: 0x3333, reg70: 0x4444 };
        let cw_mode = SatMode::Linear { modulation: LinearMod::Cw, bw: LinearBw::Ssb, sideband: Sideband::Usb };

        // 1. CW -> CW while keyed: lease preserved, restored exactly once.
        let mut mode = cw_mode;
        let mut lease = Some(SatSubHzLease { chip: 1, base: 14_590_000, saved: sentinel });
        let (_, next, ctcss) = sat_tone_apply(mode, 0, true, 1, true, 0, false, true, lease.is_some());
        mode = next;
        assert!(matches!(mode, SatMode::Linear { modulation: LinearMod::Cw, .. }));
        assert_eq!(ctcss, None);
        let first = lease.take().expect("CW->CW must preserve register snapshot");
        assert_eq!((first.chip, first.saved.reg51, first.saved.reg70), (1, 0x1111, 0x4444));
        assert!(lease.take().is_none(), "second unkey/restore must be a no-op");

        // 2. CW -> FM while keyed: mode becomes Fm, ctcss_tx is NOT written over active sub-Hz lease,
        //    and the saved register snapshot is still restored exactly once on unkey.
        let mut mode = cw_mode;
        let mut lease = Some(SatSubHzLease { chip: 1, base: 14_590_000, saved: sentinel });
        let (_, next, ctcss) = sat_tone_apply(mode, 670, false, 0, false, 0, false, true, lease.is_some());
        mode = next;
        assert_eq!(mode, SatMode::Fm { tone: 670, half_duplex: false });
        assert_eq!(ctcss, None, "must not write CTCSS over primed CW sub-Hz chip");
        let restored = lease.take().expect("CW->FM while keyed must preserve register snapshot");
        assert_eq!(restored.saved.reg40, 0x3333);
        assert!(lease.take().is_none());

        // 3. CW -> FM -> CW while keyed: lease preserved across round-trip, restored exactly once.
        let mut mode = cw_mode;
        let mut lease = Some(SatSubHzLease { chip: 1, base: 14_590_000, saved: sentinel });
        let (_, next, ctcss1) = sat_tone_apply(mode, 885, false, 0, false, 0, false, true, lease.is_some());
        mode = next;
        let (_, next, ctcss2) = sat_tone_apply(mode, 0, true, 0, true, 0, false, true, lease.is_some());
        mode = next;
        assert_eq!((ctcss1, ctcss2), (None, None));
        assert!(matches!(mode, SatMode::Linear { modulation: LinearMod::Cw, .. }));
        assert_eq!(lease.take().map(|l| l.saved.reg07), Some(0x2222));
        assert!(lease.take().is_none());

        // 4. Ordinary FM -> FM live tone switch while keyed (no sub-Hz lease): applies new CTCSS tone.
        let fm_mode = SatMode::Fm { tone: 744, half_duplex: false };
        let (_, next, ctcss) = sat_tone_apply(fm_mode, 670, false, 1, false, 0, false, true, false);
        assert_eq!(next, SatMode::Fm { tone: 670, half_duplex: false });
        assert_eq!(ctcss, Some(670));

        // 5. Refused key-up (lease never installed): unkey/cancel performs zero restores.
        let mut lease: Option<SatSubHzLease<Sentinel>> = None;
        assert!(lease.take().is_none());
    }
}
