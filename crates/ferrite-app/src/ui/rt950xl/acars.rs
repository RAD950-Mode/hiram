//! ACARS's drawing in Ferrite XL (`ui-rt950xl`): a message on two pages (ACARS-7.2): its rows, then its text in 16 px;
//! the heading in the RT-950's 12 px, the strip under XL's taller status bar.

use crate::screens::acars::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::{App, Screen};
use ferrite_core::acars::{label, label_text, CUT, GAP, NAK};
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// ACARS-7: one message.
pub(crate) fn render_detail(this: Acars, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let st = cx.store;
    // the text read where the log keeps it (up to 1760 characters, ACARS-2.4: no copy on the stack), made safe to
    // draw as it was kept (line feeds kept, other control characters as spaces)
    let log = st.data().acars().map(|a| a.log());
    let Some((m, text)) = log.as_ref().and_then(|l| l.get(this.cur.sel)) else {
        return app.empty(lcd, b"No such message", b"The list changed");
    };
    let now_s = app.now / 1000;
    let age = now_s.wrapping_sub(m.at_s);
    // ACARS-7.1: a ground station's squitter names an airport, not an airline
    let is_sq = m.label == *b"SQ";
    let sq = if is_sq { ferrite_core::acars::squitter(text) } else { None };
    let air = if is_sq { None } else { airline(st, this.air, &m) };
    let lab = label(m.label);
    // the heading: the flight (or the aircraft; a squitter's airport), the airline and aircraft, the label's chip
    let title = match &sq {
        Some(s) => &s.icao[..],
        None if m.flight().is_empty() => m.reg(),
        None => m.flight(),
    };
    let mut who = Buf::<48>::new();
    match air {
        Some(a) => who.push(a.name()),
        None if m.up() => who.push(b"From a ground station"),
        None => {}
    }
    if !m.flight().is_empty() {
        if !who.is_empty() {
            who.push(" \u{b7} ".as_bytes());
        }
        who.push(m.reg());
    }
    let mut chip = Buf::<40>::new();
    let mut kind = Buf::<32>::new();
    let meaning = if m.is_data() && data_text(&m, text, &mut kind) { kind.as_bytes() } else { lab.meaning.as_bytes() };
    let _ = uwrite!(chip, "{} \u{b7} {}", Txt(&label_text(m.label)), Txt(meaning));
    if app.dirty(R_TOP, Mix::new().h(&title).h(&who).h(&chip).get()) {
        ferrite_ui::canvas::banded(lcd, 0, 23, 240, 67, BG, |lcd| {
            lcd.text4(8, 42, title, &UI_15B, if m.crc_ok() { TEXT } else { RED }, BG);
            lcd.text4(8, 61, w::fit(who.as_bytes(), &UI_12, 224), &UI_12, SUB, BG);
            lcd.fill(0, 89, 240, 1, LINE);
        });
        chip12(lcd, 8, 67, w::fit(chip.as_bytes(), &UI_12B, 210), BG);
    }
    // the rows: label, value, colour (each a line, two for a long airline name)
    let mut rows: [(&[u8], Buf<40>, u16); 5] = Default::default();
    let mut names = [&b"Airline"[..], b"From", b"Message", b"Heard", b"Check"];
    if let Some(s) = &sq {
        // ACARS-7.1: Airport (IATA and ICAO), Station (the provider and where it is), and the other frequency
        // it names (else the rest of its text)
        names[..3].copy_from_slice(&[b"Airport", b"Station", if s.vhf.is_some() || s.rest.is_empty() { b"Also on" } else { b"More" }]);
        let _ = uwrite!(rows[0].1, "{} \u{b7} {}", Txt(&s.iata), Txt(&s.icao));
        let b = &mut rows[1].1;
        b.push(&s.provider);
        if let Some((lat, lon)) = s.pos {
            // whole degrees and minutes: 51°31'N 7°37'E
            for (k, (v, h)) in [(lat, if lat < 0 { 'S' } else { 'N' }), (lon, if lon < 0 { 'W' } else { 'E' })].into_iter().enumerate() {
                let (d, m) = (v.unsigned_abs() / 60, v.unsigned_abs() % 60);
                let _ = uwrite!(b, "{}{}\u{b0}{}{}'{}", if k == 0 { " \u{b7} " } else { " " }, d, m / 10, m % 10, h);
            }
        }
        let b = &mut rows[2].1;
        match s.vhf {
            Some(k) => {
                let mut f = Buf::<16>::new();
                mhz_text(k * 100, &mut f);
                let _ = uwrite!(b, "{} MHz", Txt(f.as_bytes()));
            }
            None if s.rest.is_empty() => b.set(b"-"),
            // its first line, on one line of the row
            None => b.push(w::fit(s.rest.split(|&c| c < b' ').next().unwrap_or_default(), &UI_12, 232 - w::KV_DETAIL.vx as i32)),
        }
    } else {
        if is_sq {
            // ACARS-7.1: a squitter not decoded: no airline, no codes
            names[0] = b"Airport";
            rows[0].1.set(b"-");
        } else {
            // Airline: its name and ICAO code, else the code as sent
            let b = &mut rows[0].1;
            match (air, m.airline()) {
                (Some(a), _) => {
                    let _ = uwrite!(b, "{} \u{b7} {}", Txt(a.name()), Txt(a.icao()));
                }
                (None, Some(c)) => {
                    let _ = uwrite!(b, "{} (not in the table)", Txt(&c));
                }
                (None, None) => b.set(b"-"),
            }
        }
        // From: the aircraft or a ground station, and the (first) block
        let _ = uwrite!(rows[1].1, "{} \u{b7} block {}", if m.up() { "ground" } else { "aircraft" }, m.block as char);
        // Message: its number (downlinks) and the blocks joined
        let b = &mut rows[2].1;
        let no = ferrite_core::acars::field(&m.msgno);
        b.set(if no.is_empty() { b"-" } else { no });
        if m.blocks > 1 {
            let _ = uwrite!(b, " \u{b7} {} blocks", m.blocks);
        }
    }
    // Heard: the clock time (else how long ago) and the frequency
    let (mut when, mut f) = (Buf::<12>::new(), Buf::<16>::new());
    if cx.dev.clock_min.is_some() {
        clock_text(cx.dev.clock_min, app.clock_age(m.at_s), &mut when);
    } else {
        age_text(age, &mut when);
        when.push(b" ago");
    }
    mhz_text(m.freq, &mut f);
    let _ = uwrite!(rows[3].1, "{} \u{b7} {}", Txt(when.as_bytes()), Txt(f.as_bytes()));
    if m.repeats > 0 {
        // ACARS-4.1: a repeat, the last time
        let _ = uwrite!(rows[3].1, " \u{b7} {}x", m.repeats as u16 + 1);
    }
    // Check: the CRC, blocks missing, parity; the mode and the acknowledgement
    let b = &mut rows[4].1;
    rows[4].2 = if !m.crc_ok() {
        b.push(b"CRC bad");
        RED
    } else if m.flags & (GAP | CUT) != 0 {
        b.push(if m.flags & GAP != 0 { b"blocks missing" } else { b"text cut" });
        AMBER
    } else {
        b.push(b"CRC ok");
        TEXT
    };
    if m.parity > 0 {
        let _ = uwrite!(b, " \u{b7} {} parity", m.parity);
    }
    let _ = uwrite!(b, " \u{b7} mode {}", m.mode as char);
    if m.ack != NAK {
        let _ = uwrite!(b, " \u{b7} ack {}", m.ack as char);
    }
    for (k, l) in names.into_iter().enumerate() {
        rows[k].0 = l;
        if k < 4 {
            rows[k].2 = TEXT;
        }
    }
    // Two pages (the 16 px rows fill the screen): `line` 0 is the rows, with a cue to the text under them; from 1
    // the text, wrapped and drawn in BODY, scrolled a line a click from `line - 1`. ▼ from the rows goes to the text,
    // ▲ at the text's top back (ACARS-7.2).
    let total = lines(text, 224, &mut |_, _| {});
    let (ty, step) = (96, BODY_LINE);
    let shown = ((w::HINT_Y - 2 - ty) / step).max(1);
    // no text: no second page
    let max = if text.is_empty() { 0 } else { (1 + (total - shown).max(0)).clamp(1, 255) as u8 };
    if this.line > max {
        app.screen = Screen::Acars(Acars { line: max, ..this });
    }
    let line = this.line.min(max);
    if line == 0 {
        app.scroll_cue(lcd, (0, 0), 90, 0, false, 0, 0, 0);
        let mut y = 90;
        for (k, (l, v, c)) in rows.iter().enumerate() {
            y = app.kv(lcd, k, y, 0, &w::KV_DETAIL, l, v.as_bytes(), *c, false);
        }
        if app.dirty(R_NOTE, Mix::new().h(&y).h(&text.is_empty()).get()) {
            ferrite_ui::canvas::banded(lcd, 0, y, 240, w::HINT_Y - y, BG, |lcd| {
                if y + step <= w::HINT_Y - 2 {
                    let cue: &[u8] = if text.is_empty() { b"No text" } else { b"The text: next page" };
                    lcd.text4(8, y + 4 + BODY_ASC, cue, &BODY, if text.is_empty() { DIM } else { SUB }, BG);
                }
            });
        }
    } else {
        // the rows' regions marked as not drawn, so they draw again on the way back
        for k in 0..rows.len() {
            app.dirty(R_ROW + k, 0);
        }
        let skip = line as i32 - 1;
        app.scroll_cue(lcd, (0, 0), ty, shown * step, total > shown, skip as u32, shown as u32, total as u32);
        if app.dirty(R_NOTE, Mix::new().h(&text).h(&skip).h(&1u8).get()) {
            ferrite_ui::canvas::banded(lcd, 0, 90, 240, w::HINT_Y - 90, BG, |lcd| {
                if text.is_empty() {
                    lcd.text4(8, ty + BODY_ASC, b"No text", &BODY, DIM, BG);
                }
                lines(text, 224, &mut |k, s| {
                    if (skip..skip + shown).contains(&k) {
                        lcd.text4(8, ty + BODY_ASC + (k - skip) * step, s, &BODY, TEXT, BG);
                    }
                });
            });
        }
    }
}

/// `parts::path_chip` in this page's kept 12 px bold (the shared chip is the 16 px text's in Ferrite XL).
fn chip12(lcd: &mut impl Panel, x: i32, y: i32, s: &[u8], bg: u16) {
    let wd = text4_width(s, &UI_12B) + 12;
    ferrite_ui::canvas::banded(lcd, x, y, wd, 18, bg, |lcd| {
        w::field(lcd, x, wd, y, y + 17, y + 13, s, &w::st(&UI_12B, BLUE, bg, Align::Center));
        lcd.frame_r(x, y, wd, 17, 1, BLUE);
    });
}
