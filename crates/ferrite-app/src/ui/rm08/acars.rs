//! ACARS's drawing on the RM-08 (`ui-rm08`): a message's detail page on the short screen; Ferrite XL's too until it has its own (build.rs, FALLBACK).

use crate::screens::acars::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::{App, Screen};
use ferrite_core::acars::{label, label_text, CUT, GAP, NAK};
use ferrite_ui::panel::{Panel, W};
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
        None if m.up() => who.push(b"Ground station"), // (the left column: "From a ground station" was cut)
        None => {}
    }
    if !m.flight().is_empty() {
        if !who.is_empty() {
            who.push(" \u{b7} ".as_bytes());
        }
        who.push(m.reg());
    }
    // (the aircraft is never cut: the airline has a row of its own under the chip)
    if w::SHORT && text4_width(who.as_bytes(), &BODY) > TX - 22 {
        who.set(if m.flight().is_empty() { b"" } else { m.reg() });
    }
    let mut chip = Buf::<40>::new();
    let mut kind = Buf::<32>::new();
    let meaning = if m.is_data() && data_text(&m, text, &mut kind) { kind.as_bytes() } else { lab.meaning.as_bytes() };
    let _ = uwrite!(chip, "{} \u{b7} {}", Txt(&label_text(m.label)), Txt(meaning));
    if app.dirty(R_TOP, Mix::new().h(&title).h(&who).h(&chip).get()) {
        // (on the short screen the left column's: the text has the right one, from TX)
        const HW: i32 = if w::SHORT { TX - 6 } else { W };
        ferrite_ui::canvas::banded(lcd, 0, 20 + w::TOP_DY, HW, 70, BG, |lcd| {
            lcd.text4(8, 42 + w::TOP_DY, title, &TITLE, if m.crc_ok() { TEXT } else { RED }, BG);
            lcd.text4(8, 61 + w::TOP_DY, w::fit(who.as_bytes(), &BODY, HW - 16), &BODY, SUB, BG);
            lcd.fill(0, 88 + w::TOP_DY, HW, 1, LINE);
        });
        // a meaning too long beside its label's code has the chip alone ("To the cockpit"), or its first whole words
        let fit = if text4_width(chip.as_bytes(), &BODY_B) <= HW - 30 { chip.as_bytes() } else { w::fit_name(meaning, &BODY_B, HW - 30) };
        crate::screens::parts::path_chip(lcd, 8, 67 + w::TOP_DY, fit, BG);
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
                b.set(f.as_bytes()); // (its unit was alone on the next line)
            }
            None if s.rest.is_empty() => b.set(b"-"),
            // its first line, on one line of the row
            None => b.push(w::fit(s.rest.split(|&c| c < b' ').next().unwrap_or_default(), &BODY, W - 8 - w::KV_DETAIL.vx as i32)),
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
    if w::SHORT {
        return short_detail(this, app, lcd, &rows, text);
    }
    // the text, wrapped, from the line scrolled to; its scroll cue first, so the rows never draw another page's
    let ty = 90 + rows.iter().map(|r| w::kv_h(&w::KV_DETAIL, r.1.as_bytes(), 0)).sum::<i32>() + 6;
    let shown = ((w::HINT_Y - 2 - ty) / 17).max(1);
    let total = lines(text, W - 20, &mut |_, _| {});
    let max = (total - shown).clamp(0, 255) as u8;
    if this.line > max {
        app.screen = Screen::Acars(Acars { line: max, ..this });
    }
    app.scroll_cue(lcd, (0, 0), ty, shown * 17, total > shown, this.line.min(max) as u32, shown as u32, total as u32);
    let mut y = 90;
    for (k, (l, v, c)) in rows.iter().enumerate() {
        y = app.kv(lcd, k, y, 0, &w::KV_DETAIL, l, v.as_bytes(), *c, false);
    }
    let skip = this.line.min(max) as i32;
    if app.dirty(R_NOTE, Mix::new().h(&text).h(&ty).h(&skip).get()) {
        ferrite_ui::canvas::banded(lcd, 0, ty - 6, W, w::HINT_Y - ty + 6, BG, |lcd| {
            if text.is_empty() {
                lcd.text4(8, ty + 13, b"No text", &BODY, DIM, BG);
            }
            lines(text, W - 20, &mut |k, s| {
                if (skip..skip + shown).contains(&k) {
                    lcd.text4(8, ty + 13 + (k - skip) * 17, s, &BODY, TEXT, BG);
                }
            });
        });
    }
}

/// The short screen's text column: from x TX to the scroll cue, the status bar to the hint bar.
const TX: i32 = W - 120;

/// The short screen's detail: the heading and the rows in the left column (a value too long for one line on two),
/// the text in the right one, scrolled.
#[inline(always)]
fn short_detail(s: Acars, app: &mut App, lcd: &mut impl Panel, rows: &[(&[u8], Buf<40>, u16); 5], text: &[u8]) {
    const TW: i32 = W - 10 - TX;
    const VX: i32 = 84; // (past the longest label, "Airline" or "Message": 70 px at 16 px)
    const VW: i32 = TX - 8 - VX;
    const TY: i32 = w::SBAR_H + 2;
    let shown = (w::HINT_Y - 2 - TY) / 17;
    let total = lines(text, TW, &mut |_, _| {});
    let max = (total - shown).clamp(0, 255) as u8;
    if s.line > max {
        app.screen = Screen::Acars(Acars { line: max, ..s });
    }
    app.scroll_cue(lcd, (0, 0), TY, shown * 17, total > shown, s.line.min(max) as u32, shown as u32, total as u32);
    let mut y = 90 + w::TOP_DY; // under the header's line
    // what is wrong with it first: under the other rows a bad CRC was off the page
    let bad = rows[4].2 != TEXT;
    for k in [4, 0, 1, 2, 3, 4].into_iter().skip(!bad as usize).take(5) {
        let (l, v, c) = &rows[k];
        let n = crate::screens::parts::lines(v.as_bytes(), &BODY, VW, 3);
        let h = 1 + 16 * n.max(1);
        if y + h > w::HINT_Y {
            break; // (the rows that fit above the hint bar; the readback has them all)
        }
        if app.dirty(R_ROW + k, Mix::new().h(l).h(&v.as_bytes()).h(c).h(&y).get()) {
            ferrite_ui::canvas::banded(lcd, 0, y, TX - 6, h, BG, |lcd| {
                lcd.text4(8, y + 13, l, &BODY, SUB, BG);
                crate::screens::parts::wrap(lcd, VX, VW, y + 13, 16, 3, v.as_bytes(), &BODY, *c, BG);
            });
        }
        y += h;
    }
    if y < w::HINT_Y && app.dirty(R_HELP, Mix::new().h(&y).get()) {
        lcd.fill(0, y, TX - 6, w::HINT_Y - y, BG);
    }
    let skip = s.line.min(max) as i32;
    if app.dirty(R_NOTE, Mix::new().h(&text).h(&skip).get()) {
        ferrite_ui::canvas::banded(lcd, TX - 6, TY - 2, w::CUE_X - TX + 6, w::HINT_Y - TY + 2, BG, |lcd| {
            lcd.fill(TX - 6, TY - 2, 1, w::HINT_Y - TY + 2, LINE);
            if text.is_empty() {
                lcd.text4(TX, TY + 13, b"No text", &BODY, DIM, BG);
            }
            lines(text, TW, &mut |k, t| {
                if (skip..skip + shown).contains(&k) {
                    // (its own rows: the 16 px line box would cut the line above)
                    let base = TY + 13 + (k - skip) * 17;
                    lcd.text4_rows(TX, base, t, &BODY, TEXT, BG, base - 13, base + 4);
                }
            });
        });
    }
}
