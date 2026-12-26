//! Satellite mode (manual chapter 28a): both chips while the satellite screen is open (SAT-1, SAT-14), the
//! downlink retuned as the UI sends it (once a second, Doppler-corrected, SAT-8), and in the `tx` build the uplink
//! keyed on the other chip in full duplex (the downlink left receiving, `Path::key_up_fd`) or on a plain key-up in
//! half duplex (SAT-11), with the access tone (the arming tone first, as the UI sends it, SAT-10). The relay never
//! moves: a transponder that transmits is on 2 m and 70 cm (SAT-13), a receive-only downlink above HF (SAT-28),
//! refused at load and here by `Cause::Auto`. SAT-14.1: the downlink's audio (EARO) feeds the decoder a satellite's
//! transponder carries, its squelch sent as the APRS slot's (SAT-14.3).

use super::*;

/// Satellite mode's own index in [`Radio::tuned`] (after the scope's).
pub(super) const SAT_TUNED: u8 = 6;
/// The UI's transmit slot for the uplink (`ferrite_app::sat::SAT_SLOT`).
#[cfg(feature = "tx")]
pub(super) const SAT_SLOT: u8 = 4;

/// Satellite mode running: the downlink, the uplink for the next key-up (and keyed, the one it is on), the
/// access or arming tone, half duplex.
#[derive(Clone, Copy)]
pub(super) struct SatRun {
    pub down: Freq10,
    pub up: Freq10,
    pub tone: u16,
    pub hd: bool,
    /// The uplink's power (TX-9 levels: the satellite's choice, Low to start; SAT-22).
    pub power: u8,
    /// True for `Kind::Linear` CW/SSB transponders (Dual-BK4829 Internal BFO RX + CW TX).
    pub linear: bool,
    /// Base PLL frequency (`up - 50 Hz`) for glitch-free sub-Hz `REG_40` Doppler tracking while keyed.
    #[cfg(feature = "tx")]
    pub subhz_base: Freq10,
    #[cfg(feature = "tx")]
    pub subhz_saved: Option<radio_chip::Ft8Saved>,
}

impl Radio {
    /// SAT-1: on (or retuned) on the downlink, or off with 0: everything back as before (the next tick retunes the
    /// slots and the active slot's receive path).
    pub(super) async fn sat_rx(&mut self, f: Freq10) {
        if f == 0 {
            #[cfg(feature = "tx")]
            if self.path.keyed().is_some() && self.tx.slot == SAT_SLOT {
                self.sat_unkey().await;
            }
            if self.sat.take().is_some() {
                #[cfg(feature = "tx")]
                if self.bfo.is_some() {
                    self.bfo_stop_sync();
                }
                self.tuned = [None; 2];
                self.live.mode = ModeLive::Off;
                speaker(false);
                let a = self.slots[self.active as usize].freq;
                self.select_rx(a, Cause::Auto).await;
                log(b"sat off", 0);
            }
            return;
        }
        let was = self.sat.replace(SatRun {
            down: f,
            ..self.sat.unwrap_or(SatRun {
                down: 0,
                up: 0,
                tone: 0,
                hd: false,
                power: 0,
                linear: false,
                #[cfg(feature = "tx")]
                subhz_base: 0,
                #[cfg(feature = "tx")]
                subhz_saved: None,
            })
        });
        if was.is_none() {
            // SAT-14: Battery Save's receivers awake (the tick steps it as busy); watch and scans don't run.
            let a = self.save.activity(now_ms());
            self.apply(a).await;
            self.tuned = [None; 2];
            speaker(false);
            log(b"sat on, khz ", f / 100);
        }
        if self.path.keyed().is_none() || self.tx_chip() != Some(Sel::rx(f).chip()) {
            self.sat_tune().await;
        }
    }

    /// The chip that transmits now, if any.
    fn tx_chip(&self) -> Option<u8> {
        #[cfg(feature = "tx")]
        return self.tx.chip;
        #[cfg(not(feature = "tx"))]
        None
    }

    /// The downlink's chip on it, the other chip asleep unless keyed; the receive path to it.
    async fn sat_tune(&mut self) {
        let Some(r) = self.sat.filter(|r| r.down != ferrite_core::msg::SAT_IDLE) else {
            // the pass list: both chips taken, asleep
            #[cfg(feature = "tx")]
            if self.bfo.is_some() {
                self.bfo_stop_sync();
            }
            for n in 0..2u8 {
                if self.tx_chip() != Some(n) {
                    self.tune_chip(n, None).await;
                }
            }
            return;
        };
        #[cfg(feature = "tx")]
        if r.linear {
            if self.path.keyed().is_none() {
                // Linear CW/SSB transponder RX via Dual-BK4829 Internal BFO:
                // place BFO 700 Hz below `r.down` (`rx_freq = r.down + 800 Hz`, `off_hz = -1500 Hz`)
                // so CW on `r.down` lands at 700 Hz pitch and USB voice fills 0..3 kHz cleanly.
                let rx_freq = r.down.saturating_add(80);
                let reg36 = super::rad950::default_bfo_reg36(rx_freq);
                let _ = self.bfo_on(rx_freq, -1500, reg36, true).await;
            }
            return;
        }
        #[cfg(feature = "tx")]
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        let n = Sel::rx(r.down).chip();
        if self.tx_chip() != Some(n) {
            self.tune_chip(n, Some((SAT_TUNED, r.down))).await;
        }
        if self.path.keyed().is_none() {
            if self.tx_chip() != Some(n ^ 1) {
                self.tune_chip(n ^ 1, None).await;
            }
            self.select_rx(r.down, Cause::Auto).await;
        }
    }

    /// The tick in satellite mode (instead of watch and scans): keyed, the sequencer's checks; the downlink's level
    /// and squelch to the UI, its audio on the speaker (in full duplex while keyed too, SAT-11).
    pub(super) async fn sat_tick(&mut self) {
        let Some(r) = self.sat else { return };
        let a = self.save.tick(now_ms(), true);
        self.apply(a).await;
        let now = now_ms() as u32;
        let keyed = self.path.keyed().is_some();
        #[cfg(feature = "tx")]
        if keyed {
            self.tx_tick(now).await;
        }
        let _ = now;
        if !keyed {
            self.sat_tune().await; // back after an unkey (the unkey cleared `tuned`)
        }
        #[cfg(feature = "tx")]
        if r.linear {
            let (rssi, open) = if !keyed {
                if let Some(b) = self.bfo {
                    (self.chip(b.rx_chip).rssi_dbm(), true)
                } else {
                    (-127, false)
                }
            } else {
                (-127, false)
            };
            self.live.mode = ModeLive::Sat { rssi, open };
            return;
        }
        let n = Sel::rx(r.down).chip();
        if r.down == ferrite_core::msg::SAT_IDLE || !self.has(n) || self.tx_chip() == Some(n) || self.tuned[n as usize] != Some((SAT_TUNED, r.down)) {
            // SAT-1 (decision 503): nothing heard with no downlink (the pass list after a pass page: the amp the
            // pass left on stayed on, as `sat_rx` turns it off only at the mode's start)
            if !keyed && SPEAKER_ON.load(core::sync::atomic::Ordering::Relaxed) {
                speaker(false);
            }
            self.aprs_squelch(false);
            self.live.mode = ModeLive::Sat { rssi: -127, open: false };
            return;
        }
        let mut bk = self.chip(n);
        let (rssi, st) = (bk.rssi_dbm(), bk.status());
        // SQL-9.4: a monitor on the active slot (SIDE1 on the pass page) opens the downlink whatever it hears.
        // SAT-25: the downlink is no slot, so a slot's own mute or off doesn't squelch it
        let monitored = self.monitor & 1 << self.active != 0;
        let open = st.squelch_open || monitored;
        let hear = open && !(keyed && r.hd) && !self.muted;
        self.chip(n).af_out(if hear { AfOut::Normal } else { AfOut::Mute });
        // SAT-14.3: the downlink's squelch is the APRS decoder's (a satellite's APRS transponder during its pass;
        // the DSP task captures for AFSK only while the UI asked for it), never while the uplink is keyed
        self.aprs_squelch(hear && !keyed);
        if keyed {
            // SAT-11.1 (decision 433): PB8 on silences the radio's own mic (decision 431), so full duplex keeps it as
            // any key-up has it (off, or held for a speaker mic, SND-12) and hears the downlink on PE4 alone.
            super::pb8(false);
            AMP_EN[1].write(hear);
        } else {
            speaker(hear);
        }
        self.live.mode = ModeLive::Sat { rssi, open };
    }

    /// SAT-8: the uplink for the next key-up; keyed, the transmitting chip retuned there (to confirm on the bench:
    /// a retune while keyed must not click or unlock, SAT-8's open point). SAT-8.1: a retune while keyed passes the
    /// key-up's frequency checks first, or the transmission ends there (a review of Nov 20, 2026: the uplink was
    /// retuned keyed with no band-plan, emergency or power-table check).
    pub(super) async fn sat_up(&mut self, f: Freq10) {
        let Some(r) = self.sat.as_mut() else { return };
        r.up = f;
        #[cfg(feature = "tx")]
        let linear_subhz = if r.linear && r.subhz_saved.is_some() { Some(r.subhz_base) } else { None };
        #[cfg(feature = "tx")]
        if let (Some(n), true) = (self.tx.chip, self.tx.slot == SAT_SLOT && self.path.keyed().is_some()) {
            if self.tuned[n as usize].is_some_and(|(_, was)| was != f) {
                if let Err(why) = self.retune_ok(f).and(if Sel::tx(f).chip() == n { Ok(()) } else { Err(Refusal::OutOfBand) }) {
                    log(b"sat: uplink retune refused ", why as u32);
                    self.transmit_cut().await;
                    return self.refuse(SAT_SLOT, why);
                }
                if let Some(base_f) = linear_subhz {
                    let slope = crate::chan::REG40_SLOPE_1E4.load(core::sync::atomic::Ordering::Relaxed).clamp(2_500, 5_000) as i64;
                    let df_hz = (f as i64 - base_f as i64) * 10;
                    let m = (df_hz * 10_000 + slope / 2) / slope;
                    if (10..=245).contains(&m) {
                        // Glitch-free ~15 us sub-Hz `REG_40` Doppler pull (zero PLL relock!)
                        radio_chip::ft8_bk_set_m(&mut self.chip(n), m as u8);
                        self.tuned[n as usize] = Some((SAT_SLOT, f));
                        return;
                    }
                    // Doppler moved beyond ±40 Hz from PLL center -> re-center PLL at `f - 50 Hz` and `m = +50 Hz`
                    let new_base = f.saturating_sub(5);
                    let w = self.tx.cal.map_or(new_base, |c| c.tx_word(new_base));
                    let m_mid = ((500_000 + slope / 2) / slope).clamp(10, 245) as u8;
                    self.chip(n).set_freq(w * 10);
                    radio_chip::ft8_bk_set_m(&mut self.chip(n), m_mid);
                    if let Some(r) = self.sat.as_mut() {
                        r.subhz_base = new_base;
                    }
                    self.tuned[n as usize] = Some((SAT_SLOT, f));
                    return;
                }
                let pll_f = if self.polar_active() {
                    let slope = crate::chan::REG40_SLOPE_1E4
                        .load(core::sync::atomic::Ordering::Relaxed)
                        .clamp(2_500, 5_000);
                    ferrite_core::uft8::polar_phys::polar_exp8_pll_freq(f, 128, slope)
                } else {
                    f
                };
                let w = self.tx.cal.map_or(pll_f, |c| c.tx_word(pll_f));
                self.chip(n).set_freq(w * 10);
                self.tuned[n as usize] = Some((SAT_SLOT, f));
            }
        }
    }

    /// SAT-8.1: may the keyed uplink move to `f`: the key-up's frequency checks (`TxCal::keyed_retune`) with the
    /// region and Extend TX of the last plan and the key-up's power level.
    #[cfg(feature = "tx")]
    fn retune_ok(&self, f: Freq10) -> Result<(), Refusal> {
        let (region, extend) = self.tx.region.ok_or(Refusal::Locked)?;
        let power = self.tx.data.unwrap_or(self.tx.power[self.tx.slot as usize % 4]).min(2);
        self.tx.cal.ok_or(Refusal::NotCalibrated)?.keyed_retune(f, region, extend, power)
    }

    /// SAT-10, SAT-11: the uplink's tone (keyed: on the transmitting chip now, the arming tone giving way to the
    /// access tone), half duplex and the power for the next key-up.
    pub(super) fn sat_tone(&mut self, tone: u16, hd: bool, power: u8) {
        let Some(r) = self.sat.as_mut() else { return };
        let changed = r.tone != tone;
        let linear = (power & ferrite_core::msg::SAT_POWER_LINEAR) != 0;
        let pwr = (power & !ferrite_core::msg::SAT_POWER_LINEAR).min(2);
        (r.tone, r.hd, r.power, r.linear) = (tone, hd, pwr, linear);
        #[cfg(feature = "tx")]
        if let (Some(n), true) = (self.tx.chip, changed && !linear && self.tx.slot == SAT_SLOT && self.path.keyed().is_some()) {
            self.chip(n).ctcss_tx(tone);
            if tone != 0 {
                radio_chip::tx_hpf_in(&mut self.chip(n)); // SND-15.1: the high-pass in with a sub-tone
            }
        }
        let _ = changed;
    }
}

#[cfg(feature = "tx")]
impl Radio {
    /// PTT on the pass page: the uplink keyed (SAT-11): full duplex on the other chip with the downlink left
    /// receiving, or half duplex (asked for, or both ends on one chip: a V/V transponder, an APRS digipeater) as
    /// a plain key-up; every normal check (region, calibration, battery, duty, PTT since boot: SAT-13).
    pub(super) async fn sat_key(&mut self) {
        let now = now_ms() as u32;
        if let Some(c) = crate::chan::TX_CAL.try_take() {
            (self.tx.cal, self.tx.gauge) = c;
        }
        let Some(r) = self.sat else { return self.refuse(SAT_SLOT, Refusal::Locked) };
        let Some((f, region, extend, _)) = self.tx.plan.take() else {
            return self.refuse(SAT_SLOT, Refusal::Locked);
        };
        if !self.ptt_seen_released() {
            return self.refuse(SAT_SLOT, Refusal::PttAtBoot);
        }
        let polar_ssb = r.linear && !r.hd && self.chips == 0b11;
        if polar_ssb && (crate::hal::clock::mhz() < 200
            || crate::chan::AUX_DIG_OWNER_GEN.load(core::sync::atomic::Ordering::Acquire) != 0)
        {
            return self.refuse(SAT_SLOT, Refusal::Locked);
        }
        if r.linear && self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        let n = Sel::tx(f).chip();
        let fd = !r.hd && !r.linear && n != Sel::rx(r.down).chip();
        let req = Req {
            tx: f,
            rx: r.down,
            kind: if r.linear { TxKind::Data } else { TxKind::Voice },
            person: true,
            confirmed: false,
            am: false,
            rx_only: false,
            busy: false,
            hf_si: false,
            si_on: self.si.mode().is_some(),
            region,
            extend,
            cal_ok: self.tx.cal.is_some(),
            cal_window: self.tx.cal.is_some_and(|c| c.in_window(f)),
            batt_ok: self.battery_ok(),
            power: r.power,
        };
        if let Err(why) = self.tx.seq.check(&req, &self.path, now) {
            return self.refuse(SAT_SLOT, why);
        }
        // CAL-6.1: a band whose curves failed a check is locked; outside every row, not calibrated
        let pa = match self.tx.cal.map(|c| c.pa(f, r.power)) {
            Some(Ok(pa)) => pa,
            Some(Err(why)) => return self.refuse(SAT_SLOT, why),
            None => return self.refuse(SAT_SLOT, Refusal::NotCalibrated),
        };
        if !self.has(n) {
            return self.refuse(SAT_SLOT, Refusal::Locked);
        }
        crate::chan::RF_STATE.fetch_or(crate::chan::RF_BUSY_KEYED, core::sync::atomic::Ordering::Relaxed);
        crate::tasks::gps::pb10_low_now();
        if !fd {
            speaker(false);
        }
        self.ldo_on(n);
        self.tx_take(n); // TX-49.2: DTMF detection, SAME or the pager on the uplink's chip off
        let slope = crate::chan::REG40_SLOPE_1E4.load(core::sync::atomic::Ordering::Relaxed).clamp(2_500, 5_000);
        // Inverting linear transponders (RS-44, FO-29, AO-7B, CAS-4) use LSB uplink (`exp = 8, m0 = 128`).
        let sat_m0: u8 = 128;
        let tx_f = if polar_ssb {
            ferrite_core::uft8::polar_phys::polar_exp8_pll_freq(f, sat_m0, slope)
        } else if r.linear {
            f.saturating_sub(5)
        } else {
            f
        };
        // Store the programmed PLL frequency `tx_f` during key-up so TX-7 read-back (`key_chip`)
        // verifies the exact shifted `REG_38/39` word written by `tx_setup`; keep `DAC2 = 0 V` until
        // `ft8_bk_prime` + `aux_dig_live_start` arm polar modulation so there is zero unmodulated chirp.
        self.tuned[n as usize] = Some((SAT_SLOT, tx_f));
        let setup = self.tx_chip_setup(tx_f, false, if r.linear { 0 } else { r.tone }, r.linear);
        radio_chip::tx_setup(&mut self.chip(n), &setup);
        self.rx_set[n as usize] = None; // SQL-18.10: the next receive tune is the full one
        self.tx.pa = if polar_ssb { 0 } else { pa };
        self.tx.fault = false;
        (self.tx.data, self.tx.slot, self.tx.dialled) = (Some(r.power), SAT_SLOT, false);
        let mic_src = self.mic_route(); // SND-12.7
        self.live.tx = TxLive { keyed: false, slot: SAT_SLOT, mic: 0, refused: None, refusals: self.live.tx.refusals, dtmf_sent: self.live.tx.dtmf_sent, voice: self.live.tx.voice, ptt_stuck: self.live.tx.ptt_stuck, mic_src };
        let mut st = Steps::default();
        let k = if fd { self.tx.seq.key_fd(&req, &mut self.path, now, &mut st) } else { self.tx.seq.key(&req, &mut self.path, now, &mut st) };
        if let Err(why) = k {
            self.unkeyed();
            return self.refuse(SAT_SLOT, why);
        }
        self.run(&st).await;
        if self.tx.fault {
            let mut st = Steps::default();
            self.tx.seq.safe(&mut self.path, now_ms() as u32, &mut st);
            self.run(&st).await;
            self.unkeyed();
            return self.refuse(SAT_SLOT, Refusal::Locked);
        }
        // Track the true radiated RF uplink frequency `f` once TX-7 read-back has passed so `sat_up`
        // detects real Doppler/Trim steps cleanly without spurious retunes.
        self.tuned[n as usize] = Some((SAT_SLOT, f));
        self.tx.chip = Some(n);
        self.live.tx.keyed = true;
        if polar_ssb {
            let saved = radio_chip::ft8_bk_prime(&mut self.chip(n), sat_m0, false);
            let band_idx = ferrite_core::uft8::polar_phys::ssb_pa_band_idx(f);
            let pa_knee = band_idx.map_or(0, |i| crate::chan::SSB_CAL_KNEE[i].load(core::sync::atomic::Ordering::Relaxed));
            let pa_cap = band_idx.map_or(0, |i| crate::chan::SSB_CAL_CAP[i].load(core::sync::atomic::Ordering::Relaxed));
            let voice_cfg = crate::chan::SSB_CAL_VOICE.load(core::sync::atomic::Ordering::Relaxed);
            let mut high_pa = ferrite_core::uft8::polar_phys::polar_hf_linear_cap(
                f,
                self.tx.cal.and_then(|c| c.dac(f, 2)).unwrap_or(pa),
            );
            if pa_cap != 0 && pa_cap < high_pa {
                high_pa = pa_cap;
            }
            let mut pa_eff = ferrite_core::uft8::polar_phys::polar_hf_linear_cap(f, pa);
            if pa_cap != 0 && pa_eff > pa_cap {
                pa_eff = pa_cap;
            }
            if r.power == 0 && pa_knee != 0 {
                let mid_pa = self.tx.cal.and_then(|c| c.dac(f, 1)).unwrap_or(pa_eff);
                pa_eff = ferrite_core::uft8::polar_phys::polar_low_linear_floor(pa_eff, mid_pa.min(high_pa), pa_knee);
            }
            // Pass the satellite plan directly. It does not own the auxiliary staging buffer.
            let polar_config = [1, 10, 12, 0, 4, 0, 0, voice_cfg, pa_knee, pa_cap];
            self.start_polar_mic_codec(n, 0, 0).await;
            if !self.aux_dig_live_start(0, n, afskbk::AUX_POLAR_MIC, sat_m0, pa_eff, high_pa, false, 10, 0, polar_config, saved) {
                self.bk_mute_tx(n);
                radio_chip::ft8_bk_end(&mut self.chip(n), &saved);
                self.sat_unkey().await;
                return self.refuse(SAT_SLOT, Refusal::Locked);
            }
        } else if r.linear {
            let m_mid = ((500_000u64 + slope as u64 / 2) / slope as u64).clamp(10, 245) as u8;
            let saved = radio_chip::ft8_bk_prime(&mut self.chip(n), m_mid, false);
            if let Some(sr) = self.sat.as_mut() {
                sr.subhz_base = tx_f;
                sr.subhz_saved = Some(saved);
            }
        }
        log(if fd { b"sat key fd, khz " } else { b"sat key hd, khz " }, f / 100);
    }

    /// The uplink unkeyed: no end tone or tail (a satellite repeats them to everyone), CW ID as set; the downlink
    /// back on the next tick.
    pub(super) async fn sat_unkey(&mut self) {
        if crate::chan::POLAR_MIC_ACTIVE.swap(false, core::sync::atomic::Ordering::Relaxed) {
            crate::hal::pa::zero();
            self.afsk_bk_stop();
            for n in 0..2u8 {
                if self.has(n) && Some(n) != self.tx.chip {
                    self.chip(n).tx_off();
                    radio_chip::sleep_begin(&mut self.chip(n));
                    self.chip(n).write(bk4829::reg::LDO, 0x0000);
                    self.maybe_awake &= !(1 << n);
                }
            }
        }
        if let (Some(n), Some(saved)) = (self.tx.chip, self.sat.as_mut().and_then(|r| r.subhz_saved.take())) {
            if self.has(n) {
                radio_chip::ft8_bk_end(&mut self.chip(n), &saved);
            }
        }
        let now = now_ms() as u32;
        let mut cfg = self.tx_cfg();
        (cfg.end_tone, cfg.tail) = (false, false);
        let mut st = Steps::default();
        self.tx.seq.release(&cfg, &mut self.path, now, &mut st);
        self.run(&st).await;
        self.tx.data = None;
        self.unkeyed();
        log(b"sat unkey", 0);
    }
}
