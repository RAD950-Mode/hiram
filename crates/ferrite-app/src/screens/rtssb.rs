//! RTSSB ("Radtel SSB") purpose-built HF/VHF/UHF SSB transceiver UI screen:
//! - Page 0 (Operate): Top knob ALWAYS tunes VFO; `^`/`v` adjust SI4732 passband BW (`1.2–4.0 kHz`),
//!   `<`/`>` adjust RIT/passband shift (`±1 kHz`), `1` opens Band picker (`80m..70cm`),
//!   `2` toggles USB/LSB, `3` toggles W9GR CESSB+, `4` cycles AGC, `5` cycles NR, `6` cycles TX Power
//!   (`Flea/Low/Mid/High`), `7` steps Mic Gain, `8` steps Noise Gate, `9` runs PA-off Self-Cal,
//!   `0` cycles VFO step (`100 Hz..10 kHz`), `MENU` opens Settings, and **hold physical PTT** transmits
//!   Live-Mic CESSB+ Polar EER SSB voice on `17m..70cm`.
//! - Page 1 (`MENU` -> Settings): Full scrollable SSB settings list.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::rtcw::{RTCW_WF_BINS, RTCW_WF_ROWS};
use crate::rtssb::SSB_BANDS;
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const CARD: u16 = SURFACE;
const CYAN: u16 = BLUE;
const BANNER_BG: u16 = AMBER;
const SLICE_BG: u16 = SURFACE;
const TOP_Y: i32 = w::SBAR_H;

const PAGE_OPERATE: u8 = 0;
const PAGE_SETTINGS: u8 = 1;
const PAGE_BAND_PICK: u8 = 2;
const PAGE_VOICE_SETUP: u8 = 3;
const PAGE_PA_CAL: u8 = 4;

const SETTINGS_ROWS: usize = 17;

// Dirty regions (never use 0: shared::R_HINT = 0).
const R_HDR: usize = 1;
const R_FREQ: usize = 2;
const R_RSSI: usize = 3;
const R_STRIP: usize = 4;
const R_PANA: usize = 5;
const R_AXIS: usize = 6;
const R_TX: usize = 7;
const R_KEYPAD: usize = 8;
const R_SUB: usize = 9;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RtssbScr {
    page: u8,
    sel: u8,
}

pub fn open(app: &mut App) -> Screen {
    if !app.radio.ssb_patch && app.rtssb.freq10 < 3_000_000 {
        app.rtssb.set_band(10); // 2m 144.200 MHz USB (Dual-BK4829 Internal BFO, zero SSB patch needed)
        app.show_toast(b"No SSB patch", b"2m BFO (6m/2m/70cm)", false);
    }
    Screen::Rtssb(RtssbScr { page: PAGE_OPERATE, sel: 0 })
}

impl View for RtssbScr {
    fn name(self) -> &'static str {
        "SSB"
    }

    fn title(self, _app: &App, b: &mut Buf<10>) {
        match self.page {
            PAGE_SETTINGS => b.set(b"SSB SET"),
            PAGE_BAND_PICK => b.set(b"SSB BAND"),
            PAGE_VOICE_SETUP => b.set(b"VOICE SET"),
            PAGE_PA_CAL => b.set(b"PA CAL"),
            _ => b.set(b"SSB"),
        }
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn own_side1(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        match self.page {
            PAGE_OPERATE => self.key_operate(app, e.key),
            PAGE_SETTINGS => self.key_settings(app, e.key),
            PAGE_BAND_PICK => self.key_band_pick(app, e.key),
            PAGE_VOICE_SETUP => self.key_voice_setup(app, e.key),
            _ => self.key_pa_cal(app, e.key),
        }
    }

    fn knob(mut self, app: &mut App, delta: i32, _store: &impl ChannelStore) {
        if delta == 0 {
            return;
        }
        match self.page {
            PAGE_BAND_PICK => {
                self.sel = (self.sel as i32 + delta).rem_euclid(SSB_BANDS.len() as i32) as u8;
                app.screen = Screen::Rtssb(self);
            }
            PAGE_SETTINGS => {
                self.sel = (self.sel as i32 + delta).rem_euclid(SETTINGS_ROWS as i32) as u8;
                app.screen = Screen::Rtssb(self);
            }
            PAGE_VOICE_SETUP | PAGE_PA_CAL => {}
            _ => {
                app.rtssb.tune(delta);
                app.rtssb_retune();
                app.screen = Screen::Rtssb(self);
            }
        }
    }

    fn ptt(self, app: &mut App, down: bool) {
        if self.page == PAGE_OPERATE {
            app.rtssb_ptt(down);
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        if let Some(r) = live.tx.refused.filter(|_| live.tx.slot == 5 && live.tx.refusals != app.radio.refusals_at_key) {
            app.radio.refusals_at_key = live.tx.refusals;
            app.rtssb.tx_active = false;
            app.show_toast(b"SSB TX refused", super::transmit::short(r).as_bytes(), false);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, self.page as u32);
        match self.page {
            PAGE_OPERATE => self.draw_operate(app, lcd, cx.live),
            PAGE_SETTINGS => self.draw_settings(app, lcd),
            PAGE_BAND_PICK => self.draw_band_pick(app, lcd),
            PAGE_VOICE_SETUP => self.draw_voice_setup(app, lcd),
            _ => self.draw_pa_cal(app, lcd),
        }
    }

    fn hints(self, app: &App) -> Hints {
        match self.page {
            PAGE_SETTINGS => crate::hints!("^v" "Sel", "OK" "Chg", "BACK" "Back"),
            PAGE_BAND_PICK => crate::hints!("^v" "Band", "OK" "Set", "BACK" "Back"),
            PAGE_VOICE_SETUP => match app.rtssb.voice_state {
                1 => crate::hints!("BACK" "Cancel"),
                2 => crate::hints!("OK" "Save", "BACK" "Cancel"),
                3 => crate::hints!("OK" "Retry", "BACK" "Back"),
                _ => crate::hints!("OK" "Start", "BACK" "Back"),
            },
            PAGE_PA_CAL => match app.rtssb.pa_cal_state {
                1 => crate::hints!("BACK" "Wait"),
                2 => crate::hints!("OK" "Save", "BACK" "Cancel"),
                3 => crate::hints!("OK" "Retry", "BACK" "Back"),
                _ => crate::hints!("OK" "Start", "BACK" "Back"),
            },
            _ => {
                if app.rtssb.tx_active {
                    crate::hints!("PTT" "Release RX", "MENU" "Set", "BACK" "Hub")
                } else {
                    crate::hints!("PTT" "Polar TX", "MENU" "Set", "BACK" "Hub")
                }
            }
        }
    }
}

impl RtssbScr {
    fn key_operate(mut self, app: &mut App, key: Key) {
        let mut retune = false;
        match key {
            Key::Exit => {
                app.back();
                return;
            }
            Key::Side(_) => {}
            Key::Menu => {
                self.page = PAGE_SETTINGS;
                self.sel = 0;
                app.screen = Screen::Rtssb(self);
                return;
            }
            // Up/Down: SI4732 passband width (`1.2 / 2.2 / 3.0 / 4.0 kHz`)
            Key::Up => {
                if app.rtssb.bw_idx < 5 {
                    app.rtssb.bw_idx = app.rtssb.bw_idx.max(2) + 1;
                    retune = true;
                }
            }
            Key::Down => {
                if app.rtssb.bw_idx > 2 {
                    app.rtssb.bw_idx -= 1;
                    retune = true;
                }
            }
            // Left/Right: RIT / passband shift (`-1000..+1000 Hz`, 50 Hz steps)
            Key::Left => {
                let next = (app.rtssb.shift_hz as i32 - 50).clamp(-1000, 1000) as i16;
                if next != app.rtssb.shift_hz {
                    app.rtssb.shift_hz = next;
                    retune = true;
                }
            }
            Key::Right => {
                let next = (app.rtssb.shift_hz as i32 + 50).clamp(-1000, 1000) as i16;
                if next != app.rtssb.shift_hz {
                    app.rtssb.shift_hz = next;
                    retune = true;
                }
            }
            // `*`: zero RIT quickly
            Key::Star => {
                if app.rtssb.shift_hz != 0 {
                    app.rtssb.shift_hz = 0;
                    retune = true;
                }
            }
            // `#`: 1-tap toggle Adaptive Auto-Notch (heterodyne carrier killer)
            Key::Hash => {
                app.rtssb.auto_notch = !app.rtssb.auto_notch;
                app.show_toast(
                    b"Auto-Notch",
                    if app.rtssb.auto_notch { b"ON (+30dB killer)" } else { b"OFF" },
                    false,
                );
            }
            Key::Digit(1) => {
                self.page = PAGE_BAND_PICK;
                self.sel = app.rtssb.band_idx;
                app.screen = Screen::Rtssb(self);
                return;
            }
            Key::Digit(2) => {
                app.rtssb.lsb = !app.rtssb.lsb;
                retune = true;
            }
            Key::Digit(3) => {
                app.rtssb.cessb = !app.rtssb.cessb;
            }
            Key::Digit(4) => {
                app.rtssb.agc = app.rtssb.agc.next();
                retune = true;
            }
            Key::Digit(5) => {
                app.rtssb.nr = app.rtssb.nr.next();
                retune = true;
            }
            Key::Digit(6) => {
                app.rtssb.tx_power = (app.rtssb.tx_power + 1) % 4;
            }
            Key::Digit(7) => {
                app.rtssb.mic_gain = match app.rtssb.mic_gain {
                    g if g < 6 => 6,
                    g if g < 10 => 10,
                    g if g < 14 => 14,
                    g if g < 18 => 18,
                    _ => 4,
                };
            }
            Key::Digit(8) => {
                app.rtssb.gate = match app.rtssb.gate {
                    g if g < 6 => 6,
                    g if g < 12 => 12,
                    g if g < 18 => 18,
                    g if g < 24 => 24,
                    _ => 0,
                };
            }
            Key::Digit(9) => {
                app.rtssb_self_cal();
            }
            Key::Digit(0) => {
                app.rtssb.cycle_step();
            }
            _ => {}
        }
        if retune {
            app.rtssb_retune();
        }
        app.screen = Screen::Rtssb(self);
    }

    fn key_band_pick(mut self, app: &mut App, key: Key) {
        match key {
            Key::Exit => {
                self.page = PAGE_OPERATE;
                self.sel = 0;
                app.screen = Screen::Rtssb(self);
            }
            Key::Up | Key::Left => {
                self.sel = (self.sel as i32 - 1).rem_euclid(SSB_BANDS.len() as i32) as u8;
                app.screen = Screen::Rtssb(self);
            }
            Key::Down | Key::Right => {
                self.sel = (self.sel as i32 + 1).rem_euclid(SSB_BANDS.len() as i32) as u8;
                app.screen = Screen::Rtssb(self);
            }
            Key::Menu | Key::Digit(1) => {
                if self.sel != app.rtssb.band_idx {
                    app.rtssb.set_band(self.sel);
                    app.rtcw.clear_wf();
                    app.rtssb_retune();
                    if !app.radio.ssb_patch && app.rtssb.freq10 < 3_000_000 {
                        app.show_toast(b"NO SSB PATCH", b"HF RX needs patch", false);
                    }
                }
                self.page = PAGE_OPERATE;
                self.sel = 0;
                app.screen = Screen::Rtssb(self);
            }
            _ => {}
        }
    }

    fn key_settings(mut self, app: &mut App, key: Key) {
        let mut retune = false;
        let mut save_prof = false;
        match key {
            Key::Exit => {
                self.page = PAGE_OPERATE;
                self.sel = 0;
                app.screen = Screen::Rtssb(self);
                return;
            }
            Key::Side(_) => {}
            Key::Up => self.sel = ((self.sel as usize + SETTINGS_ROWS - 1) % SETTINGS_ROWS) as u8,
            Key::Down => self.sel = ((self.sel as usize + 1) % SETTINGS_ROWS) as u8,
            Key::Left | Key::Right | Key::Menu => {
                let dir: i32 = if key == Key::Left { -1 } else { 1 };
                match self.sel {
                    0 => {
                        let next = (app.rtssb.band_idx as i32 + dir).rem_euclid(SSB_BANDS.len() as i32) as u8;
                        app.rtssb.set_band(next);
                        if !app.radio.ssb_patch && app.rtssb.freq10 < 3_000_000 {
                            app.show_toast(b"NO SSB PATCH", b"HF RX needs patch", false);
                        }
                        retune = true;
                    }
                    1 => {
                        app.rtssb.lsb = !app.rtssb.lsb;
                        retune = true;
                    }
                    2 => {
                        app.rtssb.bw_idx = (app.rtssb.bw_idx as i32 + dir).clamp(2, 5) as u8;
                        retune = true;
                    }
                    3 => {
                        app.rtssb.cessb = !app.rtssb.cessb;
                    }
                    4 => {
                        app.rtssb.agc = if dir < 0 { app.rtssb.agc.prev() } else { app.rtssb.agc.next() };
                        retune = true;
                    }
                    5 => {
                        app.rtssb.nr = if dir < 0 { app.rtssb.nr.prev() } else { app.rtssb.nr.next() };
                        retune = true;
                    }
                    6 => {
                        app.rtssb.tx_power = (app.rtssb.tx_power as i32 + dir).rem_euclid(4) as u8;
                    }
                    7 => {
                        app.rtssb.mic_gain = (app.rtssb.mic_gain as i32 + dir * 2).clamp(2, 20) as u8;
                        save_prof = true;
                    }
                    8 => {
                        app.rtssb.gate = (app.rtssb.gate as i32 + dir * 2).clamp(0, 30) as u8;
                        save_prof = true;
                    }
                    9 => {
                        app.rtssb.rf_atten = (app.rtssb.rf_atten as i32 + dir).rem_euclid(7) as u8;
                    }
                    10 => {
                        app.rtssb.auto_notch = !app.rtssb.auto_notch;
                    }
                    11 => {
                        app.rtssb.voice_cfg.ap_prof = (app.rtssb.voice_cfg.ap_prof as i32 + dir).rem_euclid(3) as u8;
                        save_prof = true;
                    }
                    12 => {
                        app.rtssb.voice_cfg.eq_prof = (app.rtssb.voice_cfg.eq_prof as i32 + dir).rem_euclid(3) as u8;
                        save_prof = true;
                    }
                    13 => {
                        app.rtssb.voice_cfg.blank_prof = (app.rtssb.voice_cfg.blank_prof as i32 + dir).rem_euclid(3) as u8;
                        save_prof = true;
                    }
                    14 if key == Key::Menu => {
                        app.rtssb.voice_state = 0;
                        app.rtssb.voice_res = None;
                        self.page = PAGE_VOICE_SETUP;
                        app.screen = Screen::Rtssb(self);
                        return;
                    }
                    15 if key == Key::Menu => {
                        app.rtssb.pa_cal_state = 0;
                        app.rtssb.pa_cal_res = None;
                        self.page = PAGE_PA_CAL;
                        app.screen = Screen::Rtssb(self);
                        return;
                    }
                    16 if key == Key::Menu => {
                        app.rtssb_reset_cal();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if save_prof {
            app.rtssb_save_profile();
        }
        if retune {
            app.rtssb_retune();
        }
        app.screen = Screen::Rtssb(self);
    }

    fn key_voice_setup(mut self, app: &mut App, key: Key) {
        match key {
            Key::Exit => {
                app.rtssb_cancel_voice_setup();
                self.page = PAGE_SETTINGS;
                app.screen = Screen::Rtssb(self);
            }
            Key::Menu => match app.rtssb.voice_state {
                0 | 3 => {
                    app.rtssb_start_voice_setup();
                    app.screen = Screen::Rtssb(self);
                }
                2 => {
                    app.rtssb_apply_voice_setup();
                    self.page = PAGE_SETTINGS;
                    app.screen = Screen::Rtssb(self);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn key_pa_cal(mut self, app: &mut App, key: Key) {
        match key {
            Key::Exit => {
                if app.rtssb.pa_cal_state != 1 {
                    app.rtssb.pa_cal_state = 0;
                    self.page = PAGE_SETTINGS;
                    app.screen = Screen::Rtssb(self);
                }
            }
            Key::Menu => match app.rtssb.pa_cal_state {
                0 | 3 => {
                    app.rtssb_start_pa_cal();
                    app.screen = Screen::Rtssb(self);
                }
                2 => {
                    app.rtssb_apply_pa_cal();
                    self.page = PAGE_SETTINGS;
                    app.screen = Screen::Rtssb(self);
                }
                _ => {}
            },
            _ => {}
        }
    }

    #[inline(never)]
    fn draw_operate(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        let (rx_ready, live_tx, rssi, loading) = match live.mode {
            ModeLive::Rtcw { rx_ready, tx_active, rssi, loading } => (rx_ready, tx_active, rssi, loading),
            _ => (false, false, -127, 255),
        };
        let tx_now = app.rtssb.tx_active || live_tx;
        let mic_lvl = live.tx.mic;

        let band_idx = app.rtssb.band_idx;
        let band = app.rtssb.band();
        let freq10 = app.rtssb.freq10;
        let step_hz = app.rtssb.step_hz();
        let lsb = app.rtssb.lsb;
        let sb_lbl = app.rtssb.sideband_label();
        let bw_idx = app.rtssb.bw_idx;
        let bw_lbl = app.rtssb.bw_label();
        let shift_hz = app.rtssb.shift_hz;
        let agc = app.rtssb.agc;
        let nr = app.rtssb.nr;
        let cessb = app.rtssb.cessb;
        let mic_gain = app.rtssb.mic_gain;
        let gate = app.rtssb.gate;
        let tx_power = app.rtssb.tx_power;
        let pwr_lbl = app.rtssb.power_label();
        let wf_seq = app.rtcw.wf_seq;
        let atten_db = app.rtcw.rf_atten_live.max(app.rtssb.rf_atten_db());
        let auto_notch = app.rtssb.auto_notch;
        let notch_hz = app.rtcw.notch_hz;
        let no_hf = !app.radio.ssb_patch && freq10 < 3_000_000;

        // 1. Top status strip (`y = 24..44`): Band, USB/LSB pill, CESSB+ badge, RX/TX/NO-HF badge
        let hdr_h = Mix::new()
            .n(band_idx as u32)
            .n(lsb as u32)
            .n(cessb as u32)
            .n(tx_power as u32)
            .n(tx_now as u32)
            .n(no_hf as u32)
            .n(loading as u32)
            .get();
        if app.dirty(R_HDR, hdr_h) {
            redraw_box!(true, lcd, (0, TOP_Y, W, 20, CARD), {
                let mut bstr = Buf::<12>::new();
                let _ = uwrite!(bstr, "{}", core::str::from_utf8(band.name).unwrap_or("HF"));
                lcd.text4(6, TOP_Y + 14, bstr.as_bytes(), &UI_12, TEXT, CARD);

                // Sideband badge
                let sb_bg = if lsb { AMBER } else { CYAN };
                lcd.fill(44, TOP_Y + 2, 32, 16, sb_bg);
                lcd.text4(49, TOP_Y + 14, sb_lbl, &UI_12, BG, sb_bg);

                // CESSB+ / Polar badge
                if band.tx_ok {
                    let (cb, cfg_c, cbg) = if cessb {
                        (b"CESSB+" as &[u8], BG, GREEN)
                    } else {
                        (b"LINEAR" as &[u8], TEXT, 0x3186)
                    };
                    lcd.fill(82, TOP_Y + 2, 54, 16, cbg);
                    lcd.text4(86, TOP_Y + 14, cb, &UI_12, cfg_c, cbg);
                    lcd.text4(142, TOP_Y + 14, pwr_lbl, &UI_12, AMBER, CARD);
                } else {
                    lcd.text4(84, TOP_Y + 14, b"RX-ONLY", &UI_12, DIM, CARD);
                }

                let (badge, bbg): (&[u8], u16) = if loading <= 100 {
                    (b"LOAD", AMBER)
                } else if tx_now {
                    (b"TX ", RED)
                } else if no_hf {
                    (b"NOHF", AMBER)
                } else {
                    (b"RX ", GREEN)
                };
                lcd.fill(W - 40, TOP_Y + 2, 36, 16, bbg);
                lcd.text4(W - 36, TOP_Y + 14, badge, &UI_12, BG, bbg);
            });
        }

        // 2. Frequency (left) + RSSI (right) (`y = 44..68`)
        let y_freq = TOP_Y + 20;
        if app.dirty(R_FREQ, Mix::new().n(freq10).get()) {
            redraw_box!(true, lcd, (0, y_freq, W - 64, 24, BG), {
                let mhz = freq10 / 100_000;
                let khz = (freq10 % 100_000) / 100;
                let hz10 = freq10 % 100;
                let mut fb = Buf::<24>::new();
                let _ = uwrite!(fb, "{}.", mhz);
                if khz < 100 { let _ = uwrite!(fb, "0"); }
                if khz < 10 { let _ = uwrite!(fb, "0"); }
                let _ = uwrite!(fb, "{}.", khz);
                if hz10 < 10 { let _ = uwrite!(fb, "0"); }
                let _ = uwrite!(fb, "{} MHz", hz10);
                lcd.text4(6, y_freq + 18, fb.as_bytes(), &UI_14, TEXT, BG);
            });
        }
        if app.dirty(R_RSSI, Mix::new().n(rx_ready as u32).n(rssi as u32).n(tx_now as u32).get()) {
            redraw_box!(true, lcd, (W - 64, y_freq, 64, 24, BG), {
                if tx_now {
                    lcd.text4(W - 58, y_freq + 17, b"POLAR", &UI_12, RED, BG);
                } else if rx_ready && rssi > -127 {
                    let mut rb = Buf::<12>::new();
                    let _ = uwrite!(rb, "{}dBm", rssi);
                    lcd.text4(W - 58, y_freq + 17, rb.as_bytes(), &UI_12, DIM, BG);
                }
            });
        }

        // 3. Compact Control Strip (`y = 68..90`, 22 px): Step, BW, RIT, RX engine tag
        let strip_h = Mix::new()
            .n(step_hz as u32)
            .n(bw_idx as u32)
            .n(shift_hz as u32)
            .n((freq10 >= 3_000_000) as u32)
            .get();
        if app.dirty(R_STRIP, strip_h) {
            let y = TOP_Y + 44;
            redraw_box!(true, lcd, (0, y, W, 22, BG), {
                let mut sub = Buf::<36>::new();
                if step_hz >= 1000 {
                    let _ = uwrite!(sub, "{}kHz ", step_hz / 1000);
                } else {
                    let _ = uwrite!(sub, "{}Hz ", step_hz);
                }
                let _ = uwrite!(sub, "BW:{} RIT:", core::str::from_utf8(bw_lbl).unwrap_or("3.0k"));
                if shift_hz >= 0 {
                    let _ = uwrite!(sub, "+{}", shift_hz);
                } else {
                    let _ = uwrite!(sub, "-{}", shift_hz.unsigned_abs());
                }
                lcd.text4(6, y + 15, sub.as_bytes(), &UI_12, TEXT, BG);
                let eng: &[u8] = if freq10 >= 3_000_000 { b"BFO" } else { b"SI47" };
                lcd.fill(W - 38, y + 3, 34, 15, CARD);
                lcd.text4(W - 34, y + 14, eng, &UI_12, CYAN, CARD);
            });
        }

        // 4. Full 0–3.0 kHz Panafall with voice passband highlighting (`y = 90..164`)
        self.draw_panafall(app, lcd, wf_seq, bw_idx, shift_hz, tx_now);

        // 5. TX/Voice Status Card (`y = 166..204`, 38 px)
        let tx_h = Mix::new()
            .n(tx_now as u32)
            .n(if tx_now { mic_lvl as u32 } else { 0 })
            .n(cessb as u32)
            .n(lsb as u32)
            .n(tx_power as u32)
            .n(mic_gain as u32)
            .n(gate as u32)
            .n(agc as u32)
            .n(nr as u32)
            .n(atten_db as u32)
            .n(auto_notch as u32)
            .n((notch_hz / 50) as u32)
            .n(band.tx_ok as u32)
            .n(no_hf as u32)
            .get();
        if app.dirty(R_TX, tx_h) {
            let y = TOP_Y + 142; // y = 166..204
            let bg = if tx_now { 0x6000 } else { CARD };
            redraw_box!(true, lcd, (4, y, W - 8, 38, bg), {
                if tx_now {
                    let mut hdr = Buf::<32>::new();
                    let _ = uwrite!(
                        hdr,
                        "ON AIR  {}  {}  {}",
                        if cessb { "CESSB+" } else { "SSB" },
                        core::str::from_utf8(sb_lbl).unwrap_or("USB"),
                        core::str::from_utf8(pwr_lbl).unwrap_or("Low")
                    );
                    lcd.text4(10, y + 14, hdr.as_bytes(), &UI_12, BANNER_BG, bg);
                    // Live mic level meter bar (`0..=255` -> `0..=176 px`)
                    lcd.text4(10, y + 31, b"MIC", &UI_12, TEXT, bg);
                    let bx = 40;
                    let bw = 186;
                    lcd.fill(bx, y + 22, bw, 10, 0x2000);
                    let fill_w = ((mic_lvl as i32 * bw) / 255).clamp(0, bw);
                    let bar_col = if mic_lvl > 220 { RED } else if mic_lvl > 150 { BANNER_BG } else { GREEN };
                    if fill_w > 0 {
                        lcd.fill(bx, y + 22, fill_w, 10, bar_col);
                    }
                } else {
                    let mut l1 = Buf::<36>::new();
                    let l1_col = if no_hf {
                        let _ = uwrite!(l1, "NO SSB PATCH (use 6m/2m/70cm)");
                        AMBER
                    } else if band.tx_ok {
                        let _ = uwrite!(
                            l1,
                            "PTT: {} Polar SSB ({})",
                            if cessb { "CESSB+" } else { "Linear" },
                            core::str::from_utf8(pwr_lbl).unwrap_or("Low")
                        );
                        CYAN
                    } else {
                        let _ = uwrite!(l1, "RX-ONLY (Polar TX on 17m-70cm)");
                        AMBER
                    };
                    lcd.text4(10, y + 15, l1.as_bytes(), &UI_12, l1_col, bg);

                    let mut l2 = Buf::<36>::new();
                    let _ = uwrite!(
                        l2,
                        "M:{} G:{} {}",
                        mic_gain,
                        gate,
                        core::str::from_utf8(agc.label()).unwrap_or("MED")
                    );
                    if nr != crate::rtcw::CwNr::Off {
                        let _ = uwrite!(l2, " NR:{}", core::str::from_utf8(nr.label()).unwrap_or(""));
                    }
                    if atten_db > 0 {
                        let _ = uwrite!(l2, " A{}", atten_db);
                    }
                    lcd.text4(10, y + 32, l2.as_bytes(), &UI_12, TEXT, bg);

                    if auto_notch {
                        let mut nb = Buf::<10>::new();
                        if notch_hz >= 200 {
                            let _ = uwrite!(nb, "N{}", notch_hz);
                        } else {
                            let _ = uwrite!(nb, "NOTCH");
                        }
                        lcd.fill(W - 56, y + 20, 48, 15, GREEN);
                        lcd.text4(W - 52, y + 31, nb.as_bytes(), &UI_12, BG, GREEN);
                    }
                }
            });
        }

        // 6. Clean 10-Key SSB Function Grid (`y = 206..294`, 88 px)
        if app.dirty(R_KEYPAD, 1) {
            let y = TOP_Y + 182; // y = 206..294
            redraw_box!(true, lcd, (0, y, W, 88, BG), {
                lcd.fill(0, y, W, 1, RULE);
                lcd.text4(6, y + 15, b"SSB CONTROLS", &UI_12, CYAN, BG);
                lcd.text4(W - 62, y + 15, b"MENU:Set", &UI_12, DIM, BG);
                lcd.text4(6, y + 32, b"1:Band   2:USB/LSB  3:CESSB+", &UI_12, TEXT, BG);
                lcd.text4(6, y + 48, b"4:AGC    5:NR       6:Power", &UI_12, TEXT, BG);
                lcd.text4(6, y + 64, b"7:Mic    8:Gate     9:SelfCal", &UI_12, TEXT, BG);
                lcd.text4(6, y + 80, b"0:Step   #:Notch  ^v:BW <>:RIT", &UI_12, DIM, BG);
            });
        }
    }

    #[inline(never)]
    fn draw_panafall(
        self,
        app: &mut App,
        lcd: &mut impl Panel,
        wf_seq: u32,
        bw_idx: u8,
        shift_hz: i16,
        tx_now: bool,
    ) {
        const PASS_PALETTE: [u16; 16] = [
            0x0002, 0x08E6, 0x098B, 0x0A6F, 0x1355, 0x1459, 0x1D5C, 0x269E,
            0x373A, 0x5F5A, 0x8775, 0xBF6C, 0xFF08, 0xFE42, 0xFC87, 0xFFDE,
        ];
        const STOP_PALETTE: [u16; 16] = [
            0x0842, 0x1083, 0x10A4, 0x18E5, 0x2126, 0x2967, 0x31A8, 0x39E9,
            0x422A, 0x4A6B, 0x52AC, 0x5AED, 0x632E, 0x6B6F, 0x73B0, 0x7BF1,
        ];
        const TX_PALETTE: [u16; 16] = [
            0x1000, 0x2000, 0x3000, 0x4000, 0x5800, 0x7000, 0x8800, 0xA000,
            0xB800, 0xD000, 0xE820, 0xF880, 0xFA04, 0xFBA8, 0xFD8E, 0xFEF6,
        ];

        let y0 = TOP_Y + 66; // y = 90..164
        const WF_X: i32 = 12;
        const BIN_W: usize = 9;
        const WF_W: usize = RTCW_WF_BINS * BIN_W; // 216 px
        const SPEC_H: i32 = 24;
        const AXIS_H: i32 = 11;
        const WATER_H: usize = RTCW_WF_ROWS; // 36 px
        let spec_y = y0 + 1;
        let axis_y = spec_y + SPEC_H;
        let water_y = axis_y + AXIS_H;

        if app.dirty(R_AXIS, Mix::new().n(tx_now as u32).get()) {
            lcd.fill(0, y0, W, 1, RULE);
            redraw_box!(true, lcd, (0, axis_y, W, AXIS_H, BG), {
                lcd.text4(WF_X, axis_y + 9, b"0", &UI_12, DIM, BG);
                lcd.text4(WF_X + 48, axis_y + 9, b"1.0k", &UI_12, DIM, BG);
                lcd.text4(WF_X + 124, axis_y + 9, b"2.0k", &UI_12, DIM, BG);
                lcd.text4(WF_X + 188, axis_y + 9, b"3.0k", &UI_12, DIM, BG);
            });
        }

        let pana_h = Mix::new()
            .n(wf_seq)
            .n(bw_idx as u32)
            .n(shift_hz as u32)
            .n(tx_now as u32)
            .get();
        if !app.dirty(R_PANA, pana_h) {
            return;
        }

        let mut in_pb = [false; RTCW_WF_BINS];
        let mut first_in: i32 = -1;
        let mut last_in: i32 = -1;
        let mut spec_lvls = [0u8; RTCW_WF_BINS];
        let newest_tx = app.rtcw.wf_is_tx(0) || tx_now;
        for b in 0..RTCW_WF_BINS {
            in_pb[b] = app.rtssb.bin_in_passband(b);
            if in_pb[b] {
                if first_in < 0 {
                    first_in = b as i32;
                }
                last_in = b as i32;
            }
            spec_lvls[b] = app.rtcw.wf_level(0, b);
        }

        redraw_box!(true, lcd, (WF_X, spec_y, WF_W as i32, SPEC_H, 0x0002), {
            if first_in >= 0 {
                let sl = first_in * BIN_W as i32;
                let sw = (last_in - first_in + 1) * BIN_W as i32;
                lcd.fill(WF_X + sl, spec_y, sw, SPEC_H, SLICE_BG);
                lcd.fill(WF_X + sl, spec_y, 1, SPEC_H, CYAN);
                lcd.fill(WF_X + sl + sw - 1, spec_y, 1, SPEC_H, CYAN);
            }
            for b in 0..RTCW_WF_BINS {
                let lvl = spec_lvls[b] as usize;
                let bar_h = ((lvl as i32 * (SPEC_H - 2)) / 15).max(1);
                let bx = WF_X + (b * BIN_W) as i32;
                let by = spec_y + SPEC_H - bar_h;
                let col = if newest_tx {
                    TX_PALETTE[lvl & 15]
                } else if in_pb[b] {
                    PASS_PALETTE[lvl & 15]
                } else {
                    STOP_PALETTE[lvl & 15]
                };
                lcd.fill(bx + 1, by, (BIN_W - 2) as i32, bar_h, col);
            }
        });

        lcd.window(WF_X, water_y, WF_X + WF_W as i32 - 1, water_y + WATER_H as i32 - 1);
        let mut line = [0u16; WF_W];
        let sl_u = if first_in >= 0 { (first_in as usize) * BIN_W } else { WF_W };
        let sr_u = if last_in >= 0 { ((last_in as usize) + 1) * BIN_W - 1 } else { WF_W };
        for age in 0..WATER_H {
            let is_tx = app.rtcw.wf_is_tx(age);
            for bin in 0..RTCW_WF_BINS {
                let lvl = app.rtcw.wf_level(age, bin) as usize;
                let px = if is_tx {
                    TX_PALETTE[lvl & 15]
                } else if in_pb[bin] {
                    PASS_PALETTE[lvl & 15]
                } else {
                    STOP_PALETTE[lvl & 15]
                };
                let base = bin * BIN_W;
                for k in 0..BIN_W {
                    line[base + k] = px;
                }
            }
            if sl_u < WF_W {
                line[sl_u] = 0x1D5C;
            }
            if sr_u < WF_W {
                line[sr_u] = 0x1D5C;
            }
            lcd.push_buf(&line);
        }
    }

    #[inline(never)]
    fn draw_band_pick(self, app: &mut App, lcd: &mut impl Panel) {
        if !app.dirty(R_SUB, Mix::new().n(self.sel as u32).get()) {
            return;
        }
        let bx = 12;
        let by = TOP_Y + 8;
        let bw = W - bx * 2;
        let bh = 256;
        redraw_box!(true, lcd, (bx - 2, by - 2, bw + 4, bh + 4, CARD), {
            lcd.fill(bx - 2, by - 2, bw + 4, bh + 4, CYAN);
            lcd.fill(bx, by, bw, bh, CARD);
            lcd.fill(bx, by, bw, 22, SLICE_BG);
            lcd.text4(bx + 10, by + 16, b"SELECT SSB BAND", &UI_14, CYAN, SLICE_BG);

            const VIS: usize = 10;
            let start = (self.sel as usize).saturating_sub(VIS - 1);
            for (row, i) in (start..(start + VIS).min(SSB_BANDS.len())).enumerate() {
                let b = SSB_BANDS[i];
                let y = by + 26 + (row as i32) * 22;
                let active = i == self.sel as usize;
                let (bg, fg, tag_fg) = if active {
                    (BANNER_BG, 0x0000u16, 0x0000u16)
                } else {
                    (CARD, 0xFFFFu16, if b.tx_ok { GREEN } else { DIM })
                };
                lcd.fill(bx + 6, y, bw - 12, 20, bg);
                let mhz = b.default_freq10 / 100_000;
                let khz = (b.default_freq10 % 100_000) / 100;
                let mut line = Buf::<22>::new();
                let _ = uwrite!(line, "{} {}.", core::str::from_utf8(b.name).unwrap_or("HF"), mhz);
                if khz < 100 { let _ = uwrite!(line, "0"); }
                if khz < 10 { let _ = uwrite!(line, "0"); }
                let _ = uwrite!(line, " {}", if b.default_lsb { "LSB" } else { "USB" });
                lcd.text4(bx + 12, y + 14, line.as_bytes(), &UI_12, fg, bg);
                let mode_tag: &[u8] = if b.tx_ok { b"TX+RX" } else { b"RX" };
                lcd.text4(bx + bw - 48, y + 14, mode_tag, &UI_12, tag_fg, bg);
            }
        });
    }

    #[inline(never)]
    fn draw_settings(self, app: &mut App, lcd: &mut impl Panel) {
        if app.dirty(R_TOP, 1) {
            redraw_box!(true, lcd, (0, TOP_Y, W, 20, BG), {
                lcd.text4(8, TOP_Y + 14, b"SSB SETTINGS", &UI_14, CYAN, BG);
            });
        }
        let s = &app.rtssb;
        let band = s.band();
        let lsb = s.lsb;
        let bw_lbl = s.bw_label();
        let cessb = s.cessb;
        let agc_lbl = s.agc.label();
        let nr_lbl = s.nr.label();
        let pwr_lbl = s.power_label();
        let mic_gain = s.mic_gain;
        let gate = s.gate;
        let rf_atten_db = s.rf_atten_db();
        let auto_notch = s.auto_notch;
        let ap_lbl = s.ap_label();
        let eq_lbl = s.eq_label();
        let blank_lbl = s.blank_label();
        let voice_cal = s.voice_cal_saved;
        let (pa_knee, _pa_cap) = s.active_pa_cal();

        const VIS: usize = 10;
        let start = (self.sel as usize).saturating_sub(VIS - 1);
        for slot in 0..VIS {
            let i = start + slot;
            if i >= SETTINGS_ROWS {
                break;
            }
            let active = i == self.sel as usize;
            let mut vb = Buf::<16>::new();
            let label: &[u8] = match i {
                0 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(band.name).unwrap_or("10m"));
                    b"SSB Band"
                }
                1 => {
                    let _ = uwrite!(vb, "{}", if lsb { "LSB" } else { "USB" });
                    b"Sideband"
                }
                2 => {
                    let _ = uwrite!(vb, "{}Hz", core::str::from_utf8(bw_lbl).unwrap_or("3.0k"));
                    b"Passband BW"
                }
                3 => {
                    let _ = uwrite!(vb, "{}", if cessb { "ON (+2dB)" } else { "OFF" });
                    b"CESSB+ Proc"
                }
                4 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(agc_lbl).unwrap_or("MED"));
                    b"SSB AGC"
                }
                5 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(nr_lbl).unwrap_or("OFF"));
                    b"Noise Reduc"
                }
                6 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(pwr_lbl).unwrap_or("Low"));
                    b"TX Power"
                }
                7 => {
                    let _ = uwrite!(vb, "x{}", mic_gain);
                    b"Mic Gain"
                }
                8 => {
                    let _ = uwrite!(vb, "{}", gate);
                    b"Noise Gate"
                }
                9 => {
                    if rf_atten_db == 0 {
                        let _ = uwrite!(vb, "AUTO");
                    } else {
                        let _ = uwrite!(vb, "{} dB", rf_atten_db);
                    }
                    b"RF Atten"
                }
                10 => {
                    let _ = uwrite!(vb, "{}", if auto_notch { "AUTO" } else { "OFF" });
                    b"Auto-Notch"
                }
                11 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(ap_lbl).unwrap_or("V12A"));
                    b"Voice Phase"
                }
                12 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(eq_lbl).unwrap_or("Flat"));
                    b"Voice EQ"
                }
                13 => {
                    let _ = uwrite!(vb, "{}", core::str::from_utf8(blank_lbl).unwrap_or("Smart"));
                    b"RF Blank"
                }
                14 => {
                    let _ = uwrite!(vb, "{}", if voice_cal { "SAVED >" } else { "No RF >" });
                    b"Voice Setup"
                }
                15 => {
                    if pa_knee > 0 {
                        let _ = uwrite!(vb, "K:{} >", pa_knee);
                    } else {
                        let _ = uwrite!(vb, "50ohm >");
                    }
                    b"PA Calibrate"
                }
                _ => {
                    let _ = uwrite!(vb, "Defaults");
                    b"Reset SSB Cal"
                }
            };
            let rh = Mix::new().n(i as u32).n(active as u32).b(vb.as_bytes()).get();
            if app.dirty(R_ROW + slot, rh) {
                let y = TOP_Y + 22 + (slot as i32) * 23;
                let (bg, fg, vfg) = if active { (BANNER_BG, BG, BG) } else { (BG, TEXT, BANNER_BG) };
                redraw_box!(true, lcd, (4, y, W - 8, 22, BG), {
                    lcd.fill(4, y, W - 8, 21, bg);
                    if !active {
                        lcd.fill(4, y + 21, W - 8, 1, 0x2945);
                    }
                    lcd.text4(10, y + 15, label, &UI_12, fg, bg);
                    lcd.text4(134, y + 15, vb.as_bytes(), &UI_12, vfg, bg);
                });
            }
        }
    }

    #[inline(never)]
    fn draw_voice_setup(self, app: &mut App, lcd: &mut impl Panel) {
        let st = app.rtssb.voice_state;
        let ph = app.rtssb.voice_phase;
        let pct = app.rtssb.voice_pct;
        let lvl = app.rtssb.voice_lvl;
        let res = app.rtssb.voice_res;
        let h = Mix::new()
            .n(st as u32)
            .n(ph as u32)
            .n(pct as u32)
            .n(lvl as u32)
            .n(res.map_or(0, |r| r.mic_gain as u32 | ((r.gate as u32) << 8) | ((r.cfg.pack() as u32) << 16)))
            .get();
        if !app.dirty(R_SUB, h) {
            return;
        }
        let bx = 10;
        let by = TOP_Y + 8;
        let bw = W - 20;
        let bh = 248;
        redraw_box!(true, lcd, (bx, by, bw, bh, CARD), {
            lcd.fill(bx, by, bw, 24, SLICE_BG);
            lcd.text4(bx + 10, by + 16, b"PERSONAL VOICE SETUP", &UI_12, CYAN, SLICE_BG);
            lcd.fill(bx + 10, by + 32, bw - 20, 18, GREEN);
            lcd.text4(bx + 26, by + 45, b"ZERO RF TRANSMISSION", &UI_12, BG, GREEN);

            match st {
                0 => {
                    lcd.text4(bx + 10, by + 76, b"5s automatic mic setup:", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 100, b"1. Stay quiet (1s)", &UI_12, DIM, CARD);
                    lcd.text4(bx + 10, by + 120, b"2. Speak normally (4s)", &UI_12, DIM, CARD);
                    lcd.text4(bx + 10, by + 150, b"Tunes gain, gate, EQ,", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 170, b"and phase dispersion.", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 216, b"Press OK to begin", &UI_12, AMBER, CARD);
                }
                1 => {
                    let prompt: &[u8] = if ph == 0 {
                        b"1/2: STAY QUIET..."
                    } else {
                        b"2/2: SPEAK NORMALLY"
                    };
                    let pcol = if ph == 0 { AMBER } else { GREEN };
                    lcd.text4(bx + 10, by + 80, prompt, &UI_14, pcol, CARD);

                    // Progress bar
                    let bar_w = bw - 24;
                    lcd.fill(bx + 12, by + 106, bar_w, 14, BG);
                    let fill_w = ((bar_w as u32 * pct as u32) / 100) as i32;
                    if fill_w > 0 {
                        lcd.fill(bx + 12, by + 106, fill_w, 14, CYAN);
                    }
                    let mut pb = Buf::<16>::new();
                    let _ = uwrite!(pb, "Progress {}%", pct);
                    lcd.text4(bx + 12, by + 136, pb.as_bytes(), &UI_12, TEXT, CARD);

                    // Live mic bar
                    lcd.text4(bx + 12, by + 164, b"Mic level:", &UI_12, DIM, CARD);
                    lcd.fill(bx + 12, by + 174, bar_w, 12, BG);
                    let lw = ((bar_w as u32 * (lvl as u32).min(127)) / 127) as i32;
                    if lw > 0 {
                        lcd.fill(bx + 12, by + 174, lw, 12, GREEN);
                    }
                }
                2 => {
                    if let Some(r) = res {
                        lcd.text4(bx + 10, by + 74, b"VOICE PROFILE READY", &UI_12, GREEN, CARD);
                        let mut l1 = Buf::<32>::new();
                        let _ = uwrite!(l1, "Mic Gain: x{}  Gate: {}", r.mic_gain, r.gate);
                        lcd.text4(bx + 10, by + 100, l1.as_bytes(), &UI_12, TEXT, CARD);
                        let ap = match r.cfg.ap_prof { 1 => "V11", 2 => "Gentle", _ => "V12A" };
                        let eq = match r.cfg.eq_prof { 1 => "Pres+3", 2 => "BassCut", _ => "Flat" };
                        let dr = match r.cfg.drive_prof { 1 => "Mild", 2 => "DX+", _ => "Norm" };
                        let mut l2 = Buf::<32>::new();
                        let _ = uwrite!(l2, "Phase: {}  EQ: {}", ap, eq);
                        lcd.text4(bx + 10, by + 124, l2.as_bytes(), &UI_12, TEXT, CARD);
                        let mut l3 = Buf::<32>::new();
                        let _ = uwrite!(l3, "Drive: {}  SNR: {} dB", dr, r.snr_db);
                        lcd.text4(bx + 10, by + 148, l3.as_bytes(), &UI_12, TEXT, CARD);
                        let mut l4 = Buf::<32>::new();
                        let _ = uwrite!(l4, "Crest: {}.{} dB", r.crest_db10 / 10, r.crest_db10 % 10);
                        lcd.text4(bx + 10, by + 172, l4.as_bytes(), &UI_12, DIM, CARD);
                        lcd.text4(bx + 10, by + 216, b"OK Save   BACK Cancel", &UI_12, AMBER, CARD);
                    }
                }
                _ => {
                    lcd.text4(bx + 10, by + 86, b"NO SPEECH DETECTED", &UI_14, RED, CARD);
                    lcd.text4(bx + 10, by + 116, b"Speak closer to mic", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 136, b"during step 2 (4s).", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 216, b"OK Retry  BACK Cancel", &UI_12, AMBER, CARD);
                }
            }
        });
    }

    #[inline(never)]
    fn draw_pa_cal(self, app: &mut App, lcd: &mut impl Panel) {
        let st = app.rtssb.pa_cal_state;
        let res = app.rtssb.pa_cal_res;
        let band = app.rtssb.band();
        let h = Mix::new()
            .n(st as u32)
            .n(app.rtssb.band_idx as u32)
            .n(res.map_or(0, |r| r.dac_knee as u32 | ((r.cap_lin as u32) << 8) | ((r.span_db10 as u32) << 16)))
            .get();
        if !app.dirty(R_SUB, h) {
            return;
        }
        let bx = 10;
        let by = TOP_Y + 8;
        let bw = W - 20;
        let bh = 248;
        redraw_box!(true, lcd, (bx, by, bw, bh, CARD), {
            lcd.fill(bx, by, bw, 24, SLICE_BG);
            lcd.text4(bx + 10, by + 16, b"ONBOARD PA CALIBRATE", &UI_12, CYAN, SLICE_BG);

            match st {
                0 => {
                    lcd.fill(bx + 10, by + 32, bw - 20, 18, AMBER);
                    lcd.text4(bx + 18, by + 45, b"CONNECT 50 OHM LOAD", &UI_12, BG, AMBER);
                    let mut l1 = Buf::<26>::new();
                    let _ = uwrite!(l1, "Band: {} (2s RF test)", core::str::from_utf8(band.name).unwrap_or("10m"));
                    lcd.text4(bx + 10, by + 78, l1.as_bytes(), &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 102, b"Measures MOSFET knee", &UI_12, DIM, CARD);
                    lcd.text4(bx + 10, by + 122, b"via spare BK4829 RSSI.", &UI_12, DIM, CARD);
                    lcd.text4(bx + 10, by + 152, b"Factory flash untouched.", &UI_12, GREEN, CARD);
                    lcd.text4(bx + 10, by + 216, b"OK Start  BACK Cancel", &UI_12, AMBER, CARD);
                }
                1 => {
                    lcd.text4(bx + 10, by + 84, b"SWEEPING PA...", &UI_14, AMBER, CARD);
                    lcd.text4(bx + 10, by + 114, b"Pass 1: Fundamental", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 136, b"Pass 2: 2nd Harmonic", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 168, b"Please wait (~2s)...", &UI_12, DIM, CARD);
                }
                2 => {
                    if let Some(r) = res {
                        let conf = if r.confidence >= 2 { "HIGH" } else { "OK" };
                        let mut l0 = Buf::<26>::new();
                        let _ = uwrite!(l0, "RESULT: PASS ({})", conf);
                        lcd.text4(bx + 10, by + 64, l0.as_bytes(), &UI_14, GREEN, CARD);
                        let mut l1 = Buf::<26>::new();
                        let _ = uwrite!(l1, "PA Knee:   DAC {}", r.dac_knee);
                        lcd.text4(bx + 10, by + 98, l1.as_bytes(), &UI_12, TEXT, CARD);
                        let mut l2 = Buf::<26>::new();
                        let _ = uwrite!(l2, "Turn-On:   DAC {}", r.dac_on);
                        lcd.text4(bx + 10, by + 120, l2.as_bytes(), &UI_12, TEXT, CARD);
                        let mut l3 = Buf::<26>::new();
                        let _ = uwrite!(l3, "Lin Cap:   DAC {}", r.cap_lin);
                        lcd.text4(bx + 10, by + 142, l3.as_bytes(), &UI_12, TEXT, CARD);
                        let mut l4 = Buf::<26>::new();
                        let _ = uwrite!(l4, "PA Span:   {}.{} dB", r.span_db10 / 10, r.span_db10 % 10);
                        lcd.text4(bx + 10, by + 164, l4.as_bytes(), &UI_12, DIM, CARD);
                        lcd.text4(bx + 10, by + 216, b"OK Save   BACK Cancel", &UI_12, AMBER, CARD);
                    }
                }
                _ => {
                    lcd.text4(bx + 10, by + 84, b"CALIBRATION FAILED", &UI_14, RED, CARD);
                    lcd.text4(bx + 10, by + 114, b"Check 50 ohm load,", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 134, b"battery & TX band.", &UI_12, TEXT, CARD);
                    lcd.text4(bx + 10, by + 216, b"OK Retry  BACK Cancel", &UI_12, AMBER, CARD);
                }
            }
        });
    }
}
