//! Clean-room `no_std` FT8 implementation (`uft8`) + BK4829/Si4732 leakage tone calibrator.
//!
//! Zero heap allocation, fits inside Ferrite's existing `21.8 KB` shared decoder union.

#![no_std]

pub mod cal;
pub mod chat_modes;
pub mod chat_rx;
pub mod crc;
pub mod js8_psk;
pub mod ldpc;
pub mod msg;
pub mod polar_phys;
pub mod rx;
pub mod scatter;
pub mod tables;

pub use cal::{CalResult, ToneCal};
pub use chat_modes::{
    encode_fmhell_pixels, encode_ft4_tones, encode_qrss_dfcw, encode_rtty_halfbits, FT4_SYMBOLS,
    FT4_SYM_MS,
};
pub use chat_rx::{Bpsk31Receiver, FmHellReceiver, Ft4Receiver, Jt4Receiver, RttyReceiver};
pub use js8_psk::{
    bpsk31_polar_step, encode_js8_huffman_frames, encode_js8_message, encode_js8_tones,
    encode_varicode, js8_check_crc12, js8_crc12, pack_js8_directed, pack_js8_frame,
    pack_js8_heartbeat, polar_limit_df_6k, polar_reg40_step_6k, polar_reg40_step_6k_phase,
    unpack_js8_frame, unpack_js8_v2, Js8Decoded, Js8Speed, PolarMicFrontEnd, PolarOla128,
    PolarSsbMod, JS8_CMD_73, JS8_CMD_ACK, JS8_CMD_FREE, JS8_CMD_GRID, JS8_CMD_GRID_QUERY,
    JS8_CMD_HB_SNR, JS8_CMD_MSG, JS8_CMD_QSL, JS8_CMD_RR, JS8_CMD_SNR, JS8_CMD_SNR_QUERY,
    JS8_COSTAS_NORMAL, JS8_FLAG_DATA, JS8_FLAG_FIRST, JS8_FLAG_LAST,
};
pub use ldpc::{encode_tones, N_SYMBOLS};
pub use msg::{
    arrl_section, callsign_hashes, find_arrl_section, find_state_province, is_standard_call,
    pack_dxpedition, pack_field_day, pack_free_text, pack_nonstd, pack_qso, pack_rtty_ru,
    pack_standard, state_province, strip_call_brackets, unpack, unpack_with, CallHashTable,
    Ft8Msg, ARRL_RAC_SECTION_COUNT, STATE_PROVINCE_COUNT,
};
pub use rx::{ApContext, Decoded, Ft8Receiver, MAX_DECODED};
pub use scatter::{
    hscw_encode_dits, iscat_encode_msg, iscat_symbol_at, jt4_encode_plaintext, msk144_crc13,
    msk144_decode_ldpc, msk144_encode_fsk_tones, msk144_encode_ldpc, msk144_encode_oqpsk_bits,
    ScatterDecoded, ScatterReceiver, ScatterRxMode, JT4_SYMBOLS, MSK144_FRAME_BITS,
};
pub use tables::{COSTAS, GFSK_PULSE_HALF, GRAY_MAP};

/// Compute the BT=2.0 GFSK smoothed tone value (in Q16, `0 ..= 7 * 65535`) at 2 ms update index `j`
/// (`0 .. 79 * 80 = 6320`), extending the first and last symbols smoothly at message boundaries.
#[inline]
pub fn gfsk_tone_q16(tones: &[u8; N_SYMBOLS], j: usize) -> u32 {
    const UPD_PER: usize = 80;
    let s = (j / UPD_PER) as i32;
    let r = j % UPD_PER;
    let mut acc: u32 = 0;
    for d in -1..=1i32 {
        let k = (s + d).clamp(0, (N_SYMBOLS - 1) as i32) as usize;
        let pi = r + ((1 - d) as usize) * UPD_PER;
        let g = GFSK_PULSE_HALF[if pi < 120 { pi } else { 239 - pi }];
        acc += tones[k] as u32 * g as u32;
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    struct Rng(u64);
    impl Rng {
        fn next_u32(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 32) as u32
        }
        fn normal(&mut self) -> f64 {
            let mut sum = 0.0;
            for _ in 0..12 {
                sum += (self.next_u32() as f64) / (u32::MAX as f64);
            }
            sum - 6.0
        }
    }

    fn synth_ft8_24k(tones: &[u8; N_SYMBOLS], base_hz: f64, start_s: f64, amp: f64, out: &mut [f64]) {
        let fs = 24_000.0;
        let sym_n = (0.160 * fs) as usize; // 3840 samples/symbol
        let start_idx = (start_s * fs) as usize;
        let mut phase = 0.0f64;
        for (k, &t) in tones.iter().enumerate() {
            let f = base_hz + (t as f64) * 6.25;
            let dphi = 2.0 * core::f64::consts::PI * f / fs;
            for n in 0..sym_n {
                let i = start_idx + k * sym_n + n;
                if i < out.len() {
                    out[i] += amp * phase.sin();
                }
                phase += dphi;
            }
        }
    }

    #[test]
    fn pack_unpack_standard_and_free_text_roundtrip() {
        let cases: &[(&[u8], &[u8], &[u8], &str)] = &[
            (b"CQ", b"N6RO", b"CM87", "CQ N6RO CM87"),
            (b"CQ DX", b"WP2Z", b"FK77", "CQ DX WP2Z FK77"),
            (b"CQ POTA", b"K1ABC", b"FN42", "CQ POTA K1ABC FN42"),
            (b"N6RO", b"WP2Z", b"-08", "N6RO WP2Z -08"),
            (b"WP2Z", b"N6RO", b"R+02", "WP2Z N6RO R+02"),
            (b"N6RO", b"WP2Z", b"RR73", "N6RO WP2Z RR73"),
            (b"WP2Z", b"N6RO", b"73", "WP2Z N6RO 73"),
            (b"N6RO", b"K1ABC/R", b"RRR", "N6RO K1ABC/R RRR"),
            (b"N6RO", b"DL1ABC/P", b"JO52", "N6RO DL1ABC/P JO52"),
        ];
        for &(to, de, ex, expected) in cases {
            let p = msg::pack_standard(to, de, ex).expect("pack_standard");
            let u = msg::unpack(&p);
            let mut buf = [0u8; 32];
            let n = u.format(&mut buf);
            assert_eq!(core::str::from_utf8(&buf[..n]).unwrap(), expected);
        }

        let ft = msg::pack_free_text(b"TNX 73 DE N6R");
        let u = msg::unpack(&ft);
        let mut buf = [0u8; 32];
        let n = u.format(&mut buf);
        assert_eq!(core::str::from_utf8(&buf[..n]).unwrap(), "TNX 73 DE N6R");
    }

    #[test]
    fn ldpc_crc_and_end_to_end_awgn_decode() {
        assert!(core::mem::size_of::<Ft8Receiver>() <= 21_864);

        let p1 = msg::pack_standard(b"CQ", b"N6RO", b"CM87").unwrap();
        let p2 = msg::pack_standard(b"N6RO", b"WP2Z", b"-12").unwrap();
        let t1 = encode_tones(&p1);
        let t2 = encode_tones(&p2);

        // Two simultaneous FT8 signals at -15 dB and -17 dB SNR (2500 Hz ref) with fractional Hz and DT offsets!
        let n_samp = 24_000 * 15;
        let mut buf = std::vec![0.0f64; n_samp];
        let mut rng = Rng(0x5EED_F780);
        // Noise sigma in 12 kHz bandwidth -> 2500 Hz noise power = sigma^2 * (2500 / 12000)
        // Signal power = amp^2 / 2 -> SNR_2500 = (amp^2 / 2) / (sigma^2 * 2500/12000)
        let sigma = 2500.0;
        for x in &mut buf {
            *x = rng.normal() * sigma;
        }
        let amp_for_snr = |snr_db: f64| -> f64 {
            let snr_lin = 10.0f64.powf(snr_db / 10.0);
            (2.0 * snr_lin * sigma * sigma * (2500.0 / 12_000.0)).sqrt()
        };
        // Signal 1: -15 dB at 1002.5 Hz (+2.5 Hz off-bin!), DT = +0.50 s
        synth_ft8_24k(&t1, 1002.5, 0.50, amp_for_snr(-15.0), &mut buf);
        // Signal 2: -17 dB at 1500.0 Hz, DT = +0.72 s (+0.22 s late!)
        synth_ft8_24k(&t2, 1500.0, 0.72, amp_for_snr(-17.0), &mut buf);

        let pcm: Vec<i16> = buf.iter().map(|&v| v.clamp(-32767.0, 32767.0) as i16).collect();
        let mut rx = Ft8Receiver::new();
        for chunk in pcm.chunks(480) {
            rx.push_samples(chunk);
        }
        let mut out = [Decoded::EMPTY; MAX_DECODED];
        let n = rx.finish_slot(&mut out);
        assert!(n >= 2, "expected both FT8 signals decoded, got {n}");
        assert!(out[..n].iter().any(|d| d.payload == p1), "missing CQ N6RO CM87");
        assert!(out[..n].iter().any(|d| d.payload == p2), "missing N6RO WP2Z -12");

        // Strong-signal regression: +6 dB and +15 dB FT8 (local / 6m Es / bench) must not saturate 3-bit compander!
        for &snr_db in &[6.0f64, 15.0f64] {
            let mut sbuf = std::vec![0.0f64; n_samp];
            let s_sigma = 400.0;
            for x in &mut sbuf {
                *x = rng.normal() * s_sigma;
            }
            let s_amp = (2.0 * 10.0f64.powf(snr_db / 10.0) * s_sigma * s_sigma * (2500.0 / 12_000.0)).sqrt();
            synth_ft8_24k(&t1, 1400.0, 0.50, s_amp, &mut sbuf);
            let spcm: Vec<i16> = sbuf.iter().map(|&v| v.clamp(-32767.0, 32767.0) as i16).collect();
            rx.reset();
            for chunk in spcm.chunks(480) {
                rx.push_samples(chunk);
            }
            let mut sout = [Decoded::EMPTY; MAX_DECODED];
            let sn = rx.finish_slot(&mut sout);
            assert!(
                sout[..sn].iter().any(|d| d.payload == p1),
                "strong +{snr_db} dB FT8 failed to decode (got {sn} rows)"
            );
        }
    }

    #[test]
    fn js8call_end_to_end_awgn_decode() {
        let mut frames = [[0u8; 10]; 3];
        // Test real JS8Call v2.2 Heartbeat CQ + Directed SNR? + Huffman free-text simultaneously at -14 dB AWGN!
        let nf1 = encode_js8_message(b"CQ NQ6N EN51", &mut frames);
        assert_eq!(nf1, 1);
        let t1 = encode_js8_tones(&frames[0]);

        let mut dir_frames = [[0u8; 10]; 3];
        let nf2 = encode_js8_message(b"NQ6N: W1AW SNR?", &mut dir_frames);
        assert_eq!(nf2, 1);
        let t2 = encode_js8_tones(&dir_frames[0]);

        let mut txt_frames = [[0u8; 10]; 3];
        let nf3 = encode_js8_message(b"HELLO 73", &mut txt_frames);
        assert_eq!(nf3, 1);
        let t3 = encode_js8_tones(&txt_frames[0]);

        let fs = 24_000usize;
        let sigma = 2500.0;
        let snr_lin = 10.0f64.powf(-14.0 / 10.0);
        let amp = (2.0 * snr_lin * sigma * sigma * (2500.0 / 12_000.0)).sqrt();
        let mut buf = std::vec![0.0f64; fs * 14];
        let mut rng = Rng(0x058C_A110_2026u64);
        for s in &mut buf {
            *s = rng.normal() * sigma;
        }
        synth_ft8_24k(&t1, 920.0, 0.48, amp, &mut buf);
        synth_ft8_24k(&t2, 1280.0, 0.52, amp, &mut buf);
        synth_ft8_24k(&t3, 1620.0, 0.50, amp, &mut buf);
        let pcm: Vec<i16> = buf.iter().map(|&v| v.clamp(-32767.0, 32767.0) as i16).collect();

        let mut rx = Ft8Receiver::new();
        for chunk in pcm.chunks(480) {
            rx.push_samples(chunk);
        }
        let mut out = [Decoded::EMPTY; MAX_DECODED];
        let n = rx.finish_slot_mode(&mut out, true);
        assert_eq!(n, 3, "expected all 3 JS8Call v2.2 -14 dB AWGN decodes, got {n}");
        let texts: Vec<&[u8]> = out[..n].iter().map(|d| {
            let dec = unpack_js8_v2(&d.payload);
            dec.text_bytes().to_vec().leak() as &[u8]
        }).collect();
        assert!(texts.contains(&&b"NQ6N: @ALLCALL CQ EN51"[..]), "missing CQ: {texts:?}");
        assert!(texts.contains(&&b"NQ6N: W1AW SNR?"[..]), "missing Directed: {texts:?}");
        assert!(texts.contains(&&b"HELLO 73"[..]), "missing Huffman: {texts:?}");
    }

    #[test]
    fn tone_cal_measures_leakage_within_half_hz() {
        let mut cal = ToneCal::new();
        let fs = 24_000.0;
        let target_hz = 1387.4;
        let mut rng = Rng(42);
        let mut pcm = [0i16; 480];
        let mut idx = 0usize;
        // Feed 1.0 second of 24 kHz audio (1387.4 Hz tone + noise)
        for _ in 0..50 {
            for s in &mut pcm {
                let t = idx as f64 / fs;
                let v = 4000.0 * (2.0 * core::f64::consts::PI * target_hz * t).sin() + rng.normal() * 400.0;
                *s = v.clamp(-32767.0, 32767.0) as i16;
                idx += 1;
            }
            cal.push_samples(&pcm);
        }
        let res = cal.finish().expect("ToneCal result");
        let err_dhz = (res.freq_dhz as i32 - 13874).abs();
        assert!(err_dhz <= 5, "ToneCal error too large: got {} dHz (expected 13874)", res.freq_dhz);
        assert!(res.snr_db >= 15, "expected high SNR, got {} dB", res.snr_db);
    }

    #[test]
    #[ignore]
    fn awgn_sensitivity_curve() {
        let p = msg::pack_standard(b"CQ", b"N6RO", b"CM87").unwrap();
        let tones = encode_tones(&p);
        let sigma = 2500.0;
        let amp_for_snr = |snr_db: f64| -> f64 {
            let snr_lin = 10.0f64.powf(snr_db / 10.0);
            (2.0 * snr_lin * sigma * sigma * (2500.0 / 12_000.0)).sqrt()
        };
        let n_samp = 24_000 * 14;
        let mut buf = std::vec![0.0f64; n_samp];
        let mut pcm = std::vec![0i16; n_samp];
        let mut rng = Rng(0xA11C_E501);
        let mut rx = Ft8Receiver::new();
        let trials = 40usize;
        std::eprintln!("Ft8Receiver size = {} B", core::mem::size_of::<Ft8Receiver>());
        for snr in [-14, -15, -16, -17, -18, -19, -20, -21] {
            let mut hits = 0usize;
            for tr in 0..trials {
                for x in &mut buf {
                    *x = rng.normal() * sigma;
                }
                // Randomize fractional frequency (0..6.25 Hz) and DT (0.32..0.76 s)
                let f_off = (tr as f64 / trials as f64) * 6.25;
                let dt = 0.32 + ((tr * 7 % trials) as f64 / trials as f64) * 0.44;
                synth_ft8_24k(&tones, 1000.0 + f_off, dt, amp_for_snr(snr as f64), &mut buf);
                for (d, &v) in pcm.iter_mut().zip(&buf) {
                    *d = v.clamp(-32767.0, 32767.0) as i16;
                }
                rx.reset();
                for chunk in pcm.chunks(480) {
                    rx.push_samples(chunk);
                }
                let mut out = [Decoded::EMPTY; MAX_DECODED];
                let n = rx.finish_slot(&mut out);
                if out[..n].iter().any(|d| d.payload == p) {
                    hits += 1;
                } else if snr == -14 {
                    std::eprintln!("  MISS @ -14: tr={tr} f_off={f_off:.2}Hz dt={dt:.3}s n={n}");
                }
            }
            std::eprintln!("SNR {:3} dB: {:2}/{} ({:5.1}%)", snr, hits, trials, 100.0 * hits as f64 / trials as f64);
        }
        // Pure-noise false-alarm test (40 empty noise slots)
        let mut false_alarms = 0usize;
        for _ in 0..40 {
            for (d, x) in pcm.iter_mut().zip(buf.iter_mut()) {
                *x = rng.normal() * sigma;
                *d = x.clamp(-32767.0, 32767.0) as i16;
            }
            rx.reset();
            for chunk in pcm.chunks(480) {
                rx.push_samples(chunk);
            }
            let mut out = [Decoded::EMPTY; MAX_DECODED];
            false_alarms += rx.finish_slot(&mut out);
        }
        std::eprintln!("Pure-noise false alarms: {false_alarms}/40 slots");
        assert_eq!(false_alarms, 0, "OSD/BP produced false alarms on pure noise!");
    }

    #[test]
    fn golden_air_interface_vectors_ft8_ft4_msk144_jt4() {
        let p = msg::pack_standard(b"CQ", b"K2LAB", b"EN61").unwrap();

        // 1. FT8 79 channel symbols for "CQ K2LAB EN61"
        let ft8 = encode_tones(&p);
        let ft8_exp = b"3140652000000001005705611705125324313140652077716107411077563605151172163140652";
        for (i, &ch) in ft8_exp.iter().enumerate() {
            assert_eq!(ft8[i], ch - b'0', "FT8 symbol mismatch at index {i}");
        }

        // 2. FT4 105 channel symbols for "CQ K2LAB EN61"
        let ft4 = encode_ft4_tones(&p);
        let ft4_exp = b"001321033112330313110222333221123210231212303130100321212030132232023101232300002230200123200312000232010";
        for (i, &ch) in ft4_exp.iter().enumerate() {
            assert_eq!(ft4[i], ch - b'0', "FT4 symbol mismatch at index {i}");
        }

        // 3. MSK144 144 direct-FSK channel bits for "CQ K2LAB EN61"
        let msk = msk144_encode_fsk_tones(&p);
        let msk_exp = concat!(
            "110000110101010101010101010101010011010110000111001110101100001100111101",
            "110011011011000110001001010101000010111000011010100010010011100100110000"
        );
        for (i, ch) in msk_exp.bytes().enumerate() {
            let got = (msk[i >> 3] >> (7 - (i & 7))) & 1;
            assert_eq!(got, ch - b'0', "MSK144 bit mismatch at index {i}");
        }

        // 4. JT4 206 channel symbols for "HELLO WORLD" (padded to 13 chars; jt4[0] is leading ref zero)
        let jt4 = jt4_encode_plaintext(b"HELLO WORLD");
        let jt4_exp: [u8; 206] = [
            0,2,2,3,3,0,2,0,1,1,2,3,1,2,0,3,0,1,2,0,0,0,2,2,0,1,3,0,2,0,
            2,0,2,0,2,2,0,0,2,1,2,1,1,0,1,3,2,1,0,1,1,3,3,3,2,1,2,0,0,3,
            0,0,3,0,2,1,1,3,1,1,0,2,2,3,2,1,2,2,2,1,3,1,3,0,3,1,0,0,3,2,
            2,0,1,3,2,1,0,3,2,1,2,1,0,3,1,3,3,3,0,3,2,1,0,3,1,2,1,0,3,2,
            3,1,1,0,0,3,0,1,1,0,1,3,3,3,2,2,2,2,1,1,2,3,3,2,0,0,3,1,3,0,
            3,1,3,0,3,3,1,0,2,1,0,2,0,1,1,0,3,3,2,0,3,0,0,0,3,1,3,1,1,3,
            0,0,3,3,0,2,0,2,3,1,0,0,2,1,0,3,1,2,1,1,1,1,0,3,0,1,
        ];
        assert_eq!(&jt4[1..207], &jt4_exp[..], "JT4 free-text symbol mismatch!");
    }

    #[test]
    fn ft8_ap_qso_and_multislot_combining_no_false_alarms() {
        let sigma = 2500.0;
        let amp_for_snr = |snr_db: f64| -> f64 {
            let snr_lin = 10.0f64.powf(snr_db / 10.0);
            (2.0 * snr_lin * sigma * sigma * (2500.0 / 12_000.0)).sqrt()
        };
        let n_samp = 24_000 * 14;
        let mut buf = std::vec![0.0f64; n_samp];
        let mut pcm = std::vec![0i16; n_samp];
        let mut rng = Rng(0xAF00_2026_1213u64);
        let mut rx = Ft8Receiver::new();

        // 1. AP QSO decode (`MYCALL + HISCALL` = 61 known bits) on weak -20 dB replies!
        let p_qso = msg::pack_standard(b"NQ6N", b"K2LAB", b"RR73").unwrap();
        let tones_qso = encode_tones(&p_qso);
        let ap_qso = ApContext {
            my_packed: ApContext::pack_call(b"NQ6N"),
            peer_packed: ApContext::pack_call(b"K2LAB"),
            parity: 0,
            band_tag: 1,
            calling_cq: false,
            center_hz: 0,
        };
        let mut ap_hits = 0usize;
        for _ in 0..8 {
            for x in &mut buf { *x = rng.normal() * sigma; }
            synth_ft8_24k(&tones_qso, 1100.0, 0.50, amp_for_snr(-20.0), &mut buf);
            for (d, &v) in pcm.iter_mut().zip(&buf) { *d = v.clamp(-32767.0, 32767.0) as i16; }
            rx.clear_persist();
            rx.reset();
            for chunk in pcm.chunks(480) { rx.push_samples(chunk); }
            let mut out = [Decoded::EMPTY; MAX_DECODED];
            let n = rx.finish_slot_with_ap(&mut out, false, ap_qso);
            if out[..n].iter().any(|d| d.payload == p_qso) { ap_hits += 1; }
        }
        assert!(ap_hits >= 5, "expected AP QSO to recover -20 dB replies (>=5/8), got {ap_hits}/8");

        // 2. Multi-slot LLR combining: feed 3 independent noise realizations of a weak -20 dB CQ
        let p_cq = msg::pack_standard(b"CQ", b"W1AW", b"FN31").unwrap();
        let tones_cq = encode_tones(&p_cq);
        let ap_idle = ApContext { my_packed: 0, peer_packed: 0, parity: 1, band_tag: 2, calling_cq: false, center_hz: 0 };
        rx.clear_persist();
        let mut combined_hit = false;
        for _rep in 0..3 {
            for x in &mut buf { *x = rng.normal() * sigma; }
            synth_ft8_24k(&tones_cq, 1250.0, 0.48, amp_for_snr(-20.0), &mut buf);
            for (d, &v) in pcm.iter_mut().zip(&buf) { *d = v.clamp(-32767.0, 32767.0) as i16; }
            rx.reset();
            for chunk in pcm.chunks(480) { rx.push_samples(chunk); }
            let mut out = [Decoded::EMPTY; MAX_DECODED];
            let n = rx.finish_slot_with_ap(&mut out, false, ap_idle);
            if out[..n].iter().any(|d| d.payload == p_cq) {
                combined_hit = true;
                break;
            }
        }
        assert!(combined_hit, "expected multi-slot LLR + CQ AP combining to decode repeated -20 dB CQ within 3 slots");

        // 3. Pure-noise false alarm guard with full AP QSO + multi-slot active (20 empty slots)
        rx.clear_persist();
        let mut fa = 0usize;
        for slot in 0..20 {
            for x in &mut buf { *x = rng.normal() * sigma; }
            for (d, &v) in pcm.iter_mut().zip(&buf) { *d = v.clamp(-32767.0, 32767.0) as i16; }
            rx.reset();
            for chunk in pcm.chunks(480) { rx.push_samples(chunk); }
            let mut out = [Decoded::EMPTY; MAX_DECODED];
            let ctx = ApContext { parity: (slot & 1) as u8, ..ap_qso };
            fa += rx.finish_slot_with_ap(&mut out, false, ctx);
        }
        assert_eq!(fa, 0, "AP + multi-slot produced {fa} false alarms on 20 pure-noise slots!");
    }

    #[test]
    fn shiftable_window_decodes_upper_passband_2300hz() {
        let p = msg::pack_standard(b"CQ", b"W6FF", b"CM87").unwrap();
        let tones = encode_tones(&p);
        let mut buf = std::vec![0.0f64; 345_600];
        let mut rng = Rng(0x51A7_2300);
        let sigma = 1_800.0;
        let amp_for_snr = |snr_db: f64| sigma * (2.0 * (2500.0 / 12_000.0) * 10.0f64.powf(snr_db / 10.0)).sqrt();
        for x in &mut buf { *x = rng.normal() * sigma; }
        synth_ft8_24k(&tones, 2300.0, 0.50, amp_for_snr(-16.0), &mut buf);
        let pcm: std::vec::Vec<i16> = buf.iter().map(|&v| v.clamp(-32767.0, 32767.0) as i16).collect();

        let mut rx = Ft8Receiver::new();
        rx.set_center_hz(2000); // shifts 1,600 Hz window to 1,200..2,800 Hz
        for chunk in pcm.chunks(480) { rx.push_samples(chunk); }
        let mut out = [Decoded::EMPTY; MAX_DECODED];
        let n = rx.finish_slot(&mut out);
        assert_eq!(n, 1, "expected 2300 Hz signal to decode with shifted window");
        assert_eq!(out[0].payload, p);
        assert!((out[0].audio_hz as i32 - 2300).abs() <= 10, "got {} Hz", out[0].audio_hz);
    }
}
