//! Hiram PHASED_IQ 9, mode 5. Deterministic PCM for the production 6 kHz voice path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolarTest(u8);

impl PolarTest {
    pub const fn decode(profile: u8) -> Option<Self> {
        if profile & !0x30 <= 5 { Some(Self(profile)) } else { None }
    }

    pub const fn lsb(self) -> bool {
        self.0 & 0x10 != 0 || self.0 & 15 == 2
    }

    pub const fn cessb(self) -> bool {
        self.0 & 0x20 != 0
    }

    pub const fn steps(param: u16) -> u32 {
        // Keep the half-ms wire units, 2 s default and 100 ms minimum.
        match param {
            0 => 12_000,
            1..200 => 600,
            _ => param as u32 * 3,
        }
    }

    pub fn pcm(self, step: u32) -> i16 {
        // Exact 100 Hz grid. No interpolation or accumulated phase error.
        fn sine(phase: u32) -> i32 {
            const Q: [i16; 16] = [
                0, 1713, 3406, 5063, 6664, 8192, 9630, 10963, 12176, 13255, 14189, 14968, 15582, 16026, 16294, 16384,
            ];
            let p = phase % 60;
            let i = (p % 30) as usize;
            let v = Q[i.min(30 - i)] as i32;
            if p < 30 { v } else { -v }
        }
        let n = step % 60;
        let v = match self.0 & 15 {
            0 | 2 => sine(n * 7),
            1 => (sine(n * 5) + sine(n * 9)) / 2,
            3 => (sine(n * 7) + sine(n * 9)) / 2,
            4 => (sine(n * 7) + sine(n * 19)) / 2,
            5 => sine(n * 10),
            _ => unreachable!(),
        };
        v as i16
    }
}

#[cfg(test)]
mod tests {
    use super::PolarTest;

    #[test]
    fn cessb_usb_drive_and_held_frequency_spectrum() {
        use crate::rxaudio::{ulaw_decode, ulaw_encode};
        use crate::uft8::{polar_reg40_step_6k_phase, PolarMicFrontEnd, PolarOla128};
        use core::f64::consts::TAU;

        // Earlier CESSB+ could suppress the 700 Hz component by 30 dB when the
        // USB input was turned down. Check the decoded samples through REG_40.
        for drive in [2_000, 3_000, 5_500, 11_000] {
            let pair = PolarTest::decode(4 | 0x20).unwrap();
            let mut ola = PolarOla128::new(true);
            let mut mic = PolarMicFrontEnd::new(10, 0);
            let mut delay = [0; 4];
            let mut phase = 0.0;
            let mut residual = 0;
            let mut bins = [(0.0, 0.0); 3];
            let mut held = [(0.0, 0.0); 5];
            for i in 0..6_000usize {
                let pcm = (i32::from(pair.pcm(i as u32)) * drive / 8192) as i16;
                let (env, df) = ola.step_6k(ulaw_decode(ulaw_encode(pcm)));
                let a = core::mem::replace(&mut delay[i % 4], env) as f64;
                let m = polar_reg40_step_6k_phase(mic.delay_df(df), false, 40, 3612, &mut residual, None);
                let hz_out = (m as f64 - 40.0) * 11.5584;
                phase += TAU * hz_out / 6000.0;
                if i >= 3_000 {
                    for ((re, im), hz) in bins.iter_mut().zip([700, 1900, 1700]) {
                        let angle = phase - TAU * hz as f64 * i as f64 / 6000.0;
                        *re += a * angle.cos();
                        *im += a * angle.sin();
                    }
                    // Separate phase-only model for the direct-coupler measurements.
                    // REG_40 holds a frequency for the whole tick. Integrate each
                    // complex exponential at its midpoint times sinc, so 3100 Hz
                    // and -2900 Hz are distinct. No PLL or PA response is assumed.
                    for ((re, im), hz) in held.iter_mut().zip([700, 1900, 1700, -500, 3100]) {
                        let half = TAU * (hz_out - hz as f64) / 12_000.0;
                        let sinc = if half == 0.0 { 1.0 } else { half.sin() / half };
                        let mid = phase - TAU * hz as f64 * (i + 1) as f64 / 6000.0 - half;
                        *re += sinc * mid.cos();
                        *im += sinc * mid.sin();
                    }
                }
            }
            let [lo, hi, spur] = bins.map(|(re, im)| re * re + im * im);
            assert!(lo.min(hi) > 0.0 && lo.max(hi) < 3.0 * lo.min(hi), "unbalanced pair at {drive}");
            assert!(spur < 0.001 * lo.max(hi), "1700 Hz spur at {drive}");
            let [lo, hi, spur, lower, upper] = held.map(|(re, im)| re * re + im * im);
            let peak = lo.max(hi);
            let tilt = 10.0 * (hi / lo).log10();
            std::println!("drive {drive}, held frequency tilt {tilt:.2} dB");
            // Regression bounds only. The held-frequency model still has about
            // 11 dB imbalance on this pair, also seen on the 28.4 MHz bench.
            assert!(tilt.abs() < 12.0, "held frequency tilt {tilt:.2} dB at {drive}");
            assert!(spur < 0.001 * peak && lower.max(upper) < 0.1 * peak, "held spectrum at {drive}");
        }
    }

    #[test]
    fn linear_two_tone_does_not_collapse_at_envelope_nulls() {
        use crate::uft8::{polar_reg40_step_6k_phase, PolarMicFrontEnd, PolarSsbMod};
        use core::f64::consts::TAU;

        for profile in [3, 3 | 0x10] {
            let test = PolarTest::decode(profile).unwrap();
            let mut ssb = PolarSsbMod::new_cessb(!test.lsb(), false);
            let mut mic = PolarMicFrontEnd::new(10, 0);
            let m0 = if test.lsb() { 216 } else { 40 };
            let sign = if test.lsb() { -1.0 } else { 1.0 };
            let mut phase = 0.0;
            let mut residual = 0;
            let mut delay = [0; 4];
            let mut bins = [(0.0, 0.0); 5];
            for i in 0..1800 {
                let (env, df) = ssb.step_6k(test.pcm(i));
                // Ideal four-tick envelope lag. No PA nonlinearity in this control-path test.
                let a = core::mem::replace(&mut delay[i as usize % 4], env) as f64;
                let m = polar_reg40_step_6k_phase(mic.delay_df(df), test.lsb(), m0, 3612, &mut residual, None);
                phase += TAU * (m as f64 - m0 as f64) * 11.5584 / 6000.0;
                if i >= 600 {
                    for ((re, im), f) in bins.iter_mut().zip([700, 900, 800, 500, 1100]) {
                        let angle = phase - sign * TAU * f as f64 * i as f64 / 6000.0;
                        *re += a * angle.cos();
                        *im += a * angle.sin();
                    }
                }
            }
            let [lo, hi, mid, im3l, im3h] = bins.map(|(re, im)| re * re + im * im);
            assert!(lo > 0.0 && (10.0 * (lo / hi).log10()).abs() < 0.5);
            assert!(mid < lo * 0.0001 && im3l.max(im3h) < lo * 0.001);
        }
    }

    #[test]
    fn polar_test_profiles_and_wire_durations() {
        for p in 0..=255u8 {
            let test = PolarTest::decode(p);
            assert_eq!(test.is_some(), matches!(p, 0..=5 | 16..=21 | 32..=37 | 48..=53));
            if let Some(test) = test {
                assert_eq!(test.lsb(), p & 16 != 0 || p & 15 == 2);
                assert_eq!(test.cessb(), p & 32 != 0);
                let (f, g) = [(700, 0), (500, 900), (700, 0), (700, 900), (700, 1900), (1000, 0)][(p & 15) as usize];
                for n in 0..60 {
                    let t = core::f64::consts::TAU * n as f64 / 6000.;
                    let a = if g == 0 { 16384. } else { 8192. };
                    let expected = a * ((t * f as f64).sin() + (t * g as f64).sin());
                    assert!((test.pcm(n) as f64 - expected).abs() <= 1.);
                    assert_eq!(test.pcm(n), test.pcm(n + 60 * 3000));
                }
            }
        }
        for (param, steps) in [(0, 12000), (1, 600), (200, 600), (4000, 12000), (6000, 18000), (65535, 196605)] {
            assert_eq!(PolarTest::steps(param), steps);
        }
    }
}
