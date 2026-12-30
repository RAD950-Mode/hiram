//! Pages with line ends in them (found reading decoders.rs, Dec 29, 2026).

use ferrite_core::decoders::Page;
use upocsag::encode::{encode, Content};

fn page(text: &[u8]) -> Page {
    let mut words = vec![];
    encode(42, 3, Content::Alpha(text), |w| words.push(w));
    let mut d: upocsag::decode::Decoder = upocsag::decode::Decoder::new();
    let mut got = None;
    for w in words {
        if w == upocsag::SYNC {
            d.sync();
        } else {
            d.word(w, |m| got = got.or(Some(Page::from(m))));
        }
    }
    d.end(|m| got = got.or(Some(Page::from(m))));
    got.expect("a page")
}

/// DEC-4.1: a page of several lines (dispatch pages) keeps its words apart: each line end reads as one space. Dropped,
/// it joined them ("STN 4HWY 417", and an address ran into the number after it), and
/// a page of short lines came out as digits.
#[test]
fn a_line_end_in_a_page_is_a_space() {
    assert_eq!(page(b"STN 4 RESPOND\r\nHWY 417 KM 12\nALARM").text(), b"STN 4 RESPOND HWY 417 KM 12 ALARM");
    assert_eq!(page(b"\r\nUNIT 7 \r\nCALL IN NOW PLEASE\r\n").text(), b"UNIT 7 CALL IN NOW PLEASE");
    assert_eq!(page(b"A  SENDER'S OWN SPACES").text(), b"A  SENDER'S OWN SPACES", "left as sent");
}
