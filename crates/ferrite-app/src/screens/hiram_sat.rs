//! HIRAM-SAT orbital payload mode (`flavour-hiram`):
//! - Speaker output muted on entry (`HfSpeaker(false)`)
//! - Pioneer / Voyager / Arecibo gold-on-obsidian 240x320 Mission-State LCD (`#` toggles BL:OFF)
//! - Live Radio A <-> Radio B 2400 bps flea-power FSK companion link (`1`/arrows switch role, `*` fires FSK burst)
//! - Flight-trimmed builds clear terrestrial modes to reserve flash for Level 1/2 signed experiments.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::RadioCmd;
use ferrite_core::sat::companion::CompanionRole;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const TOP_Y: i32 = w::SBAR_H;
const R_HDR: usize = 1;
const GOLD: u16 = AMBER;
#[cfg(feature = "hiram-sat-flight")]
const GOLD_DIM: u16 = LINE;
const CYAN: u16 = BLUE;

#[cfg(feature = "hiram-sat-flight")]
const MODES: [&[u8]; 5] = [
    b"REGEN SSB/CW",
    b"FSK MAILBOX",
    b"VOICE PARROT",
    b"HF IRIS f0F2",
    b"APRS 145.825",
];

#[cfg(not(feature = "hiram-sat-flight"))]
const MODES: [&[u8]; 4] = [
    b"REGEN SSB/CW",
    b"FSK MAILBOX",
    b"VOICE PARROT",
    b"HF IRIS f0F2",
];

/// Exact 23x11 semiprime (253-bit) Arecibo matrix: HIRAM-SAT silhouette + Earth arc + "73".
#[cfg(feature = "hiram-sat-flight")]
const ARECIBO: [u32; 11] = [
    0b00000000001010000000000,
    0b00000001111111110000000,
    0b00000001011111010000000,
    0b00000001111111110000000,
    0b00000000000100000000000,
    0b00111100001010000111100,
    0b00000100010001000000100,
    0b00001000000000000011100,
    0b00010000111111100000100,
    0b00010001000000010111100,
    0b00000010000000001000000,
];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HiramSatScr {
    /// `false` = Radio A (VHF RX + FSK TX bursts), `true` = Radio B (UHF TX + FSK RX listener).
    pub role_b: bool,
    /// Payload relay/experiment mode index (`0..4`).
    pub mode: u8,
    /// Flight backlight-off override (`#` toggles; saves ~40 mA in orbit).
    pub bl_off: bool,
}

/// Persistent build-time role identity (`HIRAM_SAT_ROLE=B` boots autonomously as Radio B after brownouts).
#[cfg(feature = "hiram-sat-flight")]
pub const DEFAULT_ROLE_B: bool = match option_env!("HIRAM_SAT_ROLE") {
    Some(s) => matches!(s.as_bytes(), b"B" | b"b" | b"1"),
    None => false,
};
#[cfg(not(feature = "hiram-sat-flight"))]
pub const DEFAULT_ROLE_B: bool = false;

pub fn open(app: &mut App) -> Screen {
    app.out.push(RadioCmd::HfSpeaker(false));
    app.sat_comp_set_role(if DEFAULT_ROLE_B {
        CompanionRole::FdxTx
    } else {
        CompanionRole::FdxRx
    });
    Screen::HiramSat(HiramSatScr { role_b: DEFAULT_ROLE_B, mode: 0, bl_off: false })
}

impl View for HiramSatScr {
    fn name(self) -> &'static str { "HIRAM-SAT" }
    fn title(self, _app: &App, b: &mut Buf<10>) { b.set(b"HIRAM-SAT"); }
    fn own_arrows(self) -> bool { true }

    #[cfg(feature = "hiram-sat-flight")]
    fn tick(self, app: &mut App, live: &ferrite_core::msg::LiveAll) {
        app.hiram_sat_hf_sweep_tick(live);
    }

    fn key(mut self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        match e.key {
            Key::Digit(1) | Key::Left | Key::Right => {
                self.role_b = !self.role_b;
                app.sat_comp_set_role(if self.role_b {
                    CompanionRole::FdxTx
                } else {
                    CompanionRole::FdxRx
                });
                #[cfg(feature = "hiram-sat-flight")]
                {
                    app.sat.comp.uart_tx_pend = None;
                    app.sat.comp.uart_tx_at = 0;
                }
                app.screen = Screen::HiramSat(self);
            }
            Key::Digit(2) | Key::Up | Key::Down => {
                self.mode = (self.mode + 1) % (MODES.len() as u8);
                #[cfg(feature = "hiram-sat-flight")]
                if self.mode == 4
                    && !app.sat.comp.fc.limits.rf_inhibit
                    && app.sat.comp.fc.state.tx_allowed()
                {
                    app.aprs.f5k = 29_165; // 145.825 MHz ISS / HIRAM-SAT APRS digipeater
                    app.aprs.digi |= 3;
                    app.set_aprs_mode(true);
                } else if app.aprs_on() {
                    app.set_aprs_mode(false);
                }
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(3) => {
                // Start real 8-band SI4732/BK4829 Topside HF Iris (3.55-28.07 MHz) sweep!
                app.hiram_sat_start_hf_sweep();
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(4) => {
                if app.hiram_sat_uart_ok() {
                    app.hiram_sat_uart_send(4, self.role_b, self.mode, 0);
                } else if !self.role_b {
                    app.hiram_sat_burst(2);
                }
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(5) => {
                if app.hiram_sat_uart_ok() {
                    app.hiram_sat_uart_send(6, self.role_b, self.mode, 0);
                } else if !self.role_b {
                    app.hiram_sat_burst(4);
                }
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(6) => {
                // Send 4-sample G.711 u-law wired UART voice PCM frame (kind=7)
                use ferrite_core::hiram_sat::ulaw_encode;
                app.hiram_sat_uart_send_raw([
                    7,
                    self.role_b as u8,
                    self.mode,
                    0,
                    ulaw_encode(1200),
                    ulaw_encode(2400),
                    ulaw_encode(-1200),
                    ulaw_encode(-2400),
                ]);
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(7) => {
                // Trigger Orbital Hiram RF Lab 3x ModScope & RAM cross-radio cal (kind=8)
                app.hiram_sat_uart_send_raw([8, self.role_b as u8, 3, 0, 0, 0, 0, 73]);
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(8) => {
                // Toggle persistent RF Inhibit safety state (immediately kills all RF on inhibit; restores role on nominal)
                use ferrite_core::hiram_sat::FlightState;
                app.sat.comp.fc.limits.rf_inhibit = !app.sat.comp.fc.limits.rf_inhibit;
                if app.sat.comp.fc.limits.rf_inhibit {
                    app.sat.comp.fc.state = FlightState::Inhibited;
                    app.hiram_sat_kill_all_rf();
                } else {
                    app.sat.comp.fc.state = FlightState::Nominal;
                    app.sat_comp_set_role(if self.role_b {
                        CompanionRole::FdxTx
                    } else {
                        CompanionRole::FdxRx
                    });
                }
                app.screen = Screen::HiramSat(self);
            }
            #[cfg(feature = "hiram-sat-flight")]
            Key::Digit(9) => {
                // Arm Level 2 bounded Experiment #17 locally via ExpVM (ONLY allowed from Nominal; never escapes Safe/Inhibited!)
                use ferrite_core::hiram_sat::{ExpOp, FlightState};
                if app.sat.comp.fc.state == FlightState::Nominal && !app.sat.comp.fc.limits.rf_inhibit {
                    app.sat.comp.fc.state = FlightState::Experiment;
                    app.sat.comp.fc.vm.schedule(
                        17,
                        &[ExpOp::LabModScope, ExpOp::CrossRadioCal, ExpOp::BeaconHealth],
                        app.now,
                        120_000,
                    );
                }
                app.screen = Screen::HiramSat(self);
            }
            Key::Star | Key::Menu => {
                #[cfg(feature = "hiram-sat-flight")]
                if app.hiram_sat_uart_ok() {
                    app.hiram_sat_uart_send(2, self.role_b, self.mode, 0);
                    app.screen = Screen::HiramSat(self);
                    return;
                }
                if self.role_b {
                    app.sat_comp_set_role(CompanionRole::FdxTx);
                } else {
                    app.hiram_sat_burst(self.mode);
                }
                app.screen = Screen::HiramSat(self);
            }
            Key::Hash => {
                self.bl_off = !self.bl_off;
                app.screen = Screen::HiramSat(self);
            }
            Key::Exit => {
                #[cfg(feature = "hiram-sat-flight")]
                {
                    if app.aprs_on() {
                        app.set_aprs_mode(false);
                    }
                    if app.sat.comp.hf_sweep_idx < 8 {
                        app.sat.comp.hf_sweep_idx = 0xFF;
                        app.out.push(RadioCmd::Hf { freq: 0, mode: 0, on: false });
                    }
                }
                app.sat_comp_set_role(CompanionRole::Off);
                app.out.push(RadioCmd::HfSpeaker(true));
                app.back();
            }
            _ => {}
        }
    }

    fn hints(self, _app: &App) -> Hints {
        if self.bl_off {
            crate::hints!("1" "Role", "*" "FSK", "#" "BL ON")
        } else {
            crate::hints!("1" "Role", "*" "FSK", "#" "BL OFF")
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, self.role_b as u32);
        let peer_rssi = app.sat.comp.peers.locked_peer().map_or(0i16, |p| p.rssi);
        let peer_cnt = app.sat.comp.peers.count() as u8;
        let batt = app.batt;
        #[cfg(feature = "hiram-sat-flight")]
        let (uart_ok, u_rx, u_ack, u_v, u_hf, u_aprs, sw_idx, f_state) = (
            app.hiram_sat_uart_ok(),
            app.sat.comp.uart_rx_cnt,
            app.sat.comp.uart_ack_cnt,
            app.sat.comp.uart_voice_cnt,
            app.sat.comp.uart_hf_cnt,
            app.sat.comp.uart_aprs_cnt,
            app.sat.comp.hf_sweep_idx,
            app.sat.comp.fc.state as u8,
        );
        #[cfg(not(feature = "hiram-sat-flight"))]
        let (uart_ok, u_rx, u_ack, u_v, u_hf, u_aprs, sw_idx, f_state) = (false, 0u16, 0u16, 0u16, 0u16, 0u16, 0xFFu8, 2u8);
        let h = Mix::new()
            .n(self.role_b as u32)
            .n(self.mode as u32)
            .n(self.bl_off as u32)
            .n(app.sat.comp.seq as u32)
            .n(peer_cnt as u32)
            .n(peer_rssi as u32)
            .n(batt as u32)
            .n(uart_ok as u32)
            .n(u_rx as u32)
            .n(u_ack as u32)
            .n(u_v as u32)
            .n(u_hf as u32)
            .n(u_aprs as u32)
            .n(sw_idx as u32)
            .n(f_state as u32)
            .get();
        if !app.dirty(R_HDR, h) {
            return;
        }
        let seq = app.sat.comp.seq;
        redraw_box!(true, lcd, (0, TOP_Y, W, 268, BG), {
            self.draw_all(lcd, seq, peer_cnt, peer_rssi, batt, uart_ok, u_rx, u_ack, u_v, u_hf, u_aprs, sw_idx, f_state);
        });
    }
}

impl HiramSatScr {
    #[cfg(not(feature = "hiram-sat-flight"))]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_all(self, lcd: &mut impl Gfx, seq: u8, peer_cnt: u8, peer_rssi: i16, _batt: u8, _uart_ok: bool, _u_rx: u16, _u_ack: u16, _u_v: u16, _u_hf: u16, _u_aprs: u16, _sw_idx: u8, _f_state: u8) {
        let y0 = TOP_Y + 6;
        lcd.text4(8, y0 + 14, b"HIRAM-SAT", &UI_14, GOLD, BG);
        lcd.text4(8, y0 + 36, if self.role_b { b"RADIO B TX  435.640" } else { b"RADIO A RX  145.965" }, &UI_12B, if self.role_b { AMBER } else { CYAN }, BG);
        lcd.text4(8, y0 + 56, MODES[(self.mode as usize) % MODES.len()], &UI_12B, GOLD, BG);
        let mut b = Buf::<24>::new();
        if self.role_b {
            if peer_cnt > 0 { let _ = uwrite!(b, "FSK {}dB ({})", peer_rssi, peer_cnt); } else { b.set(b"FSK LISTEN"); }
        } else {
            let _ = uwrite!(b, "FSK TX#{}", seq);
        }
        lcd.text4(8, y0 + 76, b.as_bytes(), &UI_12, GREEN, BG);
        lcd.text4(8, y0 + 96, b"SPKR:OFF  FLIGHT IMG", &UI_12, SUB, BG);
    }

    #[cfg(feature = "hiram-sat-flight")]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_all(self, lcd: &mut impl Gfx, seq: u8, peer_cnt: u8, peer_rssi: i16, batt: u8, uart_ok: bool, u_rx: u16, u_ack: u16, u_v: u16, u_hf: u16, u_aprs: u16, sw_idx: u8, f_state: u8) {
        let y0 = TOP_Y + 2;
        lcd.text4(6, y0 + 14, b"HIRAM-SAT", &UI_14, GOLD, BG);
        let (r_lbl, r_col): (&[u8], u16) = if self.role_b {
            (b"RADIO B TX", AMBER)
        } else {
            (b"RADIO A RX", CYAN)
        };
        let pw = text4_width(r_lbl, &UI_12B) + 8;
        lcd.fill_r(W - 6 - pw, y0, pw, 17, 3, r_col);
        lcd.text4(W - 2 - pw, y0 + 13, r_lbl, &UI_12B, BG, r_col);
        lcd.fill(6, y0 + 19, W - 12, 1, GOLD_DIM);

        // Orbital & Ionospheric Iris graphic box
        let oy = y0 + 23;
        let oh = 74;
        box_outline(lcd, 6, oy, W - 12, oh, GOLD_DIM);
        #[cfg(feature = "hiram-sat-flight")]
        {
            let st = ferrite_core::hiram_sat::FlightState::from_u8(f_state);
            let mut sb = Buf::<20>::new();
            let _ = uwrite!(sb, "STATE: {}", core::str::from_utf8(st.label()).unwrap_or("NOMINAL"));
            lcd.text4(10, oy + 14, sb.as_bytes(), &UI_12, if st.tx_allowed() { GOLD } else { AMBER }, BG);
        }
        #[cfg(not(feature = "hiram-sat-flight"))]
        {
            let _ = f_state;
            lcd.text4(10, oy + 14, b"STATE: NOMINAL", &UI_12, GOLD, BG);
        }
        lcd.text4(182, oy + 14, b"SUNLIT", &UI_12, GREEN, BG);

        let cx_mid = W / 2;
        let mut dx = -92i32;
        while dx <= 92 {
            let curve = (dx * dx) / 360;
            lcd.fill(cx_mid + dx, oy + 52 + curve, 4, 2, GOLD);
            if (dx & 8) == 0 {
                lcd.fill(cx_mid + dx, oy + 41 + curve, 4, 1, CYAN);
            }
            if (dx & 8) == 4 {
                lcd.fill(cx_mid + dx, oy + 30 + curve, 2, 1, GOLD_DIM);
            }
            dx += 4;
        }
        // HIRAM-SAT silhouette at apex + antennas + RF iris cone
        box_outline(lcd, cx_mid - 6, oy + 21, 12, 14, GOLD);
        box_outline(lcd, cx_mid - 22, oy + 23, 14, 10, GOLD);
        box_outline(lcd, cx_mid + 8, oy + 23, 14, 10, GOLD);
        lcd.fill(cx_mid - 5, oy + 14, 2, 7, GOLD);
        lcd.fill(cx_mid + 3, oy + 14, 2, 7, GOLD);
        lcd.fill(cx_mid - 10, oy + 44, 20, 1, GREEN);
        lcd.fill(cx_mid - 16, oy + 50, 32, 1, GREEN);
        // Tiny Hydrogen Z=1 spin-flip emblem
        box_outline(lcd, 12, oy + 61, 6, 6, GOLD);
        lcd.fill(18, oy + 64, 6, 1, GOLD);
        box_outline(lcd, 24, oy + 61, 6, 6, GOLD);

        // Two RF cards: VHF RX & UHF TX
        let ry = oy + oh + 5;
        box_outline(lcd, 6, ry, 112, 32, GOLD_DIM);
        lcd.text4(10, ry + 13, b"VHF RX UP", &UI_12, SUB, BG);
        lcd.text4(10, ry + 28, b"145.9650", &UI_14, CYAN, BG);

        box_outline(lcd, 122, ry, 112, 32, GOLD_DIM);
        lcd.text4(126, ry + 13, b"UHF TX DN", &UI_12, SUB, BG);
        lcd.text4(126, ry + 28, b"435.6400", &UI_14, GREEN, BG);

        // Telemetry rows
        let ty = ry + 47;
        let mut b = Buf::<28>::new();
        lcd.text4(6, ty, b"LINK", &UI_12, SUB, BG);
        #[cfg(feature = "hiram-sat-flight")]
        let link_col = if uart_ok {
            let _ = uwrite!(b, "UART OK A:{} R:{}", u_ack, u_rx);
            GREEN
        } else if self.role_b {
            if peer_cnt > 0 {
                let _ = uwrite!(b, "FSK FB {}dB ({})", peer_rssi, peer_cnt);
            } else {
                b.set(b"FSK FB LISTEN");
            }
            AMBER
        } else {
            let _ = uwrite!(b, "FSK FB TX#{}", seq);
            AMBER
        };
        #[cfg(not(feature = "hiram-sat-flight"))]
        let link_col = {
            let _ = (uart_ok, u_ack, u_rx);
            if self.role_b {
                if peer_cnt > 0 {
                    let _ = uwrite!(b, "FSK {}dB ({})", peer_rssi, peer_cnt);
                } else {
                    b.set(b"FSK LISTEN");
                }
            } else {
                let _ = uwrite!(b, "FSK TX#{}", seq);
            }
            GREEN
        };
        lcd.text4(84, ty, b.as_bytes(), &UI_12B, link_col, BG);

        lcd.text4(6, ty + 16, b"MODE", &UI_12, SUB, BG);
        lcd.text4(84, ty + 16, MODES[(self.mode as usize) % MODES.len()], &UI_12B, GOLD, BG);

        lcd.text4(6, ty + 32, b"HF IRIS", &UI_12, SUB, BG);
        #[cfg(feature = "hiram-sat-flight")]
        {
            b.clear();
            if (sw_idx as usize) < crate::sat::HF_IRIS_KHZ.len() {
                let _ = uwrite!(b, "SWEEP {}MHz", crate::sat::HF_IRIS_KHZ[sw_idx as usize] / 1000);
            } else if u_v > 0 || u_hf > 0 || u_aprs > 0 {
                let _ = uwrite!(b, "V:{} H:{} A:{}", u_v, u_hf, u_aprs);
            } else {
                b.set(b"SI4732 3-30MHz");
            }
            lcd.text4(84, ty + 32, b.as_bytes(), &UI_12, CYAN, BG);
        }
        #[cfg(not(feature = "hiram-sat-flight"))]
        {
            let _ = (u_v, u_hf, u_aprs, sw_idx);
            lcd.text4(84, ty + 32, b"SI4732 3-30MHz", &UI_12, CYAN, BG);
        }

        b.clear();
        if batt <= 100 {
            let _ = uwrite!(b, "{}% SPKR:OFF", batt);
        } else {
            b.set(b"EXT SPKR:OFF");
        }
        lcd.text4(6, ty + 48, b"BUS", &UI_12, SUB, BG);
        lcd.text4(84, ty + 48, b.as_bytes(), &UI_12, TEXT, BG);

        // Bottom Rosetta strip: Z=1 1b p21=73 + binary 1001001 + Morse 73 + 23x11 Arecibo matrix
        let by = ty + 62;
        lcd.fill(6, by - 4, W - 12, 1, GOLD_DIM);
        lcd.text4(6, by + 11, b"Z=1 1b p21=73", &UI_12, GOLD, BG);

        for i in 0..7i32 {
            let bit = (73u8 >> (6 - i)) & 1;
            let bx = 6 + i * 9;
            if bit != 0 {
                lcd.fill(bx, by + 16, 6, 10, if i == 3 { GREEN } else { GOLD });
            } else {
                box_outline(lcd, bx, by + 16, 6, 10, GOLD_DIM);
            }
        }
        // Exact Morse 73: --... ...--
        let my = by + 19;
        lcd.fill(74, my, 8, 3, GOLD);
        lcd.fill(84, my, 8, 3, GOLD);
        for d in 0..3 { lcd.fill(95 + d * 5, my, 3, 3, GOLD); }
        for d in 0..3 { lcd.fill(114 + d * 5, my, 3, 3, GREEN); }
        lcd.fill(130, my, 8, 3, GREEN);
        lcd.fill(140, my, 8, 3, GREEN);

        // 23x11 Arecibo prime matrix
        let gx = W - 75;
        let gy = by;
        for (r, &row) in ARECIBO.iter().enumerate() {
            for c in 0..23usize {
                let on = ((row >> (22 - c)) & 1) != 0;
                lcd.fill(gx + (c as i32) * 3, gy + (r as i32) * 3, 2, 2, if on { GOLD } else { 0x10A1 });
            }
        }
    }
}

#[cfg(feature = "hiram-sat-flight")]
fn box_outline(lcd: &mut impl Gfx, x: i32, y: i32, w: i32, h: i32, c: u16) {
    lcd.fill(x, y, w, 1, c);
    lcd.fill(x, y + h - 1, w, 1, c);
    lcd.fill(x, y, 1, h, c);
    lcd.fill(x + w - 1, y, 1, h, c);
}
