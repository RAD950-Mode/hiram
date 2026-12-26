//! The pin screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::pin::*;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::widgets as w;

/// [`Pin`]'s drawing.
pub(super) fn render(this: Pin, app: &mut App, lcd: &mut impl Panel) {
    let set = this.new_pin();
    let (head, t): (&[u8], &[u8]) = match this.purpose {
        AGAIN.. => (b"New PIN again", b"The same digits once more."),
        SET.. => (b"New PIN", b"4 to 6 digits."),
        CHANGE | OFF => (b"Current PIN", b"The PIN set on this radio."),
        _ => (b"Enter PIN", b"This radio has a PIN."),
    };
    // landscape at power on: the PIN at the left, the owner card beside it
    let (cx, half) = if const { W > H } && this.blocks() { (LAND_CX, LAND_CX - 6) } else { (W / 2, W / 2 - 10) };
    // (the RM-08's 16 px at power on: the heading alone, the owner card beside it has the room)
    let t = if LARGE && const { W > H } && this.blocks() && w::fit(t, &BODY, 2 * half).len() < t.len() { b"" } else { t };
    if app.dirty(R_TOP, Mix::new().h(&head).get()) {
        w::field(lcd, cx - half, 2 * half, 40, 66, 60, head, const { &w::st(&TITLE, TEXT, BG, Align::Center) });
        w::field(lcd, cx - half, 2 * half, 70, 88, 84, t, const { &w::st(&BODY, SUB, BG, Align::Center) });
    }
    // Six boxes: a dot per digit typed (PIN-2), the digit itself when setting.
    let n = this.n;
    if app.dirty(R_ROW, Mix::new().h(&n).h(&this.value()).h(&set).get()) {
        let mut digits = [0u8; 6];
        for (i, d) in digits.iter_mut().enumerate().take(n as usize) {
            *d = b'0' + this.digit(i);
        }
        for i in 0..MAX as i32 {
            let (bx, filled) = (cx - 84 + 29 * i, i < n as i32);
            ferrite_ui::canvas::banded(lcd, bx, 110, 24, 32, BG, |lcd| {
                lcd.frame_r(bx, 110, 24, 32, 2, if i == n as i32 { BLUE } else { LINE });
                if filled && set {
                    lcd.text4_aligned(bx + 12, 132, Align::Center, &digits[i as usize..i as usize + 1], &TITLE, TEXT, BG);
                } else if filled {
                    lcd.fill_r(bx + 8, 122, 8, 8, 4, TEXT);
                }
            });
        }
    }
    let (line, amber) = this.note(app);
    let c = if amber { AMBER } else { SUB };
    if app.dirty(R_NOTE, Mix::new().h(&line).h(&c).get()) {
        w::field(lcd, cx - half, 2 * half, 156, 174, 170, line.as_bytes(), &w::st(&BODY, c, BG, Align::Center));
    }
    // No "forgot it" hint on the screen (Alex, Oct 15, 2026): the way out (hold MENU at power on, PIN-6) is in the
    // manual only.
    if this.blocks() && app.dirty(R_HELP, Mix::new().h(&app.set.owner).h(&app.set.email_more).h(&app.set.callsign).get()) {
        if const { W > H } {
            return owner_lines_land(app, lcd);
        }
        owner_lines(app, lcd);
    }
}

/// PIN-2.1: at power on, the owner card (SETUP-11) under the boxes, so a found radio says whose it is: the
/// callsign, name, phone and e-mail that are set. Nothing when the card is empty (the callsign alone isn't a card).
#[inline(never)]
fn owner_lines(app: &App, lcd: &mut impl Panel) {
    let s = &app.set;
    lcd.fill(0, 184, W, w::HINT_Y - 184, BG);
    if s.owner.iter().all(|t| t.is_empty()) {
        return;
    }
    lcd.fill(10, 186, W - 20, 1, LINE);
    // SETUP-11 (ferrite#378): an e-mail too long for one line takes two; the block moves up 4 px for it.
    let email = s.owner_line(2);
    let (e1, e2) = w::two_lines(email.as_bytes(), &BODY_B, W - 20);
    let up = if e2.is_empty() { 0 } else { 4 };
    lcd.text4_aligned(W / 2, 206 - up / 2, Align::Center, b"IF FOUND, PLEASE CONTACT", &BODY, SUB, BG);
    // PIN-2.1: the name first and larger (what a finder reads), then the callsign, phone and e-mail.
    let mut y = 228 - up;
    for (k, line) in [s.owner[0].as_bytes(), s.callsign.as_bytes(), s.owner[1].as_bytes(), e1, e2].into_iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let (f, step) = if k == 0 { (&TITLE, 21) } else { (&BODY_B, 17) };
        if w::SHORT && y + 4 > w::HINT_Y {
            break; // a short screen: the lines that would run into the hint bar are left out
        }
        lcd.text4_aligned(W / 2, y, Align::Center, w::fit(line, f, W - 20), f, TEXT, BG);
        y += step;
    }
}

/// [`owner_lines`] on a landscape screen: in a column right of the PIN, the heading on two lines.
#[inline(always)]
fn owner_lines_land(app: &App, lcd: &mut impl Panel) {
    const X: i32 = 2 * LAND_CX + 2;
    const CW: i32 = W - 8 - X;
    let s = &app.set;
    lcd.fill(X - 4, 24, W - X + 4, w::HINT_Y - 24, BG);
    if s.owner.iter().all(|t| t.is_empty()) {
        return;
    }
    lcd.fill(X - 4, 30, 1, 150 + 20 * LARGE as i32, LINE);
    // (the RM-08's 16 px: the lines 19 apart)
    // (each line in its own rows: the 16 px line box would cut the descenders above it; "PLEASE CONTACT" is wider than
    // the column in it, so three lines)
    let mut put = |base: i32, s: &[u8], f: &'static ferrite_ui::font4::Font4, c: u16| {
        w::field(lcd, X, CW, base - INK_UP, base + INK_DOWN, base, s, &w::st(f, c, BG, Align::Center));
    };
    // SETUP-11 (ferrite#378): a phone number or an e-mail too long for the column goes on over more lines (at a
    // space or the e-mail's @ where it can), never cut; the name ends at a word
    let email = s.owner_line(2);
    let mut lines = [b"".as_slice(); 9];
    let mut n = 0;
    for (k, t) in [s.owner[0].as_bytes(), s.callsign.as_bytes(), s.owner[1].as_bytes(), email.as_bytes()].into_iter().enumerate() {
        let mut rest = if k == 0 { w::fit_name(t, &BODY_B, CW) } else { t };
        while !rest.is_empty() && n < lines.len() {
            let end = w::start_of(rest, &BODY_B, CW).len().max(1);
            let at = if end == rest.len() {
                end
            } else if let Some(i) = rest[..=end].iter().position(|&c| c == b'@').filter(|&i| i > 0) {
                i
            } else {
                rest[..=end].iter().rposition(|&c| c == b' ').filter(|&i| i > 0).map_or(end, |i| i + 1)
            };
            let (l, r) = rest.split_at(at);
            (lines[n], rest) = (l, r);
            n += 1;
        }
    }
    // six lines or more stand closer; from seven the heading takes one line
    let (mut y, step) = if n > 6 {
        put(50, b"IF FOUND:", &BODY, SUB);
        (70, 17)
    } else {
        put(50, b"IF FOUND,", &BODY, SUB);
        put(69, b"PLEASE", &BODY, SUB);
        put(88, b"CONTACT", &BODY, SUB);
        (114, if n > 5 { 17 } else { 20 })
    };
    for l in &lines[..n] {
        put(y, l.strip_suffix(b" ").unwrap_or(l), &BODY_B, TEXT);
        y += step;
    }
}

/// Landscape: the PIN's column centre (at power on, beside the owner card).
const LAND_CX: i32 = 90;
