//! Cross-platform Transceiver CAT VFO & TX/PTT tracker for `hiram-phased`.
//!
//! Supports the same rig-control interfaces as `rad950`:
//! 1. **Hamlib (`rigctld` TCP)** — connect to an existing `rigctld` (e.g. `127.0.0.1:4532`)
//!    or auto-spawn `rigctld` for any Hamlib rig model + serial port + baud rate.
//! 2. **Direct ASCII Serial CAT** — Kenwood / Elecraft / Hiram RTCW TS-480 (`FA;`, `IF;`).
//! 3. **TCI WebSocket** — ExpertSDR / SunSDR / Thetis (`ws://127.0.0.1:50001`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serialport::SerialPort;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatBackendKind {
    Off,
    HamlibRigctld,
    DirectSerialTs480,
    TciWebSocket,
}

impl CatBackendKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Manual Freq)",
            Self::HamlibRigctld => "Hamlib (rigctld)",
            Self::DirectSerialTs480 => "Direct Serial (TS-480/Elecraft)",
            Self::TciWebSocket => "TCI (WebSocket)",
        }
    }

    pub const ALL: [Self; 4] = [
        Self::Off,
        Self::HamlibRigctld,
        Self::DirectSerialTs480,
        Self::TciWebSocket,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatConfig {
    pub kind: CatBackendKind,
    /// `host:port` for `rigctld` (default `127.0.0.1:4532`) or TCI URL (`ws://127.0.0.1:50001`).
    pub addr: String,
    /// Optional Hamlib rig model ID (e.g. `3073` IC-7300) to auto-spawn `rigctld`.
    pub rig_model: String,
    /// Serial port for direct CAT or `rigctld` auto-spawn.
    pub serial_port: String,
    /// Serial baud rate (e.g. `38400`, `115200`).
    pub serial_baud: u32,
    /// Automatically mute phased-array audio while main rig reports TX/PTT active.
    pub mute_on_tx: bool,
}

impl Default for CatConfig {
    fn default() -> Self {
        Self {
            kind: CatBackendKind::Off,
            addr: "127.0.0.1:4532".to_string(),
            rig_model: String::new(),
            serial_port: String::new(),
            serial_baud: 38400,
            mute_on_tx: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CatReading {
    pub connected: bool,
    pub freq_hz: Option<u64>,
    pub tx_active: bool,
    pub status: String,
}

fn find_rigctld_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["rigctld.exe", "rigctld"] {
                let cand = dir.join(name);
                if cand.is_file() {
                    return cand;
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for p in [
            r"C:\WSJT\wsjtx\bin\rigctld-wsjtx.exe",
            r"C:\JTDX64\bin\rigctld-jtdx.exe",
            r"C:\Program Files\hamlib\bin\rigctld.exe",
        ] {
            let cand = PathBuf::from(p);
            if cand.is_file() {
                return cand;
            }
        }
    }
    PathBuf::from("rigctld")
}

pub struct CatTracker {
    cfg: CatConfig,
    tcp: Option<TcpStream>,
    child: Option<Child>,
    serial: Option<Box<dyn SerialPort>>,
    tci: Option<tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>>,
    tci_freq_hz: Option<u64>,
    tci_tx: bool,
    last_err: String,
    last_connect_try: Instant,
}

impl CatTracker {
    pub fn new(cfg: CatConfig) -> Self {
        Self {
            cfg,
            tcp: None,
            child: None,
            serial: None,
            tci: None,
            tci_freq_hz: None,
            tci_tx: false,
            last_err: String::new(),
            last_connect_try: Instant::now() - Duration::from_secs(10),
        }
    }

    pub fn reconfigure(&mut self, cfg: CatConfig) {
        self.disconnect();
        self.cfg = cfg;
        self.last_connect_try = Instant::now() - Duration::from_secs(10);
    }

    pub fn disconnect(&mut self) {
        self.tcp = None;
        self.serial = None;
        if let Some(mut ws) = self.tci.take() {
            let _ = ws.close(None);
        }
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        self.tci_freq_hz = None;
        self.tci_tx = false;
    }

    /// Poll current VFO frequency (Hz) and TX/PTT state from the configured CAT backend.
    pub fn poll(&mut self) -> CatReading {
        match self.cfg.kind {
            CatBackendKind::Off => CatReading {
                connected: false,
                freq_hz: None,
                tx_active: false,
                status: "CAT Off".to_string(),
            },
            CatBackendKind::HamlibRigctld => self.poll_hamlib(),
            CatBackendKind::DirectSerialTs480 => self.poll_direct_serial(),
            CatBackendKind::TciWebSocket => self.poll_tci(),
        }
    }

    fn poll_hamlib(&mut self) -> CatReading {
        if self.tcp.is_none() {
            if self.last_connect_try.elapsed() < Duration::from_secs(2) {
                return CatReading {
                    connected: false,
                    freq_hz: None,
                    tx_active: false,
                    status: if self.last_err.is_empty() {
                        "Hamlib connecting...".to_string()
                    } else {
                        self.last_err.clone()
                    },
                };
            }
            self.last_connect_try = Instant::now();
            if let Err(e) = self.connect_hamlib() {
                self.last_err = e.clone();
                return CatReading {
                    connected: false,
                    freq_hz: None,
                    tx_active: false,
                    status: e,
                };
            }
        }

        let freq = match self.hamlib_cmd("f\n") {
            Ok(line) => line.trim().parse::<u64>().ok(),
            Err(e) => {
                self.tcp = None;
                self.last_err = e.clone();
                return CatReading {
                    connected: false,
                    freq_hz: None,
                    tx_active: false,
                    status: e,
                };
            }
        };
        let tx = match self.hamlib_cmd("t\n") {
            Ok(line) => line.trim().parse::<i32>().unwrap_or(0) != 0,
            Err(_) => false,
        };
        let status = match freq {
            Some(f) => format!(
                "Hamlib {:.6} MHz{}",
                f as f64 / 1e6,
                if tx { " [TX]" } else { "" }
            ),
            None => "Hamlib connected (no VFO)".to_string(),
        };
        CatReading {
            connected: true,
            freq_hz: freq,
            tx_active: tx,
            status,
        }
    }

    fn connect_hamlib(&mut self) -> Result<(), String> {
        let addr = if self.cfg.addr.trim().is_empty() {
            "127.0.0.1:4532"
        } else {
            self.cfg.addr.trim()
        };
        if let Ok(s) = TcpStream::connect_timeout(
            &addr.parse().map_err(|_| format!("Invalid rigctld addr: {addr}"))?,
            Duration::from_millis(600),
        ) {
            let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
            let _ = s.set_write_timeout(Some(Duration::from_millis(400)));
            self.tcp = Some(s);
            return Ok(());
        }

        // Auto-spawn `rigctld` if a rig model ID was supplied.
        if let Ok(model) = self.cfg.rig_model.trim().parse::<u32>() {
            if self.child.is_none() {
                let port_num = addr.rsplit(':').next().unwrap_or("4532");
                let mut cmd = Command::new(find_rigctld_binary());
                cmd.arg("-m").arg(model.to_string()).arg("-t").arg(port_num);
                if !self.cfg.serial_port.trim().is_empty() {
                    cmd.arg("-r").arg(self.cfg.serial_port.trim());
                }
                if self.cfg.serial_baud > 0 {
                    cmd.arg("-s").arg(self.cfg.serial_baud.to_string());
                }
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);
                self.child = Some(cmd.spawn().map_err(|e| format!("spawn rigctld: {e}"))?);
                std::thread::sleep(Duration::from_millis(350));
            }
            let s = TcpStream::connect_timeout(
                &addr.parse().map_err(|_| format!("Invalid rigctld addr: {addr}"))?,
                Duration::from_millis(800),
            )
            .map_err(|e| format!("rigctld connect {addr}: {e}"))?;
            let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
            let _ = s.set_write_timeout(Some(Duration::from_millis(400)));
            self.tcp = Some(s);
            return Ok(());
        }

        Err(format!("rigctld unreachable at {addr}"))
    }

    fn hamlib_cmd(&mut self, cmd: &str) -> Result<String, String> {
        let stream = self.tcp.as_mut().ok_or_else(|| "not connected".to_string())?;
        stream
            .write_all(cmd.as_bytes())
            .map_err(|e| format!("rigctld write: {e}"))?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("rigctld read: {e}"))?;
        if line.is_empty() {
            return Err("rigctld EOF".to_string());
        }
        Ok(line)
    }

    fn poll_direct_serial(&mut self) -> CatReading {
        if self.serial.is_none() {
            if self.last_connect_try.elapsed() < Duration::from_secs(2) {
                return CatReading {
                    connected: false,
                    freq_hz: None,
                    tx_active: false,
                    status: if self.last_err.is_empty() {
                        "Serial CAT connecting...".to_string()
                    } else {
                        self.last_err.clone()
                    },
                };
            }
            self.last_connect_try = Instant::now();
            let port_name = self.cfg.serial_port.trim();
            if port_name.is_empty() {
                return CatReading {
                    connected: false,
                    freq_hz: None,
                    tx_active: false,
                    status: "Select a CAT serial port".to_string(),
                };
            }
            match serialport::new(port_name, self.cfg.serial_baud.max(4800))
                .timeout(Duration::from_millis(120))
                .open()
            {
                Ok(p) => self.serial = Some(p),
                Err(e) => {
                    let msg = format!("CAT serial {port_name}: {e}");
                    self.last_err = msg.clone();
                    return CatReading {
                        connected: false,
                        freq_hz: None,
                        tx_active: false,
                        status: msg,
                    };
                }
            }
        }

        let Some(sp) = self.serial.as_mut() else {
            return CatReading::default();
        };
        // Query Kenwood/Elecraft/TS-480 `IF;` (carries both 11-digit freq and TX bit at index 28).
        if let Err(e) = sp.write_all(b"IF;") {
            self.serial = None;
            let msg = format!("CAT write: {e}");
            self.last_err = msg.clone();
            return CatReading {
                connected: false,
                freq_hz: None,
                tx_active: false,
                status: msg,
            };
        }
        let mut buf = [0u8; 64];
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_millis(150);
        while Instant::now() < deadline {
            match sp.read(&mut buf) {
                Ok(n) if n > 0 => {
                    got.extend_from_slice(&buf[..n]);
                    if got.contains(&b';') {
                        break;
                    }
                }
                _ => break,
            }
        }
        let s = String::from_utf8_lossy(&got);
        let mut freq_hz = None;
        let mut tx_active = false;
        if let Some(pos) = s.find("IF") {
            let tail = &s[pos..];
            if tail.len() >= 13 {
                freq_hz = tail[2..13].trim().parse::<u64>().ok();
            }
            if tail.len() >= 29 {
                tx_active = tail.as_bytes()[28] == b'1';
            }
        } else if let Some(pos) = s.find("FA") {
            let tail = &s[pos..];
            if tail.len() >= 13 {
                freq_hz = tail[2..13].trim().parse::<u64>().ok();
            }
        }
        let status = match freq_hz {
            Some(f) => format!(
                "TS-480 CAT {:.6} MHz{}",
                f as f64 / 1e6,
                if tx_active { " [TX]" } else { "" }
            ),
            None => "Serial CAT waiting for IF; reply".to_string(),
        };
        CatReading {
            connected: freq_hz.is_some(),
            freq_hz,
            tx_active,
            status,
        }
    }

    fn poll_tci(&mut self) -> CatReading {
        if self.tci.is_none() {
            if self.last_connect_try.elapsed() < Duration::from_secs(2) {
                return CatReading {
                    connected: false,
                    freq_hz: self.tci_freq_hz,
                    tx_active: self.tci_tx,
                    status: if self.last_err.is_empty() {
                        "TCI connecting...".to_string()
                    } else {
                        self.last_err.clone()
                    },
                };
            }
            self.last_connect_try = Instant::now();
            let url = if self.cfg.addr.starts_with("ws://") {
                self.cfg.addr.clone()
            } else {
                format!("ws://{}", self.cfg.addr.trim())
            };
            match tungstenite::connect(url.as_str()) {
                Ok((mut ws, _)) => {
                    if let tungstenite::stream::MaybeTlsStream::Plain(ref s) = ws.get_ref() {
                        let _ = s.set_nonblocking(true);
                    }
                    let _ = ws.send(tungstenite::Message::Text("vfo:0,0;".into()));
                    self.tci = Some(ws);
                }
                Err(e) => {
                    let msg = format!("TCI {url}: {e}");
                    self.last_err = msg.clone();
                    return CatReading {
                        connected: false,
                        freq_hz: None,
                        tx_active: false,
                        status: msg,
                    };
                }
            }
        }

        if let Some(ws) = self.tci.as_mut() {
            for _ in 0..16 {
                match ws.read() {
                    Ok(tungstenite::Message::Text(txt)) => {
                        for stmt in txt.split(';') {
                            let st = stmt.trim().to_ascii_lowercase();
                            if let Some(rest) = st.strip_prefix("vfo:0,0,") {
                                if let Ok(f) = rest.trim().parse::<u64>() {
                                    self.tci_freq_hz = Some(f);
                                }
                            } else if let Some(rest) = st.strip_prefix("tx:0,") {
                                self.tci_tx = rest.trim() == "true" || rest.trim() == "1";
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(ref e))
                        if e.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        break;
                    }
                    Err(e) => {
                        self.last_err = format!("TCI closed: {e}");
                        self.tci = None;
                        break;
                    }
                }
            }
        }

        let connected = self.tci.is_some();
        let status = match (connected, self.tci_freq_hz) {
            (true, Some(f)) => format!(
                "TCI {:.6} MHz{}",
                f as f64 / 1e6,
                if self.tci_tx { " [TX]" } else { "" }
            ),
            (true, None) => "TCI connected".to_string(),
            _ => self.last_err.clone(),
        };
        CatReading {
            connected,
            freq_hz: self.tci_freq_hz,
            tx_active: self.tci_tx,
            status,
        }
    }
}

impl Drop for CatTracker {
    fn drop(&mut self) {
        self.disconnect();
    }
}
