//! The SI4732's SSB patch, as the flasher bundles it and as the store keeps it (HF-18 to HF-21; firmware-design
//! "SSB patch store"). Ferrite never ships the patch: the flasher (`--ssb-from`) takes it from the owner's own stock
//! file and appends it to the image; the firmware copies it to SPI flash (layout::SSB_PATCH) at boot.

use crate::layout::SSB_PATCH;
use crate::sha256::Sha256;

/// The header in front of a patch, in the flasher's bundle and in SPI flash: 64 bytes.
pub const HEADER: usize = 64;
/// The bundle's magic (`tools/ssbpatch.py`).
pub const BUNDLE_MAGIC: [u8; 8] = *b"FERRSSB1";
/// The stored copy's magic, at SSB_PATCH.start.
pub const STORE_MAGIC: [u8; 4] = *b"SSB1";
/// Where it came from (the stored header's source field).
pub const SOURCE_FLASHER: u8 = 1;
pub const SOURCE_LINK: u8 = 2;
/// The SHA-256 of the patch in stock V0.18-V0.29 (`tools/ssbpatch.py` KNOWN_SHA256): a different one is accepted
/// but reported (HF-18).
pub const KNOWN_SHA256: [u8; 32] = [
    0x34, 0x30, 0x76, 0xb9, 0xe4, 0x72, 0x60, 0x56, 0xe8, 0xdb, 0x46, 0x98, 0x34, 0xf2, 0x61, 0x0e, 0x56, 0x83, 0x09, 0x5b,
    0xf1, 0x9b, 0x41, 0x67, 0x4e, 0xb5, 0xd5, 0xbf, 0x0f, 0xa3, 0xdc, 0x9f,
];

/// A patch's length (bytes) and hash, from either header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Patch {
    pub len: u32,
    pub sha: [u8; 32],
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The length a patch may have: whole 8-byte records, at least 500 of them (`ssbpatch.py`'s floor), fitting the
/// SPI region after its header.
fn len_ok(len: u32, records: u32) -> bool {
    len.is_multiple_of(8) && records == len / 8 && records >= 500 && (HEADER as u32 + len) <= SSB_PATCH.end - SSB_PATCH.start
}

/// LINK-73: a patch of this length may be stored (whole records, enough of them, fitting the region).
pub fn len_valid(len: u32) -> bool {
    len_ok(len, len / 8)
}

/// The flasher's bundle header: b"FERRSSB1", u32 length, u32 records, u32 reserved, SHA-256.
pub fn bundle(h: &[u8; HEADER]) -> Option<Patch> {
    (h[..8] == BUNDLE_MAGIC && len_ok(u32le(h, 8), u32le(h, 12))).then(|| Patch { len: u32le(h, 8), sha: h[20..52].try_into().unwrap() })
}

/// The stored header: b"SSB1", u32 length, u32 records, source byte, 3 spare, SHA-256, zeros to 64.
pub fn stored(h: &[u8; HEADER]) -> Option<Patch> {
    (h[..4] == STORE_MAGIC && len_ok(u32le(h, 4), u32le(h, 8))).then(|| Patch { len: u32le(h, 4), sha: h[16..48].try_into().unwrap() })
}

/// The stored header for `p`.
pub fn store_header(p: &Patch, source: u8) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[..4].copy_from_slice(&STORE_MAGIC);
    h[4..8].copy_from_slice(&p.len.to_le_bytes());
    h[8..12].copy_from_slice(&(p.len / 8).to_le_bytes());
    h[12] = source;
    h[16..48].copy_from_slice(&p.sha);
    h
}

/// The patch's records start with 0x15 (a block's first) or 0x16 (the rest), and the first is a 0x15: the chip's
/// download framing. A cheap check before trusting a hash match.
pub fn records_ok(patch: &[u8]) -> bool {
    patch.len().is_multiple_of(8) && patch.first() == Some(&0x15) && patch.chunks(8).all(|r| r[0] == 0x15 || r[0] == 0x16)
}

/// The SHA-256 of a patch fed in pieces (reads from SPI or MCU flash in chunks).
pub fn hasher() -> Sha256 {
    Sha256::new()
}

/// HF-19: CW is received as USB this far below the frequency shown, so a carrier on it is heard as a tone of
/// this pitch (Hz).
pub const CW_PITCH_HZ: u32 = 700;

/// Glitchless SI4732 sliding-window BFO half-span (Hz). Keeping `SSB_BFO` inside `±10 kHz`
/// (well within SI4732's `±16,383 Hz` property range and leaving `±6 kHz` headroom for crystal
/// `rx_corr_hz` + RIT shift) allows 20 kHz of continuous VFO tuning with zero `AM_TUNE_FREQ`
/// PLL retune mute/"chuff" across 1 kHz boundaries.
#[cfg(feature = "flavour-hiram")]
pub const BFO_WINDOW_HZ: i32 = 10_000;

/// HF-19.1: how far SSB_BFO moves the chip from its tune (Hz): the chip stays on a grid twice this wide and
/// the BFO does the rest, so tuning across a whole kHz never retunes it (ferrite#368; the ATS Mini's firmware keeps
/// the same 28 kHz grid). SSB_BFO takes ±16383.
pub const BFO_MAX_HZ: u32 = 14_000;

/// HF-19.1: how the SI4732 tunes a frequency (10 Hz units) in SSB: the kHz for its tune command, the nearest point
/// of a 28 kHz grid (kept inside the chip's 149-30000 kHz), the sideband (true = USB; CW is USB), and the rest as
/// SSB_BFO in Hz. CW tunes [`CW_PITCH_HZ`] below. The chip hears the tune minus SSB_BFO, so the rest goes
/// negated (ferrite#368: sent as it was, 7074.53 was heard at 7073.47; the ATS Mini's firmware negates it too).
pub fn tune(freq: crate::freq::Freq10, mode_usb: bool, cw: bool) -> (u16, bool, i16) {
    let f = if cw { freq.saturating_sub(CW_PITCH_HZ / 10) } else { freq };
    let hz = f * 10;
    let grid = (hz + BFO_MAX_HZ) / (2 * BFO_MAX_HZ) * (2 * BFO_MAX_HZ);
    let khz = (grid / 1000).clamp(149, 30_000);
    (khz as u16, mode_usb || cw, (khz as i32 * 1000 - hz as i32).clamp(-16_383, 16_383) as i16) // the clamp: only below the chip's range
}

/// HF-19: SSB_MODE's audio bandwidth code for the HF screen's SSB filter (its order: 3, 2.2, 1.2, 0.5 kHz; the
/// chip's codes 0 = 1.2, 1 = 2.2, 2 = 3.0, 3 = 4.0, 4 = 0.5, 5 = 1.0 kHz).
pub fn audio_bw(filter: u8) -> u8 {
    [2, 1, 0, 4][filter as usize % 4]
}

/// Glitchless sliding-window SI4732 SSB tuning:
/// If the chip is already tuned on the same sideband at `cur = Some((cur_khz, cur_usb))` and the exact
/// `SSB_BFO = (cur_khz * 1000 - dial_hz) + rx_corr_hz` stays within `±BFO_WINDOW_HZ`, keep `cur_khz`
/// parked so the caller only sends a single sub-millisecond `SSB_BFO` property write (zero mute/chuff!).
/// Otherwise re-center `khz` cleanly on `round(dial_hz / 1000)`.
#[cfg(feature = "flavour-hiram")]
pub fn tune_sliding(
    cur: Option<(u16, bool)>,
    freq: crate::freq::Freq10,
    mode_usb: bool,
    cw: bool,
    rx_corr_hz: i16,
) -> (u16, bool, i16) {
    let f = if cw { freq.saturating_sub(CW_PITCH_HZ / 10) } else { freq };
    let usb = mode_usb || cw;
    let dial_hz = f as i64 * 10;
    if let Some((cur_khz, cur_usb)) = cur {
        if cur_usb == usb && cur_khz > 0 {
            let bfo = (cur_khz as i64) * 1000 - dial_hz + (rx_corr_hz as i64);
            if bfo >= -(BFO_WINDOW_HZ as i64) && bfo <= (BFO_WINDOW_HZ as i64) {
                return (cur_khz, usb, bfo as i16);
            }
        }
    }
    let khz = ((dial_hz + 500) / 1000).clamp(0, 65_535) as u16;
    let bfo = ((khz as i64) * 1000 - dial_hz + (rx_corr_hz as i64)).clamp(-16_000, 16_000) as i16;
    (khz, usb, bfo)
}

/// AN332 `SBCUTFLT` recommendation: `0` (sharp band-pass skirt) for narrow CW/data filters
/// (`500 Hz = 4`, `1.0 kHz = 5`, `1.2 kHz = 0`), `1` (low-pass) for wide SSB voice (`2.2/3.0/4.0 kHz`).
#[cfg(feature = "flavour-hiram")]
#[inline]
pub const fn sideband_cutoff(audio_bw: u8) -> u8 {
    match audio_bw {
        0 | 4 | 5 => 0,
        _ => 1,
    }
}

/// Closed-loop anti-clip SI4732 RF Attenuation (`AM_AGC_OVERRIDE`, `0..=37 dB`) + Audio Output Anti-Clip
/// Leveler (`RX_VOLUME`, `34..=48`) with configurable Hang-AGC (`FAST / MED / SLOW`).
/// - RF attenuation responds ONLY to strong RF front-end overload (`rssi_dbuv >= 62`, or manual override),
///   keeping full S1 sensitivity on weak signals.
/// - Audio volume responds to `AUDIO_CLIPS` / `AUDIO_PEAK` so `SI4732 AVC ON` never clips `PA2 ADC1`
///   even on loud band noise or S9+40 signals.
#[cfg(feature = "flavour-hiram")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiAgcCtrl {
    atten_db: u8,
    vol: u8,
    rf_hang_ms: u16,
    rf_decay_ms: u16,
    vol_hang_ms: u16,
    vol_decay_ms: u16,
    last_clips: u32,
    seeded: bool,
}

#[cfg(feature = "flavour-hiram")]
impl SiAgcCtrl {
    /// Nominal SI4732 SSB/CW output volume (`48 / 63`): keeps `AVC ON` peaks cleanly below `PA2 ADC1` rail.
    pub const NOMINAL_VOL: u8 = 48;
    pub const MIN_VOL: u8 = 34;

    pub const fn new() -> Self {
        Self {
            atten_db: 0,
            vol: Self::NOMINAL_VOL,
            rf_hang_ms: 0,
            rf_decay_ms: 0,
            vol_hang_ms: 0,
            vol_decay_ms: 0,
            last_clips: 0,
            seeded: false,
        }
    }

    pub fn reset(&mut self, total_clips: u32) {
        self.atten_db = 0;
        self.vol = Self::NOMINAL_VOL;
        self.rf_hang_ms = 0;
        self.rf_decay_ms = 0;
        self.vol_hang_ms = 0;
        self.vol_decay_ms = 0;
        self.last_clips = total_clips;
        self.seeded = true;
    }

    pub const fn atten_db(&self) -> u8 {
        self.atten_db
    }

    pub const fn vol(&self) -> u8 {
        self.vol
    }

    /// Advance by `dt_ms` using live `AUDIO_CLIPS`, `AUDIO_PEAK` (`0..=32767`), SI4732 `rssi_dbuv`,
    /// `agc_speed` (`0 = FAST`, `1 = MED`, `2 = SLOW`), and `manual_atten` (`0 = Auto`, `1..=37` dB fixed).
    /// Returns `(rf_agc_update, vol_update)` — each `Some(...)` ONLY when hardware needs updating.
    pub fn step(
        &mut self,
        dt_ms: u16,
        total_clips: u32,
        peak: u32,
        rssi_dbuv: u8,
        agc_speed: u8,
        manual_atten: u8,
    ) -> (Option<Option<u8>>, Option<u8>) {
        if !self.seeded {
            self.last_clips = total_clips;
            self.seeded = true;
        }
        let d_clips = total_clips.saturating_sub(self.last_clips);
        self.last_clips = total_clips;

        let hang_target: u16 = match agc_speed {
            0 => 350,  // FAST
            1 => 750,  // MED
            _ => 1400, // SLOW
        };

        // 1. Audio Anti-Clip Output Leveler (`RX_VOLUME`: 34..=48)
        let prev_vol = self.vol;
        let mut next_vol = prev_vol;
        let mut vol_attacked = false;
        if d_clips >= 4 {
            next_vol = next_vol.saturating_sub(3).max(Self::MIN_VOL);
            self.vol_hang_ms = hang_target;
            self.vol_decay_ms = 0;
            vol_attacked = true;
        } else if d_clips > 0 || peak >= 26_500 {
            next_vol = next_vol.saturating_sub(2).max(Self::MIN_VOL);
            self.vol_hang_ms = hang_target;
            self.vol_decay_ms = 0;
            vol_attacked = true;
        }
        if !vol_attacked && next_vol < Self::NOMINAL_VOL {
            if peak >= 20_000 {
                self.vol_hang_ms = self.vol_hang_ms.max(hang_target / 2);
                self.vol_decay_ms = 0;
            } else if self.vol_hang_ms > 0 {
                self.vol_hang_ms = self.vol_hang_ms.saturating_sub(dt_ms);
            } else if peak < 15_000 {
                self.vol_decay_ms = self.vol_decay_ms.saturating_add(dt_ms);
                if self.vol_decay_ms >= 250 {
                    let steps = (self.vol_decay_ms / 250) as u8;
                    self.vol_decay_ms %= 250;
                    next_vol = next_vol.saturating_add(steps).min(Self::NOMINAL_VOL);
                }
            }
        }
        self.vol = next_vol;
        let vol_upd = if next_vol != prev_vol { Some(next_vol) } else { None };

        // 2. RF Front-End Anti-Overload + Hang-AGC (`AM_AGC_OVERRIDE`: 0..=37 dB)
        let prev_att = self.atten_db;
        if manual_atten > 0 {
            let target = manual_atten.min(37);
            self.atten_db = target;
            self.rf_hang_ms = 0;
            self.rf_decay_ms = 0;
            let att_upd = if target != prev_att { Some(Some(target)) } else { None };
            return (att_upd, vol_upd);
        }

        let mut next_att = prev_att;
        let mut rf_attacked = false;
        if rssi_dbuv >= 62 {
            let rf_floor = (((rssi_dbuv - 58) as u16 * 3) / 2).min(37) as u8;
            if rf_floor > next_att {
                next_att = rf_floor;
                rf_attacked = true;
            }
            self.rf_hang_ms = hang_target;
            self.rf_decay_ms = 0;
        }
        // Extreme close-in RF backstop: if volume is already floored and ADC still clips, add RF atten
        if next_vol == Self::MIN_VOL && d_clips >= 4 {
            next_att = next_att.saturating_add(4).min(37);
            self.rf_hang_ms = hang_target;
            self.rf_decay_ms = 0;
            rf_attacked = true;
        }
        if !rf_attacked && next_att > 0 {
            if rssi_dbuv >= 56 {
                self.rf_hang_ms = self.rf_hang_ms.max(hang_target / 2);
                self.rf_decay_ms = 0;
            } else if self.rf_hang_ms > 0 {
                self.rf_hang_ms = self.rf_hang_ms.saturating_sub(dt_ms);
            } else if rssi_dbuv < 54 {
                self.rf_decay_ms = self.rf_decay_ms.saturating_add(dt_ms);
                if self.rf_decay_ms >= 120 {
                    let steps = (self.rf_decay_ms / 120) as u8;
                    self.rf_decay_ms %= 120;
                    next_att = next_att.saturating_sub(steps);
                }
            }
        }
        self.atten_db = next_att;
        let att_upd = if next_att != prev_att {
            Some(if next_att == 0 { None } else { Some(next_att) })
        } else {
            None
        };
        (att_upd, vol_upd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HF-19.1 (ferrite#368): the chip on the 28 kHz grid, the BFO the rest, negated: the chip hears tune - BFO.
    #[test]
    fn tune_splits_grid_and_bfo() {
        assert_eq!(tune(707_400, true, false), (7084, true, 10_000), "7074.00: 7084 - 10 kHz");
        assert_eq!(tune(707_453, false, false), (7084, false, 9_470), "7074.53: 7084 - 9.47 kHz");
        assert_eq!(tune(1_405_000, false, true), (14056, true, 6_700), "CW: 14.050 heard 700 Hz low, on USB");
        assert_eq!(tune(15_000, true, true), (149, true, -300), "CW at 150 kHz: the grid point kept at the chip's 149");
        assert_eq!(tune(2_999_900, true, false), (29_988, true, -11_000), "29.999 MHz: the last grid point under 30 MHz");
    }

    /// HF-19.1: every frequency the SI4732 takes in SSB is heard where it is shown (tune - BFO), with the BFO
    /// inside its range, and 100 Hz steps across a whole kHz keep the chip where it is (ferrite#368).
    #[test]
    fn tune_hears_the_frequency_shown() {
        for f in (15_000u32..3_000_000).step_by(37) {
            let (khz, _, bfo) = tune(f, true, false);
            assert!(bfo.unsigned_abs() as u32 <= BFO_MAX_HZ, "{f}: bfo {bfo}");
            assert_eq!(khz as i32 * 1000 - bfo as i32, f as i32 * 10, "{f}: heard where shown");
        }
        let at = |f| tune(f, false, false).0;
        for k in [7_150u32, 3_700, 14_200] {
            assert_eq!(at(k * 100 - 10), at(k * 100), "{k} kHz: 100 Hz below on the same tune");
            assert_eq!(at(k * 100 + 10), at(k * 100));
        }
    }

    /// HF-19.1: the screen's SSB filters to the chip's codes.
    #[test]
    fn audio_bw_codes() {
        assert_eq!([0, 1, 2, 3].map(audio_bw), [2, 1, 0, 4]);
    }

    fn fake(n: usize) -> std::vec::Vec<u8> {
        (0..n * 8).map(|i| if i % 8 == 0 { if i % 64 == 0 { 0x15 } else { 0x16 } } else { (i * 7) as u8 }).collect()
    }

    /// HF-18: the flasher's header (as tools/ssbpatch.py writes it) parses; the stored header round-trips; wrong
    /// magic, odd lengths, too few records or too long a patch are refused.
    #[test]
    fn headers() {
        let p = fake(1979);
        let sha = crate::sha256::sha256(&p);
        let mut b = [0u8; HEADER];
        b[..8].copy_from_slice(b"FERRSSB1");
        b[8..12].copy_from_slice(&(p.len() as u32).to_le_bytes());
        b[12..16].copy_from_slice(&1979u32.to_le_bytes());
        b[20..52].copy_from_slice(&sha);
        let got = bundle(&b).unwrap();
        assert_eq!(got, Patch { len: 15_832, sha });
        assert_eq!(stored(&store_header(&got, SOURCE_FLASHER)), Some(got));
        let mut bad = b;
        bad[0] = b'X';
        assert!(bundle(&bad).is_none());
        let mut odd = b;
        odd[8] = 3;
        assert!(bundle(&odd).is_none());
        let mut few = b;
        few[8..12].copy_from_slice(&800u32.to_le_bytes());
        few[12..16].copy_from_slice(&100u32.to_le_bytes());
        assert!(bundle(&few).is_none());
        let mut big = b;
        big[8..12].copy_from_slice(&(16_384u32).to_le_bytes());
        big[12..16].copy_from_slice(&2048u32.to_le_bytes());
        assert!(bundle(&big).is_none(), "the header and patch fit the 16 KB region");
        assert!(records_ok(&p));
        assert!(!records_ok(&p[8..]), "starts with a 0x15");
    }

    #[cfg(feature = "flavour-hiram")]
    #[test]
    fn sliding_bfo_crosses_1khz_without_retune_and_recenters_past_window() {
        // Initial tune to 28.0600 MHz USB with -1050 Hz crystal trim -> parks at 28060 kHz, BFO -1050
        let (k0, u0, b0) = tune_sliding(None, 2_806_000, true, false, -1050);
        assert_eq!((k0, u0, b0), (28060, true, -1050));

        // Step across 5 x 1 kHz boundaries (+5.3 kHz) -> stays parked on 28060 kHz (ZERO tune_start!)
        let (k1, u1, b1) = tune_sliding(Some((k0, u0)), 2_806_530, true, false, -1050);
        assert_eq!((k1, u1, b1), (28060, true, -6350));

        // Step downward across 5 x 1 kHz boundaries (-5.2 kHz from 28060 -> 28054.8 kHz) -> still parked!
        let (k2, u2, b2) = tune_sliding(Some((k0, u0)), 2_805_480, true, false, -1050);
        assert_eq!((k2, u2, b2), (28060, true, 4150));

        // Step past ±10 kHz window (+10.5 kHz -> total BFO -11550) -> recenters khz cleanly!
        let (k3, u3, b3) = tune_sliding(Some((k0, u0)), 2_807_050, true, false, -1050);
        assert_eq!((k3, u3, b3), (28071, true, -550));

        // Sideband flip (USB -> LSB) forces clean retune on new sideband
        let (k4, u4, b4) = tune_sliding(Some((k0, u0)), 2_806_000, false, false, -1050);
        assert_eq!((k4, u4, b4), (28060, false, -1050));

        // Sharp skirt: narrow CW/data filters <= 1.2 kHz -> 0; wide voice filters -> 1
        assert_eq!(sideband_cutoff(4), 0); // 500 Hz
        assert_eq!(sideband_cutoff(5), 0); // 1.0 kHz
        assert_eq!(sideband_cutoff(0), 0); // 1.2 kHz
        assert_eq!(sideband_cutoff(1), 1); // 2.2 kHz
        assert_eq!(sideband_cutoff(2), 1); // 3.0 kHz
        assert_eq!(sideband_cutoff(3), 1); // 4.0 kHz
    }

    #[cfg(feature = "flavour-hiram")]
    #[test]
    fn si_agc_ctrl_attacks_hangs_and_decays_smoothly() {
        let mut c = SiAgcCtrl::new();
        c.reset(100);
        // Quiet -> no change
        assert_eq!(c.step(50, 100, 4_000, 20, 0, 0), (None, None));
        // ADC clip on weak/moderate RF -> drops RX_VOLUME cleanly WITHOUT choking RF atten!
        assert_eq!(c.step(50, 112, 32_700, 30, 0, 0), (None, Some(SiAgcCtrl::NOMINAL_VOL - 3)));
        assert_eq!(c.atten_db(), 0);
        // Strong RF overload (rssi_dbuv = 74) -> engages RF atten (24 dB) with hang
        let (rf_upd, _) = c.step(50, 112, 18_000, 74, 0, 0);
        assert_eq!(rf_upd, Some(Some(24)));
        // During FAST hang (350 ms), even if quiet, RF atten holds rock-steady!
        for _ in 0..6 {
            assert_eq!(c.step(50, 112, 2_000, 20, 0, 0).0, None);
        }
        assert_eq!(c.atten_db(), 24);
        // After hang expires, RF atten decays smoothly back to None (0 dB auto)
        let mut saw_none = false;
        for _ in 0..80 {
            if c.step(50, 112, 2_000, 20, 0, 0).0 == Some(None) {
                saw_none = true;
                break;
            }
        }
        assert!(saw_none && c.atten_db() == 0);
        // Manual override pins fixed dB immediately
        assert_eq!(c.step(50, 112, 2_000, 20, 0, 18).0, Some(Some(18)));
        assert_eq!(c.step(50, 112, 2_000, 20, 0, 18).0, None);
    }
}
