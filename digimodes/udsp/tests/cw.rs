//! The CW decoder (`udsp::cw`) on generated Morse: speeds, tones, noise, fading, Farnsworth spacing, and audio that
//! isn't Morse (speech-like, noise, a steady tone) decoding to nothing. Ferrite's DEC-25 (CW ID decode).

use udsp::cw::{pattern, Decoder};

const RATE: u32 = 24_000;

/// A small deterministic generator (xorshift32) for noise.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
    /// Roughly Gaussian, unit variance (the sum of 12 uniforms).
    fn gauss(&mut self) -> f32 {
        (0..12).map(|_| self.next()).sum::<f32>() - 6.0
    }
}

struct Morse {
    wpm: f32,
    /// Farnsworth: the overall speed (gaps stretched), None for the character speed.
    eff: Option<f32>,
    hz: f32,
    amp: f32,
    /// Noise RMS.
    noise: f32,
    /// Fading: depth (0-1) and rate (Hz).
    fade: (f32, f32),
    seed: u32,
}

impl Morse {
    fn new(wpm: f32, hz: f32) -> Self {
        Morse { wpm, eff: None, hz, amp: 8000.0, noise: 0.0, fade: (0.0, 0.0), seed: 1 }
    }

    /// The keying (on/off per element, in seconds), then the audio at 24 kHz with 5 ms edges.
    fn audio(&self, text: &str) -> Vec<i16> {
        let dot = 1.2 / self.wpm;
        // Farnsworth (the ARRL's): the extra time spread over the character and word gaps
        let fdot = match self.eff {
            Some(e) => (60.0 * self.wpm - 37.2 * e) / (self.wpm * e) / 19.0,
            None => dot,
        };
        let mut keys: Vec<(bool, f32)> = vec![(false, 0.5)];
        for (wi, word) in text.split(' ').enumerate() {
            if wi > 0 {
                keys.push((false, 7.0 * fdot));
            }
            for (ci, c) in word.bytes().enumerate() {
                if ci > 0 {
                    keys.push((false, 3.0 * fdot));
                }
                let mut p = [0u8; 6];
                let n = pattern(c, &mut p);
                assert!(n > 0, "no pattern for {}", c as char);
                for (i, &e) in p[..n].iter().enumerate() {
                    if i > 0 {
                        keys.push((false, dot));
                    }
                    keys.push((true, if e == b'-' { 3.0 * dot } else { dot }));
                }
            }
        }
        keys.push((false, 0.6));
        let mut rng = Rng(self.seed);
        let mut out = Vec::new();
        let edge = 0.005 * RATE as f32;
        let mut t = 0usize;
        for (on, secs) in keys {
            let n = (secs * RATE as f32) as usize;
            for i in 0..n {
                let ramp = if on { ((i as f32).min((n - i) as f32) / edge).min(1.0) } else { 0.0 };
                let ts = t as f32 / RATE as f32;
                let fade = 1.0 - self.fade.0 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * self.fade.1 * ts).sin());
                let tone = self.amp * fade * ramp * (2.0 * std::f32::consts::PI * self.hz * ts).sin();
                let v = tone + self.noise * rng.gauss();
                out.push(v.clamp(-32767.0, 32767.0) as i16);
                t += 1;
            }
        }
        out
    }
}

/// What the decoder makes of `x`, fed in the DSP task's 8 ms blocks (192 samples), then finished.
fn decode(x: &[i16]) -> String {
    let mut d = Decoder::new(RATE);
    let mut s = String::new();
    for b in x.chunks(192) {
        d.feed(b, &mut |c| s.push(c as char));
    }
    d.finish(&mut |c| s.push(c as char));
    s.trim().to_string()
}

#[test]
fn dec_25_speeds_5_to_30_wpm() {
    for wpm in [5.0, 8.0, 12.0, 15.0, 20.0, 25.0, 30.0] {
        let got = decode(&Morse::new(wpm, 800.0).audio("PI3UTR"));
        assert_eq!(got, "PI3UTR", "{wpm} WPM");
    }
}

#[test]
fn dec_25_tones_400_to_1200_hz() {
    for hz in [400.0, 455.0, 600.0, 625.0, 750.0, 1000.0, 1075.0, 1200.0] {
        let got = decode(&Morse::new(18.0, hz).audio("VE7RVF/R"));
        assert_eq!(got, "VE7RVF/R", "{hz} Hz");
    }
}

#[test]
fn dec_25_starting_with_dashes_and_words() {
    // the first character all dashes (the dot found from the gaps), then a word space
    assert_eq!(decode(&Morse::new(20.0, 700.0).audio("MO TEST")), "MO TEST");
    assert_eq!(decode(&Morse::new(13.0, 900.0).audio("DE W1AW")), "DE W1AW");
    assert_eq!(decode(&Morse::new(22.0, 650.0).audio("GB3WE 73")), "GB3WE 73");
}

#[test]
fn dec_25_through_noise() {
    for (seed, noise) in [(3, 1500.0), (7, 2500.0), (11, 4000.0)] {
        let mut m = Morse::new(20.0, 850.0);
        (m.noise, m.seed) = (noise, seed);
        assert_eq!(decode(&m.audio("PI3UTR")), "PI3UTR", "noise {noise}");
    }
}

#[test]
fn dec_25_through_fading() {
    for (depth, rate) in [(0.7, 0.5), (0.8, 1.5), (0.6, 3.0)] {
        let mut m = Morse::new(16.0, 720.0);
        m.fade = (depth, rate);
        m.noise = 300.0;
        assert_eq!(decode(&m.audio("K7ABC/R")), "K7ABC/R", "fade {depth} at {rate} Hz");
    }
}

#[test]
fn dec_25_farnsworth_spacing() {
    for (wpm, eff) in [(18.0, 5.0), (20.0, 10.0), (15.0, 8.0)] {
        let mut m = Morse::new(wpm, 600.0);
        m.eff = Some(eff);
        assert_eq!(decode(&m.audio("PI3UTR")), "PI3UTR", "{wpm}/{eff}");
        assert_eq!(decode(&m.audio("DE PI3UTR")), "DE PI3UTR", "{wpm}/{eff} with a word");
    }
}

#[test]
fn dec_25_quiet_levels() {
    let mut m = Morse::new(20.0, 800.0);
    m.amp = 600.0;
    assert_eq!(decode(&m.audio("ON0ANT")), "ON0ANT");
}

#[test]
fn dec_25_two_ids_with_a_pause_find_a_new_speed() {
    let mut a = Morse::new(25.0, 800.0).audio("PI3UTR");
    a.extend(vec![0i16; RATE as usize * 6]);
    a.extend(Morse::new(10.0, 500.0).audio("PI2NOS"));
    assert_eq!(decode(&a), "PI3UTRPI2NOS", "the pause ends the first string: no word space, a new speed");
}

/// Speech-like audio: a gliding pitch's harmonics under formants, a syllable rate envelope, some noise.
fn speechlike(secs: f32, f0: f32, seed: u32) -> Vec<i16> {
    let mut rng = Rng(seed);
    let n = (secs * RATE as f32) as usize;
    let mut ph = [0f32; 24];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let pitch = f0 * (1.0 + 0.25 * (2.0 * std::f32::consts::PI * 0.7 * t).sin() + 0.1 * (2.0 * std::f32::consts::PI * 2.3 * t).sin());
        let f1 = 500.0 + 250.0 * (2.0 * std::f32::consts::PI * 3.1 * t).sin();
        let f2 = 1500.0 + 500.0 * (2.0 * std::f32::consts::PI * 1.7 * t).sin();
        let env = (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).sin()).powi(2);
        let mut v = 0.0;
        for (h, p) in ph.iter_mut().enumerate() {
            let f = pitch * (h + 1) as f32;
            *p += 2.0 * std::f32::consts::PI * f / RATE as f32;
            let g = 1.0 / (1.0 + ((f - f1) / 150.0).powi(2)) + 0.5 / (1.0 + ((f - f2) / 200.0).powi(2));
            v += g * p.sin();
        }
        out.push((env * v * 5000.0 + 200.0 * rng.gauss()).clamp(-32767.0, 32767.0) as i16);
    }
    out
}

#[test]
fn dec_25_no_false_decode_on_speech_noise_or_a_steady_tone() {
    for (i, f0) in [95.0, 110.0, 125.0, 140.0, 165.0, 190.0, 210.0, 240.0, 270.0, 300.0].into_iter().enumerate() {
        let got = decode(&speechlike(30.0, f0, i as u32 + 1));
        assert_eq!(got, "", "speech-like at {f0} Hz");
    }
    let mut rng = Rng(9);
    for rms in [300.0, 3000.0, 12000.0] {
        let noise: Vec<i16> = (0..RATE * 20).map(|_| (rms * rng.gauss()).clamp(-32767.0, 32767.0) as i16).collect();
        assert_eq!(decode(&noise), "", "noise at {rms} RMS");
    }
    let tone: Vec<i16> = (0..RATE * 5).map(|i| (8000.0 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin()) as i16).collect();
    assert_eq!(decode(&tone), "", "a steady tone (a test tone, a long beep)");
    assert_eq!(decode(&vec![0i16; RATE as usize * 3]), "", "silence");
}

#[test]
fn dec_25_patterns() {
    let pat = |c: u8| {
        let mut p = [0u8; 6];
        let n = pattern(c, &mut p);
        p[..n].to_vec()
    };
    assert_eq!(pat(b'P'), b".--.");
    assert_eq!(pat(b'/'), b"-..-.");
    assert_eq!(pat(b'0'), b"-----");
    let mut p = [0u8; 6];
    assert_eq!(pattern(b'#', &mut p), 0);
}

#[test]
fn dec_25_speech_then_the_id() {
    let mut a = speechlike(6.0, 180.0, 5);
    a.extend(Morse::new(20.0, 1000.0).audio("PI3UTR"));
    assert_eq!(decode(&a), "PI3UTR");
}
