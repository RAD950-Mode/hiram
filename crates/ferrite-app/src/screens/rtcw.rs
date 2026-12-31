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

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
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
        match (self.page, self.picker) {
            (PAGE_SETTINGS, _) => b.set(b"CW SET"),
            (PAGE_MEMORIES | PAGE_MEMORIES_DIRECT, _) => b.set(b"CW MEM"),
            (_, PICK_BAND) => b.set(b"CW BAND"),
            (_, PICK_AGC) => b.set(b"CW AGC"),
            (_, PICK_WPM) => b.set(b"CW SPEED"),
            (_, PICK_NR) => b.set(b"CW NR"),
            (_, PICK_PITCH) => b.set(b"CW PITCH"),
            (_, PICK_POWER) => b.set(b"CW POWER"),
            (_, PICK_HELP) => b.set(b"CW KEYS"),
            _ => b.set(b"CW"),
        }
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
            self.sel = (self.sel as i32 + delta).rem_euclid(12) as u8;
            app.screen = Screen::Rtcw(self);
            return;
        }
        if matches!(self.page, PAGE_MEMORIES | PAGE_MEMORIES_DIRECT) {
            self.sel = (self.sel as i32 + delta).rem_euclid(9) as u8;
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
            PICK_BAND => self.sel = (self.sel as i32 + delta).rem_euclid(CW_BANDS.len() as i32) as u8,
            PICK_AGC => self.sel = (self.sel as i32 + delta).rem_euclid(3) as u8,
            PICK_WPM => self.sel = (self.sel as i32 + delta).clamp(5, 45) as u8,
            PICK_NR => self.sel = (self.sel as i32 + delta).rem_euclid(4) as u8,
            PICK_PITCH => self.sel = (self.sel as i32 + delta).clamp(0, 10) as u8,
            PICK_POWER => self.sel = (self.sel as i32 + delta).rem_euclid(3) as u8,
            _ => {}
        }
    }

    fn apply_picker(mut self, app: &mut App) {
        let mut retune = false;
        match self.picker {
            PICK_BAND => {
                if self.sel != app.rtcw.vfo.band_idx {
                    app.rtcw.vfo.set_band(self.sel);
                    app.rtcw.clear_skim();
                    if !app.radio.ssb_patch && app.rtcw.vfo.tx_freq10 < 3_000_000 {
                        app.show_toast(b"NO SSB PATCH", b"HF RX needs patch", false);
                    }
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
            Key::Up => {
                self.step_picker(if numeric_dir { 1 } else { -1 });
                app.screen = Screen::Rtcw(self);
            }
            Key::Down => {
                self.step_picker(if numeric_dir { -1 } else { 1 });
                app.screen = Screen::Rtcw(self);
            }
            Key::Right => {
                self.step_picker(1);
                app.screen = Screen::Rtcw(self);
            }
            Key::Left => {
                self.step_picker(-1);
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
            Key::Up => {
                let max = (CW_BW_HZ.len() - 1) as u8;
                if app.rtcw.bw_idx < max {
                    app.rtcw.bw_idx += 1;
                    retune = true;
                }
            }
            Key::Down => {
                if app.rtcw.bw_idx > 0 {
                    app.rtcw.bw_idx -= 1;
                    retune = true;
                }
            }
            // Left / Right: shift passband (-600 .. +600 Hz, 50 Hz steps)
            Key::Left => {
                let next = (app.rtcw.shift_hz as i32 - 50).clamp(-600, 600) as i16;
                if next != app.rtcw.shift_hz {
                    app.rtcw.shift_hz = next;
                    retune = true;
                }
            }
            Key::Right => {
                let next = (app.rtcw.shift_hz as i32 + 50).clamp(-600, 600) as i16;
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
                        if hz >= 0 {
                            let _ = uwrite!(sub, "Shift +{} Hz", hz);
                        } else {
                            let _ = uwrite!(sub, "Shift {} Hz", hz);
                        }
                        app.show_toast(b"CW SPOT OK", sub.as_bytes(), false);
                        retune = true;
                    } else {
                        app.show_toast(b"CW SPOT", b"On pitch / no tone", false);
                    }
                } else if d == 9 {
                    if let Some((old_hz, delta_hz)) = app.rtcw.qsy_next_skim() {
                        let mut sub = Buf::<24>::new();
                        if delta_hz >= 0 {
                            let _ = uwrite!(sub, "{} Hz (+{} Hz)", old_hz, delta_hz);
                        } else {
                            let _ = uwrite!(sub, "{} Hz ({} Hz)", old_hz, delta_hz);
                        }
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

    fn key_settings(mut self, app: &mut App, key: Key) {
        let mut retune = false;
        match key {
            Key::Exit => {
                self.page = PAGE_OPERATE;
                app.screen = Screen::Rtcw(self);
                return;
            }
            Key::Side(_) => {}
            Key::Up => self.sel = (self.sel + 11) % 12,
            Key::Down => self.sel = (self.sel + 1) % 12,
            Key::Left | Key::Right | Key::Menu => {
                let dir: i32 = if key == Key::Left { -1 } else { 1 };
                match self.sel {
                    0 => {
                        let n = CW_BANDS.len() as i32;
                        let next = (app.rtcw.vfo.band_idx as i32 + dir).rem_euclid(n) as u8;
                        app.rtcw.vfo.set_band(next);
                        app.rtcw.clear_skim();
                        if !app.radio.ssb_patch && app.rtcw.vfo.tx_freq10 < 3_000_000 {
                            app.show_toast(b"NO SSB PATCH", b"HF RX needs patch", false);
                        }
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
                        app.rtcw.keyer.cfg.mode = match (app.rtcw.keyer.cfg.mode, dir > 0) {
                            (KeyerMode::IambicB, true) => KeyerMode::IambicA,
                            (KeyerMode::IambicA, true) => KeyerMode::Ultimatic,
                            (KeyerMode::Ultimatic, true) => KeyerMode::Straight,
                            (KeyerMode::Straight, true) => KeyerMode::Bug,
                            (KeyerMode::Bug, true) => KeyerMode::IambicB,
                            (KeyerMode::IambicB, false) => KeyerMode::Bug,
                            (KeyerMode::IambicA, false) => KeyerMode::IambicB,
                            (KeyerMode::Ultimatic, false) => KeyerMode::IambicA,
                            (KeyerMode::Straight, false) => KeyerMode::Ultimatic,
                            (KeyerMode::Bug, false) => KeyerMode::Straight,
                        };
                    }
                    6 => {
                        app.rtcw.paddle_src = match app.rtcw.paddle_src {
                            PaddleSource::Auto => PaddleSource::SideButtons,
                            PaddleSource::SideButtons => PaddleSource::AccPort,
                            PaddleSource::AccPort => PaddleSource::Serial,
                            PaddleSource::Serial => PaddleSource::Auto,
                        };
                    }
                    7 => {
                        app.rtcw.tx_power = (app.rtcw.tx_power as i32 + dir).clamp(0, 2) as u8;
                    }
                    8 => {
                        use crate::rtcw::CatPort;
                        app.rtcw.cat_port = match (app.rtcw.cat_port, dir > 0) {
                            (CatPort::Off, true) => CatPort::Usb,
                            (CatPort::Usb, true) => CatPort::Bt,
                            (CatPort::Bt, true) => CatPort::Off,
                            (CatPort::Off, false) => CatPort::Bt,
                            (CatPort::Bt, false) => CatPort::Usb,
                            (CatPort::Usb, false) => CatPort::Off,
                        };
                    }
                    9 => {
                        app.rtcw.rf_atten = (app.rtcw.rf_atten as i32 + dir).rem_euclid(7) as u8;
                    }
                    10 => {
                        app.rtcw.rx_dsp = (app.rtcw.rx_dsp as i32 + dir).rem_euclid(4) as u8;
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
            Key::Up => self.sel = (self.sel + 8) % 9,
            Key::Down => self.sel = (self.sel + 1) % 9,
            Key::Digit(d @ 1..=9) => self.sel = d - 1,
            Key::Left => {
                let s = self.sel as usize;
                app.rtcw.clear_custom_memory(s);
                app.rtcw.mem_preset[s] = (app.rtcw.mem_preset[s] + 2) % 3;
            }
            Key::Right => {
                let s = self.sel as usize;
                app.rtcw.clear_custom_memory(s);
                app.rtcw.mem_preset[s] = (app.rtcw.mem_preset[s] + 1) % 3;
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
        let (
            band_idx,
            band,
            freq10,
            step_hz,
            wpm,
            pitch_hz,
            practice,
            bw_idx,
            bw_lbl,
            shift_hz,
            agc,
            nr,
            tx_power,
            mem_keypad,
            mem_preset,
            skim_on,
            skim_seq,
            meter,
            key_now,
            rx_buf,
            rx_len,
            caller_buf,
            caller_len,
            tx_buf,
            tx_len,
            macro_on,
            wf_seq,
        ) = {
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
                r.mem_preset,
                r.skim_on,
                r.skim_seq,
                r.meter,
                r.rf_key_down || r.sidetone_on,
                r.rx_buf,
                r.rx_len as usize,
                r.caller,
                r.caller_len as usize,
                r.tx_buf,
                r.tx_len as usize,
                r.keyer.macro_active(),
                r.wf_seq,
            )
        };

        // 1. Top status strip (`y = 24..44`): Band, AGC, live Atten/DSP badges, and RX/TX/PRAC/NOHF badge
        let no_hf = !app.radio.ssb_patch && freq10 < 3_000_000;
        let atten_db = app.rtcw.rf_atten_live.max(app.rtcw.rf_atten_db());
        let rx_dsp = app.rtcw.rx_dsp & 3;
        let tune_err_hz = app.rtcw.tune_err_hz;
        let hdr_h = Mix::new()
            .n(band_idx as u32)
            .n(agc as u32)
            .n(nr as u32)
            .n(tx_power as u32)
            .n(practice as u32)
            .n(tx_active as u32)
            .n(key_now as u32)
            .n(loading as u32)
            .n(no_hf as u32)
            .n(atten_db as u32)
            .n(rx_dsp as u32)
            .get();
        if app.dirty(R_HDR, hdr_h) {
            redraw_box!(true, lcd, (0, TOP_Y, W, 20, CARD), {
                let pwr_lbl = match tx_power {
                    0 => "1W",
                    1 => "2.5W",
                    _ => "5W",
                };
                let mut left = Buf::<40>::new();
                let _ = uwrite!(
                    left,
                    "{} {}",
                    core::str::from_utf8(band.name).unwrap_or("HF"),
                    core::str::from_utf8(agc.label()).unwrap_or("FAST")
                );
                if no_hf {
                    let _ = uwrite!(left, " NO-PATCH");
                } else if !band.tx_ok {
                    let _ = uwrite!(left, " RX");
                } else if nr != CwNr::Off {
                    let _ = uwrite!(left, " NR:{}", core::str::from_utf8(nr.label()).unwrap_or(""));
                } else {
                    let _ = uwrite!(left, " {}", pwr_lbl);
                }
                if atten_db > 0 {
                    let _ = uwrite!(left, " A{}", atten_db);
                }
                match rx_dsp {
                    1 => { let _ = uwrite!(left, " NCH"); }
                    2 => { let _ = uwrite!(left, " APF"); }
                    3 => { let _ = uwrite!(left, " N+A"); }
                    _ => {}
                }
                lcd.text4(6, TOP_Y + 14, left.as_bytes(), &UI_12, if no_hf { AMBER } else { TEXT }, CARD);
                let (badge, bfg, bbg): (&[u8], u16, u16) = if loading <= 100 {
                    (b"PATCH", BG, AMBER)
                } else if tx_active {
                    (if key_now { b"KEY" } else { b"TX " }, BG, RED)
                } else if no_hf {
                    (b"NOHF", BG, AMBER)
                } else if practice {
                    (b"PRAC", BG, AMBER)
                } else {
                    (b"RX ", BG, GREEN)
                };
                lcd.fill(W - 44, TOP_Y + 2, 40, 16, bbg);
                lcd.text4(W - 38, TOP_Y + 14, badge, &UI_12, bfg, bbg);
            });
        }

        // 2. Frequency (left) + Zero-Beat Cue + RSSI (right, independently dirty-tracked so jitter never repaints freq)
        let y_freq = TOP_Y + 20;
        let freq_h = Mix::new().n(freq10).get();
        if app.dirty(R_FREQ, freq_h) {
            redraw_box!(true, lcd, (0, y_freq, W - 114, 22, BG), {
                let mhz = freq10 / 100_000;
                let khz = (freq10 % 100_000) / 100;
                let hz10 = freq10 % 100;
                let mut fb = Buf::<24>::new();
                let _ = uwrite!(fb, "{}.", mhz);
                if khz < 100 {
                    let _ = uwrite!(fb, "0");
                }
                if khz < 10 {
                    let _ = uwrite!(fb, "0");
                }
                let _ = uwrite!(fb, "{}.", khz);
                if hz10 < 10 {
                    let _ = uwrite!(fb, "0");
                }
                let _ = uwrite!(fb, "{} MHz", hz10);
                lcd.text4(6, y_freq + 17, fb.as_bytes(), &UI_14, TEXT, BG);
            });
        }
        let tune_h = Mix::new()
            .n(tx_active as u32)
            .n(meter.tone_on as u32)
            .n(tune_err_hz as u32)
            .get();
        if app.dirty(R_TUNE, tune_h) {
            redraw_box!(true, lcd, (W - 114, y_freq, 50, 22, BG), {
                if !tx_active && (meter.tone_on || tune_err_hz != 0) {
                    let mut tb = Buf::<32>::new();
                    let col = if tune_err_hz.abs() <= 12 {
                        let _ = uwrite!(tb, "=0Hz");
                        GREEN
                    } else if tune_err_hz > 0 {
                        let _ = uwrite!(tb, "+{}>", tune_err_hz);
                        AMBER
                    } else {
                        let _ = uwrite!(tb, "<{}", tune_err_hz);
                        AMBER
                    };
                    lcd.text4(W - 112, y_freq + 16, tb.as_bytes(), &UI_12, col, BG);
                }
            });
        }
        let rssi_h = Mix::new().n(rx_ready as u32).n(rssi as u32).get();
        if app.dirty(R_RSSI, rssi_h) {
            redraw_box!(true, lcd, (W - 64, y_freq, 64, 22, BG), {
                if rx_ready && rssi > -127 {
                    let mut rb = Buf::<12>::new();
                    let _ = uwrite!(rb, "{}dBm", rssi);
                    lcd.text4(W - 58, y_freq + 16, rb.as_bytes(), &UI_12, DIM, BG);
                }
            });
        }

        // 3. Compact Control Strip (`y = 66..88`, 22 px): Step, BW, Shift, WPM + V/M mode pill
        let strip_h = Mix::new()
            .n(step_hz as u32)
            .n(bw_idx as u32)
            .n(shift_hz as u32)
            .n(wpm as u32)
            .n(mem_keypad as u32)
            .get();
        if app.dirty(R_STRIP, strip_h) {
            let y = TOP_Y + 42;
            redraw_box!(true, lcd, (0, y, W, 22, BG), {
                let mut sub = Buf::<40>::new();
                let _ = uwrite!(
                    sub,
                    "{}Hz {} SH:",
                    step_hz,
                    core::str::from_utf8(bw_lbl).unwrap_or("500")
                );
                if shift_hz >= 0 {
                    let _ = uwrite!(sub, "+{}", shift_hz);
                } else {
                    let _ = uwrite!(sub, "-{}", shift_hz.unsigned_abs());
                }
                let _ = uwrite!(sub, " {}W", wpm);
                lcd.text4(6, y + 15, sub.as_bytes(), &UI_12, TEXT, BG);

                let (mb, mbg) = if mem_keypad { (b"MEM " as &[u8], BANNER_BG) } else { (b"FUNC" as &[u8], CYAN) };
                lcd.fill(W - 46, y + 2, 42, 16, mbg);
                lcd.text4(W - 41, y + 14, mb, &UI_12, BG, mbg);
            });
        }

        // 4. FULL 0–3.0 kHz PANAFALL with PASSBAND vs STOPBAND COLORING (`y = 88..162`, 74 px)
        self.draw_panafall(app, lcd, wf_seq, bw_idx, shift_hz, pitch_hz, tx_active, meter.tone_on);

        // 5. Either 3-station horizontal CW Skimmer OR classic 2-line tuned RX CW text (`y = 162..200`, 38 px)
        if skim_on {
            let skim_h = Mix::new().n(1).n(skim_seq).n(pitch_hz as u32).get();
            if app.dirty(R_RX1, skim_h) {
                let y = TOP_Y + 138; // y = 162..200 (38 px, 3 rows x 12 px)
                let skim_copy = app.rtcw.skim;
                // Collect active slots sorted by audio frequency ascending (matches left->right on panafall)
                let mut order = [0usize; SKIM_SLOTS];
                let mut count = 0usize;
                for (i, s) in skim_copy.iter().enumerate() {
                    if s.len > 0 {
                        order[count] = i;
                        count += 1;
                    }
                }
                for a in 0..count {
                    for b in (a + 1)..count {
                        if skim_copy[order[b]].freq_hz < skim_copy[order[a]].freq_hz {
                            order.swap(a, b);
                        }
                    }
                }
                const SLOT_COLS: [u16; 3] = [CYAN, BANNER_BG, AMBER];
                redraw_box!(true, lcd, (0, y, W, 38, BG), {
                    if count == 0 {
                        lcd.text4(14, y + 22, b"SKIM: listening (^/v BW)", &UI_12, DIM, BG);
                    } else {
                        for row in 0..count {
                            let s = &skim_copy[order[row]];
                            let ry = y + 11 + (row as i32) * 12;
                            let is_tuned = (s.freq_hz as i32 - pitch_hz as i32).abs() <= 75;
                            let tag_col = if is_tuned { GREEN } else { SLOT_COLS[row % 3] };
                            let txt_col = if is_tuned { GREEN } else { TEXT };
                            let mut fb = Buf::<32>::new();
                            if s.freq_hz < 1000 {
                                let _ = uwrite!(fb, " {}", s.freq_hz);
                            } else {
                                let _ = uwrite!(fb, "{}", s.freq_hz);
                            }
                            lcd.text4(4, ry, fb.as_bytes(), &UI_12, tag_col, BG);
                            lcd.fill(32, ry - 9, 1, 10, RULE);
                            lcd.text4(36, ry, s.text(), &UI_12, txt_col, BG);
                        }
                    }
                });
            }
            let _ = app.dirty(R_RX2, 0);
        } else {
            let rx_slice = &rx_buf[..rx_len];
            let rx1 = if rx_len > 24 { &rx_slice[..rx_len - 24] } else { rx_slice };
            let rx2 = if rx_len > 24 { &rx_slice[rx_len - 24..] } else { b"" as &[u8] };
            let rx1_h = Mix::new().n(2).b(rx1).get();
            if app.dirty(R_RX1, rx1_h) {
                let y = TOP_Y + 138;
                redraw_box!(true, lcd, (0, y, W, 19, BG), {
                    lcd.text4(6, y + 14, b"RX:", &UI_12, GREEN, BG);
                    if !rx1.is_empty() {
                        lcd.text4(30, y + 14, rx1, &UI_12, TEXT, BG);
                    } else {
                        lcd.text4(30, y + 14, b"(listening...)", &UI_12, DIM, BG);
                    }
                });
            }
            let rx2_h = Mix::new().n(2).b(rx2).get();
            if app.dirty(R_RX2, rx2_h) {
                let y = TOP_Y + 157;
                redraw_box!(true, lcd, (0, y, W, 19, BG), {
                    if !rx2.is_empty() {
                        lcd.text4(30, y + 14, rx2, &UI_12, TEXT, BG);
                    }
                });
            }
        }

        // 6. Echoed TX CW bar (`y = 200..222`)
        let tx_slice = &tx_buf[..tx_len];
        let tx_h = Mix::new().b(tx_slice).n(macro_on as u32).get();
        if app.dirty(R_TX, tx_h) {
            let y = TOP_Y + 176;
            redraw_box!(true, lcd, (0, y, W, 22, CARD), {
                lcd.text4(6, y + 15, b"TX:", &UI_12, AMBER, CARD);
                if !tx_slice.is_empty() {
                    lcd.text4(30, y + 15, tx_slice, &UI_12, TEXT, CARD);
                } else {
                    lcd.text4(30, y + 15, b"PF1/PF2 or Pogo port", &UI_12, DIM, CARD);
                }
            });
        }

        // 7. Dynamic V/M Keypad Legend (`y = 224..294`, 70 px)
        let caller_slice = &caller_buf[..caller_len];
        let mut kp_mix = Mix::new().n(mem_keypad as u32).n(app.rtcw.mem_rev as u32).b(caller_slice);
        for &p in &mem_preset {
            kp_mix = kp_mix.n(p as u32);
        }
        if app.dirty(R_KEYPAD, kp_mix.get()) {
            let y = TOP_Y + 200; // y = 224..294
            redraw_box!(true, lcd, (0, y, W, 70, BG), {
                lcd.fill(0, y, W, 1, RULE);
                if mem_keypad {
                    lcd.text4(6, y + 14, b"CW MEMORIES", &UI_12, BANNER_BG, BG);
                    lcd.text4(W - 66, y + 14, b"V/M:Func", &UI_12, DIM, BG);

                    let write_tag = |out: &mut Buf<40>, d: u8| {
                        let mut tb = [0u8; 4];
                        let t = app.rtcw.memory_tag_into(d, &mut tb);
                        let s = if t == b"$C" {
                            if caller_slice.is_empty() {
                                "CALL"
                            } else {
                                core::str::from_utf8(caller_slice).unwrap_or("CALL")
                            }
                        } else {
                            core::str::from_utf8(t).unwrap_or("?")
                        };
                        let _ = uwrite!(out, "{}:{}", d, s);
                    };
                    let mut l1 = Buf::<40>::new();
                    write_tag(&mut l1, 1);
                    let _ = uwrite!(l1, " ");
                    write_tag(&mut l1, 2);
                    let _ = uwrite!(l1, " ");
                    write_tag(&mut l1, 3);
                    lcd.text4(6, y + 31, l1.as_bytes(), &UI_12, TEXT, BG);

                    let mut l2 = Buf::<40>::new();
                    write_tag(&mut l2, 4);
                    let _ = uwrite!(l2, " ");
                    write_tag(&mut l2, 5);
                    let _ = uwrite!(l2, " ");
                    write_tag(&mut l2, 6);
                    lcd.text4(6, y + 47, l2.as_bytes(), &UI_12, TEXT, BG);

                    let mut l3 = Buf::<40>::new();
                    write_tag(&mut l3, 7);
                    let _ = uwrite!(l3, " ");
                    write_tag(&mut l3, 8);
                    let _ = uwrite!(l3, " ");
                    write_tag(&mut l3, 9);
                    let _ = uwrite!(l3, " 0:Stp");
                    lcd.text4(6, y + 63, l3.as_bytes(), &UI_12, TEXT, BG);
                } else {
                    lcd.text4(6, y + 14, b"CONTROLS", &UI_12, CYAN, BG);
                    lcd.text4(W - 62, y + 14, b"V/M:Mem", &UI_12, DIM, BG);
                    lcd.text4(6, y + 31, b"1:Band   2:AGC    3:WPM", &UI_12, TEXT, BG);
                    lcd.text4(6, y + 47, b"4:NR     5:Pitch  6:Power", &UI_12, TEXT, BG);
                    lcd.text4(6, y + 63, b"0:Stp 7:Skim 8:Spot 9:QSY", &UI_12, DIM, BG);
                }
            });
        }
    }

    /// Compact centered popup chooser for FUNC keys `1..=6` (Band, AGC, WPM, NR, Pitch, TX Power).
    #[inline(never)]
    fn draw_picker(self, app: &mut App, lcd: &mut impl Panel) {
        let h = Mix::new().n(self.picker as u32).n(self.sel as u32).get();
        if !app.dirty(R_SUB, h) {
            return;
        }
        let is_tall = matches!(self.picker, PICK_BAND | PICK_HELP);
        let bx = if is_tall { 12 } else { 18 };
        let by = if is_tall { TOP_Y + 8 } else { TOP_Y + 34 };
        let bw = W - bx * 2;
        let bh = if is_tall { 256 } else { 188 };
        lcd.fill(bx - 2, by - 2, bw + 4, bh + 4, CARD);
        redraw_box!(false, lcd, (bx - 2, by - 2, bw + 4, bh + 4, CARD), {
            lcd.fill(bx - 2, by - 2, bw + 4, bh + 4, CYAN);
            lcd.fill(bx, by, bw, bh, CARD);

            let title: &[u8] = match self.picker {
                PICK_BAND => b"SELECT CW BAND",
                PICK_AGC => b"CW AGC SPEED",
                PICK_WPM => b"CW SPEED (WPM)",
                PICK_NR => b"NOISE REDUCTION",
                PICK_PITCH => b"SIDETONE PITCH",
                PICK_POWER => b"TX POWER",
                PICK_HELP => b"CW QUICK KEYS",
                _ => b"SELECT",
            };
            lcd.fill(bx, by, bw, 22, SLICE_BG);
            lcd.text4(bx + 10, by + 16, title, &UI_14, CYAN, SLICE_BG);

            match self.picker {
                PICK_BAND => {
                    const VIS: usize = 10;
                    let start = if (self.sel as usize) >= VIS {
                        self.sel as usize + 1 - VIS
                    } else {
                        0
                    };
                    for (row, i) in (start..(start + VIS).min(CW_BANDS.len())).enumerate() {
                        let b = CW_BANDS[i];
                        let y = by + 26 + (row as i32) * 22;
                        let active = i == self.sel as usize;
                        let (bg, fg, tag_fg) = if active {
                            (BANNER_BG, 0x0000u16, 0x0000u16)
                        } else {
                            (CARD, 0xFFFFu16, if b.tx_ok { GREEN } else { AMBER })
                        };
                        if row > 0 && b.tx_ok && !CW_BANDS[i - 1].tx_ok {
                            lcd.fill(bx + 6, y - 1, bw - 12, 1, GREEN);
                        }
                        lcd.fill(bx + 6, y, bw - 12, 20, bg);
                        let mhz = b.qrp_call_freq10 / 100_000;
                        let khz = (b.qrp_call_freq10 % 100_000) / 100;
                        let mut line = Buf::<32>::new();
                        let _ = uwrite!(
                            line,
                            "{} {}.",
                            core::str::from_utf8(b.name).unwrap_or("HF"),
                            mhz
                        );
                        if khz < 100 {
                            let _ = uwrite!(line, "0");
                        }
                        if khz < 10 {
                            let _ = uwrite!(line, "0");
                        }
                        let _ = uwrite!(line, "{}", khz);
                        lcd.text4(bx + 12, y + 14, line.as_bytes(), &UI_12, fg, bg);
                        let mode_tag: &[u8] = if b.tx_ok { b"TX+RX" } else { b"RX ONLY" };
                        let tw = text4_width(mode_tag, &UI_12B);
                        lcd.text4(bx + bw - 10 - tw, y + 14, mode_tag, &UI_12B, tag_fg, bg);
                    }
                }
                PICK_AGC => {
                    let opts: [&[u8]; 3] = [b"FAST", b"MED", b"SLOW"];
                    for (i, lbl) in opts.iter().enumerate() {
                        let y = by + 40 + (i as i32) * 40;
                        let active = i == self.sel as usize;
                        let (bg, fg) = if active { (BANNER_BG, 0x0000u16) } else { (CARD, 0xFFFFu16) };
                        lcd.fill(bx + 8, y, bw - 16, 32, bg);
                        lcd.text4(bx + 18, y + 21, lbl, &UI_14, fg, bg);
                    }
                }
                PICK_NR => {
                    let opts: [&[u8]; 4] = [b"OFF  (0 dB)", b"LOW  (6 dB)", b"MED  (12 dB)", b"HIGH (18 dB)"];
                    for (i, lbl) in opts.iter().enumerate() {
                        let y = by + 34 + (i as i32) * 34;
                        let active = i == self.sel as usize;
                        let (bg, fg) = if active { (BANNER_BG, 0x0000u16) } else { (CARD, 0xFFFFu16) };
                        lcd.fill(bx + 8, y, bw - 16, 28, bg);
                        lcd.text4(bx + 16, y + 19, lbl, &UI_14, fg, bg);
                    }
                }
                PICK_POWER => {
                    let opts: [&[u8]; 3] = [b"LOW  (1 W)", b"MID  (2.5 W)", b"HIGH (5 W)"];
                    for (i, lbl) in opts.iter().enumerate() {
                        let y = by + 40 + (i as i32) * 40;
                        let active = i == self.sel as usize;
                        let (bg, fg) = if active { (BANNER_BG, 0x0000u16) } else { (CARD, 0xFFFFu16) };
                        lcd.fill(bx + 8, y, bw - 16, 32, bg);
                        lcd.text4(bx + 18, y + 21, lbl, &UI_14, fg, bg);
                    }
                }
                PICK_WPM => {
                    let wpm = self.sel.clamp(5, 45);
                    let mut vb = Buf::<16>::new();
                    let _ = uwrite!(vb, "{} WPM", wpm);
                    lcd.fill(bx + 24, by + 54, bw - 48, 36, BANNER_BG);
                    lcd.text4(bx + 54, by + 77, vb.as_bytes(), &UI_14, 0x0000, BANNER_BG);
                    // Visual progress bar (5..=45)
                    let bar_w = bw - 32;
                    let fill_w = (((wpm - 5) as i32) * bar_w) / 40;
                    lcd.fill(bx + 16, by + 108, bar_w, 12, 0x2945);
                    if fill_w > 0 {
                        lcd.fill(bx + 16, by + 108, fill_w, 12, CYAN);
                    }
                    lcd.text4(bx + 16, by + 142, b"Knob / ^v / <> to adjust", &UI_12, DIM, CARD);
                    lcd.text4(bx + 16, by + 160, b"OK to apply, EXIT cancel", &UI_12, DIM, CARD);
                }
                PICK_PITCH => {
                    let hz = 400 + (self.sel.min(10) as u16) * 50;
                    let mut vb = Buf::<16>::new();
                    let _ = uwrite!(vb, "{} Hz", hz);
                    lcd.fill(bx + 24, by + 54, bw - 48, 36, BANNER_BG);
                    lcd.text4(bx + 56, by + 77, vb.as_bytes(), &UI_14, 0x0000, BANNER_BG);
                    let bar_w = bw - 32;
                    let fill_w = ((self.sel.min(10) as i32) * bar_w) / 10;
                    lcd.fill(bx + 16, by + 108, bar_w, 12, 0x2945);
                    if fill_w > 0 {
                        lcd.fill(bx + 16, by + 108, fill_w, 12, CYAN);
                    }
                    lcd.text4(bx + 16, by + 142, b"400 - 900 Hz (50 Hz step)", &UI_12, DIM, CARD);
                    lcd.text4(bx + 16, by + 160, b"OK to apply, EXIT cancel", &UI_12, DIM, CARD);
                }
                PICK_HELP => {
                    let rows: [(&[u8], &[u8]); 7] = [
                        (b"Knob",  b"Tune VFO (0: step)"),
                        (b"V/M",   b"Flip FUNC / MEM 1-9"),
                        (b"1-6",   b"Band/AGC/WPM/NR/Pitch"),
                        (b"7/8/9", b"Skim / Spot / QSY"),
                        (b"^v <>", b"BW / passband shift"),
                        (b"*",     b"Practice / abort macro"),
                        (b"PF1/2", b"Paddle dits & dahs"),
                    ];
                    for (i, (k, d)) in rows.iter().enumerate() {
                        let ry = by + 28 + (i as i32) * 26;
                        lcd.fill_r(bx + 6, ry, 44, 18, 3, BG);
                        lcd.text4_aligned(bx + 28, ry + 13, Align::Center, k, &UI_12B, TEXT, BG);
                        lcd.text4(bx + 54, ry + 13, w::fit(d, &UI_12, bw - 60), &UI_12, SUB, CARD);
                    }
                    lcd.text4(bx + 8, by + bh - 12, b"hiramfirmware.org/console", &UI_12B, GREEN, CARD);
                }
                _ => {}
            }
        });
    }

    /// Full `0–3.0 kHz` vertical panafall (`216 × 72 px`, 24 × `125 Hz` bins):
    /// ALL bins remain visible across the full 3 kHz span; bins inside the passband render in vivid cyan/gold,
    /// while stopband bins render in muted slate-gray.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_panafall(
        self,
        app: &mut App,
        lcd: &mut impl Panel,
        wf_seq: u32,
        bw_idx: u8,
        shift_hz: i16,
        pitch_hz: u16,
        tx_now: bool,
        tone_on: bool,
    ) {
        // Vivid cyan -> green -> gold -> white palette for PASSED bins
        const PASS_PALETTE: [u16; 16] = [
            0x0002, 0x08E6, 0x098B, 0x0A6F, 0x1355, 0x1459, 0x1D5C, 0x269E,
            0x373A, 0x5F5A, 0x8775, 0xBF6C, 0xFF08, 0xFE42, 0xFC87, 0xFFDE,
        ];
        // Muted slate-gray palette for STOPBAND bins (signals stay visible, clearly outside passband)
        const STOP_PALETTE: [u16; 16] = [
            0x0842, 0x1083, 0x10A4, 0x18E5, 0x2126, 0x2967, 0x31A8, 0x39E9,
            0x422A, 0x4A6B, 0x52AC, 0x5AED, 0x632E, 0x6B6F, 0x73B0, 0x7BF1,
        ];
        const TX_PALETTE: [u16; 16] = [
            0x1000, 0x2000, 0x3000, 0x4000, 0x5800, 0x7000, 0x8800, 0xA000,
            0xB800, 0xD000, 0xE820, 0xF880, 0xFA04, 0xFBA8, 0xFD8E, 0xFEF6,
        ];

        let y0 = TOP_Y + 64; // y = 88..162
        const WF_X: i32 = 12;
        const BIN_W: usize = 9; // 24 bins * 9 px = 216 px (0..3,000 Hz)
        const WF_W: usize = RTCW_WF_BINS * BIN_W; // 216 px
        const SPEC_H: i32 = 23;
        const AXIS_H: i32 = 12;
        const WATER_H: usize = RTCW_WF_ROWS; // 36 px
        let spec_y = y0 + 1;
        let axis_y = spec_y + SPEC_H;
        let water_y = axis_y + AXIS_H;
        let pitch_local = ((pitch_hz as i32 * WF_W as i32) / 3000).clamp(0, WF_W as i32 - 1);
        let pitch_col = if tx_now { RED } else if tone_on { GREEN } else { AMBER };

        // 4a. Top rule + frequency axis (only redraws when pitch/TX/tone state changes!)
        let axis_h = Mix::new().n(pitch_hz as u32).n(tx_now as u32).n(tone_on as u32).get();
        if app.dirty(R_AXIS, axis_h) {
            lcd.fill(0, y0, W, 1, RULE);
            redraw_box!(true, lcd, (0, axis_y, W, AXIS_H, BG), {
                lcd.text4(WF_X, axis_y + 10, b"0", &UI_12, DIM, BG);
                let mut pb = Buf::<32>::new();
                let _ = uwrite!(pb, "{}", pitch_hz);
                lcd.text4((WF_X + pitch_local - 10).max(WF_X + 12), axis_y + 10, pb.as_bytes(), &UI_12, pitch_col, BG);
                lcd.text4(WF_X + 98, axis_y + 10, b"1.5k", &UI_12, DIM, BG);
                lcd.text4(WF_X + 188, axis_y + 10, b"3.0k", &UI_12, DIM, BG);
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
        let newest_tx = app.rtcw.wf_is_tx(0);
        for b in 0..RTCW_WF_BINS {
            in_pb[b] = app.rtcw.bin_in_passband(b);
            if in_pb[b] {
                if first_in < 0 {
                    first_in = b as i32;
                }
                last_in = b as i32;
            }
            spec_lvls[b] = app.rtcw.wf_level(0, b);
        }

        // 4b. Spectrum + passband tint (off-screen banded -> zero black wipe flash!)
        redraw_box!(true, lcd, (WF_X, spec_y, WF_W as i32, SPEC_H, 0x0002), {
            if first_in >= 0 {
                let sl = first_in * BIN_W as i32;
                let sw = (last_in - first_in + 1) * BIN_W as i32;
                lcd.fill(WF_X + sl, spec_y, sw, SPEC_H, SLICE_BG);
                lcd.fill(WF_X + sl, spec_y, 1, SPEC_H, CYAN);
                lcd.fill(WF_X + sl + sw - 1, spec_y, 1, SPEC_H, CYAN);
            }

            // All 24 bins drawn: vivid cyan/gold inside passband, muted slate in stopband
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

            // Pitch center cursor
            lcd.fill(WF_X + pitch_local, spec_y, 1, SPEC_H, pitch_col);

            // Color-coded CW Skimmer station markers along top edge of spectrum (matching the 3 rows below)
            if app.rtcw.skim_on {
                const SLOT_COLS: [u16; 3] = [CYAN, BANNER_BG, AMBER];
                let mut freqs = [0u16; SKIM_SLOTS];
                let mut n_sk = 0usize;
                for s in &app.rtcw.skim {
                    if s.len > 0 {
                        freqs[n_sk] = s.freq_hz;
                        n_sk += 1;
                    }
                }
                for a in 0..n_sk {
                    for b in (a + 1)..n_sk {
                        if freqs[b] < freqs[a] {
                            freqs.swap(a, b);
                        }
                    }
                }
                for row in 0..n_sk {
                    let f = freqs[row];
                    let mx = ((f as i32 * WF_W as i32) / 3000).clamp(1, WF_W as i32 - 2);
                    let is_tuned = (f as i32 - pitch_hz as i32).abs() <= 75;
                    let mc = if is_tuned { GREEN } else { SLOT_COLS[row % 3] };
                    lcd.fill(WF_X + mx - 1, spec_y, 3, 3, mc);
                }
            }
        });

        // 4b. Downward-scrolling 216 × 36 waterfall: PASSED bins vivid, STOPBAND bins muted slate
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
    fn draw_settings(self, app: &mut App, lcd: &mut impl Panel) {
        let (band, pitch_hz, sidetone_vol, agc, nr, kmode, psrc, pwr, cat_port, rf_atten_db, rx_dsp_lbl) = {
            let r = &app.rtcw;
            (r.vfo.band(), r.pitch_hz, r.sidetone_vol, r.agc, r.nr, r.keyer.cfg.mode, r.paddle_src, r.tx_power, r.cat_port, r.rf_atten_db(), r.rx_dsp_label())
        };
        if app.dirty(R_TOP, 1) {
            redraw_box!(true, lcd, (0, TOP_Y, W, 20, BG), {
                lcd.text4(8, TOP_Y + 14, b"CW SETTINGS", &UI_14, CYAN, BG);
            });
        }

        let mode_s: &[u8] = match kmode {
            KeyerMode::IambicB => b"Iambic B",
            KeyerMode::IambicA => b"Iambic A",
            KeyerMode::Ultimatic => b"Ultimatic",
            KeyerMode::Straight => b"Straight",
            KeyerMode::Bug => b"Bug",
        };
        let pad_s: &[u8] = match psrc {
            PaddleSource::Auto => b"AUTO",
            PaddleSource::SideButtons => b"PF1/PF2",
            PaddleSource::AccPort => b"Pogo Port",
            PaddleSource::Serial => b"USB",
        };
        let pwr_s: &[u8] = match pwr {
            0 => b"LOW (1W)",
            1 => b"MID (2.5W)",
            _ => b"HIGH (5W)",
        };

        for i in 0..12usize {
            let active = i == self.sel as usize;
            let mut vb = Buf::<16>::new();
            let (label, sval): (&[u8], &[u8]) = match i {
                0 => (b"HF Band", band.name),
                1 => {
                    let _ = uwrite!(vb, "{} Hz", pitch_hz);
                    (b"Sidetone Pitch", b"")
                }
                2 => {
                    if sidetone_vol == 0 {
                        (b"Sidetone Vol", b"OFF")
                    } else {
                        let _ = uwrite!(vb, "{} / 11", sidetone_vol);
                        (b"Sidetone Vol", b"")
                    }
                }
                3 => (b"CW AGC", agc.label()),
                4 => (b"Noise Reduc", nr.label()),
                5 => (b"Keyer Mode", mode_s),
                6 => (b"Paddle Src", pad_s),
                7 => (b"TX Power", pwr_s),
                8 => {
                    let cat_s: &[u8] = match cat_port {
                        crate::rtcw::CatPort::Off => b"OFF",
                        crate::rtcw::CatPort::Usb => b"USB TS480",
                        crate::rtcw::CatPort::Bt => b"BT TS480",
                    };
                    (b"CAT Port", cat_s)
                }
                9 => {
                    if rf_atten_db == 0 {
                        (b"RF Atten", b"AUTO")
                    } else {
                        let _ = uwrite!(vb, "{} dB", rf_atten_db);
                        (b"RF Atten", b"")
                    }
                }
                10 => (b"RX DSP", rx_dsp_lbl),
                _ => (b"Memories", b"1-9 >"),
            };
            let vbytes = if sval.is_empty() { vb.as_bytes() } else { sval };
            let rh = Mix::new().n(active as u32).b(vbytes).get();
            if app.dirty(R_ROW + i, rh) {
                let y = TOP_Y + 20 + (i as i32) * 20;
                let (bg, fg, vfg) = if active {
                    (BANNER_BG, BG, BG)
                } else {
                    (BG, TEXT, BANNER_BG)
                };
                lcd.fill(4, y, W - 8, 19, BG);
                redraw_box!(false, lcd, (4, y, W - 8, 19, BG), {
                    lcd.fill(4, y, W - 8, 18, bg);
                    if !active {
                        lcd.fill(4, y + 18, W - 8, 1, 0x2945);
                    }
                    lcd.text4(10, y + 14, label, &UI_12, fg, bg);
                    lcd.text4(132, y + 14, vbytes, &UI_12, vfg, bg);
                });
            }
        }
    }

    #[inline(never)]
    fn draw_memories(self, app: &mut App, lcd: &mut impl Panel) {
        if app.dirty(R_TOP, 2) {
            redraw_box!(true, lcd, (0, TOP_Y, W, 22, BG), {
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
                let _ = uwrite!(line, "{}: {}", i + 1, core::str::from_utf8(tmpl).unwrap_or(""));
                redraw_box!(true, lcd, (4, y, W - 8, 26, BG), {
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
