//! The info screen's drawing in Ferrite XL (`ui-rt950xl`): About's pages in the 16 px text. A row whose value doesn't
//! fit beside its label takes the lines under it; the note keeps its room under the rows (About's licence whole,
//! SELF-10), and rows past what is left are left out from the last (About's parts: the Self-test page shows them).

use crate::screens::info::*;
use crate::screens::help::{self, Help};
use crate::screens::table::Table;
use crate::screens::{Cx, Hints};
use crate::chan::ChannelStore;
use crate::hints;
use crate::App;
use ferrite_ui::fonts::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// [`Info`]'s drawing.
pub(super) fn render(this: Info, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let d = def(this.page);
    // CAL-20: OK's action; not while the store couldn't check it (accepting needs the store)
    let t = &cx.dev.selftest;
    app.cal_changed = t.cal == ferrite_core::msg::CalState::CrcMismatch && t.cal_fault != ferrite_core::msg::CalFault::Unchecked;
    app.new_page(lcd, Mix::new().h(&this.page).get());
    if let Page::Help(h) = this.page {
        return help::render(app, lcd, h); // (its part: app.help_part)
    }
    let mut b = Buf::<40>::new();
    let busy = app.transferring();
    if let Some((head, text, c)) = message(this.page, cx.dev, busy, &mut b) {
        // UPD-16.2: which part, and whether it is being written or read back (each part's bar runs twice)
        if let (Page::FinishUpdate, true, (i, n @ 1..)) = (this.page, busy, app.update_part) {
            let _ = uwrite!(b, "Part {} of {}: {}", i, n, if app.update_checking { "checking" } else { "writing" });
        }
        app.message(lcd, head.as_bytes(), b.as_bytes(), text.as_bytes(), c);
        if this.page == Page::PowerOff || this.page == Page::FinishUpdate && busy {
            // A bar that moves while writes finish (PWR-17) or the update is written (UPD-16.1).
            let pct = ((app.now / 40) % 100) as u8;
            if app.dirty(R_NOTE, Mix::new().h(&pct).get()) {
                w::progress(lcd, W / 2 - 60, BAR_Y, 120, 4, pct, BLUE);
            }
        } else if app.dirty(R_NOTE, 1) {
            lcd.fill(W / 2 - 60, BAR_Y, 120, 4, BG); // the writes stopped: no bar left behind
        }
        return;
    }
    let note = note_text(this.page, d.note);
    // About keeps its licence whole and leaves rows out for it; the other pages keep their rows and give the note
    // what is left (four lines at most). A changed calibration (CAL-20) needs its Calibration and Transmit rows in
    // sight: the licence then gets four lines too.
    let lines = crate::screens::xl::word_lines(note.as_bytes(), &BODY, W - 32).unwrap_or(4);
    let lines = if this.page == Page::About && !app.cal_changed { lines } else { lines.min(4) };
    let reserve = if matches!(d.note, Note::None) { 0 } else { lines * BODY_STEP + 12 };
    let t = Table { rows: d.rows, go: &[], y: w::SBAR_H as i16 + 1, h: 22, style: w::KV_STATUS };
    let end = app.xl_table(lcd, &t, cx.live, cx.dev, &(), w::HINT_Y - 2 - reserve);
    if !matches!(d.note, Note::None) && app.dirty(R_HELP, Mix::new().h(&this.page).h(&end).get()) {
        let y = end + 4;
        lcd.fill(0, end, W, y - end, BG);
        crate::screens::xl::note_box(lcd, y, w::HINT_Y - 2, note.as_bytes());
    }
}

pub(crate) fn def(p: Page) -> PageDef {
    match p {
        Page::About => PageDef {
            title: "About",
            rows: &ABOUT_XL,
            // SELF-10: the licence and the copyright holder, with the update hint.
            note: Note::Fixed("Copyright 2026 Alex Harvey. PolyForm Noncommercial 1.0.0. Update: PF1 + PF2 at power-on."),
            hints: hints!(LR "System", "BACK" "Back"), // HELP-1: the page ▶ goes to
        },
        Page::System => PageDef {
            title: "System",
            rows: &SYSTEM,
            note: Note::Txt(txt!("CPU: the last 10 s. RAM: the most since power-on. Clock: its speed now, its switches.")),
            hints: hints!(LR "Manual", "BACK" "Back"),
        },
        Page::Checks => PageDef {
            title: "Self-test",
            rows: &CHECKS,
            note: Note::Txt(txt!("A failed check never stops receive. Transmit needs the MCU and calibration checks to pass.")),
            hints: hints!(LR "About", "BACK" "Back"),
        },
        // The hint bar names the page ▶ goes to.
        // The hint bar names the page # goes to (on a card's parts before its last, "More": info.rs's hints)
        Page::Help(h) => {
            // HOME-10: # names the help page it goes to; ◀▶ still go round About's pages
            let (title, hints) = match h {
                Help::Digits => ("Holds", hints!("#" "Home keys", "BACK" "Back")),
                Help::HomeKeys => ("Home keys", hints!("#" "Side keys", "BACK" "Back")),
                Help::SideKeys => ("Side keys", hints!("#" "Menu numbers", "BACK" "Back")),
                Help::MenuNos => ("Menu numbers", hints!("#" "LEDs", "BACK" "Back")),
                Help::Leds => ("LEDs", hints!("#" "Manual", "BACK" "Back")),
                Help::Manual => ("Manual", hints!("#" "Holds", "BACK" "Back")),
            };
            PageDef { title, rows: &NONE, note: Note::None, hints }
        }
        Page::Calibration => PageDef {
            title: "Calibrate",
            rows: &CALIBRATION,
            note: Note::Txt(txt!("Read only: Ferrite never writes the factory calibration. A failed check locks transmit on every band.")),
            hints: BACK_ONLY,
        },
        Page::AdvSquelch => PageDef {
            title: "Squelch",
            rows: &ADV_SQUELCH,
            note: Note::Txt(txt!("Noise open, ceiling, RSSI open, glitch and hysteresis per band come from the calibration. Editing comes later.")),
            hints: BACK_ONLY,
        },
        Page::SsbPatch => PageDef {
            title: "SSB patch",
            rows: &SSB_PATCH,
            note: Note::Txt(txt!("Import it from your own stock firmware with the flasher (--ssb-from) or Ferrite Console. Without it HF mode has AM only.")),
            hints: BACK_ONLY,
        },
        Page::SsbConfirm => PageDef {
            title: "SSB patch",
            rows: &NONE,
            note: Note::None,
            hints: hints!("OK" "Use it", "BACK" "Not now"),
        },
        Page::PowerOff | Page::EmptyBattery => PageDef { title: "Power", rows: &NONE, note: Note::None, hints: Hints::NONE },
        Page::FinishUpdate => PageDef { title: "Update", rows: &NONE, note: Note::None, hints: hints!("BACK" "Use it") },
        Page::Mailbox => PageDef {
            title: "Mailbox",
            rows: &MAILBOX,
            note: Note::Txt(txt!("Callers connect to your callsign-SSID at 1200 baud to leave and read mail. Settings come with the packet station.")),
            hints: BACK_ONLY,
        },
    }
}

/// About in Ferrite XL: what matters first (the version, whether it transmits, the calibration and self-test, the
/// ID), the parts' rows (MCU, SPI flash, SI4732, SSB patch) after them, where the licence leaves room.
const ABOUT_XL: [InfoRow; 9] = [ABOUT[0], ABOUT[5], ABOUT[4], ABOUT[6], ABOUT[2], ABOUT[1], ABOUT[3], ABOUT[7], ABOUT[8]];

/// The moving bar's row: between the message's line and its text, whose last lines reach the hint bar.
const BAR_Y: i32 = 118;
