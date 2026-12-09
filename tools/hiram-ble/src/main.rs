mod att;
mod bridge;
mod ferrite;
mod hci;
mod hci_sock;

use std::collections::BTreeMap;
use std::io;
use std::time::{Duration, Instant};

use att::*;
use ferrite::*;
use hci::*;
use hci_sock::HciUserSocket;

struct ControllerInfo {
    hci_ver: u8,
    hci_rev: u16,
    lmp_ver: u8,
    manufacturer: u16,
    bd_addr: [u8; 6],
    le_acl_len: u16,
    le_acl_num: u8,
    le_features: u64,
    max_tx_octets: u16,
    max_tx_time: u16,
    max_rx_octets: u16,
    max_rx_time: u16,
}

struct HciCentral {
    sock: HciUserSocket,
    info: ControllerInfo,
    reasm: L2capReassembler,
    pending_ntfs: Vec<(u16, Vec<u8>, Instant)>,
    pending_att: Vec<Vec<u8>>,
    acl_credits: usize,
    last_conn_interval_125: u16,
    last_data_len: Option<(u16, u16, u16, u16)>,
    last_phy: Option<(u8, u8)>,
    remote_features: Option<u64>,
    remote_version: Option<(u8, u16, u16)>,
    disconnected_reason: Option<u8>,
}

impl HciCentral {
    fn open(dev_id: u16, afh_map: Option<[u8; 5]>) -> io::Result<Self> {
        let sock = HciUserSocket::open(dev_id)?;
        let mut c = Self {
            sock,
            info: ControllerInfo {
                hci_ver: 0,
                hci_rev: 0,
                lmp_ver: 0,
                manufacturer: 0,
                bd_addr: [0; 6],
                le_acl_len: 27,
                le_acl_num: 1,
                le_features: 0,
                max_tx_octets: 27,
                max_tx_time: 328,
                max_rx_octets: 27,
                max_rx_time: 328,
            },
            reasm: L2capReassembler::default(),
            pending_ntfs: Vec::new(),
            pending_att: Vec::new(),
            acl_credits: 1,
            last_conn_interval_125: 0,
            last_data_len: None,
            last_phy: None,
            remote_features: None,
            remote_version: None,
            disconnected_reason: None,
        };
        c.init_controller(afh_map)?;
        Ok(c)
    }

    fn send_cmd_wait(&mut self, opcode: u16, params: &[u8], timeout: Duration) -> io::Result<Vec<u8>> {
        self.sock.write_packet(&build_cmd(opcode, params))?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some((pkt, ts)) = self.sock.read_packet(rem.min(Duration::from_millis(200)))? else {
                continue;
            };
            if pkt.len() >= 6 && pkt[0] == H4_EVT && pkt[1] == EVT_CMD_COMPLETE {
                let op = u16::from_le_bytes([pkt[4], pkt[5]]);
                if op == opcode {
                    return Ok(pkt[6..].to_vec());
                }
            }
            if pkt.len() >= 7 && pkt[0] == H4_EVT && pkt[1] == EVT_CMD_STATUS {
                let status = pkt[3];
                let op = u16::from_le_bytes([pkt[5], pkt[6]]);
                if op == opcode {
                    return Ok(vec![status]);
                }
            }
            self.handle_async_packet(&pkt, ts);
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("HCI cmd 0x{opcode:04X} timed out"),
        ))
    }

    fn handle_async_packet(&mut self, pkt: &[u8], ts: Instant) {
        if pkt.is_empty() {
            return;
        }
        match pkt[0] {
            H4_ACL if pkt.len() >= 5 => {
                let hdr = u16::from_le_bytes([pkt[1], pkt[2]]);
                let pb = ((hdr >> 12) & 0x3) as u8;
                let len = u16::from_le_bytes([pkt[3], pkt[4]]) as usize;
                let end = (5 + len).min(pkt.len());
                if let Some((cid, pdu)) = self.reasm.push(pb, &pkt[5..end]) {
                    if cid == L2CAP_CID_ATT && !pdu.is_empty() {
                        if pdu[0] == ATT_HANDLE_VALUE_NTF && pdu.len() >= 3 {
                            let h = u16::from_le_bytes([pdu[1], pdu[2]]);
                            self.pending_ntfs.push((h, pdu[3..].to_vec(), ts));
                        } else {
                            self.pending_att.push(pdu);
                        }
                    }
                }
            }
            H4_EVT if pkt.len() >= 3 => {
                let code = pkt[1];
                let pl = &pkt[3..];
                match code {
                    EVT_NUM_COMPLETED_PKTS if !pl.is_empty() => {
                        let n = pl[0] as usize;
                        for i in 0..n {
                            let off = 1 + i * 4;
                            if off + 4 <= pl.len() {
                                let cnt = u16::from_le_bytes([pl[off + 2], pl[off + 3]]) as usize;
                                self.acl_credits = (self.acl_credits + cnt).min(self.info.le_acl_num.max(1) as usize);
                            }
                        }
                    }
                    EVT_DISCONN_COMPLETE if pl.len() >= 4 => {
                        self.disconnected_reason = Some(pl[3]);
                    }
                    EVT_READ_REMOTE_VER_COMPLETE if pl.len() >= 8 && pl[0] == 0 => {
                        let ver = pl[3];
                        let comp = u16::from_le_bytes([pl[4], pl[5]]);
                        let sub = u16::from_le_bytes([pl[6], pl[7]]);
                        self.remote_version = Some((ver, comp, sub));
                    }
                    EVT_LE_META if !pl.is_empty() => match pl[0] {
                        LE_SUB_CONN_UPDATE_COMPLETE if pl.len() >= 10 && pl[1] == 0 => {
                            self.last_conn_interval_125 = u16::from_le_bytes([pl[4], pl[5]]);
                        }
                        LE_SUB_READ_REMOTE_FEATURES if pl.len() >= 12 && pl[1] == 0 => {
                            let mut b = [0u8; 8];
                            b.copy_from_slice(&pl[4..12]);
                            self.remote_features = Some(u64::from_le_bytes(b));
                        }
                        LE_SUB_DATA_LENGTH_CHANGE if pl.len() >= 11 => {
                            let tx_o = u16::from_le_bytes([pl[3], pl[4]]);
                            let tx_t = u16::from_le_bytes([pl[5], pl[6]]);
                            let rx_o = u16::from_le_bytes([pl[7], pl[8]]);
                            let rx_t = u16::from_le_bytes([pl[9], pl[10]]);
                            self.last_data_len = Some((tx_o, tx_t, rx_o, rx_t));
                        }
                        LE_SUB_PHY_UPDATE_COMPLETE if pl.len() >= 6 && pl[1] == 0 => {
                            self.last_phy = Some((pl[4], pl[5]));
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn init_controller(&mut self, afh_map: Option<[u8; 5]>) -> io::Result<()> {
        let r = self.send_cmd_wait(OP_RESET, &[], Duration::from_secs(3))?;
        if r.first().copied() != Some(0) {
            return Err(io::Error::new(io::ErrorKind::Other, format!("HCI_Reset failed: {r:02X?}")));
        }
        // Enable all standard + LE Meta events (bit 61 = LE Meta).
        let _ = self.send_cmd_wait(OP_SET_EVENT_MASK, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3F], Duration::from_secs(1))?;
        let _ = self.send_cmd_wait(OP_LE_SET_EVENT_MASK, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], Duration::from_secs(1))?;

        if let Ok(v) = self.send_cmd_wait(OP_READ_LOCAL_VERSION, &[], Duration::from_secs(1)) {
            if v.len() >= 9 && v[0] == 0 {
                self.info.hci_ver = v[1];
                self.info.hci_rev = u16::from_le_bytes([v[2], v[3]]);
                self.info.lmp_ver = v[4];
                self.info.manufacturer = u16::from_le_bytes([v[5], v[6]]);
            }
        }
        if let Ok(a) = self.send_cmd_wait(OP_READ_BD_ADDR, &[], Duration::from_secs(1)) {
            if a.len() >= 7 && a[0] == 0 {
                self.info.bd_addr.copy_from_slice(&a[1..7]);
            }
        }
        if let Ok(b) = self.send_cmd_wait(OP_LE_READ_BUFFER_SIZE, &[], Duration::from_secs(1)) {
            if b.len() >= 4 && b[0] == 0 {
                self.info.le_acl_len = u16::from_le_bytes([b[1], b[2]]);
                self.info.le_acl_num = b[3];
            }
        }
        if self.info.le_acl_len == 0 || self.info.le_acl_num == 0 {
            if let Ok(b) = self.send_cmd_wait(OP_READ_BUFFER_SIZE, &[], Duration::from_secs(1)) {
                if b.len() >= 6 && b[0] == 0 {
                    self.info.le_acl_len = u16::from_le_bytes([b[1], b[2]]);
                    self.info.le_acl_num = u16::from_le_bytes([b[4], b[5]]).min(255) as u8;
                }
            }
        }
        self.acl_credits = self.info.le_acl_num.max(1) as usize;
        if let Ok(f) = self.send_cmd_wait(OP_LE_READ_LOCAL_FEATURES, &[], Duration::from_secs(1)) {
            if f.len() >= 9 && f[0] == 0 {
                let mut arr = [0u8; 8];
                arr.copy_from_slice(&f[1..9]);
                self.info.le_features = u64::from_le_bytes(arr);
            }
        }
        if let Ok(d) = self.send_cmd_wait(OP_LE_READ_MAX_DATA_LENGTH, &[], Duration::from_secs(1)) {
            if d.len() >= 9 && d[0] == 0 {
                self.info.max_tx_octets = u16::from_le_bytes([d[1], d[2]]);
                self.info.max_tx_time = u16::from_le_bytes([d[3], d[4]]);
                self.info.max_rx_octets = u16::from_le_bytes([d[5], d[6]]);
                self.info.max_rx_time = u16::from_le_bytes([d[7], d[8]]);
            }
        }
        if let Some(map) = afh_map {
            let st = self.send_cmd_wait(OP_LE_SET_HOST_CH_CLASS, &map, Duration::from_secs(1))?;
            println!(
                "Applied AFH channel map {:02X}{:02X}{:02X}{:02X}{:02X} -> status 0x{:02X} ({})",
                map[0], map[1], map[2], map[3], map[4],
                st.first().copied().unwrap_or(0xFF),
                hci_status_name(st.first().copied().unwrap_or(0xFF))
            );
        }
        Ok(())
    }

    fn print_info(&self) {
        let i = &self.info;
        println!("=== Controller hci{} (raw HCI_CHANNEL_USER — NO BlueZ) ===", self.sock.dev_id());
        println!("  BD_ADDR:      {}", format_mac(i.bd_addr));
        println!(
            "  Version:      BLE {} (HCI {}, LMP {}, rev 0x{:04X}, mfg {})",
            ble_version_name(i.hci_ver), i.hci_ver, i.lmp_ver, i.hci_rev, i.manufacturer
        );
        println!("  LE Buffers:   {} x {} B", i.le_acl_num, i.le_acl_len);
        println!(
            "  Max Data Len: TX {} B / {} us, RX {} B / {} us",
            i.max_tx_octets, i.max_tx_time, i.max_rx_octets, i.max_rx_time
        );
        println!("  LE Features:  0x{:016X}", i.le_features);
        println!("                {}", decode_le_features(i.le_features).join(", "));
    }

    fn scan(&mut self, secs: f64, show_all: bool) -> io::Result<Vec<([u8; 6], u8, String, i8)>> {
        // Active scan, 100% duty (interval = window = 0x0060 = 60 ms)
        let _ = self.send_cmd_wait(OP_LE_SET_SCAN_PARAMS, &cmd_le_set_scan_params(true, 0x0060, 0x0060)[4..], Duration::from_secs(1))?;
        let _ = self.send_cmd_wait(OP_LE_SET_SCAN_ENABLE, &[1, 0], Duration::from_secs(1))?;

        let mut seen: BTreeMap<[u8; 6], (u8, String, Vec<u16>, i8, usize, Option<Instant>, Vec<f64>)> = BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some((pkt, ts)) = self.sock.read_packet(rem.min(Duration::from_millis(100)))? else {
                continue;
            };
            if pkt.len() >= 5 && pkt[0] == H4_EVT && pkt[1] == EVT_LE_META && pkt[3] == LE_SUB_ADV_REPORT {
                for rep in parse_le_adv_reports(&pkt[3..]) {
                    let e = seen.entry(rep.addr_le).or_insert_with(|| {
                        (rep.addr_type, String::new(), Vec::new(), rep.rssi, 0, None, Vec::new())
                    });
                    if let Some(n) = rep.name() {
                        if !n.is_empty() {
                            e.1 = n;
                        }
                    }
                    for u in rep.uuids16() {
                        if !e.2.contains(&u) {
                            e.2.push(u);
                        }
                    }
                    e.3 = rep.rssi;
                    e.4 += 1;
                    if let Some(prev) = e.5 {
                        let dt = ts.saturating_duration_since(prev).as_secs_f64() * 1000.0;
                        if dt >= 5.0 {
                            e.6.push(dt);
                        }
                    }
                    e.5 = Some(ts);
                }
            }
        }
        let _ = self.send_cmd_wait(OP_LE_SET_SCAN_ENABLE, &[0, 0], Duration::from_secs(1));

        let mut matched = Vec::new();
        println!("\n=== Raw LE Scan ({:.1}s) ===", secs);
        for (addr, (atype, name, uuids, rssi, count, _, dts)) in &seen {
            let is_rt950 = name.to_ascii_lowercase().contains("walkie")
                || name.to_ascii_lowercase().contains("radtel")
                || uuids.contains(&0xFFE0);
            if !show_all && !is_rt950 {
                continue;
            }
            let avg_ms = if dts.is_empty() {
                0.0
            } else {
                dts.iter().sum::<f64>() / dts.len() as f64
            };
            let tag = if is_rt950 { " [RT-950/BT513]" } else { "" };
            let uuid_s: Vec<String> = uuids.iter().map(|u| format!("0x{u:04X}")).collect();
            println!(
                "  {} (type={})  RSSI={:>4} dBm  pkts={:<3} adv~{:>5.1}ms  uuids=[{}]  name=\"{}\"{}",
                format_mac(*addr),
                if *atype == 0 { "pub" } else { "rnd" },
                rssi,
                count,
                avg_ms,
                uuid_s.join(","),
                name,
                tag
            );
            matched.push((*addr, *atype, name.clone(), *rssi));
        }
        if matched.is_empty() {
            println!("  (no matching BLE devices found — use --all to list every nearby BLE advertiser)");
        }
        Ok(matched)
    }

    fn connect(&mut self, addr_le: [u8; 6], addr_type: u8, ci_125: u16, timeout: Duration) -> io::Result<(u16, u16)> {
        self.disconnected_reason = None;
        self.remote_features = None;
        self.remote_version = None;
        self.last_data_len = None;
        self.last_phy = None;

        // Reserve ~3.75 ms CE length (6 * 0.625 ms) so multiple radios can interleave cleanly.
        let pkt = cmd_le_create_conn(addr_le, addr_type, ci_125, ci_125.max(6), 0, 200, 4, 8);
        let st = self.send_cmd_wait(OP_LE_CREATE_CONN, &pkt[4..], Duration::from_secs(2))?;
        if st.first().copied() != Some(0) {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("LE_Create_Connection failed: 0x{:02X}", st.first().copied().unwrap_or(0xFF)),
            ));
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some((p, ts)) = self.sock.read_packet(rem.min(Duration::from_millis(150)))? else {
                continue;
            };
            if p.len() >= 19 && p[0] == H4_EVT && p[1] == EVT_LE_META
                && (p[3] == LE_SUB_CONN_COMPLETE || p[3] == LE_SUB_ENHANCED_CONN_COMPLETE)
            {
                let status = p[4];
                if status != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::Other,
                        format!("LE Connection Complete failed: 0x{status:02X} ({})", hci_status_name(status)),
                    ));
                }
                let handle = u16::from_le_bytes([p[5], p[6]]) & 0x0FFF;
                let ci_off = if p[3] == LE_SUB_ENHANCED_CONN_COMPLETE { 27 } else { 15 };
                let ci = if p.len() >= ci_off + 2 {
                    u16::from_le_bytes([p[ci_off], p[ci_off + 1]])
                } else {
                    ci_125
                };
                self.last_conn_interval_125 = ci;
                return Ok((handle, ci));
            }
            self.handle_async_packet(&p, ts);
        }
        let _ = self.send_cmd_wait(OP_LE_CREATE_CONN_CANCEL, &[], Duration::from_secs(1));
        Err(io::Error::new(io::ErrorKind::TimedOut, "LE_Create_Connection timed out"))
    }

    fn pump_until(&mut self, dur: Duration, mut stop_when: impl FnMut(&Self) -> bool) -> io::Result<()> {
        let deadline = Instant::now() + dur;
        while Instant::now() < deadline && !stop_when(self) && self.disconnected_reason.is_none() {
            let rem = deadline.saturating_duration_since(Instant::now());
            if let Some((pkt, ts)) = self.sock.read_packet(rem.min(Duration::from_millis(50)))? {
                self.handle_async_packet(&pkt, ts);
            }
        }
        Ok(())
    }

    fn send_att(&mut self, handle: u16, pdu: &[u8]) -> io::Result<()> {
        let frames = wrap_att_to_acl(handle, pdu, self.info.le_acl_len as usize);
        for f in frames {
            // Wait for ACL buffer credit if needed
            let wait_end = Instant::now() + Duration::from_secs(2);
            while self.acl_credits == 0 && Instant::now() < wait_end {
                if let Some((pkt, ts)) = self.sock.read_packet(Duration::from_millis(20))? {
                    self.handle_async_packet(&pkt, ts);
                }
            }
            if self.acl_credits > 0 {
                self.acl_credits -= 1;
            }
            self.sock.write_packet(&f)?;
        }
        Ok(())
    }

    fn att_request(&mut self, handle: u16, req: &[u8], timeout: Duration) -> io::Result<Vec<u8>> {
        self.pending_att.clear();
        self.send_att(handle, req)?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && self.disconnected_reason.is_none() {
            if !self.pending_att.is_empty() {
                return Ok(self.pending_att.remove(0));
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if let Some((pkt, ts)) = self.sock.read_packet(rem.min(Duration::from_millis(50)))? {
                self.handle_async_packet(&pkt, ts);
            }
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "ATT request timed out"))
    }

    fn discover_gatt(&mut self, handle: u16) -> io::Result<(Vec<GattService>, Vec<GattChar>)> {
        let mut svcs = Vec::new();
        let mut start = 0x0001u16;
        while start != 0 {
            let rsp = self.att_request(handle, &att_read_by_group_type_req(start, 0xFFFF, UUID_PRIMARY_SVC), Duration::from_secs(2))?;
            if rsp[0] == ATT_ERROR_RSP || rsp[0] != ATT_READ_BY_GROUP_TYPE_RSP || rsp.len() < 2 {
                break;
            }
            let item_len = rsp[1] as usize;
            if item_len < 6 {
                break;
            }
            let mut last_end = 0u16;
            for item in rsp[2..].chunks_exact(item_len) {
                let s = u16::from_le_bytes([item[0], item[1]]);
                let e = u16::from_le_bytes([item[2], item[3]]);
                let uuid = format_uuid(&item[4..]);
                svcs.push(GattService { start: s, end: e, uuid });
                last_end = e;
            }
            if last_end == 0xFFFF || last_end == 0 {
                break;
            }
            start = last_end.saturating_add(1);
        }

        let mut chars = Vec::new();
        for svc in &svcs {
            let mut cur = svc.start;
            while cur <= svc.end {
                let rsp = self.att_request(handle, &att_read_by_type_req(cur, svc.end, UUID_CHARACTERISTIC), Duration::from_secs(2))?;
                if rsp[0] == ATT_ERROR_RSP || rsp[0] != ATT_READ_BY_TYPE_RSP || rsp.len() < 2 {
                    break;
                }
                let item_len = rsp[1] as usize;
                if item_len < 7 {
                    break;
                }
                let mut last_h = cur;
                for item in rsp[2..].chunks_exact(item_len) {
                    let decl = u16::from_le_bytes([item[0], item[1]]);
                    let props = item[2];
                    let val_h = u16::from_le_bytes([item[3], item[4]]);
                    let uuid = format_uuid(&item[5..]);
                    chars.push(GattChar {
                        decl_handle: decl,
                        props,
                        value_handle: val_h,
                        uuid,
                        cccd_handle: None,
                    });
                    last_h = val_h;
                }
                if last_h >= svc.end {
                    break;
                }
                cur = last_h.saturating_add(1);
            }
        }

        // Find CCCDs (0x2902) for notifiable characteristics
        for i in 0..chars.len() {
            if chars[i].props & 0x30 == 0 {
                continue;
            }
            let range_start = chars[i].value_handle.saturating_add(1);
            let range_end = chars
                .get(i + 1)
                .map(|c| c.decl_handle.saturating_sub(1))
                .unwrap_or(range_start.saturating_add(4));
            if range_start > range_end {
                continue;
            }
            if let Ok(rsp) = self.att_request(handle, &att_find_info_req(range_start, range_end), Duration::from_secs(2)) {
                if rsp[0] == ATT_FIND_INFO_RSP && rsp.len() >= 2 && rsp[1] == 0x01 {
                    for pair in rsp[2..].chunks_exact(4) {
                        let dh = u16::from_le_bytes([pair[0], pair[1]]);
                        let du = u16::from_le_bytes([pair[2], pair[3]]);
                        if du == UUID_CCCD {
                            chars[i].cccd_handle = Some(dh);
                            break;
                        }
                    }
                }
            }
        }
        Ok((svcs, chars))
    }

    fn probe_device(
        &mut self,
        addr_le: [u8; 6],
        addr_type: u8,
        ci_ms: f64,
        bench_secs: f64,
        baud: u32,
        rate_hz: u16,
        bt_pace: Option<(u8, u16)>,
        bfp4: bool,
    ) -> io::Result<()> {
        let ci_125 = ((ci_ms / 1.25).round() as u16).clamp(6, 3200);
        println!(
            "\n=== Connecting to {} (type={}, requested CI={:.2} ms) ===",
            format_mac(addr_le),
            if addr_type == 0 { "public" } else { "random" },
            ci_125 as f64 * 1.25
        );
        let t0 = Instant::now();
        let (handle, actual_ci) = self.connect(addr_le, addr_type, ci_125, Duration::from_secs(10))?;
        println!(
            "  Connected in {:.0} ms! handle=0x{:04X}, initial CI={:.2} ms ({} x 1.25ms)",
            t0.elapsed().as_secs_f64() * 1000.0,
            handle,
            actual_ci as f64 * 1.25,
            actual_ci
        );

        // 1. Read RSSI & Channel Map
        if let Ok(r) = self.send_cmd_wait(OP_READ_RSSI, &handle.to_le_bytes(), Duration::from_secs(1)) {
            if r.len() >= 4 && r[0] == 0 {
                println!("  RSSI:         {} dBm", r[3] as i8);
            }
        }
        if let Ok(m) = self.send_cmd_wait(OP_LE_READ_CH_MAP, &handle.to_le_bytes(), Duration::from_secs(1)) {
            if m.len() >= 8 && m[0] == 0 {
                println!("  Channel Map:  {:02X}{:02X}{:02X}{:02X}{:02X}", m[3], m[4], m[5], m[6], m[7]);
            }
        }

        // 2. Remote Version & Remote LE Features
        let _ = self.send_cmd_wait(OP_READ_REMOTE_VERSION, &handle.to_le_bytes(), Duration::from_secs(1));
        let _ = self.send_cmd_wait(OP_LE_READ_REMOTE_FEATURES, &handle.to_le_bytes(), Duration::from_secs(1));
        self.pump_until(Duration::from_millis(900), |c| c.remote_version.is_some() && c.remote_features.is_some())?;
        if let Some((ver, comp, sub)) = self.remote_version {
            println!("  Remote Ver:   BLE {} (LMP {}, mfg=0x{:04X}, subver=0x{:04X})", ble_version_name(ver), ver, comp, sub);
        } else {
            println!("  Remote Ver:   (no reply)");
        }
        if let Some(rf) = self.remote_features {
            println!("  Remote Feats: 0x{:016X}", rf);
            println!("                {}", decode_le_features(rf).join(", "));
        } else {
            println!("  Remote Feats: (no reply)");
        }

        // 3. Test LE Data Length Extension (251 B / 2120 us)
        let tx_o = self.info.max_tx_octets.min(251).max(27);
        let tx_t = self.info.max_tx_time.min(2120).max(328);
        let dl_st = self.send_cmd_wait(OP_LE_SET_DATA_LENGTH, &cmd_le_set_data_length(handle, tx_o, tx_t)[4..], Duration::from_secs(1));
        self.pump_until(Duration::from_millis(600), |c| c.last_data_len.is_some())?;
        if let Some((to, tt, ro, rt)) = self.last_data_len {
            println!("  DLE Result:   NEGOTIATED TX={} B ({} us), RX={} B ({} us)", to, tt, ro, rt);
        } else {
            println!("  DLE Result:   not supported / unchanged (cmd status {:?})", dl_st.ok());
        }

        // 4. Test LE 2M PHY
        let _ = self.send_cmd_wait(OP_LE_READ_PHY, &handle.to_le_bytes(), Duration::from_secs(1));
        let phy_st = self.send_cmd_wait(OP_LE_SET_PHY, &cmd_le_set_phy(handle, 0x02, 0x02)[4..], Duration::from_secs(1));
        self.pump_until(Duration::from_millis(600), |c| c.last_phy.is_some())?;
        if let Some((tp, rp)) = self.last_phy {
            println!("  PHY Result:   TX={} / RX={}", phy_name(tp), phy_name(rp));
        } else {
            println!("  PHY Result:   stayed LE 1M (cmd status {:?})", phy_st.ok());
        }

        // 5. Test ATT MTU 247
        let mut att_mtu = 23u16;
        match self.att_request(handle, &att_exchange_mtu_req(247), Duration::from_secs(2)) {
            Ok(rsp) if rsp.len() >= 3 && rsp[0] == ATT_EXCHANGE_MTU_RSP => {
                let srv_mtu = u16::from_le_bytes([rsp[1], rsp[2]]);
                att_mtu = srv_mtu.clamp(23, 247);
                println!("  ATT MTU:      Server MTU={} -> Effective MTU={} (max payload {} B/ntf!)", srv_mtu, att_mtu, att_mtu - 3);
            }
            Ok(rsp) => println!("  ATT MTU:      Refused ({rsp:02X?}) -> stays 23 B (20 B/ntf)"),
            Err(e) => println!("  ATT MTU:      {e} -> stays 23 B"),
        }

        // 6. Test minimum Connection Interval update (7.5 ms)
        if self.last_conn_interval_125 > 6 {
            let upd = cmd_le_conn_update(handle, 6, 6, 0, 200, 4, 8);
            let _ = self.send_cmd_wait(OP_LE_CONN_UPDATE, &upd[4..], Duration::from_secs(1));
            self.pump_until(Duration::from_millis(600), |c| c.last_conn_interval_125 == 6)?;
        }
        println!(
            "  Active CI:    {:.2} ms ({} x 1.25 ms)",
            self.last_conn_interval_125 as f64 * 1.25,
            self.last_conn_interval_125
        );

        // 7. Full GATT Discovery
        let (svcs, chars) = self.discover_gatt(handle)?;
        println!("\n=== GATT Table ({} services, {} characteristics) ===", svcs.len(), chars.len());
        for s in &svcs {
            println!("  SVC  0x{:04X}..0x{:04X}  {}", s.start, s.end, s.uuid);
        }
        let mut ffe1_val = None;
        let mut ffe1_cccd = None;
        let mut ff31_val = None;
        for ch in &chars {
            let mut val_preview = String::new();
            if ch.props & 0x02 != 0 && matches!(
                ch.uuid.as_str(),
                "0x2A00" | "0x2A04" | "0x2A24" | "0x2A25" | "0x2A26" | "0x2A27" | "0x2A28" | "0x2A29" | "0xFFE2"
            ) {
                if let Ok(rsp) = self.att_request(handle, &att_read_req(ch.value_handle), Duration::from_secs(1)) {
                    if rsp.first() == Some(&ATT_READ_RSP) {
                        let v = &rsp[1..];
                        if ch.uuid == "0x2A04" && v.len() == 8 {
                            let cmin = u16::from_le_bytes([v[0], v[1]]) as f64 * 1.25;
                            let cmax = u16::from_le_bytes([v[2], v[3]]) as f64 * 1.25;
                            let lat = u16::from_le_bytes([v[4], v[5]]);
                            let sup = u16::from_le_bytes([v[6], v[7]]) * 10;
                            val_preview = format!("  => PPCP: CI={cmin:.2}..{cmax:.2}ms lat={lat} sup={sup}ms");
                        } else if v.iter().all(|&b| b == 0 || (0x20..0x7F).contains(&b)) && !v.is_empty() {
                            let s = String::from_utf8_lossy(v).trim_end_matches('\0').to_string();
                            val_preview = format!("  => \"{s}\"");
                        } else {
                            val_preview = format!("  => {v:02X?}");
                        }
                    }
                }
            }
            println!(
                "  CHAR decl=0x{:04X} val=0x{:04X} cccd={:<6} [{}] {}{}",
                ch.decl_handle,
                ch.value_handle,
                ch.cccd_handle.map(|h| format!("0x{h:04X}")).unwrap_or_else(|| "-".into()),
                format_props(ch.props),
                ch.uuid,
                val_preview
            );
            if ch.uuid == "0xFFE1" {
                ffe1_val = Some(ch.value_handle);
                ffe1_cccd = ch.cccd_handle;
            }
            if ch.uuid == "0xFF31" {
                ff31_val = Some(ch.value_handle);
            }
        }

        // 8. Optional Ferrite Link + BT513 Fast-Baud + Sustained I/Q Throughput Benchmark
        if bench_secs > 0.0 {
            if let (Some(ffe1), Some(cccd)) = (ffe1_val, ffe1_cccd) {
                self.run_ferrite_bench(handle, ffe1, cccd, ff31_val, (att_mtu - 3) as usize, baud, rate_hz, bench_secs, bt_pace, bfp4)?;
            } else {
                println!("\n  (skipping Ferrite bench: FFE1 or its CCCD not found)");
            }
        }

        let _ = self.send_cmd_wait(OP_DISCONNECT, &cmd_disconnect(handle, 0x13)[4..], Duration::from_secs(1));
        self.pump_until(Duration::from_millis(400), |c| c.disconnected_reason.is_some())?;
        println!("  Disconnected cleanly.");
        Ok(())
    }

    fn write_ffe1(&mut self, handle: u16, ffe1: u16, data: &[u8], chunk_max: usize, pace_ms: u64) -> io::Result<()> {
        let step = chunk_max.min(20); // conservative for 9600/115200 UART ingress on BT513
        for ch in data.chunks(step) {
            self.send_att(handle, &att_write_cmd(ffe1, ch))?;
            if pace_ms > 0 {
                std::thread::sleep(Duration::from_millis(pace_ms));
            }
        }
        Ok(())
    }

    fn ask_ferrite(
        &mut self,
        handle: u16,
        ffe1: u16,
        acc: &mut FrameAccumulator,
        msg: u8,
        seq: &mut u8,
        payload: &[u8],
        pace_ms: u64,
        timeout: Duration,
    ) -> io::Result<Option<(u8, Vec<u8>)>> {
        let s = *seq;
        *seq = if *seq == 255 { 1 } else { *seq + 1 };
        let wire = build_wire_frame(msg, s, payload);
        self.write_ffe1(handle, ffe1, &wire, 20, pace_ms)?;
        let want_ty = msg | 0x80;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && self.disconnected_reason.is_none() {
            let ntfs: Vec<_> = self.pending_ntfs.drain(..).collect();
            for (h, data, _) in ntfs {
                if h == ffe1 {
                    for (ty, rseq, body) in acc.feed(&data) {
                        if ty == want_ty && rseq == s && !body.is_empty() {
                            return Ok(Some((body[0], body[1..].to_vec())));
                        }
                    }
                }
            }
            if let Some((pkt, ts)) = self.sock.read_packet(Duration::from_millis(20))? {
                self.handle_async_packet(&pkt, ts);
            }
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_ferrite_bench(
        &mut self,
        handle: u16,
        ffe1: u16,
        cccd: u16,
        ff31: Option<u16>,
        max_ntf_payload: usize,
        baud: u32,
        rate_hz: u16,
        bench_secs: f64,
        bt_pace: Option<(u8, u16)>,
        bfp4: bool,
    ) -> io::Result<()> {
        println!("\n=== Ferrite Link & BT513 Throughput Benchmark ===");
        let _ = self.att_request(handle, &att_write_req(cccd, &[0x01, 0x00]), Duration::from_secs(2))?;
        let mut acc = FrameAccumulator::default();
        let mut seq = 1u8;

        // 1. HELLO at current baud (try fast pace first in case radio is still at 115200, then 9600 pace)
        let mut pace_ms = 10u64;
        let mut hello_ok = false;
        for attempt in 0..4 {
            if attempt >= 2 {
                pace_ms = 25;
            }
            if let Some((0, _)) = self.ask_ferrite(handle, ffe1, &mut acc, FRAME_HELLO, &mut seq, HELLO_PAYLOAD, pace_ms, Duration::from_secs(1))? {
                hello_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(180));
        }
        if !hello_ok {
            println!("  Ferrite HELLO did not answer (radio may be locked with PIN or already at another baud).");
            return Ok(());
        }

        // 2. Try fast baud upgrade via FF31 unlock (if baud > 9600)
        if baud > 9600 {
            if let Some(h31) = ff31 {
                if let Some((0, _)) = self.ask_ferrite(handle, ffe1, &mut acc, FRAME_BAUD, &mut seq, &baud.to_le_bytes(), pace_ms, Duration::from_secs(3))? {
                    std::thread::sleep(Duration::from_millis(180));
                    let mut unlock = [0u8; 20];
                    unlock[0..5].copy_from_slice(&[0x3F, 0x3F, 0x3F, 0x3F, 0x02]);
                    for (i, b) in unlock[5..].iter_mut().enumerate() {
                        *b = (0xA5u8).wrapping_add(i as u8 * 17);
                    }
                    let _ = self.att_request(handle, &att_write_req(h31, &unlock), Duration::from_secs(2));
                    let mut unlocked = false;
                    let end = Instant::now() + Duration::from_millis(1500);
                    while Instant::now() < end {
                        let ntfs: Vec<_> = self.pending_ntfs.drain(..).collect();
                        for (_, data, _) in ntfs {
                            if data.len() >= 4 && &data[..4] == b"!!!!" {
                                unlocked = true;
                            }
                        }
                        if unlocked {
                            break;
                        }
                        if let Some((pkt, ts)) = self.sock.read_packet(Duration::from_millis(30))? {
                            self.handle_async_packet(&pkt, ts);
                        }
                    }
                    if unlocked {
                        pace_ms = 5;
                        acc.clear();
                        let mut re_ok = false;
                        for _ in 0..3 {
                            if let Some((0, _)) = self.ask_ferrite(handle, ffe1, &mut acc, FRAME_HELLO, &mut seq, HELLO_PAYLOAD, pace_ms, Duration::from_secs(2))? {
                                re_ok = true;
                                break;
                            }
                        }
                        println!("  BT513 UART baud={baud}: FF31 unlock=YES, post-switch HELLO={re_ok}");
                    } else {
                        println!("  BT513 UART baud={baud}: FF31 unlock did not reply '!!!!'");
                    }
                } else {
                    println!("  Ferrite BAUD({baud}) refused or timed out");
                }
            }
        }

        // 3. Read Short Radio ID (INFO) and FW build (UI 4)
        let rid = self
            .ask_ferrite(handle, ffe1, &mut acc, FRAME_INFO, &mut seq, &[], pace_ms, Duration::from_secs(2))?
            .and_then(|(s, b)| (s == 0).then(|| decode_short_radio_id_from_info(&b)).flatten())
            .unwrap_or_else(|| "?".into());
        let fw = self
            .ask_ferrite(handle, ffe1, &mut acc, FRAME_UI, &mut seq, &[4], pace_ms, Duration::from_secs(2))?
            .and_then(|(s, b)| (s == 0).then(|| decode_fw_build_from_ui_radio(&b)).flatten())
            .unwrap_or_else(|| "?".into());
        println!("  Radio ID:     {}   FW Build: {}", rid, fw);

        let points: Vec<(u16, Option<(u8, u16)>)> = if rate_hz == 9999 {
            vec![
                (500, Some((160, 40))),
                (500, Some((160, 25))),
                (500, Some((160, 15))),
                (500, Some((80, 15))),
                (500, Some((80, 10))),
                (500, Some((0, 0))),
                (1000, Some((160, 25))),
                (1000, Some((160, 15))),
                (1000, Some((80, 10))),
                (1000, Some((0, 0))),
            ]
        } else {
            vec![(rate_hz, bt_pace)]
        };

        for (pt_rate, pt_pace) in points {
            if let Some((burst, gap_ms)) = pt_pace {
                let mut pl = [0u8; 4];
                pl[0] = 5;
                pl[1] = burst;
                pl[2..4].copy_from_slice(&gap_ms.to_le_bytes());
                let st = self.ask_ferrite(handle, ffe1, &mut acc, FRAME_PHASED_IQ, &mut seq, &pl, pace_ms, Duration::from_secs(1))?;
                if rate_hz != 9999 {
                    println!("  SET_BT_PACE:  burst={burst} B, gap={gap_ms} ms -> status {:?}", st.map(|(s, _)| s));
                }
            }

            // Start Phased IQ streaming at `pt_rate` and measure real BLE notification sizes, jitter, drops & throughput!
            let tune_wire = build_atomic_tune_start(seq, 14_030_000, 1200, pt_rate, 10, true, bfp4);
            seq = if seq == 255 { 1 } else { seq + 1 };
            self.write_ffe1(handle, ffe1, &tune_wire, 20, pace_ms)?;

            let t_start = Instant::now();
            let deadline = t_start + Duration::from_secs_f64(bench_secs);
            let mut ntf_count = 0usize;
            let mut ntf_bytes = 0usize;
            let mut max_ntf_seen = 0usize;
            let mut iq_pkts = 0usize;
            let mut drops = 0usize;
            let mut prev_seq: Option<u16> = None;
            let mut prev_pkt_ts: Option<Instant> = None;
            let mut iat_ms: Vec<f64> = Vec::new();

            while Instant::now() < deadline && self.disconnected_reason.is_none() {
                let ntfs: Vec<_> = self.pending_ntfs.drain(..).collect();
                for (h, data, ts) in ntfs {
                    if h != ffe1 {
                        continue;
                    }
                    ntf_count += 1;
                    ntf_bytes += data.len();
                    max_ntf_seen = max_ntf_seen.max(data.len());
                    for (ty, _, body) in acc.feed(&data) {
                        if ty == FRAME_EVENT && body.len() >= 1 + PACKET_BYTES && body[0] == FRAME_PHASED_IQ {
                            let pseq = u16::from_le_bytes([body[1], body[2]]);
                            if let Some(ps) = prev_seq {
                                let d = pseq.wrapping_sub(ps);
                                if d > 1 && d < 1000 {
                                    drops += (d - 1) as usize;
                                }
                            }
                            prev_seq = Some(pseq);
                            if let Some(pt) = prev_pkt_ts {
                                iat_ms.push(ts.saturating_duration_since(pt).as_secs_f64() * 1000.0);
                            }
                            prev_pkt_ts = Some(ts);
                            iq_pkts += 1;
                        }
                    }
                }
                if let Some((pkt, ts)) = self.sock.read_packet(Duration::from_millis(20))? {
                    self.handle_async_packet(&pkt, ts);
                }
            }

            // Stop stream cleanly and drain briefly before next point
            let stop_wire = build_stop_stream(seq);
            seq = if seq == 255 { 1 } else { seq + 1 };
            let _ = self.write_ffe1(handle, ffe1, &stop_wire, 20, pace_ms);
            let _ = self.pump_until(Duration::from_millis(250), |_| false);
            self.pending_ntfs.clear();
            acc.clear();

            let elapsed = t_start.elapsed().as_secs_f64().max(0.001);
            iat_ms.sort_by(|a, b| a.total_cmp(b));
            let pct = |p: f64| -> f64 {
                if iat_ms.is_empty() { 0.0 } else { iat_ms[((iat_ms.len() - 1) as f64 * p) as usize] }
            };
            let pace_s = pt_pace.map(|(b, g)| format!("{b},{g}")).unwrap_or_else(|| "default".into());
            let mode_s = if bfp4 { "BFP4" } else { "RAW8" };
            println!(
                "  [rate={:>4} {mode_s} pace={:<7}] {:>3} pkts ({:>3} drops) | {:>4} ntfs (max {:>2}/{:>2} B) | {:>6.0} B/s | p50={:>5.1}ms p95={:>5.1}ms max={:>5.1}ms",
                pt_rate,
                pace_s,
                iq_pkts,
                drops,
                ntf_count,
                max_ntf_seen,
                max_ntf_payload,
                ntf_bytes as f64 / elapsed,
                pct(0.50), pct(0.95), pct(1.0)
            );
        }
        Ok(())
    }
}

fn usage() {
    eprintln!(
        "hiram-ble — Zero-BlueZ Linux HCI_CHANNEL_USER BLE Central, Probe & Multi-Radio Bridge\n\n\
         Usage:\n\
           hiram-ble info   [--dev 1] [--afh-map HEX10]\n\
           hiram-ble scan   [--dev 1] [--secs 5] [--all]\n\
           hiram-ble probe  <MAC> [--dev 1] [--addr-type public|random] [--ci-ms 7.5] \\\n\
                                  [--afh-map HEX10] [--bench-secs 5] [--baud 115200] [--rate 250]\n\
           hiram-ble bridge [--devs 1 | 0,1] [--macs MAC1,MAC2,... | --secs 4] \\\n\
                            [--base-port 7401] [--ci-ms 7.5] [--sup-ms 20000] [--afh-map HEX10] \\\n\
                            [--baud 115200] [--bt-pace B,G]\n"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        usage();
        std::process::exit(1);
    }
    let cmd = args[1].as_str();
    let mut dev: u16 = 1;
    let mut devs: Vec<u16> = Vec::new();
    let mut macs: Vec<[u8; 6]> = Vec::new();
    let mut base_port: u16 = 7401;
    let mut secs: f64 = 5.0;
    let mut show_all = false;
    let mut addr_type: u8 = 0;
    let mut ci_ms: f64 = 7.5;
    let mut sup_ms: u32 = 20_000;
    let mut bench_secs: f64 = 0.0;
    let mut baud: u32 = 115_200;
    let mut rate_hz: u16 = 250;
    let mut afh_map: Option<[u8; 5]> = None;
    let mut bt_pace: Option<(u8, u16)> = None;
    let mut bfp4 = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--dev" if i + 1 < args.len() => {
                dev = args[i + 1].parse().expect("invalid --dev");
                i += 2;
            }
            "--devs" if i + 1 < args.len() => {
                devs = args[i + 1]
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.trim().parse().expect("invalid --devs entry"))
                    .collect();
                i += 2;
            }
            "--macs" if i + 1 < args.len() => {
                macs = args[i + 1]
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|s| parse_mac(s).expect("invalid MAC in --macs"))
                    .collect();
                i += 2;
            }
            "--base-port" if i + 1 < args.len() => {
                base_port = args[i + 1].parse().expect("invalid --base-port");
                i += 2;
            }
            "--bt-pace" if i + 1 < args.len() => {
                let parts: Vec<&str> = args[i + 1].split(',').collect();
                if parts.len() != 2 {
                    eprintln!("--bt-pace expects BURST,GAP_MS (e.g. 160,20)");
                    std::process::exit(1);
                }
                bt_pace = Some((parts[0].parse().expect("burst"), parts[1].parse().expect("gap_ms")));
                i += 2;
            }
            "--secs" if i + 1 < args.len() => {
                secs = args[i + 1].parse().expect("invalid --secs");
                i += 2;
            }
            "--all" => {
                show_all = true;
                i += 1;
            }
            "--addr-type" if i + 1 < args.len() => {
                addr_type = if args[i + 1] == "random" { 1 } else { 0 };
                i += 2;
            }
            "--ci-ms" if i + 1 < args.len() => {
                ci_ms = args[i + 1].parse().expect("invalid --ci-ms");
                i += 2;
            }
            "--sup-ms" if i + 1 < args.len() => {
                sup_ms = args[i + 1].parse().expect("invalid --sup-ms");
                i += 2;
            }
            "--bench-secs" if i + 1 < args.len() => {
                bench_secs = args[i + 1].parse().expect("invalid --bench-secs");
                i += 2;
            }
            "--baud" if i + 1 < args.len() => {
                baud = args[i + 1].parse().expect("invalid --baud");
                i += 2;
            }
            "--rate" if i + 1 < args.len() => {
                rate_hz = args[i + 1].parse().expect("invalid --rate");
                i += 2;
            }
            "--bfp4" => {
                bfp4 = true;
                i += 1;
            }
            "--afh-map" | "--afh" if i + 1 < args.len() => {
                afh_map = Some(parse_afh_map(&args[i + 1]).expect("invalid --afh-map"));
                i += 2;
            }
            "-h" | "--help" => {
                usage();
                return;
            }
            other if other.starts_with("--") => {
                eprintln!("unknown option '{other}'");
                usage();
                std::process::exit(2);
            }
            other => {
                positional.push(other.to_string());
                i += 1;
            }
        }
    }

    if cmd == "bridge" {
        let dev_list = if devs.is_empty() { vec![dev] } else { devs };
        let targets: Vec<bridge::BridgeTarget> = if macs.is_empty() {
            // Auto-scan on the first HCI dongle to discover all advertising RT-950 Pros
            let mut scanner = match HciCentral::open(dev_list[0], afh_map) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("ERROR opening hci{} for scan: {e}", dev_list[0]);
                    std::process::exit(1);
                }
            };
            let found = match scanner.scan(secs, false) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("ERROR scanning: {e}");
                    std::process::exit(1);
                }
            };
            drop(scanner);
            std::thread::sleep(Duration::from_millis(80));
            found
                .into_iter()
                .enumerate()
                .map(|(idx, (mac, atype, _, _))| bridge::BridgeTarget {
                    mac,
                    addr_type: atype,
                    tcp_port: base_port + idx as u16,
                })
                .collect()
        } else {
            macs.into_iter()
                .enumerate()
                .map(|(idx, mac)| bridge::BridgeTarget {
                    mac,
                    addr_type,
                    tcp_port: base_port + idx as u16,
                })
                .collect()
        };
        if let Err(e) = bridge::run_bridge(bridge::BridgeConfig {
            devs: dev_list,
            targets,
            ci_ms,
            sup_ms,
            afh_map,
            baud,
            bt_pace,
        }) {
            eprintln!("BRIDGE ERROR: {e}");
            std::process::exit(1);
        }
        return;
    }

    let mut central = match HciCentral::open(dev, afh_map) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERROR opening hci{dev}: {e}");
            std::process::exit(1);
        }
    };
    central.print_info();

    let res = match cmd {
        "info" => Ok(()),
        "scan" => central.scan(secs, show_all).map(|_| ()),
        "probe" => {
            let mac_s = positional.first().unwrap_or_else(|| {
                eprintln!("probe requires <MAC>");
                std::process::exit(1);
            });
            let mac = parse_mac(mac_s).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
            central.probe_device(mac, addr_type, ci_ms, bench_secs, baud, rate_hz, bt_pace, bfp4)
        }
        _ => {
            usage();
            std::process::exit(1);
        }
    };
    if let Err(e) = res {
        eprintln!("ERROR: {e}");
        std::process::exit(1);
    }
}
