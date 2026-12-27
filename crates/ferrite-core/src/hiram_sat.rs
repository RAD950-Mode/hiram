//! HIRAM-SAT orbital flight computer (`no_std`, zero-alloc):
//! - Spacecraft operations & safety state machine (`Inhibited -> Commissioning -> Nominal -> Degraded -> Experiment -> Safe`)
//! - Store-and-forward RF mailbox queue & public health beacon encoder
//! - Signed Level 1/2 command authentication (FNV/SipHash-class MAC + monotonic replay guard) & bounded experiment VM
//! - G.711 u-law 14-bit <-> 8-bit voice codec (wired UART PCM bridge) + Voice Parrot ring buffer
//! - Topside HF Ionospheric Iris (f0F2 estimator) & FT8/WSPR Maidenhead breakthrough grid logger
//! - Orbital Hiram RF Lab result store & RAM-only cross-radio calibration (auto-revert on timeout)
//! - Restricted BLE sensor node telemetry ring (never grants PTT or radio-settings authority)

/// Topside HF Iris 8-band sweep frequencies in kHz (80m through 10m).
pub const HF_IRIS_KHZ: [u16; 8] = [3_550, 5_357, 7_074, 10_136, 14_074, 18_100, 21_074, 28_074];

/// Spacecraft operational states (HIRAM-SAT.md "Spacecraft operations and qualification").
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FlightState {
    /// Launch / RF-silent: all payload transmitters & autonomous BLE physically inhibited.
    Inhibited = 0,
    /// Post-deployment checkout: brief beacons & single-radio thermal/current inspection.
    Commissioning = 1,
    /// Full nominal orbital operations (bounded duty/thermal/battery limits).
    Nominal = 2,
    /// Single-radio or UART-open fallback: surviving path only (Voice Parrot / FSK).
    Degraded = 3,
    /// Signed Level 1/2 experiment trial active with bounded timeout & auto-revert.
    Experiment = 4,
    /// Safe / end-of-mission: all payload RF silent, retries disabled.
    Safe = 5,
}

impl Default for FlightState {
    fn default() -> Self {
        Self::Inhibited
    }
}

impl FlightState {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Inhibited,
            1 => Self::Commissioning,
            2 => Self::Nominal,
            3 => Self::Degraded,
            4 => Self::Experiment,
            _ => Self::Safe,
        }
    }

    pub const fn label(self) -> &'static [u8] {
        match self {
            Self::Inhibited => b"INHIBITED",
            Self::Commissioning => b"COMMISS",
            Self::Nominal => b"NOMINAL",
            Self::Degraded => b"DEGRADED",
            Self::Experiment => b"EXP TRIAL",
            Self::Safe => b"SAFE MODE",
        }
    }

    /// True if payload RF transmission is permitted in this state.
    pub const fn tx_allowed(self) -> bool {
        matches!(self, Self::Commissioning | Self::Nominal | Self::Degraded | Self::Experiment)
    }
}

/// Thermal, battery, and duty-cycle guardrails for orbital TX.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SafetyLimits {
    /// Minimum battery % required to transmit (default 20%).
    pub min_batt_pct: u8,
    /// Maximum PA/case temperature in deg C allowed to transmit (default 60 C).
    pub max_temp_c: i8,
    /// Maximum continuous TX seconds per 10-minute window (default 60 s = 10% duty).
    pub max_duty_s: u16,
    /// Persistent launch/ground RF inhibit flag (overrides state).
    pub rf_inhibit: bool,
}

impl Default for SafetyLimits {
    fn default() -> Self {
        Self::new()
    }
}

impl SafetyLimits {
    pub const fn new() -> Self {
        Self {
            min_batt_pct: 20,
            max_temp_c: 60,
            max_duty_s: 60,
            rf_inhibit: true, // Fail-safe: boot RF-inhibited until explicitly enabled!
        }
    }

    pub const fn can_tx(
        &self,
        state: FlightState,
        batt_pct: u8,
        temp_valid: bool,
        temp_c: i8,
        duty_s: u16,
    ) -> bool {
        if self.rf_inhibit || !state.tx_allowed() || !temp_valid {
            return false;
        }
        // batt_pct == 255 means external bench/spacecraft bus supply (always OK).
        let batt_ok = batt_pct == 255 || batt_pct >= self.min_batt_pct;
        batt_ok && temp_c <= self.max_temp_c && duty_s < self.max_duty_s
    }
}

/// One store-and-forward mailbox message (compact, zero-alloc).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MailboxEntry {
    pub from: [u8; 6],
    pub to: [u8; 6],
    pub text: [u8; 12],
    pub text_len: u8,
    pub seq: u8,
    pub via_fsk: bool,
    pub delivered: bool,
}

impl MailboxEntry {
    pub const EMPTY: Self = Self {
        from: [0; 6],
        to: [0; 6],
        text: [0; 12],
        text_len: 0,
        seq: 0,
        via_fsk: false,
        delivered: false,
    };
}

/// 2-slot circular store-and-forward mailbox queue.
#[derive(Copy, Clone, Debug)]
pub struct MailboxQueue {
    pub slots: [MailboxEntry; 2],
    pub head: u8,
    pub count: u8,
    pub total_rx: u16,
    pub total_dl: u16,
}

impl Default for MailboxQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl MailboxQueue {
    pub const fn new() -> Self {
        Self {
            slots: [MailboxEntry::EMPTY; 2],
            head: 0,
            count: 0,
            total_rx: 0,
            total_dl: 0,
        }
    }

    pub fn push(&mut self, from: &[u8], to: &[u8], text: &[u8], seq: u8, via_fsk: bool) {
        let mut e = MailboxEntry::EMPTY;
        let fl = from.len().min(6);
        e.from[..fl].copy_from_slice(&from[..fl]);
        let tl = to.len().min(6);
        e.to[..tl].copy_from_slice(&to[..tl]);
        let ml = text.len().min(12);
        e.text[..ml].copy_from_slice(&text[..ml]);
        e.text_len = ml as u8;
        e.seq = seq;
        e.via_fsk = via_fsk;
        let idx = (self.head as usize) & 1;
        self.slots[idx] = e;
        self.head = self.head.wrapping_add(1) & 1;
        if self.count < 2 {
            self.count += 1;
        }
        self.total_rx = self.total_rx.wrapping_add(1);
    }

    /// Peek the next undelivered entry without marking it delivered (call `confirm_delivered` on TX completion).
    pub fn peek_undelivered(&self) -> Option<(usize, MailboxEntry)> {
        for i in 0..2 {
            if self.slots[i].text_len > 0 && !self.slots[i].delivered {
                return Some((i, self.slots[i]));
            }
        }
        None
    }

    /// Mark a previously peeked mailbox slot delivered after hardware TX confirmation.
    pub fn confirm_delivered(&mut self, slot: usize) {
        if slot < 2 && self.slots[slot].text_len > 0 && !self.slots[slot].delivered {
            self.slots[slot].delivered = true;
            self.total_dl = self.total_dl.wrapping_add(1);
        }
    }

    /// Pop the next undelivered entry for downlink broadcast, marking it delivered.
    pub fn next_undelivered(&mut self) -> Option<MailboxEntry> {
        let (i, e) = self.peek_undelivered()?;
        self.confirm_delivered(i);
        Some(e)
    }

    pub fn pending(&self) -> u8 {
        let mut n = 0u8;
        for s in &self.slots {
            if s.text_len > 0 && !s.delivered {
                n += 1;
            }
        }
        n
    }
}

/// Compact 16-byte public health beacon payload (downlinked on 435.640 MHz or UART).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct HealthBeacon {
    pub state: FlightState,
    pub batt_pct: u8,
    pub temp_c: i8,
    pub uart_ok: bool,
    pub role_b: bool,
    pub f0f2_tenths_mhz: u8,
    pub mailbox_pending: u8,
    pub hf_grids: u8,
    pub uptime_min: u16,
    pub reset_count: u8,
    pub exp_id: u8,
}

impl HealthBeacon {
    pub fn encode(&self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0] = b'H';
        b[1] = b'S';
        b[2] = (self.state as u8)
            | if self.uart_ok { 0x80 } else { 0 }
            | if self.role_b { 0x40 } else { 0 };
        b[3] = self.batt_pct;
        b[4] = self.temp_c as u8;
        b[5] = self.f0f2_tenths_mhz;
        b[6] = self.mailbox_pending;
        b[7] = self.hf_grids;
        b[8..10].copy_from_slice(&self.uptime_min.to_le_bytes());
        b[10] = self.reset_count;
        b[11] = self.exp_id;
        b[12] = 73; // Rosetta prime p21 = 73
        // 3-byte FNV-1a integrity tag over b[0..13]
        let tag = fnv1a_32(&b[..13]);
        b[13] = (tag & 0xFF) as u8;
        b[14] = ((tag >> 8) & 0xFF) as u8;
        b[15] = ((tag >> 16) & 0xFF) as u8;
        b
    }

    pub fn decode(b: &[u8; 16]) -> Option<Self> {
        if b[0] != b'H' || b[1] != b'S' || b[12] != 73 {
            return None;
        }
        let tag = fnv1a_32(&b[..13]);
        if b[13] != (tag & 0xFF) as u8
            || b[14] != ((tag >> 8) & 0xFF) as u8
            || b[15] != ((tag >> 16) & 0xFF) as u8
        {
            return None;
        }
        Some(Self {
            state: FlightState::from_u8(b[2] & 0x0F),
            uart_ok: (b[2] & 0x80) != 0,
            role_b: (b[2] & 0x40) != 0,
            batt_pct: b[3],
            temp_c: b[4] as i8,
            f0f2_tenths_mhz: b[5],
            mailbox_pending: b[6],
            hf_grids: b[7],
            uptime_min: u16::from_le_bytes([b[8], b[9]]),
            reset_count: b[10],
            exp_id: b[11],
        })
    }
}

/// Restricted BLE sensor node record (never has authority over PTT or settings).
/// Quantities: 1=PA_temp_C, 2=Spine_temp_C, 3=Sun_lux_div10, 4=Bus_mV_div100,
/// 5=IMU_spin_dps, 6=Mag_uT, 7=Rad_counts.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SensorRecord {
    pub node_id: u8,
    pub seq: u8,
    pub quantity: u8,
    pub value: i16,
    pub rx_ms: u32,
}

#[derive(Copy, Clone, Debug)]
pub struct SensorRing {
    pub items: [SensorRecord; 2],
    pub head: u8,
    pub count: u16,
    pub temp_valid: bool,
    pub temp_at_ms: u32,
    pub last_temp_c: i8,
    pub spine_temp_c: i8,
    pub sun_lux_d10: u8,
    pub bus_v_d10: u8,
    pub spin_dps: u8,
    pub mag_ut: u8,
    pub rad_cnt: u16,
    pub fault_mask: u8,
}

impl Default for SensorRing {
    fn default() -> Self {
        Self::new()
    }
}

impl SensorRing {
    pub const fn new() -> Self {
        Self {
            items: [SensorRecord { node_id: 0, seq: 0, quantity: 0, value: 0, rx_ms: 0 }; 2],
            head: 0,
            count: 0,
            temp_valid: false,
            temp_at_ms: 0,
            last_temp_c: i8::MIN,
            spine_temp_c: i8::MIN,
            sun_lux_d10: 0,
            bus_v_d10: 0,
            spin_dps: 0,
            mag_ut: 0,
            rad_cnt: 0,
            fault_mask: 0,
        }
    }

    pub fn record(&mut self, node_id: u8, seq: u8, quantity: u8, value: i16, valid: bool, now_ms: u32) {
        let idx = (self.head as usize) & 1;
        self.items[idx] = SensorRecord { node_id, seq, quantity, value, rx_ms: now_ms };
        self.head = self.head.wrapping_add(1) & 1;
        self.count = self.count.wrapping_add(1);
        if !valid {
            if quantity >= 1 && quantity <= 7 {
                self.fault_mask |= 1 << (quantity - 1);
            }
            if quantity == 1 {
                self.temp_valid = false;
            }
            return;
        }
        if quantity >= 1 && quantity <= 7 {
            self.fault_mask &= !(1 << (quantity - 1));
        }
        match quantity {
            1 => {
                self.last_temp_c = value.clamp(-40, 125) as i8;
                self.temp_valid = true;
                self.temp_at_ms = now_ms.max(1);
            }
            2 => self.spine_temp_c = value.clamp(-40, 125) as i8,
            3 => self.sun_lux_d10 = value.clamp(0, 255) as u8,
            4 => self.bus_v_d10 = value.clamp(0, 255) as u8,
            5 => self.spin_dps = value.clamp(0, 255) as u8,
            6 => self.mag_ut = value.clamp(0, 255) as u8,
            7 => self.rad_cnt = self.rad_cnt.wrapping_add(value.max(1) as u16),
            _ => {}
        }
    }

    /// True only when a real PA temperature reading was received within the last 60 seconds.
    pub const fn temp_fresh(&self, now_ms: u32) -> bool {
        self.temp_valid && self.temp_at_ms != 0 && now_ms.wrapping_sub(self.temp_at_ms) < 60_000
    }
}

/// Earth-Cam imaging telemetry (XIAO ESP32-S3 Sense OV2640 -> BLE kind=11 -> SSTV/FSK downlink).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct CamState {
    pub img_id: u8,
    pub chunks_total: u8,
    pub chunks_rx: u8,
    pub avg_luma: u8,
    pub snaps_ok: u16,
}

impl CamState {
    pub const fn new() -> Self {
        Self { img_id: 0, chunks_total: 0, chunks_rx: 0, avg_luma: 0, snaps_ok: 0 }
    }

    pub fn on_frame(&mut self, img_id: u8, chunk_idx: u8, total: u8, luma: u8) {
        if img_id != self.img_id {
            self.img_id = img_id;
            self.chunks_total = total;
            self.chunks_rx = 0;
        }
        self.avg_luma = luma;
        self.chunks_rx = self.chunks_rx.saturating_add(1).min(total.max(1));
        if chunk_idx.saturating_add(1) >= total && total > 0 {
            self.snaps_ok = self.snaps_ok.wrapping_add(1);
        }
    }
}

/// Topside HF Iris FT8/WSPR Maidenhead breakthrough spot.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GridSpot {
    pub grid: [u8; 4],
    pub band_mhz: u8,
    pub snr_db: i8,
    pub mode: u8, // 0=FT8, 1=WSPR
}

/// Topside HF Iris breakthrough analyzer + 4-slot FT8/WSPR grid logger.
#[derive(Copy, Clone, Debug)]
pub struct HfIrisLog {
    pub rssi: [i8; 8],
    pub snr: [u8; 8],
    /// Bitmask of bands (0..8) with actual measured hardware readings.
    pub valid_mask: u8,
    /// Lowest band (tenths of MHz) exceeding breakthrough threshold, or 0 if unmeasured/none.
    pub f0f2_tenths_mhz: u8,
    pub spots: [GridSpot; 4],
    pub spot_head: u8,
    pub spot_count: u16,
}

impl Default for HfIrisLog {
    fn default() -> Self {
        Self::new()
    }
}

impl HfIrisLog {
    pub const fn new() -> Self {
        Self {
            rssi: [-127; 8],
            snr: [0; 8],
            valid_mask: 0,
            f0f2_tenths_mhz: 0, // 0 = unmeasured (never fabricate a default frequency)
            spots: [GridSpot { grid: [0; 4], band_mhz: 0, snr_db: 0, mode: 0 }; 4],
            spot_head: 0,
            spot_count: 0,
        }
    }

    /// Update one band reading and recompute the topside HF breakthrough index (0 = none/unmeasured).
    pub fn update_band(&mut self, idx: usize, rssi: i8, snr: u8) {
        if idx < 8 {
            self.rssi[idx] = rssi;
            self.snr[idx] = snr;
            self.valid_mask |= 1 << idx;
            self.recompute_f0f2();
        }
    }

    pub fn recompute_f0f2(&mut self) {
        for i in 0..8 {
            if (self.valid_mask & (1 << i)) != 0 && self.rssi[i] > -112 {
                self.f0f2_tenths_mhz = (HF_IRIS_KHZ[i] / 100).clamp(30, 255) as u8;
                return;
            }
        }
        self.f0f2_tenths_mhz = 0; // No band exceeded breakthrough threshold
    }

    pub fn log_grid(&mut self, grid: [u8; 4], band_mhz: u8, snr_db: i8, mode: u8) {
        let idx = (self.spot_head as usize) & 3;
        self.spots[idx] = GridSpot { grid, band_mhz, snr_db, mode };
        self.spot_head = self.spot_head.wrapping_add(1) & 3;
        self.spot_count = self.spot_count.wrapping_add(1);
    }
}

/// Orbital Hiram RF Lab measurement summary & RAM-only cross-radio calibration (auto-reverts on timeout).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OrbitalLabState {
    pub valid: bool,
    pub coupling_notch_khz: u32,
    pub coupling_depth_db: i8,
    pub modscope_ratio_x100: u16,
    pub runs: u16,
    /// RAM-only cross-radio calibration (never written to factory flash!).
    pub cal_gain_q8: u16, // 256 = 1.000x unity
    pub cal_freq_off_hz: i16,
    pub cal_expires_ms: u32,
}

impl Default for OrbitalLabState {
    fn default() -> Self {
        Self::new()
    }
}

impl OrbitalLabState {
    pub const fn new() -> Self {
        Self {
            valid: false,
            coupling_notch_khz: 0,
            coupling_depth_db: 0,
            modscope_ratio_x100: 0,
            runs: 0,
            cal_gain_q8: 256,
            cal_freq_off_hz: 0,
            cal_expires_ms: 0,
        }
    }

    pub fn record_lab(&mut self, notch_khz: u32, depth_db: i8, ratio_x100: u16) {
        self.valid = true;
        self.coupling_notch_khz = notch_khz;
        self.coupling_depth_db = depth_db;
        self.modscope_ratio_x100 = ratio_x100;
        self.runs = self.runs.wrapping_add(1);
    }

    pub fn apply_ram_cal(&mut self, gain_q8: u16, freq_off_hz: i16, now_ms: u32, ttl_ms: u32) {
        self.cal_gain_q8 = gain_q8.clamp(192, 320); // bounded ±25%
        self.cal_freq_off_hz = freq_off_hz.clamp(-2500, 2500);
        self.cal_expires_ms = now_ms.wrapping_add(ttl_ms).max(1);
    }

    /// Auto-revert experimental RAM calibration to unity/0 on timeout.
    pub fn tick(&mut self, now_ms: u32) {
        if self.cal_expires_ms != 0 && now_ms.wrapping_sub(self.cal_expires_ms) < 0x8000_0000 {
            self.cal_gain_q8 = 256;
            self.cal_freq_off_hz = 0;
            self.cal_expires_ms = 0;
        }
    }
}

/// Bounded Level 2 experiment opcodes (no arbitrary memory access, no recursion, strict budget).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ExpOp {
    Nop = 0,
    HfIrisSweep = 1,
    LabCouplingSweep = 2,
    LabModScope = 3,
    CrossRadioCal = 4,
    BeaconHealth = 5,
    VoiceParrot = 6,
}

impl ExpOp {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::HfIrisSweep,
            2 => Self::LabCouplingSweep,
            3 => Self::LabModScope,
            4 => Self::CrossRadioCal,
            5 => Self::BeaconHealth,
            6 => Self::VoiceParrot,
            _ => Self::Nop,
        }
    }
}

/// Bounded signed Level 1/2 experiment runner with replay protection & auto-revert.
#[derive(Copy, Clone, Debug)]
pub struct ExpVm {
    pub active_id: u8,
    pub ops: [ExpOp; 8],
    pub op_len: u8,
    pub pc: u8,
    pub expires_ms: u32,
    pub next_step_ms: u32,
    pub last_auth_seq: u16,
    pub completed: u16,
    pub rejected: u16,
}

impl Default for ExpVm {
    fn default() -> Self {
        Self::new()
    }
}

/// True when compiled without an offline `HIRAM_SAT_AUTH_KEY` (bench/dev mode only).
pub const FLIGHT_KEY_IS_DEV: bool = option_env!("HIRAM_SAT_AUTH_KEY").is_none();

/// Flight command authentication key (32-byte HMAC-SHA256 key; inject offline via
/// `HIRAM_SAT_AUTH_KEY` env var at flight build time — never commit flight secrets to git).
pub const fn flight_auth_key() -> [u8; 32] {
    let src = match option_env!("HIRAM_SAT_AUTH_KEY") {
        Some(s) => s.as_bytes(),
        None => b"HIRAM-SAT-73-BENCH-DEV-KEY-00001",
    };
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 && i < src.len() {
        out[i] = src[i];
        i += 1;
    }
    out
}

/// RFC 2104 HMAC-SHA256 over `payload` using `flight_auth_key()` (reuses `ferrite_core::sha256::Sha256`).
pub fn hmac_sha256(payload: &[u8]) -> [u8; 32] {
    let key = flight_auth_key();
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5Cu8; 64];
    for i in 0..key.len() {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = crate::sha256::Sha256::new();
    inner.update(&ipad);
    inner.update(payload);
    let inner_hash = inner.finish();

    let mut outer = crate::sha256::Sha256::new();
    outer.update(&opad);
    outer.update(&inner_hash);
    outer.finish()
}

/// Truncated 16-bit HMAC-SHA256 tag for compact 8-byte `0x3E` control frames.
pub fn auth_mac16(payload: &[u8]) -> u16 {
    let d = hmac_sha256(payload);
    u16::from_le_bytes([d[0], d[1]])
}

/// Verify a full 32-byte HMAC-SHA256 signature for 4 KiB Level 2 experiment recipes (constant-time compare).
pub fn verify_hmac_sha256(payload: &[u8], expected: &[u8; 32]) -> bool {
    let got = hmac_sha256(payload);
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= got[i] ^ expected[i];
    }
    diff == 0
}

pub fn fnv1a_32(data: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in data {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

impl ExpVm {
    pub const fn new() -> Self {
        Self {
            active_id: 0,
            ops: [ExpOp::Nop; 8],
            op_len: 0,
            pc: 0,
            expires_ms: 0,
            next_step_ms: 0,
            last_auth_seq: 0,
            completed: 0,
            rejected: 0,
        }
    }

    /// Authenticate a compact signed command (`seq` must strictly increase; 16-bit MAC must match).
    pub fn verify_and_accept(&mut self, seq: u16, body: &[u8], mac: u16) -> bool {
        if seq <= self.last_auth_seq || auth_mac16(body) != mac {
            self.rejected = self.rejected.wrapping_add(1);
            return false;
        }
        self.last_auth_seq = seq;
        true
    }

    /// Schedule a bounded Level 2 experiment (up to 8 ops, strict `ttl_ms` expiry).
    pub fn schedule(&mut self, exp_id: u8, ops: &[ExpOp], now_ms: u32, ttl_ms: u32) {
        self.active_id = exp_id;
        let n = ops.len().min(8);
        self.ops = [ExpOp::Nop; 8];
        self.ops[..n].copy_from_slice(&ops[..n]);
        self.op_len = n as u8;
        self.pc = 0;
        self.expires_ms = now_ms.wrapping_add(ttl_ms.min(600_000)).max(1);
        self.next_step_ms = now_ms;
    }

    /// Step the VM once when due; returns `Some(ExpOp)` to execute, or `None`. Auto-reverts on expiry.
    pub fn tick(&mut self, now_ms: u32) -> Option<ExpOp> {
        if self.active_id == 0 {
            return None;
        }
        if now_ms.wrapping_sub(self.expires_ms) < 0x8000_0000 {
            self.active_id = 0;
            self.op_len = 0;
            self.pc = 0;
            return None;
        }
        if self.pc >= self.op_len {
            self.active_id = 0;
            self.completed = self.completed.wrapping_add(1);
            return None;
        }
        if now_ms.wrapping_sub(self.next_step_ms) < 0x8000_0000 {
            let op = self.ops[self.pc as usize];
            self.pc += 1;
            self.next_step_ms = now_ms.wrapping_add(5_000);
            return Some(op);
        }
        None
    }
}

/// G.711 u-law encode: 14-bit signed linear PCM (`i16`) -> 8-bit u-law byte (for 115.2k UART voice bridge & Parrot).
pub fn ulaw_encode(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;
    let mut s = sample as i32;
    let sign = if s < 0 {
        s = -s;
        0x80u8
    } else {
        0x00u8
    };
    if s > CLIP {
        s = CLIP;
    }
    s += BIAS;
    let mut exp = 7u8;
    let mut mask = 0x4000i32;
    while exp > 0 && (s & mask) == 0 {
        exp -= 1;
        mask >>= 1;
    }
    let mant = ((s >> (exp + 3)) & 0x0F) as u8;
    !(sign | (exp << 4) | mant)
}

/// G.711 u-law decode: 8-bit u-law byte -> 16-bit signed linear PCM (`i16`).
pub fn ulaw_decode(u: u8) -> i16 {
    let u = !u;
    let sign = u & 0x80;
    let exp = (u >> 4) & 0x07;
    let mant = (u & 0x0F) as i32;
    let mut t = ((mant << 3) + 0x84) << exp;
    t -= 0x84;
    if sign != 0 { (-t) as i16 } else { t as i16 }
}

/// Voice Parrot simplex store-and-forward state machine.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ParrotState {
    #[default]
    Idle = 0,
    Recording = 1,
    Replaying = 2,
}

/// Compact 16-byte Voice Parrot / UART μ-law voice ring buffer + Flea-FM bridge state (zero-alloc).
#[derive(Copy, Clone, Debug)]
pub struct VoiceParrotBuf {
    pub data: [u8; 16],
    pub len: u8,
    pub frames_rx: u16,
    pub frames_tx: u16,
    pub parrot: ParrotState,
    pub parrot_at_ms: u32,
    pub flea_bridge_on: bool,
}

impl Default for VoiceParrotBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceParrotBuf {
    pub const fn new() -> Self {
        Self {
            data: [0xFF; 16],
            len: 0,
            frames_rx: 0,
            frames_tx: 0,
            parrot: ParrotState::Idle,
            parrot_at_ms: 0,
            flea_bridge_on: false,
        }
    }

    pub fn push_ulaw(&mut self, chunk: &[u8]) {
        for &b in chunk {
            let idx = (self.len as usize) & 15;
            self.data[idx] = b;
            self.len = self.len.wrapping_add(1) & 15;
        }
        self.frames_rx = self.frames_rx.wrapping_add(1);
    }
}

/// Complete HIRAM-SAT onboard flight computer state.
#[derive(Copy, Clone, Debug)]
pub struct FlightComputer {
    pub state: FlightState,
    pub limits: SafetyLimits,
    pub mailbox: MailboxQueue,
    pub sensors: SensorRing,
    pub hf: HfIrisLog,
    pub lab: OrbitalLabState,
    pub vm: ExpVm,
    pub voice: VoiceParrotBuf,
    pub cam: CamState,
    pub duty_s: u16,
    pub duty_window_ms: u32,
    pub beacon_at_ms: u32,
    pub beacons_tx: u16,
}

impl Default for FlightComputer {
    fn default() -> Self {
        Self::new()
    }
}

impl FlightComputer {
    pub const fn new() -> Self {
        Self {
            state: FlightState::Inhibited, // Fail-safe: boot RF-inhibited until explicitly enabled
            limits: SafetyLimits::new(),
            mailbox: MailboxQueue::new(),
            sensors: SensorRing::new(),
            hf: HfIrisLog::new(),
            lab: OrbitalLabState::new(),
            vm: ExpVm::new(),
            voice: VoiceParrotBuf::new(),
            cam: CamState::new(),
            duty_s: 0,
            duty_window_ms: 0,
            beacon_at_ms: 0,
            beacons_tx: 0,
        }
    }

    /// Reset the rolling 10-minute (600 s) duty-cycle window when expired (safe across `u32` wraparound).
    pub fn tick_duty(&mut self, now_ms: u32) {
        if self.duty_window_ms == 0 || now_ms.wrapping_sub(self.duty_window_ms) >= 600_000 {
            self.duty_s = 0;
            self.duty_window_ms = now_ms.max(1);
        }
    }

    /// Record `secs` of RF transmitter on-time into the current rolling 10-minute duty-cycle window.
    pub fn record_tx_s(&mut self, now_ms: u32, secs: u16) {
        self.tick_duty(now_ms);
        self.duty_s = self.duty_s.saturating_add(secs);
    }

    pub fn can_tx(&self, batt_pct: u8, now_ms: u32) -> bool {
        let effective_duty = if self.duty_window_ms != 0 && now_ms.wrapping_sub(self.duty_window_ms) >= 600_000 {
            0
        } else {
            self.duty_s
        };
        self.limits.can_tx(
            self.state,
            batt_pct,
            self.sensors.temp_fresh(now_ms),
            self.sensors.last_temp_c,
            effective_duty,
        )
    }

    /// Radio-task interlock check: allows an already-reserved TX at the 59->60 s boundary (`<= max_duty_s`)
    /// while still cutting off immediately on inhibit, Safe, overheat, stale temp, or low battery.
    pub fn can_tx_interlock(&self, batt_pct: u8, now_ms: u32, in_flight: bool) -> bool {
        if self.limits.rf_inhibit || !self.state.tx_allowed() || !self.sensors.temp_fresh(now_ms) {
            return false;
        }
        let batt_ok = batt_pct == 255 || batt_pct >= self.limits.min_batt_pct;
        if !batt_ok || self.sensors.last_temp_c > self.limits.max_temp_c {
            return false;
        }
        let effective_duty = if self.duty_window_ms != 0 && now_ms.wrapping_sub(self.duty_window_ms) >= 600_000 {
            0
        } else {
            self.duty_s
        };
        if in_flight {
            effective_duty <= self.limits.max_duty_s
        } else {
            effective_duty < self.limits.max_duty_s
        }
    }

    pub fn build_beacon(&self, batt_pct: u8, uart_ok: bool, role_b: bool, now_ms: u32) -> [u8; 16] {
        HealthBeacon {
            state: self.state,
            batt_pct,
            temp_c: self.sensors.last_temp_c,
            uart_ok,
            role_b,
            f0f2_tenths_mhz: self.hf.f0f2_tenths_mhz,
            mailbox_pending: self.mailbox.pending(),
            hf_grids: (self.hf.spot_count.min(255)) as u8,
            uptime_min: (now_ms / 60_000) as u16,
            reset_count: 0,
            exp_id: self.vm.active_id,
        }
        .encode()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_beacon_roundtrip_and_tamper_reject() {
        let mut fc = FlightComputer::new();
        fc.state = FlightState::Nominal;
        fc.hf.update_band(4, -95, 9); // 14 MHz breakthrough -> 14.0 MHz
        fc.hf.log_grid(*b"CM87", 14, -8, 0);
        fc.mailbox.push(b"N0CALL", b"CQ", b"73 VIA HIRAM-SAT", 1, false);
        let raw = fc.build_beacon(88, true, true, 120_000);
        let dec = HealthBeacon::decode(&raw).expect("valid beacon");
        assert_eq!(dec.state, FlightState::Nominal);
        assert_eq!(dec.batt_pct, 88);
        assert!(dec.uart_ok);
        assert!(dec.role_b);
        assert_eq!(dec.f0f2_tenths_mhz, 140);
        assert_eq!(dec.mailbox_pending, 1);
        assert_eq!(dec.hf_grids, 1);
        assert_eq!(dec.uptime_min, 2);

        let mut bad = raw;
        bad[3] ^= 0x01;
        assert!(HealthBeacon::decode(&bad).is_none());
    }

    #[test]
    fn safety_inhibit_and_thermal_guardrails() {
        let mut fc = FlightComputer::new();
        // Boots fail-safe inhibited AND without valid temp -> TX forbidden!
        assert!(!fc.can_tx(80, 1000));
        fc.limits.rf_inhibit = false;
        fc.state = FlightState::Nominal;
        // Still forbidden without a fresh valid PA temperature reading!
        assert!(!fc.can_tx(80, 1000));
        fc.sensors.record(1, 1, 1, 68, true, 1000); // PA over-temp 68 C > 60 C
        assert!(!fc.can_tx(80, 1500));
        fc.sensors.record(1, 2, 1, 35, true, 2000);
        fc.sensors.record(1, 3, 3, 180, true, 2100); // Sun lux
        fc.sensors.record(1, 4, 5, 12, true, 2200);  // IMU spin 12 deg/s
        fc.sensors.record(1, 5, 6, 48, true, 2300);  // Mag 48 uT
        fc.sensors.record(1, 6, 7, 3, true, 2400);   // 3 radiation counts
        assert_eq!(fc.sensors.sun_lux_d10, 180);
        assert_eq!(fc.sensors.spin_dps, 12);
        assert_eq!(fc.sensors.mag_ut, 48);
        assert_eq!(fc.sensors.rad_cnt, 3);
        fc.cam.on_frame(1, 0, 2, 142);
        fc.cam.on_frame(1, 1, 2, 144);
        assert_eq!(fc.cam.snaps_ok, 1);
        assert!(fc.can_tx(80, 2500));
        // Stale temp (>60 s old) fails closed!
        assert!(!fc.can_tx(80, 65_000));
        assert!(!fc.can_tx(15, 2500)); // battery < 20%
        assert!(fc.can_tx(255, 2500)); // external spacecraft bus OK
    }

    #[test]
    fn signed_exp_vm_replay_protection_and_auto_revert() {
        let mut vm = ExpVm::new();
        let body = [9u8, 1, 17, 1, 3];
        let full_sig = hmac_sha256(&body);
        assert!(verify_hmac_sha256(&body, &full_sig));
        let mut bad_sig = full_sig;
        bad_sig[0] ^= 0x80;
        assert!(!verify_hmac_sha256(&body, &bad_sig));
        let mac = auth_mac16(&body);
        assert!(!vm.verify_and_accept(1, &body, mac ^ 1));
        assert!(vm.verify_and_accept(1, &body, mac));
        assert!(!vm.verify_and_accept(1, &body, mac)); // replay rejected!
        vm.schedule(17, &[ExpOp::HfIrisSweep, ExpOp::LabModScope], 1000, 20_000);
        assert_eq!(vm.tick(1000), Some(ExpOp::HfIrisSweep));
        assert_eq!(vm.tick(2000), None); // paced 5 s apart
        assert_eq!(vm.tick(6500), Some(ExpOp::LabModScope));
        assert_eq!(vm.tick(12_000), None);
        assert_eq!(vm.completed, 1);
        assert_eq!(vm.active_id, 0);
    }

    #[test]
    fn ulaw_codec_and_cross_cal_auto_revert() {
        for &s in &[-16000i16, -2000, -120, 0, 120, 2000, 16000] {
            let enc = ulaw_encode(s);
            let dec = ulaw_decode(enc);
            assert!((s as i32 - dec as i32).abs() <= (s.abs() as i32 / 12 + 40));
        }
        let mut lab = OrbitalLabState::new();
        lab.apply_ram_cal(270, -120, 1000, 5000);
        assert_eq!(lab.cal_gain_q8, 270);
        lab.tick(6500);
        assert_eq!(lab.cal_gain_q8, 256); // auto-reverted to unity
        assert_eq!(lab.cal_freq_off_hz, 0);
    }
}
