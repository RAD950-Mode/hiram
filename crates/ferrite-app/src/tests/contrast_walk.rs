//! DISP-8.1 as a property (random checks): random walks across the screens (keys, the knob, destinations opened
//! straight, signals coming and going, time passing) with the theme changed at random along the way, every one of
//! 0 7 1's themes and every colour of the Colour theme; after each step the screen as it stands is drawn in the
//! theme in use and every text must stand out from its ground (`contrast`). The harness's own audit draws each
//! state a test reaches in a fixed set of themes; this reaches states and theme pairings no test names. A failure
//! prints the seed and the shrunk steps (`props_modes::check`). `FERRITE_FUZZ_SCALE=N` runs N times as many.

use super::props_modes::{check, Rng};
use super::*;
use crate::screens::nav::{Dest, ALL, MENU0};
use ferrite_ui::theme::{COLOR, COLORS};
use std::format;
use std::string::String;

#[derive(Clone, Copy, Debug)]
enum Step {
    Tap(Key),
    Hold(Key),
    Knob(i8),
    Open(Dest),
    /// A slot's receiver opened (a signal) or closed.
    Rx(u8, bool),
    Wait(u16),
    /// 0 7 1 (and 0 7 1 2 for the Colour theme's colour).
    Theme(u8, u8),
}

const KEYS: [Key; 18] = [
    Key::Menu,
    Key::Exit,
    Key::Up,
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Slot,
    Key::VfoMem,
    Key::Star,
    Key::Hash,
    Key::Digit(0),
    Key::Digit(1),
    Key::Digit(2),
    Key::Digit(3),
    Key::Digit(5),
    Key::Digit(7),
    Key::Digit(9),
    Key::Side(1),
];

fn gen(r: &mut Rng) -> Vec<Step> {
    let dests: Vec<Dest> = ALL.into_iter().chain(MENU0.iter().map(|&(_, d)| d)).filter(|&d| d != Dest::Transmit).collect();
    let mut v = std::vec![Step::Theme(r.below(5) as u8, r.below(COLORS.len() as u32) as u8)];
    v.extend((0..20 + r.below(40)).map(|_| match r.below(20) {
        0..=7 => Step::Tap(KEYS[r.below(KEYS.len() as u32) as usize]),
        8 => Step::Hold(KEYS[r.below(KEYS.len() as u32) as usize]),
        9 | 10 => Step::Knob(if r.below(2) == 0 { 1 } else { -1 }),
        11..=13 => Step::Open(dests[r.below(dests.len() as u32) as usize]),
        14 => Step::Rx(r.below(3) as u8, r.below(2) == 0),
        15 => Step::Wait(100 + r.below(3_000) as u16),
        _ => Step::Theme(r.below(5) as u8, r.below(COLORS.len() as u32) as u8),
    }));
    v
}

fn dev() -> Device {
    Device { clock_min: Some(14 * 60 + 32), gps: GpsState::Fix, battery_pct: 80, ..Default::default() }
}

fn run(steps: &[Step]) -> Result<(), String> {
    let mut t = T::new();
    t.audit.off(); // this walk checks each step in its own theme
    let mut fb = FrameBuffer::new();
    for (i, &s) in steps.iter().enumerate() {
        match s {
            Step::Tap(k) => t.tap(k),
            Step::Hold(k) => t.hold(k),
            Step::Knob(d) => t.knob(d),
            Step::Open(d) => {
                t.hold(Key::Exit);
                t.open(d);
            }
            Step::Rx(slot, open) => {
                let f = t.app.slot(slot).freq();
                t.live.slots[slot as usize] = if open { SlotLive { freq: f, squelch_open: true, carrier: true, rssi: -70, ..Default::default() } } else { SlotLive::default() };
                t.wait(100);
            }
            Step::Wait(ms) => t.wait(ms as u32),
            Step::Theme(th, c) => {
                t.app.settings_mut().theme = th;
                t.app.settings_mut().theme_color = c;
            }
        }
        while t.app.pop_cmd().is_some() {}
        t.render(&mut fb);
        let (th, c) = (t.app.settings_mut().theme, t.app.settings_mut().theme_color);
        let low = contrast::low_in(&mut t.app, th, if th == COLOR { c } else { 0 }, &t.live, &dev(), &store());
        if !low.is_empty() {
            let lines: Vec<String> = low.iter().map(|d| format!("  {d}")).collect();
            return Err(format!("step {i} ({s:?}): text under its contrast floor:\n{}", lines.join("\n")));
        }
    }
    Ok(())
}

/// DISP-8.1, DISP-18: random walks in random themes keep every text readable.
#[test]
fn random_walks_in_random_themes_stay_readable() {
    check("contrast walk", 0xC0_17A5, 40, gen, run);
}
