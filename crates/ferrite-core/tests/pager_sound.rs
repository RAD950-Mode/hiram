//! DEC-7.2, DEC-23: a page's message sound must not cost the pages after it (a Discord report on 0.9.12: "many
//! incomplete messages"; found on black with the bladeRF, Dec 12, 2026: 5 or 6 of 12 back-to-back pages whole with
//! the sound on, 12 of 12 with it off, 12 of 12 with the fix and the sound on). Model by the code audit of that night.
//!
//! A model of the Radio task's pager read (`firmware/src/tasks/radio/pager.rs`, `pager_tick`): the BK4829's receive
//! FIFO holds 8 words (REG_5E<2:0>, "FSK Rx FIFO (Total 8 Words)", register table), the task reads the words due by
//! the time since the sync, at most 8 a tick, on its 10 ms tick (`TICK_MS`; slot C held makes it busy). Since 0.9.12
//! a page shown queues `RadioCmd::Chime`, and the Radio task awaits the whole sound (`beep.rs`, `dac_notes`) in its
//! command handler, with no tick, before DEC-7.2: at 1200 baud a word is 13.3 ms, so any wait over about 93 ms (7 words) overflows the
//! FIFO, and the frame loses words (the modem finds no sync mid-transmission, so the rest of the transmission goes).

use ferrite_core::decoders::Page;
use ferrite_core::pagerrx::{PagerRx, FRAME_BYTES, SOUND_READ_MS};
use ferrite_core::tonegen::{CHIMES, CHIME_DEFAULT, CHIME_PACKET, PACKET, PACKET_REPEAT};
use std::collections::VecDeque;

/// How long the Radio task waits in `dac_notes` for sound `i`: 30 ms, the steps (Packet: its burst), 30 ms.
fn chime_ms(i: u8) -> u32 {
    let notes: u32 = CHIMES[i as usize].iter().take_while(|n| n.1 != 0).map(|n| n.1 as u32).sum();
    let packet = if i == CHIME_PACKET { PACKET.iter().map(|p| p.1 as u32).sum::<u32>() * PACKET_REPEAT as u32 } else { 0 };
    30 + packet + notes + 30
}

fn page_cws(address: u32, text: &[u8]) -> Vec<u32> {
    let mut w = Vec::new();
    upocsag::encode::encode(address, 0, upocsag::encode::Content::Alpha(text), |x| w.push(x));
    w
}

/// The pages the model reads from `cws` (from the first sync codeword on). After each page it hands over, a sound
/// plays for `sound_ms`, during which the task reads only every `gap_ms` (`gap_ms` >= `sound_ms`: not at all, as
/// before DEC-7.2).
fn receive(cws: &[u32], baud: u32, sound_ms: u32, gap_ms: u32) -> Vec<Page> {
    // the words on the air after the sync codeword the modem found, as the FIFO hands them over (first air byte low)
    let mut air = Vec::new();
    for &cw in cws.iter().skip(1) {
        air.push(((cw >> 16) as u16).swap_bytes());
        air.push((cw as u16).swap_bytes());
    }
    let noise = [0x1234u16, 0x5678, 0x9ABC, 0xDEF0];
    air.extend(noise.iter().cycle().take(64));
    let word_us = 16_000_000 / baud; // a word's time on the air
    let mut fifo: VecDeque<u16> = VecDeque::new();
    let (mut arrived, mut read, mut left) = (0usize, 0u16, FRAME_BYTES / 2);
    let mut rx = PagerRx::new(baud as u16);
    let mut out: Vec<Page> = Vec::new();
    let (mut sound_from, mut sound_until) = (0u32, 0u32);
    let end_ms = (air.len() as u32 + 8) * word_us / 1000;
    for now in (0..end_ms).step_by(10) {
        // the modem: each word into the FIFO as it completes; a full FIFO takes no more
        while arrived < air.len() && (arrived as u32 + 1) * word_us <= now * 1000 {
            if fifo.len() < 8 {
                fifo.push_back(air[arrived]);
            }
            arrived += 1;
        }
        if now < sound_until && (now - sound_from) % gap_ms != 0 {
            continue; // in the sound, between reads
        }
        // pager_tick's read: the words due by now less one in hand, at most 8 a tick
        let due = (now * baud / 16_000).saturating_sub(1) as u16;
        let before = out.len();
        for _ in 0..due.saturating_sub(read).min(8).min(left) {
            read += 1;
            left -= 1;
            let w = fifo.pop_front().unwrap_or(0); // an empty FIFO reads back zeros
            rx.word(w, |p| out.push(p));
        }
        if rx.over() {
            break; // the frame ends; no preamble before the next batch's sync, so no new frame in this transmission
        }
        if out.len() > before && sound_ms > 0 && now >= sound_until {
            (sound_from, sound_until) = (now, now + sound_ms); // pager_hit -> RadioCmd::Chime
        }
    }
    rx.end(|p| out.push(p));
    out
}

fn texts(p: &[Page]) -> Vec<(u32, String)> {
    p.iter().filter(|p| p.len > 0).map(|p| (p.capcode, String::from_utf8_lossy(&p.text[..p.len as usize]).into_owned())).collect()
}

fn two_pages() -> (Vec<u32>, Vec<(u32, String)>) {
    let (a, b) = (b"CALL THE OFFICE".as_slice(), b"SECOND PAGE IN THE SAME TRANSMISSION, WHOLE".as_slice());
    let mut cws = page_cws(1_000_000, a);
    cws.extend(page_cws(1_000_008, b));
    (cws, vec![(1_000_000, String::from_utf8_lossy(a).into_owned()), (1_000_008, String::from_utf8_lossy(b).into_owned())])
}

/// DEC-7.2: two pages in one transmission, the second right behind the first (a busy network's batches): with any
/// message sound after the first, read every `SOUND_READ_MS` while it plays, both come out whole, at each speed.
#[test]
fn dec_7_2_a_message_sound_loses_none_of_the_next_page() {
    let (cws, want) = two_pages();
    for baud in [512, 1200, 2400] {
        assert_eq!(texts(&receive(&cws, baud, 0, 10)), want, "{baud} Bd: the model reads both pages with no sound");
        for i in 1..CHIMES.len() as u8 {
            let ms = chime_ms(i);
            assert_eq!(texts(&receive(&cws, baud, ms, SOUND_READ_MS)), want, "{baud} Bd, sound {i} ({ms} ms), read every {SOUND_READ_MS} ms");
        }
    }
}

/// Before DEC-7.2 the task waited through the whole sound, reading nothing: the default sound (Packet, 276 ms) cost
/// the page behind the one that chimed. This keeps the model honest: it does show the fault.
#[test]
fn dec_7_2_waiting_through_the_sound_cut_the_next_page() {
    let (cws, want) = two_pages();
    let ms = chime_ms(CHIME_DEFAULT);
    assert_eq!(CHIME_DEFAULT, CHIME_PACKET);
    assert_ne!(texts(&receive(&cws, 1200, ms, ms + 10)), want, "the old wait ({ms} ms, no reads) should lose words");
}

/// The bound: `SOUND_READ_MS` stays inside the FIFO's margin (7 words of 8, one kept in hand) at the fastest speed.
#[test]
fn dec_7_2_sound_reads_are_inside_the_fifo_margin() {
    let margin_2400 = 7 * 16_000 / 2400;
    assert!(SOUND_READ_MS < margin_2400, "{SOUND_READ_MS} ms against {margin_2400} ms at 2400 baud");
}
