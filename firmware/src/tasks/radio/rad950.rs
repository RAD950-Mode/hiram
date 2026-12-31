//! RAD950 10 m weak-signal mode: SI4732 USB receive (`AVC ON`, 3.0 kHz filter, `SI_VOLUME = 56`, signed
//! `rx_corr_hz` BFO trim) and, in the `tx` build, BK4829 direct-PLL-stepped 4-FSK transmit (`REG_38/39` +
//! `REG_30` VCO toggle timed by TMR5).

use super::*;

#[cfg(feature = "tx")]
#[inline(never)]
fn signal_tx_done(code: u8) {
    crate::chan::RAD950_TX_DONE.signal(code);
    crate::chan::TERM_WAKE.signal(());
}

/// RAD950's own index in `Radio::tuned` / `tx.slot` (distinct from `HF_SLOT = 3` and `SAT_SLOT = 4`).
#[cfg(feature = "tx")]
pub(super) const RAD950_SLOT: u8 = 5;

/// `aux_dig_tx_finish` end codes: `0` = natural completion, `1` = explicit stop, `2..` = sequencer auto-exit reason
/// (`2` = timeout, `6` = duty-limit Hot, `7` = low Battery).
#[cfg(feature = "tx")]
pub(super) const AUX_END_DONE: u8 = 0;
#[cfg(feature = "tx")]
pub(super) const AUX_END_STOP: u8 = 1;

/// SI4732 front-end LNA gain offset (same as `hf.rs`).
const SI_FRONT_DB: i16 = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Rad950Run {
    pub dial: Freq10,
    pub rx_corr_hz: i16,
    pub rx_bw: u8,
    pub rx_ready: bool,
    pub tx_active: bool,
    pub spk_monitor: bool,
    /// True during `RAD950-60` inter-sub-burst gaps (`:09..:10`..`:39..:40`) while keeping the band relay on `Rx::Bk`.
    pub path_held_bk: bool,
    pub tx_end_ms: u32,
}

impl Radio {
    /// Enter, retune, or exit RAD950/FT8/WSPR mode (`SI4732` USB below 30 MHz; Dual-BK4829 Internal BFO at `>= 30 MHz`).
    pub(super) async fn rad950_rx(&mut self, dial: Freq10, rx_corr_hz: i16, on: bool) {
        self.seek_cancel();
        if !on {
            #[cfg(feature = "tx")]
            if self.rad950.is_some_and(|r| r.tx_active) {
                self.rad950_tx_finish(false).await;
            }
            if self.rad950.take().is_some() {
                speaker(false);
                #[cfg(feature = "tx")]
                if self.bfo.is_some() {
                    self.bfo_stop_sync();
                }
                let _ = self.broadcast(BroadcastCmd::Off).await;
                self.tuned = [None; 2];
                self.live.mode = ModeLive::Off;
                let f = self.slots[self.active as usize].freq;
                let mut s = Steps::default();
                let _ = self.path.rx(Rx::Bk(Sel::rx(f)), Cause::HfReceiver, now_ms() as u32, &mut s);
                self.run(&s).await;
                log(b"rad950 off", 0);
            }
            return;
        }
        let spk_monitor = self.rad950.is_some_and(|r| r.spk_monitor);
        let rx_bw = self.rad950.map_or(1, |r| r.rx_bw);
        // Dual-BK4829 Internal BFO for 6m / 2m / 70cm (`>= 30 MHz`): places BFO at `dial`
        // and RX AM center at `dial + 1,500 Hz` so USB tones (`0..3 kHz`) beat cleanly to `PA2`.
        #[cfg(feature = "tx")]
        if dial >= mhz(30) {
            if self.si.mode().is_some() {
                let _ = self.broadcast(BroadcastCmd::Off).await;
            }
            let rx_freq = dial.saturating_add(150); // +1,500 Hz USB audio passband center
            let reg36 = default_bfo_reg36(rx_freq);
            let ok = self.bfo_on(rx_freq, -1500, reg36, spk_monitor).await;
            let rx_ready = ok.is_ok();
            log(if rx_ready { b"rad950 bfo rx ok, khz " } else { b"rad950 bfo rx FAILED, khz " }, dial / 100);
            self.rad950 = Some(Rad950Run {
                dial,
                rx_corr_hz: 0,
                rx_bw,
                rx_ready,
                tx_active: false,
                spk_monitor,
                path_held_bk: false,
                tx_end_ms: 0,
            });
            speaker(spk_monitor && rx_ready && !self.muted);
            self.rad950_poll();
            return;
        }
        #[cfg(feature = "tx")]
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        // Sleep both BK4829s and mute the speaker while tuning/initializing the SI4732 receive path.
        for n in 0..2u8 {
            self.tune_chip(n, None).await;
        }
        speaker(false);
        let mut s = Steps::default();
        let _ = self.path.rx(Rx::Si, Cause::HfReceiver, now_ms() as u32, &mut s);
        self.run(&s).await;
        let ok = self.si_ssb_rad950(dial, rx_corr_hz, rx_bw).await;
        log(if ok.is_ok() { b"rad950 si rx ok, khz " } else { b"rad950 si rx FAILED, khz " }, dial / 100);
        let rx_ready = ok.is_ok();
        self.rad950 = Some(Rad950Run {
            dial,
            rx_corr_hz,
            rx_bw,
            rx_ready,
            tx_active: false,
            spk_monitor,
            path_held_bk: false,
            tx_end_ms: 0,
        });
        speaker(spk_monitor && rx_ready && !self.muted);
        self.rad950_poll();
    }

    /// Toggle speaker monitor while RAD950 is active so the operator can listen to the HF USB passband.
    pub(super) fn rad950_monitor(&mut self, on: bool) {
        if let Some(r) = self.rad950.as_mut() {
            r.spk_monitor = on;
            speaker(on && r.rx_ready && !r.tx_active && !self.muted);
        }
    }

    /// Instantly update SI4732 SSB hardware roofing filter for RAD950 (`0 = 2.2k`, `1 = 3.0k`, `2 = 4.0k`)
    /// without reloading the SSB patch or interrupting audio.
    #[inline(never)]
    pub(super) fn rad950_set_bw(&mut self, bw: u8) {
        use si4732::prop;
        let clamped = bw.min(2);
        if let Some(r) = self.rad950.as_mut() {
            r.rx_bw = clamped;
            if r.dial < mhz(30) {
                let audio_bw = match clamped {
                    0 => 1, // 2.2 kHz
                    2 => 3, // 4.0 kHz
                    _ => 2, // 3.0 kHz
                };
                let cfg = si4732::SsbConfig {
                    audio_bw,
                    sideband_cutoff: ferrite_core::ssb::sideband_cutoff(audio_bw),
                    avc_divider: 0,
                    avc: true,
                    soft_mute_snr: false,
                    afc_off: true,
                };
                let d = &mut BusyDelay;
                let _ = self.si.set_property(prop::SSB_MODE, cfg.bits(), d);
            }
        }
    }

    /// Tune the SI4732 to USB at `dial` with `AVC ON`, `SI_VOLUME = 56`, and
    /// `SSB_BFO = base_bfo + rx_corr_hz`, honoring `rx_bw` (`2.2 / 3.0 / 4.0 kHz`).
    async fn si_ssb_rad950(&mut self, dial: Freq10, rx_corr_hz: i16, rx_bw: u8) -> Result<(), si4732::Error> {
        use si4732::prop;
        let (khz, _usb, base_bfo) = ferrite_core::ssb::tune(dial, true, false);
        let bfo = (base_bfo as i32 + rx_corr_hz as i32).clamp(-16_000, 16_000) as i16;
        self.si_ssb_power_up(dial, 1).await?;
        let d = &mut BusyDelay;
        let audio_bw = match rx_bw {
            0 => 1, // 2.2 kHz
            2 => 3, // 4.0 kHz
            _ => 2, // 3.0 kHz
        };
        let cfg = si4732::SsbConfig {
            audio_bw,
            sideband_cutoff: ferrite_core::ssb::sideband_cutoff(audio_bw),
            avc_divider: 0,
            avc: true,
            soft_mute_snr: false,
            afc_off: true,
        };
        self.si.set_property(prop::SSB_MODE, cfg.bits(), d)?;
        self.si.set_property(prop::AM_AVC_MAX_GAIN, 0x7800, d)?;
        self.si.set_property(prop::AM_SOFT_MUTE_MAX_ATTENUATION, 0, d)?;
        self.si.agc(SiOpts::agc_index(self.si_opts.am_agc, 37), d)?;
        self.si.mute(false, d)?;
        if self.ssb_at != Some((khz, true)) {
            self.si.tune_start(khz, Sideband::Usb, d)?;
            let t0 = now_ms();
            while self.si.tune_poll(d)?.is_none() {
                if now_ms() - t0 > SI_TUNE_MAX_MS {
                    return Err(si4732::Error::Timeout);
                }
                Timer::after_millis(10).await;
            }
            self.ssb_at = Some((khz, true));
        }
        self.si.bfo(bfo, d)
    }

    /// Periodic poll while RAD950 is active: publishes `ModeLive::Rad950`.
    pub(super) fn rad950_poll(&mut self) {
        let Some(r) = self.rad950 else { return };
        let rssi = if r.rx_ready && !r.tx_active && !r.path_held_bk {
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
        self.live.mode = ModeLive::Rad950 {
            rx_ready: r.rx_ready,
            tx_active: r.tx_active,
            rssi,
            loading: 255,
        };
    }

    /// Abort any in-flight RAD950 burst immediately (PTT takeover, Stop, or mode exit).
    pub(super) async fn rad950_abort(&mut self) {
        #[cfg(feature = "tx")]
        if self.rad950.is_some_and(|r| r.tx_active) {
            self.rad950_tx_finish(false).await;
        } else if self.rad950.is_some_and(|r| r.path_held_bk) {
            if let Some(r) = self.rad950.as_mut() {
                r.path_held_bk = false;
            }
            self.rad950_restore_rx().await;
            self.rad950_poll();
        }
    }

    /// Safety watchdog: if a `RAD950-60` held TX path is not re-keyed within 2 s, restore SI4732 USB RX.
    #[cfg(feature = "tx")]
    pub(super) async fn rad950_release_held_path_if_stale(&mut self) {
        let stale = self.rad950.is_some_and(|r| {
            !r.tx_active && r.path_held_bk && (now_ms() as u32).wrapping_sub(r.tx_end_ms) > 2_000
        });
        if stale {
            if let Some(r) = self.rad950.as_mut() {
                r.path_held_bk = false;
            }
            self.rad950_restore_rx().await;
        }
    }
}

#[cfg(feature = "tx")]
impl Radio {
    /// Transmit the staged `chan::RAD950_TX` tones (`freq`, `power`) via direct BK4829 PLL stepping.
    pub(super) async fn rad950_tx(&mut self, freq: Freq10, power: u8, hold_path: bool) {
        self.digital_tx(freq, power, 0, hold_path, 0).await;
    }

    /// Transmit the staged `chan::FT8_TX` 79-symbol 8-GFSK burst via BK4829 CDCSS + `REG_40` deviation.
    pub(super) async fn ft8_tx(&mut self, freq: Freq10, power: u8, m0: u8) {
        self.digital_tx(freq, power, m0, false, 1).await;
    }

    /// Transmit the staged `chan::WSPR_TX` 162-symbol 4-GFSK burst via BK4829 CDCSS + `REG_40` deviation.
    pub(super) async fn wspr_tx(&mut self, freq: Freq10, power: u8, m0: u8) {
        self.digital_tx(freq, power, m0, false, 2).await;
    }

    #[inline(never)]
    fn clear_key_flags(&mut self) {
        crate::chan::RF_STATE.fetch_and(!crate::chan::RF_BUSY_KEYED, core::sync::atomic::Ordering::Relaxed);
        crate::chan::RAD950_KEYED.store(false, core::sync::atomic::Ordering::Relaxed);
        self.unkeyed();
    }

    /// Shared calibrated real-RF BK4829 data key-up sequence (used by `digital_tx`, `subhz_tx`, and `aux_dig_tx`).
    /// When `cancel_gen != 0`, rechecks `chan::aux_dig_cancelled(cancel_gen)` after RX routing and after the
    /// sleeping-chip wake wait BEFORE touching TX chip setup, `TxSeq::key`, or `Act::ChipTx`, clearing any
    /// early busy flags on cancellation so zero chip transmit actions occur after accepted stop.
    async fn key_bk_data(
        &mut self,
        n: u8,
        f: Freq10,
        rx: Freq10,
        pa: u8,
        power: u8,
        region: ferrite_core::txplan::Region,
        extend: bool,
        cancel_gen: u32,
    ) -> Result<(), (u8, Option<Refusal>)> {
        self.lab_stop_sync();
        let mut st = Steps::default();
        if self.path.rx(Rx::Bk(Sel::rx(f)), Cause::HfReceiver, now_ms() as u32, &mut st).is_err() {
            return Err((7, Some(Refusal::Locked)));
        }
        self.run(&st).await;
        if cancel_gen != 0 && crate::chan::aux_dig_cancelled(cancel_gen) {
            return Err((99, None));
        }
        let req = Req {
            tx: f,
            rx,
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
            return Err((100 + why as u8, Some(why)));
        }
        crate::chan::RF_STATE.fetch_or(crate::chan::RF_BUSY_KEYED, core::sync::atomic::Ordering::Relaxed);
        crate::chan::RAD950_KEYED.store(true, core::sync::atomic::Ordering::Relaxed);
        crate::tasks::gps::pb10_low_now();
        speaker(false);
        let was_asleep = self.woke[n as usize].is_none();
        self.ldo_on(n);
        if was_asleep {
            Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
        }
        if cancel_gen != 0 && crate::chan::aux_dig_cancelled(cancel_gen) {
            self.clear_key_flags();
            return Err((99, None));
        }
        self.tuned[n as usize] = Some((RAD950_SLOT, f));
        self.chip(n).dtmf_rx(false);
        self.tx.narrow = false;
        let setup = self.tx_chip_setup(f, false, 0, true);
        radio_chip::tx_setup(&mut self.chip(n), &setup);
        self.tx.pa = pa;
        self.tx.fault = false;
        (self.tx.data, self.tx.slot, self.tx.dialled) = (Some(power), RAD950_SLOT, false);
        self.live.tx = TxLive {
            keyed: false,
            slot: RAD950_SLOT,
            mic: 0,
            refused: None,
            ..self.live.tx
        };
        let mut st = Steps::default();
        if let Err(why) = self.tx.seq.key(&req, &mut self.path, now_ms() as u32, &mut st) {
            self.clear_key_flags();
            return Err((200 + why as u8, Some(why)));
        }
        self.run(&st).await;
        if self.tx.fault {
            let mut st = Steps::default();
            self.tx.seq.safe(&mut self.path, now_ms() as u32, &mut st);
            self.run(&st).await;
            self.clear_key_flags();
            return Err((8, Some(Refusal::Locked)));
        }
        self.tx.chip = Some(n);
        self.live.tx.keyed = true;
        if cancel_gen != 0 {
            crate::chan::AUX_DIG_ACTIVE_GEN.store(cancel_gen, core::sync::atomic::Ordering::Release);
        }
        Ok(())
    }

    /// Unified BK4829 digital burst transmitter (`kind`: `0` = RAD950, `1` = FT8, `2` = WSPR-2).
    /// Defers taking the 79..162 B tone array until after all `.await` points so the async future & stack stay tiny!
    async fn digital_tx(&mut self, freq: Freq10, power: u8, m0: u8, hold_path: bool, kind: u8) {
        let ready = crate::chan::dig_tx_ready(kind + 1);
        if !ready {
            signal_tx_done(1);
            return;
        }
        let Some(run) = self.rad950 else {
            signal_tx_done(2);
            return;
        };
        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let Some((plan_f, region, extend, _)) = self.tx.plan.take() else {
            self.refuse(RAD950_SLOT, Refusal::Locked);
            signal_tx_done(3);
            return;
        };
        let f = if plan_f != 0 { plan_f } else { freq };
        if !self.ptt_seen_released() {
            self.refuse(RAD950_SLOT, Refusal::PttAtBoot);
            signal_tx_done(4);
            return;
        }
        let power = power.min(2);
        let n = Sel::tx(f).chip();
        if !self.has(n) {
            self.refuse(RAD950_SLOT, Refusal::Locked);
            signal_tx_done(5);
            return;
        }
        let Some(pa) = self.tx.cal.and_then(|c| c.dac(f, power)) else {
            self.refuse(RAD950_SLOT, Refusal::NotCalibrated);
            signal_tx_done(6);
            return;
        };
        // Burst start delay: RAD950 +300 ms, FT8 +450 ms (+500 ms on air), WSPR +950 ms (+1.0 s on air).
        let delay_ms = match kind {
            0 => 300u64,
            1 => 450,
            _ => 950,
        };
        Timer::after_millis(delay_ms).await;
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        let _ = self.si.mute(true, &mut BusyDelay);
        if let Err((code, why)) = self.key_bk_data(n, f, run.dial, pa, power, region, extend, 0).await {
            if let Some(r) = self.rad950.as_mut() {
                r.path_held_bk = false;
            }
            self.rad950_restore_rx().await;
            if let Some(w) = why {
                self.refuse(RAD950_SLOT, w);
            }
            signal_tx_done(code);
            return;
        }
        if let Some(r) = self.rad950.as_mut() {
            r.tx_active = true;
            r.path_held_bk = hold_path;
        }
        self.digital_tx_start_tones(n, kind, m0);
        self.rad950_poll();
    }

    #[inline(never)]
    fn digital_tx_start_tones(&mut self, n: u8, kind: u8, m0: u8) {
        let narrow = self.tx.narrow;
        let Some(t0) = self.dig_live_take_from_chan(kind + 1) else { return };
        match kind {
            0 => self.rad950_live_start_loaded(n),
            1 => {
                let init_m = (m0 as u32 + ((t0 as u64 * afskbk::ft8_step_q8()) >> 8) as u32).min(255) as u8;
                let saved = radio_chip::ft8_bk_prime(&mut self.chip(n), init_m, narrow);
                self.ft8_live_start_loaded(n, m0, saved);
            }
            _ => {
                let init_m = (m0 as u32 + (((t0 as u32) * afskbk::wspr_step_q8() + 128) >> 8)).min(255) as u8;
                let saved = radio_chip::ft8_bk_prime(&mut self.chip(n), init_m, narrow);
                self.wspr_live_start_loaded(n, m0, saved);
            }
        }
    }

    #[inline(never)]
    fn clean_tx_release(&mut self, now: u32) -> Steps {
        let mut cfg = self.tx_cfg();
        (cfg.end_tone, cfg.tail, cfg.cw_id) = (false, false, false);
        let mut st = Steps::default();
        self.tx.seq.release(&cfg, &mut self.path, now, &mut st);
        st
    }

    #[inline(never)]
    pub(super) fn sleep_both_bk(&mut self, tx_off: bool) {
        for n in 0..2u8 {
            if !tx_off || self.has(n) {
                if tx_off {
                    self.chip(n).tx_off();
                }
                radio_chip::sleep_begin(&mut self.chip(n));
                self.chip(n).write(bk4829::reg::LDO, 0x0000);
                self.maybe_awake &= !(1 << n);
                self.woke[n as usize] = None;
                self.rx_set[n as usize] = None;
            }
        }
        self.tuned = [None; 2];
    }

    /// Finish or abort a live RAD950/FT8/WSPR burst, unkey cleanly, and return the RF path to RX.
    pub(super) async fn rad950_tx_finish(&mut self, completed: bool) {
        self.afsk_bk_stop();
        let now = now_ms() as u32;
        let st = self.clean_tx_release(now);
        self.run(&st).await;
        self.tx.data = None;
        crate::chan::RAD950_KEYED.store(false, core::sync::atomic::Ordering::Relaxed);
        self.unkeyed();
        let keep_bk = completed && self.rad950.is_some_and(|r| r.path_held_bk);
        if let Some(r) = self.rad950.as_mut() {
            r.tx_active = false;
            r.path_held_bk = keep_bk;
            r.tx_end_ms = now;
        }
        // Signal TX completion immediately upon unkey (at ~9.3 s) before `rad950_restore_rx()` so the UI
        // always confirms `pending_tx` before the next `:00.00` slot rollover wipes `Engine::pending_tx`.
        signal_tx_done(if completed { 0 } else { 99 });
        if !keep_bk {
            self.rad950_restore_rx().await;
        }
        self.rad950_poll();
        log(if completed { b"rad950 tx done" } else { b"rad950 tx aborted" }, 0);
    }

    /// Complete cleanup after `tx_tick()`'s sequencer unkeyed an active RAD950/FT8/WSPR burst early
    /// (battery sag under load, thermal duty limit, or timeout): clear `RAD950_KEYED` and `tx_active`,
    /// signal the exact `Refusal` code (`200 + why`) to the UI, and restore SI4732/BFO RX immediately.
    pub(super) async fn rad950_tx_sequencer_cut(&mut self, code: u8) {
        self.afsk_bk_stop();
        self.tx.data = None;
        crate::chan::RAD950_KEYED.store(false, core::sync::atomic::Ordering::Relaxed);
        self.unkeyed();
        let now = now_ms() as u32;
        if let Some(r) = self.rad950.as_mut() {
            r.tx_active = false;
            r.path_held_bk = false;
            r.tx_end_ms = now;
        }
        signal_tx_done(code);
        self.rad950_restore_rx().await;
        self.rad950_poll();
        log(b"rad950 tx cut by sequencer ", code as u32);
    }

    /// Automatic PA-off BK4829 -> Si4732 leakage self-calibration: wakes the HF TX BK4829 with
    /// external PA bias at zero (`DAC2 = 0`, band relay kept on `Rx::Si`, zero radiated RF, no relay
    /// click) and runs a 3-phase internal leakage sweep (`dial + 1,500 Hz` carrier + `m=0` / `m=200`
    /// CDCSS) while Si4732 stays unmuted (speaker muted) so DSP `ToneCal` (or `hiram-phased` HF
    /// Pre-Align on 17m-10m) measures exact BFO offset and `REG_40` deviation slope.
    pub(super) async fn hf_self_cal(&mut self, freq: Freq10) {
        let in_rad = self.rad950.is_some_and(|r| !r.tx_active && r.rx_ready);
        let in_rtcw = self.rtcw.is_some_and(|r| !r.tx_active && r.rx_ready && r.dial < mhz(30));
        let in_hf_si = self.hf.is_some_and(|h| h.si) && self.path.keyed().is_none();
        if !in_rad && !in_rtcw && !in_hf_si {
            crate::chan::HF_CAL_DONE.signal(false);
            return;
        }
        let spk_restore = if let Some(r) = self.rad950 {
            r.spk_monitor && r.rx_ready && !self.muted
        } else if in_rtcw {
            !self.muted
        } else {
            !self.muted && !self.hf_spk_muted
        };
        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let plan_f = self.tx.plan.take().map_or(0, |(f, _, _, _)| f);
        let f = if plan_f != 0 { plan_f } else { freq };
        let n = Sel::tx(f).chip();
        if !self.has(n) || !self.ptt_seen_released() {
            crate::chan::HF_CAL_DONE.signal(false);
            return;
        }
        // Keep external PA bias at 0 V and band relay on Rx::Si (zero radiated RF, no relay click).
        // Mute speaker PA while leaving Si4732 audio unmuted so ADC hears internal board leakage.
        crate::hal::pa::zero();
        speaker(false);
        self.ldo_on(n);
        Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
        self.tuned[n as usize] = Some((RAD950_SLOT, f));
        self.chip(n).af_out(AfOut::Mute);
        self.chip(n).dtmf_rx(false);
        let setup = self.tx_chip_setup(f, false, 0, true);
        radio_chip::tx_setup(&mut self.chip(n), &setup);
        self.chip(n).write(bk4829::reg::PA, 0xFFBF);
        let narrow = self.tx.narrow;
        self.chip(n).tx_on(bk4829::tx::Source::Tones, !narrow);
        self.chip(n).write(0x70, 0);
        self.chip(n).write(0x51, 0);
        // Phase 1 (650 ms): pure unmodulated carrier -> measures exact RX/TX BFO offset (`f0`)
        Timer::after_millis(650).await;
        if in_rad || in_rtcw || in_hf_si {
            // Phase 2 (450 ms) + Phase 3 (450 ms): CDCSS gain 64 at m=0 then m=200 -> self-calibrates
            // this radio's exact BK4829 `REG_40` deviation slope (`Hz/LSB`) in the same single sweep!
            let saved = radio_chip::ft8_bk_prime(&mut self.chip(n), 0, narrow);
            Timer::after_millis(450).await;
            radio_chip::ft8_bk_set_m(&mut self.chip(n), 200);
            Timer::after_millis(450).await;
            radio_chip::ft8_bk_end(&mut self.chip(n), &saved);
        }
        self.chip(n).tx_off();
        self.tune_chip(n, None).await;
        speaker(spk_restore);
        if in_rad {
            self.rad950_poll();
        } else if in_rtcw {
            self.rtcw_poll();
        }
        crate::chan::HF_CAL_DONE.signal(true);
        log(b"hf self-cal pa-off done", 0);
    }

    async fn rad950_restore_rx(&mut self) {
        let Some(r) = self.rad950 else {
            return;
        };
        if r.dial >= mhz(30) {
            let rx_freq = r.dial.saturating_add(150);
            let reg36 = default_bfo_reg36(rx_freq);
            let _ = self.bfo_on(rx_freq, -1500, reg36, r.spk_monitor).await;
            speaker(r.spk_monitor && r.rx_ready && !self.muted);
            return;
        }
        for n in 0..2u8 {
            self.tune_chip(n, None).await;
        }
        let mut st = Steps::default();
        let _ = self.path.rx(Rx::Si, Cause::HfReceiver, now_ms() as u32, &mut st);
        self.run(&st).await;
        // `Act::SiInput(false)` during TX cleared `PA7/PC5` to `1/0`; `Act::SiInput(true)` does not
        // write `SI_IN` (`run.rs` assumes the mode sets it), so restore `PA7=PC5=1` (SW/SSB LNA path)!
        si_input(SiMode::Ssb);
        let _ = self.si.mute(false, &mut BusyDelay);
        speaker(r.spk_monitor && r.rx_ready && !self.muted);
    }

    /// Link `PHASED_IQ` subcmd 6 (`RadioCmd::Bfo`): unpack `BFO_PARAMS` and configure Dual-BK4829 internal BFO.
    pub(super) async fn bfo_cmd(&mut self, freq: Freq10, on: bool) {
        let p = crate::chan::BFO_PARAMS.load(core::sync::atomic::Ordering::Relaxed);
        let off_hz = (p & 0xFFFF) as u16 as i16;
        let reg36 = (p >> 16) as u16;
        let _ = self.bfo_apply(if on { Some((freq, off_hz, reg36)) } else { None }).await;
    }

    /// Standalone Dual-BK4829 internal-BFO entry point (for `PHASED_IQ` subcmd 6 and bench `bfo` command).
    pub(super) async fn bfo_apply(&mut self, set: Option<(Freq10, i16, u16)>) -> Result<Option<(BfoRun, i16)>, &'static str> {
        if self.path.keyed().is_some() || self.hf.is_some() || self.rad950.is_some() || self.rtcw.is_some() {
            return Err("leave HF/RAD950/RTCW and unkey before bfo");
        }
        let Some((freq, off_hz, reg36)) = set else {
            self.bfo_stop_sync();
            return Ok(None);
        };
        self.bfo_on(freq, off_hz, reg36, true).await.map(Some)
    }

    /// Synchronous Dual-BK4829 BFO shutdown (zero `.await` state-machine overhead across callers).
    #[inline(never)]
    pub(super) fn bfo_stop_sync(&mut self) {
        use core::sync::atomic::Ordering::Relaxed;
        crate::hal::pa::zero();
        if let Some(b) = self.bfo.take() {
            self.chip(b.bfo_chip).tx_off();
            self.chip(b.bfo_chip).af_out(AfOut::Mute);
            self.chip(b.rx_chip).af_out(AfOut::Mute);
            speaker(false);
            for n in 0..2u8 {
                radio_chip::sleep_begin(&mut self.chip(n));
                self.chip(n).write(bk4829::reg::LDO, 0x0000);
                self.maybe_awake &= !(1 << n);
                self.woke[n as usize] = None;
                self.rx_set[n as usize] = None;
                self.sq_regs[n as usize] = None;
                self.sq_key[n as usize] = None;
                self.data_rx[n as usize] = None;
            }
            self.tuned = [None; 2];
        }
        crate::chan::BFO_STAT0.store(0, Relaxed);
        crate::chan::BFO_STAT1.store(0, Relaxed);
    }

    /// Dual-BK4829 internal-BFO start/retune: tunes the band's RX chip in AM mode (flat `REG_2B = 0x0500`)
    /// while running the other chip as an internal VCO/PA-leakage BFO (`DAC2 = 0 V`, zero TX selects).
    /// Supports sub-ms in-band retuning when already active on the same RF path & `reg36`.
    pub(super) async fn bfo_on(&mut self, freq: Freq10, off_hz: i16, reg36: u16, spk_on: bool) -> Result<(BfoRun, i16), &'static str> {
        self.bfo_on_bw(freq, off_hz, reg36, spk_on, 0x4008).await
    }

    /// Dual-BK4829 Internal BFO with selectable BK4829 `REG_43` hardware IF filter (`rf_filter`).
    /// Tight 12.5 kHz-mode filters (`0x2408` ±2.5 kHz SSB, `0x1208` ±2.0 kHz Narrow) give real
    /// opposite-sideband & adjacent-channel rejection while keeping the BFO inside the passband.
    pub(super) async fn bfo_on_bw(
        &mut self,
        freq: Freq10,
        off_hz: i16,
        reg36: u16,
        spk_on: bool,
        rf_filter: u16,
    ) -> Result<(BfoRun, i16), &'static str> {
        use core::sync::atomic::Ordering::Relaxed;
        self.lab_stop_sync();
        if self.chips != 0b11 {
            return Err("bfo needs both BK4829 chips alive");
        }
        if self.path.keyed().is_some() {
            return Err("unkey before bfo");
        }
        crate::hal::pa::zero();
        let rx_sel = Sel::rx(freq);
        let rx_chip = rx_sel.chip();
        let bfo_chip = 1 - rx_chip;
        let rx_word = self.sqcal.rx_word(freq);
        let bfo_freq = (freq as i64 + (off_hz as i64) / 10).max(1) as Freq10;
        let bfo_word = self.sqcal.rx_word(bfo_freq);

        // Fast in-band VFO retune (< 1 ms): both chips already awake on the same path & REG_36.
        if let Some(prev) = self.bfo {
            if Sel::rx(prev.freq) == rx_sel && prev.reg36 == reg36 && reg36 != 0 {
                // BK4829 AF pin DC bias sits below mid-rail (~1.12 V, ~1400 ADC counts above GND);
                // af_gain(42, 14) (-2.5 dB vs stock FM 43/15, -8.0 dB vs old 54/15) keeps 100%-depth
                // BFO AM beats (|S_sig| == |S_BFO|) cleanly clear of both PA2 GND and +32752 rails.
                let (g2, dac) = (42, 14);
                let prev_bfo_freq = (prev.freq as i64 + (prev.off_hz as i64) / 10).max(1) as Freq10;
                if prev.rf_filter != rf_filter {
                    self.chip(rx_chip).write(bk4829::reg::RF_FILTER, rf_filter);
                }
                if prev.freq != freq {
                    let bk = self.chip(rx_chip);
                    bk.set_freq(rx_word * 10);
                    bk.af_gain(g2, dac);
                    bk.rx_on();
                } else {
                    self.chip(rx_chip).af_gain(g2, dac);
                }
                if prev_bfo_freq != bfo_freq {
                    let bk = self.chip(bfo_chip);
                    bk.set_freq(bfo_word * 10);
                    // BK4829 REG_38/39 does not latch into the TX synthesizer until REG_30 bit 15
                    // rises (`tx_on`). Always re-latch `bfo_chip` so every trim and Doppler step
                    // moves the BFO cleanly; `rx_chip` stays parked inside the sliding window.
                    bk.tx_on(bk4829::tx::Source::Tones, true);
                }
                speaker(spk_on && !self.muted && !self.hf_spk_muted);
                let rssi_on = self.chip(rx_chip).rssi_dbm();
                let run = BfoRun { rx_chip, bfo_chip, freq, off_hz, reg36, rf_filter, rssi_base: prev.rssi_base };
                self.bfo = Some(run);
                if prev.freq == freq {
                    crate::chan::BFO_STAT1.store((prev.rssi_base as u16 as u32) | ((rssi_on as u16 as u32) << 16), Relaxed);
                }
                return Ok((run, rssi_on));
            }
            self.chip(prev.bfo_chip).tx_off();
            self.chip(prev.bfo_chip).af_out(AfOut::Mute);
            self.bfo = None;
        }

        self.chip(bfo_chip).tx_off();
        self.chip(bfo_chip).af_out(AfOut::Mute);

        let mut st = Steps::default();
        if self.path.rx(Rx::Bk(rx_sel), Cause::ActiveSlot, now_ms() as u32, &mut st).is_err() {
            return Err("path machine refused RX select");
        }
        self.run(&st).await;

        self.ldo_on(rx_chip);
        Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
        let rx_setup = radio_chip::RxSetup {
            freq: rx_word,
            narrow: true,
            am: true,
            rx_tone: 0,
            rx_tail: false,
            data: false,
            voice_off: 0,
        };
        radio_chip::tune_rest(&mut self.chip(rx_chip), &rx_setup);
        // Apply requested tight BK4829 IF filter (`REG_43`) and enable 300 Hz HPF + 3 kHz LPF
        // (`REG_2B`) to eliminate sub-300 Hz BFO hum/rumble and tighten adjacent-channel selectivity.
        if rf_filter != 0x4008 {
            self.chip(rx_chip).write(bk4829::reg::RF_FILTER, rf_filter);
        }
        self.chip(rx_chip).rx_filters(true, true, false);
        // Disable BK4829 hardware Receive Noise Gate (`REG_28<8>`) and AFC (`REG_73<4>`) so weak
        // SSB/CW & linear-satellite signals (e.g. RS-44) and band noise floor are never blanked
        // or frequency-pulled by the FM/AM voice gate.
        radio_chip::rx_data(&mut self.chip(rx_chip), (true, true));
        self.data_rx[rx_chip as usize] = Some((true, true));
        // BK4829 AF pin DC bias sits below mid-rail (~1.12 V, ~1400 ADC counts above GND);
        // af_gain(42, 14) (-2.5 dB vs stock FM 43/15) preserves >6 dB headroom below both the
        // PA2 bottom rail (`AUDIO_CLIPS`) and 12-bit PCM positive rail (+32752) even at 100% AM
        // modulation depth when an incoming SSB/CW signal equals the local BFO level.
        self.chip(rx_chip).af_gain(42, 14);
        self.chip(rx_chip).af_out(AfOut::Normal);
        speaker(spk_on && !self.muted && !self.hf_spk_muted);
        Timer::after_millis(30).await;
        let rssi_base = self.chip(rx_chip).rssi_dbm();

        self.ldo_on(bfo_chip);
        Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
        {
            let mut bk = self.chip(bfo_chip);
            bk.af_out(AfOut::Mute);
            bk.tx_start();
            bk.set_freq(bfo_word * 10);
            bk.write(0x70, 0x0000);
            bk.subtone_off();
            bk.write(bk4829::reg::PA, reg36);
            if reg36 == 0 {
                bk.write(bk4829::reg::POWER, 0x0200);
                crate::hal::time::delay_us(50);
                bk.write(bk4829::reg::POWER, 0xC3F2);
            } else {
                bk.tx_on(bk4829::tx::Source::Tones, true);
            }
        }
        Timer::after_millis(30).await;
        let rssi_on = self.chip(rx_chip).rssi_dbm();

        let run = BfoRun { rx_chip, bfo_chip, freq, off_hz, reg36, rf_filter, rssi_base };
        self.bfo = Some(run);
        crate::chan::BFO_STAT0.store(1 | ((rx_chip as u32) << 8) | ((bfo_chip as u32) << 16), Relaxed);
        crate::chan::BFO_STAT1.store((rssi_base as u16 as u32) | ((rssi_on as u16 as u32) << 16), Relaxed);
        Ok((run, rssi_on))
    }

    /// Stop any active `PHASED_IQ` subcmd 8 (`SubHzTx`) carrier and restore idle safe state.
    pub(super) async fn subhz_stop(&mut self) {
        let Some(s) = self.subhz.take() else { return };
        crate::hal::pa::zero();
        {
            let mut bk = self.chip(s.chip);
            bk.write(0x51, 0x0000);
            bk.write(0x70, 0x0000);
            bk.tx_off();
        }
        if !s.flea && self.path.keyed().is_some() {
            let st = self.clean_tx_release(now_ms() as u32);
            self.run(&st).await;
            self.tx.data = None;
            crate::chan::RAD950_KEYED.store(false, core::sync::atomic::Ordering::Relaxed);
            self.unkeyed();
        }
        self.sleep_both_bk(false);
    }

    /// Sub-Hz CDCSS+`REG_40` continuous carrier / electronic phase shifter (`PHASED_IQ` subcmd 8).
    /// When already keyed on `(freq, flea)`, updates `REG_51`/`REG_40`/`PA` in ~30 us with zero PLL glitch.
    pub(super) async fn subhz_tx(&mut self, freq: Freq10, m: u8, gain_flea: u8, pa_req: u8) {
        self.lab_stop_sync();
        #[cfg(feature = "hiram-sat-flight")]
        if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
            self.subhz_stop().await;
            return;
        }
        let gain = gain_flea & 0x7F;
        let flea = (gain_flea & 0x80) != 0;
        if freq < mhz(18) || freq > mhz(520) {
            self.subhz_stop().await;
            return;
        }
        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let max_pa = self.tx.cal.and_then(|c| c.dac(freq, 2)).unwrap_or(0);
        let pa = if flea { 0 } else { pa_req.min(max_pa) };
        let now = now_ms() as u32;

        // Fast glitch-free in-place update (~30 us, zero PLL unlock!) for smooth Doppler & coherent TX steering.
        if let Some(s) = self.subhz.as_mut() {
            if s.freq == freq && s.flea == flea {
                let chip = s.chip;
                let gain_chg = s.gain != gain;
                let m_chg = s.m != m;
                let pa_chg = !flea && s.pa != pa;
                s.m = m;
                s.gain = gain;
                s.pa = pa;
                s.last_ms = now;
                if gain_chg || m_chg {
                    let mut bk = self.chip(chip);
                    if gain > 0 {
                        if gain_chg {
                            bk.write(0x07, 0x0AD7);
                            bk.write(0x08, 0x0FFF);
                            bk.write(0x08, 0x87FF);
                            bk.write(0x51, 0xA000 | (gain as u16));
                        }
                        bk.write(0x40, 0x3200 | (m as u16));
                    } else if gain_chg {
                        bk.write(0x51, 0x0000);
                    }
                }
                if pa_chg {
                    if pa == 0 {
                        crate::hal::pa::zero();
                    } else {
                        crate::hal::pa::set(pa);
                    }
                }
                return;
            }
        }

        // Fresh key-up: stop any previous BFO / SubHz / HF / SI4732 mode cleanly.
        self.subhz_stop().await;
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        if self.rad950.is_some() || self.rtcw.is_some() {
            let _ = self.si.mute(true, &mut BusyDelay);
            let _ = self.si.volume(0, &mut BusyDelay);
        } else if self.hf.take().is_some_and(|h| h.si) || self.si.mode().is_some() {
            let _ = self.broadcast(BroadcastCmd::Off).await;
        }
        speaker(false);
        let n = Sel::tx(freq).chip();
        if !self.has(n) {
            return;
        }

        if flea {
            // Flea-power desktop beacon / indoor array cal: DAC2 = 0 V, zero TX RF selects raised.
            crate::hal::pa::zero();
            let mut st = Steps::default();
            if self.path.rx(Rx::Bk(Sel::rx(freq)), Cause::HfReceiver, now, &mut st).is_err() {
                return;
            }
            self.run(&st).await;
            self.ldo_on(n);
            Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
            let word = self.sqcal.rx_word(freq);
            let mut bk = self.chip(n);
            bk.wake();
            bk.af_out(AfOut::Mute);
            bk.tx_start();
            bk.fsk_off();
            bk.set_freq(word * 10);
            bk.bandwidth(bk4829::Bandwidth::Wide);
            bk.write(0x50, radio_chip::REG50_TX);
            bk.write(0x70, 0x0000);
            bk.write(bk4829::reg::PA, 0xFFBF);
            bk.tx_on(bk4829::tx::Source::Tones, true);
            if gain > 0 {
                bk.write(0x40, 0x3200 | (m as u16));
                bk.write(0x07, 0x0AD7);
                bk.write(0x08, 0x0FFF);
                bk.write(0x08, 0x87FF);
                bk.write(0x51, 0xA000 | (gain as u16));
            } else {
                bk.write(0x51, 0x0000);
            }
            self.subhz = Some(SubHzRun { chip: n, freq, flea: true, m, gain, pa: 0, last_ms: now });
            return;
        }

        // Calibrated real-RF TX (outdoor beacon, round-robin cal, coherent TX beamforming, or full-duplex sat CW).
        let Some((plan_f, region, extend, _)) = self.tx.plan.take() else {
            return;
        };
        let f = if plan_f != 0 { plan_f } else { freq };
        if !self.ptt_seen_released() || self.tx.cal.is_none() {
            return;
        }
        if self.key_bk_data(n, f, f, pa, 0, region, extend, 0).await.is_err() {
            return;
        }
        let wide = !self.tx.narrow;
        {
            let mut bk = self.chip(n);
            bk.tx_on(bk4829::tx::Source::Tones, wide);
            bk.write(0x70, 0x0000);
            if gain > 0 {
                bk.write(0x40, 0x3200 | (m as u16));
                bk.write(0x07, 0x0AD7);
                bk.write(0x08, 0x0FFF);
                bk.write(0x08, 0x87FF);
                bk.write(0x51, 0xA000 | (gain as u16));
            } else {
                bk.write(0x51, 0x0000);
            }
        }
        if pa == 0 {
            crate::hal::pa::zero();
        } else {
            crate::hal::pa::set(pa);
        }
        self.subhz = Some(SubHzRun { chip: n, freq: f, flea: false, m, gain, pa, last_ms: now_ms() as u32 });
    }

    /// Bring up the idle BK4829 (`1 - tx_chip`) as a zero-RF live microphone codec (`REG_30 = 0x0306`:
    /// AF DAC + bit 8 + MIC ADC + TX DSP, NO PLL/VCO/PA) feeding `PA2` (`ADC1 CH2`) while `tx_chip`
    /// keeps `AF_OUT = Mute` and `DAC2 = 0 V` until speech opens the Polar EER SSB noise gate.
    /// When `inj_hz_10 > 0`, also drives `DAC1` (`PA4`) at `inj_hz_10 * 10 Hz` onto the shared mic line
    /// via `PC12 = 1` for zero-cable internal electrical loopback testing.
    pub(super) async fn start_polar_mic_codec(&mut self, tx_chip: u8, inj_hz_10: u8, flags_lvl: u8) {
        crate::hal::pa::zero();
        self.mic_route();
        // Ensure internal mic is NEVER silenced by PB8 (`AMP_EN[0]`) when keyed over USB or via `key_bk_data`!
        if !super::tx::acc_plugged() {
            crate::board::AMP_EN[0].write(false);
        }
        crate::board::AMP_EN[1].write(false);
        let mic_off = (flags_lvl & 0x40) != 0;
        let af_mute = (flags_lvl & 0x10) != 0;
        let af_hot = (flags_lvl & 0x20) != 0;
        let mic_chip = 1 - tx_chip;
        if !mic_off {
            self.ldo_on(mic_chip);
            Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
            {
                let mut mbk = self.chip(mic_chip);
                mbk.wake();
                mbk.write(bk4829::reg::POWER, 0);
                mbk.write(bk4829::reg::TONE, 0);
                mbk.write(bk4829::reg::SUBTONE, 0);
                // Disable BK4829 TX FM +6 dB/oct pre-emphasis (`REG_2B` bit 0 = `TX_PRE_OFF`) while keeping
                // TX 300 Hz HPF (bit 2 = 0) and TX 3 kHz anti-aliasing LPF1 (bit 1 = 0) active so the spare
                // mic codec feeds flat, natural SSB voice audio into `PA2` (`ADC1 CH2`).
                let r2b = mbk.read(bk4829::reg::AF_FILTERS);
                let want2b = (r2b & !radio_chip::TX_FILTERS_OFF) | radio_chip::TX_PRE_OFF;
                if want2b != r2b {
                    mbk.write(bk4829::reg::AF_FILTERS, want2b);
                }
                mbk.af_out(if af_mute { AfOut::Mute } else { AfOut::Normal });
                if af_hot {
                    mbk.af_gain(47, 15); // 0xB2FF (+2 dB boost)
                } else {
                    mbk.af_gain(43, 15); // 0xB2BF (stock clean AF gain)
                }
                mbk.mic_gain(0x3F); // full mic sensitivity (31.5 dB)
                mbk.write(bk4829::reg::POWER, 0x0306);
            }
            self.rx_set[mic_chip as usize] = None;
        }
        if inj_hz_10 > 0 {
            let lvl = (flags_lvl & 0x0F).clamp(1, 11);
            crate::hal::tone::start_keep_ch2(inj_hz_10 as u32 * 10, lvl);
            crate::hal::audio::MIC_INJECT.output(true, crate::hal::gpio::Mode::OutPp);
        } else {
            crate::hal::audio::MIC_INJECT.write(false);
        }
        if self.has(tx_chip) {
            self.chip(tx_chip).af_out(AfOut::Mute);
        }
        crate::hal::adc::init();
        crate::hal::adc::fast_ch2();
        crate::chan::POLAR_MIC_ACTIVE.store(true, core::sync::atomic::Ordering::Relaxed);
    }

    /// Onboard 2-pass PA self-calibration (`0.8 s` fundamental + `0.8 s` 2nd harmonic via spare
    /// BK4829 `REG_67` RSSI across a 32-step `0..=sweep_cap` `DAC2` staircase).
    /// Strictly honors factory calibration ceilings, region/extend/battery/TX-7 checks, and never
    /// touches factory flash.
    pub(super) async fn ssb_pa_cal(&mut self, freq: Freq10) {
        use core::sync::atomic::Ordering::Relaxed;
        use ferrite_core::uft8::polar_phys::{estimate_pa_cal, polar_hf_linear_cap, ssb_pa_band_idx};

        static mut PA_CAL_F1: [u16; 32] = [0; 32];
        static mut PA_CAL_H2: [u16; 32] = [0; 32];

        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let Some((plan_f, region, extend, _)) = self.tx.plan.take() else {
            crate::chan::SSB_PA_CAL_DONE.signal(None);
            return;
        };
        let f = if plan_f != 0 { plan_f } else { freq };
        if self.chips != 0b11
            || self.path.keyed().is_some()
            || self.afsk_bk_on()
            || !self.ptt_seen_released()
            || ssb_pa_band_idx(f).is_none()
        {
            crate::chan::SSB_PA_CAL_DONE.signal(None);
            return;
        }
        let Some(pa_hi) = self.tx.cal.and_then(|c| c.dac(f, 2)) else {
            crate::chan::SSB_PA_CAL_DONE.signal(None);
            return;
        };
        let sweep_cap = polar_hf_linear_cap(f, pa_hi);
        if sweep_cap < 80 {
            crate::chan::SSB_PA_CAL_DONE.signal(None);
            return;
        }
        let n = Sel::tx(f).chip();
        let rx_chip = 1 - n;
        if !self.has(n) || !self.has(rx_chip) {
            crate::chan::SSB_PA_CAL_DONE.signal(None);
            return;
        }
        self.subhz_stop().await;
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        if self.rad950.is_some() || self.rtcw.is_some() {
            let _ = self.si.mute(true, &mut BusyDelay);
            let _ = self.si.volume(0, &mut BusyDelay);
        } else if self.hf.take().is_some_and(|h| h.si) || self.si.mode().is_some() {
            let _ = self.broadcast(BroadcastCmd::Off).await;
        }
        speaker(false);

        if self.key_bk_data(n, f, f, 0, 2, region, extend, 0).await.is_err() {
            if self.rtcw.is_some() {
                self.rtcw_restore_rx().await;
            } else if self.rad950.is_some() {
                self.rad950_restore_rx().await;
            }
            crate::chan::SSB_PA_CAL_DONE.signal(None);
            return;
        }
        // Switch TX chip to silent unmodulated carrier (`Source::Tones`, CDCSS off -> zero mic pickup).
        let narrow = self.tx.narrow;
        let saved = radio_chip::ft8_bk_prime(&mut self.chip(n), 128, narrow);
        self.chip(n).write(0x51, 0x0000);

        // Wake spare BK4829 in muted RX to watch internal leakage at fundamental (`f`) then 2nd harmonic (`2*f`).
        self.ldo_on(rx_chip);
        Timer::after_millis(20).await;
        let cap12 = u16::from(sweep_cap) << 4;

        for pass in 0..2u8 {
            crate::hal::pa::set12(0, false);
            let rx_f = if pass == 0 {
                f
            } else {
                f.saturating_mul(2).min(mhz(1250))
            };
            let rx_setup = radio_chip::RxSetup {
                freq: self.sqcal.rx_word(rx_f),
                narrow: false,
                am: false,
                rx_tone: 0,
                rx_tail: false,
                data: false,
                voice_off: 0,
            };
            radio_chip::tune_rest(&mut self.chip(rx_chip), &rx_setup);
            self.chip(rx_chip).af_out(AfOut::Mute);
            self.rx_set[rx_chip as usize] = None;
            Timer::after_millis(20).await;

            for k in 0..32usize {
                let pa12 = (((k as u32) * (cap12 as u32) + 15) / 31).min(cap12 as u32) as u16;
                crate::hal::pa::set12(pa12, false);
                Timer::after_millis(16).await;
                let mut acc = 0u32;
                for _ in 0..8u8 {
                    acc = acc.saturating_add(self.chip(rx_chip).rssi() as u32);
                    Timer::after_millis(1).await;
                }
                let avg = ((acc + 4) / 8) as u16;
                // SAFETY: accessed exclusively from single-threaded Radio task.
                unsafe {
                    if pass == 0 {
                        (*core::ptr::addr_of_mut!(PA_CAL_F1))[k] = avg;
                    } else {
                        (*core::ptr::addr_of_mut!(PA_CAL_H2))[k] = avg;
                    }
                }
            }
        }

        // Immediate safe TX teardown before estimating & restoring RX.
        crate::hal::pa::zero();
        self.bk_mute_tx(n);
        radio_chip::ft8_bk_end(&mut self.chip(n), &saved);
        let st = self.clean_tx_release(now_ms() as u32);
        self.run(&st).await;
        self.tx.data = None;
        crate::chan::RAD950_KEYED.store(false, Relaxed);
        self.unkeyed();
        self.sleep_both_bk(true);
        if self.rtcw.is_some() {
            self.rtcw_restore_rx().await;
            self.rtcw_poll();
        } else if self.rad950.is_some() {
            self.rad950_restore_rx().await;
            self.rad950_poll();
        }
        // SAFETY: accessed exclusively from single-threaded Radio task.
        let res = unsafe {
            estimate_pa_cal(
                &*core::ptr::addr_of!(PA_CAL_F1),
                &*core::ptr::addr_of!(PA_CAL_H2),
                sweep_cap,
                f,
            )
        };
        log(b"ssb pa cal knee ", res.map_or(0, |r| r.dac_knee as u32));
        crate::chan::SSB_PA_CAL_DONE.signal(res);
    }

    /// Start or cancel 5-second Zero-RF (`0 mW`) Personal Voice Setup (`TMR5` @ 6 kHz on spare BK4829 mic codec).
    pub(super) async fn ssb_voice_setup(&mut self, on: bool) {
        if !on {
            if self.voice_setup_active() {
                self.ssb_voice_setup_finish(true).await;
            }
            return;
        }
        if self.path.keyed().is_some() || self.afsk_bk_on() || self.chips == 0 {
            crate::chan::SSB_VOICE_DONE.signal(None);
            return;
        }
        self.subhz_stop().await;
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        if self.rad950.is_some() || self.rtcw.is_some() {
            let _ = self.si.mute(true, &mut BusyDelay);
            let _ = self.si.volume(0, &mut BusyDelay);
        } else if self.hf.take().is_some_and(|h| h.si) || self.si.mode().is_some() {
            let _ = self.broadcast(BroadcastCmd::Off).await;
        }
        speaker(false);
        // Zero RF guarantee: PA strictly 0 V, no TX path raised, only spare BK4829 mic codec (`REG_30 = 0x0306`).
        let tx_chip = if self.has(1) { 1 } else { 0 };
        let mic_chip = 1 - tx_chip;
        if !self.has(mic_chip) {
            crate::chan::SSB_VOICE_DONE.signal(None);
            return;
        }
        self.start_polar_mic_codec(tx_chip, 0, 0).await;
        self.voice_setup_start(mic_chip);
        log(b"ssb voice setup start", 0);
    }

    /// Cleanly end Zero-RF Personal Voice Setup (completed or cancelled), restore RX, and publish result.
    pub(super) async fn ssb_voice_setup_finish(&mut self, cancelled: bool) {
        use core::sync::atomic::Ordering::Relaxed;
        crate::chan::POLAR_MIC_ACTIVE.store(false, Relaxed);
        crate::chan::SSB_VOICE_PROG.store(0, Relaxed);
        self.voice_setup_stop();
        self.sleep_both_bk(false);
        ACC_ROUTE.write(super::tx::acc_plugged());
        super::RADIO_MIC.store(false, Relaxed);
        if self.rtcw.is_some() {
            self.rtcw_restore_rx().await;
            self.rtcw_poll();
        } else if self.rad950.is_some() {
            self.rad950_restore_rx().await;
            self.rad950_poll();
        }
        let res = if cancelled { None } else { Some(self.voice_setup_finish_result()) };
        log(b"ssb voice setup done ", res.map_or(0, |r| u32::from(r.ok)));
        crate::chan::SSB_VOICE_DONE.signal(res);
    }

    /// Unified auxiliary digital TX (`PHASED_IQ` subcmd 9: Polar BPSK31, FT4, FM-Hell 105, RTTY 45.45,
    /// QRSS/DFCW, Polar EER SSB test, Live Mic Polar EER SSB) using a single generation-tagged immutable
    /// transaction staged in `chan::AUX_DIG_BUF`. Returns `true` ONLY if `gen` was claimed and refused
    /// before starting `TMR5` (returns `false` for stale/cancelled generations or successful/unwound starts).
    pub(super) async fn aux_dig_tx(&mut self, gen: u32) -> bool {
        #[cfg(feature = "hiram-sat-flight")]
        if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        if crate::chan::aux_dig_cancelled(gen) {
            return false;
        }
        let Some((freq, power_flea, mode, m0, region, extend, len, param, polar_config)) =
            crate::chan::AUX_DIG_BUF.lock(|b| {
                let mut g = b.borrow_mut();
                if g.gen == gen && g.len > 0 && !crate::chan::aux_dig_cancelled(gen) {
                    let len = g.len;
                    g.len = 0;
                    Some((
                        g.freq,
                        g.power_flea,
                        g.mode,
                        g.m0,
                        g.region,
                        g.extend,
                        len,
                        g.param,
                        [
                            g.data[0],
                            g.data[1],
                            g.data[2],
                            g.data[3],
                            g.data[4],
                            if len >= 6 { g.data[5] } else { 0 },
                            if len >= 7 { g.data[6] } else { 0 },
                            if len >= 8 { g.data[7] } else { 0 },
                            if len >= 9 { g.data[8] } else { 0 },
                            if len >= 10 { g.data[9] } else { 0 },
                        ],
                    ))
                } else {
                    None
                }
            })
        else {
            return false;
        };
        let flea = (power_flea & 0x80) != 0;
        let power = (power_flea & 0x03).min(2);
        let [_side, _, _, inj_hz_10, flags_lvl, _, prof_ovr, cfg_voice, cfg_knee, cfg_cap] = polar_config;
        let polar_mic = mode == afskbk::AUX_POLAR_MIC;
        let polar = polar_mic || mode == afskbk::AUX_POLAR_SSB;
        let (eff_voice, eff_knee, eff_cap) = if polar && prof_ovr == 0 {
            let bidx = ferrite_core::uft8::polar_phys::ssb_pa_band_idx(freq);
            let k = if cfg_knee != 0 {
                cfg_knee
            } else {
                bidx.map_or(0, |i| crate::chan::SSB_CAL_KNEE[i].load(core::sync::atomic::Ordering::Relaxed))
            };
            let c = if cfg_cap != 0 {
                cfg_cap
            } else {
                bidx.map_or(0, |i| crate::chan::SSB_CAL_CAP[i].load(core::sync::atomic::Ordering::Relaxed))
            };
            let usb_voice = polar_mic && (flags_lvl & 0x40) != 0;
            let v = if len >= 8 && cfg_voice != 0 {
                cfg_voice
            } else if polar_mic && !usb_voice {
                crate::chan::SSB_CAL_VOICE.load(core::sync::atomic::Ordering::Relaxed)
            } else {
                0
            };
            (v, k, c)
        } else {
            (cfg_voice, cfg_knee, cfg_cap)
        };
        let mut polar_config = polar_config;
        polar_config[7] = eff_voice;
        polar_config[8] = eff_knee;
        polar_config[9] = eff_cap;
        if freq < mhz(18) || freq > mhz(520) {
            return true;
        }
        // 12 kHz Polar EER Physics-DPD (both Linear and DX Voice) requires 240 MHz (`clock::TOP`).
        let clock_locked = polar && crate::hal::clock::mhz() < 200;
        let codec_unavailable = polar_mic && flags_lvl & 0x40 == 0 && self.chips != 0b11;
        if clock_locked || codec_unavailable {
            if self.rad950.is_some() {
                signal_tx_done(if clock_locked { 7 } else { 9 });
            } else if self.rtcw.is_some() {
                self.refuse(super::rtcw::RTCW_SLOT, Refusal::Locked);
            }
            return true;
        }
        // Single synchronous cancellation helper: immediately zeroes PA/tone/chip-PA before returning to
        // `radio::task`, where `select4(test, ...)` immediately invokes `aux_dig_tx_finish(false)` to
        // complete RF release, chip sleep, RX restore, finalization, and `AUX_DIG_STOP_ACK`.
        let mut refused = false;
        let cancelled = 'tx: {
            if crate::chan::aux_dig_cancelled(gen) {
                break 'tx true;
            }
            if self.aux_dig_active_flea().is_some() {
                refused = true;
                break 'tx false;
            }
            self.subhz_stop().await;
            if self.bfo.is_some() {
                self.bfo_stop_sync();
            }
            if self.rad950.is_some() || self.rtcw.is_some() {
                let _ = self.si.mute(true, &mut BusyDelay);
                let _ = self.si.volume(0, &mut BusyDelay);
            } else if self.hf.take().is_some_and(|h| h.si) || self.si.mode().is_some() {
                let _ = self.broadcast(BroadcastCmd::Off).await;
            }
            self.tx.aux_partial = true;
            crate::chan::AUX_DIG_ACTIVE_GEN.store(gen, core::sync::atomic::Ordering::Release);
            if crate::chan::aux_dig_cancelled(gen) {
                break 'tx true;
            }
            speaker(false);
            let n = Sel::tx(freq).chip();
            if !self.has(n) {
                refused = true;
                break 'tx false;
            }
            // Pre-shift PLL down so Tone 0 / suppressed carrier lands dead-on `freq` (`±10 Hz`).
            // 12 kHz Polar EER SSB uses centered `exp = 8, m0 = 128` with the reconciled silicon law
            // `(256 + m0) * 62.48% * 100 * slope_1e4` (`22.567 Hz/LSB` at `slope = 3612`).
            let eff_m0 = if polar { 128 } else { m0 };
            let slope = crate::chan::REG40_SLOPE_1E4
                .load(core::sync::atomic::Ordering::Relaxed)
                .clamp(2_500, 5_000);
            let shift_10hz: u32 = if polar {
                ferrite_core::uft8::polar_phys::polar_exp8_shift_10hz(eff_m0, slope)
            } else {
                let high_exp_mult: u64 = if mode == afskbk::AUX_MSK144 {
                    16
                } else if mode == afskbk::AUX_ISCAT {
                    if (param & 0x8000) != 0 { 32 } else { 16 }
                } else if mode == afskbk::AUX_JT4 {
                    match param {
                        0 => 0,
                        1 => 8,
                        _ => 16,
                    }
                } else {
                    0
                };
                if high_exp_mult != 0 {
                    // Bench-measured REG_40 pedestal: 246 at exp=7 (32x), 248 at exp=6 (16x)
                    let ped: u64 = if high_exp_mult == 16 { 248 } else { 246 };
                    let off_hz = ((ped + eff_m0 as u64) * high_exp_mult * (slope as u64) + 5_000) / 10_000;
                    ((off_hz + 5) / 10) as u32
                } else {
                    0
                }
            };
            let now = now_ms() as u32;

            let (pa_live, high_pa, saved) = if flea {
                // Flea-power bench mode: DAC2 = 0 V, zero external TX selects raised.
                self.lab_stop_sync();
                crate::hal::pa::zero();
                let mut st = Steps::default();
                if self.path.rx(Rx::Bk(Sel::rx(freq)), Cause::HfReceiver, now, &mut st).is_err() {
                    if self.rad950.is_some() {
                        signal_tx_done(7);
                    }
                    refused = true;
                    break 'tx false;
                }
                self.run(&st).await;
                if crate::chan::aux_dig_cancelled(gen) {
                    break 'tx true;
                }
                self.ldo_on(n);
                Timer::after_millis(self.settle.wake_ms.max(15) as u64).await;
                if crate::chan::aux_dig_cancelled(gen) {
                    break 'tx true;
                }
                let tune_f = freq.saturating_sub(shift_10hz);
                let word = self.sqcal.rx_word(tune_f);
                {
                    let mut bk = self.chip(n);
                    bk.wake();
                    bk.af_out(AfOut::Mute);
                    bk.tx_start();
                    bk.fsk_off();
                    bk.set_freq(word * 10);
                    bk.bandwidth(bk4829::Bandwidth::Wide);
                    bk.write(0x50, radio_chip::REG50_TX);
                    bk.write(bk4829::reg::PA, 0xFFBF);
                }
                (0u8, 0u8, radio_chip::ft8_bk_prime(&mut self.chip(n), eff_m0, false))
            } else {
                if let Some(c) = crate::chan::TX_CAL.try_take() {
                    (self.tx.cal, self.tx.gauge) = c;
                }
                let f = freq.saturating_sub(shift_10hz);
                if !self.ptt_seen_released() {
                    if self.rtcw.is_some() {
                        self.rtcw_restore_rx().await;
                        self.refuse(super::rtcw::RTCW_SLOT, Refusal::PttAtBoot);
                    }
                    refused = true;
                    break 'tx false;
                }
                let Some(pa) = self.tx.cal.and_then(|c| c.dac(f, power)) else {
                    if self.rad950.is_some() {
                        signal_tx_done(6);
                    } else if self.rtcw.is_some() {
                        self.rtcw_restore_rx().await;
                        self.refuse(super::rtcw::RTCW_SLOT, Refusal::NotCalibrated);
                    }
                    refused = true;
                    break 'tx false;
                };
                if crate::chan::aux_dig_cancelled(gen) {
                    break 'tx true;
                }
                // Mark `POLAR_MIC_ACTIVE` BEFORE `key_bk_data` sets `RAD950_KEYED` so `input::task` keeps
                // reading physical PTT pins across key-up and never synthesizes a false PTT-release!
                if polar_mic {
                    crate::chan::POLAR_MIC_ACTIVE.store(true, core::sync::atomic::Ordering::Relaxed);
                }
                // Keep PA bias at 0 V during key-up for Polar EER SSB (`AUX_POLAR_SSB` / `AUX_POLAR_MIC`) so
                // `ft8_bk_prime` + `exp=6/7` settle cleanly with ZERO key-up chirp at `f_pll` (`-2.17 kHz`) or `0 Hz`!
                let key_pa = if polar { 0 } else { pa };
                let reg = Region::ALL.get(region as usize).copied().unwrap_or(Region::Other);
                if let Err((code, why)) = self.key_bk_data(n, f, f, key_pa, power, reg, extend, gen).await {
                    if polar_mic {
                        crate::chan::POLAR_MIC_ACTIVE.store(false, core::sync::atomic::Ordering::Relaxed);
                    }
                    if crate::chan::aux_dig_cancelled(gen) {
                        break 'tx true;
                    }
                    if self.rad950.is_some() {
                        self.rad950_restore_rx().await;
                        signal_tx_done(code);
                    } else if self.rtcw.is_some() {
                        self.rtcw_restore_rx().await;
                        self.refuse(super::rtcw::RTCW_SLOT, why.unwrap_or(Refusal::Locked));
                    }
                    refused = true;
                    break 'tx false;
                }
                if crate::chan::aux_dig_cancelled(gen) {
                    break 'tx true;
                }
                let narrow = self.tx.narrow;
                let hi_pa = self.tx.cal.and_then(|c| c.dac(f, 2)).unwrap_or(pa);
                let (pa_eff, hi_eff) = if polar {
                    let mut hi_c = ferrite_core::uft8::polar_phys::polar_hf_linear_cap(f, hi_pa);
                    if eff_cap != 0 && eff_cap < hi_c {
                        hi_c = eff_cap;
                    }
                    let mut pa_c = ferrite_core::uft8::polar_phys::polar_hf_linear_cap(f, pa);
                    if eff_cap != 0 && pa_c > eff_cap {
                        pa_c = eff_cap;
                    }
                    if power == 0 && eff_knee != 0 {
                        let mid_pa = self.tx.cal.and_then(|c| c.dac(f, 1)).unwrap_or(pa_c);
                        pa_c = ferrite_core::uft8::polar_phys::polar_low_linear_floor(
                            pa_c,
                            mid_pa.min(hi_c),
                            eff_knee,
                        );
                    }
                    (pa_c, hi_c)
                } else {
                    (pa, hi_pa)
                };
                (pa_eff, hi_eff, radio_chip::ft8_bk_prime(&mut self.chip(n), eff_m0, narrow))
            };
            if polar_mic && (flags_lvl & 0x40) == 0 {
                self.start_polar_mic_codec(n, inj_hz_10, flags_lvl).await;
            }
            if !self.aux_dig_live_start(gen, n, mode, eff_m0, pa_live, high_pa, flea, len, param, polar_config, saved) {
                self.bk_mute_tx(n);
                radio_chip::ft8_bk_end(&mut self.chip(n), &saved);
                break 'tx true;
            }
            self.tx.aux_partial = false;
            if let Some(r) = self.rtcw.as_mut() {
                r.tx_active = true;
                r.pa_target = 0;
                self.rtcw_poll();
            }
            false
        };
        if cancelled {
            crate::hal::pa::zero();
            crate::chan::POLAR_MIC_ACTIVE.store(false, core::sync::atomic::Ordering::Relaxed);
            return false;
        }
        self.tx.aux_partial = false;
        if refused {
            crate::chan::AUX_DIG_ACTIVE_GEN.store(0, core::sync::atomic::Ordering::Release);
        }
        refused
    }

    /// Disable BK4829 TX drive (`REG_36 = 0`, then `tx_off` -> `REG_30 = 0`) prior to `ft8_bk_end` and TX-26's 100 ms wait.
    #[inline(never)]
    pub(super) fn bk_mute_tx(&mut self, n: u8) {
        if self.has(n) {
            let mut bk = self.chip(n);
            bk.write(bk4829::reg::PA, 0);
            bk.tx_off();
        }
    }

    /// Synchronous halt phase of `aux_dig_tx_finish`: captures `stop_req`, stops TMR5, zeroes PA/tone/mic,
    /// and freezes voice TX diagnostics with the true termination reason. Returns `(stop_req, needs_release, flea)`.
    #[inline(never)]
    pub(super) fn aux_dig_halt(&mut self, end: u8) -> (u32, bool, bool) {
        let stop_req = crate::chan::AUX_DIG_STOP_REQ.load(core::sync::atomic::Ordering::Acquire);
        let reason = if end == AUX_END_DONE {
            1
        } else if end == AUX_END_STOP {
            crate::chan::AUX_DIG_STOP_REASON.load(core::sync::atomic::Ordering::Acquire).max(1)
        } else {
            end
        };
        let partial = core::mem::take(&mut self.tx.aux_partial);
        let flea = self.aux_dig_active_flea();
        let needs_release = flea.is_some() || partial;
        if needs_release {
            crate::chan::RF_STATE.fetch_and(!crate::chan::RF_BUSY_KEYED, core::sync::atomic::Ordering::Relaxed);
            crate::chan::RAD950_KEYED.store(false, core::sync::atomic::Ordering::Relaxed);
            crate::chan::POLAR_MIC_ACTIVE.store(false, core::sync::atomic::Ordering::Relaxed);
            crate::hal::audio::MIC_INJECT.write(false);
            if crate::hal::tone::playing() {
                crate::hal::tone::stop_keep_ch2();
            }
            crate::hal::pa::zero();
        }
        if flea.is_some() {
            self.afsk_bk_stop_reason(reason);
        } else {
            if partial {
                if let Some(n) = self.tx.chip {
                    self.bk_mute_tx(n);
                }
            }
            if end != AUX_END_DONE && ferrite_app::link::voice_tx_consuming() {
                afskbk::finalize_voice_tx(0, reason);
            }
        }
        (stop_req, needs_release, flea.unwrap_or(false))
    }

    /// Cleanly finish, explicitly abort, or complete an automatic sequencer exit for an `AuxDigTx` burst
    /// (`TMR5` stop, `DAC2 = 0`, physical path release if still keyed, single software `unkeyed()`, chip sleep,
    /// RX restore, generation-scoped owner release, and `AUX_DIG_STOP_ACK` advance on explicit stop).
    pub(super) async fn aux_dig_tx_finish(&mut self, end: u8) {
        let (stop_req, needs_release, flea) = self.aux_dig_halt(end);
        let completed = end == AUX_END_DONE;
        let finished_gen = crate::chan::AUX_DIG_ACTIVE_GEN.swap(0, core::sync::atomic::Ordering::AcqRel);
        let release_gen = if finished_gen != 0 {
            finished_gen
        } else if end == AUX_END_STOP {
            let owner = crate::chan::AUX_DIG_OWNER_GEN.load(core::sync::atomic::Ordering::Acquire);
            if owner != 0 && crate::chan::aux_dig_cancelled(owner) { owner } else { 0 }
        } else {
            0
        };
        if release_gen != 0 {
            let _ = crate::chan::AUX_DIG_OWNER_GEN.compare_exchange(
                release_gen,
                0,
                core::sync::atomic::Ordering::AcqRel,
                core::sync::atomic::Ordering::Relaxed,
            );
        }
        if needs_release {
            if !flea {
                if self.path.keyed().is_some() {
                    let st = self.clean_tx_release(now_ms() as u32);
                    self.run(&st).await;
                }
                self.tx.data = None;
                crate::chan::RAD950_KEYED.store(false, core::sync::atomic::Ordering::Relaxed);
            }
            if !flea && (self.live.tx.keyed || self.tx.chip.is_some()) {
                self.unkeyed();
            } else {
                ACC_ROUTE.write(super::tx::acc_plugged());
                super::RADIO_MIC.store(false, core::sync::atomic::Ordering::Relaxed);
            }
            self.sleep_both_bk(true);
            if self.rad950.is_some() {
                crate::chan::RAD950_TX_DONE.signal(if completed { 0 } else { 99 });
                crate::chan::TERM_WAKE.signal(());
                self.rad950_restore_rx().await;
                self.rad950_poll();
            } else if let Some(r) = self.rtcw.as_mut() {
                r.tx_active = false;
                r.pa_target = 0;
                self.rtcw_restore_rx().await;
                self.rtcw_poll();
            } else {
                crate::chan::RAD950_TX_DONE.signal(if completed { 0 } else { 99 });
            }
            log(if completed { b"aux dig tx done" } else { b"aux dig tx aborted" }, 0);
        }
        if end == AUX_END_STOP {
            crate::chan::AUX_DIG_STOP_ACK.store(stop_req, core::sync::atomic::Ordering::Release);
        }
    }
}

/// Silicon-calibrated BK4829 `REG_36` internal PA drive per band for Dual-BK4829 Internal BFO
/// (`DAC2 = 0 V`, all external TX selects OFF).
/// `0x0040` (`PA_enable=0, bias=0, gain1=0, gain2=0` with `REG_30 = 0xC3FA` internal pre-driver)
/// places the BFO in the +15..+29 dB exalted-carrier sweet spot across 6m/2m/1.25m/70cm without
/// slamming AM AGC (on 70cm RS-44, old `0xFFBF` injected +46 dB / -73 dBm and crushed weak-signal
/// audio down to -50.3 dBFS; `0x0040` gives -96 dBm / +22 dB over floor = +28.9 dB audio recovery).
#[cfg(feature = "tx")]
pub(super) fn default_bfo_reg36(_freq: Freq10) -> u16 {
    0x0040
}
