//! The text screen's drawing in Ferrite XL (`ui-rt950xl`): the RM-08's, in its 16 px text (the screen's own size from
//! `ferrite_ui::panel`), adjusted where the portrait screen needs it.

use crate::screens::text::*;
use crate::screens::forms::{field_box, keypad, para};
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Text`]'s drawing.
pub(super) fn render(this: Text, app: &mut App, lcd: &mut impl Panel) {
    let t = app.text;
    if app.dirty(R_TOP, Mix::new().h(&this.to).h(&t).h(&this.mode).h(&this.tail).get()) {
        w::field(lcd, 8, W - 16, 23, 43, 39, this.to.label().as_bytes(), const { &w::st(&BODY_B, TEXT, BG, Align::Left) });
        {
            let _cursor = w::overlap_ok(); // it may touch the letters it stands between
            field_box(lcd, 8, 44, W - 16, 30, b"", t.as_bytes(), true, this.tail == 0);
            if this.tail > 0 {
                // TEXT-12: the cursor inside the text, where field_box draws it (8 px in, baseline 64)
                let k = t.len() - (this.tail as usize).min(t.len());
                let x = 16 + text4_width(&t.as_bytes()[..k], &BODY_B);
                lcd.fill(x - 1, 64 - 12, 2, 15, TEXT); // between the letters: the next one starts at x + 1
            }
        }
        let mut c = Buf::<16>::new();
        let _ = uwrite!(c, "{}/{}", t.len(), this.to.max());
        w::field(lcd, 8, 100, 76, 98, 94, c.as_bytes(), const { &w::st(&BODY, SUB, BG, Align::Left) });
        ferrite_ui::canvas::banded(lcd, W - 132, 78, 132, w::TAG_H + 1, BG, |lcd| {
            w::tag(lcd, W - 8, 78, MODES[this.mode as usize % 4].as_bytes(), BLUE, BG);
        });
    }
    if app.dirty(R_HELP, Mix::new().h(&this.mode).h(&this.to).get()) {
        let m = this.keys();
        let (star, hash_): (&[u8], &[u8]) = if this.to.kind() == Kind::Digits {
            (b"", b"")
        } else if this.to.callsign() {
            // KEY-12: * (marked _) the space or a path's comma, # (marked ^) the letters' mode.
            (
                match this.to.kind() {
                    Kind::Path => b"comma",
                    Kind::Pattern => b"any",
                    _ => b"",
                },
                if this.mode == 0 { b"123" } else { b"ABC" },
            )
        } else {
            (b"space", MODES[this.next_mode() as usize].as_bytes())
        };
        keypad(lcd, if const { W > H } { 100 } else { 104 }, |d| legend(m, d), star, hash_);
        let tip = if this.to == TextFor::Clock {
            txt!("Year, month, day, hour, minute: 202610081430. Local time.", rm08 = "Local year, month, day, hour, minute: 202610081430.")
        } else if this.to == TextFor::Capcode {
            txt!("The capcode's digits. Empty keeps every capcode.")
        } else if this.to == TextFor::ReplyTo {
            txt!("* alone: everyone. VE7*: every call starting VE7. Else one callsign-SSID.", rm08 = "* is everyone; VE7* every VE7 call; or one callsign-SSID.")
        } else if this.to == TextFor::AprsPath {
            txt!("Like WIDE1-1,WIDE2-1: up to 2 entries, * between.")
        } else if this.to.callsign() {
            txt!("Tap a key again for its next letter. Capitals only.")
        } else {
            txt!("Tap a key again for its next letter; # changes case, * is a space.", rm08 = "Tap again for the next letter; # changes case, * is a space.")
        };
        // under the pad: its three rows on a landscape screen, four on the RT-950
        const TIP_Y: i32 = if const { W > H } { 178 } else { 206 };
        para(lcd, 8, TIP_Y, W - 16, ((w::HINT_Y - TIP_Y) / BODY_STEP).clamp(0, 4), BODY_STEP, crate::text::load(tip).as_bytes(), &BODY, SUB, BG);
    }
}
