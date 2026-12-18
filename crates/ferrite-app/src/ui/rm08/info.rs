//! The info screen's drawing on the RM-08 (`ui-rm08`), and Ferrite XL's until it has its own (build.rs, FALLBACK).

use crate::screens::info::*;
use ferrite_ui::fonts::*;
use crate::screens::help::{self, Help};
use crate::screens::table::Table;
use crate::screens::{Cx, Hints};
use crate::chan::ChannelStore;
use crate::hints;
use crate::App;
use ferrite_ui::panel::{Panel, H, W};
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
        return help::render(app, lcd, h);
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
                w::progress(lcd, W / 2 - 60, (w::HINT_Y - 12).min(240), 120, 4, pct, BLUE);
            }
        } else if app.dirty(R_NOTE, 1) {
            lcd.fill(W / 2 - 60, (w::HINT_Y - 12).min(240), 120, 4, BG); // the writes stopped: no bar left behind
        }
        return;
    }
    if const { W > H } {
        // landscape: the rows in a column at the left, on two lines where a value needs it; the note beside
        // System's note is the long one: its short values give it more room
        return land_page(app, lcd, this.page, &d, cx);
    }
    app.table(lcd, &Table { rows: d.rows, go: &[], y: 22 + w::TOP_DY as i16, h: 20, style: w::KV_STATUS }, cx.live, cx.dev, &(), None);
    if !matches!(d.note, Note::None) && app.dirty(R_HELP, Mix::new().h(&this.page).get()) {
        let y = 30 + 20 * d.rows.len() as i32;
        let h = (w::HINT_Y - 8 - y).min(110);
        let note = note_text(this.page, d.note);
        // a short screen may have no room for the note under the rows
        if !w::SHORT || h > 0 {
            ferrite_ui::canvas::banded(lcd, 0, y - 6, W, w::HINT_Y - y + 6, BG, |lcd| {
                lcd.fill_r(8, y, W - 16, h, 2, SURFACE);
                w::wrap(lcd, 16, W - 32, y + 3, y + h - 3, y + 16, 15, note.as_bytes(), &BODY, TEXT, SURFACE);
            });
        }
    }
}

pub(crate) fn def(p: Page) -> PageDef {
    match p {
        Page::About => PageDef {
            title: "About",
            rows: if LARGE { &ABOUT_LARGE } else { &ABOUT },
            // SELF-10: the licence and the copyright holder, with the update hint.
            // (the RM-08 updates over USB, with its own bootloader)
            note: Note::Fixed(by_radio!(
                "Copyright 2026 Alex Harvey. Free for any noncommercial use: PolyForm Noncommercial 1.0.0. To update, hold PF1 + PF2 while switching on.",
                // (three lines of the RM-08's 16 px text: the licence and its holder; how to update is in the manual)
                rm08 = "Copyright 2026 Alex Harvey. Free for any noncommercial use: PolyForm Noncommercial 1.0.0."
            )),
            hints: hints!(LR "System", "BACK" "Back"), // HELP-1: the page ▶ goes to
        },
        Page::System => PageDef {
            title: "System",
            rows: &SYSTEM,
            note: Note::Txt(txt!("Live: CPU is the share of the last 10 s the MCU was awake; RAM is the statics and the stack's peak since power-on; Clock is the MCU's speed now and its switches.")),
            hints: hints!(LR "Manual", "BACK" "Back"),
        },
        Page::Checks => PageDef {
            title: "Self-test",
            rows: &CHECKS,
            note: Note::Txt(txt!("A failed check never stops receive. Transmit needs the MCU and calibration checks to pass.")),
            hints: hints!(LR "About", "BACK" "Back"),
        },
        // The hint bar names the page ▶ goes to.
        Page::Help(h) => {
            // HOME-10: # names the help page it goes to; ◀▶ still go round About's pages
            let (title, hints) = match h {
                Help::Digits => ("Holds", hints!("#" "Home keys", "BACK" "Back")),
                Help::HomeKeys => ("Home keys", by_radio!(hints!("#" "Side keys", "BACK" "Back"), rm08 = hints!("#" "Mic keys", "BACK" "Back"))),
                Help::SideKeys => (SIDE_KEYS_TITLE, hints!("#" "Menu numbers", "BACK" "Back")),
                Help::MenuNos => ("Menu numbers", by_radio!(hints!("#" "LEDs", "BACK" "Back"), rm08 = hints!("#" "Manual", "BACK" "Back"))),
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

/// About on the RM-08 (16 px text, five rows above the licence): what matters first, the version, whether it
/// transmits, the self-test and calibration, the ID; the parts' rows (MCU, SPI flash, SI4732, SSB patch) after them,
/// left out for room (the Self-test page has them).
const ABOUT_LARGE: [InfoRow; 9] = [ABOUT[0], ABOUT[5], ABOUT[6], ABOUT[4], ABOUT[2], ABOUT[1], ABOUT[3], ABOUT[7], ABOUT[8]];

/// The RM-08's page (16 px text): the rows across the screen, 22 px each (42 on two lines), and the note under them,
/// up to four lines kept for it; rows the page has no room for are left out from the last (About's MCU, SPI flash, SI4732 and SSB
/// patch: the Self-test page shows them), and a note longer than the room left ends at its
/// last whole line.
#[inline(always)]
fn land_page(app: &mut App, lcd: &mut impl Panel, page: Page, d: &PageDef, cx: &Cx<impl ChannelStore>) {
    use crate::screens::land::{BOTTOM, TOP};
    let note = note_text(page, d.note);
    // About keeps its licence whole (SELF-10) and leaves rows out for it; the other pages keep their rows (a
    // self-test's checks) and give the note what is left
    let lines = crate::screens::land::word_lines(note.as_bytes(), &BODY, W - 16).unwrap_or(4).min(4);
    let rows_h = d.rows.len() as i32 * 22;
    let lines = if page == Page::About { lines } else { lines.min(((BOTTOM - TOP - rows_h - 12) / BODY_STEP).max(0)) };
    let reserve = if lines == 0 { 0 } else { lines * BODY_STEP + 10 };
    let t = Table { rows: d.rows, go: &[], y: TOP as i16, h: 22, style: w::KV_STATUS };
    let end = app.table_upto(lcd, &t, cx.live, cx.dev, &(), 2, W - 4, 42, BOTTOM - reserve);
    if !note.as_bytes().is_empty() && app.dirty(R_HELP, Mix::new().h(&page).h(&end).get()) {
        let y = end + 2;
        lcd.fill(0, end, W, y - end, BG);
        crate::screens::land::note_in(lcd, 2, W - 4, y, note.as_bytes());
    }
}

/// The second key card's name: the RT-950's side keys; the RM-08's are on its mic (P1, P2, PTT, APRS).
const SIDE_KEYS_TITLE: &str = by_radio!("Side keys", rm08 = "Mic keys");
