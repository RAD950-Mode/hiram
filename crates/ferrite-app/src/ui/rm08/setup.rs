//! Setup's drawing on the RM-08 (`ui-rm08`): the pages in 16 px text, the landscape screen's two columns for the region, owner and summary pages; Ferrite XL's too until it has its own (build.rs, FALLBACK).

use crate::screens::setup::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The room of the summary's Home value (SETUP-10).
pub(crate) const LOOK_W: i32 = W - 16;

/// How many regions show at once: seven, in rows the 16 px text's descenders fit.
pub(crate) const REGION_VIS: u8 = 7;

/// [`Setup`]'s page.
pub(super) fn render(this: Setup, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (page, ask) = (this.page, this.ask());
    let single = this.flags & SINGLE != 0;
    app.new_page(lcd, Mix::new().h(&page).get()); // the region page's cue too: drawn again on a return
    // Top bar: "Setup 2 of 8" and eight dashes, the pages so far in blue.
    if app.dirty(R_LINE, Mix::new().h(&page).h(&single).get()) {
        // (the status bar's rows: the RM-08's is taller, its top rows behind the bezel; the RT-950's 0-19)
        const SB: i32 = w::SBAR_H - 1;
        const DY: i32 = w::SBAR_H - 20;
        ferrite_ui::canvas::banded(lcd, 0, 0, W, SB + 1, BG, |lcd| {
            let x = 8 + lcd.text4(8, 14 + DY, b"Setup", &BODY_B, TEXT, BG);
            if !single {
                let mut t = Buf::<12>::new();
                let _ = uwrite!(t, " {} of {}", shown_page(page), SHOWN_PAGES);
                lcd.text4(x, 14 + DY, t.as_bytes(), &BODY, SUB, BG);
                for i in 0..SHOWN_PAGES as i32 {
                    let at = page as i32 - (crate::NO_BSAVE && page > BSAVE_PAGE) as i32;
                    lcd.fill_r(W - 86 + 10 * (8 - SHOWN_PAGES as i32) + 10 * i, 8 + DY, 7, 3, 1, if i <= at { BLUE } else { LINE }); // right-aligned
                }
            }
            lcd.fill(0, SB, W, 1, LINE);
        });
    }
    // Landscape: the pages whose rows don't fit under the text get two columns; the others fit as they are
    // (the Look and Battery Save pages a little higher).
    if const { W > H } && matches!(ask, Ask::Region | Ask::Owner | Ask::Summary) {
        return this.render_land(app, lcd, cx);
    }
    // Heading and text.
    let (head, text, _) = PAGES[page as usize];
    if app.dirty(R_TOP, Mix::new().h(&page).get()) {
        w::field(lcd, 10, W - 20, 24, 50, 45, head.as_bytes(), const { &w::st(&TITLE, TEXT, BG, Align::Left) });
        let text = crate::text::load(text); // UPD-22: read when the page is drawn
        if LARGE {
            setup_text_large(lcd, text.as_bytes(), ask);
        } else if !text.is_empty() {
            w::wrap(lcd, 10, W - 20, 50, if ask == Ask::Nothing { 200 } else { 94 }, 63, 15, text.as_bytes(), &BODY, SUB, BG);
        }
    }
    match ask {
        Ask::Nothing => {}
        Ask::Callsign => {
            let call = app.set.callsign;
            let mode = this.flags & DIGITS;
            if app.dirty(R_ROW, Mix::new().h(&call).h(&mode).get()) {
                text_box(lcd, 120, 46, b"Callsign", call.as_bytes(), true, true);
                let long = call.as_bytes().len() > crate::screens::transmit::AX25_CALL;
                let tip: &[u8] = if long {
                    b"over 6 characters: no APRS" // SETUP-13: CW ID sends it whole, AX.25 can't
                } else if mode != 0 {
                    "digits \u{b7} # letters".as_bytes()
                } else {
                    "digits type \u{b7} # letters/digits".as_bytes()
                };
                w::field(lcd, 10, W - 20, 168, 186, 182, tip, &w::st(&BODY, if long { AMBER } else { SUB }, BG, Align::Left));
                if !const { ferrite_core::model::MODEL.id == 2 } {
                    w::key_line(lcd, 10, W - 10, 200, "\x1b", "delete", BG); // the RM-08 has no ◀
                }
            }
        }
        Ask::Region => {
            let (region, ext, row) = (app.set.region, app.set.extend_tx, this.row);
            let top = region_top(row);
            for k in 0..REGION_VIS {
                let i = top + k;
                let r = crate::settings::region_at(i);
                let name = REGION_LIST[r as usize - 1];
                let note = if region == r { "chosen" } else { "" };
                let focused = row == i;
                if app.dirty(R_ROW + k as usize, Mix::new().h(&r).h(&focused).h(&(region == r)).get()) {
                    choice(lcd, 94 + 17 * k as i32, 15, name.as_bytes(), note.as_bytes(), focused); // 15: odd, DISP-20; nine fit
                }
            }
            let (vis, n) = (REGION_VIS as u32, REGION_ROWS as u32);
            app.scroll_cue(lcd, (0, REGION_VIS as usize), 94, 17 * vis as i32 - 2, n > vis, top as u32, vis, n);
            if app.dirty(R_ROW + REGION_VIS as usize, Mix::new().h(&ext).h(&(row == REGION_ROWS)).get()) {
                lcd.fill(10, 246, W - 20, 1, LINE);
                let sel = row == REGION_ROWS;
                let bg = if sel { FOCUS } else { BG };
                ferrite_ui::canvas::banded(lcd, 0, 247, W, 23, BG, |lcd| {
                    lcd.fill_r(4, 248, W - 8, 21, 1, bg);
                    w::field(lcd, 10, 120, 249, 267, 262, b"Extend TX", &w::st(&BODY, if sel { BLUE } else { TEXT }, bg, Align::Left));
                    w::field(lcd, W - 110, 100, 249, 267, 262, ON_OFF[ext as usize].as_bytes(), &w::st(&BODY, SUB, bg, Align::Right));
                });
                w::wrap(lcd, 10, W - 20, 270, w::HINT_Y, 283, 15, crate::text::load(txt!("On: transmit outside the amateur bands too. Warns first.")).as_bytes(), &BODY, SUB, BG);
            }
        }
        Ask::Owner => {
            for (i, name) in OWNER.iter().enumerate() {
                let v = app.set.owner_line(i);
                let f = this.row as usize == i;
                if app.dirty(R_ROW + i, Mix::new().h(&v).h(&f).get()) {
                    text_box(lcd, 112 + 42 * i as i32, 38, name.as_bytes(), v.as_bytes(), f, false);
                }
            }
            let mode = this.flags & (LOWER | DIGITS);
            if app.dirty(R_ROW + 3, Mix::new().h(&mode).get()) {
                let m = ["ABC", "abc", "123"][(mode / 4) as usize];
                let mut t = Buf::<48>::new();
                let _ = uwrite!(t, "{} \u{b7} # changes", m);
                w::field(lcd, 10, W - 20, 240, 258, 254, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
                w::key_line(lcd, 10, W - 10, 272, "\x1b", "delete", BG);
            }
        }
        Ask::Time => {
            let s = *app.set;
            let mut tz = Buf::<16>::new();
            s.tz_text(&mut tz);
            if cx.dev.gps == ferrite_core::msg::GpsState::Fix {
                tz.push(b", GPS");
            }
            let vals: [&[u8]; 3] = [tz.as_bytes(), CLOCKS[s.clock as usize % 2].as_bytes(), UNITS.at(s.units as usize % 3).as_bytes()];
            for (i, (name, v)) in ["Time zone", "Clock", "Units"].iter().zip(vals).enumerate() {
                let f = this.row as usize == i;
                if app.dirty(R_ROW + i, Mix::new().h(&v).h(&f).get()) {
                    choice(lcd, 112 + 27 * i as i32, 23, name.as_bytes(), v, f);
                }
            }
        }
        Ask::Look => {
            let (layout, theme, row) = (app.set.layout, app.set.theme, this.row);
            if app.dirty(R_ROW, Mix::new().h(&layout).h(&(row == 0)).get()) {
                for i in 0..3 {
                    preview(lcd, (W - 220) / 2 + 75 * i, 100 + LOOK_DY, i as u8, layout == i as u8, row == 0);
                }
                w::field(lcd, 10, W - 20, 196 + LOOK_DY, 212 + LOOK_DY, 208 + LOOK_DY, LAYOUTS.at(layout as usize % 3).as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Center) });
            }
            if app.dirty(R_ROW + 1, Mix::new().h(&theme).h(&(row == 1)).get()) {
                choice(lcd, LOOK_THEME_Y, 23, b"Theme", THEMES.at(theme as usize % THEMES.len()).as_bytes(), row == 1);
            }
        }
        Ask::BatterySave if crate::NO_BSAVE => {}
        Ask::BatterySave => {
            let b = app.bsave;
            for (i, (name, on, _)) in SAVE.iter().enumerate() {
                if app.dirty(R_ROW + i, Mix::new().h(&(b as usize == i)).h(&(this.row as usize == i)).get()) {
                    choice(lcd, SAVE_Y + SAVE_P * i as i32, 23, name.as_bytes(), on.as_bytes(), b as usize == i);
                }
            }
            if app.dirty(R_ROW + 4, Mix::new().h(&b).get()) {
                w::wrap(lcd, 10, W - 20, SAVE_NOTE, SAVE_NOTE_END, SAVE_NOTE + 14, 14, crate::text::load(SAVE[b as usize % 4].2).as_bytes(), &BODY, TEXT, BG);
            }
        }
        Ask::Summary => {
            let n = cx.store.count();
            let vals = summary(app, n);
            for (i, (l, v)) in SUMMARY.iter().zip(&vals).enumerate() {
                let c = if i == 6 && n == 0 { SUB } else { TEXT };
                app.kv(lcd, i, 53 + 24 * i as i32, 24, &w::KV_STATUS, l.as_bytes(), v.as_bytes(), c, false);
            }
            let no_call = app.set.callsign.is_empty();
            if app.dirty(R_HELP, Mix::new().h(&no_call).get()) {
                w::wrap(lcd, 10, W - 20, 222, w::HINT_Y - 1, 236, 15, summary_note(app).as_bytes(), &BODY, SUB, BG);
            }
        }
    }
}

/// [`ExtendTx`]'s warning page.
pub(super) fn render_extend_tx(app: &mut App, lcd: &mut impl Panel) {
    if app.dirty(R_TOP, 1) {
        w::warn_icon(lcd, 10, 30, AMBER, BG);
        w::field(lcd, 30, W - 40, 24, 48, 41, b"Extend TX", const { &w::st(&TITLE, AMBER, BG, Align::Left) });
        // (a short screen: closer under the heading and between the paragraphs, all above the hint bar)
        let mut y = if w::SHORT { 52 } else { 60 };
        for (t, c) in WARNING {
            let n = w::wrap(lcd, 10, W - 20, y, (y + 60 + 16 * LARGE as i32).min(w::HINT_Y), y + 14 + 3 * LARGE as i32, 15 + 4 * LARGE as i32, t.as_bytes(), &BODY, c, BG);
            y += (15 + 4 * LARGE as i32) * n + if w::SHORT { 5 } else { 10 };
        }
    }
}

/// A page's text on the RM-08 (16 px, 19 apart) in the room above its rows: what doesn't fit ends at its last
/// whole line (the manual has the rest; the page's rows say what it asks).
#[inline(always)]
fn setup_text_large(lcd: &mut impl Panel, text: &[u8], ask: Ask) {
    let bottom = match ask {
        Ask::Nothing => w::HINT_Y - 2,
        Ask::Callsign => 118,
        Ask::Time => 110,
        Ask::Look => 71,
        _ => 80,
    };
    let lines = (bottom - 50) / BODY_STEP;
    let t = crate::screens::land::wrap_prefix(text, &BODY, W - 20, lines);
    w::wrap(lcd, 10, W - 20, 50, bottom, 49 + BODY_ASC, BODY_STEP, t, &BODY, SUB, BG);
}

/// Landscape: the Look page's previews, name and theme row, 30 px higher (the text above them is one line).
const LOOK_DY: i32 = if const { W > H } { -30 } else { 0 };
const LOOK_THEME_Y: i32 = if const { W > H } { 192 } else { 222 };
/// The Battery Save page's choices and note: closer under the text on a landscape screen.
const SAVE_Y: i32 = if const { W > H } { 82 } else { 124 };
const SAVE_P: i32 = if const { W > H } { 25 } else { 27 };
const SAVE_NOTE: i32 = if const { W > H } { 184 } else { 236 };
const SAVE_NOTE_END: i32 = if const { W > H } { w::HINT_Y } else { 280 };

/// A choice in a rounded box: name at the left, a note at the right; the chosen one blue-edged (SetupRegion).
fn choice(lcd: &mut impl Panel, y: i32, h: i32, name: &[u8], note: &[u8], sel: bool) {
    let (bg, edge) = if sel { (FOCUS, BLUE) } else { (BG, LINE) };
    ferrite_ui::canvas::banded(lcd, 0, y - 1, W, h + 2, BG, |lcd| {
        lcd.fill_r(10, y, W - 20, h, 1, bg);
        lcd.frame_r(10, y, W - 20, h, 1, edge);
        let base = y + h / 2 + BODY_MID;
        // (the RM-08's 16 px: "UTC+1, GPS" is 100 px)
        const NW: i32 = if LARGE { 116 } else { 86 };
        w::field(lcd, 17, 120, y + 2, y + h - 2, base, name, &w::st(&BODY, TEXT, bg, Align::Left));
        w::field(lcd, W - 17 - NW, NW, y + 2, y + h - 2, base, note, &w::st(&BODY, SUB, bg, Align::Right));
    });
}

/// A text too wide for `w`: its end, so the cursor and what was typed last show (a 40-character e-mail).
fn fit_end<'a>(s: &'a [u8], f: &ferrite_ui::font4::Font4, w: i32) -> &'a [u8] {
    let mut start = 0;
    while start < s.len() && ferrite_ui::gfx::text4_width(&s[start..], f) > w {
        start += 1;
        while start < s.len() && s[start] & 0xC0 == 0x80 {
            start += 1;
        }
    }
    &s[start..]
}

fn text_box(lcd: &mut impl Panel, y: i32, h: i32, label: &[u8], text: &[u8], focused: bool, big: bool) {
    let edge = if focused { BLUE } else { LINE };
    ferrite_ui::canvas::banded(lcd, 0, y - 1, W, h + 2, BG, |lcd| {
        lcd.frame_r(10, y, W - 20, h, 2, edge);
        lcd.text4_rows(18, y + 14, label, &BODY, SUB, BG, y + 1, y + 17);
        let (f, base) = if big { (&TITLE, y + 37) } else { (&BODY, y + 30) };
        let shown = if focused { fit_end(text, f, W - 50) } else { w::fit(text, f, W - 44) }; // room for the cursor
        let tw = lcd.text4_rows(18, base, shown, f, TEXT, BG, y + 17, y + h - 1);
        if focused {
            let ch = if big { 16 } else { 13 };
            lcd.fill(20 + tw, base - ch + 2, if big { 6 } else { 5 }, ch, TEXT);
        }
    });
}

/// A small picture of a home layout (0 watch, 1 single + scope, 2 watch + activity), 68 x 90.
fn preview(lcd: &mut impl Panel, x: i32, y: i32, which: u8, chosen: bool, focus: bool) {
    let edge = if chosen { if focus { BLUE } else { SUB } } else { LINE };
    ferrite_ui::canvas::banded(lcd, x, y, 68, 90, BG, |lcd| {
        lcd.frame_r(x, y, 68, 90, 2, edge);
        let cards: &[(i32, i32)] = match which {
            0 => &[(6, 36), (45, 18), (66, 18)],
            1 => &[(6, 36)],
            _ => &[(6, 36), (45, 18)],
        };
        for &(dy, h) in cards {
            lcd.fill(x + 5, y + dy, 58, h, SURFACE);
        }
        if which == 1 {
            // the scope's bars
            for (i, h) in [6, 10, 4, 18, 30, 12, 5, 8, 22, 6, 4, 9].into_iter().enumerate() {
                lcd.fill(x + 7 + 5 * i as i32, y + 84 - h, 3, h, BLUE);
            }
        } else if which == 2 {
            // the activity lines
            for i in 0..3 {
                lcd.fill(x + 7, y + 70 + 6 * i, 40 - 8 * i, 2, SUB);
            }
        }
        // the active card's frequency bar
        lcd.fill(x + 9, y + 14, 34, 6, if chosen { TEXT } else { SUB });
    });
}

/// Landscape: the heading and the text in a column at the left (from LX), what the page asks at the right (RX).
const LX: i32 = 10;
const RX: i32 = 150;
const RW: i32 = W - RX - 8;
/// The region page's row pitch: the regions shown (REGION_VIS, the list scrolling past them as on the portrait
/// page) and Extend TX (4 px lower) end above the hint bar.
const LAND_ROW: i32 = 22;
const _: () = assert!(W <= H || w::SBAR_H + 5 + LAND_ROW * REGION_VIS as i32 + 4 + LAND_ROW - 2 <= w::HINT_Y);
/// The summary: its rows at the left (their values are long: "UTC-5, from GPS"), its heading and note right of them.
/// The summary table's rows: six of them under the heading, the note's two lines under them, all above the hint bar.
const SUM_ROW: i32 = 20;

impl Setup {
    /// Landscape: the region, owner card and summary pages in two columns. Its texts come from the pages' tables
    /// (a copy of one of the RT-950's literals here moved its read-only data).
    #[inline(always)]
    fn render_land(self, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
        use crate::screens::land::{choice_in, kv_in};
        let (page, ask) = (self.page, self.ask());
        let (head, text, _) = PAGES[page as usize];
        let summary_page = ask == Ask::Summary;
        let (tx, tw) = (LX, RX - LX - 10);
        const TOP: i32 = w::SBAR_H + 4;
        // (the summary: its heading over a table the screen's width)
        let (tx, tw) = if summary_page { (LX, W - 2 * LX) } else { (tx, tw) };
        if app.dirty(R_TOP, Mix::new().h(&page).get()) {
            w::field(lcd, tx, tw, TOP, TOP + 26, TOP + 21, head.as_bytes(), const { &w::st(&TITLE, TEXT, BG, Align::Left) });
            let text = crate::text::load(text); // UPD-22: read when the page is drawn
            if !text.is_empty() {
                // (16 px lines; what the column doesn't hold ends at its last whole line)
                let t = crate::screens::land::wrap_prefix(text.as_bytes(), &BODY, tw, (w::HINT_Y - 2 - (TOP + 28)) / BODY_STEP);
                w::wrap(lcd, tx, tw, TOP + 28, w::HINT_Y - 2, TOP + 28 + BODY_ASC, BODY_STEP, t, &BODY, SUB, BG);
            }
        }
        match ask {
            Ask::Region => {
                let (region, ext, row) = (app.set.region, app.set.extend_tx, self.row);
                let top = region_top(row);
                for k in 0..=REGION_VIS {
                    let i = if k < REGION_VIS { top + k } else { REGION_ROWS };
                    let focused = row == i;
                    let (name, chosen) = if i < REGION_ROWS {
                        let r = crate::settings::region_at(i);
                        (REGION_LIST[r as usize - 1], region == r)
                    } else {
                        (SUMMARY[2], ext)
                    };
                    if app.dirty(R_ROW + k as usize, Mix::new().h(&i).h(&focused).h(&chosen).get()) {
                        // 20 px rows every 22 (DISP-20), so the seven regions shown and Extend TX end above the
                        // hints; Extend TX after a gap with its On or Off, the chosen region with a dot
                        let y = TOP + 1 + LAND_ROW * k as i32 + if i == REGION_ROWS { 4 } else { 0 };
                        let note = if i == REGION_ROWS { ON_OFF[ext as usize].as_bytes() } else { &[] };
                        choice_in(lcd, RX, RW, y, LAND_ROW - 2, name.as_bytes(), note, focused);
                        if chosen && i < REGION_ROWS {
                            lcd.fill_r(RX + RW - 15, y + 5, 7, 7, 3, if focused { BLUE } else { SUB });
                        }
                    }
                }
                let (vis, n) = (REGION_VIS as u32, REGION_ROWS as u32);
                app.scroll_cue(lcd, (0, REGION_VIS as usize), TOP + 1, LAND_ROW * vis as i32 - 2, n > vis, top as u32, vis, n);
                // (the RM-08's 16 px: the page's text fills the column; Extend TX warns when turned on)
                if !LARGE && app.dirty(R_HELP, 1) {
                    w::wrap(lcd, LX, tw, 140, w::HINT_Y - 2, 154, 15, crate::text::load(txt!("On: transmit outside the amateur bands too. Warns first.")).as_bytes(), &BODY, SUB, BG);
                }
            }
            Ask::Owner => {
                for i in 0..3 {
                    let v = app.set.owner[i];
                    let f = self.row as usize == i;
                    if app.dirty(R_ROW + i, Mix::new().h(&v).h(&f).get()) {
                        text_box_in(lcd, RX, RW, TOP + 2 + 42 * i as i32, 38, OWNER[i].as_bytes(), v.as_bytes(), f, false);
                    }
                }
                // the letters' mode as the text entry shows it (# changes it: the hint bar says so)
                let mode = self.flags & (LOWER | DIGITS);
                if app.dirty(R_ROW + 3, Mix::new().h(&mode).get()) {
                    ferrite_ui::canvas::banded(lcd, RX, TOP + 132, RW, w::TAG_H + 2, BG, |lcd| {
                        w::tag(lcd, RX + RW, TOP + 133, crate::screens::text::MODES[(mode / 4) as usize % 3].as_bytes(), BLUE, BG);
                    });
                }
            }
            Ask::Summary => {
                let n = cx.store.count();
                let vals = summary(app, n);
                for (i, (l, v)) in SUMMARY.iter().zip(&vals).enumerate() {
                    if crate::NO_BSAVE && i == SUMMARY_BSAVE {
                        continue; // the RM-08: no Battery Save; Channels moves up
                    }
                    let c = if i == 6 && n == 0 { SUB } else { TEXT };
                    let y = if crate::NO_BSAVE && i > SUMMARY_BSAVE { i - 1 } else { i } as i32;
                    if app.dirty(R_ROW + i, Mix::new().h(&v).h(&c).get()) {
                        // the screen's width, so "UTC, from GPS" fits beside its label
                        kv_in(lcd, 2, W - 4, TOP + 26 + SUM_ROW * y, SUM_ROW, l.as_bytes(), v.as_bytes(), c, false);
                    }
                }
                let no_call = app.set.callsign.is_empty();
                if app.dirty(R_HELP, Mix::new().h(&no_call).get()) {
                    // the note under the table, the screen's width: three 16 px lines above the hint bar
                    const NY: i32 = TOP + 26 + SUM_ROW * 6 + 3;
                    ferrite_ui::canvas::banded(lcd, 0, NY, W, w::HINT_Y - NY, BG, |lcd| {
                        let note = summary_note(app);
                        let t = crate::screens::land::wrap_prefix(note.as_bytes(), &BODY, W - 16, (w::HINT_Y - 2 - NY) / BODY_STEP);
                        w::wrap(lcd, 8, W - 16, NY, w::HINT_Y - 2, NY + BODY_ASC, BODY_STEP, t, &BODY, SUB, BG);
                    });
                }
            }
            _ => {}
        }
    }
}

/// [`text_box`] in a column from x, `wd` wide (landscape).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn text_box_in(lcd: &mut impl Panel, x: i32, wd: i32, y: i32, h: i32, label: &[u8], text: &[u8], focused: bool, big: bool) {
    let edge = if focused { BLUE } else { LINE };
    ferrite_ui::canvas::banded(lcd, x, y - 1, wd, h + 2, BG, |lcd| {
        lcd.frame_r(x, y, wd, h, 2, edge);
        lcd.text4_rows(x + 8, y + 14, label, &BODY, SUB, BG, y + 1, y + 17);
        let (f, base) = if big { (&TITLE, y + 37) } else { (&BODY, y + 30) };
        // (a value longer than the box shows its end, as while it is typed)
        let tw = lcd.text4_rows(x + 8, base, fit_end(text, f, wd - 26), f, TEXT, BG, y + 17, y + h - 1);
        if focused {
            let ch = if big { 16 } else { 13 };
            lcd.fill(x + 10 + tw, base - ch + 2, if big { 6 } else { 5 }, ch, TEXT);
        }
    });
}

/// For the tests: Extend TX's third paragraph as this UI words it (the radio's wording).
#[cfg(test)]
pub(crate) const RESPONSIBLE: &str = by_radio!("You are responsible for every transmission.", rm08 = "Every transmission is yours.");
