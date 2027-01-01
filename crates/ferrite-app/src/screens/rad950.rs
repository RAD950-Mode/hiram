//! RAD950 HF weak-signal mode UI (`MENU 0 3 8`):
//! - **Operate** (`page = 0`): station header, UTC/GPS readiness, heard-stations activity list, Answer / Call CQ / Stop.
//! - **Active** (`page = 1`): in-progress CQ or QSO with plain-language next action and `Saved` status.
//! - **Setup** (`page = 2`): callsign, optional prefix/suffix (`1..=15`), GPS/manual grid, USB dial, signed RX offset, TX power, live preview.

use super::shared::*;
use super::{Cx, Hints, View};
use crate::chan::ChannelStore;
use crate::keys::{KeyEvent, Press};
#[cfg(feature = "hiram-exp")]
use crate::rad950_chat::{ChatDelivery, ChatDraft, ChatEndReason, ChatPhase};
use crate::rad950::{
    band_label, field_letters, AutoAnswer, ClockSource, CoopLink, CoopRxMode, GridSource, SavedContact, Rad950Store,
    RAD950_DIALS, WF_COLS, WF_ROWS,
};
use crate::{App, Screen};
use ferrite_core::freq::Freq10;
use ferrite_core::keys::Key;
use ferrite_core::msg::{LiveAll, ModeLive, RadioCmd};
#[cfg(feature = "hiram-exp")]
use ferrite_core::rad950::urad950::frame::decode_grid4;
#[cfg(feature = "hiram-exp")]
use ferrite_core::rad950::urad950::Callsign;
#[cfg(feature = "hiram-exp")]
use ferrite_core::rad950::{ActivityRow, OpMode, MAX_PEERS};
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

pub const PAGE_OPERATE: u8 = 0;
pub const PAGE_ACTIVE: u8 = 1;
pub const PAGE_SETUP: u8 = 2;
pub const PAGE_LOG: u8 = 3;
pub const PAGE_LOG_DETAIL: u8 = 4;
pub const PAGE_STATS: u8 = 5;
pub const PAGE_GRIDS_OVERVIEW: u8 = 6;
pub const PAGE_GRIDS_FIELD: u8 = 7;
pub const PAGE_CHAT: u8 = 8;
pub const PAGE_CHAT_REPLY: u8 = 9;
pub const PAGE_CHAT_PICK: u8 = 10;
pub const PAGE_CHAT_PREVIEW: u8 = 11;
pub const PAGE_CHAT_MORE: u8 = 12;
pub const PAGE_DISTRESS: u8 = 13;
pub const PAGE_OPERATE_MENU: u8 = 14;
pub const PAGE_RENDEZVOUS: u8 = 15;
pub const PAGE_WWV_SYNC: u8 = 16;
pub const PAGE_AUX_TX: u8 = 17;
pub const PAGE_DOPPLER: u8 = 18;
pub const PAGE_SCATTER: u8 = 19;
pub const PAGE_QUICK_KEYS: u8 = 20;

const OPERATE_ROWS: usize = 3;
const LOG_ROWS: usize = 6;
#[cfg(feature = "hiram-exp")]
const SETUP_ROWS: usize = 18;
#[cfg(not(feature = "hiram-exp"))]
const SETUP_ROWS: usize = 11;
const SETUP_VISIBLE: usize = 8;
const TOP_Y: i32 = w::SBAR_H;
/// Primary RAD950 band calling dials in ascending frequency order (`17m`, `15m`, `12m`, `10m`)
/// for top-encoder band switching on Operate / Active screens.
const BAND_DIAL_INDICES: [u8; 4] = [8, 6, 4, 0];

fn dial_band_slot(dial: Freq10) -> Option<i32> {
    if dial < 1_800_000 {
        None // 40m / 20m RX-only bands (not in the 4-band TX cycle)
    } else if dial < 2_000_000 {
        Some(0) // 17m
    } else if dial < 2_300_000 {
        Some(1) // 15m
    } else if dial < 2_650_000 {
        Some(2) // 12m
    } else {
        Some(3) // 10m
    }
}

fn step_rad950_band(app: &mut App, delta: i32) {
    if delta == 0 {
        return;
    }
    #[cfg(feature = "hiram-exp")]
    if app.rad950_host().is_some_and(|h| h.chat.is_open()) {
        app.show_toast(b"Chat active", b"End chat before QSY", false);
        return;
    }
    let ft8 = app.rad950_ft8_mode();
    let wspr = app.rad950_wspr_mode();
    let switched = if let Some(h) = app.rad950_host_mut() {
        if wspr {
            let n = crate::wspr::WSPR_DIALS.len() as i32;
            let next = (h.wspr.dial_idx as i32 + delta).rem_euclid(n) as u8;
            if next != h.wspr.dial_idx {
                h.wspr.dial_idx = next;
                h.wspr.stop();
                h.wspr.row_count = 0;
                Some(h.wspr.dial())
            } else {
                None
            }
        } else if ft8 {
            let n = crate::ft8::FT8_DIALS.len() as i32;
            let next = (h.ft8.dial_idx as i32 + delta).rem_euclid(n) as u8;
            if next != h.ft8.dial_idx {
                h.ft8.dial_idx = next;
                h.ft8.stop();
                h.ft8.row_count = 0;
                Some(h.ft8.dial())
            } else {
                None
            }
        } else {
            let next = match dial_band_slot(h.profile.dial()) {
                Some(cur) => (cur + delta).rem_euclid(BAND_DIAL_INDICES.len() as i32) as usize,
                // From RX-only 40m/20m: +1 steps up to 17m (0), -1 wraps to 10m (3).
                None => if delta > 0 { 0 } else { BAND_DIAL_INDICES.len() - 1 },
            };
            let new_idx = BAND_DIAL_INDICES[next];
            if h.profile.dial_idx != new_idx {
                h.profile.dial_idx = new_idx;
                h.profile_dirty = true;
                h.sync_engine_config();
                Some(h.profile.dial())
            } else {
                None
            }
        }
    } else {
        None
    };
    if let Some(dial) = switched {
        app.rad950_retune();
        if ft8 || wspr {
            if let Some(h) = app.rad950_host_mut() {
                if h.ft8.cal_corr.is_none_or(|(d, _)| d != dial) {
                    let _ = h.start_self_cal();
                }
            }
        }
        let mut sub = Buf::<32>::new();
        let _ = uwrite!(sub, "{} ", band_label(dial));
        push_khz3(&mut sub, dial);
        let _ = uwrite!(sub, " MHz");
        let title: &[u8] = if wspr {
            b"WSPR band"
        } else if app.rad950_js8_mode() {
            b"JS8 band"
        } else if ft8 {
            b"FT8 band"
        } else {
            b"RAD950 band"
        };
        app.show_toast(title, sub.as_bytes(), false);
    }
}

#[inline(never)]
fn draw_snr_badge(lcd: &mut impl Panel, y: i32, badge: &[u8], bcol: u16, snr: i8, dim: u16, bg: u16) {
    if !badge.is_empty() {
        lcd.text4(W - 72, y, badge, &UI_12, bcol, bg);
    }
    let mut right = Buf::<32>::new();
    let _ = uwrite!(right, "{}dB", snr);
    lcd.text4(W - 38, y, right.as_bytes(), &UI_12, dim, bg);
}

#[inline(never)]
fn draw_empty_listen(lcd: &mut impl Panel, y: i32, ssb_ok: bool, tag: &str, dial: Freq10) {
    if !ssb_ok {
        lcd.text4(8, y, b"NO SSB PATCH! RX deaf", &UI_12B, RED, BG);
    } else {
        let mut empty = Buf::<32>::new();
        let _ = uwrite!(empty, "Listening {} {} USB...", tag, band_label(dial));
        lcd.text4(8, y, empty.as_bytes(), &UI_12, DIM, BG);
    }
}

#[inline(never)]
fn toggle_wspr_or_auto_hunt(app: &mut App) {
    if app.rad950_wspr_mode() {
        if let Some(h) = app.rad950_host_mut() {
            h.wspr.duty = h.wspr.duty.next();
            let lbl = h.wspr.duty.label();
            app.show_toast(b"WSPR Duty", lbl.as_bytes(), false);
        }
    } else if app.rad950_host().is_some_and(|h| h.profile.coop_rx == CoopRxMode::Capture) {
        app.show_toast(b"Coop Capture", b"RX only mode", false);
    } else if let Some(h) = app.rad950_host_mut() {
        let next = h.auto_answer.next();
        h.set_auto_answer(next, 60);
        app.show_toast(b"Semi-Auto (1h)", next.label(), false);
    }
}

fn cycle_hf_mode(app: &mut App) {
    #[allow(unused_assignments)]
    let mut need_retune = false;
    let label: &'static [u8] = if let Some(h) = app.rad950_host_mut() {
        #[cfg(feature = "hiram-exp")]
        {
            h.engine.stop_session();
            h.clear_tx60();
            h.target_peer = None;
        }
        h.ft8.stop();
        h.ft8.row_count = 0;
        h.ft8.last_slot = u32::MAX;
        h.ft8.finish_sent_slot = u32::MAX;
        h.wspr.stop();
        h.wspr.row_count = 0;
        #[cfg(feature = "hiram-exp")]
        {
            if !h.ft8_mode && !h.wspr_mode && !h.profile.mode60 {
                h.profile.mode60 = true;
                b"60s Weak-Sig"
            } else if !h.ft8_mode && !h.wspr_mode && h.profile.mode60 {
                h.profile.mode60 = false;
                h.ft8_mode = true;
                h.ft8.js8_mode = false;
                need_retune = true;
                b"FT8 (15s GFSK)"
            } else if h.ft8_mode && !h.ft8.js8_mode {
                h.ft8.js8_mode = true;
                need_retune = true;
                b"JS8 (15s Chat)"
            } else if h.ft8_mode {
                h.ft8_mode = false;
                h.ft8.js8_mode = false;
                h.wspr_mode = true;
                need_retune = true;
                b"WSPR (2m 4-FSK)"
            } else {
                h.wspr_mode = false;
                h.profile.mode60 = false;
                need_retune = true;
                b"10s RAD950"
            }
        }
        #[cfg(not(feature = "hiram-exp"))]
        {
            if h.ft8_mode && !h.ft8.js8_mode {
                h.ft8.js8_mode = true;
                need_retune = true;
                b"JS8 (15s Chat)"
            } else if h.ft8_mode {
                h.ft8_mode = false;
                h.ft8.js8_mode = false;
                h.wspr_mode = true;
                need_retune = true;
                b"WSPR (2m 4-FSK)"
            } else {
                h.wspr_mode = false;
                h.ft8_mode = true;
                h.ft8.js8_mode = false;
                need_retune = true;
                b"FT8 (15s GFSK)"
            }
        }
    } else {
        return;
    };
    if need_retune {
        app.rad950_retune();
        if app.rad950_ft8_mode() || app.rad950_wspr_mode() {
            if let Some(h) = app.rad950_host_mut() {
                let d = h.active_dial();
                if h.ft8.cal_corr.is_none_or(|(cd, _)| cd != d) {
                    let _ = h.start_self_cal();
                }
            }
        }
    }
    app.show_toast(b"Digital Mode", label, false);
}

fn start_wspr_beacon(app: &mut App) -> bool {
    if app.rad950_host().is_some_and(|h| h.profile.coop_rx == CoopRxMode::Capture) {
        app.show_toast(b"Coop Capture", b"RX only mode", false);
        return false;
    }
    let mut err = 0u8; // 1=no call, 2=rx-only, 3=no grid
    let mut need_utc = false;
    if let Some(h) = app.rad950_host_mut() {
        let (g, _) = h.profile.effective_grid(h.gps_grid);
        let grid_ok = (b'A'..=b'R').contains(&g[0].to_ascii_uppercase())
            && (b'A'..=b'R').contains(&g[1].to_ascii_uppercase())
            && g[2].is_ascii_digit()
            && g[3].is_ascii_digit();
        if h.profile.call_len == 0 {
            err = 1;
        } else if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
            err = 2;
        } else if !grid_ok {
            err = 3;
        } else {
            h.wspr.start_beacon();
            need_utc = !h.utc_ready();
        }
    }
    match err {
        1 => { app.show_toast(b"Set callsign", b"Press * -> Setup", false); false }
        2 => { app.show_toast(b"RX Only", b"10m-17m TX only", false); false }
        3 => { app.show_toast(b"Set grid", b"GPS or * -> Setup grid", false); false }
        _ => {
            if need_utc {
                app.show_toast(b"Need UTC", b"GPS, WWV, OTA or USB", false);
            }
            true
        }
    }
}

fn open_ft8_free_text(app: &mut App, store: &impl ChannelStore) {
    if app.rad950_host().is_some_and(|h| h.profile.coop_rx == CoopRxMode::Capture) {
        app.show_toast(b"Coop Capture", b"RX only mode", false);
        return;
    }
    if app.rad950_host().is_some_and(|h| h.profile.call_len == 0) {
        app.show_toast(b"Set callsign", b"Press * -> Setup", false);
        return;
    }
    if app.rad950_host().is_some_and(|h| !crate::rad950::is_tx_allowed_dial(h.active_dial())) {
        app.show_toast(b"RX Only", b"20m/40m RX-only", false);
        return;
    }
    super::text::open(app, super::text::TextFor::Ft8FreeText, store);
}

/// RAD950 screen state (`8` bytes, fits inside `Screen` without growing it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rad950Scr {
    pub page: u8,
    pub sel: u8,
    pub top: u8,
    pub field: u16,
    pub sub: u8,
}

impl Rad950Scr {
    pub const OPERATE: Self = Self { page: PAGE_OPERATE, sel: 0, top: 0, field: 0, sub: 0 };
    pub const ACTIVE: Self = Self { page: PAGE_ACTIVE, sel: 0, top: 0, field: 0, sub: 0 };
    pub const SETUP: Self = Self { page: PAGE_SETUP, sel: 0, top: 0, field: 0, sub: 0 };
    pub const LOG: Self = Self { page: PAGE_LOG, sel: 0, top: 0, field: 0, sub: 0 };
    pub const STATS: Self = Self { page: PAGE_STATS, sel: 0, top: 0, field: 0, sub: 0 };
    /// Default cursor on `FN` (`lon_f = 5, lat_f = 13 -> 5 * 18 + 13 = 103`).
    pub const GRIDS: Self = Self { page: PAGE_GRIDS_OVERVIEW, sel: 0, top: 0, field: 103, sub: 31 };
    pub const CHAT: Self = Self { page: PAGE_CHAT, sel: 0, top: 0, field: 0, sub: 0 };
    pub const CHAT_REPLY: Self = Self { page: PAGE_CHAT_REPLY, sel: 0, top: 0, field: 0, sub: 0 };
    pub const CHAT_PREVIEW: Self = Self { page: PAGE_CHAT_PREVIEW, sel: 0, top: 0, field: 0, sub: 0 };
}

/// `MENU 0 3 8`: open RAD950; refused while transmitting or repeating.
pub fn open(app: &mut App) -> Screen {
    if app.radio.keyed.is_some() || app.radio.mode == super::activity::Mode::Xb {
        app.show_toast(
            b"RAD950",
            if app.radio.keyed.is_some() { b"not keyed" } else { b"stop repeater first" },
            false,
        );
        return app.screen;
    }
    if !app.radio.ssb_patch {
        app.show_toast(b"NO SSB PATCH", b"Install via Console", false);
    }
    if app.set.callsign.0[0] != 0 {
        let end = app.set.callsign.0.iter().position(|&b| b == 0).unwrap_or(app.set.callsign.0.len());
        let call = app.set.callsign.0;
        if let Some(h) = app.rad950_host_mut() {
            if h.profile.call_len == 0 {
                h.profile.set_base_call(&call[..end]);
                h.sync_engine_config();
            }
        }
    }
    Screen::Rad950(Rad950Scr::OPERATE)
}

pub fn page_id(s: &Rad950Scr) -> &'static str {
    match s.page {
        PAGE_OPERATE => "rad950.operate",
        PAGE_ACTIVE => "rad950.active",
        PAGE_SETUP => "rad950.setup",
        PAGE_LOG => "rad950.log",
        PAGE_LOG_DETAIL => "rad950.log_detail",
        PAGE_STATS => "rad950.stats",
        PAGE_GRIDS_OVERVIEW => "rad950.grids",
        PAGE_GRIDS_FIELD => "rad950.grids_field",
        PAGE_CHAT => "rad950.chat",
        PAGE_CHAT_REPLY => "rad950.chat_reply",
        PAGE_CHAT_PICK => "rad950.chat_pick",
        PAGE_CHAT_PREVIEW => "rad950.chat_preview",
        PAGE_CHAT_MORE => "rad950.chat_more",
        PAGE_DISTRESS => "rad950.distress",
        PAGE_OPERATE_MENU => "rad950.menu",
        PAGE_RENDEZVOUS => "rad950.rendezvous",
        PAGE_WWV_SYNC => "rad950.wwv",
        PAGE_AUX_TX => "rad950.aux_tx",
        PAGE_DOPPLER => "rad950.doppler",
        PAGE_SCATTER => "rad950.scatter",
        PAGE_QUICK_KEYS => "rad950.quick_keys",
        _ => "rad950.operate",
    }
}

const CYAN: u16 = BLUE;
const MAGENTA: u16 = VIOLET;

fn grid_band_opt(sel: u8) -> Option<u8> {
    match sel % 5 {
        1 => Some(10),
        2 => Some(12),
        3 => Some(15),
        4 => Some(17),
        _ => None,
    }
}

fn grid_band_color(sel: u8) -> u16 {
    match sel % 5 {
        1 => AMBER,   // 10m
        2 => CYAN,    // 12m
        3 => GREEN,   // 15m
        4 => MAGENTA, // 17m
        _ => GREEN,   // All bands
    }
}

#[inline(never)]
fn draw_band_pills(lcd: &mut impl Panel, y: i32, active_sel: u8) {
    const TAGS: [&[u8]; 5] = [b"All", b"10m", b"12m", b"15m", b"17m"];
    let cur = (active_sel % 5) as usize;
    for (i, &tag) in TAGS.iter().enumerate() {
        let bx = 8 + i as i32 * 45;
        let on = i == cur;
        let pbg = if on { grid_band_color(i as u8) } else { SURFACE };
        let pfg = if on { BLUE_FG } else { SUB };
        lcd.fill(bx, y, 42, 17, pbg);
        lcd.text4(bx + 8, y + 13, tag, &UI_12B, pfg, pbg);
    }
}

#[inline(never)]
fn map_base_px(mx: usize, my: usize, on_grid: bool) -> u16 {
    use crate::world_map::{is_coast, is_land};
    const OCEAN: u16 = 0x000A;
    const LAND: u16 = 0x19C4;
    const COAST: u16 = 0x3A68;
    const GRID_O: u16 = 0x0863;
    const GRID_L: u16 = 0x2A26;
    let land = is_land(mx, my);
    if on_grid {
        if land { GRID_L } else { GRID_O }
    } else if land {
        if is_coast(mx, my) { COAST } else { LAND }
    } else {
        OCEAN
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn blit_grids_world(
    lcd: &mut impl Panel,
    mx0: i32,
    my0: i32,
    mw: usize,
    mh: usize,
    mask: &[u32; 11],
    home_field: Option<u16>,
    sel_lon: usize,
    sel_lat: usize,
    accent: u16,
) {
    use crate::world_map::{MAP_H, MAP_W};
    let (ry0, ry1) = lcd.rows();
    let py_start = (ry0 - my0).clamp(0, mh as i32) as usize;
    let py_end = (ry1 - my0).clamp(0, mh as i32) as usize;
    if py_start >= py_end {
        return;
    }
    lcd.window(mx0, my0 + py_start as i32, mx0 + mw as i32 - 1, my0 + py_end as i32 - 1);
    let mut line = [0x000Au16; 216];
    for py in py_start..py_end {
        let lat_f = 17 - (py / 9).min(17);
        let fy_in = py % 9;
        let my = (py * MAP_H) / mh;
        for (px, dst) in line.iter_mut().enumerate() {
            let lon_f = (px / 12).min(17);
            let fx_in = px % 12;
            let mx = (px * MAP_W) / mw;
            let mut c = map_base_px(mx, my, fx_in == 0 || fy_in == 0);
            let idx = lon_f * 18 + lat_f;
            let worked = (mask[idx / 32] & (1u32 << (idx % 32))) != 0;
            if worked && (2..=9).contains(&fx_in) && (2..=6).contains(&fy_in) {
                c = accent;
            }
            if home_field == Some(idx as u16) && (5..=6).contains(&fx_in) && (4..=5).contains(&fy_in) {
                c = WHITE;
            }
            if lon_f == sel_lon && lat_f == sel_lat {
                if fx_in == 0 || fx_in == 11 || fy_in == 0 || fy_in == 8 {
                    c = AMBER;
                } else if fx_in == 1 || fx_in == 10 || fy_in == 1 || fy_in == 7 {
                    c = WHITE;
                }
            }
            *dst = c;
        }
        lcd.push_buf(&line);
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn blit_grids_region(
    lcd: &mut impl Panel,
    app: &App,
    mx0: i32,
    my0: i32,
    mw: usize,
    mh: usize,
    band_opt: Option<u8>,
    start_lon: usize,
    start_lat: usize,
    sel_lon: usize,
    sel_lat: usize,
    accent: u16,
) {
    use crate::world_map::{MAP_H, MAP_W};
    let (ry0, ry1) = lcd.rows();
    let py_start = (ry0 - my0).clamp(0, mh as i32) as usize;
    let py_end = (ry1 - my0).clamp(0, mh as i32) as usize;
    if py_start >= py_end {
        return;
    }
    let mut sq_worked = [[0u32; 4]; 36];
    if let Some(host) = app.rad950_host() {
        for dl in 0..6usize {
            for db in 0..6usize {
                let fi = ((start_lon + dl) * 18 + (start_lat + db)) as u16;
                let sqs = host.store.field_squares_for_band(fi, band_opt);
                for (s, &cnt) in sqs.iter().enumerate() {
                    if cnt > 0 {
                        sq_worked[dl * 6 + db][s / 32] |= 1u32 << (s % 32);
                    }
                }
            }
        }
    }
    lcd.window(mx0, my0 + py_start as i32, mx0 + mw as i32 - 1, my0 + py_end as i32 - 1);
    let mut line = [0x000Au16; 216];
    for py in py_start..py_end {
        let row_f = 5 - (py / 27).min(5);
        let lat_f = start_lat + row_f;
        let fy_in = py % 27;
        let lat_s = 9 - ((fy_in * 10) / 27).min(9);
        let my = (((17 - lat_f) * 4 * 27 + fy_in * 4) / 27).min(MAP_H - 1);
        for (px, dst) in line.iter_mut().enumerate() {
            let col_f = (px / 36).min(5);
            let lon_f = start_lon + col_f;
            let fx_in = px % 36;
            let lon_s = ((fx_in * 10) / 36).min(9);
            let mx = ((lon_f * 8 * 36 + fx_in * 8) / 36).min(MAP_W - 1);
            let mut c = map_base_px(mx, my, fx_in == 0 || fy_in == 0);
            let sq_i = lon_s * 10 + lat_s;
            if (sq_worked[col_f * 6 + row_f][sq_i / 32] & (1u32 << (sq_i % 32))) != 0 {
                c = accent;
            }
            if lon_f == sel_lon && lat_f == sel_lat {
                if fx_in <= 1 || fx_in >= 34 || fy_in <= 1 || fy_in >= 25 {
                    c = AMBER;
                } else if fx_in == 2 || fx_in == 33 || fy_in == 2 || fy_in == 24 {
                    c = WHITE;
                }
            }
            *dst = c;
        }
        lcd.push_buf(&line);
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn blit_grids_field(
    lcd: &mut impl Panel,
    gx: i32,
    gy: i32,
    mw: usize,
    mh: usize,
    field: u16,
    sqs: &[u16; 100],
    sel_sq: usize,
    accent: u16,
) {
    use crate::world_map::{MAP_H, MAP_W};
    let lon_f = (field / 18).min(17) as usize;
    let lat_f = (field % 18).min(17) as usize;
    let (ry0, ry1) = lcd.rows();
    let py_start = (ry0 - gy).clamp(0, mh as i32) as usize;
    let py_end = (ry1 - gy).clamp(0, mh as i32) as usize;
    if py_start >= py_end {
        return;
    }
    lcd.window(gx, gy + py_start as i32, gx + mw as i32 - 1, gy + py_end as i32 - 1);
    let mut line = [0x000Au16; 200];
    for py in py_start..py_end {
        let bs = 9 - (py / 16).min(9);
        let sy_in = py % 16;
        let my = (((17 - lat_f) * 4 * mh + py * 4) / mh).min(MAP_H - 1);
        for (px, dst) in line.iter_mut().enumerate() {
            let ls = (px / 20).min(9);
            let sx_in = px % 20;
            let mx = ((lon_f * 8 * mw + px * 8) / mw).min(MAP_W - 1);
            let mut c = map_base_px(mx, my, sx_in == 0 || sy_in == 0);
            let idx = ls * 10 + bs;
            if sqs[idx] > 0 && (3..=16).contains(&sx_in) && (3..=12).contains(&sy_in) {
                c = accent;
            }
            if idx == sel_sq {
                if sx_in == 0 || sx_in == 19 || sy_in == 0 || sy_in == 15 {
                    c = AMBER;
                } else if sx_in == 1 || sx_in == 18 || sy_in == 1 || sy_in == 14 {
                    c = WHITE;
                }
            }
            *dst = c;
        }
        lcd.push_buf(&line);
    }
}

#[inline(never)]
fn draw_tx_flag(lcd: &mut impl Panel, x: i32, y: i32) {
    lcd.fill(x, y, 28, 16, RED);
    lcd.text4(x + 6, y + 12, b"TX", &UI_12B, BLUE_FG, RED);
}

#[inline(never)]
fn draw_mon_flag(lcd: &mut impl Panel, x: i32, y: i32) {
    lcd.fill(x, y, 36, 16, GREEN);
    lcd.text4(x + 4, y + 12, b"MON", &UI_12B, BG, GREEN);
}

/// Crisp 16x16 status icon for a call-list row:
/// - Worked station: green checkmark badge (with amber/cyan corner pip if it earned a New Grid / New Band Grid)
/// - Unworked New Grid (all-time): gold 4-point star
/// - Unworked New Band Grid: cyan plus/target icon
/// - Normal unworked: subtle hollow square
#[cfg(feature = "hiram-exp")]
#[inline(never)]
fn draw_peer_icon(
    lcd: &mut impl Panel,
    x: i32,
    y: i32,
    st: crate::rad950::PeerCallStatus,
    selected: bool,
) {
    use crate::rad950::GridAward;
    if st.worked {
        let box_col = if selected { WHITE } else { GREEN };
        let chk_col = BG;
        lcd.fill(x, y, 15, 15, box_col);
        // Checkmark stroke inside the 15x15 badge
        lcd.fill(x + 3, y + 7, 2, 2, chk_col);
        lcd.fill(x + 5, y + 9, 2, 2, chk_col);
        lcd.fill(x + 7, y + 7, 2, 2, chk_col);
        lcd.fill(x + 9, y + 5, 2, 2, chk_col);
        lcd.fill(x + 11, y + 3, 2, 2, chk_col);
        // Corner pip indicating New Grid (amber) or New Band Grid (cyan) earned by this QSO
        match st.award {
            GridAward::NewGrid => lcd.fill(x + 11, y, 4, 4, AMBER),
            GridAward::NewBandGrid => lcd.fill(x + 11, y, 4, 4, CYAN),
            GridAward::None => {}
        }
    } else {
        match st.award {
            GridAward::NewGrid => {
                // Bright gold 4-point star (needed all-time grid!)
                let col = if selected { WHITE } else { AMBER };
                lcd.fill(x + 6, y + 1, 3, 13, col);
                lcd.fill(x + 1, y + 6, 13, 3, col);
                lcd.fill(x + 4, y + 4, 7, 7, col);
            }
            GridAward::NewBandGrid => {
                // Bright cyan plus inside frame (needed on this band!)
                let col = if selected { WHITE } else { CYAN };
                lcd.fill(x + 2, y + 2, 11, 1, col);
                lcd.fill(x + 2, y + 12, 11, 1, col);
                lcd.fill(x + 2, y + 2, 1, 11, col);
                lcd.fill(x + 12, y + 2, 1, 11, col);
                lcd.fill(x + 6, y + 4, 3, 7, col);
                lcd.fill(x + 4, y + 6, 7, 3, col);
            }
            GridAward::None => {
                let col = if selected { BLUE_FG } else { DIM };
                lcd.fill(x + 4, y + 4, 7, 1, col);
                lcd.fill(x + 4, y + 10, 7, 1, col);
                lcd.fill(x + 4, y + 4, 1, 7, col);
                lcd.fill(x + 10, y + 4, 1, 7, col);
            }
        }
    }
}

#[inline(never)]
fn toast_wspr_dbm(app: &mut App) {
    if let Some(h) = app.rad950_host_mut() {
        let dbm = h.wspr.cycle_dbm();
        let mut b = Buf::<32>::new();
        let _ = uwrite!(b, "{} dBm", dbm);
        app.show_toast(b"WSPR Power", b.as_bytes(), false);
    }
}

#[inline(never)]
fn toast_clear_tx(app: &mut App, title: &'static [u8], hz: u16) {
    let mut b = Buf::<16>::new();
    let _ = uwrite!(b, "Clear TX: {}Hz", hz);
    app.show_toast(title, b.as_bytes(), false);
}

#[inline(never)]
fn fmt_khz3(dial: Freq10) -> ([u8; 10], usize) {
    let mut out = [0u8; 10];
    let mut n = 0usize;
    let mhz = dial / 100_000;
    let khz = (dial % 100_000) / 100;
    if mhz >= 100 {
        out[n] = b'0' + ((mhz / 100) % 10) as u8;
        n += 1;
    }
    if mhz >= 10 {
        out[n] = b'0' + ((mhz / 10) % 10) as u8;
        n += 1;
    }
    out[n] = b'0' + (mhz % 10) as u8;
    out[n + 1] = b'.';
    out[n + 2] = b'0' + (khz / 100) as u8;
    out[n + 3] = b'0' + ((khz / 10) % 10) as u8;
    out[n + 4] = b'0' + (khz % 10) as u8;
    (out, n + 5)
}

fn push_khz3<const N: usize>(b: &mut Buf<N>, dial: Freq10) {
    let (buf, len) = fmt_khz3(dial);
    b.push(&buf[..len]);
}

#[cfg(feature = "hiram-exp")]
fn empty_row() -> ActivityRow {
    ActivityRow {
        peer: Callsign::from_raw(0).unwrap(),
        suffix: 0,
        grid4: ferrite_core::rad950::urad950::GRID_UNKNOWN,
        snr_db: 0,
        last_seen_slot: 0,
        window: 0,
        owed_reply: None,
        logged: false,
    }
}

#[cfg(feature = "hiram-exp")]
fn plain_qso_action(
    mode: OpMode,
    owed: Option<bool>,
    tx_frame_kind: u8,
    logged: bool,
    tx_active: bool,
    saved_ack: bool,
) -> &'static [u8] {
    if tx_active {
        return match tx_frame_kind {
            2 => b"Sending report",
            3 => b"Sending R+RX",
            1 => b"Transmitting CQ",
            4 => b"Sending message",
            _ => match (mode, owed) {
                (_, Some(false)) => b"Sending report",
                (_, Some(true)) => b"Sending R+RX",
                (OpMode::Pounce, None) => b"Sending report",
                (OpMode::AutoCq { .. }, None) => b"Transmitting CQ",
                (OpMode::Monitor, None) => b"Transmitting",
            },
        };
    }
    if logged {
        return if saved_ack { b"Saved to flash log" } else { b"Complete - saving" };
    }
    match (mode, owed) {
        (OpMode::Monitor, _) => b"Listening (RX only)",
        (_, Some(false)) => b"Sending report next slot",
        (_, Some(true)) => b"Sending R+RX next slot",
        (OpMode::AutoCq { .. }, None) => b"Calling CQ next slot",
        (OpMode::Pounce, None) => b"Waiting for reply",
    }
}

impl View for Rad950Scr {
    fn name(self) -> &'static str {
        match self.page {
            PAGE_ACTIVE => "RAD950 QSO",
            PAGE_SETUP => "RAD950 Setup",
            PAGE_LOG | PAGE_LOG_DETAIL => "RAD950 Log",
            PAGE_STATS => "RAD950 Stats",
            PAGE_GRIDS_OVERVIEW | PAGE_GRIDS_FIELD => "RAD950 Grids",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT => "RAD950 Chat",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_REPLY => "RAD950 Reply",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PICK => "RAD950 Pick",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PREVIEW => "RAD950 Send",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_MORE => "RAD950 More",
            #[cfg(feature = "hiram-exp")]
            PAGE_DISTRESS => "RAD950 Distress",
            PAGE_OPERATE_MENU => "RAD950 Menu",
            #[cfg(feature = "hiram-exp")]
            PAGE_RENDEZVOUS => "RAD950 Rendezvous",
            PAGE_WWV_SYNC => "WWV/CHU Time Sync",
            PAGE_AUX_TX => "Digital QSO",
            PAGE_DOPPLER => "Iono Doppler / SID",
            PAGE_SCATTER => "Scatter MS",
            _ => "RAD950",
        }
    }

    fn title(self, app: &App, b: &mut Buf<10>) {
        let ft8 = app.rad950_ft8_mode();
        let js8 = app.rad950_js8_mode();
        let wspr = app.rad950_wspr_mode();
        let t: &[u8] = match self.page {
            PAGE_ACTIVE => if wspr { b"WSPR TX" } else if js8 { b"JS8 TX" } else if ft8 { b"FT8 QSO" } else { b"RAD QSO" },
            PAGE_SETUP => b"RAD SET",
            PAGE_LOG | PAGE_LOG_DETAIL => b"RAD LOG",
            PAGE_STATS => b"RAD STAT",
            PAGE_GRIDS_OVERVIEW | PAGE_GRIDS_FIELD => b"RAD MAP",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT => b"RAD CHAT",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_REPLY => b"REPLY",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PICK => b"PICK",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PREVIEW => b"SEND",
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_MORE => b"MORE",
            #[cfg(feature = "hiram-exp")]
            PAGE_DISTRESS => if js8 { b"JS8 SOS" } else if ft8 { b"FT8 SOS" } else { b"DISTRESS" },
            PAGE_OPERATE_MENU => if wspr { b"WSPR MENU" } else if js8 { b"JS8 MENU" } else if ft8 { b"FT8 MENU" } else { b"RAD MENU" },
            #[cfg(feature = "hiram-exp")]
            PAGE_RENDEZVOUS => b"RENDEZV",
            PAGE_WWV_SYNC => b"WWV SYNC",
            PAGE_AUX_TX => b"DIGI QSO",
            PAGE_DOPPLER => b"DOPPLER",
            PAGE_SCATTER => b"SCATTER",
            PAGE_QUICK_KEYS => b"QUICK KEYS",
            _ => if wspr { b"WSPR" } else if js8 { b"JS8" } else if ft8 { b"FT8" } else { b"RAD950" },
        };
        b.set(t);
    }

    fn own_arrows(self) -> bool {
        true
    }

    fn own_side1(self) -> bool {
        true
    }

    fn key(self, app: &mut App, e: KeyEvent, store: &impl ChannelStore) {
        if e.key == Key::Side(1) {
            if e.press == Press::Short {
                if self.page == PAGE_QUICK_KEYS {
                    app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                } else {
                    let on = app.rad950_toggle_monitor();
                    app.show_toast(b"RAD950 Monitor", if on { b"Speaker ON" } else { b"Speaker OFF" }, false);
                }
            } else if e.press == Press::Long && self.page == PAGE_OPERATE {
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_QUICK_KEYS, sel: 0, top: 0, field: 0, sub: 0 });
            }
            return;
        }
        if !matches!(e.press, Press::Short | Press::Repeat) {
            return;
        }
        match self.page {
            PAGE_OPERATE => self.key_operate(app, e.key, store),
            PAGE_ACTIVE => self.key_active(app, e.key, store),
            PAGE_SETUP => self.key_setup(app, e.key, store),
            PAGE_LOG => self.key_log(app, e.key),
            PAGE_LOG_DETAIL => self.key_log_detail(app, e.key),
            PAGE_STATS => self.key_stats(app, e.key),
            PAGE_GRIDS_OVERVIEW => self.key_grids_overview(app, e.key),
            PAGE_GRIDS_FIELD => self.key_grids_field(app, e.key),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT => self.key_chat(app, e.key),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_REPLY => self.key_chat_reply(app, e.key, store),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PICK => self.key_chat_pick(app, e.key),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PREVIEW => self.key_chat_preview(app, e.key),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_MORE => self.key_chat_more(app, e.key),
            #[cfg(feature = "hiram-exp")]
            PAGE_DISTRESS => self.key_distress(app, e.key),
            PAGE_OPERATE_MENU => self.key_operate_menu(app, e.key, store),
            #[cfg(feature = "hiram-exp")]
            PAGE_RENDEZVOUS => self.key_rendezvous(app, e.key),
            PAGE_WWV_SYNC => self.key_wwv_sync(app, e.key),
            PAGE_AUX_TX => self.key_aux_tx(app, e.key),
            PAGE_DOPPLER => self.key_doppler(app, e.key),
            PAGE_SCATTER => self.key_scatter(app, e.key),
            PAGE_QUICK_KEYS => {
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
            }
            _ => app.screen = Screen::Rad950(Rad950Scr::OPERATE),
        }
    }

    fn knob(self, app: &mut App, delta: i32, store: &impl ChannelStore) {
        if delta == 0 {
            return;
        }
        // On Operate / Active, turning the top encoder switches between the 4 RAD-950 bands (17m / 15m / 12m / 10m).
        if matches!(self.page, PAGE_OPERATE | PAGE_ACTIVE) {
            step_rad950_band(app, delta);
            return;
        }
        if self.page == PAGE_SCATTER {
            let k = if delta > 0 { Key::Right } else { Key::Left };
            self.key_scatter(app, k);
            return;
        }
        let k = if delta > 0 { Key::Down } else { Key::Up };
        for _ in 0..delta.unsigned_abs().min(8) {
            self.key(app, KeyEvent { key: k, press: Press::Short }, store);
        }
    }

    #[allow(unused_mut)]
    fn ptt(mut self, app: &mut App, down: bool) {
        if self.page == PAGE_AUX_TX {
            if let Some(h) = app.rad950_host_mut() {
                if h.is_polar_mic_selected() {
                    if down {
                        if !h.aux_tx_active {
                            h.start_aux_tx();
                        }
                    } else if h.aux_tx_active {
                        h.abort_aux_tx();
                    }
                } else if down {
                    if h.aux_tx_active {
                        h.abort_aux_tx();
                    } else {
                        h.start_aux_tx();
                    }
                }
                app.screen = Screen::Rad950(self);
                return;
            }
        }
        if self.page == PAGE_SCATTER {
            if down {
                if let Some(h) = app.rad950_host_mut() {
                    if h.tx_in_flight {
                        h.stop_scatter_tx();
                    } else {
                        h.start_scatter_tx();
                    }
                }
                app.screen = Screen::Rad950(self);
            }
            return;
        }
        #[cfg(not(feature = "hiram-exp"))]
        {
            if down {
                app.show_toast(b"Digital active", b"Use 1/OK to TX", false);
            }
            return;
        }
        #[cfg(feature = "hiram-exp")]
        {
        if self.page != PAGE_DISTRESS {
            // Never close RAD950 or jump to FM voice when PTT is pressed inside RAD950.
            if down {
                app.show_toast(b"RAD950 active", b"Use 1/OK to TX", false);
            }
            return;
        }
        // On the Distress screen, PTT never keys FM voice; after confirmation (`field == 1`),
        // require 3 consecutive PTT presses, holding the 3rd press for 700 ms to initiate TX.
        if self.field == 0 {
            return;
        }
        let now = app.now;
        if down {
            if self.top < 3 {
                self.top += 1;
            }
            if self.top == 3 {
                if let Some(h) = app.rad950_host_mut() {
                    h.chat.distress.ptt_hold_start_ms = Some(now);
                }
            }
        } else if self.top == 3 {
            // Released before the 700 ms hold completed: step back to 2/3 so a quick tap cannot fire.
            self.top = 2;
            if let Some(h) = app.rad950_host_mut() {
                h.chat.distress.ptt_hold_start_ms = None;
            }
        }
        app.screen = Screen::Rad950(self);
        }
    }

    fn tick(self, app: &mut App, _live: &LiveAll) {
        // Play optional new-one heard (`1`) or new-one worked (`2`) chime.
        let chime = app.rad950_host_mut().map_or(0, |h| core::mem::replace(&mut h.pending_chime, 0));
        if chime != 0 {
            app.out.push(RadioCmd::Chime { sound: chime, level: app.set.msg_level() });
        }
        #[cfg(feature = "hiram-exp")]
        {
        // Apply pending Chat auto-QSY (on Accept), auto-return (on End), or Rendezvous band hop.
        if app.rad950_host_mut().is_some_and(|h| h.chat.take_retune() || h.rdv.take_retune()) {
            app.rad950_retune();
        }
        if self.page != PAGE_DISTRESS || self.field != 1 || self.top < 3 {
            return;
        }
        let now = app.now;
        let held_ok = app
            .rad950_host()
            .and_then(|h| h.chat.distress.ptt_hold_start_ms)
            .is_some_and(|t0| now.wrapping_sub(t0) >= 700);
        if !held_ok {
            return;
        }
        let (armed, ft8_sos) = if let Some(h) = app.rad950_host_mut() {
            h.chat.distress.ptt_hold_start_ms = None;
            if let Some(me) = h.profile.callsign() {
                let (g4_bytes, _) = h.profile.effective_grid(h.gps_grid);
                if h.ft8_mode {
                    let mut cb = [0u8; 6];
                    let cn = me.decode(&mut cb);
                    let cur = h.utc_sec / 15;
                    h.ft8.start_sos(&cb[..cn], &g4_bytes, cur);
                    (true, true)
                } else {
                    h.chat.distress.arm_tx(me, &h.profile);
                    (true, false)
                }
            } else {
                (false, false)
            }
        } else {
            (false, false)
        };
        let ret_screen = if ft8_sos {
            Rad950Scr::ACTIVE
        } else if self.sub == 1 {
            Rad950Scr::CHAT
        } else {
            Rad950Scr::OPERATE
        };
        if armed {
            app.show_toast(
                b"DISTRESS",
                if ft8_sos { b"FT8 SOS beacon armed" } else { b"Alert queued next slot" },
                false,
            );
            app.screen = Screen::Rad950(ret_screen);
        } else {
            app.show_toast(b"DISTRESS", b"Set callsign first", false);
            app.screen = Screen::Rad950(Rad950Scr { field: 0, top: 0, ..self });
        }
        }
    }

    fn render(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        app.page(lcd, self.page);
        match self.page {
            PAGE_OPERATE => self.draw_operate(app, lcd, cx.live),
            PAGE_ACTIVE => self.draw_active(app, lcd, cx.live),
            PAGE_SETUP => self.draw_setup(app, lcd),
            PAGE_LOG => self.draw_log(app, lcd),
            PAGE_LOG_DETAIL => self.draw_log_detail(app, lcd),
            PAGE_STATS => self.draw_stats(app, lcd),
            PAGE_GRIDS_OVERVIEW => self.draw_grids_overview(app, lcd),
            PAGE_GRIDS_FIELD => self.draw_grids_field(app, lcd),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT => self.draw_chat(app, lcd, cx.live),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_REPLY => self.draw_chat_reply(app, lcd),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PICK => self.draw_chat_pick(app, lcd),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PREVIEW => self.draw_chat_preview(app, lcd),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_MORE => self.draw_chat_more(app, lcd),
            #[cfg(feature = "hiram-exp")]
            PAGE_DISTRESS => self.draw_distress(app, lcd),
            PAGE_OPERATE_MENU => self.draw_operate_menu(app, lcd),
            #[cfg(feature = "hiram-exp")]
            PAGE_RENDEZVOUS => self.draw_rendezvous(app, lcd, cx.live),
            PAGE_WWV_SYNC => self.draw_wwv_sync(app, lcd),
            PAGE_AUX_TX => self.draw_aux_tx(app, cx.live.tx.mic, lcd),
            PAGE_DOPPLER => self.draw_doppler(app, lcd),
            PAGE_SCATTER => self.draw_scatter(app, lcd, cx.live),
            PAGE_QUICK_KEYS => self.draw_quick_keys(app, lcd),
            _ => self.draw_operate(app, lcd, cx.live),
        }
    }

    fn hints(self, app: &App) -> Hints {
        match self.page {
            PAGE_OPERATE => {
                let wspr_on = app.rad950_wspr_mode();
                let tx_busy = app.rad950_host().is_some_and(|h| {
                    if h.wspr_mode {
                        h.wspr.beacon_on
                    } else if h.ft8_mode {
                        h.ft8.stage != crate::ft8::Ft8Stage::Idle
                    } else {
                        #[cfg(feature = "hiram-exp")]
                        { !matches!(h.engine.mode(), OpMode::Monitor) }
                        #[cfg(not(feature = "hiram-exp"))]
                        { false }
                    }
                });
                #[cfg(feature = "hiram-exp")]
                let chat_open = app.rad950_host().is_some_and(|h| h.chat.is_open());
                #[cfg(not(feature = "hiram-exp"))]
                let chat_open = false;
                let tx_ok = app.rad950_host().is_none_or(|h| crate::rad950::is_tx_allowed_dial(h.active_dial()));
                if chat_open {
                    crate::hints!("OK" "Chat", "#" "Menu", "0" "Stop")
                } else if tx_busy {
                    crate::hints!("0" "Stop", "#" "Menu", LR "Band")
                } else if !tx_ok {
                    crate::hints!("RX" "ONLY", LR "Band", "#" "Menu")
                } else if wspr_on {
                    crate::hints!("1" "Bcn", "6" "Duty", "#" "Menu")
                } else {
                    crate::hints!("OK" "Answer", "1" "CQ", "#" "Menu")
                }
            }
            PAGE_ACTIVE => {
                if app.rad950_wspr_mode() {
                    let bcn = app.rad950_host().is_some_and(|h| h.wspr.beacon_on);
                    if bcn {
                        crate::hints!("0" "Stop", "6" "Duty", "BACK" "List")
                    } else {
                        crate::hints!("1" "Bcn", "6" "Duty", "BACK" "List")
                    }
                } else if app.rad950_ft8_mode() {
                    let ft8_idle = app.rad950_host().is_some_and(|h| h.ft8.stage == crate::ft8::Ft8Stage::Idle);
                    if ft8_idle {
                        crate::hints!("1" "CQ", "9" "Txt", "BACK" "List")
                    } else {
                        crate::hints!("0" "Stop", "9" "Txt", "BACK" "List")
                    }
                } else {
                    #[cfg(feature = "hiram-exp")]
                    {
                        let is_mon = app.rad950_host().is_some_and(|h| matches!(h.engine.mode(), OpMode::Monitor));
                        if app.rad950_host().is_some_and(|h| h.saved_ack && h.last_qso.is_some()) {
                            if is_mon {
                                crate::hints!("2" "Chat", "*" "Setup", "BACK" "List")
                            } else {
                                crate::hints!("2" "Chat", "0" "Stop", "BACK" "List")
                            }
                        } else if app.rad950_host().is_some_and(|h| !h.utc_ready()) {
                            if is_mon {
                                crate::hints!("#" "Menu", "*" "Setup", "BACK" "List")
                            } else {
                                crate::hints!("0" "Stop", "#" "Menu", "BACK" "List")
                            }
                        } else if is_mon {
                            crate::hints!("*" "Setup", "#" "Menu", "BACK" "List")
                        } else {
                            crate::hints!("0" "Stop", "*" "Setup", "BACK" "List")
                        }
                    }
                    #[cfg(not(feature = "hiram-exp"))]
                    {
                        crate::hints!("*" "Setup", "#" "Menu", "BACK" "List")
                    }
                }
            }
            PAGE_SETUP => match self.sel {
                0 | 1 | 4 => crate::hints!("OK" "Edit", "BACK" "Done"),
                17 => crate::hints!("OK" "Open", "BACK" "Done"),
                _ => crate::hints!(LR "Change", "BACK" "Done"),
            },
            PAGE_LOG => crate::hints!("OK" "Detail", "BACK" "Back"),
            PAGE_LOG_DETAIL => crate::hints!("BACK" "Log"),
            PAGE_STATS => crate::hints!(LR "Scope", "BACK" "Back"),
            PAGE_GRIDS_OVERVIEW => crate::hints!("OK" "Zoom+", "*" "Band", "BACK" "Out"),
            PAGE_GRIDS_FIELD => crate::hints!("OK" "Log", "*" "Band", "BACK" "Zoom-"),
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT => {
                if app.rad950_host().is_some_and(|h| h.chat.phase == ChatPhase::IncomingInvite) {
                    crate::hints!("OK" "Accept", "0" "Decline", "BACK" "Back")
                } else if app.rad950_host().is_some_and(|h| h.chat.phase == ChatPhase::Inviting) {
                    crate::hints!("0" "Cancel", "BACK" "Back")
                } else if app.rad950_host().is_some_and(|h| h.chat.pending_end_qsy) {
                    crate::hints!("0" "Exit now", "BACK" "Back")
                } else if app.rad950_host().is_some_and(|h| h.chat.phase == ChatPhase::Idle) {
                    crate::hints!("BACK" "Back")
                } else if app.rad950_host().is_some_and(|h| h.chat.pending_offer.is_some()) {
                    crate::hints!("OK" "Accept", "1" "Counter", "0" "Decline")
                } else if app.rad950_host().is_some_and(|h| h.chat.active_move.is_some_and(|m| !m.expired && !m.retuned)) {
                    crate::hints!("OK" "Reply", "3" "Retune", "0" "End")
                } else {
                    crate::hints!("OK" "Reply", "0" "End", "BACK" "Back")
                }
            }
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_REPLY | PAGE_CHAT_PICK | PAGE_CHAT_MORE => {
                crate::hints!("OK" "Select", "BACK" "Back")
            }
            PAGE_OPERATE_MENU => {
                crate::hints!("OK" "Select", "BACK" "Back")
            }
            #[cfg(feature = "hiram-exp")]
            PAGE_CHAT_PREVIEW => crate::hints!("OK" "Send", "BACK" "Back"),
            #[cfg(feature = "hiram-exp")]
            PAGE_DISTRESS => {
                if self.field == 1 {
                    crate::hints!("PTT x3" "Hold", "BACK" "Cancel")
                } else {
                    crate::hints!(LR "Change", "OK" "Confirm", "BACK" "Cancel")
                }
            }
            #[cfg(feature = "hiram-exp")]
            PAGE_RENDEZVOUS => crate::hints!("OK" "Toggle", "1-4" "Bands", "BACK" "Back"),
            PAGE_WWV_SYNC => crate::hints!("OK" "Freq Cal", "PF1" "Mon", "BACK" "Back"),
            PAGE_AUX_TX => {
                let tx_on = app.rad950_host().is_some_and(|h| h.aux_tx_active);
                if tx_on {
                    crate::hints!("2" "Stop", "BACK" "Back")
                } else {
                    crate::hints!("PTT" "TX", "0" "Clear", "BACK" "Back")
                }
            }
            PAGE_DOPPLER => crate::hints!("1" "Zero", "^v" "Stn", "BACK" "Back"),
            PAGE_SCATTER => {
                let busy = app.rad950_host().is_some_and(|h| h.scatter_tx_armed || h.tx_in_flight);
                if busy {
                    crate::hints!("2" "Stop", "*" "Mode", "BACK" "Back")
                } else {
                    crate::hints!("1" "CQ", "*" "Mode", "BACK" "Back")
                }
            }
            PAGE_QUICK_KEYS => crate::hints!("BACK" "Close", "OK" "Close"),
            _ => crate::hints!("BACK" "Back"),
        }
    }
}

impl Rad950Scr {
    #[inline(never)]
    fn key_operate(mut self, app: &mut App, k: Key, store: &impl ChannelStore) {
        let ft8 = app.rad950_ft8_mode();
        let wspr = app.rad950_wspr_mode();
        #[cfg(feature = "hiram-exp")]
        let mut rows = [empty_row(); MAX_PEERS];
        let n = app.rad950_host().map_or(0, |h| {
            if wspr {
                h.wspr.row_count as usize
            } else if ft8 {
                h.ft8.row_count as usize
            } else {
                #[cfg(feature = "hiram-exp")]
                { h.engine.activity_rows(&mut rows) }
                #[cfg(not(feature = "hiram-exp"))]
                { 0 }
            }
        });
        match k {
            Key::Exit => {
                app.back();
                return;
            }
            Key::Up => {
                if n > 0 {
                    self.sel = if self.sel == 0 { (n - 1) as u8 } else { self.sel - 1 };
                    if (self.sel as usize) < self.top as usize {
                        self.top = self.sel;
                    } else if (self.sel as usize) >= self.top as usize + OPERATE_ROWS {
                        self.top = (self.sel as usize + 1 - OPERATE_ROWS) as u8;
                    }
                }
            }
            Key::Down => {
                if n > 0 {
                    self.sel = ((self.sel as usize + 1) % n) as u8;
                    if (self.sel as usize) < self.top as usize {
                        self.top = self.sel;
                    } else if (self.sel as usize) >= self.top as usize + OPERATE_ROWS {
                        self.top = (self.sel as usize + 1 - OPERATE_ROWS) as u8;
                    }
                }
            }
            Key::Left => {
                step_rad950_band(app, -1);
                return;
            }
            Key::Right => {
                step_rad950_band(app, 1);
                return;
            }
            Key::Menu => {
                #[cfg(feature = "hiram-exp")]
                if app.rad950_host().is_some_and(|h| h.chat.is_open()) {
                    app.screen = Screen::Rad950(Rad950Scr::CHAT);
                    return;
                }
                if app.rad950_host().is_some_and(|h| h.profile.coop_rx == CoopRxMode::Capture) {
                    app.show_toast(b"Coop Capture", b"RX only mode", false);
                    return;
                }
                if wspr {
                    if let Some(r) = app.rad950_host().and_then(|h| ((self.sel as usize) < n).then(|| h.wspr.rows[self.sel as usize])) {
                        let mut head = Buf::<16>::new();
                        let cs = core::str::from_utf8(r.call_bytes()).unwrap_or("?");
                        let gs = core::str::from_utf8(&r.grid).unwrap_or("----");
                        let _ = uwrite!(head, "{} {}", cs, gs);
                        let mut sub = Buf::<32>::new();
                        let _ = uwrite!(sub, "{}Hz {}dBm {}dB", r.audio_dhz / 10, r.dbm, r.snr_db);
                        app.show_toast(head.as_bytes(), sub.as_bytes(), false);
                    } else {
                        app.show_toast(b"No WSPR", b"Listening 2m slots", false);
                    }
                    return;
                }
                if ft8 {
                    if n == 0 || (self.sel as usize) >= n {
                        app.show_toast(b"No FT8", b"Listening 15s slots", false);
                        return;
                    }
                    let mut err_kind = 0u8; // 1=no call, 2=rx-only, 3=free-text, 4=same call
                    let mut need_utc = false;
                    let mut ok_ans = false;
                    if let Some(h) = app.rad950_host_mut() {
                        let r = h.ft8.rows[self.sel as usize];
                        if h.profile.call_len == 0 {
                            err_kind = 1;
                        } else if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                            err_kind = 2;
                        } else if r.peer_len == 0 {
                            err_kind = 3;
                        } else if r.peer[..r.peer_len as usize].eq_ignore_ascii_case(h.profile.base_call_bytes()) {
                            err_kind = 4;
                        } else {
                            h.saved_ack = false;
                            ok_ans = h.ft8.answer_row(self.sel as usize);
                            need_utc = !h.utc_ready();
                        }
                    }
                    match err_kind {
                        1 => app.show_toast(b"Set callsign", b"Press * -> Setup", false),
                        2 => app.show_toast(b"RX Only", b"20m/40m RX-only", false),
                        3 => app.show_toast(b"Free-text row", b"Pick a callsign", false),
                        4 => app.show_toast(b"Same Call", b"Need 2 diff calls", false),
                        _ if ok_ans => {
                            if need_utc {
                                app.show_toast(b"Need UTC", b"GPS, WWV, OTA or USB", false);
                            }
                            app.screen = Screen::Rad950(Rad950Scr::ACTIVE);
                        }
                        _ => app.show_toast(b"No FT8", b"Listening 15s slots", false),
                    }
                    return;
                }
                #[cfg(feature = "hiram-exp")]
                if let Some(row) = rows.get(self.sel as usize).filter(|_| (self.sel as usize) < n) {
                    let peer = row.peer;
                    let mut same_call = false;
                    let mut rx_only_band = false;
                    let mut need_utc = false;
                    if let Some(h) = app.rad950_host_mut() {
                        if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                            rx_only_band = true;
                        } else if peer == h.engine.config().my_call {
                            same_call = true;
                        } else {
                            let slot = h.current_slot();
                            h.saved_ack = false;
                            h.target_peer = Some(peer);
                            h.engine.answer_peer(peer, slot);
                            need_utc = !h.utc_ready();
                        }
                    }
                    if rx_only_band {
                        app.show_toast(b"RX Only", b"20m/40m RX-only", false);
                        return;
                    }
                    if same_call {
                        app.show_toast(b"Same Call", b"Need 2 diff calls", false);
                        return;
                    }
                    if need_utc {
                        app.show_toast(b"Need UTC", b"GPS, WWV, OTA or USB", false);
                    }
                    app.screen = Screen::Rad950(Rad950Scr::ACTIVE);
                    return;
                }
                app.show_toast(b"No stations", b"Listening for CQ", false);
            }
            Key::Digit(1) => {
                if wspr {
                    if start_wspr_beacon(app) {
                        app.screen = Screen::Rad950(Rad950Scr::ACTIVE);
                    }
                    return;
                }
                #[cfg(feature = "hiram-exp")]
                if app.rad950_host().is_some_and(|h| h.chat.is_open()) {
                    app.show_toast(b"Chat active", b"End chat before CQ", false);
                    return;
                }
                if app.rad950_host().is_some_and(|h| h.profile.coop_rx == CoopRxMode::Capture) {
                    app.show_toast(b"Coop Capture", b"RX only mode", false);
                    return;
                }
                let mut need_utc = false;
                let mut rx_only_band = false;
                let mut no_call = false;
                if let Some(h) = app.rad950_host_mut() {
                    if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                        rx_only_band = true;
                    } else if h.ft8_mode {
                        if h.profile.call_len == 0 {
                            no_call = true;
                        } else {
                            let cur = h.utc_sec / 15;
                            h.saved_ack = false;
                            h.ft8.start_cq(cur);
                            need_utc = !h.utc_ready();
                        }
                    } else {
                        #[cfg(feature = "hiram-exp")]
                        {
                            // Transmit on the very next UTC slot (or minute in RAD950-60) boundary.
                            let cur = h.current_slot();
                            let parity = (cur.wrapping_add(1) & 1) as u8;
                            h.saved_ack = false;
                            h.target_peer = None;
                            h.engine.start_cq(parity);
                            need_utc = !h.utc_ready();
                        }
                    }
                }
                if no_call {
                    app.show_toast(b"Set callsign", b"Press * -> Setup", false);
                    return;
                }
                if rx_only_band {
                    app.show_toast(b"RX Only", b"20m/40m RX-only", false);
                    return;
                }
                if need_utc {
                    app.show_toast(b"Need UTC", b"GPS, WWV, OTA or USB", false);
                }
                app.screen = Screen::Rad950(Rad950Scr::ACTIVE);
                return;
            }
            Key::Digit(0) => {
                #[allow(unused_mut)]
                let mut open_ending_chat = false;
                if let Some(h) = app.rad950_host_mut() {
                    #[cfg(feature = "hiram-exp")]
                    {
                        if h.chat.is_open() {
                            let was_active = h.chat.phase == ChatPhase::Active && !h.chat.pending_end_qsy;
                            h.chat.end_chat();
                            open_ending_chat = was_active && h.chat.pending_end_qsy;
                        }
                        h.engine.stop_session();
                        h.clear_tx60();
                        h.pending_tx = None;
                        h.target_peer = None;
                    }
                    h.ft8.stop();
                    h.wspr.stop();
                    h.tx_frame_kind = 0;
                    h.set_auto_answer(AutoAnswer::Off, 0);
                }
                app.out.push(RadioCmd::Rad950Abort);
                if open_ending_chat {
                    app.screen = Screen::Rad950(Rad950Scr::CHAT);
                    return;
                }
            }
            Key::Digit(2) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.log_grid_filter = None;
                }
                app.screen = Screen::Rad950(Rad950Scr::LOG);
                return;
            }
            Key::Digit(3) => {
                app.screen = Screen::Rad950(Rad950Scr::STATS);
                return;
            }
            Key::Digit(4) => {
                app.screen = Screen::Rad950(Rad950Scr::GRIDS);
                return;
            }
            #[cfg(feature = "hiram-exp")]
            Key::Digit(5) => {
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_RENDEZVOUS, sel: 0, top: 0, field: 0, sub: 0 });
                return;
            }
            Key::Digit(6) => {
                toggle_wspr_or_auto_hunt(app);
                app.screen = Screen::Rad950(self);
                return;
            }
            Key::Digit(7) => {
                cycle_hf_mode(app);
                self.sel = 0;
                self.top = 0;
            }
            Key::Digit(8) => {
                let ok = app.rad950_host_mut().is_some_and(|h| h.start_self_cal());
                app.show_toast(
                    b"Self-Cal",
                    if ok { b"Measuring offset..." } else { b"TX-allowed band only" },
                    false,
                );
            }
            Key::Digit(9) if app.rad950_wspr_mode() => toast_wspr_dbm(app),
            Key::Digit(9) if app.rad950_ft8_mode() => {
                open_ft8_free_text(app, store);
                return;
            }
            Key::Star => {
                app.screen = Screen::Rad950(Rad950Scr::SETUP);
                return;
            }
            Key::Hash => {
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_OPERATE_MENU, sel: 0, top: 0, field: 0, sub: 0 });
                return;
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn key_active(self, app: &mut App, k: Key, store: &impl ChannelStore) {
        match k {
            Key::Exit => app.screen = Screen::Rad950(Rad950Scr::OPERATE),
            Key::Left | Key::Right if app.rad950_wspr_mode() => {
                if let Some(h) = app.rad950_host_mut() {
                    let cur = h.wspr.tx_audio_hz as i32;
                    let delta = if k == Key::Right { 10 } else { -10 };
                    h.wspr.tx_audio_hz = (cur + delta).clamp(1_420, 1_580) as u16;
                }
            }
            Key::Up | Key::Down if app.rad950_wspr_mode() => {
                if let Some(h) = app.rad950_host_mut() {
                    let hz = h.wspr.pick_clear_tx_hz();
                    toast_clear_tx(app, b"WSPR QRM Dodge", hz);
                }
            }
            Key::Digit(1) if app.rad950_wspr_mode() => {
                let _ = start_wspr_beacon(app);
            }
            Key::Digit(6) if app.rad950_wspr_mode() => {
                if let Some(h) = app.rad950_host_mut() {
                    h.wspr.duty = h.wspr.duty.next();
                    let lbl = h.wspr.duty.label();
                    app.show_toast(b"WSPR Duty", lbl.as_bytes(), false);
                }
            }
            Key::Digit(9) if app.rad950_wspr_mode() => toast_wspr_dbm(app),
            Key::Left | Key::Right if app.rad950_ft8_mode() => {
                if let Some(h) = app.rad950_host_mut() {
                    let cur = h.ft8.tx_audio_hz as i32;
                    let delta = if k == Key::Right { 50 } else { -50 };
                    let hz = (cur + delta)
                        .clamp(crate::ft8::FT8_MIN_HZ as i32, crate::ft8::FT8_MAX_HZ as i32)
                        as u16;
                    h.ft8.tx_audio_hz = hz;
                    if h.ft8.activity == crate::ft8::Ft8Activity::Hound
                        && !h.ft8.hound_qsy_active
                        && hz >= crate::ft8::HOUND_MIN_CALL_HZ
                    {
                        h.ft8.hound_call_hz = hz;
                    }
                }
            }
            Key::Up | Key::Down if app.rad950_ft8_mode() => {
                if let Some(h) = app.rad950_host_mut() {
                    let hz = h.ft8.pick_clear_tx_hz();
                    toast_clear_tx(app, b"FT8 QRM Dodge", hz);
                }
            }
            Key::Digit(1) if app.rad950_ft8_mode() => {
                if app.rad950_host().is_some_and(|h| h.profile.coop_rx == CoopRxMode::Capture) {
                    app.show_toast(b"Coop Capture", b"RX only mode", false);
                    return;
                }
                let mut err_kind = 0u8;
                let mut need_utc = false;
                if let Some(h) = app.rad950_host_mut() {
                    if h.profile.call_len == 0 {
                        err_kind = 1;
                    } else if !crate::rad950::is_tx_allowed_dial(h.active_dial()) {
                        err_kind = 2;
                    } else {
                        let cur = h.utc_sec / 15;
                        h.saved_ack = false;
                        h.ft8.start_cq(cur);
                        need_utc = !h.utc_ready();
                    }
                }
                match err_kind {
                    1 => app.show_toast(b"Set callsign", b"Press * -> Setup", false),
                    2 => app.show_toast(b"RX Only", b"20m/40m RX-only", false),
                    _ if need_utc => app.show_toast(b"Need UTC", b"GPS, WWV, OTA or USB", false),
                    _ => {}
                }
            }
            Key::Digit(9) if app.rad950_ft8_mode() => {
                open_ft8_free_text(app, store);
                return;
            }
            Key::Hash => {
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_OPERATE_MENU, sel: 0, top: 0, field: 0, sub: 0 });
            }
            #[cfg(feature = "hiram-exp")]
            Key::Digit(2) if !app.rad950_ft8_mode() && !app.rad950_wspr_mode() => {
                // Invite the completed QSO peer to continue in RAD950 Chat.
                let invited = if let Some(h) = app.rad950_host_mut() {
                    if let (true, Some(rec), Some(me)) = (h.saved_ack, h.last_qso, h.profile.callsign()) {
                        let slot = h.current_slot();
                        let calling_dial = h.profile.dial();
                        h.engine.stop_session();
                        h.clear_tx60();
                        h.chat.invite(me, rec.peer, slot, calling_dial);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if invited {
                    app.screen = Screen::Rad950(Rad950Scr::CHAT);
                }
            }
            Key::Digit(0) => {
                if let Some(h) = app.rad950_host_mut() {
                    #[cfg(feature = "hiram-exp")]
                    {
                        h.engine.stop_session();
                        h.clear_tx60();
                        h.pending_tx = None;
                        h.target_peer = None;
                    }
                    h.ft8.stop();
                    h.wspr.stop();
                    h.tx_frame_kind = 0;
                }
                app.out.push(RadioCmd::Rad950Abort);
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
            }
            Key::Star => app.screen = Screen::Rad950(Rad950Scr::SETUP),
            _ => {}
        }
    }

    #[inline(never)]
    fn key_setup(mut self, app: &mut App, k: Key, store: &impl ChannelStore) {
        use super::text::{open as open_text, TextFor};
        let mut retune = false;
        match k {
            Key::Exit => {
                if self.sub == 1 {
                    app.back();
                    return;
                }
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                return;
            }
            Key::Up => {
                self.sel = if self.sel == 0 { (SETUP_ROWS - 1) as u8 } else { self.sel - 1 };
                if self.sel < self.top {
                    self.top = self.sel;
                } else if self.sel as usize >= self.top as usize + SETUP_VISIBLE {
                    self.top = (self.sel as usize + 1 - SETUP_VISIBLE) as u8;
                }
            }
            Key::Down => {
                self.sel = (self.sel + 1) % SETUP_ROWS as u8;
                if self.sel < self.top {
                    self.top = self.sel;
                } else if self.sel as usize >= self.top as usize + SETUP_VISIBLE {
                    self.top = (self.sel as usize + 1 - SETUP_VISIBLE) as u8;
                }
            }
            #[cfg(feature = "hiram-exp")]
            Key::Menu if self.sel == 17 => {
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_DISTRESS, sel: 0, top: 0, field: 0, sub: 0 });
                return;
            }
            Key::Menu if matches!(self.sel, 0 | 1 | 4) => {
                let target = match self.sel {
                    0 => TextFor::Rad950Call,
                    1 => TextFor::Rad950Prefix,
                    _ => TextFor::Rad950Grid,
                };
                open_text(app, target, store);
                return;
            }
            Key::Left | Key::Right | Key::Menu => {
                let dir: i32 = if k == Key::Left { -1 } else { 1 };
                let mut preview_chime = false;
                if let Some(h) = app.rad950_host_mut() {
                    match self.sel {
                        2 => {
                            h.profile.suffix = (h.profile.suffix as i32 + dir).rem_euclid(16) as u8;
                        }
                        3 => {
                            h.profile.use_gps_grid = !h.profile.use_gps_grid;
                        }
                        5 => {
                            let n = RAD950_DIALS.len() as i32;
                            h.profile.dial_idx = (h.profile.dial_idx as i32 + dir).rem_euclid(n) as u8;
                            retune = true;
                        }
                        6 => {
                            h.profile.rx_corr_hz = (h.profile.rx_corr_hz as i32 + dir * 25).clamp(-5000, 5000) as i16;
                            retune = true;
                        }
                        7 => {
                            h.profile.rx_ppm = (h.profile.rx_ppm as i32 + dir).clamp(-80, 80) as i8;
                            h.profile.freq_cal_done = true;
                            h.freq_offset_warn = false;
                            retune = true;
                        }
                        8 => {
                            h.profile.tx_ppm = (h.profile.tx_ppm as i32 + dir).clamp(-80, 80) as i8;
                            h.profile.freq_cal_done = true;
                            h.freq_offset_warn = false;
                        }
                        9 => {
                            h.profile.tx_power = (h.profile.tx_power as i32 + dir).rem_euclid(3) as u8;
                            #[cfg(feature = "hiram-exp")]
                            {
                                h.chat.station_card.pwr_dbm = match h.profile.tx_power {
                                    0 => 30, // 1 W
                                    1 => 34, // 2.5 W
                                    _ => 37, // 5 W
                                };
                            }
                        }
                        10 => {
                            h.profile.alert_tones = !h.profile.alert_tones;
                            preview_chime = h.profile.alert_tones;
                        }
                        #[cfg(feature = "hiram-exp")]
                        11 => {
                            h.profile.coop_rx = match h.profile.coop_rx {
                                CoopRxMode::Off => CoopRxMode::Capture,
                                CoopRxMode::Capture => CoopRxMode::Off,
                            };
                            if h.profile.coop_rx == CoopRxMode::Capture {
                                h.engine.stop_session();
                                h.pending_tx = None;
                            }
                        }
                        #[cfg(feature = "hiram-exp")]
                        12 => {
                            h.profile.coop_link = match h.profile.coop_link {
                                CoopLink::Usb => CoopLink::Bluetooth,
                                CoopLink::Bluetooth => CoopLink::Usb,
                            };
                        }
                        #[cfg(feature = "hiram-exp")]
                        13 => {
                            h.chat.station_card.rig = ((h.chat.station_card.rig as i32 + dir).rem_euclid(4)) as u16;
                        }
                        #[cfg(feature = "hiram-exp")]
                        14 => {
                            h.chat.station_card.ant = ((h.chat.station_card.ant as i32 + dir).rem_euclid(6)) as u8;
                        }
                        #[cfg(feature = "hiram-exp")]
                        15 => {
                            let cur = if h.chat.station_card.height_m == 127 { 0 } else { h.chat.station_card.height_m as i32 };
                            let next = (cur + dir * 2).clamp(0, 40);
                            h.chat.station_card.height_m = if next == 0 { 127 } else { next as u8 };
                        }
                        #[cfg(feature = "hiram-exp")]
                        16 => {
                            h.chat.station_card.amp = !h.chat.station_card.amp;
                        }
                        _ => {}
                    }
                    h.profile_dirty = true;
                    h.sync_engine_config();
                }
                if preview_chime {
                    app.out.push(RadioCmd::Chime { sound: 1, level: app.set.msg_level() });
                }
                if retune {
                    app.rad950_retune();
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn draw_operate(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        let (rx_ready, tx_active, rssi, loading) = match live.mode {
            ModeLive::Rad950 { rx_ready, tx_active, rssi, loading } => (rx_ready, tx_active, rssi, loading),
            _ => (false, false, -127, 255),
        };
        let mut id_buf = [0u8; 16];
        let mut id_len = 0usize;
        let mut grid_bytes = *b"----";
        let mut grid_src = GridSource::Unset;
        let mut dial = RAD950_DIALS[0];
        let mut utc_ok = false;
        let mut clock_src = ClockSource::None;
        let mut has_pnt = false;
        let mut auto_answer = AutoAnswer::Off;
        let mut mode_tag = 0u32;
        let mut coop_rx = CoopRxMode::Off;
        let mut coop_link = CoopLink::Usb;
        #[cfg(feature = "hiram-exp")]
        let mut rows = [empty_row(); MAX_PEERS];
        #[cfg(feature = "hiram-exp")]
        let mut n_rows = 0usize;
        #[cfg(feature = "hiram-exp")]
        let mut rx_distress = None;
        let mut tx_now = tx_active;
        let mut spk_monitor = false;
        #[allow(unused_mut)]
        let mut chat_open = false;
        if let Some(h) = app.rad950_host() {
            id_len = h.profile.format_identity(&mut id_buf);
            (grid_bytes, grid_src) = h.profile.effective_grid(h.gps_grid);
            dial = h.active_dial();
            utc_ok = h.utc_ready();
            clock_src = h.clock_src;
            has_pnt = h.has_pnt();
            auto_answer = h.auto_answer;
            coop_rx = h.profile.coop_rx;
            coop_link = h.profile.coop_link;
            tx_now |= h.tx_in_flight;
            spk_monitor = h.spk_monitor;
            #[cfg(feature = "hiram-exp")]
            {
                chat_open = h.chat.is_open();
                mode_tag = match h.engine.mode() {
                    OpMode::Monitor => 0,
                    OpMode::AutoCq { parity } => 1 + parity as u32,
                    OpMode::Pounce => 3,
                };
                n_rows = h.engine.activity_rows(&mut rows);
                rx_distress = h.chat.distress.rx;
            }
            mode_tag |= ((h.ft8_mode as u32) << 4)
              | ((h.wspr_mode as u32) << 5)
              | ((h.profile.mode60 as u32) << 6)
              | ((h.ft8.js8_mode as u32) << 7);
        }

        let ssb_ok = app.radio.ssb_patch;
        #[cfg(feature = "hiram-exp")]
        let distress_mix = rx_distress.map_or(0, |d| d.alert.sender.raw() ^ ((d.status as u32) << 28));
        #[cfg(not(feature = "hiram-exp"))]
        let distress_mix = 0u32;
        let top_h = Mix::new()
            .b(&id_buf[..id_len])
            .b(&grid_bytes)
            .n(grid_src as u32)
            .n(dial)
            .n(utc_ok as u32)
            .n(ssb_ok as u32)
            .n(clock_src as u32)
            .n(has_pnt as u32)
            .n(auto_answer as u32)
            .n(rx_ready as u32)
            .n(tx_now as u32)
            .n(spk_monitor as u32)
            .n(chat_open as u32)
            .n(rssi as u32)
            .n(loading as u32)
            .n(mode_tag)
            .n(coop_rx as u32)
            .n(coop_link as u32)
            .n(distress_mix)
            .get();
        if app.dirty(R_TOP, top_h) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 44, BG);
            redraw_box!(false, lcd, (0, y0, W, 44, BG), {
                #[cfg(feature = "hiram-exp")]
                let drew_distress = if let Some(inc) = rx_distress {
                    use crate::rad950_chat::DistressRxStatus;
                    lcd.fill(0, y0, W, 43, RED);
                    let mut cb = [0u8; 6];
                    let cn = inc.alert.sender.decode(&mut cb);
                    let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                    let mut l1 = Buf::<32>::new();
                    let _ = uwrite!(l1, "DISTRESS {} [{}]", cs, inc.alert.category.label());
                    lcd.text4(8, y0 + 16, l1.as_bytes(), &UI_12B, BLUE_FG, RED);
                    let mut l2 = Buf::<40>::new();
                    match inc.status {
                        DistressRxStatus::AlertReceived => {
                            let _ = uwrite!(l2, "Alert received");
                        }
                        DistressRxStatus::PositionPending => {
                            let _ = uwrite!(l2, "Position pending...");
                        }
                        DistressRxStatus::PositionLinked => {
                            let lat = inc.lat_e4.unwrap_or(0);
                            let lon = inc.lon_e4.unwrap_or(0);
                            let lf = (lat.abs() % 10_000) / 100;
                            let of = (lon.abs() % 10_000) / 100;
                            let _ = uwrite!(l2, "Pos {}.{}{}, {}.{}{}", lat / 10_000, lf / 10, lf % 10, lon / 10_000, of / 10, of % 10);
                        }
                        DistressRxStatus::PositionConflict => {
                            let _ = uwrite!(l2, "Alert ok (pos conflict)");
                        }
                    }
                    lcd.text4(8, y0 + 35, l2.as_bytes(), &UI_12, BLUE_FG, RED);
                    lcd.fill(0, y0 + 42, W, 1, RULE);
                    true
                } else {
                    false
                };
                #[cfg(not(feature = "hiram-exp"))]
                let drew_distress = false;
                if !drew_distress {
                    let tx_ok = crate::rad950::is_tx_allowed_dial(dial);
                    // Row 1 (`y0 + 1..21`): Bold band pill + DIG_26 dial frequency + TX+RX / RX ONLY pill.
                    let bl = band_label(dial).as_bytes();
                    let bacc = if tx_ok { CYAN } else { AMBER };
                    let bw = draw_band_pill(lcd, 8, y0 + 2, 18, bl, bacc, SURFACE);

                    let mut fbuf = Buf::<16>::new();
                    push_khz3(&mut fbuf, dial);
                    draw_dig26(lcd, 8 + bw + 6, y0 + 21, fbuf.as_bytes(), TEXT, BG);

                    let (rtag, rbg): (&[u8], u16) = if tx_now {
                        (b"TX", RED)
                    } else if !ssb_ok && dial < 3_000_000 {
                        (b"NO SSB", RED)
                    } else if loading < 100 {
                        (b"LOAD", AMBER)
                    } else if tx_ok {
                        (b"TX+RX", GREEN)
                    } else {
                        (b"RX ONLY", AMBER)
                    };
                    draw_txrx_pill(lcd, y0 + 2, 18, rtag, rbg);

                    // Row 2 (`y0 + 24..40`): Callsign · Grid + UTC status on left, mode/monitor badge on right.
                    let (utc_s, gps_ok) = match (utc_ok, clock_src, has_pnt) {
                        (true, ClockSource::Gps, _) => ("GPS", true),
                        (true, ClockSource::GpsHoldover, _) => ("HOLD", true),
                        (true, ClockSource::Wwv, _) => ("WWV", true),
                        (true, ClockSource::Ota, _) => ("OTA", true),
                        (true, ClockSource::Manual, _) => ("SET", true),
                        (true, ClockSource::Bench, _) => ("BNCH", false),
                        _ => ("NO UTC", false),
                    };
                    let mut left2 = Buf::<32>::new();
                    left2.push(if id_len > 0 { &id_buf[..id_len] } else { b"?" });
                    left2.push(b" ");
                    left2.push(&grid_bytes);
                    left2.push(b" ");
                    let rbadge: (&[u8], u16) = if chat_open {
                        (b"CHAT", CYAN)
                    } else if coop_rx == CoopRxMode::Capture {
                        let b: &[u8] = match coop_link {
                            CoopLink::Usb => b"COOP USB",
                            CoopLink::Bluetooth => b"COOP BT",
                        };
                        (b, BLUE)
                    } else if spk_monitor {
                        (b"MON", CYAN)
                    } else if app.rad950_wspr_mode() {
                        (b"WSPR 2m", CYAN)
                    } else if auto_answer != AutoAnswer::Off {
                        (auto_answer.badge(), CYAN)
                    } else if app.rad950_js8_mode() {
                        (b"JS8 15s", CYAN)
                    } else if app.rad950_ft8_mode() {
                        (b"FT8 15s", CYAN)
                    } else if app.rad950_mode60() {
                        (b"60s WS", CYAN)
                    } else {
                        (b"RAD950", CYAN)
                    };
                    let rw = text4_width(rbadge.0, &UI_12B);
                    let rx = W - 8 - rw;
                    lcd.text4(rx, y0 + 36, rbadge.0, &UI_12B, rbadge.1, BG);

                    let u_col = if gps_ok && rx_ready { GREEN } else { AMBER };
                    let uw = text4_width(utc_s.as_bytes(), &UI_12B);
                    let max_id_w = (rx - 8 - uw - 6).max(36);
                    let fitted_id = w::fit(left2.as_bytes(), &UI_12, max_id_w);
                    lcd.text4(8, y0 + 36, fitted_id, &UI_12, SUB, BG);
                    let ux = 8 + text4_width(fitted_id, &UI_12) + 2;
                    if ux + uw < rx - 2 {
                        lcd.text4(ux, y0 + 36, utc_s.as_bytes(), &UI_12B, u_col, BG);
                    }
                    lcd.fill(0, y0 + 42, W, 1, RULE);
                }
            });
        }

        // 1. Desktop-style vertical panafall (spectrum + downward-scrolling waterfall) right below header.
        self.draw_panafall(app, lcd);

        let ft8_mode = app.rad950_ft8_mode();
        let js8_mode = app.rad950_js8_mode();
        let wspr_mode = app.rad950_wspr_mode();
        let act_n = if wspr_mode {
            app.rad950_host().map_or(0, |h| h.wspr.row_count as usize)
        } else if ft8_mode {
            app.rad950_host().map_or(0, |h| h.ft8.row_count as usize)
        } else {
            #[cfg(feature = "hiram-exp")]
            { n_rows }
            #[cfg(not(feature = "hiram-exp"))]
            { 0 }
        };
        // 2. Band Activity pane header (`y = 144..158`) + 3 heard peer rows (`y = 158..227`).
        let ba_h = Mix::new()
            .n(act_n as u32)
            .n(dial)
            .n(ft8_mode as u32)
            .n(js8_mode as u32)
            .n(wspr_mode as u32)
            .get();
        if app.dirty(R_HELP, ba_h) {
            let y = 144i32;
            lcd.fill(0, y, W, 14, SURFACE);
            redraw_box!(false, lcd, (0, y, W, 14, SURFACE), {
                let hdr: &[u8] = if wspr_mode {
                    b"WSPR SPOTS"
                } else if ft8_mode {
                    if js8_mode { b"JS8 ACTIVITY" } else { b"FT8 ACTIVITY" }
                } else {
                    b"BAND ACTIVITY"
                };
                lcd.text4(6, y + 11, hdr, &UI_12, CYAN, SURFACE);
                let mut rb = Buf::<32>::new();
                let _ = uwrite!(rb, "RX:{}", act_n);
                lcd.text4(W - 42, y + 11, rb.as_bytes(), &UI_12, DIM, SURFACE);
            });
        }

        let list_y = 158i32;
        let row_h = 23i32;
        if wspr_mode {
            for i in 0..OPERATE_ROWS {
                let idx = self.top as usize + i;
                let selected = idx == self.sel as usize && idx < act_n;
                let wrow = (idx < act_n)
                    .then(|| app.rad950_host().map(|h| h.wspr.rows[idx]))
                    .flatten();
                let mut rh = Mix::new().n(selected as u32).n(idx as u32).n(dial).n(ssb_ok as u32).n(2);
                if let Some(r) = wrow {
                    rh = rh.b(r.call_bytes()).b(&r.grid).n(r.dbm as u32).n(r.snr_db as u32).n(r.slot).n(r.award as u32);
                }
                if app.dirty(R_ROW + i, rh.get()) {
                    let y = list_y + i as i32 * row_h;
                    let bg = if selected { BLUE } else { BG };
                    let fg = if selected { BLUE_FG } else { TEXT };
                    let dim = if selected { BLUE_FG } else { DIM };
                    lcd.fill(0, y, W, row_h, bg);
                    redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                        if let Some(r) = wrow {
                            let mut left = Buf::<32>::new();
                            let cs = core::str::from_utf8(r.call_bytes()).unwrap_or("?");
                            let gs = core::str::from_utf8(&r.grid).unwrap_or("----");
                            let _ = uwrite!(left, "{} {} {}dBm", cs, gs, r.dbm);
                            let (badge, bcol): (&[u8], u16) = match r.award {
                                crate::rad950::GridAward::NewGrid => (b"NEW", if selected { BLUE_FG } else { GREEN }),
                                crate::rad950::GridAward::NewBandGrid => (b"BND", if selected { BLUE_FG } else { CYAN }),
                                _ => (b"", dim),
                            };
                            lcd.text4(6, y + 17, left.as_bytes(), &UI_12, fg, bg);
                            draw_snr_badge(lcd, y + 17, badge, bcol, r.snr_db, dim, bg);
                        } else if i == 0 && act_n == 0 {
                            draw_empty_listen(lcd, y + 16, ssb_ok, "WSPR", dial);
                        }
                    });
                }
            }
        } else if ft8_mode {
            let ft8_n = act_n;
            for i in 0..OPERATE_ROWS {
                let idx = self.top as usize + i;
                let selected = idx == self.sel as usize && idx < ft8_n;
                let frow = (idx < ft8_n)
                    .then(|| app.rad950_host().map(|h| h.ft8.rows[idx]))
                    .flatten();
                let mut rh = Mix::new()
                    .n(selected as u32)
                    .n(idx as u32)
                    .n(dial)
                    .n(ssb_ok as u32)
                    .n(js8_mode as u32)
                    .n(1);
                if let Some(r) = frow {
                    rh = rh.b(r.text_bytes()).n(r.snr_db as u32).n(r.slot).n(r.worked as u32).n(r.award as u32);
                }
                if app.dirty(R_ROW + i, rh.get()) {
                    let y = list_y + i as i32 * row_h;
                    let bg = if selected { BLUE } else { BG };
                    let fg = if selected { BLUE_FG } else { TEXT };
                    let dim = if selected { BLUE_FG } else { DIM };
                    lcd.fill(0, y, W, row_h, bg);
                    redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                        if let Some(r) = frow {
                            let col = if selected {
                                BLUE_FG
                            } else if r.to_me {
                                AMBER
                            } else if r.worked {
                                DIM
                            } else if r.is_cq {
                                GREEN
                            } else {
                                fg
                            };
                            let txt = r.text_bytes();
                            let (badge, bcol): (&[u8], u16) = match r.award {
                                crate::rad950::GridAward::NewGrid => (b"NEW", if selected { BLUE_FG } else { GREEN }),
                                crate::rad950::GridAward::NewBandGrid => (b"BND", if selected { BLUE_FG } else { CYAN }),
                                crate::rad950::GridAward::None if r.worked => (b"WKD", dim),
                                _ => (b"", dim),
                            };
                            let max_c = if badge.is_empty() { 20 } else { 15 };
                            lcd.text4(6, y + 17, &txt[..txt.len().min(max_c)], &UI_12, col, bg);
                            draw_snr_badge(lcd, y + 17, badge, bcol, r.snr_db, dim, bg);
                        } else if i == 0 && ft8_n == 0 {
                            draw_empty_listen(lcd, y + 16, ssb_ok, if js8_mode { "JS8" } else { "FT8" }, dial);
                        }
                    });
                }
            }
        } else {
        #[cfg(feature = "hiram-exp")]
        for i in 0..OPERATE_ROWS {
            let idx = self.top as usize + i;
            let selected = idx == self.sel as usize && idx < n_rows;
            let row = (idx < n_rows).then(|| rows[idx]);
            let peer_status = row.map(|r| {
                let mut cb = [0u8; 6];
                let cn = r.peer.decode(&mut cb);
                let gb = decode_grid4(r.grid4).unwrap_or(*b"----");
                app.rad950_host().map_or(
                    crate::rad950::PeerCallStatus { worked: r.logged, award: crate::rad950::GridAward::None },
                    |h| h.store.classify_peer(&cb[..cn], gb, dial, r.logged),
                )
            });
            let mut rh = Mix::new().n(selected as u32).n(idx as u32).n(dial).n(ssb_ok as u32);
            if let (Some(r), Some(st)) = (row, peer_status) {
                rh = rh
                    .n(r.peer.raw())
                    .n(r.grid4 as u32)
                    .n(r.snr_db as u32)
                    .n(st.worked as u32)
                    .n(st.award as u32);
            }
            if app.dirty(R_ROW + i, rh.get()) {
                use crate::rad950::GridAward;
                let y = list_y + i as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                let dim = if selected { BLUE_FG } else { DIM };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    if let (Some(r), Some(st)) = (row, peer_status) {
                        let mut cb = [0u8; 6];
                        let cn = r.peer.decode(&mut cb);
                        let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                        let mut call_disp = Buf::<32>::new();
                        if r.suffix > 0 && r.suffix <= 15 {
                            let _ = uwrite!(call_disp, "{}-{}", cs, r.suffix);
                        } else {
                            let _ = uwrite!(call_disp, "{}", cs);
                        }
                        let gb = decode_grid4(r.grid4).unwrap_or(*b"----");
                        let gs = core::str::from_utf8(&gb).unwrap_or("----");

                        draw_peer_icon(lcd, 6, y + 4, st, selected);

                        let call_col = if selected {
                            BLUE_FG
                        } else if st.worked {
                            GREEN
                        } else {
                            fg
                        };
                        let grid_col = if selected {
                            BLUE_FG
                        } else if st.worked {
                            GREEN
                        } else {
                            match st.award {
                                GridAward::NewGrid => AMBER,
                                GridAward::NewBandGrid => CYAN,
                                GridAward::None => DIM,
                            }
                        };
                        lcd.text4(26, y + 17, call_disp.as_bytes(), &UI_14, call_col, bg);
                        lcd.text4(104, y + 17, gs.as_bytes(), &UI_12, grid_col, bg);

                        let (tag, tcol): (&[u8], u16) = if st.worked {
                            match st.award {
                                GridAward::NewGrid => (b"WKD*", if selected { BLUE_FG } else { AMBER }),
                                GridAward::NewBandGrid => (b"WKD+", if selected { BLUE_FG } else { CYAN }),
                                GridAward::None => (b"WKD", if selected { BLUE_FG } else { GREEN }),
                            }
                        } else {
                            match st.award {
                                GridAward::NewGrid => (b"NEW", if selected { BLUE_FG } else { AMBER }),
                                GridAward::NewBandGrid => (b"BND", if selected { BLUE_FG } else { CYAN }),
                                GridAward::None => (b"", dim),
                            }
                        };
                        if !tag.is_empty() {
                            lcd.text4(148, y + 17, tag, &UI_12B, tcol, bg);
                        }

                        let mut right = Buf::<32>::new();
                        let _ = uwrite!(right, "{}dB", r.snr_db);
                        lcd.text4(W - 42, y + 17, right.as_bytes(), &UI_12, dim, bg);
                    } else if i == 0 && n_rows == 0 {
                        if !ssb_ok {
                            lcd.text4(8, y + 16, b"NO SSB PATCH! RX deaf", &UI_12B, RED, BG);
                        } else {
                            let mut empty = Buf::<32>::new();
                            let _ = uwrite!(empty, "Listening on {} USB...", band_label(dial));
                            lcd.text4(8, y + 16, empty.as_bytes(), &UI_12, DIM, BG);
                        }
                    }
                });
            }
        }
        }

        // 3. My Activity pane (`y = 228..282`): operating status + last logged QSO.
        #[cfg(feature = "hiram-exp")]
        let (op_mode, target_raw, last_qso, chat_peer_raw) = if let Some(h) = app.rad950_host() {
            (
                h.engine.mode(),
                h.target_peer.map_or(0, |p| p.raw()),
                h.last_qso,
                if h.chat.is_open() { h.chat.peer.raw() } else { 0 },
            )
        } else {
            (OpMode::Monitor, 0, None, 0)
        };
        #[cfg(not(feature = "hiram-exp"))]
        let (target_raw, chat_peer_raw) = (0u32, 0u32);
        let (
            qso_count,
            notice_buf,
            notice_len,
            ft8_stage,
            ft8_hz,
            ft8_parity,
            ft8_peer,
            ft8_peer_len,
            ft8_sos,
        ) = if let Some(h) = app.rad950_host() {
            (
                h.store.count(),
                h.notice,
                h.notice_len as usize,
                h.ft8.stage,
                h.ft8.tx_audio_hz,
                h.ft8.tx_parity,
                h.ft8.peer,
                h.ft8.peer_len as usize,
                h.ft8.is_sos(),
            )
        } else {
            (0, [0; 28], 0, crate::ft8::Ft8Stage::Idle, 900, 0, [0; 11], 0, false)
        };
        let (wspr_bcn, wspr_hz, wspr_dbm, wspr_duty, wspr_tx_n) = app.rad950_host().map_or(
            (false, 1_500u16, 27u8, crate::wspr::WsprDuty::Pct50, 0u16),
            |h| (h.wspr.beacon_on, h.wspr.tx_audio_hz, h.wspr.tx_dbm, h.wspr.duty, h.wspr.tx_count),
        );
        let mode_tag: &[u8] = if chat_open {
            b"CHAT"
        } else if wspr_mode {
            if wspr_bcn { b"BCN" } else { b"MON" }
        } else if ft8_mode {
            match ft8_stage {
                crate::ft8::Ft8Stage::Idle => b"MON",
                crate::ft8::Ft8Stage::Cq => b"CQ",
                crate::ft8::Ft8Stage::FreeText => if ft8_sos { b"SOS" } else { b"TXT" },
                _ => b"QSO",
            }
        } else {
            #[cfg(feature = "hiram-exp")]
            {
                match op_mode {
                    OpMode::Monitor => b"MON",
                    OpMode::AutoCq { .. } => b"CQ",
                    OpMode::Pounce => b"QSO",
                }
            }
            #[cfg(not(feature = "hiram-exp"))]
            { b"MON" }
        };
        #[cfg(feature = "hiram-exp")]
        let (last_qso_m1, last_qso_m2) = (
            last_qso.map_or(0, |q| q.peer.raw()),
            last_qso.map_or(0, |q| ((q.peer_grid4 as u32) << 8) ^ (q.rcvd_snr as u8 as u32)),
        );
        #[cfg(not(feature = "hiram-exp"))]
        let (last_qso_m1, last_qso_m2) = (0u32, 0u32);
        let my_h = Mix::new()
            .n(dial)
            .n(qso_count as u32)
            .b(mode_tag)
            .n(target_raw)
            .n(chat_peer_raw)
            .n(tx_now as u32)
            .n(utc_ok as u32)
            .n(ssb_ok as u32)
            .n(ft8_mode as u32)
            .n(js8_mode as u32)
            .n(wspr_mode as u32)
            .n(wspr_bcn as u32)
            .n(wspr_hz as u32)
            .n(wspr_dbm as u32)
            .n(wspr_duty as u32)
            .n(wspr_tx_n as u32)
            .n(ft8_stage as u32)
            .n(ft8_hz as u32)
            .n(ft8_parity as u32)
            .b(&ft8_peer[..ft8_peer_len])
            .b(&notice_buf[..notice_len])
            .n(last_qso_m1)
            .n(last_qso_m2)
            .get();
        if app.dirty(R_LINE, my_h) {
            let y = 228i32;
            lcd.fill(0, y, W, 54, BG);
            redraw_box!(false, lcd, (0, y, W, 54, BG), {
                lcd.fill(0, y, W, 14, SURFACE);
                lcd.text4(6, y + 11, b"MY ACTIVITY", &UI_12, AMBER, SURFACE);
                let mut mb = Buf::<32>::new();
                if wspr_mode {
                    let _ = uwrite!(
                        mb,
                        "TX:{} {}",
                        wspr_tx_n,
                        core::str::from_utf8(mode_tag).unwrap_or("MON")
                    );
                } else {
                    let _ = uwrite!(
                        mb,
                        "QSO:{} {}",
                        qso_count,
                        core::str::from_utf8(mode_tag).unwrap_or("MON")
                    );
                }
                lcd.text4(W - 84, y + 11, mb.as_bytes(), &UI_12, if tx_now { RED } else { TEXT }, SURFACE);

                // Line 1: Active notice, RX-only band notice, or current Chat/TX/CQ/Monitor state
                let tx_ok_band = crate::rad950::is_tx_allowed_dial(dial);
                if notice_len > 0 {
                    lcd.text4(6, y + 30, &notice_buf[..notice_len], &UI_12, AMBER, BG);
                } else if !tx_ok_band && !chat_open {
                    let mut rl = Buf::<32>::new();
                    rl.push(band_label(dial).as_bytes());
                    rl.push(b" is RX ONLY on RT-950");
                    lcd.text4(6, y + 30, rl.as_bytes(), &UI_12B, AMBER, BG);
                } else if chat_open {
                    #[cfg(feature = "hiram-exp")]
                    {
                        let mut cl = Buf::<32>::new();
                        if let Some(peer) = Callsign::from_raw(chat_peer_raw).filter(|_| chat_peer_raw != 0) {
                            let mut cb = [0u8; 6];
                            let cn = peer.decode(&mut cb);
                            let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                            let _ = uwrite!(cl, "Chat w/ {} (OK=Return)", cs);
                        } else {
                            let _ = uwrite!(cl, "Chat active (OK=Return)");
                        }
                        lcd.text4(6, y + 30, cl.as_bytes(), &UI_12, CYAN, BG);
                    }
                } else if wspr_mode {
                    let mut st_line = Buf::<32>::new();
                    if wspr_bcn {
                        let _ = uwrite!(st_line, "WSPR TX {}Hz {} (0=Stop)", wspr_hz, wspr_duty.label());
                    } else {
                        let _ = uwrite!(st_line, "Monitor WSPR {} (1=Beacon)", band_label(dial));
                    }
                    lcd.text4(6, y + 30, st_line.as_bytes(), &UI_12, if tx_now { AMBER } else { TEXT }, BG);
                } else if ft8_mode {
                    let mut st_line = Buf::<32>::new();
                    let tag = if app.rad950_js8_mode() { "JS8" } else { "FT8" };
                    let par = if ft8_parity == 0 { "EVEN" } else { "ODD" };
                    match ft8_stage {
                        crate::ft8::Ft8Stage::Idle => {
                            let _ = uwrite!(st_line, "Monitor {} {} (1=CQ 9=Txt)", tag, band_label(dial));
                        }
                        crate::ft8::Ft8Stage::Cq => {
                            let _ = uwrite!(st_line, "{} CQ {}Hz {} (0=Stop)", tag, ft8_hz, par);
                        }
                        crate::ft8::Ft8Stage::FreeText => {
                            let kind = if ft8_sos { "SOS" } else { "FreeText" };
                            let _ = uwrite!(st_line, "{} {} {}Hz (0=Stop)", tag, kind, ft8_hz);
                        }
                        _ => {
                            let ps = core::str::from_utf8(&ft8_peer[..ft8_peer_len]).unwrap_or("?");
                            let _ = uwrite!(st_line, "{} QSO {} {}Hz", tag, ps, ft8_hz);
                        }
                    }
                    lcd.text4(6, y + 30, st_line.as_bytes(), &UI_12, if tx_now { AMBER } else { TEXT }, BG);
                } else {
                    #[cfg(feature = "hiram-exp")]
                    {
                        let mut st_line = Buf::<32>::new();
                        match op_mode {
                            OpMode::Monitor => {
                                let _ = uwrite!(st_line, "Monitor {} USB (1=CQ)", band_label(dial));
                            }
                            OpMode::AutoCq { .. } => {
                                let _ = uwrite!(st_line, "Calling CQ on {}", band_label(dial));
                            }
                            OpMode::Pounce => {
                                if let Some(peer) = Callsign::from_raw(target_raw).filter(|_| target_raw != 0) {
                                    let mut cb = [0u8; 6];
                                    let cn = peer.decode(&mut cb);
                                    let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                                    let _ = uwrite!(st_line, "Working {}", cs);
                                } else {
                                    let _ = uwrite!(st_line, "Working QSO on {}", band_label(dial));
                                }
                            }
                        }
                        lcd.text4(6, y + 30, st_line.as_bytes(), &UI_12, if tx_now { AMBER } else { TEXT }, BG);
                    }
                }

                // Line 2: Most recent logged QSO or quick tip
                #[cfg(feature = "hiram-exp")]
                let drew_last = if let Some(q) = last_qso.filter(|_| ssb_ok && !wspr_mode) {
                    let mut cb = [0u8; 6];
                    let cn = q.peer.decode(&mut cb);
                    let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                    let gb = decode_grid4(q.peer_grid4).unwrap_or(*b"----");
                    let gs = core::str::from_utf8(&gb).unwrap_or("----");
                    let mut ql = Buf::<32>::new();
                    let _ = uwrite!(ql, "Last: {} {} {}dB", cs, gs, q.rcvd_snr);
                    lcd.text4(6, y + 48, ql.as_bytes(), &UI_12, GREEN, BG);
                    true
                } else {
                    false
                };
                #[cfg(not(feature = "hiram-exp"))]
                let drew_last = false;
                if drew_last {
                } else if !tx_ok_band && !chat_open && notice_len == 0 {
                    lcd.text4(6, y + 48, b"TX: 17m-10m, 6m, 2m, 70cm", &UI_12, SUB, BG);
                } else if !ssb_ok {
                    lcd.text4(6, y + 48, b"Install SSB patch (Console)", &UI_12, RED, BG);
                } else if wspr_mode {
                    if !utc_ok {
                        lcd.text4(6, y + 48, b"Need UTC: GPS/WWV/1st RX OTA", &UI_12, AMBER, BG);
                    } else {
                        let mut wl = Buf::<32>::new();
                        let _ = uwrite!(wl, "6:Duty {}  9:{}dBm  #:Menu", wspr_duty.label(), wspr_dbm);
                        lcd.text4(6, y + 48, wl.as_bytes(), &UI_12, DIM, BG);
                    }
                } else if !utc_ok {
                    lcd.text4(
                        6,
                        y + 48,
                        if ft8_mode { b"Need UTC: GPS/WWV/1st RX OTA" } else { b"Need UTC: GPS or #:WWV" },
                        &UI_12,
                        AMBER,
                        BG,
                    );
                } else {
                    lcd.text4(
                        6,
                        y + 48,
                        if ft8_mode { b"PF1:Mon  9:Txt  #:Menu" } else { b"PF1:Mon  OK:Ans  #:Menu" },
                        &UI_12,
                        DIM,
                        BG,
                    );
                }
            });
        }
    }

    /// Desktop-style vertical panafall (`216 x 76 px` across `586..2,344 Hz`):
    /// live spectrum graph on top, frequency axis, and downward-scrolling waterfall below.
    #[inline(never)]
    fn draw_panafall(self, app: &mut App, lcd: &mut impl Panel) {
        self.draw_panafall_at(app, lcd, TOP_Y + 43);
    }

    #[inline(never)]
    fn draw_panafall_at(self, app: &mut App, lcd: &mut impl Panel, y0: i32) {
        const WF_PALETTE: [u16; 16] = [
            0x0000, 0x0821, 0x0864, 0x08C8, 0x114C, 0x11D1, 0x1A75, 0x1B39,
            0x2439, 0x2554, 0x366D, 0x5728, 0x9FA4, 0xDF02, 0xFD60, 0xFFE6,
        ];
        const TX_PALETTE: [u16; 16] = [
            0x1000, 0x2000, 0x3000, 0x4000, 0x5800, 0x7000, 0x8800, 0xA000,
            0xB800, 0xD000, 0xE820, 0xF880, 0xFA04, 0xFBA8, 0xFD8E, 0xFEF6,
        ];
        let Some(h) = app.rad950_host() else { return };
        let seq = h.wf.seq;
        let tx_now = h.tx_in_flight;
        let ft8_mode = h.ft8_mode;
        let wspr_mode = h.wspr_mode;
        let marker_hz = if wspr_mode {
            h.wspr.tx_audio_hz
        } else if ft8_mode {
            h.ft8.tx_audio_hz
        } else {
            0
        };
        let slot_sec = if h.utc_sec == 0 {
            0
        } else if h.scatter_mode {
            let p = if matches!(h.scatter_sub % 7, 3..=5) { 60 } else { 15 };
            (h.utc_sec % p) as u8
        } else if wspr_mode {
            (h.utc_sec % 120) as u8
        } else if ft8_mode {
            (h.utc_sec % 15) as u8
        } else {
            (h.utc_sec % 10) as u8
        };
        let wf_h = Mix::new()
            .n(seq)
            .n(slot_sec as u32)
            .n(tx_now as u32)
            .n(y0 as u32)
            .n(ft8_mode as u32)
            .n(app.rad950_js8_mode() as u32)
            .n(wspr_mode as u32)
            .n(marker_hz as u32)
            .get();
        if app.dirty(R_NOTE, wf_h) {
            let wf_x = 12i32;
            const BIN_W: usize = 9; // 24 bins * 9 px = 216 px (x = 12..228)
            const WF_W: usize = WF_ROWS * BIN_W; // 216 px
            const SPEC_H: i32 = 22;
            const AXIS_H: i32 = 12;
            const WATER_H: usize = 40;
            let spec_y = y0 + 1;
            let axis_y = spec_y + SPEC_H;
            let water_y = axis_y + AXIS_H;

            // Draw spectrum graph + frequency axis in a banded box (zero flicker)
            let mut spec_lvls = [0u8; WF_ROWS];
            let newest_col = WF_COLS - 1;
            let newest_tx = if let Some(host) = app.rad950_host() {
                for b in 0..WF_ROWS {
                    spec_lvls[b] = host.wf.level(newest_col, b);
                }
                host.wf.is_tx_col(newest_col)
            } else {
                false
            };

            redraw_box!(false, lcd, (0, y0, W, SPEC_H + AXIS_H + 1, BG), {
                lcd.fill(0, y0, W, 1, RULE);
                // Spectrum background & subtle vertical 225 Hz subchannel gridlines
                lcd.fill(wf_x, spec_y, WF_W as i32, SPEC_H, 0x0002);
                for ch in 1..8usize {
                    let gx = wf_x + (ch * 3 * BIN_W) as i32;
                    lcd.fill(gx, spec_y, 1, SPEC_H, 0x1082);
                }
                // Live spectrum bars + bright top peak cap
                for (b, &lvl) in spec_lvls.iter().enumerate() {
                    let bar_h = ((lvl as i32 * (SPEC_H - 2)) / 15).max(1);
                    let bx = wf_x + (b * BIN_W) as i32;
                    let by = spec_y + SPEC_H - bar_h;
                    let fill_col = if newest_tx { 0xA000 } else { 0x12D4 };
                    let cap_col = if newest_tx { AMBER } else { CYAN };
                    lcd.fill(bx + 1, by, (BIN_W - 2) as i32, bar_h, fill_col);
                    lcd.fill(bx + 1, by, (BIN_W - 2) as i32, 2.min(bar_h), cap_col);
                }
                // FT8 / WSPR TX frequency marker tick + hairline on the spectrum
                if ft8_mode || wspr_mode {
                    let tx_x = if wspr_mode {
                        wf_x + (((marker_hz.clamp(1_383, 1_617) - 1_383) as i32 * WF_W as i32) / 234)
                    } else {
                        wf_x + (((marker_hz.clamp(300, 1_900) - 300) as i32 * WF_W as i32) / 1_600)
                    };
                    lcd.fill((tx_x - 2).max(wf_x), spec_y, 5, 3, RED);
                    lcd.fill(tx_x.clamp(wf_x, wf_x + WF_W as i32 - 1), spec_y, 1, SPEC_H, RED);
                }
                // Frequency axis labels + slot countdown
                lcd.fill(0, axis_y, W, AXIS_H, BG);
                if wspr_mode {
                    lcd.text4(wf_x, axis_y + 10, b"1.4k", &UI_12, DIM, BG);
                    lcd.text4(wf_x + 76, axis_y + 10, b"1.5k", &UI_12, DIM, BG);
                    lcd.text4(wf_x + 140, axis_y + 10, b"1.6k", &UI_12, DIM, BG);
                } else if ft8_mode {
                    lcd.text4(wf_x, axis_y + 10, b"300", &UI_12, DIM, BG);
                    lcd.text4(wf_x + 70, axis_y + 10, b"900", &UI_12, DIM, BG);
                    lcd.text4(wf_x + 142, axis_y + 10, b"1.5k", &UI_12, DIM, BG);
                } else {
                    lcd.text4(wf_x, axis_y + 10, b"600", &UI_12, DIM, BG);
                    lcd.text4(wf_x + 58, axis_y + 10, b"1.2k", &UI_12, DIM, BG);
                    lcd.text4(wf_x + 116, axis_y + 10, b"1.8k", &UI_12, DIM, BG);
                }
                let mut tr = Buf::<32>::new();
                let _ = uwrite!(tr, "T+{}s", slot_sec);
                let tx_lbl_x = if slot_sec >= 100 { W - 48 } else { W - 42 };
                lcd.text4(tx_lbl_x, axis_y + 10, tr.as_bytes(), &UI_12, if tx_now { RED } else { AMBER }, BG);
            });

            // Stream the 216 x 40 downward-scrolling waterfall in one SPI window (newest row at top!).
            if let Some(host) = app.rad950_host() {
                lcd.window(wf_x, water_y, wf_x + WF_W as i32 - 1, water_y + WATER_H as i32 - 1);
                let mut line = [0u16; WF_W];
                for dy in 0..WATER_H {
                    // Map top row (dy=0) to newest column (WF_COLS - 1), scrolling down in time.
                    let col = WF_COLS - 1 - dy.min(WF_COLS - 1);
                    let is_tx = host.wf.is_tx_col(col);
                    let is_slot = host.wf.is_slot_mark(col);
                    for bin in 0..WF_ROWS {
                        let lvl = host.wf.level(col, bin) as usize;
                        let mut px = if is_tx { TX_PALETTE[lvl & 15] } else { WF_PALETTE[lvl & 15] };
                        if is_slot && lvl < 4 {
                            px = if is_tx { 0x6000 } else { 0x2945 }; // horizontal 10 s slot divider
                        }
                        let base = bin * BIN_W;
                        for k in 0..BIN_W {
                            line[base + k] = px;
                        }
                        // Faint vertical 225 Hz subchannel guide every 3 bins
                        if bin > 0 && bin % 3 == 0 && lvl < 2 && !is_slot {
                            line[base] = if is_tx { 0x2800 } else { 0x1082 };
                        }
                    }
                    lcd.push_buf(&line);
                }
            }
        }
    }

    #[inline(never)]
    fn draw_active(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        if app.rad950_wspr_mode() {
            let ssb_ok = app.radio.ssb_patch;
            let Some(h) = app.rad950_host() else { return };
            let bcn = h.wspr.beacon_on;
            let tx_hz = h.wspr.tx_audio_hz;
            let dbm = h.wspr.tx_dbm;
            let duty = h.wspr.duty;
            let wait_slots = h.wspr.slots_until_tx;
            let tx_n = h.wspr.tx_count;
            let tx_active = matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. }) || h.tx_in_flight;
            let spk_monitor = h.spk_monitor;
            let utc_ok = h.utc_ready();
            let slot_sec = if h.utc_sec == 0 { 0 } else { (h.utc_sec % 120) as u8 };
            let call = h.profile.base_call;
            let call_n = h.profile.call_len as usize;
            let (grid, _) = h.profile.effective_grid(h.gps_grid);
            let notice = h.notice;
            let notice_n = h.notice_len as usize;
            let waiting_utc = !utc_ok && bcn;
            let wh = Mix::new()
                .n(bcn as u32)
                .n(tx_hz as u32)
                .n(dbm as u32)
                .n(duty as u32)
                .n(wait_slots as u32)
                .n(tx_n as u32)
                .n(tx_active as u32)
                .n(spk_monitor as u32)
                .n(utc_ok as u32)
                .n(ssb_ok as u32)
                .n(slot_sec as u32)
                .b(&call[..call_n])
                .b(&grid)
                .b(&notice[..notice_n])
                .get();
            if app.dirty(R_TOP, wh) {
                let y0 = TOP_Y;
                lcd.fill(0, y0, W, 174, BG);
                redraw_box!(false, lcd, (0, y0, W, 174, BG), {
                    let (hdr, hdr_col): (&[u8], u16) = if waiting_utc {
                        (b"WSPR - Need UTC", AMBER)
                    } else if bcn {
                        (b"WSPR Beacon: ON", CYAN)
                    } else {
                        (b"WSPR Monitoring", TEXT)
                    };
                    lcd.text4(10, y0 + 24, hdr, &UI_15B, hdr_col, BG);
                    if tx_active {
                        draw_tx_flag(lcd, W - 36, y0 + 10);
                    } else if spk_monitor {
                        draw_mon_flag(lcd, W - 44, y0 + 10);
                    }
                    let mut st_buf = Buf::<32>::new();
                    let (st_txt, st_col): (&[u8], u16) = if waiting_utc {
                        (b"TX paused: Need UTC", AMBER)
                    } else if tx_active {
                        (b"Transmitting WSPR...", RED)
                    } else if !bcn {
                        (b"Beacon OFF (1=Start)", DIM)
                    } else if wait_slots == 0 {
                        (b"Armed: next even min", GREEN)
                    } else {
                        let _ = uwrite!(st_buf, "Cooling: {} slot(s)", wait_slots);
                        (st_buf.as_bytes(), BLUE)
                    };
                    lcd.text4(10, y0 + 50, st_txt, &UI_14, st_col, BG);
                    if !ssb_ok {
                        lcd.text4(10, y0 + 74, b"NO SSB PATCH! RX deaf", &UI_12B, RED, BG);
                    } else if waiting_utc {
                        lcd.text4(10, y0 + 74, b"GPS, #:WWV, or 1st RX OTA", &UI_12, AMBER, BG);
                    } else {
                        let mut pl = Buf::<32>::new();
                        let cs = core::str::from_utf8(&call[..call_n]).unwrap_or("-");
                        let gs = core::str::from_utf8(&grid).unwrap_or("----");
                        let _ = uwrite!(pl, "TX: {} {} {}dBm (#{})", cs, gs, dbm, tx_n);
                        lcd.text4(10, y0 + 74, pl.as_bytes(), &UI_12, TEXT, BG);
                    }
                    let mut info = Buf::<32>::new();
                    let _ = uwrite!(info, "TX {}Hz {}  T+{}/120s", tx_hz, duty.label(), slot_sec);
                    lcd.text4(10, y0 + 98, info.as_bytes(), &UI_12, CYAN, BG);
                    lcd.text4(10, y0 + 120, b"<> +-10Hz  ^v Clear  9 dBm", &UI_12, DIM, BG);
                    if notice_n > 0 {
                        lcd.text4(10, y0 + 148, &notice[..notice_n], &UI_12, AMBER, BG);
                    }
                });
            }
            self.draw_panafall_at(app, lcd, TOP_Y + 174);
            return;
        }
        if app.rad950_ft8_mode() {
            let ssb_ok = app.radio.ssb_patch;
            let Some(h) = app.rad950_host() else { return };
            let stage = h.ft8.stage;
            let tx_hz = h.ft8.tx_audio_hz;
            let parity = h.ft8.tx_parity;
            let tx_active = matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. }) || h.tx_in_flight;
            let spk_monitor = h.spk_monitor;
            let saved = h.saved_ack;
            let utc_ok = h.utc_ready();
            let slot_sec = if h.utc_sec == 0 { 0 } else { (h.utc_sec % 15) as u8 };
            let peer_b = h.ft8.peer;
            let peer_n = h.ft8.peer_len as usize;
            let last_tx = h.ft8.last_tx_text;
            let last_tx_n = h.ft8.last_tx_len as usize;
            let ftxt = h.ft8.free_text;
            let ftxt_n = h.ft8.free_text_len as usize;
            let is_js8 = h.ft8.js8_mode;
            let is_sos = h.ft8.is_sos();
            let act = h.ft8.activity;
            let qsy_on = h.ft8.hound_qsy_active;
            let notice = h.notice;
            let notice_n = h.notice_len as usize;
            let waiting_utc = !utc_ok && stage != crate::ft8::Ft8Stage::Idle;
            let fh = Mix::new()
                .n(stage as u32)
                .n(tx_hz as u32)
                .n(parity as u32)
                .n(tx_active as u32)
                .n(spk_monitor as u32)
                .n(saved as u32)
                .n(utc_ok as u32)
                .n(ssb_ok as u32)
                .n(slot_sec as u32)
                .n(is_js8 as u32)
                .n(is_sos as u32)
                .n(act as u32)
                .n(qsy_on as u32)
                .b(&peer_b[..peer_n])
                .b(&last_tx[..last_tx_n])
                .b(&ftxt[..ftxt_n])
                .b(&notice[..notice_n])
                .get();
            if app.dirty(R_TOP, fh) {
                let y0 = TOP_Y;
                let tag = if is_js8 {
                    "JS8"
                } else if qsy_on {
                    "HND*"
                } else {
                    match act {
                        crate::ft8::Ft8Activity::Normal => "FT8",
                        crate::ft8::Ft8Activity::Hound => "HND",
                        crate::ft8::Ft8Activity::NaVhf => "VHF",
                        crate::ft8::Ft8Activity::FieldDay => "FD",
                        crate::ft8::Ft8Activity::RttyRu => "RU",
                    }
                };
                lcd.fill(0, y0, W, 174, BG);
                redraw_box!(false, lcd, (0, y0, W, 174, BG), {
                    let mut hdr = Buf::<32>::new();
                    let hdr_col = if peer_n > 0 {
                        let ps = core::str::from_utf8(&peer_b[..peer_n]).unwrap_or("?");
                        let _ = uwrite!(hdr, "{}: {}", tag, ps);
                        TEXT
                    } else if stage == crate::ft8::Ft8Stage::Cq {
                        let _ = uwrite!(hdr, "{} {}", tag, if utc_ok { "Calling CQ" } else { "CQ - Need UTC" });
                        if utc_ok { CYAN } else { AMBER }
                    } else if stage == crate::ft8::Ft8Stage::FreeText {
                        let _ = uwrite!(hdr, "{}: {}", tag, if is_sos { "SOS Beacon" } else { "Free Text" });
                        if is_sos { RED } else { CYAN }
                    } else {
                        let _ = uwrite!(hdr, "{} Listening", tag);
                        TEXT
                    };
                    lcd.text4(10, y0 + 24, hdr.as_bytes(), &UI_15B, hdr_col, BG);
                    if tx_active {
                        draw_tx_flag(lcd, W - 36, y0 + 10);
                    } else if spk_monitor {
                        draw_mon_flag(lcd, W - 44, y0 + 10);
                    }
                    let st_txt: &[u8] = if waiting_utc {
                        b"TX paused: Need UTC"
                    } else if tx_active {
                        b"Transmitting FT8..."
                    } else {
                        match stage {
                            crate::ft8::Ft8Stage::Idle => if saved { b"FT8 QSO logged!" } else { b"Monitoring 15s slots" },
                            crate::ft8::Ft8Stage::Cq => b"Tx6: CQ (auto-answer)",
                            crate::ft8::Ft8Stage::Call => b"Tx1: Calling station",
                            crate::ft8::Ft8Stage::Report => b"Tx2: Sending report",
                            crate::ft8::Ft8Stage::RReport => b"Tx3: Sending R+report",
                            crate::ft8::Ft8Stage::Rr73 => b"Tx4: Sending RR73",
                            crate::ft8::Ft8Stage::Send73 => b"Tx5: Sending 73",
                            crate::ft8::Ft8Stage::FreeText => if is_sos { b"Tx: SOS beacon (0=Stop)" } else { b"Tx: Sending free text" },
                        }
                    };
                    let col = if tx_active {
                        RED
                    } else if waiting_utc {
                        AMBER
                    } else if saved {
                        GREEN
                    } else {
                        BLUE
                    };
                    lcd.text4(10, y0 + 50, st_txt, &UI_14, col, BG);
                    if !ssb_ok {
                        lcd.text4(10, y0 + 74, b"NO SSB PATCH! RX deaf", &UI_12B, RED, BG);
                    } else if waiting_utc {
                        lcd.text4(10, y0 + 74, b"GPS, #:WWV, or 1st RX OTA", &UI_12, AMBER, BG);
                    } else if last_tx_n > 0 {
                        let mut tl = Buf::<32>::new();
                        let s = core::str::from_utf8(&last_tx[..last_tx_n.min(24)]).unwrap_or("");
                        let _ = uwrite!(tl, "TX: {}", s);
                        lcd.text4(10, y0 + 74, tl.as_bytes(), &UI_12, TEXT, BG);
                    } else if stage == crate::ft8::Ft8Stage::FreeText && ftxt_n > 0 {
                        let mut nl = Buf::<32>::new();
                        let s = core::str::from_utf8(&ftxt[..ftxt_n]).unwrap_or("");
                        let _ = uwrite!(nl, "Next: {}", s);
                        lcd.text4(10, y0 + 74, nl.as_bytes(), &UI_12, TEXT, BG);
                    } else if stage == crate::ft8::Ft8Stage::Cq {
                        lcd.text4(10, y0 + 74, b"Waiting for reply...", &UI_12, DIM, BG);
                    }
                    let mut info = Buf::<32>::new();
                    let _ = uwrite!(
                        info,
                        "TX {}Hz {}  T+{}/15s",
                        tx_hz,
                        if parity == 0 { "EVEN" } else { "ODD" },
                        slot_sec
                    );
                    lcd.text4(10, y0 + 98, info.as_bytes(), &UI_12, CYAN, BG);
                    lcd.text4(10, y0 + 120, b"<> +-50Hz  ^v Clear  9 Txt", &UI_12, DIM, BG);
                    if notice_n > 0 {
                        lcd.text4(10, y0 + 148, &notice[..notice_n], &UI_12, AMBER, BG);
                    }
                });
            }
            self.draw_panafall_at(app, lcd, TOP_Y + 174);
            return;
        }
        #[cfg(not(feature = "hiram-exp"))]
        {
            let _ = live;
            self.draw_panafall_at(app, lcd, TOP_Y + 174);
            return;
        }
        #[cfg(feature = "hiram-exp")]
        {
        let mut tx_active = matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. });
        let ssb_ok = app.radio.ssb_patch;
        let mut rows = [empty_row(); MAX_PEERS];
        let (mode, active_row, saved_ack, notice_len, spk_monitor, utc_ok, tx_frame_kind) =
            if let Some(h) = app.rad950_host() {
                tx_active |= h.tx_in_flight;
                let n = h.engine.activity_rows(&mut rows);
                let matched = h
                    .target_peer
                    .and_then(|tp| rows[..n].iter().copied().find(|r| r.peer == tp))
                    .or_else(|| rows[..n].iter().copied().find(|r| r.owed_reply.is_some()));
                (
                    h.engine.mode(),
                    matched,
                    h.saved_ack,
                    h.notice_len,
                    h.spk_monitor,
                    h.utc_ready(),
                    h.tx_frame_kind,
                )
            } else {
                (OpMode::Monitor, None, false, 0, false, false, 0)
            };
        let owed = active_row.and_then(|r| r.owed_reply);
        let logged = active_row.is_some_and(|r| r.logged);
        let waiting_utc = !utc_ok && matches!(mode, OpMode::AutoCq { .. } | OpMode::Pounce);
        let action: &[u8] = if waiting_utc {
            b"TX paused: waiting UTC"
        } else {
            plain_qso_action(mode, owed, tx_frame_kind, logged, tx_active, saved_ack)
        };
        let h = Mix::new()
            .n(tx_active as u32)
            .n(spk_monitor as u32)
            .n(utc_ok as u32)
            .n(ssb_ok as u32)
            .n(tx_frame_kind as u32)
            .n(matches!(mode, OpMode::AutoCq { .. }) as u32)
            .n(owed.map_or(0, |b| 1 + b as u32))
            .n(logged as u32)
            .n(active_row.map_or(0, |r| r.peer.raw()))
            .n(active_row.map_or(0, |r| r.grid4 as u32))
            .n(active_row.map_or(0, |r| r.snr_db as u32))
            .n(saved_ack as u32)
            .n(notice_len as u32)
            .get();
        if app.dirty(R_TOP, h) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 174, BG);
            redraw_box!(false, lcd, (0, y0, W, 174, BG), {
                let mut peer_line = Buf::<32>::new();
                let title_col = if let Some(r) = active_row {
                    let mut cb = [0u8; 6];
                    let cn = r.peer.decode(&mut cb);
                    let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                    let gb = decode_grid4(r.grid4).unwrap_or(*b"----");
                    let gs = core::str::from_utf8(&gb).unwrap_or("----");
                    let _ = uwrite!(peer_line, "Peer: {} ({})", cs, gs);
                    TEXT
                } else if matches!(mode, OpMode::AutoCq { .. }) {
                    if utc_ok {
                        let _ = uwrite!(peer_line, "Calling CQ");
                        CYAN
                    } else {
                        let _ = uwrite!(peer_line, "CQ - Need UTC");
                        AMBER
                    }
                } else {
                    let _ = uwrite!(peer_line, "RAD950 Listening");
                    TEXT
                };
                lcd.text4(10, y0 + 24, peer_line.as_bytes(), &UI_15B, title_col, BG);
                if tx_active {
                    draw_tx_flag(lcd, W - 36, y0 + 10);
                } else if spk_monitor {
                    draw_mon_flag(lcd, W - 44, y0 + 10);
                }

                let act_col = if tx_active {
                    RED
                } else if waiting_utc {
                    AMBER
                } else if saved_ack {
                    GREEN
                } else {
                    BLUE
                };
                lcd.text4(10, y0 + 52, action, &UI_14, act_col, BG);

                if !ssb_ok {
                    lcd.text4(10, y0 + 78, b"NO SSB PATCH! RX deaf", &UI_12B, RED, BG);
                    lcd.text4(10, y0 + 98, b"Install SSB via Console", &UI_12, AMBER, BG);
                } else if waiting_utc {
                    lcd.text4(10, y0 + 78, b"GPS sky or #: WWV Sync", &UI_12, AMBER, BG);
                    lcd.text4(10, y0 + 98, b"Auto-syncs on 1st RX", &UI_12, DIM, BG);
                } else if let Some(r) = active_row {
                    let mut sline = Buf::<32>::new();
                    let _ = uwrite!(sline, "Last SNR: {} dB", r.snr_db);
                    lcd.text4(10, y0 + 78, sline.as_bytes(), &UI_12, DIM, BG);
                } else if matches!(mode, OpMode::AutoCq { .. }) {
                    lcd.text4(10, y0 + 78, b"Listening for reply...", &UI_12, DIM, BG);
                }
                if saved_ack {
                    use crate::rad950::GridAward;
                    let (award, q_peer) = app
                        .rad950_host()
                        .map_or((GridAward::None, None), |h| (h.last_qso_award, h.last_qso.map(|q| q.peer)));
                    let mut sb = Buf::<32>::new();
                    let col = match award {
                        GridAward::NewGrid => AMBER,
                        GridAward::NewBandGrid => CYAN,
                        GridAward::None => GREEN,
                    };
                    if let Some(p) = q_peer {
                        let mut cb = [0u8; 6];
                        let cn = p.decode(&mut cb);
                        let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                        match award {
                            GridAward::NewGrid => {
                                let _ = uwrite!(sb, "NEW GRID {} (2=Chat)", cs);
                            }
                            GridAward::NewBandGrid => {
                                let _ = uwrite!(sb, "NEW BND {} (2=Chat)", cs);
                            }
                            GridAward::None => {
                                let _ = uwrite!(sb, "Saved {} (2=Chat)", cs);
                            }
                        }
                    } else {
                        let _ = uwrite!(sb, "Saved to flash log");
                    }
                    lcd.text4(10, y0 + 122, sb.as_bytes(), &UI_14, col, BG);
                }
                if let Some(host) = app.rad950_host() {
                    let nb = host.notice_bytes();
                    if !nb.is_empty() {
                        lcd.text4(10, y0 + 148, nb, &UI_12, AMBER, BG);
                    }
                }
            });
        }
        // Place panafall below the status area (`y = 198..274`) so it never overwrites Active text!
        self.draw_panafall_at(app, lcd, TOP_Y + 174);
        }
    }

    #[inline(never)]
    fn draw_setup(self, app: &mut App, lcd: &mut impl Panel) {
        let Some(h) = app.rad950_host() else { return };
        let prof = h.profile;
        #[cfg(feature = "hiram-exp")]
        let sc = h.chat.station_card;
        let gps_grid = h.gps_grid;
        let y0 = TOP_Y + 4;
        let row_h = 24;
        for slot in 0..SETUP_VISIBLE {
            let i = self.top as usize + slot;
            if i >= SETUP_ROWS {
                break;
            }
            let selected = i == self.sel as usize;
            let mut val = Buf::<16>::new();
            let label: &[u8] = match i {
                0 => {
                    let s = core::str::from_utf8(prof.base_call_bytes()).unwrap_or("");
                    let _ = uwrite!(val, "{}", if s.is_empty() { "---" } else { s });
                    b"Base call"
                }
                1 => {
                    let s = core::str::from_utf8(&prof.prefix[..prof.prefix_len as usize]).unwrap_or("");
                    let _ = uwrite!(val, "{}", if s.is_empty() { "None" } else { s });
                    b"Prefix"
                }
                2 => {
                    if prof.suffix == 0 {
                        let _ = uwrite!(val, "Off");
                    } else {
                        let _ = uwrite!(val, "-{}", prof.suffix);
                    }
                    b"Suffix"
                }
                3 => {
                    let _ = uwrite!(val, "{}", if prof.use_gps_grid { "GPS" } else { "Manual" });
                    b"Grid src"
                }
                4 => {
                    let g = core::str::from_utf8(&prof.manual_grid).unwrap_or("----");
                    let _ = uwrite!(val, "{}", g);
                    b"Man grid"
                }
                5 => {
                    let d = prof.dial();
                    let _ = uwrite!(val, "{} ", band_label(d));
                    push_khz3(&mut val, d);
                    b"USB dial"
                }
                6 => {
                    let _ = uwrite!(val, "{}Hz", prof.rx_corr_hz);
                    b"RX offset"
                }
                7 => {
                    let _ = uwrite!(val, "{}ppm", prof.rx_ppm);
                    b"RX trim"
                }
                8 => {
                    let _ = uwrite!(val, "{}ppm", prof.tx_ppm);
                    b"TX trim"
                }
                9 => {
                    let p = match prof.tx_power {
                        0 => "Low",
                        1 => "Mid",
                        _ => "High",
                    };
                    let _ = uwrite!(val, "{}", p);
                    b"TX power"
                }
                10 => {
                    let _ = uwrite!(val, "{}", if prof.alert_tones { "On" } else { "Off" });
                    b"Alert tones"
                }
                #[cfg(feature = "hiram-exp")]
                11 => {
                    let c = match prof.coop_rx {
                        CoopRxMode::Off => "Off",
                        CoopRxMode::Capture => "Capture",
                    };
                    let _ = uwrite!(val, "{}", c);
                    b"Coop RX"
                }
                #[cfg(feature = "hiram-exp")]
                12 => {
                    let l = match prof.coop_link {
                        CoopLink::Usb => "USB",
                        CoopLink::Bluetooth => "Bluetooth",
                    };
                    let _ = uwrite!(val, "{}", l);
                    b"Coop link"
                }
                #[cfg(feature = "hiram-exp")]
                13 => {
                    use ferrite_core::rad950::urad950::chat::rig_name;
                    let _ = uwrite!(val, "{}", rig_name(sc.rig));
                    b"Card rig"
                }
                #[cfg(feature = "hiram-exp")]
                14 => {
                    use ferrite_core::rad950::urad950::chat::ant_name;
                    let _ = uwrite!(val, "{}", ant_name(sc.ant));
                    b"Card ant"
                }
                #[cfg(feature = "hiram-exp")]
                15 => {
                    if sc.height_m == 127 {
                        let _ = uwrite!(val, "Unset");
                    } else {
                        let _ = uwrite!(val, "{} m", sc.height_m);
                    }
                    b"Ant height"
                }
                #[cfg(feature = "hiram-exp")]
                16 => {
                    let _ = uwrite!(val, "{}", if sc.amp { "Ext amp" } else { "Barefoot" });
                    b"Card amp"
                }
                _ => {
                    let _ = uwrite!(val, "Open");
                    b"Send distress..."
                }
            };
            let rh = Mix::new().n(i as u32).n(selected as u32).b(label).b(val.as_bytes()).get();
            if app.dirty(R_ROW + slot, rh) {
                let y = y0 + slot as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    lcd.text4(8, y + 16, label, &UI_12, fg, bg);
                    lcd.text4(W - 96, y + 16, val.as_bytes(), &UI_12, fg, bg);
                });
            }
        }
        // Live identity + effective grid preview at bottom of Setup.
        let mut id_buf = [0u8; 16];
        let id_len = prof.format_identity(&mut id_buf);
        let (eff_g, _) = prof.effective_grid(gps_grid);
        let ph = Mix::new().b(&id_buf[..id_len]).b(&eff_g).get();
        if app.dirty(R_NOTE, ph) {
            let y = y0 + SETUP_VISIBLE as i32 * row_h + 6;
            lcd.fill(0, y, W, 24, BG);
            redraw_box!(false, lcd, (0, y, W, 24, BG), {
                let mut pv = Buf::<32>::new();
                let id_s = core::str::from_utf8(&id_buf[..id_len]).unwrap_or("?");
                let g_s = core::str::from_utf8(&eff_g).unwrap_or("----");
                let _ = uwrite!(pv, "On air: {} {}", id_s, g_s);
                lcd.text4(8, y + 16, pv.as_bytes(), &UI_12, GREEN, BG);
            });
        }
    }

    // ---- Log, Stats, and Worked Grids (Milestone 2) ----

    #[inline(never)]
    fn key_log(mut self, app: &mut App, k: Key) {
        let total = app.rad950_host().map_or(0, |h| {
            let mut tmp = [None; 32];
            h.store.read_newest(0, h.log_grid_filter, &mut tmp)
        });
        match k {
            Key::Exit => {
                if let Some(h) = app.rad950_host_mut() {
                    h.log_grid_filter = None;
                }
                if (self.field & 0x8000) != 0 {
                    app.screen = Screen::Rad950(Rad950Scr {
                        page: PAGE_GRIDS_FIELD,
                        field: self.field & 0x7FFF,
                        sub: self.sub,
                        sel: 0,
                        top: 1,
                    });
                } else {
                    app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                }
                return;
            }
            Key::Up if total > 0 => {
                self.sel = if self.sel == 0 { (total - 1) as u8 } else { self.sel - 1 };
                if (self.sel as usize) < self.top as usize {
                    self.top = self.sel;
                } else if (self.sel as usize) >= self.top as usize + LOG_ROWS {
                    self.top = (self.sel as usize + 1 - LOG_ROWS) as u8;
                }
            }
            Key::Down if total > 0 => {
                self.sel = ((self.sel as usize + 1) % total) as u8;
                if (self.sel as usize) < self.top as usize {
                    self.top = self.sel;
                } else if (self.sel as usize) >= self.top as usize + LOG_ROWS {
                    self.top = (self.sel as usize + 1 - LOG_ROWS) as u8;
                }
            }
            Key::Menu if (self.sel as usize) < total => {
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_LOG_DETAIL, ..self });
                return;
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    fn key_log_detail(self, app: &mut App, k: Key) {
        if k == Key::Exit {
            app.screen = Screen::Rad950(Rad950Scr { page: PAGE_LOG, ..self });
        }
    }

    fn key_stats(mut self, app: &mut App, k: Key) {
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                return;
            }
            Key::Left | Key::Right | Key::Menu => {
                self.sel ^= 1;
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn key_grids_overview(mut self, app: &mut App, k: Key) {
        let mut lon_f = (self.field / 18).min(17) as i32;
        let mut lat_f = (self.field % 18) as i32;
        match k {
            Key::Exit => {
                if self.top > 0 {
                    self.top -= 1; // Zoom out: Region 3x -> World 1x
                } else {
                    app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                    return;
                }
            }
            Key::Left => lon_f = (lon_f - 1).rem_euclid(18),
            Key::Right => lon_f = (lon_f + 1).rem_euclid(18),
            Key::Up => lat_f = (lat_f + 1).rem_euclid(18), // north is higher lat_f
            Key::Down => lat_f = (lat_f - 1).rem_euclid(18),
            Key::Star => self.sel = (self.sel + 1) % 5,
            Key::Digit(d @ 1..=5) => self.sel = d - 1,
            Key::Menu => {
                if self.top == 0 {
                    self.top = 1; // Zoom in: World 1x -> Region 3x
                } else {
                    app.screen = Screen::Rad950(Rad950Scr {
                        page: PAGE_GRIDS_FIELD,
                        field: self.field,
                        sub: 31,
                        sel: self.sel,
                        top: 1,
                    });
                    return;
                }
            }
            _ => {}
        }
        self.field = (lon_f * 18 + lat_f) as u16;
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn key_grids_field(mut self, app: &mut App, k: Key) {
        let mut lon_s = (self.sub / 10).min(9) as i32;
        let mut lat_s = (self.sub % 10) as i32;
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr {
                    page: PAGE_GRIDS_OVERVIEW,
                    field: self.field,
                    sel: self.sel,
                    top: 1, // Return to 3x Region view
                    sub: self.sub,
                });
                return;
            }
            Key::Left => lon_s = (lon_s - 1).rem_euclid(10),
            Key::Right => lon_s = (lon_s + 1).rem_euclid(10),
            Key::Up => lat_s = (lat_s + 1).rem_euclid(10),
            Key::Down => lat_s = (lat_s - 1).rem_euclid(10),
            Key::Star => self.sel = (self.sel + 1) % 5,
            Key::Digit(d @ 1..=5) => self.sel = d - 1,
            Key::Menu => {
                let fl = field_letters(self.field);
                let g4 = [fl[0], fl[1], b'0' + lon_s as u8, b'0' + lat_s as u8];
                if let Some(h) = app.rad950_host_mut() {
                    h.log_grid_filter = Some(g4);
                }
                app.screen = Screen::Rad950(Rad950Scr {
                    page: PAGE_LOG,
                    sel: 0,
                    top: 0,
                    field: self.field | 0x8000,
                    sub: self.sub,
                });
                return;
            }
            _ => {}
        }
        self.sub = (lon_s * 10 + lat_s) as u8;
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn draw_log(self, app: &mut App, lcd: &mut impl Panel) {
        let mut page = [None; LOG_ROWS];
        let (n, count, cached, full, filter) = if let Some(h) = app.rad950_host() {
            let n = h.store.read_newest(self.top as u16, h.log_grid_filter, &mut page);
            (n, h.store.count(), h.store.cached_len(), h.store.is_full(), h.log_grid_filter)
        } else {
            (0, 0, 0, false, None)
        };
        let th = Mix::new()
            .n(count as u32)
            .n(cached as u32)
            .n(full as u32)
            .b(&filter.unwrap_or(*b"----"))
            .get();
        if app.dirty(R_TOP, th) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 24, BG);
            redraw_box!(false, lcd, (0, y0, W, 24, BG), {
                let mut head = Buf::<32>::new();
                if let Some(gf) = filter {
                    let gs = core::str::from_utf8(&gf).unwrap_or("----");
                    let _ = uwrite!(head, "Log grid {} ({})", gs, n);
                } else if full {
                    let _ = uwrite!(head, "Log FULL ({} saved)", count);
                } else if count > cached {
                    let _ = uwrite!(head, "Saved: {} (latest {})", count, cached);
                } else {
                    let _ = uwrite!(head, "Saved contacts: {}", count);
                }
                let col = if full { AMBER } else { TEXT };
                lcd.text4(8, y0 + 16, head.as_bytes(), &UI_12B, col, BG);
                lcd.fill(0, y0 + 23, W, 1, RULE);
            });
        }
        let list_y = TOP_Y + 26;
        let row_h = 30;
        for (i, &row) in page.iter().enumerate() {
            let idx = self.top as usize + i;
            let selected = idx == self.sel as usize && i < n;
            let mut rh = Mix::new().n(selected as u32).n(idx as u32);
            if let Some(c) = row {
                rh = rh.n(c.seq).b(&c.peer_id).b(&c.peer_grid);
            }
            if app.dirty(R_ROW + i, rh.get()) {
                let y = list_y + i as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                let dim = if selected { BLUE_FG } else { DIM };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    if let Some(c) = row {
                        let ps = core::str::from_utf8(c.peer_bytes()).unwrap_or("?");
                        let gs = core::str::from_utf8(&c.peer_grid).unwrap_or("----");
                        let mut left = Buf::<32>::new();
                        let _ = uwrite!(left, "{} {}", ps, gs);
                        lcd.text4(8, y + 20, left.as_bytes(), &UI_14, fg, bg);

                        let mut right = Buf::<16>::new();
                        let _ = uwrite!(right, "{}/{}dB", c.rx_snr_db, c.tx_snr_db);
                        lcd.text4(W - 76, y + 20, right.as_bytes(), &UI_12, dim, bg);
                    } else if i == 0 && n == 0 {
                        lcd.text4(8, y + 20, b"No saved contacts", &UI_12, DIM, BG);
                    }
                });
            }
        }
    }

    #[inline(never)]
    fn draw_log_detail(self, app: &mut App, lcd: &mut impl Panel) {
        let mut one = [None; 1];
        let rec: Option<SavedContact> = app.rad950_host().and_then(|h| {
            h.store.read_newest(self.sel as u16, h.log_grid_filter, &mut one);
            one[0]
        });
        let h = Mix::new().n(self.sel as u32).n(rec.map_or(0, |r| r.seq)).get();
        if app.dirty(R_TOP, h) {
            let y0 = TOP_Y + 6;
            lcd.fill(0, y0, W, 200, BG);
            redraw_box!(false, lcd, (0, y0, W, 200, BG), {
                if let Some(c) = rec {
                    let ps = core::str::from_utf8(c.peer_bytes()).unwrap_or("?");
                    let ms = core::str::from_utf8(c.my_bytes()).unwrap_or("?");
                    let pg = core::str::from_utf8(&c.peer_grid).unwrap_or("----");
                    let mg = core::str::from_utf8(&c.my_grid).unwrap_or("----");
                    let mut l1 = Buf::<32>::new();
                    let _ = uwrite!(l1, "{} ({})", ps, pg);
                    lcd.text4(10, y0 + 18, l1.as_bytes(), &UI_15B, TEXT, BG);

                    let mut l2 = Buf::<32>::new();
                    let _ = uwrite!(l2, "My: {} ({})", ms, mg);
                    lcd.text4(10, y0 + 46, l2.as_bytes(), &UI_12, DIM, BG);

                    let mut l3 = Buf::<32>::new();
                    let _ = uwrite!(l3, "SNR RX {} / TX {} dB", c.rx_snr_db, c.tx_snr_db);
                    lcd.text4(10, y0 + 72, l3.as_bytes(), &UI_12, GREEN, BG);

                    let mut l4 = Buf::<32>::new();
                    l4.push(b"Dial: ");
                    push_khz3(&mut l4, c.dial_hz10);
                    l4.push(b" MHz");
                    lcd.text4(10, y0 + 98, l4.as_bytes(), &UI_12, TEXT, BG);

                    let mut l5 = Buf::<32>::new();
                    let hh = (c.utc_sec / 3600) % 24;
                    let mm = (c.utc_sec / 60) % 60;
                    let ss = c.utc_sec % 60;
                    let _ = uwrite!(l5, "UTC {}:{}:{} #{}", hh, mm, ss, c.seq);
                    lcd.text4(10, y0 + 124, l5.as_bytes(), &UI_12, DIM, BG);
                } else {
                    lcd.text4(10, y0 + 20, b"Record unavailable", &UI_12, DIM, BG);
                }
            });
        }
    }

    #[inline(never)]
    fn draw_stats(self, app: &mut App, lcd: &mut impl Panel) {
        let today_mode = (self.sel & 1) != 0;
        let (st, utc_known) = if let Some(h) = app.rad950_host() {
            let day = if today_mode {
                (h.utc_sec != 0).then_some(h.utc_sec / 86_400)
            } else {
                None
            };
            let st = if today_mode && day.is_none() {
                crate::rad950::SavedStats::default()
            } else {
                h.store.stats(day)
            };
            (st, h.utc_sec != 0)
        } else {
            (crate::rad950::SavedStats::default(), false)
        };
        let h = Mix::new()
            .n(today_mode as u32)
            .n(utc_known as u32)
            .n(st.contacts as u32)
            .n(st.unique_stations as u32)
            .n(st.unique_grids as u32)
            .n(st.best_rx_snr as u32)
            .n(st.best_tx_snr as u32)
            .get();
        if app.dirty(R_TOP, h) {
            let y0 = TOP_Y + 6;
            lcd.fill(0, y0, W, 200, BG);
            redraw_box!(false, lcd, (0, y0, W, 200, BG), {
                let title: &[u8] = if today_mode { b"Today (UTC)" } else { b"All saved" };
                lcd.text4(10, y0 + 18, title, &UI_15B, BLUE, BG);
                if today_mode && !utc_known {
                    lcd.text4(10, y0 + 50, b"Waiting for UTC date", &UI_12, AMBER, BG);
                } else {
                    let mut b1 = Buf::<32>::new();
                    let _ = uwrite!(b1, "Contacts:  {}", st.contacts);
                    lcd.text4(10, y0 + 52, b1.as_bytes(), &UI_14, TEXT, BG);

                    let mut b2 = Buf::<32>::new();
                    let _ = uwrite!(b2, "Stations:  {}", st.unique_stations);
                    lcd.text4(10, y0 + 80, b2.as_bytes(), &UI_14, TEXT, BG);

                    let mut b3 = Buf::<32>::new();
                    let _ = uwrite!(b3, "Grids:     {}", st.unique_grids);
                    lcd.text4(10, y0 + 108, b3.as_bytes(), &UI_14, GREEN, BG);

                    let mut b4 = Buf::<32>::new();
                    if st.has_snr {
                        let _ = uwrite!(b4, "Best SNR: {} / {} dB", st.best_rx_snr, st.best_tx_snr);
                    } else {
                        let _ = uwrite!(b4, "Best SNR: --");
                    }
                    lcd.text4(10, y0 + 138, b4.as_bytes(), &UI_12, DIM, BG);
                }
            });
        }
    }

    #[inline(never)]
    fn draw_grids_overview(self, app: &mut App, lcd: &mut impl Panel) {
        const LAND: u16 = 0x19C4;

        let band_opt = grid_band_opt(self.sel);
        let accent = grid_band_color(self.sel);
        let zoom_region = self.top > 0;
        let (mask, home_field) = if let Some(h) = app.rad950_host() {
            let (eff_g, _) = h.profile.effective_grid(h.gps_grid);
            let hf = crate::rad950::grid4_to_field_square(&eff_g).map(|(fi, _)| fi);
            (h.store.field_mask_for_band(band_opt), hf)
        } else {
            ([0u32; 11], None)
        };
        let worked_fields: u32 = mask.iter().map(|w| w.count_ones()).sum();
        let fl = field_letters(self.field);
        let sel_worked = {
            let i = self.field as usize;
            i < 324 && (mask[i / 32] & (1u32 << (i % 32))) != 0
        };
        let mut h = Mix::new()
            .n(self.field as u32)
            .n(self.sel as u32)
            .n(self.top as u32)
            .n(worked_fields);
        for w_word in mask {
            h = h.n(w_word);
        }
        if app.dirty(R_TOP, h.get()) {
            let y0 = TOP_Y;
            let sel_lon = (self.field / 18).min(17) as usize;
            let sel_lat = (self.field % 18).min(17) as usize;
            let start_lon = (sel_lon as i32 - 3).clamp(0, 12) as usize;
            let start_lat = (sel_lat as i32 - 2).clamp(0, 12) as usize;
            lcd.fill(0, y0, W, 268, BG);
            redraw_box!(false, lcd, (0, y0, W, 268, BG), {
                let mut hdr = Buf::<32>::new();
                let fs = core::str::from_utf8(&fl).unwrap_or("??");
                let st = if sel_worked { "worked" } else { "empty" };
                let _ = uwrite!(hdr, "Field {} ({}) {}/324", fs, st, worked_fields);
                lcd.text4(8, y0 + 16, hdr.as_bytes(), &UI_12B, TEXT, BG);
                let ztag: &[u8] = if zoom_region { b"3x" } else { b"1x" };
                lcd.text4(W - 26, y0 + 16, ztag, &UI_12B, accent, BG);

                // Band filter pills: All / 10m / 12m / 15m / 17m
                draw_band_pills(lcd, y0 + 23, self.sel);

                let mx0 = 12i32;
                let my0 = y0 + 48;
                let mw = 216usize;
                let mh = 162usize;
                if !zoom_region {
                    blit_grids_world(lcd, mx0, my0, mw, mh, &mask, home_field, sel_lon, sel_lat, accent);
                } else {
                    blit_grids_region(lcd, app, mx0, my0, mw, mh, band_opt, start_lon, start_lat, sel_lon, sel_lat, accent);
                }

                // Bottom legend bar
                let ly = my0 + mh as i32 + 16;
                lcd.fill(12, ly - 10, 10, 10, accent);
                lcd.text4(26, ly, b"Worked", &UI_12, TEXT, BG);
                lcd.fill(82, ly - 10, 10, 10, LAND);
                lcd.text4(96, ly, b"Land", &UI_12, DIM, BG);
                lcd.fill(138, ly - 8, 6, 6, WHITE);
                lcd.text4(148, ly, b"Home", &UI_12, DIM, BG);
            });
        }
    }

    #[inline(never)]
    fn draw_grids_field(self, app: &mut App, lcd: &mut impl Panel) {

        let band_opt = grid_band_opt(self.sel);
        let accent = grid_band_color(self.sel);
        let sqs = app
            .rad950_host()
            .map_or([0u16; 100], |h| h.store.field_squares_for_band(self.field, band_opt));
        let fl = field_letters(self.field);
        let sel_sq = (self.sub as usize).min(99);
        let sel_cnt = sqs[sel_sq];
        let lon_s = sel_sq / 10;
        let lat_s = sel_sq % 10;
        let g4 = [fl[0], fl[1], b'0' + lon_s as u8, b'0' + lat_s as u8];
        let mut h = Mix::new().n(self.field as u32).n(self.sub as u32).n(self.sel as u32);
        for &c in &sqs {
            if c != 0 {
                h = h.n(c as u32);
            }
        }
        if app.dirty(R_TOP, h.get()) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 268, BG);
            redraw_box!(false, lcd, (0, y0, W, 268, BG), {
                let mut hdr = Buf::<32>::new();
                let gs = core::str::from_utf8(&g4).unwrap_or("----");
                let _ = uwrite!(hdr, "Grid {}: {} QSO", gs, sel_cnt);
                lcd.text4(8, y0 + 16, hdr.as_bytes(), &UI_12B, TEXT, BG);
                lcd.text4(W - 32, y0 + 16, b"10x", &UI_12B, accent, BG);

                // Band filter pills
                draw_band_pills(lcd, y0 + 23, self.sel);

                // 10x10 square grid (200x160 px, 20x16 per square) over zoomed coastline for this field.
                let gx = 20i32;
                let gy = y0 + 48;
                let mw = 200usize;
                let mh = 160usize;
                blit_grids_field(lcd, gx, gy, mw, mh, self.field, &sqs, sel_sq, accent);

                let ly = gy + mh as i32 + 16;
                lcd.text4(20, ly, b"OK Open log for grid", &UI_12, DIM, BG);
            });
        }
    }

    // ---- RAD950 Conversation Extension (Invite -> Ask -> Station Card -> Phrase -> Typed -> End) ----

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_chat(mut self, app: &mut App, k: Key) {
        use ferrite_core::rad950::urad950::chat::RendezvousAction;
        let (phase, has_offer, has_move, move_expired, has_rem, count) = app.rad950_host().map_or(
            (ChatPhase::Idle, false, false, false, false, 0usize),
            |h| {
                (
                    h.chat.phase,
                    h.chat.pending_offer.is_some(),
                    h.chat.active_move.is_some(),
                    h.chat.active_move.is_some_and(|m| m.expired),
                    h.chat.saved_reminder.is_some(),
                    h.chat.entry_count as usize,
                )
            },
        );
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                return;
            }
            Key::Digit(0) => {
                if has_offer {
                    if let Some(h) = app.rad950_host_mut() {
                        let slot = h.current_slot();
                        h.chat.respond_offer(RendezvousAction::Decline, slot);
                    }
                    return;
                }
                if move_expired {
                    if let Some(h) = app.rad950_host_mut() {
                        if let Some(src_dial) = h.chat.return_from_move() {
                            if let Some(idx) = RAD950_DIALS.iter().position(|&d| d == src_dial) {
                                h.profile.dial_idx = idx as u8;
                                h.sync_engine_config();
                            }
                        }
                    }
                    app.rad950_retune();
                    app.show_toast(b"RAD950", b"Returned to source", false);
                    return;
                }
                let mut stay_for_end = false;
                if let Some(h) = app.rad950_host_mut() {
                    if phase == ChatPhase::IncomingInvite {
                        h.chat.decline_invite();
                    } else {
                        let was_active = phase == ChatPhase::Active && !h.chat.pending_end_qsy;
                        h.chat.end_chat();
                        stay_for_end = was_active && h.chat.pending_end_qsy;
                    }
                }
                if !stay_for_end {
                    app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                }
                return;
            }
            Key::Digit(1) if has_offer => {
                if let Some(h) = app.rad950_host_mut() {
                    let slot = h.current_slot();
                    h.chat.respond_offer(RendezvousAction::Counter, slot);
                }
                return;
            }
            Key::Digit(3) if has_move && !move_expired => {
                let mut retuned = false;
                if let Some(h) = app.rad950_host_mut() {
                    if let Some(dest_dial) = h.chat.confirm_move_retune() {
                        if let Some(idx) = RAD950_DIALS.iter().position(|&d| d == dest_dial) {
                            h.profile.dial_idx = idx as u8;
                            h.sync_engine_config();
                            retuned = true;
                        }
                    }
                }
                if retuned {
                    app.rad950_retune();
                    app.show_toast(b"RAD950", b"Retuned to move dial", false);
                }
                return;
            }
            Key::Digit(3) if !has_move && has_rem => {
                if let Some(h) = app.rad950_host_mut() {
                    if let Some(rem) = h.chat.saved_reminder {
                        h.profile.dial_idx = rem.dial_preset.min((RAD950_DIALS.len() - 1) as u8);
                        h.sync_engine_config();
                    }
                }
                app.rad950_retune();
                app.show_toast(b"RAD950", b"Tuned to reminder", false);
                return;
            }
            Key::Up if (self.top as usize) + (if has_offer || has_move || has_rem { 2 } else { 3 }) < count => {
                self.top += 1;
            }
            Key::Down if self.top > 0 => self.top -= 1,
            Key::Menu => {
                if phase == ChatPhase::IncomingInvite {
                    if let Some(h) = app.rad950_host_mut() {
                        h.chat.accept_invite();
                    }
                } else if has_offer {
                    if let Some(h) = app.rad950_host_mut() {
                        let slot = h.current_slot();
                        h.chat.respond_offer(RendezvousAction::Accept, slot);
                    }
                } else if phase == ChatPhase::Active {
                    // Context-aware default: highlight "My station" (row 1) for antenna/rig, "More..." (row 4) for weather.
                    let default_sel = app
                        .rad950_host()
                        .and_then(|h| h.chat.last_peer_topic)
                        .map_or(0u8, |t| match t {
                            0 | 1 => 1,
                            2 => 4,
                            _ => 0,
                        });
                    app.screen = Screen::Rad950(Rad950Scr { page: PAGE_CHAT_REPLY, sel: default_sel, top: 0, field: 0, sub: 0 });
                    return;
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_chat_reply(mut self, app: &mut App, k: Key, store: &impl ChannelStore) {
        use super::text::{open as open_text, TextFor};
        let has_out = app.rad950_host().is_some_and(|h| h.chat.has_outgoing());
        let n_items: u8 = if has_out { 7 } else { 6 };
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::CHAT);
                return;
            }
            Key::Up => self.sel = if self.sel == 0 { n_items - 1 } else { self.sel - 1 },
            Key::Down => self.sel = (self.sel + 1) % n_items,
            Key::Menu => {
                match self.sel {
                    0 => {
                        app.screen = Screen::Rad950(Rad950Scr { page: PAGE_CHAT_PICK, sel: 0, top: 0, field: 0, sub: 0 });
                        return;
                    }
                    1 => {
                        if let Some(h) = app.rad950_host_mut() {
                            h.chat.draft = Some(ChatDraft::StationCard);
                        }
                        app.screen = Screen::Rad950(Rad950Scr::CHAT_PREVIEW);
                        return;
                    }
                    2 => {
                        app.screen = Screen::Rad950(Rad950Scr { page: PAGE_CHAT_PICK, sel: 0, top: 0, field: 0, sub: 1 });
                        return;
                    }
                    3 => {
                        open_text(app, TextFor::Rad950Chat, store);
                        return;
                    }
                    4 => {
                        app.screen = Screen::Rad950(Rad950Scr { page: PAGE_CHAT_MORE, sel: 0, top: 0, field: 0, sub: 0 });
                        return;
                    }
                    5 if has_out => {
                        if let Some(h) = app.rad950_host_mut() {
                            h.chat.cancel_send();
                        }
                        app.screen = Screen::Rad950(Rad950Scr::CHAT);
                        return;
                    }
                    _ => {
                        let mut stay_for_end = false;
                        if let Some(h) = app.rad950_host_mut() {
                            let was_active = h.chat.phase == ChatPhase::Active && !h.chat.pending_end_qsy;
                            h.chat.end_chat();
                            stay_for_end = was_active && h.chat.pending_end_qsy;
                        }
                        app.screen = Screen::Rad950(if stay_for_end { Rad950Scr::CHAT } else { Rad950Scr::OPERATE });
                        return;
                    }
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_chat_more(mut self, app: &mut App, k: Key) {
        use ferrite_core::rad950::urad950::chat::{dial_to_move_band, RendezvousAction, RendezvousCard};
        const MORE_ITEMS: u8 = 5;
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::CHAT_REPLY);
                return;
            }
            Key::Up => self.sel = if self.sel == 0 { MORE_ITEMS - 1 } else { self.sel - 1 },
            Key::Down => self.sel = (self.sel + 1) % MORE_ITEMS,
            Key::Left | Key::Right => {
                let dir: i32 = if k == Key::Left { -1 } else { 1 };
                if let Some(h) = app.rad950_host_mut() {
                    match self.sel {
                        0 => {
                            h.chat.weather_card.cond = ((h.chat.weather_card.cond as i32 - 1 + dir).rem_euclid(7) + 1) as u8;
                        }
                        1 => {
                            let cur = if h.chat.about_card.year_licensed == 0 { 1994 } else { h.chat.about_card.year_licensed as i32 };
                            h.chat.about_card.year_licensed = (cur + dir).clamp(1960, 2026) as u16;
                        }
                        2 | 3 => {
                            let n = RAD950_DIALS.len() as i32;
                            h.chat.offer_dial_idx = (h.chat.offer_dial_idx as i32 + dir).rem_euclid(n) as u8;
                        }
                        _ => {}
                    }
                }
            }
            Key::Menu => {
                match self.sel {
                    0 => {
                        if let Some(h) = app.rad950_host_mut() {
                            h.chat.draft = Some(ChatDraft::WeatherCard);
                        }
                        app.screen = Screen::Rad950(Rad950Scr::CHAT_PREVIEW);
                        return;
                    }
                    1 => {
                        if let Some(h) = app.rad950_host_mut() {
                            h.chat.draft = Some(ChatDraft::AboutCard);
                        }
                        app.screen = Screen::Rad950(Rad950Scr::CHAT_PREVIEW);
                        return;
                    }
                    2 => {
                        if let Some(h) = app.rad950_host_mut() {
                            let utc_min = ((h.utc_sec / 60) % 1440) as u16;
                            h.chat.session_utc_day = h.utc_sec / 86_400;
                            h.chat.draft = Some(ChatDraft::Rendezvous(RendezvousCard::Schedule {
                                action: RendezvousAction::Offer,
                                days_ahead: 1, // Tomorrow at this time
                                utc_min,
                                dial_preset: h.chat.offer_dial_idx,
                                profile: 0,
                                subch: 2,
                                offer_ref: h.chat.next_seq & 7,
                            }));
                        }
                        app.screen = Screen::Rad950(Rad950Scr::CHAT_PREVIEW);
                        return;
                    }
                    3 => {
                        if let Some(h) = app.rad950_host_mut() {
                            let dest = RAD950_DIALS
                                .get(h.chat.offer_dial_idx as usize)
                                .copied()
                                .unwrap_or(RAD950_DIALS[1]);
                            let (band_id, off) = dial_to_move_band(dest).unwrap_or((0, 8200));
                            let slot = if h.last_slot == u32::MAX { 0 } else { h.last_slot };
                            h.chat.source_dial_hz10 = h.profile.dial();
                            h.chat.draft = Some(ChatDraft::Rendezvous(RendezvousCard::MoveFreq {
                                action: RendezvousAction::Offer,
                                band_id,
                                dial_offset_10hz: off,
                                profile: 0,
                                turn_mod64: ((slot + 4) & 0x3F) as u8,
                                subch: 2,
                            }));
                        }
                        app.screen = Screen::Rad950(Rad950Scr::CHAT_PREVIEW);
                        return;
                    }
                    _ => {
                        app.screen = Screen::Rad950(Rad950Scr { page: PAGE_DISTRESS, sel: 0, top: 0, field: 0, sub: 1 });
                        return;
                    }
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_chat_pick(mut self, app: &mut App, k: Key) {
        use ferrite_core::rad950::urad950::chat::{PHRASES, QUESTIONS};
        let list_len = if self.sub == 0 { PHRASES.len() } else { QUESTIONS.len() } as u8;
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::CHAT_REPLY);
                return;
            }
            Key::Up => self.sel = if self.sel == 0 { list_len - 1 } else { self.sel - 1 },
            Key::Down => self.sel = (self.sel + 1) % list_len,
            Key::Menu => {
                if let Some(h) = app.rad950_host_mut() {
                    h.chat.draft = Some(if self.sub == 0 {
                        ChatDraft::Phrase(self.sel)
                    } else {
                        ChatDraft::Question(self.sel)
                    });
                }
                app.screen = Screen::Rad950(Rad950Scr::CHAT_PREVIEW);
                return;
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_chat_preview(self, app: &mut App, k: Key) {
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::CHAT_REPLY);
            }
            Key::Menu => {
                if let Some(h) = app.rad950_host_mut() {
                    h.chat.queue_draft();
                }
                app.screen = Screen::Rad950(Rad950Scr::CHAT);
            }
            _ => {}
        }
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_chat(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        let Some(h) = app.rad950_host() else { return };
        let tx_active = matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. }) || h.tx_in_flight;
        let phase = h.chat.phase;
        let peer = h.chat.peer;
        let secs = h.chat.secs_until_tx_mode(h.utc_sec, h.profile.mode60);
        let count = h.chat.entry_count as usize;
        let entries = h.chat.entries;
        let pending_offer = h.chat.pending_offer;
        let active_move = h.chat.active_move;
        let saved_rem = h.chat.saved_reminder;
        let ending = h.chat.pending_end_qsy;
        let end_reason = h.chat.end_reason;
        let chat_dial = h.active_dial();
        let cur_slot = h.current_slot();

        let mut th = Mix::new()
            .n(phase as u32)
            .n(ending as u32)
            .n(end_reason as u32)
            .n(peer.raw())
            .n(secs as u32)
            .n(tx_active as u32)
            .n(count as u32)
            .n(self.top as u32)
            .n(chat_dial)
            .n(pending_offer.is_some() as u32)
            .n(active_move.map_or(0, |m| m.target_slot ^ ((m.retuned as u32) << 20) ^ ((m.expired as u32) << 21)))
            .n(saved_rem.map_or(0, |r| (r.utc_min as u32) ^ ((r.dial_preset as u32) << 12)));
        for e in &entries[..count] {
            let st_key = match e.status {
                ChatDelivery::None => 0u32,
                ChatDelivery::Queued => 1,
                ChatDelivery::Sending { sent, total } => 2 + ((sent as u32) << 8) + ((total as u32) << 16),
                ChatDelivery::AwaitingAck => 3,
                ChatDelivery::Delivered => 4,
                ChatDelivery::Incomplete => 5,
                ChatDelivery::Cancelled => 6,
            };
            th = th.n(e.from_me as u32).n(st_key).b(e.bytes());
        }
        if app.dirty(R_TOP, th.get()) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 174, BG);
            redraw_box!(false, lcd, (0, y0, W, 174, BG), {
                let mut cb = [0u8; 6];
                let cn = peer.decode(&mut cb);
                let ps = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
                let mut hdr = Buf::<32>::new();
                if phase == ChatPhase::Active {
                    let _ = uwrite!(hdr, "{} ", ps);
                    push_khz3(&mut hdr, chat_dial);
                } else {
                    let _ = uwrite!(hdr, "CHAT {}", ps);
                }
                lcd.text4(8, y0 + 16, hdr.as_bytes(), &UI_14, TEXT, BG);

                // Make the wait visible on the right of the header; red TX flag when transmitting.
                if tx_active {
                    draw_tx_flag(lcd, W - 36, y0 + 3);
                } else {
                    let mut st = Buf::<16>::new();
                    let st_col = match phase {
                        ChatPhase::Inviting => {
                            let _ = uwrite!(st, "Inviting...");
                            AMBER
                        }
                        ChatPhase::IncomingInvite => {
                            let _ = uwrite!(st, "Invite!");
                            AMBER
                        }
                        ChatPhase::Active if ending => {
                            let _ = uwrite!(st, "Ending...");
                            AMBER
                        }
                        ChatPhase::Active => {
                            let _ = uwrite!(st, "TX in {}s", secs);
                            GREEN
                        }
                        ChatPhase::Idle => match end_reason {
                            ChatEndReason::Declined => {
                                let _ = uwrite!(st, "Declined");
                                AMBER
                            }
                            ChatEndReason::NoAnswer => {
                                let _ = uwrite!(st, "No reply");
                                AMBER
                            }
                            _ => {
                                let _ = uwrite!(st, "Ended");
                                DIM
                            }
                        },
                    };
                    lcd.text4(W - 76, y0 + 16, st.as_bytes(), &UI_12, st_col, BG);
                }
                lcd.fill(0, y0 + 22, W, 1, RULE);

                if phase == ChatPhase::IncomingInvite {
                    let mut inv = Buf::<32>::new();
                    let _ = uwrite!(inv, "{} invites you to chat", ps);
                    lcd.text4(8, y0 + 56, inv.as_bytes(), &UI_14, AMBER, BG);
                    lcd.text4(8, y0 + 82, b"OK Accept   0 Decline", &UI_12, TEXT, BG);
                } else {
                    // Optional Rendezvous banner (offer, move countdown, or saved reminder).
                    let mut list_y = y0 + 28;
                    let mut max_rows = 3usize;
                    if let Some(offer) = pending_offer {
                        let mut ob = [0u8; 64];
                        let on = crate::rad950_chat::format_rendezvous_card(&offer, &mut ob);
                        lcd.fill(0, y0 + 23, W, 34, LINE);
                        lcd.text4(8, y0 + 37, &ob[..on.min(30)], &UI_12, AMBER, LINE);
                        lcd.text4(8, y0 + 52, b"OK Accept  1 Counter  0 Decline", &UI_12, TEXT, LINE);
                        list_y = y0 + 62;
                        max_rows = 2;
                    } else if let Some(mv) = active_move {
                        lcd.fill(0, y0 + 23, W, 22, LINE);
                        let mut mb = Buf::<40>::new();
                        let mcol = if mv.expired {
                            let _ = uwrite!(mb, "Peer not heard - 0 Return");
                            AMBER
                        } else if mv.retuned {
                            let _ = uwrite!(mb, "Listening on ");
                            push_khz3(&mut mb, mv.dest_dial_hz10);
                            GREEN
                        } else {
                            let rem_s = mv.target_slot.saturating_sub(cur_slot) * 10;
                            let _ = uwrite!(mb, "Move ");
                            push_khz3(&mut mb, mv.dest_dial_hz10);
                            let _ = uwrite!(mb, " in {}s (3 Go)", rem_s);
                            AMBER
                        };
                        lcd.text4(8, y0 + 38, mb.as_bytes(), &UI_12, mcol, LINE);
                        list_y = y0 + 50;
                        max_rows = 2;
                    } else if let Some(rem) = saved_rem {
                        lcd.fill(0, y0 + 23, W, 22, LINE);
                        let mut rb = Buf::<40>::new();
                        let hh = rem.utc_min / 60;
                        let mm = rem.utc_min % 60;
                        let _ = uwrite!(rb, "Saved {}{}:{}{}Z (3 Go preset)", hh / 10, hh % 10, mm / 10, mm % 10);
                        lcd.text4(8, y0 + 38, rb.as_bytes(), &UI_12, GREEN, LINE);
                        list_y = y0 + 50;
                        max_rows = 2;
                    }
                    if count == 0 {
                        let (msg, col): (&[u8], u16) = match phase {
                            ChatPhase::Inviting => (b"Waiting for peer to accept...", DIM),
                            ChatPhase::Idle => match end_reason {
                                ChatEndReason::Declined => (b"Peer declined chat invite.", AMBER),
                                ChatEndReason::NoAnswer => (b"No answer (invite timed out).", AMBER),
                                _ => (b"Chat ended.", DIM),
                            },
                            _ => (b"Connected. Press OK to reply.", DIM),
                        };
                        lcd.text4(8, list_y + 26, msg, &UI_12, col, BG);
                    } else {
                        // Auto-scroll pinned to newest messages (`self.top == 0`); Up scrolls back into history.
                        let max_back = count.saturating_sub(max_rows);
                        let back = (self.top as usize).min(max_back);
                        let start = max_back - back;
                        for slot in 0..max_rows {
                            let idx = start + slot;
                            if idx >= count {
                                break;
                            }
                            let e = &entries[idx];
                            let ry = list_y + slot as i32 * 38;
                            let who: &[u8] = if e.from_me { b"You" } else { ps.as_bytes() };
                            let who_col = if e.from_me { BLUE } else { GREEN };
                            lcd.text4(8, ry + 12, who, &UI_12, who_col, BG);
                            let mut dtag = Buf::<16>::new();
                            let dcol = match e.status {
                                ChatDelivery::None => DIM,
                                ChatDelivery::Queued => {
                                    let _ = uwrite!(dtag, "Queued");
                                    AMBER
                                }
                                ChatDelivery::Sending { sent, total } => {
                                    let _ = uwrite!(dtag, "Send {}/{}", sent, total);
                                    RED
                                }
                                ChatDelivery::AwaitingAck => {
                                    let _ = uwrite!(dtag, "Wait ACK");
                                    AMBER
                                }
                                ChatDelivery::Delivered => {
                                    let _ = uwrite!(dtag, "Delivered");
                                    GREEN
                                }
                                ChatDelivery::Incomplete => {
                                    let _ = uwrite!(dtag, "Incomplete");
                                    AMBER
                                }
                                ChatDelivery::Cancelled => {
                                    let _ = uwrite!(dtag, "Cancelled");
                                    DIM
                                }
                            };
                            if !dtag.as_bytes().is_empty() {
                                lcd.text4(W - 72, ry + 12, dtag.as_bytes(), &UI_12, dcol, BG);
                            }
                            let txt = e.bytes();
                            let show = &txt[..txt.len().min(30)];
                            lcd.text4(8, ry + 28, show, &UI_12, TEXT, BG);
                        }
                    }
                }
            });
        }
        // Place panafall below the chat transcript (`y = 198..274`) so it never covers messages!
        self.draw_panafall_at(app, lcd, TOP_Y + 174);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_chat_reply(self, app: &mut App, lcd: &mut impl Panel) {
        let has_out = app.rad950_host().is_some_and(|h| h.chat.has_outgoing());
        let labels: [&[u8]; 7] = if has_out {
            [b"Quick phrase", b"My station", b"Ask a question", b"Type message", b"More...", b"Cancel send", b"End chat"]
        } else {
            [b"Quick phrase", b"My station", b"Ask a question", b"Type message", b"More...", b"End chat", b""]
        };
        let n_items = if has_out { 7 } else { 6 };
        let y0 = TOP_Y + 4;
        let row_h = 28;
        for (i, &label) in labels.iter().enumerate().take(n_items) {
            let selected = i == self.sel as usize;
            let rh = Mix::new().n(selected as u32).b(label).get();
            if app.dirty(R_ROW + i, rh) {
                let y = y0 + i as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    lcd.text4(10, y + 19, label, &UI_14, fg, bg);
                });
            }
        }
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_chat_more(self, app: &mut App, lcd: &mut impl Panel) {
        use ferrite_core::rad950::urad950::chat::wx_cond_name;
        let Some(h) = app.rad950_host() else { return };
        let wc = h.chat.weather_card;
        let ac = h.chat.about_card;
        let offer_dial = RAD950_DIALS
            .get(h.chat.offer_dial_idx as usize)
            .copied()
            .unwrap_or(RAD950_DIALS[1]);
        let y0 = TOP_Y + 6;
        let row_h = 34;
        for i in 0..5usize {
            let selected = i == self.sel as usize;
            let mut val = Buf::<16>::new();
            let label: &[u8] = match i {
                0 => {
                    if wc.temp_c != i8::MIN {
                        let _ = uwrite!(val, "{} {}C", wx_cond_name(wc.cond), wc.temp_c);
                    } else {
                        let _ = uwrite!(val, "{}", wx_cond_name(wc.cond));
                    }
                    b"Weather"
                }
                1 => {
                    if ac.year_licensed > 0 {
                        let _ = uwrite!(val, "Lic {}", ac.year_licensed);
                    } else {
                        let _ = uwrite!(val, "Set");
                    }
                    b"About me"
                }
                2 => {
                    push_khz3(&mut val, offer_dial);
                    b"Sked +24h"
                }
                3 => {
                    push_khz3(&mut val, offer_dial);
                    b"Move freq"
                }
                _ => {
                    let _ = uwrite!(val, "3x PTT");
                    b"Send distress..."
                }
            };
            let rh = Mix::new().n(selected as u32).b(label).b(val.as_bytes()).get();
            if app.dirty(R_ROW + i, rh) {
                let y = y0 + i as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                let dim = if selected { BLUE_FG } else { DIM };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    lcd.text4(8, y + 22, label, &UI_14, fg, bg);
                    lcd.text4(W - 96, y + 22, val.as_bytes(), &UI_12, dim, bg);
                });
            }
        }
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_chat_pick(self, app: &mut App, lcd: &mut impl Panel) {
        use ferrite_core::rad950::urad950::chat::{PHRASES, QUESTIONS};
        let items: &[&str] = if self.sub == 0 { PHRASES } else { QUESTIONS };
        let y0 = TOP_Y + 6;
        let row_h = 32;
        for (i, item) in items.iter().enumerate() {
            let selected = i == self.sel as usize;
            let rh = Mix::new().n(selected as u32).b(item.as_bytes()).get();
            if app.dirty(R_ROW + i, rh) {
                let y = y0 + i as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    let s = item.as_bytes();
                    lcd.text4(8, y + 20, &s[..s.len().min(29)], &UI_12, fg, bg);
                });
            }
        }
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_chat_preview(self, app: &mut App, lcd: &mut impl Panel) {
        let Some(h) = app.rad950_host() else { return };
        let mut buf = [0u8; 64];
        let (len, bursts, raw_airtime_s) = h.chat.preview_draft(&mut buf);
        let airtime_s = if h.profile.mode60 { raw_airtime_s.saturating_mul(6) } else { raw_airtime_s };
        let ph = Mix::new().b(&buf[..len]).n(bursts as u32).n(airtime_s as u32).get();
        if app.dirty(R_TOP, ph) {
            let y0 = TOP_Y + 8;
            lcd.fill(0, y0, W, 220, BG);
            redraw_box!(false, lcd, (0, y0, W, 220, BG), {
                lcd.text4(8, y0 + 16, b"Preview before sending:", &UI_12, DIM, BG);
                let txt = &buf[..len];
                // Word-wrap across 2 lines of up to 24 chars each.
                let (line1, line2) = if txt.len() <= 24 {
                    (txt, &[][..])
                } else if let Some(sp) = txt[..=24].iter().rposition(|&b| b == b' ') {
                    (&txt[..sp], &txt[sp + 1..txt.len().min(sp + 25)])
                } else {
                    (&txt[..24], &txt[24..txt.len().min(48)])
                };
                lcd.text4(8, y0 + 48, line1, &UI_14, TEXT, BG);
                if !line2.is_empty() {
                    lcd.text4(8, y0 + 72, line2, &UI_14, TEXT, BG);
                }
                let mut est = Buf::<32>::new();
                let unit = if bursts == 1 { "burst" } else { "bursts" };
                if airtime_s >= 60 {
                    let _ = uwrite!(est, "{} {} · ~{}m {}s", bursts, unit, airtime_s / 60, airtime_s % 60);
                } else {
                    let _ = uwrite!(est, "{} {} · ~{}s", bursts, unit, airtime_s);
                }
                lcd.text4(8, y0 + 114, est.as_bytes(), &UI_14, AMBER, BG);
                lcd.text4(8, y0 + 144, b"Press OK to queue TX.", &UI_12, GREEN, BG);
            });
        }
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_distress(mut self, app: &mut App, k: Key) {
        use ferrite_core::rad950::urad950::distress::DistressCategory;
        let ret_screen = if self.sub == 1 { Rad950Scr::CHAT } else { Rad950Scr::OPERATE };
        match k {
            Key::Exit => {
                if let Some(h) = app.rad950_host_mut() {
                    h.chat.distress.ptt_hold_start_ms = None;
                }
                app.screen = Screen::Rad950(ret_screen);
                return;
            }
            Key::Up | Key::Down => {
                self.sel ^= 1;
                self.field = 0;
                self.top = 0;
                if let Some(h) = app.rad950_host_mut() {
                    h.chat.distress.ptt_hold_start_ms = None;
                }
            }
            Key::Left | Key::Right => {
                let dir: i32 = if k == Key::Left { -1 } else { 1 };
                self.field = 0;
                self.top = 0;
                if let Some(h) = app.rad950_host_mut() {
                    h.chat.distress.ptt_hold_start_ms = None;
                    if self.sel == 0 {
                        let c = (h.chat.distress.category as i32 + dir).rem_euclid(DistressCategory::COUNT as i32) as u8;
                        h.chat.distress.category = DistressCategory::from_u8(c);
                    } else {
                        h.chat.distress.cycle_location(dir > 0);
                    }
                }
            }
            Key::Menu => {
                // Confirm settings and arm the 3x PTT + hold interlock (OK alone never transmits Distress!).
                if self.field == 0 {
                    self.field = 1;
                    self.top = 0;
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_distress(self, app: &mut App, lcd: &mut impl Panel) {
        let Some(h) = app.rad950_host() else { return };
        let mut id_buf = [0u8; 16];
        let id_len = h.profile.format_identity(&mut id_buf);
        let d = &h.chat.distress;
        let ft8_mode = h.ft8_mode;
        let (eff_g, grid_note) = if ft8_mode {
            (h.profile.effective_grid(h.gps_grid).0, "")
        } else {
            use crate::rad950_chat::DistressGrid;
            let grid = d.grid(&h.profile);
            let note = match grid {
                DistressGrid::Known(_) => "Grid-only alert (1 burst)",
                DistressGrid::LastKnownGps(_) => "Last known GPS grid (1 burst)",
                DistressGrid::Unset => "No location (1 burst)",
            };
            (grid.bytes(), note)
        };
        let (location, position) = d.preview();
        let category = d.category;
        let mut sos_buf = [0u8; 13];
        let sos_n = if ft8_mode {
            crate::ft8::Ft8State::format_sos(h.profile.base_call_bytes(), &eff_g, &mut sos_buf)
        } else {
            0
        };
        let dh = Mix::new()
            .n(self.sel as u32)
            .n(self.field as u32)
            .n(self.top as u32)
            .n(ft8_mode as u32)
            .n(category as u32)
            .b(location.as_bytes())
            .b(grid_note.as_bytes())
            .n(position.map_or(0, |p| p.lat_e4 as u32))
            .n(position.map_or(0, |p| p.lon_e4 as u32))
            .b(&id_buf[..id_len])
            .b(&eff_g)
            .get();
        if app.dirty(R_TOP, dh) {
            let y0 = TOP_Y + 4;
            lcd.fill(0, y0, W, 232, BG);
            redraw_box!(false, lcd, (0, y0, W, 232, BG), {
                lcd.fill(0, y0, W, 24, RED);
                lcd.text4(
                    8,
                    y0 + 17,
                    if ft8_mode { b"SEND FT8 SOS BEACON" } else { b"SEND DISTRESS ALERT" },
                    &UI_14,
                    BLUE_FG,
                    RED,
                );

                let mut l1 = Buf::<32>::new();
                let id_s = core::str::from_utf8(&id_buf[..id_len]).unwrap_or("?");
                let g_s = core::str::from_utf8(&eff_g).unwrap_or("----");
                let _ = uwrite!(l1, "ID: {}  Grid: {}", id_s, g_s);
                lcd.text4(8, y0 + 44, l1.as_bytes(), &UI_14, TEXT, BG);

                if ft8_mode {
                    lcd.text4(8, y0 + 74, b"Standard 13-char FT8 SOS", &UI_12, TEXT, BG);
                    lcd.text4(8, y0 + 96, b"Decodable by WSJT-X / FT8", &UI_12, DIM, BG);
                    let mut pos = Buf::<32>::new();
                    let s = core::str::from_utf8(&sos_buf[..sos_n]).unwrap_or("SOS");
                    let _ = uwrite!(pos, "FT8 TX: {}", s);
                    lcd.text4(8, y0 + 128, pos.as_bytes(), &UI_12B, AMBER, BG);
                } else {
                    // Row 0: Category selector
                    let bg0 = if self.sel == 0 { BLUE } else { BG };
                    let fg0 = if self.sel == 0 { BLUE_FG } else { TEXT };
                    lcd.fill(0, y0 + 58, W, 26, bg0);
                    lcd.text4(8, y0 + 76, b"Category:", &UI_12, fg0, bg0);
                    lcd.text4(W - 104, y0 + 76, category.label().as_bytes(), &UI_12, fg0, bg0);

                    // Row 1: Location source selector
                    let bg1 = if self.sel == 1 { BLUE } else { BG };
                    let fg1 = if self.sel == 1 { BLUE_FG } else { TEXT };
                    lcd.fill(0, y0 + 86, W, 26, bg1);
                    lcd.text4(8, y0 + 104, b"Location:", &UI_12, fg1, bg1);
                    lcd.text4(W - 104, y0 + 104, location.as_bytes(), &UI_12, fg1, bg1);

                    // Coordinate preview
                    let mut pos = Buf::<32>::new();
                    if let Some(d) = position {
                        let lat_i = d.lat_e4.abs() / 10_000;
                        let lat_f = (d.lat_e4.abs() % 10_000) / 100;
                        let lon_i = d.lon_e4.abs() / 10_000;
                        let lon_f = (d.lon_e4.abs() % 10_000) / 100;
                        let _ = uwrite!(
                            pos,
                            "Pos: {}{}.{}{}, {}{}.{}{}",
                            if d.lat_e4 < 0 { "-" } else { "" },
                            lat_i,
                            lat_f / 10,
                            lat_f % 10,
                            if d.lon_e4 < 0 { "-" } else { "" },
                            lon_i,
                            lon_f / 10,
                            lon_f % 10
                        );
                    } else {
                        pos.set(grid_note.as_bytes());
                    }
                    lcd.text4(8, y0 + 134, pos.as_bytes(), &UI_12, DIM, BG);
                }

                if self.field == 1 {
                    lcd.fill(0, y0 + 150, W, 38, RED);
                    let mut p = Buf::<32>::new();
                    if self.top >= 3 {
                        let _ = uwrite!(p, "HOLD PTT TO SEND (3/3)...");
                    } else {
                        let _ = uwrite!(p, "Press PTT 3x, hold 3rd ({}/3)", self.top);
                    }
                    lcd.text4(8, y0 + 168, p.as_bytes(), &UI_12B, BLUE_FG, RED);
                    lcd.text4(8, y0 + 183, b"BACK to cancel", &UI_12, BLUE_FG, RED);
                } else {
                    lcd.text4(8, y0 + 170, "OK to confirm · BACK to cancel".as_bytes(), &UI_12, AMBER, BG);
                }
            });
        }
    }

    #[inline(never)]
    fn key_operate_menu(mut self, app: &mut App, k: Key, store: &impl ChannelStore) {
        const MENU_VISIBLE: usize = 8;
        #[cfg(feature = "hiram-exp")]
        let chat_open = app.rad950_host().is_some_and(|h| h.chat.is_open());
        #[cfg(not(feature = "hiram-exp"))]
        let chat_open = false;
        let ft8_on = app.rad950_ft8_mode();
        let ft8_act_item = ft8_on && !app.rad950_js8_mode();
        let ft8_ru_items = ft8_act_item
            && app.rad950_host().is_some_and(|h| h.ft8.activity == crate::ft8::Ft8Activity::RttyRu);
        let top_extra: u8 = (chat_open as u8)
            + (ft8_on as u8)
            + (ft8_act_item as u8)
            + if ft8_ru_items { 2 } else { 0 };
        let total: u8 = 15 + top_extra;
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                return;
            }
            Key::Up => {
                self.sel = if self.sel == 0 { total - 1 } else { self.sel - 1 };
                if self.sel < self.top {
                    self.top = self.sel;
                } else if self.sel as usize >= self.top as usize + MENU_VISIBLE {
                    self.top = (self.sel as usize + 1 - MENU_VISIBLE) as u8;
                }
            }
            Key::Down => {
                self.sel = (self.sel + 1) % total;
                if self.sel < self.top {
                    self.top = self.sel;
                } else if self.sel as usize >= self.top as usize + MENU_VISIBLE {
                    self.top = (self.sel as usize + 1 - MENU_VISIBLE) as u8;
                }
            }
            Key::Menu | Key::Left | Key::Right => {
                if chat_open && self.sel == 0 {
                    if k == Key::Menu {
                        app.screen = Screen::Rad950(Rad950Scr::CHAT);
                        return;
                    }
                } else if ft8_on && self.sel == (chat_open as u8) {
                    if k == Key::Menu {
                        open_ft8_free_text(app, store);
                        return;
                    }
                } else if ft8_act_item && self.sel == (chat_open as u8) + 1 {
                    let mut retune = false;
                    if let Some(h) = app.rad950_host_mut() {
                        let prev = h.active_dial();
                        let next = h.ft8.activity.next();
                        h.ft8.set_activity(next);
                        retune = h.active_dial() != prev;
                        app.show_toast(b"FT8 Activity", next.short_label(), false);
                    }
                    if retune {
                        app.rad950_retune();
                    }
                    app.screen = Screen::Rad950(self);
                    return;
                } else if ft8_ru_items && self.sel == (chat_open as u8) + 2 {
                    if let Some(h) = app.rad950_host_mut() {
                        // 0..=64 = US/VE state/province, 65 = DX serial (stored as 255)
                        let cur = if h.ft8.ru_state == 255 { 65u8 } else { h.ft8.ru_state.min(64) };
                        let nxt = if k == Key::Left {
                            if cur == 0 { 65 } else { cur - 1 }
                        } else if cur >= 65 {
                            0
                        } else {
                            cur + 1
                        };
                        h.ft8.ru_state = if nxt == 65 { 255 } else { nxt };
                    }
                    app.screen = Screen::Rad950(self);
                    return;
                } else if ft8_ru_items && self.sel == (chat_open as u8) + 3 {
                    if let Some(h) = app.rad950_host_mut() {
                        let s = (h.ft8.ru_dial_off_khz / 2).min(5);
                        let ns = if k == Key::Left {
                            if s == 0 { 5 } else { s - 1 }
                        } else if s >= 5 {
                            0
                        } else {
                            s + 1
                        };
                        h.ft8.ru_dial_off_khz = ns * 2;
                    }
                    app.rad950_retune();
                    app.screen = Screen::Rad950(self);
                    return;
                } else {
                    let logical = self.sel - top_extra;
                    // Left/Right only toggles inline settings (Auto-Answer, Mode, Monitor audio).
                    if k != Key::Menu && !matches!(logical, 6 | 7 | 10) {
                        app.screen = Screen::Rad950(self);
                        return;
                    }
                    match logical {
                        0 => {
                            #[cfg(feature = "hiram-exp")]
                            { app.screen = Screen::Rad950(Rad950Scr { page: PAGE_RENDEZVOUS, sel: 0, top: 0, field: 0, sub: 0 }); }
                            #[cfg(not(feature = "hiram-exp"))]
                            { app.show_toast(b"Hiram Exp", b"In Experimental build", false); }
                        }
                        1 => app.screen = Screen::Rad950(Rad950Scr::ACTIVE),
                        2 => app.screen = Screen::Rad950(Rad950Scr::SETUP),
                        3 => {
                            if let Some(h) = app.rad950_host_mut() {
                                h.log_grid_filter = None;
                            }
                            app.screen = Screen::Rad950(Rad950Scr::LOG);
                        }
                        4 => app.screen = Screen::Rad950(Rad950Scr::STATS),
                        5 => app.screen = Screen::Rad950(Rad950Scr::GRIDS),
                        6 => {
                            toggle_wspr_or_auto_hunt(app);
                            app.screen = Screen::Rad950(self);
                        }
                        7 => {
                            cycle_hf_mode(app);
                            app.screen = Screen::Rad950(self);
                        }
                        8 => {
                            let ok = app.rad950_host_mut().is_some_and(|h| h.start_self_cal());
                            app.show_toast(
                                b"Self-Cal",
                                if ok { b"Measuring offset..." } else { b"TX-allowed band only" },
                                false,
                            );
                            app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                        }
                        9 => {
                            if let Some(h) = app.rad950_host_mut() {
                                h.wwv_preset = 0;
                                h.wwv_gen = h.wwv_gen.wrapping_add(1);
                                h.wwv_active = true;
                                h.wwv_status = None;
                                let dial = h.active_dial();
                                let corr = h.active_rx_corr_hz();
                                app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                            }
                            app.screen = Screen::Rad950(Rad950Scr { page: PAGE_WWV_SYNC, sel: 0, top: 0, field: 0, sub: 0 });
                        }
                        10 => {
                            let on = app.rad950_toggle_monitor();
                            app.show_toast(b"RAD950 Monitor", if on { b"Speaker ON" } else { b"Speaker OFF" }, false);
                            app.screen = Screen::Rad950(self);
                        }
                        11 => {
                            app.screen = Screen::Rad950(Rad950Scr { page: PAGE_AUX_TX, sel: 0, top: 0, field: 0, sub: 0 });
                        }
                        12 => {
                            if let Some(h) = app.rad950_host_mut() {
                                h.doppler_active = true;
                                h.doppler_live_dhz = 0;
                                h.doppler_base_dhz = 0;
                                h.doppler_hist = [0; 32];
                                h.doppler_n = 0;
                                h.wwv_gen = h.wwv_gen.wrapping_add(1);
                                let dial = h.active_dial();
                                let corr = h.active_rx_corr_hz();
                                app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                            }
                            app.screen = Screen::Rad950(Rad950Scr { page: PAGE_DOPPLER, sel: 0, top: 0, field: 0, sub: 0 });
                        }
                        13 => {
                            app.screen = Screen::Rad950(Rad950Scr { page: PAGE_QUICK_KEYS, sel: 0, top: 0, field: 0, sub: 0 });
                        }
                        _ => {
                            #[cfg(feature = "hiram-exp")]
                            { app.screen = Screen::Rad950(Rad950Scr { page: PAGE_DISTRESS, sel: 0, top: 0, field: 0, sub: 0 }); }
                            #[cfg(not(feature = "hiram-exp"))]
                            { app.show_toast(b"Hiram Exp", b"In Experimental build", false); }
                        }
                    }
                    return;
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn draw_operate_menu(self, app: &mut App, lcd: &mut impl Panel) {
        const MENU_VISIBLE: usize = 8;
        let (chat_open, mon_on, auto_ans, mode60, ft8_on, js8_on, wspr_on, wspr_duty, cal_done) = app.rad950_host().map_or(
            (false, false, AutoAnswer::Off, false, false, false, false, crate::wspr::WsprDuty::Pct50, false),
            |h| {
                let d = h.active_dial();
                (
                    #[cfg(feature = "hiram-exp")]
                    h.chat.is_open(),
                    #[cfg(not(feature = "hiram-exp"))]
                    false,
                    h.spk_monitor,
                    h.auto_answer,
                    h.profile.mode60,
                    h.ft8_mode,
                    h.ft8.js8_mode,
                    h.wspr_mode,
                    h.wspr.duty,
                    h.ft8.cal_corr.is_some_and(|(cd, _)| cd == d),
                )
            },
        );
        let mon_tag: &[u8] = if mon_on { b"ON" } else { b"OFF" };
        let ans_lbl: &[u8] = if wspr_on { b"WSPR Duty" } else { b"Auto-Answer" };
        let ans_tag: &[u8] = if wspr_on {
            wspr_duty.label().as_bytes()
        } else if auto_ans == AutoAnswer::Off {
            b"Off"
        } else {
            auto_ans.badge()
        };
        let cyc_tag: &[u8] = if wspr_on {
            b"WSPR"
        } else if js8_on {
            b"JS8"
        } else if ft8_on {
            b"FT8"
        } else if mode60 {
            b"60s"
        } else {
            b"10s"
        };
        static MENU_BASE_ITEMS: [(&[u8], &[u8]); 15] = [
            (b"Rendezvous", b"5"),
            (b"Active QSO", b""),
            (b"Setup", b"*"),
            (b"Contact log", b"2"),
            (b"Statistics", b"3"),
            (b"Worked grids", b"4"),
            (b"", b""),
            (b"Cycle mode", b""),
            (b"Self-Calibrate", b""),
            (b"Sync WWV/CHU", b"RF"),
            (b"Monitor audio", b""),
            (b"Digital QSO", b"FT4/PSK"),
            (b"Iono Doppler", b"SID"),
            (b"Quick keys", b"Help"),
            (b"Send distress...", b"3x PTT"),
        ];
        let cal_tag: &[u8] = if cal_done { b"OK" } else { b"8" };
        let (ft8_act, ru_st, ru_off) = app.rad950_host().map_or(
            (crate::ft8::Ft8Activity::Normal, 12u8, 0u8),
            |h| (h.ft8.activity, h.ft8.ru_state, h.ft8.ru_dial_off_khz),
        );
        let ft8_act_item = ft8_on && !js8_on;
        let ft8_ru_items = ft8_act_item && ft8_act == crate::ft8::Ft8Activity::RttyRu;
        let top_extra = (chat_open as usize)
            + (ft8_on as usize)
            + (ft8_act_item as usize)
            + if ft8_ru_items { 2 } else { 0 };
        let total = 15 + top_extra;
        let ru_off_i = ((ru_off / 2) as usize).min(5);
        let ru_off_tag: &[u8] = &b".080.082.084.086.088.090"[ru_off_i * 4..ru_off_i * 4 + 4];
        let ru_exch_tag: &[u8] = if ru_st == 255 { b"DX#" } else { ferrite_core::uft8::state_province(ru_st) };
        let y0 = TOP_Y + 4;
        let row_h = 28;
        for slot in 0..MENU_VISIBLE {
            let idx = self.top as usize + slot;
            if idx >= total {
                break;
            }
            let (label, tag, is_chat, is_distress, is_on): (&[u8], &[u8], bool, bool, bool) = if chat_open && idx == 0 {
                (b"Active Chat", b"Open", true, false, true)
            } else if ft8_on && idx == (chat_open as usize) {
                (b"FT8 Free-Text", b"9", true, false, false)
            } else if ft8_act_item && idx == (chat_open as usize) + 1 {
                (b"FT8 Activity", ft8_act.short_label(), false, false, ft8_act != crate::ft8::Ft8Activity::Normal)
            } else if ft8_ru_items && idx == (chat_open as usize) + 2 {
                (b"RU Exch", ru_exch_tag, false, false, true)
            } else if ft8_ru_items && idx == (chat_open as usize) + 3 {
                (b"RU Subband", ru_off_tag, false, false, true)
            } else {
                let li = idx - top_extra;
                let (mut l, mut t) = MENU_BASE_ITEMS[li];
                match li {
                    6 => { l = ans_lbl; t = ans_tag; }
                    7 => t = cyc_tag,
                    8 => t = cal_tag,
                    10 => t = mon_tag,
                    _ => {}
                }
                let on = (li == 6 && (wspr_on || auto_ans != AutoAnswer::Off))
                    || (li == 7 && (mode60 || ft8_on || wspr_on))
                    || (li == 8 && cal_done)
                    || (li == 10 && mon_on);
                (l, t, false, li == 14, on)
            };
            let selected = idx == self.sel as usize;
            let rh = Mix::new()
                .n(idx as u32)
                .n(selected as u32)
                .b(label)
                .b(tag)
                .n(is_on as u32)
                .get();
            if app.dirty(R_ROW + slot, rh) {
                let y = y0 + slot as i32 * row_h;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected {
                    BLUE_FG
                } else if is_chat {
                    CYAN
                } else if is_distress {
                    AMBER
                } else {
                    TEXT
                };
                let dim = if selected {
                    BLUE_FG
                } else if is_on {
                    GREEN
                } else {
                    DIM
                };
                lcd.fill(0, y, W, row_h, bg);
                redraw_box!(false, lcd, (0, y, W, row_h, bg), {
                    lcd.text4(8, y + 19, label, &UI_14, fg, bg);
                    if !tag.is_empty() {
                        lcd.text4(W - 64, y + 19, tag, &UI_12, dim, bg);
                    }
                });
            }
        }
    }

    #[inline(never)]
    fn draw_quick_keys(self, app: &mut App, lcd: &mut impl Panel) {
        let wspr = app.rad950_wspr_mode();
        let js8 = app.rad950_js8_mode();
        let ft8 = app.rad950_ft8_mode();
        let mode_k: u32 = if wspr { 3 } else if js8 { 2 } else if ft8 { 1 } else { 0 };
        if !app.dirty(R_TOP, Mix::new().n(mode_k).get()) {
            return;
        }
        static POOL: [(&[u8], &[u8]); 10] = [
            (b"Knob",  b"Band (17-10m TX)"),
            (b"^v OK", b"Pick station & reply"),
            (b"1 / 0", b"Call CQ / stop TX"),
            (b"8",     b"1.5s PA-off Self-Cal"),
            (b"9",     b"Send free-text msg"),
            (b"SIDE1", b"Audio mon (Hold:Help)"),
            (b"#",     b"Log, Grids, WWV sync"),
            (b"1 / 0", b"Start / stop beacon"),
            (b"6 / 9", b"TX duty / power dBm"),
            (b"<> ^v", b"Shift Hz / quiet slot"),
        ];
        let head: &[u8] = match mode_k {
            3 => b"WSPR QUICK KEYS",
            2 => b"JS8 QUICK KEYS",
            1 => b"FT8 QUICK KEYS",
            _ => b"RAD950 QUICK KEYS",
        };
        let idxs: [u8; 7] = if wspr { [0, 7, 8, 9, 3, 5, 6] } else { [0, 1, 2, 3, 4, 5, 6] };
        let bx = 6;
        let by = TOP_Y + 4;
        let bw = W - 12;
        let bh = w::HINT_Y - by - 4;
        lcd.fill(0, TOP_Y, W, w::HINT_Y - TOP_Y, BG);
        redraw_box!(false, lcd, (0, TOP_Y, W, w::HINT_Y - TOP_Y, BG), {
            lcd.fill_r(bx, by, bw, bh, 5, SURFACE);
            lcd.frame_r(bx, by, bw, bh, 5, CYAN);
            lcd.fill_r(bx + 1, by + 1, bw - 2, 24, 4, BG);
            lcd.text4(bx + 10, by + 17, head, &UI_14, CYAN, BG);
            for (i, &idx) in idxs.iter().enumerate() {
                let (k, d) = POOL[idx as usize];
                let ry = by + 30 + (i as i32) * 27;
                lcd.fill(bx + 8, ry, 46, 20, BG);
                lcd.text4_aligned(bx + 31, ry + 14, Align::Center, k, &UI_12B, TEXT, BG);
                lcd.text4(bx + 60, ry + 14, d, &UI_12, SUB, SURFACE);
            }
            let fy = by + bh - 38;
            lcd.fill(bx + 6, fy, bw - 12, 1, LINE);
            lcd.text4(bx + 10, fy + 14, b"Big screen? Plug USB into:", &UI_12, GREEN, SURFACE);
            lcd.text4(bx + 10, fy + 31, b"hiramfirmware.org/console", &UI_12B, CYAN, SURFACE);
        });
    }

    #[inline(never)]
    fn key_wwv_sync(self, app: &mut App, k: Key) {
        let n_presets = ferrite_core::wwv::WWV_PRESETS.len() as u8;
        match k {
            Key::Exit => {
                if let Some(h) = app.rad950_host_mut() {
                    h.wwv_active = false;
                    h.wwv_gen = h.wwv_gen.wrapping_add(1);
                    h.wwv_status = None;
                    let dial = h.active_dial();
                    let corr = h.profile.effective_rx_corr_hz(dial);
                    app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                }
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
            }
            Key::Menu => {
                let saved = if let Some(h) = app.rad950_host_mut() {
                    if let Some(ppm) = h.apply_wwv_freq_cal() {
                        let dial = h.active_dial();
                        let corr = h.profile.effective_rx_corr_hz(dial);
                        h.wwv_status = None;
                        app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                        Some(ppm)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(ppm) = saved {
                    let mut msg = Buf::<32>::new();
                    let _ = uwrite!(msg, "RX trim: {} ppm", ppm);
                    app.show_toast(b"Freq Cal Saved", msg.as_bytes(), false);
                } else {
                    app.show_toast(b"No Lock", b"Wait for carrier", false);
                }
            }
            Key::Up | Key::Down => {
                if let Some(h) = app.rad950_host_mut() {
                    h.wwv_preset = if k == Key::Up {
                        if h.wwv_preset == 0 { n_presets - 1 } else { h.wwv_preset - 1 }
                    } else {
                        (h.wwv_preset + 1) % n_presets
                    };
                    h.wwv_gen = h.wwv_gen.wrapping_add(1);
                    h.wwv_status = None;
                    let dial = h.active_dial();
                    let corr = h.profile.effective_rx_corr_hz(dial);
                    app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                }
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn draw_wwv_sync(self, app: &mut App, lcd: &mut impl Panel) {
        let (preset, st, rx_ppm) = app
            .rad950_host()
            .map_or((0u8, None, 0i8), |h| (h.wwv_preset, h.wwv_status, h.profile.rx_ppm));
        let presets = &ferrite_core::wwv::WWV_PRESETS;
        let dial = presets[preset as usize % presets.len()].0;
        let label = presets[preset as usize % presets.len()].1;
        let secs = st.map_or(0u16, |s| s.secs);
        let locked = st.is_some_and(|s| s.tick_locked);
        let ratio = st.map_or(0u16, |s| s.ratio_x10);
        let c_locked = st.is_some_and(|s| s.carrier_locked);
        let c_hz = st.map_or(0u16, |s| s.carrier_hz);
        let c_err = st.map_or(0i16, |s| s.carrier_err_hz);
        let h = Mix::new()
            .n(preset as u32)
            .n(secs as u32)
            .n(locked as u32)
            .n(ratio as u32)
            .n(c_locked as u32)
            .n(c_hz as u32)
            .n(c_err as u32)
            .n(rx_ppm as u32)
            .get();
        if !app.dirty(R_TOP, h) {
            return;
        }
        let y0 = TOP_Y + 6;
        lcd.fill(0, TOP_Y, W, 252, BG);
        redraw_box!(false, lcd, (0, TOP_Y, W, 252, BG), {
            lcd.text4(8, y0 + 18, b"WWV/CHU Time & Freq Cal", &UI_14, CYAN, BG);
            lcd.text4(8, y0 + 42, label, &UI_14, TEXT, BG);

            let mut line = Buf::<32>::new();
            let _ = uwrite!(line, "Listen: {}s  Tick SNR {}.{}x", secs, ratio / 10, ratio % 10);
            lcd.text4(8, y0 + 68, line.as_bytes(), &UI_12, DIM, BG);

            let (status_txt, col) = if locked {
                (b"1 Hz Tick: LOCKED".as_slice(), GREEN)
            } else {
                (b"1 Hz Tick: Searching...".as_slice(), AMBER)
            };
            lcd.text4(8, y0 + 94, status_txt, &UI_14, col, BG);

            let mut cline = Buf::<32>::new();
            if c_locked {
                let sign = if c_err >= 0 { "+" } else { "" };
                let _ = uwrite!(cline, "Carrier: {}Hz ({}{}Hz)", c_hz, sign, c_err);
                lcd.text4(8, y0 + 122, cline.as_bytes(), &UI_12, GREEN, BG);
                let carrier_khz = (dial / 100) as i64 + 1;
                let est_ppm = if carrier_khz > 0 {
                    let applied = app.rad950_host().map_or(0i64, |h| h.profile.effective_rx_corr_hz(dial) as i64);
                    let needed = applied - c_err as i64;
                    ((needed * 1000) / carrier_khz).clamp(-80, 80)
                } else {
                    0
                };
                let mut pline = Buf::<32>::new();
                let _ = uwrite!(pline, "Freq: {}ppm  OK=Save Freq", est_ppm);
                lcd.text4(8, y0 + 146, pline.as_bytes(), &UI_12, CYAN, BG);
            } else {
                lcd.text4(8, y0 + 122, b"Carrier: Searching...", &UI_12, DIM, BG);
                let mut pline = Buf::<32>::new();
                let _ = uwrite!(pline, "Saved RX trim: {}ppm", rx_ppm);
                lcd.text4(8, y0 + 146, pline.as_bytes(), &UI_12, TEXT, BG);
            }

            let (sub_txt, sub_col): (&[u8], u16) = if locked {
                (b"Wait for :00 beep -> UTC", AMBER)
            } else {
                (b"UTC auto-locks on :00 beep", DIM)
            };
            lcd.text4(8, y0 + 174, sub_txt, &UI_12, sub_col, BG);
            lcd.text4(8, y0 + 196, b"UP/DN: try 5/10/15 MHz", &UI_12, DIM, BG);
        });
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn key_rendezvous(mut self, app: &mut App, k: Key) {
        match k {
            Key::Exit => {
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
                return;
            }
            Key::Up => self.sel = if self.sel == 0 { 2 } else { self.sel - 1 },
            Key::Down => self.sel = (self.sel + 1) % 3,
            Key::Digit(1) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.rdv.toggle_band(0);
                    h.profile_dirty = true;
                }
            }
            Key::Digit(2) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.rdv.toggle_band(1);
                    h.profile_dirty = true;
                }
            }
            Key::Digit(3) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.rdv.toggle_band(2);
                    h.profile_dirty = true;
                }
            }
            Key::Digit(4) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.rdv.toggle_band(3);
                    h.profile_dirty = true;
                }
            }
            Key::Left | Key::Right if self.sel == 2 => {
                let dir: i32 = if k == Key::Left { -1 } else { 1 };
                self.sub = (self.sub as i32 + dir).rem_euclid(4) as u8;
            }
            Key::Menu | Key::Left | Key::Right => {
                let mut retune = false;
                if let Some(h) = app.rad950_host_mut() {
                    match self.sel {
                        0 => {
                            h.rdv.follow_schedule = !h.rdv.follow_schedule;
                            h.profile_dirty = true;
                            // If already inside an active window, tune immediately when Follow turns ON.
                            if h.rdv.follow_schedule {
                                if let Some(win) = h.rdv.window_status(h.utc_sec) {
                                    if win.is_now {
                                        let di = crate::rad950_rdv::RDV_BANDS[win.band_idx as usize].dial_idx;
                                        if h.profile.dial_idx != di {
                                            h.profile.dial_idx = di;
                                            h.sync_engine_config();
                                            retune = true;
                                        }
                                    }
                                }
                            }
                        }
                        1 => {
                            h.rdv.call_listen_armed = !h.rdv.call_listen_armed;
                        }
                        _ => {
                            h.rdv.toggle_band(self.sub);
                            h.profile_dirty = true;
                        }
                    }
                }
                if retune {
                    app.rad950_retune();
                }
            }
            _ => {}
        }
        app.screen = Screen::Rad950(self);
    }

    #[cfg(feature = "hiram-exp")]
    #[inline(never)]
    fn draw_rendezvous(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        use crate::rad950_rdv::{RdvTurnPlan, RDV_BANDS};
        let Some(h) = app.rad950_host() else { return };
        let rdv = h.rdv;
        let utc_sec = h.utc_sec;
        let tx_now = matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. }) || h.tx_in_flight;
        let win = rdv.window_status(utc_sec);
        let cur_slot = utc_sec / 10;
        let sec_in_slot = (utc_sec % 10) as u8;
        let sec_in_hour = (utc_sec % 3600) as u16;

        let rh = Mix::new()
            .n(utc_sec)
            .n(tx_now as u32)
            .n(rdv.band_mask as u32)
            .n(rdv.follow_schedule as u32)
            .n(rdv.call_listen_armed as u32)
            .n(rdv.seed)
            .n(self.sel as u32)
            .n(self.sub as u32)
            .get();
        if app.dirty(R_TOP, rh) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 268, BG);
            redraw_box!(false, lcd, (0, y0, W, 268, BG), {
                // 1. Header: NOW / NEXT band + dial + live countdown (or red TX flag)
                let mut hdr = Buf::<32>::new();
                let hdr_col = if let Some(w) = win {
                    let b = RDV_BANDS[w.band_idx as usize];
                    if w.is_now {
                        let _ = uwrite!(hdr, "NOW {} ", b.label);
                        push_khz3(&mut hdr, w.dial_hz10);
                        GREEN
                    } else {
                        let _ = uwrite!(hdr, "NEXT {} ", b.label);
                        push_khz3(&mut hdr, w.dial_hz10);
                        AMBER
                    }
                } else {
                    let _ = uwrite!(hdr, "Select a band");
                    DIM
                };
                lcd.text4(8, y0 + 16, hdr.as_bytes(), &UI_14, hdr_col, BG);
                if tx_now {
                    draw_tx_flag(lcd, W - 36, y0 + 3);
                } else if let Some(w) = win {
                    let mm = w.countdown_s / 60;
                    let ss = w.countdown_s % 60;
                    let mut cd = Buf::<16>::new();
                    if w.is_now {
                        let _ = uwrite!(cd, "{}{}:{}{} left", mm / 10, mm % 10, ss / 10, ss % 10);
                    } else {
                        let _ = uwrite!(cd, "in {}{}:{}{}", mm / 10, mm % 10, ss / 10, ss % 10);
                    }
                    lcd.text4(W - 76, y0 + 16, cd.as_bytes(), &UI_12, hdr_col, BG);
                }
                lcd.fill(0, y0 + 23, W, 1, RULE);

                // 2. Hourly 60-minute UTC band-hop timeline (y = y0 + 28 .. y0 + 82)
                let ty = y0 + 38;
                lcd.text4(8, ty, b"Hourly UTC band hops", &UI_12, DIM, BG);
                let hh = (utc_sec / 3600) % 24;
                let mm = (utc_sec / 60) % 60;
                let ss = utc_sec % 60;
                let mut clk = Buf::<32>::new();
                let _ = uwrite!(clk, "{}{}:{}{}:{}{}Z", hh / 10, hh % 10, mm / 10, mm % 10, ss / 10, ss % 10);
                lcd.text4(W - 66, ty, clk.as_bytes(), &UI_12, TEXT, BG);

                let rx = 12i32;
                let rw = 216i32; // 3.6 px per minute across 60 minutes
                let ry = ty + 8;
                let rht = 14i32;
                lcd.fill(rx, ry, rw, rht, LINE);
                for (i, b) in RDV_BANDS.iter().enumerate() {
                    let bx = rx + (b.start_min as i32 * rw) / 60;
                    let bw = (5 * rw) / 60; // 18 px
                    let enabled = rdv.band_enabled(i as u8);
                    let is_now = win.is_some_and(|w| w.is_now && w.band_idx == i as u8);
                    let is_next = win.is_some_and(|w| !w.is_now && w.band_idx == i as u8);
                    if is_now {
                        lcd.fill(bx, ry, bw, rht, GREEN);
                        lcd.fill(bx, ry, bw, 1, WHITE);
                        lcd.fill(bx, ry + rht - 1, bw, 1, WHITE);
                    } else if enabled {
                        lcd.fill(bx, ry, bw, rht, BLUE);
                        if is_next {
                            lcd.fill(bx, ry, bw, 2, AMBER);
                            lcd.fill(bx, ry + rht - 2, bw, 2, AMBER);
                        }
                    } else {
                        lcd.fill(bx, ry, bw, 1, RULE);
                        lcd.fill(bx, ry + rht - 1, bw, 1, RULE);
                        lcd.fill(bx, ry, 1, rht, RULE);
                        lcd.fill(bx + bw - 1, ry, 1, rht, RULE);
                    }
                    let lcol = if is_now { GREEN } else if is_next { AMBER } else if enabled { TEXT } else { DIM };
                    lcd.text4(bx, ry + rht + 13, b.label.as_bytes(), &UI_12, lcol, BG);
                }
                // Live UTC playhead needle across the 60-minute rail
                let px = rx + ((sec_in_hour as i32 * rw) / 3600).clamp(0, rw - 2);
                lcd.fill(px - 1, ry - 4, 4, 3, AMBER);
                lcd.fill(px, ry - 1, 2, rht + 2, WHITE);

                // 3. Upcoming 6 ten-second turns & random 50/50 CQ/RX + clear-subchannel strip
                let sy = ry + rht + 28;
                lcd.text4(8, sy, b"Next turns (50/50)", &UI_12, DIM, BG);
                let mut nt = Buf::<32>::new();
                let _ = uwrite!(nt, "Turn in {}s", 10 - sec_in_slot);
                lcd.text4(W - 76, sy, nt.as_bytes(), &UI_12, AMBER, BG);

                let cy = sy + 7;
                let cw = 34i32;
                let ch = 46i32;
                for k in 0..6usize {
                    let s = cur_slot + k as u32;
                    let cx = 12 + k as i32 * 36;
                    let plan = rdv.plan_slot(s, 0xFF);
                    let is_cq = matches!(plan, RdvTurnPlan::Cq { .. });
                    let card_bg = if k == 0 && tx_now {
                        RED
                    } else if is_cq {
                        0x4080 // dark warm amber/red tint
                    } else {
                        LINE
                    };
                    lcd.fill(cx, cy, cw, ch, card_bg);
                    if k == 0 {
                        // Bright frame on current turn
                        lcd.fill(cx, cy, cw, 1, WHITE);
                        lcd.fill(cx, cy + ch - 1, cw, 1, WHITE);
                        lcd.fill(cx, cy, 1, ch, WHITE);
                        lcd.fill(cx + cw - 1, cy, 1, ch, WHITE);
                        let prog = ((sec_in_slot as i32 + 1) * (cw - 2)) / 10;
                        lcd.fill(cx + 1, cy + ch - 3, prog, 2, if tx_now { WHITE } else { GREEN });
                    } else if is_cq {
                        lcd.fill(cx, cy, cw, 1, AMBER);
                    }
                    let sec_mark = ((s % 6) * 10) as u8;
                    let mut sl = Buf::<32>::new();
                    let _ = uwrite!(sl, ":{}{}", sec_mark / 10, sec_mark % 10);
                    lcd.text4(cx + 6, cy + 12, sl.as_bytes(), &UI_12, if k == 0 { WHITE } else { DIM }, card_bg);
                    match plan {
                        RdvTurnPlan::Cq { hz, .. } => {
                            let fg = if k == 0 && tx_now { WHITE } else { AMBER };
                            lcd.text4(cx + 8, cy + 27, b"CQ", &UI_12B, fg, card_bg);
                            let mut fb = Buf::<32>::new();
                            let _ = uwrite!(fb, "{}", hz);
                            lcd.text4(cx + 3, cy + 40, fb.as_bytes(), &UI_12, TEXT, card_bg);
                        }
                        RdvTurnPlan::Listen => {
                            let fg = if k == 0 { BLUE } else { DIM };
                            lcd.text4(cx + 8, cy + 27, b"RX", &UI_12B, fg, card_bg);
                            let tag: &[u8] = if (s & 1) == 1 { b"odd" } else { b"mon" };
                            lcd.text4(cx + 6, cy + 40, tag, &UI_12, DIM, card_bg);
                        }
                    }
                }

                // 4. Controls: Follow schedule, Call & listen, and 4 independent band checkboxes
                let ky = cy + ch + 10;
                for row in 0..3usize {
                    let y = ky + row as i32 * 24;
                    let selected = self.sel as usize == row;
                    let bg = if selected { BLUE } else { BG };
                    let fg = if selected { BLUE_FG } else { TEXT };
                    lcd.fill(0, y, W, 23, bg);
                    match row {
                        0 => {
                            lcd.text4(8, y + 16, b"Follow schedule", &UI_12, fg, bg);
                            let v = if rdv.follow_schedule { b"ON".as_slice() } else { b"OFF" };
                            let vc = if selected { BLUE_FG } else if rdv.follow_schedule { GREEN } else { DIM };
                            lcd.text4(W - 44, y + 16, v, &UI_12B, vc, bg);
                        }
                        1 => {
                            lcd.text4(8, y + 16, b"Call & listen", &UI_12, fg, bg);
                            let v = if rdv.call_listen_armed { b"ARMED".as_slice() } else { b"OFF" };
                            let vc = if selected { BLUE_FG } else if rdv.call_listen_armed { AMBER } else { DIM };
                            lcd.text4(W - 56, y + 16, v, &UI_12B, vc, bg);
                        }
                        _ => {
                            lcd.text4(8, y + 16, b"Bands:", &UI_12, fg, bg);
                            for (bi, b) in RDV_BANDS.iter().enumerate() {
                                let bx = 62 + bi as i32 * 43;
                                let on = rdv.band_enabled(bi as u8);
                                let focused = selected && self.sub as usize == bi;
                                let pbg = if focused { WHITE } else if on { GREEN } else { LINE };
                                let pfg = if focused || on { BG } else { DIM };
                                lcd.fill(bx, y + 3, 38, 17, pbg);
                                lcd.text4(bx + 7, y + 15, b.label.as_bytes(), &UI_12B, pfg, pbg);
                            }
                        }
                    }
                }
            });
        }
    }

    #[inline(never)]
    fn key_aux_tx(mut self, app: &mut App, k: Key) {
        let mut need_retune = false;
        match k {
            Key::Exit => {
                if let Some(h) = app.rad950_host_mut() {
                    if h.aux_tx_active {
                        h.abort_aux_tx();
                    }
                    h.aux_rx_mode = false;
                    h.ft8.row_count = 0;
                    h.clear_aux_rx();
                }
                if self.sub == 1 {
                    app.back();
                    return;
                }
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_OPERATE_MENU, sel: 0, top: 0, field: 0, sub: 0 });
                return;
            }
            Key::Up => self.sel = if self.sel == 0 { 4 } else { self.sel - 1 },
            Key::Down => self.sel = (self.sel + 1) % 5,
            Key::Left | Key::Right => {
                let d: i32 = if k == Key::Right { 1 } else { -1 };
                if let Some(h) = app.rad950_host_mut() {
                    match self.sel {
                        0 => {
                            h.aux_mode = (h.aux_mode as i32 + d).rem_euclid(6) as u8;
                            h.aux_custom_hz = 0;
                            h.clear_aux_rx();
                            h.ft8.row_count = 0;
                            need_retune = true;
                        }
                        1 => {
                            h.aux_band = (h.aux_band as i32 + d).rem_euclid(7) as u8;
                            h.aux_custom_hz = 0;
                            h.clear_aux_rx();
                            h.ft8.row_count = 0;
                            need_retune = true;
                        }
                        2 => {
                            let n = if matches!(h.aux_mode % 6, 3 | 5) { 5 } else { 4 };
                            h.aux_msg = (h.aux_msg as i32 + d).rem_euclid(n) as u8;
                        }
                        3 => h.aux_pwr = (h.aux_pwr & !0x03) | (((h.aux_pwr & 0x03) as i32 + d).rem_euclid(4) as u8),
                        _ => {
                            let _ = app.rad950_toggle_monitor();
                        }
                    }
                }
            }
            Key::Digit(0) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.clear_aux_rx();
                    h.ft8.row_count = 0;
                }
                app.show_toast(b"Digital QSO", b"RX cleared", false);
            }
            Key::Digit(3) => {
                let on = app.rad950_toggle_monitor();
                app.show_toast(b"RX Monitor", if on { b"Speaker ON" } else { b"Speaker OFF" }, false);
            }
            Key::Digit(4) | Key::Digit(6) => {
                if let Some(h) = app.rad950_host_mut() {
                    let cur = h.aux_freq_hz();
                    let next = if k == Key::Digit(4) {
                        cur.saturating_sub(1_000).max(1_800_000)
                    } else {
                        cur.saturating_add(1_000).min(520_000_000)
                    };
                    h.aux_custom_hz = next;
                    h.clear_aux_rx();
                    need_retune = true;
                }
            }
            Key::Digit(8) => {
                let ok = app.rad950_host_mut().is_some_and(|h| h.start_self_cal());
                app.show_toast(
                    b"Self-Cal",
                    if ok { b"Measuring offset..." } else { b"HF 17m-10m only" },
                    false,
                );
            }
            Key::Menu | Key::Digit(1) => {
                if let Some(h) = app.rad950_host_mut() {
                    if !h.aux_tx_active {
                        h.start_aux_tx();
                    }
                }
            }
            Key::Digit(2) => {
                if let Some(h) = app.rad950_host_mut() {
                    if h.aux_tx_active {
                        h.abort_aux_tx();
                    }
                }
            }
            _ => {}
        }
        if need_retune {
            app.rad950_retune();
        }
        app.screen = Screen::Rad950(self);
    }

    #[inline(never)]
    fn draw_aux_tx(self, app: &mut App, live_mic: u8, lcd: &mut impl Panel) {
        let Some(h) = app.rad950_host() else { return };
        let polar_mic = h.is_polar_mic_selected();
        let (mode, band, msg_i, pwr, tx_on, drift, slope, spk_mon) = (
            h.aux_mode % 6,
            h.aux_band % 7,
            h.aux_msg,
            h.aux_pwr % 4,
            h.aux_tx_active,
            h.wspr_drift_mhpm,
            h.reg40_slope_1e4,
            h.spk_monitor,
        );
        let mic = if polar_mic && tx_on { live_mic } else { 0 };
        let freq_hz = h.aux_freq_hz();
        let mut mbuf = [0u8; 48];
        let mlen = h.aux_format_msg(&mut mbuf);
        let rx_text = h.aux_rx_text;
        let rx_len = h.aux_rx_len as usize;
        let rx_cnt = h.aux_rx_count;
        let hell_cols = h.hell_cols;
        let hell_n = h.hell_n as usize;
        let hell_ink = h.hell_ink_cols;
        let ft4_rows_n = h.ft8.row_count as usize;
        let mut ft4_rows = [crate::ft8::Ft8Row::EMPTY; 3];
        for i in 0..ft4_rows_n.min(3) {
            ft4_rows[i] = h.ft8.rows[i];
        }
        let ft4_elap_ds = ((((h.utc_sec % 15) * 1_000 + h.utc_ms_in_sec as u32) % 7_500) / 100) as u8;
        let mut rh_m = Mix::new()
            .n(self.sel as u32)
            .n(mode as u32)
            .n(band as u32)
            .n(msg_i as u32)
            .n(pwr as u32)
            .n(tx_on as u32)
            .n(spk_mon as u32)
            .n(if mode == 0 { (ft4_elap_ds / 5) as u32 } else { 0 })
            .n((mic >> 3) as u32)
            .n(rx_cnt as u32)
            .n(rx_len as u32)
            .n(hell_n as u32)
            .n(hell_ink as u32)
            .n(ft4_rows_n as u32);
        for r in &ft4_rows[..ft4_rows_n.min(3)] {
            rh_m = rh_m.b(&r.text[..r.text_len as usize]).n(r.snr_db as u8 as u32);
        }
        let rh = rh_m.get();
        let _ = (drift, slope);
        if !app.dirty(R_TOP, rh) {
            return;
        }
        const MODES: [&[u8]; 6] = [b"FT4", b"BPSK31", b"FM-Hell", b"RTTY 45", b"QRSS-3", b"Polar SSB"];
        const SHORT: [&[u8]; 6] = [b"FT4", b"PSK31", b"HELL", b"RTTY", b"QRSS", b"SSB"];
        const PWRS: [&[u8]; 4] = [b"Flea 0V", b"Low", b"Mid", b"High"];
        let y0 = TOP_Y;
        lcd.fill(0, TOP_Y, W, 256, BG);
        redraw_box!(false, lcd, (0, TOP_Y, W, 256, BG), {
            // Header strip: compact mode pill + DIG_26 dial + TX+RX / TX badge
            lcd.fill(0, y0, W, 28, SURFACE);
            let sm = SHORT[mode as usize];
            let mw = text4_width(sm, &UI_12B) + 10;
            lcd.fill_r(6, y0 + 5, mw, 18, 2, CYAN);
            lcd.text4(11, y0 + 18, sm, &UI_12B, BLUE_FG, CYAN);
            let mut fbuf = Buf::<32>::new();
            push_khz3(&mut fbuf, freq_hz / 10);
            let fx = 6 + mw + 6;
            draw_dig26(lcd, fx, y0 + 24, fbuf.as_bytes(), TEXT, SURFACE);
            let (rtag, rbg): (&[u8], u16) = if tx_on { (b"TX", RED) } else { (b"TX+RX", GREEN) };
            draw_txrx_pill(lcd, y0 + 5, 18, rtag, rbg);

            for row in 0..5usize {
                let y = y0 + 30 + row as i32 * 20;
                let selected = self.sel as usize == row;
                let bg = if selected { BLUE } else { BG };
                let fg = if selected { BLUE_FG } else { TEXT };
                let vc = if selected { BLUE_FG } else { AMBER };
                lcd.fill(0, y, W, 19, bg);
                let mut val = Buf::<32>::new();
                let lbl: &[u8] = match row {
                    0 => {
                        val.set(MODES[mode as usize]);
                        b"Mode"
                    }
                    1 => {
                        val.set(band_label(freq_hz / 10).as_bytes());
                        val.push(b" ");
                        push_khz3(&mut val, freq_hz / 10);
                        val.push(b" MHz");
                        b"Band"
                    }
                    2 => {
                        let k = mlen.min(18);
                        val.set(&mbuf[..k]);
                        b"Msg"
                    }
                    3 => {
                        val.set(PWRS[pwr as usize]);
                        b"Output"
                    }
                    _ => {
                        val.set(if spk_mon { b"Speaker ON" } else { b"Speaker OFF" });
                        b"Monitor"
                    }
                };
                lcd.text4(8, y + 14, lbl, &UI_12B, fg, bg);
                lcd.text4(78, y + 14, val.as_bytes(), &UI_12, vc, bg);
            }

            // Live on-MCU RX decode panel (`y = y0 + 136 .. y0 + 218`)
            let rx_y = y0 + 136;
            lcd.fill(6, rx_y, W - 12, 82, LINE);
            match mode {
                0 => {
                    // FT4 decoded QSOs + 7.5s slot countdown bar
                    lcd.text4(10, rx_y + 13, b"FT4 RX (7.5s LDPC)", &UI_12, CYAN, LINE);
                    let mut rc = Buf::<32>::new();
                    let _ = uwrite!(rc, "RX:{}", ft4_rows_n);
                    lcd.text4(W - 48, rx_y + 13, rc.as_bytes(), &UI_12, AMBER, LINE);
                    let pw = ((ft4_elap_ds as u32 * (W as u32 - 20)) / 75).min(W as u32 - 20) as i32;
                    lcd.fill(10, rx_y + 17, W - 20, 2, BG);
                    if pw > 0 {
                        lcd.fill(10, rx_y + 17, pw, 2, CYAN);
                    }
                    if ft4_rows_n == 0 {
                        lcd.text4(10, rx_y + 44, b"Listening 300..2950 Hz...", &UI_12, TEXT, LINE);
                    } else {
                        for i in 0..ft4_rows_n.min(3) {
                            let r = &ft4_rows[i];
                            let mut sb = Buf::<32>::new();
                            if r.snr_db >= 0 {
                                let _ = uwrite!(sb, "+{}", r.snr_db);
                            } else {
                                let _ = uwrite!(sb, "{}", r.snr_db);
                            }
                            let ry = rx_y + 34 + i as i32 * 17;
                            lcd.text4(10, ry, sb.as_bytes(), &UI_12, AMBER, LINE);
                            lcd.text4(42, ry, &r.text[..(r.text_len as usize).min(20)], &UI_12, GREEN, LINE);
                        }
                    }
                }
                1 | 3 => {
                    // BPSK31 / RTTY 45 live decoded text tape (2 lines x 24 chars)
                    let hdr: &[u8] = if mode == 1 { b"BPSK31 RX (Varicode)" } else { b"RTTY 45.45 RX (ITA2)" };
                    lcd.text4(10, rx_y + 13, hdr, &UI_12, CYAN, LINE);
                    let mut rc = Buf::<32>::new();
                    let _ = uwrite!(rc, "RX:{}", rx_cnt);
                    lcd.text4(W - 56, rx_y + 13, rc.as_bytes(), &UI_12, AMBER, LINE);
                    if rx_len == 0 {
                        lcd.text4(10, rx_y + 44, b"Auto-tracking signal...", &UI_12, TEXT, LINE);
                    } else {
                        let l1 = rx_len.min(24);
                        lcd.text4(10, rx_y + 38, &rx_text[..l1], &UI_12B, GREEN, LINE);
                        if rx_len > 24 {
                            lcd.text4(10, rx_y + 58, &rx_text[24..rx_len.min(48)], &UI_12B, GREEN, LINE);
                        }
                    }
                }
                2 => {
                    // FM-Hell 105 live scrolling 7-row Feld-Hell LCD ticker tape (2x4 px per dot!)
                    lcd.text4(10, rx_y + 13, b"FM-Hell 105 Tape", &UI_12, CYAN, LINE);
                    let mut ic = Buf::<32>::new();
                    let _ = uwrite!(ic, "INK:{}", hell_ink);
                    lcd.text4(W - 64, rx_y + 13, ic.as_bytes(), &UI_12, AMBER, LINE);
                    let tx0 = 24i32;
                    let ty0 = rx_y + 24;
                    lcd.fill(tx0, ty0, 192, 32, BG);
                    for c in 0..hell_n.min(96) {
                        let bits = hell_cols[c];
                        if bits == 0 { continue; }
                        let cx = tx0 + c as i32 * 2;
                        for r in 0..7u8 {
                            if ((bits >> r) & 1) != 0 {
                                // bit 0 = bottom row, bit 6 = top row
                                let py = ty0 + 2 + (6 - r as i32) * 4;
                                lcd.fill(cx, py, 2, 4, AMBER);
                            }
                        }
                    }
                    lcd.text4(10, rx_y + 72, b"122.5 baud 105Hz shift", &UI_12, TEXT, LINE);
                }
                _ => {
                    let title: &[u8] = if mode == 5 { b"Polar EER SSB (CESSB+)" } else { b"QRSS-3 Slow CW Beacon" };
                    lcd.text4(10, rx_y + 18, title, &UI_12, CYAN, LINE);
                    if polar_mic && tx_on {
                        let bw = ((mic as i32).min(127) * (W - 32)) / 127;
                        lcd.fill(16, rx_y + 42, W - 32, 10, BG);
                        if bw > 0 {
                            lcd.fill(16, rx_y + 42, bw, 10, if mic > 105 { RED } else { GREEN });
                        }
                        lcd.text4(16, rx_y + 68, b"Mic level", &UI_12, TEXT, LINE);
                    } else {
                        let tip: &[u8] = if polar_mic {
                            b"Hold PTT to talk (USB/LSB)"
                        } else if mode == 5 {
                            b"Press PTT/1 for test tone"
                        } else {
                            b"Press PTT/1 for +4/+8Hz CW"
                        };
                        lcd.text4(10, rx_y + 46, tip, &UI_12, GREEN, LINE);
                    }
                }
            }

            let st2: &[u8] = if tx_on {
                b"TX ACTIVE  2:Stop"
            } else {
                b"1:TX  3:Mon  8:Cal  0:Clr"
            };
            lcd.text4(8, y0 + 236, st2, &UI_12B, if tx_on { RED } else { DIM }, BG);
        });
    }

    #[inline(never)]
    fn key_doppler(self, app: &mut App, k: Key) {
        let n_presets = ferrite_core::wwv::WWV_PRESETS.len() as u8;
        match k {
            Key::Exit => {
                if let Some(h) = app.rad950_host_mut() {
                    h.doppler_active = false;
                    h.wwv_gen = h.wwv_gen.wrapping_add(1);
                    let dial = h.active_dial();
                    let corr = h.profile.effective_rx_corr_hz(dial);
                    app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                }
                if self.sub == 1 {
                    app.back();
                    return;
                }
                app.screen = Screen::Rad950(Rad950Scr { page: PAGE_OPERATE_MENU, sel: 0, top: 0, field: 0, sub: 0 });
            }
            Key::Digit(1) | Key::Menu => {
                if let Some(h) = app.rad950_host_mut() {
                    h.doppler_zero();
                }
                app.show_toast(b"Iono Doppler", b"Baseline zeroed", false);
            }
            Key::Up | Key::Down | Key::Left | Key::Right => {
                if let Some(h) = app.rad950_host_mut() {
                    let up = matches!(k, Key::Up | Key::Left);
                    h.wwv_preset = if up {
                        if h.wwv_preset == 0 { n_presets - 1 } else { h.wwv_preset - 1 }
                    } else {
                        (h.wwv_preset + 1) % n_presets
                    };
                    h.doppler_live_dhz = 0;
                    h.doppler_base_dhz = 0;
                    h.doppler_hist = [0; 32];
                    h.doppler_n = 0;
                    h.wwv_gen = h.wwv_gen.wrapping_add(1);
                    let dial = h.active_dial();
                    let corr = h.profile.effective_rx_corr_hz(dial);
                    app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
                }
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn draw_doppler(self, app: &mut App, lcd: &mut impl Panel) {
        let Some(h) = app.rad950_host() else { return };
        let presets = &ferrite_core::wwv::WWV_PRESETS;
        let pi = h.wwv_preset as usize % presets.len();
        let (dial, label) = presets[pi];
        let live_dhz = h.doppler_live_dhz;
        let base_dhz = h.doppler_base_dhz;
        let df_dhz = if live_dhz != 0 && base_dhz != 0 { live_dhz as i32 - base_dhz as i32 } else { 0 };
        let n_hist = h.doppler_n as usize;
        let hist = h.doppler_hist;
        let sid = df_dhz.abs() >= 5 && live_dhz != 0;
        let rh = Mix::new()
            .n(pi as u32)
            .n(live_dhz as u32)
            .n(base_dhz as u32)
            .n(n_hist as u32)
            .n(if n_hist > 0 { hist[n_hist - 1] as u8 as u32 } else { 0 })
            .get();
        if !app.dirty(R_TOP, rh) {
            return;
        }
        let y0 = TOP_Y;
        lcd.fill(0, TOP_Y, W, 256, BG);
        redraw_box!(false, lcd, (0, TOP_Y, W, 256, BG), {
            lcd.fill(0, y0, W, 22, SURFACE);
            lcd.text4(8, y0 + 15, b"Iono F2 Doppler / SID", &UI_12B, CYAN, SURFACE);
            draw_txrx_pill(lcd, y0 + 3, 16, b"RX ONLY", AMBER);

            // Station tag + big DIG_26 frequency + MHz
            let stn = label.split(|&b| b == b' ').next().unwrap_or(b"WWV");
            let sw = lcd.text4(8, y0 + 48, stn, &UI_15B, SUB, BG);
            let sx = 8 + sw + 8;
            let mut fbuf = Buf::<32>::new();
            push_khz3(&mut fbuf, dial + 100);
            let fw = draw_dig26(lcd, sx, y0 + 49, fbuf.as_bytes(), TEXT, BG);
            lcd.text4(sx + fw + 5, y0 + 48, b"MHz", &UI_12, DIM, BG);

            let mut l1 = Buf::<32>::new();
            if live_dhz != 0 {
                let _ = uwrite!(l1, "Tone {}.{} Hz  dF {}{}.{} Hz",
                    live_dhz / 10, live_dhz % 10,
                    if df_dhz < 0 { "-" } else { "+" },
                    df_dhz.unsigned_abs() / 10, df_dhz.unsigned_abs() % 10);
            } else {
                l1.set(b"Carrier: Listening...");
            }
            lcd.text4(8, y0 + 74, l1.as_bytes(), &UI_12B, if sid { RED } else { GREEN }, BG);

            // F2 vertical reflection velocity: Vz = -c * dF / (2 * f0) -> in 0.1 m/s: -(df_dhz * 149_896) / f_khz
            let f_khz = ((dial / 100) + 1).max(1) as i32;
            let vz_dmps = -(df_dhz * 149_896) / f_khz;
            let mut l2 = Buf::<32>::new();
            let _ = uwrite!(l2, "F2 Vz {}{}.{} m/s  {}",
                if vz_dmps < 0 { "-" } else { "+" },
                vz_dmps.unsigned_abs() / 10, vz_dmps.unsigned_abs() % 10,
                if sid { "SID ALERT!" } else { "Normal" });
            lcd.text4(8, y0 + 96, l2.as_bytes(), &UI_12, if sid { RED } else { AMBER }, BG);

            // Live 32-bar centered Doppler history trace (+/-2.0 Hz full scale)
            let gx = 8i32;
            let gy = y0 + 108;
            let gw = 224i32;
            let gh = 94i32;
            let mid = gy + gh / 2;
            lcd.fill(gx, gy, gw, gh, LINE);
            lcd.fill(gx, mid, gw, 1, RULE);
            for i in 0..n_hist.min(32) {
                let v = hist[i] as i32; // 0.1 Hz units; 20 = 2.0 Hz -> 43 px
                let bh = ((v.abs() * 43) / 20).clamp(1, 43);
                let col = if v.abs() >= 5 { RED } else if v.abs() >= 3 { AMBER } else { GREEN };
                let bx = gx + 2 + i as i32 * 7;
                if v >= 0 {
                    lcd.fill(bx, mid - bh, 5, bh, col);
                } else {
                    lcd.fill(bx, mid + 1, 5, bh, col);
                }
            }
            lcd.text4(8, y0 + 224, b"1:Zero  SIDE1:Mon  ^v:Station", &UI_12, DIM, BG);
        });
    }

    #[inline(never)]
    fn key_scatter(mut self, app: &mut App, k: Key) {
        let retune = |app: &mut App| {
            if let Some(h) = app.rad950_host() {
                let dial = h.active_dial();
                let corr = h.active_rx_corr_hz();
                app.out.push(RadioCmd::Rad950Rx { dial, rx_corr_hz: corr, on: true });
            }
        };
        match k {
            Key::Exit => {
                if let Some(h) = app.rad950_host_mut() {
                    h.stop_scatter_tx();
                    h.scatter_mode = false;
                    h.ft8.row_count = 0;
                }
                if self.sub == 1 {
                    app.back();
                    return;
                }
                app.screen = Screen::Rad950(Rad950Scr::OPERATE);
            }
            Key::Star => {
                if let Some(h) = app.rad950_host_mut() {
                    h.stop_scatter_tx();
                    h.scatter_sub = (h.scatter_sub + 1) % 7;
                    h.ft8.row_count = 0;
                    h.scatter_last_slot = u32::MAX;
                    h.scatter_reset_due = true;
                }
                self.sel = 0;
                app.screen = Screen::Rad950(self);
            }
            Key::Left | Key::Right | Key::Digit(4) => {
                let d: i32 = if k == Key::Left { -1 } else { 1 };
                let n = crate::rad950::SCATTER_DIALS.len() as i32;
                let ssb_ok = app.radio.ssb_patch;
                let mut need_patch = false;
                if let Some(h) = app.rad950_host_mut() {
                    h.stop_scatter_tx();
                    h.scatter_dial_idx = (h.scatter_dial_idx as i32 + d).rem_euclid(n) as u8;
                    h.ft8.row_count = 0;
                    need_patch = h.active_dial() < 3_000_000 && !ssb_ok;
                    h.scatter_reset_due = true;
                }
                self.sel = 0;
                retune(app);
                if need_patch {
                    app.show_toast(b"10m Patch", b"6m/2m/70cm use BFO", false);
                }
                app.screen = Screen::Rad950(self);
            }
            Key::Digit(5) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.scatter_tx_odd = !h.scatter_tx_odd;
                }
                app.screen = Screen::Rad950(self);
            }
            Key::Digit(3) => {
                let on = app.rad950_toggle_monitor();
                app.show_toast(b"Scatter Monitor", if on { b"Speaker ON" } else { b"Speaker OFF" }, false);
            }
            Key::Digit(8) => {
                let ok = app.rad950_host_mut().is_some_and(|h| h.start_self_cal());
                app.show_toast(
                    b"Self-Cal",
                    if ok { b"Measuring offset..." } else { b"HF 10m band only" },
                    false,
                );
                app.screen = Screen::Rad950(self);
            }
            Key::Digit(1) => {
                let mut immediate = false;
                if let Some(h) = app.rad950_host_mut() {
                    if h.utc_ready() {
                        h.scatter_tx_armed = !h.scatter_tx_armed;
                        if !h.scatter_tx_armed {
                            h.stop_scatter_tx();
                        }
                    } else if !h.tx_in_flight {
                        h.start_scatter_tx();
                        immediate = true;
                    }
                }
                if immediate {
                    app.show_toast(b"Scatter TX", b"One-shot (no UTC)", false);
                }
                app.screen = Screen::Rad950(self);
            }
            Key::Digit(2) => {
                if let Some(h) = app.rad950_host_mut() {
                    h.stop_scatter_tx();
                }
                app.out.push(RadioCmd::Rad950Abort);
                app.show_toast(b"Scatter TX", b"Stopped", false);
                app.screen = Screen::Rad950(self);
            }
            Key::Digit(0) => {
                let mut stopped = false;
                if let Some(h) = app.rad950_host_mut() {
                    if h.scatter_tx_armed || h.tx_in_flight {
                        h.stop_scatter_tx();
                        stopped = true;
                    } else {
                        h.ft8.row_count = 0;
                        self.sel = 0;
                    }
                }
                if stopped {
                    app.out.push(RadioCmd::Rad950Abort);
                    app.show_toast(b"Scatter TX", b"Stopped", false);
                } else {
                    app.show_toast(b"Scatter MS", b"Pings cleared", false);
                }
                app.screen = Screen::Rad950(self);
            }
            Key::Up => {
                if self.sel > 0 {
                    self.sel -= 1;
                    app.screen = Screen::Rad950(self);
                }
            }
            Key::Down => {
                let n = app.rad950_host().map_or(0, |h| h.ft8.row_count);
                if self.sel + 1 < n {
                    self.sel += 1;
                    app.screen = Screen::Rad950(self);
                }
            }
            Key::Menu => {
                if let Some(h) = app.rad950_host() {
                    let n = h.ft8.row_count as usize;
                    if (self.sel as usize) < n {
                        let r = h.ft8.rows[self.sel as usize];
                        let mut sub = Buf::<32>::new();
                        let _ = uwrite!(sub, "{}Hz {}dB T+{}.{}s", r.audio_hz, r.snr_db, r.dt_ds / 10, r.dt_ds.unsigned_abs() % 10);
                        app.show_toast(&r.text[..r.text_len as usize], sub.as_bytes(), false);
                    } else {
                        app.show_toast(b"Scatter", b"1:CQ PTT:Tx *:Mode", false);
                    }
                }
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn draw_scatter(self, app: &mut App, lcd: &mut impl Panel, live: &LiveAll) {
        let Some(h) = app.rad950_host() else { return };
        let sub = (h.scatter_sub % 7) as usize;
        let mode_lbl = crate::rad950::SCATTER_SUB_NAMES[sub];
        let dial = h.active_dial();
        let band = crate::rad950::band_label(dial);
        let odd = h.scatter_tx_odd;
        let armed = h.scatter_tx_armed;
        let tx_active = h.tx_in_flight || matches!(live.mode, ModeLive::Rad950 { tx_active: true, .. });
        let spk_mon = h.spk_monitor;
        let utc_ok = h.utc_ready();
        let period_s: u32 = if matches!(sub, 3..=5) { 60 } else { 15 };
        let slot_sec = if h.utc_sec == 0 { 0 } else { (h.utc_sec % period_s) as u8 };
        let row_n = h.ft8.row_count as usize;
        let sel = self.sel as usize;
        let mut msg_buf = [0u8; 32];
        let msg_n = h.scatter_format_msg(&mut msg_buf);
        let notice = h.notice;
        let notice_n = h.notice_len as usize;
        let mut rows_copy = [crate::ft8::Ft8Row::EMPTY; 4];
        let start = sel.saturating_sub(3);
        let vis = row_n.saturating_sub(start).min(4);
        for i in 0..vis {
            rows_copy[i] = h.ft8.rows[start + i];
        }
        let mut sh_m = Mix::new()
            .n(sub as u32)
            .n(dial)
            .n(odd as u32)
            .n(armed as u32)
            .n(tx_active as u32)
            .n(spk_mon as u32)
            .n(utc_ok as u32)
            .n(slot_sec as u32)
            .n(row_n as u32)
            .n(sel as u32)
            .b(&msg_buf[..msg_n])
            .b(&notice[..notice_n]);
        for r in &rows_copy[..vis] {
            sh_m = sh_m.b(&r.text[..r.text_len as usize]).n(r.snr_db as u8 as u32);
        }
        let sh = sh_m.get();
        if app.dirty(R_TOP, sh) {
            let y0 = TOP_Y;
            lcd.fill(0, y0, W, 174, BG);
            redraw_box!(false, lcd, (0, y0, W, 174, BG), {
                // Header strip: mode pill + DIG_26 dial + TX+RX / TX badge
                lcd.fill(0, y0, W, 26, SURFACE);
                let mw = text4_width(mode_lbl, &UI_12B) + 8;
                lcd.fill_r(4, y0 + 4, mw, 18, 2, CYAN);
                lcd.text4(8, y0 + 17, mode_lbl, &UI_12B, BLUE_FG, CYAN);
                let mut fb = Buf::<32>::new();
                push_khz3(&mut fb, dial);
                draw_dig26(lcd, 4 + mw + 6, y0 + 23, fb.as_bytes(), TEXT, SURFACE);
                let (rtag, rbg): (&[u8], u16) = if tx_active { (b"TX", RED) } else { (b"TX+RX", GREEN) };
                draw_txrx_pill(lcd, y0 + 4, 18, rtag, rbg);
                let _ = band;

                // Status + TX message + UTC countdown bar (`y = 26..66`)
                let mut st = Buf::<32>::new();
                let st_col = if tx_active {
                    let _ = uwrite!(st, "TX: ");
                    st.push(&msg_buf[..msg_n.min(20)]);
                    RED
                } else if armed {
                    let _ = uwrite!(st, "ARM {} {}/{}s ", if odd { "ODD" } else { "EVN" }, slot_sec, period_s);
                    st.push(&msg_buf[..msg_n.min(12)]);
                    GREEN
                } else if notice_n > 0 {
                    st.push(&notice[..notice_n.min(30)]);
                    AMBER
                } else {
                    let _ = uwrite!(st, "RX {} T+{}/{}s  ", if dial >= 3_000_000 { "BFO" } else { "SI" }, slot_sec, period_s);
                    st.push(&msg_buf[..msg_n.min(12)]);
                    TEXT
                };
                lcd.text4(8, y0 + 40, st.as_bytes(), &UI_12, st_col, BG);
                let keys_hint: &[u8] = if dial < 3_000_000 {
                    b"<>Band 5:Evn/Odd 3:Mon 8:Cal"
                } else {
                    b"<>Band 5:Evn/Odd 3:Mon PTT:TX"
                };
                lcd.text4(8, y0 + 57, keys_hint, &UI_12, DIM, BG);
                let pw = ((slot_sec as i32 * (W - 16)) / period_s as i32).clamp(0, W - 16);
                lcd.fill(8, y0 + 63, W - 16, 3, LINE);
                if pw > 0 {
                    lcd.fill(8, y0 + 63, pw, 3, if tx_active { RED } else if armed { GREEN } else { CYAN });
                }

                // Decoded pings / ISCAT messages (4 rows: `y = 70..166`)
                if vis == 0 {
                    let hint: &[u8] = match sub {
                        0 => b"Watching 72ms MSK144 pings...",
                        1 | 2 => b"Integrating 42-FSK ISCAT...",
                        3 => b"Decoding JT4G 315Hz Fano...",
                        4 | 5 => b"JT4 Rain/Tropo/EME TX ready",
                        _ => b"HSCW 1000 lpm MS TX ready",
                    };
                    lcd.text4(8, y0 + 96, hint, &UI_12, CYAN, BG);
                    lcd.text4(8, y0 + 118, b"Press 1:CQ or PTT for burst", &UI_12, DIM, BG);
                } else {
                    for i in 0..vis {
                        let r = &rows_copy[i];
                        let ry = y0 + 70 + (i as i32) * 24;
                        let active = start + i == sel;
                        let bg = if active { FOCUS } else { BG };
                        if active {
                            lcd.fill(2, ry, W - 4, 22, bg);
                        }
                        let mut snr_b = Buf::<32>::new();
                        if r.snr_db >= 0 {
                            let _ = uwrite!(snr_b, "+{}", r.snr_db);
                        } else {
                            let _ = uwrite!(snr_b, "{}", r.snr_db);
                        }
                        lcd.text4(6, ry + 15, snr_b.as_bytes(), &UI_12, AMBER, bg);
                        lcd.text4(36, ry + 15, &r.text[..(r.text_len as usize).min(24)], &UI_12, TEXT, bg);
                    }
                }
            });
        }
        self.draw_panafall_at(app, lcd, TOP_Y + 174);
    }
}
