//! Multi-radio, multi-dongle zero-BlueZ BLE-to-TCP bridge (`hiram-ble bridge`).
//!
//! Each HCI dongle (`hci0`, `hci1`, ...) runs on its own dedicated `HCI_CHANNEL_USER` thread,
//! locks every assigned RT-950 Pro BT513 to a low Connection Interval (e.g. 7.5 ms) with an
//! optional HackRF-computed AFH channel map, skips slow GATT discovery using the fixed BT513
//! handles (`FFE1=0x0023`, `CCCD=0x0024`, `FF31=0x0029`), performs the `FF31` 115200-baud
//! upgrade, and exposes each radio as a low-latency `TCP_NODELAY` Ferrite Link endpoint
//! (`tcp:<host>:7401`, `7402`, ...) compatible with Hiram Desktop and Hiram Android.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::att::*;
use crate::ferrite::*;
use crate::hci::*;
use crate::hci_sock::HciUserSocket;

// Clean SIGINT/SIGTERM shutdown flag so every dongle sends HCI_Disconnect(0x13) before exiting
// (prevents stranding BT513 radios in 20s half-open supervision limbo on restart).
static BRIDGE_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop_signal(_sig: i32) {
    BRIDGE_STOP.store(true, Ordering::SeqCst);
}

fn install_stop_signals() {
    extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    unsafe {
        signal(SIGINT, on_stop_signal);
        signal(SIGTERM, on_stop_signal);
    }
}

// Fixed BT513 GATT handles verified on RT-950 Pro hardware.
const BT513_FFE1_VAL: u16 = 0x0023;
const BT513_FFE1_CCCD: u16 = 0x0024;
const BT513_FF31_VAL: u16 = 0x0029;

#[derive(Clone)]
pub struct BridgeTarget {
    pub mac: [u8; 6],
    pub addr_type: u8,
    pub tcp_port: u16,
}

#[derive(Clone)]
pub struct BridgeConfig {
    pub devs: Vec<u16>,
    pub targets: Vec<BridgeTarget>,
    pub ci_ms: f64,
    pub sup_ms: u32,
    pub afh_map: Option<[u8; 5]>,
    pub baud: u32,
    pub bt_pace: Option<(u8, u16)>,
}

#[derive(PartialEq, Eq)]
enum PeerStage {
    Disconnected,
    Connecting,
    Settling,
    EnablingCccd,
    Handshaking,
    Ready,
}

struct PeerState {
    target: BridgeTarget,
    stage: PeerStage,
    handle: Option<u16>,
    ci_125: u16,
    rssi: i8,
    radio_id: String,
    fw_build: String,
    reasm: L2capReassembler,
    rx_acc: FrameAccumulator,
    tx_acc: FrameAccumulator,
    tx_queue: VecDeque<Vec<u8>>,
    next_tx_at: Instant,
    next_retry_at: Instant,
    stage_deadline: Instant,
    ready_since: Option<Instant>,
    consec_fails: u32,
    fast_baud: bool,
    seq: u8,
    // Stats
    ntf_bytes: u64,
    iq_pkts: u64,
    iq_drops: u64,
    prev_iq_seq: Option<u16>,
    last_stat_bytes: u64,
    // Cached atomic tune command to auto-resume after BLE reconnect
    cached_tune_wire: Option<Vec<u8>>,
    // TCP endpoint
    listener: TcpListener,
    client: Option<TcpStream>,
}

impl PeerState {
    fn new(target: BridgeTarget) -> io::Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", target.tcp_port))?;
        listener.set_nonblocking(true)?;
        let now = Instant::now();
        Ok(Self {
            target,
            stage: PeerStage::Disconnected,
            handle: None,
            ci_125: 0,
            rssi: 0,
            radio_id: String::new(),
            fw_build: String::new(),
            reasm: L2capReassembler::default(),
            rx_acc: FrameAccumulator::default(),
            tx_acc: FrameAccumulator::default(),
            tx_queue: VecDeque::new(),
            next_tx_at: now,
            next_retry_at: now,
            stage_deadline: now,
            ready_since: None,
            consec_fails: 0,
            fast_baud: false,
            seq: 1,
            ntf_bytes: 0,
            iq_pkts: 0,
            iq_drops: 0,
            prev_iq_seq: None,
            last_stat_bytes: 0,
            cached_tune_wire: None,
            listener,
            client: None,
        })
    }

    fn next_seq(&mut self) -> u8 {
        let s = self.seq;
        self.seq = if self.seq == 255 { 1 } else { self.seq + 1 };
        s
    }

    fn enqueue_ffe1(&mut self, wire: &[u8]) {
        for ch in wire.chunks(20) {
            self.tx_queue.push_back(ch.to_vec());
        }
    }

    fn backoff_ms(&mut self, base_ms: u64, max_ms: u64) -> u64 {
        let shift = self.consec_fails.min(4);
        self.consec_fails = self.consec_fails.saturating_add(1);
        (base_ms << shift).min(max_ms)
    }

    fn on_disconnect(&mut self, reason: u8, any_other_streaming: bool) {
        // If link was healthy for >= 8s before dropping, reset failure streak.
        if self.ready_since.map(|t| t.elapsed() >= Duration::from_secs(8)).unwrap_or(false) {
            self.consec_fails = 0;
        }
        // Anti-chaos backoff:
        // - 0x08 (Supervision Timeout): give peripheral time to clear half-open state before scanning
        // - 0x3E (Failed to Establish): peripheral never connected; moderate backoff avoids airtime storms
        let base_ms = if reason == 0x08 {
            if any_other_streaming { 6000 } else { 3000 }
        } else if any_other_streaming {
            3000
        } else {
            1200
        };
        let wait_ms = self.backoff_ms(base_ms, 24_000);
        let mac = format_mac(self.target.mac);
        let id = if self.radio_id.is_empty() { mac.as_str() } else { self.radio_id.as_str() };
        println!(
            "[bridge] {id} ({mac}) disconnected (reason=0x{reason:02X} {}) — retry in {:.1}s",
            hci_status_name(reason),
            wait_ms as f64 / 1000.0
        );
        self.stage = PeerStage::Disconnected;
        self.handle = None;
        self.ready_since = None;
        self.reasm = L2capReassembler::default();
        self.rx_acc.clear();
        self.tx_queue.clear();
        self.next_retry_at = Instant::now() + Duration::from_millis(wait_ms);
    }
}

struct DongleWorker {
    dev_id: u16,
    sock: HciUserSocket,
    le_acl_len: usize,
    le_acl_num: usize,
    acl_credits: usize,
    ci_125: u16,
    sup_10ms: u16,
    baud: u32,
    bt_pace: Option<(u8, u16)>,
    peers: Vec<PeerState>,
    handle_to_idx: HashMap<u16, usize>,
    connecting_idx: Option<usize>,
    pending_att_rsp: HashMap<u16, Vec<u8>>,
    pending_ntfs: Vec<(u16, Vec<u8>)>,
    rssi_cursor: usize,
}

impl DongleWorker {
    fn open(
        dev_id: u16,
        targets: Vec<BridgeTarget>,
        ci_ms: f64,
        sup_ms: u32,
        afh_map: Option<[u8; 5]>,
        baud: u32,
        bt_pace: Option<(u8, u16)>,
    ) -> io::Result<Self> {
        let sock = HciUserSocket::open(dev_id)?;
        let mut peers = Vec::with_capacity(targets.len());
        for t in targets {
            peers.push(PeerState::new(t)?);
        }
        // When sharing one dongle across N radios, pick a clean CI floor that leaves room for all slots.
        let min_ci = if peers.len() <= 2 { 6 } else if peers.len() <= 4 { 8 } else { 12 };
        let ci_125 = ((ci_ms / 1.25).round() as u16).max(min_ci).clamp(6, 3200);
        // Core Spec supervision timeout: 100 ms..32000 ms (units of 10 ms).
        let sup_10ms = (sup_ms / 10).clamp(100, 3200) as u16;

        let mut w = Self {
            dev_id,
            sock,
            le_acl_len: 27,
            le_acl_num: 4,
            acl_credits: 4,
            ci_125,
            sup_10ms,
            baud,
            bt_pace,
            peers,
            handle_to_idx: HashMap::new(),
            connecting_idx: None,
            pending_att_rsp: HashMap::new(),
            pending_ntfs: Vec::new(),
            rssi_cursor: 0,
        };
        w.init_hci(afh_map)?;
        Ok(w)
    }

    fn cmd_sync(&mut self, opcode: u16, params: &[u8], timeout: Duration) -> io::Result<Vec<u8>> {
        self.sock.write_packet(&build_cmd(opcode, params))?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            let Some((pkt, _)) = self.sock.read_packet(rem.min(Duration::from_millis(100)))? else {
                continue;
            };
            if pkt.len() >= 6 && pkt[0] == H4_EVT && pkt[1] == EVT_CMD_COMPLETE {
                if u16::from_le_bytes([pkt[4], pkt[5]]) == opcode {
                    return Ok(pkt[6..].to_vec());
                }
            }
            if pkt.len() >= 7 && pkt[0] == H4_EVT && pkt[1] == EVT_CMD_STATUS {
                if u16::from_le_bytes([pkt[5], pkt[6]]) == opcode {
                    return Ok(vec![pkt[3]]);
                }
            }
            self.ingest_hci_packet(&pkt);
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, format!("hci{} cmd 0x{opcode:04X} timeout", self.dev_id)))
    }

    fn init_hci(&mut self, afh_map: Option<[u8; 5]>) -> io::Result<()> {
        let r = self.cmd_sync(OP_RESET, &[], Duration::from_secs(3))?;
        if r.first().copied() != Some(0) {
            return Err(io::Error::new(io::ErrorKind::Other, format!("hci{} reset failed: {r:02X?}", self.dev_id)));
        }
        // Let USB controller firmware finish clearing prior links/events after HCI_Reset
        std::thread::sleep(Duration::from_millis(120));
        while let Ok(Some(_)) = self.sock.read_packet(Duration::from_millis(5)) {}
        let _ = self.cmd_sync(OP_SET_EVENT_MASK, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3F], Duration::from_secs(2))?;
        let _ = self.cmd_sync(OP_LE_SET_EVENT_MASK, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], Duration::from_secs(2))?;
        if let Ok(b) = self.cmd_sync(OP_LE_READ_BUFFER_SIZE, &[], Duration::from_secs(1)) {
            if b.len() >= 4 && b[0] == 0 {
                let l = u16::from_le_bytes([b[1], b[2]]) as usize;
                let n = b[3] as usize;
                if l > 0 && n > 0 {
                    self.le_acl_len = l;
                    self.le_acl_num = n;
                    self.acl_credits = n;
                }
            }
        }
        if let Some(map) = afh_map {
            let st = self.cmd_sync(OP_LE_SET_HOST_CH_CLASS, &map, Duration::from_secs(1))?;
            println!(
                "[hci{}] AFH map {:02X}{:02X}{:02X}{:02X}{:02X} -> 0x{:02X} ({})",
                self.dev_id, map[0], map[1], map[2], map[3], map[4],
                st.first().copied().unwrap_or(0xFF),
                hci_status_name(st.first().copied().unwrap_or(0xFF))
            );
        }
        println!(
            "[hci{}] ready (zero-BlueZ HCI_CHANNEL_USER · {}x{} B ACL · CI={:.2} ms · sup={:.1} s · {} radio(s))",
            self.dev_id,
            self.le_acl_num,
            self.le_acl_len,
            self.ci_125 as f64 * 1.25,
            self.sup_10ms as f64 * 0.01,
            self.peers.len()
        );
        for p in &self.peers {
            println!("  -> {} listening on tcp://0.0.0.0:{}", format_mac(p.target.mac), p.target.tcp_port);
        }
        Ok(())
    }

    fn send_acl_att(&mut self, handle: u16, pdu: &[u8]) -> io::Result<()> {
        let frames = wrap_att_to_acl(handle, pdu, self.le_acl_len);
        for f in frames {
            if self.acl_credits > 0 {
                self.acl_credits -= 1;
            }
            self.sock.write_packet(&f)?;
        }
        Ok(())
    }

    fn ingest_hci_packet(&mut self, pkt: &[u8]) {
        if pkt.is_empty() {
            return;
        }
        match pkt[0] {
            H4_ACL if pkt.len() >= 5 => {
                let hdr = u16::from_le_bytes([pkt[1], pkt[2]]);
                let handle = hdr & 0x0FFF;
                let pb = ((hdr >> 12) & 0x3) as u8;
                let len = u16::from_le_bytes([pkt[3], pkt[4]]) as usize;
                let end = (5 + len).min(pkt.len());
                if let Some(&idx) = self.handle_to_idx.get(&handle) {
                    if let Some((cid, pdu)) = self.peers[idx].reasm.push(pb, &pkt[5..end]) {
                        if cid == L2CAP_CID_ATT && !pdu.is_empty() {
                            if pdu[0] == ATT_HANDLE_VALUE_NTF && pdu.len() >= 3 {
                                let attr_h = u16::from_le_bytes([pdu[1], pdu[2]]);
                                if attr_h == BT513_FFE1_VAL {
                                    self.pending_ntfs.push((handle, pdu[3..].to_vec()));
                                }
                            } else {
                                self.pending_att_rsp.insert(handle, pdu);
                            }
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
                                self.acl_credits = (self.acl_credits + cnt).min(self.le_acl_num);
                            }
                        }
                    }
                    EVT_CMD_COMPLETE if pl.len() >= 7 => {
                        let op = u16::from_le_bytes([pl[1], pl[2]]);
                        if op == OP_READ_RSSI && pl[3] == 0 {
                            let h = u16::from_le_bytes([pl[4], pl[5]]) & 0x0FFF;
                            let rssi = pl[6] as i8;
                            if let Some(&idx) = self.handle_to_idx.get(&h) {
                                self.peers[idx].rssi = rssi;
                            }
                        }
                    }
                    EVT_CMD_STATUS if pl.len() >= 4 => {
                        let status = pl[0];
                        let op = u16::from_le_bytes([pl[2], pl[3]]);
                        if op == OP_LE_CREATE_CONN && status != 0 {
                            if let Some(idx) = self.connecting_idx.take() {
                                let p = &mut self.peers[idx];
                                p.stage = PeerStage::Disconnected;
                                p.next_retry_at = Instant::now() + Duration::from_millis(600);
                            }
                        }
                    }
                    EVT_DISCONN_COMPLETE if pl.len() >= 4 => {
                        let h = u16::from_le_bytes([pl[1], pl[2]]) & 0x0FFF;
                        let reason = pl[3];
                        if let Some(idx) = self.handle_to_idx.remove(&h) {
                            let any_other_streaming = self
                                .peers
                                .iter()
                                .enumerate()
                                .any(|(i, p)| i != idx && p.stage == PeerStage::Ready && p.client.is_some());
                            self.peers[idx].on_disconnect(reason, any_other_streaming);
                        }
                    }
                    EVT_LE_META if !pl.is_empty() => match pl[0] {
                        LE_SUB_CONN_COMPLETE | LE_SUB_ENHANCED_CONN_COMPLETE if pl.len() >= 16 => {
                            let status = pl[1];
                            let peer_mac: [u8; 6] = [pl[6], pl[7], pl[8], pl[9], pl[10], pl[11]];
                            let matched_by_mac = self.peers.iter().position(|p| p.target.mac == peer_mac);
                            let idx_opt = if status == 0 {
                                let idx = matched_by_mac.or(self.connecting_idx);
                                if self.connecting_idx == idx {
                                    self.connecting_idx = None;
                                }
                                idx
                            } else {
                                // Cancelled or failed create-conn: clear matching connecting_idx
                                let idx = matched_by_mac.or(self.connecting_idx);
                                if self.connecting_idx == idx {
                                    self.connecting_idx = None;
                                }
                                idx
                            };
                            if status == 0 {
                                let handle = u16::from_le_bytes([pl[2], pl[3]]) & 0x0FFF;
                                let ci_off = if pl[0] == LE_SUB_ENHANCED_CONN_COMPLETE { 24 } else { 12 };
                                let ci = if pl.len() >= ci_off + 2 {
                                    u16::from_le_bytes([pl[ci_off], pl[ci_off + 1]])
                                } else {
                                    self.ci_125
                                };
                                if let Some(idx) = idx_opt {
                                    self.handle_to_idx.insert(handle, idx);
                                    let p = &mut self.peers[idx];
                                    p.handle = Some(handle);
                                    p.ci_125 = ci;
                                    // Brief 120 ms settle before writing CCCD so phantom 0x3E links die cleanly
                                    // without churning ATT state or ACL credits.
                                    p.stage = PeerStage::Settling;
                                    p.stage_deadline = Instant::now() + Duration::from_millis(120);
                                    println!(
                                        "[hci{}] connected {} handle=0x{:04X} CI={:.2} ms (sup={:.1}s) — settling",
                                        self.dev_id,
                                        format_mac(p.target.mac),
                                        handle,
                                        ci as f64 * 1.25,
                                        self.sup_10ms as f64 * 0.01
                                    );
                                }
                            } else if let Some(idx) = idx_opt {
                                if self.peers[idx].stage == PeerStage::Connecting {
                                    let p = &mut self.peers[idx];
                                    p.stage = PeerStage::Disconnected;
                                    let wait = p.backoff_ms(1200, 20_000);
                                    p.next_retry_at = Instant::now() + Duration::from_millis(wait);
                                }
                            }
                        }
                        LE_SUB_CONN_UPDATE_COMPLETE if pl.len() >= 10 && pl[1] == 0 => {
                            let h = u16::from_le_bytes([pl[2], pl[3]]) & 0x0FFF;
                            let ci = u16::from_le_bytes([pl[4], pl[5]]);
                            if let Some(&idx) = self.handle_to_idx.get(&h) {
                                self.peers[idx].ci_125 = ci;
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Pump HCI events and deliver live notifications for other peers while waiting `ms` ms
    /// (never stalls streaming peers during one radio's handshake).
    fn pump_sleep(&mut self, exclude_handle: u16, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end && !BRIDGE_STOP.load(Ordering::Relaxed) {
            self.pump_notifications_for_others(exclude_handle);
            let rem = end.saturating_duration_since(Instant::now());
            if let Ok(Some((pkt, _))) = self.sock.read_packet(rem.min(Duration::from_millis(10))) {
                self.ingest_hci_packet(&pkt);
            }
        }
        self.pump_notifications_for_others(exclude_handle);
    }

    fn handshake_peer(&mut self, idx: usize) {
        let Some(handle) = self.peers[idx].handle else { return };
        // Helper to wait for a Ferrite reply while still servicing all other peers' notifications.
        let ask = |this: &mut Self, msg: u8, pl: &[u8], pace_ms: u64, timeout: Duration| -> Option<(u8, Vec<u8>)> {
            let seq = this.peers[idx].next_seq();
            let wire = build_wire_frame(msg, seq, pl);
            for ch in wire.chunks(20) {
                let _ = this.send_acl_att(handle, &att_write_cmd(BT513_FFE1_VAL, ch));
                if pace_ms > 0 {
                    this.pump_sleep(handle, pace_ms);
                }
            }
            let want = msg | 0x80;
            let end = Instant::now() + timeout;
            while Instant::now() < end && this.peers[idx].handle == Some(handle) && !BRIDGE_STOP.load(Ordering::Relaxed) {
                this.pump_notifications_for_others(handle);
                let my_ntfs = this.drain_ntfs_for(handle);
                for data in my_ntfs {
                    for (ty, rseq, body) in this.peers[idx].rx_acc.feed(&data) {
                        if ty == want && rseq == seq && !body.is_empty() {
                            return Some((body[0], body[1..].to_vec()));
                        }
                    }
                }
                if let Ok(Some((pkt, _))) = this.sock.read_packet(Duration::from_millis(15)) {
                    this.ingest_hci_packet(&pkt);
                }
            }
            None
        };

        // 1. Try HELLO (works whether radio is currently at 9600 OR already at 115200 from a recent session)
        let mut pace_ms = 12u64;
        let mut hello_ok = false;
        for attempt in 0..4 {
            if attempt == 2 {
                pace_ms = 25;
            }
            if let Some((0, _)) = ask(self, FRAME_HELLO, HELLO_PAYLOAD, pace_ms, Duration::from_millis(1100)) {
                hello_ok = true;
                break;
            }
            self.pump_sleep(handle, 150);
        }

        // 2. Fast-baud 115200 upgrade via FF31 unlock (if requested)
        self.peers[idx].fast_baud = false;
        if hello_ok && self.baud > 9600 {
            if let Some((0, _)) = ask(self, FRAME_BAUD, &self.baud.to_le_bytes(), pace_ms, Duration::from_millis(1600)) {
                self.pump_sleep(handle, 180);
                let mut unlock = [0u8; 20];
                unlock[0..5].copy_from_slice(&[0x3F, 0x3F, 0x3F, 0x3F, 0x02]);
                for (i, b) in unlock[5..].iter_mut().enumerate() {
                    *b = (0xA5u8).wrapping_add(i as u8 * 17);
                }
                let _ = self.send_acl_att(handle, &att_write_req(BT513_FF31_VAL, &unlock));
                let end = Instant::now() + Duration::from_millis(1400);
                let mut unlocked = false;
                while Instant::now() < end && self.peers[idx].handle == Some(handle) && !BRIDGE_STOP.load(Ordering::Relaxed) {
                    self.pump_notifications_for_others(handle);
                    for data in self.drain_ntfs_for(handle) {
                        if data.len() >= 4 && &data[..4] == b"!!!!" {
                            unlocked = true;
                        }
                    }
                    if unlocked {
                        break;
                    }
                    if let Ok(Some((pkt, _))) = self.sock.read_packet(Duration::from_millis(20)) {
                        self.ingest_hci_packet(&pkt);
                    }
                }
                if unlocked {
                    self.peers[idx].fast_baud = true;
                    pace_ms = 4;
                    self.peers[idx].rx_acc.clear();
                    for _ in 0..3 {
                        if let Some((0, _)) = ask(self, FRAME_HELLO, HELLO_PAYLOAD, pace_ms, Duration::from_millis(1100)) {
                            break;
                        }
                        self.pump_sleep(handle, 120);
                    }
                }
            }
        }

        // 3. Query Radio ID (INFO) and FW build (UI 4) — up to 2 attempts so we don't miss at higher CI
        if hello_ok {
            if self.peers[idx].radio_id.is_empty() {
                for _ in 0..2 {
                    if let Some((0, b)) = ask(self, FRAME_INFO, &[], pace_ms, Duration::from_millis(1200)) {
                        if let Some(id) = decode_short_radio_id_from_info(&b) {
                            self.peers[idx].radio_id = id;
                            break;
                        }
                    }
                }
            }
            if self.peers[idx].fw_build.is_empty() {
                for _ in 0..2 {
                    if let Some((0, b)) = ask(self, FRAME_UI, &[4], pace_ms, Duration::from_millis(1300)) {
                        if let Some(fw) = decode_fw_build_from_ui_radio(&b) {
                            self.peers[idx].fw_build = fw;
                            break;
                        }
                    }
                }
            }
            // Optional dynamic BT pacing command (PHASED_IQ subcmd 5, when firmware supports it)
            if let Some((burst, gap_ms)) = self.bt_pace {
                let mut pl = [0u8; 4];
                pl[0] = 5;
                pl[1] = burst;
                pl[2..4].copy_from_slice(&gap_ms.to_le_bytes());
                let _ = ask(self, FRAME_PHASED_IQ, &pl, pace_ms, Duration::from_millis(600));
            }
        }

        if self.peers[idx].handle == Some(handle) {
            self.peers[idx].stage = PeerStage::Ready;
            self.peers[idx].ready_since = Some(Instant::now());
            println!(
                "[hci{}] READY {} (id={} fw={} fast={} CI={:.2}ms) -> tcp://0.0.0.0:{}",
                self.dev_id,
                format_mac(self.peers[idx].target.mac),
                if self.peers[idx].radio_id.is_empty() { "?" } else { &self.peers[idx].radio_id },
                if self.peers[idx].fw_build.is_empty() { "?" } else { &self.peers[idx].fw_build },
                self.peers[idx].fast_baud,
                self.peers[idx].ci_125 as f64 * 1.25,
                self.peers[idx].target.tcp_port
            );
            // If a TCP client was already streaming before a BLE drop, resume transparently!
            if let Some(tune) = self.peers[idx].cached_tune_wire.clone() {
                self.peers[idx].enqueue_ffe1(&tune);
            }
        }
    }

    fn drain_ntfs_for(&mut self, handle: u16) -> Vec<Vec<u8>> {
        let mut mine = Vec::new();
        let mut rest = Vec::new();
        for (h, d) in self.pending_ntfs.drain(..) {
            if h == handle {
                mine.push(d);
            } else {
                rest.push((h, d));
            }
        }
        self.pending_ntfs = rest;
        mine
    }

    fn pump_notifications_for_others(&mut self, exclude_handle: u16) {
        let mut keep = Vec::new();
        let items: Vec<_> = self.pending_ntfs.drain(..).collect();
        for (h, data) in items {
            if h == exclude_handle {
                keep.push((h, data));
            } else {
                self.deliver_notification(h, &data);
            }
        }
        self.pending_ntfs = keep;
    }

    fn deliver_notification(&mut self, handle: u16, data: &[u8]) {
        let Some(&idx) = self.handle_to_idx.get(&handle) else { return };
        let p = &mut self.peers[idx];
        if p.stage != PeerStage::Ready {
            return;
        }
        p.ntf_bytes += data.len() as u64;
        // Forward raw bytes immediately to connected TCP client
        if let Some(ref mut stream) = p.client {
            if let Err(e) = stream.write_all(data) {
                if e.kind() != io::ErrorKind::WouldBlock {
                    p.client = None;
                }
            }
        }
        // Passively track IQ packet stats + drops
        for (ty, _, body) in p.rx_acc.feed(data) {
            if ty == FRAME_EVENT && body.len() >= 1 + PACKET_BYTES && body[0] == FRAME_PHASED_IQ {
                let pseq = u16::from_le_bytes([body[1], body[2]]);
                if let Some(ps) = p.prev_iq_seq {
                    let d = pseq.wrapping_sub(ps);
                    if d > 1 && d < 1000 {
                        p.iq_drops += (d - 1) as u64;
                    }
                }
                p.prev_iq_seq = Some(pseq);
                p.iq_pkts += 1;
            }
        }
    }

    fn run(mut self) {
        let mut last_rssi_poll = Instant::now();
        let mut last_stat_print = Instant::now();
        let mut tcp_buf = [0u8; 1024];

        while !BRIDGE_STOP.load(Ordering::Relaxed) {
            let now = Instant::now();

            // 1. Poll HCI socket (short 5ms wait keeps TCP forwarding snappy)
            if let Ok(Some((pkt, _))) = self.sock.read_packet(Duration::from_millis(5)) {
                self.ingest_hci_packet(&pkt);
            }
            // Drain any extra immediately queued HCI packets
            for _ in 0..16 {
                match self.sock.read_packet(Duration::from_millis(0)) {
                    Ok(Some((pkt, _))) => self.ingest_hci_packet(&pkt),
                    _ => break,
                }
            }

            // 2. Deliver Ready notifications to TCP clients
            let items: Vec<_> = self.pending_ntfs.drain(..).collect();
            for (h, data) in items {
                self.deliver_notification(h, &data);
            }

            // 3. Advance connection / settle / CCCD / handshake state machine
            let any_settling_or_hs = self.peers.iter().any(|p| {
                matches!(p.stage, PeerStage::Settling | PeerStage::EnablingCccd | PeerStage::Handshaking)
            });
            // Don't start scanning for a new peer while another peer is mid-settle/CCCD/handshake
            if self.connecting_idx.is_none() && !any_settling_or_hs {
                let any_streaming = self.peers.iter().any(|p| p.stage == PeerStage::Ready && p.client.is_some());
                for idx in 0..self.peers.len() {
                    if self.peers[idx].stage == PeerStage::Disconnected && now >= self.peers[idx].next_retry_at {
                        let t = self.peers[idx].target.clone();
                        // Flexible CE window:
                        // - 1-2 peers: 2.5..5.0 ms (4..8)
                        // - 3+ peers:  0..3.75 ms (0..6) — lets RTL8761B pack 5 anchors tightly WITHOUT
                        //   capping burst notifications to 1/event!
                        let (ce_min, ce_max) = if self.peers.len() <= 2 { (4u16, 8u16) } else { (0u16, 6u16) };
                        // 100% scan when 0 radios connected; 50% when 1-2 idle;
                        // ultra-gentle 10 ms / 100 ms (10%) when >=3 radios connected or any peer is streaming
                        // so scanning never disturbs locked TDMA slots!
                        let active_cnt = self.handle_to_idx.len();
                        let (scan_int, scan_win) = if any_streaming {
                            (0x00A0, 0x0010) // 10 ms / 100 ms (10%)
                        } else if active_cnt >= 3 {
                            (0x0060, 0x0010) // 10 ms / 60 ms (16.7%)
                        } else if active_cnt > 0 {
                            (0x0060, 0x0030) // 30 ms / 60 ms (50%)
                        } else {
                            (0x0060, 0x0060) // 60 ms / 60 ms (100%)
                        };
                        let pkt = cmd_le_create_conn_ext(
                            t.mac,
                            t.addr_type,
                            scan_int,
                            scan_win,
                            self.ci_125,
                            self.ci_125,
                            0,
                            self.sup_10ms,
                            ce_min,
                            ce_max,
                        );
                        if self.sock.write_packet(&pkt).is_ok() {
                            self.connecting_idx = Some(idx);
                            self.peers[idx].stage = PeerStage::Connecting;
                            self.peers[idx].stage_deadline = now + Duration::from_secs(6);
                        }
                        break;
                    }
                }
            } else if let Some(idx) = self.connecting_idx {
                if now >= self.peers[idx].stage_deadline {
                    // Synchronously cancel and wait briefly for the controller's LE_SUB_CONN_COMPLETE(0x02)
                    // so the next LE_Create_Connection never races with Cancel.
                    let _ = self.cmd_sync(OP_LE_CREATE_CONN_CANCEL, &[], Duration::from_millis(500));
                    let drain_end = Instant::now() + Duration::from_millis(80);
                    while self.connecting_idx.is_some() && Instant::now() < drain_end {
                        if let Ok(Some((pkt, _))) = self.sock.read_packet(Duration::from_millis(10)) {
                            self.ingest_hci_packet(&pkt);
                        }
                    }
                    if self.connecting_idx == Some(idx) {
                        self.connecting_idx = None;
                    }
                    if self.peers[idx].stage == PeerStage::Connecting {
                        self.peers[idx].stage = PeerStage::Disconnected;
                        let wait = self.peers[idx].backoff_ms(1500, 24_000);
                        self.peers[idx].next_retry_at = Instant::now() + Duration::from_millis(wait);
                    }
                }
            }

            // Advance Settling -> EnablingCccd (only after 120ms link confirmation so 0x3E fails cleanly first)
            for idx in 0..self.peers.len() {
                if self.peers[idx].stage == PeerStage::Settling && now >= self.peers[idx].stage_deadline {
                    if let Some(h) = self.peers[idx].handle {
                        self.peers[idx].stage = PeerStage::EnablingCccd;
                        self.peers[idx].stage_deadline = now + Duration::from_secs(2);
                        let _ = self.send_acl_att(h, &att_write_req(BT513_FFE1_CCCD, &[0x01, 0x00]));
                    }
                }
            }

            // Check CCCD write completions -> run Ferrite handshake
            let mut to_handshake = Vec::new();
            for idx in 0..self.peers.len() {
                if self.peers[idx].stage == PeerStage::EnablingCccd {
                    if let Some(h) = self.peers[idx].handle {
                        if self.pending_att_rsp.remove(&h).is_some() || now >= self.peers[idx].stage_deadline {
                            self.peers[idx].stage = PeerStage::Handshaking;
                            to_handshake.push(idx);
                        }
                    }
                }
            }
            for idx in to_handshake {
                self.handshake_peer(idx);
            }

            // 4. Service TCP accept & read for every peer
            for idx in 0..self.peers.len() {
                // Accept newest TCP client (replaces any stale client)
                if let Ok((stream, addr)) = self.peers[idx].listener.accept() {
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_nonblocking(true);
                    println!(
                        "[hci{}] TCP client {} attached to port {} ({})",
                        self.dev_id,
                        addr,
                        self.peers[idx].target.tcp_port,
                        if self.peers[idx].radio_id.is_empty() {
                            format_mac(self.peers[idx].target.mac)
                        } else {
                            self.peers[idx].radio_id.clone()
                        }
                    );
                    self.peers[idx].client = Some(stream);
                }

                // Read commands from TCP client and enqueue onto FFE1
                let mut rx_data = Vec::new();
                let mut closed = false;
                if let Some(ref mut stream) = self.peers[idx].client {
                    match stream.read(&mut tcp_buf) {
                        Ok(0) => closed = true,
                        Ok(n) => rx_data.extend_from_slice(&tcp_buf[..n]),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(_) => closed = true,
                    }
                }
                if closed {
                    self.peers[idx].client = None;
                    self.peers[idx].cached_tune_wire = None;
                } else if !rx_data.is_empty() {
                    // Sniff PHASED_IQ atomic tune / stop to cache for seamless BLE auto-reconnect
                    for (ty, _, body) in self.peers[idx].tx_acc.feed(&rx_data) {
                        if ty == FRAME_PHASED_IQ && !body.is_empty() {
                            if body[0] == 2 {
                                self.peers[idx].cached_tune_wire = Some(rx_data.clone());
                            } else if body[0] == 0 {
                                self.peers[idx].cached_tune_wire = None;
                            }
                        }
                    }
                    if self.peers[idx].stage == PeerStage::Ready {
                        self.peers[idx].enqueue_ffe1(&rx_data);
                    }
                }

                // Pace outbound BLE FFE1 writes (respecting BT513 UART ingress + ACL credits)
                if self.peers[idx].stage == PeerStage::Ready
                    && self.acl_credits > 0
                    && now >= self.peers[idx].next_tx_at
                {
                    if let (Some(h), Some(chunk)) = (self.peers[idx].handle, self.peers[idx].tx_queue.pop_front()) {
                        let pace = if self.peers[idx].fast_baud { 4 } else { 22 };
                        self.peers[idx].next_tx_at = now + Duration::from_millis(pace);
                        let _ = self.send_acl_att(h, &att_write_cmd(BT513_FFE1_VAL, &chunk));
                    }
                }
            }

            // 5. Gentle round-robin RSSI poll (1 radio every 1.5s, skipped while connecting/handshaking)
            if self.connecting_idx.is_none()
                && !any_settling_or_hs
                && !self.peers.is_empty()
                && now.duration_since(last_rssi_poll) >= Duration::from_millis(1500)
            {
                last_rssi_poll = now;
                for step in 0..self.peers.len() {
                    let idx = (self.rssi_cursor + step) % self.peers.len();
                    if self.peers[idx].stage == PeerStage::Ready {
                        if let Some(h) = self.peers[idx].handle {
                            let _ = self.sock.write_packet(&build_cmd(OP_READ_RSSI, &h.to_le_bytes()));
                            self.rssi_cursor = (idx + 1) % self.peers.len();
                            break;
                        }
                    }
                }
            }

            // 6. 2-second live telemetry dashboard
            if now.duration_since(last_stat_print) >= Duration::from_secs(2) {
                let dt = now.duration_since(last_stat_print).as_secs_f64().max(0.1);
                last_stat_print = now;
                let mut parts = Vec::new();
                for p in &mut self.peers {
                    let bps = (p.ntf_bytes - p.last_stat_bytes) as f64 / dt;
                    p.last_stat_bytes = p.ntf_bytes;
                    let name = if p.radio_id.is_empty() {
                        format_mac(p.target.mac)[12..].to_string()
                    } else {
                        p.radio_id.clone()
                    };
                    let st = match p.stage {
                        PeerStage::Ready => format!(
                            "{name}(:{},fw:{},CI:{:.1}ms,{}dBm,{:.0}B/s,{}p/{}d{})",
                            p.target.tcp_port,
                            if p.fw_build.is_empty() { "?" } else { &p.fw_build },
                            p.ci_125 as f64 * 1.25,
                            p.rssi,
                            bps,
                            p.iq_pkts,
                            p.iq_drops,
                            if p.client.is_some() { ",TCP" } else { "" }
                        ),
                        PeerStage::Connecting => format!("{name}(connecting...)"),
                        PeerStage::Settling | PeerStage::EnablingCccd | PeerStage::Handshaking => {
                            format!("{name}(handshake...)")
                        }
                        PeerStage::Disconnected => format!("{name}(offline)"),
                    };
                    parts.push(st);
                }
                println!("[hci{}] {}", self.dev_id, parts.join(" | "));
            }
        }

        // Cleanly disconnect all active links on SIGINT/SIGTERM so radios resume advertising immediately
        if self.connecting_idx.is_some() {
            let _ = self.sock.write_packet(&build_cmd(OP_LE_CREATE_CONN_CANCEL, &[]));
        }
        let mut active = 0usize;
        for p in &self.peers {
            if let Some(h) = p.handle {
                let _ = self.sock.write_packet(&cmd_disconnect(h, 0x13));
                active += 1;
            }
        }
        if active > 0 {
            println!("[hci{}] shutting down cleanly — sent HCI_Disconnect to {active} radio(s)", self.dev_id);
            let drain_end = Instant::now() + Duration::from_millis(250);
            while Instant::now() < drain_end {
                let _ = self.sock.read_packet(Duration::from_millis(20));
            }
        }
    }
}

pub fn run_bridge(cfg: BridgeConfig) -> io::Result<()> {
    if cfg.devs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no HCI devices specified"));
    }
    if cfg.targets.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no target radios specified or discovered"));
    }

    BRIDGE_STOP.store(false, Ordering::SeqCst);
    install_stop_signals();

    // Stripe radios evenly across the available HCI dongles for maximum air bandwidth
    let n_devs = cfg.devs.len();
    let mut per_dev: Vec<Vec<BridgeTarget>> = vec![Vec::new(); n_devs];
    for (i, t) in cfg.targets.iter().enumerate() {
        per_dev[i % n_devs].push(t.clone());
    }

    let mut handles = Vec::new();
    for (slot, &dev_id) in cfg.devs.iter().enumerate() {
        let targets = std::mem::take(&mut per_dev[slot]);
        if targets.is_empty() {
            continue;
        }
        let worker = DongleWorker::open(
            dev_id,
            targets,
            cfg.ci_ms,
            cfg.sup_ms,
            cfg.afh_map,
            cfg.baud,
            cfg.bt_pace,
        )?;
        handles.push(std::thread::spawn(move || worker.run()));
    }
    for h in handles {
        let _ = h.join();
    }
    Ok(())
}
