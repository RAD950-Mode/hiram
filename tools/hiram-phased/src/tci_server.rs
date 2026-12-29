//! TCI 1.9 WebSocket Server for Hiram Phased RX (`ws://0.0.0.0:50001`).
//!
//! Exposes the entire N-element phased-array receiver as a single virtual TCI SDR transceiver:
//! - Standard TCI commands: `vfo`, `dds`, `modulation`, `rx_enable`, `rx_smeter`,
//!   `audio_start`/`audio_stop` (binary `RX_AUDIO_STREAM`, 48 kHz float32 stereo),
//!   `iq_start`/`iq_stop` (binary `IQ_STREAM`, beamformed complex float32 I/Q).
//! - Phased-array extensions (`hiram_*:` — safely ignored by standard TCI clients like WSJT-X/JTDX):
//!   - `hiram_mode:<manual|auto_null|mvdr|steer_null|mrc|snr|mrc_cursor|mrc_az|beam|radio_a|radio_b>;`
//!   - `hiram_steer:<az_deg>[,<el_deg>];`
//!   - `hiram_null:<az_deg>[,<el_deg>];`
//!   - `hiram_manual:<phase_deg>,<gain_db>;`
//!   - `hiram_cal:<start|stop|hf_prealign|clear|xyz,x,y,z|ref_on[,offset_hz]|ref_off>;`
//!   - `hiram_layout:<line|polygon|gps>[,<spacing_m>];`
//!   - `hiram_3d:<true|false>;`
//!   - `hiram_status;` / `hiram_nodes;`

use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::{accept, Message, WebSocket};

use crate::dsp::{ArrayLayout, CombineMode, MrcTarget, PolarMode, C64};
use crate::{SharedSnapshot, WorkerCmd};

/// TCI binary DataStream types (Expert Electronics TCI v1.9 spec).
const TCI_STREAM_IQ: u32 = 0;
const TCI_STREAM_RX_AUDIO: u32 = 1;
/// TCI sample format `3` = IEEE 754 float32 (`IqFloat32` / `AudioFloat32`).
const TCI_FMT_FLOAT32: u32 = 3;
/// Audio packet chunk size in mono/stereo frames (~21.3 ms @ 48 kHz, standard TCI cadence).
const TCI_AUDIO_FRAMES: usize = 1024;
/// I/Q packet chunk size in complex samples (~64 ms @ 1000 sps).
const TCI_IQ_FRAMES: usize = 64;

#[derive(Clone, Debug)]
struct ClientSlot {
    tx: Sender<Message>,
    audio_on: Arc<AtomicBool>,
    iq_on: Arc<AtomicBool>,
}

/// Shared handle held by the DSP worker to push beamformed audio, I/Q, and state telemetry to TCI clients.
pub struct TciHub {
    port: u16,
    clients: Mutex<Vec<ClientSlot>>,
    client_count: AtomicUsize,
    modulation: Mutex<String>,
    audio_acc: Mutex<Vec<f32>>,
    iq_acc: Mutex<Vec<f32>>,
    last_smeter_at: Mutex<Instant>,
    last_freq_hz: Mutex<u32>,
    last_mode_str: Mutex<String>,
    last_cal_active: Mutex<bool>,
}

impl TciHub {
    pub fn new(port: u16) -> Arc<Self> {
        Arc::new(Self {
            port,
            clients: Mutex::new(Vec::new()),
            client_count: AtomicUsize::new(0),
            modulation: Mutex::new("usb".to_string()),
            audio_acc: Mutex::new(Vec::with_capacity(TCI_AUDIO_FRAMES * 2)),
            iq_acc: Mutex::new(Vec::with_capacity(TCI_IQ_FRAMES * 2)),
            last_smeter_at: Mutex::new(Instant::now()),
            last_freq_hz: Mutex::new(0),
            last_mode_str: Mutex::new(String::new()),
            last_cal_active: Mutex::new(false),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn client_count(&self) -> usize {
        self.client_count.load(Ordering::Relaxed)
    }

    fn register(&self, slot: ClientSlot) {
        if let Ok(mut list) = self.clients.lock() {
            list.push(slot);
            self.client_count.store(list.len(), Ordering::Relaxed);
        }
    }

    fn broadcast_text(&self, text: &str) {
        if self.client_count.load(Ordering::Relaxed) == 0 {
            return;
        }
        let msg = Message::Text(text.to_string().into());
        if let Ok(mut list) = self.clients.lock() {
            list.retain(|c| c.tx.send(msg.clone()).is_ok());
            self.client_count.store(list.len(), Ordering::Relaxed);
        }
    }

    /// Push mono beamformed audio (`f32`, nominally 48 kHz) from `dsp.process_block()`.
    pub fn push_audio(&self, mono: &[f32], sample_rate_hz: u32) {
        if self.client_count.load(Ordering::Relaxed) == 0 || mono.is_empty() {
            return;
        }
        let any_audio = self
            .clients
            .lock()
            .map(|l| l.iter().any(|c| c.audio_on.load(Ordering::Relaxed)))
            .unwrap_or(false);
        if !any_audio {
            return;
        }
        let mut acc = match self.audio_acc.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        acc.extend_from_slice(mono);
        while acc.len() >= TCI_AUDIO_FRAMES {
            let chunk: Vec<f32> = acc.drain(..TCI_AUDIO_FRAMES).collect();
            let pkt = encode_tci_audio_packet(0, sample_rate_hz, &chunk);
            let msg = Message::Binary(pkt.into());
            if let Ok(mut list) = self.clients.lock() {
                list.retain(|c| {
                    if c.audio_on.load(Ordering::Relaxed) {
                        c.tx.send(msg.clone()).is_ok()
                    } else {
                        true
                    }
                });
                self.client_count.store(list.len(), Ordering::Relaxed);
            }
        }
    }

    /// Push complex beamformed baseband I/Q (`C64` at `rate_hz`) from `dsp.process_block()`.
    pub fn push_iq(&self, iq: &[C64], rate_hz: u32) {
        if self.client_count.load(Ordering::Relaxed) == 0 || iq.is_empty() {
            return;
        }
        let any_iq = self
            .clients
            .lock()
            .map(|l| l.iter().any(|c| c.iq_on.load(Ordering::Relaxed)))
            .unwrap_or(false);
        if !any_iq {
            return;
        }
        let mut acc = match self.iq_acc.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        for s in iq {
            acc.push(s.re as f32);
            acc.push(s.im as f32);
        }
        let need = TCI_IQ_FRAMES * 2;
        while acc.len() >= need {
            let chunk: Vec<f32> = acc.drain(..need).collect();
            let pkt = encode_tci_iq_packet(0, rate_hz.max(250), &chunk);
            let msg = Message::Binary(pkt.into());
            if let Ok(mut list) = self.clients.lock() {
                list.retain(|c| {
                    if c.iq_on.load(Ordering::Relaxed) {
                        c.tx.send(msg.clone()).is_ok()
                    } else {
                        true
                    }
                });
                self.client_count.store(list.len(), Ordering::Relaxed);
            }
        }
    }

    /// Periodic telemetry & state-change broadcast (called from DSP worker loop).
    pub fn poll_telemetry(&self, snap: &SharedSnapshot) {
        if self.client_count.load(Ordering::Relaxed) == 0 {
            return;
        }
        let now = Instant::now();
        let should_tick = self
            .last_smeter_at
            .lock()
            .map(|mut t| {
                if now.duration_since(*t) >= Duration::from_millis(500) {
                    *t = now;
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if !should_tick {
            return;
        }

        // Sync VFO if changed via GUI or CAT
        if let Ok(mut lf) = self.last_freq_hz.lock() {
            if *lf != snap.freq_hz {
                *lf = snap.freq_hz;
                self.broadcast_text(&format!("vfo:0,0,{};", snap.freq_hz));
            }
        }
        let m_str = mode_to_tci_name(snap.mode, snap.mrc_target).to_string();
        if let Ok(mut lm) = self.last_mode_str.lock() {
            if *lm != m_str {
                *lm = m_str.clone();
                self.broadcast_text(&format!("hiram_mode:{};", m_str));
            }
        }
        if let Ok(mut lc) = self.last_cal_active.lock() {
            if *lc != snap.autocal_active {
                *lc = snap.autocal_active;
                let st = if snap.autocal_active { "active" } else { "idle" };
                self.broadcast_text(&format!(
                    "hiram_cal:{},{};",
                    st,
                    sanitize_tci_arg(&snap.autocal_status)
                ));
            }
        }

        // S-meter estimate from peak output spectrum bin (or floor delta fallback)
        let peak_db = snap
            .spec_out
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let smeter_dbm = if peak_db.is_finite() {
            (peak_db - 40.0).clamp(-135.0, -10.0).round() as i32
        } else {
            -115
        };
        self.broadcast_text(&format!("rx_smeter:0,0,{};", smeter_dbm));
    }
}

/// Encode a standard TCI binary `RX_AUDIO_STREAM` frame (`64-byte header + interleaved stereo f32 LE`).
pub fn encode_tci_audio_packet(receiver: u32, sample_rate_hz: u32, mono: &[f32]) -> Vec<u8> {
    let stereo_floats = mono.len() * 2;
    let mut out = Vec::with_capacity(64 + stereo_floats * 4);
    write_tci_header(
        &mut out,
        receiver,
        sample_rate_hz,
        TCI_FMT_FLOAT32,
        0,
        0,
        stereo_floats as u32,
        TCI_STREAM_RX_AUDIO,
        2,
    );
    for &s in mono {
        let clamped = s.clamp(-1.0, 1.0);
        let b = clamped.to_le_bytes();
        out.extend_from_slice(&b); // L
        out.extend_from_slice(&b); // R
    }
    out
}

/// Encode a standard TCI binary `IQ_STREAM` frame (`64-byte header + interleaved I,Q f32 LE`).
pub fn encode_tci_iq_packet(receiver: u32, sample_rate_hz: u32, iq_interleaved: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + iq_interleaved.len() * 4);
    write_tci_header(
        &mut out,
        receiver,
        sample_rate_hz,
        TCI_FMT_FLOAT32,
        0,
        0,
        iq_interleaved.len() as u32,
        TCI_STREAM_IQ,
        2,
    );
    for &v in iq_interleaved {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn write_tci_header(
    out: &mut Vec<u8>,
    receiver: u32,
    sample_rate: u32,
    format: u32,
    codec: u32,
    crc: u32,
    length: u32,
    stream_type: u32,
    channels: u32,
) {
    let hdr: [u32; 16] = [
        receiver,
        sample_rate,
        format,
        codec,
        crc,
        length,
        stream_type,
        channels,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    for w in hdr {
        out.extend_from_slice(&w.to_le_bytes());
    }
}

pub fn mode_to_tci_name(mode: CombineMode, mrc_target: MrcTarget) -> &'static str {
    match mode {
        CombineMode::Manual => "manual",
        CombineMode::AutoNull => "auto_null",
        CombineMode::SteerNull => "steer_null",
        CombineMode::Mrc => match mrc_target {
            MrcTarget::Cursor => "mrc_cursor",
            MrcTarget::Azimuth => "mrc_az",
        },
        CombineMode::RadioA => "radio_a",
        CombineMode::RadioB => "radio_b",
    }
}

fn layout_to_tci_name(lay: ArrayLayout) -> &'static str {
    match lay {
        ArrayLayout::Line => "line",
        ArrayLayout::Polygon => "polygon",
        ArrayLayout::Gps => "gps",
    }
}

fn sanitize_tci_arg(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            ';' | '\r' | '\n' => ' ',
            ',' => ' ',
            other => other,
        })
        .collect()
}

fn format_hiram_status(snap: &SharedSnapshot) -> String {
    format!(
        "hiram_status:freq={},mode={},az={:.1},el={:.1},null_az={:.1},null_el={:.1},layout={},spacing={:.2},mode3d={},floor_delta_db={:.1},ref_locked={},ref_snr_db={:.1},cal_active={},nodes={};",
        snap.freq_hz,
        mode_to_tci_name(snap.mode, snap.mrc_target),
        snap.steer_az_deg,
        snap.steer_el_deg,
        snap.null_az_deg,
        snap.null_el_deg,
        layout_to_tci_name(snap.layout),
        snap.spacing_m,
        snap.mode_3d,
        snap.floor_delta_db,
        snap.ref_locked,
        snap.ref_snr_db,
        snap.autocal_active,
        snap.n_ant,
    )
}

fn format_hiram_nodes(snap: &SharedSnapshot) -> String {
    let entries: Vec<String> = snap
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let id = n.radio_id.as_deref().unwrap_or("-");
            format!(
                "R{}|{}|{}|pkts={}|drops={}|batt={}|pnt={}",
                i + 1,
                id,
                sanitize_tci_arg(&n.port),
                n.packets,
                n.drops,
                n.batt_pct,
                n.pnt_label()
            )
        })
        .collect();
    format!("hiram_nodes:{};", entries.join(","))
}

/// Spawn the TCI WebSocket server on `0.0.0.0:<port>`.
pub fn spawn_tci_server(
    hub: Arc<TciHub>,
    worker_tx: Sender<WorkerCmd>,
    shared: Arc<Mutex<SharedSnapshot>>,
) -> Option<u16> {
    let port = hub.port();
    if port == 0 {
        return None;
    }
    let listener = match TcpListener::bind(("0.0.0.0", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[TCI] failed to bind 0.0.0.0:{port}: {e}");
            return None;
        }
    };
    let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    eprintln!("[TCI] WebSocket server listening on ws://0.0.0.0:{bound_port}");

    thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(stream) = incoming else { continue };
            let _ = stream.set_nodelay(true);
            let hub_c = hub.clone();
            let wtx_c = worker_tx.clone();
            let sh_c = shared.clone();
            thread::spawn(move || {
                handle_client(stream, hub_c, wtx_c, sh_c);
            });
        }
    });
    Some(bound_port)
}

fn send_initial_handshake(
    ws: &mut WebSocket<TcpStream>,
    hub: &TciHub,
    snap: &SharedSnapshot,
) -> bool {
    let mod_str = hub
        .modulation
        .lock()
        .map(|m| m.clone())
        .unwrap_or_else(|_| "usb".to_string());
    let init_lines = vec![
        "protocol:HiramPhasedArray,1.9;".to_string(),
        "device:Hiram Phased RX;".to_string(),
        "receive_only:true;".to_string(),
        "trx_count:1;".to_string(),
        "channels_count:1;".to_string(),
        "vfo_limits:100000,500000000;".to_string(),
        "if_limits:-24000,24000;".to_string(),
        "modulations_list:usb,lsb,cw,am,digu,digl;".to_string(),
        format!("iq_samplerate:{};", snap.rate_hz.max(250)),
        "audio_samplerate:48000;".to_string(),
        "start;".to_string(),
        "rx_enable:0,true;".to_string(),
        format!("vfo:0,0,{};", snap.freq_hz),
        format!("modulation:0,{};", mod_str),
        format!("hiram_mode:{};", mode_to_tci_name(snap.mode, snap.mrc_target)),
        format!("hiram_steer:{:.1},{:.1};", snap.steer_az_deg, snap.steer_el_deg),
        format!("hiram_null:{:.1},{:.1};", snap.null_az_deg, snap.null_el_deg),
        format!(
            "hiram_cal:{},{};",
            if snap.autocal_active { "active" } else { "idle" },
            sanitize_tci_arg(&snap.autocal_status)
        ),
        format_hiram_status(snap),
        format_hiram_nodes(snap),
        "ready;".to_string(),
    ];
    for line in init_lines {
        if ws.send(Message::Text(line.into())).is_err() {
            return false;
        }
    }
    true
}

fn handle_client(
    stream: TcpStream,
    hub: Arc<TciHub>,
    worker_tx: Sender<WorkerCmd>,
    shared: Arc<Mutex<SharedSnapshot>>,
) {
    let peer = stream
        .peer_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| "unknown".into());
    let mut ws = match accept(stream) {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("[TCI] handshake failed from {peer}: {e}");
            return;
        }
    };
    let snap = match shared.lock() {
        Ok(s) => s.clone(),
        Err(_) => return,
    };
    if !send_initial_handshake(&mut ws, &hub, &snap) {
        return;
    }

    let (tx, rx): (Sender<Message>, Receiver<Message>) = mpsc::channel();
    let audio_on = Arc::new(AtomicBool::new(false));
    let iq_on = Arc::new(AtomicBool::new(false));
    hub.register(ClientSlot {
        tx: tx.clone(),
        audio_on: audio_on.clone(),
        iq_on: iq_on.clone(),
    });
    eprintln!("[TCI] client connected ({peer}), total={}", hub.client_count());

    let _ = ws.get_mut().set_nonblocking(true);

    loop {
        // 1. Drain outbound queue (text broadcasts + binary audio/IQ packets)
        let mut send_err = false;
        while let Ok(msg) = rx.try_recv() {
            if ws.send(msg).is_err() {
                send_err = true;
                break;
            }
        }
        if send_err {
            break;
        }

        // 2. Poll inbound WebSocket commands (non-blocking)
        match ws.read() {
            Ok(Message::Text(txt)) => {
                for raw in txt.split(';') {
                    let cmd = raw.trim();
                    if cmd.is_empty() {
                        continue;
                    }
                    let replies = handle_tci_command(
                        cmd,
                        &hub,
                        &worker_tx,
                        &shared,
                        &audio_on,
                        &iq_on,
                    );
                    for (broadcast, reply) in replies {
                        if broadcast {
                            hub.broadcast_text(&reply);
                        } else {
                            let _ = tx.send(Message::Text(reply.into()));
                        }
                    }
                }
            }
            Ok(Message::Ping(p)) => {
                let _ = ws.send(Message::Pong(p));
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(ref e))
                if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }

        thread::sleep(Duration::from_millis(4));
    }

    drop(tx);
    eprintln!("[TCI] client disconnected ({peer})");
}

/// Process a single semicolon-delimited TCI command (without trailing `;`).
/// Returns `(broadcast_to_all, reply_frame)` items.
pub fn handle_tci_command(
    cmd: &str,
    hub: &TciHub,
    worker_tx: &Sender<WorkerCmd>,
    shared: &Arc<Mutex<SharedSnapshot>>,
    audio_on: &AtomicBool,
    iq_on: &AtomicBool,
) -> Vec<(bool, String)> {
    let (name_raw, args_raw) = match cmd.split_once(':') {
        Some((n, a)) => (n.trim(), a.trim()),
        None => (cmd.trim(), ""),
    };
    let name = name_raw.to_ascii_lowercase();
    let args: Vec<&str> = if args_raw.is_empty() {
        Vec::new()
    } else {
        args_raw.split(',').map(|s| s.trim()).collect()
    };

    let snap = match shared.lock() {
        Ok(s) => s.clone(),
        Err(_) => return Vec::new(),
    };

    match name.as_str() {
        // ---- Standard TCI Commands ----
        "vfo" => {
            if args.len() >= 3 {
                if let Ok(hz) = args[2].parse::<u32>() {
                    let hz = hz.clamp(100_000, 500_000_000);
                    let _ = worker_tx.send(WorkerCmd::Tune(hz));
                    return vec![(true, format!("vfo:0,0,{};", hz))];
                }
            }
            vec![(false, format!("vfo:0,0,{};", snap.freq_hz))]
        }
        "dds" => {
            if args.len() >= 2 {
                if let Ok(hz) = args[1].parse::<u32>() {
                    let hz = hz.clamp(100_000, 500_000_000);
                    let _ = worker_tx.send(WorkerCmd::Tune(hz));
                    return vec![
                        (true, format!("dds:0,{};", hz)),
                        (true, format!("vfo:0,0,{};", hz)),
                    ];
                }
            }
            vec![(false, format!("dds:0,{};", snap.freq_hz))]
        }
        "modulation" => {
            if args.len() >= 2 {
                let m = args[1].to_ascii_lowercase();
                if let Ok(mut gm) = hub.modulation.lock() {
                    *gm = m.clone();
                }
                return vec![(true, format!("modulation:0,{};", m))];
            }
            let cur = hub
                .modulation
                .lock()
                .map(|m| m.clone())
                .unwrap_or_else(|_| "usb".into());
            vec![(false, format!("modulation:0,{};", cur))]
        }
        "rx_enable" => vec![(false, "rx_enable:0,true;".to_string())],
        "start" => vec![(false, "start;".to_string())],
        "audio_start" => {
            audio_on.store(true, Ordering::Relaxed);
            vec![(false, "audio_start:0;".to_string())]
        }
        "audio_stop" => {
            audio_on.store(false, Ordering::Relaxed);
            vec![(false, "audio_stop:0;".to_string())]
        }
        "iq_start" => {
            iq_on.store(true, Ordering::Relaxed);
            vec![(false, "iq_start:0;".to_string())]
        }
        "iq_stop" => {
            iq_on.store(false, Ordering::Relaxed);
            vec![(false, "iq_stop:0;".to_string())]
        }
        "rx_smeter" => {
            let peak_db = snap
                .spec_out
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            let dbm = if peak_db.is_finite() {
                (peak_db - 40.0).clamp(-135.0, -10.0).round() as i32
            } else {
                -115
            };
            vec![(false, format!("rx_smeter:0,0,{};", dbm))]
        }

        // ---- Hiram Phased-Array TCI Extensions ----
        "hiram_mode" => {
            if let Some(arg) = args.first() {
                let low = arg.to_ascii_lowercase();
                let parsed = match low.as_str() {
                    "manual" | "ncc2" => Some((CombineMode::Manual, None)),
                    "auto_null" | "autonull" | "mvdr" => Some((CombineMode::AutoNull, None)),
                    "steer_null" | "steernull" | "lcmv" => Some((CombineMode::SteerNull, None)),
                    "mrc" | "snr" | "mrc_cursor" | "max_snr" => {
                        Some((CombineMode::Mrc, Some(MrcTarget::Cursor)))
                    }
                    "mrc_az" | "beam" | "das" => Some((CombineMode::Mrc, Some(MrcTarget::Azimuth))),
                    "radio_a" | "a" => Some((CombineMode::RadioA, None)),
                    "radio_b" | "b" => Some((CombineMode::RadioB, None)),
                    _ => None,
                };
                if let Some((mode, mrc_t)) = parsed {
                    let _ = worker_tx.send(WorkerCmd::SetMode(mode));
                    let mt = mrc_t.unwrap_or(snap.mrc_target);
                    if let Some(t) = mrc_t {
                        let _ = worker_tx.send(WorkerCmd::SetMrcTarget(t));
                    }
                    return vec![(true, format!("hiram_mode:{};", mode_to_tci_name(mode, mt)))];
                }
            }
            vec![(
                false,
                format!("hiram_mode:{};", mode_to_tci_name(snap.mode, snap.mrc_target)),
            )]
        }
        "hiram_steer" => {
            if let Some(az_s) = args.first() {
                if let Ok(az) = az_s.parse::<f64>() {
                    let az = az.rem_euclid(360.0);
                    let el = args
                        .get(1)
                        .and_then(|s| s.parse::<f64>().ok())
                        .map(|v| v.clamp(0.0, 90.0))
                        .unwrap_or(snap.steer_el_deg);
                    let _ = worker_tx.send(WorkerCmd::SetPolarMode(PolarMode::Beam));
                    let _ = worker_tx.send(WorkerCmd::SetAzimuth {
                        steer_az_deg: az,
                        null_az_deg: snap.null_az_deg,
                        spacing_m: snap.spacing_m,
                    });
                    if args.len() >= 2 {
                        let _ = worker_tx.send(WorkerCmd::SetElevation {
                            steer_el_deg: el,
                            null_el_deg: snap.null_el_deg,
                        });
                    }
                    return vec![(true, format!("hiram_steer:{:.1},{:.1};", az, el))];
                }
            }
            vec![(
                false,
                format!("hiram_steer:{:.1},{:.1};", snap.steer_az_deg, snap.steer_el_deg),
            )]
        }
        "hiram_null" => {
            if let Some(az_s) = args.first() {
                if let Ok(az) = az_s.parse::<f64>() {
                    let az = az.rem_euclid(360.0);
                    let el = args
                        .get(1)
                        .and_then(|s| s.parse::<f64>().ok())
                        .map(|v| v.clamp(0.0, 90.0))
                        .unwrap_or(snap.null_el_deg);
                    let _ = worker_tx.send(WorkerCmd::SetPolarMode(PolarMode::Null));
                    let _ = worker_tx.send(WorkerCmd::SetAzimuth {
                        steer_az_deg: snap.steer_az_deg,
                        null_az_deg: az,
                        spacing_m: snap.spacing_m,
                    });
                    if args.len() >= 2 {
                        let _ = worker_tx.send(WorkerCmd::SetElevation {
                            steer_el_deg: snap.steer_el_deg,
                            null_el_deg: el,
                        });
                    }
                    return vec![(true, format!("hiram_null:{:.1},{:.1};", az, el))];
                }
            }
            vec![(
                false,
                format!("hiram_null:{:.1},{:.1};", snap.null_az_deg, snap.null_el_deg),
            )]
        }
        "hiram_manual" => {
            if args.len() >= 2 {
                if let (Ok(phase), Ok(gain)) = (args[0].parse::<f64>(), args[1].parse::<f64>()) {
                    let _ = worker_tx.send(WorkerCmd::SetMode(CombineMode::Manual));
                    let _ = worker_tx.send(WorkerCmd::SetManual {
                        phase_deg: phase,
                        gain_db: gain,
                    });
                    return vec![(true, format!("hiram_manual:{:.1},{:.1};", phase, gain))];
                }
            }
            Vec::new()
        }
        "hiram_cal" => {
            if let Some(act) = args.first() {
                match act.to_ascii_lowercase().as_str() {
                    "start" | "autocal" => {
                        let _ = worker_tx.send(WorkerCmd::StartAutoCal);
                        return vec![(true, "hiram_cal:active,Starting round-robin Auto-Cal;".into())];
                    }
                    "stop" | "cancel" => {
                        let _ = worker_tx.send(WorkerCmd::CancelAutoCal);
                        return vec![(true, "hiram_cal:idle,Cancelled;".into())];
                    }
                    "hf_prealign" | "prealign" => {
                        let _ = worker_tx.send(WorkerCmd::HfPreAlign);
                        return vec![(true, "hiram_cal:idle,HF pre-align pulse triggered;".into())];
                    }
                    "clear" => {
                        let _ = worker_tx.send(WorkerCmd::ClearBearingCal);
                        return vec![(true, "hiram_cal:idle,Static bearing cal cleared;".into())];
                    }
                    "xyz" if args.len() >= 4 => {
                        if let (Ok(x), Ok(y), Ok(z)) = (
                            args[1].parse::<f64>(),
                            args[2].parse::<f64>(),
                            args[3].parse::<f64>(),
                        ) {
                            let _ = worker_tx.send(WorkerCmd::CalibrateXYZ(x, y, z));
                            return vec![(
                                true,
                                format!("hiram_cal:idle,Calibrated to ({x:.1} {y:.1} {z:.1});"),
                            )];
                        }
                    }
                    "ref_on" => {
                        let off = args
                            .get(1)
                            .and_then(|s| s.parse::<f64>().ok())
                            .unwrap_or(-250.0);
                        let _ = worker_tx.send(WorkerCmd::SetRef {
                            track: true,
                            offset_hz: off,
                        });
                        return vec![(true, format!("hiram_cal:idle,Ref tracking ON ({off:.1} Hz);"))];
                    }
                    "ref_off" => {
                        let _ = worker_tx.send(WorkerCmd::SetRef {
                            track: false,
                            offset_hz: -250.0,
                        });
                        return vec![(true, "hiram_cal:idle,Ref tracking OFF;".into())];
                    }
                    _ => {}
                }
            }
            vec![(
                false,
                format!(
                    "hiram_cal:{},{};",
                    if snap.autocal_active { "active" } else { "idle" },
                    sanitize_tci_arg(&snap.autocal_status)
                ),
            )]
        }
        "hiram_layout" => {
            if let Some(l) = args.first() {
                let lay = match l.to_ascii_lowercase().as_str() {
                    "line" => Some(ArrayLayout::Line),
                    "polygon" | "poly" | "2x2" => Some(ArrayLayout::Polygon),
                    "gps" => Some(ArrayLayout::Gps),
                    _ => None,
                };
                if let Some(lay) = lay {
                    let _ = worker_tx.send(WorkerCmd::SetLayout(lay));
                    let sp = args
                        .get(1)
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|v| *v > 0.05)
                        .unwrap_or(snap.spacing_m);
                    if args.len() >= 2 {
                        let _ = worker_tx.send(WorkerCmd::SetAzimuth {
                            steer_az_deg: snap.steer_az_deg,
                            null_az_deg: snap.null_az_deg,
                            spacing_m: sp,
                        });
                    }
                    return vec![(
                        true,
                        format!("hiram_layout:{},{:.2};", layout_to_tci_name(lay), sp),
                    )];
                }
            }
            vec![(
                false,
                format!(
                    "hiram_layout:{},{:.2};",
                    layout_to_tci_name(snap.layout),
                    snap.spacing_m
                ),
            )]
        }
        "hiram_3d" => {
            if let Some(v) = args.first() {
                let on = matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "on");
                let _ = worker_tx.send(WorkerCmd::SetMode3d(on));
                return vec![(true, format!("hiram_3d:{};", on))];
            }
            vec![(false, format!("hiram_3d:{};", snap.mode_3d))]
        }
        "hiram_status" => vec![(false, format_hiram_status(&snap))],
        "hiram_nodes" => vec![(false, format_hiram_nodes(&snap))],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cat::CatReading;
    use crate::dsp::PhasedDsp;
    use crate::make_sim_nodes;
    use std::collections::VecDeque;

    fn test_snapshot() -> Arc<Mutex<SharedSnapshot>> {
        let init_dsp = PhasedDsp::new(4);
        Arc::new(Mutex::new(SharedSnapshot {
            n_ant: 4,
            noise_sense: vec![false; 4],
            freq_hz: 14_074_000,
            rate_hz: 1000,
            mode: CombineMode::Manual,
            polar_mode: PolarMode::Beam,
            mrc_target: MrcTarget::Cursor,
            layout: init_dsp.layout,
            mode_3d: false,
            steer_az_deg: 45.0,
            steer_el_deg: 15.0,
            null_az_deg: 155.0,
            null_el_deg: 0.0,
            spacing_m: 40.0,
            effective_spacing_m: 40.0,
            effective_dz_m: 0.0,
            gps_ready: false,
            gps_epochs: 0,
            elements_xyz: init_dsp.elements_xyz(),
            z_override_m: init_dsp.z_override_m.clone(),
            beacon_xyz: None,
            static_cal_active: false,
            sig_az: None,
            ref_locked: false,
            ref_snr_db: 0.0,
            floor_delta_db: -6.5,
            pattern_db: [0.0; 72],
            rdf_norm: [0.0; 72],
            el_pattern_db: [0.0; 19],
            el_rdf_norm: [0.0; 19],
            nodes: make_sim_nodes(4),
            spec_raw: Vec::new(),
            spec_out: vec![-50.0; 16],
            waterfall: VecDeque::new(),
            cat: CatReading::default(),
            beacon_status: "Off".into(),
            autocal_active: false,
            autocal_status: "Auto-Cal: Idle".into(),
            tx_beam_active: false,
            tx_beam_status: crate::tx_beam::TxBeamStatus::default(),
        }))
    }

    #[test]
    fn encodes_standard_tci_audio_and_iq_binary_headers() {
        let pkt = encode_tci_audio_packet(0, 48_000, &[0.25, -0.5]);
        assert_eq!(pkt.len(), 64 + 4 * 4);
        assert_eq!(u32::from_le_bytes(pkt[0..4].try_into().unwrap()), 0); // receiver
        assert_eq!(u32::from_le_bytes(pkt[4..8].try_into().unwrap()), 48_000); // sample_rate
        assert_eq!(u32::from_le_bytes(pkt[8..12].try_into().unwrap()), TCI_FMT_FLOAT32);
        assert_eq!(u32::from_le_bytes(pkt[20..24].try_into().unwrap()), 4); // stereo float count
        assert_eq!(u32::from_le_bytes(pkt[24..28].try_into().unwrap()), TCI_STREAM_RX_AUDIO);
        assert_eq!(u32::from_le_bytes(pkt[28..32].try_into().unwrap()), 2); // stereo channels
        assert_eq!(f32::from_le_bytes(pkt[64..68].try_into().unwrap()), 0.25);
        assert_eq!(f32::from_le_bytes(pkt[68..72].try_into().unwrap()), 0.25);

        let iq = encode_tci_iq_packet(0, 1000, &[0.1, -0.2, 0.3, -0.4]);
        assert_eq!(iq.len(), 64 + 4 * 4);
        assert_eq!(u32::from_le_bytes(iq[24..28].try_into().unwrap()), TCI_STREAM_IQ);
    }

    #[test]
    fn tci_websocket_handshake_commands_and_audio_stream_work_end_to_end() {
        let snap = test_snapshot();
        let (wtx, wrx) = mpsc::channel();
        // Bind ephemeral port by using a pre-bound TcpListener port? Use hub on ephemeral port via helper:
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let hub = TciHub::new(port);
        let bound = spawn_tci_server(hub.clone(), wtx, snap.clone()).expect("TCI server binds");
        thread::sleep(Duration::from_millis(40));

        let url = format!("ws://127.0.0.1:{bound}");
        let (mut ws, _) = tungstenite::connect(url).expect("TCI client connects");
        if let tungstenite::stream::MaybeTlsStream::Plain(ref s) = ws.get_ref() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        }

        // Read initial handshake until `ready;`
        let mut saw_protocol = false;
        let mut saw_vfo = false;
        let mut saw_ready = false;
        for _ in 0..40 {
            if let Ok(Message::Text(t)) = ws.read() {
                if t.starts_with("protocol:HiramPhasedArray") {
                    saw_protocol = true;
                }
                if t == "vfo:0,0,14074000;" {
                    saw_vfo = true;
                }
                if t == "ready;" {
                    saw_ready = true;
                    break;
                }
            }
        }
        assert!(saw_protocol && saw_vfo && saw_ready, "incomplete TCI handshake");

        // Send frequency tune, SNR-maximizing MRC mode, steering, calibration, and start audio
        ws.send(Message::Text(
            "vfo:0,0,7074000;hiram_mode:snr;hiram_steer:135,20;hiram_cal:start;audio_start:0;".into(),
        ))
        .unwrap();

        let mut got_vfo = false;
        let mut got_mode = false;
        let mut got_steer = false;
        let mut got_cal = false;
        let mut got_audio_ack = false;
        for _ in 0..20 {
            if let Ok(Message::Text(t)) = ws.read() {
                if t == "vfo:0,0,7074000;" { got_vfo = true; }
                if t == "hiram_mode:mrc_cursor;" { got_mode = true; }
                if t == "hiram_steer:135.0,20.0;" { got_steer = true; }
                if t.starts_with("hiram_cal:active,") { got_cal = true; }
                if t == "audio_start:0;" { got_audio_ack = true; }
                if got_vfo && got_mode && got_steer && got_cal && got_audio_ack {
                    break;
                }
            }
        }
        assert!(got_vfo && got_mode && got_steer && got_cal && got_audio_ack);

        // Verify worker channel received the exact corresponding WorkerCmds
        let mut cmds = Vec::new();
        while let Ok(c) = wrx.try_recv() {
            cmds.push(c);
        }
        assert!(cmds.iter().any(|c| matches!(c, WorkerCmd::Tune(7_074_000))));
        assert!(cmds.iter().any(|c| matches!(c, WorkerCmd::SetMode(CombineMode::Mrc))));
        assert!(cmds.iter().any(|c| matches!(c, WorkerCmd::StartAutoCal)));

        // Push 1024 audio samples and verify binary TCI RX_AUDIO_STREAM frame arrives
        hub.push_audio(&vec![0.125f32; TCI_AUDIO_FRAMES], 48_000);
        let mut saw_audio_bin = false;
        for _ in 0..10 {
            if let Ok(Message::Binary(b)) = ws.read() {
                if b.len() == 64 + TCI_AUDIO_FRAMES * 2 * 4
                    && u32::from_le_bytes(b[24..28].try_into().unwrap()) == TCI_STREAM_RX_AUDIO
                {
                    saw_audio_bin = true;
                    break;
                }
            }
        }
        assert!(saw_audio_bin, "expected binary TCI audio frame after audio_start:0;");
        let _ = ws.close(None);
    }
}
