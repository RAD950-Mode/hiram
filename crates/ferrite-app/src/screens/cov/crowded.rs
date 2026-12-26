//! Screens with as much on them as they ever hold: long names, 23 cm frequencies, split and coded tones, -123 dBm,
//! every tag, long messages full of descenders. Nothing here is asserted by hand: the harness fails on text cut off
//! or drawn over (ferrite-ui's `clipcheck` and `overlap`), on every state drawn. The faults of Dec 22, 2026 (Ferrite
//! XL's scope, crossband and broadcast pages, HF mode's strip) were all in states like these, seen only by eye.

use super::*;
use crate::chan::{ChanWrite, Channel, ChannelStore};
use crate::slot::{SlotCfg, DCS_FLAG};
use ferrite_core::freq::{mhz, Freq10};
use ferrite_core::msg::{ModeLive, SCOPE_BARS};

/// The widest name a channel has: 16 characters, letters down to the last row.
const NAME: &[u8; 16] = b"Glengarry Qpyj,g";

/// Settings that fill every tag: narrow FM, a DCS code both ways, a split, busy lockout.
fn full(rx: Freq10) -> SlotCfg {
    SlotCfg { mode: 1, narrow: true, rx_tone: DCS_FLAG | 0o754, tx_tone: DCS_FLAG | 0o754, offset: rx as i32 + 760_000, split: true, busy: 1, power: 2, ..crate::slot::DEFAULT_CFG }
}

/// The three slots on `f`: B on a channel with the longest name, A and C as VFOs with the clarifier.
fn crowd(t: &mut T, f: [Freq10; 3], channels: bool) {
    for (i, &f) in f.iter().enumerate() {
        let ch = Channel { num: 3998, zone: 1, rx: f, name: *NAME, cfg: full(f), flags: 0xFF & !crate::chan::FLAG_APRS, ..t.s.get(9).unwrap() };
        t.s.apply(ChanWrite::Put { ch, from: None });
        let s = &mut t.app.slots[i];
        s.vfo = f;
        s.cfg = full(f);
        s.vfo_mode = !channels && i != 1;
        s.ch = (!s.vfo_mode).then_some(ch);
        s.zone = 1;
        s.clar = if s.vfo_mode { -25 } else { 0 };
    }
}

/// The signal on every slot: faint and closed, open, or scanning with hits.
fn hear(t: &mut T, how: u8) {
    for i in 0..3 {
        let f = t.app.slots[i].freq();
        let l = &mut t.live.slots[i];
        *l = Default::default();
        l.freq = f;
        l.rssi = if how == 1 { -47 } else { -123 };
        l.rssi_raw = l.rssi;
        l.squelch_open = how == 1;
        l.carrier = how == 1;
        l.scanning = how == 2;
        l.held = how == 2 && i == 0;
        l.hits = 99;
        l.last_hit = f;
        l.skips = 12;
        l.heard_tone = if how == 3 { DCS_FLAG | 0o754 } else { 0 };
    }
}

const BANDS: [[Freq10; 3]; 3] = [
    [mhz(1296) + 12_500, mhz(1240) + 98_750, mhz(1299) + 98_750],
    [mhz(136) + 97_500, mhz(118) + 833, mhz(121) + 50_833],
    [mhz(446) + 88_875, mhz(223) + 50_000, mhz(462) + 56_250],
];

/// Home in every layout, each slot active, the bands and signals above, and a long toast over it.
#[test]
fn home() {
    for bands in BANDS {
        for channels in [false, true] {
            let mut t = T::ready();
            crowd(&mut t, bands, channels);
            for layout in 0..3 {
                t.app.set.layout = layout;
                for a in 0..3 {
                    t.app.active = a;
                    for how in 0..4 {
                        hear(&mut t, how);
                        t.wait(200);
                    }
                }
            }
            t.app.show_toast(b"Beacon not sent:", b"no position", false);
            t.draw();
        }
    }
}

/// Every screen of the jump list opened over the crowded slots, and its first rows walked, quiet and receiving.
#[test]
fn every_screen() {
    for (n, bands) in BANDS.into_iter().enumerate() {
        for (i, d) in crate::screens::nav::ALL.into_iter().enumerate() {
            if i % 3 != n {
                continue; // (each screen on one of the bands: the sweeps draw them all in ordinary states)
            }
            let mut t = T::ready();
            crowd(&mut t, bands, true);
            hear(&mut t, (i % 4) as u8);
            t.open(d);
            for k in 0..8 {
                hear(&mut t, ((i + k) % 4) as u8);
                t.tap(Key::Down);
            }
            t.knob(1);
            t.knob(-1);
            t.tap(Key::Menu);
        }
    }
}

/// SQL-7, SQL-12: the squelch screen at each end of its level, closed, open and heard with a noise floor read, on every
/// slot. From 0.8.0 to 0.9.8 the RT-950's 0-9 bar and its "open" and "tight" were drawn under their region's last row
/// and never showed; the line with the floor and the signal was cut on all three radios.
#[test]
fn squelch() {
    let mut t = T::ready();
    crowd(&mut t, BANDS[0], true);
    for a in 0..3 {
        t.app.active = a;
        for level in [0, 5, 9] {
            let s = &mut t.app.slots[a as usize];
            s.cfg.squelch = level;
            if let Some(c) = &mut s.ch {
                c.cfg.squelch = level;
            }
            assert_eq!(t.app.sq_level(a), level);
            for how in 0..3 {
                hear(&mut t, how);
                t.app.screen = Screen::Squelch(crate::screens::squelch::Squelch { floor: -121 });
                t.draw();
            }
        }
    }
}

/// The band scope from end to end of what it tunes, with four and three digit megahertz, sweeping and listening, at
/// both ends of the level.
#[test]
fn scope() {
    for f in [mhz(1296), mhz(1240) + 98_750, mhz(162) + 55_000, mhz(118) + 833, mhz(26) + 96_500] {
        for wf in [false, true] {
            let mut t = T::ready();
            t.app.set.scope_wf = wf;
            t.tune(f);
            t.open(Dest::BandScope);
            t.app.radio.centre = f;
            let n = crate::screens::scope::bars_n(&t.app);
            for (at, peak) in [(0, 37), (n / 2, 37), (n - 1, 160), (n / 3, 120)] {
                let mut bars = [0u8; SCOPE_BARS];
                bars[..n].fill(37); // -123 dBm
                bars[at] = peak;
                for listen in [0, f + 98_750] {
                    t.live.mode = ModeLive::Scope { centre: f, bars, n: n as u8, sweeps: at as u8, listen, open: peak > 100 };
                    t.wait(100);
                    t.knob(1);
                }
            }
            t.tap(Key::Side(1));
            t.wait(100);
        }
    }
}

/// Broadcast FM with everything the station sends: its name, a radio text of 64 characters with descenders, stereo,
/// the longest programme type, a weak and a strong signal.
#[test]
fn broadcast() {
    let mut rt = [0u8; 64];
    rt.copy_from_slice(b"Playing: Gypsy Queen, by Peggy Quigley (jazzy) [part 1/2], CJPQ!");
    for f in [mhz(107) + 90_000, mhz(88) + 10_000] {
        let mut t = T::ready();
        let a = t.app.active as usize;
        t.tune(f);
        for layout in 0..3 {
            t.app.set.layout = layout;
            for (rssi, snr) in [(3, 0), (75, 45)] {
                for pty in [0u8, 10, 21, 24, 31] {
                    t.live.mode = ModeLive::Fm { freq: (f / 1000) as u16, ps: *b"Gypsy,Qj", rt, rssi, snr, stereo: snr > 0, pty, heard: true };
                    t.live.slots[a].freq = f;
                    t.live.slots[a].squelch_open = snr > 0;
                    t.wait(200);
                }
            }
        }
    }
}

/// HF mode on each band's edge and between bands, faint and strong, the SSB patch loading.
#[test]
fn hf() {
    let mut t = T::ready();
    t.open(Dest::HfMode);
    for f in [mhz(1) + 80_000, mhz(7), mhz(7) + 30_000, mhz(14) + 35_000, mhz(17) + 99_999, mhz(24) + 99_000, mhz(29) + 70_000] {
        t.app.set.hf.freq = f;
        t.app.set.hf.agc = if t.app.set.hf.agc == 0 { crate::settings::AGC_MAX } else { 0 }; // (its chip was left out on Ferrite XL)
        for (rssi, snr, si, loading) in [(-123, 0, true, 255), (-33, 45, true, 255), (-123, 0, false, 255), (-73, 12, true, 47)] {
            t.live.mode = ModeLive::Hf { freq: f, rssi, snr, si4732: si, loading };
            t.wait(200);
        }
        t.tap(Key::Side(2));
        t.wait(200);
        t.wait(4000);
    }
}

/// The text screens with every line full of descenders and tall punctuation, the cursor at each place.
#[test]
fn compose() {
    let mut t = T::ready();
    t.open(Dest::Compose);
    for text in ["gypq, jy", "Going by ferry (pier 7), pls reply: gypsy joy quay", "(gyp) [jqy] /g/ (gyp) [jqy] /g/ (gyp) [jqy] /g/ (gyp) [jqy] /g/ (g)"] {
        t.app.text = ferrite_ui::text::Buf::from(text.as_bytes());
        t.draw();
        for k in [Key::Down, Key::Up, Key::Digit(7), Key::Digit(4), Key::Hash, Key::Digit(9), Key::Star, Key::Left, Key::Left] {
            t.tap(k);
        }
    }
}
