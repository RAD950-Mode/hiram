//! The simulator's own chip has every SPI part, as a radio with its update installed.

/// UPD-20, APRS-3.3: with neither `--parts` nor `--no-parts` every part is good for this build, the APRS symbols' icons
/// too (they have no copy in the host build: the heard list showed a "Home" tag where the radio shows the house).
#[test]
fn every_part_is_on_the_simulators_chip() {
    ferrite_sim::parts::from_args(&["sim".into()]);
    let mut b = [0u8; 4];
    assert!(ferrite_core::part::read_body(&ferrite_core::part::SYMBOLS, 0, &mut b));
    assert_eq!(&b, b"APSY");
}
