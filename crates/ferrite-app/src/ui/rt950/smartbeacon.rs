//! The smartbeacon screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::smartbeacon::*;
use crate::aprs::SB_NAMES;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;

/// [`SmartBeacon`]'s drawing.
pub(super) fn render(this: SmartBeacon, app: &mut App, lcd: &mut impl Panel) {
    app.page(lcd, 0u8);
    let c = *app.aprs_cfg();
    let v = c.sb_values();
    app.list_head(lcd, b"Smart beacons", if c.smart() { b"" } else { if const { ferrite_ui::fonts::LARGE } { b"unused" } else { b"not in use" } });
    app.row1(lcd, 0, b"Preset", SB_NAMES[c.sb_preset as usize % SB_NAMES.len()].as_bytes(), c.sb_preset != 0, this.row == 0, false);
    let mut b = Buf::<40>::new();
    for (i, name) in NAMES.iter().enumerate() {
        value_text(&v, i, app.set.units, &mut b);
        app.row1(lcd, 1 + i, name, b.as_bytes(), false, this.row as usize == 1 + i, false);
    }
    let help = if c.smart() {
        txt!("Slow rate under the slow speed, fast rate from the fast speed; a turn beacons sooner.")
    } else {
        txt!("Used when the beacon mode is Smart.")
    };
    app.help_txt(lcd, 300 - 52, 48, help, b"MENU 0 5 6 6");
}
