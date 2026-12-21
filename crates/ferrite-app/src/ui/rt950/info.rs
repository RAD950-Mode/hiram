//! The info screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::info::*;
use crate::screens::help::{self, Help};
use crate::screens::table::Table;
use crate::screens::{Cx, Hints};
use crate::chan::ChannelStore;
use crate::hints;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::panel::Panel;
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
                w::progress(lcd, 60, 240, 120, 4, pct, BLUE);
            }
        } else if app.dirty(R_NOTE, 1) {
            lcd.fill(60, 240, 120, 4, BG); // the writes stopped: no bar left behind
        }
        return;
    }
    app.table(lcd, &Table { rows: d.rows, go: &[], y: 22, h: 20, style: w::KV_STATUS }, cx.live, cx.dev, &(), None);
    if !matches!(d.note, Note::None) && app.dirty(R_HELP, Mix::new().h(&this.page).get()) {
        let y = 30 + 20 * d.rows.len() as i32;
        let h = (292 - y).min(110);
        let note = note_text(this.page, d.note);
        ferrite_ui::canvas::banded(lcd, 0, y - 6, 240, 300 - y + 6, BG, |lcd| {
            lcd.fill_r(8, y, 224, h, 2, SURFACE);
            w::wrap(lcd, 16, 208, y + 3, y + h - 3, y + 16, 15, note.as_bytes(), &UI_12, TEXT, SURFACE);
        });
    }
}

pub(crate) fn def(p: Page) -> PageDef {
    match p {
        Page::About => PageDef {
            #[cfg(not(feature = "flavour-hiram"))]
            title: "About",
            #[cfg(feature = "flavour-hiram")]
            title: "About Hiram",
            rows: &ABOUT,
            #[cfg(not(feature = "flavour-hiram"))]
            // SELF-10: the licence and the copyright holder, with the update hint.
            note: Note::Fixed("Copyright 2026 Alex Harvey. Free for any noncommercial use: PolyForm Noncommercial 1.0.0. To update, hold PF1 + PF2 while switching on."),
            #[cfg(feature = "flavour-hiram")]
            // TRADEMARKS.md & LICENSE.md: unofficial build derived from Ferrite, not supported by FerriteFW.
            note: Note::Fixed("Hiram: unofficial HF/weak-signal build from Ferrite (not supported by FerriteFW). Based on Ferrite (Copyright 2026 Alex Harvey), PolyForm Noncommercial 1.0.0."),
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
