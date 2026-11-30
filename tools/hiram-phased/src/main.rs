//! Hiram Phased RX — Cross-Platform Native Rust Desktop App (`eframe` / `egui` + `cpal` + CAT).
//!
//! Features:
//! - Multi-radio Hiram RT-950 Pro `PHASED_IQ` (`0x67`) over USB serial, TCP bridge, or built-in Simulator
//! - Inline 16-bit per-packet node telemetry (`PNT 3D/sats`, `AGC FIX`, `CLIP!` overload alert, `TX`, `BATT`)
//! - Main transceiver VFO CAT tracking via Hamlib (`rigctld`), Direct Serial (`TS-480/Elecraft`), or TCI
//! - Stereo Radio + Phased-Array Audio Mixer (`L: Rig | R: Array`, `L: Array | R: Rig`, `Mix`, `Array`, `Rig`)

mod audio;
mod cat;
mod dsp;
mod link;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use audio::{AudioEngine, AudioRouting};
use cat::{CatBackendKind, CatConfig, CatReading, CatTracker};
use clap::Parser;
use dsp::{power_spectrum_db, CombineMode, PhasedDsp, C64};
use eframe::egui;
use ferrite_core::phased::{FLAG_AGC_FIXED, FLAG_CLIPPED, FLAG_GPS_STAT, FLAG_TX_BLANK};
use link::HiramNodeLink;

#[derive(Parser, Debug)]
#[command(name = "hiram-phased", about = "Cross-platform Hiram Phased-Array HF Receiver")]
struct Cli {
    /// Serial or tcp:host:port targets for Hiram RT-950 Pro nodes (empty = Simulator)
    #[arg(long, num_args = 0..)]
    ports: Vec<String>,
    /// Initial HF frequency in Hz
    #[arg(long, default_value_t = 1_825_000)]
    freq: u32,
    /// DDC center frequency in Hz
    #[arg(long, default_value_t = 1200)]
    center: u16,
    /// I/Q sample rate (250, 500, or 1000 sps)
    #[arg(long, default_value_t = 1000)]
    rate: u16,
}

#[derive(Clone, Debug, Default)]
struct NodeTelemetry {
    port: String,
    connected: bool,
    packets: u64,
    drops: u64,
    rms: f32,
    pnt_fix: u8,
    pnt_sats: u8,
    agc_fixed: bool,
    clipped: bool,
    clip_count: u64,
    tx_blank: bool,
    gps_stat: bool,
    batt_pct: u8,
}

impl NodeTelemetry {
    fn pnt_label(&self) -> &'static str {
        match self.pnt_fix {
            3 => "3D",
            2 => "2D",
            1 => "SRCH",
            _ => "OFF",
        }
    }
}

#[derive(Clone)]
struct SharedSnapshot {
    sim: bool,
    freq_hz: u32,
    rate_hz: u16,
    center_hz: u16,
    mode: CombineMode,
    manual_phase_deg: f64,
    manual_gain_db: f64,
    steer_az_deg: f64,
    spacing_m: f64,
    cw_offset_hz: f64,
    cw_pitch_hz: f64,
    ref_track: bool,
    ref_offset_hz: f64,
    ref_locked: bool,
    ref_snr_db: f64,
    nodes: Vec<NodeTelemetry>,
    spec_raw: Vec<f32>,
    spec_out: Vec<f32>,
    waterfall: VecDeque<Vec<f32>>,
    cat: CatReading,
    status_msg: String,
}

enum WorkerCmd {
    Connect { ports: Vec<String>, sim: bool },
    Tune(u32),
    SetRate(u16),
    SetMode(CombineMode),
    SetManual { phase_deg: f64, gain_db: f64 },
    SetSteer { az_deg: f64, spacing_m: f64 },
    SetCw { offset_hz: f64, pitch_hz: f64 },
    SetRef { track: bool, offset_hz: f64 },
    SetCat(CatConfig),
}

fn spawn_worker(
    cli: &Cli,
    shared: Arc<Mutex<SharedSnapshot>>,
    mixer: Arc<audio::MixerShared>,
) -> std::sync::mpsc::Sender<WorkerCmd> {
    let (tx, rx) = std::sync::mpsc::channel::<WorkerCmd>();
    let init_ports = cli.ports.clone();
    let init_freq = cli.freq;
    let init_center = cli.center;
    let init_rate = cli.rate;

    thread::spawn(move || {
        let mut dsp = PhasedDsp::new();
        dsp.freq_hz = init_freq as f64;
        let mut sim = init_ports.is_empty();
        let center_hz = init_center;
        let mut rate_hz = init_rate;
        let mut freq_hz = init_freq;
        let mut nodes: Vec<HiramNodeLink> = Vec::new();
        let mut prev_seq: Vec<Option<u16>> = Vec::new();
        let mut bufs: Vec<Vec<C64>> = vec![Vec::new(), Vec::new()];
        let mut hist_raw: VecDeque<C64> = VecDeque::with_capacity(512);
        let mut hist_out: VecDeque<C64> = VecDeque::with_capacity(512);
        let mut cat_cfg = CatConfig::default();
        let mut cat = CatTracker::new(cat_cfg.clone());
        let mut last_cat_poll = Instant::now() - Duration::from_secs(1);
        let mut last_cat_freq: Option<u64> = None;
        let mut last_status_push = Instant::now();

        let connect_live = |ports: &[String],
                            freq_hz: u32,
                            center_hz: u16,
                            rate_hz: u16,
                            nodes: &mut Vec<HiramNodeLink>,
                            prev_seq: &mut Vec<Option<u16>>,
                            bufs: &mut Vec<Vec<C64>>,
                            shared: &Arc<Mutex<SharedSnapshot>>| {
            for n in nodes.iter_mut() {
                n.stop_stream();
            }
            nodes.clear();
            prev_seq.clear();
            bufs.clear();
            let mut tels = Vec::new();
            let mut errs = Vec::new();
            for p in ports {
                match HiramNodeLink::connect(p) {
                    Ok(mut nl) => {
                        let _ = nl.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                        nodes.push(nl);
                        prev_seq.push(None);
                        bufs.push(Vec::new());
                        tels.push(NodeTelemetry {
                            port: p.clone(),
                            connected: true,
                            ..Default::default()
                        });
                    }
                    Err(e) => {
                        errs.push(e);
                        tels.push(NodeTelemetry {
                            port: p.clone(),
                            connected: false,
                            ..Default::default()
                        });
                    }
                }
            }
            if let Ok(mut st) = shared.lock() {
                st.nodes = tels;
                st.status_msg = if errs.is_empty() {
                    format!("Connected {} live node(s)", nodes.len())
                } else {
                    errs.join(" | ")
                };
            }
        };

        if !sim {
            connect_live(
                &init_ports,
                freq_hz,
                center_hz,
                rate_hz,
                &mut nodes,
                &mut prev_seq,
                &mut bufs,
                &shared,
            );
        }

        loop {
            // 1. Drain GUI commands
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    WorkerCmd::Connect { ports, sim: want_sim } => {
                        sim = want_sim || ports.is_empty();
                        if sim {
                            for n in nodes.iter_mut() {
                                n.stop_stream();
                            }
                            nodes.clear();
                            if let Ok(mut st) = shared.lock() {
                                st.sim = true;
                                st.nodes = vec![
                                    NodeTelemetry {
                                        port: "SIM-R1".into(),
                                        connected: true,
                                        pnt_fix: 3,
                                        pnt_sats: 11,
                                        agc_fixed: true,
                                        gps_stat: true,
                                        batt_pct: 96,
                                        ..Default::default()
                                    },
                                    NodeTelemetry {
                                        port: "SIM-R2".into(),
                                        connected: true,
                                        pnt_fix: 3,
                                        pnt_sats: 10,
                                        agc_fixed: true,
                                        gps_stat: true,
                                        batt_pct: 91,
                                        ..Default::default()
                                    },
                                ];
                                st.status_msg = "Simulator active (160m CW + QRM)".into();
                            }
                        } else {
                            if let Ok(mut st) = shared.lock() {
                                st.sim = false;
                            }
                            connect_live(
                                &ports,
                                freq_hz,
                                center_hz,
                                rate_hz,
                                &mut nodes,
                                &mut prev_seq,
                                &mut bufs,
                                &shared,
                            );
                        }
                    }
                    WorkerCmd::Tune(f) => {
                        freq_hz = f;
                        dsp.freq_hz = f as f64;
                        for n in nodes.iter_mut() {
                            let _ = n.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                        }
                        for p in prev_seq.iter_mut() {
                            *p = None;
                        }
                        if let Ok(mut st) = shared.lock() {
                            st.freq_hz = freq_hz;
                        }
                    }
                    WorkerCmd::SetRate(r) => {
                        rate_hz = r;
                        for n in nodes.iter_mut() {
                            let _ = n.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                        }
                        for p in prev_seq.iter_mut() {
                            *p = None;
                        }
                        if let Ok(mut st) = shared.lock() {
                            st.rate_hz = rate_hz;
                        }
                    }
                    WorkerCmd::SetMode(m) => {
                        dsp.mode = m;
                        if let Ok(mut st) = shared.lock() {
                            st.mode = m;
                        }
                    }
                    WorkerCmd::SetManual { phase_deg, gain_db } => {
                        dsp.manual_phase_deg = phase_deg;
                        dsp.manual_gain_db = gain_db;
                    }
                    WorkerCmd::SetSteer { az_deg, spacing_m } => {
                        dsp.steer_az_deg = az_deg;
                        dsp.spacing_m = spacing_m;
                    }
                    WorkerCmd::SetCw { offset_hz, pitch_hz } => {
                        dsp.cw_offset_hz = offset_hz;
                        dsp.cw_pitch_hz = pitch_hz;
                    }
                    WorkerCmd::SetRef { track, offset_hz } => {
                        dsp.ref_track = track;
                        dsp.ref_offset_hz = offset_hz;
                    }
                    WorkerCmd::SetCat(cfg) => {
                        cat_cfg = cfg.clone();
                        cat.reconfigure(cfg);
                        last_cat_freq = None;
                    }
                }
            }

            // 2. Poll Main Transceiver CAT VFO (~4 Hz) and auto-QSY array nodes!
            if last_cat_poll.elapsed() >= Duration::from_millis(250) {
                last_cat_poll = Instant::now();
                let reading = cat.poll();
                mixer.tx_muted.store(
                    cat_cfg.mute_on_tx && reading.tx_active,
                    std::sync::atomic::Ordering::Relaxed,
                );
                if let Some(cf) = reading.freq_hz {
                    if (100_000..=30_000_000).contains(&cf) {
                        let moved = last_cat_freq
                            .map(|prev| prev.abs_diff(cf) >= 100)
                            .unwrap_or(true);
                        if moved {
                            last_cat_freq = Some(cf);
                            freq_hz = cf as u32;
                            dsp.freq_hz = cf as f64;
                            for n in nodes.iter_mut() {
                                let _ = n.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                            }
                            for p in prev_seq.iter_mut() {
                                *p = None;
                            }
                            if let Ok(mut st) = shared.lock() {
                                st.freq_hz = freq_hz;
                            }
                        }
                    }
                }
                if let Ok(mut st) = shared.lock() {
                    st.cat = reading;
                }
            }

            // 3. Acquire next baseband block (either Simulator or Live Hiram Nodes)
            let fs = rate_hz as f64;
            let blk_n = if rate_hz >= 1000 {
                64
            } else if rate_hz >= 500 {
                32
            } else {
                32
            };
            let out_rate = mixer.out_rate.load(std::sync::atomic::Ordering::Relaxed);

            let (x0, x1) = if sim {
                let t0 = Instant::now();
                let pair = dsp.gen_sim_block(blk_n, fs);
                if let Ok(mut st) = shared.lock() {
                    for n_st in st.nodes.iter_mut() {
                        n_st.packets += (blk_n / 32).max(1) as u64;
                        n_st.rms = 0.42;
                    }
                }
                let target = Duration::from_secs_f64(blk_n as f64 / fs);
                if let Some(rem) = target.checked_sub(t0.elapsed()) {
                    thread::sleep(rem);
                }
                pair
            } else if nodes.is_empty() {
                thread::sleep(Duration::from_millis(50));
                continue;
            } else {
                for (idx, nl) in nodes.iter_mut().enumerate() {
                    let (pkts, _gps) = nl.drain_packets();
                    for pkt in pkts {
                        for &(i_s, q_s) in &pkt.iq {
                            bufs[idx].push(C64::new(i_s as f64 / 127.0, q_s as f64 / 127.0));
                        }
                        if let Ok(mut st) = shared.lock() {
                            if let Some(nt) = st.nodes.get_mut(idx) {
                                nt.packets += 1;
                                if let Some(prev) = prev_seq[idx] {
                                    let d = pkt.seq.wrapping_sub(prev);
                                    if d > 1 {
                                        nt.drops += (d - 1) as u64;
                                    }
                                }
                                prev_seq[idx] = Some(pkt.seq);
                                nt.pnt_fix = (pkt.flags & 0x03) as u8;
                                nt.pnt_sats = ((pkt.flags >> 2) & 0x0F) as u8;
                                nt.agc_fixed = (pkt.flags & FLAG_AGC_FIXED) != 0;
                                nt.clipped = (pkt.flags & FLAG_CLIPPED) != 0;
                                if nt.clipped {
                                    nt.clip_count += 1;
                                }
                                nt.tx_blank = (pkt.flags & FLAG_TX_BLANK) != 0;
                                nt.gps_stat = (pkt.flags & FLAG_GPS_STAT) != 0;
                                nt.batt_pct = (((pkt.flags >> 12) & 0x0F) as u32 * 100 / 15) as u8;
                            }
                        }
                    }
                }
                // Push Ref-Beacon status heartbeat down to radios at ~1 Hz
                if last_status_push.elapsed() >= Duration::from_secs(1) {
                    last_status_push = Instant::now();
                    for nl in nodes.iter_mut() {
                        nl.push_status(
                            dsp.ref_locked,
                            dsp.ref_track && !dsp.ref_locked,
                            (dsp.cal_df_hz * 10.0) as i16,
                            dsp.cal_snr_db as u8,
                        );
                    }
                }
                if bufs.iter().any(|b| b.len() < blk_n) {
                    thread::sleep(Duration::from_millis(4));
                    continue;
                }
                let a: Vec<C64> = bufs[0].drain(..blk_n).collect();
                let b: Vec<C64> = if bufs.len() >= 2 {
                    bufs[1].drain(..blk_n).collect()
                } else {
                    a.clone()
                };
                for (idx, v) in [&a, &b].iter().enumerate() {
                    let rms = (v.iter().map(|c| c.norm2()).sum::<f64>() / v.len().max(1) as f64).sqrt() as f32;
                    if let Ok(mut st) = shared.lock() {
                        if let Some(nt) = st.nodes.get_mut(idx) {
                            nt.rms = rms;
                        }
                    }
                }
                (a, b)
            };

            // 4. Run phased combining + push demodulated audio to Stereo Mixer
            let (y, audio_samples) = dsp.process_block(&x0, &x1, fs, out_rate);
            mixer.push_array_samples(&audio_samples);

            for &s in &x0 {
                if hist_raw.len() >= 256 {
                    hist_raw.pop_front();
                }
                hist_raw.push_back(s);
            }
            for &s in &y {
                if hist_out.len() >= 256 {
                    hist_out.pop_front();
                }
                hist_out.push_back(s);
            }

            if hist_out.len() >= 128 {
                let raw_slice: Vec<C64> = hist_raw.iter().copied().collect();
                let out_slice: Vec<C64> = hist_out.iter().copied().collect();
                let spec_raw = power_spectrum_db(&raw_slice, 256);
                let spec_out = power_spectrum_db(&out_slice, 256);
                if let Ok(mut st) = shared.lock() {
                    st.spec_raw = spec_raw;
                    st.spec_out = spec_out.clone();
                    if st.waterfall.len() >= 120 {
                        st.waterfall.pop_back();
                    }
                    st.waterfall.push_front(spec_out);
                    st.ref_locked = dsp.ref_locked;
                    st.ref_snr_db = dsp.cal_snr_db;
                }
            }
            let _ = center_hz;
        }
    });
    tx
}

struct HiramPhasedApp {
    tx: std::sync::mpsc::Sender<WorkerCmd>,
    shared: Arc<Mutex<SharedSnapshot>>,
    audio: AudioEngine,
    // Editable UI state
    port_a: String,
    port_b: String,
    serial_ports: Vec<String>,
    input_devices: Vec<String>,
    output_devices: Vec<String>,
    selected_input: String,
    selected_output: String,
    cat_cfg: CatConfig,
    freq_input_khz: String,
    phase_deg: f64,
    gain_db: f64,
    steer_az_deg: f64,
    spacing_m: f64,
    cw_offset_hz: f64,
    cw_pitch_hz: f64,
    ref_track: bool,
    ref_offset_hz: f64,
}

impl HiramPhasedApp {
    fn new(
        cli: &Cli,
        tx: std::sync::mpsc::Sender<WorkerCmd>,
        shared: Arc<Mutex<SharedSnapshot>>,
        audio: AudioEngine,
    ) -> Self {
        let mut input_devices = vec!["(None)".to_string(), "(Default)".to_string()];
        input_devices.extend(audio::list_input_devices());
        let mut output_devices = vec!["(Default)".to_string()];
        output_devices.extend(audio::list_output_devices());
        Self {
            tx,
            shared,
            audio,
            port_a: cli.ports.first().cloned().unwrap_or_default(),
            port_b: cli.ports.get(1).cloned().unwrap_or_default(),
            serial_ports: link::list_serial_ports(),
            input_devices,
            output_devices,
            selected_input: "(None)".to_string(),
            selected_output: "(Default)".to_string(),
            cat_cfg: CatConfig::default(),
            freq_input_khz: format!("{:.1}", cli.freq as f64 / 1000.0),
            phase_deg: 0.0,
            gain_db: 0.0,
            steer_az_deg: 45.0,
            spacing_m: 40.0,
            cw_offset_hz: 0.0,
            cw_pitch_hz: 700.0,
            ref_track: false,
            ref_offset_hz: -250.0,
        }
    }
}

impl eframe::App for HiramPhasedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(50));
        let snap = self.shared.lock().unwrap().clone();

        // Top Bar: Branding, Frequency, Band Presets, CAT Status
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(egui::RichText::new("HIRAM PHASED RX").color(egui::Color32::from_rgb(56, 189, 248)).size(16.0));
                ui.separator();
                ui.label(
                    egui::RichText::new(format!("{:.6} MHz", snap.freq_hz as f64 / 1e6))
                        .monospace()
                        .strong()
                        .size(18.0)
                        .color(egui::Color32::WHITE),
                );
                for (lbl, hz) in [
                    ("630m", 474_200u32),
                    ("160m", 1_825_000),
                    ("80m", 3_525_000),
                    ("40m", 7_030_000),
                    ("20m", 14_030_000),
                    ("WWV", 10_000_000),
                ] {
                    if ui.small_button(lbl).clicked() {
                        let _ = self.tx.send(WorkerCmd::Tune(hz));
                        self.freq_input_khz = format!("{:.1}", hz as f64 / 1000.0);
                    }
                }
                ui.separator();
                let cat_col = if snap.cat.tx_active {
                    egui::Color32::from_rgb(245, 158, 11)
                } else if snap.cat.connected {
                    egui::Color32::from_rgb(16, 185, 129)
                } else {
                    egui::Color32::GRAY
                };
                ui.label(egui::RichText::new(&snap.cat.status).monospace().color(cat_col));
            });
        });

        // Left Panel: Nodes + CAT VFO Tracker + Stereo Audio Mixer
        egui::SidePanel::left("left_panel").min_width(310.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // 1. Hiram Phased Nodes
                ui.heading("1. Phased Array Nodes");
                ui.horizontal(|ui| {
                    if ui.button("Scan Serial").clicked() {
                        self.serial_ports = link::list_serial_ports();
                    }
                    if ui.button("Connect Live").clicked() {
                        let ports: Vec<String> = [self.port_a.trim(), self.port_b.trim()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect();
                        let _ = self.tx.send(WorkerCmd::Connect { ports, sim: false });
                    }
                    if ui.button("Simulator").clicked() {
                        let _ = self.tx.send(WorkerCmd::Connect { ports: vec![], sim: true });
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Node A:");
                    ui.text_edit_singleline(&mut self.port_a);
                });
                ui.horizontal(|ui| {
                    ui.label("Node B:");
                    ui.text_edit_singleline(&mut self.port_b);
                });
                if !self.serial_ports.is_empty() {
                    ui.small(format!("Detected: {}", self.serial_ports.join(", ")));
                }
                ui.horizontal(|ui| {
                    ui.label("Rate:");
                    for r in [250u16, 500, 1000] {
                        if ui.selectable_label(snap.rate_hz == r, format!("{r} sps")).clicked() {
                            let _ = self.tx.send(WorkerCmd::SetRate(r));
                        }
                    }
                });

                // Per-node live inline telemetry cards!
                for (i, n) in snap.nodes.iter().enumerate() {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(format!("R{} {}", i + 1, n.port));
                            let pnt_col = if n.pnt_fix >= 2 {
                                egui::Color32::from_rgb(16, 185, 129)
                            } else {
                                egui::Color32::from_rgb(245, 158, 11)
                            };
                            ui.colored_label(pnt_col, format!("PNT:{} ({})", n.pnt_label(), n.pnt_sats));
                            let agc_col = if n.agc_fixed {
                                egui::Color32::from_rgb(16, 185, 129)
                            } else {
                                egui::Color32::from_rgb(245, 158, 11)
                            };
                            ui.colored_label(agc_col, if n.agc_fixed { "AGC:FIX" } else { "AGC:AUTO" });
                            if n.clipped {
                                ui.colored_label(egui::Color32::RED, format!("CLIP! ({})", n.clip_count));
                            }
                            if n.tx_blank {
                                ui.colored_label(egui::Color32::from_rgb(245, 158, 11), "TX-BLK");
                            }
                        });
                        ui.small(format!(
                            "pkts: {} | drops: {} | rms: {:.2} | batt: {}%",
                            n.packets, n.drops, n.rms, n.batt_pct
                        ));
                    });
                }

                ui.separator();

                // 2. Main Transceiver CAT VFO Tracking
                ui.heading("2. Rig CAT VFO Tracking");
                let mut cat_changed = false;
                egui::ComboBox::from_label("CAT Interface")
                    .selected_text(self.cat_cfg.kind.label())
                    .show_ui(ui, |ui| {
                        for k in CatBackendKind::ALL {
                            if ui.selectable_value(&mut self.cat_cfg.kind, k, k.label()).changed() {
                                cat_changed = true;
                            }
                        }
                    });
                match self.cat_cfg.kind {
                    CatBackendKind::Off => {}
                    CatBackendKind::HamlibRigctld => {
                        ui.horizontal(|ui| {
                            ui.label("rigctld addr:");
                            ui.text_edit_singleline(&mut self.cat_cfg.addr);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Spawn model:");
                            ui.text_edit_singleline(&mut self.cat_cfg.rig_model);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Serial port:");
                            ui.text_edit_singleline(&mut self.cat_cfg.serial_port);
                        });
                    }
                    CatBackendKind::DirectSerialTs480 => {
                        ui.horizontal(|ui| {
                            ui.label("CAT Port:");
                            ui.text_edit_singleline(&mut self.cat_cfg.serial_port);
                        });
                        ui.horizontal(|ui| {
                            ui.label("Baud:");
                            ui.add(egui::DragValue::new(&mut self.cat_cfg.serial_baud).range(4800..=230400));
                        });
                    }
                    CatBackendKind::TciWebSocket => {
                        ui.horizontal(|ui| {
                            ui.label("TCI URL:");
                            ui.text_edit_singleline(&mut self.cat_cfg.addr);
                        });
                    }
                }
                ui.checkbox(&mut self.cat_cfg.mute_on_tx, "Auto-mute audio on CAT TX");
                if ui.button("Apply CAT Settings").clicked() || cat_changed {
                    let _ = self.tx.send(WorkerCmd::SetCat(self.cat_cfg.clone()));
                }

                ui.separator();

                // 3. Stereo Radio + Array Audio Mixer
                ui.heading("3. Stereo Audio Mixer");
                egui::ComboBox::from_label("Radio Audio Input")
                    .selected_text(&self.selected_input)
                    .show_ui(ui, |ui| {
                        for d in &self.input_devices {
                            ui.selectable_value(&mut self.selected_input, d.clone(), d);
                        }
                    });
                egui::ComboBox::from_label("Audio Output")
                    .selected_text(&self.selected_output)
                    .show_ui(ui, |ui| {
                        for d in &self.output_devices {
                            ui.selectable_value(&mut self.selected_output, d.clone(), d);
                        }
                    });
                ui.horizontal(|ui| {
                    if self.audio.is_running() {
                        if ui.button("Stop Audio").clicked() {
                            self.audio.stop();
                        }
                    } else if ui.button("Start Audio Mixer").clicked() {
                        if let Err(e) = self.audio.start(Some(&self.selected_input), Some(&self.selected_output)) {
                            self.audio.status = e;
                        }
                    }
                    let mut muted = self.audio.shared.muted.load(std::sync::atomic::Ordering::Relaxed);
                    if ui.checkbox(&mut muted, "Mute").changed() {
                        self.audio.shared.muted.store(muted, std::sync::atomic::Ordering::Relaxed);
                    }
                });
                ui.small(&self.audio.status);

                // 5 instant ear-routing modes
                let cur_route = self.audio.shared.routing();
                for r in AudioRouting::ALL {
                    if ui.selectable_label(cur_route == r, r.label()).clicked() {
                        self.audio.shared.set_routing(r);
                    }
                }

                let mut g_rig = self.audio.shared.rig_gain();
                if ui.add(egui::Slider::new(&mut g_rig, 0.0..=2.5).text("Main Rig Gain")).changed() {
                    self.audio.shared.set_rig_gain(g_rig);
                }
                let mut g_arr = self.audio.shared.array_gain();
                if ui.add(egui::Slider::new(&mut g_arr, 0.0..=2.5).text("Phased Array Gain")).changed() {
                    self.audio.shared.set_array_gain(g_arr);
                }
                let (pl, pr) = self.audio.shared.peaks();
                ui.horizontal(|ui| {
                    ui.label("L:");
                    ui.add(egui::ProgressBar::new(pl.clamp(0.0, 1.0)).desired_width(105.0));
                    ui.label("R:");
                    ui.add(egui::ProgressBar::new(pr.clamp(0.0, 1.0)).desired_width(105.0));
                });
            });
        });

        // Central Panel: Combining Controls + Live Spectrum + Waterfall
        egui::CentralPanel::default().show(ctx, |ui| {
            // Combining mode bar
            ui.horizontal_wrapped(|ui| {
                ui.strong("Combining:");
                for m in CombineMode::ALL {
                    if ui.selectable_label(snap.mode == m, m.label()).clicked() {
                        let _ = self.tx.send(WorkerCmd::SetMode(m));
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let mut m_chg = false;
                m_chg |= ui.add(egui::Slider::new(&mut self.phase_deg, -180.0..=180.0).text("Phase °")).changed();
                m_chg |= ui.add(egui::Slider::new(&mut self.gain_db, -12.0..=12.0).text("Gain dB")).changed();
                if m_chg {
                    let _ = self.tx.send(WorkerCmd::SetManual {
                        phase_deg: self.phase_deg,
                        gain_db: self.gain_db,
                    });
                }
                let mut s_chg = false;
                s_chg |= ui.add(egui::Slider::new(&mut self.steer_az_deg, 0.0..=360.0).text("Steer °")).changed();
                s_chg |= ui.add(egui::Slider::new(&mut self.spacing_m, 2.0..=120.0).text("Spacing m")).changed();
                if s_chg {
                    let _ = self.tx.send(WorkerCmd::SetSteer {
                        az_deg: self.steer_az_deg,
                        spacing_m: self.spacing_m,
                    });
                }
            });
            ui.horizontal_wrapped(|ui| {
                let mut r_chg = false;
                r_chg |= ui.checkbox(&mut self.ref_track, "Ref Beacon Lock").changed();
                r_chg |= ui.add(egui::Slider::new(&mut self.ref_offset_hz, -400.0..=400.0).text("Ref Hz")).changed();
                if r_chg {
                    let _ = self.tx.send(WorkerCmd::SetRef {
                        track: self.ref_track,
                        offset_hz: self.ref_offset_hz,
                    });
                }
                if self.ref_track {
                    let col = if snap.ref_locked {
                        egui::Color32::from_rgb(16, 185, 129)
                    } else {
                        egui::Color32::from_rgb(245, 158, 11)
                    };
                    ui.colored_label(
                        col,
                        if snap.ref_locked {
                            format!("REF LOCK ({:.1} dB)", snap.ref_snr_db)
                        } else {
                            "REF SEARCH...".into()
                        },
                    );
                }
                let mut cw_chg = false;
                cw_chg |= ui.add(egui::Slider::new(&mut self.cw_offset_hz, -400.0..=400.0).text("CW Offset Hz")).changed();
                cw_chg |= ui.add(egui::Slider::new(&mut self.cw_pitch_hz, 400.0..=900.0).text("Pitch Hz")).changed();
                if cw_chg {
                    let _ = self.tx.send(WorkerCmd::SetCw {
                        offset_hz: self.cw_offset_hz,
                        pitch_hz: self.cw_pitch_hz,
                    });
                }
            });

            ui.separator();

            // Dual-trace Spectrum plot (Radio A = dim gray, Combined Array = vivid cyan)
            let avail = ui.available_size();
            let spec_h = (avail.y * 0.42).max(160.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(avail.x, spec_h), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(8, 12, 20));
            painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 42, 64)), egui::StrokeKind::Inside);

            let draw_trace = |bins: &[f32], color: egui::Color32, width: f32| {
                if bins.len() < 2 {
                    return;
                }
                let pts: Vec<egui::Pos2> = bins
                    .iter()
                    .enumerate()
                    .map(|(i, &db)| {
                        let x = rect.left() + (i as f32 / (bins.len() - 1) as f32) * rect.width();
                        let norm = ((db + 90.0) / 80.0).clamp(0.0, 1.0);
                        let y = rect.bottom() - norm * rect.height();
                        egui::pos2(x, y)
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, egui::Stroke::new(width, color)));
            };
            draw_trace(&snap.spec_raw, egui::Color32::from_rgb(100, 116, 139), 1.2);
            draw_trace(&snap.spec_out, egui::Color32::from_rgb(56, 189, 248), 2.0);

            ui.add_space(6.0);

            // Scrolling Waterfall
            let wf_h = ui.available_height().max(120.0);
            let (wf_rect, _) = ui.allocate_exact_size(egui::vec2(avail.x, wf_h), egui::Sense::hover());
            let wf_p = ui.painter_at(wf_rect);
            wf_p.rect_filled(wf_rect, 6.0, egui::Color32::from_rgb(6, 9, 16));
            let rows = snap.waterfall.len().min(90);
            if rows > 0 {
                let row_h = (wf_rect.height() / rows as f32).max(1.5);
                for (r_idx, row) in snap.waterfall.iter().take(rows).enumerate() {
                    let y0 = wf_rect.top() + r_idx as f32 * row_h;
                    let step = (row.len() / 128).max(1);
                    let cols = row.len() / step;
                    let col_w = wf_rect.width() / cols.max(1) as f32;
                    for c in 0..cols {
                        let db = row[c * step];
                        let t = ((db + 85.0) / 65.0).clamp(0.0, 1.0);
                        let color = egui::Color32::from_rgb(
                            (t * t * 240.0) as u8,
                            (t * 210.0) as u8,
                            ((0.15 + t * 0.85) * 255.0) as u8,
                        );
                        let x0 = wf_rect.left() + c as f32 * col_w;
                        wf_p.rect_filled(
                            egui::Rect::from_min_size(egui::pos2(x0, y0), egui::vec2(col_w + 0.5, row_h + 0.5)),
                            0.0,
                            color,
                        );
                    }
                }
            }
        });
    }
}

fn main() -> eframe::Result<()> {
    let cli = Cli::parse();
    let shared = Arc::new(Mutex::new(SharedSnapshot {
        sim: cli.ports.is_empty(),
        freq_hz: cli.freq,
        rate_hz: cli.rate,
        center_hz: cli.center,
        mode: CombineMode::Manual,
        manual_phase_deg: 0.0,
        manual_gain_db: 0.0,
        steer_az_deg: 45.0,
        spacing_m: 40.0,
        cw_offset_hz: 0.0,
        cw_pitch_hz: 700.0,
        ref_track: false,
        ref_offset_hz: -250.0,
        ref_locked: false,
        ref_snr_db: 0.0,
        nodes: vec![
            NodeTelemetry {
                port: "SIM-R1".into(),
                connected: true,
                pnt_fix: 3,
                pnt_sats: 11,
                agc_fixed: true,
                gps_stat: true,
                batt_pct: 96,
                ..Default::default()
            },
            NodeTelemetry {
                port: "SIM-R2".into(),
                connected: true,
                pnt_fix: 3,
                pnt_sats: 10,
                agc_fixed: true,
                gps_stat: true,
                batt_pct: 91,
                ..Default::default()
            },
        ],
        spec_raw: Vec::new(),
        spec_out: Vec::new(),
        waterfall: VecDeque::new(),
        cat: CatReading::default(),
        status_msg: "Ready".into(),
    }));

    let audio = AudioEngine::new();
    let tx = spawn_worker(&cli, shared.clone(), audio.shared.clone());

    let native_opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Hiram Phased RX — Multi-Radio HF Array & Stereo Mixer")
            .with_inner_size([1180.0, 760.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Hiram Phased RX",
        native_opts,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(HiramPhasedApp::new(&cli, tx, shared, audio)))
        }),
    )
}
