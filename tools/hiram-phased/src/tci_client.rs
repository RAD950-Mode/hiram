//! TCI 1.9 + `hiram_*` WebSocket client for the `hiram-phased` Desktop Console.
//!
//! Connects to any Hiram Phased-Array TCI Hub (`ws://hiram-array.local:50001`,
//! `ws://192.168.4.1:50001`, or Android Hub), receives live:
//! - Standard TCI state (`device`, `vfo`, `modulation`, `rx_smeter`)
//! - Binary TCI `RX_AUDIO_STREAM` (48 kHz float32 stereo -> feeds `MixerShared`)
//! - Phased-array telemetry (`hiram_mode`, `hiram_steer`, `hiram_null`, `hiram_cal`,
//!   `hiram_layout`, `hiram_3d`, `hiram_status`, `hiram_nodes`, `hiram_spec`,
//!   `hiram_polar`, `hiram_el`, `hiram_map`)
//!
//! Forwards all tuning, steering, mode, and calibration commands over the same socket.

use std::collections::VecDeque;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::audio::MixerShared;
use crate::cat::{CatConfig, CatReading, CatTracker};

const TCI_STREAM_RX_AUDIO: u32 = 1;

#[derive(Clone, Debug, Default)]
pub struct NodeRow {
    pub label: String,
    pub uid: String,
    pub endpoint: String,
    pub packets: u64,
    pub drops: u64,
    pub batt_pct: u8,
    pub pnt: String,
}

#[derive(Clone, Debug)]
pub struct ArrayState {
    pub tci_url: String,
    pub connected: bool,
    pub conn_status: String,
    pub device_name: String,
    pub freq_hz: u32,
    pub modulation: String,
    pub smeter_dbm: f32,
    pub mode: String,
    pub steer_az_deg: f64,
    pub steer_el_deg: f64,
    pub null_az_deg: f64,
    pub null_el_deg: f64,
    pub layout: String,
    pub spacing_m: f64,
    pub mode_3d: bool,
    pub floor_delta_db: f32,
    pub sig_az_deg: Option<f64>,
    pub cal_active: bool,
    pub cal_locked: bool,
    pub ref_locked: bool,
    pub ref_snr_db: f32,
    pub flea_on: bool,
    pub health: String,
    pub cal_status: String,
    pub audio_streaming: bool,
    pub nodes: Vec<NodeRow>,
    pub spec_raw: Vec<f32>,
    pub spec_out: Vec<f32>,
    pub waterfall: VecDeque<Vec<f32>>,
    pub pattern_db: [f32; 72],
    pub rdf_norm: [f32; 72],
    pub el_pattern_db: [f32; 19],
    pub el_rdf_norm: [f32; 19],
    pub elements_xyz: Vec<(f64, f64, f64)>,
    pub cat: CatReading,
}

impl Default for ArrayState {
    fn default() -> Self {
        Self {
            tci_url: "ws://192.168.4.1:50001".to_string(),
            connected: false,
            conn_status: "Disconnected".to_string(),
            device_name: "Hiram Array Hub".to_string(),
            freq_hz: 14_074_000,
            modulation: "usb".to_string(),
            smeter_dbm: -115.0,
            mode: "mrc_cursor".to_string(),
            steer_az_deg: 45.0,
            steer_el_deg: 15.0,
            null_az_deg: 155.0,
            null_el_deg: 0.0,
            layout: "polygon".to_string(),
            spacing_m: 40.0,
            mode_3d: false,
            floor_delta_db: 0.0,
            sig_az_deg: None,
            cal_active: false,
            cal_locked: false,
            ref_locked: false,
            ref_snr_db: 0.0,
            flea_on: false,
            health: "uncal".to_string(),
            cal_status: "Idle".to_string(),
            audio_streaming: true,
            nodes: Vec::new(),
            spec_raw: vec![-90.0; 128],
            spec_out: vec![-90.0; 128],
            waterfall: VecDeque::with_capacity(140),
            pattern_db: [-20.0; 72],
            rdf_norm: [0.0; 72],
            el_pattern_db: [-20.0; 19],
            el_rdf_norm: [0.0; 19],
            elements_xyz: vec![(-20.0, -20.0, 0.0), (20.0, -20.0, 0.0), (20.0, 20.0, 0.0), (-20.0, 20.0, 0.0)],
            cat: CatReading::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum TciCmd {
    Connect(String),
    Disconnect,
    Tune(u32),
    SetModulation(String),
    SetMode(String),
    Steer { az: f64, el: f64 },
    Null { az: f64, el: f64 },
    Manual { phase_deg: f64, gain_db: f64 },
    Cal(String),
    Layout { layout: String, spacing_m: f64 },
    Set3d(bool),
    SetAudioStream(bool),
    SetCat(CatConfig),
}

pub fn spawn_tci_worker(
    initial_url: String,
    state: Arc<Mutex<ArrayState>>,
    mixer: Arc<MixerShared>,
) -> Sender<TciCmd> {
    let (tx, rx): (Sender<TciCmd>, Receiver<TciCmd>) = mpsc::channel();
    thread::spawn(move || {
        let mut target_url = initial_url;
        let mut want_connected = !target_url.trim().is_empty();
        let mut want_audio = true;
        let mut ws: Option<WebSocket<MaybeTlsStream<TcpStream>>> = None;
        let mut next_retry = Instant::now();

        let mut cat_cfg = CatConfig::default();
        let mut cat = CatTracker::new(cat_cfg.clone());
        let mut last_cat_poll = Instant::now() - Duration::from_secs(1);
        let mut last_cat_freq: Option<u64> = None;

        loop {
            // 1. Drain UI commands
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    TciCmd::Connect(url) => {
                        target_url = normalize_ws_url(&url);
                        want_connected = !target_url.is_empty();
                        if let Some(mut old) = ws.take() {
                            let _ = old.close(None);
                        }
                        if let Ok(mut st) = state.lock() {
                            st.tci_url = target_url.clone();
                            st.connected = false;
                            st.conn_status = if want_connected {
                                format!("Connecting to {target_url}...")
                            } else {
                                "Disconnected".into()
                            };
                        }
                        next_retry = Instant::now();
                    }
                    TciCmd::Disconnect => {
                        want_connected = false;
                        if let Some(mut old) = ws.take() {
                            let _ = old.close(None);
                        }
                        if let Ok(mut st) = state.lock() {
                            st.connected = false;
                            st.conn_status = "Disconnected".into();
                        }
                    }
                    TciCmd::Tune(hz) => send_ws(&mut ws, &format!("vfo:0,0,{hz};")),
                    TciCmd::SetModulation(m) => send_ws(&mut ws, &format!("modulation:0,{m};")),
                    TciCmd::SetMode(m) => send_ws(&mut ws, &format!("hiram_mode:{m};")),
                    TciCmd::Steer { az, el } => {
                        send_ws(&mut ws, &format!("hiram_steer:{az:.1},{el:.1};"))
                    }
                    TciCmd::Null { az, el } => {
                        send_ws(&mut ws, &format!("hiram_null:{az:.1},{el:.1};"))
                    }
                    TciCmd::Manual { phase_deg, gain_db } => {
                        send_ws(&mut ws, &format!("hiram_manual:{phase_deg:.1},{gain_db:.1};"))
                    }
                    TciCmd::Cal(act) => send_ws(&mut ws, &format!("hiram_cal:{act};")),
                    TciCmd::Layout { layout, spacing_m } => {
                        send_ws(&mut ws, &format!("hiram_layout:{layout},{spacing_m:.2};"))
                    }
                    TciCmd::Set3d(on) => send_ws(&mut ws, &format!("hiram_3d:{on};")),
                    TciCmd::SetAudioStream(on) => {
                        want_audio = on;
                        if let Ok(mut st) = state.lock() {
                            st.audio_streaming = on;
                        }
                        send_ws(&mut ws, if on { "audio_start:0;" } else { "audio_stop:0;" });
                    }
                    TciCmd::SetCat(cfg) => {
                        cat_cfg = cfg.clone();
                        cat.reconfigure(cfg);
                        last_cat_freq = None;
                    }
                }
            }

            // 2. Poll Main-Rig CAT VFO & TX blanking (~5 Hz)
            if last_cat_poll.elapsed() >= Duration::from_millis(200) {
                last_cat_poll = Instant::now();
                let reading = cat.poll();
                if cat_cfg.mute_on_tx {
                    mixer
                        .tx_muted
                        .store(reading.tx_active, std::sync::atomic::Ordering::Relaxed);
                } else {
                    mixer
                        .tx_muted
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(cf) = reading.freq_hz {
                    if last_cat_freq != Some(cf) {
                        last_cat_freq = Some(cf);
                        if (100_000..=500_000_000).contains(&cf) {
                            send_ws(&mut ws, &format!("vfo:0,0,{cf};"));
                        }
                    }
                }
                if let Ok(mut st) = state.lock() {
                    st.cat = reading;
                }
            }

            // 3. Connect / Reconnect TCI WebSocket
            if want_connected && ws.is_none() && Instant::now() >= next_retry {
                if let Ok(mut st) = state.lock() {
                    st.conn_status = format!("Connecting to {target_url}...");
                }
                match connect_tci_ws(&target_url) {
                    Ok(mut sock) => {
                        if want_audio {
                            let _ = sock.send(Message::Text("audio_start:0;".into()));
                        }
                        if let Ok(mut st) = state.lock() {
                            st.connected = true;
                            st.conn_status = format!("Connected: {target_url}");
                        }
                        ws = Some(sock);
                    }
                    Err(e) => {
                        if let Ok(mut st) = state.lock() {
                            st.connected = false;
                            st.conn_status = format!("Retry in 2s ({e})");
                        }
                        next_retry = Instant::now() + Duration::from_secs(2);
                    }
                }
            }

            // 4. Drain inbound TCI WebSocket frames (non-blocking)
            let mut drop_ws = false;
            if let Some(sock) = ws.as_mut() {
                for _ in 0..32 {
                    match sock.read() {
                        Ok(Message::Text(txt)) => {
                            if let Ok(mut st) = state.lock() {
                                apply_tci_text(&mut st, &txt);
                            }
                        }
                        Ok(Message::Binary(bin)) => {
                            if let Some(mono) = decode_tci_rx_audio(&bin) {
                                mixer.push_array_samples(&mono);
                            }
                        }
                        Ok(Message::Ping(p)) => {
                            let _ = sock.send(Message::Pong(p));
                        }
                        Ok(Message::Close(_)) => {
                            drop_ws = true;
                            break;
                        }
                        Ok(_) => {}
                        Err(tungstenite::Error::Io(ref e))
                            if e.kind() == std::io::ErrorKind::WouldBlock =>
                        {
                            break;
                        }
                        Err(e) => {
                            if let Ok(mut st) = state.lock() {
                                st.conn_status = format!("Disconnected ({e})");
                            }
                            drop_ws = true;
                            break;
                        }
                    }
                }
            }
            if drop_ws {
                ws = None;
                if let Ok(mut st) = state.lock() {
                    st.connected = false;
                }
                next_retry = Instant::now() + Duration::from_secs(2);
            }

            thread::sleep(Duration::from_millis(5));
        }
    });
    tx
}

pub fn normalize_ws_url(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.starts_with("ws://") || t.starts_with("wss://") {
        t.to_string()
    } else if t.contains(':') {
        format!("ws://{t}")
    } else {
        format!("ws://{t}:50001")
    }
}

fn connect_tci_ws(url: &str) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, String> {
    let (ws, _) = tungstenite::connect(url).map_err(|e| e.to_string())?;
    if let MaybeTlsStream::Plain(ref s) = ws.get_ref() {
        let _ = s.set_nodelay(true);
        let _ = s.set_nonblocking(true);
    }
    Ok(ws)
}

fn send_ws(ws: &mut Option<WebSocket<MaybeTlsStream<TcpStream>>>, text: &str) {
    if let Some(sock) = ws.as_mut() {
        let _ = sock.send(Message::Text(text.to_string().into()));
    }
}

/// Decode a binary TCI `RX_AUDIO_STREAM` frame (`64-byte header + interleaved stereo f32 LE`)
/// into mono `f32` samples for `MixerShared::push_array_samples`.
pub fn decode_tci_rx_audio(pkt: &[u8]) -> Option<Vec<f32>> {
    if pkt.len() < 68 {
        return None;
    }
    let stype = u32::from_le_bytes(pkt[24..28].try_into().ok()?);
    if stype != TCI_STREAM_RX_AUDIO {
        return None;
    }
    let channels = u32::from_le_bytes(pkt[28..32].try_into().ok()?).max(1) as usize;
    let payload = &pkt[64..];
    let n_floats = payload.len() / 4;
    let frames = n_floats / channels;
    let mut mono = Vec::with_capacity(frames);
    for f in 0..frames {
        let mut acc = 0.0f32;
        for c in 0..channels {
            let off = (f * channels + c) * 4;
            let v = f32::from_le_bytes(payload[off..off + 4].try_into().ok()?);
            acc += v;
        }
        mono.push(acc / channels as f32);
    }
    Some(mono)
}

/// Apply one or more semicolon-delimited TCI text frames to `ArrayState`.
pub fn apply_tci_text(st: &mut ArrayState, text: &str) {
    for raw in text.split(';') {
        let cmd = raw.trim();
        if cmd.is_empty() {
            continue;
        }
        let (name_raw, arg) = match cmd.split_once(':') {
            Some((n, a)) => (n.trim(), a.trim()),
            None => (cmd, ""),
        };
        match name_raw.to_ascii_lowercase().as_str() {
            "device" => {
                if !arg.is_empty() {
                    st.device_name = arg.to_string();
                }
            }
            "vfo" => {
                let p: Vec<&str> = arg.split(',').collect();
                if p.len() >= 3 {
                    if let Ok(hz) = p[2].trim().parse::<u32>() {
                        st.freq_hz = hz;
                    }
                }
            }
            "modulation" => {
                let p: Vec<&str> = arg.split(',').collect();
                if p.len() >= 2 {
                    st.modulation = p[1].trim().to_ascii_lowercase();
                }
            }
            "rx_smeter" => {
                let p: Vec<&str> = arg.split(',').collect();
                if p.len() >= 3 {
                    if let Ok(dbm) = p[2].trim().parse::<f32>() {
                        st.smeter_dbm = dbm;
                    }
                }
            }
            "hiram_mode" => {
                if !arg.is_empty() {
                    st.mode = arg.to_ascii_lowercase();
                }
            }
            "hiram_steer" => {
                let p: Vec<&str> = arg.split(',').collect();
                if let Some(Ok(az)) = p.first().map(|s| s.trim().parse::<f64>()) {
                    st.steer_az_deg = az.rem_euclid(360.0);
                }
                if let Some(Ok(el)) = p.get(1).map(|s| s.trim().parse::<f64>()) {
                    st.steer_el_deg = el.clamp(0.0, 90.0);
                }
            }
            "hiram_null" => {
                let p: Vec<&str> = arg.split(',').collect();
                if let Some(Ok(az)) = p.first().map(|s| s.trim().parse::<f64>()) {
                    st.null_az_deg = az.rem_euclid(360.0);
                }
                if let Some(Ok(el)) = p.get(1).map(|s| s.trim().parse::<f64>()) {
                    st.null_el_deg = el.clamp(0.0, 90.0);
                }
            }
            "hiram_cal" => {
                let p: Vec<&str> = arg.splitn(2, ',').collect();
                if let Some(first) = p.first() {
                    st.cal_active = first.trim().eq_ignore_ascii_case("active");
                }
                if let Some(msg) = p.get(1) {
                    st.cal_status = msg.trim().to_string();
                }
            }
            "hiram_layout" => {
                let p: Vec<&str> = arg.split(',').collect();
                if let Some(l) = p.first() {
                    if !l.trim().is_empty() {
                        st.layout = l.trim().to_ascii_lowercase();
                    }
                }
                if let Some(Ok(sp)) = p.get(1).map(|s| s.trim().parse::<f64>()) {
                    st.spacing_m = sp;
                }
            }
            "hiram_3d" => {
                st.mode_3d = matches!(arg.to_ascii_lowercase().as_str(), "true" | "1" | "on");
            }
            "hiram_status" => {
                for kv in arg.split(',') {
                    let Some((k, v)) = kv.split_once('=') else { continue };
                    match k.trim() {
                        "freq" => {
                            if let Ok(hz) = v.trim().parse::<u32>() {
                                st.freq_hz = hz;
                            }
                        }
                        "mode" => st.mode = v.trim().to_ascii_lowercase(),
                        "az" => {
                            if let Ok(a) = v.trim().parse::<f64>() {
                                st.steer_az_deg = a;
                            }
                        }
                        "el" => {
                            if let Ok(e) = v.trim().parse::<f64>() {
                                st.steer_el_deg = e;
                            }
                        }
                        "null_az" => {
                            if let Ok(a) = v.trim().parse::<f64>() {
                                st.null_az_deg = a;
                            }
                        }
                        "null_el" => {
                            if let Ok(e) = v.trim().parse::<f64>() {
                                st.null_el_deg = e;
                            }
                        }
                        "layout" => st.layout = v.trim().to_ascii_lowercase(),
                        "spacing" => {
                            if let Ok(sp) = v.trim().parse::<f64>() {
                                st.spacing_m = sp;
                            }
                        }
                        "mode3d" => st.mode_3d = v.trim() == "true",
                        "floor_delta_db" => {
                            if let Ok(d) = v.trim().parse::<f32>() {
                                st.floor_delta_db = d;
                            }
                        }
                        "cal_active" => st.cal_active = v.trim() == "true",
                        "cal_locked" => st.cal_locked = v.trim() == "true",
                        "ref_locked" => st.ref_locked = v.trim() == "true",
                        "ref_snr_db" => {
                            if let Ok(s) = v.trim().parse::<f32>() {
                                st.ref_snr_db = s;
                            }
                        }
                        "flea_on" => st.flea_on = v.trim() == "true",
                        "health" => st.health = v.trim().to_ascii_lowercase(),
                        _ => {}
                    }
                }
            }
            "hiram_nodes" => {
                let mut rows = Vec::new();
                for entry in arg.split(',').filter(|s| !s.trim().is_empty()) {
                    let f: Vec<&str> = entry.split('|').collect();
                    if f.len() < 3 {
                        continue;
                    }
                    let mut row = NodeRow {
                        label: f[0].trim().to_string(),
                        uid: f[1].trim().to_string(),
                        endpoint: f[2].trim().to_string(),
                        ..Default::default()
                    };
                    for extra in &f[3..] {
                        if let Some((k, v)) = extra.split_once('=') {
                            match k.trim() {
                                "pkts" => row.packets = v.trim().parse().unwrap_or(0),
                                "drops" => row.drops = v.trim().parse().unwrap_or(0),
                                "batt" => row.batt_pct = v.trim().parse().unwrap_or(0),
                                "pnt" => row.pnt = v.trim().to_string(),
                                _ => {}
                            }
                        }
                    }
                    rows.push(row);
                }
                st.nodes = rows;
            }
            "hiram_spec" => {
                let parts: Vec<&str> = arg.split('|').collect();
                if parts.len() >= 2 {
                    let raw_v: Vec<f32> = parts[0]
                        .split(',')
                        .filter_map(|s| s.trim().parse::<f32>().ok())
                        .collect();
                    let out_v: Vec<f32> = parts[1]
                        .split(',')
                        .filter_map(|s| s.trim().parse::<f32>().ok())
                        .collect();
                    if !raw_v.is_empty() && !out_v.is_empty() {
                        st.spec_raw = raw_v;
                        st.spec_out = out_v.clone();
                        if st.waterfall.len() >= 120 {
                            st.waterfall.pop_back();
                        }
                        st.waterfall.push_front(out_v);
                    }
                }
            }
            "hiram_polar" => {
                let parts: Vec<&str> = arg.split('|').collect();
                if parts.len() >= 2 {
                    for (i, s) in parts[0].split(',').take(72).enumerate() {
                        if let Ok(v) = s.trim().parse::<f32>() {
                            st.pattern_db[i] = v.clamp(-40.0, 0.0);
                        }
                    }
                    for (i, s) in parts[1].split(',').take(72).enumerate() {
                        if let Ok(v) = s.trim().parse::<f32>() {
                            st.rdf_norm[i] = (v / 100.0).clamp(0.0, 1.0);
                        }
                    }
                    if let Some(Ok(az)) = parts.get(2).map(|s| s.trim().parse::<f64>()) {
                        st.sig_az_deg = (az >= 0.0).then_some(az);
                    }
                }
            }
            "hiram_el" => {
                let parts: Vec<&str> = arg.split('|').collect();
                if parts.len() >= 2 {
                    for (i, s) in parts[0].split(',').take(19).enumerate() {
                        if let Ok(v) = s.trim().parse::<f32>() {
                            st.el_pattern_db[i] = v.clamp(-40.0, 0.0);
                        }
                    }
                    for (i, s) in parts[1].split(',').take(19).enumerate() {
                        if let Ok(v) = s.trim().parse::<f32>() {
                            st.el_rdf_norm[i] = (v / 100.0).clamp(0.0, 1.0);
                        }
                    }
                }
            }
            "hiram_map" => {
                let pts: Vec<(f64, f64, f64)> = arg
                    .split('|')
                    .filter_map(|p| {
                        let c: Vec<f64> = p
                            .split(',')
                            .filter_map(|v| v.trim().parse::<f64>().ok())
                            .collect();
                        (c.len() >= 2).then(|| (c[0], c[1], c.get(2).copied().unwrap_or(0.0)))
                    })
                    .collect();
                if !pts.is_empty() {
                    st.elements_xyz = pts;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_tci_urls() {
        assert_eq!(normalize_ws_url("192.168.4.1"), "ws://192.168.4.1:50001");
        assert_eq!(normalize_ws_url("hiram-array.local:50001"), "ws://hiram-array.local:50001");
        assert_eq!(normalize_ws_url("ws://10.0.0.5:50001"), "ws://10.0.0.5:50001");
    }

    #[test]
    fn parses_hiram_telemetry_and_audio_frames() {
        let mut st = ArrayState::default();
        apply_tci_text(
            &mut st,
            "device:Hiram XIAO Array Hub;vfo:0,0,7074000;hiram_mode:auto_null;\
             hiram_steer:120.5,22.0;hiram_null:290.0,5.0;\
             hiram_status:freq=7074000,mode=auto_null,floor_delta_db=-8.4,mode3d=true;\
             hiram_nodes:R1|0YGMJ|192.168.4.2:9500|pkts=420|drops=1|batt=84|pnt=3;\
             hiram_spec:-80,-75,-70|-85,-72,-60;\
             hiram_polar:0,-6,-12|100,50,10|45.0;\
             hiram_map:-20,0,0|20,0,0;",
        );
        assert_eq!(st.device_name, "Hiram XIAO Array Hub");
        assert_eq!(st.freq_hz, 7_074_000);
        assert_eq!(st.mode, "auto_null");
        assert!((st.steer_az_deg - 120.5).abs() < 1e-6);
        assert!((st.null_az_deg - 290.0).abs() < 1e-6);
        assert!((st.floor_delta_db + 8.4).abs() < 1e-5);
        assert!(st.mode_3d);
        assert_eq!(st.nodes.len(), 1);
        assert_eq!(st.nodes[0].uid, "0YGMJ");
        assert_eq!(st.nodes[0].packets, 420);
        assert_eq!(st.spec_out, vec![-85.0, -72.0, -60.0]);
        assert_eq!(st.sig_az_deg, Some(45.0));
        assert_eq!(st.elements_xyz.len(), 2);

        // Verify binary TCI RX_AUDIO_STREAM decode
        let mut pkt = vec![0u8; 64 + 4 * 4];
        pkt[4..8].copy_from_slice(&48_000u32.to_le_bytes());
        pkt[24..28].copy_from_slice(&TCI_STREAM_RX_AUDIO.to_le_bytes());
        pkt[28..32].copy_from_slice(&2u32.to_le_bytes());
        pkt[64..68].copy_from_slice(&0.5f32.to_le_bytes());
        pkt[68..72].copy_from_slice(&0.5f32.to_le_bytes());
        pkt[72..76].copy_from_slice(&(-0.25f32).to_le_bytes());
        pkt[76..80].copy_from_slice(&(-0.25f32).to_le_bytes());
        let mono = decode_tci_rx_audio(&pkt).unwrap();
        assert_eq!(mono, vec![0.5, -0.25]);
    }
}
