//! Setup's drawing on the RT-950 Pro (`ui-rt950`, the default UI): the first-boot pages and Extend TX's warning; upstream's, moved here whole.

use crate::screens::setup::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The room of the summary's Home value (SETUP-10).
pub(crate) const LOOK_W: i32 = 188;

/// How many regions show at once: nine 17 px rows from y 94, above Extend TX.
pub(crate) const REGION_VIS: u8 = 9;

/// [`Setup`]'s page.
pub(super) fn render(this: Setup, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (page, ask) = (this.page, this.ask());
    let single = this.flags & SINGLE != 0;
    app.new_page(lcd, Mix::new().h(&page).get()); // the region page's cue too: drawn again on a return
    // Top bar: "Setup 2 of 8" and eight dashes, the pages so far in blue.
    if app.dirty(R_LINE, Mix::new().h(&page).h(&single).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 0, 240, 20, BG, move |lcd| {
            let x = 8 + lcd.text4(8, 14, b"Setup", &UI_12B, TEXT, BG);
            if !single {
                let mut t = Buf::<12>::new();
                let _ = uwrite!(t, " {} of {}", page + 1, PAGES.len());
                lcd.text4(x, 14, t.as_bytes(), &UI_12, SUB, BG);
                for i in 0..8 {
                    lcd.fill_r(154 + 10 * i, 8, 7, 3, 1, if i <= page as i32 { BLUE } else { LINE });
                }
            }
            lcd.fill(0, 19, 240, 1, LINE);
        });
    }
    // Heading and text.
    let (head, text, _) = PAGES[page as usize];
    if app.dirty(R_TOP, Mix::new().h(&page).get()) {
        w::field(lcd, 10, 220, 24, 50, 45, head.as_bytes(), const { &w::st(&UI_15B, TEXT, BG, Align::Left) });
        let text = crate::text::load(text); // UPD-22: read when the page is drawn
        if !text.is_empty() {
            w::wrap(lcd, 10, 220, 50, match ask { Ask::Nothing => 200, Ask::Region => 93, _ => 98 }, 63, 15, text.as_bytes(), &UI_12, SUB, BG);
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
                w::field(lcd, 10, 220, 170, 186, 182, tip, &w::st(&UI_12, if long { AMBER } else { SUB }, BG, Align::Left));
                w::key_line(lcd, 10, 230, 200, "\x1b", "delete", BG);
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
                lcd.fill(10, 246, 220, 1, LINE);
                let sel = row == REGION_ROWS;
                let bg = if sel { FOCUS } else { BG };
                ferrite_ui::canvas::banded(lcd, 0, 247, 240, 23, BG, move |lcd| {
                    lcd.fill_r(4, 248, 232, 21, 1, bg);
                    w::field(lcd, 10, 120, 249, 267, 262, b"Extend TX", &w::st(&UI_12, if sel { BLUE } else { TEXT }, bg, Align::Left));
                    w::field(lcd, 130, 100, 249, 267, 262, ON_OFF[ext as usize].as_bytes(), &w::st(&UI_12, SUB, bg, Align::Right));
                });
                w::wrap(lcd, 10, 220, 270, 300, 283, 15, crate::text::load(txt!("On: transmit outside the amateur bands too. Warns first.")).as_bytes(), &UI_12, SUB, BG);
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
                w::field(lcd, 10, 220, 240, 258, 254, t.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
                w::key_line(lcd, 10, 230, 272, "\x1b", "delete", BG);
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
                    preview(lcd, 10 + 75 * i, 100, i as u8, layout == i as u8, row == 0);
                }
                w::field(lcd, 10, 220, 196, 212, 208, LAYOUTS.at(layout as usize % 3).as_bytes(), const { &w::st(&UI_12, TEXT, BG, Align::Center) });
            }
            if app.dirty(R_ROW + 1, Mix::new().h(&theme).h(&(row == 1)).get()) {
                choice(lcd, 222, 23, b"Theme", THEMES.at(theme as usize % THEMES.len()).as_bytes(), row == 1);
            }
        }
        Ask::BatterySave => {
            let b = app.bsave;
            for (i, (name, on, _)) in SAVE.iter().enumerate() {
                if app.dirty(R_ROW + i, Mix::new().h(&(b as usize == i)).h(&(this.row as usize == i)).get()) {
                    choice(lcd, 124 + 27 * i as i32, 23, name.as_bytes(), on.as_bytes(), b as usize == i);
                }
            }
            if app.dirty(R_ROW + 4, Mix::new().h(&b).get()) {
                w::wrap(lcd, 10, 220, 236, 284, 250, 15, crate::text::load(SAVE[b as usize % 4].2).as_bytes(), &UI_12, TEXT, BG);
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
                w::wrap(lcd, 10, 220, 222, 299, 236, 15, summary_note(app).as_bytes(), &UI_12, SUB, BG);
            }
        }
    }
}

/// [`ExtendTx`]'s warning page.
pub(super) fn render_extend_tx(app: &mut App, lcd: &mut impl Panel) {
    if app.dirty(R_TOP, 1) {
        w::warn_icon(lcd, 10, 30, AMBER, BG);
        w::field(lcd, 30, 200, 24, 48, 41, b"Extend TX", const { &w::st(&UI_15B, AMBER, BG, Align::Left) });
        let mut y = 60;
        for (t, c) in WARNING {
            let n = w::wrap(lcd, 10, 220, y, y + 60, y + 14, 15, t.as_bytes(), &UI_12, c, BG);
            y += 15 * n + 10;
        }
    }
}

/// A choice in a rounded box: name at the left, a note at the right; the chosen one blue-edged (SetupRegion).
fn choice(lcd: &mut impl Panel, y: i32, h: i32, name: &[u8], note: &[u8], sel: bool) {
    let (bg, edge) = if sel { (FOCUS, BLUE) } else { (BG, LINE) };
    ferrite_ui::canvas::banded(lcd, 0, y - 1, 240, h + 2, BG, move |lcd| {
        // (the 15 px row's descenders end over its frame; its tall letters meet it)
        let _tight = (h < 20).then(w::overlap_ok);
        lcd.fill_r(10, y, 220, h, 1, bg);
        lcd.frame_r(10, y, 220, h, 1, edge);
        let base = y + h / 2 + if h < 20 { 4 } else { 5 };
        w::field(lcd, 17, 120, y + 1, y + h - 1, base, name, &w::st(&UI_12, TEXT, bg, Align::Left));
        w::field(lcd, 137, 86, y + 1, y + h - 1, base, note, &w::st(&UI_12, SUB, bg, Align::Right));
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
    ferrite_ui::canvas::banded(lcd, 0, y - 1, 240, h + 2, BG, move |lcd| {
        lcd.frame_r(10, y, 220, h, 2, edge);
        lcd.text4_rows(18, y + 14, label, &UI_12, SUB, BG, y + 1, y + 18);
        let (f, base) = if big { (&UI_15B, y + 37) } else { (&UI_12, y + 30) };
        let shown = if focused { fit_end(text, f, 190) } else { w::fit(text, f, 196) }; // room for the cursor
        let tw = lcd.text4_rows(18, base, shown, f, TEXT, BG, y + 18, y + h - 1);
        if focused {
            let ch = if big { 16 } else { 13 };
            lcd.fill(20 + tw, base - ch + 2, if big { 6 } else { 5 }, ch, TEXT);
        }
    });
}

/// A small picture of a home layout (0 watch, 1 single + scope, 2 watch + activity), 68 x 90.
fn preview(lcd: &mut impl Panel, x: i32, y: i32, which: u8, chosen: bool, focus: bool) {
    let edge = if chosen { if focus { BLUE } else { SUB } } else { LINE };
    ferrite_ui::canvas::banded(lcd, x, y, 68, 90, BG, move |lcd| {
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

/// For the tests: Extend TX's third paragraph as this UI words it (the radio's wording).
#[cfg(test)]
pub(crate) const RESPONSIBLE: &str = by_radio!("You are responsible for every transmission.", rm08 = "Every transmission is yours.");
