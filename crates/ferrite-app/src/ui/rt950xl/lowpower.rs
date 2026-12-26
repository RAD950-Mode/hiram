//! The lowpower screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::lowpower::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::{card_tone, mode_chip, shift_text};
use crate::App;
use ferrite_ui::gfx::{text4_width, Align, Gfx};
use ferrite_ui::panel::{self, Panel};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// The rows (y): the head line's box and baseline, the frequency's box and baseline, the settings line's box and
/// baseline, then the S-meter region (its text's baseline, the blocks' top). Each box is filled before it is
/// drawn, and the frequency's and settings line's boxes meet, so the leaving box going leaves nothing behind.
/// On the short (landscape) screen the same rows packed into 240: the S-meter's text left of its blocks, on one
/// line.
const HEAD: (i32, i32, i32) = if w::SHORT { (30, 54, 48) } else { (34, 64, 56) };

const FREQ: (i32, i32, i32) = if w::SHORT { (54, 106, 98) } else { (64, 130, 120) };

const INFO: (i32, i32, i32) = if w::SHORT { (106, 134, 126) } else { (130, 172, 158) };

const SUB: (i32, i32) = if w::SHORT { (134, 178) } else { (172, 270) };

const SUB_BASE: i32 = if w::SHORT { 163 } else { 210 };

const BLOCK: (i32, i32, i32) = (23, 32, 27); // width, height, pitch
pub(crate) const METER_Y: i32 = if w::SHORT { 140 } else { 228 };

const METER_X: i32 = if w::SHORT { X + W - (BLOCKS * BLOCK.2 - 4) } else { X };

/// The meter's text: its box's width and bottom.
const SUB_TEXT: (i32, i32) = if w::SHORT { (METER_X - 8 - X, SUB.1) } else { (W, METER_Y - 4) };

/// PWR-24.8: the last-heard line's baseline, between the meter and the bottom band.
const HEARD_BASE: i32 = if w::SHORT { 198 } else { 284 };

/// The leaving box: over the frequency and the settings line, inside their boxes (redrawn when it goes), the
/// whole inside's width so no digit shows past it. Its lines' tops (the bar's under them).
const BOX: (i32, i32, i32, i32) = if w::SHORT { (8, 56, panel::W - 16, 76) } else { (8, 74, panel::W - 16, 96) };

const BOX_ROWS: (i32, i32, i32) = if w::SHORT { (6, 30, 60) } else { (10, 36, 72) };

/// Low Power Mode's home, on the panel.
pub(crate) fn render(app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let live = cx.live;
    let a = app.active;
    // The frame: the sides and the black inside (the bands are their own regions).
    let mut drew = false;
    if app.dirty(R_FRAME, 0x4C50) {
        lcd.fill(0, TOP_H, SIDE_W, BOTTOM_Y - TOP_H, LP_AMBER);
        lcd.fill(panel::W - SIDE_W, TOP_H, SIDE_W, BOTTOM_Y - TOP_H, LP_AMBER);
        lcd.fill(SIDE_W, TOP_H, panel::W - 2 * SIDE_W, BOTTOM_Y - TOP_H, LP_BLACK);
        drew = true;
    }
    // The top band: LOW POWER, the clock, the battery.
    // a fixed supply (the RM-08): its volts in tenths in the battery's place
    let (clock, pct) = (cx.dev.clock_min, if const { ferrite_core::model::FIXED_SUPPLY } { ferrite_core::model::decivolts(cx.dev.battery_mv) } else { cx.dev.battery_pct });
    if app.dirty(R_TOP, Mix::new().h(&clock).h(&pct).get()) {
        lcd.fill(0, 0, panel::W, TOP_H, LP_AMBER);
        w::field(lcd, 8, 90, 0, TOP_H, 18, b"LOW POWER", const { &w::st(&BODY_B, LP_BLACK, LP_AMBER, Align::Left) });
        if let Some(m) = clock {
            let mut t = Buf::<8>::new();
            let _ = ufmt::uwrite!(t, "{}:{}", ferrite_ui::text::Zero((m / 60) as u32, 2), ferrite_ui::text::Zero((m % 60) as u32, 2));
            // between "LOW POWER" (to x 98) and the battery: centred on the screen its field took half of the R
            w::field(lcd, 102, panel::W - 68 - 102, 0, TOP_H, 18, t.as_bytes(), const { &w::st(&BODY_B, LP_BLACK, LP_AMBER, Align::Center) });
        }
        let mut p = Buf::<6>::new();
        if const { ferrite_core::model::FIXED_SUPPLY } && pct == ferrite_core::model::DV_ABOVE {
            p.set(b"OK"); // above the supply sense's range: no number
        } else if const { ferrite_core::model::FIXED_SUPPLY } {
            let _ = ufmt::uwrite!(p, "{}.{} V", pct / 10, pct % 10);
        } else {
            let _ = ufmt::uwrite!(p, "{}%", pct);
        }
        w::field(lcd, panel::W - 68, 60, 0, TOP_H, 18, p.as_bytes(), const { &w::st(&BODY_B, LP_BLACK, LP_AMBER, Align::Right) });
    }
    // The head line, and RX or TX on its right.
    let keyed = app.radio.keyed.is_some();
    let rx = live.slots[a as usize].squelch_open;
    let mut h = Buf::<32>::new();
    app.head_text(a, live, cx.store, &mut h);
    if app.dirty(R_HEAD, Mix::new().h(&h).h(&keyed).h(&rx).get()) || drew {
        lcd.fill(SIDE_W, HEAD.0, panel::W - 2 * SIDE_W, HEAD.1 - HEAD.0, LP_BLACK);
        let tag_w = if keyed || rx { 44 } else { 0 };
        let name = w::fit_name(crate::screens::xl::no_lead(h.as_bytes(), &TITLE, W - tag_w), &TITLE, W - tag_w);
        w::field(lcd, X, W - tag_w, HEAD.0, HEAD.1, HEAD.2, name, const { &w::st(&TITLE, LP_SUB, LP_BLACK, Align::Left) });
        if keyed {
            filled_tag(lcd, X + W, HEAD.2, b"TX", LP_RED);
        } else if rx {
            filled_tag(lcd, X + W, HEAD.2, b"RX", LP_GREEN);
        }
        drew = true;
    }
    // The frequency (the transmit one while keyed), big.
    let f = if keyed { app.tuned_cfg(a).tx_of(app.tuned_freq(a)) } else { app.label(a, app.shown_freq(a, live)) }; // VFO-18.2
    if app.dirty(R_FREQ, Mix::new().h(&f).get()) || drew {
        lcd.fill(SIDE_W, FREQ.0, panel::W - 2 * SIDE_W, FREQ.1 - FREQ.0, LP_BLACK);
        w::freq(lcd, 10, panel::W - 8, FREQ.2, f, &DIG_46, &DIG_28, LP_TEXT, LP_SUB, LP_BLACK);
        drew = true;
    }
    // Mode, tone, shift, power.
    // Two spaces between the parts where the line fits, else one, else the smaller font (ferrite#144: "NFM  T 100.0
    // +5M  No TX" ran past W in the 15 px font).
    let cfg = app.tuned_cfg(a);
    let mut line = Buf::<40>::new();
    for gap in [&b"  "[..], b" "] {
        line.clear();
        let mut part = Buf::<16>::new();
        mode_chip(&cfg, &mut part);
        line.push(part.as_bytes());
        for i in 0..3 {
            part.clear();
            match i {
                0 => card_tone(&cfg, &mut part),
                1 => shift_text(&cfg, false, &mut part),
                _ => part.set(crate::screens::transmit::power_name(app, a).as_bytes()),
            }
            if !part.is_empty() {
                line.push(gap);
                line.push(part.as_bytes());
            }
        }
        if text4_width(line.as_bytes(), &TITLE) <= W {
            break;
        }
    }
    let small = text4_width(line.as_bytes(), &TITLE) > W;
    if app.dirty(R_INFO, Mix::new().h(&line).get()) || drew {
        // the strips either side of the text column too: the leaving box reaches into them
        lcd.fill(SIDE_W, INFO.0, X - SIDE_W, INFO.1 - INFO.0, LP_BLACK);
        lcd.fill(X + W, INFO.0, panel::W - SIDE_W - X - W, INFO.1 - INFO.0, LP_BLACK);
        let st = if small { const { &w::st(&BODY_B, LP_SUB, LP_BLACK, Align::Left) } } else { const { &w::st(&TITLE, LP_SUB, LP_BLACK, Align::Left) } };
        if small && text4_width(line.as_bytes(), &BODY_B) > W {
            // (still too wide in the 16 px bold, "AM T 100.0 +600k No TX": on the band's two lines)
            w::wrap(lcd, X, W, INFO.0, INFO.1, INFO.0 + 19, 19, line.as_bytes(), &BODY_B, LP_SUB, LP_BLACK);
        } else {
            w::field(lcd, X, W, INFO.0, INFO.1, INFO.2, line.as_bytes(), st);
        }
        drew = true;
    }
    // RX: the S-meter's text and 8 blocks; TX: the time keyed; else Quiet and empty blocks.
    let rssi = live.slots[a as usize].rssi;
    let lit = if rx { ((w::meter_level(rssi) as u32 * BLOCKS as u32).div_ceil(w::METER_SEGS as u32)) as i32 } else { 0 };
    let secs = if keyed { app.now.wrapping_sub(app.radio.t0) / 1000 } else { 0 };
    // the S text as well as the blocks: S7 and S8 can light the same blocks
    let st = if rx { w::s_text(rssi) } else { Buf::new() };
    if app.dirty(R_SUB, Mix::new().h(&keyed).h(&rx).h(&lit).h(&secs).b(st.as_bytes()).get()) || drew {
        lcd.fill(SIDE_W, SUB.0, panel::W - 2 * SIDE_W, SUB.1 - SUB.0, LP_BLACK);
        let mut t = Buf::<8>::new();
        let (text, c) = if keyed {
            crate::screens::activity::mmss(secs, &mut t);
            (t.as_bytes(), LP_RED)
        } else if rx {
            (st.as_bytes(), LP_GREEN)
        } else {
            (b"Quiet".as_slice(), LP_DIM)
        };
        w::field(lcd, X, SUB_TEXT.0, SUB.0, SUB_TEXT.1, SUB_BASE, text, &w::st(&TITLE, c, LP_BLACK, Align::Left));
        if !keyed {
            let (bw, bh, pitch) = BLOCK;
            for i in 0..BLOCKS {
                let x = METER_X + i * pitch;
                if i < lit {
                    lcd.fill(x, METER_Y, bw, bh, LP_GREEN);
                } else {
                    lcd.frame(x, METER_Y, bw, bh, LP_EMPTY);
                    lcd.frame(x + 1, METER_Y + 1, bw - 2, bh - 2, LP_EMPTY); // 2 px: one is lost at the dim backlight
                }
            }
        }
        drew = true;
    }
    // PWR-24.8: the last reception under the meter ("Heard 4 min ago · S7"), blank while one is on and before
    // the first; redrawn as its age changes (every second for the first minute, then every minute).
    let mut heard = Buf::<32>::new();
    let (slot, _, to, peak) = app.last_rx;
    if slot == a && to != 0 && !rx && !keyed {
        let ago = app.now.wrapping_sub(to) / 1000;
        let (n, unit) = match ago {
            0..=59 => (ago, " s"),
            60..=3599 => (ago / 60, " min"),
            _ => (ago / 3600, " h"),
        };
        heard.push(b"Heard ");
        push_num(&mut heard, n);
        heard.push(unit.as_bytes());
        heard.push(" ago \u{b7} ".as_bytes());
        heard.push(w::s_text(peak).as_bytes());
    }
    if app.dirty(R_NOTE, Mix::new().h(&heard).get()) || drew {
        lcd.fill(SIDE_W, SUB.1, panel::W - 2 * SIDE_W, BOTTOM_Y - SUB.1, LP_BLACK);
        // the 20 px title where it fits, else the 16 px bold ("Heard 12 min ago · S9+20")
        if text4_width(heard.as_bytes(), &TITLE) <= W {
            w::field(lcd, X, W, SUB.1, BOTTOM_Y - 4, HEARD_BASE, heard.as_bytes(), const { &w::st(&TITLE, LP_SUB, LP_BLACK, Align::Left) });
        } else {
            w::field(lcd, X, W, SUB.1, BOTTOM_Y - 4, HEARD_BASE, w::fit(heard.as_bytes(), &BODY_B, W), const { &w::st(&BODY_B, LP_SUB, LP_BLACK, Align::Left) });
        }
    }
    // No standing note of what is off or how to leave: both are said on entering and whenever something the mode
    // refuses is tried (PWR-24.6); the room went to bigger text (Alex, Oct 21, 2026).
    // The bottom band: home's own hints in black on amber, PTT Talk in the middle (Alex, Oct 21, 2026: the one VFO
    // is for talking; OK still opens the quick menu), a hint-bar toast covering it while it shows.
    let home = app.screen.hints(app);
    let hints = match home.as_slice() {
        [first, _, last] => HintList::new(&[*first, ("PTT", "Talk"), *last]),
        _ => home,
    };
    let toast = app.toast_shown();
    let line = app.dirty(R_LINE, Mix::new().all(hints.as_slice()).h(&toast).get());
    if line {
        // a toast covers the hint bar's rows only: the band's top rows stay amber above it
        lcd.fill(0, BOTTOM_Y, panel::W, if toast { w::HINT_Y } else { panel::H } - BOTTOM_Y, LP_AMBER);
    }
    if LARGE && line && !toast {
        band_large(lcd, hints.as_slice(), (LP_BLACK, LP_BLACK, LP_AMBER));
    } else if line && !toast {
        let items = hints.as_slice();
        let n = items.len();
        let colours = (LP_BLACK, LP_BLACK, LP_AMBER);
        for (i, (k, l)) in items.iter().enumerate() {
            let width = w::key_label_in(lcd, 0, 0, k, l, colours, false);
            let x = match i {
                0 => 8,
                _ if i == n - 1 => panel::W - 8 - width,
                _ => (panel::W - width) / 2,
            };
            w::key_label_in(lcd, x, panel::H - 8, k, l, colours, true);
        }
    }
    // Leaving: the box over the frequency, its bar filling over the second; when it goes, what was under it again.
    match app.lpm_leave_progress() {
        Some(p) => {
            let fill = (BOX.2 - 24) * p as i32 / 1000;
            if app.dirty(R_PAGE, Mix::new().h(&fill).get()) || drew {
                let (x, y, bw, bh) = BOX;
                let _box = w::over_screen(); // over the frequency until it goes
                lcd.fill(x, y, bw, bh, LP_AMBER);
                lcd.fill(x + 2, y + 2, bw - 4, bh - 4, LP_BLACK);
                let (l1, l2, bar) = BOX_ROWS;
                w::field(lcd, x + 12, bw - 24, y + l1, y + l1 + 26, y + l1 + 22, b"Leaving", const { &w::st(&TITLE, LP_AMBER, LP_BLACK, Align::Left) });
                w::field(lcd, x + 12, bw - 24, y + l2, y + l2 + 26, y + l2 + 22, b"Keep both held.", const { &w::st(&TITLE, LP_TEXT, LP_BLACK, Align::Left) });
                lcd.fill(x + 12, y + bar, bw - 24, 10, LP_EMPTY);
                lcd.fill(x + 12, y + bar, fill, 10, LP_AMBER);
            }
        }
        None => {
            if app.dirty(R_PAGE, 0) {
                for r in [R_HEAD, R_FREQ, R_INFO] {
                    app.drawn.hash[r] = 1; // redrawn next time
                }
            }
        }
    }
}

/// The bottom band's hints in the 16 px text: where the three don't fit, the first pair keeps its key alone, and
/// where they still don't, the last pair too (its arrows say what they do). A middle pair sits between its neighbours.
#[inline(never)]
fn band_large(lcd: &mut impl Panel, items: &[(&str, &str)], colours: (u16, u16, u16)) {
    let n = items.len();
    // how many labels go: none, the first pair's, the last pair's too
    let label = |i: usize, cut: usize| if (cut > 0 && i == 0) || (cut > 1 && i == n - 1) { "" } else { items[i].1 };
    let total = |lcd: &mut _, cut: usize| (0..n).map(|i| w::key_label_in(lcd, 0, 0, items[i].0, label(i, cut), colours, false) + 16).sum::<i32>();
    let cut = (0..2).find(|&cut| total(lcd, cut) <= panel::W - 16).unwrap_or(2);
    let last = panel::W - 8 - if n > 0 { w::key_label_in(lcd, 0, 0, items[n - 1].0, label(n - 1, cut), colours, false) } else { 0 };
    let mut end = 8;
    for (i, &(k, _)) in items.iter().enumerate() {
        let l = label(i, cut);
        let x = match i {
            0 => 8,
            _ if i == n - 1 => last,
            _ => end + (last - end - w::key_label_in(lcd, 0, 0, k, l, colours, false)) / 2,
        };
        end = x + w::key_label_in(lcd, x, panel::H - 8, k, l, colours, true);
    }
}
