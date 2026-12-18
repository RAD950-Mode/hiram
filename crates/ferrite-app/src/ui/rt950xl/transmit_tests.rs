//! Transmit's tests of Ferrite XL's places (`ui-rt950xl`): run in this UI's build only (crate::tests's `ui` module, build.rs).


/// The keyed slot's card and the others' rows keep slot order: PTT B, A stays on top as a row, B grows in the middle,
/// C below it; A keyed, the card on top; C keyed, at the bottom; HF mode's card on top, A, B, C below; all above the
/// hint bar.
#[test]
fn transmit_keeps_slot_order() {
    use crate::screens::transmit::layout_transmit::place;
    use crate::screens::transmit::HF_SLOT;
    use ferrite_ui::widgets::HINT_Y;
    assert_eq!(place(1, 0), (26, 22));
    assert_eq!(place(1, 1), (53, 188));
    assert_eq!(place(1, 2), (246, 22));
    assert_eq!(place(0, 0), (26, 188));
    assert_eq!(place(2, 2), (80, 188));
    assert_eq!(place(HF_SLOT, HF_SLOT), (26, 188));
    assert_eq!(place(HF_SLOT, 0), (219, 22));
    assert!(place(2, 2).0 + 188 <= HINT_Y && place(HF_SLOT, 2).0 + 22 <= HINT_Y);
}

/// APRS-21.3: the APRS prompt's words fit Ferrite XL's dialog: the title on its bar's two lines, the text in its three.
#[test]
fn aprs_prompt_fits() {
    use crate::screens::parts::lines;
    use ferrite_ui::fonts::{BODY, BODY_B};
    let dw = ferrite_ui::panel::W - 30;
    assert!(lines(b"APRS frequency: data only", &BODY_B, dw, 3) <= 2);
    assert!(lines(b"144.390 MHz carries APRS packets; voice blocks them.", &BODY, dw, 4) <= 3);
}
