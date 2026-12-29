//! Hiram Phased RX — Cross-Platform Native Rust Desktop App (`eframe` / `egui` + `cpal` + CAT).
//!
//! General N-element (`2..=8`) RF-instrument console:
//! - Left: Phased Nodes (`R1..R4+` or `Sim 2 / Sim 3 / Sim 4`) + inline `PNT / AGC / CLIP! / BATT`, CAT VFO Tracking, Stereo Audio Mixer
//! - Center: Panafall Floor/Range/Auto-Fit + Floor Δ dB, click-to-tune Dual-Trace Spectrum, Scrolling Waterfall
//! - Right: Interactive 360° Polar Pattern & Capon RDF Radar, Unambiguous Signal Azimuth (3+ radios), Operating Modes, 2D Array Map

mod audio;
mod autocal;
mod beacon;
mod cat;
mod dsp;
mod link;
mod tci_server;
mod tx_beam;
mod walk;

use std::collections::VecDeque;
use std::f32::consts::PI as PI32;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use audio::{AudioEngine, AudioRouting};
use beacon::{BeaconConfig, BeaconController, BeaconKind};
use cat::{CatBackendKind, CatConfig, CatReading, CatTracker};
use clap::Parser;
use dsp::{power_spectrum_db, ArrayLayout, CombineMode, MrcTarget, PhasedDsp, PolarMode, SignalAzimuth, C64};
use eframe::egui;
use ferrite_core::phased::{FLAG_AGC_FIXED, FLAG_CLIPPED, FLAG_GPS_STAT, FLAG_TX_BLANK};
use link::HiramNodeLink;

#[derive(Parser, Debug)]
#[command(name = "hiram-phased", about = "Cross-platform Hiram N-Element Phased-Array HF Receiver")]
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
    /// Number of simulated radios when no --ports are given (2, 3, or 4)
    #[arg(long, default_value_t = 4)]
    sim_radios: usize,
    /// Auto-discover connected Hiram RT-950 Pro nodes over USB on startup
    #[arg(long, default_value_t = false)]
    auto: bool,
    /// HTTP port for the mobile `/walk` range-test logger page (iPhone/Android GPS + CSV)
    #[arg(long, default_value_t = 8775)]
    walk_port: u16,
    /// HackRF One crystal error in ppm (e.g. `-13.4` if HackRF runs 13.4 ppm slow on VHF/UHF)
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    hackrf_ppm: f32,
    /// Auto-enable HackRF One Reference Beacon on startup
    #[arg(long, default_value_t = false)]
    beacon_hackrf: bool,
    /// Initial HackRF Reference Beacon TX VGA gain in dB (0..=47)
    #[arg(long, default_value_t = 14)]
    hackrf_vga: u8,
    /// Auto-enable Reference Beacon phase-lock tracking on startup
    #[arg(long, default_value_t = false)]
    ref_track: bool,
    /// Initial element spacing in meters (e.g. `0.9` for 2m half-wave)
    #[arg(long, default_value_t = 40.0)]
    spacing: f64,
    /// Print 1-Hz reference lock diagnostics to stderr
    #[arg(long, default_value_t = false)]
    debug_ref: bool,
    /// TCI 1.9 WebSocket server port exposing the whole phased array as one virtual SDR (0 = disabled)
    #[arg(long, default_value_t = 50001)]
    tci_port: u16,
    /// Run headless (no GUI window; ideal for running as a dedicated TCI Phased Array Server)
    #[arg(long, default_value_t = false)]
    headless: bool,
}

#[derive(Clone, Debug, Default)]
struct NodeTelemetry {
    port: String,
    radio_id: Option<String>,
    fw_build: Option<String>,
    packets: u64,
    drops: u64,
    rms: f32,
    pnt_fix: u8,
    pnt_sats: u8,
    hdop_x10: u16,
    gps_alt_m: Option<f64>,
    z_m: f64,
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

fn make_sim_nodes(n: usize) -> Vec<NodeTelemetry> {
    (0..n)
        .map(|k| NodeTelemetry {
            port: format!("SIM-R{}", k + 1),
            pnt_fix: 3,
            pnt_sats: (11 - (k as u8 % 3)),
            agc_fixed: true,
            gps_stat: true,
            batt_pct: 96u8.saturating_sub(k as u8 * 4),
            ..Default::default()
        })
        .collect()
}

#[derive(Clone)]
struct SharedSnapshot {
    n_ant: usize,
    noise_sense: Vec<bool>,
    freq_hz: u32,
    rate_hz: u16,
    mode: CombineMode,
    polar_mode: PolarMode,
    mrc_target: MrcTarget,
    layout: ArrayLayout,
    mode_3d: bool,
    steer_az_deg: f64,
    steer_el_deg: f64,
    null_az_deg: f64,
    null_el_deg: f64,
    spacing_m: f64,
    effective_spacing_m: f64,
    effective_dz_m: f64,
    gps_ready: bool,
    gps_epochs: u32,
    elements_xyz: Vec<(f64, f64, f64)>,
    z_override_m: Vec<Option<f64>>,
    beacon_xyz: Option<(f64, f64, f64)>,
    static_cal_active: bool,
    sig_az: Option<SignalAzimuth>,
    ref_locked: bool,
    ref_snr_db: f64,
    floor_delta_db: f32,
    pattern_db: [f32; 72],
    rdf_norm: [f32; 72],
    el_pattern_db: [f32; 19],
    el_rdf_norm: [f32; 19],
    nodes: Vec<NodeTelemetry>,
    spec_raw: Vec<f32>,
    spec_out: Vec<f32>,
    waterfall: VecDeque<Vec<f32>>,
    cat: CatReading,
    beacon_status: String,
    autocal_active: bool,
    autocal_status: String,
    tx_beam_active: bool,
    tx_beam_status: tx_beam::TxBeamStatus,
}

enum WorkerCmd {
    ConnectLive(Vec<String>),
    SetSim(usize),
    Tune(u32),
    SetRate(u16),
    SetMode(CombineMode),
    SetPolarMode(PolarMode),
    SetMrcTarget(MrcTarget),
    SetLayout(ArrayLayout),
    SetMode3d(bool),
    SetManual { phase_deg: f64, gain_db: f64 },
    SetAzimuth { steer_az_deg: f64, null_az_deg: f64, spacing_m: f64 },
    SetElevation { steer_el_deg: f64, null_el_deg: f64 },
    SetNodeZ { idx: usize, z_m: Option<f64> },
    SetCw { offset_hz: f64, pitch_hz: f64 },
    SetRef { track: bool, offset_hz: f64 },
    SetCat(CatConfig),
    SetBeacon(BeaconConfig),
    SetBeaconPos { xyz: Option<(f64, f64, f64)>, lat_lon_alt: Option<(f64, f64, Option<f64>)> },
    CalibrateXYZ(f64, f64, f64),
    ClearBearingCal,
    SetNoiseSense { idx: usize, on: bool },
    ResetGps,
    StartAutoCal,
    CancelAutoCal,
    HfPreAlign,
    SetTxBeam(tx_beam::TxBeamConfig),
}

type Enu3dResult = (Vec<(f64, f64, f64)>, u32, (f64, f64), Option<f64>);

struct GpsSurvey {
    wsum_lat: Vec<f64>,
    wsum_lon: Vec<f64>,
    w_xy: Vec<f64>,
    wsum_alt: Vec<f64>,
    w_z: Vec<f64>,
    cnt: Vec<u32>,
    center_ll: Option<(f64, f64)>,
    base_alt_m: Option<f64>,
}

impl GpsSurvey {
    fn new(n: usize) -> Self {
        Self {
            wsum_lat: vec![0.0; n],
            wsum_lon: vec![0.0; n],
            w_xy: vec![0.0; n],
            wsum_alt: vec![0.0; n],
            w_z: vec![0.0; n],
            cnt: vec![0; n],
            center_ll: None,
            base_alt_m: None,
        }
    }

    fn record_xy(&mut self, idx: usize, lat_deg: f64, lon_deg: f64, hdop_x10: u16) {
        if idx >= self.cnt.len() {
            return;
        }
        let hdop = if hdop_x10 == 0 { 1.0 } else { (hdop_x10 as f64 * 0.1).clamp(0.8, 10.0) };
        let w = 1.0 / (hdop * hdop);
        self.wsum_lat[idx] += lat_deg * w;
        self.wsum_lon[idx] += lon_deg * w;
        self.w_xy[idx] += w;
        self.cnt[idx] += 1;
    }

    fn record_z(&mut self, idx: usize, alt_m: f64, kind: u8, sats_used: u8, hdop_x10: u16) {
        if idx >= self.cnt.len() || kind != 3 {
            return;
        }
        if (sats_used != 0 && sats_used < 5) || (hdop_x10 != 0 && hdop_x10 > 35) {
            return;
        }
        let hdop = if hdop_x10 == 0 { 1.2 } else { (hdop_x10 as f64 * 0.1).clamp(0.8, 3.5) };
        let w = 1.0 / (hdop * hdop);
        self.wsum_alt[idx] += alt_m * w;
        self.w_z[idx] += w;
    }

    fn node_alt_m(&self, idx: usize) -> Option<f64> {
        let wz = self.w_z.get(idx).copied().unwrap_or(0.0);
        (wz > 0.0).then(|| self.wsum_alt[idx] / wz)
    }

    /// Compute 3D ENU coordinates `(east_m, north_m, up_m)` relative to array mean `(lat, lon)` and lowest surveyed altitude.
    fn compute_enu_3d(&self) -> Option<Enu3dResult> {
        let n = self.cnt.len();
        if n < 2 || self.w_xy.iter().any(|&w| w <= 0.0) {
            return None;
        }
        let lats: Vec<f64> = (0..n).map(|k| self.wsum_lat[k] / self.w_xy[k]).collect();
        let lons: Vec<f64> = (0..n).map(|k| self.wsum_lon[k] / self.w_xy[k]).collect();
        let mlat = lats.iter().sum::<f64>() / n as f64;
        let mlon = lons.iter().sum::<f64>() / n as f64;
        let m_per_lat = 111_132.0;
        let m_per_lon = 111_320.0 * mlat.to_radians().cos();

        let alts: Vec<Option<f64>> = (0..n).map(|k| self.node_alt_m(k)).collect();
        let min_alt = alts.iter().filter_map(|&a| a).reduce(f64::min);
        let xyz = (0..n)
            .map(|k| {
                let z = match (alts[k], min_alt) {
                    (Some(a), Some(base)) => a - base,
                    _ => 0.0,
                };
                ((lons[k] - mlon) * m_per_lon, (lats[k] - mlat) * m_per_lat, z)
            })
            .collect();
        let min_ep = self.cnt.iter().copied().min().unwrap_or(0);
        Some((xyz, min_ep, (mlat, mlon), min_alt))
    }
}

fn sync_geom_snapshot(st: &mut SharedSnapshot, dsp: &PhasedDsp) {
    st.elements_xyz = dsp.elements_xyz();
    st.z_override_m = dsp.z_override_m.clone();
    st.effective_spacing_m = dsp.effective_spacing_m();
    st.effective_dz_m = dsp.effective_dz_m();
    for (idx, nt) in st.nodes.iter_mut().enumerate() {
        if let Some(&(_, _, z)) = st.elements_xyz.get(idx) {
            nt.z_m = z;
        }
    }
}

fn spawn_worker(
    cli: &Cli,
    shared: Arc<Mutex<SharedSnapshot>>,
    mixer: Arc<audio::MixerShared>,
    walk_store: Arc<Mutex<walk::WalkStore>>,
    tci_hub: Arc<tci_server::TciHub>,
) -> std::sync::mpsc::Sender<WorkerCmd> {
    let (tx, rx) = std::sync::mpsc::channel::<WorkerCmd>();
    let init_ports = cli.ports.clone();
    let init_freq = cli.freq;
    let init_center = cli.center;
    let init_rate = cli.rate;
    let init_sim_n = cli.sim_radios.clamp(2, 4);
    let init_spacing = cli.spacing.clamp(0.1, 200.0);
    let init_ref_track = cli.ref_track;
    let debug_ref = cli.debug_ref;
    let init_beacon_cfg = cli.beacon_hackrf.then(|| BeaconConfig {
        kind: BeaconKind::HackRf,
        enabled: true,
        hackrf_vga_db: cli.hackrf_vga.min(47),
        hackrf_ppm_x10: (cli.hackrf_ppm * 10.0).round().clamp(-1000.0, 1000.0) as i16,
        ..BeaconConfig::default()
    });

    thread::spawn(move || {
        let mut sim = init_ports.is_empty();
        let init_n = if sim { init_sim_n } else { init_ports.len().clamp(1, 8) };
        let mut dsp = PhasedDsp::new(init_n);
        dsp.freq_hz = init_freq as f64;
        dsp.spacing_m = init_spacing;
        dsp.ref_track = init_ref_track;
        let center_hz = init_center;
        let mut rate_hz = init_rate;
        let mut freq_hz = init_freq;
        let mut nodes: Vec<HiramNodeLink> = Vec::new();
        let mut prev_seq: Vec<Option<u16>> = Vec::new();
        let mut bufs: Vec<Vec<C64>> = vec![Vec::new(); init_n];
        let mut hist_raw: VecDeque<C64> = VecDeque::with_capacity(512);
        let mut hist_out: VecDeque<C64> = VecDeque::with_capacity(512);
        let mut cat_cfg = CatConfig::default();
        let mut cat = CatTracker::new(cat_cfg.clone());
        let mut beacon = BeaconController::new();
        let mut autocal = autocal::RoundRobinCal::new();
        let mut autocal_tx_idx: Option<usize> = None;
        let mut tx_beam_ctrl = tx_beam::CoherentTxController::new(init_n.clamp(2, 7), 0.02);
        let mut tx_beam_mon: Option<tx_beam::HackRfTxMonitor> = None;
        let mut last_tx_beam_step = Instant::now();
        let mut tx_beam_sim_phi: Vec<f64> = vec![0.0; 8];
        let mut main_tx_active = false;
        let mut last_cat_poll = Instant::now() - Duration::from_secs(1);
        let mut last_cat_freq: Option<u64> = None;
        let mut last_status_push = Instant::now();
        let mut last_gps_poll = Instant::now() - Duration::from_secs(5);
        let mut gps = GpsSurvey::new(init_n);
        let mut beacon_lla: Option<(f64, f64, Option<f64>)> = None;

        let apply_beacon_lla = |dsp: &mut PhasedDsp, gps: &GpsSurvey, b: (f64, f64, Option<f64>)| {
            if let Some((mlat, mlon)) = gps.center_ll {
                let m_per_lat = 111_132.0;
                let m_per_lon = 111_320.0 * mlat.to_radians().cos();
                let bz = match (b.2, gps.base_alt_m) {
                    (Some(alt), Some(base)) => alt - base,
                    _ => 0.0,
                };
                dsp.beacon_xyz = Some(((b.1 - mlon) * m_per_lon, (b.0 - mlat) * m_per_lat, bz));
            }
        };

        let apply_survey_update = |gps: &mut GpsSurvey,
                                   dsp: &mut PhasedDsp,
                                   beacon_lla: Option<(f64, f64, Option<f64>)>,
                                   shared: &Arc<Mutex<SharedSnapshot>>| {
            if let Some((xyz, ep, center_ll, base_alt)) = gps.compute_enu_3d() {
                dsp.gps_xyz = Some(xyz);
                gps.center_ll = Some(center_ll);
                gps.base_alt_m = base_alt;
                if let Some(lla) = beacon_lla {
                    apply_beacon_lla(dsp, gps, lla);
                }
                if let Ok(mut st) = shared.lock() {
                    st.gps_ready = true;
                    st.gps_epochs = ep;
                    st.beacon_xyz = dsp.beacon_xyz;
                    for (k, nt) in st.nodes.iter_mut().enumerate() {
                        nt.gps_alt_m = gps.node_alt_m(k);
                    }
                    sync_geom_snapshot(&mut st, dsp);
                }
            }
        };

        let connect_live = |ports: &[String],
                            freq_hz: u32,
                            center_hz: u16,
                            rate_hz: u16,
                            dsp: &mut PhasedDsp,
                            nodes: &mut Vec<HiramNodeLink>,
                            prev_seq: &mut Vec<Option<u16>>,
                            bufs: &mut Vec<Vec<C64>>,
                            gps: &mut GpsSurvey,
                            shared: &Arc<Mutex<SharedSnapshot>>| {
            for n in nodes.iter_mut() {
                n.stop_stream();
            }
            nodes.clear();
            prev_seq.clear();
            bufs.clear();
            let mut tels = Vec::new();
            for p in ports {
                if let Ok(mut nl) = HiramNodeLink::connect(p) {
                    let radio_id = nl.radio_id.clone();
                    let fw_build = nl.fw_build.clone();
                    let _ = nl.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                    nodes.push(nl);
                    prev_seq.push(None);
                    bufs.push(Vec::new());
                    tels.push(NodeTelemetry {
                        port: p.clone(),
                        radio_id,
                        fw_build,
                        ..Default::default()
                    });
                } else {
                    tels.push(NodeTelemetry {
                        port: format!("{p} (err)"),
                        ..Default::default()
                    });
                }
            }
            let n = nodes.len().max(1);
            dsp.set_n_ant(n);
            *gps = GpsSurvey::new(n);
            if let Ok(mut st) = shared.lock() {
                st.n_ant = n;
                st.noise_sense = dsp.noise_sense.clone();
                st.layout = dsp.layout;
                st.nodes = tels;
                st.gps_ready = false;
                st.gps_epochs = 0;
                sync_geom_snapshot(&mut st, dsp);
            }
        };

        if !sim {
            connect_live(
                &init_ports,
                freq_hz,
                center_hz,
                rate_hz,
                &mut dsp,
                &mut nodes,
                &mut prev_seq,
                &mut bufs,
                &mut gps,
                &shared,
            );
        }
        if let Some(bcfg) = init_beacon_cfg {
            let b_hz = ((freq_hz as i64) + (center_hz as i64) + (dsp.ref_offset_hz.round() as i64)).max(100_000) as u64;
            beacon.reconfigure(bcfg, b_hz, false);
            dsp.ref_harmonic_div = beacon.active_harmonic_div(b_hz);
            if let Ok(mut st) = shared.lock() {
                st.beacon_status = beacon.status.clone();
            }
        }

        loop {
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    WorkerCmd::ConnectLive(ports) => {
                        if !ports.is_empty() {
                            sim = false;
                            connect_live(
                                &ports,
                                freq_hz,
                                center_hz,
                                rate_hz,
                                &mut dsp,
                                &mut nodes,
                                &mut prev_seq,
                                &mut bufs,
                                &mut gps,
                                &shared,
                            );
                        }
                    }
                    WorkerCmd::SetSim(n_sim) => {
                        sim = true;
                        let n = n_sim.clamp(2, 8);
                        for node in nodes.iter_mut() {
                            node.stop_stream();
                        }
                        nodes.clear();
                        dsp.set_n_ant(n);
                        gps = GpsSurvey::new(n);
                        last_gps_poll = Instant::now() - Duration::from_secs(5);
                        if let Ok(mut st) = shared.lock() {
                            st.n_ant = n;
                            st.noise_sense = dsp.noise_sense.clone();
                            st.layout = dsp.layout;
                            st.nodes = make_sim_nodes(n);
                            st.gps_ready = false;
                            st.gps_epochs = 0;
                            sync_geom_snapshot(&mut st, &dsp);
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
                    WorkerCmd::SetPolarMode(pm) => {
                        dsp.polar_mode = pm;
                        if let Ok(mut st) = shared.lock() {
                            st.polar_mode = pm;
                        }
                    }
                    WorkerCmd::SetMrcTarget(mt) => {
                        dsp.mrc_target = mt;
                        if let Ok(mut st) = shared.lock() {
                            st.mrc_target = mt;
                        }
                    }
                    WorkerCmd::SetLayout(lay) => {
                        dsp.layout = lay;
                        if let Ok(mut st) = shared.lock() {
                            st.layout = lay;
                            sync_geom_snapshot(&mut st, &dsp);
                        }
                    }
                    WorkerCmd::SetMode3d(on) => {
                        dsp.mode_3d = on;
                        if let Ok(mut st) = shared.lock() {
                            st.mode_3d = on;
                            sync_geom_snapshot(&mut st, &dsp);
                        }
                    }
                    WorkerCmd::SetManual { phase_deg, gain_db } => {
                        dsp.manual_phase_deg = phase_deg;
                        dsp.manual_gain_db = gain_db;
                    }
                    WorkerCmd::SetAzimuth { steer_az_deg, null_az_deg, spacing_m } => {
                        dsp.steer_az_deg = steer_az_deg;
                        dsp.null_az_deg = null_az_deg;
                        dsp.spacing_m = spacing_m;
                        if let Ok(mut st) = shared.lock() {
                            st.steer_az_deg = steer_az_deg;
                            st.null_az_deg = null_az_deg;
                            st.spacing_m = spacing_m;
                            sync_geom_snapshot(&mut st, &dsp);
                        }
                    }
                    WorkerCmd::SetElevation { steer_el_deg, null_el_deg } => {
                        dsp.steer_el_deg = steer_el_deg.clamp(0.0, 90.0);
                        dsp.null_el_deg = null_el_deg.clamp(0.0, 90.0);
                        if let Ok(mut st) = shared.lock() {
                            st.steer_el_deg = dsp.steer_el_deg;
                            st.null_el_deg = dsp.null_el_deg;
                        }
                    }
                    WorkerCmd::SetNodeZ { idx, z_m } => {
                        if idx < dsp.z_override_m.len() {
                            dsp.z_override_m[idx] = z_m;
                            if let Ok(mut st) = shared.lock() {
                                sync_geom_snapshot(&mut st, &dsp);
                            }
                        }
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
                    WorkerCmd::SetBeacon(bcfg) => {
                        let b_hz = ((freq_hz as i64) + (center_hz as i64) + (dsp.ref_offset_hz.round() as i64)).max(100_000) as u64;
                        beacon.reconfigure(bcfg, b_hz, main_tx_active);
                        dsp.ref_harmonic_div = beacon.active_harmonic_div(b_hz);
                        if let Ok(mut st) = shared.lock() {
                            st.beacon_status = beacon.status.clone();
                        }
                    }
                    WorkerCmd::SetBeaconPos { xyz, lat_lon_alt } => {
                        beacon_lla = lat_lon_alt;
                        if let Some(lla) = lat_lon_alt {
                            apply_beacon_lla(&mut dsp, &gps, lla);
                        } else {
                            dsp.beacon_xyz = xyz;
                        }
                        if let Ok(mut st) = shared.lock() {
                            st.beacon_xyz = dsp.beacon_xyz;
                        }
                    }
                    WorkerCmd::CalibrateXYZ(cx, cy, cz) => {
                        dsp.calibrate_known_xyz(cx, cy, cz);
                        if let Ok(mut st) = shared.lock() {
                            st.static_cal_active = dsp.has_static_cal();
                        }
                    }
                    WorkerCmd::ClearBearingCal => {
                        dsp.clear_static_cal();
                        if let Ok(mut st) = shared.lock() {
                            st.static_cal_active = false;
                        }
                    }
                    WorkerCmd::SetNoiseSense { idx, on } => {
                        dsp.set_noise_sense(idx, on);
                        if let Ok(mut st) = shared.lock() {
                            st.noise_sense = dsp.noise_sense.clone();
                            sync_geom_snapshot(&mut st, &dsp);
                        }
                    }
                    WorkerCmd::ResetGps => {
                        gps = GpsSurvey::new(dsp.n_ant);
                        dsp.gps_xyz = None;
                        if let Ok(mut st) = shared.lock() {
                            st.gps_ready = false;
                            st.gps_epochs = 0;
                            for nt in st.nodes.iter_mut() {
                                nt.gps_alt_m = None;
                                nt.hdop_x10 = 0;
                            }
                            sync_geom_snapshot(&mut st, &dsp);
                        }
                    }
                    WorkerCmd::StartAutoCal => {
                        let act = autocal.start(if sim { dsp.n_ant } else { nodes.len() }, freq_hz as f64);
                        if let autocal::RoundRobinAction::KeyNode { tx_idx } = act {
                            autocal_tx_idx = Some(tx_idx);
                            if !sim {
                                let cal_hz = (freq_hz as f64) + (center_hz as f64) + autocal::CAL_TONE_OFFSET_HZ;
                                let (pll_hz, m) = link::plan_subhz_pll_m(cal_hz, 64);
                                if let Some(n) = nodes.get_mut(tx_idx) {
                                    n.stop_stream();
                                    let _ = n.send_subhz_tx(pll_hz, m, 64, 0, true, true);
                                }
                            }
                        }
                        if let Ok(mut st) = shared.lock() {
                            st.autocal_active = autocal.active;
                            st.autocal_status = autocal.status.clone();
                        }
                    }
                    WorkerCmd::CancelAutoCal => {
                        let act = autocal.cancel();
                        if let autocal::RoundRobinAction::StepNode { prev_tx, .. } = act {
                            autocal_tx_idx = None;
                            if !sim {
                                if let Some(n) = nodes.get_mut(prev_tx) {
                                    let _ = n.send_subhz_tx(0, 0, 0, 0, false, true);
                                    let _ = n.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                                }
                            }
                        }
                        if let Ok(mut st) = shared.lock() {
                            st.autocal_active = false;
                            st.autocal_status = autocal.status.clone();
                        }
                    }
                    WorkerCmd::HfPreAlign => {
                        let cal_hz = freq_hz.saturating_add(center_hz as u32);
                        if (18_000_000..=30_000_000).contains(&cal_hz) {
                            if !sim {
                                for n in &mut nodes {
                                    let _ = n.send_hf_prealign(cal_hz);
                                }
                            }
                            if let Ok(mut st) = shared.lock() {
                                st.autocal_status = format!(
                                    "HF Pre-Align pulsed PA-off 26 MHz crystal @ {:.6} MHz (0 RF)",
                                    cal_hz as f64 / 1e6
                                );
                            }
                        }
                    }
                    WorkerCmd::SetTxBeam(tcfg) => {
                        let was_on = tx_beam_ctrl.cfg.enabled;
                        let n_tx = if sim { dsp.n_ant } else { nodes.len() }.clamp(2, 7);
                        if !was_on && tcfg.enabled {
                            tx_beam_ctrl.reset(n_tx);
                            tx_beam_sim_phi = (0..n_tx).map(|k| (k as f64) * 1.1 - 1.5).collect();
                            if !sim {
                                let ppm = (beacon.cfg_ppm_x10() as f64) * 0.1;
                                tx_beam_mon = tx_beam::HackRfTxMonitor::start(tcfg.freq_hz as u64, ppm).ok();
                            }
                        }
                        tx_beam_ctrl.cfg = tcfg.clone();
                        if was_on && !tcfg.enabled {
                            if let Some(mut m) = tx_beam_mon.take() {
                                m.stop();
                            }
                            if !sim {
                                for n in nodes.iter_mut() {
                                    let _ = n.send_subhz_tx(0, 0, 0, 0, false, true);
                                    let _ = n.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                                }
                            }
                        }
                        if let Ok(mut st) = shared.lock() {
                            st.tx_beam_active = tcfg.enabled;
                            st.tx_beam_status = tx_beam_ctrl.status.clone();
                        }
                    }
                }
            }

            // Poll Main Transceiver CAT VFO (~4 Hz) and auto-QSY all array nodes
            if last_cat_poll.elapsed() >= Duration::from_millis(250) {
                last_cat_poll = Instant::now();
                let reading = cat.poll();
                main_tx_active = reading.tx_active;
                mixer.tx_muted.store(
                    cat_cfg.mute_on_tx && reading.tx_active,
                    std::sync::atomic::Ordering::Relaxed,
                );
                if let Some(cf) = reading.freq_hz {
                    if (100_000..=520_000_000).contains(&cf) {
                        let moved = last_cat_freq.map(|prev| prev.abs_diff(cf) >= 100).unwrap_or(true);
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
                let b_hz = ((freq_hz as i64) + (center_hz as i64) + (dsp.ref_offset_hz.round() as i64)).max(100_000) as u64;
                beacon.sync(b_hz, main_tx_active);
                dsp.ref_harmonic_div = beacon.active_harmonic_div(b_hz);
                if let Ok(mut st) = shared.lock() {
                    st.beacon_status = beacon.status.clone();
                }
            }

            let fs = rate_hz as f64;
            let blk_n = if rate_hz >= 1000 { 64 } else { 32 };
            let out_rate = mixer.out_rate.load(std::sync::atomic::Ordering::Relaxed);

            let x_blk: Vec<Vec<C64>> = if sim {
                let t0 = Instant::now();
                if last_gps_poll.elapsed() >= Duration::from_secs(2) {
                    last_gps_poll = Instant::now();
                    // Simulated N-radio 3D GPS survey (odd nodes on 60' / 18.3m roof, even nodes on ground)
                    let base_lat = 41.79618f64;
                    let base_lon = -87.59527f64;
                    let base_alt_m = 180.0f64;
                    let m_per_lat = 111_132.0;
                    let m_per_lon = 111_320.0 * base_lat.to_radians().cos();
                    let nom_xy = dsp.elements_xy();
                    let rot = 14.0f64.to_radians();
                    let (sr, cr) = (rot.sin(), rot.cos());
                    for (k, &(nx, ny)) in nom_xy.iter().enumerate().take(dsp.n_ant.min(gps.cnt.len())) {
                        let rx = nx * cr - ny * sr;
                        let ry = nx * sr + ny * cr;
                        let alt = base_alt_m + if k % 2 == 1 { 18.3 } else { 0.0 };
                        gps.record_xy(k, base_lat + ry / m_per_lat, base_lon + rx / m_per_lon, 10);
                        gps.record_z(k, alt, 3, 10, 10);
                    }
                    apply_survey_update(&mut gps, &mut dsp, beacon_lla, &shared);
                }
                let blk = dsp.gen_sim_block(blk_n, fs);
                if let Ok(mut st) = shared.lock() {
                    for n_st in st.nodes.iter_mut() {
                        n_st.packets += (blk_n / 32).max(1) as u64;
                        n_st.rms = 0.44;
                    }
                }
                let target = Duration::from_secs_f64(blk_n as f64 / fs);
                if let Some(rem) = target.checked_sub(t0.elapsed()) {
                    thread::sleep(rem);
                }
                blk
            } else if nodes.is_empty() {
                thread::sleep(Duration::from_millis(50));
                continue;
            } else {
                if last_gps_poll.elapsed() >= Duration::from_secs(3) {
                    last_gps_poll = Instant::now();
                    for nl in nodes.iter_mut() {
                        nl.request_gps();
                    }
                }
                for (idx, nl) in nodes.iter_mut().enumerate() {
                    let (pkts, gps_fix) = nl.drain_packets();
                    if nl.radio_id.is_some() || nl.fw_build.is_some() {
                        if let Ok(mut st) = shared.lock() {
                            if let Some(nt) = st.nodes.get_mut(idx) {
                                if nt.radio_id.is_none() && nl.radio_id.is_some() {
                                    nt.radio_id = nl.radio_id.clone();
                                }
                                if nt.fw_build.is_none() && nl.fw_build.is_some() {
                                    nt.fw_build = nl.fw_build.clone();
                                }
                            }
                        }
                    }
                    if let Some(gf) = gps_fix {
                        if idx < gps.cnt.len() && matches!(gf.kind, 2..=4) {
                            gps.record_xy(idx, gf.lat_deg, gf.lon_deg, gf.hdop_x10);
                            if let Some(alt_m) = gf.alt_m {
                                gps.record_z(idx, alt_m, gf.kind, gf.sats_used, gf.hdop_x10);
                            }
                            if let Ok(mut st) = shared.lock() {
                                if let Some(nt) = st.nodes.get_mut(idx) {
                                    nt.hdop_x10 = gf.hdop_x10;
                                    nt.gps_alt_m = gps.node_alt_m(idx);
                                }
                            }
                            apply_survey_update(&mut gps, &mut dsp, beacon_lla, &shared);
                        }
                    }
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
                if last_status_push.elapsed() >= Duration::from_secs(1) {
                    last_status_push = Instant::now();
                    if debug_ref {
                        let df0 = dsp.cal_df_hz.first().copied().unwrap_or(0.0);
                        let df1 = dsp.cal_df_hz.get(1).copied().unwrap_or(0.0);
                        let ph1 = dsp.cal_phase_rad.get(1).copied().unwrap_or(0.0).to_degrees();
                        eprintln!(
                            "[REF] f={:.6}MHz locked={} snr={:.1}dB df0={:+.1}Hz df1={:+.1}Hz dphi={:+.1}deg | {}",
                            freq_hz as f64 / 1e6,
                            dsp.ref_locked,
                            dsp.cal_snr_db,
                            df0,
                            df1,
                            ph1,
                            beacon.status
                        );
                    }
                    for (idx, nl) in nodes.iter_mut().enumerate() {
                        let df = dsp.cal_df_hz.get(idx).copied().unwrap_or(0.0);
                        nl.push_status(
                            dsp.ref_locked,
                            dsp.ref_track && !dsp.ref_locked,
                            (df * 10.0) as i16,
                            dsp.cal_snr_db as u8,
                        );
                    }
                }
                let ready = bufs
                    .iter()
                    .enumerate()
                    .all(|(i, b)| autocal_tx_idx == Some(i) || b.len() >= blk_n);
                if !ready {
                    thread::sleep(Duration::from_millis(4));
                    continue;
                }
                let mut chs = Vec::with_capacity(bufs.len());
                for (idx, b) in bufs.iter_mut().enumerate() {
                    if autocal_tx_idx == Some(idx) {
                        b.clear();
                        chs.push(vec![C64::default(); blk_n]);
                        continue;
                    }
                    let v: Vec<C64> = b.drain(..blk_n).collect();
                    let rms = (v.iter().map(|c| c.norm2()).sum::<f64>() / v.len().max(1) as f64).sqrt() as f32;
                    if let Ok(mut st) = shared.lock() {
                        if let Some(nt) = st.nodes.get_mut(idx) {
                            nt.rms = rms;
                        }
                    }
                    chs.push(v);
                }
                chs
            };

            // Round-Robin Auto-Cal state machine step
            if autocal.active {
                let xyz = dsp.elements_xyz();
                let (act, done_sol) = autocal.feed_block(&x_blk, fs, &xyz, freq_hz as f64);
                if let autocal::RoundRobinAction::StepNode { prev_tx, next_tx } = act {
                    autocal_tx_idx = next_tx;
                    if !sim {
                        if let Some(n) = nodes.get_mut(prev_tx) {
                            let _ = n.send_subhz_tx(0, 0, 0, 0, false, true);
                            let _ = n.atomic_tune_start(freq_hz, center_hz, rate_hz, 1, true);
                        }
                        if let Some(ntx) = next_tx {
                            let cal_hz = (freq_hz as f64) + (center_hz as f64) + autocal::CAL_TONE_OFFSET_HZ;
                            let (pll_hz, m) = link::plan_subhz_pll_m(cal_hz, 64);
                            if let Some(n) = nodes.get_mut(ntx) {
                                n.stop_stream();
                                let _ = n.send_subhz_tx(pll_hz, m, 64, 0, true, true);
                            }
                        }
                    }
                }
                if let Some(sol) = done_sol {
                    if !sim && sol.static_cal_rad.len() == dsp.static_cal_rad.len() {
                        dsp.static_cal_rad = sol.static_cal_rad.clone();
                    }
                    if let Ok(mut st) = shared.lock() {
                        st.static_cal_active = dsp.has_static_cal();
                        st.autocal_active = false;
                        st.autocal_status = sol.summary;
                    }
                } else if let Ok(mut st) = shared.lock() {
                    st.autocal_active = autocal.active;
                    st.autocal_status = autocal.status.clone();
                }
            }

            // Closed-Loop Coherent TX Beamforming step (50 Hz Walsh dither + REG_40 steering)
            if tx_beam_ctrl.cfg.enabled && last_tx_beam_step.elapsed() >= Duration::from_millis(20) {
                last_tx_beam_step = Instant::now();
                let tx_xyz = dsp.elements_xyz();
                let n_tx = if sim { dsp.n_ant } else { nodes.len() }.clamp(2, 7);
                let mon_sample = if sim {
                    let slope = tx_beam_ctrl.slope_hz_per_lsb();
                    let mut y = C64::default();
                    for k in 0..n_tx {
                        let drift = match k {
                            0 => 0.0,
                            1 => 1.2,
                            2 => -0.9,
                            _ => 1.5,
                        };
                        let m_k = tx_beam_ctrl.mantissa.get(k).copied().unwrap_or(128) as f64;
                        let df = (m_k - 128.0) * slope;
                        tx_beam_sim_phi[k] += 2.0 * std::f64::consts::PI * (drift + df) * 0.02;
                        y = y.add(C64::from_polar(1.0, tx_beam_sim_phi[k]));
                    }
                    y
                } else if let Some(s) = tx_beam_mon.as_ref().and_then(|m| m.latest_sample()) {
                    s
                } else {
                    x_blk
                        .last()
                        .and_then(|v| v.last().copied())
                        .unwrap_or(C64::new(1.0, 0.0))
                };
                let gain = tx_beam_ctrl.cfg.reg51_gain;
                let pa = tx_beam_ctrl.cfg.pa_dac;
                let flea = tx_beam_ctrl.cfg.flea_only;
                let (base_pll_hz, _) = link::plan_subhz_pll_m(tx_beam_ctrl.cfg.freq_hz as f64, gain);
                let ms: Vec<u8> = tx_beam_ctrl.step_frame(mon_sample, &tx_xyz, dsp.beacon_xyz).to_vec();
                if !sim {
                    for (k, n) in nodes.iter_mut().enumerate().take(n_tx) {
                        let mk = ms.get(k).copied().unwrap_or(128);
                        let _ = n.send_subhz_tx(base_pll_hz, mk, gain, pa, true, flea);
                    }
                }
                if let Ok(mut st) = shared.lock() {
                    st.tx_beam_active = true;
                    st.tx_beam_status = tx_beam_ctrl.status.clone();
                }
            }

            let (y, audio_samples) = dsp.process_block(&x_blk, fs, out_rate);
            mixer.push_array_samples(&audio_samples);
            tci_hub.push_audio(&audio_samples, out_rate.max(8000));
            tci_hub.push_iq(&y, rate_hz as u32);

            if let Some(ch0) = x_blk.first() {
                for &s in ch0 {
                    if hist_raw.len() >= 256 {
                        hist_raw.pop_front();
                    }
                    hist_raw.push_back(s);
                }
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
                    st.floor_delta_db = dsp.floor_delta_db;
                    st.pattern_db = dsp.pattern_db;
                    st.rdf_norm = dsp.rdf_norm;
                    st.el_pattern_db = dsp.el_pattern_db;
                    st.el_rdf_norm = dsp.el_rdf_norm;
                    sync_geom_snapshot(&mut st, &dsp);
                    st.sig_az = dsp.sig_az;
                    tci_hub.poll_telemetry(&st);
                }
                if let Ok(mut ws) = walk_store.lock() {
                    ws.live.freq_hz = freq_hz;
                    ws.live.n_ant = dsp.n_ant;
                    ws.live.array_center_ll = gps.center_ll;
                    ws.live.meas_az_deg = dsp.sig_az.map(|s| match s {
                        SignalAzimuth::Unambiguous(a) => a,
                        SignalAzimuth::MirrorPair(a, _) => a,
                    });
                    ws.live.floor_delta_db = dsp.floor_delta_db;
                    ws.live.ref_locked = dsp.ref_locked;
                    ws.live.ref_snr_db = dsp.cal_snr_db as f32;
                }
            }
        }
    });
    tx
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppTab {
    Operate,
    Settings,
}

struct HiramPhasedApp {
    tab: AppTab,
    tx: std::sync::mpsc::Sender<WorkerCmd>,
    shared: Arc<Mutex<SharedSnapshot>>,
    walk_store: Arc<Mutex<walk::WalkStore>>,
    walk_port: u16,
    audio: AudioEngine,
    port_inputs: [String; 8],
    scan_rx: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    scan_status: String,
    input_devices: Vec<String>,
    output_devices: Vec<String>,
    selected_input: String,
    selected_output: String,
    cat_cfg: CatConfig,
    applied_cat_cfg: CatConfig,
    beacon_cfg: BeaconConfig,
    applied_beacon_cfg: BeaconConfig,
    tx_beam_cfg: tx_beam::TxBeamConfig,
    beacon_east_edit: String,
    beacon_north_edit: String,
    beacon_up_edit: String,
    beacon_lat_edit: String,
    beacon_lon_edit: String,
    beacon_alt_edit: String,
    node_z_edits: Vec<String>,
    cal_xy: (f64, f64),
    cal_z_m: f64,
    cal_mode: bool,
    freq_khz_edit: String,
    last_synced_freq: u32,
    phase_deg: f64,
    gain_db: f64,
    mode_3d: bool,
    steer_az_deg: f64,
    steer_el_deg: f64,
    null_az_deg: f64,
    null_el_deg: f64,
    spacing_m: f64,
    cw_offset_hz: f64,
    cw_pitch_hz: f64,
    ref_track: bool,
    ref_offset_hz: f64,
    wf_floor_db: f32,
    wf_range_db: f32,
}

impl HiramPhasedApp {
    fn new(
        cli: &Cli,
        tx: std::sync::mpsc::Sender<WorkerCmd>,
        shared: Arc<Mutex<SharedSnapshot>>,
        walk_store: Arc<Mutex<walk::WalkStore>>,
        audio: AudioEngine,
    ) -> Self {
        let mut input_devices = vec!["(None)".to_string(), "(Default)".to_string()];
        input_devices.extend(audio::list_input_devices());
        let mut output_devices = vec!["(Default)".to_string()];
        output_devices.extend(audio::list_output_devices());
        let port_inputs = std::array::from_fn(|i| cli.ports.get(i).cloned().unwrap_or_default());
        Self {
            tab: AppTab::Operate,
            tx,
            shared,
            walk_store,
            walk_port: cli.walk_port,
            audio,
            port_inputs,
            scan_rx: None,
            scan_status: String::new(),
            input_devices,
            output_devices,
            selected_input: "(None)".to_string(),
            selected_output: "(Default)".to_string(),
            cat_cfg: CatConfig::default(),
            applied_cat_cfg: CatConfig::default(),
            beacon_cfg: BeaconConfig {
                kind: if cli.beacon_hackrf { BeaconKind::HackRf } else { BeaconKind::External },
                enabled: cli.beacon_hackrf,
                hackrf_vga_db: cli.hackrf_vga.min(47),
                hackrf_ppm_x10: (cli.hackrf_ppm * 10.0).round().clamp(-1000.0, 1000.0) as i16,
                ..BeaconConfig::default()
            },
            applied_beacon_cfg: BeaconConfig::default(),
            tx_beam_cfg: tx_beam::TxBeamConfig::default(),
            beacon_east_edit: String::new(),
            beacon_north_edit: String::new(),
            beacon_up_edit: String::new(),
            beacon_lat_edit: String::new(),
            beacon_lon_edit: String::new(),
            beacon_alt_edit: String::new(),
            node_z_edits: vec![String::new(); 8],
            cal_xy: (0.0, 45.0),
            cal_z_m: 0.0,
            cal_mode: false,
            freq_khz_edit: format!("{:.1}", cli.freq as f64 / 1000.0),
            last_synced_freq: cli.freq,
            phase_deg: 0.0,
            gain_db: 0.0,
            mode_3d: false,
            steer_az_deg: 45.0,
            steer_el_deg: 15.0,
            null_az_deg: 155.0,
            null_el_deg: 0.0,
            spacing_m: cli.spacing.clamp(0.1, 200.0),
            cw_offset_hz: 35.0,
            cw_pitch_hz: 700.0,
            ref_track: cli.ref_track,
            ref_offset_hz: -250.0,
            wf_floor_db: -82.0,
            wf_range_db: 68.0,
        }
    }

    fn is_polar_steerable(mode: CombineMode, polar_mode: PolarMode, mrc_target: MrcTarget) -> bool {
        match mode {
            CombineMode::SteerNull => true,
            CombineMode::Mrc => mrc_target == MrcTarget::Azimuth,
            CombineMode::Manual => polar_mode == PolarMode::Null,
            _ => false,
        }
    }

    fn draw_polar_radar(&mut self, ui: &mut egui::Ui, snap: &SharedSnapshot) {
        let size = 268.0;
        let steerable = Self::is_polar_steerable(snap.mode, snap.polar_mode, snap.mrc_target);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        let resp = ui.interact(
            rect,
            ui.id().with("polar_radar"),
            if steerable {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::hover()
            },
        );
        let p = ui.painter_at(rect);
        let c = rect.center();
        let rad = size * 0.41;

        p.rect_filled(rect, 8.0, egui::Color32::from_rgb(8, 12, 20));
        p.rect_stroke(
            rect,
            8.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 42, 64)),
            egui::StrokeKind::Inside,
        );

        if steerable && (resp.clicked() || resp.dragged() || resp.is_pointer_button_down_on()) {
            if let Some(pos) = resp.interact_pointer_pos().or_else(|| ui.ctx().pointer_interact_pos()) {
                let dx = pos.x - c.x;
                let dy = pos.y - c.y;
                let mut az = dx.atan2(-dy).to_degrees() as f64;
                if az < 0.0 {
                    az += 360.0;
                }
                if snap.mode == CombineMode::SteerNull || snap.mode == CombineMode::Mrc {
                    self.steer_az_deg = az;
                } else {
                    self.null_az_deg = az;
                }
                let _ = self.tx.send(WorkerCmd::SetAzimuth {
                    steer_az_deg: self.steer_az_deg,
                    null_az_deg: self.null_az_deg,
                    spacing_m: self.spacing_m,
                });
            }
        }

        let grid_col = egui::Color32::from_rgb(30, 45, 68);
        for frac in [0.33f32, 0.66, 1.0] {
            p.circle_stroke(c, rad * frac, egui::Stroke::new(1.0_f32, grid_col));
        }
        for deg in (0..360).step_by(45) {
            let a = (deg as f32).to_radians();
            let end = egui::pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
            p.line_segment([c, end], egui::Stroke::new(1.0_f32, grid_col));
        }
        for (lbl, deg) in [("N", 0.0f32), ("E", 90.0), ("S", 180.0), ("W", 270.0)] {
            let a = deg.to_radians();
            let pos = egui::pos2(c.x + (rad + 12.0) * a.sin(), c.y - (rad + 12.0) * a.cos());
            p.text(
                pos,
                egui::Align2::CENTER_CENTER,
                lbl,
                egui::FontId::monospace(11.0),
                egui::Color32::from_rgb(148, 163, 184),
            );
        }

        // 1. Capon RDF live energy ring (amber)
        let mut rdf_pts = Vec::with_capacity(73);
        for (k, &val) in snap.rdf_norm.iter().enumerate() {
            let a = (k as f32 * 5.0).to_radians();
            let r = rad * (0.18 + 0.80 * val);
            rdf_pts.push(egui::pos2(c.x + r * a.sin(), c.y - r * a.cos()));
        }
        if let Some(&first) = rdf_pts.first() {
            rdf_pts.push(first);
        }
        p.add(egui::Shape::line(
            rdf_pts,
            egui::Stroke::new(1.6_f32, egui::Color32::from_rgba_unmultiplied(245, 158, 11, 180)),
        ));

        // 2. Active Array Factor Pattern (cyan)
        let mut pat_pts = Vec::with_capacity(73);
        for (k, &db) in snap.pattern_db.iter().enumerate() {
            let a = (k as f32 * 5.0).to_radians();
            let norm = ((db + 30.0) / 30.0).clamp(0.02, 1.0);
            let r = rad * norm;
            pat_pts.push(egui::pos2(c.x + r * a.sin(), c.y - r * a.cos()));
        }
        if let Some(&first) = pat_pts.first() {
            pat_pts.push(first);
        }
        p.add(egui::Shape::line(
            pat_pts,
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(56, 189, 248)),
        ));

        // 3. Estimated arrival azimuth of the signal under CW Hz cursor (magenta)
        if let Some(sig) = snap.sig_az {
            let sig_col = egui::Color32::from_rgb(232, 121, 249);
            match sig {
                SignalAzimuth::Unambiguous(az) => {
                    let a = az.to_radians();
                    let pt = egui::pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
                    p.line_segment([c, pt], egui::Stroke::new(2.0_f32, sig_col));
                    p.circle_filled(pt, 4.5, sig_col);
                    p.text(
                        egui::pos2(rect.left() + 8.0, rect.bottom() - 6.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("SIG AZ: {:03.0}° ({}-el TRUE)", az, snap.n_ant),
                        egui::FontId::monospace(10.0),
                        sig_col,
                    );
                }
                SignalAzimuth::MirrorPair(az1, az2) => {
                    for (idx, az) in [az1, az2].iter().enumerate() {
                        let a = az.to_radians();
                        let pt = egui::pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
                        let stroke = egui::Stroke::new(if idx == 0 { 1.6_f32 } else { 1.0_f32 }, sig_col);
                        p.line_segment([c, pt], stroke);
                        p.circle_stroke(pt, 4.5, stroke);
                    }
                    p.text(
                        egui::pos2(rect.left() + 8.0, rect.bottom() - 6.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("SIG AZ: {:03.0}° / {:03.0}° (mirror)", az1, az2),
                        egui::FontId::monospace(10.0),
                        sig_col,
                    );
                }
            }
        }

        // 3b. Logged mobile walk-test points (lime dots around perimeter at true GPS bearing)
        if let Ok(ws) = self.walk_store.try_lock() {
            for pt in &ws.points {
                let a = pt.true_az_deg.to_radians();
                let r = rad * 0.94;
                let dot = egui::pos2(c.x + r * a.sin(), c.y - r * a.cos());
                let col = match pt.err_deg.map(f32::abs) {
                    Some(e) if e <= 10.0 => egui::Color32::from_rgb(74, 222, 128),
                    Some(e) if e <= 25.0 => egui::Color32::from_rgb(250, 204, 21),
                    _ => egui::Color32::from_rgb(248, 113, 113),
                };
                p.circle_filled(dot, 3.5, col);
            }
        }

        // 4. Active Beam (emerald) / Null (red) azimuth handle — ONLY when steerable!
        if steerable {
            let (az_deg, vec_col, tag) = if snap.mode == CombineMode::SteerNull || snap.mode == CombineMode::Mrc {
                (self.steer_az_deg as f32, egui::Color32::from_rgb(16, 185, 129), "BEAM")
            } else {
                (self.null_az_deg as f32, egui::Color32::from_rgb(248, 113, 113), "NULL")
            };
            let a = az_deg.to_radians();
            let tip = egui::pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
            p.line_segment([c, tip], egui::Stroke::new(2.2_f32, vec_col));
            p.circle_filled(tip, 5.0, vec_col);
            p.text(
                egui::pos2(rect.left() + 8.0, rect.top() + 8.0),
                egui::Align2::LEFT_TOP,
                format!("{tag} {:03.0}°", az_deg),
                egui::FontId::monospace(11.0),
                vec_col,
            );
        } else {
            let tag = match snap.mode {
                CombineMode::AutoNull => "AUTO (NON-STEER)",
                CombineMode::Mrc => "MRC CURSOR LOCK",
                CombineMode::Manual => "PHASE / GAIN",
                CombineMode::RadioA | CombineMode::RadioB => "BYPASS",
                CombineMode::SteerNull => "BEAM",
            };
            p.text(
                egui::pos2(rect.left() + 8.0, rect.top() + 8.0),
                egui::Align2::LEFT_TOP,
                tag,
                egui::FontId::monospace(10.0),
                egui::Color32::from_rgb(148, 163, 184),
            );
        }
        p.text(
            egui::pos2(rect.right() - 8.0, rect.top() + 8.0),
            egui::Align2::RIGHT_TOP,
            "RDF: AMBER",
            egui::FontId::monospace(10.0),
            egui::Color32::from_rgb(245, 158, 11),
        );
    }

    fn draw_elevation_cut(&mut self, ui: &mut egui::Ui, snap: &SharedSnapshot) {
        let steerable = Self::is_polar_steerable(snap.mode, snap.polar_mode, snap.mrc_target);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(268.0, 148.0), egui::Sense::hover());
        let resp = ui.interact(
            rect,
            ui.id().with("elev_cut"),
            if steerable { egui::Sense::click_and_drag() } else { egui::Sense::hover() },
        );
        let p = ui.painter_at(rect);
        let origin = egui::pos2(rect.left() + 34.0, rect.bottom() - 22.0);
        let rad = 108.0f32;

        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(8, 12, 20));
        p.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 42, 64)), egui::StrokeKind::Inside);

        if steerable && (resp.clicked() || resp.dragged() || resp.is_pointer_button_down_on()) {
            if let Some(pos) = resp.interact_pointer_pos().or_else(|| ui.ctx().pointer_interact_pos()) {
                let dx = (pos.x - origin.x).max(0.0);
                let dy = (origin.y - pos.y).max(0.0);
                let el = (dy.atan2(dx).to_degrees() as f64).clamp(0.0, 90.0);
                if snap.mode == CombineMode::SteerNull || snap.mode == CombineMode::Mrc {
                    self.steer_el_deg = el;
                } else {
                    self.null_el_deg = el;
                }
                let _ = self.tx.send(WorkerCmd::SetElevation {
                    steer_el_deg: self.steer_el_deg,
                    null_el_deg: self.null_el_deg,
                });
            }
        }

        let grid_col = egui::Color32::from_rgb(30, 45, 68);
        for frac in [0.33f32, 0.66, 1.0] {
            let mut arc = Vec::with_capacity(19);
            for k in 0..=18 {
                let a = (k as f32 * 5.0).to_radians();
                arc.push(egui::pos2(origin.x + rad * frac * a.cos(), origin.y - rad * frac * a.sin()));
            }
            p.add(egui::Shape::line(arc, egui::Stroke::new(1.0_f32, grid_col)));
        }
        for deg in [0.0f32, 15.0, 30.0, 45.0, 60.0, 90.0] {
            let a = deg.to_radians();
            p.line_segment([origin, egui::pos2(origin.x + rad * a.cos(), origin.y - rad * a.sin())], egui::Stroke::new(1.0_f32, grid_col));
        }
        p.text(egui::pos2(origin.x + rad + 4.0, origin.y), egui::Align2::LEFT_CENTER, "0°", egui::FontId::monospace(9.5), egui::Color32::from_rgb(148, 163, 184));
        p.text(egui::pos2(origin.x, origin.y - rad - 8.0), egui::Align2::CENTER_CENTER, "90°", egui::FontId::monospace(9.5), egui::Color32::from_rgb(148, 163, 184));

        // Elevation RDF (amber) + Array pattern (cyan)
        let mut rdf_pts = Vec::with_capacity(19);
        let mut pat_pts = Vec::with_capacity(19);
        for k in 0..19 {
            let a = (k as f32 * 5.0).to_radians();
            let r_rdf = rad * (0.18 + 0.80 * snap.el_rdf_norm[k]);
            rdf_pts.push(egui::pos2(origin.x + r_rdf * a.cos(), origin.y - r_rdf * a.sin()));
            let norm = ((snap.el_pattern_db[k] + 30.0) / 30.0).clamp(0.02, 1.0);
            pat_pts.push(egui::pos2(origin.x + rad * norm * a.cos(), origin.y - rad * norm * a.sin()));
        }
        p.add(egui::Shape::line(rdf_pts, egui::Stroke::new(1.5_f32, egui::Color32::from_rgba_unmultiplied(245, 158, 11, 180))));
        p.add(egui::Shape::line(pat_pts, egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(56, 189, 248))));

        let (el_deg, vec_col, tag) = if snap.mode == CombineMode::SteerNull || snap.mode == CombineMode::Mrc {
            (self.steer_el_deg as f32, egui::Color32::from_rgb(16, 185, 129), "EL BEAM")
        } else {
            (self.null_el_deg as f32, egui::Color32::from_rgb(248, 113, 113), "EL NULL")
        };
        if steerable {
            let a = el_deg.to_radians();
            let tip = egui::pos2(origin.x + rad * a.cos(), origin.y - rad * a.sin());
            p.line_segment([origin, tip], egui::Stroke::new(2.0_f32, vec_col));
            p.circle_filled(tip, 4.5, vec_col);
        }
        p.text(
            egui::pos2(rect.right() - 8.0, rect.top() + 8.0),
            egui::Align2::RIGHT_TOP,
            format!("{tag} {:02.0}° @ AZ {:03.0}°", el_deg, self.steer_az_deg),
            egui::FontId::monospace(9.5),
            if steerable { vec_col } else { egui::Color32::from_rgb(148, 163, 184) },
        );
    }

    fn draw_array_map(&mut self, ui: &mut egui::Ui, snap: &SharedSnapshot) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(268.0, 156.0), egui::Sense::hover());
        let resp = ui.interact(
            rect,
            ui.id().with("array_map"),
            if self.cal_mode {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::hover()
            },
        );
        let p = ui.painter_at(rect);
        let c = egui::pos2(rect.center().x, rect.center().y + 4.0);
        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(8, 12, 20));
        p.rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(
                if self.cal_mode { 1.6_f32 } else { 1.0_f32 },
                if self.cal_mode {
                    egui::Color32::from_rgb(250, 204, 21)
                } else {
                    egui::Color32::from_rgb(30, 42, 64)
                },
            ),
            egui::StrokeKind::Inside,
        );

        let grid_col = egui::Color32::from_rgb(25, 38, 58);
        p.line_segment([egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)], egui::Stroke::new(1.0_f32, grid_col));
        p.line_segment([egui::pos2(c.x, rect.top()), egui::pos2(c.x, rect.bottom())], egui::Stroke::new(1.0_f32, grid_col));

        // Leave generous room around the array so R1/R2 never touch the header and CAL dot can be dragged around it
        let mut max_coord = snap
            .elements_xyz
            .iter()
            .map(|(x, y, _)| x.abs().max(y.abs()))
            .fold(10.0f64, f64::max)
            * 1.8;
        if let Some((bx, by, _)) = snap.beacon_xyz {
            max_coord = max_coord.max(bx.abs() * 1.2).max(by.abs() * 1.2);
        }
        let scale = ((rect.width().min(rect.height()) * 0.42) as f64) / max_coord;

        // Drag the gold CAL dot directly on the 2D Array Map!
        if self.cal_mode && (resp.clicked() || resp.dragged() || resp.is_pointer_button_down_on()) {
            if let Some(pos) = resp.interact_pointer_pos().or_else(|| ui.ctx().pointer_interact_pos()) {
                let clamped_x = pos.x.clamp(rect.left() + 10.0, rect.right() - 10.0);
                let clamped_y = pos.y.clamp(rect.top() + 18.0, rect.bottom() - 14.0);
                self.cal_xy = (((clamped_x - c.x) as f64) / scale, ((c.y - clamped_y) as f64) / scale);
            }
        }

        let colors = [
            egui::Color32::from_rgb(56, 189, 248),
            egui::Color32::from_rgb(20, 184, 166),
            egui::Color32::from_rgb(168, 85, 247),
            egui::Color32::from_rgb(245, 158, 11),
        ];
        let mut pts = Vec::new();
        let mut active_ids = Vec::new();
        let mut aux_count = 0usize;
        for (idx, &(x, y, _)) in snap.elements_xyz.iter().enumerate() {
            if snap.noise_sense.get(idx).copied().unwrap_or(false) {
                aux_count += 1;
                continue;
            }
            pts.push(egui::pos2(c.x + (x * scale) as f32, c.y - (y * scale) as f32));
            active_ids.push(idx);
        }
        // Draw connecting polygon/baseline for outdoor array nodes only
        if pts.len() >= 2 {
            let line_col = egui::Color32::from_rgb(71, 85, 105);
            for i in 0..pts.len() {
                let next = (i + 1) % pts.len();
                if pts.len() == 2 && i == 1 {
                    break;
                }
                p.line_segment([pts[i], pts[next]], egui::Stroke::new(1.2_f32, line_col));
            }
        }
        for (&pt, &elem_idx) in pts.iter().zip(active_ids.iter()) {
            let col = colors[elem_idx % colors.len()];
            let z = snap.elements_xyz.get(elem_idx).map(|e| e.2).unwrap_or(0.0);
            if snap.mode_3d && z.abs() > 0.5 {
                p.circle_stroke(pt, 7.6, egui::Stroke::new(1.4_f32, egui::Color32::from_rgb(56, 189, 248)));
            }
            p.circle_filled(pt, 5.2, col);
            let id_tag = snap
                .nodes
                .get(elem_idx)
                .and_then(|n| n.radio_id.as_deref())
                .map(|id| format!(" {id}"))
                .unwrap_or_default();
            let lbl = if snap.mode_3d && z.abs() > 0.5 {
                format!("R{}{id_tag} {:+.0}m", elem_idx + 1, z)
            } else {
                format!("R{}{id_tag}", elem_idx + 1)
            };
            p.text(
                egui::pos2(pt.x, pt.y - 11.0),
                egui::Align2::CENTER_CENTER,
                lbl,
                egui::FontId::monospace(10.0),
                egui::Color32::WHITE,
            );
        }
        if let Some((bx, by, bz)) = snap.beacon_xyz {
            let bpt = egui::pos2(c.x + (bx * scale) as f32, c.y - (by * scale) as f32);
            let bcol = egui::Color32::from_rgb(245, 158, 11);
            p.circle_stroke(bpt, 4.5, egui::Stroke::new(1.5_f32, bcol));
            p.text(
                egui::pos2(bpt.x, bpt.y + 10.0),
                egui::Align2::CENTER_CENTER,
                if snap.mode_3d && bz.abs() > 0.5 { format!("TX {:+.0}m", bz) } else { "TX".to_string() },
                egui::FontId::monospace(9.0),
                bcol,
            );
        }
        if self.cal_mode {
            let cal_col = egui::Color32::from_rgb(250, 204, 21);
            let cpt = egui::pos2(
                (c.x + (self.cal_xy.0 * scale) as f32).clamp(rect.left() + 8.0, rect.right() - 8.0),
                (c.y - (self.cal_xy.1 * scale) as f32).clamp(rect.top() + 18.0, rect.bottom() - 12.0),
            );
            p.line_segment([c, cpt], egui::Stroke::new(1.4_f32, cal_col));
            p.circle_filled(cpt, 6.0, cal_col);
            p.text(
                egui::pos2(cpt.x, cpt.y - 11.0),
                egui::Align2::CENTER_CENTER,
                "CAL",
                egui::FontId::monospace(9.5),
                cal_col,
            );
        }
        let lambda = 299_792_458.0 / (snap.freq_hz.max(100_000) as f64);
        let dz_tag = if snap.mode_3d {
            format!(" dZ={:.1}m ({:.2}λ)", snap.effective_dz_m, snap.effective_dz_m / lambda)
        } else {
            String::new()
        };
        let hdr = if aux_count > 0 {
            format!("{}-EL + {} AUX  span={:.1}m ({:.2}λ){}", active_ids.len(), aux_count, snap.effective_spacing_m, snap.effective_spacing_m / lambda, dz_tag)
        } else {
            format!("{}-EL ARRAY  span={:.1}m ({:.2}λ){}", active_ids.len(), snap.effective_spacing_m, snap.effective_spacing_m / lambda, dz_tag)
        };
        p.text(
            egui::pos2(rect.left() + 8.0, rect.top() + 5.0),
            egui::Align2::LEFT_TOP,
            hdr,
            egui::FontId::monospace(10.0),
            egui::Color32::from_rgb(148, 163, 184),
        );

        // Geometry source badge (FIXED vs GPS) in bottom-left
        let (src_lbl, src_col) = match snap.layout {
            ArrayLayout::Gps if snap.gps_ready => (
                format!("● GPS ({} ep)", snap.gps_epochs),
                egui::Color32::from_rgb(16, 185, 129),
            ),
            ArrayLayout::Gps => (
                "● GPS WAIT".to_string(),
                egui::Color32::from_rgb(245, 158, 11),
            ),
            ArrayLayout::Line | ArrayLayout::Polygon => (
                "FIXED GEOM".to_string(),
                egui::Color32::from_rgb(100, 116, 139),
            ),
        };
        p.text(
            egui::pos2(rect.left() + 8.0, rect.bottom() - 5.0),
            egui::Align2::LEFT_BOTTOM,
            src_lbl,
            egui::FontId::monospace(10.0),
            src_col,
        );

        // Mini Compass Rose in bottom-right corner
        let rc = egui::pos2(rect.right() - 24.0, rect.bottom() - 24.0);
        let rr = 12.0f32;
        let rose_col = egui::Color32::from_rgb(100, 116, 139);
        let north_col = egui::Color32::from_rgb(56, 189, 248);
        p.circle_stroke(rc, rr, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(35, 50, 74)));
        p.line_segment([egui::pos2(rc.x - rr, rc.y), egui::pos2(rc.x + rr, rc.y)], egui::Stroke::new(1.0_f32, rose_col));
        p.line_segment([egui::pos2(rc.x, rc.y), egui::pos2(rc.x, rc.y + rr)], egui::Stroke::new(1.0_f32, rose_col));
        // Highlighted North pointer
        p.line_segment([rc, egui::pos2(rc.x, rc.y - rr)], egui::Stroke::new(1.8_f32, north_col));
        p.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(rc.x, rc.y - rr - 2.0),
                egui::pos2(rc.x - 3.0, rc.y - rr + 4.0),
                egui::pos2(rc.x + 3.0, rc.y - rr + 4.0),
            ],
            north_col,
            egui::Stroke::NONE,
        ));
        p.text(egui::pos2(rc.x, rc.y - rr - 8.0), egui::Align2::CENTER_CENTER, "N", egui::FontId::monospace(8.5), north_col);
        p.text(egui::pos2(rc.x + rr + 6.0, rc.y), egui::Align2::CENTER_CENTER, "E", egui::FontId::monospace(8.0), rose_col);
        p.text(egui::pos2(rc.x, rc.y + rr + 6.0), egui::Align2::CENTER_CENTER, "S", egui::FontId::monospace(8.0), rose_col);
        p.text(egui::pos2(rc.x - rr - 6.0, rc.y), egui::Align2::CENTER_CENTER, "W", egui::FontId::monospace(8.0), rose_col);
    }
}

impl HiramPhasedApp {
    fn tune_manual(&mut self, hz: u32) {
        let clamped = hz.clamp(100_000, 520_000_000);
        let _ = self.tx.send(WorkerCmd::Tune(clamped));
        self.freq_khz_edit = format!("{:.1}", clamped as f64 / 1000.0);
        self.last_synced_freq = clamped;
    }

    fn draw_top_bar(&mut self, ctx: &egui::Context, snap: &SharedSnapshot) {
        if snap.freq_hz != self.last_synced_freq {
            self.freq_khz_edit = format!("{:.1}", snap.freq_hz as f64 / 1000.0);
            self.last_synced_freq = snap.freq_hz;
        }
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(
                    egui::RichText::new("HIRAM PHASED RX")
                        .color(egui::Color32::from_rgb(56, 189, 248))
                        .size(16.0),
                );
                ui.separator();

                // Main Screen / Settings Tab Switcher
                if ui.selectable_label(self.tab == AppTab::Operate, "Operate").clicked() {
                    self.tab = AppTab::Operate;
                }
                if ui.selectable_label(self.tab == AppTab::Settings, "Settings").clicked() {
                    self.tab = AppTab::Settings;
                }
                ui.separator();

                // Current Frequency + Subtle CAT Sync Indicator (or direct manual tuning when CAT is inactive)
                ui.label(
                    egui::RichText::new(format!("{:.6} MHz", snap.freq_hz as f64 / 1e6))
                        .monospace()
                        .strong()
                        .size(19.0)
                        .color(egui::Color32::WHITE),
                );
                if snap.freq_hz >= 30_000_000 {
                    ui.label(
                        egui::RichText::new("BK-BFO")
                            .monospace()
                            .strong()
                            .size(11.0)
                            .color(egui::Color32::from_rgb(192, 132, 252)),
                    )
                    .on_hover_text("Dual-BK4829 Internal BFO mode (>= 30 MHz): coherent VHF/UHF/6m AM-envelope heterodyne RX.");
                }

                if snap.cat.connected {
                    let (badge, col) = if snap.cat.tx_active {
                        ("CAT TX", egui::Color32::from_rgb(245, 158, 11))
                    } else {
                        ("CAT SYNC", egui::Color32::from_rgb(16, 185, 129))
                    };
                    ui.label(
                        egui::RichText::new(format!("● {badge}"))
                            .monospace()
                            .size(11.0)
                            .color(col),
                    )
                    .on_hover_text(&snap.cat.status);
                } else {
                    // Manual frequency entry & quick steps when CAT is not active
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.freq_khz_edit)
                            .desired_width(72.0)
                            .hint_text("kHz"),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let s = self.freq_khz_edit.trim();
                        if let Some(mhz_str) = s.strip_suffix('M').or_else(|| s.strip_suffix('m')) {
                            if let Ok(mhz) = mhz_str.trim().parse::<f64>() {
                                self.tune_manual((mhz * 1_000_000.0) as u32);
                            }
                        } else if let Ok(v) = s.parse::<f64>() {
                            let hz = if v < 60.0 { (v * 1_000_000.0) as u32 } else { (v * 1000.0) as u32 };
                            self.tune_manual(hz);
                        }
                    }
                    if ui.small_button("−1k").clicked() {
                        self.tune_manual(snap.freq_hz.saturating_sub(1_000));
                    }
                    if ui.small_button("+1k").clicked() {
                        self.tune_manual(snap.freq_hz.saturating_add(1_000));
                    }
                    for (lbl, hz) in [
                        ("160m", 1_825_000u32),
                        ("80m", 3_525_000),
                        ("40m", 7_030_000),
                        ("20m", 14_030_000),
                        ("WWV", 10_000_000),
                        ("6m", 50_313_000),
                        ("2m", 144_200_000),
                        ("WX", 162_548_800),
                        ("70cm", 432_100_000),
                    ] {
                        if ui.small_button(lbl).clicked() {
                            self.tune_manual(hz);
                        }
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let running = self.audio.is_running();
                    let muted = self.audio.shared.muted.load(std::sync::atomic::Ordering::Relaxed);
                    let tx_muted = self.audio.shared.tx_muted.load(std::sync::atomic::Ordering::Relaxed);
                    let (audio_lbl, audio_col, audio_tip) = if !running {
                        (
                            "○ Audio Off",
                            egui::Color32::from_rgb(148, 163, 184),
                            "Audio engine stopped — click to start playback (change devices in Settings).",
                        )
                    } else if tx_muted {
                        (
                            "● TX MUTE",
                            egui::Color32::from_rgb(245, 158, 11),
                            "Auto-muted while main transceiver is transmitting (CAT TX).",
                        )
                    } else if muted {
                        (
                            "● MUTED",
                            egui::Color32::from_rgb(245, 158, 11),
                            "Audio muted — click to unmute (to stop/change audio devices, use Settings).",
                        )
                    } else {
                        (
                            "● Audio On",
                            egui::Color32::from_rgb(16, 185, 129),
                            "Audio live — click to mute (to stop/change audio devices, use Settings).",
                        )
                    };
                    if ui
                        .add_sized(
                            egui::vec2(88.0, 22.0),
                            egui::Button::new(egui::RichText::new(audio_lbl).monospace().size(11.5).color(audio_col)),
                        )
                        .on_hover_text(audio_tip)
                        .clicked()
                    {
                        if !running {
                            self.audio.shared.muted.store(false, std::sync::atomic::Ordering::Relaxed);
                            if let Err(e) = self.audio.start(Some(&self.selected_input), Some(&self.selected_output)) {
                                self.audio.status = e;
                            }
                        } else {
                            self.audio.shared.muted.store(!muted, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    ui.separator();
                    let (ref_lbl, ref_col) = if self.ref_track && snap.ref_locked {
                        (
                            format!("● REF LOCK {:2.0}dB", snap.ref_snr_db),
                            egui::Color32::from_rgb(16, 185, 129),
                        )
                    } else if self.ref_track {
                        ("● REF SEARCH   ".to_string(), egui::Color32::from_rgb(245, 158, 11))
                    } else {
                        ("○ REF OFF      ".to_string(), egui::Color32::from_rgb(100, 116, 139))
                    };
                    if ui
                        .add_sized(
                            [124.0, 20.0],
                            egui::Button::new(egui::RichText::new(ref_lbl).monospace().size(11.0).color(ref_col)).frame(false),
                        )
                        .on_hover_text("Click to toggle Reference Beacon phase-lock tracking (adjust Ref Offset Hz in Settings).")
                        .clicked()
                    {
                        self.ref_track = !self.ref_track;
                        let _ = self.tx.send(WorkerCmd::SetRef {
                            track: self.ref_track,
                            offset_hz: self.ref_offset_hz,
                        });
                    }
                    ui.separator();
                    let delta_col = if snap.floor_delta_db < -1.5 {
                        egui::Color32::from_rgb(16, 185, 129)
                    } else {
                        egui::Color32::from_rgb(148, 163, 184)
                    };
                    ui.label(
                        egui::RichText::new(format!("Floor Δ {:+.1} dB", snap.floor_delta_db))
                            .monospace()
                            .strong()
                            .color(delta_col),
                    );
                });
            });
        });
    }

    fn draw_operate_tab(&mut self, ctx: &egui::Context, snap: &SharedSnapshot) {
        // Right Panel: 360° Polar Pattern & RDF + Operating Modes + 2D Array Map
        egui::SidePanel::right("operate_right").exact_width(300.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().drag_to_scroll(false).show(ui, |ui| {
                ui.heading("Polar Pattern & Capon RDF");
                self.draw_polar_radar(ui, snap);

                let steerable = Self::is_polar_steerable(snap.mode, snap.polar_mode, snap.mrc_target);
                if snap.mode == CombineMode::Mrc {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(snap.mrc_target == MrcTarget::Cursor, "Cursor Lock")
                            .on_hover_text("Automatically align MRC phases onto the weak signal under your cyan CW Hz spectrum cursor.")
                            .clicked()
                        {
                            let _ = self.tx.send(WorkerCmd::SetMrcTarget(MrcTarget::Cursor));
                        }
                        if ui
                            .selectable_label(snap.mrc_target == MrcTarget::Azimuth, "Azimuth Lock")
                            .on_hover_text("Point MRC coherent sum at a fixed compass azimuth using the draggable green handle.")
                            .clicked()
                        {
                            let _ = self.tx.send(WorkerCmd::SetMrcTarget(MrcTarget::Azimuth));
                        }
                        if let Some(sig) = snap.sig_az {
                            let az = match sig {
                                SignalAzimuth::Unambiguous(a) => a,
                                SignalAzimuth::MirrorPair(a, _) => a,
                            };
                            if ui
                                .small_button("→ Sig Az")
                                .on_hover_text("Lock MRC Azimuth onto the detected bearing of the signal under your CW Hz cursor.")
                                .clicked()
                            {
                                self.steer_az_deg = az as f64;
                                let _ = self.tx.send(WorkerCmd::SetMrcTarget(MrcTarget::Azimuth));
                                let _ = self.tx.send(WorkerCmd::SetAzimuth {
                                    steer_az_deg: self.steer_az_deg,
                                    null_az_deg: self.null_az_deg,
                                    spacing_m: self.spacing_m,
                                });
                            }
                        }
                    });
                } else {
                    ui.add_enabled_ui(snap.mode == CombineMode::Manual, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(snap.polar_mode == PolarMode::Beam, "Phase/Gain")
                                .on_hover_text("Adjust Manual NCC-2 phase and gain sliders directly.")
                                .clicked()
                            {
                                let _ = self.tx.send(WorkerCmd::SetPolarMode(PolarMode::Beam));
                            }
                            if ui
                                .selectable_label(snap.polar_mode == PolarMode::Null, "Null Steer")
                                .on_hover_text("Steer a manual cardioid null by dragging the red handle on the polar compass.")
                                .clicked()
                            {
                                let _ = self.tx.send(WorkerCmd::SetPolarMode(PolarMode::Null));
                            }
                        });
                    });
                }
                ui.add_enabled_ui(steerable, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (lbl, az) in [("EU 45°", 45.0), ("AF 78°", 78.0), ("SA 165°", 165.0), ("VK 248°", 248.0), ("JA 325°", 325.0)] {
                            if ui.small_button(lbl).on_hover_text("Jump azimuth handle to DX heading").clicked() {
                                if snap.mode == CombineMode::SteerNull || snap.mode == CombineMode::Mrc {
                                    self.steer_az_deg = az;
                                } else {
                                    self.null_az_deg = az;
                                }
                                let _ = self.tx.send(WorkerCmd::SetAzimuth {
                                    steer_az_deg: self.steer_az_deg,
                                    null_az_deg: self.null_az_deg,
                                    spacing_m: self.spacing_m,
                                });
                            }
                        }
                    });
                    if snap.mode_3d {
                        ui.add_space(4.0);
                        let is_steer = snap.mode == CombineMode::SteerNull || snap.mode == CombineMode::Mrc;
                        let mut el_val = if is_steer { self.steer_el_deg } else { self.null_el_deg };
                        let mut el_chg = ui.add(egui::Slider::new(&mut el_val, 0.0..=90.0).text("EL °")).changed();
                        ui.horizontal_wrapped(|ui| {
                            for (lbl, el) in [("0° Hor", 0.0), ("15° DX", 15.0), ("30° Mid", 30.0), ("75° NVIS", 75.0)] {
                                if ui.small_button(lbl).on_hover_text("Jump elevation angle").clicked() {
                                    el_val = el;
                                    el_chg = true;
                                }
                            }
                        });
                        if el_chg {
                            if is_steer {
                                self.steer_el_deg = el_val;
                            } else {
                                self.null_el_deg = el_val;
                            }
                            let _ = self.tx.send(WorkerCmd::SetElevation {
                                steer_el_deg: self.steer_el_deg,
                                null_el_deg: self.null_el_deg,
                            });
                        }
                    }
                });

                if snap.mode_3d {
                    ui.add_space(4.0);
                    ui.strong("Elevation Cut (0°–90°)");
                    self.draw_elevation_cut(ui, snap);
                }

                ui.separator();

                ui.strong("Operating Mode");
                let active_n = snap.noise_sense.iter().filter(|&&b| !b).count().max(1);
                let mrc_gain_db = 10.0 * (active_n as f32).log10();
                egui::Grid::new("modes_grid").num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
                    for (idx, m) in CombineMode::ALL.iter().enumerate() {
                        let lbl = if *m == CombineMode::Mrc {
                            format!("MRC (+{:.1} dB)", mrc_gain_db)
                        } else {
                            m.label().to_string()
                        };
                        if ui
                            .selectable_label(snap.mode == *m, lbl)
                            .on_hover_text(m.tooltip())
                            .clicked()
                        {
                            let _ = self.tx.send(WorkerCmd::SetMode(*m));
                            if *m == CombineMode::SteerNull {
                                let _ = self.tx.send(WorkerCmd::SetPolarMode(PolarMode::Beam));
                            }
                        }
                        if idx % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });

                if snap.mode == CombineMode::Manual {
                    let mut m_chg = false;
                    m_chg |= ui.add(egui::Slider::new(&mut self.phase_deg, -180.0..=180.0).text("Phase °")).changed();
                    m_chg |= ui.add(egui::Slider::new(&mut self.gain_db, -12.0..=12.0).text("Gain dB")).changed();
                    if m_chg {
                        let _ = self.tx.send(WorkerCmd::SetManual {
                            phase_deg: self.phase_deg,
                            gain_db: self.gain_db,
                        });
                    }
                }

                ui.separator();
                self.draw_array_map(ui, snap);

                // Interactive 1-click Field Calibration (drag gold CAL dot on the 2D Array Map!)
                ui.add_space(4.0);
                if self.cal_mode {
                    let sig_ok = snap.sig_az.is_some();
                    let mut az = self.cal_xy.0.atan2(self.cal_xy.1).to_degrees();
                    if az < 0.0 {
                        az += 360.0;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(250, 204, 21),
                            format!("E{:+.0}m N{:+.0}m ({:03.0}°)", self.cal_xy.0, self.cal_xy.1, az),
                        );
                        if snap.mode_3d {
                            ui.label("Z:");
                            ui.add(egui::DragValue::new(&mut self.cal_z_m).speed(0.2).range(-50.0..=200.0).suffix("m"));
                        }
                        if ui
                            .add_enabled(sig_ok, egui::Button::new("Apply Cal").small())
                            .on_hover_text("Aligns array phases to a test transmitter at the gold CAL dot position on the array map (±45 Hz cursor capture).")
                            .clicked()
                        {
                            let cz = if snap.mode_3d { self.cal_z_m } else { 0.0 };
                            let _ = self.tx.send(WorkerCmd::CalibrateXYZ(self.cal_xy.0, self.cal_xy.1, cz));
                            self.cal_mode = false;
                        }
                        if ui.small_button("Cancel").clicked() {
                            self.cal_mode = false;
                        }
                    });
                    if !sig_ok {
                        ui.colored_label(
                            egui::Color32::from_rgb(245, 158, 11),
                            "Click test carrier on spectrum (±45 Hz capture)",
                        );
                    }
                } else {
                    ui.horizontal(|ui| {
                        if ui
                            .small_button("Calibrate TX Pos...")
                            .on_hover_text("Place a draggable gold CAL dot on the 2D Array Map where your KX2 / test transmitter is standing, then click Apply Cal.")
                            .clicked()
                        {
                            self.cal_mode = true;
                        }
                        if snap.static_cal_active {
                            if ui.small_button("Reset Cal").clicked() {
                                let _ = self.tx.send(WorkerCmd::ClearBearingCal);
                            }
                            ui.colored_label(egui::Color32::from_rgb(16, 185, 129), "● CAL");
                        }
                    });
                }
            });
        });

        // Bottom Compact Operating Bar: Stereo Audio Routing + Live Node Health Chips
        egui::TopBottomPanel::bottom("operate_bottom").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                let cur_route = self.audio.shared.routing();
                for r in AudioRouting::ALL {
                    if ui.selectable_label(cur_route == r, r.label()).clicked() {
                        self.audio.shared.set_routing(r);
                    }
                }
                ui.separator();
                let mut g_rig = self.audio.shared.rig_gain();
                if ui.add(egui::Slider::new(&mut g_rig, 0.0..=2.5).text("Rig")).changed() {
                    self.audio.shared.set_rig_gain(g_rig);
                }
                let mut g_arr = self.audio.shared.array_gain();
                if ui.add(egui::Slider::new(&mut g_arr, 0.0..=2.5).text("Array")).changed() {
                    self.audio.shared.set_array_gain(g_arr);
                }
                let (pl, pr) = self.audio.shared.peaks();
                let draw_vu = |ui: &mut egui::Ui, peak: f32| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(72.0, 11.0), egui::Sense::hover());
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, 2.0, egui::Color32::from_rgb(10, 15, 24));
                    let segs = 12usize;
                    let gap = 1.5f32;
                    let sw = (rect.width() - gap * (segs as f32 + 1.0)) / segs as f32;
                    let lit = (peak.clamp(0.0, 1.0) * segs as f32).ceil() as usize;
                    for s in 0..segs {
                        let x0 = rect.left() + gap + (s as f32) * (sw + gap);
                        let sr = egui::Rect::from_min_size(
                            egui::pos2(x0, rect.top() + 1.5),
                            egui::vec2(sw, rect.height() - 3.0),
                        );
                        let col = if s < lit {
                            if s >= 10 {
                                egui::Color32::from_rgb(239, 68, 68)
                            } else if s >= 7 {
                                egui::Color32::from_rgb(245, 158, 11)
                            } else {
                                egui::Color32::from_rgb(16, 185, 129)
                            }
                        } else {
                            egui::Color32::from_rgb(24, 34, 52)
                        };
                        p.rect_filled(sr, 1.0, col);
                    }
                };
                ui.label("L");
                draw_vu(ui, pl);
                ui.label("R");
                draw_vu(ui, pr);
            });
            ui.horizontal_wrapped(|ui| {
                ui.small("Nodes:");
                for (i, n) in snap.nodes.iter().enumerate() {
                    let is_aux = snap.noise_sense.get(i).copied().unwrap_or(false);
                    let id_tag = n.radio_id.as_deref().map(|id| format!(" {id}")).unwrap_or_default();
                    let tag = if is_aux { format!("R{}{id_tag}[AUX]", i + 1) } else { format!("R{}{id_tag}", i + 1) };
                    let pnt_col = if n.pnt_fix >= 2 {
                        egui::Color32::from_rgb(16, 185, 129)
                    } else {
                        egui::Color32::from_rgb(245, 158, 11)
                    };
                    ui.colored_label(pnt_col, format!("{tag} {}", n.pnt_label()));
                    if !n.agc_fixed {
                        ui.colored_label(egui::Color32::from_rgb(245, 158, 11), "AGC!");
                    }
                    if n.clipped {
                        ui.colored_label(egui::Color32::RED, "CLIP!");
                    }
                    if n.drops > 0 {
                        ui.colored_label(egui::Color32::from_rgb(245, 158, 11), format!("drp:{}", n.drops));
                    }
                    ui.separator();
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
                            format!("REF LOCK ({:.0} dB)", snap.ref_snr_db)
                        } else {
                            "REF SEARCH...".into()
                        },
                    );
                }
            });
        });

        // Center Stage: Panafall Controls + Click-to-Tune Dual-Trace Spectrum + Waterfall
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Slider::new(&mut self.wf_floor_db, -110.0..=-30.0).text("Floor dB"));
                ui.add(egui::Slider::new(&mut self.wf_range_db, 20.0..=90.0).text("Range dB"));
                if ui.button("Auto-Fit").clicked() && !snap.spec_out.is_empty() {
                    let mut sorted = snap.spec_out.clone();
                    sorted.sort_by(|a, b| a.total_cmp(b));
                    let p15 = sorted[sorted.len() * 15 / 100];
                    self.wf_floor_db = (p15 - 6.0).clamp(-105.0, -35.0);
                    self.wf_range_db = 65.0;
                }
                let mut cw_chg = false;
                cw_chg |= ui.add(egui::Slider::new(&mut self.cw_offset_hz, -400.0..=400.0).text("CW Hz")).changed();
                cw_chg |= ui.add(egui::Slider::new(&mut self.cw_pitch_hz, 400.0..=900.0).text("Pitch")).changed();
                if cw_chg {
                    let _ = self.tx.send(WorkerCmd::SetCw {
                        offset_hz: self.cw_offset_hz,
                        pitch_hz: self.cw_pitch_hz,
                    });
                }
            });

            ui.separator();

            let avail = ui.available_size();
            let spec_h = (avail.y * 0.44).max(170.0);
            let (rect, s_resp) = ui.allocate_exact_size(egui::vec2(avail.x, spec_h), egui::Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(8, 12, 20));
            painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 42, 64)), egui::StrokeKind::Inside);

            let half_fs = (snap.rate_hz as f64) * 0.5;
            if s_resp.clicked() || s_resp.dragged() {
                if let Some(pos) = s_resp.interact_pointer_pos() {
                    let frac = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) as f64;
                    self.cw_offset_hz = (frac - 0.5) * (snap.rate_hz as f64);
                    let _ = self.tx.send(WorkerCmd::SetCw {
                        offset_hz: self.cw_offset_hz,
                        pitch_hz: self.cw_pitch_hz,
                    });
                }
            }

            for step in 1..4 {
                let y = rect.top() + rect.height() * (step as f32 / 4.0);
                painter.line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(20, 30, 48)),
                );
            }

            let x_for_hz = |hz: f64| {
                let frac = ((hz / half_fs.max(1.0)) * 0.5 + 0.5).clamp(0.0, 1.0) as f32;
                rect.left() + frac * rect.width()
            };
            let cw_x = x_for_hz(self.cw_offset_hz);
            painter.line_segment(
                [egui::pos2(cw_x, rect.top()), egui::pos2(cw_x, rect.bottom())],
                egui::Stroke::new(1.2_f32, egui::Color32::from_rgba_unmultiplied(56, 189, 248, 160)),
            );
            if self.ref_track {
                let rx = x_for_hz(self.ref_offset_hz);
                painter.line_segment(
                    [egui::pos2(rx, rect.top()), egui::pos2(rx, rect.bottom())],
                    egui::Stroke::new(1.2_f32, egui::Color32::from_rgba_unmultiplied(245, 158, 11, 180)),
                );
            }

            let draw_trace = |bins: &[f32], color: egui::Color32, width: f32| {
                if bins.len() < 2 {
                    return;
                }
                let pts: Vec<egui::Pos2> = bins
                    .iter()
                    .enumerate()
                    .map(|(i, &db)| {
                        let x = rect.left() + (i as f32 / (bins.len() - 1) as f32) * rect.width();
                        let norm = ((db - self.wf_floor_db) / self.wf_range_db.max(10.0)).clamp(0.0, 1.0);
                        let y = rect.bottom() - norm * rect.height();
                        egui::pos2(x, y)
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, egui::Stroke::new(width, color)));
            };
            draw_trace(&snap.spec_raw, egui::Color32::from_rgb(100, 116, 139), 1.3);
            draw_trace(&snap.spec_out, egui::Color32::from_rgb(56, 189, 248), 2.1);

            painter.text(
                egui::pos2(rect.left() + 8.0, rect.top() + 6.0),
                egui::Align2::LEFT_TOP,
                "GRAY: Radio A   CYAN: Phased Array   (Click to tune CW)",
                egui::FontId::monospace(10.0),
                egui::Color32::from_rgb(148, 163, 184),
            );

            ui.add_space(6.0);

            let wf_h = ui.available_height().max(140.0);
            let (wf_rect, _) = ui.allocate_exact_size(egui::vec2(avail.x, wf_h), egui::Sense::hover());
            let wf_p = ui.painter_at(wf_rect);
            wf_p.rect_filled(wf_rect, 6.0, egui::Color32::from_rgb(6, 9, 16));
            let rows = snap.waterfall.len().min(100);
            if rows > 0 {
                let row_h = (wf_rect.height() / rows as f32).max(1.5);
                for (r_idx, row) in snap.waterfall.iter().take(rows).enumerate() {
                    let y0 = wf_rect.top() + r_idx as f32 * row_h;
                    let step = (row.len() / 160).max(1);
                    let cols = row.len() / step;
                    let col_w = wf_rect.width() / cols.max(1) as f32;
                    for c in 0..cols {
                        let db = row[c * step];
                        let t = ((db - self.wf_floor_db) / self.wf_range_db.max(10.0)).clamp(0.0, 1.0);
                        let color = egui::Color32::from_rgb(
                            (t * t * 248.0) as u8,
                            ((t * 0.85 + 0.06) * 230.0) as u8,
                            (((0.12 + t * 0.88).sin() * (PI32 * 0.5)).min(1.0) * 245.0) as u8,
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

    fn settings_card(
        ui: &mut egui::Ui,
        kicker: &str,
        title: &str,
        add_body: impl FnOnce(&mut egui::Ui),
    ) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(15, 22, 36))
            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 42, 64)))
            .corner_radius(10.0)
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    egui::RichText::new(kicker)
                        .monospace()
                        .size(10.0)
                        .color(egui::Color32::from_rgb(20, 184, 166)),
                );
                ui.label(
                    egui::RichText::new(title)
                        .strong()
                        .size(15.5)
                        .color(egui::Color32::from_rgb(236, 243, 252)),
                );
                ui.add_space(8.0);
                add_body(ui);
            });
    }

    fn draw_settings_tab(&mut self, ctx: &egui::Context, snap: &SharedSnapshot) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(&ctx.style())
                    .fill(egui::Color32::from_rgb(9, 13, 22))
                    .inner_margin(egui::Margin::symmetric(22, 18)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(10.0, 9.0);
                    ui.columns_const(|[col0, col1, col2]| {
                        // ── Column 1: Radio Nodes & Array Geometry ──────────────────────────
                        col0.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        Self::settings_card(col0, "HARDWARE", &format!("Phased Array Nodes ({}-el)", snap.n_ant), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let scanning = self.scan_rx.is_some();
                                if ui
                                    .add_enabled(
                                        !scanning,
                                        egui::Button::new(if scanning { "Scanning..." } else { "Auto-Scan USB" }),
                                    )
                                    .on_hover_text("Probes USB serial ports with a Hiram HELLO handshake (skipping your Rig CAT port) and auto-connects all discovered RT-950 Pro nodes.")
                                    .clicked()
                                {
                                    let (stx, srx) = std::sync::mpsc::channel();
                                    let skip = if self.cat_cfg.serial_port.trim().is_empty() {
                                        None
                                    } else {
                                        Some(self.cat_cfg.serial_port.clone())
                                    };
                                    self.scan_rx = Some(srx);
                                    self.scan_status = "Probing USB ports for Hiram nodes...".into();
                                    thread::spawn(move || {
                                        let found = link::discover_hiram_nodes(skip.as_deref());
                                        let _ = stx.send(found);
                                    });
                                }
                                if ui.button("Connect Live").clicked() {
                                    let ports: Vec<String> = self
                                        .port_inputs
                                        .iter()
                                        .map(|s| s.trim())
                                        .filter(|s| !s.is_empty())
                                        .map(String::from)
                                        .collect();
                                    let _ = self.tx.send(WorkerCmd::ConnectLive(ports));
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Simulator:").color(egui::Color32::from_rgb(148, 163, 184)));
                                for n_sim in [2usize, 3, 4, 5, 8] {
                                    if ui.small_button(format!("Sim {n_sim}")).clicked() {
                                        let _ = self.tx.send(WorkerCmd::SetSim(n_sim));
                                    }
                                }
                            });
                            if !self.scan_status.is_empty() {
                                ui.colored_label(egui::Color32::from_rgb(56, 189, 248), &self.scan_status);
                            }

                            ui.add_space(4.0);
                            let col_w = ((ui.available_width() - 62.0) * 0.5).clamp(110.0, 220.0);
                            for row in 0..4 {
                                let i0 = row * 2;
                                let i1 = i0 + 1;
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(format!("R{}", i0 + 1)).monospace().strong());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.port_inputs[i0])
                                            .desired_width(col_w)
                                            .hint_text("/dev/ttyUSB* or tcp:"),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(egui::RichText::new(format!("R{}", i1 + 1)).monospace().strong());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.port_inputs[i1])
                                            .desired_width(col_w)
                                            .hint_text("/dev/ttyUSB* or tcp:"),
                                    );
                                });
                            }

                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Sample Rate:").color(egui::Color32::from_rgb(148, 163, 184)));
                                for r in [250u16, 500, 1000] {
                                    if ui.selectable_label(snap.rate_hz == r, format!("{r} sps")).clicked() {
                                        let _ = self.tx.send(WorkerCmd::SetRate(r));
                                    }
                                }
                            });

                            ui.add_space(4.0);
                            for (i, n) in snap.nodes.iter().enumerate() {
                                egui::Frame::new()
                                    .fill(egui::Color32::from_rgb(10, 15, 25))
                                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(24, 35, 54)))
                                    .corner_radius(6.0)
                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal_wrapped(|ui| {
                                            let title = match n.radio_id.as_deref() {
                                                Some(id) => format!("R{} {} ({})", i + 1, id, n.port),
                                                None => format!("R{} {}", i + 1, n.port),
                                            };
                                            ui.strong(title);
                                            if let Some(ref fw) = n.fw_build {
                                                let expected = ferrite_core::build();
                                                let ok = expected == "unknown" || fw == expected;
                                                let col = if ok {
                                                    egui::Color32::from_rgb(16, 185, 129)
                                                } else {
                                                    egui::Color32::from_rgb(245, 158, 11)
                                                };
                                                ui.colored_label(col, format!("fw:{fw}{}", if ok { "" } else { "!" }));
                                            }
                                            let pnt_col = if n.pnt_fix >= 2 {
                                                egui::Color32::from_rgb(16, 185, 129)
                                            } else {
                                                egui::Color32::from_rgb(245, 158, 11)
                                            };
                                            ui.colored_label(pnt_col, format!("PNT:{}({})", n.pnt_label(), n.pnt_sats));
                                            ui.colored_label(
                                                if n.agc_fixed { egui::Color32::from_rgb(16, 185, 129) } else { egui::Color32::from_rgb(245, 158, 11) },
                                                if n.agc_fixed { "FIX" } else { "AGC!" },
                                            );
                                            if n.clipped {
                                                ui.colored_label(egui::Color32::RED, format!("CLIP({})", n.clip_count));
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            ui.small(
                                                egui::RichText::new(format!(
                                                    "pkts:{}  drp:{}  rms:{:.2}  batt:{}%",
                                                    n.packets, n.drops, n.rms, n.batt_pct
                                                ))
                                                .color(egui::Color32::from_rgb(148, 163, 184)),
                                            );
                                            if i > 0 {
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    let mut is_aux = snap.noise_sense.get(i).copied().unwrap_or(false);
                                                    if ui
                                                        .checkbox(&mut is_aux, "Noise Sense")
                                                        .on_hover_text("Use this node strictly as a local Noise Sense (AUX) antenna (a_k=0) so MVDR subtracts house QRM without affecting beam steering or DOA.")
                                                        .changed()
                                                    {
                                                        let _ = self.tx.send(WorkerCmd::SetNoiseSense { idx: i, on: is_aux });
                                                    }
                                                });
                                            }
                                        });
                                    });
                            }
                        });

                        col0.add_space(14.0);
                        Self::settings_card(col0, "GEOMETRY", "Array Layout & Spacing", |ui| {
                            ui.horizontal(|ui| {
                                for lay in ArrayLayout::ALL {
                                    if ui.selectable_label(snap.layout == lay, lay.label()).clicked() {
                                        let _ = self.tx.send(WorkerCmd::SetLayout(lay));
                                    }
                                }
                            });
                            ui.add_space(4.0);
                            if snap.layout == ArrayLayout::Gps {
                                ui.horizontal(|ui| {
                                    let col = if snap.gps_ready {
                                        egui::Color32::from_rgb(16, 185, 129)
                                    } else {
                                        egui::Color32::from_rgb(245, 158, 11)
                                    };
                                    ui.colored_label(
                                        col,
                                        if snap.gps_ready && snap.mode_3d {
                                            format!("Surveyed span: {:.1} m, dZ: {:.1} m ({} epochs)", snap.effective_spacing_m, snap.effective_dz_m, snap.gps_epochs)
                                        } else if snap.gps_ready {
                                            format!("Surveyed span: {:.1} m ({} epochs)", snap.effective_spacing_m, snap.gps_epochs)
                                        } else {
                                            format!("Waiting for {}x GPS fix...", snap.n_ant)
                                        },
                                    );
                                    if ui.small_button("Reset Survey").clicked() {
                                        let _ = self.tx.send(WorkerCmd::ResetGps);
                                    }
                                });
                            } else if ui
                                .add(
                                    egui::Slider::new(&mut self.spacing_m, 0.1..=120.0)
                                        .logarithmic(true)
                                        .max_decimals(2)
                                        .text("Spacing (m)"),
                                )
                                .changed()
                            {
                                let _ = self.tx.send(WorkerCmd::SetAzimuth {
                                    steer_az_deg: self.steer_az_deg,
                                    null_az_deg: self.null_az_deg,
                                    spacing_m: self.spacing_m,
                                });
                            }

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);

                            if ui
                                .checkbox(&mut self.mode_3d, "Enable 3D Mode (Z-Axis / Elevation)")
                                .on_hover_text("Off by default for pure 2D testing & calibration. Enable to use Z heights (GPS altitude or manual overrides) and elevation steering/nulling.")
                                .changed()
                            {
                                let _ = self.tx.send(WorkerCmd::SetMode3d(self.mode_3d));
                            }

                            if self.mode_3d {
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.strong("Node Heights (Z)");
                                    if ui
                                        .small_button("Demo 60' Roof")
                                        .on_hover_text("Set even nodes to 0.0 m (ground) and odd nodes to 18.3 m (60 ft roof) for elevation testing.")
                                        .clicked()
                                    {
                                        for k in 0..snap.n_ant {
                                            let z = if k % 2 == 1 { 18.3 } else { 0.0 };
                                            if k < self.node_z_edits.len() {
                                                self.node_z_edits[k] = format!("{:.1}", z);
                                            }
                                            let _ = self.tx.send(WorkerCmd::SetNodeZ { idx: k, z_m: Some(z) });
                                        }
                                    }
                                    if ui.small_button("All Auto").clicked() {
                                        for k in 0..snap.n_ant {
                                            if k < self.node_z_edits.len() {
                                                self.node_z_edits[k].clear();
                                            }
                                            let _ = self.tx.send(WorkerCmd::SetNodeZ { idx: k, z_m: None });
                                        }
                                    }
                                });
                                if self.node_z_edits.len() < snap.n_ant {
                                    self.node_z_edits.resize(snap.n_ant, String::new());
                                }
                                for (k, n) in snap.nodes.iter().enumerate() {
                                    let ovr = snap.z_override_m.get(k).copied().flatten();
                                    let hdop_str = if n.hdop_x10 > 0 { format!("{:.1}", n.hdop_x10 as f32 * 0.1) } else { "-".to_string() };
                                    let alt_str = n.gps_alt_m.map(|a| format!("{:.1}m", a)).unwrap_or_else(|| "-".to_string());
                                    ui.horizontal(|ui| {
                                        let id_tag = n.radio_id.as_deref().map(|id| format!(" {id}")).unwrap_or_default();
                                        ui.monospace(format!("R{}{id_tag} z={:+.1}m", k + 1, n.z_m));
                                        ui.small(egui::RichText::new(format!("(GPS alt {alt_str}, HDOP {hdop_str})")).color(egui::Color32::from_rgb(148, 163, 184)));
                                        ui.add(egui::TextEdit::singleline(&mut self.node_z_edits[k]).hint_text("m").desired_width(48.0));
                                        if ui.small_button("Set").clicked() {
                                            if let Ok(z) = self.node_z_edits[k].trim().parse::<f64>() {
                                                let _ = self.tx.send(WorkerCmd::SetNodeZ { idx: k, z_m: Some(z) });
                                            }
                                        }
                                        if ovr.is_some() && ui.small_button("Auto").clicked() {
                                            self.node_z_edits[k].clear();
                                            let _ = self.tx.send(WorkerCmd::SetNodeZ { idx: k, z_m: None });
                                        }
                                    });
                                }
                            }
                        });

                        // ── Column 2: Reference Beacon & Rig CAT ────────────────────────────
                        col1.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        Self::settings_card(col1, "PHASE LOCK", "Reference Beacon & Geometry", |ui| {
                            let mut r_chg = false;
                            r_chg |= ui
                                .checkbox(&mut self.ref_track, "Enable Ref Beacon Phase-Lock Tracker")
                                .on_hover_text("Track a shared carrier in the passband (e.g. HackRF GPSDO beacon) to cancel crystal drift between radios.")
                                .changed();
                            if self.ref_track {
                                r_chg |= ui
                                    .add(egui::Slider::new(&mut self.ref_offset_hz, -400.0..=400.0).text("Ref Offset (Hz)"))
                                    .on_hover_text("Passband offset (Hz) where your reference beacon carrier sits (amber marker on the spectrum).")
                                    .changed();
                            }
                            if r_chg {
                                let _ = self.tx.send(WorkerCmd::SetRef {
                                    track: self.ref_track,
                                    offset_hz: self.ref_offset_hz,
                                });
                            }

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);

                            let mut b_chg = false;
                            egui::ComboBox::from_label("Beacon TX")
                                .selected_text(self.beacon_cfg.kind.label())
                                .show_ui(ui, |ui| {
                                    for k in BeaconKind::ALL {
                                        if ui.selectable_value(&mut self.beacon_cfg.kind, k, k.label()).changed() {
                                            b_chg = true;
                                        }
                                    }
                                });
                            match self.beacon_cfg.kind {
                                BeaconKind::External => {
                                    ui.small(
                                        egui::RichText::new("Uses an external oscillator or on-air carrier (WWV/CHU/AM). No local TX.")
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                    );
                                }
                                BeaconKind::HackRf => {
                                    ui.add(egui::Slider::new(&mut self.beacon_cfg.hackrf_vga_db, 0..=47).text("TX VGA dB"));
                                    let mut ppm = self.beacon_cfg.hackrf_ppm_x10 as f32 * 0.1;
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut ppm, -50.0..=50.0)
                                                .step_by(0.1)
                                                .text("Crystal ppm"),
                                        )
                                        .changed()
                                    {
                                        self.beacon_cfg.hackrf_ppm_x10 = (ppm * 10.0).round() as i16;
                                    }
                                    ui.small(
                                        egui::RichText::new("Flea-power CW carrier via hackrf_transfer (-a 0). Set Crystal ppm on VHF/UHF (e.g. -12.4).")
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                    );
                                }
                                BeaconKind::HamlibRigctld => {
                                    ui.horizontal(|ui| {
                                        ui.label("Beacon rigctld:");
                                        ui.add(egui::TextEdit::singleline(&mut self.beacon_cfg.hamlib_addr).desired_width(150.0));
                                    });
                                }
                                BeaconKind::DirectSerialTs480 => {
                                    ui.horizontal(|ui| {
                                        ui.label("Port:");
                                        ui.add(egui::TextEdit::singleline(&mut self.beacon_cfg.serial_port).desired_width(130.0));
                                        ui.label("Baud:");
                                        ui.add(egui::DragValue::new(&mut self.beacon_cfg.serial_baud).range(4800..=230400));
                                    });
                                }
                                BeaconKind::Rt950Pro => {
                                    ui.horizontal(|ui| {
                                        ui.label("Radio Port:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.beacon_cfg.rt950_port)
                                                .hint_text("/dev/cu.usbserial-... or tcp:127.0.0.1:7300")
                                                .desired_width(190.0),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        if ui
                                            .checkbox(&mut self.beacon_cfg.rt950_flea_only, "Flea-only (DAC2=0V)")
                                            .changed()
                                        {
                                            b_chg = true;
                                        }
                                        if ui
                                            .checkbox(&mut self.beacon_cfg.harmonic_3x_below_18m, "40m/60m 3x Harm")
                                            .on_hover_text("Below 18 MHz, transmits at 3×f (e.g. 21.222 MHz for 40m) to phase-lock SI4732 via its 3rd harmonic!")
                                            .changed()
                                        {
                                            b_chg = true;
                                        }
                                    });
                                    if !self.beacon_cfg.rt950_flea_only {
                                        ui.add(
                                            egui::Slider::new(&mut self.beacon_cfg.rt950_pa_dac, 0..=64)
                                                .text("PA DAC"),
                                        );
                                    }
                                    ui.small(
                                        egui::RichText::new("Sub-Hz CDCSS+REG_40 carrier on a spare RT-950 Pro (17m-70cm + 40m 3x). Zero HackRF/QMX needed.")
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                    );
                                }
                            }
                            const BEACON_TIP: &str = "Flea-power best practice: transmit into a 50 ohm dummy load (or 20-30 dB attenuator + short stub) at the minimum level needed for ~15-20 dB REF LOCK SNR. US FCC Part 15 (§ 15.209) limits unlicensed 1.705-30 MHz radiation to 30 uV/m at 30 m (~microwatts); never radiate an unidentified continuous carrier above Part 15 limits.";
                            if self.beacon_cfg.kind != BeaconKind::External {
                                ui.horizontal(|ui| {
                                    if ui
                                        .checkbox(&mut self.beacon_cfg.enabled, "Enable Beacon TX")
                                        .on_hover_text(BEACON_TIP)
                                        .changed()
                                    {
                                        b_chg = true;
                                    }
                                    let beacon_dirty = self.beacon_cfg != self.applied_beacon_cfg;
                                    if ui
                                        .add_enabled(beacon_dirty, egui::Button::new("Apply Beacon"))
                                        .on_hover_text(BEACON_TIP)
                                        .clicked()
                                        || b_chg
                                    {
                                        self.applied_beacon_cfg = self.beacon_cfg.clone();
                                        let _ = self.tx.send(WorkerCmd::SetBeacon(self.beacon_cfg.clone()));
                                    }
                                });
                            } else if b_chg {
                                self.beacon_cfg.enabled = false;
                                self.applied_beacon_cfg = self.beacon_cfg.clone();
                                let _ = self.tx.send(WorkerCmd::SetBeacon(self.beacon_cfg.clone()));
                            }
                            ui.small(egui::RichText::new(&snap.beacon_status).color(egui::Color32::from_rgb(148, 163, 184)));

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);

                            // Round-Robin Self-Calibrating Array (17m-70cm)
                            ui.strong("Round-Robin Auto-Cal (17m-70cm)");
                            ui.horizontal(|ui| {
                                if !snap.autocal_active {
                                    if ui
                                        .add_enabled(snap.freq_hz >= 18_000_000 && snap.n_ant >= 2, egui::Button::new("Run Auto-Cal"))
                                        .on_hover_text("Keys each RT-950 Pro for 350 ms at flea power (DAC2=0V) while all other nodes measure reciprocal coupling phase.")
                                        .clicked()
                                    {
                                        let _ = self.tx.send(WorkerCmd::StartAutoCal);
                                    }
                                } else if ui.button("Cancel Auto-Cal").clicked() {
                                    let _ = self.tx.send(WorkerCmd::CancelAutoCal);
                                }
                                let in_hf_hi = (18_000_000..30_000_000).contains(&snap.freq_hz);
                                if ui
                                    .add_enabled(in_hf_hi && !snap.autocal_active, egui::Button::new("HF Pre-Align (<1 Hz)"))
                                    .on_hover_text("Pulses each node's internal 26 MHz BK4829 crystal into its SI4732 (PA-off, zero RF, zero relay click) on 17m-10m.")
                                    .clicked()
                                {
                                    let _ = self.tx.send(WorkerCmd::HfPreAlign);
                                }
                            });
                            ui.small(egui::RichText::new(&snap.autocal_status).color(egui::Color32::from_rgb(148, 163, 184)));

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);

                            // Closed-Loop Coherent TX Beamforming
                            ui.strong("Coherent TX Beamforming (REG_40 Loop)");
                            let mut txb_chg = false;
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut self.tx_beam_cfg.enabled, "Enable Coherent TX").changed() {
                                    self.tx_beam_cfg.freq_hz = snap.freq_hz.max(18_000_000);
                                    self.tx_beam_cfg.steer_az_deg = snap.steer_az_deg;
                                    self.tx_beam_cfg.steer_el_deg = snap.steer_el_deg;
                                    txb_chg = true;
                                }
                                if ui.checkbox(&mut self.tx_beam_cfg.flea_only, "Flea (DAC2=0V)").changed() {
                                    txb_chg = true;
                                }
                            });
                            if ui
                                .add(egui::Slider::new(&mut self.tx_beam_cfg.steer_az_deg, 0.0..=360.0).text("TX Az°"))
                                .changed()
                            {
                                txb_chg = true;
                            }
                            if !self.tx_beam_cfg.flea_only
                                && ui.add(egui::Slider::new(&mut self.tx_beam_cfg.pa_dac, 0..=64).text("TX PA")).changed()
                            {
                                txb_chg = true;
                            }
                            if txb_chg {
                                let _ = self.tx.send(WorkerCmd::SetTxBeam(self.tx_beam_cfg.clone()));
                            }
                            ui.small(
                                egui::RichText::new(&snap.tx_beam_status.summary).color(if snap.tx_beam_status.locked {
                                    egui::Color32::from_rgb(74, 222, 128)
                                } else {
                                    egui::Color32::from_rgb(148, 163, 184)
                                }),
                            );

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);

                            ui.strong("Off-Center Beacon Position");
                            ui.small(
                                egui::RichText::new("Optional: enter beacon offset (m) or GPS lat/lon to subtract propagation phase.")
                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                            );
                            ui.horizontal(|ui| {
                                ui.label("E(m):");
                                ui.add(egui::TextEdit::singleline(&mut self.beacon_east_edit).desired_width(48.0));
                                ui.label("N(m):");
                                ui.add(egui::TextEdit::singleline(&mut self.beacon_north_edit).desired_width(48.0));
                                if snap.mode_3d {
                                    ui.label("Z(m):");
                                    ui.add(egui::TextEdit::singleline(&mut self.beacon_up_edit).desired_width(42.0));
                                }
                                if ui.small_button("Set XY").clicked() {
                                    if let (Ok(e), Ok(n)) = (self.beacon_east_edit.trim().parse::<f64>(), self.beacon_north_edit.trim().parse::<f64>()) {
                                        let u = if snap.mode_3d { self.beacon_up_edit.trim().parse::<f64>().unwrap_or(0.0) } else { 0.0 };
                                        let _ = self.tx.send(WorkerCmd::SetBeaconPos { xyz: Some((e, n, u)), lat_lon_alt: None });
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Lat: ");
                                ui.add(egui::TextEdit::singleline(&mut self.beacon_lat_edit).desired_width(68.0));
                                ui.label("Lon:");
                                ui.add(egui::TextEdit::singleline(&mut self.beacon_lon_edit).desired_width(68.0));
                                if snap.mode_3d {
                                    ui.label("Alt:");
                                    ui.add(egui::TextEdit::singleline(&mut self.beacon_alt_edit).desired_width(46.0));
                                }
                                if ui.small_button("Set GPS").clicked() {
                                    if let (Ok(lat), Ok(lon)) = (self.beacon_lat_edit.trim().parse::<f64>(), self.beacon_lon_edit.trim().parse::<f64>()) {
                                        let alt = if snap.mode_3d { self.beacon_alt_edit.trim().parse::<f64>().ok() } else { None };
                                        let _ = self.tx.send(WorkerCmd::SetBeaconPos { xyz: None, lat_lon_alt: Some((lat, lon, alt)) });
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                let lbl = match snap.beacon_xyz {
                                    Some((bx, by, bz)) if snap.mode_3d => format!("Offset: E {:+.1}m, N {:+.1}m, Z {:+.1}m", bx, by, bz),
                                    Some((bx, by, _)) => format!("Offset: E {:+.1}m, N {:+.1}m", bx, by),
                                    None => "Offset: Centered (0, 0)".to_string(),
                                };
                                ui.small(egui::RichText::new(lbl).color(egui::Color32::from_rgb(148, 163, 184)));
                                if snap.beacon_xyz.is_some() && ui.small_button("Clear").clicked() {
                                    self.beacon_east_edit.clear();
                                    self.beacon_north_edit.clear();
                                    self.beacon_up_edit.clear();
                                    self.beacon_lat_edit.clear();
                                    self.beacon_lon_edit.clear();
                                    self.beacon_alt_edit.clear();
                                    let _ = self.tx.send(WorkerCmd::SetBeaconPos { xyz: None, lat_lon_alt: None });
                                }
                            });
                        });

                        col1.add_space(14.0);
                        Self::settings_card(col1, "RIG CONTROL", "Main Rig CAT VFO Tracking", |ui| {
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
                                CatBackendKind::Off => {
                                    ui.small(
                                        egui::RichText::new("CAT is off — tune frequency directly from the top bar on Operate.")
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                    );
                                }
                                CatBackendKind::HamlibRigctld => {
                                    ui.horizontal(|ui| {
                                        ui.label("rigctld addr:");
                                        ui.add(egui::TextEdit::singleline(&mut self.cat_cfg.addr).desired_width(150.0));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Spawn model:");
                                        ui.add(egui::TextEdit::singleline(&mut self.cat_cfg.rig_model).desired_width(90.0));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Serial port:");
                                        ui.add(egui::TextEdit::singleline(&mut self.cat_cfg.serial_port).desired_width(150.0));
                                    });
                                }
                                CatBackendKind::DirectSerialTs480 => {
                                    ui.horizontal(|ui| {
                                        ui.label("CAT Port:");
                                        ui.add(egui::TextEdit::singleline(&mut self.cat_cfg.serial_port).desired_width(150.0));
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Baud:");
                                        ui.add(egui::DragValue::new(&mut self.cat_cfg.serial_baud).range(4800..=230400));
                                    });
                                }
                                CatBackendKind::TciWebSocket => {
                                    ui.horizontal(|ui| {
                                        ui.label("TCI URL:");
                                        ui.add(egui::TextEdit::singleline(&mut self.cat_cfg.addr).desired_width(180.0));
                                    });
                                }
                            }
                            ui.checkbox(&mut self.cat_cfg.mute_on_tx, "Auto-mute audio on CAT TX");
                            ui.horizontal(|ui| {
                                let cat_dirty = self.cat_cfg != self.applied_cat_cfg;
                                if ui
                                    .add_enabled(cat_dirty, egui::Button::new("Apply CAT Settings"))
                                    .clicked()
                                    || cat_changed
                                {
                                    self.applied_cat_cfg = self.cat_cfg.clone();
                                    let _ = self.tx.send(WorkerCmd::SetCat(self.cat_cfg.clone()));
                                }
                                let cat_col = if snap.cat.tx_active {
                                    egui::Color32::from_rgb(245, 158, 11)
                                } else if snap.cat.connected {
                                    egui::Color32::from_rgb(16, 185, 129)
                                } else {
                                    egui::Color32::from_rgb(148, 163, 184)
                                };
                                ui.colored_label(cat_col, &snap.cat.status);
                            });
                        });

                        // ── Column 3: Stereo Audio & Mobile Walk-Test Logger ────────────────
                        col2.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        Self::settings_card(col2, "AUDIO MIXER", "Stereo Radio & Output Devices", |ui| {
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
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if self.audio.is_running() {
                                    if ui.button("Apply / Restart").clicked() {
                                        if let Err(e) = self.audio.start(Some(&self.selected_input), Some(&self.selected_output)) {
                                            self.audio.status = e;
                                        }
                                    }
                                    if ui.button("Release Device").clicked() {
                                        self.audio.stop();
                                    }
                                } else if ui.button("Start Audio Engine").clicked() {
                                    self.audio.shared.muted.store(false, std::sync::atomic::Ordering::Relaxed);
                                    if let Err(e) = self.audio.start(Some(&self.selected_input), Some(&self.selected_output)) {
                                        self.audio.status = e;
                                    }
                                }
                            });
                            ui.small(egui::RichText::new(&self.audio.status).color(egui::Color32::from_rgb(148, 163, 184)));
                            ui.add_space(4.0);
                            ui.small(
                                egui::RichText::new("Ear routing (Split L/R, Mix, Array, Rig) and gain sliders stay on the Operate bottom bar.")
                                    .color(egui::Color32::from_rgb(100, 116, 139)),
                            );
                        });

                        col2.add_space(14.0);
                        Self::settings_card(col2, "CHARACTERIZATION", "Mobile Walk-Test Logger", |ui| {
                            ui.small(
                                egui::RichText::new("Open on your iPhone 15 Pro or Android (use Tailscale HTTPS for iOS GPS) to log KX2 / HackRF range points with GPS truth:")
                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                            );
                            egui::Frame::new()
                                .fill(egui::Color32::from_rgb(8, 12, 20))
                                .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 42, 64)))
                                .corner_radius(6.0)
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(
                                        egui::RichText::new(format!("http://<this-host>:{}/walk", self.walk_port))
                                            .monospace()
                                            .color(egui::Color32::from_rgb(56, 189, 248)),
                                    );
                                });
                            ui.add_space(4.0);
                            if let Ok(mut ws) = self.walk_store.try_lock() {
                                ui.horizontal(|ui| {
                                    ui.strong(format!("Logged points: {}", ws.points.len()));
                                    if !ws.points.is_empty() && ui.small_button("Clear Walk Log").clicked() {
                                        ws.points.clear();
                                        let _ = std::fs::write(&ws.csv_path, ws.to_csv());
                                    }
                                });
                                ui.small(
                                    egui::RichText::new(format!("Auto-saved CSV: {}", ws.csv_path))
                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                );
                            }
                        });
                    });
                });
            });
    }
}

impl eframe::App for HiramPhasedApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(50));
        let snap = self.shared.lock().unwrap().clone();

        if let Some(rx) = &self.scan_rx {
            if let Ok(found) = rx.try_recv() {
                self.scan_rx = None;
                for slot in &mut self.port_inputs {
                    slot.clear();
                }
                for (i, p) in found.iter().take(8).enumerate() {
                    self.port_inputs[i] = p.clone();
                }
                if found.is_empty() {
                    self.scan_status = "No Hiram nodes found on USB".into();
                } else {
                    self.scan_status = format!("Found {} Hiram node(s) — connecting...", found.len());
                    let _ = self.tx.send(WorkerCmd::ConnectLive(found));
                }
            }
        }

        self.draw_top_bar(ctx, &snap);
        match self.tab {
            AppTab::Operate => self.draw_operate_tab(ctx, &snap),
            AppTab::Settings => self.draw_settings_tab(ctx, &snap),
        }
    }
}

fn main() -> eframe::Result<()> {
    let mut cli = Cli::parse();
    // Support both `--ports a b` and `--ports a,b`
    cli.ports = cli
        .ports
        .into_iter()
        .flat_map(|s| s.split(',').map(|p| p.trim().to_string()).collect::<Vec<_>>())
        .filter(|s| !s.is_empty())
        .collect();
    if cli.auto && cli.ports.is_empty() {
        cli.ports = link::discover_hiram_nodes(None);
    }
    let init_n = if cli.ports.is_empty() {
        cli.sim_radios.clamp(2, 4)
    } else {
        cli.ports.len().clamp(1, 8)
    };
    let init_dsp = PhasedDsp::new(init_n);
    let shared = Arc::new(Mutex::new(SharedSnapshot {
        n_ant: init_n,
        noise_sense: vec![false; init_n],
        freq_hz: cli.freq,
        rate_hz: cli.rate,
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
        effective_spacing_m: init_dsp.effective_spacing_m(),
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
        floor_delta_db: 0.0,
        pattern_db: [0.0; 72],
        rdf_norm: [0.0; 72],
        el_pattern_db: [0.0; 19],
        el_rdf_norm: [0.0; 19],
        nodes: make_sim_nodes(init_n),
        spec_raw: Vec::new(),
        spec_out: Vec::new(),
        waterfall: VecDeque::new(),
        cat: CatReading::default(),
        beacon_status: "Beacon: External / Off".to_string(),
        autocal_active: false,
        autocal_status: "Auto-Cal: Idle".to_string(),
        tx_beam_active: false,
        tx_beam_status: tx_beam::TxBeamStatus::default(),
    }));

    let audio = AudioEngine::new();
    let walk_store = walk::WalkStore::new("hiram_walk_log.csv".to_string());
    walk::spawn_walk_server(cli.walk_port, walk_store.clone());
    let tci_hub = tci_server::TciHub::new(cli.tci_port);
    let tx = spawn_worker(
        &cli,
        shared.clone(),
        audio.shared.clone(),
        walk_store.clone(),
        tci_hub.clone(),
    );
    let bound_tci = tci_server::spawn_tci_server(tci_hub.clone(), tx.clone(), shared.clone());

    if cli.headless {
        let port_s = bound_tci
            .map(|p| format!("ws://0.0.0.0:{p}"))
            .unwrap_or_else(|| "disabled".to_string());
        eprintln!(
            "[hiram-phased] Headless TCI array server running (TCI={port_s}, nodes={}, freq={} Hz). Press Ctrl-C to stop.",
            init_n, cli.freq
        );
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }

    let native_opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Hiram Phased RX — N-Element HF Array, CAT & Stereo Mixer")
            .with_inner_size([1360.0, 840.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Hiram Phased RX",
        native_opts,
        Box::new(move |cc| {
            cc.egui_ctx.options_mut(|o| o.theme_preference = egui::ThemePreference::Dark);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(HiramPhasedApp::new(&cli, tx, shared, walk_store, audio)))
        }),
    )
}
