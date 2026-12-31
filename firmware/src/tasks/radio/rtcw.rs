//! RTCW ("Radtel CW") radio-task path: SI4732 narrow-filter USB receive (`500 Hz` / `1.0 kHz`)
//! and semi-break-in BK4829 CW transmit with smooth `DAC2` PA envelope ramping.

use super::*;
use embassy_time::Timer;
use ferrite_core::freq::Freq10;
use ferrite_core::msg::{BroadcastCmd, ModeLive};
use ferrite_core::path::{Cause, Rx, Sel, Steps};
#[cfg(feature = "tx")]
use ferrite_core::txseq::Req;
#[cfg(feature = "tx")]
use ferrite_radio::chip as radio_chip;
use si4732::Sideband;

pub(super) const RTCW_SLOT: u8 = 5;
const SI_FRONT_DB: i16 = 20;

/// SI4732 SSB hardware filter codes ordered by width:
/// `0 = 500 Hz (4)`, `1 = 1.0 kHz (5)`, `2 = 1.2 kHz (0)`, `3 = 2.2 kHz (1)`, `4 = 3.0 kHz (2)`, `5 = 4.0 kHz (3)`.
static SI_CW_BW_CODES: [u8; 6] = [4, 5, 0, 1, 2, 3];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RtcwRun {
    pub dial: Freq10,
    pub rx_corr_hz: i16,
    pub bw_idx: u8,
    pub agc_idx: u8,
    pub nr_idx: u8,
    pub lsb: bool,
    pub rx_ready: bool,
    pub tx_active: bool,
    pub pa_target: u8,
    pub pa_cur: u8,
    pub pa_reg36: u16,
    pub si_cfg_key: u16,
}

/// Single-threaded AGC / adaptive BFO state owned exclusively by `radio::task` (keeps `RtcwRun` and async frames tiny).
struct RtcwAgcState {
    si_agc: ferrite_core::ssb::SiAgcCtrl,
    last_poll_ms: u32,
    bfo_step: u8,
    bfo_hang_ms: u16,
    bfo_decay_ms: u16,
    bfo_last_clips: u32,
}

static mut RTCW_AGC: RtcwAgcState = RtcwAgcState {
    si_agc: ferrite_core::ssb::SiAgcCtrl::new(),
    last_poll_ms: 0,
    bfo_step: 0,
    bfo_hang_ms: 0,
    bfo_decay_ms: 0,
    bfo_last_clips: 0,
};

impl Radio {
    /// Enter, retune, or exit RTCW/RTSSB mode (`SI4732` below 30 MHz; Dual-BK4829 Internal BFO at `>= 30 MHz`).
    pub(super) async fn rtcw_rx(&mut self, dial: Freq10, rx_corr_hz: i16, bw_idx: u8, agc_idx: u8, nr_idx: u8, lsb: bool, on: bool) {
        use core::sync::atomic::Ordering::Relaxed;
        self.seek_cancel();
        #[cfg(feature = "tx")]
        if self.rtcw.is_some_and(|r| r.tx_active) {
            self.rtcw_tx_stop().await;
        }
        if !on {
            if self.rtcw.take().is_some() {
                #[cfg(feature = "tx")]
                if self.bfo.is_some() {
                    self.bfo_stop_sync();
                }
                let _ = self.broadcast(BroadcastCmd::Off).await;
                self.tuned = [None; 2];
                self.live.mode = ModeLive::Off;
                crate::chan::SI_RF_ATTEN_LIVE.store(0, Relaxed);
                let f = self.slots[self.active as usize].freq;
                let mut s = Steps::default();
                let _ = self.path.rx(Rx::Bk(Sel::rx(f)), Cause::HfReceiver, now_ms() as u32, &mut s);
                self.run(&s).await;
                log(b"rtcw off", 0);
            }
            return;
        }
        let now = now_ms() as u32;
        let clips_now = crate::tasks::dsp::AUDIO_CLIPS.load(Relaxed);
        #[cfg(feature = "tx")]
        if dial >= mhz(30) {
            if self.si.mode().is_some() {
                let _ = self.broadcast(BroadcastCmd::Off).await;
            }
            // Place BFO at `dial` (`-1500 Hz` below AM center for USB, `+1500 Hz` above AM center for LSB)
            // so the full 0–3.0 kHz panafall & voice/CW passband beat cleanly into `PA2` + speaker.
            let rx_freq = if lsb { dial.saturating_sub(150) } else { dial.saturating_add(150) };
            let off_hz = if lsb { 1500i16 } else { -1500i16 };
            let prev = self.rtcw;
            let same_bfo = prev.is_some_and(|p| p.rx_ready && p.dial >= mhz(30) && self.bfo.is_some());
            // SAFETY: accessed solely from the single-threaded `radio::task` executor.
            let agc = unsafe { &mut *core::ptr::addr_of_mut!(RTCW_AGC) };
            if !same_bfo {
                agc.bfo_step = 0;
                agc.bfo_hang_ms = 0;
                agc.bfo_decay_ms = 0;
                agc.bfo_last_clips = clips_now;
            }
            agc.si_agc.reset(clips_now);
            agc.last_poll_ms = now;
            let bfo_step = agc.bfo_step;
            let reg36 = bfo_adaptive_reg36(rx_freq, bfo_step);
            let ok = self.bfo_on(BfoOwner::Rtcw, rx_freq, off_hz, reg36, true).await;
            if ok.is_ok() && bfo_step > 0 {
                if let Some(b) = self.bfo {
                    self.chip(b.rx_chip).set_af_gain(bfo_adaptive_af(bfo_step));
                }
            }
            self.rtcw = Some(RtcwRun {
                dial,
                rx_corr_hz: 0,
                bw_idx,
                agc_idx,
                nr_idx,
                lsb,
                rx_ready: ok.is_ok(),
                tx_active: false,
                pa_target: 0,
                pa_cur: 0,
                pa_reg36: 0,
                si_cfg_key: 0xFFFF,
            });
            crate::chan::SI_RF_ATTEN_LIVE.store(bfo_step.saturating_mul(6), Relaxed);
            self.rtcw_poll();
            return;
        }
        #[cfg(feature = "tx")]
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        let prev = self.rtcw;
        let fast_si = prev.is_some_and(|p| p.rx_ready && p.dial < mhz(30))
            && self.si.mode() == Some(SiMode::Ssb);
        if !fast_si {
            for n in 0..2u8 {
                self.tune_chip(n, None).await;
            }
            let mut s = Steps::default();
            let _ = self.path.rx(Rx::Si, Cause::HfReceiver, now, &mut s);
            self.run(&s).await;
        }
        let prev_cfg_key = if fast_si { prev.map(|p| p.si_cfg_key) } else { None };
        let cfg_key = ((bw_idx as u16) & 0xF)
            | (((agc_idx as u16) & 0xF) << 4)
            | (((nr_idx as u16) & 0xF) << 8)
            | ((lsb as u16) << 12);
        let ok = self.si_ssb_rtcw(dial, rx_corr_hz, bw_idx, agc_idx, nr_idx, lsb, prev_cfg_key).await;
        if ok.is_ok() && !fast_si {
            speaker(true);
        }
        // SAFETY: accessed solely from the single-threaded `radio::task` executor.
        let agc = unsafe { &mut *core::ptr::addr_of_mut!(RTCW_AGC) };
        if !fast_si {
            agc.si_agc.reset(clips_now);
            let manual = crate::chan::SI_RF_ATTEN_REQ.load(Relaxed);
            if manual > 0 {
                let _ = agc.si_agc.step(0, clips_now, 0, 0, agc_idx, manual);
            }
            crate::chan::SI_RF_ATTEN_LIVE.store(agc.si_agc.atten_db(), Relaxed);
        }
        agc.last_poll_ms = now;
        agc.bfo_step = 0;
        self.rtcw = Some(RtcwRun {
            dial,
            rx_corr_hz,
            bw_idx,
            agc_idx,
            nr_idx,
            lsb,
            rx_ready: ok.is_ok(),
            tx_active: false,
            pa_target: 0,
            pa_cur: 0,
            pa_reg36: 0,
            si_cfg_key: if ok.is_ok() { cfg_key } else { 0xFFFF },
        });
        self.rtcw_poll();
    }

    #[allow(clippy::too_many_arguments)]
    async fn si_ssb_rtcw(
        &mut self,
        dial: Freq10,
        rx_corr_hz: i16,
        bw_idx: u8,
        agc_idx: u8,
        nr_idx: u8,
        lsb: bool,
        prev_cfg_key: Option<u16>,
    ) -> Result<(), si4732::Error> {
        use core::sync::atomic::Ordering::Relaxed;
        use si4732::prop;
        let usb = !lsb;
        let was_ssb = self.si.mode() == Some(SiMode::Ssb);
        let (khz, _usb, bfo) = ferrite_core::ssb::tune_sliding(
            if was_ssb { self.ssb_at } else { None },
            dial,
            usb,
            false,
            rx_corr_hz,
        );
        let cfg_key = ((bw_idx as u16) & 0xF)
            | (((agc_idx as u16) & 0xF) << 4)
            | (((nr_idx as u16) & 0xF) << 8)
            | ((lsb as u16) << 12);
        // Ultra-fast glitchless BFO slide: when already powered in SSB, parked on the same `khz` & sideband,
        // and filter/AGC/NR settings are unchanged, write ONLY `SSB_BFO` (< 0.2 ms I2C, zero audio mute/chuff!).
        if was_ssb && self.ssb_at == Some((khz, usb)) && prev_cfg_key == Some(cfg_key) {
            return self.si.bfo(bfo, &mut BusyDelay);
        }
        self.si_ssb_power_up(dial, 2).await?;
        let d = &mut BusyDelay;
        // CW/SSB AGC speed: 0 = FAST, 1 = MED, 2 = SLOW
        let (avc_div, avc_gain) = match agc_idx {
            0 => (0u8, 0x7800u16), // FAST
            1 => (1u8, 0x5800u16), // MED
            _ => (3u8, 0x4000u16), // SLOW
        };
        // SI4732 hardware SNR-based Noise Reduction (soft-mute attenuation: 0 / 6 / 12 / 18 dB)
        let nr_atten: u16 = match nr_idx {
            0 => 0,
            1 => 6,
            2 => 12,
            _ => 18,
        };
        let audio_bw = SI_CW_BW_CODES[(bw_idx as usize).min(SI_CW_BW_CODES.len() - 1)];
        let cfg = si4732::SsbConfig {
            audio_bw,
            sideband_cutoff: ferrite_core::ssb::sideband_cutoff(audio_bw),
            avc_divider: avc_div,
            avc: true,
            soft_mute_snr: nr_atten > 0,
            afc_off: true,
        };
        self.si.set_property(prop::SSB_MODE, cfg.bits(), d)?;
        self.si.set_property(prop::AM_AVC_MAX_GAIN, avc_gain, d)?;
        self.si.set_property(prop::AM_SOFT_MUTE_MAX_ATTENUATION, nr_atten, d)?;
        let manual_atten = crate::chan::SI_RF_ATTEN_REQ.load(Relaxed);
        let init_agc = if manual_atten > 0 {
            Some(manual_atten.min(37))
        } else {
            SiOpts::agc_index(self.si_opts.am_agc, 37)
        };
        self.si.agc(init_agc, d)?;
        self.si.volume(ferrite_core::ssb::SiAgcCtrl::NOMINAL_VOL, d)?;
        self.si.mute(false, d)?;
        if self.ssb_at != Some((khz, usb)) {
            self.si.tune_start(khz, if usb { Sideband::Usb } else { Sideband::Lsb }, d)?;
            let t0 = now_ms();
            while self.si.tune_poll(d)?.is_none() {
                if now_ms() - t0 > SI_TUNE_MAX_MS {
                    return Err(si4732::Error::Timeout);
                }
                Timer::after_millis(10).await;
            }
            self.ssb_at = Some((khz, usb));
        }
        self.si.bfo(bfo, d)
    }

    #[inline(never)]
    pub(super) fn rtcw_poll(&mut self) {
        use core::sync::atomic::Ordering::Relaxed;
        let Some(r) = self.rtcw else { return };
        // SAFETY: accessed solely from the single-threaded `radio::task` executor.
        let agc = unsafe { &mut *core::ptr::addr_of_mut!(RTCW_AGC) };
        let now = now_ms() as u32;
        let dt_ms = now.saturating_sub(agc.last_poll_ms).min(1000) as u16;
        agc.last_poll_ms = now;
        let mut rssi_dbuv: u8 = 0;
        let rssi = if r.rx_ready && !r.tx_active {
            #[cfg(feature = "tx")]
            if let Some(b) = self.bfo {
                self.chip(b.rx_chip).rssi_dbm()
            } else {
                match self.si.rsq(&mut BusyDelay) {
                    Ok(q) => {
                        rssi_dbuv = q.rssi;
                        q.rssi as i16 - 107 - SI_FRONT_DB
                    }
                    Err(_) => -127,
                }
            }
            #[cfg(not(feature = "tx"))]
            match self.si.rsq(&mut BusyDelay) {
                Ok(q) => {
                    rssi_dbuv = q.rssi;
                    q.rssi as i16 - 107 - SI_FRONT_DB
                }
                Err(_) => -127,
            }
        } else {
            -127
        };
        if r.rx_ready && !r.tx_active && dt_ms > 0 {
            let clips = crate::tasks::dsp::AUDIO_CLIPS.load(Relaxed);
            let peak = crate::tasks::dsp::AUDIO_PEAK.load(Relaxed);
            #[cfg(feature = "tx")]
            let in_bfo = self.bfo.is_some();
            #[cfg(not(feature = "tx"))]
            let in_bfo = false;

            if !in_bfo {
                let manual = crate::chan::SI_RF_ATTEN_REQ.load(Relaxed);
                let (rf_upd, vol_upd) = agc.si_agc.step(dt_ms, clips, peak, rssi_dbuv, r.agc_idx, manual);
                if let Some(ov) = rf_upd {
                    let _ = self.si.agc(ov, &mut BusyDelay);
                }
                if let Some(v) = vol_upd {
                    let _ = self.si.volume(v, &mut BusyDelay);
                }
                crate::chan::SI_RF_ATTEN_LIVE.store(agc.si_agc.atten_db(), Relaxed);
            } else {
                #[cfg(feature = "tx")]
                if let Some(mut b) = self.bfo {
                    let d_clips = clips.saturating_sub(agc.bfo_last_clips);
                    agc.bfo_last_clips = clips;
                    let prev_step = agc.bfo_step;
                    let mut step = prev_step;
                    let mut attacked = false;
                    // Drive adaptive BFO step strictly from ADC clips / peak (never raw RSSI, since higher
                    // REG_36 BFO injection raises rx_chip's own RSSI and would self-latch!).
                    if d_clips > 0 || peak >= 26_500 {
                        step = step.saturating_add(1).min(3);
                        agc.bfo_hang_ms = 750;
                        agc.bfo_decay_ms = 0;
                        attacked = true;
                    }
                    if !attacked && step > 0 {
                        if peak >= 19_000 {
                            agc.bfo_hang_ms = agc.bfo_hang_ms.max(400);
                            agc.bfo_decay_ms = 0;
                        } else if agc.bfo_hang_ms > 0 {
                            agc.bfo_hang_ms = agc.bfo_hang_ms.saturating_sub(dt_ms);
                        } else if peak < 15_000 {
                            agc.bfo_decay_ms = agc.bfo_decay_ms.saturating_add(dt_ms);
                            if agc.bfo_decay_ms >= 250 {
                                agc.bfo_decay_ms %= 250;
                                step = step.saturating_sub(1);
                            }
                        }
                    }
                    if step != prev_step {
                        agc.bfo_step = step;
                        let reg36 = bfo_adaptive_reg36(b.freq, step);
                        b.reg36 = reg36;
                        self.bfo = Some(b);
                        self.chip(b.bfo_chip).write(bk4829::reg::PA, reg36);
                        self.chip(b.rx_chip).set_af_gain(bfo_adaptive_af(step));
                    }
                    crate::chan::SI_RF_ATTEN_LIVE.store(agc.bfo_step.saturating_mul(6), Relaxed);
                }
            }
        }
        self.live.mode = ModeLive::Rtcw {
            rx_ready: r.rx_ready,
            tx_active: r.tx_active,
            rssi,
            loading: 255,
        };
    }

    /// Step the smooth `DAC2` CW envelope ramp while semi-break-in TX is latched,
    /// gating the BK4829 internal PA driver (`REG_36` + `REG_30[3]`) off at `pa_cur == 0`
    /// while keeping the VCO/PLL locked for near-zero backwave and chirp-free keying.
    #[cfg(feature = "tx")]
    pub(super) fn rtcw_step_key(&mut self) {
        let Some(r) = self.rtcw.as_mut() else { return };
        if !r.tx_active || r.pa_target == 0 {
            return;
        }
        let mut key_down = crate::chan::RTCW_KEY_DOWN.load(core::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "hiram-sat-flight")]
        if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
            key_down = false;
        }
        let goal = if key_down { r.pa_target } else { 0 };
        if r.pa_cur == goal {
            return;
        }
        let was_zero = r.pa_cur == 0;
        let step = (r.pa_target / 4).max(1);
        let next = if r.pa_cur < goal {
            r.pa_cur.saturating_add(step).min(goal)
        } else {
            r.pa_cur.saturating_sub(step).max(goal)
        };
        r.pa_cur = next;
        let reg36 = r.pa_reg36;
        let chip = self.tx.chip;
        if next == 0 {
            crate::hal::pa::zero();
            if let Some(n) = chip.filter(|&n| self.has(n)) {
                let mut bk = self.chip(n);
                bk.write(bk4829::reg::PA, 0x0000);
                bk.write(bk4829::reg::POWER, 0x81F6); // RF TX buffer + PA gain off, VCO/PLL stays locked
            }
        } else {
            if was_zero {
                if let Some(n) = chip.filter(|&n| self.has(n)) {
                    let mut bk = self.chip(n);
                    bk.write(bk4829::reg::POWER, 0xC1FE); // re-enable internal PA driver before DAC2 ramp
                    bk.write(bk4829::reg::PA, reg36);
                }
            }
            crate::hal::pa::set(next);
        }
    }
}

#[cfg(feature = "tx")]
impl Radio {
    /// Semi-break-in CW TX latch (`on = true`) or release back to SI4732 RX (`on = false`).
    pub(super) async fn rtcw_tx(&mut self, freq: Freq10, power: u8, on: bool) {
        #[cfg(feature = "hiram-sat-flight")]
        let on = on && crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst);
        if !on {
            self.rtcw_tx_stop().await;
            return;
        }
        self.lab_stop_sync();
        let Some(run) = self.rtcw else { return };
        if run.tx_active || crate::chan::RTCW_TX_INHIBIT.load(core::sync::atomic::Ordering::Acquire) {
            return;
        }
        let now = now_ms() as u32;
        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let Some((plan_f, region, extend, _)) = self.tx.plan.take() else {
            self.refuse(RTCW_SLOT, Refusal::Locked);
            return;
        };
        let f = if plan_f != 0 { plan_f } else { freq };
        if !self.ptt_seen_released() {
            self.refuse(RTCW_SLOT, Refusal::PttAtBoot);
            return;
        }
        let power = power.min(2);
        let n = Sel::tx(f).chip();
        if !self.has(n) {
            self.refuse(RTCW_SLOT, Refusal::Locked);
            return;
        }
        let Some(pa) = self.tx.cal.and_then(|c| c.dac(f, power)) else {
            self.refuse(RTCW_SLOT, Refusal::NotCalibrated);
            return;
        };
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        let _ = self.si.mute(true, &mut BusyDelay);
        let _ = self.si.volume(0, &mut BusyDelay);
        speaker(false);
        let mut st = Steps::default();
        if let Err(blocked) = self.path.rx(Rx::Bk(Sel::rx(f)), Cause::HfReceiver, now, &mut st) {
            self.rtcw_restore_rx().await;
            if blocked == ferrite_core::path::Blocked::TooOften {
                // `rtcw_restore_rx` runs `self.run(&s)` which already consumes `take_alarm()` and
                // increments `relay_held` on HF; check once more in case `take_alarm()` wasn't consumed.
                if self.path.take_alarm() {
                    self.live.relay_held = self.live.relay_held.wrapping_add(1);
                }
            } else {
                self.refuse(RTCW_SLOT, Refusal::Locked);
            }
            return;
        }
        self.run(&st).await;

        let req = Req {
            tx: f,
            rx: run.dial,
            kind: TxKind::Data,
            person: false,
            confirmed: false,
            am: false,
            rx_only: false,
            busy: false,
            hf_si: false,
            si_on: false,
            region,
            extend,
            cal_ok: self.tx.cal.is_some(),
            cal_window: self.tx.cal.is_some_and(|c| c.in_window(f)),
            batt_ok: self.battery_ok(),
            power,
        };
        if let Err(why) = self.tx.seq.check(&req, &self.path, now_ms() as u32) {
            self.rtcw_restore_rx().await;
            self.refuse(RTCW_SLOT, why);
            return;
        }

        crate::chan::RF_STATE.fetch_or(crate::chan::RF_BUSY_KEYED, core::sync::atomic::Ordering::Relaxed);
        crate::tasks::gps::pb10_low_now();
        let was_asleep = self.woke[n as usize].is_none();
        self.ldo_on(n);
        if was_asleep {
            Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
        }
        self.tuned[n as usize] = Some((RTCW_SLOT, f));
        self.chip(n).dtmf_rx(false);
        self.tx.narrow = false;
        let setup = self.tx_chip_setup(f, false, 0, true);
        radio_chip::tx_setup(&mut self.chip(n), &setup);
        self.tx.pa = 0; // Start at 0 V; `rtcw_step_key()` ramps DAC2 smoothly on each dit/dah!
        self.tx.fault = false;
        (self.tx.data, self.tx.slot, self.tx.dialled) = (Some(power), RTCW_SLOT, false);
        let mut st = Steps::default();
        if self.tx.seq.key(&req, &mut self.path, now_ms() as u32, &mut st).is_err() {
            self.unkeyed();
            self.rtcw_restore_rx().await;
            return;
        }
        self.run(&st).await;
        if self.tx.fault {
            let mut st = Steps::default();
            self.tx.seq.safe(&mut self.path, now_ms() as u32, &mut st);
            self.run(&st).await;
            self.unkeyed();
            self.rtcw_restore_rx().await;
            self.refuse(RTCW_SLOT, Refusal::Locked);
            return;
        }
        // Pure unmodulated A1A CW carrier: disable TX FM deviation & mic gain after TX-7 readback passes,
        // and gate the internal BK4829 PA driver off while `pa_cur == 0` for near-zero key-up backwave.
        let pa_reg36: u16 = if power == 2 { 0x7F } else { 0x57 };
        {
            let mut bk = self.chip(n);
            bk.mic_gain(0);
            bk.write(bk4829::reg::DEVIATION, 0x0000);
            bk.write(bk4829::reg::PA, 0x0000);
            bk.write(bk4829::reg::POWER, 0x81F6);
        }
        self.tx.chip = Some(n);
        self.live.tx.keyed = true;
        crate::hal::pa::zero();
        // Re-enable speaker amp while SI4732 stays muted so DAC1 CW sidetone is audible during live TX.
        speaker(true);
        if let Some(r) = self.rtcw.as_mut() {
            r.tx_active = true;
            r.pa_target = pa;
            r.pa_cur = 0;
            r.pa_reg36 = pa_reg36;
        }
        crate::chan::RTCW_TX_READY.store(true, core::sync::atomic::Ordering::Release);
        self.rtcw_poll();
    }

    pub(super) async fn rtcw_tx_stop(&mut self) {
        crate::chan::RTCW_TX_READY.store(false, core::sync::atomic::Ordering::Release);
        let Some(run) = self.rtcw else { return };
        if !run.tx_active {
            // A timeout already unkeyed the path. The subsequent UI release still clears TX-25.
            if self.tx.slot == RTCW_SLOT && self.path.keyed().is_none() {
                self.tx.seq.acknowledge_release();
            }
            return;
        }
        crate::hal::pa::zero();
        let now = now_ms() as u32;
        let mut cfg = self.tx_cfg();
        (cfg.end_tone, cfg.tail, cfg.cw_id) = (false, false, false);
        let mut st = Steps::default();
        self.tx.seq.release(&cfg, &mut self.path, now, &mut st);
        self.run(&st).await;
        self.rtcw_tx_finish().await;
    }

    /// Both explicit release and protective cut have already executed their sequencer steps.
    pub(super) async fn rtcw_tx_finish(&mut self) {
        self.tx.data = None;
        self.unkeyed();
        if let Some(r) = self.rtcw.as_mut() {
            r.tx_active = false;
            r.pa_target = 0;
            r.pa_cur = 0;
            r.pa_reg36 = 0;
        }
        self.rtcw_restore_rx().await;
        self.rtcw_poll();
    }

    pub(super) async fn rtcw_restore_rx(&mut self) {
        let Some(run) = self.rtcw else { return };
        if run.dial >= mhz(30) {
            let rx_freq = if run.lsb { run.dial.saturating_sub(150) } else { run.dial.saturating_add(150) };
            let off_hz = if run.lsb { 1500i16 } else { -1500i16 };
            let reg36 = super::rad950::default_bfo_reg36(rx_freq);
            let _ = self.bfo_on(BfoOwner::Rtcw, rx_freq, off_hz, reg36, true).await;
            return;
        }
        let mut s = Steps::default();
        let _ = self.path.rx(Rx::Si, Cause::HfReceiver, now_ms() as u32, &mut s);
        self.run(&s).await;
        // Restore `PA7=PC5=1` (SI4732 SW/SSB LNA path) cleared to `1/0` by `Act::SiInput(false)` during TX.
        si_input(SiMode::Ssb);
        // Fast T/R turnaround: SI4732 stayed powered in SSB during TX, so just unmute + restore volume.
        if self.si.mode() == Some(SiMode::Ssb) {
            let d = &mut BusyDelay;
            let vol = unsafe { (*core::ptr::addr_of!(RTCW_AGC)).si_agc.vol() };
            let _ = self.si.volume(vol, d);
            let _ = self.si.mute(false, d);
        } else {
            let _ = self.si_ssb_rtcw(run.dial, run.rx_corr_hz, run.bw_idx, run.agc_idx, run.nr_idx, run.lsb, None).await;
        }
        speaker(true);
    }
}

/// Adaptive Dual-BK4829 internal BFO `REG_36` schedule (`step = 0..=3`) for strong-signal product-detector
/// linearity (`BFO >> RF`, `DAC2 = 0 V`, zero external TX selects).
#[cfg(feature = "tx")]
fn bfo_adaptive_reg36(freq: Freq10, step: u8) -> u16 {
    if freq < mhz(64) || freq >= mhz(300) {
        match step {
            0 => 0x0040,
            1 => 0x0008,
            2 => 0x009B,
            _ => 0x00BF,
        }
    } else if freq < mhz(200) {
        match step {
            0 => 0x0040,
            1 => 0x009B,
            2 => 0x04BF,
            _ => 0x10BF,
        }
    } else {
        match step {
            0 => 0x0040,
            1 => 0x009B,
            2 => 0x04BF,
            _ => 0x20BF,
        }
    }
}

/// Adaptive BK4829 RX AF gain backoff for Dual-BK4829 BFO mode (`step = 0..=3`).
#[cfg(feature = "tx")]
const fn bfo_adaptive_af(step: u8) -> bk4829::AfGain {
    match step {
        0 => bk4829::AfGain::preset::<63, 15>(),
        1 => bk4829::AfGain::preset::<55, 15>(),
        2 => bk4829::AfGain::preset::<47, 14>(),
        _ => bk4829::AfGain::preset::<39, 13>(),
    }
}
