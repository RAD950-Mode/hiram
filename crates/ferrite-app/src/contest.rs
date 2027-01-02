//! Standalone on-radio Contest Mode state, 3-row Caller Queue, streaming Callsign/Exchange
//! parser, Dupe/Multiplier tracker, and unified One-Thumb ESM across RTTY, CW, FT8, and SSB.

use crate::ft8::Ft8Activity;
use crate::App;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ContestKind {
    #[default]
    RttyRu = 0,
    Arrl10m = 1,
    CqWw = 2,
    CqWpx = 3,
    ArrlDx = 4,
    FieldDay = 5,
    NaVhf = 6,
}

pub const CONTEST_COUNT: usize = 7;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ContestMode {
    #[default]
    Rtty = 0,
    Ft8 = 1,
    Cw = 2,
    Ssb = 3,
}

impl ContestMode {
    pub const fn bit(self) -> u8 { 1 << (self as u8) }
    pub const fn label(self) -> &'static [u8] {
        match self { Self::Rtty => b"RTTY", Self::Ft8 => b"FT8", Self::Cw => b"CW", Self::Ssb => b"SSB" }
    }
    pub const fn mode_group(self) -> u8 {
        match self { Self::Rtty | Self::Ft8 => 0, Self::Cw => 1, Self::Ssb => 2 }
    }
    pub const fn from_u8(v: u8) -> Self {
        match v & 3 { 0 => Self::Rtty, 1 => Self::Ft8, 2 => Self::Cw, _ => Self::Ssb }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ExchKind {
    #[default]
    StateOrSerial = 0,
    CqZone = 1,
    Serial = 2,
    StateOrPwr = 3,
    FdClassSec = 4,
    Grid4 = 5,
}

pub struct ContestSpec {
    pub short: &'static [u8],
    pub name: &'static [u8],
    pub sub: &'static [u8],
    pub modes_mask: u8,
    pub default_mode: ContestMode,
    pub exch: ExchKind,
    pub bands_mask: u8,
    pub default_band: u8,
}

pub const CONTESTS: [ContestSpec; CONTEST_COUNT] = [
    ContestSpec { short: b"RTTY RU", name: b"ARRL RTTY RU",   sub: b"RTTY+FT8 15/10m", modes_mask: 0b0011, default_mode: ContestMode::Rtty, exch: ExchKind::StateOrSerial, bands_mask: 0b00011, default_band: 1 },
    ContestSpec { short: b"10M",     name: b"ARRL 10-Meter",  sub: b"CW+SSB 10m",      modes_mask: 0b1100, default_mode: ContestMode::Cw,   exch: ExchKind::StateOrSerial, bands_mask: 0b00010, default_band: 1 },
    ContestSpec { short: b"CQWW",    name: b"CQ WW DX",       sub: b"CW/SSB 15/10m",   modes_mask: 0b1100, default_mode: ContestMode::Cw,   exch: ExchKind::CqZone,        bands_mask: 0b00011, default_band: 0 },
    ContestSpec { short: b"WPX",     name: b"CQ WPX",         sub: b"CW/SSB/RY Ser",   modes_mask: 0b1101, default_mode: ContestMode::Cw,   exch: ExchKind::Serial,        bands_mask: 0b00011, default_band: 1 },
    ContestSpec { short: b"ARRLDX",  name: b"ARRL Int'l DX",  sub: b"CW/SSB 15/10m",   modes_mask: 0b1100, default_mode: ContestMode::Cw,   exch: ExchKind::StateOrPwr,    bands_mask: 0b00011, default_band: 0 },
    ContestSpec { short: b"FD",      name: b"ARRL Field Day", sub: b"CW/SSB/FT8/RY",   modes_mask: 0b1111, default_mode: ContestMode::Cw,   exch: ExchKind::FdClassSec,    bands_mask: 0b01111, default_band: 1 },
    ContestSpec { short: b"VHF",     name: b"NA VHF Contest", sub: b"FT8/CW/SSB 6/2m", modes_mask: 0b1110, default_mode: ContestMode::Ft8,  exch: ExchKind::Grid4,         bands_mask: 0b11100, default_band: 2 },
];

pub const FD_CLASSES: [&[u8]; 6] = [b"1B", b"1D", b"1E", b"2A", b"2B", b"3A"];
pub const CALLER_CAP: usize = 4;
pub const DUPE_CAP: usize = 64;

pub const FLAG_DUPE: u8 = 1 << 0;
pub const FLAG_NEW_MULT: u8 = 1 << 1;
pub const FLAG_TO_ME: u8 = 1 << 2;
pub const FLAG_FT8: u8 = 1 << 3;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct CallerSlot {
    pub call: [u8; 10],
    pub call_len: u8,
    pub exch: [u8; 8],
    pub exch_len: u8,
    pub hz: u16,
    pub snr: i8,
    pub flags: u8,
    pub ft8_row: u8,
}

impl CallerSlot {
    pub const EMPTY: Self = Self {
        call: [0; 10], call_len: 0, exch: [0; 8], exch_len: 0, hz: 0, snr: 0, flags: 0, ft8_row: 0,
    };
    pub fn call_bytes(&self) -> &[u8] { &self.call[..(self.call_len as usize).min(10)] }
    pub fn exch_bytes(&self) -> &[u8] { &self.exch[..(self.exch_len as usize).min(8)] }
    pub fn is_dupe(&self) -> bool { (self.flags & FLAG_DUPE) != 0 }
    pub fn is_new_mult(&self) -> bool { (self.flags & FLAG_NEW_MULT) != 0 }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EsmAction {
    Cq,
    SendExch,
    TuLog,
    CallSp,
    SpExchLog,
    Ft8Work,
    Ft8Cq,
    SsbLog,
}

/// All-zero-initializable Contest runtime state stored in `.bss` (`0 B` `.rodata` init template!).
pub struct ContestState {
    pub kind: ContestKind,
    pub mode: ContestMode,
    pub sp: bool,
    pub band: u8,       // 0=default(10m), stored directly 0..5 after init
    pub inited: bool,
    pub my_state: u8,   // 0..=64 state_province, 255=DX serial (0 when !inited -> 50 WY)
    pub cq_zone: u8,    // 1..=40 (0 -> 4)
    pub fd_class: u8,
    pub qso_count: u16,
    pub mult_count: u16,
    pub serial: u16,    // 0 -> 1
    pub callers: [CallerSlot; CALLER_CAP],
    pub caller_count: u8,
    pub sel: u8,
    pub target_call: [u8; 10],
    pub target_len: u8,
    pub target_hz: u16,
    pub rcvd_exch: [u8; 8],
    pub rcvd_len: u8,
    pub sp_called: bool,
    pub last_call: [u8; 10],
    pub last_len: u8,
    pub seen_aux_rx: u16,
    pub seen_cw_skim: u32,
    pub seen_cw_rx: u8,
    pub dupes: [u32; DUPE_CAP],
    pub dupe_n: u8,
    pub mult_bits: [u64; 2],
    pub fix_idx: u8,
}

impl ContestState {
    pub const fn new() -> Self {
        Self {
            kind: ContestKind::RttyRu,
            mode: ContestMode::Rtty,
            sp: false,
            band: 0,
            inited: false,
            my_state: 0,
            cq_zone: 0,
            fd_class: 0,
            qso_count: 0,
            mult_count: 0,
            serial: 0,
            callers: [CallerSlot::EMPTY; CALLER_CAP],
            caller_count: 0,
            sel: 0,
            target_call: [0; 10],
            target_len: 0,
            target_hz: 0,
            rcvd_exch: [0; 8],
            rcvd_len: 0,
            sp_called: false,
            last_call: [0; 10],
            last_len: 0,
            seen_aux_rx: 0,
            seen_cw_skim: 0,
            seen_cw_rx: 0,
            dupes: [0; DUPE_CAP],
            dupe_n: 0,
            mult_bits: [0; 2],
            fix_idx: 0,
        }
    }

    pub fn ensure_init(&mut self) {
        if !self.inited {
            self.inited = true;
            self.band = 1; // 10m
            self.my_state = 50; // WY
            self.cq_zone = 4;
            self.serial = 1;
            self.target_hz = 1174;
        }
    }

    pub const fn spec(&self) -> &'static ContestSpec { &CONTESTS[self.kind as usize] }
    pub const fn eff_serial(&self) -> u16 { if self.serial == 0 { 1 } else { self.serial } }
    pub const fn eff_zone(&self) -> u8 { if self.cq_zone == 0 { 4 } else { self.cq_zone } }
    pub const fn uses_rad950(&self) -> bool { matches!(self.mode, ContestMode::Rtty | ContestMode::Ft8) }
    pub const fn uses_rtcw(&self) -> bool { matches!(self.mode, ContestMode::Cw) }
    pub const fn uses_rtssb(&self) -> bool { matches!(self.mode, ContestMode::Ssb) }
    pub fn target_bytes(&self) -> &[u8] { &self.target_call[..(self.target_len as usize).min(10)] }
    pub fn rcvd_bytes(&self) -> &[u8] { &self.rcvd_exch[..(self.rcvd_len as usize).min(8)] }

    #[inline(never)]
    pub fn select_contest(&mut self, idx: u8) {
        self.ensure_init();
        const KINDS: [ContestKind; CONTEST_COUNT] = [
            ContestKind::RttyRu, ContestKind::Arrl10m, ContestKind::CqWw, ContestKind::CqWpx,
            ContestKind::ArrlDx, ContestKind::FieldDay, ContestKind::NaVhf,
        ];
        let k = KINDS[(idx as usize) % CONTEST_COUNT];
        if self.kind != k {
            self.kind = k;
            let sp = self.spec();
            if (sp.modes_mask & self.mode.bit()) == 0 { self.mode = sp.default_mode; }
            if (sp.bands_mask & (1 << self.band)) == 0 { self.band = sp.default_band; }
            self.clear_session();
        }
    }

    #[inline(never)]
    pub fn cycle_mode(&mut self, dir: i8) {
        self.ensure_init();
        let next = step_mask(self.mode as u8, dir, 4, self.spec().modes_mask);
        if next != self.mode as u8 {
            self.mode = ContestMode::from_u8(next);
            self.clear_target();
            self.caller_count = 0;
            self.sel = 0;
        }
    }

    #[inline(never)]
    pub fn step_band(&mut self, dir: i8) -> bool {
        self.ensure_init();
        let next = step_mask(self.band, dir, 5, self.spec().bands_mask);
        if next != self.band {
            self.band = next;
            self.clear_target();
            self.caller_count = 0;
            self.sel = 0;
            true
        } else {
            false
        }
    }

    pub fn clear_session(&mut self) {
        self.qso_count = 0;
        self.mult_count = 0;
        self.serial = 1;
        self.dupe_n = 0;
        self.mult_bits = [0; 2];
        self.caller_count = 0;
        self.sel = 0;
        self.last_len = 0;
        self.clear_target();
    }

    pub fn clear_target(&mut self) {
        self.target_len = 0;
        self.rcvd_len = 0;
        self.sp_called = false;
    }

    #[inline(never)]
    pub fn cycle_my_exch(&mut self) {
        self.ensure_init();
        match self.spec().exch {
            ExchKind::StateOrSerial | ExchKind::StateOrPwr => {
                self.my_state = if self.my_state == 255 { 0 } else if self.my_state >= 64 { 255 } else { self.my_state + 1 };
            }
            ExchKind::CqZone => self.cq_zone = if self.eff_zone() >= 40 { 1 } else { self.eff_zone() + 1 },
            ExchKind::FdClassSec => self.fd_class = (self.fd_class + 1) % (FD_CLASSES.len() as u8),
            ExchKind::Serial | ExchKind::Grid4 => {}
        }
    }

    #[inline(never)]
    pub fn format_my_exch(&self, grid4: [u8; 4], out: &mut [u8; 10]) -> usize {
        let mut n = 0usize;
        let st = if self.inited { self.my_state } else { 50 };
        match self.spec().exch {
            ExchKind::StateOrSerial => {
                if st == 255 { push_3d(self.eff_serial(), out, &mut n); }
                else { push_s(ferrite_core::uft8::state_province(st), out, &mut n); }
            }
            ExchKind::StateOrPwr => {
                push_s(if st == 255 { b"005" } else { ferrite_core::uft8::state_province(st) }, out, &mut n);
            }
            ExchKind::CqZone => {
                let z = self.eff_zone().clamp(1, 40);
                push_s(&[b'0' + z / 10, b'0' + z % 10], out, &mut n);
            }
            ExchKind::Serial => push_3d(self.eff_serial(), out, &mut n),
            ExchKind::FdClassSec => {
                push_s(FD_CLASSES[(self.fd_class as usize) % FD_CLASSES.len()], out, &mut n);
                push_s(b" ", out, &mut n);
                push_s(ferrite_core::uft8::state_province(st.min(64)), out, &mut n);
            }
            ExchKind::Grid4 => push_s(if grid4 == *b"----" { b"DN71" } else { &grid4 }, out, &mut n),
        }
        n
    }

    pub fn selected_caller(&self) -> Option<&CallerSlot> {
        let n = self.caller_count as usize;
        if n == 0 { None } else { Some(&self.callers[(self.sel as usize).min(n - 1)]) }
    }

    pub fn esm_action(&self) -> EsmAction {
        match self.mode {
            ContestMode::Ssb => EsmAction::SsbLog,
            ContestMode::Ft8 => {
                if self.caller_count > 0 && !self.selected_caller().is_some_and(|c| c.is_dupe()) {
                    EsmAction::Ft8Work
                } else {
                    EsmAction::Ft8Cq
                }
            }
            ContestMode::Rtty | ContestMode::Cw => {
                if !self.sp {
                    if self.target_len == 0 && self.caller_count == 0 { EsmAction::Cq }
                    else if self.target_len > 0 && self.rcvd_len > 0 { EsmAction::TuLog }
                    else { EsmAction::SendExch }
                } else if self.sp_called {
                    EsmAction::SpExchLog
                } else {
                    EsmAction::CallSp
                }
            }
        }
    }

    #[inline(never)]
    pub fn latch_selected(&mut self) {
        let Some(c) = self.selected_caller().copied() else { return };
        let same = self.target_len == c.call_len && self.target_call[..self.target_len as usize] == c.call[..c.call_len as usize];
        self.target_call = c.call;
        self.target_len = c.call_len;
        if c.hz > 0 { self.target_hz = c.hz; }
        if !same {
            self.rcvd_exch = c.exch;
            self.rcvd_len = c.exch_len;
            self.sp_called = false;
        } else if c.exch_len > 0 && self.rcvd_len == 0 {
            self.rcvd_exch = c.exch;
            self.rcvd_len = c.exch_len;
        }
    }

    pub fn dupe_hash(&self, call: &[u8]) -> u32 {
        fnv_slice(call, 0x811C_9DC5u32 ^ ((self.band as u32) << 8) ^ (self.mode.mode_group() as u32)).max(1)
    }

    pub fn is_dupe(&self, call: &[u8]) -> bool {
        let h = self.dupe_hash(call);
        self.dupes[..(self.dupe_n as usize).min(DUPE_CAP)].contains(&h)
    }

    #[inline(never)]
    pub fn mult_bit(&self, call: &[u8], exch: &[u8]) -> Option<u8> {
        match self.spec().exch {
            ExchKind::StateOrSerial | ExchKind::StateOrPwr => {
                if let Some(i) = ferrite_core::uft8::find_state_province(exch) { return Some(i); }
                (call.len() >= 2).then(|| 65 + (fnv_slice(&call[..call.len().min(3)], 0x811C_9DC5) % 63) as u8)
            }
            ExchKind::CqZone => parse_u16(exch).filter(|&z| (1..=40).contains(&z)).map(|z| (z - 1) as u8),
            ExchKind::Serial => {
                let mut end = 0usize;
                for (i, &b) in call.iter().enumerate() { if b.is_ascii_digit() { end = i + 1; } }
                (end >= 2).then(|| (fnv_slice(&call[..end], 0x811C_9DC5) & 127) as u8)
            }
            ExchKind::FdClassSec | ExchKind::Grid4 => {
                (exch.len() >= 2).then(|| (fnv_slice(exch, 0x811C_9DC5) & 127) as u8)
            }
        }
    }

    pub fn is_new_mult(&self, call: &[u8], exch: &[u8]) -> bool {
        self.mult_bit(call, exch).is_some_and(|bit| (self.mult_bits[(bit >> 6) as usize] & (1u64 << (bit & 63))) == 0)
    }

    #[inline(never)]
    pub fn log_current_qso(&mut self) -> bool {
        self.ensure_init();
        let cl = self.target_len as usize;
        let rl = self.rcvd_len as usize;
        if cl == 0 && self.mode != ContestMode::Ssb { return false; }
        let call = self.target_call;
        let exch = self.rcvd_exch;
        if cl > 0 {
            let pos = (self.dupe_n as usize) % DUPE_CAP;
            self.dupes[pos] = self.dupe_hash(&call[..cl]);
            if (self.dupe_n as usize) < DUPE_CAP { self.dupe_n += 1; }
            self.last_call = call;
            self.last_len = cl as u8;
        }
        let mut gained = false;
        if let Some(bit) = self.mult_bit(&call[..cl], &exch[..rl]) {
            let w = (bit >> 6) as usize;
            let m = 1u64 << (bit & 63);
            if (self.mult_bits[w] & m) == 0 {
                self.mult_bits[w] |= m;
                self.mult_count = self.mult_count.saturating_add(1);
                gained = true;
            }
        }
        self.qso_count = self.qso_count.saturating_add(1);
        self.serial = self.eff_serial().saturating_add(1);
        let n = self.caller_count as usize;
        for i in 0..n {
            if cl > 0 && self.callers[i].call_len as usize == cl && self.callers[i].call[..cl] == call[..cl] {
                self.callers[i].flags = (self.callers[i].flags | FLAG_DUPE) & !FLAG_NEW_MULT;
            }
        }
        self.clear_target();
        for i in 0..n {
            if !self.callers[i].is_dupe() { self.sel = i as u8; break; }
        }
        gained
    }

    #[inline(never)]
    pub fn upsert_caller(&mut self, call: &[u8], exch: &[u8], hz: u16, snr: i8, to_me: bool, ft8_row: Option<u8>) {
        let cl = call.len().min(10);
        if cl < 3 { return; }
        let mut cbuf = [0u8; 10];
        for i in 0..cl { cbuf[i] = call[i].to_ascii_uppercase(); }
        let el = exch.len().min(8);
        let mut ebuf = [0u8; 8];
        for i in 0..el { ebuf[i] = exch[i].to_ascii_uppercase(); }
        let dupe = self.is_dupe(&cbuf[..cl]);
        let flags = (if dupe { FLAG_DUPE } else { 0 })
            | (if !dupe && self.is_new_mult(&cbuf[..cl], &ebuf[..el]) { FLAG_NEW_MULT } else { 0 })
            | (if to_me { FLAG_TO_ME } else { 0 })
            | (if ft8_row.is_some() { FLAG_FT8 } else { 0 });
        if self.target_len as usize == cl && self.target_call[..cl] == cbuf[..cl] && el > 0 {
            self.rcvd_exch = ebuf;
            self.rcvd_len = el as u8;
        }
        let n = self.caller_count as usize;
        for i in 0..n {
            let cur_l = self.callers[i].call_len as usize;
            let same = cur_l == cl && self.callers[i].call[..cl] == cbuf[..cl];
            let ext = ft8_row.is_none() && cur_l >= 3 && cl > cur_l && cbuf[..cur_l] == self.callers[i].call[..cur_l];
            if same || ext {
                if ext {
                    if self.target_len as usize == cur_l && self.target_call[..cur_l] == self.callers[i].call[..cur_l] {
                        self.target_call = cbuf;
                        self.target_len = cl as u8;
                    }
                    self.callers[i].call = cbuf;
                    self.callers[i].call_len = cl as u8;
                }
                if el > 0 { self.callers[i].exch = ebuf; self.callers[i].exch_len = el as u8; }
                if hz > 0 { self.callers[i].hz = hz; }
                if snr != 0 { self.callers[i].snr = snr; }
                self.callers[i].flags = flags | (self.callers[i].flags & FLAG_TO_ME);
                if let Some(r) = ft8_row { self.callers[i].ft8_row = r; }
                return;
            }
        }
        let next_n = (n + 1).min(CALLER_CAP);
        for i in (1..next_n).rev() { self.callers[i] = self.callers[i - 1]; }
        self.callers[0] = CallerSlot {
            call: cbuf, call_len: cl as u8, exch: ebuf, exch_len: el as u8, hz, snr, flags, ft8_row: ft8_row.unwrap_or(0),
        };
        self.caller_count = next_n as u8;
        if self.target_len == 0 { self.sel = 0; }
    }

    #[inline(never)]
    pub fn ingest_text(&mut self, text: &[u8], hz: u16, my_call: &[u8]) {
        let mut last_call: &[u8] = &[];
        let mut saw_me = false;
        let mut saw_rst = false;
        let mut i = 0usize;
        while i < text.len() {
            while i < text.len() && !is_tok_char(text[i]) { i += 1; }
            let start = i;
            while i < text.len() && is_tok_char(text[i]) { i += 1; }
            let tok = &text[start..i];
            if tok.is_empty() { continue; }
            if !my_call.is_empty() && tok.len() >= 3 && tok.len() <= my_call.len() && my_call[..tok.len()].eq_ignore_ascii_case(tok) {
                saw_me = true;
                continue;
            }
            if matches!(tok.len(), 2 | 3) && tok[0] == b'5' && (tok[1] == b'9' || tok[1].eq_ignore_ascii_case(&b'N')) {
                saw_rst = true;
                continue;
            }
            if is_probable_call(tok) {
                last_call = tok;
                self.upsert_caller(tok, &[], hz, 0, saw_me, None);
            } else if is_exch_token(tok, self.spec().exch) {
                if self.target_len > 0 && (saw_me || saw_rst || last_call.is_empty()) {
                    let (tc, tl) = (self.target_call, self.target_len as usize);
                    self.upsert_caller(&tc[..tl], tok, hz, 0, true, None);
                } else if !last_call.is_empty() {
                    self.upsert_caller(last_call, tok, hz, 0, saw_me, None);
                }
            }
        }
    }

    #[inline(never)]
    pub fn step_fix_exch(&mut self, dir: i8) {
        let mut buf = [0u8; 8];
        let mut n = 0usize;
        match self.spec().exch {
            ExchKind::CqZone => {
                self.fix_idx = wrap_step(self.fix_idx.saturating_sub(1), dir, 40) + 1;
                push_s(&[b'0' + self.fix_idx / 10, b'0' + self.fix_idx % 10], &mut buf, &mut n);
            }
            ExchKind::Serial => {
                let v = parse_u16(self.rcvd_bytes()).unwrap_or(1);
                push_3d(if dir < 0 { v.saturating_sub(1).max(1) } else { v.saturating_add(1).min(999) }, &mut buf, &mut n);
            }
            ExchKind::Grid4 => {
                self.fix_idx = wrap_step(self.fix_idx, dir, 4);
                push_s([b"DN71", b"EM12", b"FN20", b"CM87"][self.fix_idx as usize], &mut buf, &mut n);
            }
            _ => {
                self.fix_idx = wrap_step(self.fix_idx, dir, 65);
                push_s(ferrite_core::uft8::state_province(self.fix_idx), &mut buf, &mut n);
            }
        }
        self.rcvd_exch = buf;
        self.rcvd_len = n as u8;
    }

    #[inline(never)]
    pub fn format_macro(&self, id: u8, my_call: &[u8], grid4: [u8; 4], out: &mut [u8; 48]) -> usize {
        let mc = if my_call.is_empty() { b"DE" as &[u8] } else { my_call };
        let tc = self.target_bytes();
        let mut ex = [0u8; 10];
        let ex_n = self.format_my_exch(grid4, &mut ex);
        let cw = self.mode == ContestMode::Cw;
        let mut n = 0usize;
        let mut add = |parts: &[&[u8]]| {
            for &p in parts { push_s(p, out, &mut n); }
        };
        match id {
            1 => add(&[if self.kind == ContestKind::RttyRu { b"CQ RU " } else { b"CQ TEST " }, mc, b" ", mc, b" K"]),
            2 => {
                if !tc.is_empty() && !self.sp { add(&[tc, b" "]); }
                else if self.sp { add(&[b"TU "]); }
                if !matches!(self.spec().exch, ExchKind::FdClassSec | ExchKind::Grid4) { add(&[if cw { b"5NN " } else { b"599 " }]); }
                add(&[&ex[..ex_n], b" ", &ex[..ex_n]]);
                if !cw { add(&[b" DE ", mc]); } else { add(&[b" K"]); }
            }
            3 => {
                if !tc.is_empty() { add(&[tc, b" "]); }
                add(&[b"TU ", mc, if self.sp { b"" } else { b" CQ" }]);
            }
            4 => add(&[b"DE ", mc, b" ", mc, b" K"]),
            _ => add(&[if cw { b"AGN?" } else { b"AGN? AGN?" }]),
        }
        n
    }
}

#[inline(never)]
pub(crate) fn wrap_step(cur: u8, dir: i8, n: u8) -> u8 {
    if n == 0 { 0 } else if dir < 0 { if cur == 0 { n - 1 } else { cur - 1 } } else { (cur + 1) % n }
}

#[inline(never)]
fn step_mask(mut cur: u8, dir: i8, n: u8, mask: u8) -> u8 {
    for _ in 0..n {
        cur = wrap_step(cur, dir, n);
        if (mask & (1 << cur)) != 0 { return cur; }
    }
    cur
}

fn is_tok_char(b: u8) -> bool { b.is_ascii_alphanumeric() || b == b'/' }

#[inline(never)]
fn is_probable_call(tok: &[u8]) -> bool {
    let n = tok.len();
    if !(3..=10).contains(&n) { return false; }
    let (mut d, mut l) = (0u8, 0u8);
    for &b in tok { if b.is_ascii_digit() { d += 1; } else if b.is_ascii_alphabetic() { l += 1; } }
    if d == 0 || l < 2 || tok.eq_ignore_ascii_case(b"5NN") { return false; }
    if n == 4 && tok[0].is_ascii_alphabetic() && tok[1].is_ascii_alphabetic() && tok[2].is_ascii_digit() && tok[3].is_ascii_digit() { return false; }
    if n <= 3 && tok[0].is_ascii_digit() && tok[n - 1].is_ascii_alphabetic() && d + 1 == n as u8 { return false; }
    tok[0].is_ascii_alphabetic() || (tok[0].is_ascii_digit() && tok[1].is_ascii_alphabetic())
}

#[inline(never)]
fn is_exch_token(tok: &[u8], kind: ExchKind) -> bool {
    const SKIP: [&[u8]; 10] = [b"599", b"5NN", b"59", b"CQ", b"DE", b"TU", b"RU", b"BK", b"QRZ", b"TEST"];
    if SKIP.iter().any(|&w| tok.eq_ignore_ascii_case(w)) { return false; }
    let num = parse_u16(tok);
    match kind {
        ExchKind::StateOrSerial | ExchKind::StateOrPwr => {
            ferrite_core::uft8::find_state_province(tok).is_some() || tok.eq_ignore_ascii_case(b"KW") || (tok.len() >= 2 && num.is_some_and(|v| v > 0))
        }
        ExchKind::CqZone => num.is_some_and(|v| (1..=40).contains(&v)),
        ExchKind::Serial => tok.len() >= 2 && num.is_some_and(|v| v > 0),
        ExchKind::FdClassSec => {
            ferrite_core::uft8::find_arrl_section(tok).is_some() || ferrite_core::uft8::find_state_province(tok).is_some()
        }
        ExchKind::Grid4 => tok.len() == 4 && tok[0].is_ascii_alphabetic() && tok[1].is_ascii_alphabetic() && tok[2].is_ascii_digit() && tok[3].is_ascii_digit(),
    }
}

fn parse_u16(s: &[u8]) -> Option<u16> {
    if s.is_empty() || s.len() > 4 { return None; }
    let mut v = 0u16;
    for &b in s {
        if !b.is_ascii_digit() { return None; }
        v = v * 10 + (b - b'0') as u16;
    }
    Some(v)
}

fn fnv_slice(s: &[u8], mut h: u32) -> u32 {
    for &b in s {
        h ^= b.to_ascii_uppercase() as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn push_s(src: &[u8], out: &mut [u8], n: &mut usize) {
    for &b in src {
        if *n < out.len() { out[*n] = b; *n += 1; }
    }
}

fn push_3d(v: u16, out: &mut [u8], n: &mut usize) {
    let v = v.min(999);
    push_s(&[b'0' + (v / 100) as u8, b'0' + ((v / 10) % 10) as u8, b'0' + (v % 10) as u8], out, n);
}

impl App {
    #[inline(never)]
    pub(crate) fn contest_id_grid(&self) -> ([u8; 10], usize, [u8; 4]) {
        let mut mc = [0u8; 10];
        let mut ml = 0usize;
        let mut g4 = *b"DN71";
        if let Some(h) = self.rad950_host() {
            let b = h.profile.base_call_bytes();
            ml = b.len().min(10);
            mc[..ml].copy_from_slice(&b[..ml]);
            g4 = h.profile.effective_grid(h.gps_grid).0;
        }
        (mc, ml, g4)
    }

    #[inline(never)]
    pub(crate) fn contest_apply_radio(&mut self) {
        self.contest.ensure_init();
        if self.set.callsign.0[0] != 0 {
            let call = self.set.callsign.0;
            let end = call.iter().position(|&b| b == 0).unwrap_or(call.len());
            if let Some(h) = self.rad950_host_mut() {
                h.profile.set_base_call(&call[..end]);
            }
        }
        let bi = (self.contest.band as usize).min(4);
        let (kind, my_st, mode) = (self.contest.kind, self.contest.my_state, self.contest.mode);
        match mode {
            ContestMode::Rtty | ContestMode::Ft8 => {
                let is_ft8 = mode == ContestMode::Ft8;
                if let Some(h) = self.rad950_host_mut() {
                    h.ft8.stop(); h.wspr.stop(); h.stop_scatter_tx();
                    h.ft8.js8_mode = false; h.wspr_mode = false; h.scatter_mode = false; h.doppler_active = false;
                    h.ft8_mode = is_ft8;
                    h.aux_rx_mode = !is_ft8;
                    if is_ft8 {
                        h.ft8.activity = match kind {
                            ContestKind::RttyRu => Ft8Activity::RttyRu,
                            ContestKind::FieldDay => Ft8Activity::FieldDay,
                            ContestKind::NaVhf => Ft8Activity::NaVhf,
                            _ => Ft8Activity::Normal,
                        };
                        h.ft8.ru_state = my_st;
                        h.ft8.dial_idx = [2, 0, 10, 11, 12][bi];
                        h.ft8.row_count = 0; h.ft8.last_slot = u32::MAX; h.ft8.finish_sent_slot = u32::MAX;
                        use crate::rad950::Rad950Store;
                        self.contest.seen_aux_rx = h.store.count();
                    } else {
                        h.aux_mode = 3; h.aux_band = [1, 3, 4, 5, 6][bi]; h.aux_custom_hz = 0;
                        h.clear_aux_rx();
                        self.contest.seen_aux_rx = h.aux_rx_count;
                    }
                }
                self.rad950_retune();
            }
            ContestMode::Cw => {
                self.rtcw.vfo.set_band([7, 9, 10, 11, 12][bi]);
                self.rtcw.bw_idx = 3; // 2.2 kHz wide filter so the 52-bin CW Skimmer captures off-pitch callers
                self.rtcw.skim_on = true;
                self.rtcw.clear_skim();
                self.rtcw.rx_len = 0;
                self.contest.seen_cw_skim = self.rtcw.skim_seq;
                self.contest.seen_cw_rx = 0;
                self.rtcw_retune();
            }
            ContestMode::Ssb => {
                self.rtssb.set_band([6, 8, 9, 10, 11][bi]);
                self.rtssb_retune();
            }
        }
    }

    #[inline(never)]
    pub(crate) fn contest_sync_rx(&mut self) {
        let (mc, ml, _) = self.contest_id_grid();
        match self.contest.mode {
            ContestMode::Rtty => {
                if let Some(h) = self.rad950_host() {
                    if h.aux_rx_count != self.contest.seen_aux_rx {
                        let (cnt, txt, len, hz) = (h.aux_rx_count, h.aux_rx_text, (h.aux_rx_len as usize).min(48), 800 + (h.aux_rtty_pair.min(38) as u16) * 34);
                        self.contest.seen_aux_rx = cnt;
                        self.contest.ingest_text(&txt[..len], hz, &mc[..ml]);
                    }
                }
            }
            ContestMode::Cw => {
                if self.rtcw.skim_seq != self.contest.seen_cw_skim || self.rtcw.rx_len != self.contest.seen_cw_rx {
                    self.contest.seen_cw_skim = self.rtcw.skim_seq;
                    self.contest.seen_cw_rx = self.rtcw.rx_len;
                    let (skims, rx_txt, rx_len, pitch) = (self.rtcw.skim, self.rtcw.rx_buf, self.rtcw.rx_len as usize, self.rtcw.pitch_hz);
                    for s in &skims { if s.len > 0 { self.contest.ingest_text(s.text(), s.freq_hz, &mc[..ml]); } }
                    if rx_len > 0 { self.contest.ingest_text(&rx_txt[..rx_len], pitch, &mc[..ml]); }
                }
            }
            ContestMode::Ft8 => {
                use crate::rad950::Rad950Store;
                if let Some(h) = self.rad950d.as_deref() {
                    let log_cnt = h.store.count();
                    let act = !matches!(h.ft8.stage, crate::ft8::Ft8Stage::Idle | crate::ft8::Ft8Stage::Cq);
                    let peer_l = (h.ft8.peer_len as usize).min(10);
                    let pex_l = (h.ft8.peer_exch_len as usize).min(8);
                    if (act || log_cnt > self.contest.seen_aux_rx) && peer_l > 0 {
                        self.contest.target_call[..peer_l].copy_from_slice(&h.ft8.peer[..peer_l]);
                        self.contest.target_len = peer_l as u8;
                        if pex_l > 0 {
                            self.contest.rcvd_exch[..pex_l].copy_from_slice(&h.ft8.peer_exch[..pex_l]);
                            self.contest.rcvd_len = pex_l as u8;
                        }
                    }
                    if log_cnt > self.contest.seen_aux_rx {
                        self.contest.seen_aux_rx = log_cnt;
                        let _ = self.contest.log_current_qso();
                    }
                    let take = (h.ft8.row_count as usize).min(4);
                    self.contest.caller_count = 0;
                    for i in (0..take).rev() {
                        let r = &h.ft8.rows[i];
                        if r.peer_len > 0 {
                            let ex: &[u8] = if r.peer_grid != *b"----" { &r.peer_grid } else { &[] };
                            self.contest.upsert_caller(r.peer_bytes(), ex, r.audio_hz, r.snr_db, r.to_me, Some(i as u8));
                        }
                    }
                }
            }
            ContestMode::Ssb => {}
        }
    }

    #[inline(never)]
    pub(crate) fn contest_send_macro(&mut self, id: u8) {
        let (mc, ml, g4) = self.contest_id_grid();
        let mut msg = [0u8; 48];
        let mlen = self.contest.format_macro(id, &mc[..ml], g4, &mut msg);
        if mlen == 0 { return; }
        match self.contest.mode {
            ContestMode::Rtty => {
                let thz = self.contest.target_hz;
                if let Some(h) = self.rad950_host_mut() {
                    if (800..=2100).contains(&thz) { h.aux_rtty_pair = ((thz - 800) / 34).min(38) as u8; }
                    let pwr = h.aux_pwr % 4;
                    let freq_hz = h.aux_freq_hz().saturating_add(800 + (h.aux_rtty_pair.min(38) as u32) * 34);
                    h.aux_tx_req = Some(crate::link::AuxDigReq {
                        freq_hz, mode: 3, power_flea: if pwr == 0 { 0x80 } else { (pwr - 1).min(2) },
                        m0: 5, param: 0, text_len: mlen as u8, text: msg,
                    });
                    h.aux_tx_active = true;
                }
            }
            ContestMode::Cw => self.rtcw.keyer.send_text(&msg[..mlen]),
            ContestMode::Ft8 if id == 1 => { if let Some(h) = self.rad950_host_mut() { h.ft8.start_cq(h.utc_sec / 15); } }
            _ => {}
        }
    }

    #[inline(never)]
    pub(crate) fn contest_step_esm(&mut self) {
        let log_toast = |app: &mut App, m: bool| {
            let (lc, ll) = (app.contest.last_call, (app.contest.last_len as usize).min(10));
            app.show_toast(if m { b"QSO +MULT!" } else { b"QSO Logged" }, &lc[..ll], false);
        };
        match self.contest.esm_action() {
            EsmAction::Cq => { self.contest.clear_target(); self.contest_send_macro(1); }
            EsmAction::SendExch => { if self.contest.target_len == 0 { self.contest.latch_selected(); } self.contest_send_macro(2); }
            EsmAction::TuLog => { self.contest_send_macro(3); let m = self.contest.log_current_qso(); log_toast(self, m); }
            EsmAction::CallSp => { self.contest.latch_selected(); self.contest.sp_called = true; self.contest_send_macro(4); }
            EsmAction::SpExchLog => { self.contest_send_macro(2); let m = self.contest.log_current_qso(); log_toast(self, m); }
            EsmAction::Ft8Work => {
                if let Some(c) = self.contest.selected_caller().copied() {
                    if let Some(h) = self.rad950_host_mut() { let _ = h.ft8.answer_row(c.ft8_row as usize); }
                }
            }
            EsmAction::Ft8Cq => { if let Some(h) = self.rad950_host_mut() { h.ft8.start_cq(h.utc_sec / 15); } }
            EsmAction::SsbLog => { let m = self.contest.log_current_qso(); log_toast(self, m); }
        }
    }

    #[inline(never)]
    pub(crate) fn contest_select_caller(&mut self, dir: i8) {
        let n = self.contest.caller_count;
        if n == 0 { return; }
        self.contest.sel = wrap_step(self.contest.sel, dir, n);
        self.contest.latch_selected();
        let thz = self.contest.target_hz;
        match self.contest.mode {
            ContestMode::Rtty if (800..=2100).contains(&thz) => {
                if let Some(h) = self.rad950_host_mut() { h.aux_rtty_pair = ((thz - 800) / 34).min(38) as u8; }
            }
            ContestMode::Cw if self.contest.sp && thz >= 200 => {
                let d10 = (thz as i32 - self.rtcw.pitch_hz as i32) / 10;
                if d10.abs() > 2 {
                    let b = self.rtcw.vfo.band();
                    let old = self.rtcw.vfo.tx_freq10;
                    let next = old.saturating_add_signed(d10).clamp(b.min_freq10, b.max_freq10);
                    let applied = (next as i32 - old as i32) * 10;
                    if applied != 0 {
                        self.rtcw.vfo.tx_freq10 = next;
                        self.rtcw.shift_skim(applied);
                        self.contest.target_hz = self.rtcw.pitch_hz;
                        self.rtcw_retune();
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtty_parser_extracts_call_exch_dupe_and_mult() {
        let mut c = ContestState::new();
        c.select_contest(0);
        c.ingest_text(b"DE W1AW 599 CT CT BK", 1174, b"NQ6N");
        assert_eq!(c.caller_count, 1);
        assert_eq!(c.callers[0].call_bytes(), b"W1AW");
        assert_eq!(c.callers[0].exch_bytes(), b"CT");
        assert!(c.callers[0].is_new_mult());
        c.latch_selected();
        assert_eq!(c.esm_action(), EsmAction::TuLog);
        assert!(c.log_current_qso());
        assert_eq!(c.qso_count, 1);
        assert_eq!(c.mult_count, 1);
        assert_eq!(c.serial, 2);
        assert!(c.is_dupe(b"W1AW"));
    }

    #[test]
    fn cqww_sp_two_step_esm_and_zone_mult() {
        let mut c = ContestState::new();
        c.select_contest(2);
        c.sp = true;
        c.ingest_text(b"CQ TEST JA1YVT 5NN 25", 950, b"NQ6N");
        assert_eq!(c.callers[0].call_bytes(), b"JA1YVT");
        assert_eq!(c.callers[0].exch_bytes(), b"25");
        assert_eq!(c.esm_action(), EsmAction::CallSp);
        c.latch_selected();
        c.sp_called = true;
        assert_eq!(c.esm_action(), EsmAction::SpExchLog);
        assert!(c.log_current_qso());
        assert_eq!(c.mult_count, 1);
        assert!(c.is_dupe(b"JA1YVT"));
    }

    #[test]
    fn rtty_macros_expand_cleanly() {
        let mut c = ContestState::new();
        c.select_contest(0);
        let mut buf = [0u8; 48];
        let n1 = c.format_macro(1, b"NQ6N", *b"DN71", &mut buf);
        assert_eq!(&buf[..n1], b"CQ RU NQ6N NQ6N K");
        c.target_call[..4].copy_from_slice(b"W1AW");
        c.target_len = 4;
        let n3 = c.format_macro(3, b"NQ6N", *b"DN71", &mut buf);
        assert_eq!(&buf[..n3], b"W1AW TU NQ6N CQ");
    }
}
