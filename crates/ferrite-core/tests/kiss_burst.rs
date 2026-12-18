//! KISS-14 (decision 516): a KISS client's queued frames go out in one key-up, back to back: what the DSP task
//! transmits for a burst, decoded again.

use ferrite_core::audio::{afsk_tx, burst_bits, burst_push, tx_bits, uafsk, TxBits, BURST_MAX, DAC_HZ};
use uafsk::demod::Config;
use uafsk::Demodulator;

fn frame(info: &[u8]) -> Vec<u8> {
    let mut f: Vec<u8> = b"APZFER".iter().map(|c| c << 1).collect();
    f.push(0x60);
    f.extend(b"VE7XYZ".iter().map(|c| c << 1));
    f.push(0x60 | 9 << 1 | 1);
    f.extend([0x03, 0xF0]);
    f.extend_from_slice(info);
    f
}

fn decode(audio: &[i16]) -> Vec<Vec<u8>> {
    let mut got = Vec::new();
    let mut d = Box::new(Demodulator::<3>::new(Config::new(DAC_HZ)));
    for &x in audio {
        d.push(x, |f| got.push(f.to_vec()));
    }
    got
}

/// KISS-14: three frames in one burst decode as three, in order, from one transmission (one TX delay); one frame
/// alone is the plain frame's bits exactly, so a single KISS frame goes out as before.
#[test]
fn a_burst_decodes_frame_by_frame() {
    let frames: Vec<Vec<u8>> = (0..3u8).map(|i| frame(&[b':', b'0' + i, 0x7E, 0xFF, 0xFF, 0x7E, b'!'])).collect();
    let mut buf = [0u8; BURST_MAX];
    let mut used = 0;
    for f in &frames {
        used = burst_push(&mut buf, used, f).unwrap();
    }
    let cfg = afsk_tx(300);
    let mut enc = None;
    let bits = burst_bits(&buf[..used], 16, &cfg, &mut enc);
    assert!(matches!(bits, TxBits::Burst(_)), "plain AX.25, never FX.25, for a burst");
    let mut audio: Vec<i16> = uafsk::Modulator::from_bits(bits, cfg).collect();
    audio.extend([0i16; 4800]);
    assert_eq!(decode(&audio), frames);
    // one TX delay: the burst is the frames' length shorter than three transmissions
    let one: usize = frames.iter().map(|f| uafsk::Modulator::from_bits(tx_bits(f, 0, &cfg, &mut None), cfg).count()).sum();
    let txdelay = 48_000 * 3 / 10;
    assert!(audio.len() - 4800 + 2 * txdelay < one + 4800, "{} vs {one}", audio.len());
    // one frame: the plain path's bits exactly
    let used = burst_push(&mut buf, 0, &frames[0]).unwrap();
    let a: Vec<u8> = burst_bits(&buf[..used], 0, &cfg, &mut None).collect();
    let b: Vec<u8> = tx_bits(&frames[0], 0, &cfg, &mut None).collect();
    assert_eq!(a, b);
}

/// KISS-14: a frame that doesn't fit the burst isn't put in it; the longest frame always fits alone.
#[test]
fn burst_room() {
    let mut buf = [0u8; BURST_MAX];
    let long = frame(&[b'x'; 312]);
    assert_eq!(long.len(), 328);
    let used = burst_push(&mut buf, 0, &long).unwrap();
    assert!(burst_push(&mut buf, used, &long).is_none(), "two of the longest don't fit");
    let mut used = 0;
    for _ in 0..4 {
        used = burst_push(&mut buf, used, &frame(&[b'y'; 130])).unwrap(); // 146 B: PACLEN 128 and its header
    }
    assert!(used <= BURST_MAX);
}
