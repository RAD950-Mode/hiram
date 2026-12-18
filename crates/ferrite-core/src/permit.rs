//! Talk permit (0 7 5 7, TONE-21; a proposed rule, not yet in the manual): a short tone sequence on the
//! radio's own speaker at a person's PTT key-up, never sent on air.
//!
//! - **The sequence:** up to [`SLOTS`] steps of (Hz, ms); the first step with 0 ms ends it; 0 Hz is a silence.
//!   A pitch outside [`HZ_MIN`]-[`HZ_MAX`] reads as a silence. The whole sequence is cut at [`MAX_MS`] (the step
//!   that crosses it is shortened).
//! - **The key-up (TONE-21.1):** the transmitter keys with the microphone off (tone transmit, generator silent:
//!   [`crate::path::Act::MicOff`], before the PA ramps), the sequence plays from the MCU's DAC to the speaker only,
//!   the tone and the speaker off together, then [`GUARD_MS`] of silence (their switching settles), and only then
//!   the microphone on.
//! - **Let go early (TONE-21.2):** PTT released during the sequence or its guard stops the tones and unkeys as a cut
//!   (no end tone, CW ID or carrier hold); the microphone never opens.
//! - **Who gets it (TONE-21.3):** a voice key-up with a PTT held (the radio's PTT A or B, or a speaker mic's); never
//!   VOX, a remote key-up, a data frame, the crossband repeater or satellite full duplex.
//! - **Preview (TONE-21.4):** the same sequence on the speaker from the editor, not keyed.
//! - **Volume (TONE-21.5):** Beep volume's DAC level moved by 0 7 5 8's steps ([`level`]).

/// Steps in a sequence (0 7 5 7's rows).
pub const SLOTS: usize = 6;
/// The longest sequence, ms.
pub const MAX_MS: u16 = 500;
/// The silence after the last tone and the speaker going off, before the microphone opens, ms.
pub const GUARD_MS: u16 = 30;
/// The pitches a step may have, Hz (the voice band, as the end tones').
pub const HZ_MIN: u16 = 300;
pub const HZ_MAX: u16 = 3000;
/// The editor's steps.
pub const HZ_STEP: u16 = 10;
pub const MS_STEP: u16 = 10;

/// TONE-21.5 (0 7 5 8): the volume's range, DAC levels from Beep volume's (each about 6 dB).
pub const VOL_MIN: i8 = -5;
pub const VOL_MAX: i8 = 5;

/// TONE-21.5: the DAC level the sequence plays at: Beep volume's `beep_level` moved by `vol` steps, within the
/// DAC's 1-11 (11 is full scale, so above Max nothing is louder).
pub const fn level(beep_level: u8, vol: i8) -> u8 {
    let l = beep_level as i16 + vol as i16;
    (if l < 1 { 1 } else if l > 11 { 11 } else { l }) as u8
}

/// One step: (Hz, ms); 0 Hz a silence, 0 ms the end.
pub type Step = (u16, u16);

/// A step's pitch as it plays: 0 (silence) for anything outside the voice band.
pub const fn pitch(hz: u16) -> u16 {
    if hz >= HZ_MIN && hz <= HZ_MAX { hz } else { 0 }
}

/// The steps that play (TONE-21): up to the first 0 ms, pitches outside the band as silences, cut at [`MAX_MS`].
pub fn steps(raw: &[Step; SLOTS]) -> impl Iterator<Item = Step> + '_ {
    let mut left = MAX_MS;
    raw.iter().take_while(|s| s.1 != 0).map_while(move |&(hz, ms)| {
        let ms = ms.min(left);
        left -= ms;
        (ms != 0).then_some((pitch(hz), ms))
    })
}

/// How long the sequence plays, ms (at most [`MAX_MS`]).
pub fn total_ms(raw: &[Step; SLOTS]) -> u16 {
    steps(raw).map(|s| s.1).sum()
}

/// True when there is something to play (a sequence of only silences still counts: it delays the microphone).
pub fn any(raw: &[Step; SLOTS]) -> bool {
    steps(raw).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TONE-21: the first 0 ms ends the sequence; later steps never play.
    #[test]
    fn zero_ms_ends_it() {
        let raw = [(1200, 60), (0, 30), (1600, 80), (900, 0), (2000, 100), (2000, 100)];
        assert_eq!(steps(&raw).collect::<std::vec::Vec<_>>(), [(1200, 60), (0, 30), (1600, 80)]);
        assert_eq!(total_ms(&raw), 170);
        assert!(!any(&[(1200, 0); SLOTS]), "a first step of 0 ms: nothing");
    }

    /// TONE-21: the whole sequence stops at 500 ms; the step that crosses it is shortened, the rest dropped.
    #[test]
    fn capped_at_500_ms() {
        let raw = [(1000, 200), (1100, 200), (1200, 200), (1300, 200), (1400, 200), (1500, 200)];
        assert_eq!(steps(&raw).collect::<std::vec::Vec<_>>(), [(1000, 200), (1100, 200), (1200, 100)]);
        assert_eq!(total_ms(&raw), MAX_MS);
        let long = [(1000, 900), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)];
        assert_eq!(total_ms(&long), MAX_MS);
    }

    /// TONE-21: a pitch outside 300-3000 Hz plays as a silence, never as that pitch.
    #[test]
    fn pitches_stay_in_the_voice_band() {
        let raw = [(50, 40), (4000, 40), (300, 40), (3000, 40), (0, 40), (0, 0)];
        assert_eq!(steps(&raw).map(|s| s.0).collect::<std::vec::Vec<_>>(), [0, 0, 300, 3000, 0]);
    }

    /// TONE-21.5 (ferrite#641): 0 7 5 8 moves Beep volume's DAC level by its steps, kept within the DAC's 1-11; 0 is
    /// Beep volume's own level.
    #[test]
    fn tone_21_5_volume_from_beep_level() {
        for b in crate::tonegen::BEEP_LEVELS {
            assert_eq!(level(b, 0), b, "0: Beep volume's level");
        }
        assert_eq!(level(5, 5), 10);
        assert_eq!(level(7, 2), 9);
        assert_eq!(level(11, 3), 11, "full scale is the ceiling");
        assert_eq!(level(5, VOL_MIN), 1, "never silent");
        assert_eq!(level(9, -2), 7);
    }
}
