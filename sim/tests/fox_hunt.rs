//! The simulators' hidden transmitter (H, `event fox`): the fox hunt screen (FOX-1) follows its level up to a peak
//! near -68 dBm and down again, and keeps the peak.
mod common;
use common::Radio;

/// The peak ("Peak -66") and the big level ("-69  dBm") from the screen's text.
fn readings(r: &mut Radio) -> (i32, i32, String) {
    let t = r.text();
    let num = |s: &str| s.split_whitespace().next().and_then(|w| w.parse().ok());
    let peak = t.split("Peak").nth(1).and_then(num).unwrap_or_else(|| panic!("no peak in {t:?}"));
    let level = t.lines().find(|l| l.ends_with("dBm") && !l.contains(" to ")).and_then(num).unwrap_or_else(|| panic!("no level in {t:?}"));
    (peak, level, t)
}

#[test]
fn fox_event_moves_the_fox_hunt_level() {
    let mut r = Radio::new();
    r.home();
    r.run("menu 0 4 7; wait 1s; event fox; press 1; wait 3800ms");
    let (peak, level, t) = readings(&mut r);
    assert!(level >= -75 && peak >= level, "the first pass peaks near -68 dBm: {t:?}");
    r.run("wait 3s");
    let (peak2, level, t) = readings(&mut r);
    assert!(level < -100 && peak2 == peak, "the level falls back, the peak holds: {t:?}");
    r.run("event fox; wait 1s");
}
