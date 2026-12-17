//! RTSSB ("Radtel SSB") purpose-built HF/VHF/UHF SSB transceiver runtime state inside [`App`].
//!
//! - RX `< 30 MHz`: SI4732 USB/LSB with selectable hardware passband (`1.2 / 2.2 / 3.0 / 4.0 kHz`),
//!   RIT/shift, AGC (`FAST/MED/SLOW`), and SNR Noise Reduction (`OFF/LOW/MED/HIGH`).
//! - RX `>= 30 MHz`: Dual-BK4829 Internal BFO USB/LSB (`6m / 2m / 70cm`).
//! - TX (`17m..70cm`, hold physical PTT): Live-Mic W9GR CESSB+ Polar EER SSB voice transmitter
//!   using the idle BK4829 as a zero-RF mic codec (`AUX_POLAR_MIC`).
//! - Shares `app.rtcw`'s 24-bin `0–3.0 kHz` panafall buffer (`ZERO` extra DSP RAM).

use ferrite_core::freq::Freq10;
use ferrite_core::msg::RadioCmd;

use crate::link::AuxDigReq;
use crate::rtcw::{CwAgc, CwNr, CW_BW_HZ, RTCW_WF_BINS};
use crate::App;

/// Amateur SSB band preset (`10 Hz` frequency units).
#[derive(Copy, Clone, Debug)]
pub struct SsbBand {
    pub name: &'static [u8],
    pub default_freq10: Freq10,
    pub min_freq10: Freq10,
    pub max_freq10: Freq10,
    pub default_lsb: bool,
    pub tx_ok: bool,
}

pub const SSB_BANDS: [SsbBand; 12] = [
    SsbBand { name: b"160m", default_freq10:    190_000, min_freq10:    180_000, max_freq10:    200_000, default_lsb: true,  tx_ok: false },
    SsbBand { name: b"80m",  default_freq10:    385_000, min_freq10:    350_000, max_freq10:    400_000, default_lsb: true,  tx_ok: false },
    SsbBand { name: b"60m",  default_freq10:    535_700, min_freq10:    533_050, max_freq10:    540_500, default_lsb: false, tx_ok: false },
    SsbBand { name: b"40m",  default_freq10:    718_500, min_freq10:    700_000, max_freq10:    730_000, default_lsb: true,  tx_ok: false },
    SsbBand { name: b"20m",  default_freq10:  1_423_000, min_freq10:  1_400_000, max_freq10:  1_435_000, default_lsb: false, tx_ok: false },
    SsbBand { name: b"17m",  default_freq10:  1_813_000, min_freq10:  1_806_800, max_freq10:  1_816_800, default_lsb: false, tx_ok: true  },
    SsbBand { name: b"15m",  default_freq10:  2_128_000, min_freq10:  2_100_000, max_freq10:  2_145_000, default_lsb: false, tx_ok: true  },
    SsbBand { name: b"12m",  default_freq10:  2_494_000, min_freq10:  2_489_000, max_freq10:  2_499_000, default_lsb: false, tx_ok: true  },
    SsbBand { name: b"10m",  default_freq10:  2_840_000, min_freq10:  2_800_000, max_freq10:  2_970_000, default_lsb: false, tx_ok: true  },
    SsbBand { name: b"6m",   default_freq10:  5_012_500, min_freq10:  5_000_000, max_freq10:  5_400_000, default_lsb: false, tx_ok: true  },
    SsbBand { name: b"2m",   default_freq10: 14_420_000, min_freq10: 14_400_000, max_freq10: 14_800_000, default_lsb: false, tx_ok: true  },
    SsbBand { name: b"70cm", default_freq10: 43_220_000, min_freq10: 42_000_000, max_freq10: 45_000_000, default_lsb: false, tx_ok: true  },
];

pub const SSB_STEPS_HZ: [u16; 5] = [100, 500, 1000, 5000, 10000];

/// Compact RTSSB transceiver state stored on [`App`].
pub struct RtssbState {
    pub band_idx: u8,
    pub freq10: Freq10,
    pub step_idx: u8,
    pub lsb: bool,
    /// SI4732 SSB hardware filter index (`2..=5`: 1.2k, 2.2k, 3.0k, 4.0k; default `4` = 3.0 kHz).
    pub bw_idx: u8,
    /// RIT / passband shift in Hz (`-1000..=+1000`, step 50 Hz; shifts RX without moving TX).
    pub shift_hz: i16,
    /// Signed BFO calibration offset in Hz (inherits RAD950 `rx_corr_hz` on entry).
    pub rx_corr_hz: i16,
    pub agc: CwAgc,
    pub nr: CwNr,
    /// SI4732 RF attenuation setting (`0` = Auto Anti-Clip Hang-AGC, `1..=6` -> `6..36 dB` manual).
    pub rf_atten: u8,
    /// Adaptive Auto-Notch heterodyne carrier killer on RX audio stream (`false` = Off, `true` = Auto).
    pub auto_notch: bool,
    /// W9GR CESSB+ speech processor (`true` = ON, default).
    pub cessb: bool,
    /// Live mic digital gain (`2..=20`, default `10`).
    pub mic_gain: u8,
    /// Silence noise gate (`0..=30`, default `12`).
    pub gate: u8,
    /// TX power: `0` = Flea (0 V PA), `1` = Low, `2` = Mid, `3` = High.
    pub tx_power: u8,
    /// True while PTT is held for live Polar EER SSB voice TX.
    pub tx_active: bool,
    /// True when the user (or once-per-boot auto-cal on HF entry) requested PA-off self-calibration.
    pub cal_pending: bool,
    /// True once automatic boot-time PA-off self-calibration has been triggered for this power cycle.
    pub boot_cal_done: bool,
    /// Pending `AuxDigReq` (start or stop Polar Mic TX) drained by firmware UI task.
    pub tx_req: Option<AuxDigReq>,
}

impl RtssbState {
    pub const fn new() -> Self {
        Self {
            band_idx: 8, // 10m 28.400 MHz USB calling frequency (TX+RX)
            freq10: SSB_BANDS[8].default_freq10,
            step_idx: 2, // 1.0 kHz default voice tuning step
            lsb: false,
            bw_idx: 4, // 3.0 kHz SSB voice filter
            shift_hz: 0,
            rx_corr_hz: 0,
            agc: CwAgc::Med,
            nr: CwNr::Off,
            rf_atten: 0,
            auto_notch: false,
            cessb: true,
            mic_gain: 10,
            gate: 12,
            tx_power: 1, // Low (~1 W) default
            tx_active: false,
            cal_pending: false,
            boot_cal_done: false,
            tx_req: None,
        }
    }

    pub const fn band(&self) -> SsbBand {
        let i = self.band_idx as usize;
        SSB_BANDS[if i < SSB_BANDS.len() { i } else { 8 }]
    }

    pub const fn step_hz(&self) -> u16 {
        let i = self.step_idx as usize;
        SSB_STEPS_HZ[if i < SSB_STEPS_HZ.len() { i } else { 2 }]
    }

    pub fn set_band(&mut self, idx: u8) {
        let i = (idx as usize) % SSB_BANDS.len();
        self.band_idx = i as u8;
        let b = SSB_BANDS[i];
        self.freq10 = b.default_freq10;
        self.lsb = b.default_lsb;
        self.shift_hz = 0;
    }

    pub fn tune(&mut self, delta: i32) {
        let b = self.band();
        let step10 = (self.step_hz() / 10).max(1) as i64;
        let next = (self.freq10 as i64 + delta as i64 * step10).clamp(b.min_freq10 as i64, b.max_freq10 as i64);
        self.freq10 = next as Freq10;
    }

    pub fn cycle_step(&mut self) {
        self.step_idx = ((self.step_idx as usize + 1) % SSB_STEPS_HZ.len()) as u8;
    }

    pub fn bw_hz(&self) -> u16 {
        CW_BW_HZ[(self.bw_idx as usize).clamp(2, 5)]
    }

    pub fn bw_label(&self) -> &'static [u8] {
        match self.bw_idx {
            2 => b"1.2k",
            3 => b"2.2k",
            4 => b"3.0k",
            _ => b"4.0k",
        }
    }

    pub fn power_label(&self) -> &'static [u8] {
        match self.tx_power {
            0 => b"Flea",
            1 => b"Low",
            2 => b"Mid",
            _ => b"High",
        }
    }

    pub fn sideband_label(&self) -> &'static [u8] {
        if self.lsb { b"LSB" } else { b"USB" }
    }

    /// Manual SI4732 RF attenuation in dB (`0` = Auto Anti-Clip Hang-AGC, `6..=36` dB fixed).
    pub const fn rf_atten_db(&self) -> u8 {
        let a = if self.rf_atten > 6 { 6 } else { self.rf_atten };
        a * 6
    }

    /// Pack `(bw_idx, agc, nr, on)` plus bit 7 (`lsb`) into `RadioCmd::RtcwRx.bw_on`.
    pub fn pack_bw_on(&self) -> u8 {
        let base = 1 + self.bw_idx.clamp(2, 5) + (self.agc as u8).min(2) * 6 + (self.nr as u8).min(3) * 18;
        if self.lsb { base | 0x80 } else { base }
    }

    /// True if panafall bin `b` (`0..24`, center `(b + 0.5) * 125 Hz`) falls inside the active voice passband.
    pub fn bin_in_passband(&self, b: usize) -> bool {
        if b >= RTCW_WF_BINS {
            return false;
        }
        let f = (b as i32) * 125 + 62;
        let bw = self.bw_hz() as i32;
        let lo = (200 + self.shift_hz as i32).clamp(0, 2400);
        let hi = (lo + bw).min(3000);
        f >= lo && f <= hi
    }
}

impl App {
    /// Boot into `Hiram Hub` on ARM firmware (keeps host/simulator tests on `Screen::Home`).
    pub fn start_hiram_hub(&mut self) {
        self.hiram_boot = true;
        if matches!(self.screen, crate::screens::Screen::Home) {
            self.screen = crate::screens::Screen::HiramHub(Default::default());
        }
    }

    /// True while the RTSSB screen is open (or on the back stack).
    pub fn rtssb_open(&self) -> bool {
        matches!(self.screen, crate::screens::Screen::Rtssb(_))
            || self.back.iter().flatten().any(|s| matches!(s, crate::screens::Screen::Rtssb(_)))
    }

    /// Called by `activity::start_cmds(Mode::Rtssb)`.
    pub(crate) fn rtssb_start(&mut self) {
        if let Some(h) = self.rad950d.as_deref() {
            self.rtssb.rx_corr_hz = h.profile.effective_rx_corr_hz(self.rtssb.freq10);
        }
        self.rtssb.tx_active = false;
        self.rtssb.cal_pending = false;
        self.rtssb.tx_req = None;
        self.rtcw.clear_wf();
        self.rtssb_retune();
        // Auto-trigger one silent PA-off BFO + REG_40 slope calibration on first HF TX-band entry per boot.
        let f = self.rtssb.freq10;
        if !self.rtssb.boot_cal_done && f >= 1_800_000 && f < 3_000_000 && self.radio.ssb_patch {
            self.rtssb.boot_cal_done = true;
            self.rtssb.cal_pending = true;
        }
    }

    /// Called by `activity::stop_mode(Mode::Rtssb)`.
    pub(crate) fn rtssb_stop(&mut self) {
        if self.rtssb.tx_active {
            self.rtssb.tx_active = false;
            self.rtssb.tx_req = Some(AuxDigReq {
                freq_hz: 0,
                mode: 6,
                power_flea: 0,
                m0: 0,
                param: 0,
                text_len: 0,
                text: [0; 32],
            });
        }
        self.out.push(RadioCmd::RtcwRx { dial: 0, rx_corr_hz: 0, bw_on: 0 });
    }

    /// Retune the RTSSB receiver (`SI4732` USB/LSB below 30 MHz; Dual-BK4829 Internal BFO at `>= 30 MHz`).
    pub(crate) fn rtssb_retune(&mut self) {
        if self.radio.mode == crate::screens::activity::Mode::Rtssb {
            let dial = self.rtssb.freq10;
            if dial < 3_000_000 {
                if let Some(h) = self.rad950d.as_deref() {
                    if h.profile.freq_cal_done || h.profile.rx_ppm != 0 || h.profile.rx_corr_hz != 0 {
                        self.rtssb.rx_corr_hz = h.profile.effective_rx_corr_hz(dial);
                    }
                }
            }
            let rx_corr_hz = if dial >= 3_000_000 {
                self.rtssb.shift_hz
            } else {
                self.rtssb.rx_corr_hz.saturating_add(self.rtssb.shift_hz)
            };
            let bw_on = self.rtssb.pack_bw_on();
            self.out.push(RadioCmd::RtcwRx { dial, rx_corr_hz, bw_on });
        }
    }

    /// Handle physical PTT press/release in RTSSB (Live Mic CESSB+ Polar EER SSB voice TX).
    pub(crate) fn rtssb_ptt(&mut self, down: bool) {
        if down {
            if self.rtssb.tx_active {
                return;
            }
            if !self.rtssb.band().tx_ok {
                self.show_toast(b"RX-only band", b"TX on 17m-70cm", false);
                return;
            }
            let power_flea = if self.rtssb.tx_power == 0 {
                0x80
            } else {
                (self.rtssb.tx_power - 1).min(2)
            };
            let mut text = [0u8; 32];
            text[0] = u8::from(self.rtssb.lsb);
            text[1] = self.rtssb.mic_gain.clamp(2, 20);
            text[2] = self.rtssb.gate.min(30);
            text[3] = 0; // live mic (no DAC1 tone injection)
            text[4] = if self.rtssb.cessb { 4 } else { 0x84 };
            self.radio.refusals_at_key = self.radio.refusals_seen;
            self.rtssb.tx_active = true;
            self.rtssb.tx_req = Some(AuxDigReq {
                freq_hz: self.rtssb.freq10.saturating_mul(10),
                mode: 6, // AUX_POLAR_MIC
                power_flea,
                m0: 0, // auto 40 USB / 216 LSB with exact zero-beat trim
                param: 0,
                text_len: 5,
                text,
            });
        } else if self.rtssb.tx_active {
            self.rtssb.tx_active = false;
            self.rtssb.tx_req = Some(AuxDigReq {
                freq_hz: 0,
                mode: 6,
                power_flea: 0,
                m0: 0,
                param: 0,
                text_len: 0,
                text: [0; 32],
            });
        }
    }

    /// Trigger PA-off internal leakage self-calibration (`BFO` + `REG_40` slope) on HF TX bands (`17m–10m`).
    pub(crate) fn rtssb_self_cal(&mut self) {
        let f = self.rtssb.freq10;
        if f < 1_800_000 || f >= 3_000_000 {
            self.show_toast(b"Self-Cal HF only", b"Use 17m-10m band", false);
            return;
        }
        self.rtssb.cal_pending = true;
        self.show_toast(b"Self-Cal running", b"PA-off 1.5s sweep", false);
    }

    /// Take pending RTSSB self-cal target RF frequency (`dial + 1,500 Hz` for USB or `dial - 1,500 Hz` for LSB).
    pub fn rtssb_take_self_cal(&mut self) -> Option<Freq10> {
        if !self.rtssb.cal_pending {
            return None;
        }
        self.rtssb.cal_pending = false;
        let f = self.rtssb.freq10;
        Some(if self.rtssb.lsb { f.saturating_sub(150) } else { f.saturating_add(150) })
    }

    /// Apply DSP `ToneCal` result (`freq_dhz`, `snr_db`, `slope_1e4`) to RTSSB's `rx_corr_hz` and retune.
    pub fn rtssb_on_self_cal(&mut self, res: Option<ferrite_core::uft8::CalResult>) {
        if let Some(c) = res {
            let peak_hz = (c.freq_dhz as i32 + 5) / 10;
            let err = if self.rtssb.lsb {
                peak_hz - 1500
            } else {
                1500 - peak_hz
            };
            let new_corr = (self.rtssb.rx_corr_hz as i32 + err).clamp(-4000, 4000) as i16;
            self.rtssb.rx_corr_hz = new_corr;
            if self.rtssb.freq10 < 3_000_000 {
                let dial_khz = (self.rtssb.freq10 / 100) as i64;
                if dial_khz > 0 {
                    if let Some(h) = self.rad950d.as_deref_mut() {
                        let round = if new_corr >= 0 { dial_khz / 2 } else { -(dial_khz / 2) };
                        h.profile.rx_ppm = ((new_corr as i64 * 1000 + round) / dial_khz).clamp(-80, 80) as i8;
                        h.profile.rx_corr_hz = 0;
                        h.profile.freq_cal_done = true;
                        h.profile_dirty = true;
                    }
                }
            }
            self.rtssb_retune();
            self.show_toast(b"Self-Cal OK", b"BFO + REG40 locked", false);
        } else {
            self.show_toast(b"Self-Cal failed", b"Weak leakage", false);
        }
    }

    /// Take a pending RTSSB Polar EER TX start/stop request (drained by firmware UI loop).
    pub fn take_rtssb_tx_req(&mut self) -> Option<AuxDigReq> {
        self.rtssb.tx_req.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtssb_band_vfo_lsb_and_ptt_rules() {
        let mut s = RtssbState::new();
        assert_eq!(s.band().name, b"10m");
        assert!(!s.lsb);
        assert!(s.cessb);
        assert_eq!(s.pack_bw_on() & 0x80, 0);
        s.tune(5); // +5 kHz
        assert_eq!(s.freq10, 2_840_500);
        s.lsb = true;
        assert_ne!(s.pack_bw_on() & 0x80, 0);

        // Switch to 40m -> auto LSB and RX-only (band index 3: 160m, 80m, 60m, 40m)
        s.set_band(3);
        assert_eq!(s.band().name, b"40m");
        assert!(s.lsb);
        assert!(!s.band().tx_ok);
    }
}
