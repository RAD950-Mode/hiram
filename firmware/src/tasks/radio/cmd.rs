//! The UI's commands.

use super::*;

impl Radio {
    /// MODE-3: the UI stopped renewing the exclusive mode (an app bug, or a UI too busy to run): stop it here and
    /// go back to normal receive, and tell the UI through the snapshot's drop count.
    pub(super) async fn lease_check(&mut self) {
        // Commands still queued (this task was busy, say loading the SSB patch) may hold the renewals.
        if !crate::chan::RADIO.is_empty() {
            return;
        }
        #[cfg(feature = "flavour-hiram")]
        {
            #[cfg(feature = "tx")]
            let tx_busy = self.afsk_bk_on() || self.tx.aux_partial;
            #[cfg(not(feature = "tx"))]
            let tx_busy = false;
            if crate::chan::DSP_BATCH_BUSY.load(core::sync::atomic::Ordering::Relaxed)
                || tx_busy
                || self.rad950.is_some_and(|r| r.tx_active)
            {
                self.lease.renew(now_ms() as u32);
                return;
            }
        }
        let Some(h) = self.lease.expired(now_ms() as u32) else { return };
        log(b"mode lease ran out, stopped ", h as u32);
        self.cmd(h.stop_cmd()).await;
        self.live.lease_drops = self.live.lease_drops.wrapping_add(1);
    }

    /// One command from the UI: what never waits is done outside this state machine ([`Radio::cmd_now`],
    /// ferrite#465), the commands that wait here.
    pub(super) async fn cmd(&mut self, c: RadioCmd) {
        let Some(c) = self.cmd_now(c) else { return };
        match c {
            RadioCmd::TuneSlot { slot, freq } => {
                let i = slot as usize % SLOTS;
                (self.slots[i].freq, self.slots[i].clar) = (freq, 0); // VFO-22: a retune clears the clarifier
                self.scans[i].stop();
                self.chans_off(i);
                let sl = &mut self.live.slots[i];
                (sl.freq, sl.scanning, sl.held) = (freq, false, false);
                if slot == self.active && self.hf.is_none() {
                    self.select_rx(freq, Cause::ActiveSlot).await; // the active slot may move the relay
                }
                self.retune(slot);
                self.save.activity(now_ms());
            }
            RadioCmd::Active(a) => {
                self.active = a % SLOTS as u8;
                if self.hf.is_none() {
                    let f = self.slots[self.active as usize].freq;
                    self.select_rx(f, Cause::ActiveSlot).await;
                }
            }
            RadioCmd::BatterySave(level) => {
                // the RM-08 (13.8 V supply): no Battery Save, its receivers never sleep for it (Low Power Mode's
                // cycle below still runs)
                let level = if ferrite_core::model::MODEL.id == 2 { ferrite_core::rxsleep::Level::Off } else { level };
                let a = self.save.set_level(level, now_ms());
                self.apply(a).await;
            }
            RadioCmd::LowPower(_) if const { ferrite_core::model::NO_LPM } => {}
            RadioCmd::LowPower(on) => {
                let a = self.save.set_cycle(on.then_some(ferrite_core::rxsleep::LOW_POWER), now_ms());
                self.apply(a).await;
            }
            RadioCmd::Activity => {
                let a = self.save.activity(now_ms());
                self.apply(a).await;
            }
            RadioCmd::Broadcast(BroadcastCmd::Seek { up }) => self.bcast_seek(up).await,
            RadioCmd::Broadcast(b) => {
                self.seek_cancel(); // a station, AM or off ends a seek
                // Errors: the UI shows no station. The cable log (TERM-28) says what the SI4732 did.
                let r = self.broadcast(b).await;
                // BCR-2, BCR-5: FM's live report (frequency, signal, stereo, RDS) from here on; the tick polls it.
                self.fm = match (b, &r) {
                    (BroadcastCmd::Off, _) | (BroadcastCmd::Am(_), _) | (_, Err(_)) => None,
                    (_, Ok(f)) => Some(FmRx { freq: *f, rds: si4732::rds::Rds::init(), poll_at: 0, rds_turn: false }),
                };
                // A new station (or none): nothing of the last one's RDS carries over.
                if matches!(self.live.mode, ModeLive::Fm { .. }) {
                    self.live.mode = ModeLive::Off;
                }
                match (b, r.is_ok()) {
                    (BroadcastCmd::Off, _) => log(b"si off", 0),
                    (BroadcastCmd::Fm(f), true) => log(b"si fm ok, 10 khz ", f as u32),
                    (BroadcastCmd::Am(k), true) => log(b"si am ok, khz ", k as u32),
                    (BroadcastCmd::Seek { .. }, true) => {} // its own arm above
                    (_, false) => log(b"si FAILED, cmd ", match b { BroadcastCmd::Fm(_) => 1, BroadcastCmd::Am(_) => 2, _ => 3 }),
                }
                if r.is_ok() && b != BroadcastCmd::Off {
                    if let Ok(q) = self.si.rsq(&mut BusyDelay) {
                        log(b"si rssi dbuv ", q.rssi as u32);
                        log(b"si snr db ", q.snr as u32);
                    }
                }
            }
            RadioCmd::Hf { freq, mode, on } => self.hf(freq, mode, on).await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::HfSpeaker(on) => {
                self.hf_spk_muted = !on;
                #[cfg(feature = "tx")]
                let bfo_on = self.bfo.is_some();
                #[cfg(not(feature = "tx"))]
                let bfo_on = false;
                if self.hf.is_some() || bfo_on {
                    speaker(on && !self.muted);
                }
            }
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Rad950Rx { dial, rx_corr_hz, on } => self.rad950_rx(dial, rx_corr_hz, on).await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Rad950Bw(bw) => self.rad950_set_bw(bw),
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::Rad950Tx { freq, power, hold_path } => self.rad950_tx(freq, power, hold_path).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::Ft8Tx { freq, power, m0 } => self.ft8_tx(freq, power, m0).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::WsprTx { freq, power, m0 } => self.wspr_tx(freq, power, m0).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::HfSelfCal { freq } => self.hf_self_cal(freq).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::SsbPaCal { freq } => self.ssb_pa_cal(freq).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::SsbVoiceSetup { on } => self.ssb_voice_setup(on).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::Bfo { freq, on } => self.bfo_cmd(freq, on).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::SubHzTx { .. } | RadioCmd::SubHzStart { .. } | RadioCmd::SubHzStop(_) => {
                use ferrite_app::link::subhz::{Operation, Request, STATUS};
                let (ticket, plan, op) = match c {
                    RadioCmd::SubHzStart { ticket, region, extend } => {
                        let req = crate::chan::SUBHZ_START.lock(|slot| slot.take());
                        let Some(Request { ticket: staged, op }) = req else {
                            STATUS.refuse(ticket);
                            return;
                        };
                        if staged != ticket || !STATUS.pending(ticket) {
                            STATUS.refuse(ticket);
                            return;
                        }
                        (Some(ticket), Some((region, extend)), op)
                    }
                    RadioCmd::SubHzStop(ticket) => (Some(ticket), None, Operation::Stop),
                    // Local flight bridge requests stop or flea only.
                    RadioCmd::SubHzTx { freq, m, gain_flea, pa } => {
                        let op = if freq == 0 { Operation::Stop } else { Operation::Start { freq, m, gain_flea, pa } };
                        (None, None, op)
                    }
                    _ => unreachable!(),
                };
                let ok = self.subhz_tx(op, plan).await;
                if let Some(ticket) = ticket {
                    if ok {
                        STATUS.applied(ticket);
                    } else {
                        STATUS.refuse(ticket);
                    }
                }
            }
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::AuxDigTx(gen) => {
                if self.aux_dig_tx(gen).await {
                    if !self.afsk_bk_on() && ferrite_app::link::voice_tx_is_pending_start() {
                        afskbk::finalize_voice_tx(0, 3);
                    }
                    let _ = crate::chan::AUX_DIG_OWNER_GEN.compare_exchange(
                        gen,
                        0,
                        core::sync::atomic::Ordering::AcqRel,
                        core::sync::atomic::Ordering::Relaxed,
                    );
                    if self.rad950.is_some() && !crate::chan::RAD950_TX_DONE.signaled() {
                        crate::chan::RAD950_TX_DONE.signal(10);
                    }
                }
            }
            #[cfg(all(not(feature = "tx"), feature = "flavour-hiram"))]
            RadioCmd::SsbPaCal { .. } => crate::chan::SSB_PA_CAL_DONE.signal(None),
            #[cfg(all(not(feature = "tx"), feature = "flavour-hiram"))]
            RadioCmd::SsbVoiceSetup { .. } => crate::chan::SSB_VOICE_DONE.signal(None),
            #[cfg(all(not(feature = "tx"), feature = "flavour-hiram"))]
            RadioCmd::Rad950Tx { .. }
            | RadioCmd::Ft8Tx { .. }
            | RadioCmd::WsprTx { .. }
            | RadioCmd::HfSelfCal { .. }
            | RadioCmd::Bfo { .. }
            | RadioCmd::SubHzTx { .. }
            | RadioCmd::SubHzStart { .. }
            | RadioCmd::SubHzStop(_)
            | RadioCmd::AuxDigTx { .. } => {}
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Rad950Abort => self.rad950_abort().await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Rad950Monitor(on) => self.rad950_monitor(on),
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::RtcwRx { dial, rx_corr_hz, bw_on } => {
                if bw_on == 0 {
                    self.rtcw_rx(dial, rx_corr_hz, 0, 0, 0, false, false).await
                } else {
                    let lsb = (bw_on & 0x80) != 0;
                    let v = (bw_on & 0x7F).saturating_sub(1);
                    self.rtcw_rx(dial, rx_corr_hz, v % 6, (v / 6) % 3, (v / 18).min(3), lsb, true).await
                }
            }
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::RtcwTx { freq, power, on } => self.rtcw_tx(freq, power, on).await,
            #[cfg(all(not(feature = "tx"), feature = "flavour-hiram"))]
            RadioCmd::RtcwTx { .. } => {}
            #[cfg(all(feature = "tx", feature = "hiram-exp"))]
            RadioCmd::HiramLab(gen) => self.hiram_lab_cmd(gen).await,
            #[cfg(all(feature = "flavour-hiram", not(all(feature = "tx", feature = "hiram-exp"))))]
            RadioCmd::HiramLab(_) => {}
            RadioCmd::Shutdown => {
                // TX-33: power off while keyed (a pass of the repeater too) unkeys first: PA drive 0, the chip out
                // of transmit, the unkey wait, every select off, before any chip sleeps or the SI4732 is touched
                // (TX audit M6). Stock unkeys nothing at power off (PE0, the save, then PA11 cleared).
                // Each step in the cable log at its time (ms since boot, as the UI's "power off" lines).
                log(b"shutdown: start at ms ", now_ms() as u32);
                #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
                self.lab_stop_sync();
                #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
                if self.voice_setup_active() {
                    crate::chan::POLAR_MIC_ACTIVE.store(false, core::sync::atomic::Ordering::Relaxed);
                    self.voice_setup_stop();
                }
                #[cfg(feature = "tx")]
                if self.path.keyed().is_some() || self.tx.seq.keyed() {
                    let mut s = Steps::default();
                    self.tx.seq.safe(&mut self.path, now_ms() as u32, &mut s);
                    self.run(&s).await;
                    self.unkeyed();
                    log(b"shutdown: unkeyed at ms ", now_ms() as u32);
                }
                for n in 0..2u8 {
                    self.tune_chip(n, None).await;
                }
                self.seek_cancel();
                let _ = self.broadcast(BroadcastCmd::Off).await;
                let mut s = Steps::default();
                self.path.safe(now_ms() as u32, &mut s);
                self.run(&s).await;
                speaker(false);
                log(b"shutdown: chips off at ms ", now_ms() as u32);
            }
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::Counter(on) => self.counter(on).await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Counter(_) => {}
            RadioCmd::Beep { hz, ms } => self.beep(hz, ms).await,
            RadioCmd::PermitPreview => {
                self.permit_play(false, || false).await;
            }
            RadioCmd::Chime { sound, level } => self.chime(sound, level).await,
            RadioCmd::BootSound { at } => self.boot_sound(at).await,
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::Sweep { centre, step, on } => {
                self.sweep_hold.clear();
                self.scope(centre, step, on).await
            }
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Sweep { .. } => {}
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::ScopeListen { freq, mode } => self.scope_listen(freq, mode).await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::ScopeListen { .. } => {}
            #[cfg(all(feature = "tx", not(feature = "flavour-hiram")))]
            RadioCmd::Crossband(c) => self.crossband(c).await,
            #[cfg(all(feature = "tx", feature = "flavour-hiram"))]
            RadioCmd::Crossband(_) => {}
            RadioCmd::SatRx(f) => self.sat_rx(f).await,
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::AcarsRx(f) => self.acars_rx(f).await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::AcarsRx(_) => {}
            RadioCmd::SatUp(f) => self.sat_up(f).await,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::SatComp(c) => self.sat_comp(c).await,
            #[cfg(feature = "tx")]
            RadioCmd::Transmit { slot: sat::SAT_SLOT, on } if self.sat.is_some() => {
                if on {
                    self.sat_key().await;
                } else {
                    self.sat_unkey().await;
                }
            }
            #[cfg(feature = "tx")]
            RadioCmd::Transmit { slot, on } => {
                // XB-14: local PTT interrupts a pass (unkeyed first) and holds the repeater until it's released.
                #[cfg(not(feature = "flavour-hiram"))]
                if on {
                    self.xb_hold(true).await;
                }
                self.transmit(slot, on, None).await;
                #[cfg(not(feature = "flavour-hiram"))]
                if !on {
                    self.xb_hold(false).await;
                }
            }
            #[cfg(feature = "tx")]
            RadioCmd::TxCut { .. } => {
                // LINK-20, TX-47: a remote key-up lost: unkeyed as a cut, the carrier dropped at once.
                self.transmit_cut().await;
                #[cfg(not(feature = "flavour-hiram"))]
                self.xb_hold(false).await;
            }
            #[cfg(feature = "tx")]
            RadioCmd::TransmitData { slot, power, on } => self.transmit(slot, on, Some(power)).await,
            _ => {}
        }
    }

    /// The part of a command that never waits (ferrite#465: kept out of [`Radio::cmd`]'s state machine): the lease,
    /// the channel scans' share, and every command done without a wait. A command that waits comes back for `cmd`.
    #[inline(never)]
    fn cmd_now(&mut self, c: RadioCmd) -> Option<RadioCmd> {
        let now = now_ms() as u32;
        self.lease.note(&c, now); // MODE-3
        // Channel scans: the set, priorities, resume rule, start, and the frequencies the UI answers with; one
        // a stopped scan waited for is tuned now.
        if let Some((i, f)) = self.chans.cmd(&c, &mut self.scans, now) {
            self.slots[i].freq = f;
            self.live.slots[i].freq = f;
            self.scan_look(i); // SCAN-28
        }
        match c {
            RadioCmd::ScanChans { slot, .. } => {
                self.chans_start(slot as usize % SLOTS); // SCAN-28
                let sl = &mut self.live.slots[slot as usize % SLOTS];
                (sl.scanning, sl.held, sl.hits, sl.skips) = (true, false, 0, 0);
                log(b"scan start (channels) slot ", slot as u32);
            }
            RadioCmd::DualScan(_)
            | RadioCmd::ScanSet { .. }
            | RadioCmd::ScanPrio { .. }
            | RadioCmd::ScanSkipAt { .. }
            | RadioCmd::ScanHeldAt { .. }
            | RadioCmd::ScanResume { .. }
            | RadioCmd::ScanEntry { .. }
            | RadioCmd::ScanEntryLook { .. }
            | RadioCmd::ScanEntryTx { .. }
            | RadioCmd::ScanEntryTxTone { .. } => {}
            RadioCmd::SlotParam { slot, param, value } => self.param(slot, param, value),
            RadioCmd::Watch(m) => self.watch_set = m,
            RadioCmd::Awake(m) => self.keep = m,
            RadioCmd::AprsSlot(m) => {
                // APRS-55: a slot that gains or loses APRS retunes, for the receive set-up (the unkey retunes anyway).
                let changed = self.aprs_slots ^ m;
                self.aprs_slots = m;
                if self.path.keyed().is_none() {
                    (0..SLOTS as u8).filter(|s| changed & 1 << s != 0).for_each(|s| self.retune(s));
                }
            }
            // WATCH-16.3: the slot that transmitted (PTT B keys B) keeps listening with the active one
            RadioCmd::PauseWatch(secs) => self.watcher.pause(now, secs, 1 << (self.live.tx.slot as usize % SLOTS)),
            RadioCmd::Scan { slot, on } => self.scan(slot, on),
            RadioCmd::ScanRangeSet { slot, what, f } => self.scan_range_set(slot, what, f),
            RadioCmd::ScanSkip { slot, hits } => {
                let i = slot as usize % SLOTS;
                let o = if self.scans[i].hits != hits {
                    scan::Out::default() // meant for the call before
                } else if self.chans.is_on(i) {
                    self.chans.skip_once(i, &mut self.scans[i], now)
                } else {
                    let r = Range { skipped: if self.preset_slot as usize == i { &self.preset_skips[..self.preset_n as usize] } else { &[] }, ..self.ranges[i] };
                    self.scans[i].skip_once(&scan::Walk::Range(r), now)
                };
                self.scan_out(i, o);
            }
            RadioCmd::ScanDir { slot, up, .. } => {
                let i = slot as usize % SLOTS;
                let o = if self.chans.is_on(i) {
                    self.chans.dir(i, &mut self.scans[i], up, now)
                } else {
                    let r = Range { skipped: if self.preset_slot as usize == i { &self.preset_skips[..self.preset_n as usize] } else { &[] }, ..self.ranges[i] };
                    self.scans[i].dir(up, &scan::Walk::Range(r), now)
                };
                self.scan_out(i, o);
            }
            RadioCmd::Monitor { slot, on } => self.monitor = self.monitor & !(1 << slot) | (on as u8) << slot,
            RadioCmd::Mute(m) => self.user_mute = m,
            RadioCmd::SlotOff(m) => self.user_off = m,
            RadioCmd::ScanTx(on) => self.scan_tx = on,
            RadioCmd::ToneLevel(l) => self.tone_level = l.min(2),
            RadioCmd::AudioFilters(f) => {
                #[cfg(feature = "tx")]
                {
                    self.tx_af_off = radio_chip::tx_voice_off(&f); // the next key-up's (SND-15.1)
                }
                let rx_off = radio_chip::rx_voice_off(&f);
                if self.rx_af_off != rx_off {
                    self.rx_af_off = rx_off;
                    // SND-15.2: each chip receiving now: only the voice bits, where they change (no retune: no click,
                    // no packet cut); a chip asleep or keyed has no receive set-up and takes them at its next tune
                    // (a bench override of REG_2B, TERM-42, keeps the register: noted, written at the next tune)
                    #[cfg(feature = "bench")]
                    let bench_af = self.rxaf.is_some() || self.holds.iter().any(|h| h.0 == bk4829::reg::AF_FILTERS);
                    #[cfg(not(feature = "bench"))]
                    let bench_af = false;
                    for n in 0..2u8 {
                        if let (Some(was), Some((s, _))) = (self.rx_set[n as usize], self.tuned[n as usize]) {
                            let voice_off = self.voice_rx_off(s);
                            let now = if bench_af {
                                radio_chip::RxSetup { voice_off, ..was }
                            } else {
                                radio_chip::rx_voice_switch(self.chip(n), &was, voice_off)
                            };
                            self.rx_set[n as usize] = Some(now);
                            self.rx_data_sync(n, &now); // SND-16: 0 7 5 9's noise gate, live too
                        }
                    }
                }
            }
            RadioCmd::BeepVol(v) => {
                // SND-3, SND-3.1: Low, Mid, High, Max. The DAC beep at levels 5, 7, 9, 11 (11 full scale); the DTMF
                // sidetone (on the BK4829, it goes on air) at the matching points of the generator's 1-5 scale, Max as High.
                self.beep_gain = tonegen::sidetone_gain(v);
                self.beep_level = tonegen::beep_level(v);
            }
            #[cfg(feature = "tx")]
            RadioCmd::MicGain(g, s) => (self.tx.mic, self.tx.spk_mic) = (g.clamp(1, ferrite_core::vox::MIC_MAX), s.clamp(1, ferrite_core::vox::MIC_MAX)),
            #[cfg(feature = "tx")]
            RadioCmd::TxTimeout(s) => self.tx.timeout_s = s.clamp(30, 600),
            #[cfg(not(feature = "tx"))]
            RadioCmd::MicGain(..) | RadioCmd::TxTimeout(_) => {}
            #[cfg(feature = "tx")]
            RadioCmd::Vox { level, tail } => {
                self.tx.vox = (level.min(9), tail.max(1));
                if level == 0 {
                    self.tx.vox_det = ferrite_core::vox::Vox::new();
                    self.live.tx.voice = false;
                }
            }
            #[cfg(feature = "tx")]
            RadioCmd::VoxScreen(ok) => self.tx.vox_screen = ok,
            // Nothing keys in this build, so VOX has nothing to do.
            #[cfg(not(feature = "tx"))]
            RadioCmd::Vox { .. } | RadioCmd::VoxScreen(_) => {}
            // SND-12, from the input task: as stock, PE1 follows the speaker mic and PB8 goes on with it. Removed,
            // PB8 stays as it is (it may carry receive or repeat audio now) until the next speaker change clears it.
            RadioCmd::Accessory(on) => {
                #[cfg(feature = "flavour-hiram")]
                if crate::chan::POLAR_MIC_ACTIVE.load(core::sync::atomic::Ordering::Relaxed) {
                    return None;
                }
                #[cfg(feature = "flavour-hiram")]
                let on = on && !crate::chan::RTCW_POGO_PADDLE.load(core::sync::atomic::Ordering::Relaxed);
                ACC_ROUTE.write(on);
                if on {
                    AMP_EN[0].write(true);
                }
            }
            RadioCmd::BcastSlot(s) => self.bcast_slot = s,
            RadioCmd::HfSeek { up } => self.hf_seek(up),
            RadioCmd::SiOpts(o) => {
                // BCR-32, HF-35: kept for the next power-up, and applied now if the SI4732 runs
                if o != self.si_opts {
                    self.si_opts = o;
                    if si_apply(&mut self.si, o).is_err() {
                        log(b"si opts FAILED", 0);
                    }
                }
            }
            RadioCmd::Lease => {} // MODE-3: renewed above (`Lease::note`)
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::Same(on) => self.same_on = on,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Same(_) => {}
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::Pager(baud) => self.pager.baud = baud, // DEC-23
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::Pager(_) => {} // POCSAG pager stripped on Hiram
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::DtmfRx(on) => self.dtmf_on = on,
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::DtmfRx(_) => {}
            RadioCmd::CwRx(on) => self.cw_on = on,
            RadioCmd::PermitVol(v) => self.permit_vol = v.clamp(ferrite_core::permit::VOL_MIN, ferrite_core::permit::VOL_MAX),
            RadioCmd::PermitStep { i, hz, ms } => {
                if let Some(s) = self.permit.get_mut(i as usize) {
                    *s = (hz, ms);
                }
            }
            #[cfg(feature = "tx")]
            RadioCmd::ToneBurst { on } => self.keyed_tone(if on { Some(1750) } else { None }, None),
            #[cfg(feature = "tx")]
            RadioCmd::Dtmf { key, on } => self.keyed_tone(None, if on { tonegen::dtmf_symbol(key) } else { None }),
            // Without the `tx` build nothing is keyed, so there is nothing to send them on.
            #[cfg(not(feature = "tx"))]
            RadioCmd::ToneBurst { .. } | RadioCmd::Dtmf { .. } => {}
            #[cfg(feature = "tx")]
            RadioCmd::TxTones { phase, cw, sidetone } => (self.tx.phase, self.tx.cw, self.tx.sidetone) = (phase.min(3), cw.min(2), sidetone),
            #[cfg(feature = "tx")]
            RadioCmd::CwCall { chunk, text } => {
                let at = (chunk as usize).min(1) * 5;
                self.tx.cw_call[at..at + 5].copy_from_slice(&text);
                self.tx.cw_len = self.tx.cw_call.iter().position(|&c| c == 0).unwrap_or(10) as u8;
            }
            #[cfg(feature = "tx")]
            RadioCmd::DtmfTiming { ms, delay_10ms } => self.tx.dtmf = (ms.clamp(50, 200), delay_10ms.min(100)),
            #[cfg(feature = "tx")]
            RadioCmd::DtmfSeq { chunk, keys } => {
                let at = (chunk as usize).min(3) * 5;
                let n = (16 - at).min(5);
                self.tx.digits[at..at + n].copy_from_slice(&keys[..n]);
            }
            #[cfg(feature = "tx")]
            RadioCmd::DtmfSend { len } => self.dial(len),
            // Nothing transmits in this build.
            #[cfg(not(feature = "tx"))]
            RadioCmd::TxTones { .. }
            | RadioCmd::CwCall { .. }
            | RadioCmd::DtmfTiming { .. }
            | RadioCmd::DtmfSeq { .. }
            | RadioCmd::DtmfSend { .. } => {}
            // Not on the radio yet, each waiting on something named in the manual's Status lines: band scope,
            // tone search, crossband (chapters 21, 22, 19): their own exclusive modes, after 2d.
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::ScopeCfg { bars, dwell, strip } => self.scope_cfg = (bars, dwell, strip),
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::ScopeCfg { .. } => {}
            // SCOPE-14: the pass starts again from its first point once the hold is over.
            #[cfg(not(feature = "flavour-hiram"))]
            RadioCmd::SweepHold => {
                let now = now_ms() as u32;
                if let Some(sc) = self.scope.as_mut().filter(|sc| sc.listen == 0) {
                    if self.sweep_hold.input(now) {
                        (sc.i, sc.started, sc.look) = (0, now, 0);
                        self.scope_point();
                    }
                }
            }
            #[cfg(feature = "flavour-hiram")]
            RadioCmd::SweepHold => {}
            // Tone search: its own exclusive mode (TSRCH-3); until Oct 15, 2026 this dropped it.
            RadioCmd::ToneSearch { slot, on } => self.tone_search(slot, on),
            // XB-2: no transmit in this build; the UI refuses first, and the radio says so too.
            #[cfg(not(feature = "tx"))]
            RadioCmd::Crossband(c) => {
                let stopped = ferrite_core::xb::Stop::NoTx as u8;
                self.live.mode = if c.is_some() { ModeLive::Xb(ferrite_core::msg::XbLive { stopped, ..Default::default() }) } else { ModeLive::Off };
            }
            #[cfg(feature = "tx")]
            RadioCmd::TxPlan { tx, region, extend, confirmed } => {
                let r = Region::ALL.get(region as usize).copied().unwrap_or(Region::Other);
                self.tx.plan = Some((tx, r, extend, confirmed));
                self.tx.region = Some((r, extend));
            }
            // SatRx / AcarsRx / SatUp handled in cmd() above (async).
            RadioCmd::SatTone { tone, hd, power } => self.sat_tone(tone, hd, power),
            // Transmit / TxCut / TransmitData handled in cmd() above (async).
            // Transmit code is out of this build: the UI refuses first (RX-only build).
            #[cfg(not(feature = "tx"))]
            RadioCmd::Transmit { .. } | RadioCmd::TxCut { .. } | RadioCmd::TransmitData { .. } | RadioCmd::TxPlan { .. } => {}
            _ => return Some(c),
        }
        None
    }
}
