//! The airline table (ACARS-6): a flight's two-letter IATA code to the airline's ICAO code and name, kept in the
//! SPI flash ([`crate::layout::AIRLINES`]) so it costs the MCU's flash nothing. Every `.ffw` carries it as the part
//! `airlines.bin` (`tools/airlines.csv`, data.ferritefw.dev's list, packed by [`pack_csv`]; decision 495), and Console
//! can write a newer list from data.ferritefw.dev; with none there the screens show the raw code. Unlike the other
//! SPI parts it has no build header (its own below is checked), so any build reads any table.
//!
//! Little-endian, fixed width:
//!
//! ```text
//! header (16): magic "FAIR" | version u16 (1) | count u16 | CRC-32 of the rows (zlib's) u32 | 4 reserved (0)
//! row (29):    IATA [2] | ICAO [3] | name [24], ASCII, NUL-padded
//! ```
//!
//! Rows sorted by IATA code (bytewise), each code once. A lookup is a binary search: about ten 2-byte reads and one
//! row's, through the same raw reader the store gives everything else ([`check`] once, then [`lookup`]).

use crate::layout::AIRLINES;

pub const MAGIC: [u8; 4] = *b"FAIR";
/// Its file in the `.ffw` (`spi/airlines.bin`, decision 495).
pub const FILE: &str = "airlines.bin";
pub const VERSION: u16 = 1;
pub const HEADER: usize = 16;
pub const ROW: usize = 29;
pub const NAME: usize = 24;
/// The rows the region holds.
pub const MAX: usize = (AIRLINES.end - AIRLINES.start) as usize - HEADER;
pub const MAX_ROWS: u16 = (MAX / ROW) as u16;

/// One airline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Airline {
    pub iata: [u8; 2],
    pub icao: [u8; 3],
    pub name: [u8; NAME],
}

impl Airline {
    pub fn name(&self) -> &[u8] {
        crate::acars::field(&self.name)
    }

    pub fn icao(&self) -> &[u8] {
        crate::acars::field(&self.icao)
    }
}

/// Reads `buf.len()` bytes of the SPI flash at an address (false: it can't), as [`crate::part::check`] takes it.
pub type Read<'a> = &'a mut dyn FnMut(u32, &mut [u8]) -> bool;

/// The table's rows when its header is good and the rows' CRC holds (None: empty, missing or damaged). Reads every
/// row once, 512 bytes at a time: call it when the table may have changed, not per lookup.
#[inline(never)]
pub fn check(read: Read) -> Option<u16> {
    let mut h = [0u8; HEADER];
    if !read(AIRLINES.start, &mut h) {
        return None;
    }
    let count = u16::from_le_bytes([h[6], h[7]]);
    if h[..4] != MAGIC || u16::from_le_bytes([h[4], h[5]]) != VERSION || count == 0 || count > MAX_ROWS {
        return None;
    }
    let want = u32::from_le_bytes([h[8], h[9], h[10], h[11]]);
    let (mut crc, mut at, end) = (0, AIRLINES.start + HEADER as u32, AIRLINES.start + HEADER as u32 + count as u32 * ROW as u32);
    let mut b = [0u8; 512];
    while at < end {
        let n = ((end - at) as usize).min(b.len());
        if !read(at, &mut b[..n]) {
            return None;
        }
        crc = crate::part::crc32(crc, &b[..n]);
        at += n as u32;
    }
    (crc == want).then_some(count)
}

/// Airline `iata` in a table of `count` rows ([`check`]'s answer).
#[inline(never)]
pub fn lookup(read: Read, count: u16, iata: [u8; 2]) -> Option<Airline> {
    let row = |i: u16| AIRLINES.start + HEADER as u32 + i as u32 * ROW as u32;
    let (mut lo, mut hi) = (0u16, count.min(MAX_ROWS));
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let mut k = [0u8; 2];
        if !read(row(mid), &mut k) {
            return None;
        }
        match k.cmp(&iata) {
            core::cmp::Ordering::Less => lo = mid + 1,
            core::cmp::Ordering::Greater => hi = mid,
            core::cmp::Ordering::Equal => {
                let mut r = [0u8; ROW];
                if !read(row(mid), &mut r) {
                    return None;
                }
                let mut a = Airline { iata, icao: [0; 3], name: [0; NAME] };
                a.icao.copy_from_slice(&r[2..5]);
                a.name.copy_from_slice(&r[5..]);
                return Some(a);
            }
        }
    }
    None
}

/// A table's header for `rows` (the packer's; `tools/mkairlines.py` writes the same).
pub fn header(rows: &[u8]) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[..4].copy_from_slice(&MAGIC);
    h[4..6].copy_from_slice(&VERSION.to_le_bytes());
    h[6..8].copy_from_slice(&((rows.len() / ROW) as u16).to_le_bytes());
    h[8..12].copy_from_slice(&crate::part::crc32(0, rows).to_le_bytes());
    h
}

/// One row: the codes and the name cut to [`NAME`] bytes.
pub fn row(iata: &[u8; 2], icao: &[u8], name: &[u8]) -> [u8; ROW] {
    let mut r = [0u8; ROW];
    r[..2].copy_from_slice(iata);
    let n = icao.len().min(3);
    r[2..2 + n].copy_from_slice(&icao[..n]);
    let n = name.len().min(NAME);
    r[5..5 + n].copy_from_slice(&name[..n]);
    r
}

/// The table's bytes in memory (a file, a download): its row count when the header is good, the size is exactly the
/// header and its rows, and the rows' CRC holds. The installers check the `.ffw`'s `airlines.bin` this way (it has
/// no build header: the table is the same for every build, decision 495).
pub fn check_table(b: &[u8]) -> Option<u16> {
    let mut r = |a: u32, buf: &mut [u8]| {
        let o = (a - AIRLINES.start) as usize;
        b.get(o..o + buf.len()).map(|s| buf.copy_from_slice(s)).is_some()
    };
    let n = check(&mut r)?;
    (b.len() == HEADER + n as usize * ROW).then_some(n)
}

/// What [`pack_csv`] made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packed {
    /// The table's bytes in `out` (header and rows).
    pub len: usize,
    pub rows: u16,
    /// Lines left out: an IATA code that isn't two characters, or one already taken by an earlier line.
    pub skipped: u16,
}

/// Packs the airline list's CSV (data.ferritefw.dev's `airlines/airlines.csv`: a header line naming `iata`, `icao`
/// and `name` among its columns) into `out`, as `tools/mkairlines.py` does: codes upper-cased, the ICAO code cut to
/// 3 and the name to [`NAME`] bytes, the rows sorted by IATA code, a code that comes twice keeping its first row.
/// A non-ASCII character becomes `?` (the list is ASCII: its build checks; mkairlines.py drops accents first).
/// Fields may be quoted (`""` inside quotes is a quote). None when the header lacks a column, or the rows don't fit
/// `out` or the region.
pub fn pack_csv(csv: &str, out: &mut [u8]) -> Option<Packed> {
    let mut lines = csv.lines().filter(|l| !l.trim().is_empty());
    let head = lines.next()?;
    let col = |name: &str| {
        let mut f = Fields::new(head);
        let mut i = 0;
        while let Some((v, n)) = f.next_field() {
            if v[..n].eq_ignore_ascii_case(name.as_bytes()) {
                return Some(i);
            }
            i += 1;
        }
        None
    };
    let (ci, cc, cn) = (col("iata")?, col("icao")?, col("name")?);
    let (mut rows, mut skipped) = (0usize, 0u16);
    for line in lines {
        let (mut iata, mut icao, mut name) = (([0u8; 64], 0), ([0u8; 64], 0), ([0u8; 64], 0));
        let mut f = Fields::new(line);
        let mut i = 0;
        while let Some(v) = f.next_field() {
            if i == ci {
                iata = v;
            } else if i == cc {
                icao = v;
            } else if i == cn {
                name = v;
            }
            i += 1;
        }
        let code = &mut iata.0[..iata.1];
        code.make_ascii_uppercase();
        if code.len() != 2 {
            skipped += 1;
            continue;
        }
        let code = [code[0], code[1]];
        let at = |k: usize| HEADER + k * ROW;
        if (0..rows).any(|k| out[at(k)..at(k) + 2] == code) {
            skipped += 1;
            continue;
        }
        if rows >= MAX_ROWS as usize || at(rows + 1) > out.len() {
            return None;
        }
        icao.0[..icao.1].make_ascii_uppercase();
        out[at(rows)..at(rows + 1)].copy_from_slice(&row(&code, &icao.0[..icao.1], &name.0[..name.1]));
        rows += 1;
    }
    // Insertion sort by code, in place (a few hundred rows, once per pack): the rows' order stays stable.
    for k in 1..rows {
        let mut j = k;
        while j > 0 && out[HEADER + (j - 1) * ROW..][..2] > out[HEADER + j * ROW..][..2] {
            let (a, b) = out[HEADER + (j - 1) * ROW..HEADER + (j + 1) * ROW].split_at_mut(ROW);
            a.swap_with_slice(b);
            j -= 1;
        }
    }
    let len = HEADER + rows * ROW;
    if out.len() < HEADER {
        return None;
    }
    let h = header(&out[HEADER..len]);
    out[..HEADER].copy_from_slice(&h);
    Some(Packed { len, rows: rows as u16, skipped })
}

/// A CSV line's fields, each trimmed and as ASCII (another character: `?`), at most 64 bytes kept.
struct Fields<'a> {
    s: core::iter::Peekable<core::str::Chars<'a>>,
    done: bool,
}

impl<'a> Fields<'a> {
    fn new(line: &'a str) -> Self {
        Fields { s: line.chars().peekable(), done: false }
    }

    fn next_field(&mut self) -> Option<([u8; 64], usize)> {
        if self.done {
            return None;
        }
        let (mut v, mut n, mut quoted) = ([0u8; 64], 0usize, false);
        loop {
            let c = match self.s.next() {
                None => {
                    self.done = true;
                    break;
                }
                Some('"') if quoted && self.s.peek() == Some(&'"') => {
                    self.s.next();
                    '"'
                }
                Some('"') => {
                    quoted = !quoted;
                    continue;
                }
                Some(',') if !quoted => break,
                Some(c) => c,
            };
            if n < v.len() {
                v[n] = if c.is_ascii() { c as u8 } else { b'?' };
                n += 1;
            }
        }
        let s = v[..n].trim_ascii();
        let (a, len) = (s.as_ptr() as usize - v.as_ptr() as usize, s.len());
        v.copy_within(a..a + len, 0);
        Some((v, len))
    }
}

/// The test fixture's airlines (`tools/mkairlines-fixture.csv`), sorted by IATA code: the simulator writes them to
/// its flash, the tests look them up.
#[cfg(not(target_os = "none"))]
pub const FIXTURE: [(&[u8; 2], &str, &str); 10] = [
    (b"AA", "AAL", "American Airlines"),
    (b"AC", "ACA", "Air Canada"),
    (b"AS", "ASA", "Alaska Airlines"),
    (b"DL", "DAL", "Delta Air Lines"),
    (b"F8", "FLE", "Flair Airlines"),
    (b"PD", "POE", "Porter Airlines"),
    (b"QK", "JZA", "Jazz Aviation"),
    (b"TS", "TSC", "Air Transat"),
    (b"UA", "UAL", "United Airlines"),
    (b"WS", "WJA", "WestJet"),
];

/// [`FIXTURE`] as the table's bytes (header and rows).
#[cfg(not(target_os = "none"))]
pub fn fixture(out: &mut [u8; HEADER + FIXTURE.len() * ROW]) {
    for (k, (iata, icao, name)) in FIXTURE.iter().enumerate() {
        out[HEADER + k * ROW..HEADER + (k + 1) * ROW].copy_from_slice(&row(iata, icao.as_bytes(), name.as_bytes()));
    }
    let h = header(&out[HEADER..]);
    out[..HEADER].copy_from_slice(&h);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn reader(img: &[u8]) -> impl FnMut(u32, &mut [u8]) -> bool + '_ {
        move |a, b| {
            let o = (a - AIRLINES.start) as usize;
            match img.get(o..o + b.len()) {
                Some(s) => {
                    b.copy_from_slice(s);
                    true
                }
                None => {
                    b.fill(0xFF);
                    true
                }
            }
        }
    }

    fn table() -> Vec<u8> {
        let mut t = [0u8; HEADER + FIXTURE.len() * ROW];
        fixture(&mut t);
        t.to_vec()
    }

    /// ACARS-6: a binary search finds every airline in the table and nothing else.
    #[test]
    fn finds_every_fixture_airline_and_no_other() {
        let t = table();
        let mut r = reader(&t);
        let n = check(&mut r).unwrap();
        assert_eq!(n, 10);
        for (iata, icao, name) in FIXTURE {
            let a = lookup(&mut r, n, *iata).unwrap();
            assert_eq!((a.icao(), a.name()), (icao.as_bytes(), name.as_bytes()));
        }
        for miss in [*b"A0", *b"AB", *b"ZZ", *b"00", *b"WT"] {
            assert_eq!(lookup(&mut r, n, miss), None);
        }
    }

    /// ACARS-6: no table, another version or a changed row: none (the screen shows the code).
    #[test]
    fn erased_or_damaged_tables_are_refused() {
        let erased = [0xFFu8; 64];
        assert_eq!(check(&mut reader(&erased)), None);
        let mut t = table();
        t[HEADER + 7] ^= 1;
        assert_eq!(check(&mut reader(&t)), None, "a row changed: the CRC fails");
        let mut t = table();
        t[4] = 2;
        assert_eq!(check(&mut reader(&t)), None, "another version");
        assert_eq!(check(&mut |_, _| false), None, "no flash");
    }

    /// ACARS-6: 32 KB holds every airline with an IATA code.
    #[test]
    fn the_fixture_is_sorted_and_fits() {
        assert!(FIXTURE.windows(2).all(|w| w[0].0 < w[1].0));
        const { assert!(MAX_ROWS >= 1000, "room for every airline with an IATA code") };
    }

    /// ACARS-6: `tools/mkairlines.py` makes the same bytes from the fixture's CSV (its output is kept beside it).
    #[test]
    fn the_python_packer_agrees() {
        let csv = include_str!("../../../tools/mkairlines-fixture.csv");
        let bin = include_bytes!("../../../tools/mkairlines-fixture.bin");
        let mut rows = Vec::new();
        let mut lines: Vec<Vec<&str>> = csv.lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.split(',').collect()).collect();
        lines.sort_by(|a, b| a[0].cmp(b[0]));
        for f in &lines {
            let iata: [u8; 2] = f[0].as_bytes().try_into().unwrap();
            rows.extend_from_slice(&row(&iata, f[1].as_bytes(), f[2].as_bytes()));
        }
        let mut want = header(&rows).to_vec();
        want.extend(rows);
        assert_eq!(&bin[..], &want[..]);
        assert_eq!(&bin[..], &table()[..], "and FIXTURE is the CSV");
        let mut out = [0u8; 1024];
        let p = pack_csv(csv, &mut out).unwrap();
        assert_eq!(&out[..p.len], &bin[..], "pack_csv makes mkairlines.py's bytes");
        assert_eq!((p.rows, p.skipped), (10, 0));
    }

    /// ACARS-6, decision 495: the list every `.ffw` carries (`tools/airlines.csv`) packs whole and every airline in
    /// it is found; the in-memory check takes the table and refuses it cut or padded.
    #[test]
    fn the_shipped_list_packs_and_every_airline_is_found() {
        let csv = include_str!("../../../tools/airlines.csv");
        let mut out = std::vec![0u8; (AIRLINES.end - AIRLINES.start) as usize];
        let p = pack_csv(csv, &mut out).unwrap();
        let t = &out[..p.len];
        assert_eq!(p.skipped, 0, "every line has its own two-letter code");
        assert_eq!(check_table(t), Some(p.rows));
        assert_eq!(check_table(&t[..t.len() - 1]), None);
        let mut longer = t.to_vec();
        longer.push(0);
        assert_eq!(check_table(&longer), None);
        let mut r = reader(t);
        let n = check(&mut r).unwrap();
        assert_eq!(n as usize, csv.lines().skip(1).filter(|l| !l.trim().is_empty()).count());
        for l in csv.lines().skip(1).filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = l.split(',').collect();
            let a = lookup(&mut r, n, f[0].as_bytes().try_into().unwrap()).unwrap_or_else(|| panic!("{} not found", f[0]));
            assert_eq!((a.icao(), a.name()), (f[1].as_bytes(), &f[2].as_bytes()[..f[2].len().min(NAME)]), "{l}");
        }
    }

    /// The CSV parser: quoted fields, columns in another order, codes upper-cased, duplicates and bad codes skipped.
    #[test]
    fn pack_csv_reads_quotes_order_and_skips() {
        let csv = "name,note,ICAO,iata\n\"Air, \"\"Quoted\"\"\",x,abc,zz\nFirst,,AAA,AA\nSecond,,BBB,AA\nBad,,CCC,A\n";
        let mut out = [0u8; 256];
        let p = pack_csv(csv, &mut out).unwrap();
        assert_eq!((p.rows, p.skipped), (2, 2));
        {
            let mut r = reader(&out[..p.len]);
            let a = lookup(&mut r, 2, *b"ZZ").unwrap();
            assert_eq!((a.icao(), a.name()), (&b"ABC"[..], &b"Air, \"Quoted\""[..]));
            assert_eq!(lookup(&mut r, 2, *b"AA").unwrap().name(), b"First");
        }
        assert_eq!(pack_csv("iata,name\nAA,x\n", &mut out), None, "no icao column");
        assert_eq!(pack_csv(csv, &mut out[..HEADER + ROW]), None, "too small");
    }

    /// Decision 495: ferrite's copy of the list is data.ferritefw.dev's (the data repo beside this one, when it's
    /// there), so the two don't drift apart silently. Copy `../data/airlines/airlines.csv` over `tools/airlines.csv`.
    #[test]
    fn the_shipped_list_is_the_data_repos() {
        let ours = include_str!("../../../tools/airlines.csv");
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../data/airlines/airlines.csv");
        match std::fs::read_to_string(path) {
            Ok(theirs) => assert!(theirs == ours, "tools/airlines.csv differs from {path}: copy it over"),
            Err(_) => std::eprintln!("skipped: {path} not found"),
        }
    }
}
