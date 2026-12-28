//! Hiram Hub: primary 2x6 rounded-card dashboard launcher for the `hiram` flavour.
//!
//! Launches SSB, CW, FT8, JS8Call, WSPR, Scatter, Digital QSO, Iono Doppler, Satellites,
//! Phased Node, RAD950, and Standard Ferrite FM/Menu in one keypress (`1-9`, `*`, `#`, `0`)
//! or 4-way D-pad / knob navigation (`V/M` opens RFI Hunter).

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

const CYAN: u16 = BLUE;
const TOP_Y: i32 = w::SBAR_H;
const GRID_Y: i32 = TOP_Y + 32; // 52
const TILE_W: i32 = 114;
const TILE_H: i32 = 37;
const ROW_PITCH: i32 = 40;
const COL_X: [i32; 2] = [4, 122];
const TILES: usize = 12;
const GRID_ROWS: usize = TILES / 2;

const R_HDR: usize = 1;

struct HubItem {
    key: u8,
    name: &'static [u8],
    sub: &'static [u8],
    accent: u16,
}

const ITEMS: [HubItem; TILES] = [
    HubItem { key: b'1', name: b"SSB",       sub: b"HF/VHF Polar", accent: GREEN },
    HubItem { key: b'2', name: b"CW",        sub: b"Keyer + Skim", accent: BLUE },
    HubItem { key: b'3', name: b"FT8",       sub: b"15s Weak-Sig", accent: CYAN },
    HubItem { key: b'4', name: b"JS8Call",   sub: b"HF Chat",      accent: CYAN },
    HubItem { key: b'5', name: b"WSPR",      sub: b"2min Beacon",  accent: AMBER },
    HubItem { key: b'6', name: b"Scatter",   sub: b"MSK / JT4",    accent: CYAN },
    HubItem { key: b'7', name: b"Digital",   sub: b"FT4/PSK/RTTY", accent: AMBER },
    HubItem { key: b'8', name: b"Doppler",   sub: b"WWV / SID",    accent: BLUE },
    HubItem { key: b'9', name: b"Sats",      sub: b"FM / SSB / CW", accent: GREEN },
    HubItem { key: b'*', name: b"Phased",    sub: b"Array Node",   accent: BLUE },
    #[cfg(feature = "hiram-exp")]
    HubItem { key: b'#', name: b"RAD950",    sub: b"Mesh QSO",     accent: AMBER },
    #[cfg(not(feature = "hiram-exp"))]
    HubItem { key: b'#', name: b"APRS",      sub: b"Packet / Msg", accent: GREEN },
    HubItem { key: b'0', name: b"FM & Menu", sub: b"Std Ferrite",  accent: SUB },
];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct HiramHubScr {
    pub sel: u8,
    /// `0` = 2x6 Hub launcher grid, `1..=3` = Hiram Console / Remote / Android App Guide pages.
    pub help: u8,
}

const HELP_PAGES: u8 = 3;

pub fn open(_app: &mut App) -> Screen {
    Screen::HiramHub(HiramHubScr { sel: 0, help: 0 })
}

impl View for HiramHubScr {
    fn name(self) -> &'static str {
        "Hiram Hub"
    }

    fn title(self, _app: &App, b: &mut Buf<10>) {
        if self.help != 0 {
            b.set(b"HIRAM HELP");
        } else {
            b.set(b"HIRAM HUB");
        }
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn key(mut self, app: &mut App, e: KeyEvent, _store: &impl ChannelStore) {
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        if self.help != 0 {
            match e.key {
                Key::Right | Key::Down | Key::Menu => {
                    self.help = (self.help % HELP_PAGES) + 1;
                    app.screen = Screen::HiramHub(self);
                }
                Key::Left | Key::Up => {
                    self.help = if self.help <= 1 { HELP_PAGES } else { self.help - 1 };
                    app.screen = Screen::HiramHub(self);
                }
                Key::Digit(d @ 1..=3) => {
                    self.help = d;
                    app.screen = Screen::HiramHub(self);
                }
                Key::Exit | Key::Side(1) | Key::Side(2) => {
                    self.help = 0;
                    app.screen = Screen::HiramHub(self);
                }
                _ => {}
            }
            return;
        }
        match e.key {
            Key::Up => {
                self.sel = (self.sel + (TILES as u8 - 2)) % TILES as u8;
                app.screen = Screen::HiramHub(self);
            }
            Key::Down => {
                self.sel = (self.sel + 2) % TILES as u8;
                app.screen = Screen::HiramHub(self);
            }
            Key::Left | Key::Right => {
                self.sel ^= 1;
                app.screen = Screen::HiramHub(self);
            }
            Key::Menu => {
                launch_tile(app, self.sel);
            }
            Key::Digit(d @ 1..=9) => {
                launch_tile(app, d - 1);
            }
            Key::Star => {
                launch_tile(app, 9);
            }
            Key::Hash => {
                launch_tile(app, 10);
            }
            Key::Digit(0) => {
                launch_tile(app, 11);
            }
            Key::Side(1) => {
                self.help = 1;
                app.screen = Screen::HiramHub(self);
            }
            Key::Side(2) => {
                #[cfg(feature = "hiram-exp")]
                app.open(Dest::HiramLab);
                #[cfg(not(feature = "hiram-exp"))]
                app.open(Dest::AprsMessages);
            }
            Key::VfoMem => {
                #[cfg(feature = "hiram-exp")]
                app.open(Dest::RfiHunter);
                #[cfg(not(feature = "hiram-exp"))]
                app.open(Dest::AprsHeard);
            }
            Key::Slot => {
                app.open(Dest::HiramSat);
            }
            Key::Exit => {
                // Exit jumps to Standard Ferrite Home (pushing Hub on back stack)
                app.open_screen(Screen::Home);
            }
            _ => {}
        }
    }

    fn knob(mut self, app: &mut App, delta: i32, _store: &impl ChannelStore) {
        if delta == 0 {
            return;
        }
        if self.help != 0 {
            let p = ((self.help as i32 - 1 + delta).rem_euclid(HELP_PAGES as i32) + 1) as u8;
            self.help = p;
        } else {
            self.sel = (self.sel as i32 + delta).rem_euclid(TILES as i32) as u8;
        }
        app.screen = Screen::HiramHub(self);
    }

    fn ptt(self, app: &mut App, down: bool) {
        if down {
            app.show_toast(b"Hiram Hub", b"Press 1:SSB or 0:FM", false);
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, _cx: &Cx<impl ChannelStore>) {
        app.new_page(lcd, self.help as u32);
        if self.help != 0 {
            draw_help(app, lcd, self.help);
            return;
        }

        // Hero station banner (`y = 22..48`, 26 px): HIRAM + callsign/grid + SSB/BFO pill
        let mut call_b = Buf::<18>::new();
        let ssb_ok = app.radio.ssb_patch;
        if let Some(h) = app.rad950_host() {
            if h.profile.call_len > 0 {
                let c = &h.profile.base_call[..h.profile.call_len as usize];
                call_b.push(c);
            }
            let (g4, _) = h.profile.effective_grid(h.gps_grid);
            if g4 != *b"----" {
                if !call_b.is_empty() {
                    call_b.push(b" \xc2\xb7 ");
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
            redraw_box!(true, lcd, (0, TOP_Y, W, 30, BG), {
                let y = TOP_Y + 2;
                lcd.fill_r(4, y, W - 8, 26, 5, SURFACE);
                lcd.frame_r(4, y, W - 8, 26, 5, LINE);
                lcd.fill_r(6, y + 4, 3, 18, 1, BLUE);
                lcd.text4(14, y + 18, b"HIRAM", &UI_15B, TEXT, SURFACE);
                lcd.text4(70, y + 17, w::fit(call_b.as_bytes(), &UI_12, 104), &UI_12, SUB, SURFACE);
                let (tag, tbg): (&[u8], u16) = if ssb_ok { (b"SSB OK", GREEN) } else { (b"2m BFO", AMBER) };
                let pw = text4_width(tag, &UI_12B) + 10;
                let px = W - 9 - pw;
                lcd.fill_r(px, y + 4, pw, 18, 4, tbg);
                lcd.text4(px + 5, y + 17, tag, &UI_12B, BG, tbg);
            });
        }

        // 2x6 rounded-card grid (6 row-pair dirty regions: `R_ROW + 0..6`, fast banded redraw)
        for r in 0..GRID_ROWS {
            let li = r * 2;
            let ri = li + 1;
            let l_sel = self.sel as usize == li;
            let r_sel = self.sel as usize == ri;
            let rh = Mix::new().n(r as u32).n(l_sel as u32).n(r_sel as u32).get();
            if app.dirty(R_ROW + r, rh) {
                let y = GRID_Y + (r as i32) * ROW_PITCH;
                redraw_box!(true, lcd, (0, y, W, TILE_H + 2, BG), {
                    draw_tile(lcd, COL_X[0], y, &ITEMS[li], l_sel);
                    draw_tile(lcd, COL_X[1], y, &ITEMS[ri], r_sel);
                });
            }
        }
    }

    fn hints(self, _app: &App) -> Hints {
        if self.help != 0 {
            crate::hints!(LR "Page", "OK" "Next", "BACK" "Hub")
        } else {
            #[cfg(feature = "hiram-exp")]
            {
                crate::hints!("1-9" "Open", "SIDE1" "Help", "SIDE2" "Lab")
            }
            #[cfg(not(feature = "hiram-exp"))]
            {
                crate::hints!("1-9" "Open", "SIDE1" "Help", "#" "APRS")
            }
        }
    }
}

struct HelpCard {
    head: &'static [u8],
    l1: &'static [u8],
    l2: &'static [u8],
}

#[inline(never)]
fn draw_help(app: &mut App, lcd: &mut impl Panel, page: u8) {
    let (title, badge, accent, url, cards): (&[u8], &[u8], u16, &[u8], [HelpCard; 4]) = match page {
        1 => (
            b"Web Console",
            b"1 / 3",
            BLUE,
            b"hiramfirmware.org/console",
            [
                HelpCard {
                    head: b"USB Connect",
                    l1: b"Plug K1 USB cable into Chrome,",
                    l2: b"Edge or Brave, then click Connect.",
                },
                HelpCard {
                    head: b"Live Rig Control",
                    l1: b"Tune HF/VHF/UHF, switch modes,",
                    l2: b"CESSB, AGC, notch & CW speed.",
                },
                HelpCard {
                    head: b"Browser DSP & FreeDV",
                    l1: b"Enhanced SSB, FreeDV 700D/1600,",
                    l2: b"FT8+ (-19 dB) & baked TX audio.",
                },
                HelpCard {
                    head: b"Flash & Backup",
                    l1: b"Back up SPI flash, load the SSB",
                    l2: b"patch, and update in the browser.",
                },
            ],
        ),
        2 => (
            b"Remote Control",
            b"2 / 3",
            GREEN,
            b"Full audio + TX over internet",
            [
                HelpCard {
                    head: b"Host From Home",
                    l1: b"Connect radio to a PC in the Web",
                    l2: b"Console and start Remote Relay.",
                },
                HelpCard {
                    head: b"Operate Anywhere",
                    l1: b"Open the room link or code on",
                    l2: b"your phone, tablet, or laptop.",
                },
                HelpCard {
                    head: b"Live Audio & Modes",
                    l1: b"Streams 12 kHz RX, waterfall,",
                    l2: b"SSB/FreeDV TX, CW & FT8/WSPR.",
                },
                HelpCard {
                    head: b"USB CAT & Loggers",
                    l1: b"Supports Kenwood TS-480 CAT",
                    l2: b"(ID020;) for N1MM+ & WSJT-X.",
                },
            ],
        ),
        _ => (
            b"Android App",
            b"3 / 3",
            AMBER,
            b"Same full Console on Android",
            [
                HelpCard {
                    head: b"No PC Required",
                    l1: b"Plug radio into Android with a",
                    l2: b"USB-OTG cable for field ops.",
                },
                HelpCard {
                    head: b"Full Console Tab",
                    l1: b"Identical Web Console UI: SSB,",
                    l2: b"CW, FreeDV, FT8+ & waterfall.",
                },
                HelpCard {
                    head: b"Phased RX & Flash",
                    l1: b"Built-in multi-radio Phased RX",
                    l2: b"beamforming & firmware flasher.",
                },
                HelpCard {
                    head: b"Guides & Updates",
                    l1: b"Visit hiramfirmware.org for docs,",
                    l2: b"lab data, and firmware updates.",
                },
            ],
        ),
    };

    if app.dirty(R_HDR, Mix::new().n(page as u32).get()) {
        redraw_box!(true, lcd, (0, TOP_Y, W, 50, BG), {
            let y = TOP_Y + 2;
            lcd.fill_r(4, y, W - 8, 44, 5, SURFACE);
            lcd.frame_r(4, y, W - 8, 44, 5, accent);
            lcd.fill_r(6, y + 4, 3, 36, 1, accent);
            lcd.text4(14, y + 18, title, &UI_15B, TEXT, SURFACE);
            let pw = text4_width(badge, &UI_12B) + 10;
            let px = W - 9 - pw;
            lcd.fill_r(px, y + 4, pw, 17, 4, accent);
            lcd.text4(px + 5, y + 16, badge, &UI_12B, BG, accent);
            lcd.text4(14, y + 36, url, &UI_12B, accent, SURFACE);
        });
    }

    for (i, c) in cards.iter().enumerate() {
        if app.dirty(R_ROW + i, Mix::new().n(page as u32).n(i as u32).get()) {
            let y = TOP_Y + 54 + (i as i32) * 56;
            redraw_box!(true, lcd, (0, y, W, 54, BG), {
                lcd.fill_r(4, y, W - 8, 52, 5, SURFACE);
                lcd.frame_r(4, y, W - 8, 52, 5, LINE);
                lcd.fill_r(6, y + 5, 3, 42, 1, accent);
                lcd.text4(14, y + 16, c.head, &UI_12B, TEXT, SURFACE);
                lcd.text4(14, y + 31, c.l1, &UI_12, SUB, SURFACE);
                lcd.text4(14, y + 45, c.l2, &UI_12, SUB, SURFACE);
            });
        }
    }
}

fn draw_tile(lcd: &mut impl Gfx, x: i32, y: i32, item: &HubItem, sel: bool) {
    lcd.fill_r(x, y, TILE_W, TILE_H, 5, SURFACE);
    if sel {
        lcd.frame_r(x, y, TILE_W, TILE_H, 5, item.accent);
        lcd.frame_r(x + 1, y + 1, TILE_W - 2, TILE_H - 2, 4, item.accent);
        lcd.fill_r(x + 2, y + 3, 4, TILE_H - 6, 1, item.accent);
    } else {
        lcd.frame_r(x, y, TILE_W, TILE_H, 5, LINE);
        lcd.fill_r(x + 2, y + 5, 3, TILE_H - 10, 1, item.accent);
    }

    // Key pill in top-right corner (`1-9`, `*`, `#`, `0`)
    let kb = [item.key];
    let bx = x + TILE_W - 22;
    let by = y + 4;
    if sel {
        lcd.fill_r(bx, by, 17, 15, 3, item.accent);
        lcd.text4_aligned(bx + 8, by + 12, Align::Center, &kb, &UI_12B, BG, item.accent);
    } else {
        lcd.fill_r(bx, by, 17, 15, 3, BG);
        lcd.frame_r(bx, by, 17, 15, 3, LINE);
        lcd.text4_aligned(bx + 8, by + 12, Align::Center, &kb, &UI_12B, SUB, BG);
    }

    // Mode title + subtitle
    let title_fg = if sel { item.accent } else { TEXT };
    let sub_fg = if sel { TEXT } else { SUB };
    lcd.text4(x + 10, y + 17, item.name, &UI_14, title_fg, SURFACE);
    lcd.text4(x + 10, y + 31, item.sub, &UI_12, sub_fg, SURFACE);
}

fn launch_tile(app: &mut App, tile: u8) {
    match tile {
        0 => app.open(Dest::Rtssb),
        1 => app.open(Dest::Rtcw),
        2 => launch_rad950(app, 1, PAGE_OPERATE, false), // FT8
        3 => launch_rad950(app, 2, PAGE_OPERATE, false), // JS8Call
        4 => launch_rad950(app, 3, PAGE_OPERATE, false), // WSPR
        5 => launch_rad950(app, 4, PAGE_SCATTER, true),  // Scatter MS (MSK144/ISCAT/JT4/HSCW)
        6 => launch_rad950(app, 1, PAGE_AUX_TX, true),   // Digital QSO (FT4/BPSK/Hell/RTTY/QRSS/Polar)
        7 => launch_rad950(app, 0, PAGE_DOPPLER, true),  // Iono Doppler / SID
        8 => app.open(Dest::Satellites),
        9 => app.open(Dest::Phased),
        10 => {
            #[cfg(feature = "hiram-exp")]
            launch_rad950(app, 0, PAGE_OPERATE, false); // RAD950
            #[cfg(not(feature = "hiram-exp"))]
            app.open(Dest::AprsHeard);
        }
        _ => app.open_screen(Screen::Home),               // Standard Ferrite Home
    }
}

/// Configure `Rad950Host` mode flags (`0=RAD950, 1=FT8, 2=JS8, 3=WSPR, 4=Scatter`) and open the requested page.
/// When `direct_sub` is true, sets `Rad950Scr.sub = 1` so `EXIT` returns straight to `Hiram Hub`.
fn launch_rad950(app: &mut App, mode: u8, page: u8, direct_sub: bool) {
    if let Some(h) = app.rad950_host_mut() {
        #[cfg(feature = "hiram-exp")]
        {
            h.engine.stop_session();
            h.clear_tx60();
            h.target_peer = None;
        }
        h.ft8.stop();
        h.wspr.stop();
        h.stop_scatter_tx();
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
