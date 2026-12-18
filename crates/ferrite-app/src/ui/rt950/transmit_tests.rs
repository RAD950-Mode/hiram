//! Transmit's tests of the RT-950 Pro's places (`ui-rt950`): run in this UI's build only (crate::tests's `ui` module, build.rs).


/// The keyed slot's card and the others' rows keep slot order: PTT B, A stays on top as a row, B grows in the middle,
/// C below it; A keyed, the card on top; C keyed, at the bottom; HF mode's card on top, A, B, C below.
#[test]
fn transmit_keeps_slot_order() {
    use crate::screens::transmit::layout_transmit::place;
    use crate::screens::transmit::HF_SLOT;
    assert_eq!(place(1, 0), (25, 23));
    assert_eq!(place(1, 1), (54, 164));
    assert_eq!(place(1, 2), (224, 23));
    assert_eq!(place(0, 0), (25, 164));
    assert_eq!(place(2, 2), (83, 164));
    assert_eq!(place(HF_SLOT, HF_SLOT), (25, 164));
    assert_eq!(place(HF_SLOT, 0), (195, 23));
    assert!(place(2, 2).0 + 164 <= 300 && place(HF_SLOT, 2).0 + 23 <= 300);
}

/// APRS-21.3: the APRS prompt's words fit: the title on the dialog's bar (210 px), the text in its two lines (204 px
/// each; the dialog's width: the screen's less its margins).
#[test]
fn aprs_prompt_fits() {
    use ferrite_ui::fonts::{BODY, BODY_B};
    use ferrite_ui::gfx::text4_width;
    let dw = ferrite_ui::panel::W - 36;
    assert!(text4_width(b"APRS frequency: data only", &BODY_B) <= dw + 6);
    assert!(text4_width(b"144.390 MHz carries APRS packets; voice blocks them.", &BODY) <= 2 * dw - 40);
}
