//! The home screen, first cut: status bar, the frequency, a signal meter, the hint bar. The look review's layout
//! (three slots, manual chapter 6) replaces it; this one proves the path from the Radio
//! task's [`Live`] snapshot to the panel.

use crate::assets::*;
use crate::fonts::*;
use crate::gfx::{Align, Gfx, BG, BLUE, GREEN, LINE, SUB, TEXT};
use crate::panel::{Panel, H, W};
use crate::widgets::HINT_Y;
use crate::text::Buf;
use crate::v;
use ferrite_core::freq;
use ferrite_core::msg::Live;

/// S-meter: -127 dBm (S0) to -53 dBm (S9 + 20) across W - 16 px (224 on the RT-950).
fn meter_px(dbm: i16) -> i32 {
    ((dbm as i32 + 127).clamp(0, 74) * (W - 16)) / 74
}

/// Whole screen.
pub fn draw(lcd: &mut impl Panel, live: &Live) {
    lcd.fill(0, 0, W, H, BG);
    // Status bar (its icons come with the look review's layout)
    lcd.text4(8, 15, b"Ferrite", &BODY_B, SUB, BG);
    lcd.fill(0, 20, W, 1, LINE);
    // Hint bar
    lcd.fill(0, HINT_Y, W, 1, LINE);
    let x = lcd.text4(8, HINT_Y + 14, b"Menu", &BODY_B, TEXT, BG);
    lcd.text4(8 + x + 4, HINT_Y + 14, b"settings", &BODY, SUB, BG);
    update(lcd, live);
}

/// Only what changes with the receiver: frequency, meter, squelch.
pub fn update(lcd: &mut impl Panel, live: &Live) {
    let mut b = [0u8; 16];
    let n = freq::format(live.freq, &mut b);
    // MHz part big, the last two digits small: "146.520" + "00".
    let split = n.saturating_sub(3);
    lcd.fill(0, 60, W, 60, BG);
    let w = lcd.text4_aligned(W - 40, 110, Align::Right, &b[..split], &DIG_46, TEXT, BG);
    let _ = w;
    lcd.text4(W - 36, 110, &b[split + 1..n], &DIG_26, SUB, BG);
    lcd.text4_aligned(W - 8, 132, Align::Right, b"MHz", &BODY, SUB, BG);

    let px = meter_px(live.rssi);
    lcd.fill(8, 160, px, 8, if live.squelch_open { GREEN } else { BLUE });
    lcd.fill(8 + px, 160, W - 16 - px, 8, LINE);
    let mut t = Buf::<16>::new();
    lcd.fill(8, 172, W - 16, 20, BG);
    lcd.text4(8, 186, v!(t, "{} dBm", live.rssi), &BODY, SUB, BG);
    if live.squelch_open {
        lcd.text4_aligned(W - 8, 186, Align::Right, b"RX", &BODY_B, GREEN, BG);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fb::FrameBuffer;

    #[test]
    fn meter() {
        assert_eq!(meter_px(-140), 0);
        assert_eq!(meter_px(-53), W - 16);
        assert_eq!(meter_px(0), W - 16);
    }

    #[test]
    fn draws() {
        let mut fb = FrameBuffer::new();
        draw(&mut fb, &Live { freq: freq::mhz(146) + 52_000, rssi: -90, squelch_open: true, chips: 3, ..Default::default() });
        // Something was drawn in the frequency area and the meter is green up to -90 dBm.
        assert!((60..120).any(|y| (0..240).any(|x| fb.at(x, y) != BG)));
        assert_eq!(fb.at(8 + meter_px(-90) - 1, 164), GREEN);
        assert_eq!(fb.at(8 + meter_px(-90), 164), LINE);
    }

    /// Squelch closed: the meter blue and no "RX" at the right.
    #[test]
    fn squelch_closed() {
        let mut fb = FrameBuffer::new();
        draw(&mut fb, &Live { freq: freq::mhz(446) + 6_250, rssi: -110, squelch_open: false, ..Default::default() });
        assert_eq!(fb.at(8, 164), BLUE);
        assert!((175..190).all(|y| (200..240).all(|x| fb.at(x, y) == BG)), "no RX");
    }
}
