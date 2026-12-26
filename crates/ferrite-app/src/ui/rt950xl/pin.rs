//! The PIN entry's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's page in the 16 px text, a little higher so the
//! owner card under the boxes (PIN-2.1) fits above the taller hint bar; its "IF FOUND" caption stays 12 px.

use crate::screens::pin::*;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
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
    if app.dirty(R_TOP, Mix::new().h(&head).get()) {
        w::field(lcd, 10, W - 20, 34, 62, 56, head, const { &w::st(&TITLE, TEXT, BG, Align::Center) });
        // ("The PIN set on this radio." on two centred lines)
        let (a, b) = crate::screens::xl::two_lines(t, &BODY, W - 20);
        w::field(lcd, 10, W - 20, 62, 82, 79, a, const { &w::st(&BODY, SUB, BG, Align::Center) });
        w::field(lcd, 10, W - 20, 82, 102, 98, b, const { &w::st(&BODY, SUB, BG, Align::Center) });
    }
    // Six boxes: a dot per digit typed (PIN-2), the digit itself when setting.
    let n = this.n;
    if app.dirty(R_ROW, Mix::new().h(&n).h(&this.value()).h(&set).get()) {
        let mut digits = [0u8; 6];
        for (i, d) in digits.iter_mut().enumerate().take(n as usize) {
            *d = b'0' + this.digit(i);
        }
        for i in 0..MAX as i32 {
            let (bx, filled) = (W / 2 - 3 * 34 + 2 + 34 * i, i < n as i32);
            ferrite_ui::canvas::banded(lcd, bx, BOX_Y, 30, 36, BG, |lcd| {
                lcd.frame_r(bx, BOX_Y, 30, 36, 2, if i == n as i32 { BLUE } else { LINE });
                if filled && set {
                    lcd.text4_aligned(bx + 15, BOX_Y + 26, Align::Center, &digits[i as usize..i as usize + 1], &TITLE, TEXT, BG);
                } else if filled {
                    lcd.fill_r(bx + 10, BOX_Y + 13, 10, 10, 5, TEXT);
                }
            });
        }
    }
    let (line, amber) = this.note(app);
    let c = if amber { AMBER } else { SUB };
    if app.dirty(R_NOTE, Mix::new().h(&line).h(&c).get()) {
        w::field(lcd, 10, W - 20, BOX_Y + 40, BOX_Y + 62, BOX_Y + 58, w::fit(line.as_bytes(), &BODY, W - 20), &w::st(&BODY, c, BG, Align::Center));
    }
    // No "forgot it" hint on the screen (Alex, Oct 15, 2026): the way out (hold MENU at power on, PIN-6) is in the
    // manual only.
    if this.blocks() && app.dirty(R_HELP, Mix::new().h(&app.set.owner).h(&app.set.email_more).h(&app.set.callsign).get()) {
        owner_lines(app, lcd);
    }
}

/// The digits' boxes' top.
const BOX_Y: i32 = 106;

/// PIN-2.1: at power on, the owner card (SETUP-11) under the boxes, so a found radio says whose it is: the
/// callsign, name, phone and e-mail that are set. Nothing when the card is empty (the callsign alone isn't a card).
#[inline(never)]
fn owner_lines(app: &App, lcd: &mut impl Panel) {
    let s = &app.set;
    const TOP: i32 = BOX_Y + 64;
    lcd.fill(0, TOP, W, w::HINT_Y - TOP, BG);
    if s.owner.iter().all(|t| t.is_empty()) {
        return;
    }
    lcd.fill(10, TOP + 2, W - 20, 1, LINE);
    // SETUP-11 (ferrite#378): an e-mail too long for one line takes two
    let email = s.owner_line(2);
    let (e1, e2) = w::two_lines(email.as_bytes(), &BODY_B, W - 20);
    lcd.text4_aligned(W / 2, TOP + 18, Align::Center, b"IF FOUND, PLEASE CONTACT", &ICON_LABEL, SUB, BG);
    // PIN-2.1: the name first and larger (what a finder reads), then the callsign, phone and e-mail.
    let mut y = TOP + 39;
    // (the name's line and then 19 px lines: an e-mail on two lines still ends above the hint bar)
    for (k, line) in [s.owner[0].as_bytes(), s.callsign.as_bytes(), s.owner[1].as_bytes(), e1, e2].into_iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let (f, step) = if k == 0 { (&TITLE, 21) } else { (&BODY_B, 19) };
        // (17 rows up: the title's line box would cut the heading's comma)
        w::field(lcd, 10, W - 20, y - 17, y + 4, y, w::fit(line, f, W - 20), &w::st(f, TEXT, BG, Align::Center));
        y += step;
    }
}
