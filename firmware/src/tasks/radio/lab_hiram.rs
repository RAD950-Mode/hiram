//! Hiram Lab v1 (`flavour-hiram`): reusable dual-BK4829 internal RF laboratory engine.
//!
//! All four instruments (`RfGen`, `Sweep`, `ModScope`, `RxDiag`) operate strictly at internal
//! flea power (`DAC2 = 0 V`, external PA off, T/R relay unmoved, zero TX path pins), making them
//! 100% hardware-safe with or without an antenna and never triggering `TX-43` UART4 lockout.
//! Every exit path restores `REG_10..=REG_14` (`BK_AGC_DEFAULT`) and `REG_7D` (`0xE93A` / saved).

use super::{now_ms, speaker, Radio};
use bk4829::AfOut;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_time::Timer;
use ferrite_core::freq::mhz;
use ferrite_core::lab::{
    analyze_stored_sine, analyze_stored_step, fixed_agc_word, pool_finish_lab, pool_owner,
    pool_release_lab, publish_summary, read_pcm, read_req, set_status, sin_turns, write_pcm,
    write_sweep_pt, LabKind, LabModSrc, LabStatus, LabSummary, BK_AGC_DEFAULT, LAB_PCM_FS_HZ,
    LAB_PCM_LEN, LAB_STEP_AT, LAB_SWEEP_MAX, POOL_LAB_RUNNING, POOL_VOICE,
};
use ferrite_core::path::{Cause, Rx, Sel, Steps};
use ferrite_radio::chip as radio_chip;

static LAB_SEQ: AtomicU32 = AtomicU32::new(0);

impl Radio {
    #[inline(never)]
    pub(super) fn lab_stop_sync(&mut self) {
        if self.lab_gen_mask == 0 {
            return;
        }
        crate::hal::pa::zero();
        for n in 0..2u8 {
            if self.lab_gen_mask & (1 << n) != 0 {
                let bk = self.chip(n);
                bk.write(0x51, 0x0000);
                bk.write(0x70, 0x0000);
                bk.tx_off();
                bk.af_out(AfOut::Mute);
            }
        }
        self.lab_gen_mask = 0;
        self.sleep_both_bk(false);
    }

    #[inline(never)]
    fn lab_tx_flea(&mut self, chip: u8, freq: u32, reg36: u16) {
        let w = self.sqcal.rx_word(freq);
        let bk = self.chip(chip);
        bk.af_out(AfOut::Mute);
        bk.tx_start();
        bk.set_freq(w * 10);
        bk.subtone_off();
        bk.write(0x70, 0x0000);
        bk.write(bk4829::reg::PA, reg36);
        bk.tx_on(bk4829::tx::Source::Tones, true);
    }

    #[inline(never)]
    fn lab_rx_setup(&mut self, rx: u8, freq: u32, flat_audio: bool) {
        let rx_setup = radio_chip::RxSetup {
            freq: self.sqcal.rx_word(freq),
            narrow: false,
            am: false,
            rx_tone: 0,
            rx_tail: false,
            data: false,
            voice_off: 0,
        };
        radio_chip::tune_rest(&mut self.chip(rx), &rx_setup);
        radio_chip::rx_data(&mut self.chip(rx), (true, true)); // REG_28 noise gate OFF + REG_73 AFC OFF
        let bk = self.chip(rx);
        if flat_audio {
            bk.write(0x2B, 0x0700);
            bk.rf_filter(bk4829::RfFilter::WIDE_25K);
            bk.set_af_gain(bk4829::AfGain::LAB_FLAT);
            bk.af_out(AfOut::Normal);
        } else {
            bk.af_out(AfOut::Mute);
        }
    }

    #[inline(never)]
    fn lab_apply_rx_agc_7d(&mut self, rx: u8, agc_idx: u8, reg7d_hi: u8, saved_7d: u16) -> u8 {
        let bk = self.chip(rx);
        if let Some(w) = fixed_agc_word(agc_idx) {
            for r in 0x10u8..=0x14 {
                bk.write(r, w);
            }
        } else {
            for (i, &w) in BK_AGC_DEFAULT.iter().enumerate() {
                bk.write(0x10 + i as u8, w);
            }
        }
        let eff_hi = if reg7d_hi == 0xFF { (saved_7d >> 8) as u8 } else { reg7d_hi };
        if reg7d_hi != 0xFF {
            bk.write(0x7D, ((eff_hi as u16) << 8) | (saved_7d & 0x00FF));
        }
        eff_hi
    }

    #[inline(never)]
    fn lab_teardown(&mut self, tx: u8, rx: u8, saved_7d: u16) {
        {
            let bk = self.chip(tx);
            bk.write(0x70, 0x0000);
            bk.tx_off();
            bk.af_out(AfOut::Mute);
        }
        {
            let bk = self.chip(rx);
            for (i, &w) in BK_AGC_DEFAULT.iter().enumerate() {
                bk.write(0x10 + i as u8, w);
            }
            bk.write(0x7D, saved_7d);
            bk.af_out(AfOut::Mute);
        }
        radio_chip::rx_data(&mut self.chip(rx), (false, false));
        self.data_rx = [None; 2];
        self.sleep_both_bk(false);
    }

    fn lab_avg_rssi(&mut self, rx: u8) -> u16 {
        let mut sum = 0u32;
        for _ in 0..8 {
            sum += (self.chip(rx).read(0x67) & 0x01FF) as u32;
        }
        ((sum + 4) / 8) as u16
    }

    /// Synchronous 6 kHz / 12 kHz ModScope capture + DC-centering + DSP analysis (0 B async state-machine overhead).
    #[inline(never)]
    fn lab_capture_pass(
        &mut self,
        tx: u8,
        pass: u8,
        src: LabModSrc,
        exp: u8,
        fs_hz: u32,
        upd_12k: bool,
        phase_8: u8,
        mod_hz: u16,
        dev_word: u16,
        sum: &mut LabSummary,
    ) {
        let pre: usize = if src == LabModSrc::Reg40Sine {
            if fs_hz > LAB_PCM_FS_HZ { 48 } else { 24 }
        } else {
            0
        };
        let dev = (dev_word & 0xFF).clamp(1, 120) as i32;
        let phi0 = (phase_8 & 7) as f32 * 0.125;
        let df = mod_hz as f32 / fs_hz as f32;
        let reg30_on = self.chip(tx).read(bk4829::reg::POWER);
        // For `Reg30Blank`: mod_hz lo = blank_ticks (0..=48), hi = signed flip_off (-128..=127);
        // dev_word lo = pulse_dev (0 = REG_30 blank alone), hi = pulse_ticks (0 -> 4, 0xFF -> step).
        let blank_ticks = (mod_hz & 0xFF) as usize;
        let flip_off = ((mod_hz >> 8) as u8) as i8 as isize;
        let flip_at = ((LAB_STEP_AT as isize) + flip_off).max(4) as usize;
        let pulse_dev = (dev_word & 0xFF) as i32;
        let pulse_hi = (dev_word >> 8) as u8;
        let pulse_ticks: usize = if pulse_hi == 0 { 4 } else { pulse_hi as usize };

        // Exact DWT cycle-counter pacing (4-8 ns resolution).
        let cyc_per_samp: u32 = (crate::hal::clock::mhz() as u32).saturating_mul(1_000_000) / fs_hz;
        let t0 = crate::hal::time::cycles();
        let mut dc_sum = 0i32;
        for k in 0..(pre + LAB_PCM_LEN) {
            let target = t0.wrapping_add((k as u32).wrapping_mul(cyc_per_samp));
            while (crate::hal::time::cycles().wrapping_sub(target) as i32) < 0 {}
            // Read ADC at a fixed DWT cycle offset BEFORE any conditional SPI write so even/odd
            // 12 kHz ADC / 6 kHz REG_40 ticks never experience alternating SPI-jitter skew.
            if k >= pre {
                let raw = crate::hal::adc::read(crate::hal::adc::CH_PA2) as i16;
                write_pcm(pass, k - pre, raw);
                dc_sum += raw as i32;
            }
            match src {
                LabModSrc::Reg40Sine => {
                    // When capturing ADC at 12 kHz (`fs_hz == 12_000`) with `upd_12k == false`,
                    // update `REG_40` on even ticks only (`6 kHz` DAC/REG_40 rate, `12 kHz` ADC).
                    if fs_hz == LAB_PCM_FS_HZ || upd_12k || (k & 1) == 0 {
                        let m = (128 + (dev as f32 * sin_turns(k as f32 * df + phi0)) as i32).clamp(1, 254) as u8;
                        radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, m);
                    }
                }
                LabModSrc::Reg40Step if k == LAB_STEP_AT => {
                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, (128 + dev).clamp(1, 254) as u8);
                }
                LabModSrc::Reg30Blank => {
                    if blank_ticks > 0 {
                        if k == LAB_STEP_AT {
                            self.chip(tx).write(bk4829::reg::POWER, reg30_on & !0x0008);
                        } else if k == LAB_STEP_AT + blank_ticks {
                            self.chip(tx).write(bk4829::reg::POWER, reg30_on);
                        }
                    }
                    if pulse_dev > 0 {
                        if k == flip_at {
                            radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, (128 + pulse_dev).clamp(1, 254) as u8);
                        } else if pulse_hi != 0xFF && k == flip_at + pulse_ticks {
                            radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, 128);
                        }
                    }
                }
                _ => {}
            }
        }
        if src == LabModSrc::Reg30Blank {
            self.chip(tx).write(bk4829::reg::POWER, reg30_on);
            radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, 128);
        }
        let dc = (dc_sum / LAB_PCM_LEN as i32) as i16;
        for i in 0..LAB_PCM_LEN {
            write_pcm(pass, i, read_pcm(pass, i).saturating_sub(dc));
        }
        if matches!(src, LabModSrc::Reg40Step | LabModSrc::Reg30Blank) {
            let st = analyze_stored_step(pass, fs_hz, LAB_STEP_AT);
            if pass == 0 {
                sum.a1_1f_x10 = st.amp_x10;
                sum.step_rise_us = st.rise_us;
                sum.step_settle_us = st.settle_us;
            } else {
                sum.a1_3f_x10 = st.amp_x10;
                if st.amp_x10 >= sum.a1_1f_x10 {
                    sum.step_rise_us = st.rise_us;
                    sum.step_settle_us = st.settle_us;
                }
            }
        } else {
            let m = analyze_stored_sine(pass, fs_hz, mod_hz);
            if pass == 0 {
                sum.a1_1f_x10 = m.a1_x10;
                sum.snr_1f_db10 = m.snr_db10;
                sum.thd_1f_x100 = m.thd_x100;
            } else {
                sum.a1_3f_x10 = m.a1_x10;
                sum.snr_3f_db10 = m.snr_db10;
                sum.thd_3f_x100 = m.thd_x100;
            }
        }
    }

    #[inline(never)]
    fn lab_pa2_rms10() -> u16 {
        let mut s0 = 0i32;
        let mut s2 = 0i64;
        for _ in 0..32 {
            let v = crate::hal::adc::read(crate::hal::adc::CH_PA2) as i32;
            s0 += v;
            s2 += (v * v) as i64;
        }
        let var = (s2 - ((s0 as i64 * s0 as i64) / 32)).max(0) as u32;
        let v100 = var.saturating_mul(100) / 32;
        let mut rms10 = 0u32;
        let mut bit = 1u32 << 30;
        let mut rem = v100;
        while bit > rem { bit >>= 2; }
        while bit != 0 {
            if rem >= rms10 + bit { rem -= rms10 + bit; rms10 = (rms10 >> 1) + bit; }
            else { rms10 >>= 1; }
            bit >>= 2;
        }
        rms10.min(65535) as u16
    }

    /// Entry point for `RadioCmd::HiramLab(gen)`.
    #[inline(never)]
    pub(super) async fn hiram_lab_cmd(&mut self, _gen: u8) {
        let (_g, req) = read_req();
        let kind = LabKind::from_u8(req.kind);
        let next_seq = || LAB_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1);

        #[cfg(feature = "hiram-sat-flight")]
        if !crate::chan::FLIGHT_RF_ALLOWED.load(Ordering::SeqCst) {
            pool_finish_lab(false);
            publish_summary(&LabSummary {
                seq: next_seq(),
                kind: req.kind,
                status: LabStatus::Error as u8,
                ..LabSummary::default()
            });
            return;
        }

        // 1. Check busy/keyed state FIRST before touching PA, chips, or any active TX!
        if self.path.keyed().is_some() || self.afsk_bk_on() {
            pool_finish_lab(false);
            publish_summary(&LabSummary {
                seq: next_seq(),
                kind: req.kind,
                status: LabStatus::Error as u8,
                ..LabSummary::default()
            });
            return;
        }

        // 2. Safe to tear down any prior Lab flea-power generator now that no other TX owns the radio.
        self.lab_stop_sync();

        if kind == LabKind::Idle {
            pool_release_lab();
            publish_summary(&LabSummary { seq: next_seq(), ..LabSummary::default() });
            return;
        }

        // 3. Verify both chips are alive and `SHARED_512` is not owned by USB Voice preload/TX.
        let needs_pool = matches!(kind, LabKind::Sweep | LabKind::ModScope | LabKind::RxDiag);
        let pool_bad = if needs_pool {
            pool_owner() != POOL_LAB_RUNNING
        } else {
            pool_owner() == POOL_VOICE
        };
        if self.chips != 0b11 || pool_bad {
            pool_finish_lab(false);
            publish_summary(&LabSummary {
                seq: next_seq(),
                kind: req.kind,
                status: LabStatus::Error as u8,
                ..LabSummary::default()
            });
            return;
        }

        crate::hal::pa::zero();
        self.subhz_stop().await;
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        speaker(false);
        set_status(LabStatus::Running);

        let tx = match req.tx_chip {
            0 => 0,
            1 => 1,
            _ => Sel::tx(req.freq.max(mhz(18))).chip(),
        };
        let rx = 1 - tx;
        let reg36 = if req.reg36 == 0 { 0x0057 } else { req.reg36 };

        self.ldo_on(tx);
        self.ldo_on(rx);
        Timer::after_millis(20).await;

        let mut sum = LabSummary {
            seq: 0,
            kind: kind as u8,
            status: LabStatus::Done as u8,
            tx_chip: tx,
            rx_chip: rx,
            agc_idx: req.agc_idx,
            mode: req.mode,
            ..LabSummary::default()
        };

        match kind {
            LabKind::RfGen => {
                let f1 = req.freq.clamp(mhz(18), mhz(1250));
                let src = LabModSrc::from_u8(req.mode);
                self.lab_tx_flea(tx, f1, reg36);
                if src == LabModSrc::Tone1 {
                    let bk = self.chip(tx);
                    bk.write(0x71, bk4829::tone_word(req.mod_hz.clamp(100, 3_500) as u32));
                    bk.write(0x70, 0x8000 | (((req.dev_word as u8).clamp(1, 127) as u16) << 8));
                }
                self.lab_gen_mask = 1 << tx;
                if src == LabModSrc::DualTone && req.param_u32 >= mhz(18) && req.param_u32 <= mhz(1250) {
                    self.lab_tx_flea(rx, req.param_u32, reg36);
                    self.lab_gen_mask |= 1 << rx;
                }
                sum.start_freq = f1;
                sum.step_10hz = req.param_u32;
            }
            LabKind::Sweep => {
                let start = req.freq.clamp(mhz(18), mhz(1250));
                let step = req.param_u32.max(100);
                let n_pts = req.count.clamp(1, LAB_SWEEP_MAX as u8);
                let rx_path_on = (req.mode & 0x80) != 0;
                let harm_1: u32 = match req.mode & 0x7F { 2 => 2, 3 => 3, _ => 1 };
                if rx_path_on {
                    let mut st = Steps::default();
                    if self.path.rx(Rx::Bk(Sel::rx(start)), Cause::ActiveSlot, now_ms() as u32, &mut st).is_ok() {
                        self.run(&st).await;
                    }
                }
                let saved_7d = self.chip(rx).read(0x7D);
                self.lab_rx_setup(rx, start, false);
                sum.reg7d_hi = self.lab_apply_rx_agc_7d(rx, req.agc_idx, req.reg7d_hi, saved_7d);
                self.lab_tx_flea(tx, start, reg36);
                Timer::after_millis(10).await;

                let mut min_r = u16::MAX;
                let mut max_r = 0u16;
                for i in 0..n_pts {
                    let f = start.saturating_add((i as u32).saturating_mul(step)).min(mhz(1250));
                    let wt = self.sqcal.rx_word(f);
                    let bkt = self.chip(tx);
                    bkt.set_freq(wt * 10);
                    bkt.tx_on(bk4829::tx::Source::Tones, true);

                    let wr1 = self.sqcal.rx_word(f.saturating_mul(harm_1).min(mhz(1250)));
                    let bkr = self.chip(rx);
                    bkr.set_freq(wr1 * 10);
                    bkr.rx_on();
                    Timer::after_millis(4).await;
                    let r1 = self.lab_avg_rssi(rx);
                    let r13 = self.chip(rx).read(0x13);
                    sum.reg13_last = r13;

                    let r2 = if f <= mhz(625) {
                        let wr2 = self.sqcal.rx_word(f.saturating_mul(2));
                        let bkr2 = self.chip(rx);
                        bkr2.set_freq(wr2 * 10);
                        bkr2.rx_on();
                        Timer::after_millis(4).await;
                        self.lab_avg_rssi(rx)
                    } else {
                        0
                    };
                    write_sweep_pt(i as usize, r1, r2, r13);
                    if r1 < min_r {
                        min_r = r1;
                        sum.min_idx = i;
                    }
                    if r1 > max_r {
                        max_r = r1;
                        sum.max_idx = i;
                    }
                }
                self.lab_teardown(tx, rx, saved_7d);
                if rx_path_on {
                    let mut st = Steps::default();
                    self.path.safe(now_ms() as u32, &mut st);
                    self.run(&st).await;
                }
                sum.n_pts = n_pts;
                sum.mode = (harm_1 as u8) | if rx_path_on { 0x80 } else { 0 };
                sum.min_rssi = if min_r == u16::MAX { 0 } else { min_r };
                sum.max_rssi = max_r;
                sum.start_freq = start;
                sum.step_10hz = step;
            }
            LabKind::ModScope => {
                let f_tx = req.freq.clamp(mhz(18), mhz(520));
                let src = LabModSrc::from_u8(req.mode);
                let exp: u8 = match req.count & 0x03 { 1 => 7, 2 => 6, _ => 8 };
                let phase_8 = (req.count >> 2) & 0x07;
                let fs_12k = (req.count & 0x80) != 0;
                let upd_12k = (req.count & 0x40) != 0;
                let fs_hz = if fs_12k { LAB_PCM_FS_HZ * 2 } else { LAB_PCM_FS_HZ };
                let mod_hz = if src == LabModSrc::Reg30Blank {
                    req.mod_hz
                } else if req.mod_hz == 0 {
                    1_000
                } else {
                    req.mod_hz.clamp(150, if fs_12k { 4_500 } else { 2_500 })
                };
                // Reconciled BK4829 floating-point REG_40 pedestal (`(256 + 128) * step_1e4 >> shift`),
                // scaled BEFORE rounding to 10 Hz (`exp=8 -> 867`, `exp=7 -> 433`, `exp=6 -> 217` at slope=3612).
                let slope = crate::chan::REG40_SLOPE_1E4
                    .load(Ordering::Relaxed)
                    .clamp(2_500, 5_000);
                let step_1e4 = ferrite_core::uft8::polar_phys::polar_exp8_step_1e4(slope) as u64;
                let shift: u32 = match exp { 7 => 1, 6 => 2, _ => 0 };
                let off_hz = (((256u64 + 128) * step_1e4) >> shift).saturating_add(5_000) / 10_000;
                let ped: u32 = ((off_hz + 5) / 10) as u32;
                let harm_hi: u32 = if f_tx <= mhz(415) { 3 } else { 2 };
                let saved_7d = self.chip(rx).read(0x7D);
                crate::hal::adc::init();
                crate::hal::adc::fast_ch2();
                self.lab_tx_flea(tx, f_tx, reg36);

                let is_reg40 = matches!(src, LabModSrc::Reg40Sine | LabModSrc::Reg40Step | LabModSrc::Reg30Blank);
                let saved_ft8 = if is_reg40 {
                    let s = radio_chip::ft8_bk_prime(&mut self.chip(tx), 128, false);
                    radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, 128);
                    Some(s)
                } else {
                    let bk = self.chip(tx);
                    bk.write(0x71, bk4829::tone_word(mod_hz as u32));
                    bk.write(0x70, 0x8000 | (((req.dev_word as u8).clamp(1, 127) as u16) << 8));
                    None
                };
                let dev = (req.dev_word & 0xFF).clamp(1, 120) as i32;

                for pass in 0..2u8 {
                    let harm = if pass == 0 { 1 } else { harm_hi };
                    let f_eff = if is_reg40 { f_tx.saturating_add(ped) } else { f_tx };
                    self.lab_rx_setup(rx, f_eff.saturating_mul(harm).min(mhz(1250)), true);
                    sum.reg7d_hi = self.lab_apply_rx_agc_7d(rx, req.agc_idx, req.reg7d_hi, saved_7d);
                    if src == LabModSrc::Reg40Step {
                        radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, (128 - dev).clamp(1, 254) as u8);
                    } else if is_reg40 {
                        let m0 = if src == LabModSrc::Reg30Blank && (req.dev_word >> 8) == 0xFF {
                            (128 - (req.dev_word & 0xFF) as i32).clamp(1, 254) as u8
                        } else {
                            128
                        };
                        radio_chip::ft8_bk_set_m_exp(&mut self.chip(tx), exp, m0);
                    }
                    // Full AF DAC & discriminator settle (two <=35 ms waits stay inside stallcheck 40 ms budget)
                    Timer::after_millis(35).await;
                    Timer::after_millis(35).await;
                    sum.reg13_last = self.chip(rx).read(0x13);
                    self.lab_capture_pass(tx, pass, src, exp, fs_hz, upd_12k, phase_8, mod_hz, req.dev_word, &mut sum);
                }

                if let Some(s) = saved_ft8 {
                    radio_chip::ft8_bk_end(&mut self.chip(tx), &s);
                }
                self.lab_teardown(tx, rx, saved_7d);
                sum.n_pts = harm_hi as u8;
                sum.start_freq = f_tx;
                sum.step_10hz = (mod_hz as u32) | ((exp as u32) << 16);
                if sum.a1_1f_x10 > 0 {
                    sum.ratio_x100 = (((sum.a1_3f_x10 as u32) * 100 + (sum.a1_1f_x10 as u32 / 2))
                        / (sum.a1_1f_x10 as u32))
                        .min(65535) as u16;
                }
            }
            LabKind::RxDiag => {
                let f = if req.freq < mhz(18) { mhz(144) + 20_000 } else { req.freq.min(mhz(1250)) };
                let saved_7d = self.chip(rx).read(0x7D);
                crate::hal::adc::init();
                crate::hal::adc::fast_ch2();
                self.lab_rx_setup(rx, f, true);
                self.lab_tx_flea(tx, f, reg36);
                Timer::after_millis(10).await;

                let mut min_r = u16::MAX;
                let mut max_r = 0u16;
                for idx in 0..10u8 {
                    let agc = (idx % 5) + 1;
                    let hi = if idx < 5 { (saved_7d >> 8) as u8 } else { 0x00 };
                    self.lab_apply_rx_agc_7d(rx, agc, hi, saved_7d);
                    Timer::after_millis(8).await;
                    let rssi = self.lab_avg_rssi(rx);
                    let r13 = self.chip(rx).read(0x13);
                    write_sweep_pt(idx as usize, rssi, Self::lab_pa2_rms10(), r13);
                    if rssi < min_r { min_r = rssi; sum.min_idx = idx; }
                    if rssi > max_r { max_r = rssi; sum.max_idx = idx; }
                }
                self.lab_teardown(tx, rx, saved_7d);
                sum.reg7d_hi = (saved_7d >> 8) as u8;
                sum.n_pts = 10;
                sum.min_rssi = if min_r == u16::MAX { 0 } else { min_r };
                sum.max_rssi = max_r;
                sum.start_freq = f;
            }
            LabKind::Idle => {}
        }

        if needs_pool {
            pool_finish_lab(true);
        }
        sum.seq = next_seq();
        publish_summary(&sum);
    }
}
