//! Help, inside About (MENU 0 9 8; manual chapter 36, HELP-1 to HELP-6): the manual's QR code, the key card and the LEDs as
//! pages, reached with ◀▶ like the self-test. Read only, rarely opened: the text lives in slow flash.

use super::shared::*;
use crate::App;
use ferrite_ui::assets::*;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::qr::{MANUAL_URL, QR_SIZE};
use ferrite_ui::widgets as w;

/// A key and what it does; a row with an empty key is a section heading.
pub(crate) type Row = (&'static str, &'static str);

/// A table's rows: "key|action" items, each ended by a NUL (one string, not a table of slice pairs).
pub(crate) fn rows_of(t: &'static str) -> impl Iterator<Item = Row> + Clone {
    ferrite_core::strtab::items(t).map(|r| r.split_once('|').unwrap_or(("", r)))
}

/// Where the action column starts; keys are drawn in bold from x = 8, as in the hint bar.
pub(crate) const ACTION_X: i32 = 80;
/// The action column's width (to an 8 px right margin).
pub(crate) const ACTION_W: i32 = 240 - 8 - ACTION_X;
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

/// One key | action line at baseline `b`, or a section heading when the key is empty.
fn row(lcd: &mut impl Panel, b: i32, (key, action): Row) {
    if key.is_empty() {
        w::field(lcd, 8, 224, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&UI_12B, BLUE, BG, Align::Left) });
        return;
    }
    w::key_label(lcd, 8, b, key, "", BG, true);
    w::field(lcd, ACTION_X, ACTION_W, b - 13, b + 4, b, action.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Left) });
}

/// A page of rows from the top of the content area, `h` px apart, with an optional heading line.
fn rows(lcd: &mut impl Panel, head: &[u8], rows: impl Iterator<Item = Row>, h: i32) {
    let mut b = 37;
    if !head.is_empty() {
        w::field(lcd, 8, 224, 22, 40, 36, head, const { &w::st(&UI_12B, TEXT, BG, Align::Left) });
        lcd.fill(0, 41, 240, 1, LINE);
        b = 58;
    }
    for r in rows {
        row(lcd, b, r);
        b += h;
    }
}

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

/// HELP-2: the QR code, centred, and the address under it.
fn manual(lcd: &mut impl Panel) {
    const SCALE: i32 = 5;
    let side = (QR_SIZE + 8) * SCALE;
    let y = 30;
    w::manual_qr(lcd, (240 - side) / 2, y, SCALE);
    let t = y + side + 8;
    w::field(lcd, 8, 224, t, t + 17, t + 13, "The full manual".as_bytes(), const { &w::st(&UI_12B, TEXT, BG, Align::Center) });
    w::field(lcd, 8, 224, t + 18, t + 35, t + 31, MANUAL_URL.as_bytes(), const { &w::st(&UI_12, SUB, BG, Align::Center) });
}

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

pub(crate) fn render(app: &mut App, lcd: &mut impl Panel, h: Help) {
    if !app.dirty(R_TOP, Mix::new().h(&h).get()) {
        return;
    }
    lcd.fill(0, 21, 240, 279, BG);
    match h {
        Help::Manual => manual(lcd),
        Help::HomeKeys => rows(lcd, b"", rows_of(HOME_KEYS), ROW_H),
        Help::SideKeys => rows(lcd, b"", rows_of(SIDE_KEYS), ROW_H),
        Help::Digits => {
            // a plain array: core's iterator adapters (a zip) would land in fast flash; the heading a row of its own
            const N: usize = 1 + HOLD_N + 10;
            let mut all: [Row; N] = [("", ""); N];
            all[0] = ("", "Shortcuts - long press (hold)");
            for (i, k) in rows_of(HOLD_KEYS).enumerate() {
                if let Some(r) = all.get_mut(1 + i) {
                    *r = k;
                }
            }
            for (d, r) in all[1 + HOLD_N..].iter_mut().enumerate() {
                *r = (DIGITS.get(d..d + 1).unwrap_or(""), super::shortcut::SHORTCUTS[d]);
            }
            rows(lcd, b"", all.iter().copied(), HOLD_ROW_H)
        }
        Help::MenuNos => rows(lcd, "MENU, then the number".as_bytes(), rows_of(MENU_NOS), ROW_H),
        Help::Leds => rows(lcd, b"", rows_of(LEDS), ROW_H),
    }
}
