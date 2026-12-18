//! APRS-3.3 (ferrite#593): with the APRS symbols' part installed, Heard's rows and a station's page show each
//! station's icon in place of its kind's name; without the part they show the names (sim/tests/parts_missing.rs and
//! every other test: no part loaded). One test: the parts are the process's.

mod common;

use common::Radio;
use ferrite_core::part;

#[test]
fn heard_rows_show_icons_from_the_part() {
    let dir = std::env::temp_dir().join(format!("ferrite-aprs-icons-{}", std::process::id()));
    ferrite_sim::parts::write_all(&dir, ferrite_core::BUILD);
    assert_eq!(ferrite_sim::parts::load(&dir) & 1 << 4, 1 << 4, "the symbols' part is good");
    assert!(part::ok(&part::SYMBOLS));
    // the sample stations' symbols have icons in our set
    for (t, c) in [(false, b'>'), (false, b'-'), (false, b'#'), (false, b'_'), (false, b'['), (true, b'&'), (false, b'k'), (false, b's')] {
        assert!(ferrite_ui::aprs_sym::has(t, c), "{}{} has an icon", if t { '\\' } else { '/' }, c as char);
    }
    // an empty code (the spec leaves /D blank) has none: its row keeps the name
    assert!(!ferrite_ui::aprs_sym::has(false, b'D'));
    let mut r = Radio::new();
    r.menu("0 5 1");
    for name in ["Car", "Home", "Digi", "WX", "iGate", "Truck", "Boat"] {
        r.expect_no_text(name);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
