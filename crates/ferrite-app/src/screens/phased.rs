//! Phased-Array Receiver Node screen (Concept B2/B3, MENU 0 3 11 or auto-opened by `PHASED_IQ` atomic tune).

use super::shared::Mix;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{ModeLive, RadioCmd};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

// Dirty regions (never use 0: shared::R_HINT = 0).
const R_BANNER: usize = 1;
const R_PFREQ: usize = 2;
const R_TILE0: usize = 3;
const R_TILE1: usize = 4;
const R_TILE2: usize = 5;
const R_TILE3: usize = 6;
const R_LVL_TXT: usize = 7;
const R_LVL_BAR: usize = 8;
const R_CARD: usize = 9;
const R_L1: usize = 10;
const R_L2: usize = 11;
const R_L3: usize = 12;
const R_L4: usize = 13;
const R_L5: usize = 14;

/// Runtime telemetry for the Phased Node screen (~36 B stored on `App`).
#[derive(Clone, Copy, Default)]
pub struct PhasedState {
    pub requested: ferrite_core::phased::Stream,
    pub streaming: bool,
    /// One UI producer across cable and Bluetooth. Retain on Radio backpressure.
    pub bfo_pending: Option<ferrite_core::bfo::Request>,
    /// Shared by both links. Retained until the corresponding task accepts the command.
    pub prealign: Option<ferrite_core::freq::Freq10>,
    pub tone_cal: Option<bool>,
    pub over_bt: bool,
    pub center_hz: u16,
    pub rate_hz: u16,
    pub pkts: u32,
    pub drops: u16,
    pub iq_rms: u8,
    /// Host-reported reference beacon status: 0 = off, 1 = searching, 2 = locked.
    pub ref_state: u8,
    /// Host-reported SI4732 LO offset in 0.1 Hz units (e.g. +423 = +42.3 Hz).
    pub ref_df_01hz: i16,
    pub ref_snr_db: u8,
    /// Host-reported BLE RSSI magnitude (0 = unknown/USB, else `-dBm`).
    pub ble_rssi_neg: u8,
    pub muted: bool,
    pub dim_req: bool,
    /// Active phased-array dial frequency (10 Hz units, supports HF 0.15-30 MHz and VHF/UHF 30-520 MHz BFO).
    pub freq: Freq10,
    /// Latest Dual-BK4829 internal-BFO status `[active, rx_chip, bfo_chip, base_lo, base_hi, on_lo, on_hi]`.
    pub bfo_stat: [u8; 7],
    /// Live calibration & Doppler status `[slope_lo, slope_hi, tone_dhz_lo, tone_dhz_hi, wspr_drift_lo, wspr_drift_hi]`.
    pub cal_stat: [u8; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct PhasedScr;

pub fn open(app: &mut App) -> Screen {
    if app.set.hf.mode != super::hf::USB {
        app.set.hf.mode = super::hf::USB;
    }
    if app.set.hf.agc == 0 {
        app.set.hf.agc = 1;
    }
    app.phased.muted = true;
    app.out.push(RadioCmd::HfSpeaker(false));
    Screen::Phased(PhasedScr)
}

fn band_name(f10: Freq10) -> &'static str {
    match f10 {
        46_000..=49_000 => "630m",
        52_000..=171_000 => "MW",
        180_000..=200_000 => "160m",
        350_000..=400_000 => "80m",
        530_000..=545_000 => "60m",
        700_000..=730_000 => "40m",
        1_010_000..=1_015_000 => "30m",
        1_400_000..=1_435_000 => "20m",
        1_806_800..=1_816_800 => "17m",
        2_100_000..=2_145_000 => "15m",
        2_489_000..=2_499_000 => "12m",
        2_800_000..=2_970_000 => "10m",
        5_000_000..=5_400_000 => "6m",
        14_400_000..=14_800_000 => "2m",
        16_200_000..=16_300_000 => "WX",
        22_200_000..=22_500_000 => "1.25m",
        42_000_000..=45_000_000 => "70cm",
        f if f >= 30_000_000 => "UHF",
        f if f >= 3_000_000 => "VHF",
        _ => "HF",
    }
}

fn push_padded<const N: usize>(b: &mut Buf<N>, v: u32, digits: usize) {
    let mut tmp = [b'0'; 6];
    let mut x = v;
    let d = digits.min(tmp.len());
    for i in (0..d).rev() {
        tmp[i] = b'0' + (x % 10) as u8;
        x /= 10;
    }
    b.push(&tmp[..d]);
}

/// Format signed `1e-7`-degree coordinate rounded to 5 decimal places (`~1.1 m` resolution).
fn push_deg5<const N: usize>(b: &mut Buf<N>, e7: i32) {
    let mag5 = (e7.unsigned_abs() + 50) / 100;
    if e7 < 0 && mag5 > 0 {
        b.push(b"-");
    }
    let _ = uwrite!(b, "{}.", mag5 / 100_000);
    push_padded(b, mag5 % 100_000, 5);
}

/// Format altitude from decimeters (`0.1 m` metric, or rounded whole `ft` when `imperial`).
fn push_alt<const N: usize>(b: &mut Buf<N>, alt_dm: i32, imperial: bool) {
    if imperial {
        let half = if alt_dm >= 0 { 5_000 } else { -5_000 };
        let ft = (alt_dm as i64 * 3_281 + half) / 10_000;
        let _ = uwrite!(b, "{}ft", ft as i32);
    } else {
        if alt_dm < 0 {
            b.push(b"-");
        }
        let mag = alt_dm.unsigned_abs();
        let _ = uwrite!(b, "{}.{}m", mag / 10, mag % 10);
    }
}

fn draw_box(lcd: &mut impl Panel, x: i32, y: i32, w_: i32, h: i32, fill: u16, border: u16) {
    lcd.fill(x, y, w_, h, fill);
    lcd.fill(x, y, w_, 1, border);
    lcd.fill(x, y + h - 1, w_, 1, border);
    lcd.fill(x, y, 1, h, border);
    lcd.fill(x + w_ - 1, y, 1, h, border);
}

fn draw_tile(lcd: &mut impl Panel, x: i32, y: i32, sym: &[u8], lbl: &[u8], col: u16) {
    draw_box(lcd, x, y, 51, 46, SURFACE, col);
    lcd.text4_aligned(x + 25, y + 21, Align::Center, sym, &UI_15B, col, SURFACE);
    lcd.text4_aligned(x + 25, y + 38, Align::Center, lbl, &UI_12B, col, SURFACE);
}

impl View for PhasedScr {
    fn name(self) -> &'static str {
        "Phased node"
    }

    fn title(self, _app: &App, b: &mut Buf<10>) {
        b.set(b"NODE");
    }

    fn own_side1(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        use Press::*;
        match (e.key, e.press) {
            (Key::Exit, Short) => {
                app.phased.requested = ferrite_core::phased::Stream::OFF;
                app.back();
            }
            (Key::Star | Key::Menu, Short) => {
                app.phased.muted = !app.phased.muted;
                app.out.push(RadioCmd::HfSpeaker(!app.phased.muted));
            }
            (Key::Side(1), Short) => {
                app.phased.dim_req = !app.phased.dim_req;
            }
            _ => {}
        }
    }

    fn hints(self, app: &App) -> Hints {
        if app.phased.muted {
            crate::hints!("BACK" "Exit", "SIDE1" "Dim", "*" "Unmute")
        } else {
            crate::hints!("BACK" "Exit", "SIDE1" "Dim", "*" "Mute")
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        let p = app.phased;
        let f10 = if p.freq != 0 { p.freq } else { app.set.hf.freq };
        let is_bfo = f10 >= 3_000_000;
        let agc = app.set.hf.agc;
        let units = app.set.units;

        // 1. Top Go/No-Go Banner (y = 26..58) with 5-char short hardware ID (first Crockford group of About ID)
        let uid = cx.dev.selftest.uid;
        let has_uid = uid != [0; 3];
        let (banner_col, banner_txt): (u16, &[u8]) = if !p.streaming {
            (SUB, if has_uid { b"STANDBY" } else { b"STANDBY - WAIT HOST" })
        } else if p.ref_state == 1 {
            if p.over_bt { (AMBER, b"ACQ REF BLE") } else { (AMBER, b"ACQ REF USB") }
        } else if p.over_bt && p.ble_rssi_neg >= 76 {
            (AMBER, b"WEAK BLE")
        } else if p.over_bt {
            (GREEN, b"STREAM BLE")
        } else {
            (GREEN, b"STREAM USB")
        };
        let mut banner_buf = Buf::<28>::new();
        banner_buf.push(banner_txt);
        if has_uid {
            let id = ferrite_core::uid::text(uid);
            banner_buf.push(b" - ");
            banner_buf.push(&id[..5]);
        }
        let banner_h = Mix::new().n(banner_col as u32).b(banner_buf.as_bytes()).get();
        if app.dirty(R_BANNER, banner_h) {
            redraw_box!(true, lcd, (12, 26, 216, 32, SURFACE), {
                draw_box(lcd, 12, 26, 216, 32, SURFACE, banner_col);
                lcd.text4_aligned(120, 47, Align::Center, banner_buf.as_bytes(), &UI_15B, banner_col, SURFACE);
            });
        }

        // 2. Large Frequency & Band Subline (y = 62..120)
        let freq_h = Mix::new().n(f10).n(agc as u32).get();
        if app.dirty(R_PFREQ, freq_h) {
            redraw_box!(true, lcd, (0, 62, 240, 58, BG), {
                let mut fb = Buf::<16>::new();
                let _ = uwrite!(fb, "{}.", f10 / 100_000);
                push_padded(&mut fb, (f10 / 100) % 1000, 3);
                fb.push(b".");
                push_padded(&mut fb, f10 % 100, 2);
                lcd.text4_aligned(120, 96, Align::Center, fb.as_bytes(), &DIG_28, BLUE, BG);

                let mut sb = Buf::<32>::new();
                if is_bfo {
                    let _ = uwrite!(sb, "{} / BK-BFO / USB", band_name(f10));
                } else if agc == 0 {
                    let _ = uwrite!(sb, "{} / USB / AGC Auto", band_name(f10));
                } else {
                    let _ = uwrite!(sb, "{} / USB / Fixed {}", band_name(f10), agc);
                }
                lcd.text4_aligned(120, 115, Align::Center, sb.as_bytes(), &UI_12B, AMBER, BG);
            });
        }

        // 3. 4-Tile Go/No-Go Strip: PNT | BLE/USB | AGC | REF (y = 124..170)
        let fix = cx.store.data().fix().filter(|f| f.age_s < 30);
        let alt_dm = cx.store.data().fix_alt_dm();
        let (pnt_sym, pnt_col): (&[u8], u16) = match fix {
            Some(f) if f.three_d => (b"3D", GREEN),
            Some(_) => (b"2D", AMBER),
            None => (b"..", AMBER),
        };
        let link_lbl: &[u8] = if p.over_bt { b"BLE" } else { b"USB" };
        let (link_sym, link_col): (&[u8], u16) = if !p.streaming {
            (b"--", DIM)
        } else if (p.over_bt && p.ble_rssi_neg >= 76) || p.drops > 0 {
            (b"!", AMBER)
        } else {
            (b"OK", GREEN)
        };
        let (agc_sym, agc_col): (&[u8], u16) = if agc > 0 { (b"OK", GREEN) } else { (b"!", AMBER) };
        let (ref_sym, ref_col): (&[u8], u16) = match p.ref_state {
            2 => (b"OK", GREEN),
            1 => (b"..", AMBER),
            _ => (b"--", DIM),
        };
        let tiles: [(usize, i32, &[u8], &[u8], u16); 4] = [
            (R_TILE0, 10, pnt_sym, b"PNT", pnt_col),
            (R_TILE1, 66, link_sym, link_lbl, link_col),
            (R_TILE2, 122, agc_sym, b"AGC", agc_col),
            (R_TILE3, 178, ref_sym, b"REF", ref_col),
        ];
        for (reg, tx, sym, lbl, col) in tiles {
            let th = Mix::new().b(sym).b(lbl).n(col as u32).get();
            if app.dirty(reg, th) {
                redraw_box!(true, lcd, (tx, 124, 51, 46, SURFACE), {
                    draw_tile(lcd, tx, 124, sym, lbl, col);
                });
            }
        }

        // 4. Live I/Q Level Bar (y = 174..202)
        let rssi = match cx.live.mode {
            ModeLive::Hf { rssi, .. } => rssi,
            _ => -120,
        };
        let clip = p.iq_rms >= 115;
        let lvl_txt_h = Mix::new().n(rssi as u32).n(p.iq_rms as u32).n(clip as u32).get();
        if app.dirty(R_LVL_TXT, lvl_txt_h) {
            redraw_box!(true, lcd, (12, 174, 216, 16, BG), {
                let mut lb = Buf::<32>::new();
                let _ = uwrite!(lb, "I/Q LVL ({} dBm / {})", rssi, p.iq_rms);
                lcd.text4(12, 187, lb.as_bytes(), &UI_12, SUB, BG);
                lcd.text4_aligned(228, 187, Align::Right, if clip { b"CLIP" } else { b"OK" }, &UI_12B, if clip { RED } else { GREEN }, BG);
            });
        }
        let fill_w = ((p.iq_rms as i32) * 216 / 127).clamp(0, 216);
        let bar_col = if clip { RED } else { BLUE };
        let bar_h = Mix::new().n(fill_w as u32).n(bar_col as u32).get();
        if app.dirty(R_LVL_BAR, bar_h) {
            if fill_w > 0 {
                lcd.fill(12, 192, fill_w, 10, bar_col);
            }
            if fill_w < 216 {
                lcd.fill(12 + fill_w, 192, 216 - fill_w, 10, SURFACE);
            }
        }

        // 5. Compact 5-line Telemetry Card (y = 206..294) — frame drawn once, each line dirty-tracked independently
        if app.dirty(R_CARD, 1) {
            draw_box(lcd, 10, 206, 220, 88, SURFACE, LINE);
        }

        let l1_h = Mix::new().n(p.ref_state as u32).n(p.ref_df_01hz as u32).n(p.ref_snr_db as u32).get();
        if app.dirty(R_L1, l1_h) {
            let mut l1 = Buf::<36>::new();
            match p.ref_state {
                2 => {
                    let df = p.ref_df_01hz;
                    let sign = if df < 0 { "-" } else { "+" };
                    let a = df.unsigned_abs();
                    let _ = uwrite!(l1, "Ref  {}{}.{} Hz / {} dB", sign, a / 10, a % 10, p.ref_snr_db);
                }
                1 => {
                    let _ = uwrite!(l1, "Ref  Searching...");
                }
                _ => {
                    let _ = uwrite!(l1, "Ref  Off (free-run)");
                }
            }
            let col = if p.ref_state == 1 { AMBER } else { TEXT };
            redraw_box!(true, lcd, (14, 209, 212, 16, SURFACE), {
                lcd.text4(18, 221, l1.as_bytes(), &UI_12, col, SURFACE);
            });
        }

        let l2_h = Mix::new().n(p.rate_hz as u32).n(p.drops as u32).n(p.ble_rssi_neg as u32).get();
        if app.dirty(R_L2, l2_h) {
            let mut l2 = Buf::<36>::new();
            if p.ble_rssi_neg > 0 {
                let _ = uwrite!(l2, "Link {} sps / {} drp / -{}", p.rate_hz, p.drops, p.ble_rssi_neg);
            } else {
                let _ = uwrite!(l2, "Link {} sps / {} drops", p.rate_hz, p.drops);
            }
            let col = if p.ble_rssi_neg >= 76 || p.drops > 0 { AMBER } else { TEXT };
            redraw_box!(true, lcd, (14, 225, 212, 16, SURFACE), {
                lcd.text4(18, 237, l2.as_bytes(), &UI_12, col, SURFACE);
            });
        }

        let fix_kind: u32 = match fix {
            Some(f) if f.three_d => 2,
            Some(_) => 1,
            None => 0,
        };
        let eff_alt_dm = fix.map_or(0, |f| alt_dm.unwrap_or_else(|| f.alt_m.saturating_mul(10)));
        let l3_h = Mix::new().n(fix_kind).n(eff_alt_dm as u32).n(units as u32).n(p.muted as u32).get();
        if app.dirty(R_L3, l3_h) {
            let spk_s = if p.muted { "SPK Off" } else { "SPK On" };
            let mut l3 = Buf::<36>::new();
            match fix {
                Some(f) if f.three_d => {
                    l3.push(b"GPS  3D ");
                    push_alt(&mut l3, eff_alt_dm, units == 1);
                    let _ = uwrite!(l3, " / {}", spk_s);
                }
                Some(_) => {
                    let _ = uwrite!(l3, "GPS  2D / {}", spk_s);
                }
                None => {
                    let _ = uwrite!(l3, "GPS  Search / {}", spk_s);
                }
            }
            redraw_box!(true, lcd, (14, 241, 212, 16, SURFACE), {
                lcd.text4(18, 253, l3.as_bytes(), &UI_12, TEXT, SURFACE);
            });
        }

        let (lat, lon) = fix.map_or((0, 0), |f| (f.pos.lat, f.pos.lon));
        let l4_h = Mix::new().n(fix.is_some() as u32).n(lat as u32).n(lon as u32).get();
        if app.dirty(R_L4, l4_h) {
            let mut l4 = Buf::<36>::new();
            if let Some(f) = fix {
                l4.push(b"Pos  ");
                push_deg5(&mut l4, f.pos.lat);
                l4.push(b", ");
                push_deg5(&mut l4, f.pos.lon);
            } else {
                l4.push(b"Pos  --");
            }
            let col = if fix.is_some() { TEXT } else { DIM };
            redraw_box!(true, lcd, (14, 257, 212, 16, SURFACE), {
                lcd.text4(18, 269, l4.as_bytes(), &UI_12, col, SURFACE);
            });
        }

        let mv = cx.dev.battery_mv;
        let l5_h = Mix::new().n(p.pkts).n(cx.dev.battery_pct as u32).n((mv / 100) as u32).get();
        if app.dirty(R_L5, l5_h) {
            let mut l5 = Buf::<36>::new();
            let _ = uwrite!(l5, "Pkts {} / {}% ({}.{}V)", p.pkts, cx.dev.battery_pct, mv / 1000, (mv % 1000) / 100);
            redraw_box!(true, lcd, (14, 273, 212, 16, SURFACE), {
                lcd.text4(18, 285, l5.as_bytes(), &UI_12, SUB, SURFACE);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_coords_and_altitude() {
        let mut b = Buf::<36>::new();
        push_deg5(&mut b, 417_961_800);
        assert_eq!(b.as_bytes(), b"41.79618");

        b.clear();
        push_deg5(&mut b, -875_952_700);
        assert_eq!(b.as_bytes(), b"-87.59527");

        b.clear();
        push_deg5(&mut b, -5_000);
        assert_eq!(b.as_bytes(), b"-0.00050");

        b.clear();
        push_alt(&mut b, 1835, false);
        assert_eq!(b.as_bytes(), b"183.5m");

        b.clear();
        push_alt(&mut b, -123, false);
        assert_eq!(b.as_bytes(), b"-12.3m");

        b.clear();
        push_alt(&mut b, 1835, true);
        assert_eq!(b.as_bytes(), b"602ft");

        b.clear();
        push_alt(&mut b, -123, true);
        assert_eq!(b.as_bytes(), b"-40ft");
    }
}
