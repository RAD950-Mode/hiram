//! Fox hunt (MENU 0 4 7): the level in big digits (read back: `fox level=`), its peak, the bar on the last few
//! seconds' scale, the history and its length; the display held lit and Battery Save held off.

use super::*;
use ferrite_core::msg::RadioCmd;

/// The readback's fox line.
fn line(t: &T) -> String {
    t.readback().into_iter().find(|l| l.starts_with("fox ")).unwrap_or_else(|| panic!("no fox line in {}", t.ui()))
}

/// Readings in turn, each held for its time.
fn read(t: &mut T, levels: &[(i16, u32)]) {
    for &(dbm, ms) in levels {
        t.live.slots[0].rssi_raw = dbm;
        t.wait(ms);
    }
}

/// MENU 0 4 7 opens it, from the end of Decoders and alerts; nothing read yet; BACK leaves.
#[test]
fn opens_from_the_menu() {
    let mut t = T::ready();
    t.open(Dest::FoxHunt);
    assert_eq!(t.name(), "Fox hunt");
    t.shows("No reading yet");
    t.shows("Peak -");
    assert!(line(&t).contains(r#"level="-" peak="-" bar="" scale="" length=10"#), "{}", line(&t));
    t.tap(Key::Exit);
    assert_ne!(t.name(), "Fox hunt");
}

/// The level now, its peak held (2 clears it), the history's scale and length under the graph; ▲▼ the length, which
/// starts the graph again.
#[test]
fn level_peak_and_history() {
    let mut t = T::ready();
    t.open(Dest::FoxHunt);
    read(&mut t, &[(-110, 2000), (-70, 300), (-95, 1000)]);
    assert!(line(&t).contains(r#"level="-95" peak="-70""#), "{}", line(&t));
    t.shows("Peak -70");
    t.shows("-112 to -68 dBm");
    t.shows("10 s");
    t.tap(Key::Digit(2));
    t.wait(100);
    t.shows("Peak -95");
    t.shows("-112 to -68 dBm"); // 2 keeps the graph
    t.tap(Key::Up);
    t.wait(100);
    t.shows("20 s");
    assert!(line(&t).contains(r#"scale="-105,-85""#), "a new length, the graph from now: {}", line(&t));
    for _ in 0..5 {
        t.tap(Key::Down);
    }
    t.wait(100);
    t.shows("5 s");
}

/// The bar's scale is the last 4 s: a weak reading drops out of it, a dB or two then fills a good part of it.
#[test]
fn bar_on_the_last_seconds() {
    let mut t = T::ready();
    t.open(Dest::FoxHunt);
    read(&mut t, &[(-110, 500), (-90, 1000)]);
    assert!(line(&t).contains(r#"bar="-111,-89""#), "{}", line(&t));
    read(&mut t, &[(-90, 4500)]);
    assert!(line(&t).contains(r#"bar="-93,-87""#), "the weak reading gone, 6 dB around the level: {}", line(&t));
    read(&mut t, &[(-89, 300)]);
    assert!(line(&t).contains(r#"level="-89" peak="-89" bar="-93,-87""#), "a dB up, on the same scale: {}", line(&t));
}

/// 1 starts everything again: the graph (its scale from the readings after), the bar and the peak.
#[test]
fn one_resets_graph_bar_and_peak() {
    let mut t = T::ready();
    t.open(Dest::FoxHunt);
    read(&mut t, &[(-110, 2000), (-70, 300), (-95, 1000)]);
    t.tap(Key::Digit(1));
    read(&mut t, &[(-90, 500)]);
    let l = line(&t);
    // -95 (read as 1 went) and -90 in; nothing of the -70 or -110 before
    assert!(l.contains(r#"peak="-90" bar="-96,-89" scale="-103,-83""#), "{l}");
}

/// Close in: 0 dBm and over are readings (they read as none before), up to the chip's +95.
#[test]
fn strong_levels_read() {
    let mut t = T::ready();
    t.open(Dest::FoxHunt);
    t.live.slots[0].carrier = true;
    for dbm in [-1i16, 0, 7] {
        t.live.slots[0].rssi_raw = dbm;
        t.wait(300);
        assert!(line(&t).contains(&std::format!(r#"level="{dbm}""#)), "{}", line(&t));
    }
    t.shows("Peak 7");
    t.live.slots[0].rssi_raw = 200;
    assert_eq!(crate::screens::fox::level(&t.app, &t.live), 255, "held at the top of the range");
}

/// While it is up: the display stays lit past its time, and Battery Save is held off.
#[test]
fn lit_and_awake() {
    let mut t = T::ready();
    t.open(Dest::FoxHunt);
    t.cmds();
    let mut held = 0;
    for _ in 0..30 {
        t.wait(4000);
        held += t.cmds().iter().filter(|c| matches!(c, RadioCmd::Activity)).count();
    }
    assert!(t.app.backlight_duty() > 0, "still lit after two minutes");
    assert!(held >= 29, "Battery Save held off every 4 s: {held} in 2 minutes");
}
