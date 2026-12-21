//! Hiram flavour screen readback descriptions (RAD950, FT8, WSPR, Scatter, RTCW, RTSSB,
//! RFI Hunter, Phased-Array I/Q, Hiram Hub, and satellite pass pass-arc extras).

use super::*;
use crate::chan::ChannelStore;
use crate::screens::Cx;
use ufmt::uwrite;

#[inline(never)]
pub(super) fn rad950_lines(app: &App, s: screens::rad950::Rad950Scr, d: &mut Desc) {
    use crate::rad950::Rad950Store;
    use ferrite_core::rad950::urad950::{frame::decode_grid4, Callsign, GRID_UNKNOWN};
    use ferrite_core::rad950::{ActivityRow, MAX_PEERS};
    let mut rows = [ActivityRow {
        peer: Callsign::from_raw(0).unwrap(),
        suffix: 0,
        grid4: GRID_UNKNOWN,
        snr_db: 0,
        last_seen_slot: 0,
        window: 0,
        owed_reply: None,
        logged: false,
    }; MAX_PEERS];
    let n = app.rad950_host().map_or(0, |h| h.engine.activity_rows(&mut rows));
    if let Some(l) = d.ln() {
        l.push(b"rad950 ");
        l.push(screens::rad950::page_id(&s).as_bytes());
        if let Some(h) = app.rad950_host() {
            let slot_ms = (h.utc_sec % 10) * 1000 + h.utc_ms_in_sec as u32;
            let coop_s = match h.profile.coop_rx {
                crate::rad950::CoopRxMode::Off => "off",
                crate::rad950::CoopRxMode::Capture => "capture",
            };
            let link_s = match h.profile.coop_link {
                crate::rad950::CoopLink::Usb => "usb",
                crate::rad950::CoopLink::Bluetooth => "bt",
            };
            let clk_s = match h.clock_src {
                crate::rad950::ClockSource::None => "none",
                crate::rad950::ClockSource::Bench => "bench",
                crate::rad950::ClockSource::Manual => "set",
                crate::rad950::ClockSource::Ota => "ota",
                crate::rad950::ClockSource::Wwv => "wwv",
                crate::rad950::ClockSource::GpsHoldover => "hold",
                crate::rad950::ClockSource::Gps => "gps",
            };
            let call_s = core::str::from_utf8(h.profile.base_call_bytes()).unwrap_or("-");
            let unc_disp = if h.utc_uncert_ms == u16::MAX { 9999 } else { h.utc_uncert_ms };
            let _ = ufmt::uwrite!(
                l,
                " utc={} clk={} unc={} ota_l={} ssb={} call={} dial={} pwr={} bw={} mon={}",
                h.utc_ready() as u8,
                clk_s,
                unc_disp,
                h.ota_sync.locked as u8,
                app.radio.ssb_patch as u8,
                if call_s.is_empty() { "-" } else { call_s },
                h.active_dial(),
                h.profile.tx_power,
                (h.aux_pwr >> 2) & 0x03,
                h.spk_monitor as u8
            );
            let _ = ufmt::uwrite!(
                l,
                " slot_ms={} rx={} saved={} tx={} coop={} link={} fin={} sym={} trk={} dec={}",
                slot_ms,
                n,
                h.store.count(),
                h.tx_in_flight as u8,
                coop_s,
                link_s,
                h.diag[0],
                h.diag[1],
                h.diag[2],
                h.diag[3]
            );
            if h.notice_len > 0 {
                kq(l, "notice", &h.notice[..h.notice_len as usize]);
            }
            if h.last_tx_err != 0 {
                let _ = ufmt::uwrite!(l, " err={}", h.last_tx_err);
            }
            if h.profile.mode60 && !h.ft8_mode {
                l.push(b" m60=1");
            }
            if h.profile.rx_corr_hz != 0 || h.profile.rx_ppm != 0 || h.profile.tx_ppm != 0 || h.freq_offset_warn {
                let _ = ufmt::uwrite!(
                    l,
                    " rxoff={} rxppm={} txppm={} warn={}",
                    h.profile.rx_corr_hz,
                    h.profile.rx_ppm,
                    h.profile.tx_ppm,
                    h.freq_offset_warn as u8
                );
            }
            if h.aux_rx_mode {
                let _ = ufmt::uwrite!(l, " aux_m={} aux_n={} hell_ink={}", h.aux_mode % 6, h.aux_rx_count, h.hell_ink_cols);
                if h.aux_rx_len > 0 {
                    kq(l, "aux_rx", &h.aux_rx_text[..h.aux_rx_len as usize]);
                }
            }
            if h.chat.is_open() {
                let _ = ufmt::uwrite!(l, " chat_n={}", h.chat.entry_count);
            }
            if h.wwv_active {
                let _ = ufmt::uwrite!(l, " wwv_on=1 wwv_p={}", h.wwv_preset);
                if let Some(ws) = h.wwv_status {
                    let _ = ufmt::uwrite!(
                        l,
                        " wwv_s={} wwv_tk={} wwv_rat={} wwv_car={}Hz({})",
                        ws.secs,
                        ws.tick_locked as u8,
                        ws.ratio_x10,
                        ws.carrier_hz,
                        ws.carrier_locked as u8
                    );
                }
            }
        }
    }
    if let Some(h) = app.rad950_host() {
        let pid = screens::rad950::page_id(&s);
        if h.ft8_mode || h.ft8.cal_corr.is_some() || h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
            if let Some(fl) = d.ln() {
                fl.push(b"ft8");
                if h.ft8_mode {
                    let st_s = match h.ft8.stage {
                        crate::ft8::Ft8Stage::Idle => "idle",
                        crate::ft8::Ft8Stage::Cq => "cq",
                        crate::ft8::Ft8Stage::Call => "call",
                        crate::ft8::Ft8Stage::Report => "rpt",
                        crate::ft8::Ft8Stage::RReport => "rrpt",
                        crate::ft8::Ft8Stage::Rr73 => "rr73",
                        crate::ft8::Ft8Stage::Send73 => "73",
                        crate::ft8::Ft8Stage::FreeText => "ftxt",
                    };
                    let _ = ufmt::uwrite!(
                        fl,
                        " on=1 stage={} hz={} rows={} slot_ms={} tries={} par={} auto={}",
                        st_s,
                        h.ft8.tx_audio_hz,
                        h.ft8.row_count,
                        (h.utc_sec % 15) * 1000 + h.utc_ms_in_sec as u32,
                        h.ft8.tries,
                        h.ft8.tx_parity,
                        h.auto_answer as u8
                    );
                    if h.ft8.peer_len > 0 {
                        fl.push(b" peer=");
                        q(fl, h.ft8.peer_bytes());
                    }
                    if h.ft8.last_tx_len > 0 {
                        fl.push(b" txmsg=");
                        q(fl, h.ft8.last_tx_bytes());
                    }
                }
                if let Some((cd, corr)) = h.ft8.cal_corr {
                    if cd == h.active_dial() {
                        let _ = ufmt::uwrite!(fl, " cal_hz={} cal_snr={}", corr, h.ft8.cal_last_snr);
                    }
                }
                if h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
                    fl.push(b" cal_busy=1");
                }
            }
        }
        if (h.ft8_mode && (pid == "rad950.operate" || pid == "rad950.active"))
            || h.scatter_mode
            || (h.aux_rx_mode && h.aux_mode % 6 == 0)
        {
            for i in 0..(h.ft8.row_count as usize).min(8) {
                let r = &h.ft8.rows[i];
                if let Some(fl) = d.ln() {
                    let _ = ufmt::uwrite!(fl, "ft8_row {} {}dB {}Hz ", i, r.snr_db, r.audio_hz);
                    q(fl, r.text_bytes());
                }
            }
        }
        if h.wspr_mode {
            if let Some(wl) = d.ln() {
                let _ = ufmt::uwrite!(
                    wl,
                    "wspr on=1 bcn={} hz={} dbm={} duty={} rows={} slot_ms={} tx_n={} drift={} mon={}",
                    h.wspr.beacon_on as u8,
                    h.wspr.tx_audio_hz,
                    h.wspr.tx_dbm,
                    h.wspr.duty.label(),
                    h.wspr.row_count,
                    (h.utc_sec % 120) * 1000 + h.utc_ms_in_sec as u32,
                    h.wspr.tx_count,
                    h.wspr_drift_mhpm,
                    h.spk_monitor as u8
                );
                if let Some((cd, corr)) = h.ft8.cal_corr {
                    if cd == h.active_dial() {
                        let _ = ufmt::uwrite!(wl, " cal_hz={} cal_snr={}", corr, h.ft8.cal_last_snr);
                    }
                }
                if h.ft8.cal_phase != crate::ft8::SelfCalPhase::Idle {
                    wl.push(b" cal_busy=1");
                }
            }
            if pid == "rad950.operate" || pid == "rad950.active" {
                for i in 0..(h.wspr.row_count as usize).min(6) {
                    let r = &h.wspr.rows[i];
                    if let Some(wl) = d.ln() {
                        let cs = core::str::from_utf8(r.call_bytes()).unwrap_or("?");
                        let gs = core::str::from_utf8(&r.grid).unwrap_or("----");
                        let _ = ufmt::uwrite!(
                            wl,
                            "wspr_row {} {} {} {}dBm {}dB {}Hz drift={}",
                            i,
                            cs,
                            gs,
                            r.dbm,
                            r.snr_db,
                            r.audio_dhz / 10,
                            r.drift_hz
                        );
                    }
                }
            }
        }
        if h.scatter_mode {
            if let Some(sl) = d.ln() {
                let sub = h.scatter_sub % 7;
                let mut msg_b = [0u8; 32];
                let msg_n = h.scatter_format_msg(&mut msg_b);
                let _ = ufmt::uwrite!(
                    sl,
                    "scatter sub={} band_idx={} odd={} arm={} mon={} tx={} msg=",
                    sub,
                    h.scatter_dial_idx % (crate::rad950::SCATTER_DIALS.len() as u8),
                    h.scatter_tx_odd as u8,
                    h.scatter_tx_armed as u8,
                    h.spk_monitor as u8,
                    h.tx_in_flight as u8
                );
                q(sl, &msg_b[..msg_n]);
            }
        }
        if pid == "rad950.active" {
            if let Some(al) = d.ln() {
                let mode_s = match h.engine.mode() {
                    ferrite_core::rad950::OpMode::Monitor => "monitor",
                    ferrite_core::rad950::OpMode::AutoCq { .. } => "cq",
                    ferrite_core::rad950::OpMode::Pounce => "pounce",
                };
                let mut tb = [0u8; 6];
                let tn = h.target_peer.map_or(0, |p| p.decode(&mut tb));
                let ts = if tn > 0 { core::str::from_utf8(&tb[..tn]).unwrap_or("?") } else { "-" };
                let _ = ufmt::uwrite!(
                    al,
                    "rad950_active mode={} target={} kind={} saved_ack={}",
                    mode_s,
                    ts,
                    h.tx_frame_kind,
                    h.saved_ack as u8
                );
            }
        } else if pid.starts_with("rad950.chat") || h.chat.is_open() {
            if let Some(cl) = d.ln() {
                let ph = match h.chat.phase {
                    crate::rad950_chat::ChatPhase::Idle => "idle",
                    crate::rad950_chat::ChatPhase::Inviting => "inviting",
                    crate::rad950_chat::ChatPhase::IncomingInvite => "incoming",
                    crate::rad950_chat::ChatPhase::Active => "active",
                };
                let mut pb = [0u8; 6];
                let pn = if h.chat.peer.raw() != 0 { h.chat.peer.decode(&mut pb) } else { 0 };
                let ps = if pn > 0 { core::str::from_utf8(&pb[..pn]).unwrap_or("?") } else { "-" };
                let _ = ufmt::uwrite!(
                    cl,
                    "rad950_chat phase={} peer={} call_dial={} chat_dial={} n={} top={} sel={}",
                    ph,
                    ps,
                    h.chat.calling_dial_hz10,
                    h.chat.chat_dial_hz10,
                    h.chat.entry_count,
                    s.top,
                    s.sel
                );
            }
            for i in 0..(h.chat.entry_count as usize).min(crate::rad950_chat::CHAT_LOG_CAP) {
                let e = &h.chat.entries[i];
                if let Some(ml) = d.ln() {
                    let dir = if e.from_me { "out" } else { "in" };
                    let st = match e.status {
                        crate::rad950_chat::ChatDelivery::None => "-",
                        crate::rad950_chat::ChatDelivery::Queued => "queued",
                        crate::rad950_chat::ChatDelivery::Sending { .. } => "sending",
                        crate::rad950_chat::ChatDelivery::AwaitingAck => "wait_ack",
                        crate::rad950_chat::ChatDelivery::Delivered => "delivered",
                        crate::rad950_chat::ChatDelivery::Incomplete => "incomplete",
                        crate::rad950_chat::ChatDelivery::Cancelled => "cancelled",
                    };
                    let _ = ufmt::uwrite!(ml, "rad950_msg {} {} ", dir, st);
                    q(ml, e.bytes());
                }
            }
        } else if pid == "rad950.log" || pid == "rad950.log_detail" {
            let mut page = [None; 4];
            let cnt = h.store.read_newest(s.top as u16, h.log_grid_filter, &mut page);
            for rec in page.iter().take(cnt).flatten() {
                if let Some(ll) = d.ln() {
                    let ps = core::str::from_utf8(rec.peer_bytes()).unwrap_or("?");
                    let gs = core::str::from_utf8(&rec.peer_grid).unwrap_or("----");
                    let _ = ufmt::uwrite!(
                        ll,
                        "rad950_log {} {} rx={}dB tx={}dB",
                        ps,
                        gs,
                        rec.rx_snr_db,
                        rec.tx_snr_db
                    );
                }
            }
        } else if pid == "rad950.menu" || pid == "rad950.setup" {
            if let Some(sl) = d.ln() {
                let _ = ufmt::uwrite!(sl, "rad950_nav sel={} top={} sub={}", s.sel, s.top, s.sub);
            }
        }
    }
    if let Some((soft_slot, sc)) = app.rad950_host().and_then(|h| {
        (h.profile.coop_rx == crate::rad950::CoopRxMode::Capture).then_some(h.last_soft).flatten()
    }) {
        if let Some(sl) = d.ln() {
            let _ = ufmt::uwrite!(
                sl,
                "rad950_soft slot={} hz={} ms={} snr={} sc={} llr=",
                soft_slot,
                sc.audio_hz,
                sc.time_offset_ms,
                sc.snr_db,
                sc.sync_score
            );
            const HEX: &[u8; 16] = b"0123456789abcdef";
            for &b in &sc.llrs_4bit {
                sl.push(&[HEX[(b >> 4) as usize], HEX[(b & 0x0F) as usize]]);
            }
        }
    }
    for r in &rows[..n.min(4)] {
        if let Some(pl) = d.ln() {
            let mut cb = [0u8; 6];
            let cn = r.peer.decode(&mut cb);
            let cs = core::str::from_utf8(&cb[..cn]).unwrap_or("?");
            let gb = decode_grid4(r.grid4).unwrap_or(*b"----");
            let gs = core::str::from_utf8(&gb).unwrap_or("----");
            let _ = ufmt::uwrite!(pl, "rad950_peer {} {} {}dB", cs, gs, r.snr_db);
        }
    }
}

#[inline(never)]
pub(super) fn sat_emit_passes(app: &App, d: &mut Desc, cur_p: Option<ferrite_core::sat::pass::Pass>) {
    let now = app.sat_now().unwrap_or(0);
    let alarm = app.sat_data().alarm();
    for i in 0..8usize {
        let Some(pp) = screens::sat::shown_all_nth(app, i) else { break };
        let Some(so) = app.sat_data().sat(pp.sat) else { continue };
        let pr = app.sat_data().prefs(pp.sat);
        let lin = so.tp(pr.tp).or(so.tp(0)).is_some_and(|tp| tp.kind == ferrite_core::sat::Kind::Linear) as u8;
        let sel = cur_p.is_some_and(|c| c.sat == pp.sat && c.aos.abs_diff(pp.aos) < 120) as u8;
        let bell = if alarm.is_some_and(|a| a.sat == pp.sat && a.aos.abs_diff(pp.aos) < 120) { app.sat.alarm_lead } else { 0 };
        if let Some(pl) = d.ln() {
            let _ = uwrite!(pl, "sat_pass {} ", i);
            q(pl, so.name());
            let _ = uwrite!(
                pl,
                " up={} aos={} los={} max={} dur={} lin={} sel={} bell={}",
                pp.up(now) as u8,
                pp.aos,
                pp.los(),
                pp.max_el,
                (pp.dur as u32 + 30) / 60,
                lin,
                sel,
                bell
            );
        }
    }
}

#[inline(never)]
pub(super) fn sat_emit_pass_detail<S: ChannelStore>(app: &App, cx: &Cx<S>, d: &mut Desc) -> Option<ferrite_core::sat::pass::Pass> {
    use ferrite_core::sat::look;
    let (p, sat, t, pr) = app.sat_cur()?;
    let now = app.sat_now().unwrap_or(0);
    if let Some(l) = d.ln() {
        l.push(b"pass ");
        q(l, sat.name());
        if let Some((down, up)) = screens::sat::pass_freqs(app) {
            l.push(b" down=");
            mhz(l, down);
            l.push(b" up=");
            mhz(l, up);
        }
        let _ = uwrite!(l, " tone={}.{}", t.tone / 10, t.tone % 10);
        kn(l, "hd", pr.hd as u32);
        let _ = uwrite!(l, " trim={}", pr.trim as i32 * 10);
        kns(l, "tp power uhf_only up_now max", &[pr.tp as u32 + 1, pr.power as u32, pr.uhf_only as u32, p.up(now) as u32, p.max_el as u32]);
        // SAT-14.1: the downlink decoder running, if any
        if let Some(dc) = app.sat_decoder() {
            l.push(if dc == ferrite_core::sat::Decoder::Sstv { b" dec=\"SSTV\"" } else { b" dec=\"APRS\"" });
        }
    }
    let at = if p.up(now) || now > p.los() { now } else { p.aos };
    let lk = app.sat_data().look(p.sat, at).unwrap_or_default();
    let lk1 = app.sat_data().look(p.sat, at.saturating_add(1)).unwrap_or(lk);
    let mut daz = lk1.az - lk.az;
    if daz > 180.0 { daz -= 360.0; } else if daz < -180.0 { daz += 360.0; }
    let az_i = ((lk.az + 0.5) as i32).rem_euclid(360);
    let el_i = lk.el.max(-90.0).min(90.0) as i32;
    let daz_10 = (daz * 10.0) as i32;
    let mag_i = match app.sat_data().declination() {
        Some(dc) => look::magnetic(lk.az, dc) as i32,
        None => -1,
    };
    let (sun_a, sun_u) = match app.sat.here.map(|(a, o, h)| look::Observer::new(a, o, h).sun(at)).filter(|sp| sp.1 > 10.0) {
        Some(sp) => {
            let (ac, ud) = look::from_sun((lk.az, lk.el), sp);
            (ac as i32, ud as i32)
        }
        None => (999, 999),
    };
    let (rssi, open) = match cx.live.mode {
        ferrite_core::msg::ModeLive::Sat { rssi, open } => (rssi, open as u8),
        _ => (-127, 0),
    };
    let lin = (t.kind == ferrite_core::sat::Kind::Linear) as u8;
    let keyed = (app.radio.keyed == Some(crate::sat::SAT_SLOT)) as u8;
    if let Some(l) = d.ln() {
        let _ = uwrite!(
            l,
            "sat_look az={} el={} daz={} mag={} sun_a={} sun_u={} aos={} los={} now={} tmax={} rssi={} open={} lin={} ntp={} arm={}.{} keyed={}",
            az_i, el_i, daz_10, mag_i, sun_a, sun_u, p.aos, p.los(), now, p.tmax, rssi, open, lin, sat.ntp, t.arm / 10, t.arm % 10, keyed
        );
    }
    if let Some(l) = d.ln() {
        l.push(b"sat_nom dn=");
        mhz(l, t.down);
        l.push(b" up=");
        mhz(l, t.up);
        l.push(b" tps=\"");
        for i in 0..sat.ntp.min(5) {
            if let Some(tp) = sat.tp(i) {
                if i > 0 { l.push(b"|"); }
                let _ = uwrite!(l, "{}:{}", i + 1, tp.kind.name());
            }
        }
        l.push(b"\"");
    }
    if let Some(l) = d.ln() {
        l.push(b"sat_arc \"");
        let dur = (p.dur as u32).max(6);
        for k in 0..7u32 {
            let ts = p.aos + (dur * k) / 6;
            let lp = app.sat_data().look(p.sat, ts).unwrap_or_default();
            if k > 0 { l.push(b","); }
            let _ = uwrite!(l, "{}:{}", ((lp.az + 0.5) as i32).rem_euclid(360), lp.el.max(0.0) as i32);
        }
        l.push(b"\"");
    }
    Some(p)
}

