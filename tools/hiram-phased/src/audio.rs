//! Stereo Radio + Phased-Array Audio Mixer built on `cpal` (macOS, Linux, Windows).
//!
//! Captures live audio from any selected "Radio Audio Input" device (e.g., main HF rig's
//! USB Audio CODEC) and mixes/routes it in real time with the demodulated Phased-Array
//! audio stream into any selected output device:
//! - `SplitRigLeft`:  L = Main Rig, R = Phased Array
//! - `SplitArrayLeft`: L = Phased Array, R = Main Rig
//! - `MixBoth`:       L & R = blended Rig + Array (with independent gain sliders)
//! - `ArrayBoth`:     L & R = Phased Array only
//! - `RigBoth`:       L & R = Main Rig only

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioRouting {
    SplitRigLeft = 0,
    SplitArrayLeft = 1,
    MixBoth = 2,
    ArrayBoth = 3,
    RigBoth = 4,
}

impl AudioRouting {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::SplitRigLeft,
            1 => Self::SplitArrayLeft,
            2 => Self::MixBoth,
            3 => Self::ArrayBoth,
            _ => Self::RigBoth,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SplitRigLeft => "L: Rig  |  R: Array",
            Self::SplitArrayLeft => "L: Array  |  R: Rig",
            Self::MixBoth => "Mix (Both Ears)",
            Self::ArrayBoth => "Array (Both Ears)",
            Self::RigBoth => "Rig (Both Ears)",
        }
    }

    pub const ALL: [Self; 5] = [
        Self::SplitRigLeft,
        Self::SplitArrayLeft,
        Self::MixBoth,
        Self::ArrayBoth,
        Self::RigBoth,
    ];
}

pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.input_devices() else {
        return Vec::new();
    };
    devs.filter_map(|d| d.name().ok()).collect()
}

pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devs) = host.output_devices() else {
        return Vec::new();
    };
    devs.filter_map(|d| d.name().ok()).collect()
}

/// Shared lock-free / lightweight mixer state accessed by audio callbacks and GUI.
pub struct MixerShared {
    pub routing: AtomicU8,
    pub rig_gain: AtomicU32,   // f32::to_bits
    pub array_gain: AtomicU32, // f32::to_bits
    pub muted: AtomicBool,
    pub tx_muted: AtomicBool,
    pub peak_l: AtomicU32, // f32::to_bits
    pub peak_r: AtomicU32, // f32::to_bits
    pub out_rate: AtomicU32,
    /// Mono 48 kHz (or output-rate) samples from the Main Rig input device.
    rig_q: Mutex<VecDeque<f32>>,
    /// Mono output-rate samples from the Phased-Array CW/SSB demodulator.
    array_q: Mutex<VecDeque<f32>>,
}

impl MixerShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            routing: AtomicU8::new(AudioRouting::SplitRigLeft as u8),
            rig_gain: AtomicU32::new(1.0f32.to_bits()),
            array_gain: AtomicU32::new(1.0f32.to_bits()),
            muted: AtomicBool::new(false),
            tx_muted: AtomicBool::new(false),
            peak_l: AtomicU32::new(0.0f32.to_bits()),
            peak_r: AtomicU32::new(0.0f32.to_bits()),
            out_rate: AtomicU32::new(48_000),
            rig_q: Mutex::new(VecDeque::with_capacity(8192)),
            array_q: Mutex::new(VecDeque::with_capacity(8192)),
        })
    }

    pub fn set_routing(&self, r: AudioRouting) {
        self.routing.store(r as u8, Ordering::Relaxed);
    }

    pub fn routing(&self) -> AudioRouting {
        AudioRouting::from_u8(self.routing.load(Ordering::Relaxed))
    }

    pub fn set_rig_gain(&self, g: f32) {
        self.rig_gain.store(g.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    pub fn rig_gain(&self) -> f32 {
        f32::from_bits(self.rig_gain.load(Ordering::Relaxed))
    }

    pub fn set_array_gain(&self, g: f32) {
        self.array_gain.store(g.clamp(0.0, 4.0).to_bits(), Ordering::Relaxed);
    }

    pub fn array_gain(&self) -> f32 {
        f32::from_bits(self.array_gain.load(Ordering::Relaxed))
    }

    pub fn peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.peak_l.load(Ordering::Relaxed)),
            f32::from_bits(self.peak_r.load(Ordering::Relaxed)),
        )
    }

    /// Push demodulated phased-array audio samples (already at `out_rate` Hz).
    pub fn push_array_samples(&self, samples: &[f32]) {
        if let Ok(mut q) = self.array_q.lock() {
            for &s in samples {
                if q.len() >= 12_000 {
                    q.pop_front();
                }
                q.push_back(s);
            }
        }
    }

    fn push_rig_samples(&self, samples: &[f32]) {
        if let Ok(mut q) = self.rig_q.lock() {
            for &s in samples {
                if q.len() >= 12_000 {
                    q.pop_front();
                }
                q.push_back(s);
            }
        }
    }

    fn render_stereo(&self, out: &mut [f32], channels: usize) {
        let routing = self.routing();
        let g_rig = self.rig_gain();
        let g_arr = self.array_gain();
        let muted = self.muted.load(Ordering::Relaxed) || self.tx_muted.load(Ordering::Relaxed);

        let frames = out.len() / channels.max(1);
        let mut rig_buf = vec![0.0f32; frames];
        let mut arr_buf = vec![0.0f32; frames];

        if let Ok(mut rq) = self.rig_q.try_lock() {
            for slot in &mut rig_buf {
                *slot = rq.pop_front().unwrap_or(0.0);
            }
        }
        if let Ok(mut aq) = self.array_q.try_lock() {
            for slot in &mut arr_buf {
                *slot = aq.pop_front().unwrap_or(0.0);
            }
        }

        let mut pk_l = 0.0f32;
        let mut pk_r = 0.0f32;

        for i in 0..frames {
            let r_s = rig_buf[i] * g_rig;
            let a_s = arr_buf[i] * g_arr;
            let (mut l, mut r) = if muted {
                (0.0, 0.0)
            } else {
                match routing {
                    AudioRouting::SplitRigLeft => (r_s, a_s),
                    AudioRouting::SplitArrayLeft => (a_s, r_s),
                    AudioRouting::MixBoth => {
                        let m = (r_s + a_s) * 0.707;
                        (m, m)
                    }
                    AudioRouting::ArrayBoth => (a_s, a_s),
                    AudioRouting::RigBoth => (r_s, r_s),
                }
            };
            l = l.clamp(-0.98, 0.98);
            r = r.clamp(-0.98, 0.98);
            pk_l = pk_l.max(l.abs());
            pk_r = pk_r.max(r.abs());

            let base = i * channels;
            if channels == 1 {
                out[base] = (l + r) * 0.5;
            } else {
                out[base] = l;
                out[base + 1] = r;
                for c in 2..channels {
                    out[base + c] = 0.0;
                }
            }
        }

        self.peak_l.store(pk_l.to_bits(), Ordering::Relaxed);
        self.peak_r.store(pk_r.to_bits(), Ordering::Relaxed);
    }
}

pub struct AudioEngine {
    pub shared: Arc<MixerShared>,
    in_stream: Option<Stream>,
    out_stream: Option<Stream>,
    pub status: String,
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            shared: MixerShared::new(),
            in_stream: None,
            out_stream: None,
            status: "Audio stopped".to_string(),
        }
    }

    pub fn stop(&mut self) {
        self.in_stream = None;
        self.out_stream = None;
        self.status = "Audio stopped".to_string();
    }

    pub fn is_running(&self) -> bool {
        self.out_stream.is_some()
    }

    /// Start output stream (and optional Radio Audio Input capture stream).
    pub fn start(&mut self, input_name: Option<&str>, output_name: Option<&str>) -> Result<(), String> {
        self.stop();
        let host = cpal::default_host();

        // 1. Output device
        let out_dev = match output_name.filter(|s| !s.is_empty() && *s != "(Default)") {
            Some(name) => host
                .output_devices()
                .map_err(|e| format!("output devices: {e}"))?
                .find(|d| d.name().ok().as_deref() == Some(name))
                .ok_or_else(|| format!("Output device not found: {name}"))?,
            None => host
                .default_output_device()
                .ok_or_else(|| "No default audio output device".to_string())?,
        };
        let out_cfg_supp = out_dev
            .default_output_config()
            .map_err(|e| format!("default output config: {e}"))?;
        let out_rate = out_cfg_supp.sample_rate().0;
        let out_ch = out_cfg_supp.channels() as usize;
        self.shared.out_rate.store(out_rate, Ordering::Relaxed);
        let out_cfg: StreamConfig = out_cfg_supp.clone().into();
        let sh_out = self.shared.clone();
        let out_stream = match out_cfg_supp.sample_format() {
            SampleFormat::F32 => out_dev
                .build_output_stream(
                    &out_cfg,
                    move |data: &mut [f32], _| sh_out.render_stereo(data, out_ch),
                    |e| eprintln!("audio out err: {e}"),
                    None,
                )
                .map_err(|e| format!("build output f32: {e}"))?,
            SampleFormat::I16 => out_dev
                .build_output_stream(
                    &out_cfg,
                    move |data: &mut [i16], _| {
                        let mut tmp = vec![0.0f32; data.len()];
                        sh_out.render_stereo(&mut tmp, out_ch);
                        for (d, s) in data.iter_mut().zip(tmp.iter()) {
                            *d = (*s * 32767.0) as i16;
                        }
                    },
                    |e| eprintln!("audio out err: {e}"),
                    None,
                )
                .map_err(|e| format!("build output i16: {e}"))?,
            fmt => return Err(format!("Unsupported output sample format: {fmt:?}")),
        };
        out_stream.play().map_err(|e| format!("play output: {e}"))?;
        self.out_stream = Some(out_stream);

        // 2. Optional Radio Audio Input device
        let mut in_label = "None".to_string();
        if let Some(in_name) = input_name.filter(|s| !s.is_empty() && *s != "(None)") {
            let in_dev = if in_name == "(Default)" {
                host.default_input_device()
            } else {
                host.input_devices()
                    .ok()
                    .and_then(|mut it| it.find(|d| d.name().ok().as_deref() == Some(in_name)))
            };
            if let Some(dev) = in_dev {
                in_label = dev.name().unwrap_or_else(|_| in_name.to_string());
                let in_cfg_supp = dev
                    .default_input_config()
                    .map_err(|e| format!("default input config: {e}"))?;
                let in_rate = in_cfg_supp.sample_rate().0 as f64;
                let in_ch = in_cfg_supp.channels() as usize;
                let ratio = (out_rate as f64) / in_rate.max(1.0);
                let in_cfg: StreamConfig = in_cfg_supp.clone().into();
                let sh_in = self.shared.clone();
                let mut frac = 0.0f64;
                let mut prev = 0.0f32;
                let in_stream = match in_cfg_supp.sample_format() {
                    SampleFormat::F32 => dev
                        .build_input_stream(
                            &in_cfg,
                            move |data: &[f32], _| {
                                let mut out = Vec::with_capacity((data.len() / in_ch.max(1)) + 8);
                                for frame in data.chunks(in_ch.max(1)) {
                                    let mono = frame.iter().copied().sum::<f32>() / (frame.len() as f32);
                                    if (ratio - 1.0).abs() < 1e-3 {
                                        out.push(mono);
                                    } else {
                                        frac += ratio;
                                        while frac >= 1.0 {
                                            out.push(prev + (mono - prev) * 0.5);
                                            frac -= 1.0;
                                        }
                                    }
                                    prev = mono;
                                }
                                sh_in.push_rig_samples(&out);
                            },
                            |e| eprintln!("audio in err: {e}"),
                            None,
                        )
                        .map_err(|e| format!("build input f32: {e}"))?,
                    SampleFormat::I16 => dev
                        .build_input_stream(
                            &in_cfg,
                            move |data: &[i16], _| {
                                let mut out = Vec::with_capacity((data.len() / in_ch.max(1)) + 8);
                                for frame in data.chunks(in_ch.max(1)) {
                                    let mono = frame.iter().map(|&s| s as f32 / 32768.0).sum::<f32>()
                                        / (frame.len() as f32);
                                    if (ratio - 1.0).abs() < 1e-3 {
                                        out.push(mono);
                                    } else {
                                        frac += ratio;
                                        while frac >= 1.0 {
                                            out.push(prev + (mono - prev) * 0.5);
                                            frac -= 1.0;
                                        }
                                    }
                                    prev = mono;
                                }
                                sh_in.push_rig_samples(&out);
                            },
                            |e| eprintln!("audio in err: {e}"),
                            None,
                        )
                        .map_err(|e| format!("build input i16: {e}"))?,
                    fmt => return Err(format!("Unsupported input sample format: {fmt:?}")),
                };
                in_stream.play().map_err(|e| format!("play input: {e}"))?;
                self.in_stream = Some(in_stream);
            }
        }

        let out_label = out_dev.name().unwrap_or_else(|_| "Default".to_string());
        self.status = format!("OUT: {out_label} ({out_rate} Hz) | IN: {in_label}");
        Ok(())
    }
}
