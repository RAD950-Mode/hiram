//! Help's tests of the RM-08's key card (`ui-rm08`): run in this UI's build only (crate::tests's `ui` module, build.rs).

use crate::screens::help::{CARD_HOME, CARD_SIDE};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::text4_width;
use ferrite_ui::widgets::key_label;

/// Landscape (the RM-08): every row of its own key card fits its column whole, as drawn in two columns.
#[test]
fn land_key_rows_fit_their_columns() {
    use crate::screens::help::layout_help::{land_keys, COL_W};
    use crate::screens::help::rows_of;
    if ferrite_ui::panel::W <= ferrite_ui::panel::H || ferrite_ui::fonts::LARGE {
        return; // (the RM-08's 16 px cards are one column: key_rows_fit_one_line)
    }
    let mut fb = FrameBuffer::new();
    for card in [CARD_HOME, CARD_SIDE] {
        let kcs = land_keys(&mut fb, rows_of(card));
        let per = rows_of(card).count().div_ceil(2);
        for (i, (key, action)) in rows_of(card).enumerate() {
            let room = if key.is_empty() {
                COL_W - 8
            } else {
                COL_W - kcs[(i / per).min(1)].max(key_label(&mut fb, 0, 0, key, "", 0, false)) - 12 - 8
            };
            assert!(text4_width(action.as_bytes(), if key.is_empty() { &BODY_B } else { &BODY }) <= room, "{key:?}: {action} is cut");
        }
    }
}
