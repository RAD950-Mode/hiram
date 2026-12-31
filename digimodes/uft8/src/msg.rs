//! Clean-room FT8 77-bit message packing & unpacking per the public-domain QEX Jul/Aug 2020
//! FT4/FT8 protocol specification (Franke, Somerville & Taylor):
//! - `i3 = 0, n3 = 0`: Free text (13 chars)
//! - `i3 = 0, n3 = 1`: DXpedition (`<call1> RR73; <call2> <fox_h10> <r5>`)
//! - `i3 = 0, n3 = 3/4`: ARRL Field Day (`<to> <de> [R] <1..32><A..F> <ARRL/RAC sec>`)
//! - `i3 = 1, 2`: Standard QSO & EU VHF `/P` (including 22-bit hashed callsigns `<...>`)
//! - `i3 = 3`: ARRL RTTY Roundup (`[TU;] <to> <de> [R] <529..599> <state/prov|serial>`)
//! - `i3 = 4`: Nonstandard / compound callsign (`CQ <c58>`, `<h12> <c58> [RRR|RR73|73]`)
//! - `i3 = 5`: EU VHF 6-char grid & serial (`<h12> <h22> [R] <52..59><0000..2047> <grid6>`)

const NTOKENS: u32 = 2_063_592;
const MAX22: u32 = 4_194_304;
const MAXGRID4: u16 = 32_400;
const HASH_PRIME: u64 = 47_055_833_459;

/// Base-38 alphabet used for callsign hashing (`h10`/`h12`/`h22`) and `c58` nonstandard callsigns.
const CALL_ALPHA38: &[u8; 38] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ/";
const FREE_CHARS: &[u8; 42] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ+-./?";

/// Public-domain QEX Jul/Aug 2020 `arrl_rac_sections.txt` (84 entries, 3 bytes each; `S7` is 1-based `1..=84`).
pub const ARRL_RAC_SECTION_COUNT: usize = 84;
pub const ARRL_RAC_SECTIONS: &[u8; ARRL_RAC_SECTION_COUNT * 3] = concat!(
    "AB AK AL AR AZ BC CO CT DE EB ",
    "EMAENYEPAEWAGA GTAIA ID IL IN ",
    "KS KY LA LAXMARMB MDCME MI MN ",
    "MO MS MT NC ND NE NFLNH NL NLI",
    "NM NNJNNYNT NTXNV OH OK ONEONN",
    "ONSOR ORGPACPR QC RI SB SC SCV",
    "SD SDGSF SFLSJVSK SNJSTXSV TN ",
    "UT VA VI VT WCFWI WMAWNYWPAWTX",
    "WV WWAWY DX ",
)
.as_bytes()
.first_chunk::<{ ARRL_RAC_SECTION_COUNT * 3 }>()
.unwrap();

/// Public-domain QEX Jul/Aug 2020 `states_provinces.txt` (65 entries, 3 bytes each; `s13 = 8001..=8065`).
pub const STATE_PROVINCE_COUNT: usize = 65;
pub const STATES_PROVINCES: &[u8; STATE_PROVINCE_COUNT * 3] = concat!(
    "AL AK AZ AR CA CO CT DE FL GA ",
    "HI ID IL IN IA KS KY LA ME MD ",
    "MA MI MN MS MO MT NE NV NH NJ ",
    "NM NY NC ND OH OK OR PA RI SC ",
    "SD TN TX UT VT VA WA WV WI WY ",
    "NB NS QC ON MB SK AB BC NWTNF ",
    "LB NU YT PEIDC ",
)
.as_bytes()
.first_chunk::<{ STATE_PROVINCE_COUNT * 3 }>()
.unwrap();

#[inline(never)]
fn table_entry(tbl: &'static [u8], idx: u8, count: usize) -> &'static [u8] {
    let i = (idx as usize).min(count - 1);
    let mut s = &tbl[i * 3..i * 3 + 3];
    while let Some((&b' ', rest)) = s.split_last() {
        s = rest;
    }
    s
}

/// Return trimmed ARRL/RAC section bytes for 0-based index `0..84`.
pub fn arrl_section(idx: u8) -> &'static [u8] {
    table_entry(ARRL_RAC_SECTIONS, idx, ARRL_RAC_SECTION_COUNT)
}

/// Look up 0-based index (`0..84`) of an ARRL/RAC section abbreviation (case-insensitive).
pub fn find_arrl_section(sec: &[u8]) -> Option<u8> {
    (0..ARRL_RAC_SECTION_COUNT as u8).find(|&i| arrl_section(i).eq_ignore_ascii_case(sec))
}

/// Return trimmed US State / Canadian Province bytes for 0-based index `0..65`.
pub fn state_province(idx: u8) -> &'static [u8] {
    table_entry(STATES_PROVINCES, idx, STATE_PROVINCE_COUNT)
}

/// Look up 0-based index (`0..65`) of a US State / Canadian Province abbreviation (case-insensitive).
pub fn find_state_province(st: &[u8]) -> Option<u8> {
    (0..STATE_PROVINCE_COUNT as u8).find(|&i| state_province(i).eq_ignore_ascii_case(st))
}

/// Strip optional `<...>` brackets and surrounding spaces from a callsign token.
pub fn strip_call_brackets(raw: &[u8]) -> &[u8] {
    let mut s = raw;
    while let Some((&b, rest)) = s.split_first() {
        if b == b' ' || b == b'<' { s = rest; } else { break; }
    }
    while let Some((&b, rest)) = s.split_last() {
        if b == b' ' || b == b'>' { s = rest; } else { break; }
    }
    s
}

#[inline(never)]
fn find_byte(hay: &[u8], needle: u8) -> Option<usize> {
    hay.iter().position(|&x| x == needle)
}

/// Compute FT8 callsign hashes `(h10, h12, h22)` per the QEX Jul/Aug 2020 `hashcodes` specification.
pub fn callsign_hashes(raw: &[u8]) -> (u16, u16, u32) {
    let clean = strip_call_brackets(raw);
    let mut n: u64 = 0;
    for i in 0..11 {
        let c = clean.get(i).copied().unwrap_or(b' ').to_ascii_uppercase();
        let idx = find_byte(CALL_ALPHA38, c).unwrap_or(0) as u64;
        n = n * 38 + idx;
    }
    let prod = n.wrapping_mul(HASH_PRIME);
    let h10 = ((prod >> 54) & 0x3FF) as u16;
    let h12 = ((prod >> 52) & 0xFFF) as u16;
    let h22 = ((prod >> 42) & 0x3F_FFFF) as u32;
    (h10, h12, h22)
}

#[inline(never)]
fn is_special_tok(clean: &[u8]) -> bool {
    clean.eq_ignore_ascii_case(b"DE")
        || clean.eq_ignore_ascii_case(b"QRZ")
        || clean.eq_ignore_ascii_case(b"CQ")
        || (clean.len() >= 3 && clean[..3].eq_ignore_ascii_case(b"CQ "))
}

/// True if `raw` is a valid standard 28-bit amateur callsign (with optional `/R` or `/P`),
/// NOT a special token (`CQ`/`DE`/`QRZ`) and NOT a compound/nonstandard callsign.
pub fn is_standard_call(raw: &[u8]) -> bool {
    let clean = strip_call_brackets(raw);
    if clean.is_empty() || is_special_tok(clean) {
        return false;
    }
    pack28(clean).is_some_and(|(n28, _)| n28 >= NTOKENS + MAX22)
}

/// Compact, zero-heap ring cache mapping FT8 `h10`/`h12`/`h22` callsign hashes back to callsigns.
pub const HASH_CACHE_CAP: usize = 32;

#[derive(Clone, Copy)]
pub struct CallHashTable {
    calls: [[u8; 11]; HASH_CACHE_CAP],
    lens: [u8; HASH_CACHE_CAP],
    h22: [u32; HASH_CACHE_CAP],
    head: u8,
    count: u8,
}

impl CallHashTable {
    pub const fn new() -> Self {
        Self {
            calls: [[0; 11]; HASH_CACHE_CAP],
            lens: [0; HASH_CACHE_CAP],
            h22: [0; HASH_CACHE_CAP],
            head: 0,
            count: 0,
        }
    }

    pub fn insert(&mut self, raw: &[u8]) {
        let clean = strip_call_brackets(raw);
        if clean.len() < 3 || clean.len() > 11 || clean == b"..." || is_special_tok(clean) {
            return;
        }
        let mut up = [0u8; 11];
        for (i, &b) in clean.iter().enumerate() {
            let c = b.to_ascii_uppercase();
            if !CALL_ALPHA38.contains(&c) || c == b' ' {
                return;
            }
            up[i] = c;
        }
        let len = clean.len() as u8;
        let (_, _, h22) = callsign_hashes(&up[..len as usize]);
        // Update in-place if already cached
        for i in 0..self.count as usize {
            if self.lens[i] == len && self.calls[i][..len as usize] == up[..len as usize] {
                return;
            }
        }
        let slot = self.head as usize;
        self.calls[slot] = up;
        self.lens[slot] = len;
        self.h22[slot] = h22;
        self.head = ((slot + 1) % HASH_CACHE_CAP) as u8;
        if (self.count as usize) < HASH_CACHE_CAP {
            self.count += 1;
        }
    }

    #[inline(never)]
    pub fn lookup_hash<'a>(&'a self, shift: u8, target: u32, my_call: &'a [u8]) -> Option<&'a [u8]> {
        let mc = strip_call_brackets(my_call);
        if !mc.is_empty() && (callsign_hashes(mc).2 >> shift) == target {
            return Some(mc);
        }
        for k in 0..self.count as usize {
            let i = (self.head as usize + HASH_CACHE_CAP - 1 - k) % HASH_CACHE_CAP;
            if self.lens[i] > 0 && (self.h22[i] >> shift) == target {
                return Some(&self.calls[i][..self.lens[i] as usize]);
            }
        }
        None
    }

    pub fn lookup_h22<'a>(&'a self, target: u32, my_call: &'a [u8]) -> Option<&'a [u8]> {
        self.lookup_hash(0, target, my_call)
    }

    pub fn lookup_h12<'a>(&'a self, target: u16, my_call: &'a [u8]) -> Option<&'a [u8]> {
        self.lookup_hash(10, target as u32, my_call)
    }

    pub fn lookup_h10<'a>(&'a self, target: u16, my_call: &'a [u8]) -> Option<&'a [u8]> {
        self.lookup_hash(12, target as u32, my_call)
    }
}

/// Read `count` (1..=32) MSB-first bits starting at `start` from a 10-byte 77-bit FT8 payload.
#[inline(never)]
fn get_bits32(p: &[u8; 10], start: usize, count: usize) -> u32 {
    let mut v = 0u32;
    for i in 0..count {
        let b = start + i;
        v = (v << 1) | (((p[b >> 3] >> (7 - (b & 7))) & 1) as u32);
    }
    v
}

/// Write `count` (1..=32) MSB-first bits starting at `start` into a 10-byte 77-bit FT8 payload.
#[inline(never)]
fn set_bits32(p: &mut [u8; 10], start: usize, count: usize, val: u32) {
    for i in 0..count {
        let b = start + i;
        if ((val >> (count - 1 - i)) & 1) != 0 {
            p[b >> 3] |= 1 << (7 - (b & 7));
        }
    }
}

/// Read `count` (1..=64) MSB-first bits (used only for 58-bit nonstandard callsign `c58`).
#[inline(never)]
fn get_bits64(p: &[u8; 10], start: usize, count: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..count {
        let b = start + i;
        v = (v << 1) | (((p[b >> 3] >> (7 - (b & 7))) & 1) as u64);
    }
    v
}

/// Write `count` (1..=64) MSB-first bits (used only for 58-bit nonstandard callsign `c58`).
#[inline(never)]
fn set_bits64(p: &mut [u8; 10], start: usize, count: usize, val: u64) {
    for i in 0..count {
        let b = start + i;
        if ((val >> (count - 1 - i)) & 1) != 0 {
            p[b >> 3] |= 1 << (7 - (b & 7));
        }
    }
}

/// Unpacked FT8 message representation (fixed-size, zero heap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ft8Msg {
    /// Standard QSO (`i3 = 1/2`), Nonstandard/Compound (`i3 = 4`), ARRL Field Day (`0.3/0.4`),
    /// ARRL RTTY Roundup (`i3 = 3`), or EU VHF (`i3 = 5`).
    Standard {
        to: [u8; 13],
        to_len: u8,
        de: [u8; 13],
        de_len: u8,
        extra: [u8; 15],
        extra_len: u8,
        is_cq: bool,
        snr_report: Option<i8>,
        is_roger: bool,
        is_contest: bool,
        is_tu: bool,
    },
    /// DXpedition dual-QSO Fox message (`i3 = 0, n3 = 1`): `<rr73_call> RR73; <rpt_call> <fox> <snr>`.
    Dxpedition {
        rr73_call: [u8; 13],
        rr73_len: u8,
        rpt_call: [u8; 13],
        rpt_len: u8,
        fox: [u8; 13],
        fox_len: u8,
        snr_db: i8,
    },
    /// 13-character free text (`i3 = 0, n3 = 0`).
    FreeText { text: [u8; 13], len: u8 },
    /// Unsupported / telemetry message (formatted as raw `i3` summary).
    Other { i3: u8 },
}

#[inline(never)]
fn push_slice(out: &mut [u8], n: &mut usize, s: &[u8]) {
    let take = s.len().min(out.len().saturating_sub(*n));
    out[*n..*n + take].copy_from_slice(&s[..take]);
    *n += take;
}

#[inline(never)]
fn push_signed2(out: &mut [u8], n: &mut usize, val: i8) {
    let sign = if val < 0 { b'-' } else { b'+' };
    let mag = val.unsigned_abs();
    push_slice(out, n, &[sign, b'0' + (mag / 10), b'0' + (mag % 10)]);
}

impl Ft8Msg {
    pub fn format(&self, out: &mut [u8]) -> usize {
        let mut n = 0usize;
        match *self {
            Ft8Msg::Standard { to, to_len, de, de_len, extra, extra_len, is_tu, .. } => {
                if is_tu {
                    push_slice(out, &mut n, b"TU; ");
                }
                push_slice(out, &mut n, &to[..to_len as usize]);
                if de_len > 0 {
                    push_slice(out, &mut n, b" ");
                    push_slice(out, &mut n, &de[..de_len as usize]);
                }
                if extra_len > 0 {
                    push_slice(out, &mut n, b" ");
                    push_slice(out, &mut n, &extra[..extra_len as usize]);
                }
            }
            Ft8Msg::Dxpedition { rr73_call, rr73_len, rpt_call, rpt_len, fox, fox_len, snr_db } => {
                push_slice(out, &mut n, &rr73_call[..rr73_len as usize]);
                push_slice(out, &mut n, b" RR73; ");
                push_slice(out, &mut n, &rpt_call[..rpt_len as usize]);
                push_slice(out, &mut n, b" ");
                push_slice(out, &mut n, &fox[..fox_len as usize]);
                push_slice(out, &mut n, b" ");
                push_signed2(out, &mut n, snr_db);
            }
            Ft8Msg::FreeText { text, len } => {
                push_slice(out, &mut n, &text[..len as usize]);
            }
            Ft8Msg::Other { i3 } => {
                push_slice(out, &mut n, b"<i3=");
                push_slice(out, &mut n, &[b'0' + (i3 & 7), b'>']);
            }
        }
        n
    }

    pub fn to_bytes(&self) -> &[u8] {
        match self {
            Ft8Msg::Standard { to, to_len, .. } => &to[..*to_len as usize],
            _ => &[],
        }
    }

    pub fn de_bytes(&self) -> &[u8] {
        match self {
            Ft8Msg::Standard { de, de_len, .. } => &de[..*de_len as usize],
            _ => &[],
        }
    }

    pub fn extra_bytes(&self) -> &[u8] {
        match self {
            Ft8Msg::Standard { extra, extra_len, .. } => &extra[..*extra_len as usize],
            _ => &[],
        }
    }
}

fn idx_a1(c: u8) -> Option<u32> {
    match c {
        b' ' => Some(0),
        b'0'..=b'9' => Some((c - b'0') as u32 + 1),
        b'A'..=b'Z' => Some((c - b'A') as u32 + 11),
        _ => None,
    }
}
fn idx_a2(c: u8) -> Option<u32> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as u32),
        b'A'..=b'Z' => Some((c - b'A') as u32 + 10),
        _ => None,
    }
}
fn idx_a3(c: u8) -> Option<u32> {
    (b'0'..=b'9').contains(&c).then(|| (c - b'0') as u32)
}
fn idx_a4(c: u8) -> Option<u32> {
    match c {
        b' ' => Some(0),
        b'A'..=b'Z' => Some((c - b'A') as u32 + 1),
        _ => None,
    }
}
fn ch_a1(i: u32) -> u8 {
    match i {
        0 => b' ',
        1..=10 => b'0' + (i - 1) as u8,
        11..=36 => b'A' + (i - 11) as u8,
        _ => b'?',
    }
}
fn ch_a2(i: u32) -> u8 {
    match i {
        0..=9 => b'0' + i as u8,
        10..=35 => b'A' + (i - 10) as u8,
        _ => b'?',
    }
}
fn ch_a4(i: u32) -> u8 {
    match i {
        0 => b' ',
        1..=26 => b'A' + (i - 1) as u8,
        _ => b'?',
    }
}

#[inline(never)]
fn write_bracketed(src: &[u8], out: &mut [u8; 13]) -> u8 {
    let mut n = 0usize;
    out[n] = b'<';
    n += 1;
    let take = src.len().min(11);
    out[n..n + take].copy_from_slice(&src[..take]);
    n += take;
    out[n] = b'>';
    n += 1;
    n as u8
}

#[inline(never)]
fn resolve_hash_into(
    hashes: Option<&CallHashTable>,
    shift: u8,
    target: u32,
    my_call: &[u8],
    out: &mut [u8; 13],
) -> u8 {
    if let Some(hit) = hashes.and_then(|t| t.lookup_hash(shift, target, my_call)).or_else(|| {
        let mc = strip_call_brackets(my_call);
        (!mc.is_empty() && (callsign_hashes(mc).2 >> shift) == target).then_some(mc)
    }) {
        return write_bracketed(hit, out);
    }
    out[..5].copy_from_slice(b"<...>");
    5
}

/// Pack a standard amateur callsign (up to 6 chars, optional `/R` or `/P` suffix via `ip`),
/// a special token (`DE`, `QRZ`, `CQ`, `CQ DX`, `CQ POTA`, `CQ 000..999`), or a `<CALL>` 22-bit hash into 28 bits.
pub fn pack28(raw: &[u8]) -> Option<(u32, u8)> {
    let mut up = [0u8; 16];
    let mut len = 0usize;
    for &b in raw {
        if len < up.len() {
            up[len] = b.to_ascii_uppercase();
            len += 1;
        }
    }
    let s = &up[..len];
    if s.len() >= 3 && s[0] == b'<' && s[s.len() - 1] == b'>' {
        let (_, _, h22) = callsign_hashes(s);
        return Some((NTOKENS + h22, 0));
    }
    if s == b"DE" {
        return Some((0, 0));
    }
    if s == b"QRZ" {
        return Some((1, 0));
    }
    if s == b"CQ" {
        return Some((2, 0));
    }
    if s.starts_with(b"CQ ") {
        let rest = &s[3..];
        if rest.len() == 3 && rest.iter().all(|b| b.is_ascii_digit()) {
            let n = (rest[0] - b'0') as u32 * 100 + (rest[1] - b'0') as u32 * 10 + (rest[2] - b'0') as u32;
            return Some((3 + n, 0));
        }
        if (1..=4).contains(&rest.len()) && rest.iter().all(|b| b.is_ascii_uppercase()) {
            let mut m = 0u32;
            for &c in rest {
                m = m * 27 + (c - b'A') as u32 + 1;
            }
            return Some((1003 + m, 0));
        }
        return None;
    }

    let (base, ip) = if s.ends_with(b"/R") || s.ends_with(b"/P") {
        (&s[..s.len() - 2], 1u8)
    } else {
        (s, 0u8)
    };
    if base.len() < 3 || base.len() > 6 {
        return None;
    }
    let mut c6 = [b' '; 6];
    if base[1].is_ascii_digit() {
        if base.len() > 5 {
            return None;
        }
        c6[1..1 + base.len()].copy_from_slice(base);
    } else if base.len() >= 3 && base[2].is_ascii_digit() {
        c6[..base.len()].copy_from_slice(base);
    } else {
        return None;
    }
    let i0 = idx_a1(c6[0])?;
    let i1 = idx_a2(c6[1])?;
    let i2 = idx_a3(c6[2])?;
    let i3 = idx_a4(c6[3])?;
    let i4 = idx_a4(c6[4])?;
    let i5 = idx_a4(c6[5])?;
    let n = ((((i0 * 36 + i1) * 10 + i2) * 27 + i3) * 27 + i4) * 27 + i5;
    Some((NTOKENS + MAX22 + n, ip))
}

/// Pack a callsign or token into 28 bits, automatically falling back to its 22-bit hash (`NTOKENS + h22`)
/// when the callsign is compound / nonstandard (e.g., `PJ4/K1ABC`).
pub fn pack28_or_hash(raw: &[u8]) -> Option<(u32, u8)> {
    if let Some(v) = pack28(raw) {
        return Some(v);
    }
    let clean = strip_call_brackets(raw);
    if clean.len() < 3 || clean.len() > 11 {
        return None;
    }
    let (_, _, h22) = callsign_hashes(clean);
    Some((NTOKENS + h22, 0))
}

/// Unpack a 28-bit callsign, special token, or 22-bit hash into `out`, returning `(len, is_cq)`.
#[inline(never)]
pub fn unpack28_with(
    n28: u32,
    ip: u8,
    i3: u8,
    hashes: Option<&CallHashTable>,
    my_call: &[u8],
    out: &mut [u8; 13],
) -> (u8, bool) {
    let mut len = 0usize;
    if n28 < NTOKENS {
        if n28 <= 2 {
            let tok: &[u8] = match n28 {
                0 => b"DE",
                1 => b"QRZ",
                _ => b"CQ",
            };
            push_slice(out, &mut len, tok);
            return (len as u8, n28 == 2);
        }
        if n28 <= 1002 {
            push_slice(out, &mut len, b"CQ ");
            push_u16_fixed(out, &mut len, (n28 - 3) as u16, 3);
            return (len as u8, true);
        }
        if n28 <= 532_443 {
            let mut v = n28 - 1003;
            let mut tmp = [0u8; 4];
            let mut k = 0usize;
            while v > 0 && k < 4 {
                let r = v % 27;
                v /= 27;
                if r > 0 {
                    tmp[k] = b'A' + (r - 1) as u8;
                    k += 1;
                }
            }
            push_slice(out, &mut len, b"CQ ");
            for i in (0..k).rev() {
                push_slice(out, &mut len, &[tmp[i]]);
            }
            return (len as u8, true);
        }
        push_slice(out, &mut len, b"<TOK>");
        return (len as u8, false);
    }
    if n28 < NTOKENS + MAX22 {
        return (resolve_hash_into(hashes, 0, n28 - NTOKENS, my_call, out), false);
    }
    let mut n = n28 - NTOKENS - MAX22;
    let c5 = ch_a4(n % 27); n /= 27;
    let c4 = ch_a4(n % 27); n /= 27;
    let c3 = ch_a4(n % 27); n /= 27;
    let c2 = b'0' + (n % 10) as u8; n /= 10;
    let c1 = ch_a2(n % 36); n /= 36;
    let c0 = ch_a1(n);
    for c in [c0, c1, c2, c3, c4, c5] {
        if c != b' ' {
            out[len] = c;
            len += 1;
        }
    }
    if ip != 0 {
        push_slice(out, &mut len, &[b'/', if i3 == 2 { b'P' } else { b'R' }]);
    }
    (len as u8, false)
}

/// Pack a nonstandard callsign (up to 11 chars from `CALL_ALPHA38`, trimmed / right-aligned) into 58 bits.
pub fn pack58(raw: &[u8]) -> Option<u64> {
    let clean = strip_call_brackets(raw);
    if clean.is_empty() || clean.len() > 11 {
        return None;
    }
    let mut n58: u64 = 0;
    for &b in clean {
        let c = b.to_ascii_uppercase();
        let idx = find_byte(CALL_ALPHA38, c)? as u64;
        n58 = n58 * 38 + idx;
    }
    Some(n58)
}

/// Unpack a 58-bit nonstandard callsign into `out` (trimmed, up to 11 bytes).
#[inline(never)]
pub fn unpack58(mut n58: u64, out: &mut [u8; 13]) -> u8 {
    let mut buf = [b' '; 11];
    for i in (0..11).rev() {
        buf[i] = CALL_ALPHA38[(n58 % 38) as usize];
        n58 /= 38;
    }
    let mut start = 0usize;
    while start < 11 && buf[start] == b' ' {
        start += 1;
    }
    let mut end = 11usize;
    while end > start && buf[end - 1] == b' ' {
        end -= 1;
    }
    let len = end - start;
    out[..len].copy_from_slice(&buf[start..end]);
    len as u8
}

/// Pack the 15-bit `g15` + 1-bit `ir` field (`extra`: 4-char grid, `R <grid>`, `"-12"`, `"R-12"`, `"RRR"`, `"RR73"`, `"73"`, or `""`).
pub fn pack_extra(raw: &[u8]) -> Option<(u16, u8)> {
    let mut up = [0u8; 8];
    let mut len = 0usize;
    for &b in raw {
        if len < up.len() {
            up[len] = b.to_ascii_uppercase();
            len += 1;
        }
    }
    let s = &up[..len];
    if let Some(code) = nrpt_code(s) {
        return Some((MAXGRID4 + 1 + code as u16, 0));
    }
    // Optional `R ` prefix before 4-char grid (NA VHF / WW Digi contest `R EN51`)
    let (ir_grid, g_slice) = if s.len() == 6 && s[0] == b'R' && s[1] == b' ' {
        (1u8, &s[2..])
    } else {
        (0u8, s)
    };
    if g_slice.len() == 4
        && (b'A'..=b'R').contains(&g_slice[0])
        && (b'A'..=b'R').contains(&g_slice[1])
        && g_slice[2].is_ascii_digit()
        && g_slice[3].is_ascii_digit()
    {
        let g = (g_slice[0] - b'A') as u16 * 1800
            + (g_slice[1] - b'A') as u16 * 100
            + (g_slice[2] - b'0') as u16 * 10
            + (g_slice[3] - b'0') as u16;
        return Some((g, ir_grid));
    }
    // Signal report: `-30`..`+99` or `R-30`..`R+99`
    let (ir, rpt) = if s.starts_with(b"R") { (1u8, &s[1..]) } else { (0u8, s) };
    if rpt.len() >= 2 && (rpt[0] == b'+' || rpt[0] == b'-') && rpt[1..].iter().all(|b| b.is_ascii_digit()) {
        let mut mag = 0i32;
        for &d in &rpt[1..] {
            mag = mag * 10 + (d - b'0') as i32;
        }
        let val = if rpt[0] == b'-' { -mag } else { mag };
        if (-30..=99).contains(&val) {
            return Some(((MAXGRID4 as i32 + 35 + val) as u16, ir));
        }
    }
    None
}

#[inline(never)]
fn unpack_extra(igrid4: u16, ir: u8, out: &mut [u8; 15]) -> (u8, Option<i8>, bool) {
    if igrid4 < MAXGRID4 {
        let mut g = igrid4;
        let d3 = (g % 10) as u8; g /= 10;
        let d2 = (g % 10) as u8; g /= 10;
        let d1 = (g % 18) as u8; g /= 18;
        let d0 = g as u8;
        let mut n = 0usize;
        if ir != 0 {
            out[n] = b'R';
            out[n + 1] = b' ';
            n += 2;
        }
        out[n] = b'A' + d0;
        out[n + 1] = b'A' + d1;
        out[n + 2] = b'0' + d2;
        out[n + 3] = b'0' + d3;
        return ((n + 4) as u8, None, ir != 0);
    }
    let k = igrid4 - MAXGRID4;
    match k {
        1 => (0, None, false),
        2 => {
            out[..3].copy_from_slice(b"RRR");
            (3, None, true)
        }
        3 => {
            out[..4].copy_from_slice(b"RR73");
            (4, None, true)
        }
        4 => {
            out[..2].copy_from_slice(b"73");
            (2, None, false)
        }
        5..=134 => {
            let db = k as i32 - 35;
            let mut n = 0usize;
            if ir != 0 {
                out[n] = b'R';
                n += 1;
            }
            out[n] = if db < 0 { b'-' } else { b'+' };
            let mag = db.unsigned_abs() as u8;
            out[n + 1] = b'0' + (mag / 10);
            out[n + 2] = b'0' + (mag % 10);
            ((n + 3) as u8, Some(db as i8), ir != 0)
        }
        _ => (0, None, false),
    }
}

#[inline(never)]
fn pack_i3_12(n28a: u32, ipa: u8, n28b: u32, ipb: u8, extra: &[u8], to: &[u8], de: &[u8]) -> Option<[u8; 10]> {
    let (igrid4, ir) = pack_extra(extra)?;
    let is_p = |s: &[u8]| s.len() >= 2 && s[s.len() - 2..].eq_ignore_ascii_case(b"/P");
    let i3: u32 = if is_p(to) || is_p(de) { 2 } else { 1 };
    let mut p = [0u8; 10];
    set_bits32(&mut p, 0, 28, n28a);
    set_bits32(&mut p, 28, 1, ipa as u32);
    set_bits32(&mut p, 29, 28, n28b);
    set_bits32(&mut p, 57, 1, ipb as u32);
    set_bits32(&mut p, 58, 1, ir as u32);
    set_bits32(&mut p, 59, 15, igrid4 as u32);
    set_bits32(&mut p, 74, 3, i3);
    Some(p)
}

/// Pack a standard FT8 QSO message (`i3 = 1/2`, supports `<CALL>` 22-bit hash and `R <grid>`).
#[inline(never)]
pub fn pack_standard(to: &[u8], de: &[u8], extra: &[u8]) -> Option<[u8; 10]> {
    let (n28a, ipa) = pack28(to)?;
    let (n28b, ipb) = pack28(de)?;
    pack_i3_12(n28a, ipa, n28b, ipb, extra, to, de)
}

#[inline(never)]
fn nrpt_code(extra: &[u8]) -> Option<u32> {
    if extra.is_empty() {
        Some(0)
    } else if extra.eq_ignore_ascii_case(b"RRR") {
        Some(1)
    } else if extra.eq_ignore_ascii_case(b"RR73") {
        Some(2)
    } else if extra.eq_ignore_ascii_case(b"73") {
        Some(3)
    } else {
        None
    }
}

/// Pack a nonstandard / compound callsign message (`i3 = 4`):
/// - `to == "CQ"` -> `CQ <de>` (`icq = 1`)
/// - Otherwise one of `to`/`de` is packed as full `c58` and the other as `h12` (`iflip = 1` when `to` is `c58`),
///   with `extra` in `""`, `"RRR"`, `"RR73"`, `"73"`.
#[inline(never)]
pub fn pack_nonstd(to: &[u8], de: &[u8], extra: &[u8]) -> Option<[u8; 10]> {
    let to_c = strip_call_brackets(to);
    let de_c = strip_call_brackets(de);
    let mut p = [0u8; 10];
    if to_c.eq_ignore_ascii_case(b"CQ") {
        let n58 = pack58(de_c)?;
        set_bits64(&mut p, 12, 58, n58);
        set_bits32(&mut p, 73, 4, 0b1100);
        return Some(p);
    }
    let nrpt = nrpt_code(extra)?;
    let (call58, call12, iflip) = if !is_standard_call(to_c) && is_standard_call(de_c) {
        (to_c, de_c, 1u32)
    } else {
        (de_c, to_c, 0u32)
    };
    let n58 = pack58(call58)?;
    let (_, h12, _) = callsign_hashes(call12);
    set_bits32(&mut p, 0, 12, h12 as u32);
    set_bits64(&mut p, 12, 58, n58);
    set_bits32(&mut p, 70, 7, (iflip << 6) | (nrpt << 4) | 4);
    Some(p)
}

/// Smart QSO message packer handling BOTH standard and compound/nonstandard callsigns per WSJT-X rules:
#[inline(never)]
pub fn pack_qso(to: &[u8], de: &[u8], extra: &[u8]) -> Option<[u8; 10]> {
    let to_c = strip_call_brackets(to);
    let de_c = strip_call_brackets(de);
    if to_c.eq_ignore_ascii_case(b"CQ") || (to_c.len() >= 3 && to_c[..3].eq_ignore_ascii_case(b"CQ ")) {
        if is_standard_call(de_c) {
            return pack_standard(to_c, de_c, extra);
        }
        return pack_nonstd(b"CQ", de_c, b"");
    }
    if is_standard_call(to_c) && is_standard_call(de_c) {
        return pack_standard(to_c, de_c, extra);
    }
    if nrpt_code(extra).is_some() {
        if let Some(p) = pack_nonstd(to_c, de_c, extra) {
            return Some(p);
        }
    }
    let (n28a, ipa) = pack28_or_hash(to_c)?;
    let (n28b, ipb) = pack28_or_hash(de_c)?;
    pack_i3_12(n28a, ipa, n28b, ipb, extra, to_c, de_c)
}

/// Pack a DXpedition Fox message (`i3 = 0, n3 = 1`): `<rr73_call> RR73; <rpt_call> <fox> <snr_even>`.
#[inline(never)]
pub fn pack_dxpedition(rr73_call: &[u8], rpt_call: &[u8], fox_call: &[u8], snr_db: i8) -> Option<[u8; 10]> {
    let (c1, _) = pack28_or_hash(rr73_call)?;
    let (c2, _) = pack28_or_hash(rpt_call)?;
    let (h10, _, _) = callsign_hashes(fox_call);
    let r5 = ((snr_db.clamp(-30, 32) + 30) / 2) as u32;
    let mut p = [0u8; 10];
    set_bits32(&mut p, 0, 28, c1);
    set_bits32(&mut p, 28, 28, c2);
    set_bits32(&mut p, 56, 21, ((h10 as u32) << 11) | (r5 << 6) | (1 << 3));
    Some(p)
}

/// Pack an ARRL Field Day exchange (`i3 = 0, n3 = 3` for `tx_cnt 1..=16`, `n3 = 4` for `17..=32`).
#[inline(never)]
pub fn pack_field_day(
    to: &[u8],
    de: &[u8],
    roger: bool,
    tx_cnt: u8,
    class_idx: u8,
    sec_idx: u8,
) -> Option<[u8; 10]> {
    if !(1..=32).contains(&tx_cnt) || class_idx > 5 || (sec_idx as usize) >= ARRL_RAC_SECTION_COUNT {
        return None;
    }
    let (c1, _) = pack28_or_hash(to)?;
    let (c2, _) = pack28_or_hash(de)?;
    let (n3, n4) = if tx_cnt <= 16 { (3u32, (tx_cnt - 1) as u32) } else { (4u32, (tx_cnt - 17) as u32) };
    let mut p = [0u8; 10];
    set_bits32(&mut p, 0, 28, c1);
    set_bits32(&mut p, 28, 28, c2);
    let tail = ((roger as u32) << 20) | (n4 << 16) | ((class_idx as u32) << 13) | (((sec_idx + 1) as u32) << 6) | (n3 << 3);
    set_bits32(&mut p, 56, 21, tail);
    Some(p)
}

/// Pack an ARRL RTTY Roundup exchange (`i3 = 3`).
#[inline(never)]
pub fn pack_rtty_ru(
    tu: bool,
    to: &[u8],
    de: &[u8],
    roger: bool,
    rst_s: u8,
    state_idx: Option<u8>,
    serial: u16,
) -> Option<[u8; 10]> {
    if !(2..=9).contains(&rst_s) {
        return None;
    }
    let s13: u32 = match state_idx {
        Some(idx) if (idx as usize) < STATE_PROVINCE_COUNT => 8001 + idx as u32,
        Some(_) => return None,
        None if serial <= 7999 => serial as u32,
        None => return None,
    };
    let (c1, _) = pack28_or_hash(to)?;
    let (c2, _) = pack28_or_hash(de)?;
    let mut p = [0u8; 10];
    set_bits32(&mut p, 0, 1, tu as u32);
    set_bits32(&mut p, 1, 28, c1);
    set_bits32(&mut p, 29, 28, c2);
    let tail = ((roger as u32) << 19) | (((rst_s - 2) as u32) << 16) | (s13 << 3) | 3;
    set_bits32(&mut p, 57, 20, tail);
    Some(p)
}

/// Pack up to 13 characters of FT8 free text (`i3 = 0, n3 = 0`) into a 77-bit payload.
#[inline(never)]
pub fn pack_free_text(raw: &[u8]) -> [u8; 10] {
    let mut b = [0u8; 9];
    for i in 0..13 {
        let c = raw.get(i).copied().unwrap_or(b' ').to_ascii_uppercase();
        let mut carry = find_byte(FREE_CHARS, c).unwrap_or(0) as u32;
        for byte in b.iter_mut().rev() {
            let cur = (*byte as u32) * 42 + carry;
            *byte = (cur & 0xFF) as u8;
            carry = cur >> 8;
        }
    }
    let mut p = [0u8; 10];
    for i in 0..8 {
        p[i] = (b[i] << 1) | (b[i + 1] >> 7);
    }
    p[8] = b[8] << 1;
    p
}

#[inline(never)]
fn push_u16_fixed(out: &mut [u8], n: &mut usize, mut val: u16, width: usize) {
    let mut tmp = [b'0'; 4];
    for i in (0..width).rev() {
        tmp[i] = b'0' + (val % 10) as u8;
        val /= 10;
    }
    push_slice(out, n, &tmp[..width]);
}

/// Unpack a 77-bit FT8 payload (`payload[0..10]`, MSB-first) with no hash table.
pub fn unpack(p: &[u8; 10]) -> Ft8Msg {
    unpack_with(p, None, b"")
}

/// Unpack a 77-bit FT8 payload using an optional [`CallHashTable`] and `my_call` for resolving
/// `h10`/`h12`/`h22` hashed callsigns.
#[inline(never)]
pub fn unpack_with(p: &[u8; 10], hashes: Option<&CallHashTable>, my_call: &[u8]) -> Ft8Msg {
    let i3 = get_bits32(p, 74, 3) as u8;
    let mut to = [0u8; 13];
    let mut de = [0u8; 13];
    let mut extra = [0u8; 15];
    let to_len: u8;
    let de_len: u8;
    let mut extra_len = 0u8;
    let mut is_cq = false;
    let mut snr_report = None;
    let mut is_roger = false;
    let mut is_contest = false;
    let mut is_tu = false;

    match i3 {
        1 | 2 => {
            let n28a = get_bits32(p, 0, 28);
            let ipa = get_bits32(p, 28, 1) as u8;
            let n28b = get_bits32(p, 29, 28);
            let ipb = get_bits32(p, 57, 1) as u8;
            let ir = get_bits32(p, 58, 1) as u8;
            let igrid4 = get_bits32(p, 59, 15) as u16;
            (to_len, is_cq) = unpack28_with(n28a, ipa, i3, hashes, my_call, &mut to);
            (de_len, _) = unpack28_with(n28b, ipb, i3, hashes, my_call, &mut de);
            (extra_len, snr_report, is_roger) = unpack_extra(igrid4, ir, &mut extra);
        }
        0 => {
            let n3 = get_bits32(p, 71, 3) as u8;
            match n3 {
                0 => {
                    let mut b = [0u8; 9];
                    b[0] = p[0] >> 1;
                    for i in 1..9 {
                        b[i] = (p[i - 1] << 7) | (p[i] >> 1);
                    }
                    let mut text = [b' '; 13];
                    for i in (0..13).rev() {
                        let mut rem = 0u32;
                        for byte in b.iter_mut() {
                            let cur = (rem << 8) | (*byte as u32);
                            *byte = (cur / 42) as u8;
                            rem = cur % 42;
                        }
                        text[i] = FREE_CHARS[rem as usize];
                    }
                    let mut len = 13usize;
                    while len > 0 && text[len - 1] == b' ' {
                        len -= 1;
                    }
                    return Ft8Msg::FreeText { text, len: len as u8 };
                }
                1 => {
                    let c1 = get_bits32(p, 0, 28);
                    let c2 = get_bits32(p, 28, 28);
                    let h10 = get_bits32(p, 56, 10);
                    let r5 = get_bits32(p, 66, 5) as i8;
                    let mut fox = [0u8; 13];
                    (to_len, _) = unpack28_with(c1, 0, 1, hashes, my_call, &mut to);
                    (de_len, _) = unpack28_with(c2, 0, 1, hashes, my_call, &mut de);
                    let fox_len = resolve_hash_into(hashes, 12, h10, my_call, &mut fox);
                    return Ft8Msg::Dxpedition {
                        rr73_call: to, rr73_len: to_len, rpt_call: de, rpt_len: de_len,
                        fox, fox_len, snr_db: 2 * r5 - 30,
                    };
                }
                3 | 4 => {
                    let c1 = get_bits32(p, 0, 28);
                    let c2 = get_bits32(p, 28, 28);
                    let r1 = get_bits32(p, 56, 1) != 0;
                    let n4 = get_bits32(p, 57, 4) as u8;
                    let k3 = get_bits32(p, 61, 3) as u8;
                    let s7 = get_bits32(p, 64, 7) as u8;
                    if k3 > 5 || s7 == 0 || (s7 as usize) > ARRL_RAC_SECTION_COUNT {
                        return Ft8Msg::Other { i3 };
                    }
                    (to_len, is_cq) = unpack28_with(c1, 0, 1, hashes, my_call, &mut to);
                    (de_len, _) = unpack28_with(c2, 0, 1, hashes, my_call, &mut de);
                    let tx_cnt = if n3 == 3 { n4 + 1 } else { n4 + 17 };
                    let mut en = 0usize;
                    if r1 { push_slice(&mut extra, &mut en, b"R "); }
                    push_u16_fixed(&mut extra, &mut en, tx_cnt as u16, if tx_cnt >= 10 { 2 } else { 1 });
                    push_slice(&mut extra, &mut en, &[b'A' + k3, b' ']);
                    push_slice(&mut extra, &mut en, arrl_section(s7 - 1));
                    extra_len = en as u8;
                    is_roger = r1;
                    is_contest = true;
                }
                _ => return Ft8Msg::Other { i3 },
            }
        }
        3 => {
            is_tu = get_bits32(p, 0, 1) != 0;
            let c1 = get_bits32(p, 1, 28);
            let c2 = get_bits32(p, 29, 28);
            let r1 = get_bits32(p, 57, 1) != 0;
            let r3 = get_bits32(p, 58, 3) as u8;
            let s13 = get_bits32(p, 61, 13) as u16;
            (to_len, is_cq) = unpack28_with(c1, 0, 1, hashes, my_call, &mut to);
            (de_len, _) = unpack28_with(c2, 0, 1, hashes, my_call, &mut de);
            let mut en = 0usize;
            if r1 { push_slice(&mut extra, &mut en, b"R "); }
            push_slice(&mut extra, &mut en, &[b'5', b'2' + r3, b'9', b' ']);
            if s13 >= 8001 && (s13 - 8001) < STATE_PROVINCE_COUNT as u16 {
                push_slice(&mut extra, &mut en, state_province((s13 - 8001) as u8));
            } else if s13 <= 7999 {
                push_u16_fixed(&mut extra, &mut en, s13, 4);
            } else {
                return Ft8Msg::Other { i3 };
            }
            extra_len = en as u8;
            is_roger = r1;
            is_contest = true;
        }
        4 => {
            let h12 = get_bits32(p, 0, 12);
            let n58 = get_bits64(p, 12, 58);
            let iflip = get_bits32(p, 70, 1) != 0;
            let nrpt = get_bits32(p, 71, 2) as u8;
            let icq = get_bits32(p, 73, 1) != 0;
            if icq {
                to[..2].copy_from_slice(b"CQ");
                to_len = 2;
                de_len = unpack58(n58, &mut de);
                is_cq = true;
            } else {
                if iflip {
                    to_len = unpack58(n58, &mut to);
                    de_len = resolve_hash_into(hashes, 10, h12, my_call, &mut de);
                } else {
                    to_len = resolve_hash_into(hashes, 10, h12, my_call, &mut to);
                    de_len = unpack58(n58, &mut de);
                }
                let tok: &[u8] = match nrpt {
                    1 => b"RRR",
                    2 => b"RR73",
                    3 => b"73",
                    _ => b"",
                };
                extra[..tok.len()].copy_from_slice(tok);
                extra_len = tok.len() as u8;
                is_roger = nrpt == 1 || nrpt == 2;
            }
        }
        #[cfg(not(target_os = "none"))]
        5 => {
            let h12 = get_bits32(p, 0, 12);
            let h22 = get_bits32(p, 12, 22);
            let r1 = get_bits32(p, 34, 1) != 0;
            let r3 = get_bits32(p, 35, 3) as u8;
            let s11 = get_bits32(p, 38, 11) as u16;
            let mut g25 = get_bits32(p, 49, 25);
            to_len = resolve_hash_into(hashes, 10, h12, my_call, &mut to);
            de_len = resolve_hash_into(hashes, 0, h22, my_call, &mut de);
            let g5 = (g25 % 24) as u8; g25 /= 24;
            let g4 = (g25 % 24) as u8; g25 /= 24;
            let g3 = (g25 % 10) as u8; g25 /= 10;
            let g2 = (g25 % 10) as u8; g25 /= 10;
            let g1 = (g25 % 18) as u8; g25 /= 18;
            let g0 = (g25 % 18) as u8;
            let mut en = 0usize;
            if r1 { push_slice(&mut extra, &mut en, b"R "); }
            push_slice(&mut extra, &mut en, &[b'5', b'2' + r3]);
            push_u16_fixed(&mut extra, &mut en, s11, 4);
            push_slice(&mut extra, &mut en, &[b' ', b'A' + g0, b'A' + g1, b'0' + g2, b'0' + g3, b'A' + g4, b'A' + g5]);
            extra_len = en as u8;
            is_roger = r1;
            is_contest = true;
        }
        _ => return Ft8Msg::Other { i3 },
    }
    Ft8Msg::Standard {
        to, to_len, de, de_len, extra, extra_len,
        is_cq, snr_report, is_roger, is_contest, is_tu,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits77(p: &[u8; 10]) -> [u8; 77] {
        let mut out = [0u8; 77];
        for i in 0..77 {
            out[i] = b'0' + ((p[i >> 3] >> (7 - (i & 7))) & 1);
        }
        out
    }

    fn from_bits77(s: &[u8; 77]) -> [u8; 10] {
        let mut p = [0u8; 10];
        for i in 0..77 {
            if s[i] == b'1' {
                p[i >> 3] |= 1 << (7 - (i & 7));
            }
        }
        p
    }

    #[test]
    fn bit_exact_dxpedition_0_1() {
        let p = pack_dxpedition(b"K1ABC", b"W9XYZ", b"KH1/KH7Z", -8).unwrap();
        assert_eq!(
            &bits77(&p),
            b"00001001101111011110001101010000110000101001001110111000001100100101011001000"
        );
        let mut ht = CallHashTable::new();
        ht.insert(b"KH1/KH7Z");
        let m = unpack_with(&p, Some(&ht), b"");
        let mut buf = [0u8; 40];
        let n = m.format(&mut buf);
        assert_eq!(&buf[..n], b"K1ABC RR73; W9XYZ <KH1/KH7Z> -08");
    }

    #[test]
    fn bit_exact_field_day_0_3_and_0_4() {
        let wi = find_arrl_section(b"WI").unwrap();
        let p1 = pack_field_day(b"K1ABC", b"W9XYZ", false, 6, 0, wi).unwrap();
        assert_eq!(
            &bits77(&p1),
            b"00001001101111011110001101010000110000101001001110111000001010001001100011000"
        );
        let mut buf = [0u8; 40];
        let n = unpack(&p1).format(&mut buf);
        assert_eq!(&buf[..n], b"K1ABC W9XYZ 6A WI");

        let ema = find_arrl_section(b"EMA").unwrap();
        let p2 = pack_field_day(b"W9XYZ", b"K1ABC", true, 17, 1, ema).unwrap();
        assert_eq!(
            &bits77(&p2),
            b"00001100001010010011101110000000100110111101111000110101100000010001011100000"
        );
        let n2 = unpack(&p2).format(&mut buf);
        assert_eq!(&buf[..n2], b"W9XYZ K1ABC R 17B EMA");

        let ab = find_arrl_section(b"AB").unwrap();
        let dx = find_arrl_section(b"DX").unwrap();
        assert_eq!(ab, 0);
        assert_eq!(dx, 83);
        let p_ab = pack_field_day(b"K1ABC", b"W9XYZ", false, 1, 0, ab).unwrap();
        let p_dx = pack_field_day(b"K1ABC", b"W9XYZ", false, 1, 0, dx).unwrap();
        assert_eq!(&bits77(&p_ab), b"00001001101111011110001101010000110000101001001110111000000000000000001011000");
        assert_eq!(&bits77(&p_dx), b"00001001101111011110001101010000110000101001001110111000000000001010100011000");
    }

    #[test]
    fn bit_exact_rtty_roundup_3() {
        let wi = find_state_province(b"WI").unwrap();
        let p1 = pack_rtty_ru(false, b"K1ABC", b"W9XYZ", false, 7, Some(wi), 0).unwrap();
        assert_eq!(
            &bits77(&p1),
            b"00000100110111101111000110101000011000010100100111011100001011111101110001011"
        );
        let mut buf = [0u8; 40];
        let n1 = unpack(&p1).format(&mut buf);
        assert_eq!(&buf[..n1], b"K1ABC W9XYZ 579 WI");

        let p2 = pack_rtty_ru(true, b"K1ABC", b"W9XYZ", true, 9, None, 12).unwrap();
        assert_eq!(
            &bits77(&p2),
            b"10000100110111101111000110101000011000010100100111011100011110000000001100011"
        );
        let n2 = unpack(&p2).format(&mut buf);
        assert_eq!(&buf[..n2], b"TU; K1ABC W9XYZ R 599 0012");

        let al = find_state_province(b"AL").unwrap();
        let dc = find_state_province(b"DC").unwrap();
        assert_eq!(al, 0);
        assert_eq!(dc, 64);
        assert_eq!(
            &bits77(&pack_rtty_ru(false, b"K1ABC", b"W9XYZ", false, 9, Some(al), 0).unwrap()),
            b"00000100110111101111000110101000011000010100100111011100001111111101000001011"
        );
        assert_eq!(
            &bits77(&pack_rtty_ru(false, b"K1ABC", b"W9XYZ", false, 9, Some(dc), 0).unwrap()),
            b"00000100110111101111000110101000011000010100100111011100001111111110000001011"
        );
    }

    #[test]
    fn bit_exact_nonstd_4_and_eu_vhf_5() {
        let p_rrr = pack_nonstd(b"W9XYZ", b"PJ4/K1ABC", b"RRR").unwrap();
        assert_eq!(
            &bits77(&p_rrr),
            b"11110011000100000000000110100011101000110001000111001010101000000000010010100"
        );
        let mut ht = CallHashTable::new();
        ht.insert(b"W9XYZ");
        let mut buf = [0u8; 40];
        let n = unpack_with(&p_rrr, Some(&ht), b"").format(&mut buf);
        assert_eq!(&buf[..n], b"<W9XYZ> PJ4/K1ABC RRR");

        // CQ PJ4/K1ABC
        let p_cq = pack_qso(b"CQ", b"PJ4/K1ABC", b"EN51").unwrap();
        let n_cq = unpack_with(&p_cq, Some(&ht), b"").format(&mut buf);
        assert_eq!(&buf[..n_cq], b"CQ PJ4/K1ABC");

        // Reply to compound callsign with grid -> uses i3=1 + 22-bit hash!
        ht.insert(b"PJ4/K1ABC");
        let p_call = pack_qso(b"PJ4/K1ABC", b"NQ6N", b"EN51").unwrap();
        let n_call = unpack_with(&p_call, Some(&ht), b"NQ6N").format(&mut buf);
        assert_eq!(&buf[..n_call], b"<PJ4/K1ABC> NQ6N EN51");

        // Final 73 to compound callsign -> uses i3=4 with full callsign in c58!
        let p_73 = pack_qso(b"PJ4/K1ABC", b"NQ6N", b"73").unwrap();
        let n_73 = unpack_with(&p_73, Some(&ht), b"NQ6N").format(&mut buf);
        assert_eq!(&buf[..n_73], b"PJ4/K1ABC <NQ6N> 73");

        // EU VHF i3=5 decode from exact ft8code vector
        let p5 = from_bits77(b"00101010110110000111101100010111111101000000001110100110101110000111001001101");
        ht.insert(b"G4ABC");
        ht.insert(b"PA9XYZ");
        let n5 = unpack_with(&p5, Some(&ht), b"").format(&mut buf);
        assert_eq!(&buf[..n5], b"<G4ABC> <PA9XYZ> R 570007 JO22DB");
    }

    #[test]
    fn na_vhf_r_grid_roundtrip() {
        let p = pack_standard(b"K1ABC/R", b"NQ6N", b"R EN51").unwrap();
        let mut buf = [0u8; 40];
        let n = unpack(&p).format(&mut buf);
        assert_eq!(&buf[..n], b"K1ABC/R NQ6N R EN51");
    }
}
