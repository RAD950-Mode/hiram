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
    lcd.fill(X - 4, 30, 1, 150, LINE);
    // (the RM-08's 16 px: the lines 19 apart)
    lcd.text4_aligned(X + CW / 2, 50 + 4 * LARGE as i32, Align::Center, b"IF FOUND,", &BODY, SUB, BG);
    lcd.text4_aligned(X + CW / 2, 66 + 7 * LARGE as i32, Align::Center, b"PLEASE CONTACT", &BODY, SUB, BG);
    let mut y = 96 + 4 * LARGE as i32;
    // SETUP-11 (ferrite#378): an e-mail too long for the column takes two lines
    let email = s.owner_line(2);
    let (e1, e2) = w::two_lines(email.as_bytes(), &BODY_B, CW);
    for (k, line) in [s.owner[0].as_bytes(), s.callsign.as_bytes(), s.owner[1].as_bytes(), e1, e2].into_iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        if y + 4 > w::HINT_Y {
            break; // what would run into the hint bar is left out
        }
        // (the RM-08's 16 px: the name in the bold role too, 13 characters in the column)
        let (f, step) = if k == 0 && !LARGE { (&TITLE, 24) } else { (&BODY_B, 20) };
        lcd.text4_aligned(X + CW / 2, y, Align::Center, w::fit(line, f, CW), f, TEXT, BG);
        y += step;
    }
}

/// Landscape: the PIN's column centre (at power on, beside the owner card).
const LAND_CX: i32 = 90;
