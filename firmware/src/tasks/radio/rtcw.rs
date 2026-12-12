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
const SI_CW_BW_CODES: [u8; 6] = [4, 5, 0, 1, 2, 3];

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
}

impl Radio {
    /// Enter, retune, or exit RTCW/RTSSB mode (`SI4732` below 30 MHz; Dual-BK4829 Internal BFO at `>= 30 MHz`).
    pub(super) async fn rtcw_rx(&mut self, dial: Freq10, rx_corr_hz: i16, bw_idx: u8, agc_idx: u8, nr_idx: u8, lsb: bool, on: bool) {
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
                let _ = broadcast(&mut self.si, BroadcastCmd::Off, self.si_opts).await;
                self.tuned = [None; 2];
                self.live.mode = ModeLive::Off;
                let f = self.slots[self.active as usize].freq;
                let mut s = Steps::default();
                let _ = self.path.rx(Rx::Bk(Sel::rx(f)), Cause::HfReceiver, now_ms() as u32, &mut s);
                self.run(&s).await;
                log(b"rtcw off", 0);
            }
            return;
        }
        #[cfg(feature = "tx")]
        if dial >= mhz(30) {
            if self.si.mode().is_some() {
                let _ = broadcast(&mut self.si, BroadcastCmd::Off, self.si_opts).await;
            }
            // Place BFO at `dial` (`-1500 Hz` below AM center for USB, `+1500 Hz` above AM center for LSB)
            // so the full 0–3.0 kHz panafall & voice/CW passband beat cleanly into `PA2` + speaker.
            let rx_freq = if lsb { dial.saturating_sub(150) } else { dial.saturating_add(150) };
            let off_hz = if lsb { 1500i16 } else { -1500i16 };
            let reg36 = super::rad950::default_bfo_reg36(rx_freq);
            let ok = self.bfo_on(rx_freq, off_hz, reg36, true).await;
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
            });
            self.rtcw_poll();
            return;
        }
        #[cfg(feature = "tx")]
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        for n in 0..2u8 {
            self.tune_chip(n, None).await;
        }
        let mut s = Steps::default();
        let _ = self.path.rx(Rx::Si, Cause::HfReceiver, now_ms() as u32, &mut s);
        self.run(&s).await;
        let ok = self.si_ssb_rtcw(dial, rx_corr_hz, bw_idx, agc_idx, nr_idx, lsb).await;
        if ok.is_ok() {
            speaker(true);
        }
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
        });
        self.rtcw_poll();
    }

    async fn si_ssb_rtcw(&mut self, dial: Freq10, rx_corr_hz: i16, bw_idx: u8, agc_idx: u8, nr_idx: u8, lsb: bool) -> Result<(), si4732::Error> {
        use si4732::prop;
        let usb = !lsb;
        let (khz, _usb, base_bfo) = ferrite_core::ssb::tune(dial, usb, false);
        let bfo = (base_bfo as i32 + rx_corr_hz as i32).clamp(-16_000, 16_000) as i16;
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
        let cfg = si4732::SsbConfig {
            audio_bw: SI_CW_BW_CODES[(bw_idx as usize).min(SI_CW_BW_CODES.len() - 1)],
            sideband_cutoff: 1,
            avc_divider: avc_div,
            avc: true,
            soft_mute_snr: nr_atten > 0,
            afc_off: true,
        };
        self.si.set_property(prop::SSB_MODE, cfg.bits(), d)?;
        self.si.set_property(prop::AM_AVC_MAX_GAIN, avc_gain, d)?;
        self.si.set_property(prop::AM_SOFT_MUTE_MAX_ATTENUATION, nr_atten, d)?;
        self.si.agc(SiOpts::agc_index(self.si_opts.am_agc, 37), d)?;
        self.si.volume(SI_VOLUME, d)?;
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

    pub(super) fn rtcw_poll(&mut self) {
        let Some(r) = self.rtcw else { return };
        let rssi = if r.rx_ready && !r.tx_active {
            #[cfg(feature = "tx")]
            if let Some(b) = self.bfo {
                self.chip(b.rx_chip).rssi_dbm()
            } else {
                match self.si.rsq(&mut BusyDelay) {
                    Ok(q) => q.rssi as i16 - 107 - SI_FRONT_DB,
                    Err(_) => -127,
                }
            }
            #[cfg(not(feature = "tx"))]
            match self.si.rsq(&mut BusyDelay) {
                Ok(q) => q.rssi as i16 - 107 - SI_FRONT_DB,
                Err(_) => -127,
            }
        } else {
            -127
        };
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
        let key_down = crate::chan::RTCW_KEY_DOWN.load(core::sync::atomic::Ordering::Relaxed);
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
        if !on {
            self.rtcw_tx_stop().await;
            return;
        }
        let Some(run) = self.rtcw else { return };
        if run.tx_active {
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
        if self.path.rx(Rx::Bk(Sel::rx(f)), Cause::HfReceiver, now, &mut st).is_err() {
            self.rtcw_restore_rx().await;
            self.refuse(RTCW_SLOT, Refusal::Locked);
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
        // Re-enable speaker amp while SI4732 stays muted so DAC1 700 Hz CW sidetone is audible during live TX.
        speaker(true);
        if let Some(r) = self.rtcw.as_mut() {
            r.tx_active = true;
            r.pa_target = pa;
            r.pa_cur = 0;
            r.pa_reg36 = pa_reg36;
        }
        self.rtcw_poll();
    }

    pub(super) async fn rtcw_tx_stop(&mut self) {
        let Some(run) = self.rtcw else { return };
        if !run.tx_active {
            return;
        }
        crate::hal::pa::zero();
        let now = now_ms() as u32;
        let mut cfg = self.tx_cfg();
        (cfg.end_tone, cfg.tail, cfg.cw_id) = (false, false, false);
        let mut st = Steps::default();
        self.tx.seq.release(&cfg, &mut self.path, now, &mut st);
        self.run(&st).await;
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
            let _ = self.bfo_on(rx_freq, off_hz, reg36, true).await;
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
            let _ = self.si.volume(SI_VOLUME, d);
            let _ = self.si.mute(false, d);
        } else {
            let _ = self.si_ssb_rtcw(run.dial, run.rx_corr_hz, run.bw_idx, run.agc_idx, run.nr_idx, run.lsb).await;
        }
        speaker(true);
    }
}
