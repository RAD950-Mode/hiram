//! Native Ferrite / Hiram Link v1 client (`COBS + CRC-16/CCITT-FALSE`) for `hiram-phased`.
//!
//! Connects to RT-950 Pro Hiram nodes over:
//! - USB serial cable (`serialport`, e.g. `/dev/cu.usbserial-*`, `/dev/ttyUSB0`, `COM3`)
//! - TCP serial bridge (`tcp:host:port`, e.g. `tcp:192.168.0.55:9500`)
//!
//! Uses `ferrite_core::phased::IqPacket` directly so the 76-byte wire format and inline
//! 16-bit telemetry flags (`PNT`, `AGC`, `CLIP`, `TX_BLANK`, `BATT`) are guaranteed to
//! match the radio firmware byte-for-byte.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use ferrite_core::phased::{decode_bfp4, IqPacket, PACKET_BYTES};

/// Decoded narrowband I/Q block (32 samples uncompressed 8-bit, or 64 samples 4-bit BFP).
#[derive(Clone, Debug)]
pub struct DecodedIq {
    pub seq: u16,
    pub flags: u16,
    pub iq: Vec<(i8, i8)>,
}

impl DecodedIq {
    pub fn decode(src: &[u8]) -> Option<Self> {
        if let Some((seq, _t_us, _center, _rate, flags, _scale, iq64)) = decode_bfp4(src) {
            return Some(Self { seq, flags, iq: iq64.to_vec() });
        }
        IqPacket::decode(src).map(|p| Self { seq: p.seq, flags: p.flags, iq: p.iq.to_vec() })
    }
}
use serialport::SerialPort;

const FRAME_HELLO: u8 = 0x01;
const FRAME_INFO: u8 = 0x02;
const FRAME_UI: u8 = 0x33;
const FRAME_EVENT: u8 = 0x51;
const FRAME_PHASED_IQ: u8 = 0x67;
const HELLO_PAYLOAD: &[u8] = &[1, 0, 0, 0, 0, 0, 0, 0, 0, b'h', b'i', b'r', b'a', b'm'];

#[allow(dead_code)]
pub fn list_serial_ports() -> Vec<String> {
    let Ok(ports) = serialport::available_ports() else {
        return Vec::new();
    };
    ports
        .into_iter()
        .map(|p| p.port_name)
        .collect()
}

/// Actively probe USB serial ports with a fast Ferrite/Hiram Link `HELLO` (`0x01`) handshake
/// to auto-discover every connected Hiram RT-950 Pro node (skipping `skip_port`, e.g. Rig CAT).
pub fn discover_hiram_nodes(skip_port: Option<&str>) -> Vec<String> {
    let Ok(ports) = serialport::available_ports() else {
        return Vec::new();
    };
    let skip = skip_port.map(str::trim).filter(|s| !s.is_empty());
    let mut found = Vec::new();
    for p in ports {
        // Only probe USB serial adapters (never touch Bluetooth/debug TTYs)
        if !matches!(p.port_type, serialport::SerialPortType::UsbPort(_)) {
            continue;
        }
        // On macOS, prefer `/dev/cu.*` over `/dev/tty.*` to avoid double-probing the same cable
        #[cfg(target_os = "macos")]
        if p.port_name.starts_with("/dev/tty.") {
            continue;
        }
        if skip == Some(p.port_name.as_str()) {
            continue;
        }
        if probe_hiram_port(&p.port_name) {
            found.push(p.port_name);
        }
    }
    found.sort();
    found
}

fn probe_hiram_port(port_name: &str) -> bool {
    let Ok(mut sp) = serialport::new(port_name, 115_200)
        .timeout(Duration::from_millis(40))
        .open()
    else {
        return false;
    };
    let mut body = Vec::with_capacity(2 + HELLO_PAYLOAD.len() + 2);
    body.push(FRAME_HELLO);
    body.push(1u8); // seq = 1
    body.extend_from_slice(HELLO_PAYLOAD);
    let crc = crc16_ccitt(&body);
    body.extend_from_slice(&crc.to_le_bytes());
    let mut wire = Vec::with_capacity(body.len() + 4);
    wire.push(0); // leading sync 0x00 flushes any partial line
    wire.extend_from_slice(&cobs_encode(&body));
    wire.push(0);
    if sp.write_all(&wire).is_err() {
        return false;
    }
    let mut rx = Vec::with_capacity(256);
    let mut buf = [0u8; 128];
    let deadline = Instant::now() + Duration::from_millis(220);
    while Instant::now() < deadline {
        match sp.read(&mut buf) {
            Ok(n) if n > 0 => {
                rx.extend_from_slice(&buf[..n]);
                while let Some(z) = rx.iter().position(|&b| b == 0) {
                    let enc: Vec<u8> = rx.drain(..=z).collect();
                    let raw = &enc[..enc.len().saturating_sub(1)];
                    if let Some(frame) = cobs_decode(raw) {
                        if frame.len() >= 5 {
                            let fbody = &frame[..frame.len() - 2];
                            let crc_got = u16::from_le_bytes([frame[frame.len() - 2], frame[frame.len() - 1]]);
                            if crc16_ccitt(fbody) == crc_got
                                && fbody.len() >= 3
                                && fbody[0] == (FRAME_HELLO | 0x80)
                                && fbody[1] == 1
                                && fbody[2] == 0
                            {
                                return true;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    false
}

enum Transport {
    Serial(Box<dyn SerialPort>),
    Tcp(TcpStream),
}

impl Transport {
    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Serial(s) => s.write_all(data),
            Self::Tcp(t) => t.write_all(data),
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Serial(s) => s.read(buf),
            Self::Tcp(t) => t.read(buf),
        }
    }
}

pub struct HiramNodeLink {
    pub port_spec: String,
    pub radio_id: Option<String>,
    pub fw_build: Option<String>,
    io: Transport,
    seq: u8,
    rx_raw: Vec<u8>,
}

/// Extract the firmware git build ID (e.g. `8b154ff`) from a Ferrite Link `UI` (0x33, what=4)
/// reply payload (after status byte: byte 0 is `more` flag, followed by `firmware version=... build=8b154ff ...`).
pub fn decode_fw_build_from_ui_radio(pl: &[u8]) -> Option<String> {
    if pl.len() < 12 {
        return None;
    }
    let text = core::str::from_utf8(&pl[1..]).ok()?;
    let rest = text.split("build=").nth(1)?;
    let tok = rest.split_whitespace().next()?;
    (!tok.is_empty()).then(|| tok.to_string())
}

/// Extract the 5-char Crockford Base32 short radio ID (first group of the radio's About ID, e.g. `5MMQA`)
/// from a Ferrite Link `INFO` (0x02) reply payload (after the status byte: 12-byte UID at `len - 14 .. len - 2`).
pub fn decode_short_radio_id_from_info(pl: &[u8]) -> Option<String> {
    if pl.len() < 14 {
        return None;
    }
    let u = &pl[pl.len() - 14..pl.len() - 2];
    let uid = [
        u32::from_le_bytes([u[0], u[1], u[2], u[3]]),
        u32::from_le_bytes([u[4], u[5], u[6], u[7]]),
        u32::from_le_bytes([u[8], u[9], u[10], u[11]]),
    ];
    if uid == [0; 3] {
        return None;
    }
    let full = ferrite_core::uid::text(uid);
    core::str::from_utf8(&full[..5]).ok().map(|s| s.to_string())
}

#[derive(Clone, Copy, Debug)]
pub struct NodeGpsFix {
    pub kind: u8,
    pub sats_used: u8,
    pub hdop_x10: u16,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub alt_m: Option<f64>,
    #[allow(dead_code)]
    pub age_s: u16,
}

pub fn decode_phased_pnt_reply(pl: &[u8]) -> Option<NodeGpsFix> {
    if pl.len() < 18 {
        return None;
    }
    let kind = pl[0];
    if !matches!(kind, 2..=4) {
        return None;
    }
    let sats_used = pl[1];
    let hdop_x10 = u16::from_le_bytes([pl[2], pl[3]]);
    let lat_i = i32::from_le_bytes([pl[4], pl[5], pl[6], pl[7]]);
    let lon_i = i32::from_le_bytes([pl[8], pl[9], pl[10], pl[11]]);
    let alt_dm = i32::from_le_bytes([pl[12], pl[13], pl[14], pl[15]]);
    let age_s = u16::from_le_bytes([pl[16], pl[17]]);
    let lat = lat_i as f64 * 1e-7;
    let lon = lon_i as f64 * 1e-7;
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && (lat != 0.0 || lon != 0.0) {
        Some(NodeGpsFix {
            kind,
            sats_used,
            hdop_x10,
            lat_deg: lat,
            lon_deg: lon,
            alt_m: (alt_dm != i32::MIN).then_some(alt_dm as f64 * 0.1),
            age_s,
        })
    } else {
        None
    }
}

impl HiramNodeLink {
    pub fn connect(port_spec: &str) -> Result<Self, String> {
        let io = if let Some(addr) = port_spec.strip_prefix("tcp:") {
            let mut addrs: Vec<_> = addr
                .to_socket_addrs()
                .map_err(|e| format!("Resolve tcp addr {addr}: {e}"))?
                .collect();
            if addrs.is_empty() {
                return Err(format!("No addresses resolved for tcp addr: {addr}"));
            }
            // Prefer IPv4 first (mDNS `.local` hosts on ESP32 advertise IPv4 cleanly)
            addrs.sort_by_key(|a| !a.is_ipv4());
            let mut last_err = None;
            let mut stream = None;
            for sock_addr in addrs {
                match TcpStream::connect_timeout(&sock_addr, Duration::from_secs(3)) {
                    Ok(s) => {
                        stream = Some(s);
                        break;
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            let s = stream.ok_or_else(|| {
                format!(
                    "TCP {addr}: {}",
                    last_err.map(|e| e.to_string()).unwrap_or_else(|| "connect failed".into())
                )
            })?;
            let _ = s.set_nodelay(true);
            let _ = s.set_nonblocking(true);
            Transport::Tcp(s)
        } else {
            let s = serialport::new(port_spec, 115_200)
                .timeout(Duration::from_millis(15))
                .open()
                .map_err(|e| format!("Serial {port_spec}: {e}"))?;
            Transport::Serial(s)
        };
        let mut node = Self {
            port_spec: port_spec.to_string(),
            radio_id: None,
            fw_build: None,
            io,
            seq: 1,
            rx_raw: Vec::with_capacity(4096),
        };
        node.send_frame(FRAME_HELLO, HELLO_PAYLOAD)?;
        std::thread::sleep(Duration::from_millis(80));
        let _ = node.drain_packets();
        let _ = node.send_frame(FRAME_INFO, &[]);
        let _ = node.send_frame(FRAME_UI, &[4]);
        let id_deadline = Instant::now() + Duration::from_millis(300);
        while (node.radio_id.is_none() || node.fw_build.is_none()) && Instant::now() < id_deadline {
            std::thread::sleep(Duration::from_millis(15));
            let _ = node.drain_packets();
        }
        Ok(node)
    }

    /// Atomic binary Phased Node tune (`subcmd 2`): tunes HF USB, locks Fixed AGC, mutes speaker,
    /// opens `Screen::Phased`, and starts complex I/Q streaming in `< 50 ms`.
    pub fn atomic_tune_start(
        &mut self,
        freq_hz: u32,
        center_hz: u16,
        rate_hz: u16,
        agc: u8,
        mute: bool,
    ) -> Result<(), String> {
        let mut pl = [0u8; 11];
        pl[0] = 2;
        pl[1..5].copy_from_slice(&freq_hz.to_le_bytes());
        pl[5..7].copy_from_slice(&center_hz.to_le_bytes());
        pl[7..9].copy_from_slice(&rate_hz.to_le_bytes());
        pl[9] = agc;
        // Bit 0: mute speaker; Bit 1: 64-sample BFP4 compression.
        // USB serial (115200 baud = 11.5 KB/s) runs full uncompressed 8-bit I/Q up to 1000 sps;
        // TCP links (e.g. hiram-ble bridge over BT513) enable BFP4 at >=250 sps for drop-free BLE!
        let bfp4 = matches!(self.io, Transport::Tcp(_)) && rate_hz >= 250;
        pl[10] = u8::from(mute) | if bfp4 { 2 } else { 0 };
        self.send_frame(FRAME_PHASED_IQ, &pl)
    }

    /// Stop `PHASED_IQ` streaming cleanly (`subcmd 0`).
    pub fn stop_stream(&mut self) {
        let _ = self.send_frame(FRAME_PHASED_IQ, &[0]);
    }

    /// Push host reference-beacon lock telemetry (`subcmd 3`) down to the radio's Phased Node UI.
    pub fn push_status(&mut self, locked: bool, searching: bool, df_01hz: i16, snr_db: u8) {
        let flags = (u8::from(locked)) | (u8::from(searching) << 1);
        let mut pl = [0u8; 6];
        pl[0] = 3;
        pl[1] = flags;
        pl[2..4].copy_from_slice(&df_01hz.to_le_bytes());
        pl[4] = snr_db.min(99);
        pl[5] = 0;
        let _ = self.send_frame(FRAME_PHASED_IQ, &pl);
    }

    /// Request 3D PNT fix via `PHASED_IQ` subcommand `4` (answered asynchronously in `drain_packets`).
    pub fn request_gps(&mut self) {
        let _ = self.send_frame(FRAME_PHASED_IQ, &[4]);
    }

    /// Sub-Hz CDCSS+`REG_40` continuous carrier / electronic phase shifter (`PHASED_IQ` subcommand `8`).
    /// When already keyed on `(freq_hz, flea_only)`, updates `REG_51`/`REG_40`/`PA` in ~30 us without PLL glitch.
    pub fn send_subhz_tx(
        &mut self,
        freq_hz: u32,
        reg40_m: u8,
        reg51_gain: u8,
        pa_dac: u8,
        on: bool,
        flea_only: bool,
    ) -> Result<(), String> {
        if !on {
            return self.send_frame(FRAME_PHASED_IQ, &[8, 0]);
        }
        let mut pl = [0u8; 9];
        pl[0] = 8;
        pl[1..5].copy_from_slice(&freq_hz.to_le_bytes());
        pl[5] = reg40_m;
        pl[6] = reg51_gain & 0x7F;
        pl[7] = pa_dac;
        pl[8] = 1 | if flea_only { 2 } else { 0 };
        self.send_frame(FRAME_PHASED_IQ, &pl)
    }

    /// Trigger zero-RF PA-off BK4829 -> SI4732 leakage pulse (`PHASED_IQ` subcmd 10, `18..30 MHz`)
    /// so each node's SI4732 sees its own tight 26 MHz BK4829 crystal right at DC for `< 1 Hz` HF pre-alignment.
    pub fn send_hf_prealign(&mut self, freq_hz: u32) -> Result<(), String> {
        let mut pl = [0u8; 5];
        pl[0] = 10;
        pl[1..5].copy_from_slice(&freq_hz.to_le_bytes());
        self.send_frame(FRAME_PHASED_IQ, &pl)
    }

    /// Non-blocking drain of all waiting `DecodedIq` events (and optional `PHASED_IQ [4]` PNT fixes).
    pub fn drain_packets(&mut self) -> (Vec<DecodedIq>, Option<NodeGpsFix>) {
        let mut buf = [0u8; 2048];
        let deadline = Instant::now() + Duration::from_millis(6);
        while Instant::now() < deadline {
            match self.io.read(&mut buf) {
                Ok(n) if n > 0 => self.rx_raw.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }

        let mut packets = Vec::new();
        let mut gps = None;
        while let Some(zero_pos) = self.rx_raw.iter().position(|&b| b == 0) {
            let encoded: Vec<u8> = self.rx_raw.drain(..=zero_pos).collect();
            let raw = &encoded[..encoded.len().saturating_sub(1)];
            if raw.is_empty() {
                continue;
            }
            if let Some(frame) = cobs_decode(raw) {
                if frame.len() < 4 {
                    continue;
                }
                let body = &frame[..frame.len() - 2];
                let crc_got = u16::from_le_bytes([frame[frame.len() - 2], frame[frame.len() - 1]]);
                if crc16_ccitt(body) != crc_got || body.len() < 2 {
                    continue;
                }
                // Event frames: body[0] == FRAME_EVENT (0x51), body[1] == ev_cnt, body[2] == 0x67, body[3..] == IqPacket.
                // Reply frames: body[0] == ty | 0x80, body[1] == seq, body[2] == status (0=OK), body[3..] == payload.
                if body[0] == FRAME_EVENT && body.len() >= 3 + PACKET_BYTES && body[2] == FRAME_PHASED_IQ {
                    if let Some(pkt) = DecodedIq::decode(&body[3..3 + PACKET_BYTES]) {
                        packets.push(pkt);
                    }
                } else if body[0] == (FRAME_PHASED_IQ | 0x80) && body.len() >= 3 + 18 && body[2] == 0 {
                    if let Some(fix) = decode_phased_pnt_reply(&body[3..]) {
                        gps = Some(fix);
                    }
                } else if body[0] == (FRAME_INFO | 0x80) && body.len() >= 3 + 14 && body[2] == 0 {
                    if let Some(id) = decode_short_radio_id_from_info(&body[3..]) {
                        self.radio_id = Some(id);
                    }
                } else if body[0] == (FRAME_UI | 0x80) && body.len() >= 3 + 12 && body[2] == 0 {
                    if let Some(fw) = decode_fw_build_from_ui_radio(&body[3..]) {
                        self.fw_build = Some(fw);
                    }
                }
            }
        }
        (packets, gps)
    }

    fn send_frame(&mut self, msg: u8, payload: &[u8]) -> Result<(), String> {
        let seq = self.seq;
        self.seq = if self.seq == 255 { 1 } else { self.seq + 1 };
        let mut body = Vec::with_capacity(2 + payload.len() + 2);
        body.push(msg);
        body.push(seq);
        body.extend_from_slice(payload);
        let crc = crc16_ccitt(&body);
        body.extend_from_slice(&crc.to_le_bytes());
        let mut wire = Vec::with_capacity(body.len() + 4);
        wire.push(0);
        wire.extend_from_slice(&cobs_encode(&body));
        wire.push(0);
        self.io
            .write_all(&wire)
            .map_err(|e| format!("write {}: {e}", self.port_spec))
    }
}

fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn cobs_encode(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len() + src.len() / 254 + 2);
    let mut code_idx = 0usize;
    out.push(0);
    let mut code = 1u8;
    for &b in src {
        if b == 0 {
            out[code_idx] = code;
            code_idx = out.len();
            out.push(0);
            code = 1;
        } else {
            out.push(b);
            code += 1;
            if code == 0xFF {
                out[code_idx] = code;
                code_idx = out.len();
                out.push(0);
                code = 1;
            }
        }
    }
    out[code_idx] = code;
    out
}

fn cobs_decode(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0usize;
    while i < src.len() {
        let code = src[i] as usize;
        if code == 0 || i + code > src.len() + 1 {
            return None;
        }
        i += 1;
        for _ in 1..code {
            if i >= src.len() {
                return None;
            }
            out.push(src[i]);
            i += 1;
        }
        if code < 0xFF && i < src.len() {
            out.push(0);
        }
    }
    Some(out)
}

/// Compute exact 10 Hz BK4829 base PLL frequency (`freq_hz`) and `REG_40` (`exp = 2`) mantissa `m` (`0..=255`)
/// for CDCSS all-ones sub-Hz placement at `target_hz` (`>= 18 MHz`).
/// At `gain = 64`, silicon-measured offset is `f_off(m) = 91.1 + 0.3612 * m` Hz (`±0.18 Hz` accuracy).
pub fn plan_subhz_pll_m(target_hz: f64, gain: u8) -> (u32, u8) {
    let g = (gain.max(1) as f64) / 64.0;
    let base_off = 91.1 * g;
    let slope = (0.3612 * g).max(1e-4);
    // Aim for mid-mantissa (~128) so smooth ±40 Hz live phase steering never saturates 0..255!
    let mid_off = base_off + slope * 128.0;
    let pll_10hz = ((target_hz - mid_off) / 10.0).floor().max(1_800_000.0) as u64;
    let rem_hz = target_hz - (pll_10hz as f64) * 10.0;
    let m = ((rem_hz - base_off) / slope).round().clamp(0.0, 255.0) as u8;
    ((pll_10hz * 10) as u32, m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subhz_pll_m_lands_within_half_lsb() {
        for &target in &[21_225_750.3, 28_075_123.7, 50_314_250.0, 144_201_250.4, 432_101_250.2] {
            let (pll_hz, m) = plan_subhz_pll_m(target, 64);
            let actual = (pll_hz as f64) + 91.1 + 0.3612 * (m as f64);
            assert!(
                (actual - target).abs() < 0.25,
                "target={target} pll={pll_hz} m={m} actual={actual}"
            );
            assert!((100..=160).contains(&m), "mid-range headroom expected, got m={m}");
        }
    }

    fn mk_pnt_payload(kind: u8, sats: u8, hdop_x10: u16, lat_e7: i32, lon_e7: i32, alt_dm: i32, age_s: u16) -> [u8; 18] {
        let mut p = [0u8; 18];
        p[0] = kind;
        p[1] = sats;
        p[2..4].copy_from_slice(&hdop_x10.to_le_bytes());
        p[4..8].copy_from_slice(&lat_e7.to_le_bytes());
        p[8..12].copy_from_slice(&lon_e7.to_le_bytes());
        p[12..16].copy_from_slice(&alt_dm.to_le_bytes());
        p[16..18].copy_from_slice(&age_s.to_le_bytes());
        p
    }

    #[test]
    fn decodes_3d_2d_and_nofix_pnt() {
        let p3 = mk_pnt_payload(3, 9, 11, 417_961_800, -875_952_700, 1835, 1);
        let f3 = decode_phased_pnt_reply(&p3).expect("3D fix should decode");
        assert_eq!(f3.kind, 3);
        assert_eq!(f3.sats_used, 9);
        assert_eq!(f3.hdop_x10, 11);
        assert!((f3.lat_deg - 41.79618).abs() < 1e-6);
        assert!((f3.lon_deg + 87.59527).abs() < 1e-6);
        assert!((f3.alt_m.unwrap() - 183.5).abs() < 1e-6);

        let p2 = mk_pnt_payload(2, 5, 18, 417_961_800, -875_952_700, i32::MIN, 3);
        let f2 = decode_phased_pnt_reply(&p2).expect("2D fix should decode");
        assert_eq!(f2.kind, 2);
        assert!(f2.alt_m.is_none());

        let p0 = mk_pnt_payload(0, 0, 0, 417_961_800, -875_952_700, i32::MIN, 0xFFFF);
        assert!(decode_phased_pnt_reply(&p0).is_none());
    }

    #[test]
    fn decodes_fw_build_from_ui_radio_reply() {
        // Body after status byte: [more_flag, ascii...]
        let mut payload = vec![0u8];
        payload.extend_from_slice(b"firmware version=v0.9.8 build=8b154ff official=0 tx=1 bench=0 dry=0\nradio uid=0YGMJ");
        assert_eq!(decode_fw_build_from_ui_radio(&payload).as_deref(), Some("8b154ff"));

        // more_flag=1 also decodes cleanly
        let mut more = vec![1u8];
        more.extend_from_slice(b"firmware version=v0.9.8 build=57bbb00");
        assert_eq!(decode_fw_build_from_ui_radio(&more).as_deref(), Some("57bbb00"));

        // Missing build= token or short payload returns None
        let mut no_build = vec![0u8];
        no_build.extend_from_slice(b"radio uid=0YGMJ");
        assert_eq!(decode_fw_build_from_ui_radio(&no_build), None);
        assert_eq!(decode_fw_build_from_ui_radio(&[0, b'h', b'i']), None);
    }
}
