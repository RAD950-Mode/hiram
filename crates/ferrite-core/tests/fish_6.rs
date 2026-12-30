//! A bug found reading at random (rod 6): the pager's first batch read upside down.

use ferrite_core::decoders::Page;
use ferrite_core::pagerrx::PagerRx;

/// DEC-4.4: a long page fills a transmission's first batch (no idle codeword) and its address codeword is lost to
/// noise. The next batch's sync shows the polarity, so nothing false is shown: the message codewords were taken for an
/// inverted sender's, and came out as a row of tone pages to capcodes nobody sent to. Pages after it still come.
#[test]
fn a_lost_first_codeword_makes_no_false_pages() {
    let mut cws = Vec::new();
    let text = b"A LONG PAGE THAT RUNS PAST ITS FIRST BATCH OF SIXTEEN CODEWORDS";
    upocsag::encode::encode(1_234_560, 3, upocsag::encode::Content::Alpha(text), |x| cws.push(x));
    upocsag::encode::encode(42, 3, upocsag::encode::Content::Alpha(b"NEXT"), |x| cws.push(x));
    let at = cws.iter().position(|&c| c == upocsag::SYNC).unwrap();
    // one transmission: the second page's preamble and sync aren't sent, its codewords follow in batches of their own
    let words: Vec<u32> = cws[at..].iter().copied().filter(|&c| c != 0xAAAA_AAAA).collect();
    assert!(!words[1..17].contains(&upocsag::IDLE) && words[17] == upocsag::SYNC, "the first batch is full");
    for (lost, inv) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut rx = PagerRx::new(1200);
        let mut out: Vec<Page> = Vec::new();
        rx.sync(|p| out.push(p));
        for (i, &c) in words[1..].iter().enumerate() {
            let c = if lost && i == 0 { c ^ 0x5500_5500 } else { c };
            let c = if inv { !c } else { c };
            rx.word(((c >> 16) as u16).swap_bytes(), |p| out.push(p));
            rx.word((c as u16).swap_bytes(), |p| out.push(p));
        }
        rx.end(|p| out.push(p));
        let got: Vec<(u32, String)> = out.iter().map(|p| (p.capcode, String::from_utf8_lossy(&p.text[..p.len as usize]).into_owned())).collect();
        let mut want = vec![(42, "NEXT".to_string())];
        if !lost {
            want.insert(0, (1_234_560, String::from_utf8_lossy(text).into_owned()));
        }
        assert_eq!(got, want, "lost {lost}, inverted {inv}");
    }
}
