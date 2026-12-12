//! HF CW band table and VFO / RIT frequency helpers matching the RT-950 Pro's
//! calibrated HF transmit bands (17m, 15m, 12m, 10m).
//!
//! All frequencies are expressed in `10 Hz` units (`Freq10`, matching Ferrite's convention):
//! e.g., `18_086_00` = `18.08600 MHz`.

/// Frequency in 10 Hz units (identical to `ferrite_core::freq::Freq10`).
pub type Freq10 = u32;

/// An HF CW band supported by the RT-950 Pro (`SI4732` RX on all HF bands; `BK4829` TX on 17m–10m).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CwBand {
    pub name: &'static [u8],
    /// CW sub-band lower edge (10 Hz units).
    pub min_freq10: Freq10,
    /// CW sub-band upper edge (10 Hz units).
    pub max_freq10: Freq10,
    /// Default QRP CW calling frequency (10 Hz units).
    pub qrp_call_freq10: Freq10,
    /// True if BK4829 HF transmit is calibrated/supported on this band (`17m..=10m`); false = SI4732 RX-only.
    pub tx_ok: bool,
}

/// All 13 amateur CW bands (`160m..=20m` SI4732 RX-only; `17m..=10m` SI4732 RX + BK4829 TX;
/// `6m`, `2m`, `70cm` Dual-BK4829 Internal BFO RX + BK4829 TX).
pub const CW_BANDS: [CwBand; 13] = [
    CwBand {
        name: b"160m",
        min_freq10: 180_000, // 1.8000 MHz
        max_freq10: 184_300, // 1.8430 MHz
        qrp_call_freq10: 181_000, // 1.8100 MHz
        tx_ok: false,
    },
    CwBand {
        name: b"80m",
        min_freq10: 350_000, // 3.5000 MHz
        max_freq10: 360_000, // 3.6000 MHz
        qrp_call_freq10: 356_000, // 3.5600 MHz (80m QRP CW)
        tx_ok: false,
    },
    CwBand {
        name: b"60m",
        min_freq10: 533_000, // 5.3300 MHz
        max_freq10: 540_650, // 5.4065 MHz
        qrp_call_freq10: 535_700, // 5.3570 MHz
        tx_ok: false,
    },
    CwBand {
        name: b"40m",
        min_freq10: 700_000, // 7.0000 MHz
        max_freq10: 712_500, // 7.1250 MHz
        qrp_call_freq10: 703_000, // 7.0300 MHz (40m QRP CW)
        tx_ok: false,
    },
    CwBand {
        name: b"30m",
        min_freq10: 1_010_000, // 10.1000 MHz
        max_freq10: 1_015_000, // 10.1500 MHz
        qrp_call_freq10: 1_011_600, // 10.1160 MHz (30m QRP CW)
        tx_ok: false,
    },
    CwBand {
        name: b"20m",
        min_freq10: 1_400_000, // 14.0000 MHz
        max_freq10: 1_415_000, // 14.1500 MHz
        qrp_call_freq10: 1_406_000, // 14.0600 MHz (20m QRP CW)
        tx_ok: false,
    },
    CwBand {
        name: b"17m",
        min_freq10: 1_806_800, // 18.0680 MHz
        max_freq10: 1_811_000, // 18.1100 MHz
        qrp_call_freq10: 1_808_600, // 18.0860 MHz (17m QRP CW)
        tx_ok: true,
    },
    CwBand {
        name: b"15m",
        min_freq10: 2_100_000, // 21.0000 MHz
        max_freq10: 2_120_000, // 21.2000 MHz
        qrp_call_freq10: 2_106_000, // 21.0600 MHz (15m QRP CW)
        tx_ok: true,
    },
    CwBand {
        name: b"12m",
        min_freq10: 2_489_000, // 24.8900 MHz
        max_freq10: 2_493_000, // 24.9300 MHz
        qrp_call_freq10: 2_490_600, // 24.9060 MHz (12m QRP CW)
        tx_ok: true,
    },
    CwBand {
        name: b"10m",
        min_freq10: 2_800_000, // 28.0000 MHz
        max_freq10: 2_830_000, // 28.3000 MHz
        qrp_call_freq10: 2_806_000, // 28.0600 MHz (10m QRP CW)
        tx_ok: true,
    },
    CwBand {
        name: b"6m",
        min_freq10: 5_000_000, // 50.0000 MHz
        max_freq10: 5_015_000, // 50.1500 MHz
        qrp_call_freq10: 5_009_000, // 50.0900 MHz (6m CW)
        tx_ok: true,
    },
    CwBand {
        name: b"2m",
        min_freq10: 14_400_000, // 144.0000 MHz
        max_freq10: 14_600_000, // 146.0000 MHz (includes 2m CW & linear satellite sub-band 145.8-146.0)
        qrp_call_freq10: 14_410_000, // 144.1000 MHz (2m CW calling)
        tx_ok: true,
    },
    CwBand {
        name: b"70cm",
        min_freq10: 43_200_000, // 432.0000 MHz
        max_freq10: 43_800_000, // 438.0000 MHz (includes 70cm CW & linear satellite sub-band 435.0-438.0)
        qrp_call_freq10: 43_210_000, // 432.1000 MHz (70cm CW calling)
        tx_ok: true,
    },
];

/// Tuning step presets in Hz (`10 Hz` .. `1,000 Hz`).
pub const TUNE_STEPS_HZ: [u16; 5] = [10, 50, 100, 500, 1000];

/// VFO state for CW operation (tracks TX carrier frequency, RIT offset, and SI4732 USB RX dial).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CwVfo {
    pub band_idx: u8,
    /// Transmit CW carrier frequency in 10 Hz units.
    pub tx_freq10: Freq10,
    /// Receiver Incremental Tuning offset in Hz (`-1500..=+1500`).
    pub rit_hz: i16,
    /// Index into [`TUNE_STEPS_HZ`].
    pub step_idx: u8,
}

impl CwVfo {
    pub const fn new(band_idx: u8) -> Self {
        let idx = if (band_idx as usize) < CW_BANDS.len() { band_idx } else { 0 };
        Self {
            band_idx: idx,
            tx_freq10: CW_BANDS[idx as usize].qrp_call_freq10,
            rit_hz: 0,
            step_idx: 2, // 100 Hz default step
        }
    }

    pub fn band(&self) -> CwBand {
        CW_BANDS[self.band_idx as usize % CW_BANDS.len()]
    }

    pub fn step_hz(&self) -> u16 {
        TUNE_STEPS_HZ[self.step_idx as usize % TUNE_STEPS_HZ.len()]
    }

    /// Tune VFO by `steps` (positive = up, negative = down), clamped to the current CW sub-band.
    pub fn tune(&mut self, steps: i32) {
        let b = self.band();
        let delta10 = (self.step_hz() as i32 / 10).max(1) * steps;
        let next = (self.tx_freq10 as i64 + delta10 as i64)
            .clamp(b.min_freq10 as i64, b.max_freq10 as i64) as Freq10;
        self.tx_freq10 = next;
    }

    /// Adjust RIT by `delta_hz`, clamped to `±1,500 Hz`.
    pub fn adjust_rit(&mut self, delta_hz: i16) {
        self.rit_hz = self.rit_hz.saturating_add(delta_hz).clamp(-1500, 1500);
    }

    /// Switch band and jump to its QRP CW calling frequency (clearing RIT).
    pub fn set_band(&mut self, band_idx: u8) {
        self.band_idx = band_idx % CW_BANDS.len() as u8;
        self.tx_freq10 = self.band().qrp_call_freq10;
        self.rit_hz = 0;
    }

    /// Compute the SI4732 USB RX dial frequency (10 Hz units) so a CW carrier at
    /// `tx_freq10 + rit_hz` lands at `pitch_hz` (e.g., `700 Hz`) in the USB audio passband.
    pub fn rx_usb_dial10(&self, pitch_hz: u16) -> Freq10 {
        let rx_carrier_hz = (self.tx_freq10 as i64) * 10 + (self.rit_hz as i64);
        let usb_dial_hz = (rx_carrier_hz - pitch_hz as i64).max(0);
        (usb_dial_hz / 10) as Freq10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vfo_zero_beat_usb_dial_math() {
        let mut vfo = CwVfo::new(6); // 17m -> 18.08600 MHz
        assert_eq!(vfo.tx_freq10, 1_808_600);
        assert!(vfo.band().tx_ok);
        // With 700 Hz CW pitch in USB, RX dial should be 18.08530 MHz (700 Hz below carrier)
        assert_eq!(vfo.rx_usb_dial10(700), 1_808_530);
        vfo.adjust_rit(200);
        assert_eq!(vfo.rx_usb_dial10(700), 1_808_550);
        vfo.tune(10); // +10 * 100 Hz = +1 kHz
        assert_eq!(vfo.tx_freq10, 1_808_700);

        let vfo40 = CwVfo::new(3); // 40m RX-only
        assert_eq!(vfo40.tx_freq10, 703_000);
        assert!(!vfo40.band().tx_ok);
    }
}
