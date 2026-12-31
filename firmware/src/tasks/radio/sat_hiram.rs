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
    /// Linear satellite RX BK4829 IF filter (`0` = SSB `±2.5 kHz`, `1` = NAR `±2.0 kHz`, `2` = WID `±3.75 kHz`).
    pub linear_bw: u8,
    /// Linear satellite RX sideband (`false` = USB lower-skirt BFO, `true` = LSB upper-skirt BFO).
    pub linear_lsb: bool,
    /// Base PLL frequency (`up - 50 Hz`) for glitch-free sub-Hz `REG_40` Doppler tracking while keyed.
    #[cfg(feature = "tx")]
    pub subhz_base: Freq10,
    #[cfg(feature = "tx")]
    pub subhz_saved: Option<radio_chip::Ft8Saved>,
    /// Flea-power FSK companion role (`0` Off, `1` FDX RX Master, `2` FDX TX Follower).
    pub comp_role: u8,
    /// True while BK4829 hardware FSK RX is armed on the UHF chip (`FDX TX` idle listener).
    pub comp_fsk_on: bool,
    /// Partial 16-word BK4829 FSK RX buffer and current word count.
    pub comp_rx_buf: [u16; ferrite_core::sat::companion::WORDS],
    pub comp_rx_len: u8,
}

const COMP_FLEA_REG36: u16 = 0x807F;

fn comp_fsk_cfg() -> bk4829::Fsk {
    use ferrite_core::sat::companion as sc;
    bk4829::Fsk {
        mode: sc::FSK_REG58,
        tone_word: sc::FSK_RATE_WORD,
        tone_gain: sc::FSK_TONE_GAIN,
        preamble: sc::FSK_PREAMBLE,
        sync: sc::FSK_SYNC,
        sync4: true,
        crc: sc::FSK_REG5C,
        scramble: false,
        rx_invert: false,
        len: sc::LEN as u16,
    }
}

fn sat_run_default() -> SatRun {
    SatRun {
        down: 0,
        up: 0,
        tone: 0,
        hd: false,
        power: 0,
        linear: false,
        linear_bw: 0,
        linear_lsb: false,
        #[cfg(feature = "tx")]
        subhz_base: 0,
        #[cfg(feature = "tx")]
        subhz_saved: None,
        comp_role: 0,
        comp_fsk_on: false,
        comp_rx_buf: [0; ferrite_core::sat::companion::WORDS],
        comp_rx_len: 0,
    }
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
            if let Some(old) = self.sat.take() {
                if old.comp_fsk_on {
                    let c = Sel::rx(ferrite_core::sat::companion::SYNC_FREQ).chip();
                    if self.has(c) {
                        self.chip(c).fsk_off();
                    }
                }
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
            ..self.sat.unwrap_or_else(sat_run_default)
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
        if self.sat.is_some_and(|r| r.comp_role == ferrite_core::sat::companion::CMD_FDX_TX) {
            if self.path.keyed().is_none() {
                self.sat_comp_fsk_ensure().await;
            }
            return;
        }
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
                // Tight 12.5 kHz-mode BK4829 `REG_43` IF filter (`bits[5:4]=00`, matched strong/weak)
                // keeps the BFO solidly inside the passband skirt while rejecting opposite sideband
                // and adjacent channels, and parks RX BK4829 inside a sliding Doppler window.
                //   bw=0 (SSB): 0x2408 (±2.5 kHz, strong=2/weak=2), center ±1400 Hz, window ±400 Hz
                //   bw=1 (NAR): 0x1208 (±2.0 kHz, strong=1/weak=1), center ±1100 Hz, window ±350 Hz
                //   bw=2 (WID): 0x4808 (±3.75 kHz, strong=4/weak=4), center ±1500 Hz, window ±900 Hz
                let (rf_filter, center_off, half_win): (u16, i64, i64) = match r.linear_bw {
                    1 => (0x1208, 1100, 350),
                    2 => (0x4808, 1500, 900),
                    _ => (0x2408, 1400, 400),
                };
                // In SSB voice mode (`!r.hd`), `r.down` is the suppressed carrier (0 Hz BFO offset)
                // so recovered speech pitch and the paired inverting uplink stay aligned.
                // In CW mode (`r.hd`), offset the BFO by ±700 Hz so a carrier on `r.down` yields
                // a 700 Hz CW pitch while staying zero-beat with the uplink.
                let cw_pitch: Freq10 = if r.hd { 70 } else { 0 };
                let (want_bfo, signed_center) = if r.linear_lsb {
                    (r.down.saturating_add(cw_pitch), center_off)
                } else {
                    (r.down.saturating_sub(cw_pitch), -center_off)
                };
                let default_rx = (want_bfo as i64 - signed_center / 10).max(1) as Freq10;
                let lo = signed_center - half_win;
                let hi = signed_center + half_win;
                let (rx_freq, off_hz) = if let Some(b) = self.bfo {
                    let slip_hz = (want_bfo as i64 - b.freq as i64) * 10;
                    if Sel::rx(b.freq) == Sel::rx(default_rx) && (lo..=hi).contains(&slip_hz) {
                        (b.freq, slip_hz as i16)
                    } else {
                        (default_rx, signed_center as i16)
                    }
                } else {
                    (default_rx, signed_center as i16)
                };
                let reg36 = super::rad950::default_bfo_reg36(rx_freq);
                if !self.bfo.is_some_and(|b| b.freq == rx_freq && b.off_hz == off_hz && b.reg36 == reg36 && b.rf_filter == rf_filter) {
                    let _ = self.bfo_on_bw(rx_freq, off_hz, reg36, true, rf_filter).await;
                }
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
        if self.sat.is_some_and(|s| s.comp_role == ferrite_core::sat::companion::CMD_FDX_TX) {
            if !keyed {
                self.sat_comp_rx_poll();
            }
            let c = Sel::rx(ferrite_core::sat::companion::SYNC_FREQ).chip();
            let rssi = if !keyed && self.has(c) { self.chip(c).rssi_dbm() } else { -127 };
            self.live.mode = ModeLive::Sat { rssi, open: false };
            return;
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
        let pwr = (power & 0x03).min(2);
        let linear_bw = if linear {
            ((power & ferrite_core::msg::SAT_LINEAR_BW_MASK) >> ferrite_core::msg::SAT_LINEAR_BW_SHIFT).min(2)
        } else {
            0
        };
        let linear_lsb = linear && (power & ferrite_core::msg::SAT_LINEAR_LSB) != 0;
        (r.tone, r.hd, r.power, r.linear, r.linear_bw, r.linear_lsb) = (tone, hd, pwr, linear, linear_bw, linear_lsb);
        #[cfg(feature = "tx")]
        if let (Some(n), true) = (self.tx.chip, changed && !linear && self.tx.slot == SAT_SLOT && self.path.keyed().is_some()) {
            self.chip(n).ctcss_tx(tone);
            if tone != 0 {
                radio_chip::tx_hpf_in(&mut self.chip(n)); // SND-15.1: the high-pass in with a sub-tone
            }
        }
        let _ = changed;
    }

    /// Flea-power FSK companion control (`CMD_OFF`, `CMD_FDX_RX`, `CMD_FDX_TX`, `CMD_BURST_NOW`).
    pub(super) async fn sat_comp(&mut self, cmd: u8) {
        use ferrite_core::sat::companion as sc;
        match cmd {
            sc::CMD_OFF => {
                let mut clear_sat = false;
                if let Some(r) = self.sat.as_mut() {
                    let was_fsk = r.comp_fsk_on;
                    r.comp_role = sc::CMD_OFF;
                    r.comp_fsk_on = false;
                    r.comp_rx_len = 0;
                    clear_sat = r.down == ferrite_core::msg::SAT_IDLE;
                    if was_fsk {
                        let c = Sel::rx(sc::SYNC_FREQ).chip();
                        if self.has(c) {
                            self.chip(c).fsk_off();
                        }
                    }
                }
                if clear_sat {
                    self.sat = None;
                } else if self.path.keyed().is_none() {
                    self.sat_tune().await;
                }
            }
            sc::CMD_FDX_RX => {
                let mut sr = self.sat.unwrap_or_else(sat_run_default);
                if sr.down == 0 {
                    sr.down = ferrite_core::msg::SAT_IDLE;
                }
                let was_fsk = sr.comp_fsk_on;
                sr.comp_role = sc::CMD_FDX_RX;
                sr.comp_fsk_on = false;
                sr.comp_rx_len = 0;
                self.sat = Some(sr);
                if was_fsk {
                    let c = Sel::rx(sc::SYNC_FREQ).chip();
                    if self.has(c) {
                        self.chip(c).fsk_off();
                    }
                }
                if self.path.keyed().is_none() && sr.down != ferrite_core::msg::SAT_IDLE {
                    self.sat_tune().await;
                }
            }
            sc::CMD_FDX_TX => {
                let mut sr = self.sat.unwrap_or_else(sat_run_default);
                if sr.down == 0 {
                    sr.down = ferrite_core::msg::SAT_IDLE;
                }
                sr.comp_role = sc::CMD_FDX_TX;
                sr.comp_fsk_on = false;
                sr.comp_rx_len = 0;
                self.sat = Some(sr);
                #[cfg(feature = "tx")]
                if self.bfo.is_some() {
                    self.bfo_stop_sync();
                }
                speaker(false);
                if self.path.keyed().is_none() {
                    self.sat_comp_fsk_ensure().await;
                }
            }
            sc::CMD_BURST_NOW => {
                if self.path.keyed().is_none() && self.sat.is_some() {
                    self.sat_comp_burst().await;
                }
            }
            _ => {}
        }
    }

    /// Ensure the UHF chip is silently listening in BK4829 2400 bps FSK RX on `SYNC_FREQ` (`FDX TX` follower).
    pub(super) async fn sat_comp_fsk_ensure(&mut self) {
        use ferrite_core::sat::companion as sc;
        let c = Sel::rx(sc::SYNC_FREQ).chip();
        if !self.has(c) {
            return;
        }
        if self.sat.is_some_and(|r| r.comp_fsk_on) && self.tuned[c as usize] == Some((SAT_TUNED, sc::SYNC_FREQ)) {
            return;
        }
        speaker(false);
        #[cfg(feature = "tx")]
        if self.bfo.is_some() {
            self.bfo_stop_sync();
        }
        // Sleep the other chip so nothing leaks into our FSK receiver.
        if self.tx_chip() != Some(c ^ 1) {
            self.tune_chip(c ^ 1, None).await;
        }
        self.select_rx(sc::SYNC_FREQ, Cause::Auto).await;
        self.tune_chip(c, Some((SAT_TUNED, sc::SYNC_FREQ))).await;
        let fsk = comp_fsk_cfg();
        {
            let bk = self.chip(c);
            bk.af_out(AfOut::Mute);
            bk.fsk_setup(&fsk);
            bk.fsk_rx(&fsk);
        }
        if let Some(r) = self.sat.as_mut() {
            r.comp_fsk_on = true;
            r.comp_rx_len = 0;
        }
    }

    /// Poll BK4829 FSK RX FIFO during `FDX TX` idle tick (called every 10 ms).
    fn sat_comp_rx_poll(&mut self) {
        use bk4829::int;
        use ferrite_core::sat::companion as sc;
        if !self.sat.is_some_and(|r| r.comp_fsk_on) {
            return;
        }
        let c = Sel::rx(sc::SYNC_FREQ).chip();
        if !self.has(c) {
            return;
        }
        let flags = self.chip(c).interrupts();
        if flags == 0 {
            return;
        }
        let mut buf = self.sat.map_or([0u16; sc::WORDS], |r| r.comp_rx_buf);
        let mut len = self.sat.map_or(0usize, |r| r.comp_rx_len as usize);
        if flags & int::FSK_SYNC != 0 {
            len = 0;
        }
        if flags & int::FSK_FIFO_FULL != 0 {
            let take = (sc::WORDS.saturating_sub(len)).min(4);
            for _ in 0..take {
                buf[len] = self.chip(c).fsk_read();
                len += 1;
            }
        }
        let mut decoded = None;
        if flags & int::FSK_RX_DONE != 0 {
            let take = (sc::WORDS.saturating_sub(len)).min(8);
            for _ in 0..take {
                buf[len] = self.chip(c).fsk_read();
                len += 1;
            }
            let magic = u16::from_be_bytes([sc::MAGIC0, sc::MAGIC1]);
            if len == sc::WORDS && buf[0] == magic {
                let rssi = self.chip(c).rssi_dbm();
                decoded = Some((buf, rssi));
            }
            let fsk = comp_fsk_cfg();
            self.chip(c).fsk_rx(&fsk);
            len = 0;
        }
        if let Some(r) = self.sat.as_mut() {
            r.comp_rx_buf = buf;
            r.comp_rx_len = len as u8;
        }
        if let Some((words, rssi)) = decoded {
            crate::chan::SAT_COMP_RX_PKT.lock(|slot| *slot.borrow_mut() = (words, rssi));
            crate::chan::SAT_COMP_RX_GEN.fetch_add(1, core::sync::atomic::Ordering::Release);
            log(b"sat comp rx, rssi ", rssi as i32 as u32);
        }
    }

    /// Transmit ONE 32-byte flea-power 2400 bps FSK companion sync burst on `SYNC_FREQ` (`433.920 MHz`).
    /// Routes Chip 1 (UHF) through the solid-state UHF PIN-diode TX path with `DAC2 = 0 V` (`pa = 0`: external PA
    /// completely off, zero mechanical relay movement) so `433.920 MHz` exits cleanly through the 70 cm filter at
    /// sub-milliwatt / flea power, then immediately restores BFO/FM downlink RX.
    async fn sat_comp_burst(&mut self) {
        #[cfg(not(feature = "tx"))]
        return;
        #[cfg(feature = "tx")]
        {
            use bk4829::int;
            use ferrite_core::sat::companion as sc;
            #[cfg(feature = "hiram-sat-flight")]
            if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
                crate::chan::SAT_COMP_TX_DONE_STATUS.store(0, core::sync::atomic::Ordering::Release);
                crate::chan::SAT_COMP_TX_DONE_GEN.fetch_add(1, core::sync::atomic::Ordering::Release);
                return;
            }
            if self.path.keyed().is_some() {
                return;
            }
            self.lab_stop_sync();
            if let Some(c) = crate::chan::TX_CAL.try_take() {
                (self.tx.cal, self.tx.gauge) = c;
            }
            let words = crate::chan::SAT_COMP_TX_PKT.lock(|slot| *slot.borrow());
            let is_comp = words[0] == u16::from_be_bytes([sc::MAGIC0, sc::MAGIC1]);
            #[cfg(feature = "hiram-sat-flight")]
            let is_beacon = words[0] == u16::from_be_bytes([b'H', b'S']);
            #[cfg(not(feature = "hiram-sat-flight"))]
            let is_beacon = false;
            if !is_comp && !is_beacon {
                return;
            }
            // Flight health beacons transmit on 435.640 MHz; companion sync bursts use 433.920 MHz.
            let tx_freq = if is_beacon { 43_564_000 } else { sc::SYNC_FREQ };
            let tx_sel = Sel::tx(tx_freq);
            let tx_chip = tx_sel.chip();
            if !self.has(tx_chip) {
                return;
            }
            if self.bfo.is_some() {
                self.bfo_stop_sync();
            }
            speaker(false);
            crate::hal::pa::zero();
            self.ldo_on(tx_chip);
            Timer::after_millis(15).await;
            self.tx_take(tx_chip);
            self.tuned[tx_chip as usize] = Some((SAT_SLOT, tx_freq));
            let setup = self.tx_chip_setup(tx_freq, false, 0, true);
            radio_chip::tx_setup(&mut self.chip(tx_chip), &setup);
            self.rx_set[tx_chip as usize] = None;
            self.tx.pa = 0; // Flea power: DAC2 = 0 V (external PA off)
            self.tx.fault = false;
            (self.tx.data, self.tx.slot, self.tx.dialled) = (Some(0), SAT_SLOT, false);

            let mut st = Steps::default();
            if self.path.key_up(tx_sel, now_ms() as u32, &mut st).is_err() {
                self.unkeyed();
                self.sat_tune().await;
                return;
            }
            self.run(&st).await;
            if self.tx.fault {
                let mut st = Steps::default();
                self.path.unkey(now_ms() as u32, &mut st);
                self.run(&st).await;
                self.unkeyed();
                self.sat_tune().await;
                return;
            }

            let fsk = comp_fsk_cfg();
            let mut tx_ok = true;
            #[cfg(feature = "hiram-sat-flight")]
            if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
                tx_ok = false;
            }
            if tx_ok {
                {
                    let bk = self.chip(tx_chip);
                    bk.write(0x36, COMP_FLEA_REG36);
                    bk.tx_on(bk4829::tx::Source::Tones, true);
                    bk.fsk_setup(&fsk);
                    bk.fsk_send(&fsk, &words);
                }
                // 32 bytes + 6 preamble + 4 sync @ 2400 bps = ~140 ms; poll every 5 ms (capped 250 ms).
                let mut done = false;
                for _ in 0..50u8 {
                    Timer::after_millis(5).await;
                    #[cfg(feature = "hiram-sat-flight")]
                    if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
                        tx_ok = false;
                        break;
                    }
                    if self.chip(tx_chip).interrupts() & int::FSK_TX_DONE != 0 {
                        done = true;
                        break;
                    }
                }
                if !done {
                    tx_ok = false;
                }
                {
                    let bk = self.chip(tx_chip);
                    bk.fsk_tx_end(&fsk);
                    bk.fsk_off();
                    bk.write(0x36, 0);
                }
            }
            let mut st = Steps::default();
            self.path.unkey(now_ms() as u32, &mut st);
            self.run(&st).await;
            self.tx.data = None;
            self.unkeyed();
            self.sat_tune().await;
            #[cfg(feature = "hiram-sat-flight")]
            {
                let flags = (tx_ok as u8) | ((is_beacon as u8) << 1);
                crate::chan::SAT_COMP_TX_DONE_STATUS.store(flags, core::sync::atomic::Ordering::Release);
                crate::chan::SAT_COMP_TX_DONE_GEN.fetch_add(1, core::sync::atomic::Ordering::Release);
            }
            log(b"sat comp tx burst", tx_ok as u32);
        }
    }
}

#[cfg(feature = "tx")]
impl Radio {
    /// PTT on the pass page: the uplink keyed (SAT-11): full duplex on the other chip with the downlink left
    /// receiving, or half duplex (asked for, or both ends on one chip: a V/V transponder, an APRS digipeater) as
    /// a plain key-up; every normal check (region, calibration, battery, duty, PTT since boot: SAT-13).
    pub(super) async fn sat_key(&mut self) {
        #[cfg(feature = "hiram-sat-flight")]
        if !crate::chan::FLIGHT_RF_ALLOWED.load(core::sync::atomic::Ordering::SeqCst) {
            return self.refuse(SAT_SLOT, Refusal::Locked);
        }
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
        self.lab_stop_sync();
        if r.comp_fsk_on {
            let c = Sel::rx(ferrite_core::sat::companion::SYNC_FREQ).chip();
            if self.has(c) {
                self.chip(c).fsk_off();
            }
            if let Some(sr) = self.sat.as_mut() {
                sr.comp_fsk_on = false;
                sr.comp_rx_len = 0;
            }
        }
        let n = Sel::tx(f).chip();
        let comp_tx = r.comp_role == ferrite_core::sat::companion::CMD_FDX_TX;
        let fd = !r.hd && !r.linear && !comp_tx && n != Sel::rx(r.down).chip();
        let rx_check = if r.down >= 10_000_000 { r.down } else { f };
        let req = Req {
            tx: f,
            rx: rx_check,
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
