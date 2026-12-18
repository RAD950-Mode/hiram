//! Every page of rm08-explore drawn on the PC with the image's own drawing code, from a made-up snapshot:
//! target/explore/*.png (`cargo test -p ferrite-explore`). Also checks that no row runs off the 320 px screen.
use ferrite_explore::nav::Hold;
use ferrite_explore::pages::{self, Screen, View};
use ferrite_explore::snap::{self, Snap};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::panel::{H, W};
use std::path::PathBuf;

fn out_dir() -> PathBuf {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/explore");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn png(fb: &FrameBuffer, name: &str) {
    let path = out_dir().join(format!("{name}.png"));
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().unwrap();
    let mut rgb = Vec::with_capacity((W * H * 3) as usize);
    for &p in &fb.px {
        let (r, g, b) = ((p >> 11) & 31, (p >> 5) & 63, p & 31);
        rgb.extend_from_slice(&[(r << 3 | r >> 2) as u8, (g << 2 | g >> 4) as u8, (b << 3 | b >> 2) as u8]);
    }
    w.write_image_data(&rgb).unwrap();
}

fn sample() -> Snap {
    let mut s = Snap { now_ms: 83_400, ..Default::default() };
    s.idr = [0x9FC0, 0x09B0, 0xC19B, 0xFF0F, 0x8D0A];
    s.keys = 1 << 2;
    s.armed = 0x1F;
    s.enc = -7;
    for (i, b) in [0xA5u8, 0x10, 0x0A, 0xBF, 0xA5, 0x80, 0x0A, 0x2F, 0xA5, 0x30, 0x16, 0xEB, 0x55, 0xA5, 0x10, 0x04, 0x00]
        .into_iter()
        .enumerate()
    {
        s.mic.push(b, matches!(i, 0 | 4 | 8 | 12 | 13));
    }
    s.mic.close();
    s.mic.uart = snap::Uart { bytes: 17, framing: 2, overrun: 0, noise: 1 };
    s.analog = snap::Analog { valid: true, pa0: 812, pa1: 2410, pa2: 2051, pa2_min: 1990, pa2_max: 2117, temp: 1580, vref: 1490 };
    s.flash.jedec = 0xEF4018;
    s.flash.size = 16 << 20;
    s.flash.status = 0;
    s.flash.uid = [0xD2, 0x66, 0x38, 0x41, 0x87, 0x2A, 0x55, 0x19];
    s.flash.done = 45;
    let blank = snap::blank_crc();
    for (i, c) in s.flash.crcs.iter_mut().enumerate().take(45) {
        *c = if i % 5 == 3 || i > 20 { blank } else { 0x1234_5678u32.wrapping_mul(i as u32 + 1) };
    }
    s.bk[0] = snap::Bk { read: true, reg00: 0x4829, id_found: true, after_fall: false };
    s.bk[1] = snap::Bk { read: true, reg00: 0xFFFF, id_found: false, after_fall: false };
    s.gps_on = true;
    for &c in b"$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n$GPGGA,123520,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47\r\n" {
        s.gps.push(c);
    }
    s.gps.uart = snap::Uart { bytes: 50_342, framing: 0, overrun: 0, noise: 0 };
    // the Keys page: MENU held on the front, the mic's 5 held, some pressed before
    s.grid.mic([0xA5, 0x10, 0x0E, 0], 0);
    s.grid.mic([0xA5, 0x80, 0x0E, 0], 50);
    s.grid.mic([0xA5, 0x10, 0x0F, 0], 60);
    s.grid.update(100, 1 << 2 | 1 << 1, [false, false], 0);
    s.grid.update(110, 1 << 2, [true, false], 0);
    s.sys = snap::Sys { idcode: 0x7005_0344, flash_kb: 1024, uid: [0x1234_5678, 0x9ABC_DEF0, 0x0BAD_F00D], reset_cause: 0x05, mhz: 8 };
    s
}

static TOO_WIDE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn fits(sc: &Screen, what: &str) {
    for r in sc.rows.iter().chain(sc.foot.iter()) {
        let end = pages::row_end_in(r.text.as_bytes(), r.grid);
        if end > W - 2 {
            TOO_WIDE.lock().unwrap().push(format!("{what}: {end} px: {}", String::from_utf8_lossy(r.text.as_bytes())));
        }
    }
}

fn none_too_wide() {
    let v = TOO_WIDE.lock().unwrap();
    assert!(v.is_empty(), "rows run off the screen:\n{}", v.join("\n"));
}

fn draw(sc: &Screen, name: &str) {
    let mut fb = FrameBuffer::new();
    let mut v = View::new();
    v.draw(&mut fb, sc);
    // a second draw of the same rows changes nothing (only changed rows are redrawn)
    let before = fb.px.clone();
    v.draw(&mut fb, sc);
    assert_eq!(before, fb.px);
    fits(sc, name);
    png(&fb, name);
}

#[test]
fn every_page() {
    let mut s = sample();
    let n = pages::count(&s);
    assert_eq!(n, 8 + 6, "16 MB: 256 blocks, 20 on the flash page, 40 a page after");
    let names = ["0-keys", "1-inputs", "2-mic", "3-analog", "4-flash", "5-chips", "6-serial", "7-about"];
    let mut sc = Screen::default();
    for p in 0..n {
        if p == pages::ABOUT {
            s.note = Some("PC15 low did not switch off: still running");
        }
        pages::compose(p, &s, &mut sc);
        let name = names.get(p).map(|x| x.to_string()).unwrap_or_else(|| format!("8-crc{}", p - 7));
        draw(&sc, &name);
    }
    s.hold = Some((Hold::Off, 1400));
    pages::compose(pages::INPUTS, &s, &mut sc);
    draw(&sc, "9-holding-off");
    s.hold = Some((Hold::Boot, 300));
    s.bt_on = true;
    for &c in b"+READY\r\n\x00\x81AT\r\n" {
        s.bt.push(c);
    }
    pages::compose(pages::SERIAL, &s, &mut sc);
    draw(&sc, "9-holding-boot-bt-on");
    pages::fault(Some(0x0800_6A3C), &mut sc);
    draw(&sc, "9-fault");
    none_too_wide();
}

#[test]
fn empty_snapshot_draws() {
    let s = Snap::default();
    assert_eq!(pages::count(&s), 8);
    let mut sc = Screen::default();
    for p in 0..8 {
        pages::compose(p, &s, &mut sc);
        fits(&sc, "empty");
    }
    none_too_wide();
}
