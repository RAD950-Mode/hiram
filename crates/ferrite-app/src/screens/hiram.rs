//! Hiram Hub: single-screen zero-scroll startup launcher for Hiram's HF/VHF/UHF weak-signal,
//! SSB, CW, satellite, and phased-array capabilities, with `0` opening Standard Ferrite Home.

use super::nav::Dest;
use super::rad950::{Rad950Scr, PAGE_AUX_TX, PAGE_DOPPLER, PAGE_OPERATE, PAGE_SCATTER};
use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
use crate::{App, Screen};
use ferrite_core::keys::Key;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const CARD: u16 = 0x18E5;
const CYAN: u16 = 0x07FF;
const BANNER_BG: u16 = 0xFE42;
const TOP_Y: i32 = w::SBAR_H;
const ROWS: usize = 10;

const R_HDR: usize = 1;

struct HubItem {
    key: u8,
    name: &'static [u8],
    sub: &'static [u8],
    accent: u16,
}

const ITEMS: [HubItem; ROWS] = [
    HubItem { key: b'1', name: b"SSB Voice",    sub: b"Polar SSB", accent: GREEN },
    HubItem { key: b'2', name: b"CW Morse",     sub: b"CW + Skim", accent: CYAN },
    HubItem { key: b'3', name: b"FT8 Digital",  sub: b"15s GFSK",  accent: CYAN },
    HubItem { key: b'4', name: b"JS8Call",      sub: b"HF Chat",   accent: CYAN },
    HubItem { key: b'5', name: b"WSPR Beacon",  sub: b"2min HF",   accent: AMBER },
    HubItem { key: b'6', name: b"Scatter MS",   sub: b"MSK/ISC/JT4", accent: CYAN },
    HubItem { key: b'7', name: b"Digital QSO",  sub: b"FT4/PSK/RTTY", accent: AMBER },
    HubItem { key: b'8', name: b"Iono Doppler", sub: b"WWV / SID", accent: CYAN },
    HubItem { key: b'9', name: b"Satellites",   sub: b"FM/SSB/CW", accent: GREEN },
    HubItem { key: b'0', name: b"Std Ferrite",  sub: b"FM & Menu", accent: DIM },
];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HiramHubScr {
    pub sel: u8,
}

pub fn open(_app: &mut App) -> Screen {
    Screen::HiramHub(HiramHubScr { sel: 0 })
}

impl View for HiramHubScr {
    fn name(self) -> &'static str {
        "Hiram Hub"
    }

    fn title(self, _app: &App, b: &mut Buf<10>) {
        b.set(b"HIRAM HUB");
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn key(mut self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        match e.key {
            Key::Up => {
                self.sel = (self.sel + (ROWS as u8 - 1)) % ROWS as u8;
                app.screen = Screen::HiramHub(self);
            }
            Key::Down => {
                self.sel = (self.sel + 1) % ROWS as u8;
                app.screen = Screen::HiramHub(self);
            }
            Key::Menu => {
                launch_row(app, self.sel);
            }
            Key::Digit(d @ 1..=9) => {
                launch_row(app, d - 1);
            }
            Key::Digit(0) => {
                launch_row(app, 9);
            }
            Key::Star => {
                app.open(Dest::Phased);
            }
            Key::Hash => {
                launch_rad950(app, 0, PAGE_OPERATE, false);
            }
            Key::VfoMem => {
                app.open(Dest::RfiHunter);
            }
            Key::Exit => {
                // On the Hub itself, Exit jumps to Standard Ferrite Home (pushing Hub on back stack)
                app.open_screen(Screen::Home);
            }
            _ => {}
        }
    }

    fn knob(mut self, app: &mut App, delta: i32, _store: &impl ChannelStore) {
        if delta == 0 {
            return;
        }
        self.sel = (self.sel as i32 + delta).rem_euclid(ROWS as i32) as u8;
        app.screen = Screen::HiramHub(self);
    }

    fn ptt(self, app: &mut App, down: bool) {
        if down {
            app.show_toast(b"Hiram Hub", b"Press 1:SSB or 0:FM", false);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, 0);

        // Header strip (`y = 24..46`, 22 px): HIRAM + Callsign/Grid + SSB patch status
        let mut call_b = Buf::<18>::new();
        let mut ssb_ok = app.radio.ssb_patch;
        if let Some(h) = app.rad950_host() {
            if h.profile.call_len > 0 {
                let c = &h.profile.base_call[..h.profile.call_len as usize];
                call_b.push(c);
            }
            let (g4, _) = h.profile.effective_grid(h.gps_grid);
            if g4 != *b"----" {
                if !call_b.is_empty() {
                    call_b.push(b" ");
                }
                call_b.push(&g4);
            }
        } else if app.set.callsign.0[0] != 0 {
            let end = app.set.callsign.0.iter().position(|&b| b == 0).unwrap_or(app.set.callsign.0.len());
            call_b.push(&app.set.callsign.0[..end]);
        }
        if call_b.is_empty() {
            call_b.push(b"RT-950 PRO");
        }
        let hdr_h = Mix::new().b(call_b.as_bytes()).n(ssb_ok as u32).get();
        if app.dirty(R_HDR, hdr_h) {
            redraw_box!(true, lcd, (0, TOP_Y, W, 22, CARD), {
                lcd.fill(0, TOP_Y, 3, 22, CYAN);
                lcd.text4(8, TOP_Y + 15, b"HIRAM", &UI_14, CYAN, CARD);
                lcd.text4(66, TOP_Y + 15, call_b.as_bytes(), &UI_12, TEXT, CARD);
                let (tag, tfg, tbg): (&[u8], u16, u16) = if ssb_ok {
                    (b"SSB", BG, GREEN)
                } else {
                    (b"VHF", BG, AMBER)
                };
                lcd.fill(W - 34, TOP_Y + 3, 30, 16, tbg);
                lcd.text4(W - 30, TOP_Y + 15, tag, &UI_12, tfg, tbg);
            });
            let _ = &mut ssb_ok;
        }

        // 10 zero-scroll rows (`y = 48..288`, 24 px each)
        for (i, item) in ITEMS.iter().enumerate() {
            let active = i == self.sel as usize;
            let rh = Mix::new().n(active as u32).n(i as u32).get();
            if app.dirty(R_ROW + i, rh) {
                let y = TOP_Y + 24 + (i as i32) * 24;
                let (bg, fg, sub_fg, badge_bg, badge_fg) = if active {
                    (BANNER_BG, BG, BG, BG, BANNER_BG)
                } else {
                    (BG, TEXT, item.accent, CARD, CYAN)
                };
                redraw_box!(true, lcd, (0, y, W, 24, BG), {
                    lcd.fill(2, y, W - 4, 23, bg);
                    if !active {
                        lcd.fill(4, y + 23, W - 8, 1, 0x18E5);
                    }
                    // Key badge (`1`..`0`)
                    lcd.fill(6, y + 3, 18, 17, badge_bg);
                    let kb = [item.key];
                    lcd.text4(12, y + 16, &kb, &UI_12, badge_fg, badge_bg);
                    // Primary label
                    lcd.text4(30, y + 16, item.name, &UI_12, fg, bg);
                    // Concise right subtitle
                    lcd.text4(150, y + 16, item.sub, &UI_12, sub_fg, bg);
                });
            }
        }
    }

    fn hints(self, _app: &App) -> Hints {
        Hints::new(&[("1-9", "Open"), ("*", "Phased"), ("#", "RAD950")])
    }
}

fn launch_row(app: &mut App, row: u8) {
    match row {
        0 => app.open(Dest::Rtssb),
        1 => app.open(Dest::Rtcw),
        2 => launch_rad950(app, 1, PAGE_OPERATE, false), // FT8
        3 => launch_rad950(app, 2, PAGE_OPERATE, false), // JS8Call
        4 => launch_rad950(app, 3, PAGE_OPERATE, false), // WSPR
        5 => launch_rad950(app, 4, PAGE_SCATTER, true),  // Scatter MS (MSK144/ISCAT/JT4/HSCW)
        6 => launch_rad950(app, 1, PAGE_AUX_TX, true),   // Digital TX (FT4/BPSK/Hell/RTTY/QRSS/Polar)
        7 => launch_rad950(app, 0, PAGE_DOPPLER, true),  // Iono Doppler / SID
        8 => app.open(Dest::Satellites),
        _ => app.open_screen(Screen::Home),              // Standard Ferrite Home
    }
}

/// Configure `Rad950Host` mode flags (`0=RAD950, 1=FT8, 2=JS8, 3=WSPR, 4=Scatter`) and open the requested page.
/// When `direct_sub` is true, sets `Rad950Scr.sub = 1` so `EXIT` returns straight to `Hiram Hub`.
fn launch_rad950(app: &mut App, mode: u8, page: u8, direct_sub: bool) {
    if let Some(h) = app.rad950_host_mut() {
        h.engine.stop_session();
        h.clear_tx60();
        h.ft8.stop();
        h.wspr.stop();
        h.stop_scatter_tx();
        h.target_peer = None;
        h.doppler_active = page == PAGE_DOPPLER;
        if page == PAGE_DOPPLER {
            h.doppler_live_dhz = 0;
            h.doppler_base_dhz = 0;
            h.doppler_hist = [0; 32];
            h.doppler_n = 0;
            h.wwv_gen = h.wwv_gen.wrapping_add(1);
        }
        let prev_mode = (h.ft8_mode, h.ft8.js8_mode, h.wspr_mode, h.scatter_mode, h.aux_rx_mode);
        h.scatter_mode = mode == 4;
        h.aux_rx_mode = page == PAGE_AUX_TX;
        if h.scatter_mode {
            h.scatter_last_slot = u32::MAX;
        }
        match mode {
            1 => {
                h.profile.mode60 = false;
                h.ft8_mode = true;
                h.ft8.js8_mode = false;
                h.wspr_mode = false;
            }
            2 => {
                h.profile.mode60 = false;
                h.ft8_mode = true;
                h.ft8.js8_mode = true;
                h.wspr_mode = false;
            }
            3 => {
                h.profile.mode60 = false;
                h.ft8_mode = false;
                h.ft8.js8_mode = false;
                h.wspr_mode = true;
            }
            _ => {
                h.ft8_mode = false;
                h.ft8.js8_mode = false;
                h.wspr_mode = false;
            }
        }
        let next_mode = (h.ft8_mode, h.ft8.js8_mode, h.wspr_mode, h.scatter_mode, h.aux_rx_mode);
        // Never leak heard stations across digital modes (FT8 / JS8 / WSPR / Scatter / Digital QSO)
        if next_mode != prev_mode || h.aux_rx_mode {
            h.ft8.row_count = 0;
            h.ft8.last_slot = u32::MAX;
            h.ft8.finish_sent_slot = u32::MAX;
            h.wspr.row_count = 0;
            h.clear_aux_rx();
            if h.aux_rx_mode {
                h.ft4_last_slot = u32::MAX;
            }
        }
    }
    app.open(Dest::Rad950);
    if matches!(app.screen, Screen::Rad950(_)) && page != PAGE_OPERATE {
        app.screen = Screen::Rad950(Rad950Scr {
            page,
            sel: 0,
            top: 0,
            field: 0,
            sub: u8::from(direct_sub),
        });
    }
}
