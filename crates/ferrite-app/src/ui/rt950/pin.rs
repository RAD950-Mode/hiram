//! The pin screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::pin::*;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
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
        w::field(lcd, 10, 220, 40, 66, 60, head, const { &w::st(&UI_15B, TEXT, BG, Align::Center) });
        w::field(lcd, 10, 220, 70, 88, 84, t, const { &w::st(&UI_12, SUB, BG, Align::Center) });
    }
    // Six boxes: a dot per digit typed (PIN-2), the digit itself when setting.
    let n = this.n;
    if app.dirty(R_ROW, Mix::new().h(&n).h(&this.value()).h(&set).get()) {
        let mut digits = [0u8; 6];
        for (i, d) in digits.iter_mut().enumerate().take(n as usize) {
            *d = b'0' + this.digit(i);
        }
        for i in 0..MAX as i32 {
            let (bx, filled) = (36 + 29 * i, i < n as i32);
            ferrite_ui::canvas::banded(lcd, bx, 110, 24, 32, BG, move |lcd| {
                lcd.frame_r(bx, 110, 24, 32, 2, if i == n as i32 { BLUE } else { LINE });
                if filled && set {
                    lcd.text4_aligned(bx + 12, 132, Align::Center, &digits[i as usize..i as usize + 1], &UI_15B, TEXT, BG);
                } else if filled {
                    lcd.fill_r(bx + 8, 122, 8, 8, 4, TEXT);
                }
            });
        }
    }
    let (line, amber) = this.note(app);
    let c = if amber { AMBER } else { SUB };
    if app.dirty(R_NOTE, Mix::new().h(&line).h(&c).get()) {
        w::field(lcd, 10, 220, 156, 174, 170, line.as_bytes(), &w::st(&UI_12, c, BG, Align::Center));
    }
    // No "forgot it" hint on the screen (Alex, Oct 15, 2026): the way out (hold MENU at power on, PIN-6) is in the
    // manual only.
    if this.blocks() && app.dirty(R_HELP, Mix::new().h(&app.set.owner).h(&app.set.email_more).h(&app.set.callsign).get()) {
        owner_lines(app, lcd);
    }
}

/// PIN-2.1: at power on, the owner card (SETUP-11) under the boxes, so a found radio says whose it is: the
/// callsign, name, phone and e-mail that are set. Nothing when the card is empty (the callsign alone isn't a card).
#[inline(never)]
fn owner_lines(app: &App, lcd: &mut impl Panel) {
    let s = &app.set;
    lcd.fill(0, 184, 240, w::HINT_Y - 184, BG);
    if s.owner.iter().all(|t| t.is_empty()) {
        return;
    }
    lcd.fill(10, 186, 220, 1, LINE);
    // SETUP-11 (ferrite#378): an e-mail too long for one line takes two; the block moves up 4 px for it.
    let email = s.owner_line(2);
    let (e1, e2) = w::two_lines(email.as_bytes(), &UI_12B, 220);
    let up = if e2.is_empty() { 0 } else { 4 };
    lcd.text4_aligned(120, 206 - up / 2, Align::Center, b"IF FOUND, PLEASE CONTACT", &UI_12, SUB, BG);
    // PIN-2.1: the name first and larger (what a finder reads), then the callsign, phone and e-mail.
    let mut y = 228 - up;
    for (k, line) in [s.owner[0].as_bytes(), s.callsign.as_bytes(), s.owner[1].as_bytes(), e1, e2].into_iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let (f, step) = if k == 0 { (&UI_15B, 21) } else { (&UI_12B, 17) };
        lcd.text4_aligned(120, y, Align::Center, w::fit(line, f, 220), f, TEXT, BG);
        y += step;
    }
}
