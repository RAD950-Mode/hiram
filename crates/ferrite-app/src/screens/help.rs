//! Help, inside About (MENU 0 9 8; manual chapter 36, HELP-1 to HELP-6): the manual's QR code, the key card and the LEDs as
//! pages, reached with ◀▶ like the self-test. Read only, rarely opened: the text lives in slow flash.

use super::shared::*;
use crate::App;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::widgets as w;

/// A key and what it does; a row with an empty key is a section heading.
pub(crate) type Row = (&'static str, &'static str);

/// A table's rows: "key|action" items, each ended by a NUL (one string, not a table of slice pairs).
pub(crate) fn rows_of(t: &'static str) -> impl Iterator<Item = Row> + Clone {
    ferrite_core::strtab::items(t).map(|r| ferrite_core::strtab::cut(r, "|").unwrap_or(("", r)))
}

const ROW_H: i32 = 18;

/// HELP-3: home's keys (Appendix B, the key card), one line each.
pub(crate) const HOME_KEYS: &str = concat!(
    "Knob \x18\x19|Tune or step channels\0",
    "\x1b\x1a|Band, or zone\0",
    "0-9|Type freq or channel\0",
    "*|Mute slot; point\0",
    "ABC|Next slot, A-B-C\0", // the SLOT key, named as it is marked
    "Hold ABC|Edit the slot\0",
    "V/M|VFO or channel\0",
    "Hold V/M|Zones\0",
    "MENU|Quick settings\0",
    "Hold MENU|More settings\0",
    "MENU 0|Menu by number\0",
    "#|Help; pause watch\0", // HOME-10 (decision 376): Status is MENU 0 0
    "Hold #|Key lock\0",
    "Hold *|Quick menu\0",
    "Hold BACK|Home, from anywhere\0",
);

/// HELP-3: the side keys and PTTs.
pub(crate) const SIDE_KEYS: &str = concat!(
    "|SIDE1 (PF1)\0",
    "Tap|Monitor on or off\0",
    "Hold|Monitor while held\0",
    "+ Knob \x18\x19|Squelch\0",
    "+ \x1b\x1a|Clarifier\0",
    "|SIDE2 (PF2)\0",
    "Tap|Scan start or stop\0",
    "Hold|Frequency counter\0",
    "+ Knob \x18\x19|1 MHz or 10 channels\0",
    "|PTT\0",
    "PTT A|Transmit, active slot\0",
    "PTT B|Transmit on slot B\0",
    "PTT+SIDE2|Tone burst\0",
);

/// HELP-5: the menu numbers most often wanted (MENU, then the digits).
pub(crate) const MENU_NOS: &str = concat!(
    "0 0|Status page\0",
    "0 2 1|Channels\0",
    "0 2 3|Zones\0",
    "0 2 6|FM broadcast\0",
    "0 3 1 6|Band scope\0",
    "0 3 2|Frequency counter\0",
    "0 3 3|HF mode\0",
    "0 3 5|Tone search\0",
    "0 4 1|Event log\0",
    "0 5 1|APRS heard\0",
    "0 5 2|Messages\0",
    "0 7 2|Home layout\0",
    "0 9 2 1|Bluetooth\0",
    "0 9 7 1|Run setup again\0",
);

/// HELP-6: what the LEDs say (DISP-17, DISP-21, DISP-30, SAFE-8.1), the colour or pattern in the key column.
pub(crate) const LEDS: &str = concat!(
    "|Steady\0",
    "Red|Transmitting\0",
    "Green|Receiving\0",
    "Red, idle|Fault: off, then on\0",
    "|Flashing\0",
    "Green|Fast: back to stock\0",
    "R, G, R|Unread, every 2 s\0",
    "|Screen dark: battery, every 5 s\0",
    "Green|Over 80 %\0",
    "Yellow|31 to 80 %\0",
    "Red|30 % or less\0",
    "|MENU 0 7 6 sets them\0",
);

/// HELP-4: the holds page's rows: closer than the others' so its 17 lines fit above the hint bar.
const HOLD_ROW_H: i32 = 16;

/// HELP-4: the ten hold digits, from the table the shortcut list (MENU 0 9 1 3) runs.
const DIGITS: &str = "0123456789";

/// HELP-4: how many rows [`HOLD_KEYS`] has.
pub(crate) const HOLD_N: usize = 6;

/// HELP-4: the holds that aren't digit shortcuts, before the ten (EDIT-1, KEY-26, MENU-2, KEY-5, HOME-17,
/// KEY-13; decision 376: the key holds first, as # opens this page first).
pub(crate) const HOLD_KEYS: &str = concat!(
    "ABC|Edit the slot\0",
    "V/M|Zones\0",
    "MENU|More settings\0",
    "BACK|Home, from anywhere\0",
    "*|Quick menu\0",
    "#|Key lock\0",
);

// The drawing, one file per UI (ui/UI-LAYERS.md). Its contract: `rows(lcd, head, rows, h)` (a page of key |
// action rows), `manual(lcd)` (the QR code and address), and for tests `QR_AT` and the action column
// (`ACTION_X`, `ACTION_W`).
super::layout!("help");
#[cfg(test)]
pub(crate) use layout::{ACTION_W, ACTION_X, QR_AT};
#[cfg(test)]
pub(crate) use layout::{key_w, text_w};

/// Which help page, drawn once per visit (the page is static).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Help {
    Manual,
    HomeKeys,
    SideKeys,
    Digits,
    MenuNos,
    Leds,
}

crate::screens::shared::mix_enum!(Help);

/// Whether this UI's cards take pages (Ferrite XL's 16 px card: [`render_part`], [`parts`]).
pub(crate) const SPLIT: bool = layout::SPLIT;

/// A help page's rows as one list for a UI whose cards take pages: its heading, the rows, how many.
fn table(h: Help) -> (&'static str, [Row; 17], usize) {
    let mut all: [Row; 17] = [("", ""); 17];
    let mut n = 0;
    let mut put = |r: Row| {
        if let Some(x) = all.get_mut(n) {
            *x = r;
            n += 1;
        }
    };
    let head = match h {
        Help::Manual => "",
        Help::HomeKeys => {
            rows_of(CARD_HOME).for_each(&mut put);
            ""
        }
        Help::SideKeys => {
            rows_of(CARD_SIDE).for_each(&mut put);
            ""
        }
        Help::Digits => {
            put(("", "Long press (hold)"));
            rows_of(CARD_HOLDS).for_each(&mut put);
            for d in 0..10 {
                put((DIGITS.get(d..d + 1).unwrap_or(""), super::shortcut::SHORTCUTS[d]));
            }
            ""
        }
        Help::MenuNos => {
            rows_of(MENU_NOS).for_each(&mut put);
            "MENU, then the number"
        }
        Help::Leds => {
            rows_of(LEDS).for_each(&mut put);
            ""
        }
    };
    (head, all, n)
}

/// How many pages help page `h` takes (1 where the cards don't take pages).
pub(crate) fn parts(h: Help) -> u8 {
    if !SPLIT || h == Help::Manual {
        return 1;
    }
    let (head, all, n) = table(h);
    layout::parts(head.as_bytes(), &all[..n])
}

/// Page `part` of help page `h`, where the cards take pages.
pub(crate) fn render_part(app: &mut App, lcd: &mut impl Panel, h: Help, part: u8) {
    if !app.dirty(R_TOP, Mix::new().h(&h).h(&part).get()) {
        return;
    }
    lcd.fill(0, w::SBAR_H + 1, W, w::HINT_Y - w::SBAR_H - 1, BG);
    if h == Help::Manual {
        return layout::manual(lcd);
    }
    let (head, all, n) = table(h);
    layout::rows_part(lcd, head.as_bytes(), &all[..n], part);
}

pub(crate) fn render(app: &mut App, lcd: &mut impl Panel, h: Help) {
    if SPLIT {
        return render_part(app, lcd, h, app.help_part);
    }
    if !app.dirty(R_TOP, Mix::new().h(&h).get()) {
        return;
    }
    lcd.fill(0, w::SBAR_H + 1, W, w::HINT_Y - w::SBAR_H - 1, BG); // (21 on the RT-950)
    match h {
        Help::Manual => layout::manual(lcd),
        Help::HomeKeys => layout::rows(lcd, b"", rows_of(CARD_HOME), ROW_H),
        Help::SideKeys => layout::rows(lcd, b"", rows_of(CARD_SIDE), ROW_H),
        Help::Digits => {
            // a plain array: core's iterator adapters (a zip) would land in fast flash; the heading a row of its own
            const N: usize = 1 + HOLD_N + 10;
            let mut all: [Row; N] = [("", ""); N];
            all[0] = ("", "Shortcuts - long press (hold)");
            for (i, k) in rows_of(CARD_HOLDS).enumerate() {
                if let Some(r) = all.get_mut(1 + i) {
                    *r = k;
                }
            }
            for (d, r) in all[1 + HOLD_N..].iter_mut().enumerate() {
                *r = (DIGITS.get(d..d + 1).unwrap_or(""), super::shortcut::SHORTCUTS[d]);
            }
            layout::rows(lcd, b"", all.iter().copied(), HOLD_ROW_H)
        }
        Help::MenuNos => layout::rows(lcd, "MENU, then the number".as_bytes(), rows_of(MENU_NOS), ROW_H),
        Help::Leds => layout::rows(lcd, b"", rows_of(LEDS), ROW_H),
    }
}

/// The RM-08's key card (HELP-3, HELP-4; its keys: UI-RULES.md rule 1), drawn in two columns: home's taps, then
/// its holds (BAND for ◀▶; the mic's A/B, V/M and EXIT, the knob's push). Menu numbers have their own page.
const RM08_HOME_KEYS: &str = concat!(
    "Knob \x18\x19|Tune or step\0",
    "BAND|Band, or zone\0",
    "0-9|Freq or channel\0",
    "*|Mute; point\0",
    "A/B|Next slot\0",
    "V/M|VFO or channel\0",
    "MENU|Quick settings\0",
    "#|This help\0",
    "|Hold\0",
    "A/B|Edit the slot\0",
    "V/M|Zones\0",
    "Push|More settings\0",
    "#|Key lock\0",
    "*|Quick menu\0",
    "mic EXIT|Home\0",
);

/// The RM-08's keys in place of the side keys: the mic's P1 (the front panel's "-" taps as it does), P2 and PTT.
const RM08_SIDE_KEYS: &str = concat!(
    "|P1 on the mic\0",
    "Tap|Monitor on/off\0",
    "Hold|Open while held\0",
    "+ Knob|Squelch\0",
    "|- on the front\0",
    "Tap|Monitor on/off\0",
    "Hold|GPS position\0",
    "|P2 on the mic\0",
    "Tap|Scan on or off\0",
    "Hold|Freq counter\0",
    "+ Knob|1 MHz, 10 ch\0",
    "|PTT\0",
    "+ P2|Tone burst\0",
);

/// The RM-08's key holds: the mic's A/B, V/M and EXIT, the knob's push (the front panel's MENU and EXIT keep the
/// holds printed on them).
const RM08_HOLD_KEYS: &str = concat!(
    "A/B|Edit the slot\0",
    "V/M|Zones\0",
    "Push|More settings\0",
    "mic EXIT|Home\0",
    "*|Quick menu\0",
    "#|Key lock\0",
);

/// This radio's key card.
pub(crate) const CARD_HOME: &str = by_radio!(HOME_KEYS, rm08 = RM08_HOME_KEYS);
pub(crate) const CARD_SIDE: &str = by_radio!(SIDE_KEYS, rm08 = RM08_SIDE_KEYS);
pub(crate) const CARD_HOLDS: &str = by_radio!(HOLD_KEYS, rm08 = RM08_HOLD_KEYS);

