//! Pure-Rust Bluetooth 5.x HCI H4 packet builders, event decoders, and controller feature formatters.

pub const H4_CMD: u8 = 0x01;
pub const H4_ACL: u8 = 0x02;
pub const H4_EVT: u8 = 0x04;

// ---- HCI Opcodes (OGF << 10 | OCF) ----
pub const OP_DISCONNECT: u16 = 0x0406;
pub const OP_READ_REMOTE_VERSION: u16 = 0x041D;
pub const OP_SET_EVENT_MASK: u16 = 0x0C01;
pub const OP_RESET: u16 = 0x0C03;
pub const OP_READ_LOCAL_VERSION: u16 = 0x1001;
pub const OP_READ_BUFFER_SIZE: u16 = 0x1005;
pub const OP_READ_BD_ADDR: u16 = 0x1009;
pub const OP_READ_RSSI: u16 = 0x1405;

// LE Controller Commands (OGF = 0x08)
pub const OP_LE_SET_EVENT_MASK: u16 = 0x2001;
pub const OP_LE_READ_BUFFER_SIZE: u16 = 0x2002;
pub const OP_LE_READ_LOCAL_FEATURES: u16 = 0x2003;
pub const OP_LE_SET_SCAN_PARAMS: u16 = 0x200B;
pub const OP_LE_SET_SCAN_ENABLE: u16 = 0x200C;
pub const OP_LE_CREATE_CONN: u16 = 0x200D;
pub const OP_LE_CREATE_CONN_CANCEL: u16 = 0x200E;
pub const OP_LE_CONN_UPDATE: u16 = 0x2013;
pub const OP_LE_SET_HOST_CH_CLASS: u16 = 0x2014;
pub const OP_LE_READ_CH_MAP: u16 = 0x2015;
pub const OP_LE_READ_REMOTE_FEATURES: u16 = 0x2016;
pub const OP_LE_SET_DATA_LENGTH: u16 = 0x2022;
pub const OP_LE_READ_MAX_DATA_LENGTH: u16 = 0x202F;
pub const OP_LE_READ_PHY: u16 = 0x2030;
pub const OP_LE_SET_PHY: u16 = 0x2032;

// ---- HCI Event Codes ----
pub const EVT_DISCONN_COMPLETE: u8 = 0x05;
pub const EVT_READ_REMOTE_VER_COMPLETE: u8 = 0x0C;
pub const EVT_CMD_COMPLETE: u8 = 0x0E;
pub const EVT_CMD_STATUS: u8 = 0x0F;
pub const EVT_NUM_COMPLETED_PKTS: u8 = 0x13;
pub const EVT_LE_META: u8 = 0x3E;

// LE Meta Subevent Codes
pub const LE_SUB_CONN_COMPLETE: u8 = 0x01;
pub const LE_SUB_ADV_REPORT: u8 = 0x02;
pub const LE_SUB_CONN_UPDATE_COMPLETE: u8 = 0x03;
pub const LE_SUB_READ_REMOTE_FEATURES: u8 = 0x04;
pub const LE_SUB_DATA_LENGTH_CHANGE: u8 = 0x07;
pub const LE_SUB_ENHANCED_CONN_COMPLETE: u8 = 0x0A;
pub const LE_SUB_PHY_UPDATE_COMPLETE: u8 = 0x0C;

/// Build an H4 HCI Command packet `[0x01, op_lo, op_hi, len, params...]`.
pub fn build_cmd(opcode: u16, params: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + params.len());
    out.push(H4_CMD);
    out.extend_from_slice(&opcode.to_le_bytes());
    out.push(params.len() as u8);
    out.extend_from_slice(params);
    out
}

/// Build an H4 HCI ACL Data packet for an LE-U connection (`PB = 0x00` for first fragment, `0x01` continuation).
pub fn build_acl(handle: u16, first_frag: bool, payload: &[u8]) -> Vec<u8> {
    let pb: u16 = if first_frag { 0x0000 } else { 0x1000 };
    let hdr = (handle & 0x0FFF) | pb;
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(H4_ACL);
    out.extend_from_slice(&hdr.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Build `HCI_LE_Set_Scan_Parameters` (active scan, 100% duty cycle or configurable window).
pub fn cmd_le_set_scan_params(active: bool, interval_0625ms: u16, window_0625ms: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(7);
    p.push(if active { 0x01 } else { 0x00 });
    p.extend_from_slice(&interval_0625ms.to_le_bytes());
    p.extend_from_slice(&window_0625ms.to_le_bytes());
    p.push(0x00); // Own addr type: Public
    p.push(0x00); // Filter policy: Accept all
    build_cmd(OP_LE_SET_SCAN_PARAMS, &p)
}

#[allow(dead_code)]
pub fn cmd_le_set_scan_enable(enable: bool, filter_dups: bool) -> Vec<u8> {
    build_cmd(OP_LE_SET_SCAN_ENABLE, &[u8::from(enable), u8::from(filter_dups)])
}

/// Build `HCI_LE_Create_Connection` with explicit scan duty, CI (`units of 1.25 ms`), and CE length (`units of 0.625 ms`).
#[allow(clippy::too_many_arguments)]
pub fn cmd_le_create_conn_ext(
    peer_addr_le: [u8; 6],
    peer_addr_type: u8,
    scan_interval_0625: u16,
    scan_window_0625: u16,
    ci_min_125: u16,
    ci_max_125: u16,
    latency: u16,
    supervision_10ms: u16,
    ce_min_0625: u16,
    ce_max_0625: u16,
) -> Vec<u8> {
    let mut p = Vec::with_capacity(25);
    p.extend_from_slice(&scan_interval_0625.to_le_bytes());
    p.extend_from_slice(&scan_window_0625.to_le_bytes());
    p.push(0x00); // Initiator filter policy: use peer address
    p.push(peer_addr_type);
    p.extend_from_slice(&peer_addr_le);
    p.push(0x00); // Own addr type: Public
    p.extend_from_slice(&ci_min_125.to_le_bytes());
    p.extend_from_slice(&ci_max_125.to_le_bytes());
    p.extend_from_slice(&latency.to_le_bytes());
    p.extend_from_slice(&supervision_10ms.to_le_bytes());
    p.extend_from_slice(&ce_min_0625.to_le_bytes());
    p.extend_from_slice(&ce_max_0625.to_le_bytes());
    build_cmd(OP_LE_CREATE_CONN, &p)
}

/// Build `HCI_LE_Create_Connection` with 100% initiator scan duty (fastest when idle).
#[allow(clippy::too_many_arguments)]
pub fn cmd_le_create_conn(
    peer_addr_le: [u8; 6],
    peer_addr_type: u8,
    ci_min_125: u16,
    ci_max_125: u16,
    latency: u16,
    supervision_10ms: u16,
    ce_min_0625: u16,
    ce_max_0625: u16,
) -> Vec<u8> {
    cmd_le_create_conn_ext(
        peer_addr_le,
        peer_addr_type,
        0x0060,
        0x0060,
        ci_min_125,
        ci_max_125,
        latency,
        supervision_10ms,
        ce_min_0625,
        ce_max_0625,
    )
}

pub fn cmd_le_conn_update(
    handle: u16,
    ci_min_125: u16,
    ci_max_125: u16,
    latency: u16,
    supervision_10ms: u16,
    ce_min_0625: u16,
    ce_max_0625: u16,
) -> Vec<u8> {
    let mut p = Vec::with_capacity(14);
    p.extend_from_slice(&handle.to_le_bytes());
    p.extend_from_slice(&ci_min_125.to_le_bytes());
    p.extend_from_slice(&ci_max_125.to_le_bytes());
    p.extend_from_slice(&latency.to_le_bytes());
    p.extend_from_slice(&supervision_10ms.to_le_bytes());
    p.extend_from_slice(&ce_min_0625.to_le_bytes());
    p.extend_from_slice(&ce_max_0625.to_le_bytes());
    build_cmd(OP_LE_CONN_UPDATE, &p)
}

pub fn cmd_le_set_data_length(handle: u16, tx_octets: u16, tx_time_us: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(6);
    p.extend_from_slice(&handle.to_le_bytes());
    p.extend_from_slice(&tx_octets.to_le_bytes());
    p.extend_from_slice(&tx_time_us.to_le_bytes());
    build_cmd(OP_LE_SET_DATA_LENGTH, &p)
}

/// Request preferred TX/RX PHYs: bit 0 = 1M, bit 1 = 2M, bit 2 = Coded.
pub fn cmd_le_set_phy(handle: u16, tx_phys: u8, rx_phys: u8) -> Vec<u8> {
    let mut p = Vec::with_capacity(7);
    p.extend_from_slice(&handle.to_le_bytes());
    p.push(0x00); // All_PHYS: host has preference for both TX and RX
    p.push(tx_phys);
    p.push(rx_phys);
    p.extend_from_slice(&0u16.to_le_bytes()); // PHY_options
    build_cmd(OP_LE_SET_PHY, &p)
}

pub fn cmd_disconnect(handle: u16, reason: u8) -> Vec<u8> {
    let mut p = Vec::with_capacity(3);
    p.extend_from_slice(&handle.to_le_bytes());
    p.push(reason);
    build_cmd(OP_DISCONNECT, &p)
}

#[derive(Debug, Clone)]
pub struct AdvReport {
    #[allow(dead_code)]
    pub event_type: u8,
    pub addr_type: u8,
    pub addr_le: [u8; 6],
    pub data: Vec<u8>,
    pub rssi: i8,
}

impl AdvReport {
    pub fn name(&self) -> Option<String> {
        let mut i = 0;
        while i < self.data.len() {
            let len = self.data[i] as usize;
            if len == 0 || i + 1 + len > self.data.len() {
                break;
            }
            let ad_type = self.data[i + 1];
            if ad_type == 0x09 || ad_type == 0x08 {
                return Some(String::from_utf8_lossy(&self.data[i + 2..i + 1 + len]).to_string());
            }
            i += 1 + len;
        }
        None
    }

    pub fn uuids16(&self) -> Vec<u16> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.data.len() {
            let len = self.data[i] as usize;
            if len == 0 || i + 1 + len > self.data.len() {
                break;
            }
            let ad_type = self.data[i + 1];
            if ad_type == 0x02 || ad_type == 0x03 {
                let body = &self.data[i + 2..i + 1 + len];
                for ch in body.chunks_exact(2) {
                    out.push(u16::from_le_bytes([ch[0], ch[1]]));
                }
            }
            i += 1 + len;
        }
        out
    }
}

pub fn parse_le_adv_reports(params: &[u8]) -> Vec<AdvReport> {
    let mut out = Vec::new();
    if params.len() < 2 {
        return out;
    }
    let num = params[1] as usize;
    let mut pos = 2;
    for _ in 0..num {
        if pos + 9 > params.len() {
            break;
        }
        let event_type = params[pos];
        let addr_type = params[pos + 1];
        let mut addr_le = [0u8; 6];
        addr_le.copy_from_slice(&params[pos + 2..pos + 8]);
        let dlen = params[pos + 8] as usize;
        pos += 9;
        if pos + dlen + 1 > params.len() {
            break;
        }
        let data = params[pos..pos + dlen].to_vec();
        let rssi = params[pos + dlen] as i8;
        pos += dlen + 1;
        out.push(AdvReport {
            event_type,
            addr_type,
            addr_le,
            data,
            rssi,
        });
    }
    out
}

pub fn format_mac(addr_le: [u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        addr_le[5], addr_le[4], addr_le[3], addr_le[2], addr_le[1], addr_le[0]
    )
}

pub fn parse_mac(s: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if parts.len() != 6 {
        return Err(format!("invalid MAC '{s}' (expected AA:BB:CC:DD:EE:FF)"));
    }
    let mut le = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        let b = u8::from_str_radix(p, 16).map_err(|_| format!("invalid hex byte '{p}' in MAC '{s}'"))?;
        le[5 - i] = b;
    }
    Ok(le)
}

pub fn parse_afh_map(hex: &str) -> Result<[u8; 5], String> {
    let clean: String = hex.chars().filter(|c| !c.is_whitespace() && *c != ':' && *c != '-').collect();
    let clean = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")).unwrap_or(&clean);
    if clean.len() != 10 {
        return Err(format!("AFH map must be 10 hex chars (5 bytes), got '{hex}'"));
    }
    let mut out = [0u8; 5];
    for i in 0..5 {
        out[i] = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)
            .map_err(|_| format!("invalid hex in AFH map '{hex}'"))?;
    }
    // Top 3 bits of byte 4 (channels 37, 38, 39) must be 0 per Core Spec.
    out[4] &= 0x1F;
    Ok(out)
}

pub fn ble_version_name(ver: u8) -> &'static str {
    match ver {
        6 => "4.0",
        7 => "4.1",
        8 => "4.2",
        9 => "5.0",
        10 => "5.1",
        11 => "5.2",
        12 => "5.3",
        13 => "5.4",
        _ => "unknown",
    }
}

pub fn phy_name(phy: u8) -> &'static str {
    match phy {
        1 => "LE 1M",
        2 => "LE 2M",
        3 => "LE Coded",
        _ => "Unknown",
    }
}

pub fn hci_status_name(s: u8) -> &'static str {
    match s {
        0x00 => "OK",
        0x01 => "Unknown HCI Command",
        0x02 => "Unknown Connection Identifier",
        0x08 => "Connection Timeout",
        0x0C => "Command Disallowed",
        0x11 => "Unsupported Feature or Parameter Value",
        0x12 => "Invalid HCI Command Parameters",
        0x13 => "Remote User Terminated Connection",
        0x16 => "Connection Terminated By Local Host",
        0x1A => "Unsupported Remote / LMP Feature",
        0x22 => "LL Response Timeout",
        0x3B => "Unacceptable Connection Parameters",
        0x3E => "Connection Failed to be Established",
        _ => "Other",
    }
}

/// Decode key BLE 4.0–5.3 LE Feature bits (Core Spec Vol 6 Part B §4.6).
pub fn decode_le_features(bits: u64) -> Vec<&'static str> {
    const TABLE: &[(u8, &str)] = &[
        (0, "LE_Encryption"),
        (1, "Conn_Param_Req_Proc"),
        (2, "Ext_Reject_Ind"),
        (3, "Periph_Init_Feat_Exch"),
        (4, "LE_Ping"),
        (5, "LE_Data_Packet_Length_Ext(DLE)"),
        (6, "LL_Privacy"),
        (7, "Ext_Scanner_Filter"),
        (8, "LE_2M_PHY"),
        (9, "Stable_Mod_Idx_TX"),
        (10, "Stable_Mod_Idx_RX"),
        (11, "LE_Coded_PHY"),
        (12, "LE_Ext_Adv"),
        (13, "LE_Periodic_Adv"),
        (14, "Channel_Selection_Alg_#2"),
        (15, "LE_Power_Class_1"),
        (16, "Min_Used_Channels"),
    ];
    let mut out = Vec::new();
    for &(bit, name) in TABLE {
        if (bits & (1u64 << bit)) != 0 {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_and_afh_roundtrip() {
        let le = parse_mac("11:22:33:6B:66:C0").unwrap();
        assert_eq!(le, [0xC0, 0x66, 0x6B, 0x33, 0x22, 0x11]);
        assert_eq!(format_mac(le), "11:22:33:6B:66:C0");
        assert_eq!(parse_afh_map("FFFFFFFF1F").unwrap(), [0xFF, 0xFF, 0xFF, 0xFF, 0x1F]);
        assert_eq!(parse_afh_map("0xFFFFFFFFEF").unwrap(), [0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
    }

    #[test]
    fn decode_adv_report_extracts_name_and_uuid16() {
        // 1 report: event=0, addr_type=0, addr=C0 66 6B 33 22 11, data=[03 03 E0 FF, 0E 09 "walkie-talkie"], rssi=-62
        let mut pl = vec![LE_SUB_ADV_REPORT, 1, 0, 0, 0xC0, 0x66, 0x6B, 0x33, 0x22, 0x11];
        let mut ad = vec![0x03, 0x03, 0xE0, 0xFF, 14, 0x09];
        ad.extend_from_slice(b"walkie-talkie");
        pl.push(ad.len() as u8);
        pl.extend_from_slice(&ad);
        pl.push((-62i8) as u8);
        let reps = parse_le_adv_reports(&pl);
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].name().as_deref(), Some("walkie-talkie"));
        assert_eq!(reps[0].uuids16(), vec![0xFFE0]);
        assert_eq!(reps[0].rssi, -62);
    }

    #[test]
    fn feature_bits_decode_dle_and_2m_phy() {
        let f = decode_le_features((1 << 5) | (1 << 8) | (1 << 14));
        assert!(f.contains(&"LE_Data_Packet_Length_Ext(DLE)"));
        assert!(f.contains(&"LE_2M_PHY"));
        assert!(f.contains(&"Channel_Selection_Alg_#2"));
    }
}
