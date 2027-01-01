//! Hiram Hub: primary 2x6 rounded-card dashboard launcher for the `hiram` flavour.
//!
//! Top 3 rows (`1-6`): Core Operating (SSB Voice, CW Morse, FT8, JS8Call, WSPR, Satellites).
//! Bottom 3 rows (`7-9`, `*`, `#`, `0`): More & Lab (APRS/RAD950, More Digi, Scatter, Iono SID,
//! Phased, FM & Menu). `SIDE1` opens Help; `SIDE2` opens Hiram Lab (`hiram-exp`) or APRS Messages.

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
const HERO_H: i32 = 22;
const DIV1_Y: i32 = TOP_Y + HERO_H + 3; // 45 (hero ends at 43)
const GRID1_Y: i32 = DIV1_Y + 13;       // 58
const TILE_W: i32 = 114;
const TILE_H: i32 = 37;
const ROW_PITCH: i32 = 37;
const DIV2_Y: i32 = GRID1_Y + 3 * ROW_PITCH + 2; // 171 (row 2 ends at 169)
const GRID2_Y: i32 = DIV2_Y + 15;                // 186 -> 3 rows end at 297 (< HINT_Y 300)
const COL_X: [i32; 2] = [4, 122];
const TILES: usize = 12;
const GRID_ROWS: usize = TILES / 2;

// Disjoint from `R_HINT` (0) and `R_ROW + 0..GRID_ROWS` (1..7).
const R_HDR: usize = R_TOP;
const R_DIV: usize = R_HELP;
const _: () = {
    assert!(R_HDR != R_HINT && R_DIV != R_HINT && R_HDR != R_DIV);
    assert!(R_HDR >= R_ROW + GRID_ROWS && R_DIV >= R_ROW + GRID_ROWS);
};

struct HubItem {
    key: u8,
    name: &'static [u8],
    sub: &'static [u8],
    accent: u16,
    secondary: bool,
}

const ITEMS: [HubItem; TILES] = [
    // Core Operating (rows 0..2, keys 1..6)
    HubItem { key: b'1', name: b"SSB Voice",  sub: b"HF / VHF / UHF", accent: GREEN, secondary: false },
    HubItem { key: b'2', name: b"CW Morse",   sub: b"Keyer + Skim",   accent: BLUE,  secondary: false },
    HubItem { key: b'3', name: b"FT8",        sub: b"Auto HF QSOs",   accent: CYAN,  secondary: false },
    HubItem { key: b'4', name: b"JS8Call",    sub: b"HF Text Chat",   accent: CYAN,  secondary: false },
    HubItem { key: b'5', name: b"WSPR",       sub: b"Prop Beacon",    accent: AMBER, secondary: false },
    HubItem { key: b'6', name: b"Satellites", sub: b"FM / SSB / CW",  accent: GREEN, secondary: false },
    // More & Lab (rows 3..5, keys 7..9, *, #, 0)
    #[cfg(feature = "hiram-exp")]
    HubItem { key: b'7', name: b"RAD950",     sub: b"Mesh QSO",       accent: AMBER, secondary: false },
    #[cfg(not(feature = "hiram-exp"))]
    HubItem { key: b'7', name: b"APRS",       sub: b"Packet / Msg",   accent: GREEN, secondary: false },
    HubItem { key: b'8', name: b"More Digi",  sub: b"FT4/PSK/RTTY",   accent: AMBER, secondary: true },
    HubItem { key: b'9', name: b"Scatter",    sub: b"MSK144 / JT4",   accent: CYAN,  secondary: true },
    HubItem { key: b'*', name: b"Contest",    sub: b"RTTY/CW/SSB/FT8",accent: AMBER, secondary: false },
    HubItem { key: b'#', name: b"Phased",     sub: b"Multi-Radio RX", accent: BLUE,  secondary: true },
    HubItem { key: b'0', name: b"FM & Menu",  sub: b"Ferrite Home",   accent: SUB,   secondary: false },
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
                app.show_toast(b"FM Home", b"Press BACK for Hiram Hub", false);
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
        app.page(lcd, self.help);
        if self.help != 0 {
            draw_help(app, lcd, self.help);
            return;
        }

        // Hero station banner (`y = 22..48`, 26 px): HIRAM + callsign/grid + SSB/BFO pill
        let mut call_b = Buf::<32>::new();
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
            lcd.fill(0, TOP_Y, W, HERO_H + 2, BG);
            redraw_box!(false, lcd, (0, TOP_Y, W, HERO_H + 2, BG), {
                let y = TOP_Y + 1;
                lcd.fill_r(4, y, W - 8, HERO_H, 5, SURFACE);
                lcd.frame_r(4, y, W - 8, HERO_H, 5, LINE);
                lcd.fill_r(6, y + 3, 3, HERO_H - 6, 1, BLUE);
                lcd.text4(14, y + 16, b"HIRAM", &UI_14, TEXT, SURFACE);
                lcd.text4(66, y + 15, w::fit(call_b.as_bytes(), &UI_12, 110), &UI_12, SUB, SURFACE);
                let (tag, tbg): (&[u8], u16) = if ssb_ok { (b"HF OK", GREEN) } else { (b"2m BFO", AMBER) };
                let pw = text4_width(tag, &UI_12B) + 10;
                let px = W - 9 - pw;
                lcd.fill_r(px, y + 2, pw, 18, 4, tbg);
                lcd.text4(px + 5, y + 15, tag, &UI_12B, BG, tbg);
            });
        }

        if app.dirty(R_DIV, 1) {
            lcd.fill(0, DIV1_Y, W, 13, BG);
            lcd.fill(0, DIV2_Y, W, 14, BG);
            redraw_box!(false, lcd, (0, DIV1_Y, W, 13, BG), {
                draw_section_divider(lcd, DIV1_Y, b"CORE OPERATING");
                draw_section_divider(lcd, DIV2_Y, b"MORE & LAB");
            });
        }

        // 2x6 rounded-card grid (3 Core rows + 3 More & Lab rows; 6 row-pair dirty regions: `R_ROW + 0..6`)
        for r in 0..GRID_ROWS {
            let li = r * 2;
            let ri = li + 1;
            let l_sel = self.sel as usize == li;
            let r_sel = self.sel as usize == ri;
            let rh = Mix::new().n(r as u32).n(l_sel as u32).n(r_sel as u32).get();
            if app.dirty(R_ROW + r, rh) {
                let y = if r < 3 {
                    GRID1_Y + (r as i32) * ROW_PITCH
                } else {
                    GRID2_Y + ((r - 3) as i32) * ROW_PITCH
                };
                lcd.fill(0, y, W, ROW_PITCH, BG);
                draw_tile(lcd, COL_X[0], y, &ITEMS[li], l_sel);
                draw_tile(lcd, COL_X[1], y, &ITEMS[ri], r_sel);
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
                crate::hints!("1-9" "Open", "SIDE1" "Help", "0" "FM Home")
            }
        }
    }
}

struct HelpCard {
    head: &'static [u8],
    l1: &'static [u8],
    l2: &'static [u8],
}

struct HelpPage {
    title: &'static [u8],
    badge: &'static [u8],
    accent: u16,
    url: &'static [u8],
    cards: [HelpCard; 4],
}

static HELP_DATA: [HelpPage; 3] = [
    HelpPage {
        title: b"Web Console",
        badge: b"1 / 3",
        accent: BLUE,
        url: b"hiramfirmware.org/console",
        cards: [
            HelpCard { head: b"USB Connect",   l1: b"Plug K1 USB into Chrome/Edge,",  l2: b"then click Connect." },
            HelpCard { head: b"Rig Control",   l1: b"Tune HF/VHF/UHF, switch modes,", l2: b"CESSB, AGC, notch & CW." },
            HelpCard { head: b"Browser DSP",   l1: b"SSB+, FreeDV 700D/1600,",        l2: b"FT8+ (-19 dB) & LoTW log." },
            HelpCard { head: b"Flash & Patch", l1: b"Back up flash, load SSB patch,", l2: b"and update in browser." },
        ],
    },
    HelpPage {
        title: b"Remote Control",
        badge: b"2 / 3",
        accent: GREEN,
        url: b"Audio + TX over internet",
        cards: [
            HelpCard { head: b"Host at Home",  l1: b"Connect radio in Web Console",   l2: b"and start Remote Relay." },
            HelpCard { head: b"Operate Remote",l1: b"Open room link or code on",      l2: b"phone, tablet, or laptop." },
            HelpCard { head: b"Live Audio",    l1: b"Streams 12 kHz RX, waterfall,",  l2: b"SSB/FreeDV, CW & FT8." },
            HelpCard { head: b"USB CAT",       l1: b"Kenwood TS-480 CAT (ID020;)",    l2: b"for N1MM+ & WSJT-X." },
        ],
    },
    HelpPage {
        title: b"Android App",
        badge: b"3 / 3",
        accent: AMBER,
        url: b"Full Console on Android",
        cards: [
            HelpCard { head: b"No PC Needed",  l1: b"Plug radio into Android with",   l2: b"USB-OTG for field ops." },
            HelpCard { head: b"Full Console",  l1: b"Same UI: SSB, CW, FreeDV,",      l2: b"FT8+, waterfall & log." },
            HelpCard { head: b"Phased & Flash",l1: b"Multi-radio Phased RX",          l2: b"& built-in flasher." },
            HelpCard { head: b"Docs & Guides", l1: b"Visit hiramfirmware.org",        l2: b"for guides & updates." },
        ],
    },
];

#[inline(never)]
fn draw_help(app: &mut App, lcd: &mut impl Panel, page: u8) {
    let hp = &HELP_DATA[(page.saturating_sub(1) as usize).min(2)];
    let (title, badge, accent, url, cards) = (hp.title, hp.badge, hp.accent, hp.url, &hp.cards);

    if app.dirty(R_HDR, Mix::new().n(page as u32).get()) {
        lcd.fill(0, TOP_Y, W, 50, BG);
        redraw_box!(false, lcd, (0, TOP_Y, W, 50, BG), {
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
            lcd.fill(0, y, W, 54, BG);
            redraw_box!(false, lcd, (0, y, W, 54, BG), {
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

fn draw_section_divider(lcd: &mut impl Gfx, y: i32, label: &[u8]) {
    lcd.text4(6, y + 11, label, &UI_12, SUB, BG);
    let lw = text4_width(label, &UI_12);
    let rx = 12 + lw;
    if rx < W - 6 {
        lcd.fill(rx, y + 7, W - 6 - rx, 1, LINE);
    }
}

fn draw_tile(lcd: &mut impl Gfx, x: i32, y: i32, item: &HubItem, sel: bool) {
    let tile_bg = if item.secondary && !sel { BG } else { SURFACE };
    lcd.fill_r(x, y, TILE_W, TILE_H, 5, tile_bg);
    if sel {
        lcd.frame_r(x, y, TILE_W, TILE_H, 5, item.accent);
        lcd.fill_r(x + 2, y + 3, 4, TILE_H - 6, 1, item.accent);
    } else {
        lcd.frame_r(x, y, TILE_W, TILE_H, 5, LINE);
        let bar_col = if item.secondary { SUB } else { item.accent };
        lcd.fill_r(x + 2, y + 5, 3, TILE_H - 10, 1, bar_col);
    }

    // Key pill in top-right corner (`1-9`, `*`, `#`, `0`)
    let kb = [item.key];
    let bx = x + TILE_W - 20;
    let by = y + 2;
    let (fg, bg) = if sel { (BG, item.accent) } else { (SUB, BG) };
    lcd.fill_r(bx, by, 17, 17, 3, bg);
    lcd.text4_aligned(bx + 8, by + 13, Align::Center, &kb, &UI_12B, fg, bg);

    // Mode title + subtitle (`UI_12B` title + `UI_12` subtitle fit 37px with zero overlap/clip)
    let title_fg = if sel { item.accent } else if item.secondary { SUB } else { TEXT };
    let sub_fg = if sel { TEXT } else { SUB };
    lcd.text4(x + 9, y + 15, w::fit(item.name, &UI_12B, TILE_W - 31), &UI_12B, title_fg, tile_bg);
    lcd.text4(x + 9, y + 32, w::fit(item.sub, &UI_12, TILE_W - 14), &UI_12, sub_fg, tile_bg);
}

fn launch_tile(app: &mut App, tile: u8) {
    match tile {
        0 => app.open(Dest::Rtssb),
        1 => app.open(Dest::Rtcw),
        2 => launch_rad950(app, 1, PAGE_OPERATE, false), // FT8
        3 => launch_rad950(app, 2, PAGE_OPERATE, false), // JS8Call
        4 => launch_rad950(app, 3, PAGE_OPERATE, false), // WSPR
        5 => app.open(Dest::Satellites),                 // Satellites
        6 => {
            #[cfg(feature = "hiram-exp")]
            launch_rad950(app, 0, PAGE_OPERATE, false); // RAD950
            #[cfg(not(feature = "hiram-exp"))]
            app.open(Dest::AprsHeard);                  // APRS
        }
        7 => launch_rad950(app, 1, PAGE_AUX_TX, true),   // More Digi (FT4/BPSK/Hell/RTTY/QRSS/Polar)
        8 => launch_rad950(app, 4, PAGE_SCATTER, true),  // Scatter MS (MSK144/ISCAT/JT4/HSCW)
        9 => app.open(Dest::Contest),                    // Dedicated Contest Mode (Iono SID remains in FT8 # Menu)
        10 => app.open(Dest::Phased),                    // Phased Array Node
        _ => {
            app.open_screen(Screen::Home);               // Standard Ferrite Home
            app.show_toast(b"FM Home", b"Press BACK for Hiram Hub", false);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Sample;
    use ferrite_core::msg::{Device, LiveAll};
    use ferrite_ui::fb::FrameBuffer;
    use ferrite_ui::panel::H;

    #[test]
    fn hub_and_help_second_frame_is_completely_clean() {
        let mut app = App::new(crate::tests::set(), crate::tests::alert());
        let store = Sample::new();
        let live = LiveAll::default();
        let dev = Device::default();
        let mut fb = FrameBuffer::new();

        for help in [0u8, 1] {
            app.screen = Screen::HiramHub(HiramHubScr { sel: 0, help });
            app.redraw_all();
            app.render(&mut fb, &live, &dev, &store);
            // Fill framebuffer with a sentinel color, then render an identical second frame.
            // Any dirty-region slot collision (e.g. R_HDR/R_DIV vs R_ROW) would repaint and overwrite sentinel pixels.
            fb.fill(0, 0, W, H, 0xBEEF);
            app.render(&mut fb, &live, &dev, &store);
            let repainted = (0..H)
                .flat_map(|y| (0..W).map(move |x| (x, y)))
                .filter(|&(x, y)| fb.at(x, y) != 0xBEEF)
                .count();
            assert_eq!(repainted, 0, "steady-state frame repainted {repainted} pixels on HiramHub help={help}");
        }
    }
}
