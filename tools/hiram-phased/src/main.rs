//! Hiram Phased RX — Cross-Platform Native Rust TCI 1.9 Phased-Array Console.
//!
//! Connects over a single standardized TCI 1.9 WebSocket (`ws://192.168.4.1:50001` or
//! `ws://hiram-array.local:50001`) to any Hiram Phased-Array Hub (XIAO ESP32-S3 Hub or
//! Android Hub), providing:
//! - TCI Hub URL selector + quick presets (`Field AP`, `Lab mDNS`)
//! - Dual-Trace Spectrum + Scrolling Waterfall (Panafall)
//! - Interactive 360° Polar Pattern & Capon RDF Radar + 0–90° Elevation Slice + 2D Element Map
//! - Full operating modes (`MRC Max SNR`, `Auto-Null MVDR`, `Steer+Null MVDR`, `Beam Steer DAS`,
//!   `Manual NCC-2` Phase/Gain sliders, `Radio A/B`) & one-click Array Calibration
//! - Stereo Main-Rig + Phased-Array `cpal` Audio Mixer & Main-Rig CAT VFO Tracking

mod audio;
mod cat;
mod tci_client;

use std::f32::consts::PI as PI32;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use audio::{AudioEngine, AudioRouting};
use cat::{CatBackendKind, CatConfig};
use clap::Parser;
use eframe::egui;
use tci_client::{spawn_tci_worker, ArrayState, TciCmd};

#[derive(Parser, Debug)]
#[command(name = "hiram-phased", about = "Hiram Phased-Array TCI 1.9 Desktop Console")]
struct Cli {
    /// TCI 1.9 WebSocket URL of the Hiram Array Hub (e.g. ws://192.168.4.1:50001 or ws://hiram-array.local:50001)
    #[arg(long, default_value = "ws://192.168.4.1:50001")]
    tci: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppTab {
    Operate,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragTarget {
    Beam,
    Null,
}

struct HiramTciConsole {
    tab: AppTab,
    tx: Sender<TciCmd>,
    state: Arc<Mutex<ArrayState>>,
    audio: AudioEngine,
    tci_url_edit: String,
    freq_khz_edit: String,
    last_synced_freq: u32,
    manual_phase: f64,
    manual_gain: f64,
    spacing_edit: f64,
    spec_floor_db: f32,
    spec_range_db: f32,
    drag_target: DragTarget,
    input_devices: Vec<String>,
    output_devices: Vec<String>,
    selected_input: String,
    selected_output: String,
    cat_cfg: CatConfig,
    applied_cat_cfg: CatConfig,
}

impl HiramTciConsole {
    fn new(
        initial_url: String,
        tx: Sender<TciCmd>,
        state: Arc<Mutex<ArrayState>>,
        audio: AudioEngine,
    ) -> Self {
        let mut input_devices = vec!["(None — Array Only)".to_string()];
        input_devices.extend(audio::list_input_devices());
        let mut output_devices = vec!["(Default)".to_string()];
        output_devices.extend(audio::list_output_devices());
        Self {
            tab: AppTab::Operate,
            tx,
            state,
            audio,
            tci_url_edit: initial_url,
            freq_khz_edit: "14074.0".to_string(),
            last_synced_freq: 14_074_000,
            manual_phase: 0.0,
            manual_gain: 0.0,
            spacing_edit: 40.0,
            spec_floor_db: -90.0,
            spec_range_db: 65.0,
            drag_target: DragTarget::Beam,
            selected_input: input_devices[0].clone(),
            selected_output: output_devices[0].clone(),
            input_devices,
            output_devices,
            cat_cfg: CatConfig::default(),
            applied_cat_cfg: CatConfig::default(),
        }
    }

    fn draw_top_bar(&mut self, ctx: &egui::Context, snap: &ArrayState) {
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("HIRAM PHASED RX")
                        .strong()
                        .size(16.0)
                        .color(egui::Color32::from_rgb(245, 183, 49)),
                );
                ui.separator();

                let (badge_txt, badge_col) = if snap.connected {
                    (
                        format!("TCI: {}", snap.device_name),
                        egui::Color32::from_rgb(16, 185, 129),
                    )
                } else {
                    (snap.conn_status.clone(), egui::Color32::from_rgb(245, 158, 11))
                };
                ui.colored_label(badge_col, badge_txt);
                if snap.connected {
                    ui.separator();
                    let (h_txt, h_col) = match snap.health.as_str() {
                        "ok" => ("Array OK · Cal ✓", egui::Color32::from_rgb(16, 185, 129)),
                        "warn" => ("Check Nodes / Batt", egui::Color32::from_rgb(245, 158, 11)),
                        "sim" => ("Simulator", egui::Color32::from_rgb(245, 158, 11)),
                        "beacon" => ("Cal Beacon", egui::Color32::from_rgb(245, 158, 11)),
                        _ => ("Online · Uncal", egui::Color32::from_rgb(148, 163, 184)),
                    };
                    ui.colored_label(h_col, h_txt);
                    if snap.flea_on {
                        let (b_txt, b_col) = if snap.ref_locked {
                            (
                                format!("Beacon 0V · +{:.0} dB", snap.ref_snr_db.max(0.0)),
                                egui::Color32::from_rgb(16, 185, 129),
                            )
                        } else {
                            (
                                "Beacon 0V · No Sig".to_string(),
                                egui::Color32::from_rgb(245, 158, 11),
                            )
                        };
                        ui.colored_label(b_col, b_txt);
                    }
                }
                ui.separator();

                ui.label("TCI URL:");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.tci_url_edit)
                        .desired_width(210.0)
                        .hint_text("ws://192.168.4.1:50001"),
                );
                if ui.button("Connect").clicked()
                    || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    let _ = self.tx.send(TciCmd::Connect(self.tci_url_edit.clone()));
                }
                if ui.small_button("Field AP").on_hover_text("ws://192.168.4.1:50001").clicked() {
                    self.tci_url_edit = "ws://192.168.4.1:50001".into();
                    let _ = self.tx.send(TciCmd::Connect(self.tci_url_edit.clone()));
                }
                if ui.small_button("Lab mDNS").on_hover_text("ws://hiram-array.local:50001").clicked() {
                    self.tci_url_edit = "ws://hiram-array.local:50001".into();
                    let _ = self.tx.send(TciCmd::Connect(self.tci_url_edit.clone()));
                }
                if snap.connected && ui.small_button("Disconnect").clicked() {
                    let _ = self.tx.send(TciCmd::Disconnect);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.selectable_value(&mut self.tab, AppTab::Settings, "Settings & CAT");
                    ui.selectable_value(&mut self.tab, AppTab::Operate, "Operate");
                });
            });
        });
    }

    fn draw_operate(&mut self, ctx: &egui::Context, snap: &ArrayState) {
        if snap.freq_hz != self.last_synced_freq {
            self.last_synced_freq = snap.freq_hz;
            self.freq_khz_edit = format!("{:.1}", snap.freq_hz as f64 / 1000.0);
        }

        // Left Panel: VFO, Modes, Calibration, Nodes, Stereo Audio Mixer
        egui::SidePanel::left("left_panel")
            .default_width(290.0)
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong("VFO & Telemetry");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.monospace(format!("{:.0} dBm", snap.smeter_dbm));
                            });
                        });
                        ui.horizontal(|ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.freq_khz_edit)
                                    .desired_width(115.0)
                                    .font(egui::TextStyle::Monospace),
                            );
                            ui.label("kHz");
                            if ui.button("Tune").clicked()
                                || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                            {
                                if let Ok(khz) = self.freq_khz_edit.trim().parse::<f64>() {
                                    if khz >= 100.0 {
                                        let _ = self.tx.send(TciCmd::Tune((khz * 1000.0).round() as u32));
                                    }
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (lbl, khz) in [("160m", 1825), ("80m", 3573), ("40m", 7074), ("20m", 14074), ("10m", 28074)] {
                                if ui.small_button(lbl).clicked() {
                                    let _ = self.tx.send(TciCmd::Tune(khz * 1000));
                                }
                            }
                            egui::ComboBox::from_id_salt("mod_sel")
                                .width(56.0)
                                .selected_text(snap.modulation.to_ascii_uppercase())
                                .show_ui(ui, |ui| {
                                    for m in ["usb", "lsb", "cw", "am"] {
                                        if ui.selectable_label(snap.modulation == m, m.to_ascii_uppercase()).clicked() {
                                            let _ = self.tx.send(TciCmd::SetModulation(m.into()));
                                        }
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            ui.label("Floor Δ:");
                            ui.monospace(format!("{:+.1} dB", snap.floor_delta_db));
                            ui.separator();
                            ui.label("RDF Az:");
                            ui.monospace(
                                snap.sig_az_deg
                                    .map(|a| format!("{a:.0}°"))
                                    .unwrap_or_else(|| "-".into()),
                            );
                        });
                        ui.horizontal(|ui| {
                            if ui.button("Calibrate Array").clicked() {
                                let _ = self.tx.send(TciCmd::Cal("start".into()));
                            }
                            if ui.button("Clear Cal").clicked() {
                                let _ = self.tx.send(TciCmd::Cal("clear".into()));
                            }
                            let mut m3d = snap.mode_3d;
                            if ui.checkbox(&mut m3d, "3D").changed() {
                                let _ = self.tx.send(TciCmd::Set3d(m3d));
                            }
                        });
                        ui.small(format!("Cal: {}", snap.cal_status));
                    });

                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.strong("Operating Mode");
                        let modes = [
                            ("mrc_cursor", "MRC (Max SNR)"),
                            ("auto_null", "Auto-Null MVDR"),
                            ("steer_null", "Steer+Null MVDR"),
                            ("mrc_az", "Beam Steer DAS"),
                            ("manual", "Manual NCC-2"),
                            ("radio_a", "Radio A"),
                            ("radio_b", "Radio B"),
                        ];
                        egui::Grid::new("modes_grid").num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
                            for (idx, (id, lbl)) in modes.iter().enumerate() {
                                let active = snap.mode == *id;
                                if ui.selectable_label(active, *lbl).clicked() {
                                    let _ = self.tx.send(TciCmd::SetMode((*id).into()));
                                }
                                if idx % 2 == 1 {
                                    ui.end_row();
                                }
                            }
                        });
                        ui.add_space(4.0);
                        let mut changed_manual = false;
                        changed_manual |= ui
                            .add(egui::Slider::new(&mut self.manual_phase, -180.0..=180.0).text("Phase°"))
                            .changed();
                        changed_manual |= ui
                            .add(egui::Slider::new(&mut self.manual_gain, -24.0..=24.0).text("Gain dB"))
                            .changed();
                        if changed_manual {
                            let _ = self.tx.send(TciCmd::Manual {
                                phase_deg: self.manual_phase,
                                gain_db: self.manual_gain,
                            });
                        }
                    });

                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.strong(format!("Phased Nodes ({})", snap.nodes.len()));
                        if snap.nodes.is_empty() {
                            ui.small("Waiting for Hub node telemetry...");
                        } else {
                            egui::Grid::new("nodes_tbl").striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
                                ui.strong("Node");
                                ui.strong("ID");
                                ui.strong("Pkts");
                                ui.strong("Drop");
                                ui.strong("Batt");
                                ui.end_row();
                                for n in &snap.nodes {
                                    ui.monospace(&n.label).on_hover_text(&n.endpoint);
                                    ui.monospace(&n.uid);
                                    ui.monospace(format!("{}", n.packets));
                                    ui.monospace(format!("{}", n.drops));
                                    ui.monospace(format!("{}%", n.batt_pct));
                                    ui.end_row();
                                }
                            });
                        }
                    });

                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.strong("Stereo Rig + Array Audio Mixer");
                        ui.horizontal(|ui| {
                            if self.audio.is_running() {
                                if ui.button("Stop Audio").clicked() {
                                    self.audio.stop();
                                }
                            } else if ui.button("Start Audio").clicked() {
                                let in_sel = (self.selected_input != "(None — Array Only)")
                                    .then_some(self.selected_input.as_str());
                                let out_sel = Some(self.selected_output.as_str());
                                let _ = self.audio.start(in_sel, out_sel);
                                let _ = self.tx.send(TciCmd::SetAudioStream(true));
                            }
                            let mut muted = self.audio.shared.muted.load(std::sync::atomic::Ordering::Relaxed);
                            if ui.checkbox(&mut muted, "Mute").changed() {
                                self.audio.shared.muted.store(muted, std::sync::atomic::Ordering::Relaxed);
                            }
                        });
                        let cur_r = AudioRouting::from_u8(
                            self.audio.shared.routing.load(std::sync::atomic::Ordering::Relaxed),
                        );
                        egui::ComboBox::from_id_salt("audio_routing")
                            .selected_text(cur_r.label())
                            .show_ui(ui, |ui| {
                                for r in AudioRouting::ALL {
                                    if ui.selectable_label(cur_r == r, r.label()).clicked() {
                                        self.audio.shared.set_routing(r);
                                    }
                                }
                            });
                        let mut g_arr = f32::from_bits(
                            self.audio.shared.array_gain.load(std::sync::atomic::Ordering::Relaxed),
                        );
                        if ui.add(egui::Slider::new(&mut g_arr, 0.0..=2.5).text("Array Gain")).changed() {
                            self.audio.shared.set_array_gain(g_arr);
                        }
                        let mut g_rig = f32::from_bits(
                            self.audio.shared.rig_gain.load(std::sync::atomic::Ordering::Relaxed),
                        );
                        if ui.add(egui::Slider::new(&mut g_rig, 0.0..=2.5).text("Rig Gain")).changed() {
                            self.audio.shared.set_rig_gain(g_rig);
                        }
                        let (pk_l, pk_r) = self.audio.shared.peaks();
                        ui.add(egui::ProgressBar::new(pk_l.clamp(0.0, 1.0)).text("L"));
                        ui.add(egui::ProgressBar::new(pk_r.clamp(0.0, 1.0)).text("R"));
                        ui.small(&self.audio.status);
                    });
                });
            });

        // Right Panel: 360° Polar Radar + Elevation Arc + 2D Element Map
        egui::SidePanel::right("right_panel")
            .default_width(330.0)
            .resizable(true)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong("360° Polar Pattern & Capon RDF");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.selectable_value(&mut self.drag_target, DragTarget::Null, "Null");
                                ui.selectable_value(&mut self.drag_target, DragTarget::Beam, "Beam");
                            });
                        });
                        self.draw_polar_canvas(ui, snap);
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                egui::Color32::from_rgb(16, 185, 129),
                                format!("BEAM: {:.1}° / {:.1}°", snap.steer_az_deg, snap.steer_el_deg),
                            );
                            ui.separator();
                            ui.colored_label(
                                egui::Color32::from_rgb(239, 68, 68),
                                format!("NULL: {:.1}° / {:.1}°", snap.null_az_deg, snap.null_el_deg),
                            );
                        });
                    });

                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.strong("Elevation Slice (0°–90°)");
                        self.draw_elevation_canvas(ui, snap);
                    });

                    ui.add_space(6.0);
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong("2D Array Geometry");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.monospace(format!("{} {:.1} m", snap.layout, snap.spacing_m));
                            });
                        });
                        self.draw_map_canvas(ui, snap);
                        ui.horizontal(|ui| {
                            for lay in ["polygon", "line", "gps"] {
                                if ui.selectable_label(snap.layout == lay, lay).clicked() {
                                    let _ = self.tx.send(TciCmd::Layout {
                                        layout: lay.into(),
                                        spacing_m: self.spacing_edit,
                                    });
                                }
                            }
                            ui.add(egui::DragValue::new(&mut self.spacing_edit).range(0.1..=500.0).suffix(" m"));
                            if ui.small_button("Set").clicked() {
                                let _ = self.tx.send(TciCmd::Layout {
                                    layout: snap.layout.clone(),
                                    spacing_m: self.spacing_edit,
                                });
                            }
                        });
                    });
                });
            });

        // Center Panel: Dual-Trace Spectrum + Scrolling Waterfall
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Dual-Trace Panafall");
                ui.colored_label(egui::Color32::from_rgb(120, 140, 165), "Raw R1");
                ui.colored_label(egui::Color32::from_rgb(16, 185, 129), "Combined Array");
                ui.separator();
                ui.add(egui::Slider::new(&mut self.spec_floor_db, -110.0..=-30.0).text("Floor"));
                ui.add(egui::Slider::new(&mut self.spec_range_db, 30.0..=90.0).text("Range"));
            });
            let avail = ui.available_size();
            let spec_h = (avail.y * 0.44).max(160.0);
            let wf_h = (avail.y - spec_h - 10.0).max(160.0);
            self.draw_spectrum_canvas(ui, snap, egui::vec2(avail.x, spec_h));
            ui.add_space(6.0);
            self.draw_waterfall_canvas(ui, snap, egui::vec2(avail.x, wf_h));
        });
    }

    fn draw_spectrum_canvas(&self, ui: &mut egui::Ui, snap: &ArrayState, size: egui::Vec2) {
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(6, 10, 16));
        let grid_c = egui::Color32::from_rgb(24, 36, 52);
        for i in 1..5 {
            let y = rect.top() + rect.height() * (i as f32 / 5.0);
            p.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], (1.0, grid_c));
        }
        p.line_segment(
            [egui::pos2(rect.center().x, rect.top()), egui::pos2(rect.center().x, rect.bottom())],
            (1.0, grid_c),
        );

        let plot = |arr: &[f32], col: egui::Color32, width: f32| {
            if arr.len() < 2 {
                return;
            }
            let pts: Vec<egui::Pos2> = arr
                .iter()
                .enumerate()
                .map(|(i, &db)| {
                    let x = rect.left() + (i as f32 / (arr.len() - 1) as f32) * rect.width();
                    let t = ((db - self.spec_floor_db) / self.spec_range_db).clamp(0.0, 1.0);
                    let y = rect.bottom() - t * (rect.height() - 8.0) - 4.0;
                    egui::pos2(x, y)
                })
                .collect();
            p.add(egui::Shape::line(pts, egui::Stroke::new(width, col)));
        };
        plot(&snap.spec_raw, egui::Color32::from_rgb(100, 116, 139), 1.3);
        plot(&snap.spec_out, egui::Color32::from_rgb(16, 185, 129), 2.0);
    }

    fn draw_waterfall_canvas(&self, ui: &mut egui::Ui, snap: &ArrayState, size: egui::Vec2) {
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(5, 8, 13));
        let rows = snap.waterfall.len();
        if rows == 0 {
            return;
        }
        let row_h = (rect.height() / 120.0).max(1.5);
        for (r_idx, row) in snap.waterfall.iter().enumerate() {
            let y0 = rect.top() + r_idx as f32 * row_h;
            if y0 >= rect.bottom() {
                break;
            }
            let cols = row.len();
            if cols == 0 {
                continue;
            }
            let col_w = rect.width() / cols as f32;
            for (c_idx, &db) in row.iter().enumerate() {
                let t = ((db - self.spec_floor_db) / self.spec_range_db).clamp(0.0, 1.0);
                let col = wf_color(t);
                let x0 = rect.left() + c_idx as f32 * col_w;
                p.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(x0, y0), egui::vec2(col_w + 0.5, row_h + 0.5)),
                    0.0,
                    col,
                );
            }
        }
    }

    fn draw_polar_canvas(&mut self, ui: &mut egui::Ui, snap: &ArrayState) {
        let side = ui.available_width().min(300.0);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click_and_drag());
        let p = ui.painter_at(rect);
        let c = rect.center();
        let rad = side * 0.41;
        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(6, 10, 16));

        let grid_c = egui::Color32::from_rgb(28, 42, 60);
        for f in [0.25f32, 0.5, 0.75, 1.0] {
            p.circle_stroke(c, rad * f, (1.0, grid_c));
        }
        p.line_segment([egui::pos2(c.x - rad, c.y), egui::pos2(c.x + rad, c.y)], (1.0, grid_c));
        p.line_segment([egui::pos2(c.x, c.y - rad), egui::pos2(c.x, c.y + rad)], (1.0, grid_c));

        // Capon RDF fill (amber)
        let mut rdf_pts = Vec::with_capacity(73);
        for i in 0..=72 {
            let a = (i % 72) as f32 * 5.0 * PI32 / 180.0;
            let r = rad * snap.rdf_norm[i % 72].clamp(0.05, 1.0);
            rdf_pts.push(egui::pos2(c.x + r * a.sin(), c.y - r * a.cos()));
        }
        p.add(egui::Shape::line(rdf_pts, egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(245, 183, 49))));

        // Array pattern (cyan)
        let mut pat_pts = Vec::with_capacity(73);
        for i in 0..=72 {
            let a = (i % 72) as f32 * 5.0 * PI32 / 180.0;
            let r = rad * ((snap.pattern_db[i % 72].clamp(-40.0, 0.0) + 40.0) / 40.0);
            pat_pts.push(egui::pos2(c.x + r * a.sin(), c.y - r * a.cos()));
        }
        p.add(egui::Shape::line(pat_pts, egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(56, 189, 248))));

        // Beam & Null handles
        for (deg, col) in [
            (snap.null_az_deg as f32, egui::Color32::from_rgb(239, 68, 68)),
            (snap.steer_az_deg as f32, egui::Color32::from_rgb(16, 185, 129)),
        ] {
            let a = deg * PI32 / 180.0;
            let tip = egui::pos2(c.x + rad * a.sin(), c.y - rad * a.cos());
            p.line_segment([c, tip], (2.0, col));
            p.circle_filled(tip, 5.5, col);
        }

        if (resp.clicked() || resp.dragged()) && resp.interact_pointer_pos().is_some() {
            let pos = resp.interact_pointer_pos().unwrap();
            let dx = (pos.x - c.x) as f64;
            let dy = (pos.y - c.y) as f64;
            let az = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
            match self.drag_target {
                DragTarget::Beam => {
                    let _ = self.tx.send(TciCmd::Steer { az, el: snap.steer_el_deg });
                }
                DragTarget::Null => {
                    let _ = self.tx.send(TciCmd::Null { az, el: snap.null_el_deg });
                }
            }
        }
    }

    fn draw_elevation_canvas(&mut self, ui: &mut egui::Ui, snap: &ArrayState) {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 105.0), egui::Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(6, 10, 16));
        let origin = egui::pos2(rect.left() + 20.0, rect.bottom() - 12.0);
        let rad = (rect.height() - 22.0).min(rect.width() - 40.0);
        let grid_c = egui::Color32::from_rgb(28, 42, 60);
        p.line_segment([origin, egui::pos2(origin.x + rad, origin.y)], (1.0, grid_c));
        p.line_segment([origin, egui::pos2(origin.x, origin.y - rad)], (1.0, grid_c));

        let pts: Vec<egui::Pos2> = (0..19)
            .map(|i| {
                let a = (i as f32 * 5.0) * PI32 / 180.0;
                let r = rad * ((snap.el_pattern_db[i].clamp(-40.0, 0.0) + 40.0) / 40.0);
                egui::pos2(origin.x + r * a.cos(), origin.y - r * a.sin())
            })
            .collect();
        p.add(egui::Shape::line(pts, egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(56, 189, 248))));

        let (el_deg, col) = match self.drag_target {
            DragTarget::Beam => (snap.steer_el_deg as f32, egui::Color32::from_rgb(16, 185, 129)),
            DragTarget::Null => (snap.null_el_deg as f32, egui::Color32::from_rgb(239, 68, 68)),
        };
        let a = el_deg * PI32 / 180.0;
        p.line_segment(
            [origin, egui::pos2(origin.x + rad * a.cos(), origin.y - rad * a.sin())],
            (2.0, col),
        );

        if (resp.clicked() || resp.dragged()) && resp.interact_pointer_pos().is_some() {
            let pos = resp.interact_pointer_pos().unwrap();
            let dx = ((pos.x - origin.x) as f64).max(1.0);
            let dy = ((origin.y - pos.y) as f64).max(0.0);
            let el = dy.atan2(dx).to_degrees().clamp(0.0, 90.0);
            match self.drag_target {
                DragTarget::Beam => {
                    let _ = self.tx.send(TciCmd::Steer { az: snap.steer_az_deg, el });
                }
                DragTarget::Null => {
                    let _ = self.tx.send(TciCmd::Null { az: snap.null_az_deg, el });
                }
            }
        }
    }

    fn draw_map_canvas(&self, ui: &mut egui::Ui, snap: &ArrayState) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 120.0), egui::Sense::hover());
        let p = ui.painter_at(rect);
        let c = rect.center();
        p.rect_filled(rect, 6.0, egui::Color32::from_rgb(6, 10, 16));
        let grid_c = egui::Color32::from_rgb(24, 36, 52);
        p.line_segment([egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)], (1.0, grid_c));
        p.line_segment([egui::pos2(c.x, rect.top()), egui::pos2(c.x, rect.bottom())], (1.0, grid_c));

        let max_d = snap
            .elements_xyz
            .iter()
            .fold(1.0f64, |acc, (x, y, _)| acc.max(x.abs()).max(y.abs()));
        let scale = (rect.height().min(rect.width()) * 0.36) / max_d as f32;
        for (i, (x, y, _)) in snap.elements_xyz.iter().enumerate() {
            let pos = egui::pos2(c.x + (*x as f32) * scale, c.y - (*y as f32) * scale);
            let col = if i == 0 {
                egui::Color32::from_rgb(245, 183, 49)
            } else {
                egui::Color32::from_rgb(56, 189, 248)
            };
            p.circle_filled(pos, 5.5, col);
            p.text(
                egui::pos2(pos.x + 8.0, pos.y),
                egui::Align2::LEFT_CENTER,
                format!("R{}", i + 1),
                egui::FontId::monospace(11.0),
                egui::Color32::WHITE,
            );
        }
    }

    fn draw_settings(&mut self, ctx: &egui::Context, snap: &ArrayState) {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.group(|ui| {
                    ui.strong("Audio Devices (Stereo Rig + Array Mixer)");
                    egui::ComboBox::from_label("Main Rig Audio Input")
                        .selected_text(&self.selected_input)
                        .show_ui(ui, |ui| {
                            for d in &self.input_devices {
                                ui.selectable_value(&mut self.selected_input, d.clone(), d);
                            }
                        });
                    egui::ComboBox::from_label("Headphone / Speaker Output")
                        .selected_text(&self.selected_output)
                        .show_ui(ui, |ui| {
                            for d in &self.output_devices {
                                ui.selectable_value(&mut self.selected_output, d.clone(), d);
                            }
                        });
                    if ui.button("Apply Audio Devices").clicked() {
                        let in_sel = (self.selected_input != "(None — Array Only)")
                            .then_some(self.selected_input.as_str());
                        let _ = self.audio.start(in_sel, Some(self.selected_output.as_str()));
                    }
                });

                ui.add_space(10.0);
                ui.group(|ui| {
                    ui.strong("Main Rig CAT VFO Tracking (automatically tunes the TCI Array Hub)");
                    egui::ComboBox::from_label("CAT Backend")
                        .selected_text(self.cat_cfg.kind.label())
                        .show_ui(ui, |ui| {
                            for k in CatBackendKind::ALL {
                                ui.selectable_value(&mut self.cat_cfg.kind, k, k.label());
                            }
                        });
                    if self.cat_cfg.kind == CatBackendKind::HamlibRigctld
                        || self.cat_cfg.kind == CatBackendKind::TciWebSocket
                    {
                        ui.horizontal(|ui| {
                            ui.label("Address / URL:");
                            ui.text_edit_singleline(&mut self.cat_cfg.addr);
                        });
                    }
                    if self.cat_cfg.kind == CatBackendKind::DirectSerialTs480
                        || self.cat_cfg.kind == CatBackendKind::HamlibRigctld
                    {
                        ui.horizontal(|ui| {
                            ui.label("Serial Port:");
                            ui.text_edit_singleline(&mut self.cat_cfg.serial_port);
                            ui.label("Baud:");
                            ui.add(egui::DragValue::new(&mut self.cat_cfg.serial_baud).range(1200..=115200));
                        });
                    }
                    if self.cat_cfg.kind == CatBackendKind::HamlibRigctld {
                        ui.horizontal(|ui| {
                            ui.label("Hamlib Model ID (optional auto-spawn):");
                            ui.text_edit_singleline(&mut self.cat_cfg.rig_model);
                        });
                    }
                    ui.checkbox(&mut self.cat_cfg.mute_on_tx, "Mute Array Audio when Main Rig Transmits");
                    if self.cat_cfg != self.applied_cat_cfg && ui.button("Apply CAT Settings").clicked() {
                        self.applied_cat_cfg = self.cat_cfg.clone();
                        let _ = self.tx.send(TciCmd::SetCat(self.cat_cfg.clone()));
                    }
                    let cat_col = if snap.cat.connected {
                        egui::Color32::from_rgb(16, 185, 129)
                    } else {
                        egui::Color32::GRAY
                    };
                    ui.colored_label(cat_col, format!("CAT status: {}", snap.cat.status));
                });
            });
        });
    }
}

fn wf_color(t: f32) -> egui::Color32 {
    if t < 0.35 {
        let u = t / 0.35;
        egui::Color32::from_rgb(5, (12.0 + u * 45.0) as u8, (28.0 + u * 110.0) as u8)
    } else if t < 0.70 {
        let u = (t - 0.35) / 0.35;
        egui::Color32::from_rgb((u * 245.0) as u8, (57.0 + u * 155.0) as u8, (138.0 - u * 110.0) as u8)
    } else {
        let u = (t - 0.70) / 0.30;
        egui::Color32::from_rgb(255, (212.0 + u * 43.0) as u8, (28.0 + u * 210.0) as u8)
    }
}

impl eframe::App for HiramTciConsole {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(50));
        let snap = self.state.lock().unwrap().clone();
        self.draw_top_bar(ctx, &snap);
        match self.tab {
            AppTab::Operate => self.draw_operate(ctx, &snap),
            AppTab::Settings => self.draw_settings(ctx, &snap),
        }
    }
}

fn main() -> eframe::Result<()> {
    let cli = Cli::parse();
    let state = Arc::new(Mutex::new(ArrayState {
        tci_url: cli.tci.clone(),
        ..ArrayState::default()
    }));
    let audio = AudioEngine::new();
    let tx = spawn_tci_worker(cli.tci.clone(), state.clone(), audio.shared.clone());

    let native_opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Hiram Phased RX — TCI 1.9 Array Console")
            .with_inner_size([1320.0, 820.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Hiram Phased RX",
        native_opts,
        Box::new(move |cc| {
            cc.egui_ctx.options_mut(|o| o.theme_preference = egui::ThemePreference::Dark);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(HiramTciConsole::new(cli.tci, tx, state, audio)))
        }),
    )
}
