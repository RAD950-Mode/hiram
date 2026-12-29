//! LINK-80.1: the screen to a viewer as drawing commands (`ferrite_ui::tee`), as the RM-08's firmware sends it over
//! Bluetooth (firmware's `display::Mirror`, whose steps this panel follows): through a 1 KB ring, a strip of rows at a
//! time, and the changes as they are drawn. The viewer's picture must be the panel's, pixel for pixel.

use super::*;
use crate::screens::nav::{ALL, MENU0};
use at32_usbd::screen::{Coder, Strips};
use ferrite_ui::canvas::Record;
use ferrite_ui::panel::{H, W};
use ferrite_ui::tee::{Tee, View, BASE};

const RING: usize = 1023;

struct Tap {
    fb: FrameBuffer,
    coder: Coder,
    tee: Tee,
    strips: Strips,
    ring: Vec<u8>,
    strip: bool,
    /// Pixels sent as pixels.
    raw: u32,
    /// The bytes the link takes in a pass.
    link: usize,
}

impl Tap {
    fn new() -> Self {
        let mut strips = Strips::new(H);
        strips.start();
        Tap { fb: FrameBuffer::new(), coder: Coder::new(), tee: Tee::new(), strips, ring: Vec::new(), strip: false, raw: 0, link: RING }
    }
    fn sync(&mut self) {
        let r = &mut self.ring;
        self.coder.sync(&mut |o| put(r, o));
        self.tee.synced();
    }
    fn rows(&mut self, (a, b): (i32, i32)) {
        self.coder.rows(a, b);
        self.tee.rows(a, b);
    }
    fn flush(&mut self, all: bool) {
        let (c, r) = (&mut self.coder, &mut self.ring);
        let out = &mut |o: &[u8]| c.raw(o, &mut |o| put(r, o));
        let Some((a, b)) = (if all { self.tee.finish(out) } else { self.tee.flush(out) }) else { return };
        if !self.strip {
            self.strips.drew(a, b);
            if self.coder.lost() {
                self.strips.missed(a, b);
            }
        }
    }
    fn missed(&mut self) {
        if self.coder.lost() && !self.strip {
            let (a, b) = self.coder.window_rows();
            self.strips.missed(a, b);
        }
    }
    /// The UI task's pass: the draw, then the next strip.
    fn pass(&mut self, t: &mut T, dev: &Device, st: &Table<'_>, v: &mut View) -> usize {
        let due = !self.strips.idle() && self.ring.is_empty();
        if self.coder.lost() && !due {
            self.sync();
        }
        self.rows(self.strips.sent_rows());
        t.app.render(self, &t.live, dev, st);
        self.flush(true);
        if let Some(rows) = self.strips.strip().filter(|_| due) {
            self.rows(rows);
            self.coder.count();
            if self.coder.lost() {
                self.sync();
            }
            self.strip = true;
            t.app.redraw_all();
            t.app.render(self, &t.live, dev, st);
            self.flush(true);
            self.strip = false;
            let n = self.coder.count();
            self.strips.done(!self.coder.lost(), n, RING as u32);
        }
        let sent = self.ring.len().min(self.link);
        v.feed(&self.ring.drain(..sent).collect::<Vec<_>>());
        sent
    }
}

fn put(r: &mut Vec<u8>, o: &[u8]) -> bool {
    let ok = r.len() + o.len() <= RING;
    if ok {
        r.extend_from_slice(o);
    }
    ok
}

impl Record for Tap {
    fn op(&mut self, op: u8) {
        self.flush(false);
        self.tee.put(&[BASE + op]);
    }
    fn put(&mut self, b: &[u8]) {
        self.tee.put(b);
    }
    fn fail(&mut self) {
        self.tee.fail();
    }
    fn wire(&self) -> bool {
        true
    }
}

impl Panel for Tap {
    fn window(&mut self, a: i32, b: i32, c: i32, d: i32) {
        if !self.strip {
            self.fb.window(a, b, c, d);
        }
        if !self.tee.muted() {
            self.flush(true);
            self.coder.window(a, b, c, d);
            if !self.strip {
                self.strips.drew(b, d + 1);
            }
            self.missed();
        }
    }
    fn push(&mut self, c: u16, n: u32) {
        if !self.strip {
            self.fb.push(c, n);
        }
        if !self.tee.muted() && !self.coder.lost() {
            self.raw += n;
            let r = &mut self.ring;
            self.coder.push(c, n, &mut |o| put(r, o));
            self.missed();
        }
    }
    fn push_buf(&mut self, px: &[u16]) {
        if !self.strip {
            self.fb.push_buf(px);
        }
        if !self.tee.muted() && !self.coder.lost() {
            self.raw += px.len() as u32;
            let r = &mut self.ring;
            self.coder.pixels(px, &mut |o| put(r, o));
            self.missed();
        }
    }
    fn offscreen(&self) -> bool {
        self.strip
    }
    fn rec(&mut self) -> Option<&mut dyn Record> {
        if self.strip {
            Some(self)
        } else {
            None
        }
    }
    fn tee(&mut self) -> Option<&mut dyn Record> {
        if self.strip || self.tee.muted() {
            None
        } else {
            Some(self)
        }
    }
    fn tee_mute(&mut self, on: bool) {
        self.tee.mute(on);
    }
}

fn dev() -> Device {
    Device { clock_min: Some(600), gps: GpsState::Fix, battery_pct: 80, ..Default::default() }
}

/// Passes until the viewer has everything: how many, and the bytes.
fn settle(p: &mut Tap, t: &mut T, v: &mut View) -> (usize, usize) {
    let (d, st) = (dev(), store());
    let (mut n, mut bytes) = (0, 0);
    loop {
        n += 1;
        assert!(n < 200 * RING / p.link, "the rounds never end: {:?}", t.app.screen());
        bytes += p.pass(t, &d, &st, v);
        if p.strips.idle() && !p.coder.lost() && p.ring.is_empty() {
            return (n, bytes);
        }
    }
}

fn same(p: &Tap, v: &View, what: &str) -> Option<std::string::String> {
    let bad: Vec<usize> = (0..(W * H) as usize).filter(|&i| p.fb.px[i] != v.px()[i]).collect();
    let (i, w) = (*bad.first()?, W as usize);
    Some(std::format!("{what}: {} pixels differ, the first at {}, {} ({:04X}, the viewer {:04X})", bad.len(), i % w, i / w, p.fb.px[i], v.px()[i]))
}

/// Every screen, dark and night red, opened while the viewer watches: its picture is the panel's, and all of it but an
/// SSTV picture comes as commands, a few KB at most.
#[test]
fn every_screen_reaches_the_viewer() {
    walk(RING);
}

/// The same on a link slower than the drawing: ops are lost, and the rows they were for go again.
#[test]
fn every_screen_reaches_a_slow_viewer() {
    walk(250);
}

fn walk(link: usize) {
    if ferrite_core::model::MODEL.id != 2 {
        return; // the RM-08 alone sends this stream: `tee::FONTS` has its fonts
    }
    let mut bad = Vec::new();
    let mut most = (0, std::string::String::new());
    for theme in [0u8, 2] {
        for d in ALL.into_iter().chain(MENU0.iter().map(|&(_, d)| d)) {
            let mut t = T::new();
            t.app.set.theme = theme;
            t.live.slots[0] = SlotLive { freq: t.freq(), squelch_open: true, carrier: true, rssi: -100, ..Default::default() };
            let (mut p, mut v) = (Tap::new(), View::new());
            p.link = link;
            let sstv = std::format!("{d:?}").starts_with("Sstv");
            settle(&mut p, &mut t, &mut v);
            bad.extend(same(&p, &v, "home"));
            t.app.open(d);
            let (_, bytes) = settle(&mut p, &mut t, &mut v);
            let name = std::format!("{d:?} (theme {theme})");
            bad.extend(same(&p, &v, &name));
            assert!(sstv || p.raw == 0, "{name}: {} pixels as pixels", p.raw);
            if bytes > most.0 && !sstv {
                most = (bytes, name);
            }
            t.wait(1500);
            settle(&mut p, &mut t, &mut v);
            bad.extend(same(&p, &v, &std::format!("{d:?} (theme {theme}) later")));
        }
    }
    // (the key test, the largest, splits by the strip height home left behind: 8.7 to 9.2 KB of the same picture)
    assert!(most.0 < 9500, "{most:?}");
    std::println!("the largest: {} bytes, {}", most.0, most.1);
    assert!(bad.is_empty(), "{} pictures differ:\n{}", bad.len(), bad[..bad.len().min(25)].join("\n"));
}


/// LINK-80.2: whatever comes, the viewer neither panics nor hangs, and the next SYNC's picture is right.
#[test]
fn fuzz_screen_viewer() {
    use ferrite_fuzzkit::{mutate, Fuzz};
    let sync = [0xC2, b'S', b'Y', b'N'];
    let look = ferrite_ui::tee::LOOK.to_le_bytes();
    let (w, h) = ((W as u16).to_le_bytes(), (H as u16).to_le_bytes());
    let mut head = sync.to_vec();
    head.extend([0xC3, ferrite_ui::tee::VERSION, w[0], w[1], h[0], h[1], look[0], look[1]]);
    let mut fill = head.clone();
    fill.extend([0xC4, 0, 0, 0, 0, w[0], w[1], h[0], h[1], 0x34, 0x12]);
    Fuzz::new("screen_viewer", 0x5C4EE4, 1500).slow_ms(2000).run(
        |r| {
            let mut v = head.clone();
            for _ in 0..r.range(1, 40) {
                let op = r.range(0xC4, 0xFF) as u8;
                v.push(op);
                let n = if op == 0xCB { 136 } else { r.range(0, 16) };
                v.extend(r.bytes(n));
            }
            if r.one_in(2) {
                mutate(r, &mut v, 4096, &[]);
            }
            v
        },
        |b| {
            let mut v = View::new();
            v.feed(b);
            v.resync();
            v.feed(&fill);
            assert!(v.px().iter().all(|&c| c == 0x1234), "the next picture is wrong");
        },
    );
}
