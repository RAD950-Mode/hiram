//! Hiram Lab v1 (`flavour-hiram`): compact dual-BK4829 internal RF laboratory UI.
//!
//! All built-in instruments run strictly at flea power (`DAC2 = 0 V`, external PA off,
//! T/R relay unmoved) except `PA Self-Cal`, which opens `RTSSB`'s factory-bounded PA Cal.

use super::nav::Dest;
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::keys::Key;
use ferrite_core::lab::{
    read_pcm, read_summary, read_sweep_pt, LabKind, LabModSrc, LabReq, LabStatus, LabSummary,
    LAB_PCM_LEN, LAB_THD_NA, POOL_LAB_HOLDING,
};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const TOP_Y: i32 = w::SBAR_H;
const R_HDR: usize = 1;

const PAGE_MENU: u8 = 0;
const PAGE_GEN: u8 = 1;
const PAGE_SWEEP: u8 = 2;
const PAGE_SCOPE: u8 = 3;
const PAGE_RXDIAG: u8 = 4;
const PAGE_USB: u8 = 5;

const MENU_ITEMS: [(&[u8], &[u8], u16); 6] = [
    (b"1 RF Generator",     b"Flea CW / Tone1 / Dual",  GREEN),
    (b"2 Tracking Sweeper", b"Fixed-AGC 1f/2f Notch",   AMBER),
    (b"3 3x Phase Scope",   b"REG_40 / Tone1 1f vs 3f", BLUE),
    (b"4 RX Gain & REG_7D", b"AGC 1-5 + Atten Diag",    BLUE),
    (b"5 PA Self-Cal",      b"Open SSB PA Calibrate",   AMBER),
    (b"6 USB Instrument",   b"Live API (Subcmd 24)",    GREEN),
];

const GEN_FREQS: [Freq10; 6] = [
    mhz(28) + 40_000,
    mhz(50) + 12_500,
    mhz(144) + 20_000,
    mhz(146) + 52_000,
    mhz(435) + 60_000,
    mhz(444) + 20_000,
];

const SWEEP_PRESETS: [(&[u8], Freq10, u32, u8, u8); 4] = [
    (b"425-449 MHz Notch", mhz(425), 50_000, 49, 1),
    (b"144-148 MHz 2m",    mhz(144), 10_000, 41, 0),
    (b"50-54 MHz 6m",      mhz(50),  10_000, 41, 0),
    (b"28-30 MHz 10m",     mhz(28),  5_000,  41, 0),
];

const SCOPE_FREQS: [Freq10; 3] = [
    mhz(144) + 20_000,
    mhz(50) + 12_500,
    mhz(28) + 40_000,
];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HiramLabScr {
    pub page: u8,
    pub sel: u8,
    pub agc: u8,
    pub src: u8,
    pub preset: u8,
}

pub fn open(_app: &mut App) -> Screen {
    Screen::HiramLab(HiramLabScr { page: PAGE_MENU, sel: 0, agc: 3, src: 0, preset: 0 })
}

impl View for HiramLabScr {
    fn name(self) -> &'static str { "Hiram Lab" }
    fn title(self, _app: &App, b: &mut Buf<10>) { b.set(b"HIRAM LAB"); }
    fn own_arrows(self) -> bool { true }

    fn key(mut self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        if self.page == PAGE_MENU {
            match e.key {
                Key::Up => { self.sel = (self.sel + 5) % 6; app.screen = Screen::HiramLab(self); }
                Key::Down => { self.sel = (self.sel + 1) % 6; app.screen = Screen::HiramLab(self); }
                Key::Menu => self.open_item(app, self.sel),
                Key::Digit(d @ 1..=6) => self.open_item(app, d - 1),
                Key::Exit => { app.lab_stop(); app.back(); }
                _ => {}
            }
            return;
        }
        match e.key {
            Key::Exit => {
                if self.page == PAGE_GEN { app.lab_stop(); }
                self.page = PAGE_MENU;
                app.screen = Screen::HiramLab(self);
            }
            Key::Up | Key::Down => {
                let n = self.preset_count();
                if n > 0 {
                    self.preset = if e.key == Key::Up { (self.preset + n - 1) % n } else { (self.preset + 1) % n };
                    app.screen = Screen::HiramLab(self);
                }
            }
            Key::Left | Key::Right => {
                let fwd = e.key == Key::Right;
                match self.page {
                    PAGE_GEN | PAGE_SCOPE => self.src = (self.src + if fwd { 1 } else { 2 }) % 3,
                    PAGE_SWEEP => self.agc = (self.agc + if fwd { 1 } else { 5 }) % 6,
                    _ => {}
                }
                app.screen = Screen::HiramLab(self);
            }
            Key::Menu => self.trigger(app),
            _ => {}
        }
    }

    fn knob(mut self, app: &mut App, d: i32, _store: &impl ChannelStore) {
        if d == 0 { return; }
        if self.page == PAGE_MENU {
            self.sel = (self.sel as i32 + d).rem_euclid(6) as u8;
        } else {
            let n = self.preset_count();
            if n > 0 { self.preset = (self.preset as i32 + d).rem_euclid(n as i32) as u8; }
        }
        app.screen = Screen::HiramLab(self);
    }

    fn ptt(self, app: &mut App, down: bool) {
        if down { app.show_toast(b"Hiram Lab", b"Flea-power only (0V PA)", false); }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, self.page as u32);
        let sum = read_summary();
        let h = Mix::new()
            .n(self.page as u32).n(self.sel as u32).n(self.preset as u32)
            .n(self.agc as u32).n(self.src as u32)
            .n(sum.seq).n(sum.status as u32).get();
        if !app.dirty(R_HDR, h) {
            return;
        }
        redraw_box!(true, lcd, (0, TOP_Y, W, 268, BG), {
            self.draw_all(lcd, &sum);
        });
    }

    fn hints(self, _app: &App) -> Hints {
        match self.page {
            PAGE_MENU => crate::hints!("1-6" "Open", "OK" "Select", "BACK" "Hub"),
            PAGE_GEN | PAGE_SWEEP | PAGE_SCOPE => crate::hints!(LR "Opt", "OK" "Run", "BACK" "Lab"),
            _ => crate::hints!("OK" "Run/Stop", "BACK" "Lab"),
        }
    }
}

impl HiramLabScr {
    fn preset_count(self) -> u8 {
        match self.page {
            PAGE_GEN => GEN_FREQS.len() as u8,
            PAGE_SWEEP => SWEEP_PRESETS.len() as u8,
            PAGE_SCOPE => SCOPE_FREQS.len() as u8,
            _ => 0,
        }
    }

    fn open_item(mut self, app: &mut App, idx: u8) {
        self.sel = idx;
        self.preset = if idx == 0 { 2 } else { 0 };
        match idx {
            0..=3 => {
                self.page = idx + 1;
                if idx == 1 { self.agc = 3; }
                app.screen = Screen::HiramLab(self);
            }
            4 => {
                app.lab_stop();
                app.open(Dest::Rtssb);
                app.show_toast(b"PA Self-Cal", b"Press 8 in SSB for PA Cal", false);
            }
            _ => { self.page = PAGE_USB; app.screen = Screen::HiramLab(self); }
        }
    }

    fn trigger(self, app: &mut App) {
        let sum = read_summary();
        match self.page {
            PAGE_GEN => {
                if sum.kind == LabKind::RfGen as u8 && sum.status == LabStatus::Done as u8 {
                    app.lab_stop();
                } else {
                    let f = GEN_FREQS[(self.preset as usize) % GEN_FREQS.len()];
                    let mode = [LabModSrc::Cw, LabModSrc::Tone1, LabModSrc::DualTone][self.src as usize % 3] as u8;
                    app.lab_run(LabReq {
                        kind: LabKind::RfGen as u8, mode, tx_chip: 0xFF, reg7d_hi: 0xFF,
                        reg36: 0x0057, freq: f, param_u32: f + 100, mod_hz: 1_000, dev_word: 25,
                        ..LabReq::default()
                    });
                }
            }
            PAGE_SWEEP => {
                let &(_, start, step, count, tx_chip) = &SWEEP_PRESETS[(self.preset as usize) % SWEEP_PRESETS.len()];
                app.lab_run(LabReq {
                    kind: LabKind::Sweep as u8, mode: 0x81, tx_chip, agc_idx: self.agc, reg7d_hi: 0xFF,
                    count, reg36: 0x0057, freq: start, param_u32: step, ..LabReq::default()
                });
            }
            PAGE_SCOPE => {
                let f = SCOPE_FREQS[(self.preset as usize) % SCOPE_FREQS.len()];
                let (mode, dev) = match self.src {
                    1 => (LabModSrc::Reg40Step as u8, 32),
                    2 => (LabModSrc::Tone1 as u8, 25),
                    _ => (LabModSrc::Reg40Sine as u8, 32),
                };
                app.lab_run(LabReq {
                    kind: LabKind::ModScope as u8, mode, tx_chip: 0, agc_idx: 5, reg7d_hi: 0xFF,
                    reg36: 0x0057, freq: f, mod_hz: 500, dev_word: dev, ..LabReq::default()
                });
            }
            PAGE_RXDIAG => {
                app.lab_run(LabReq {
                    kind: LabKind::RxDiag as u8, tx_chip: 0, reg7d_hi: 0xFF, count: 10,
                    reg36: 0x0057, freq: mhz(144) + 20_000, ..LabReq::default()
                });
            }
            _ => app.lab_stop(),
        }
    }

    #[inline(never)]
    fn draw_all(self, lcd: &mut impl Gfx, sum: &LabSummary) {
        let y0 = TOP_Y + 2;
        let head: &[u8] = match self.page {
            PAGE_GEN => b"RF GENERATOR",
            PAGE_SWEEP => b"TRACKING SWEEP",
            PAGE_SCOPE => b"3x MICROSCOPE",
            PAGE_RXDIAG => b"RX GAIN DIAG",
            PAGE_USB => b"USB INSTRUMENT",
            _ => b"HIRAM LAB v1",
        };
        card(lcd, 4, y0, W - 8, 26, LINE, AMBER);
        lcd.text4(14, y0 + 18, head, &UI_14, TEXT, SURFACE);
        let (tag, tbg): (&[u8], u16) = match sum.status {
            1 => (b"RUN", AMBER),
            2 if self.page == PAGE_GEN && sum.kind == LabKind::RfGen as u8 => (b"ON 0V", GREEN),
            2 => (b"DONE", GREEN),
            3 => (b"ERR", RED),
            _ => (b"0V PA", SUB),
        };
        let pw = text4_width(tag, &UI_12B) + 8;
        lcd.fill_r(W - 9 - pw, y0 + 4, pw, 18, 4, tbg);
        lcd.text4(W - 5 - pw, y0 + 17, tag, &UI_12B, BG, tbg);

        let by = y0 + 31;
        match self.page {
            PAGE_MENU => {
                for (i, &(t, s, acc)) in MENU_ITEMS.iter().enumerate() {
                    let sel = self.sel as usize == i;
                    let y = by + (i as i32) * 39;
                    card(lcd, 4, y, W - 8, 35, if sel { acc } else { LINE }, acc);
                    lcd.text4(14, y + 16, t, &UI_14, if sel { acc } else { TEXT }, SURFACE);
                    lcd.text4(14, y + 30, s, &UI_12, if sel { TEXT } else { SUB }, SURFACE);
                }
            }
            PAGE_GEN => {
                let f = GEN_FREQS[(self.preset as usize) % GEN_FREQS.len()];
                let active = sum.kind == LabKind::RfGen as u8 && sum.status == LabStatus::Done as u8;
                card(lcd, 4, by, W - 8, 96, if active { GREEN } else { LINE }, GREEN);
                let mut fb = Buf::<20>::new();
                fmt_mhz(&mut fb, f);
                lcd.text4(14, by + 28, fb.as_bytes(), &UI_18B, TEXT, SURFACE);
                let m: &[u8] = [b"Unmodulated CW".as_slice(), b"Tone1 1kHz FM", b"DualTone +1kHz"][self.src as usize % 3];
                lcd.text4(14, by + 54, m, &UI_14, if active { GREEN } else { AMBER }, SURFACE);
                lcd.text4(14, by + 80, b"DAC2=0.00V  PA OFF  Safe open SMA", &UI_12, SUB, SURFACE);
            }
            PAGE_SWEEP => {
                let &(name, _, _, _, _) = &SWEEP_PRESETS[(self.preset as usize) % SWEEP_PRESETS.len()];
                card(lcd, 4, by, W - 8, 38, LINE, AMBER);
                lcd.text4(12, by + 16, name, &UI_14, TEXT, SURFACE);
                let mut c = Buf::<24>::new();
                let _ = uwrite!(c, "AGC={}  (0=Auto,1-5=Fix)", self.agc);
                lcd.text4(12, by + 32, c.as_bytes(), &UI_12, AMBER, SURFACE);

                let (gx, gy, gw, gh) = (8, by + 44, W - 16, 112);
                lcd.fill_r(gx, gy, gw, gh, 4, SURFACE);
                lcd.frame_r(gx, gy, gw, gh, 4, LINE);
                if sum.kind == LabKind::Sweep as u8
                    && sum.n_pts >= 2
                    && crate::link::lab_pool_owner() == POOL_LAB_HOLDING
                {
                    let n = (sum.n_pts as usize).min(64);
                    let map_y = |r: u16| gy + gh - 6 - (((r as i32).clamp(40, 240) - 40) * (gh - 12)) / 200;
                    for i in 0..n {
                        let (r1, r2, _) = read_sweep_pt(i);
                        let x = gx + 4 + ((i as i32) * (gw - 8)) / ((n - 1).max(1) as i32);
                        lcd.fill(x, map_y(r1), 3, 3, AMBER);
                        if r2 > 0 { lcd.fill(x, map_y(r2), 2, 2, BLUE); }
                    }
                    let sy = gy + gh + 6;
                    card(lcd, 4, sy, W - 8, 52, LINE, AMBER);
                    let f_min = sum.start_freq.saturating_add((sum.min_idx as u32) * sum.step_10hz);
                    let min_d = (sum.min_rssi as i32) / 2 - 160;
                    let max_d = (sum.max_rssi as i32) / 2 - 160;
                    let mut b1 = Buf::<32>::new();
                    b1.push(b"MIN ");
                    fmt_mhz(&mut b1, f_min);
                    let _ = uwrite!(b1, " {}dBm", min_d);
                    lcd.text4(12, sy + 19, b1.as_bytes(), &UI_12B, AMBER, SURFACE);
                    let mut b2 = Buf::<32>::new();
                    let _ = uwrite!(b2, "MAX {}dBm  Dip {}dB", max_d, (max_d - min_d).max(0));
                    lcd.text4(12, sy + 39, b2.as_bytes(), &UI_12, TEXT, SURFACE);
                } else {
                    lcd.text4(24, gy + 58, b"Press OK to run sweep", &UI_14, SUB, SURFACE);
                }
            }
            PAGE_SCOPE => {
                let f = SCOPE_FREQS[(self.preset as usize) % SCOPE_FREQS.len()];
                card(lcd, 4, by, W - 8, 38, LINE, BLUE);
                let mut fb = Buf::<20>::new();
                fmt_mhz(&mut fb, f);
                lcd.text4(12, by + 16, fb.as_bytes(), &UI_14, TEXT, SURFACE);
                let st: &[u8] = [b"REG_40 500Hz Sine".as_slice(), b"REG_40 Step (-/+32)", b"Tone1 500Hz FM"][self.src as usize % 3];
                lcd.text4(12, by + 32, st, &UI_12, BLUE, SURFACE);

                let (gx, gy, gw, gh) = (8, by + 44, W - 16, 76);
                lcd.fill_r(gx, gy, gw, gh, 4, SURFACE);
                lcd.frame_r(gx, gy, gw, gh, 4, LINE);
                let mid = gy + gh / 2;
                lcd.fill(gx + 2, mid, gw - 4, 1, LINE);
                if sum.kind == LabKind::ModScope as u8
                    && sum.status == LabStatus::Done as u8
                    && crate::link::lab_pool_owner() == POOL_LAB_HOLDING
                {
                    let mut pk = 32i32;
                    for i in 0..LAB_PCM_LEN {
                        let a = (read_pcm(1, i) as i32).abs();
                        if a > pk { pk = a; }
                    }
                    for xi in 0..(gw - 8) {
                        let v = read_pcm(1, (xi as usize * LAB_PCM_LEN) / (gw - 8) as usize) as i32;
                        let py = mid - (v * (gh / 2 - 4)) / pk;
                        lcd.fill(gx + 4 + xi, py.clamp(gy + 2, gy + gh - 3), 2, 2, GREEN);
                    }
                    let sy = gy + gh + 6;
                    card(lcd, 4, sy, W - 8, 88, LINE, GREEN);
                    let mut b1 = Buf::<32>::new();
                    let _ = uwrite!(b1, "1f:{}.{}  {}f:{}.{}", sum.a1_1f_x10 / 10, sum.a1_1f_x10 % 10, sum.n_pts.max(2), sum.a1_3f_x10 / 10, sum.a1_3f_x10 % 10);
                    lcd.text4(12, sy + 20, b1.as_bytes(), &UI_12, TEXT, SURFACE);
                    let mut b2 = Buf::<32>::new();
                    let _ = uwrite!(b2, "Ratio {}.", sum.ratio_x100 / 100);
                    push_d2(&mut b2, sum.ratio_x100 % 100);
                    if sum.thd_3f_x100 == LAB_THD_NA {
                        b2.push(b"x  THD N/A");
                    } else {
                        let _ = uwrite!(b2, "x  THD {}.", sum.thd_3f_x100 / 100);
                        push_d2(&mut b2, sum.thd_3f_x100 % 100);
                        b2.push(b"%");
                    }
                    lcd.text4(12, sy + 44, b2.as_bytes(), &UI_12B, AMBER, SURFACE);
                    let mut b3 = Buf::<32>::new();
                    if sum.mode == LabModSrc::Reg40Step as u8 {
                        let _ = uwrite!(b3, "Peak {}us  Settle {}us", sum.step_rise_us, sum.step_settle_us);
                    } else {
                        let _ = uwrite!(b3, "NB-SNR 1f:{} 3f:{} (x.1)", sum.snr_1f_db10, sum.snr_3f_db10);
                    }
                    lcd.text4(12, sy + 68, b3.as_bytes(), &UI_12, SUB, SURFACE);
                } else {
                    lcd.text4(18, gy + 42, b"Press OK for 1f+3f capture", &UI_12, SUB, SURFACE);
                }
            }
            PAGE_RXDIAG => {
                card(lcd, 4, by, W - 8, 192, LINE, BLUE);
                lcd.text4(12, by + 18, b"AGC  0xE9 dBm  0x00 dBm  dB", &UI_12B, BLUE, SURFACE);
                if sum.kind == LabKind::RxDiag as u8
                    && sum.n_pts >= 10
                    && crate::link::lab_pool_owner() == POOL_LAB_HOLDING
                {
                    for i in 0..5usize {
                        let d1 = (read_sweep_pt(i).0 as i32) / 2 - 160;
                        let d2 = (read_sweep_pt(i + 5).0 as i32) / 2 - 160;
                        let mut ln = Buf::<32>::new();
                        let _ = uwrite!(ln, " {}    {}      {}    {}", i + 1, d1, d2, d2 - d1);
                        lcd.text4(12, by + 44 + (i as i32) * 26, ln.as_bytes(), &UI_12, TEXT, SURFACE);
                    }
                } else {
                    lcd.text4(18, by + 96, b"Press OK for RX Gain Diag", &UI_12, SUB, SURFACE);
                }
            }
            _ => {
                card(lcd, 4, by, W - 8, 150, LINE, GREEN);
                lcd.text4(12, by + 22, b"USB API: PHASED_IQ [24]", &UI_14, GREEN, SURFACE);
                lcd.text4(12, by + 46, b"tools/hiram_lab.py <PORT>", &UI_12, BLUE, SURFACE);
                let mut l1 = Buf::<32>::new();
                let _ = uwrite!(l1, "Seq:{} Kind:{} St:{}", sum.seq, sum.kind, sum.status);
                lcd.text4(12, by + 78, l1.as_bytes(), &UI_12, TEXT, SURFACE);
                let mut l2 = Buf::<32>::new();
                let _ = uwrite!(l2, "BK{}->BK{} AGC:{} Pts:{}", sum.tx_chip, sum.rx_chip, sum.agc_idx, sum.n_pts);
                lcd.text4(12, by + 104, l2.as_bytes(), &UI_12, SUB, SURFACE);
                lcd.text4(12, by + 132, b"All modes hold DAC2 = 0.00V", &UI_12, AMBER, SURFACE);
            }
        }
    }
}

fn card(lcd: &mut impl Gfx, x: i32, y: i32, w: i32, h: i32, border: u16, bar: u16) {
    lcd.fill_r(x, y, w, h, 5, SURFACE);
    lcd.frame_r(x, y, w, h, 5, border);
    lcd.fill_r(x + 2, y + 4, 3, h - 8, 1, bar);
}

fn fmt_mhz<const N: usize>(b: &mut Buf<N>, f: Freq10) {
    let khz = (f % 100_000) / 100;
    let _ = uwrite!(b, "{}.", f / 100_000);
    if khz < 100 { b.push(b"0"); }
    if khz < 10 { b.push(b"0"); }
    let _ = uwrite!(b, "{} MHz", khz);
}

fn push_d2<const N: usize>(b: &mut Buf<N>, v: u16) {
    if v < 10 { b.push(b"0"); }
    let _ = uwrite!(b, "{}", v);
}
