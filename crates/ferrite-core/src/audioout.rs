//! Audio out at home (WATCH-3, SQL-9, HOME-15, APRS-21.1, APRS-56.5, BCR-24, SND-13): which chip's audio is heard
//! and which passes audio to the decoder, whether the speaker amp is on, whether a beep plays. The Radio task's
//! receive tick and beeps call these; the chip owner simulator (`ferrite_radio::chipsim`) runs the same ones on the
//! register model, so its audio-out invariants test what runs.

/// What the receive tick knows when it decides the audio (its step 5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Home {
    /// The slot each chip is tuned to (any slot index: a home slot is below `SLOTS`), None asleep.
    pub tuned: [Option<u8>; 2],
    /// Each chip's tone matched this tick (its CTCSS or DCS, or no tone set).
    pub toned: [bool; 2],
    /// The slot the watch engine gives the audio (an open slot, not muted or off), if any.
    pub watch_audio: Option<u8>,
    /// The chip a priority slot holds for a packet (APRS-21.1), if any.
    pub hold: Option<u8>,
    /// The APRS slot's chip from its first open reading (APRS-56.5), if any.
    pub aprs_arming: Option<u8>,
    /// Monitor latched (SQL-9), per slot.
    pub monitor: u8,
    /// Quick mute and off (HOME-15, HOME-15.1), per slot.
    pub user_mute: u8,
    pub user_off: u8,
    pub active: u8,
    /// The SI4732 is on (the broadcast or HF).
    pub si_on: bool,
}

/// The audio decision: the chip heard on the speaker, and the chip whose route is open (the heard one, else one held
/// for the decoder).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub audio_chip: Option<u8>,
    pub decode_chip: Option<u8>,
}

/// WATCH-3, SQL-9 (monitor latched on the active slot opens it whatever it hears), HOME-15 (a muted or off slot
/// isn't heard): the slot heard is the watch's pick, or the active slot under monitor; its chip is heard only with
/// its tone matched (or monitor). The route is open on the heard chip, else on a chip held for the decoder (APRS-21.1,
/// APRS-56.5), but not beside the broadcast (its audio shares the speaker's path).
pub fn home(h: &Home) -> Out {
    let heard_chip = |s: u8| (0..2u8).find(|&n| h.tuned[n as usize] == Some(s));
    let monitor_active = h.monitor & !(h.user_mute | h.user_off) & 1 << h.active != 0;
    let audio = if monitor_active { Some(h.active) } else { h.watch_audio };
    let audio_chip = audio.and_then(heard_chip).filter(|&n| monitor_active || h.toned[n as usize]);
    let decode_chip = audio_chip.or(h.hold).or(h.aprs_arming).filter(|_| !h.si_on || audio_chip.is_some());
    Out { audio_chip, decode_chip }
}

/// BCR-24, the path's mute: the speaker amp is on while a slot or the broadcast is heard and the receive path isn't
/// muted (a key-up's plan mutes it until the receive path is back).
pub fn speaker(slot_heard: bool, si_heard: bool, path_muted: bool) -> bool {
    (slot_heard || si_heard) && !path_muted
}

/// SND-11, SND-13: whether a beep plays: never while keyed nor at 0 Hz; over audio already playing only the alert
/// tone (`alert_hz`), key and refusal beeps are skipped.
pub fn beep_plays(keyed: bool, playing: bool, hz: u16, alert_hz: u16) -> bool {
    !keyed && hz != 0 && (!playing || hz == alert_hz)
}

/// The RM-08's speaker pins (`board::speaker`): PE1, the amp's mute (high = muted), and PB3, the audio gate, which the
/// receive audio passes on its way to the speaker and to the decoders' ADC alike (PA2; measured Dec 24, 2026: gate low,
/// no packet decoded; high, all of them). So PB3 is high with the speaker, as stock, and also while a decoder or the
/// USB sound card captures (`capturing`) with the speaker off: "Mute speaker for APRS" is on by default. Not while
/// `keyed`, as stock. PE1 alone keeps it silent, and the link's speaker mute (`link_mute`, LINK-82) moves only PE1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rm08Spk {
    pub mute: bool,
    pub gate: bool,
}

/// `relay`: the crossband repeater passes received audio on; the gate stays open with its speaker off (XB-6).
pub const fn rm08_speaker(on: bool, link_mute: bool, capturing: bool, keyed: bool, relay: bool) -> Rm08Spk {
    Rm08Spk { mute: !on || link_mute, gate: on || relay || capturing && !keyed }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LINK-82: the link's mute holds the amp's mute on whatever the speaker asks; the audio gate (and so the
    /// receive audio the sound card streams) is exactly as it is without it.
    #[test]
    fn link_82_mute_is_the_amp_alone() {
        for on in [false, true] {
            let (plain, muted) = (rm08_speaker(on, false, false, false, false), rm08_speaker(on, true, false, false, false));
            assert!(muted.mute, "muted whatever the speaker asks");
            assert_eq!(muted.gate, plain.gate, "the gate left alone");
            assert_eq!(plain, Rm08Spk { mute: !on, gate: on }, "no mute: as stock's arbiter");
        }
    }

    /// APRS-2, APRS-16: with the speaker off, a running decoder still gets its audio on the RM-08 (the gate open) and
    /// nothing is heard (the amp muted); a key-up closes the gate, as stock.
    #[test]
    fn aprs_2_muted_speaker_keeps_the_decoders_audio() {
        for link_mute in [false, true] {
            assert_eq!(rm08_speaker(false, link_mute, true, false, false), Rm08Spk { mute: true, gate: true });
            assert_eq!(rm08_speaker(false, link_mute, true, true, false), Rm08Spk { mute: true, gate: false }, "keyed");
        }
        assert_eq!(rm08_speaker(false, false, false, false, false), Rm08Spk { mute: true, gate: false }, "nothing listens");
        assert_eq!(rm08_speaker(false, false, false, true, true), Rm08Spk { mute: true, gate: true }, "a crossband pass");
        assert_eq!(rm08_speaker(true, false, true, false, false), Rm08Spk { mute: false, gate: true }, "heard and decoded");
    }

    fn h() -> Home {
        Home { tuned: [Some(0), Some(1)], toned: [true; 2], ..Home::default() }
    }

    /// WATCH-3: the watch's pick is heard on its chip, the route open there.
    #[test]
    fn watch_3_pick_heard() {
        let o = home(&Home { watch_audio: Some(1), ..h() });
        assert_eq!(o, Out { audio_chip: Some(1), decode_chip: Some(1) });
        assert_eq!(home(&h()), Out::default(), "nothing open: nothing heard, every route muted");
    }

    /// TONE-*: the tone not matched: not heard (and no route open).
    #[test]
    fn tone_squelch_closed_not_heard() {
        let o = home(&Home { watch_audio: Some(0), toned: [false, true], ..h() });
        assert_eq!(o, Out::default());
    }

    /// SQL-9: monitor on the active slot opens it, tone or not; on a muted or off slot it doesn't (HOME-15), and a
    /// monitor latched on another slot doesn't make the active one heard (ferrite#129).
    #[test]
    fn sql_9_monitor() {
        let o = home(&Home { monitor: 1, toned: [false; 2], ..h() });
        assert_eq!(o.audio_chip, Some(0));
        assert_eq!(home(&Home { monitor: 1, user_mute: 1, ..h() }).audio_chip, None);
        assert_eq!(home(&Home { monitor: 1, user_off: 1, ..h() }).audio_chip, None);
        assert_eq!(home(&Home { monitor: 2, ..h() }).audio_chip, None, "#129: monitor on B, A active");
        assert_eq!(home(&Home { monitor: 2, watch_audio: Some(0), ..h() }).audio_chip, Some(0));
    }

    /// The heard slot on no chip (asleep, or the other chip has another slot): nothing heard.
    #[test]
    fn heard_slot_without_a_chip() {
        assert_eq!(home(&Home { watch_audio: Some(2), ..h() }), Out::default());
    }

    /// APRS-21.1, APRS-56.5: a chip held for the decoder has its route open with nothing heard, but not beside the
    /// broadcast.
    #[test]
    fn aprs_21_1_decoder_hold() {
        assert_eq!(home(&Home { hold: Some(1), ..h() }), Out { audio_chip: None, decode_chip: Some(1) });
        assert_eq!(home(&Home { aprs_arming: Some(0), ..h() }).decode_chip, Some(0));
        assert_eq!(home(&Home { hold: Some(1), si_on: true, ..h() }).decode_chip, None);
        assert_eq!(home(&Home { watch_audio: Some(0), hold: Some(1), si_on: true, ..h() }).decode_chip, Some(0));
    }

    /// BCR-24: the speaker for a slot or the broadcast heard, never with the path muted.
    #[test]
    fn bcr_24_speaker() {
        assert!(speaker(true, false, false) && speaker(false, true, false));
        assert!(!speaker(false, false, false) && !speaker(true, true, true));
    }

    /// SND-11, SND-13: no beep while keyed or at 0 Hz; over audio only the alert tone.
    #[test]
    fn snd_13_beep_plays() {
        assert!(beep_plays(false, false, 1000, 1750));
        assert!(!beep_plays(true, false, 1000, 1750));
        assert!(!beep_plays(false, false, 0, 1750));
        assert!(!beep_plays(false, true, 1000, 1750));
        assert!(beep_plays(false, true, 1750, 1750));
    }
}
