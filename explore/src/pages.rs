//! The pages: a [`Snap`] in, text rows out ([`compose`]), drawn on any ferrite-ui panel ([`View`]): the ST7789 on
//! the radio, a frame buffer on the PC (tests/render.rs writes target/explore/*.png). No hardware here.
//!
//! Landscape 320 x 240: a title bar, ten rows of UI_12, two footer rows that always say how to get out. [`View`]
//! redraws only the rows whose text changed (the bit-banged bus at 8 MHz is slow).
use crate::nav::{Hold, KEY_NAME, KEY_PIN};
use crate::snap::{self, Snap};
use ferrite_ui::assets::{UI_12, UI_15B};
use ferrite_ui::gfx::{Align, Gfx, AMBER, BG, BLUE, GREEN, LINE, RED, SUB, SURFACE, TEXT};
use ferrite_ui::panel::{H, W};
use ferrite_ui::text::Buf;
use ufmt::uwrite;

pub const ROWS: usize = 10;
const TITLE_H: i32 = 22;
const ROW_H: i32 = 17;
const ROW_Y: i32 = TITLE_H + 2;
const FOOT_Y: i32 = H - 2 * ROW_H - 1;
const X: i32 = 6;

/// The fixed pages, then the CRC pages (as many as the chip needs).
pub const KEYS: usize = 0;
pub const INPUTS: usize = 1;
pub const MIC: usize = 2;
pub const ANALOG: usize = 3;
pub const FLASH: usize = 4;
pub const CHIPS: usize = 5;
pub const SERIAL: usize = 6;
pub const ABOUT: usize = 7;
const FIXED: usize = 8;
const NAMES: [&str; FIXED] = ["Keys", "Inputs", "Mic", "Analog", "SPI flash", "Chips", "Serial", "About"];
/// The Keys page: cells per row and their pitch.
const GRID_COLS: usize = 5;
const GRID_W: i32 = 62;

/// CRC rows on the flash page, and on each CRC page; four blocks a row.
const FLASH_CRC_ROWS: usize = 5;
const PER_ROW: usize = 4;
const FIRST_ON_PAGES: usize = FLASH_CRC_ROWS * PER_ROW;
const PER_PAGE: usize = ROWS * PER_ROW;

/// How many pages there are now (the CRC pages once the chip's size is known).
pub fn count(s: &Snap) -> usize {
    FIXED + s.flash.blocks().saturating_sub(FIRST_ON_PAGES).div_ceil(PER_PAGE)
}

pub type Text = Buf<64>;

#[derive(Clone, Copy)]
pub struct Row {
    pub text: Text,
    pub color: u16,
    /// A grid row (the Keys page): `\t`-separated cells at [`GRID_W`], each amber when its bit in `hot` is set,
    /// green when in `seen`, else `color`.
    pub grid: bool,
    pub hot: u8,
    pub seen: u8,
}

impl Default for Row {
    fn default() -> Self {
        Row { text: Text::new(), color: TEXT, grid: false, hot: 0, seen: 0 }
    }
}

pub struct Screen {
    pub title: Text,
    pub page: Text,
    pub rows: [Row; ROWS],
    pub foot: [Row; 2],
    /// A fault screen: the title in red.
    pub alarm: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Screen { title: Text::new(), page: Text::new(), rows: [Row::default(); ROWS], foot: [Row::default(); 2], alarm: false }
    }
}

struct W8<'a>(&'a mut Screen, usize);

impl W8<'_> {
    fn row(&mut self, color: u16) -> &mut Text {
        let i = self.1.min(ROWS - 1);
        self.1 += 1;
        self.0.rows[i].color = color;
        &mut self.0.rows[i].text
    }
}

fn hex2(t: &mut Text, b: &[u8]) {
    for (i, x) in b.iter().enumerate() {
        if i > 0 {
            t.push(b" ");
        }
        let _ = uwrite!(t, "{:02X}", *x);
    }
}

fn bits(t: &mut Text, v: u16) {
    for i in (0..16).rev() {
        t.push(if v >> i & 1 != 0 { b"1" } else { b"0" });
        if i % 4 == 0 && i > 0 {
            t.push(b" ");
        }
    }
}

fn mv(raw: u16) -> u32 {
    raw as u32 * 3300 / 4095
}

fn up_down(t: &mut Text, down: bool) {
    t.push(if down { b"DOWN" } else { b"up" });
}

/// The mic's wire codes by stock's table (keypad.md; names unchecked).
const MIC_KEYS: [&str; 26] = [
    "?00", "MENU", "A/B", "EXIT", "UP", "V/M", "APRS", "DOWN", "P1", "P2", "1", "2", "3", "4", "5", "6", "7", "8", "9", "*",
    "0", "#", "knob+", "knob-", "knob++", "knob--",
];

fn mic_type(t: u8) -> &'static str {
    match t {
        0x10 => "down",
        0x20 => "repeat",
        0x30 => "knob",
        0x40 => "long",
        0x80 => "up",
        _ => "type?",
    }
}

fn mic_decode(t: &mut Text, f: &[u8]) {
    if f.len() == 4 && f[0] == ferrite_core::mic::START {
        if snap::sum_ok(f) {
            t.push(b"  ok ");
            t.push(mic_type(f[1]).as_bytes());
            t.push(b" ");
            t.push(MIC_KEYS.get(f[2] as usize).copied().unwrap_or("code?").as_bytes());
        } else {
            t.push(b"  bad sum");
        }
    } else if f.len() > snap::BURST_MAX {
        t.push(b"  ..");
    }
}

/// The page's rows into `out` (everything but the footer's first row is page text).
pub fn compose(page: usize, s: &Snap, out: &mut Screen) {
    *out = Screen::default();
    let n = count(s);
    let page = page % n;
    if page < FIXED {
        out.title.push(NAMES[page].as_bytes());
    } else {
        let _ = uwrite!(out.title, "Flash CRCs {}/{}", page - FIXED + 1, n - FIXED);
    }
    let _ = uwrite!(out.page, "{}/{}", page + 1, n);
    let mut w = W8(out, 0);
    match page {
        KEYS => keys(s, &mut w),
        INPUTS => inputs(s, &mut w),
        MIC => mic(s, &mut w),
        ANALOG => analog(s, &mut w),
        FLASH => flash(s, &mut w),
        CHIPS => chips(s, &mut w),
        SERIAL => serial(s, &mut w),
        ABOUT => about(s, &mut w),
        _ => {
            let first = FIRST_ON_PAGES + (page - FIXED) * PER_PAGE;
            crc_rows(s, &mut w, first, ROWS);
        }
    }
    footer(s, page, out);
}

fn footer(s: &Snap, page: usize, out: &mut Screen) {
    let f = &mut out.foot;
    match s.hold {
        Some((h, left)) => {
            f[0].color = AMBER;
            f[0].text.push(if h == Hold::Off { b"OFF in " } else { b"BOOTLOADER in " });
            let _ = uwrite!(f[0].text, "{}.{} s: let go to cancel", left / 1000, left % 1000 / 100);
        }
        None if page == KEYS => {
            f[0].color = SUB;
            f[0].text.push(b"Keys under test. Next page: tap PE0 (knob)");
        }
        None => {
            f[0].color = SUB;
            f[0].text.push(b"Next: turn knob or tap a key. Back: tap PE0");
        }
    }
    f[1].color = TEXT;
    f[1].text.push(b"Hold PE0 (knob) 2s: OFF. Hold PC1 2s: BOOT");
}

/// The Keys page's names: the front keys by pin and stock's name, then the rest (mic names by stock's wire table).
const GRID_FRONT: [&str; 10] = ["C0 \"-\"", "C1 EXIT", "C2 MENU", "C3 BAND", "C4 PUSH", "E0 KNOB", "PTT E2", "PTT E3", "Knob <", "Knob >"];

fn cell_name(i: usize) -> &'static str {
    if i < snap::CELL_MIC {
        GRID_FRONT[i]
    } else {
        MIC_KEYS[i - snap::CELL_MIC + 1]
    }
}

fn grid_row(w: &mut W8, g: &snap::KeyGrid, first: usize) {
    let i = w.1.min(ROWS - 1);
    w.1 += 1;
    let r = &mut w.0.rows[i];
    *r = Row { grid: true, color: SUB, ..Row::default() };
    for k in 0..GRID_COLS {
        let c = first + k;
        if c >= snap::CELLS {
            break;
        }
        if k > 0 {
            r.text.push(b"\t");
        }
        r.text.push(cell_name(c).as_bytes());
        r.hot |= ((g.hot >> c & 1) as u8) << k;
        r.seen |= ((g.seen >> c & 1) as u8) << k;
    }
}

fn keys(s: &Snap, w: &mut W8) {
    w.row(SUB).push(b"Amber: held. Green: done. Grey: not yet");
    grid_row(w, &s.grid, 0);
    grid_row(w, &s.grid, GRID_COLS);
    w.row(SUB).push(b"Mic (names from stock's wire table)");
    for r in 0..5 {
        grid_row(w, &s.grid, snap::CELL_MIC + r * GRID_COLS);
    }
    let n = (s.grid.seen & ((1u64 << snap::CELLS) - 1)).count_ones();
    let _ = uwrite!(w.row(if n as usize == snap::CELLS { GREEN } else { TEXT }), "pressed {} of {}", n, snap::CELLS);
}

fn inputs(s: &Snap, w: &mut W8) {
    w.row(SUB).push(b"Port   bit 15 .. 0 (1 = high)      hex");
    for (i, p) in b"ABCDE".iter().enumerate() {
        let t = w.row(TEXT);
        t.push(b"P");
        t.push(&[*p]);
        t.push(b"   ");
        bits(t, s.idr[i]);
        let _ = uwrite!(t, "   {:04X}", s.idr[i]);
    }
    for half in [0..3, 3..6] {
        let any = half.clone().any(|i| s.keys & 1 << i != 0);
        let t = w.row(if any { AMBER } else { TEXT });
        for i in half {
            if !t.is_empty() {
                t.push(b"   ");
            }
            t.push(&KEY_PIN[i].as_bytes()[1..]);
            t.push(b" ");
            t.push(KEY_NAME[i].as_bytes());
            t.push(b": ");
            up_down(t, s.keys & 1 << i != 0);
            if s.armed & 1 << i == 0 {
                t.push(b"*");
            }
        }
    }
    let pin = |port: usize, n: u32| s.idr[port] >> n & 1 != 0;
    let (a, b) = (!pin(4, 2), !pin(4, 3));
    let t = w.row(if a || b { AMBER } else { TEXT });
    t.push(b"PTT E2 (A?): ");
    up_down(t, a);
    t.push(b"  E3 (B?): ");
    up_down(t, b);
    let _ = uwrite!(t, "   C7 {} C8 {}", pin(2, 7) as u8, pin(2, 8) as u8);
    let t = w.row(TEXT);
    let _ = uwrite!(t, "Knob B5 {} B4 {}  count {}  bad {}", pin(1, 5) as u8, pin(1, 4) as u8, s.enc, s.enc_bad);
}

fn mic(s: &Snap, w: &mut W8) {
    let m = &s.mic;
    w.row(SUB).push(b"UART4 RX only, PC11 at 9600. PC10 not driven");
    let _ = uwrite!(w.row(TEXT), "bytes {} bursts {} ok {} bad {} sent {}", m.uart.bytes, m.n_bursts, m.frames_ok, m.frames_bad, m.replies);
    let errs = m.uart.framing + m.uart.overrun + m.uart.noise;
    let _ = uwrite!(
        w.row(if errs > 0 { RED } else { TEXT }),
        "framing errors {}  overrun {}  noise {}",
        m.uart.framing,
        m.uart.overrun,
        m.uart.noise
    );
    let t = w.row(GREEN);
    t.push(b"last good ");
    match m.last_ok {
        Some(f) => {
            hex2(t, &f);
            mic_decode(t, &f);
        }
        None => t.push(b"none yet: press a mic key"),
    }
    w.row(SUB).push(b"newest bursts (10 ms gap ends one):");
    for b in m.bursts.iter().take(5) {
        if b.len == 0 {
            w.row(SUB).push(b"-");
            continue;
        }
        let t = w.row(TEXT);
        hex2(t, b.bytes());
        if b.len as usize > snap::BURST_MAX {
            let _ = uwrite!(t, " (+{})", b.len as usize - snap::BURST_MAX);
        }
        mic_decode(t, b.bytes());
    }
}

fn analog(s: &Snap, w: &mut W8) {
    let a = &s.analog;
    if !a.valid {
        w.row(SUB).push(b"ADC1 not read yet");
        return;
    }
    let vdda = if a.vref > 0 { 1200 * 4095 / a.vref as u32 } else { 0 };
    let _ = uwrite!(w.row(TEXT), "PA0 VOX/mic level   raw {}   {} mV", a.pa0, mv(a.pa0));
    let p1 = mv(a.pa1);
    let _ = uwrite!(w.row(TEXT), "PA1 supply sense    raw {}   {} mV", a.pa1, p1);
    let t = w.row(AMBER);
    if let Some(r) = (13_800 * 100u32).checked_div(p1) {
        let _ = uwrite!(t, "  divider if 13.8 V now: x{}.{}{}", r / 100, r % 100 / 10, r % 10);
    } else {
        t.push(b"  divider: PA1 reads 0");
    }
    let g = p1 * 6;
    let _ = uwrite!(w.row(SUB), "  guess at x6 (unchecked): {}.{} V", g / 1000, g % 1000 / 100);
    let _ = uwrite!(w.row(TEXT), "PA2 RX audio (APRS)  raw {}   {} mV", a.pa2, mv(a.pa2));
    let _ = uwrite!(w.row(TEXT), "  last second: min {}  max {}", a.pa2_min, a.pa2_max);
    let vts = mv(a.temp) as i32;
    let c10 = 250 + (1280 - vts) * 100 / 426;
    let _ = uwrite!(w.row(TEXT), "MCU temp  raw {}  {} mV  about {} C", a.temp, vts, c10 / 10);
    let _ = uwrite!(w.row(TEXT), "VREFINT  raw {}  so VDDA {} mV", a.vref, vdda);
    w.row(SUB).push(b"mV at 3.3 V full scale. Temp: V25 1.28 V");
}

fn crc_rows(s: &Snap, w: &mut W8, first: usize, rows: usize) {
    let f = &s.flash;
    let blank = snap::blank_crc();
    for r in 0..rows {
        let b0 = first + r * PER_ROW;
        if b0 >= f.blocks() {
            break;
        }
        let t = w.row(TEXT);
        let _ = uwrite!(t, "{:02X}:", b0);
        for b in b0..(b0 + PER_ROW).min(f.blocks()) {
            t.push(b"\t");
            if b >= f.done as usize {
                t.push(b"........");
            } else if f.crcs[b] == blank {
                t.push(b"-");
            } else {
                let _ = uwrite!(t, "{:08X}", f.crcs[b]);
            }
        }
    }
}

fn flash(s: &Snap, w: &mut W8) {
    let f = &s.flash;
    let t = w.row(if f.size > 0 { TEXT } else { RED });
    let _ = uwrite!(t, "JEDEC {:06X}  {}  ", f.jedec, ferrite_core::chipid::flash_vendor(f.jedec));
    if f.size > 0 {
        let _ = uwrite!(t, "{} KB", f.size / 1024);
    } else {
        t.push(b"size unknown");
    }
    let t = w.row(TEXT);
    let _ = uwrite!(t, "status {:02X}  UID ", f.status);
    for b in f.uid {
        let _ = uwrite!(t, "{:02X}", b);
    }
    let t = w.row(if f.whole.is_some() { GREEN } else { AMBER });
    match f.whole {
        Some(c) => {
            let _ = uwrite!(t, "whole chip CRC-32 {:08X}", c);
        }
        None if f.size > 0 => {
            let _ = uwrite!(t, "reading (read only): {}/{} blocks", f.done, f.blocks());
        }
        None => t.push(b"no CRCs: size unknown"),
    }
    w.row(SUB).push(b"CRC-32 per 64 KB block; row = addr >> 16");
    w.row(SUB).push(b"- = blank (all FF); more on the next pages");
    crc_rows(s, w, 0, FLASH_CRC_ROWS);
}

fn chips(s: &Snap, w: &mut W8) {
    for (i, cs) in ["PE8", "PE15"].iter().enumerate() {
        let b = &s.bk[i];
        let t = w.row(if !b.read { SUB } else if b.id_found { GREEN } else { RED });
        let _ = uwrite!(t, "BK4829 #{} (CS {}): ", i, cs);
        if !b.read {
            t.push(b"not read");
        } else if b.id_found {
            t.push(b"REG_00 = 4829, found");
        } else {
            t.push(b"no 4829 in REG_00");
        }
        let t = w.row(TEXT);
        let _ = uwrite!(t, "   REG_00 reads {:04X}  ", b.reg00);
        if b.id_found {
            t.push(if b.after_fall { b"(after fall)" } else { b"(before fall)" });
        }
    }
    w.row(SUB).push(b"Read only: one read of REG_00 each (address");
    w.row(SUB).push(b"byte 0x80); no BK4829 register is written.");
    w.row(TEXT).push(b"SI4732: held in reset (PA6 low), not probed.");
    let t = w.row(TEXT);
    let _ = uwrite!(t, "MCU {:08X} {}", s.sys.idcode, ferrite_core::chipid::mcu_name(s.sys.idcode).unwrap_or("?"));
    let _ = uwrite!(w.row(TEXT), "  {} KB flash, {} MHz (HICK)", s.sys.flash_kb, s.sys.mhz);
    let t = w.row(TEXT);
    let _ = uwrite!(t, "  UID {:08X} {:08X} {:08X}", s.sys.uid[0], s.sys.uid[1], s.sys.uid[2]);
}

fn uart_line(t: &mut Text, u: &snap::Uart) {
    let _ = uwrite!(t, "   bytes {}  framing {}  overrun {}", u.bytes, u.framing, u.overrun);
}

fn serial(s: &Snap, w: &mut W8) {
    let t = w.row(TEXT);
    t.push(b"GPS USART3 RX PB11 9600, PA8 low: ");
    t.push(if s.gps_on { b"on" } else { b"off" });
    uart_line(w.row(if s.gps.uart.framing > 0 { AMBER } else { TEXT }), &s.gps.uart);
    for l in s.gps.lines.iter() {
        w.row(SUB).push(&l.bytes()[..l.bytes().len().min(44)]);
    }
    let t = w.row(if s.bt_on { AMBER } else { TEXT });
    t.push(b"BT USART1 RX PA10 115200: ");
    t.push(if s.bt_on { b"ON (PB9, PA3 high)" } else { b"off (PB9, PA3 low)" });
    uart_line(w.row(TEXT), &s.bt.uart);
    for l in s.bt.lines.iter().take(2) {
        w.row(SUB).push(&l.bytes()[..l.bytes().len().min(44)]);
    }
    w.row(AMBER).push(b"Hold a front key (not PC1) 1 s: BT on/off");
}

fn about(s: &Snap, w: &mut W8) {
    let t = w.row(TEXT);
    t.push(b"rm08-explore ");
    t.push(ferrite_core::VERSION.as_bytes());
    t.push(b", build ");
    t.push(ferrite_core::BUILD.as_bytes());
    w.row(TEXT).push(b"Read-only test image for the RM-08 (8 MHz).");
    w.row(SUB).push(b"Shows pins, keys, mic bytes, ADC, SPI flash");
    w.row(SUB).push(b"CRCs, BK4829 IDs, GPS and Bluetooth bytes.");
    w.row(SUB).push(b"Never writes SPI/MCU flash, never transmits,");
    w.row(SUB).push(b"sends nothing on any port, PC10/PC11 inputs.");
    w.row(TEXT).push(b"Off: hold the power knob 2 s, then let go.");
    w.row(TEXT).push(b"Bootloader: hold the key on PC1 (EXIT?) 2 s.");
    let _ = uwrite!(
        w.row(SUB),
        "up {} s  reset {:02X}  armed keys {:02X}",
        s.now_ms / 1000,
        s.sys.reset_cause,
        s.armed
    );
    if let Some(n) = s.note {
        w.row(AMBER).push(n.as_bytes());
    }
}

/// The fault path's screen: everything is stopped in the safe state; only the exits work.
pub fn fault(pc: Option<u32>, out: &mut Screen) {
    *out = Screen::default();
    out.alarm = true;
    out.title.push(b"FAULT: stopped, safe state");
    let mut w = W8(out, 0);
    let t = w.row(AMBER);
    match pc {
        Some(pc) => {
            let _ = uwrite!(t, "pc 0x{:08X}  (write it down)", pc);
        }
        None => t.push(b"a stray interrupt or a panic (no pc)"),
    }
    w.row(TEXT).push(b"RF paths and TX enable low, speaker muted,");
    w.row(TEXT).push(b"red LED on. Nothing else runs.");
    out.foot[0].color = SUB;
    out.foot[0].text.push(b"Keys must be let go once first.");
    out.foot[1].color = TEXT;
    out.foot[1].text.push(b"Hold PE0 (knob) 2s: OFF. Hold PC1 2s: BOOT");
}

/// Short screens for the exits themselves.
pub fn message(title: &[u8], lines: &[&[u8]], out: &mut Screen) {
    *out = Screen::default();
    out.title.push(title);
    let mut w = W8(out, 0);
    for l in lines {
        w.row(TEXT).push(l);
    }
}

fn fnv(s: &[u8], c: u16) -> u32 {
    let mut h = 0x811C_9DC5u32 ^ c as u32;
    for &b in s {
        h = (h ^ b as u32).wrapping_mul(0x0100_0193);
    }
    h
}

/// Draws [`Screen`]s, each row only when it changed.
pub struct View {
    hash: [u32; ROWS + 3],
    clean: bool,
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}

impl View {
    pub const fn new() -> Self {
        View { hash: [0; ROWS + 3], clean: false }
    }

    /// The next draw clears the screen and draws every row.
    pub fn invalidate(&mut self) {
        self.clean = false;
    }

    pub fn draw(&mut self, lcd: &mut impl Gfx, s: &Screen) {
        if !self.clean {
            lcd.fill(0, 0, W, H, BG);
            self.hash = [0; ROWS + 3];
            self.clean = true;
        }
        // title bar
        let mut th = Text::new();
        th.push(s.title.as_bytes());
        th.push(b"|");
        th.push(s.page.as_bytes());
        let h = fnv(th.as_bytes(), s.alarm as u16);
        if h != self.hash[0] {
            self.hash[0] = h;
            let bar = if s.alarm { RED } else { SURFACE };
            lcd.fill(0, 0, W, TITLE_H, bar);
            lcd.text4(X, 16, s.title.as_bytes(), &UI_15B, if s.alarm { TEXT } else { BLUE }, bar);
            lcd.text4_aligned(W - X, 16, Align::Right, s.page.as_bytes(), &UI_15B, SUB, bar);
        }
        for (i, r) in s.rows.iter().enumerate() {
            self.row(lcd, 1 + i, ROW_Y + i as i32 * ROW_H, r);
        }
        if self.hash[ROWS + 1] == 0 {
            lcd.fill(0, FOOT_Y - 2, W, 1, LINE);
        }
        for (i, r) in s.foot.iter().enumerate() {
            self.row(lcd, ROWS + 1 + i, FOOT_Y + i as i32 * ROW_H, r);
        }
    }

    fn row(&mut self, lcd: &mut impl Gfx, slot: usize, y: i32, r: &Row) {
        let h = fnv(r.text.as_bytes(), r.color ^ (r.hot as u16) << 8 ^ r.seen as u16 ^ (r.grid as u16) << 15) | 1;
        if h == self.hash[slot] {
            return;
        }
        self.hash[slot] = h;
        lcd.fill(0, y, X, ROW_H, BG);
        let mut x = X;
        for (k, seg) in r.text.as_bytes().split(|&c| c == b'\t').enumerate() {
            let at = if r.grid { grid_tab(k) } else { tab(k) };
            if at > x {
                lcd.fill(x, y, at - x, ROW_H, BG);
            }
            let color = match (r.grid, r.hot >> k & 1 != 0, r.seen >> k & 1 != 0) {
                (true, true, _) => AMBER,
                (true, false, true) => GREEN,
                _ => r.color,
            };
            x = at + if seg.is_empty() { 0 } else { lcd.text4(at, y + 13, seg, &UI_12, color, BG) };
        }
        // the rest of the row
        lcd.fill(x, y, W - x, ROW_H, BG);
    }
}

/// Where a row's `\t`-separated cell k starts: a 28 px label, then 72 px columns (the CRC rows).
fn tab(k: usize) -> i32 {
    if k == 0 { X } else { X + 28 + (k as i32 - 1) * 72 }
}

/// Where a grid row's cell k starts.
fn grid_tab(k: usize) -> i32 {
    X + k as i32 * GRID_W
}

/// How far right a row's text reaches, px.
pub fn row_end(text: &[u8]) -> i32 {
    row_end_in(text, false)
}

/// The same for a grid row (`grid`), whose cells sit at [`GRID_W`]; a cell wider than its pitch counts as too wide.
pub fn row_end_in(text: &[u8], grid: bool) -> i32 {
    let mut end = X;
    for (k, seg) in text.split(|&c| c == b'\t').enumerate() {
        let w = ferrite_ui::gfx::text4_width(seg, &UI_12);
        if grid && w > GRID_W - 4 {
            return W;
        }
        end = if grid { grid_tab(k) } else { tab(k) } + w;
    }
    end
}
