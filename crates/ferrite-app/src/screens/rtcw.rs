//! RTCW ("Radtel CW") UI screen (`MENU 0 3 8`):
//! - Page 0 (Operate): Top knob ALWAYS tunes VFO; `V/M` toggles the numeric keypad between:
//!   - FUNC mode (`1:Band`, `2:AGC`, `3:WPM`, `4:NR`, `5:Pitch`, `6:Power`, `0:VFO Step`)
//!   - MEM mode (`1..=9` send CW memories, `0:VFO Step`)
//!   `^`/`v` adjust passband BW, `<`/`>` adjust passband shift, `*` toggles Practice / aborts macro,
//!   `MENU` opens RTCW Settings.
//! - Page 1 (`MENU` -> Settings): HF Band, Sidetone Pitch, Sidetone Volume (0–11), CW AGC (`FAST/MED/SLOW`),
//!   Noise Reduction (`OFF/LOW/MED/HIGH`), Keyer Mode, Paddle Source, TX Power, and Memories `1–9`.
//! - Page 2 (Memories `1–9`): Cycle presets for each memory key `1–9`.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::rtcw::{CwAgc, CwNr, CW_BW_HZ, RTCW_WF_BINS, RTCW_WF_ROWS, SKIM_SLOTS};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive};
use ferrite_core::urtcw::{KeyerMode, PaddleSource, CW_BANDS};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[inline(never)]
fn t12(lcd: &mut impl Panel, x: i32, y: i32, s: &[u8], fg: u16, bg: u16) {
    lcd.text4(x, y, s, &UI_12, fg, bg);
}

#[inline(never)]
fn t12b(lcd: &mut impl Panel, x: i32, y: i32, s: &[u8], fg: u16) {
    lcd.text4(x, y, s, &UI_12, fg, BG);
}

const CARD: u16 = SURFACE;
const CYAN: u16 = BLUE;
const BANNER_BG: u16 = AMBER;
const SLICE_BG: u16 = SURFACE;
const TOP_Y: i32 = w::SBAR_H;

const PAGE_OPERATE: u8 = 0;
const PAGE_SETTINGS: u8 = 1;
const PAGE_MEMORIES: u8 = 2;
const PAGE_MEMORIES_DIRECT: u8 = 3;

const PICK_NONE: u8 = 0;
const PICK_BAND: u8 = 1;
const PICK_AGC: u8 = 2;
const PICK_WPM: u8 = 3;
const PICK_NR: u8 = 4;
const PICK_PITCH: u8 = 5;
const PICK_POWER: u8 = 6;
const PICK_HELP: u8 = 7;

// Dirty regions (never use 0: shared::R_HINT = 0).
const R_HDR: usize = 1;
const R_FREQ: usize = 2;
const R_RSSI: usize = 3;
const R_STRIP: usize = 4;
const R_PANA: usize = 5;
const R_AXIS: usize = 6;
const R_RX1: usize = 7;
const R_RX2: usize = 8;
const R_TX: usize = 9;
const R_KEYPAD: usize = 10;
const R_SUB: usize = 11;
const R_TUNE: usize = 12;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RtcwScr {
    page: u8,
    sel: u8,
    picker: u8,
}

pub fn open(app: &mut App) -> Screen {
    if !app.radio.ssb_patch && app.rtcw.vfo.tx_freq10 < 3_000_000 {
        app.rtcw.vfo.set_band(11); // 2m 144.100 MHz CW (Dual-BK4829 Internal BFO, zero SSB patch needed)
        app.show_toast(b"No SSB patch", b"2m BFO (6m/2m/70cm)", false);
    }
    Screen::Rtcw(RtcwScr { page: PAGE_OPERATE, sel: 0, picker: PICK_NONE })
}

impl View for RtcwScr {
    fn name(self) -> &'static str {
        "CW"
    }

    fn title(self, _app: &App, b: &mut Buf<10>) {
        const TITLES: &[u8] = b"CW\0CW BAND\0CW AGC\0CW SPEED\0CW NR\0CW PITCH\0CW POWER\0CW KEYS\0CW SET\0CW MEM";
        let idx = match self.page {
            PAGE_SETTINGS => 8,
            PAGE_MEMORIES | PAGE_MEMORIES_DIRECT => 9,
            _ => (self.picker as usize).min(7),
        };
        b.set(nth_nul(TITLES, idx));
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn own_side1(self) -> bool {
        true
    }

    fn own_hold_menu(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        let ok_press = matches!(e.press, Press::Short | Press::Repeat)
            || (e.key == Key::Menu && e.press == Press::Long);
        if !ok_press {
            return;
        }
        if self.page == PAGE_OPERATE && self.picker != PICK_NONE {
            self.key_picker(app, e.key);
            return;
        }
        if self.page == PAGE_OPERATE && e.key == Key::Menu && e.press == Press::Long && !app.rtcw.mem_keypad {
            self.open_picker(app, PICK_HELP);
            return;
        }
        match self.page {
            PAGE_OPERATE => self.key_operate(app, e.key),
            PAGE_SETTINGS => self.key_settings(app, e.key),
            _ => self.key_memories(app, e.key, store),
        }
    }

    fn knob(mut self, app: &mut App, delta: i32, _store: &impl ChannelStore) {
        if delta == 0 {
            return;
        }
        if self.page == PAGE_OPERATE && self.picker != PICK_NONE {
            self.step_picker(delta);
            app.screen = Screen::Rtcw(self);
            return;
        }
        if self.page == PAGE_SETTINGS {
            self.sel = wrap(self.sel, delta, 12);
            app.screen = Screen::Rtcw(self);
            return;
        }
        if matches!(self.page, PAGE_MEMORIES | PAGE_MEMORIES_DIRECT) {
            self.sel = wrap(self.sel, delta, 9);
            app.screen = Screen::Rtcw(self);
            return;
        }
        // On Operate screen, the top knob ALWAYS tunes the VFO (and shifts skimmer markers smoothly).
        let old_f10 = app.rtcw.vfo.tx_freq10;
        app.rtcw.vfo.tune(delta);
        let delta_hz = (app.rtcw.vfo.tx_freq10 as i32 - old_f10 as i32) * 10;
        app.rtcw.shift_skim(delta_hz);
        app.rtcw_retune();
        app.screen = Screen::Rtcw(self);
    }

    fn ptt(self, app: &mut App, down: bool) {
        // Never exit RTCW or key FM voice (which triggers the HF split refusal alert) when PTT is pressed.
        if down {
            app.show_toast(b"CW active", b"Use PF1/PF2 or Pogo", false);
        }
    }

    fn tick(self, app: &mut App, live: &LiveAll) {
        if let Some(r) = live.tx.refused.filter(|_| live.tx.slot == 5 && live.tx.refusals != app.radio.refusals_at_key) {
            app.radio.refusals_at_key = live.tx.refusals;
            app.rtcw.tx_hold = false;
            app.rtcw.keyer.abort_macro();
            app.show_toast(b"CW TX refused", super::transmit::short(r).as_bytes(), false);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, (self.page, self.picker));
        match self.page {
            PAGE_OPERATE if self.picker != PICK_NONE => self.draw_picker(app, lcd),
            PAGE_OPERATE => self.draw_operate(app, lcd, cx.live),
            PAGE_SETTINGS => self.draw_settings(app, lcd),
            _ => self.draw_memories(app, lcd),
        }
    }

    fn hints(self, app: &App) -> Hints {
        if self.page == PAGE_OPERATE && self.picker == PICK_HELP {
            return crate::hints!("BACK" "Close", "OK" "Close");
        }
        if self.page == PAGE_OPERATE && self.picker != PICK_NONE {
            return crate::hints!("^v" "Sel", "OK" "Set", "BACK" "Back");
        }
        match self.page {
            PAGE_SETTINGS => crate::hints!("^v" "Sel", "<>" "Chg", "BACK" "Back"),
            PAGE_MEMORIES | PAGE_MEMORIES_DIRECT => crate::hints!("OK" "Edit", "<>" "Preset", "*" "Play"),
            _ => match (app.rtcw.mem_keypad, app.rtcw.keyer.macro_active()) {
                (true, true) => crate::hints!("V/M" "Func", "MENU" "Edit", "*" "Abort"),
                (true, false) => crate::hints!("V/M" "Func", "MENU" "Edit", "*" "Prac"),
                (false, true) => crate::hints!("V/M" "Mem", "MENU" "Set", "*" "Abort"),
                (false, false) => crate::hints!("V/M" "Mem", "MENU" "Set", "*" "Prac"),
            },
        }
    }
}

impl RtcwScr {
    fn open_picker(mut self, app: &mut App, kind: u8) {
        self.picker = kind;
        self.sel = match kind {
            PICK_BAND => app.rtcw.vfo.band_idx,
            PICK_AGC => app.rtcw.agc as u8,
            PICK_WPM => app.rtcw.keyer.cfg.wpm,
            PICK_NR => app.rtcw.nr as u8,
            PICK_PITCH => ((app.rtcw.pitch_hz.saturating_sub(400)) / 50).min(10) as u8,
            PICK_POWER => app.rtcw.tx_power.min(2),
            _ => 0,
        };
        app.screen = Screen::Rtcw(self);
    }

    fn step_picker(&mut self, delta: i32) {
        match self.picker {
            PICK_BAND => self.sel = wrap(self.sel, delta, CW_BANDS.len() as u8),
            PICK_AGC | PICK_POWER => self.sel = wrap(self.sel, delta, 3),
            PICK_WPM => self.sel = (self.sel as i32 + delta).clamp(5, 45) as u8,
            PICK_NR => self.sel = wrap(self.sel, delta, 4),
            PICK_PITCH => self.sel = (self.sel as i32 + delta).clamp(0, 10) as u8,
            _ => {}
        }
    }

    #[inline(never)]
    fn select_band(app: &mut App, band_idx: u8) {
        app.rtcw.vfo.set_band(band_idx);
        app.rtcw.clear_skim();
        if !app.radio.ssb_patch && app.rtcw.vfo.tx_freq10 < 3_000_000 {
            app.show_toast(b"NO SSB PATCH", b"HF RX needs patch", false);
        }
    }

    #[inline(never)]
    fn apply_picker(mut self, app: &mut App) {
        let mut retune = false;
        match self.picker {
            PICK_BAND => {
                if self.sel != app.rtcw.vfo.band_idx {
                    Self::select_band(app, self.sel);
                    retune = true;
                }
            }
            PICK_AGC => {
                let next = match self.sel {
                    0 => CwAgc::Fast,
                    1 => CwAgc::Med,
                    _ => CwAgc::Slow,
                };
                if next != app.rtcw.agc {
                    app.rtcw.agc = next;
                    retune = true;
                }
            }
            PICK_WPM => {
                app.rtcw.keyer.cfg.wpm = self.sel.clamp(5, 45);
            }
            PICK_NR => {
                let next = match self.sel {
                    0 => CwNr::Off,
                    1 => CwNr::Low,
                    2 => CwNr::Med,
                    _ => CwNr::High,
                };
                if next != app.rtcw.nr {
                    app.rtcw.nr = next;
                    retune = true;
                }
            }
            PICK_PITCH => {
                let p = 400 + (self.sel.min(10) as u16) * 50;
                if p != app.rtcw.pitch_hz {
                    app.rtcw.pitch_hz = p;
                    retune = true;
                }
            }
            PICK_POWER => {
                app.rtcw.tx_power = self.sel.min(2);
            }
            _ => {}
        }
        if retune {
            app.rtcw_retune();
        }
        self.picker = PICK_NONE;
        self.sel = 0;
        app.screen = Screen::Rtcw(self);
    }

    #[inline(never)]
    fn key_picker(mut self, app: &mut App, key: Key) {
        if self.picker == PICK_HELP {
            self.picker = PICK_NONE;
            self.sel = 0;
            app.screen = Screen::Rtcw(self);
            return;
        }
        let numeric_dir = matches!(self.picker, PICK_WPM | PICK_PITCH);
        match key {
            Key::Exit => {
                self.picker = PICK_NONE;
                self.sel = 0;
                app.screen = Screen::Rtcw(self);
            }
            Key::Menu => {
                self.apply_picker(app);
            }
            Key::Side(_) => {}
            Key::Up | Key::Down | Key::Left | Key::Right => {
                let d = match key {
                    Key::Right => 1,
                    Key::Left => -1,
                    Key::Up => if numeric_dir { 1 } else { -1 },
                    _ => if numeric_dir { -1 } else { 1 },
                };
                self.step_picker(d);
                app.screen = Screen::Rtcw(self);
            }
            // Pressing another FUNC digit switches pickers; pressing the same digit confirms
            Key::Digit(d @ 1..=6) => {
                if d == self.picker {
                    self.apply_picker(app);
                } else {
                    self.open_picker(app, d);
                }
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn key_operate(mut self, app: &mut App, key: Key) {
        let mut retune = false;
        match key {
            Key::Exit => {
                app.back();
                return;
            }
            // Swallow PF1/PF2 so pocket CW paddles don't trigger global side-key shortcuts
            Key::Side(_) => {}
            Key::Menu => {
                if app.rtcw.mem_keypad {
                    // In CW Memory mode, MENU jumps straight to the CW Memories editor!
                    self.page = PAGE_MEMORIES_DIRECT;
                } else {
                    self.page = PAGE_SETTINGS;
                }
                self.sel = 0;
                self.picker = PICK_NONE;
                app.screen = Screen::Rtcw(self);
                return;
            }
            // V/M toggles keypad between FUNC (feature choosers) and CW Memories (1..=9)
            Key::VfoMem => {
                app.rtcw.mem_keypad = !app.rtcw.mem_keypad;
            }
            // Up / Down: adjust passband width (500 Hz .. 4.0 kHz)
            Key::Up | Key::Down => {
                let max = (CW_BW_HZ.len() - 1) as i32;
                let next = (app.rtcw.bw_idx as i32 + if key == Key::Up { 1 } else { -1 }).clamp(0, max) as u8;
                if next != app.rtcw.bw_idx {
                    app.rtcw.bw_idx = next;
                    retune = true;
                }
            }
            // Left / Right: shift passband (-600 .. +600 Hz, 50 Hz steps)
            Key::Left | Key::Right => {
                let next = (app.rtcw.shift_hz as i32 + if key == Key::Right { 50 } else { -50 }).clamp(-600, 600) as i16;
                if next != app.rtcw.shift_hz {
                    app.rtcw.shift_hz = next;
                    retune = true;
                }
            }
            Key::Star => {
                if app.rtcw.keyer.macro_active() {
                    app.rtcw.keyer.abort_macro();
                } else {
                    app.rtcw.keyer.cfg.practice = !app.rtcw.keyer.cfg.practice;
                }
            }
            Key::Hash => {
                app.rtcw.agc = app.rtcw.agc.next();
                retune = true;
            }
            // Key 0 cycles VFO tuning step in both keypad modes
            Key::Digit(0) => {
                app.rtcw.cycle_vfo_step();
            }
            // Keys 1..=9: CW memories in MEM mode, or quick feature choosers (1..=6), 7:Skim, 8:Spot, 9:QSY in FUNC mode
            Key::Digit(d @ 1..=9) => {
                if app.rtcw.mem_keypad {
                    self.trigger_macro(app, d);
                } else if d <= 6 {
                    self.open_picker(app, d);
                    return;
                } else if d == 7 {
                    app.rtcw.skim_on = !app.rtcw.skim_on;
                } else if d == 8 {
                    if let Some(hz) = app.rtcw.spot() {
                        let mut sub = Buf::<32>::new();
                        let _ = uwrite!(sub, "Shift {}{} Hz", if hz >= 0 { "+" } else { "" }, hz as i32);
                        app.show_toast(b"CW SPOT OK", sub.as_bytes(), false);
                        retune = true;
                    } else {
                        app.show_toast(b"CW SPOT", b"On pitch / no tone", false);
                    }
                } else if d == 9 {
                    if let Some((old_hz, delta_hz)) = app.rtcw.qsy_next_skim() {
                        let mut sub = Buf::<32>::new();
                        let _ = uwrite!(sub, "{} Hz ({}{} Hz)", old_hz as u32, if delta_hz >= 0 { "+" } else { "" }, delta_hz);
                        app.show_toast(b"SKIM QSY", sub.as_bytes(), false);
                        retune = true;
                    } else {
                        app.show_toast(b"SKIM QSY", b"No other station", false);
                    }
                }
            }
            _ => {}
        }
        if retune {
            app.rtcw_retune();
        }
        app.screen = Screen::Rtcw(self);
    }

    #[inline(never)]
    fn key_settings(mut self, app: &mut App, key: Key) {
        let mut retune = false;
        match key {
            Key::Exit => {
                self.page = PAGE_OPERATE;
                app.screen = Screen::Rtcw(self);
                return;
            }
            Key::Side(_) => {}
            Key::Up | Key::Down => self.sel = wrap(self.sel, if key == Key::Up { -1 } else { 1 }, 12),
            Key::Left | Key::Right | Key::Menu => {
                let dir: i32 = if key == Key::Left { -1 } else { 1 };
                match self.sel {
                    0 => {
                        let next = wrap(app.rtcw.vfo.band_idx, dir, CW_BANDS.len() as u8);
                        Self::select_band(app, next);
                        retune = true;
                    }
                    1 => {
                        let p = (app.rtcw.pitch_hz as i32 + dir * 50).clamp(400, 900) as u16;
                        if p != app.rtcw.pitch_hz {
                            app.rtcw.pitch_hz = p;
                            retune = true;
                        }
                    }
                    2 => {
                        app.rtcw.sidetone_vol = (app.rtcw.sidetone_vol as i32 + dir).clamp(0, 11) as u8;
                    }
                    3 => {
                        app.rtcw.agc = if dir < 0 { app.rtcw.agc.prev() } else { app.rtcw.agc.next() };
                        retune = true;
                    }
                    4 => {
                        app.rtcw.nr = if dir < 0 { app.rtcw.nr.prev() } else { app.rtcw.nr.next() };
                        retune = true;
                    }
                    5 => {
                        const M: [KeyerMode; 5] = [KeyerMode::IambicB, KeyerMode::IambicA, KeyerMode::Ultimatic, KeyerMode::Straight, KeyerMode::Bug];
                        app.rtcw.keyer.cfg.mode = M[wrap(app.rtcw.keyer.cfg.mode as u8, dir, 5) as usize];
                    }
                    6 => {
                        const P: [PaddleSource; 4] = [PaddleSource::Auto, PaddleSource::SideButtons, PaddleSource::AccPort, PaddleSource::Serial];
                        app.rtcw.paddle_src = P[wrap(app.rtcw.paddle_src as u8, dir, 4) as usize];
                    }
                    7 => {
                        app.rtcw.tx_power = (app.rtcw.tx_power as i32 + dir).clamp(0, 2) as u8;
                    }
                    8 => {
                        use crate::rtcw::CatPort;
                        const C: [CatPort; 3] = [CatPort::Off, CatPort::Usb, CatPort::Bt];
                        app.rtcw.cat_port = C[wrap(app.rtcw.cat_port as u8, dir, 3) as usize];
                    }
                    9 => {
                        app.rtcw.rf_atten = wrap(app.rtcw.rf_atten, dir, 7);
                    }
                    10 => {
                        app.rtcw.rx_dsp = wrap(app.rtcw.rx_dsp, dir, 4);
                    }
                    _ => {
                        if key != Key::Left {
                            self.page = PAGE_MEMORIES;
                            self.sel = 0;
                        }
                    }
                }
            }
            _ => {}
        }
        if retune {
            app.rtcw_retune();
        }
        app.screen = Screen::Rtcw(self);
    }

    #[inline(never)]
    fn key_memories(mut self, app: &mut App, key: Key, store: &impl ChannelStore) {
        match key {
            Key::Exit => {
                if self.page == PAGE_MEMORIES_DIRECT {
                    self.page = PAGE_OPERATE;
                    self.sel = 0;
                } else {
                    self.page = PAGE_SETTINGS;
                    self.sel = 11;
                }
                app.screen = Screen::Rtcw(self);
                return;
            }
            Key::VfoMem => {
                self.page = PAGE_SETTINGS;
                self.sel = 0;
                app.screen = Screen::Rtcw(self);
                return;
            }
            Key::Side(_) => {}
            Key::Up | Key::Down => self.sel = wrap(self.sel, if key == Key::Up { -1 } else { 1 }, 9),
            Key::Digit(d @ 1..=9) => self.sel = d - 1,
            Key::Left | Key::Right => {
                let s = self.sel as usize;
                app.rtcw.clear_custom_memory(s);
                app.rtcw.mem_preset[s] = wrap(app.rtcw.mem_preset[s], if key == Key::Left { -1 } else { 1 }, 3);
            }
            Key::Star => {
                if app.rtcw.keyer.macro_active() {
                    app.rtcw.keyer.abort_macro();
                } else {
                    self.trigger_macro(app, self.sel + 1);
                }
            }
            Key::Menu => {
                app.screen = Screen::Rtcw(self);
                super::text::open(app, super::text::TextFor::CwMemory(self.sel), store);
                return;
            }
            _ => {}
        }
        app.screen = Screen::Rtcw(self);
    }

    fn trigger_macro(self, app: &mut App, digit: u8) {
        let mut call = [0u8; 10];
        let mut clen = 0usize;
        for &b in app.settings().callsign.as_bytes() {
            if b == 0 || b == b' ' {
                break;
            }
            if clen < call.len() {
                call[clen] = b;
                clen += 1;
            }
        }
        let mut grid = [0u8; 4];
        let mut glen = 0usize;
        if let Some(h) = app.rad950d.as_deref() {
            let (g4, _) = h.profile.effective_grid(h.gps_grid);
            if g4 != *b"----" {
                grid = g4;
                glen = 4;
            }
        }
        app.rtcw.send_macro(digit, &call[..clen], &grid[..glen]);
    }

    #[inline(never)]
    fn draw_operate(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        let (rx_ready, tx_active, rssi, loading) = match live.mode {
            ModeLive::Rtcw { rx_ready, tx_active, rssi, loading } => (rx_ready, tx_active, rssi, loading),
            _ => (false, false, -127, 255),
        };
        let (band_idx, band, freq10, step_hz, wpm, pitch_hz, practice, bw_idx, bw_lbl, shift_hz, agc, nr, tx_power, mem_keypad, skim_on, skim_seq, tone_on, key_now, macro_on, wf_seq) = {
            let r = &app.rtcw;
            (
                r.vfo.band_idx,
                r.vfo.band(),
                r.vfo.tx_freq10,
                r.vfo.step_hz(),
                r.keyer.cfg.wpm,
                r.pitch_hz,
                r.keyer.cfg.practice,
                r.bw_idx,
                r.bw_label(),
                r.shift_hz,
                r.agc,
                r.nr,
                r.tx_power,
                r.mem_keypad,
                r.skim_on,
                r.skim_seq,
                r.meter.tone_on,
                r.rf_key_down || r.sidetone_on,
                r.keyer.macro_active(),
                r.wf_seq,
            )
        };

        // 1. Top status strip (`y = 24..44`): Band, AGC, live Atten/DSP badges, and RX/TX/PRAC/NOHF badge
        let no_hf = !app.radio.ssb_patch && freq10 < 3_000_000;
        let atten_db = app.rtcw.rf_atten_live.max(app.rtcw.rf_atten_db());
        let rx_dsp = app.rtcw.rx_dsp & 3;
        let tune_err_hz = app.rtcw.tune_err_hz;
        let hdr_h = ((band_idx as u32) & 0xF)
            | (((agc as u32) & 3) << 4)
            | (((nr as u32) & 3) << 6)
            | (((tx_power as u32) & 3) << 8)
            | ((practice as u32) << 10)
            | ((tx_active as u32) << 11)
            | ((key_now as u32) << 12)
            | ((no_hf as u32) << 13)
            | ((rx_dsp as u32) << 14)
            | (((atten_db as u32) & 0x3F) << 16)
            | ((loading as u32) << 24);
        if app.dirty(R_HDR, Mix::new().n(hdr_h).get()) {
            lcd.fill(0, TOP_Y, W, 20, CARD);
            let bacc = if band.tx_ok { GREEN } else { AMBER };
            let bw = draw_band_pill(lcd, 4, TOP_Y + 2, 16, band.name, bacc, BG);
            let pwr_lbl = nth_nul(b"1W\02.5W\05W", (tx_power as usize).min(2));
            let mut left = Buf::<32>::new();
            left.push(agc.label());
            if no_hf {
                left.push(b" NO-PATCH");
            } else if band.tx_ok {
                left.push(b" ");
                if nr != CwNr::Off {
                    left.push(b"NR:");
                    left.push(nr.label());
                } else {
                    left.push(pwr_lbl);
                }
            }
            if atten_db > 0 {
                let _ = uwrite!(left, " A{}", atten_db as u32);
            }
            if rx_dsp != 0 {
                left.push(nth_nul(b"\0 NCH\0 APF\0 N+A", rx_dsp as usize));
            }
            t12(lcd, 4 + bw + 5, TOP_Y + 14, left.as_bytes(), if no_hf { AMBER } else { TEXT }, CARD);
            let (badge, bbg): (&[u8], u16) = if loading <= 100 {
                (b"PATCH", AMBER)
            } else if tx_active {
                (if key_now { b"KEY" } else { b"TX" }, RED)
            } else if no_hf {
                (b"NOHF", AMBER)
            } else if practice {
                (b"PRAC", AMBER)
            } else if band.tx_ok {
                (b"TX+RX", GREEN)
            } else {
                (b"RX ONLY", AMBER)
            };
            draw_txrx_pill(lcd, TOP_Y + 2, 16, badge, bbg);
        }

        // 2. Frequency (left) + Zero-Beat Cue + RSSI (right, independently dirty-tracked so jitter never repaints freq)
        let y_freq = TOP_Y + 20;
        if app.dirty(R_FREQ, Mix::new().n(freq10).get()) {
            lcd.fill(0, y_freq, W - 114, 22, BG);
            draw_split_dial(lcd, 6, y_freq + 21, freq10, false);
        }
        let tune_h = ((tune_err_hz as u16) as u32) | ((tx_active as u32) << 16) | ((tone_on as u32) << 17);
        if app.dirty(R_TUNE, Mix::new().n(tune_h).get()) {
            lcd.fill(W - 114, y_freq, 50, 22, BG);
            if !tx_active && (tone_on || tune_err_hz != 0) {
                let mut tb = Buf::<32>::new();
                let col = if tune_err_hz.abs() <= 12 {
                    tb.push(b"=0Hz");
                    GREEN
                } else if tune_err_hz > 0 {
                    let _ = uwrite!(tb, "+{}>", tune_err_hz as i32);
                    AMBER
                } else {
                    let _ = uwrite!(tb, "<{}", tune_err_hz as i32);
                    AMBER
                };
                t12b(lcd, W - 112, y_freq + 16, tb.as_bytes(), col);
            }
        }
        let rssi_h = ((rssi as u16) as u32) | ((rx_ready as u32) << 16);
        if app.dirty(R_RSSI, Mix::new().n(rssi_h).get()) {
            lcd.fill(W - 64, y_freq, 64, 22, BG);
            if rx_ready && rssi > -127 {
                let mut rb = Buf::<32>::new();
                let _ = uwrite!(rb, "{}dBm", rssi as i32);
                t12b(lcd, W - 58, y_freq + 16, rb.as_bytes(), DIM);
            }
        }

        // 3. Compact Control Strip (`y = 66..88`, 22 px): Step, BW, Shift, WPM + V/M mode pill
        let strip_h = ((shift_hz as u16) as u32)
            | ((wpm as u32) << 16)
            | (((bw_idx as u32) & 7) << 22)
            | ((mem_keypad as u32) << 25);
        if app.dirty(R_STRIP, Mix::new().n(strip_h).n(step_hz as u32).get()) {
            let y = TOP_Y + 42;
            lcd.fill(0, y, W, 22, BG);
            let mut sub = Buf::<32>::new();
            let _ = uwrite!(sub, "{}Hz ", step_hz as u32);
            sub.push(bw_lbl);
            let _ = uwrite!(sub, " SH:{}{} {}W", if shift_hz >= 0 { "+" } else { "" }, shift_hz as i32, wpm as u32);
            t12b(lcd, 6, y + 15, sub.as_bytes(), TEXT);

            let (mb, mbg) = if mem_keypad { (b"MEM " as &[u8], BANNER_BG) } else { (b"FUNC" as &[u8], CYAN) };
            lcd.fill(W - 46, y + 2, 42, 16, mbg);
            t12(lcd, W - 41, y + 14, mb, BG, mbg);
        }

        // 4. FULL 0–3.0 kHz PANAFALL with PASSBAND vs STOPBAND COLORING (`y = 88..162`, 74 px)
        draw_panafall_shared(app, lcd, true, wf_seq, bw_idx, shift_hz, pitch_hz, tx_active, tone_on);

        // 5. Either 3-station horizontal CW Skimmer OR classic 2-line tuned RX CW text (`y = 162..200`, 38 px)
        if skim_on {
            let skim_h = Mix::new().n(1).n(skim_seq).n(pitch_hz as u32).get();
            if app.dirty(R_RX1, skim_h) {
                let y = TOP_Y + 138; // y = 162..200 (38 px, 3 rows x 12 px)
                let (order, count) = sorted_skim(&app.rtcw.skim);
                const SLOT_COLS: [u16; 3] = [CYAN, BANNER_BG, AMBER];
                lcd.fill(0, y, W, 38, BG);
                if count == 0 {
                    t12b(lcd, 14, y + 22, b"SKIM: listening (^/v BW)", DIM);
                } else {
                    for row in 0..count {
                        let s = &app.rtcw.skim[order[row]];
                        let ry = y + 11 + (row as i32) * 12;
                        let is_tuned = (s.freq_hz as i32 - pitch_hz as i32).abs() <= 75;
                        let tag_col = if is_tuned { GREEN } else { SLOT_COLS[row % 3] };
                        let txt_col = if is_tuned { GREEN } else { TEXT };
                        let mut fb = Buf::<32>::new();
                        let _ = uwrite!(fb, "{}{}", if s.freq_hz < 1000 { " " } else { "" }, s.freq_hz as u32);
                        t12b(lcd, 4, ry, fb.as_bytes(), tag_col);
                        lcd.fill(32, ry - 9, 1, 10, RULE);
                        t12b(lcd, 36, ry, s.text(), txt_col);
                    }
                }
            }
            let _ = app.dirty(R_RX2, 0);
        } else {
            let rx_len = app.rtcw.rx_len as usize;
            let (r1_h, r2_h) = {
                let sl = &app.rtcw.rx_buf[..rx_len];
                let (r1, r2) = if rx_len > 24 { (&sl[..rx_len - 24], &sl[rx_len - 24..]) } else { (sl, b"" as &[u8]) };
                (Mix::new().n(2).b(r1).get(), Mix::new().n(2).b(r2).get())
            };
            if app.dirty(R_RX1, r1_h) {
                let y = TOP_Y + 138;
                lcd.fill(0, y, W, 19, BG);
                t12b(lcd, 6, y + 14, b"RX:", GREEN);
                let sl = &app.rtcw.rx_buf[..rx_len];
                let rx1 = if rx_len > 24 { &sl[..rx_len - 24] } else { sl };
                let (s, c) = if !rx1.is_empty() { (rx1, TEXT) } else { (b"(listening...)" as &[u8], DIM) };
                t12b(lcd, 30, y + 14, s, c);
            }
            if app.dirty(R_RX2, r2_h) {
                let y = TOP_Y + 157;
                lcd.fill(0, y, W, 19, BG);
                if rx_len > 24 {
                    t12b(lcd, 30, y + 14, &app.rtcw.rx_buf[rx_len - 24..rx_len], TEXT);
                }
            }
        }

        // 6. Echoed TX CW bar (`y = 200..222`)
        let tx_len = app.rtcw.tx_len as usize;
        let tx_h = Mix::new().b(&app.rtcw.tx_buf[..tx_len]).n(macro_on as u32).n(band.tx_ok as u32).get();
        if app.dirty(R_TX, tx_h) {
            let y = TOP_Y + 176;
            lcd.fill(0, y, W, 22, CARD);
            let tx_slice = &app.rtcw.tx_buf[..tx_len];
            if !band.tx_ok && tx_slice.is_empty() {
                lcd.text4(6, y + 15, b"RX ONLY:", &UI_12B, AMBER, CARD);
                t12(lcd, 66, y + 15, b"160m-20m listen only", SUB, CARD);
            } else {
                t12(lcd, 6, y + 15, b"TX:", AMBER, CARD);
                let (s, c) = if !tx_slice.is_empty() { (tx_slice, TEXT) } else { (b"PF1/PF2 or Pogo port" as &[u8], DIM) };
                t12(lcd, 30, y + 15, s, c, CARD);
            }
        }

        // 7. Dynamic V/M Keypad Legend (`y = 224..294`, 70 px)
        let caller_len = app.rtcw.caller_len as usize;
        let kp_h = {
            let mut m = Mix::new().n(mem_keypad as u32).n(app.rtcw.mem_rev as u32).b(&app.rtcw.caller[..caller_len]);
            for &p in &app.rtcw.mem_preset {
                m = m.n(p as u32);
            }
            m.get()
        };
        if app.dirty(R_KEYPAD, kp_h) {
            let y = TOP_Y + 200; // y = 224..294
            lcd.fill(0, y, W, 70, BG);
            lcd.fill(0, y, W, 1, RULE);
            let caller_slice = &app.rtcw.caller[..caller_len];
            if mem_keypad {
                t12b(lcd, 6, y + 14, b"CW MEMORIES", BANNER_BG);
                t12b(lcd, W - 66, y + 14, b"V/M:Func", DIM);

                for row in 0..3u8 {
                    let mut line = Buf::<32>::new();
                    for col in 0..3u8 {
                        let d = row * 3 + col + 1;
                        if col > 0 {
                            line.push(b" ");
                        }
                        line.push(&[b'0' + d, b':']);
                        let mut tb = [0u8; 4];
                        let t = app.rtcw.memory_tag_into(d, &mut tb);
                        let bytes = if t == b"$C" {
                            if caller_slice.is_empty() { b"CALL" as &[u8] } else { caller_slice }
                        } else {
                            t
                        };
                        line.push(bytes);
                    }
                    if row == 2 {
                        line.push(b" 0:Stp");
                    }
                    t12b(lcd, 6, y + 31 + (row as i32) * 16, line.as_bytes(), TEXT);
                }
            } else {
                t12b(lcd, 6, y + 14, b"CONTROLS", CYAN);
                t12b(lcd, W - 62, y + 14, b"V/M:Mem", DIM);
                const CTRL: &[u8] = b"1:Band   2:AGC    3:WPM\04:NR     5:Pitch  6:Power\00:Stp 7:Skim 8:Spot 9:QSY";
                for row in 0..3usize {
                    t12b(lcd, 6, y + 31 + (row as i32) * 16, nth_nul(CTRL, row), if row == 2 { DIM } else { TEXT });
                }
            }
        }
    }

    /// Compact centered popup chooser for FUNC keys `1..=6` (Band, AGC, WPM, NR, Pitch, TX Power).
    #[inline(never)]
    fn draw_picker(self, app: &mut App, lcd: &mut impl Panel) {
        let is_tall = matches!(self.picker, PICK_BAND | PICK_HELP);
        let bx = if is_tall { 12 } else { 18 };
        let by = if is_tall { TOP_Y + 8 } else { TOP_Y + 34 };
        let bw = W - bx * 2;
        let bh = if is_tall { 256 } else { 188 };

        // Draw static modal frame, title, and unchanging help/hint lines once per open so turning
        // the knob never flashes the cyan border or wipes the modal background.
        if app.dirty(R_TOP, self.picker as u32) {
            lcd.fill(bx - 2, by - 2, bw + 4, bh + 4, CYAN);
            lcd.fill(bx, by, bw, bh, CARD);

            const PTITLES: &[u8] = b"SELECT\0SELECT CW BAND\0CW AGC SPEED\0CW SPEED (WPM)\0NOISE REDUCTION\0SIDETONE PITCH\0TX POWER\0CW QUICK KEYS";
            let title = nth_nul(PTITLES, (self.picker as usize).min(7));
            lcd.fill(bx, by, bw, 22, SLICE_BG);
            lcd.text4(bx + 10, by + 16, title, &UI_14, CYAN, SLICE_BG);

            if matches!(self.picker, PICK_WPM | PICK_PITCH) {
                let hint: &[u8] = if self.picker == PICK_WPM {
                    b"Knob / ^v / <> to adjust"
                } else {
                    b"400 - 900 Hz (50 Hz step)"
                };
                lcd.fill(bx + 24, by + 54, bw - 48, 36, BANNER_BG);
                t12(lcd, bx + 16, by + 142, hint, DIM, CARD);
                t12(lcd, bx + 16, by + 160, b"OK to apply, EXIT cancel", DIM, CARD);
            } else if self.picker == PICK_HELP {
                const HELP: &[u8] = b"Knob\0Tune VFO (0: step)\0V/M\0Flip FUNC / MEM 1-9\01-6\0Band/AGC/WPM/NR/Pitch\07/8/9\0Skim / Spot / QSY\0^v <>\0BW / passband shift\0*\0Practice / abort macro\0PF1/2\0Paddle dits & dahs";
                for i in 0..7usize {
                    let k = nth_nul(HELP, i * 2);
                    let d = nth_nul(HELP, i * 2 + 1);
                    let ry = by + 28 + (i as i32) * 26;
                    lcd.fill_r(bx + 6, ry, 44, 18, 3, BG);
                    lcd.text4_aligned(bx + 28, ry + 13, Align::Center, k, &UI_12B, TEXT, BG);
                    t12(lcd, bx + 54, ry + 13, w::fit(d, &UI_12, bw - 60), SUB, CARD);
                }
                lcd.text4(bx + 8, by + bh - 12, b"hiramfirmware.org/console", &UI_12B, GREEN, CARD);
            }
        }

        let h = Mix::new().n(self.picker as u32).n(self.sel as u32).get();
        if !app.dirty(R_SUB, h) {
            return;
        }
        match self.picker {
            PICK_BAND => {
                fn cw_band_item(i: usize) -> (&'static [u8], u32, bool, Option<bool>) {
                    let b = CW_BANDS[i];
                    (b.name, b.qrp_call_freq10, b.tx_ok, None)
                }
                draw_band_rows(lcd, bx, by, bw, self.sel as usize, CW_BANDS.len(), cw_band_item);
            }
            PICK_AGC | PICK_NR | PICK_POWER => {
                let (opts, n, y_off, step, rh, tx): (&'static [u8], usize, i32, i32, i32, i32) = match self.picker {
                    PICK_NR => (b"OFF  (0 dB)\0LOW  (6 dB)\0MED  (12 dB)\0HIGH (18 dB)", 4, 34, 34, 28, 16),
                    PICK_POWER => (b"LOW  (1 W)\0MID  (2.5 W)\0HIGH (5 W)", 3, 40, 40, 32, 18),
                    _ => (b"FAST\0MED\0SLOW", 3, 40, 40, 32, 18),
                };
                for i in 0..n {
                    let lbl = nth_nul(opts, i);
                    let y = by + y_off + (i as i32) * step;
                    let active = i == self.sel as usize;
                    let (bg, fg) = if active { (BANNER_BG, 0x0000u16) } else { (CARD, 0xFFFFu16) };
                    lcd.fill(bx + 8, y, bw - 16, rh, bg);
                    lcd.text4(bx + tx, y + rh / 2 + 5, lbl, &UI_14, fg, bg);
                }
            }
            PICK_WPM | PICK_PITCH => {
                let is_wpm = self.picker == PICK_WPM;
                let mut vb = Buf::<32>::new();
                let (num, den): (i32, i32) = if is_wpm {
                    let wpm = self.sel.clamp(5, 45);
                    let _ = uwrite!(vb, "{} WPM  ", wpm as u32);
                    ((wpm - 5) as i32, 40)
                } else {
                    let hz = 400 + (self.sel.min(10) as u16) * 50;
                    let _ = uwrite!(vb, "{} Hz", hz as u32);
                    (self.sel.min(10) as i32, 10)
                };
                lcd.text4(bx + 54, by + 77, vb.as_bytes(), &UI_14, 0x0000, BANNER_BG);
                let bar_w = bw - 32;
                let fill_w = (num * bar_w) / den;
                if fill_w > 0 {
                    lcd.fill(bx + 16, by + 108, fill_w, 12, CYAN);
                }
                if fill_w < bar_w {
                    lcd.fill(bx + 16 + fill_w, by + 108, bar_w - fill_w, 12, 0x2945);
                }
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn draw_settings(self, app: &mut App, lcd: &mut impl Panel) {
        let (band, pitch_hz, sidetone_vol, agc, nr, kmode, psrc, pwr, cat_port, rf_atten_db, rx_dsp_lbl) = {
            let r = &app.rtcw;
            (r.vfo.band(), r.pitch_hz, r.sidetone_vol, r.agc, r.nr, r.keyer.cfg.mode, r.paddle_src, r.tx_power, r.cat_port, r.rf_atten_db(), r.rx_dsp_label())
        };
        if app.dirty(R_TOP, 1) {
            lcd.fill(0, TOP_Y, W, 20, BG);
            redraw_box!(false, lcd, (0, TOP_Y, W, 20, BG), {
                lcd.text4(8, TOP_Y + 14, b"CW SETTINGS", &UI_14, CYAN, BG);
            });
        }

        const MODE_S: &[u8] = b"Iambic B\0Iambic A\0Ultimatic\0Straight\0Bug";
        const PAD_S: &[u8] = b"AUTO\0PF1/PF2\0Pogo Port\0USB";
        const PWR_S: &[u8] = b"LOW (1W)\0MID (2.5W)\0HIGH (5W)";
        const CAT_S: &[u8] = b"OFF\0USB TS480\0BT TS480";
        const LABELS: &[u8] = b"HF Band\0Sidetone Pitch\0Sidetone Vol\0CW AGC\0Noise Reduc\0Keyer Mode\0Paddle Src\0TX Power\0CAT Port\0RF Atten\0RX DSP\0Memories";

        for i in 0..12usize {
            let label = nth_nul(LABELS, i);
            let active = i == self.sel as usize;
            let mut vb = Buf::<32>::new();
            let sval: &[u8] = match i {
                0 => band.name,
                1 => {
                    let _ = uwrite!(vb, "{} Hz", pitch_hz as u32);
                    b""
                }
                2 => if sidetone_vol == 0 {
                    b"OFF"
                } else {
                    let _ = uwrite!(vb, "{} / 11", sidetone_vol as u32);
                    b""
                },
                3 => agc.label(),
                4 => nr.label(),
                5 => nth_nul(MODE_S, kmode as usize),
                6 => nth_nul(PAD_S, psrc as usize),
                7 => nth_nul(PWR_S, (pwr as usize).min(2)),
                8 => nth_nul(CAT_S, cat_port as usize),
                9 => if rf_atten_db == 0 {
                    b"AUTO"
                } else {
                    let _ = uwrite!(vb, "{} dB", rf_atten_db as u32);
                    b""
                },
                10 => rx_dsp_lbl,
                _ => b"1-9 >",
            };
            let vbytes = if sval.is_empty() { vb.as_bytes() } else { sval };
            let rh = Mix::new().n(active as u32).b(vbytes).get();
            if app.dirty(R_ROW + i, rh) {
                draw_settings_row(lcd, TOP_Y + 20 + (i as i32) * 20, 19, 132, active, label, vbytes);
            }
        }
    }

    #[inline(never)]
    fn draw_memories(self, app: &mut App, lcd: &mut impl Panel) {
        if app.dirty(R_TOP, 2) {
            lcd.fill(0, TOP_Y, W, 22, BG);
            redraw_box!(false, lcd, (0, TOP_Y, W, 22, BG), {
                lcd.text4(8, TOP_Y + 15, b"CW MEM (1-9) OK:Edit <>:Pre", &UI_12, CYAN, BG);
            });
        }
        let presets = app.rtcw.mem_preset;
        let rev = app.rtcw.mem_rev;
        for i in 0..9usize {
            let active = i == self.sel as usize;
            let p = presets[i];
            let custom = app.rtcw.memory_is_custom((i + 1) as u8);
            let rh = Mix::new().n(active as u32).n(p as u32).n(rev as u32).get();
            if app.dirty(R_ROW + i, rh) {
                let y = TOP_Y + 22 + (i as i32) * 27;
                let (bg, fg) = if active {
                    (BANNER_BG, BG)
                } else if custom {
                    (BG, CYAN)
                } else {
                    (BG, TEXT)
                };
                let mut line = Buf::<40>::new();
                let tmpl = app.rtcw.memory_template((i + 1) as u8);
                line.push(&[b'1' + i as u8, b':', b' ']);
                line.push(tmpl);
                lcd.fill(4, y, W - 8, 26, BG);
                redraw_box!(false, lcd, (4, y, W - 8, 26, BG), {
                    lcd.fill(4, y, W - 8, 25, bg);
                    if !active {
                        lcd.fill(4, y + 25, W - 8, 1, 0x2945);
                    }
                    lcd.text4(8, y + 17, line.as_bytes(), &UI_12, fg, bg);
                });
            }
        }
    }
}

/// Shared `0–3.0 kHz` vertical panafall (`216 × 72 px`, 24 × `125 Hz` bins) used by
/// both CW (`is_cw = true`) and SSB (`is_cw = false`) to avoid duplicating palettes and rendering.
pub(super) const TX_PALETTE: [u16; 16] = [
    0x1000, 0x2000, 0x3000, 0x4000, 0x5800, 0x7000, 0x8800, 0xA000,
    0xB800, 0xD000, 0xE820, 0xF880, 0xFA04, 0xFBA8, 0xFD8E, 0xFEF6,
];

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_panafall_shared(
    app: &mut App,
    lcd: &mut impl Panel,
    is_cw: bool,
    wf_seq: u32,
    bw_idx: u8,
    shift_hz: i16,
    pitch_hz: u16,
    tx_now: bool,
    tone_on: bool,
) {
    const PASS_PALETTE: [u16; 16] = [
        0x0002, 0x08E6, 0x098B, 0x0A6F, 0x1355, 0x1459, 0x1D5C, 0x269E,
        0x373A, 0x5F5A, 0x8775, 0xBF6C, 0xFF08, 0xFE42, 0xFC87, 0xFFDE,
    ];
    const STOP_PALETTE: [u16; 16] = [
        0x0842, 0x1083, 0x10A4, 0x18E5, 0x2126, 0x2967, 0x31A8, 0x39E9,
        0x422A, 0x4A6B, 0x52AC, 0x5AED, 0x632E, 0x6B6F, 0x73B0, 0x7BF1,
    ];

    let y0 = TOP_Y + if is_cw { 64 } else { 66 };
    const WF_X: i32 = 12;
    const BIN_W: usize = 9;
    const WF_W: usize = RTCW_WF_BINS * BIN_W; // 216 px
    const SPEC_H: i32 = 23;
    const AXIS_H: i32 = 12;
    const WATER_H: usize = RTCW_WF_ROWS; // 36 px
    let spec_y = y0 + 1;
    let axis_y = spec_y + SPEC_H;
    let water_y = axis_y + AXIS_H;
    let pitch_local = ((pitch_hz as i32 * WF_W as i32) / 3000).clamp(0, WF_W as i32 - 1);
    let pitch_col = if tx_now { RED } else if tone_on { GREEN } else { AMBER };

    let axis_h = Mix::new()
        .n(is_cw as u32)
        .n(pitch_hz as u32)
        .n(tx_now as u32)
        .n(tone_on as u32)
        .get();
    if app.dirty(R_AXIS, axis_h) {
        lcd.fill(0, y0, W, 1, RULE);
        lcd.fill(0, axis_y, W, AXIS_H, BG);
        redraw_box!(false, lcd, (0, axis_y, W, AXIS_H, BG), {
            t12b(lcd, WF_X, axis_y + 10, b"0", DIM);
            if is_cw {
                let mut pb = Buf::<32>::new();
                let _ = uwrite!(pb, "{}", pitch_hz as u32);
                t12b(lcd, (WF_X + pitch_local - 10).max(WF_X + 12), axis_y + 10, pb.as_bytes(), pitch_col);
                t12b(lcd, WF_X + 98, axis_y + 10, b"1.5k", DIM);
            } else {
                t12b(lcd, WF_X + 48, axis_y + 10, b"1.0k", DIM);
                t12b(lcd, WF_X + 124, axis_y + 10, b"2.0k", DIM);
            }
            t12b(lcd, WF_X + 188, axis_y + 10, b"3.0k", DIM);
        });
    }

    let pana_h = Mix::new()
        .n(wf_seq)
        .n(bw_idx as u32)
        .n(shift_hz as u32)
        .n(pitch_hz as u32)
        .n(tx_now as u32)
        .n(tone_on as u32)
        .get();
    if !app.dirty(R_PANA, pana_h) {
        return;
    }

    let mut in_pb = [false; RTCW_WF_BINS];
    let mut first_in: i32 = -1;
    let mut last_in: i32 = -1;
    let mut spec_lvls = [0u8; RTCW_WF_BINS];
    let newest_tx = app.rtcw.wf_is_tx(0) || (!is_cw && tx_now);
    for b in 0..RTCW_WF_BINS {
        in_pb[b] = if is_cw {
            app.rtcw.bin_in_passband(b)
        } else {
            app.rtssb.bin_in_passband(b)
        };
        if in_pb[b] {
            if first_in < 0 {
                first_in = b as i32;
            }
            last_in = b as i32;
        }
        spec_lvls[b] = app.rtcw.wf_level(0, b);
    }

    // Flicker-free column-by-column spectrum bars (avoids Band closure thunk while painting every pixel once).
    for b in 0..RTCW_WF_BINS {
        let lvl = spec_lvls[b] as usize;
        let bar_h = ((lvl as i32 * (SPEC_H - 2)) / 15).max(1);
        let top_h = SPEC_H - bar_h;
        let bx = WF_X + (b * BIN_W) as i32;
        let bg = if in_pb[b] { SLICE_BG } else { 0x0002 };
        let col = if newest_tx {
            TX_PALETTE[lvl & 15]
        } else if in_pb[b] {
            PASS_PALETTE[lvl & 15]
        } else {
            STOP_PALETTE[lvl & 15]
        };
        lcd.fill(bx, spec_y, 1, SPEC_H, bg);
        if top_h > 0 {
            lcd.fill(bx + 1, spec_y, (BIN_W - 2) as i32, top_h, bg);
        }
        lcd.fill(bx + 1, spec_y + top_h, (BIN_W - 2) as i32, bar_h, col);
        lcd.fill(bx + BIN_W as i32 - 1, spec_y, 1, SPEC_H, bg);
    }
    if first_in >= 0 {
        let sl = first_in * BIN_W as i32;
        let sw = (last_in - first_in + 1) * BIN_W as i32;
        lcd.fill(WF_X + sl, spec_y, 1, SPEC_H, CYAN);
        lcd.fill(WF_X + sl + sw - 1, spec_y, 1, SPEC_H, CYAN);
    }
    if is_cw {
        lcd.fill(WF_X + pitch_local, spec_y, 1, SPEC_H, pitch_col);
        if app.rtcw.skim_on {
            const SLOT_COLS: [u16; 3] = [CYAN, BANNER_BG, AMBER];
            let (order, n_sk) = sorted_skim(&app.rtcw.skim);
            for row in 0..n_sk {
                let f = app.rtcw.skim[order[row]].freq_hz;
                let mx = ((f as i32 * WF_W as i32) / 3000).clamp(1, WF_W as i32 - 2);
                let is_tuned = (f as i32 - pitch_hz as i32).abs() <= 75;
                let mc = if is_tuned { GREEN } else { SLOT_COLS[row % 3] };
                lcd.fill(WF_X + mx - 1, spec_y, 3, 3, mc);
            }
        }
    }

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

/// Shared scrollable band picker list used by CW (`PICK_BAND`) and SSB (`draw_band_pick`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_band_rows(
    lcd: &mut impl Panel,
    bx: i32,
    by: i32,
    bw: i32,
    sel: usize,
    total: usize,
    item: fn(usize) -> (&'static [u8], u32, bool, Option<bool>),
) {
    const VIS: usize = 10;
    let start = sel.saturating_sub(VIS - 1);
    for (row, i) in (start..(start + VIS).min(total)).enumerate() {
        let (name, freq10, tx_ok, lsb_opt) = item(i);
        let y = by + 26 + (row as i32) * 22;
        let active = i == sel;
        let (bg, fg, tag_fg) = if active {
            (BANNER_BG, 0x0000u16, 0x0000u16)
        } else {
            (CARD, 0xFFFFu16, if tx_ok { GREEN } else { AMBER })
        };
        if row > 0 && tx_ok && !item(i - 1).2 {
            lcd.fill(bx + 6, y - 1, bw - 12, 1, GREEN);
        }
        lcd.fill(bx + 6, y, bw - 12, 20, bg);
        let mhz = freq10 / 100_000;
        let khz = (freq10 % 100_000) / 100;
        let mut line = Buf::<32>::new();
        line.set(name);
        let _ = uwrite!(line, " {}.", mhz);
        line.push(&[
            b'0' + ((khz / 100) % 10) as u8,
            b'0' + ((khz / 10) % 10) as u8,
            b'0' + (khz % 10) as u8,
        ]);
        if let Some(is_lsb) = lsb_opt {
            line.push(if is_lsb { b" LSB" } else { b" USB" });
        }
        lcd.text4(bx + 12, y + 14, line.as_bytes(), &UI_12, fg, bg);
        let mode_tag: &[u8] = if tx_ok { b"TX+RX" } else { b"RX ONLY" };
        let tw = text4_width(mode_tag, &UI_12B);
        lcd.text4(bx + bw - 10 - tw, y + 14, mode_tag, &UI_12B, tag_fg, bg);
    }
}

/// Shared settings row used by CW and SSB settings screens.
#[inline(never)]
pub(super) fn draw_settings_row(
    lcd: &mut impl Panel,
    y: i32,
    row_h: i32,
    val_x: i32,
    active: bool,
    label: &[u8],
    vbytes: &[u8],
) {
    let (bg, fg, vfg) = if active { (BANNER_BG, BG, BG) } else { (BG, TEXT, BANNER_BG) };
    lcd.fill(4, y, W - 8, row_h, BG);
    lcd.fill(4, y, W - 8, row_h - 1, bg);
    if !active {
        lcd.fill(4, y + row_h - 1, W - 8, 1, 0x2945);
    }
    let ty = y + row_h - 5;
    lcd.text4(10, ty, label, &UI_12, fg, bg);
    lcd.text4(val_x, ty, vbytes, &UI_12, vfg, bg);
}

#[inline(never)]
fn sorted_skim(skim: &[crate::rtcw::SkimSlot; SKIM_SLOTS]) -> ([usize; SKIM_SLOTS], usize) {
    let mut order = [0usize; SKIM_SLOTS];
    let mut count = 0usize;
    for (i, s) in skim.iter().enumerate() {
        if s.len > 0 {
            order[count] = i;
            count += 1;
        }
    }
    for a in 0..count {
        for b in (a + 1)..count {
            if skim[order[b]].freq_hz < skim[order[a]].freq_hz {
                order.swap(a, b);
            }
        }
    }
    (order, count)
}

#[inline(never)]
fn wrap(v: u8, d: i32, n: u8) -> u8 {
    (v as i32 + d).rem_euclid(n as i32) as u8
}

#[inline(never)]
pub(crate) fn nth_nul(mut s: &'static [u8], mut n: usize) -> &'static [u8] {
    while n > 0 {
        match s.iter().position(|&b| b == 0) {
            Some(p) => s = &s[p + 1..],
            None => return b"",
        }
        n -= 1;
    }
    match s.iter().position(|&b| b == 0) {
        Some(p) => &s[..p],
        None => s,
    }
}
