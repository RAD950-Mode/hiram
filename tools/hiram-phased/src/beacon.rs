//! Reference Beacon Transmitter controller for `hiram-phased`.
//!
//! Automatically tunes and keys a local flea-power reference carrier at
//! `array_freq_hz + center_hz + ref_offset_hz` whenever the phased array tunes (or tracks
//! a main rig via CAT), and cleanly unkeys on main-rig TX or app exit:
//! - **Off / External:** Use an existing on-air carrier (WWV/CHU/AM) or standalone beacon.
//! - **HackRF One (`hackrf_transfer`):** Flea-power CW carrier (`-a 0`, configurable VGA 0..47 dB).
//! - **Hamlib (`rigctld`):** Second QRP rig / QMX / transceiver on `host:port` (`F`, `T 1/0`).
//! - **Direct Serial (`TS-480 / Elecraft / QMX`):** Direct ASCII CAT (`FA...;`, `TX;`, `RX;`).

use std::io::Write;
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serialport::SerialPort;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeaconKind {
    External,
    HackRf,
    HamlibRigctld,
    DirectSerialTs480,
}

impl BeaconKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::External => "External / On-Air (No TX)",
            Self::HackRf => "HackRF One (hackrf_transfer)",
            Self::HamlibRigctld => "Hamlib (rigctld)",
            Self::DirectSerialTs480 => "Direct Serial (TS-480 / QMX)",
        }
    }

    pub const ALL: [Self; 4] = [
        Self::External,
        Self::HackRf,
        Self::HamlibRigctld,
        Self::DirectSerialTs480,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BeaconConfig {
    pub kind: BeaconKind,
    pub enabled: bool,
    /// HackRF TX VGA gain in dB (`0..=47`, default `0` = flea-power ~-40 dBm).
    pub hackrf_vga_db: u8,
    /// Hamlib `rigctld` address for the beacon rig (e.g. `127.0.0.1:4534`).
    pub hamlib_addr: String,
    /// Serial port for direct TS-480 / QMX / Elecraft beacon TX.
    pub serial_port: String,
    pub serial_baud: u32,
}

impl Default for BeaconConfig {
    fn default() -> Self {
        Self {
            kind: BeaconKind::External,
            enabled: false,
            hackrf_vga_db: 0,
            hamlib_addr: "127.0.0.1:4534".to_string(),
            serial_port: String::new(),
            serial_baud: 38400,
        }
    }
}

pub struct BeaconController {
    cfg: BeaconConfig,
    hackrf_child: Option<Child>,
    hackrf_iq_path: Option<PathBuf>,
    hamlib_keyed: bool,
    serial: Option<Box<dyn SerialPort>>,
    serial_keyed: bool,
    current_freq_hz: Option<u64>,
    pub status: String,
}

impl BeaconController {
    pub fn new() -> Self {
        Self {
            cfg: BeaconConfig::default(),
            hackrf_child: None,
            hackrf_iq_path: None,
            hamlib_keyed: false,
            serial: None,
            serial_keyed: false,
            current_freq_hz: None,
            status: "Beacon: External / Off".to_string(),
        }
    }

    pub fn reconfigure(&mut self, cfg: BeaconConfig, target_freq_hz: u64, tx_inhibit: bool) {
        self.stop();
        self.cfg = cfg;
        if self.cfg.enabled && !tx_inhibit {
            self.start_or_retune(target_freq_hz);
        } else {
            self.status = match self.cfg.kind {
                BeaconKind::External => "Beacon: External / On-Air".to_string(),
                _ if tx_inhibit => "Beacon: Inhibited (Main Rig TX)".to_string(),
                _ => "Beacon: Standby (Off)".to_string(),
            };
        }
    }

    /// Keep beacon frequency synchronized with the array (or pause while main rig is transmitting).
    pub fn sync(&mut self, target_freq_hz: u64, tx_inhibit: bool) {
        if !self.cfg.enabled || self.cfg.kind == BeaconKind::External {
            return;
        }
        if tx_inhibit {
            if self.is_transmitting() {
                self.stop();
                self.status = "Beacon: Inhibited (Main Rig TX)".to_string();
            }
            return;
        }
        if !self.is_transmitting() || self.current_freq_hz != Some(target_freq_hz) {
            self.start_or_retune(target_freq_hz);
        }
    }

    pub fn is_transmitting(&self) -> bool {
        self.hackrf_child.is_some() || self.hamlib_keyed || self.serial_keyed
    }

    pub fn stop(&mut self) {
        if let Some(mut ch) = self.hackrf_child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        if self.hamlib_keyed {
            let _ = self.hamlib_send("T 0\n");
            self.hamlib_keyed = false;
        }
        if self.serial_keyed {
            if let Some(sp) = self.serial.as_mut() {
                let _ = sp.write_all(b"RX;");
            }
            self.serial_keyed = false;
        }
        self.current_freq_hz = None;
    }

    fn start_or_retune(&mut self, freq_hz: u64) {
        match self.cfg.kind {
            BeaconKind::External => {
                self.status = "Beacon: External / On-Air".to_string();
            }
            BeaconKind::HackRf => {
                self.stop();
                let iq_path = match self.ensure_const_iq_file() {
                    Ok(p) => p,
                    Err(e) => {
                        self.status = format!("HackRF IQ file err: {e}");
                        return;
                    }
                };
                let mut cmd = Command::new("hackrf_transfer");
                cmd.arg("-t")
                    .arg(&iq_path)
                    .arg("-f")
                    .arg(freq_hz.to_string())
                    .arg("-s")
                    .arg("2000000")
                    .arg("-x")
                    .arg(self.cfg.hackrf_vga_db.min(47).to_string())
                    .arg("-a")
                    .arg("0")
                    .arg("-R")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                match cmd.spawn() {
                    Ok(ch) => {
                        self.hackrf_child = Some(ch);
                        self.current_freq_hz = Some(freq_hz);
                        self.status = format!(
                            "HackRF TX {:.6} MHz (VGA {} dB)",
                            freq_hz as f64 / 1e6,
                            self.cfg.hackrf_vga_db
                        );
                    }
                    Err(e) => {
                        self.status = format!("hackrf_transfer err: {e}");
                    }
                }
            }
            BeaconKind::HamlibRigctld => {
                let cmd_f = format!("F {freq_hz}\n");
                if let Err(e) = self.hamlib_send(&cmd_f) {
                    self.status = format!("Beacon Hamlib err: {e}");
                    return;
                }
                if !self.hamlib_keyed {
                    if let Err(e) = self.hamlib_send("T 1\n") {
                        self.status = format!("Beacon Hamlib TX err: {e}");
                        return;
                    }
                    self.hamlib_keyed = true;
                }
                self.current_freq_hz = Some(freq_hz);
                self.status = format!("Hamlib Beacon TX {:.6} MHz", freq_hz as f64 / 1e6);
            }
            BeaconKind::DirectSerialTs480 => {
                if self.serial.is_none() {
                    let port = self.cfg.serial_port.trim();
                    if port.is_empty() {
                        self.status = "Beacon: select serial port".to_string();
                        return;
                    }
                    match serialport::new(port, self.cfg.serial_baud.max(4800))
                        .timeout(Duration::from_millis(120))
                        .open()
                    {
                        Ok(sp) => self.serial = Some(sp),
                        Err(e) => {
                            self.status = format!("Beacon serial err: {e}");
                            return;
                        }
                    }
                }
                if let Some(sp) = self.serial.as_mut() {
                    let cmd = format!("FA{:011};TX;", freq_hz);
                    if let Err(e) = sp.write_all(cmd.as_bytes()) {
                        self.serial = None;
                        self.serial_keyed = false;
                        self.status = format!("Beacon serial write err: {e}");
                        return;
                    }
                    self.serial_keyed = true;
                    self.current_freq_hz = Some(freq_hz);
                    self.status = format!("Serial Beacon TX {:.6} MHz", freq_hz as f64 / 1e6);
                }
            }
        }
    }

    fn hamlib_send(&self, cmd: &str) -> Result<(), String> {
        let addr = self.cfg.hamlib_addr.trim();
        let sock = addr
            .parse()
            .map_err(|_| format!("Invalid addr {addr}"))?;
        let mut s = TcpStream::connect_timeout(&sock, Duration::from_millis(400))
            .map_err(|e| format!("{e}"))?;
        let _ = s.set_write_timeout(Some(Duration::from_millis(300)));
        s.write_all(cmd.as_bytes()).map_err(|e| format!("{e}"))
    }

    fn ensure_const_iq_file(&mut self) -> Result<PathBuf, String> {
        if let Some(ref p) = self.hackrf_iq_path {
            if p.is_file() {
                return Ok(p.clone());
            }
        }
        let path = std::env::temp_dir().join("hiram_beacon_const_iq.bin");
        // 64 KB constant (I=64, Q=0) signed 8-bit baseband -> clean unmodulated CW carrier
        let mut buf = vec![0u8; 65_536];
        for chunk in buf.as_chunks_mut::<2>().0 {
            chunk[0] = 64u8;
            chunk[1] = 0u8;
        }
        std::fs::write(&path, &buf).map_err(|e| format!("{e}"))?;
        self.hackrf_iq_path = Some(path.clone());
        Ok(path)
    }
}

impl Drop for BeaconController {
    fn drop(&mut self) {
        self.stop();
    }
}
