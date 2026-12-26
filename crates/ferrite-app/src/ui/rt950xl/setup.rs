//! Setup's drawing in Ferrite XL (`ui-rt950xl`): the first-boot pages and Extend TX's warning in the 16 px text.
//! Each page's text wraps whole above its rows (four pages in XL's shorter words, `txt!(.., xl = ..)`); the region
//! list shows four rows at a time and scrolls.

use crate::screens::setup::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The room of the summary's Home value (SETUP-10).
pub(crate) const LOOK_W: i32 = W - 16;

/// How many regions show at once: four 23 px rows from y 114, above Extend TX and its note.
pub(crate) const REGION_VIS: u8 = 4;

/// The heading's row (top, bottom, baseline) and where the page's text starts.
const HEAD: (i32, i32, i32) = (w::SBAR_H + 3, 52, 47);
const TEXT_Y: i32 = 52;
/// Where each page's rows start, under its text (three or four lines of it).
const ROWS_3: i32 = 114;
const ROWS_4: i32 = 133;
/// The region rows' pitch and height.
const REG_P: i32 = 23;
const REG_H: i32 = 21;
/// A choice's pitch and height on the time, look and battery pages.
const CH_P: i32 = 28;
const CH_H: i32 = 24;

/// The page's text: wrapped from under the heading down to `bottom`, in the 16 px lines.
fn page_text(lcd: &mut impl Panel, text: &[u8], bottom: i32) {
    w::wrap(lcd, 10, W - 20, TEXT_Y, bottom, TEXT_Y + BODY_ASC, BODY_STEP, text, &BODY, SUB, BG);
}

/// [`Setup`]'s page.
pub(super) fn render(this: Setup, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (page, ask) = (this.page, this.ask());
    let single = this.flags & SINGLE != 0;
    app.new_page(lcd, Mix::new().h(&page).get()); // the region page's cue too: drawn again on a return
    // Top bar: "Setup 2 of 8" and eight dashes, the pages so far in blue, in the status bar's rows.
    if app.dirty(R_LINE, Mix::new().h(&page).h(&single).get()) {
        const SB: i32 = w::SBAR_H - 1;
        ferrite_ui::canvas::banded(lcd, 0, 0, W, SB + 1, BG, |lcd| {
            let x = 8 + lcd.text4(8, SBAR_BASE, b"Setup", &BODY_B, TEXT, BG);
            if !single {
                let mut t = Buf::<12>::new();
                let _ = uwrite!(t, " {} of {}", page + 1, PAGES.len());
                lcd.text4(x, SBAR_BASE, t.as_bytes(), &BODY, SUB, BG);
                for i in 0..8 {
                    lcd.fill_r(W - 86 + 10 * i, 10, 7, 3, 1, if i <= page as i32 { BLUE } else { LINE });
                }
            }
            lcd.fill(0, SB, W, 1, LINE);
        });
    }
    // Heading and text.
    let (head, text, _) = PAGES[page as usize];
    if app.dirty(R_TOP, Mix::new().h(&page).get()) {
        w::field(lcd, 10, W - 20, HEAD.0, HEAD.1, HEAD.2, head.as_bytes(), const { &w::st(&TITLE, TEXT, BG, Align::Left) });
        let text = crate::text::load(text); // UPD-22: read when the page is drawn
        let bottom = match ask {
            Ask::Nothing | Ask::Summary => w::HINT_Y - 2,
            Ask::Region | Ask::Look | Ask::BatterySave => ROWS_3 - 2,
            _ => ROWS_4 - 2,
        };
        if !text.is_empty() {
            page_text(lcd, text.as_bytes(), bottom);
        }
    }
    match ask {
        Ask::Nothing => {}
        Ask::Callsign => {
            let call = app.set.callsign;
            let mode = this.flags & DIGITS;
            if app.dirty(R_ROW, Mix::new().h(&call).h(&mode).get()) {
                text_box(lcd, ROWS_4, 44, b"Callsign", call.as_bytes(), true, true);
                let long = call.as_bytes().len() > crate::screens::transmit::AX25_CALL;
                let tip: &[u8] = if long {
                    b"over 6 characters: no APRS" // SETUP-13: CW ID sends it whole, AX.25 can't
                } else if mode != 0 {
                    "digits \u{b7} # letters".as_bytes()
                } else {
                    "digits type \u{b7} # letters/digits".as_bytes()
                };
                const TIP: i32 = ROWS_4 + 46;
                w::wrap(lcd, 10, W - 20, TIP, TIP + 2 * BODY_STEP + 4, TIP + BODY_ASC, BODY_STEP, tip, &BODY, if long { AMBER } else { SUB }, BG);
                w::key_line(lcd, 10, W - 10, TIP + 2 * BODY_STEP + 26, "\x1b", "delete", BG);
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
                    choice(lcd, ROWS_3 + REG_P * k as i32, REG_H, name.as_bytes(), note.as_bytes(), focused);
                }
            }
            let (vis, n) = (REGION_VIS as u32, REGION_ROWS as u32);
            app.scroll_cue(lcd, (0, REGION_VIS as usize), ROWS_3, REG_P * vis as i32 - 2, n > vis, top as u32, vis, n);
            const EXT: i32 = ROWS_3 + REG_P * REGION_VIS as i32 + 4;
            if app.dirty(R_ROW + REGION_VIS as usize, Mix::new().h(&ext).h(&(row == REGION_ROWS)).get()) {
                lcd.fill(10, EXT - 2, W - 20, 1, LINE);
                let sel = row == REGION_ROWS;
                let bg = if sel { FOCUS } else { BG };
                ferrite_ui::canvas::banded(lcd, 0, EXT - 1, W, REG_H + 2, BG, |lcd| {
                    lcd.fill_r(4, EXT, W - 8, REG_H, 1, bg);
                    let base = EXT + REG_H / 2 + BODY_MID;
                    w::field(lcd, 10, 120, EXT + 1, EXT + REG_H - 1, base, b"Extend TX", &w::st(&BODY, if sel { BLUE } else { TEXT }, bg, Align::Left));
                    w::field(lcd, W - 110, 100, EXT + 1, EXT + REG_H - 1, base, ON_OFF[ext as usize].as_bytes(), &w::st(&BODY, SUB, bg, Align::Right));
                });
                const NOTE: i32 = EXT + REG_H + 2;
                w::wrap(lcd, 10, W - 20, NOTE, w::HINT_Y - 1, NOTE + BODY_ASC, BODY_STEP, crate::text::load(txt!("On: transmit outside the amateur bands too. Warns first.")).as_bytes(), &BODY, SUB, BG);
            }
        }
        Ask::Owner => {
            for (i, name) in OWNER.iter().enumerate() {
                let v = app.set.owner_line(i);
                let f = this.row as usize == i;
                if app.dirty(R_ROW + i, Mix::new().h(&v).h(&f).get()) {
                    text_box(lcd, ROWS_4 + 42 * i as i32, 40, name.as_bytes(), v.as_bytes(), f, false);
                }
            }
            let mode = this.flags & (LOWER | DIGITS);
            if app.dirty(R_ROW + 3, Mix::new().h(&mode).get()) {
                let m = ["ABC", "abc", "123"][(mode / 4) as usize];
                let mut t = Buf::<48>::new();
                let _ = uwrite!(t, "{} \u{b7} # case", m); // ("# changes" ran into ◀)
                // the letters' mode at the left, ◀ delete at the right, on the line under the fields
                const Y: i32 = ROWS_4 + 3 * 42;
                w::field(lcd, 8, 150, Y, Y + 20, Y + 16, t.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
                w::key_line(lcd, 158, W - 8, Y + 16, "\x1b", "delete", BG);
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
                    choice(lcd, ROWS_4 + CH_P * i as i32, CH_H, name.as_bytes(), v, f);
                }
            }
        }
        Ask::Look => {
            let (layout, theme, row) = (app.set.layout, app.set.theme, this.row);
            if app.dirty(R_ROW, Mix::new().h(&layout).h(&(row == 0)).get()) {
                for i in 0..3 {
                    preview(lcd, 10 + 75 * i, ROWS_3 - 18, i as u8, layout == i as u8, row == 0);
                }
                w::field(lcd, 10, W - 20, ROWS_3 + 74, ROWS_3 + 94, ROWS_3 + 90, LAYOUTS.at(layout as usize % 3).as_bytes(), const { &w::st(&BODY, TEXT, BG, Align::Center) });
            }
            if app.dirty(R_ROW + 1, Mix::new().h(&theme).h(&(row == 1)).get()) {
                choice(lcd, ROWS_3 + 100, CH_H, b"Theme", THEMES.at(theme as usize % THEMES.len()).as_bytes(), row == 1);
            }
        }
        Ask::BatterySave => {
            let b = app.bsave;
            for (i, (name, on, _)) in SAVE.iter().enumerate() {
                if app.dirty(R_ROW + i, Mix::new().h(&(b as usize == i)).h(&(this.row as usize == i)).get()) {
                    choice(lcd, ROWS_3 + 24 * i as i32, 22, name.as_bytes(), on.as_bytes(), b as usize == i);
                }
            }
            if app.dirty(R_ROW + 4, Mix::new().h(&b).get()) {
                const NOTE: i32 = ROWS_3 + 4 * 24 + 2;
                w::wrap(lcd, 10, W - 20, NOTE, w::HINT_Y - 1, NOTE + BODY_ASC, BODY_STEP, crate::text::load(SAVE[b as usize % 4].2).as_bytes(), &BODY, TEXT, BG);
            }
        }
        Ask::Summary => {
            let n = cx.store.count();
            let vals = summary(app, n);
            for (i, (l, v)) in SUMMARY.iter().zip(&vals).enumerate() {
                let c = if i == 6 && n == 0 { SUB } else { TEXT };
                app.kv(lcd, i, TEXT_Y + 2 + 20 * i as i32, 20, &w::KV_STATUS, l.as_bytes(), v.as_bytes(), c, false);
            }
            let no_call = app.set.callsign.is_empty();
            if app.dirty(R_HELP, Mix::new().h(&no_call).get()) {
                const NOTE: i32 = TEXT_Y + 2 + 7 * 20 + 2;
                w::wrap(lcd, 10, W - 20, NOTE, w::HINT_Y - 1, NOTE + BODY_ASC, BODY_STEP, summary_note(app).as_bytes(), &BODY, SUB, BG);
            }
        }
    }
}

/// Extend TX's warning, in shorter words than the RT-950's so its four paragraphs fit the 16 px lines.
const XL_WARNING: [(&str, u16); 4] = [
    ("Transmit anywhere the radio can, not only on ham bands.", TEXT),
    ("This may be illegal where you are, and can disrupt services.", AMBER),
    ("Every transmission is yours.", TEXT),
    ("Emergency frequencies still ask for a second PTT.", SUB),
];

/// [`ExtendTx`]'s warning page.
pub(super) fn render_extend_tx(app: &mut App, lcd: &mut impl Panel) {
    if app.dirty(R_TOP, 1) {
        w::warn_icon(lcd, 10, HEAD.0 + 6, AMBER, BG);
        w::field(lcd, 30, W - 40, HEAD.0, HEAD.1, HEAD.2, b"Extend TX", const { &w::st(&TITLE, AMBER, BG, Align::Left) });
        let mut y = HEAD.1 + 6;
        for (t, c) in XL_WARNING {
            let n = w::wrap(lcd, 10, W - 20, y, w::HINT_Y - 1, y + BODY_ASC, BODY_STEP, t.as_bytes(), &BODY, c, BG);
            y += BODY_STEP * n + 6;
        }
    }
}

/// A choice in a rounded box: name at the left, a note at the right; the chosen one blue-edged (SetupRegion).
fn choice(lcd: &mut impl Panel, y: i32, h: i32, name: &[u8], note: &[u8], sel: bool) {
    let (bg, edge) = if sel { (FOCUS, BLUE) } else { (BG, LINE) };
    ferrite_ui::canvas::banded(lcd, 0, y - 1, W, h + 2, BG, |lcd| {
        lcd.fill_r(10, y, W - 20, h, 1, bg);
        lcd.frame_r(10, y, W - 20, h, 1, edge);
        let base = y + h / 2 + BODY_MID;
        // the note as wide as it is ("UTC+1, GPS" is 100 px), the name the rest ("United Kingdom" is 140)
        let nw = text4_width(note, &BODY);
        let room = W - 34 - nw - if nw > 0 { 8 } else { 0 };
        w::field(lcd, 17, room, y + 1, y + h - 1, base, w::fixed(name, &BODY, room), &w::st(&BODY, TEXT, bg, Align::Left));
        w::field(lcd, W - 17 - nw, nw, y + 1, y + h - 1, base, note, &w::st(&BODY, SUB, bg, Align::Right));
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

/// A labelled text box: the label in its top line, the text under it (the callsign's in 20 px bold), a cursor after
/// it when focused.
fn text_box(lcd: &mut impl Panel, y: i32, h: i32, label: &[u8], text: &[u8], focused: bool, big: bool) {
    let edge = if focused { BLUE } else { LINE };
    ferrite_ui::canvas::banded(lcd, 0, y - 1, W, h + 2, BG, |lcd| {
        lcd.frame_r(10, y, W - 20, h, 2, edge);
        lcd.text4_rows(18, y + 16, label, &BODY, SUB, BG, y + 1, y + 19);
        let (f, base) = if big { (&TITLE, y + h - 8) } else { (&BODY, y + h - 7) };
        let shown = if focused { fit_end(text, f, W - 50) } else { w::fit(text, f, W - 38) }; // room for the cursor
        let tw = lcd.text4_rows(18, base, shown, f, TEXT, BG, y + 19, y + h - 1); // ("/" is taller than the capitals)
        if focused {
            let ch = if big { 16 } else { 14 };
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

/// For the tests: Extend TX's third paragraph as this UI words it (Ferrite XL: the RM-08's shorter wording, so the four paragraphs fit its 16 px lines).
#[cfg(test)]
pub(crate) const RESPONSIBLE: &str = "Every transmission is yours.";
