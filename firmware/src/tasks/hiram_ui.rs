//! Hiram flavour UI-task helpers (RAD950, FT8, WSPR, Scatter, RTCW, RFI Hunter, Phased-Array I/Q,
//! and Aux Digital / Polar Voice TX staging). Placed in `.slow_text` beside `tasks::ui`.

use super::ui::{now_ms, Out};
use crate::chan::{BT_OUT, TERM_OUT};
use core::sync::atomic::Ordering::Relaxed;
use embassy_time::Instant;
use ferrite_app::ports::{Port, Ports};
use ferrite_app::App;
use ferrite_core::msg::{Device, LiveAll, RadioCmd};

#[inline(never)]
pub(super) fn step_phased_iq(
    ports: &mut Ports,
    app: &mut App,
    store: &crate::store::Store,
    dev: &Device,
    live: &LiveAll,
    phased_port: &mut Option<Port>,
    cable_free: bool,
) {
    if let Some((port, on, center_hz, rate_hz)) = ports.take_phased() {
        if on && center_hz != 0 {
            crate::chan::BFO_CENTER_HZ.store(center_hz, Relaxed);
        }
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Phased { center_hz, rate_hz, on });
        *phased_port = on.then_some(port);
        if on {
            super::dsp::PHASED_DROPS.store(0, Relaxed);
        }
    }
    if phased_port.is_some() && !app.phased.streaming {
        // User pressed BACK on Phased Node screen -> stop DSP cleanly
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Phased { center_hz: 0, rate_hz: 0, on: false });
        *phased_port = None;
    }
    if let Some(pace) = ports.take_bt_pace() {
        crate::chan::BT_PACE_FAST.store(pace.pack(), Relaxed);
    }
    if let Some(req) = app.phased.bfo_pending {
        #[cfg(feature = "tx")]
        crate::chan::BFO_REQUEST.lock(|slot| {
            if req.dispatch(slot, |id| crate::chan::RADIO.try_send(RadioCmd::Bfo(id)).is_ok()) {
                app.phased.bfo_pending = None;
            }
        });
        #[cfg(not(feature = "tx"))]
        {
            ferrite_core::bfo::STATUS.refuse(req.ticket);
            app.phased.bfo_pending = None;
        }
    }
    if let Some(req) = ports.take_subhz_tx() {
        use ferrite_app::link::subhz::STATUS;
        let ticket = req.ticket;
        #[cfg(feature = "tx")]
        {
            use crate::chan::{RADIO, SUBHZ_START};
            use ferrite_app::link::subhz::Operation;
            if req.op == Operation::Stop {
                if RADIO.try_send(RadioCmd::SubHzStop(ticket)).is_err() {
                    STATUS.refuse(ticket);
                }
            } else if let Some(&region) = ferrite_core::txplan::Region::ALL.get(app.settings().region as usize) {
                let extend = app.settings().extend_tx;
                SUBHZ_START.lock(|cell| {
                    if let Some(previous) = cell.take() {
                        cell.set(Some(previous));
                        STATUS.refuse(ticket);
                    } else if STATUS.pending(ticket) && RADIO.try_send(RadioCmd::SubHzStart { ticket, region, extend }).is_ok() {
                        // The same critical section guards Radio taking the request.
                        cell.set(Some(req));
                    } else {
                        STATUS.refuse(ticket);
                    }
                });
            } else {
                STATUS.refuse(ticket);
            }
        }
        #[cfg(not(feature = "tx"))]
        STATUS.refuse(ticket);
    }
    #[cfg(feature = "tx")]
    if let Some((req, reserved_gen)) = ports.take_aux_dig_tx_reserved() {
        stage_aux_dig_tx_reserved(app, req, reserved_gen);
    }
    if let Some(f_hz) = ports.take_hf_prealign() {
        let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::HfSelfCal { freq: f_hz / 10 });
    }
    if let Some(drift) = ports.take_wspr_drift() {
        crate::chan::WSPR_DRIFT_MHPM.store(drift, Relaxed);
    }
    if let Some(on) = ports.take_tone_cal() {
        if on {
            crate::chan::TONE_CAL_LIVE_DHZ.store(0, Relaxed);
        }
        let kind = if on { ferrite_core::msg::DecoderKind::ToneCal } else { ferrite_core::msg::DecoderKind::Off };
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Decoder(kind));
    }
    {
        let s0 = crate::chan::BFO_STAT0.load(Relaxed);
        let s1 = crate::chan::BFO_STAT1.load(Relaxed);
        app.phased.bfo_stat = [
            (s0 & 0xFF) as u8,
            ((s0 >> 8) & 0xFF) as u8,
            ((s0 >> 16) & 0xFF) as u8,
            (s1 & 0xFF) as u8,
            ((s1 >> 8) & 0xFF) as u8,
            ((s1 >> 16) & 0xFF) as u8,
            ((s1 >> 24) & 0xFF) as u8,
        ];
        let sl = crate::chan::REG40_SLOPE_1E4.load(Relaxed).to_le_bytes();
        let td = crate::chan::TONE_CAL_LIVE_DHZ.load(Relaxed).to_le_bytes();
        let wd = crate::chan::WSPR_DRIFT_MHPM.load(Relaxed).to_le_bytes();
        app.phased.cal_stat = [sl[0], sl[1], td[0], td[1], wd[0], wd[1]];
    }
    if *phased_port == Some(Port::Bt) && !ports.bt_connected(app, now_ms()) {
        let _ = crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Phased { center_hz: 0, rate_hz: 0, on: false });
        app.phased.streaming = false;
        *phased_port = None;
        // Restore safe macOS/Android default fast pacing whenever Bluetooth disconnects.
        crate::chan::BT_PACE_FAST.store(ferrite_core::link::BtPace::FAST.pack(), Relaxed);
    }
    if let Some(pp) = *phased_port {
        let (pnt_fix, pnt_sats) = match store.extra.gps.onboard_fix() {
            Some(g) if g.fix >= 2 => (g.fix.min(3), g.used),
            Some(g) if g.on => (1, g.used),
            _ => (if app.gps_cfg().on { 1 } else { 0 }, 0),
        };
        let meta = ferrite_core::phased::pack_flags(
            pnt_fix,
            pnt_sats,
            app.settings().hf.agc > 0,
            false,
            app.phased.muted,
            app.phased.ref_state == 2,
            live.tx.keyed,
            matches!(app.screen(), ferrite_app::Screen::Phased(_)),
            dev.battery_pct,
        );
        super::dsp::PHASED_META.store(meta, Relaxed);
        while let Ok(pkt) = super::dsp::PHASED_IQ.try_receive() {
            ports.push_phased(pp, &pkt, &mut Out(&TERM_OUT, cable_free), &mut Out(&BT_OUT, true));
            app.phased.pkts = app.phased.pkts.wrapping_add(1);
            if pp == Port::Cable && cable_free {
                crate::hal::uart::tx_ring(crate::report::UART_CPS, &TERM_OUT);
            }
        }
        app.phased.iq_rms = super::dsp::PHASED_RMS.load(Relaxed);
        app.phased.drops = super::dsp::PHASED_DROPS.load(Relaxed).min(u16::MAX as u32) as u16;
    }
}

/// Out-of-line auxiliary digital TX encoder writing directly into static `chan::AUX_DIG_BUF` (zero stack bloat).
/// Local/UI producers call `stage_aux_dig_tx` (`reserved_gen = 0`), which reserves `AUX_DIG_OWNER_GEN` atomically
/// before touching `AUX_DIG_BUF`. Cable/BT link requests already hold `reserved_gen != 0` from `handle_phased_iq`.
#[cfg(feature = "tx")]
#[inline(never)]
fn stage_aux_dig_tx(app: &App, req: ferrite_app::link::AuxDigReq) {
    stage_aux_dig_tx_reserved(app, req, 0);
}

#[cfg(feature = "tx")]
#[inline(never)]
fn stage_aux_dig_tx_reserved(app: &App, req: ferrite_app::link::AuxDigReq, reserved_gen: u32) {
    if req.freq_hz == 0 {
        // Durable priority stop: invalidate all staged/queued/in-progress generations <= current,
        // latch non-droppable stop generation, and wake Radio immediately without touching `RADIO`.
        let cur = ferrite_app::link::aux_dig_gen_load();
        crate::chan::AUX_DIG_CANCEL_GEN.store(cur, core::sync::atomic::Ordering::Release);
        let reason = if req.m0 != 0 { req.m0 } else { 1 };
        crate::chan::AUX_DIG_STOP_REASON.store(reason, core::sync::atomic::Ordering::Release);
        crate::chan::AUX_DIG_STOP_REQ.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        super::radio::afskbk::EDGE.signal(());
        return;
    }
    let text = &req.text[..(req.text_len as usize).min(32)];
    let f10 = req.freq_hz / 10;
    let region = app.settings().region;
    let extend = app.settings().extend_tx;
    // Reserve exclusive ownership of `AUX_DIG_BUF` BEFORE touching any payload, length, plan,
    // generation, or voice state (or verify the link's pre-ACK reservation `reserved_gen != 0`).
    let next = if reserved_gen != 0 {
        if ferrite_app::link::aux_dig_owner_load() != reserved_gen {
            return;
        }
        reserved_gen
    } else {
        let Some(g) = ferrite_app::link::aux_dig_try_reserve() else {
            crate::chan::RAD950_TX_DONE.signal(10);
            return;
        };
        g
    };
    let gen = crate::chan::AUX_DIG_BUF.lock(|cell| {
        let mut buf = cell.borrow_mut();
        buf.len = 0;
        buf.param = req.param;
        match req.mode {
            0 => buf.len = ferrite_core::uft8::encode_varicode(text, &mut buf.data) as u16,
            1 => {
                // FT4: parse standard `TO DE EXTRA` (e.g. `CQ K2LAB EN61`) or fall back to 13-char free text
                let mut parts: [&[u8]; 3] = [&[]; 3];
                let mut np = 0usize;
                for tok in text.split(|&b| b == b' ').filter(|s| !s.is_empty()) {
                    if np < 3 {
                        parts[np] = tok;
                        np += 1;
                    }
                }
                let pl = if np >= 2 {
                    ferrite_core::uft8::pack_standard(parts[0], parts[1], if np >= 3 { parts[2] } else { b"" })
                        .unwrap_or_else(|| ferrite_core::uft8::pack_free_text(text))
                } else {
                    ferrite_core::uft8::pack_free_text(text)
                };
                let tones = ferrite_core::uft8::encode_ft4_tones(&pl);
                buf.data[..tones.len()].copy_from_slice(&tones);
                buf.len = tones.len() as u16;
            }
            2 => buf.len = ferrite_core::uft8::encode_fmhell_pixels(text, &mut buf.data) as u16,
            3 => buf.len = ferrite_core::uft8::encode_rtty_halfbits(text, &mut buf.data) as u16,
            4 => {
                buf.len = ferrite_core::uft8::encode_qrss_dfcw(text, &mut buf.data) as u16;
                if buf.param == 0 {
                    buf.param = 3;
                }
            }
            5 => {
                // Same sideband, gain, gate and processor fields as mode 6.
                // Byte 3 holds the test profile; optional bytes 5..6 hold bench `cap_sub` and `profile_override`.
                if let Some(&profile) = text.first() {
                    if let Some(test) = ferrite_core::polar_test::PolarTest::decode(profile) {
                        buf.data[..7].copy_from_slice(&[
                            test.lsb() as u8,
                            10,
                            0,
                            profile,
                            if test.cessb() { 0 } else { 0x80 },
                            text.get(1).copied().unwrap_or(0),
                            text.get(2).copied().unwrap_or(0),
                        ]);
                        buf.len = 7;
                    }
                }
            }
            6 => {
                // Live Mic / USB Polar EER SSB:
                // data[0]=lsb, data[1]=gain, data[2]=gate, data[3]=inj_hz/10, data[4]=flags|lvl,
                // data[5]=cap_sub (optional), data[6]=profile_override (optional: 0=default, 1=W1Lab, 2=Midpoint),
                // data[7]=voice_cfg (optional), data[8]=pa_knee (optional), data[9]=pa_cap (optional)
                buf.data[0] = text.first().copied().unwrap_or(0);
                buf.data[1] = text.get(1).copied().unwrap_or(10);
                buf.data[2] = text.get(2).copied().unwrap_or(10);
                buf.data[3] = text.get(3).copied().unwrap_or(0);
                buf.data[4] = text.get(4).copied().unwrap_or(4);
                buf.data[5] = text.get(5).copied().unwrap_or(0);
                buf.data[6] = text.get(6).copied().unwrap_or(0);
                buf.data[7] = text.get(7).copied().unwrap_or(0);
                buf.data[8] = text.get(8).copied().unwrap_or(0);
                buf.data[9] = text.get(9).copied().unwrap_or(0);
                buf.len = if text.len() > 7 { 10 } else { 7 };
            }
            7 => {
                // MSK144 meteor scatter: parse standard `TO DE EXTRA` (e.g. `CQ NQ6N EM10`) or free text -> 18-byte FSK tones
                let mut parts: [&[u8]; 3] = [&[]; 3];
                let mut np = 0usize;
                for tok in text.split(|&b| b == b' ').filter(|s| !s.is_empty()) {
                    if np < 3 {
                        parts[np] = tok;
                        np += 1;
                    }
                }
                let pl = if np >= 2 {
                    ferrite_core::uft8::pack_standard(parts[0], parts[1], if np >= 3 { parts[2] } else { b"" })
                        .unwrap_or_else(|| ferrite_core::uft8::pack_free_text(text))
                } else {
                    ferrite_core::uft8::pack_free_text(text)
                };
                let fsk = ferrite_core::uft8::msk144_encode_fsk_tones(&pl);
                buf.data[..18].copy_from_slice(&fsk);
                buf.len = 18;
                if buf.param == 0 {
                    buf.param = 14;
                }
            }
            8 => {
                // ISCAT-A / ISCAT-B: store `@<MSG>` tone indices (1..=29 bytes)
                let mut tones = [36u8; 29];
                let n = ferrite_core::uft8::iscat_encode_msg(text, &mut tones);
                buf.data[..n].copy_from_slice(&tones[..n]);
                buf.len = n as u16;
                if (buf.param & 0x7FFF) == 0 {
                    buf.param |= if (buf.param & 0x8000) != 0 { 600 } else { 300 };
                }
            }
            9 => {
                // JT4A / JT4F / JT4G: 207 symbols packed 4-per-byte MSB-first into 52 bytes
                let syms = ferrite_core::uft8::jt4_encode_plaintext(text);
                buf.data[..52].fill(0);
                for (i, &s) in syms.iter().enumerate() {
                    buf.data[i >> 2] |= (s & 3) << (6 - 2 * (i & 3));
                }
                buf.len = 52;
            }
            10 => {
                // HSCW high-speed CW meteor scatter: packed dit cells
                buf.len = ferrite_core::uft8::hscw_encode_dits(text, &mut buf.data[..64]) as u16;
                if (buf.param & 0x7FFF) == 0 {
                    buf.param |= 14;
                }
            }
            _ => {}
        }
        if buf.len > 0 {
            buf.gen = next;
            buf.freq = f10;
            buf.power_flea = req.power_flea;
            buf.mode = req.mode;
            buf.m0 = req.m0;
            buf.region = region;
            buf.extend = extend;
            ferrite_app::link::aux_dig_gen_store(next);
            next
        } else {
            0
        }
    });
    if gen == 0 {
        ferrite_app::link::aux_dig_release_owner(next);
        if reserved_gen == 0 {
            crate::chan::RAD950_TX_DONE.signal(10);
        }
        return;
    }
    let usb_voice = req.mode == 6 && text.get(4).is_some_and(|&fl| (fl & 0x40) != 0);
    // The Radio executor can preempt the UI immediately on enqueue, before the next governor pass.
    if matches!(req.mode, 5 | 6) && !crate::hal::audio::busy() && crate::hal::clock::mhz() < 200 {
        crate::hal::clock::set_tree(crate::hal::clock::TOP);
    }
    // Single atomic 1-slot transaction carrying `gen` (RF plan + payload bound together in `AUX_DIG_BUF`):
    // a higher-priority producer (e.g. `input::Accessory`) can never split plan from start.
    if crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::AuxDigTx(gen)).is_err() {
        crate::chan::AUX_DIG_BUF.lock(|cell| {
            let mut buf = cell.borrow_mut();
            if buf.gen == gen {
                buf.len = 0;
            }
        });
        ferrite_app::link::aux_dig_release_owner(gen);
        if usb_voice {
            ferrite_app::link::voice_tx_finish_and_clear(0, 5); // explicit queue_full failure
        }
        crate::chan::RAD950_TX_DONE.signal(10);
    }
    ferrite_app::link::aux_dig_set_radio_full(crate::chan::RADIO.is_full());
}


/// Static storage for the RAD950 runtime host (const-initialized in static RAM, 0 B stack frame).
#[inline(never)]
pub(super) fn rad950_host() -> &'static mut ferrite_app::rad950::Rad950Host {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut HOST: MaybeUninit<ferrite_app::rad950::Rad950Host> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    // SAFETY: TAKEN grants exactly one caller exclusive access for the lifetime of the host.
    ferrite_app::rad950::Rad950Host::init_in_place(unsafe { &mut *core::ptr::addr_of_mut!(HOST) })
}

/// Static storage for the HF/VHF RFI Hunter host (zero-initialized `.bss`, 0 B `.data` flash & 0 B stack frame).
#[cfg(feature = "hiram-exp")]
#[inline(never)]
pub(super) fn rfi_host() -> &'static mut ferrite_app::rfi::RfiHost {
    use core::mem::MaybeUninit;
    use core::sync::atomic::AtomicBool;
    static TAKEN: AtomicBool = AtomicBool::new(false);
    static mut HOST: MaybeUninit<ferrite_app::rfi::RfiHost> = MaybeUninit::uninit();
    assert!(!TAKEN.swap(true, Relaxed));
    // SAFETY: TAKEN grants exactly one caller exclusive access for the lifetime of the host.
    ferrite_app::rfi::RfiHost::init_in_place(unsafe { &mut *core::ptr::addr_of_mut!(HOST) })
}

/// Mount `RAD950_CFG` (A/B profile) and `RAD950_LOG` (64 KiB durable contact journal) at boot.
#[inline(never)]
pub(super) fn rad950_mount_flash(store: &crate::store::Store, app: &mut App) -> ferrite_store::rad950::Rad950Journal {
    use ferrite_app::rad950::{GridSource, SavedContact, Rad950Store, MEM_LOG_CAP};
    use ferrite_store::rad950::{load_cfg, Rad950Journal};
    let mut nor = store.nor();
    if let Ok(Some(cfg)) = load_cfg(&mut *nor) {
        if let Some(h) = app.rad950_host_mut() {
            h.profile.base_call = cfg.base_call;
            h.profile.call_len = cfg.call_len;
            h.profile.prefix = cfg.prefix;
            h.profile.prefix_len = cfg.prefix_len;
            h.profile.suffix = cfg.suffix;
            h.profile.use_gps_grid = cfg.use_gps_grid;
            h.profile.manual_grid = cfg.manual_grid;
            h.profile.dial_idx = cfg.dial_idx;
            h.profile.rx_corr_hz = cfg.rx_corr_hz;
            h.profile.tx_power = cfg.tx_power;
            h.profile.coop_rx = ferrite_app::rad950::CoopRxMode::from_u8(cfg.coop_rx);
            h.profile.coop_link = ferrite_app::rad950::CoopLink::from_u8(cfg.coop_link);
            #[cfg(feature = "hiram-exp")]
            {
                h.chat.station_card.rig = cfg.card_rig;
                h.chat.station_card.ant = cfg.card_ant;
                h.chat.station_card.height_m = cfg.card_height_m;
                h.chat.station_card.amp = cfg.card_amp;
                h.chat.station_card.pwr_dbm = match cfg.tx_power {
                    0 => 30,
                    1 => 34,
                    _ => 37,
                };
                h.rdv.band_mask = cfg.rdv_band_mask;
                h.rdv.follow_schedule = cfg.rdv_follow;
            }
            h.profile.alert_tones = cfg.alert_tones;
            h.profile.hext_ppm_x10 = cfg.hext_ppm_x10;
            h.profile.hext_cal_valid = cfg.hext_cal_valid;
            h.profile.tx_ppm = cfg.tx_ppm;
            h.profile.rx_ppm = cfg.rx_ppm;
            h.profile.freq_cal_done = cfg.freq_cal_done;
            h.profile.ssb_pa_knee = cfg.ssb_pa_knee;
            h.profile.ssb_pa_cap = cfg.ssb_pa_cap;
            h.profile.ssb_mic_gain = cfg.ssb_mic_gain;
            h.profile.ssb_gate = cfg.ssb_gate;
            h.profile.ssb_voice_cfg = cfg.ssb_voice_cfg;
            h.profile.ssb_voice_cal = cfg.ssb_voice_cal;
            crate::chan::ssb_cal_publish(&cfg.ssb_pa_knee, &cfg.ssb_pa_cap, cfg.ssb_voice_cfg);
            h.clock_cal = ferrite_app::rad950::CrystalClockCal::from_saved(cfg.hext_ppm_x10, cfg.hext_cal_valid);
            h.sync_engine_config();
        }
        app.rtssb_sync_from_profile();
    }
    let journal = Rad950Journal::mount(&mut *nor).unwrap_or_default();
    if journal.count > 0 {
        let mut recent = [None; MEM_LOG_CAP];
        if let Ok(n) = journal.read_newest(&mut *nor, 0, None, &mut recent) {
            if let Some(h) = app.rad950_host_mut() {
                for rec in recent[..n].iter().rev().flatten() {
                    let src = match rec.my_grid_src {
                        1 => GridSource::Gps,
                        2 => GridSource::Manual,
                        _ => GridSource::Unset,
                    };
                    let sc = SavedContact {
                        utc_sec: rec.utc_sec,
                        dial_hz10: rec.dial_hz10,
                        peer_id: rec.peer_id,
                        my_id: rec.my_id,
                        peer_grid: rec.peer_grid,
                        my_grid: rec.my_grid,
                        rx_snr_db: rec.rx_snr_db,
                        tx_snr_db: rec.tx_snr_db,
                        my_grid_src: src,
                        slot: rec.slot,
                        seq: rec.seq,
                    };
                    let _ = h.store.save_contact(&sc);
                }
                h.store.sync_from_journal(
                    journal.count,
                    journal.field_mask,
                    journal.best_rx_snr,
                    journal.best_tx_snr,
                    journal.has_snr,
                );
                h.log_full = journal.is_full();
            }
        }
    }
    journal
}

/// Drive RAD950 DSP decoder switching, GPS sub-second UTC slot timing, RX frames, TX dispatch,
/// and durable SPI flash persistence (`RAD950_CFG` / `RAD950_LOG`).
pub(super) async fn rad950_flash_step(
    app: &mut App,
    store: &crate::store::Store,
    journal: &mut ferrite_store::rad950::Rad950Journal,
) {
    // Persist profile changes and completed contacts to SPI flash whenever the store queue is idle.
    if store.idle() && !cfg!(feature = "bringup") {
        let dirty_prof = app.rad950_host_mut().and_then(|h| {
            if h.profile_dirty {
                h.profile_dirty = false;
                #[cfg(feature = "hiram-exp")]
                { Some((h.profile, h.chat.station_card.rig, h.chat.station_card.ant, h.chat.station_card.height_m, h.chat.station_card.amp, h.rdv.band_mask, h.rdv.follow_schedule)) }
                #[cfg(not(feature = "hiram-exp"))]
                { Some((h.profile, 0u16, 0u8, 127u8, false, 0x0Fu8, false)) }
            } else {
                None
            }
        });
        if let Some((p, card_rig, card_ant, card_height_m, card_amp, rdv_mask, rdv_follow)) = dirty_prof {
            crate::chan::ssb_cal_publish(&p.ssb_pa_knee, &p.ssb_pa_cap, p.ssb_voice_cfg);
            let mut rec = ferrite_store::rad950::Rad950CfgRecord {
                gen: 0,
                base_call: p.base_call,
                call_len: p.call_len,
                prefix: p.prefix,
                prefix_len: p.prefix_len,
                suffix: p.suffix,
                use_gps_grid: p.use_gps_grid,
                manual_grid: p.manual_grid,
                dial_idx: p.dial_idx,
                rx_corr_hz: p.rx_corr_hz,
                tx_power: p.tx_power,
                coop_rx: p.coop_rx as u8,
                coop_link: p.coop_link as u8,
                card_rig,
                card_ant,
                card_height_m,
                card_amp,
                rdv_band_mask: rdv_mask,
                rdv_follow,
                alert_tones: p.alert_tones,
                hext_ppm_x10: p.hext_ppm_x10,
                hext_cal_valid: p.hext_cal_valid,
                tx_ppm: p.tx_ppm,
                rx_ppm: p.rx_ppm,
                freq_cal_done: p.freq_cal_done,
                ssb_pa_knee: p.ssb_pa_knee,
                ssb_pa_cap: p.ssb_pa_cap,
                ssb_mic_gain: p.ssb_mic_gain,
                ssb_gate: p.ssb_gate,
                ssb_voice_cfg: p.ssb_voice_cfg,
                ssb_voice_cal: p.ssb_voice_cal,
            };
            let mut nor = store.rad950_nor();
            let _ = ferrite_store::rad950::save_cfg(&mut nor, &mut rec).await;
        }
        let pending_c = app.rad950_host_mut().and_then(|h| h.pending_save.take());
        if let Some(c) = pending_c {
            let fc = ferrite_store::rad950::Rad950Contact {
                utc_sec: c.utc_sec,
                dial_hz10: c.dial_hz10,
                peer_id: c.peer_id,
                my_id: c.my_id,
                peer_grid: c.peer_grid,
                my_grid: c.my_grid,
                rx_snr_db: c.rx_snr_db,
                tx_snr_db: c.tx_snr_db,
                my_grid_src: match c.my_grid_src {
                    ferrite_app::rad950::GridSource::Gps => 1,
                    ferrite_app::rad950::GridSource::Manual => 2,
                    ferrite_app::rad950::GridSource::Unset => 0,
                },
                flags: 0,
                slot: c.slot,
                seq: 0,
            };
            let outcome = {
                let mut nor = store.rad950_nor();
                journal.append(&mut nor, &fc).await
            };
            if let Some(h) = app.rad950_host_mut() {
                match outcome {
                    Ok(ferrite_store::rad950::AppendOutcome::Saved(_) | ferrite_store::rad950::AppendOutcome::Duplicate) => {
                        h.saved_ack = true;
                        h.log_full = journal.is_full();
                    }
                    Ok(ferrite_store::rad950::AppendOutcome::LogFull) => {
                        h.saved_ack = false;
                        h.log_full = true;
                        h.set_notice(b"Log full - not saved");
                    }
                    Err(_) => {
                        h.saved_ack = false;
                        h.set_notice(b"Flash write failed");
                    }
                }
            }
        }
    }
}

#[inline(never)]
pub(super) fn rad950_sync_step(app: &mut App, store: &crate::store::Store, dec_on: &mut bool) {
    use ferrite_core::msg::{DecoderKind, DspCmd};

    let open = app.rad950_open();
    let mode60 = app.rad950_mode60();
    let ft8_on = app.rad950_ft8_mode();
    let wspr_on = app.rad950_wspr_mode();
    let scatter_on = app.rad950_scatter_mode();
    let scatter_sub = app.rad950_scatter_sub();
    let aux_rx_mode = app.rad950_aux_rx_mode();
    let cal_on = app.rad950_tone_cal_active();
    let doppler_on = app.rad950_doppler_active();
    let (wwv_on, wwv_preset, wwv_gen) = app
        .rad950_host()
        .map_or((false, 0u8, 0u8), |h| (h.wwv_active, h.wwv_preset, h.wwv_gen));
    let dec_tag: u8 = if !open {
        0
    } else if cal_on {
        4
    } else if doppler_on {
        6u8.wrapping_add((wwv_gen & 7) << 4)
    } else if wwv_on {
        10u8.wrapping_add(wwv_preset & 7).wrapping_add((wwv_gen & 15) << 3)
    } else if let Some(am) = aux_rx_mode {
        220u8.wrapping_add(am)
    } else if scatter_on {
        200u8.wrapping_add(scatter_sub % 7)
    } else if wspr_on {
        5
    } else if ft8_on {
        3
    } else if mode60 {
        2
    } else {
        1
    };
    static LAST_DEC_TAG: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
    let mode_changed = open && *dec_on && LAST_DEC_TAG.load(Relaxed) != dec_tag;
    if open != *dec_on || mode_changed {
        if open {
            // Raise MCU clock to full speed BEFORE waking the higher-priority DSP task, even if LPM is active.
            crate::hal::clock::AUDIO_RAISES.store(!app.settings().mcu_fixed, Relaxed);
            if crate::hal::clock::is_low() && !crate::hal::audio::busy() {
                crate::hal::clock::set_tree(crate::hal::clock::NORMAL);
            }
        }
        let cmd = if open {
            DspCmd::Decoder(if cal_on || doppler_on {
                DecoderKind::ToneCal
            } else if wwv_on {
                DecoderKind::Wwv
            } else if let Some(am) = aux_rx_mode {
                match am {
                    0 => DecoderKind::Ft4,
                    1 => DecoderKind::Bpsk31,
                    2 => DecoderKind::FmHell,
                    3 => DecoderKind::Rtty,
                    _ => DecoderKind::Rad950,
                }
            } else if scatter_on {
                match scatter_sub % 7 {
                    1 => DecoderKind::ScatterIscatA,
                    2 => DecoderKind::ScatterIscatB,
                    3 => DecoderKind::ScatterJt4,
                    _ => DecoderKind::ScatterMsk,
                }
            } else if wspr_on {
                DecoderKind::Wspr
            } else if ft8_on {
                DecoderKind::Ft8
            } else if mode60 {
                DecoderKind::Rad950_60
            } else {
                DecoderKind::Rad950
            })
        } else {
            DspCmd::Decoder(DecoderKind::Off)
        };
        if crate::chan::DSP.try_send(cmd).is_ok() {
            *dec_on = open;
            LAST_DEC_TAG.store(dec_tag, Relaxed);
            if doppler_on {
                crate::chan::TONE_CAL_LIVE_DHZ.store(0, Relaxed);
            }
        }
    }
    static CAL_STARTED_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    if !open {
        CAL_STARTED_MS.store(0, Relaxed);
        return;
    }
    // Sync standalone Aux Digital TX, WSPR thermal drift, REG_40 slope, and live Ionospheric Doppler samples.
    if let Some(d) = app.rad950_take_wspr_drift() {
        crate::chan::WSPR_DRIFT_MHPM.store(d, Relaxed);
    }
    #[cfg(feature = "tx")]
    if let Some(req) = app.rad950_take_aux_tx() {
        stage_aux_dig_tx(app, req);
    }
    if let Some(h) = app.rad950_host_mut() {
        h.reg40_slope_1e4 = crate::chan::REG40_SLOPE_1E4.load(Relaxed);
        if doppler_on {
            let live_dhz = crate::chan::TONE_CAL_LIVE_DHZ.swap(0, Relaxed);
            if live_dhz != 0 {
                h.on_doppler_sample(live_dhz);
            }
        }
    }

    // Automatic BK4829 -> Si4732 leakage self-calibration handoff (`ArmDsp` -> `HfSelfCal` -> `ToneCalFinish` -> retune).
    // Strictly state-gated so a stale/late signal from an earlier band or exited session can never
    // flip `Idle -> Measuring` and wedge DSP in `ToneCal` (which freezes panafall & stops FT8 decode).
    if let Some(cal_ok) = crate::chan::HF_CAL_DONE.try_take() {
        let pulsing = app
            .rad950_host()
            .is_some_and(|h| h.ft8.cal_phase == ferrite_app::ft8::SelfCalPhase::Pulsing);
        if pulsing {
            if cal_ok {
                if crate::chan::DSP.try_send(DspCmd::ToneCalFinish).is_ok() {
                    if let Some(h) = app.rad950_host_mut() {
                        h.ft8.cal_phase = ferrite_app::ft8::SelfCalPhase::Measuring;
                    }
                } else {
                    // DSP channel momentarily full: re-signal so we retry on the next 20 ms tick.
                    crate::chan::HF_CAL_DONE.signal(true);
                }
            } else if let Some(h) = app.rad950_host_mut() {
                h.on_self_cal_result(None);
                CAL_STARTED_MS.store(0, Relaxed);
            }
        }
    }
    if let Some(cal_res) = crate::chan::TONE_CAL_DONE.try_take() {
        let measuring = app
            .rad950_host()
            .is_some_and(|h| h.ft8.cal_phase == ferrite_app::ft8::SelfCalPhase::Measuring);
        if measuring {
            CAL_STARTED_MS.store(0, Relaxed);
            let mut cal_retune: Option<(ferrite_core::freq::Freq10, i16)> = None;
            if let Some(h) = app.rad950_host_mut() {
                if h.on_self_cal_result(cal_res) {
                    cal_retune = Some((h.active_dial(), h.active_rx_corr_hz()));
                }
            }
            if let Some((dial, rx_corr_hz)) = cal_retune {
                let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Rad950Rx {
                    dial,
                    rx_corr_hz,
                    on: true,
                });
            }
        }
    }
    #[cfg(feature = "tx")]
    if cal_on && LAST_DEC_TAG.load(Relaxed) == 4 && crate::chan::RADIO.len() + 2 <= crate::chan::RADIO.capacity() {
        if let Some(cal_freq) = app.rad950_take_self_cal_tx() {
            // Clear any stale completion latched before this calibration pulse starts.
            let _ = crate::chan::HF_CAL_DONE.try_take();
            let _ = crate::chan::TONE_CAL_DONE.try_take();
            let region = app.settings().region;
            let extend = app.settings().extend_tx;
            let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: cal_freq, region, extend, confirmed: false });
            if crate::chan::RADIO.try_send(RadioCmd::HfSelfCal { freq: cal_freq }).is_err() {
                if let Some(h) = app.rad950_host_mut() {
                    h.ft8.cal_phase = ferrite_app::ft8::SelfCalPhase::ArmDsp;
                }
            }
        }
    }
    // Hard safety watchdog: if Self-Cal ever stays non-Idle for > 9 s (covers 3.5 s SI4732 patch load
    // + 1.55 s leakage pulse with ample margin), abort back to Idle so DSP always returns to FT8/WSPR.
    if app.rad950_tone_cal_active() {
        let now = now_ms().max(1);
        let started = CAL_STARTED_MS.load(Relaxed);
        if started == 0 {
            CAL_STARTED_MS.store(now, Relaxed);
        } else if now.wrapping_sub(started) > 9_000 {
            CAL_STARTED_MS.store(0, Relaxed);
            if let Some(h) = app.rad950_host_mut() {
                h.on_self_cal_result(None);
            }
        }
    } else {
        CAL_STARTED_MS.store(0, Relaxed);
    }

    // Drain decoded FT8 / Scatter messages from the DSP task (lock OTA FT8 slot clock only in FT8 mode!).
    let ft8_now_tick = Instant::now().as_ticks() as u32;
    while let Ok(d) = crate::chan::FT8_RX.try_receive() {
        if let Some(h) = app.rad950_host_mut() {
            if !h.scatter_mode
                && matches!(
                    h.clock_src,
                    ferrite_app::rad950::ClockSource::None | ferrite_app::rad950::ClockSource::Ota
                )
            {
                let cal = h.clock_cal;
                if h.ota_sync.on_ft8_decode(d.dt_ds, ft8_now_tick, &cal) {
                    h.set_notice(b"OTA clock locked");
                }
            }
            h.on_ft8_rx(d);
        }
    }
    // Drain decoded WSPR-2 spots from the DSP task (and lock OTA 2m slot clock if unlocked!).
    while let Ok(d) = crate::chan::WSPR_RX.try_receive() {
        if let Some(h) = app.rad950_host_mut() {
            if matches!(
                h.clock_src,
                ferrite_app::rad950::ClockSource::None | ferrite_app::rad950::ClockSource::Ota
            ) {
                let cal = h.clock_cal;
                if h.ota_sync.on_wspr_decode(d.dt_ds, ft8_now_tick, &cal) {
                    h.set_notice(b"OTA clock locked");
                }
            }
            h.on_wspr_rx(d);
        }
    }

    // Drain WWV/CHU time-sync status from the DSP task when active.
    if let Some(st) = crate::chan::WWV_STATUS.try_take() {
        let mut locked_now = false;
        let mut retune: Option<(ferrite_core::freq::Freq10, i16)> = None;
        if let Some(h) = app.rad950_host_mut() {
            if h.wwv_active {
                h.wwv_status = Some(st);
                if st.minute_locked {
                    let now_tick = Instant::now().as_ticks() as u32;
                    h.wwv_anchor_tick = now_tick.wrapping_sub((st.minute_age_ms as u32) * 2);
                    h.wwv_anchor_sec = 60_000;
                    h.wwv_active = false;
                    h.set_notice(b"WWV clock locked");
                    let d = h.active_dial();
                    retune = Some((d, h.profile.effective_rx_corr_hz(d)));
                    locked_now = true;
                }
            }
        }
        if locked_now {
            if let Some((dial, rx_corr_hz)) = retune {
                let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Rad950Rx {
                    dial,
                    rx_corr_hz,
                    on: true,
                });
            }
            app.rad950_wwv_locked();
        }
    }

    // Drain any decoded RAD950 frames from the DSP task (`hiram-exp` only).
    #[cfg(feature = "hiram-exp")]
    {
        let rx_now_tick = Instant::now().as_ticks() as u32;
        let mut rx_retune: Option<(ferrite_core::freq::Freq10, i16)> = None;
        let mut incoming_chat = false;
        while let Ok(d) = crate::chan::RAD950_RX.try_receive() {
            if let Some(h) = app.rad950_host_mut() {
                if matches!(
                    h.clock_src,
                    ferrite_app::rad950::ClockSource::None | ferrite_app::rad950::ClockSource::Ota
                ) {
                    let cal = h.clock_cal;
                    if h.ota_sync.on_decode(d.time_offset_ms, rx_now_tick, &cal) {
                        h.set_notice(b"OTA clock locked");
                    }
                }
                let dial_before = h.active_dial();
                let was_chat_idle = h.chat.phase == ferrite_app::rad950_chat::ChatPhase::Idle;
                h.on_rx_frame(d);
                if was_chat_idle && h.chat.phase == ferrite_app::rad950_chat::ChatPhase::IncomingInvite {
                    incoming_chat = true;
                }
                let dial_after = h.active_dial();
                if dial_after != dial_before {
                    rx_retune = Some((dial_after, h.profile.effective_rx_corr_hz(dial_after)));
                }
            }
        }
        if let Some((dial, rx_corr_hz)) = rx_retune {
            let _ = crate::chan::RADIO.try_send(ferrite_core::msg::RadioCmd::Rad950Rx {
                dial,
                rx_corr_hz,
                on: true,
            });
        }
        if incoming_chat {
            app.rad950_open_incoming_chat();
        }
    }
    if let Some(wf_col) = crate::chan::RAD950_WF.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            if !h.tx_in_flight {
                let slot_edge = h.utc_sec != 0 && (h.utc_sec % 10 == 0) && h.utc_ms_in_sec < 250;
                h.wf.push(wf_col, slot_edge, false);
            }
        }
    }
    #[cfg(feature = "hiram-exp")]
    if let Some(sc) = crate::chan::RAD950_SOFT.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            let slot = if h.last_slot == u32::MAX { 0 } else { h.last_slot };
            h.last_soft = Some((slot, sc));
        }
    }
    #[cfg(feature = "hiram-exp")]
    if let Some(report) = crate::chan::rad950_coop_take() {
        if let Some(h) = app.rad950_host_mut() {
            h.last_coop = Some(report);
        }
    }
    // Check live TX completion from the Radio task.
    #[cfg(feature = "tx")]
    if let Some(code) = crate::chan::RAD950_TX_DONE.try_take() {
        if let Some(h) = app.rad950_host_mut() {
            h.on_tx_done_code(code);
        }
    }

    // Update sub-second UTC & onboard GPS grid + Distress position from `store.extra.gps.onboard_fix()` + NMEA `$` burst tick.
    // Once locked, keep the last GPS anchor in RAM so the 8 MHz `HEXT` quartz crystal holds valid RAD950 time
    // (~50 ppm = 1 ms per 20 s -> ~33 min within `MAX_TX_UNCERT_MS = 150 ms`) if GPS signal drops indoors or sleeps.
    use core::sync::atomic::AtomicU32;
    use ferrite_app::rad950::{ClockSource, MAX_TX_UNCERT_MS};
    static GPS_ANCHOR_UNIX: AtomicU32 = AtomicU32::new(0);
    static GPS_ANCHOR_TICK: AtomicU32 = AtomicU32::new(0);
    static GPS_ANCHOR_GRID: AtomicU32 = AtomicU32::new(0);

    let g = &store.extra.gps;
    let now_tick = Instant::now().as_ticks() as u32;
    // Track onboard GPS grid & Distress position whenever a 2D/3D fix is available, independently of UTC sync.
    let gps_grid = if let Some(fix) = g.onboard_fix() {
        let grid_bytes = ferrite_app::gpsdata::pos_to_grid4(fix.lat, fix.lon);
        GPS_ANCHOR_GRID.store(u32::from_le_bytes(grid_bytes), Relaxed);
        #[cfg(feature = "hiram-exp")]
        if let Some(h) = app.rad950_host_mut() {
            h.chat.distress.update_gps_pos(fix.lat, fix.lon, true);
        }
        Some(grid_bytes)
    } else {
        let cached = GPS_ANCHOR_GRID.load(Relaxed);
        (cached != 0).then(|| cached.to_le_bytes())
    };

    // Read GPS UTC sync independently of `onboard_fix()`! The ATGM336H outputs valid `$GNRMC` UTC time
    // with 1–3 satellites near a window long before a 3D position fix arrives, and may also have locked
    // earlier on the Home/HF screen before RAD950 was opened.
    let gps_time = if let Some((sync_unix, sync_tick)) = crate::tasks::gps::latest_utc_sync() {
        let diff = now_tick.wrapping_sub(sync_tick);
        if diff < u32::MAX / 2 {
            GPS_ANCHOR_UNIX.store(sync_unix, Relaxed);
            GPS_ANCHOR_TICK.store(sync_tick, Relaxed);
            let cal = if let Some(h) = app.rad950_host_mut() {
                if h.clock_cal.observe_gps(sync_unix, sync_tick) {
                    h.profile.hext_ppm_x10 = h.clock_cal.ppm_x10;
                    h.profile.hext_cal_valid = h.clock_cal.valid;
                    h.profile_dirty = true;
                }
                h.clock_cal
            } else {
                ferrite_app::rad950::CrystalClockCal::new()
            };
            let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
            if unc <= MAX_TX_UNCERT_MS {
                let secs = elapsed_ms / 1000;
                let ms = (elapsed_ms % 1000) as u16;
                let src = if elapsed_ms < 5_000 { ClockSource::Gps } else { ClockSource::GpsHoldover };
                if src == ClockSource::Gps {
                    if let Some(h) = app.rad950_host_mut() {
                        // Drop any prior WWV anchor once live GPS is disciplining the clock so a stale
                        // WWV anchor can never cause a multi-second jump if GPS later enters holdover.
                        h.wwv_anchor_tick = 0;
                    }
                }
                Some((sync_unix.wrapping_add(secs), ms, unc, src, gps_grid))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        let anchor_unix = GPS_ANCHOR_UNIX.load(Relaxed);
        let anchor_tick = GPS_ANCHOR_TICK.load(Relaxed);
        let diff = now_tick.wrapping_sub(anchor_tick);
        let cal = app
            .rad950_host()
            .map_or(ferrite_app::rad950::CrystalClockCal::new(), |h| h.clock_cal);
        if anchor_unix != 0 && anchor_tick != 0 && diff < u32::MAX / 2 {
            let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
            if unc <= MAX_TX_UNCERT_MS {
                let secs = elapsed_ms / 1000;
                let ms = (elapsed_ms % 1000) as u16;
                Some((anchor_unix.wrapping_add(secs), ms, unc, ClockSource::GpsHoldover, gps_grid))
            } else {
                None
            }
        } else {
            None
        }
    };

    let manual_time = crate::tasks::gps::latest_manual_utc().and_then(|(man_unix, man_tick)| {
        let diff = now_tick.wrapping_sub(man_tick);
        if diff >= u32::MAX / 2 {
            return None;
        }
        let cal = app
            .rad950_host()
            .map_or(ferrite_app::rad950::CrystalClockCal::new(), |h| h.clock_cal);
        let (elapsed_ms, unc) = cal.holdover_elapsed_ms(diff);
        if unc <= MAX_TX_UNCERT_MS {
            let secs = elapsed_ms / 1000;
            let ms = (elapsed_ms % 1000) as u16;
            Some((man_unix.wrapping_add(secs), ms, unc, ClockSource::Manual, gps_grid))
        } else {
            None
        }
    });

    let (utc_sec, ms_in_sec, uncert_ms, clock_src, gps_grid) = if let Some(t) = gps_time {
        t
    } else if let Some((sec, ms, unc)) = app.rad950_host().and_then(|h| h.wwv_clock(now_tick)) {
        (sec, ms, unc, ClockSource::Wwv, gps_grid)
    } else if let Some(t) = app.rad950_host_mut().and_then(|h| {
        if !h.ota_sync.locked {
            return None;
        }
        let cal = h.clock_cal;
        let (sec, ms, unc, src) = h.ota_sync.clock(now_tick, &cal);
        (src == ClockSource::Ota).then_some((sec, ms, unc, src, gps_grid))
    }) {
        t
    } else if let Some(t) = manual_time {
        t
    } else {
        // Bench builds only: provide a monotonic UTC fallback indoors when no GPS fix or holdover is present,
        // enabling on-MCU `DspCmd::Rad950Finish` and conducted `Rad950Tx` testing.
        #[cfg(feature = "bench")]
        {
            let ms_total = Instant::now().as_millis();
            let secs = (ms_total / 1000) as u32;
            let ms = (ms_total % 1000) as u16;
            (1_763_500_000u32.wrapping_add(secs), ms, 50, ClockSource::Bench, gps_grid)
        }
        #[cfg(not(feature = "bench"))]
        {
            if let Some(h) = app.rad950_host_mut() {
                let cal = h.clock_cal;
                let ft8_on = h.ft8_mode;
                let wspr_on = h.wspr_mode;
                let (sec, ms, unc, src) = h.ota_sync.clock_for_mode(now_tick, &cal, ft8_on, wspr_on);
                if src == ClockSource::None {
                    if wspr_on {
                        let cur_slot = sec / 120;
                        if h.wspr.last_slot != u32::MAX && cur_slot != h.wspr.last_slot {
                            let _ = crate::chan::DSP.try_send(DspCmd::WsprReset);
                        }
                    } else if !ft8_on {
                        let cur_slot = sec / 10;
                        if h.last_slot != u32::MAX && cur_slot != h.last_slot {
                            // Start the new 10.35 s search slot with a clean DSP capture buffer
                            let _ = crate::chan::DSP.try_send(DspCmd::Rad950Reset);
                        }
                    }
                }
                (sec, ms, unc, src, gps_grid)
            } else {
                (0, 0, u16::MAX, ClockSource::None, gps_grid)
            }
        }
    };
    if let Some(h) = app.rad950_host_mut() {
        h.update_clock(utc_sec, ms_in_sec, uncert_ms, clock_src, gps_grid);
        for (dst, src) in h.diag.iter_mut().zip(&crate::tasks::dsp::RAD950_DIAG) {
            *dst = src.load(Relaxed);
        }
    }

    if app.rad950_take_reset() {
        if crate::chan::DSP.try_send(DspCmd::Rad950Reset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.reset_due = true;
            }
        }
    }
    if app.rad950_take_subslot() {
        if crate::chan::DSP.try_send(DspCmd::Rad950Subslot).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.subslot_due = true;
            }
        }
    }

    #[cfg(feature = "hiram-exp")]
    if let Some((utc_slot, dial_hz, coop_capture)) = app.rad950_take_finish() {
        if crate::chan::DSP.try_send(DspCmd::Rad950Finish { utc_slot, dial_hz, coop_capture }).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.finish_due = true;
            }
        }
    }
    if app.rad950_take_ft8_reset() {
        if crate::chan::DSP.try_send(DspCmd::Ft8Reset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft8.reset_due = true;
            }
        }
    }
    if app.rad950_take_ft8_finish() {
        // Renew the MODE-3 lease right before synchronous DSP decode so the ~600 ms decode never trips WINDOW_MS.
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        let cmd = if app.rad950_js8_mode() {
            DspCmd::Js8Finish
        } else {
            let (my_packed, peer_packed, meta) = app.rad950_host().map_or((0, 0, 0), |h| {
                let my_p = if h.profile.has_callsign() {
                    ferrite_core::uft8::ApContext::pack_call(h.profile.base_call_bytes())
                } else {
                    0
                };
                let peer_p = if h.ft8.peer_len > 0 && h.ft8.stage != ferrite_app::ft8::Ft8Stage::Idle && h.ft8.stage != ferrite_app::ft8::Ft8Stage::Cq {
                    ferrite_core::uft8::ApContext::pack_call(h.ft8.peer_bytes())
                } else {
                    0
                };
                let par = ((h.utc_sec / 15) & 1) as u16;
                let btag = (h.ft8.dial_idx as u16) & 0xFF;
                let is_cq = u16::from(h.ft8.stage == ferrite_app::ft8::Ft8Stage::Cq);
                let hz_q = ((h.ft8.tx_audio_hz / 50).clamp(6, 56) as u16) & 0x3F;
                (my_p, peer_p, par | (btag << 1) | (is_cq << 9) | (hz_q << 10))
            });
            DspCmd::Ft8Finish { my_packed, peer_packed, meta }
        };
        if crate::chan::DSP.try_send(cmd).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft8.finish_due = true;
            }
        }
    }
    if app.rad950_take_wspr_reset() {
        if crate::chan::DSP.try_send(DspCmd::WsprReset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.wspr.reset_due = true;
            }
        }
    }
    if app.rad950_take_wspr_finish() {
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        let btag = app.rad950_host().map_or(0, |h| h.wspr.dial_idx);
        if crate::chan::DSP.try_send(DspCmd::WsprFinish(btag)).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.wspr.finish_due = true;
            }
        }
    }
    if app.rad950_take_scatter_reset() {
        if crate::chan::DSP.try_send(DspCmd::ScatterReset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.scatter_reset_due = true;
            }
        }
    }
    // Free-running 15 s ISCAT-A/B decode cadence when UTC clock is not yet locked (works indoors with no GPS/USB!)
    static LAST_FREE_ISCAT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
    let free_iscat_due = if open && scatter_on && matches!(scatter_sub % 7, 1 | 2)
        && app.rad950_host().is_some_and(|h| !h.utc_ready() && !h.tx_in_flight)
    {
        let slot = now_ms() / 15_000;
        let prev = LAST_FREE_ISCAT.swap(slot, Relaxed);
        prev != u32::MAX && prev != slot
    } else {
        LAST_FREE_ISCAT.store(u32::MAX, Relaxed);
        false
    };
    // Drain live RTTY/BPSK31 decoded characters (0xFE) and FM-Hell 7-bit columns (0xFD) when in Digital QSO mode.
    if aux_rx_mode.is_some() {
        while let Ok((tag, val)) = crate::chan::RTCW_RX_CHAR.try_receive() {
            if let Some(h) = app.rad950_host_mut() {
                if tag == 0xFE {
                    h.on_aux_char(val);
                } else if tag == 0xFD {
                    h.on_hell_col(val);
                }
            }
        }
    }
    if app.rad950_take_ft4_reset() {
        if crate::chan::DSP.try_send(DspCmd::Ft4Reset).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft4_reset_due = true;
            }
        }
    }
    static LAST_FREE_FT4: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);
    let free_ft4_due = if open && aux_rx_mode == Some(0)
        && app.rad950_host().is_some_and(|h| !h.utc_ready() && !h.aux_tx_active)
    {
        let slot = now_ms() / 7_500;
        let prev = LAST_FREE_FT4.swap(slot, Relaxed);
        prev != u32::MAX && prev != slot
    } else {
        LAST_FREE_FT4.store(u32::MAX, Relaxed);
        false
    };
    if app.rad950_take_ft4_finish() || free_ft4_due {
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        if crate::chan::DSP.try_send(DspCmd::Ft4Finish).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.ft4_finish_due = true;
            }
        }
    }
    if app.rad950_take_scatter_finish() || free_iscat_due {
        let _ = crate::chan::RADIO.try_send(RadioCmd::Lease);
        if crate::chan::DSP.try_send(DspCmd::ScatterFinish).is_err() {
            if let Some(h) = app.rad950_host_mut() {
                h.scatter_finish_due = true;
            }
        }
    }

    #[cfg(feature = "tx")]
    {
        use ferrite_core::digital_tx::Tones;
        #[cfg(feature = "hiram-exp")]
        if let Some((freq, power, hold, tones)) = app.rad950_take_tx_tones() {
            return submit_burst(app, freq, power, Tones::Rad950(&tones, hold));
        }
        if let Some((freq, power, m0, tones)) = app.rad950_take_ft8_tx() {
            return submit_burst(app, freq, power, Tones::Ft8(&tones, m0));
        }
        if let Some((freq, power, m0, tones)) = app.rad950_take_wspr_tx() {
            submit_burst(app, freq, power, Tones::Wspr(&tones, m0));
        }
    }
}

#[cfg(feature = "tx")]
#[inline(never)]
fn submit_burst(app: &mut App, freq: ferrite_core::freq::Freq10, power: u8, tones: ferrite_core::digital_tx::Tones<'_>) {
    let settings = app.settings();
    let ok = crate::chan::DIG_TX.lock(|slot| {
        slot.borrow_mut().submit(freq, power, settings.tx_region(), settings.extend_tx, tones, |ticket| {
            crate::chan::RADIO.try_send(RadioCmd::DigitalTx(ticket)).is_ok()
        })
    });
    if !ok {
        // take_* marked the request in flight. A refused enqueue has no future Radio completion.
        if let Some(h) = app.rad950_host_mut() {
            h.on_tx_done_code(10);
        }
    }
}

/// Drive RTCW ("Radtel CW") / RTSSB DSP decoder switching and sync UI config/macros/telemetry
/// with the real-time 1 ms CW keyer & `DAC1` sidetone engine in `input::task()` (`PRIO_INPUT = 5`).
#[inline(never)]
pub(super) fn rtcw_step(app: &mut App, dec_on: &mut bool) {
    use core::sync::atomic::{AtomicBool, AtomicU16, Ordering::{Relaxed, Release}};
    use ferrite_core::msg::{DecoderKind, DspCmd};
    use ferrite_core::urtcw::{KeyerMode, PaddleSource};

    static SSB_CAL_ON: AtomicBool = AtomicBool::new(false);
    static SSB_CAL_STARTED_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static SSB_PA_ON: AtomicBool = AtomicBool::new(false);
    static SSB_PA_STARTED_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static SSB_VOICE_ON: AtomicBool = AtomicBool::new(false);
    static SSB_VOICE_STARTED_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static SSB_NEED_CW_DEC: AtomicBool = AtomicBool::new(false);
    static LAST_SEND_SEQ: AtomicU16 = AtomicU16::new(0);
    static LAST_ABORT_SEQ: AtomicU16 = AtomicU16::new(0);
    static MACRO_SEEN_BUSY: AtomicBool = AtomicBool::new(false);
    static LAST_POGO_PADDLE: AtomicBool = AtomicBool::new(false);

    // Always drain RTSSB Polar EER TX start/stop requests (even on immediate screen exit).
    #[cfg(feature = "tx")]
    if let Some(req) = app.take_rtssb_tx_req() {
        stage_aux_dig_tx(app, req);
    }

    // Always drain Zero-RF Personal Voice Setup start/cancel requests (even on screen exit).
    if let Some(on) = app.rtssb_take_voice_cmd() {
        if on {
            crate::chan::SSB_VOICE_CANCEL.store(false, Release);
            crate::chan::SSB_VOICE_PROG.store(0, Relaxed);
            let _ = crate::chan::SSB_VOICE_DONE.try_take();
            if crate::chan::RADIO.try_send(RadioCmd::SsbVoiceSetup { on: true }).is_ok() {
                SSB_VOICE_ON.store(true, Relaxed);
                SSB_VOICE_STARTED_MS.store(now_ms().max(1), Relaxed);
            } else {
                app.rtssb_on_voice_done(None);
            }
        } else {
            crate::chan::SSB_VOICE_CANCEL.store(true, Release);
            #[cfg(feature = "tx")]
            super::radio::afskbk::EDGE.signal(());
            let _ = crate::chan::RADIO.try_send(RadioCmd::SsbVoiceSetup { on: false });
            SSB_VOICE_ON.store(false, Relaxed);
            SSB_VOICE_STARTED_MS.store(0, Relaxed);
        }
    }

    let cw_open = app.rtcw_open();
    let ssb_open = app.rtssb_open();
    let open = cw_open || ssb_open;
    if !ssb_open {
        SSB_CAL_ON.store(false, Relaxed);
        SSB_CAL_STARTED_MS.store(0, Relaxed);
        SSB_PA_ON.store(false, Relaxed);
        SSB_PA_STARTED_MS.store(0, Relaxed);
        if SSB_VOICE_ON.swap(false, Relaxed) {
            crate::chan::SSB_VOICE_CANCEL.store(true, Release);
            #[cfg(feature = "tx")]
            super::radio::afskbk::EDGE.signal(());
            SSB_VOICE_STARTED_MS.store(0, Relaxed);
        }
        SSB_NEED_CW_DEC.store(false, Relaxed);
    }
    if !cw_open && crate::chan::RTCW_KEYER_ACTIVE.load(Relaxed) {
        crate::chan::RTCW_KEYER_ACTIVE.store(false, Release);
        crate::chan::RTCW_POGO_PADDLE.store(false, Release);
        if LAST_POGO_PADDLE.load(Relaxed) {
            let acc_on = (crate::chan::ACCESSORY.load(Relaxed) & ferrite_core::acc::ON) != 0;
            if crate::chan::RADIO.try_send(RadioCmd::Accessory(acc_on)).is_ok() {
                LAST_POGO_PADDLE.store(false, Relaxed);
            }
        }
        crate::chan::RTCW_TX_READY.store(false, Release);
        crate::chan::RTCW_KEY_DOWN.store(false, Relaxed);
        crate::chan::RTCW_TX_HOLD.store(false, Relaxed);
        crate::chan::RTCW_SIDETONE_ON.store(false, Relaxed);
        crate::chan::RTCW_MACRO_BUSY.store(false, Relaxed);
        MACRO_SEEN_BUSY.store(false, Relaxed);
    }
    if open != *dec_on {
        if open {
            crate::hal::clock::AUDIO_RAISES.store(!app.settings().mcu_fixed, Relaxed);
            if ssb_open && crate::hal::clock::tree() != crate::hal::clock::TOP && crate::hal::clock::STUCK.load(Relaxed) == 0 {
                // Real-time 6-iter PolarOla128 CESSB+ requires 240 MHz (`clock::TOP`, APBs /4 = identical
                // timer/UART/ADC/DAC rates to 120 MHz). Raise BEFORE starting panafall audio capture so
                // `audio::busy()` never locks RTSSB at 120 MHz and starves `ui::task` / watchdog on PTT.
                if crate::hal::audio::busy() {
                    let _ = crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::Off));
                    return;
                }
                if !crate::hal::clock::set_tree(crate::hal::clock::TOP)
                    && crate::hal::clock::tree() != crate::hal::clock::TOP
                    && crate::hal::clock::STUCK.load(Relaxed) == 0
                {
                    return;
                }
            } else if crate::hal::clock::is_low() && !crate::hal::audio::busy() {
                crate::hal::clock::set_tree(crate::hal::clock::NORMAL);
            }
            LAST_SEND_SEQ.store(app.rtcw.keyer.send_seq, Relaxed);
            LAST_ABORT_SEQ.store(app.rtcw.keyer.abort_seq, Relaxed);
            MACRO_SEEN_BUSY.store(false, Relaxed);
        } else {
            SSB_CAL_ON.store(false, Relaxed);
            crate::chan::RTCW_KEYER_ACTIVE.store(false, Release);
            crate::chan::RTCW_POGO_PADDLE.store(false, Release);
            if LAST_POGO_PADDLE.load(Relaxed) {
                let acc_on = (crate::chan::ACCESSORY.load(Relaxed) & ferrite_core::acc::ON) != 0;
                if crate::chan::RADIO.try_send(RadioCmd::Accessory(acc_on)).is_ok() {
                    LAST_POGO_PADDLE.store(false, Relaxed);
                }
            }
            crate::chan::RTCW_TX_READY.store(false, Release);
            crate::chan::RTCW_KEY_DOWN.store(false, Relaxed);
            crate::chan::RTCW_TX_HOLD.store(false, Relaxed);
            crate::chan::RTCW_SIDETONE_ON.store(false, Relaxed);
            crate::chan::RTCW_MACRO_BUSY.store(false, Relaxed);
            crate::chan::SI_RF_ATTEN_REQ.store(0, Relaxed);
            crate::chan::RX_DSP_MODE.store(0, Relaxed);
            app.rtcw.bt_dit = false;
            app.rtcw.bt_dah = false;
            app.rtcw.bt_parser.reset();
        }
        let cmd = if open {
            DspCmd::Decoder(DecoderKind::Cw)
        } else {
            DspCmd::Decoder(DecoderKind::Off)
        };
        if crate::chan::DSP.try_send(cmd).is_ok() {
            *dec_on = open;
        }
    }
    if !open {
        return;
    }

    // Sync live UI RX parameters -> DSP/Radio atomics and pull back live telemetry
    crate::chan::CW_PITCH_HZ.store(app.rtcw.pitch_hz, Relaxed);
    app.rtcw.rf_atten_live = crate::chan::SI_RF_ATTEN_LIVE.load(Relaxed);
    app.rtcw.notch_hz = crate::chan::RX_NOTCH_HZ.load(Relaxed);
    if ssb_open && !cw_open {
        crate::chan::SI_RF_ATTEN_REQ.store(app.rtssb.rf_atten_db(), Relaxed);
        crate::chan::RX_DSP_MODE.store(u8::from(app.rtssb.auto_notch), Relaxed);
    } else {
        crate::chan::SI_RF_ATTEN_REQ.store(app.rtcw.rf_atten_db(), Relaxed);
        crate::chan::RX_DSP_MODE.store(app.rtcw.rx_dsp & 3, Relaxed);
        app.rtcw.tune_err_hz = crate::chan::CW_TUNE_ERR_HZ.load(Relaxed);
    }

    // RTSSB PA-off leakage self-cal handoff (`9: Self-Cal` -> ToneCal -> HfSelfCal -> retune -> Cw panafall).
    if ssb_open && !cw_open {
        if SSB_NEED_CW_DEC.load(Relaxed) && crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::Cw)).is_ok() {
            SSB_NEED_CW_DEC.store(false, Relaxed);
        }
        #[cfg(feature = "tx")]
        if !SSB_CAL_ON.load(Relaxed) && crate::chan::RADIO.len() + 2 <= crate::chan::RADIO.capacity() {
            if let Some(cal_freq) = app.rtssb_take_self_cal() {
                if crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::ToneCal)).is_ok() {
                    let _ = crate::chan::HF_CAL_DONE.try_take();
                    let _ = crate::chan::TONE_CAL_DONE.try_take();
                    SSB_CAL_ON.store(true, Relaxed);
                    SSB_CAL_STARTED_MS.store(now_ms().max(1), Relaxed);
                    let region = app.settings().region;
                    let extend = app.settings().extend_tx;
                    let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: cal_freq, region, extend, confirmed: false });
                    if crate::chan::RADIO.try_send(RadioCmd::HfSelfCal { freq: cal_freq }).is_err() {
                        SSB_CAL_ON.store(false, Relaxed);
                        SSB_CAL_STARTED_MS.store(0, Relaxed);
                        SSB_NEED_CW_DEC.store(true, Relaxed);
                        app.rtssb_on_self_cal(None);
                    }
                }
            }
        }
        if SSB_CAL_ON.load(Relaxed) {
            if let Some(cal_ok) = crate::chan::HF_CAL_DONE.try_take() {
                if cal_ok {
                    if crate::chan::DSP.try_send(DspCmd::ToneCalFinish).is_err() {
                        crate::chan::HF_CAL_DONE.signal(true);
                    }
                } else {
                    SSB_CAL_ON.store(false, Relaxed);
                    SSB_CAL_STARTED_MS.store(0, Relaxed);
                    SSB_NEED_CW_DEC.store(true, Relaxed);
                    app.rtssb_on_self_cal(None);
                }
            }
            if let Some(res) = crate::chan::TONE_CAL_DONE.try_take() {
                SSB_CAL_ON.store(false, Relaxed);
                SSB_CAL_STARTED_MS.store(0, Relaxed);
                SSB_NEED_CW_DEC.store(true, Relaxed);
                app.rtssb_on_self_cal(res);
            }
            let started = SSB_CAL_STARTED_MS.load(Relaxed);
            if started != 0 && now_ms().max(1).wrapping_sub(started) > 9_000 {
                SSB_CAL_ON.store(false, Relaxed);
                SSB_CAL_STARTED_MS.store(0, Relaxed);
                SSB_NEED_CW_DEC.store(true, Relaxed);
                app.rtssb_on_self_cal(None);
            }
        }
        if SSB_NEED_CW_DEC.load(Relaxed) && crate::chan::DSP.try_send(DspCmd::Decoder(DecoderKind::Cw)).is_ok() {
            SSB_NEED_CW_DEC.store(false, Relaxed);
        }
        // Onboard 2-pass PA Self-Calibration handoff (`PA Calibrate` -> TxPlan + SsbPaCal -> SSB_PA_CAL_DONE).
        if !SSB_PA_ON.load(Relaxed) && crate::chan::RADIO.len() + 2 <= crate::chan::RADIO.capacity() {
            if let Some(pa_freq) = app.rtssb_take_pa_cal() {
                let _ = crate::chan::SSB_PA_CAL_DONE.try_take();
                #[cfg(feature = "tx")]
                {
                    let region = app.settings().region;
                    let extend = app.settings().extend_tx;
                    let _ = crate::chan::RADIO.try_send(RadioCmd::TxPlan { tx: pa_freq, region, extend, confirmed: false });
                    if crate::chan::RADIO.try_send(RadioCmd::SsbPaCal { freq: pa_freq }).is_ok() {
                        SSB_PA_ON.store(true, Relaxed);
                        SSB_PA_STARTED_MS.store(now_ms().max(1), Relaxed);
                    } else {
                        app.rtssb_on_pa_cal(None);
                    }
                }
                #[cfg(not(feature = "tx"))]
                {
                    let _ = pa_freq;
                    app.rtssb_on_pa_cal(None);
                }
            }
        }
        if SSB_PA_ON.load(Relaxed) {
            if let Some(res) = crate::chan::SSB_PA_CAL_DONE.try_take() {
                SSB_PA_ON.store(false, Relaxed);
                SSB_PA_STARTED_MS.store(0, Relaxed);
                app.rtssb_on_pa_cal(res);
            } else {
                let started = SSB_PA_STARTED_MS.load(Relaxed);
                if started != 0 && now_ms().max(1).wrapping_sub(started) > 10_000 {
                    SSB_PA_ON.store(false, Relaxed);
                    SSB_PA_STARTED_MS.store(0, Relaxed);
                    app.rtssb_on_pa_cal(None);
                }
            }
        }
        // Zero-RF Personal Voice Setup progress & completion polling.
        if SSB_VOICE_ON.load(Relaxed) {
            let p = crate::chan::SSB_VOICE_PROG.load(Relaxed);
            if (p >> 24) != 0 {
                app.rtssb_on_voice_progress(((p >> 16) & 0xFF) as u8, ((p >> 8) & 0xFF) as u8, (p & 0xFF) as u8);
            }
            if let Some(res) = crate::chan::SSB_VOICE_DONE.try_take() {
                SSB_VOICE_ON.store(false, Relaxed);
                SSB_VOICE_STARTED_MS.store(0, Relaxed);
                app.rtssb_on_voice_done(res);
            } else {
                let started = SSB_VOICE_STARTED_MS.load(Relaxed);
                if started != 0 && now_ms().max(1).wrapping_sub(started) > 10_000 {
                    crate::chan::SSB_VOICE_CANCEL.store(true, Release);
                    #[cfg(feature = "tx")]
                    super::radio::afskbk::EDGE.signal(());
                    SSB_VOICE_ON.store(false, Relaxed);
                    SSB_VOICE_STARTED_MS.store(0, Relaxed);
                    app.rtssb_on_voice_done(None);
                }
            }
        }
        if let Some(wf_col) = crate::chan::RAD950_WF.try_take() {
            app.rtcw.push_wf(wf_col, app.rtssb.tx_active);
        }
        return;
    }

    // Drain CW decoder meter, decoded characters, and 24-bin audio spectrum from DSP.
    if let Some(m) = crate::chan::RTCW_METER.try_take() {
        app.rtcw.meter = m;
    }
    while let Ok((bin, ch)) = crate::chan::RTCW_RX_CHAR.try_receive() {
        // Ignore ADC leakage / relay click artifacts while our own CW TX or sidetone is active
        if app.rtcw.tx_hold || app.rtcw.sidetone_on {
            continue;
        }
        if bin == 0xFF {
            app.rtcw.push_rx_char(ch);
        } else {
            app.rtcw.push_skim_char(bin, ch);
        }
    }
    if let Some(wf_col) = crate::chan::RAD950_WF.try_take() {
        if app.rtcw.tx_hold || app.rtcw.sidetone_on {
            // Paint a clean synthetic TX carrier line at the CW pitch bin (`0..3,000 Hz`, 125 Hz/bin).
            let mut tx_col = [0u8; 12];
            if app.rtcw.rf_key_down || app.rtcw.sidetone_on {
                let bin = ((app.rtcw.pitch_hz as usize) / 125).min(23);
                if bin & 1 == 0 {
                    tx_col[bin >> 1] = 0xF0;
                } else {
                    tx_col[bin >> 1] = 0x0F;
                }
            }
            app.rtcw.push_wf(tx_col, true);
        } else {
            app.rtcw.push_wf(wf_col, false);
        }
    }

    // Safety deadman: release wireless BLE touch paddles if >1.5 s since last BLE paddle packet.
    let now_ms_u32 = Instant::now().as_millis() as u32;
    if (app.rtcw.bt_dit || app.rtcw.bt_dah) && now_ms_u32.wrapping_sub(app.rtcw.bt_at_ms) > 1500 {
        app.rtcw.bt_dit = false;
        app.rtcw.bt_dah = false;
    }

    // Publish packed keyer config & BLE/serial paddles -> `input::task()` (1 ms real-time keyer).
    let mode_n: u32 = match app.rtcw.keyer.cfg.mode {
        KeyerMode::Straight => 0,
        KeyerMode::IambicA => 1,
        KeyerMode::IambicB => 2,
        KeyerMode::Ultimatic => 3,
        KeyerMode::Bug => 4,
    };
    let psrc_n: u32 = match app.rtcw.paddle_src {
        PaddleSource::Auto => 0,
        PaddleSource::SideButtons => 1,
        PaddleSource::AccPort => 2,
        PaddleSource::Serial => 3,
    };
    let cat_usb = app.rtcw.cat_port == ferrite_app::rtcw::CatPort::Usb;
    let pogo_paddle = app.rtcw.paddle_src == PaddleSource::AccPort && !cat_usb;
    crate::chan::RTCW_POGO_PADDLE.store(pogo_paddle, Release);
    if LAST_POGO_PADDLE.load(Relaxed) != pogo_paddle {
        let acc_on = (crate::chan::ACCESSORY.load(Relaxed) & ferrite_core::acc::ON) != 0;
        if crate::chan::RADIO.try_send(RadioCmd::Accessory(acc_on)).is_ok() {
            LAST_POGO_PADDLE.store(pogo_paddle, Relaxed);
        }
    }
    let packed_cfg: u32 = (app.rtcw.keyer.cfg.wpm as u32 & 0xFF)
        | ((mode_n & 0x0F) << 8)
        | (u32::from(app.rtcw.keyer.cfg.practice) << 12)
        | (u32::from(app.rtcw.keyer.cfg.reverse_paddles) << 13)
        | ((psrc_n & 0x03) << 14)
        | (u32::from(cat_usb) << 16)
        | (u32::from(app.rtcw.vfo.band().tx_ok) << 17)
        | ((app.rtcw.sidetone_vol.min(11) as u32 & 0x0F) << 18)
        | ((app.rtcw.pitch_hz.clamp(400, 900) as u32 & 0x3FF) << 22);
    crate::chan::RTCW_KEYER_CFG.store(packed_cfg, Relaxed);

    let bt_bits: u8 = u8::from(app.rtcw.bt_dit)
        | (u8::from(app.rtcw.bt_dah) << 1)
        | (u8::from(app.rtcw.paddle_src == PaddleSource::Serial && app.rtcw.ext_dit) << 2)
        | (u8::from(app.rtcw.paddle_src == PaddleSource::Serial && app.rtcw.ext_dah) << 3);
    crate::chan::RTCW_BT_PADDLES.store(bt_bits, Relaxed);
    crate::chan::RTCW_KEYER_ACTIVE.store(true, Release);

    // Forward UI/CAT/BLE macro start & abort commands to `input::task()`'s real-time keyer (zero-copy).
    let s_seq = app.rtcw.keyer.send_seq;
    let a_seq = app.rtcw.keyer.abort_seq;
    if s_seq != LAST_SEND_SEQ.load(Relaxed) {
        LAST_SEND_SEQ.store(s_seq, Relaxed);
        LAST_ABORT_SEQ.store(a_seq, Relaxed);
        let src = app.rtcw.keyer.macro_bytes();
        let n = src.len().min(48);
        MACRO_SEEN_BUSY.store(false, Relaxed);
        critical_section::with(|_| {
            // SAFETY: protected by `critical_section` against `input::task()` reads.
            let dst = unsafe { &mut *core::ptr::addr_of_mut!(crate::chan::RTCW_MACRO_BUF) };
            dst[..n].copy_from_slice(&src[..n]);
            crate::chan::RTCW_MACRO_LEN.store(n as u8, Relaxed);
            let next = crate::chan::RTCW_MACRO_SEQ.load(Relaxed).wrapping_add(1);
            crate::chan::RTCW_MACRO_SEQ.store(next, Release);
        });
    } else if a_seq != LAST_ABORT_SEQ.load(Relaxed) {
        LAST_ABORT_SEQ.store(a_seq, Relaxed);
        MACRO_SEEN_BUSY.store(false, Relaxed);
        critical_section::with(|_| {
            crate::chan::RTCW_MACRO_LEN.store(0, Relaxed);
            let next = crate::chan::RTCW_MACRO_SEQ.load(Relaxed).wrapping_add(1);
            crate::chan::RTCW_MACRO_SEQ.store(next, Release);
        });
    }

    // Drain real-time echoed TX character and sync live status back into UI state.
    let ch = crate::chan::RTCW_TX_ECHO.swap(0, Relaxed);
    if ch != 0 {
        app.rtcw.push_tx_char(ch);
    }
    let rt_busy = crate::chan::RTCW_MACRO_BUSY.load(Relaxed);
    if rt_busy {
        MACRO_SEEN_BUSY.store(true, Relaxed);
    } else if MACRO_SEEN_BUSY.swap(false, Relaxed) {
        app.rtcw.keyer.clear_macro_mirror();
    }
    app.rtcw.rf_key_down = crate::chan::RTCW_KEY_DOWN.load(Relaxed);
    app.rtcw.sidetone_on = crate::chan::RTCW_SIDETONE_ON.load(Relaxed);

    // Semi-break-in TX hold transitions (latch/release BK4829 & band relay via ordered `app.out` queue).
    let tx_hold = crate::chan::RTCW_TX_HOLD.load(Relaxed);
    #[cfg(feature = "tx")]
    {
        if !tx_hold && app.rtcw.tx_hold {
            // Clear `RTCW_TX_READY` immediately as we queue `RtcwTx { on: false }` so any rapid re-key
            // waits cleanly for the new `RtcwTx { on: true }` latch before starting element #1.
            crate::chan::RTCW_TX_READY.store(false, Release);
        }
        app.rtcw_set_tx_hold(tx_hold);
    }
}

