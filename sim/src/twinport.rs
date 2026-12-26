//! The headless simulator's port for tools/camera.py (`--twin PORT`): what stands in for looking at the simulator's
//! screen and for the real radio's surroundings. One client; a request is a line, some with bytes after it:
//!
//! - `read N` and N bytes: the real radio's readback (`ui`, `ui radio`): [`SimCore::twin_read`]. Answers `ok`.
//! - `clock SECS`: the clock, UTC seconds since 1970. Answers `ok`.
//! - `frame`: `frame W H DARK` and W x H pixels, RGB565 little-endian, as the panel holds them; DARK 1 with the
//!   backlight off.
//! - `fresh`: the same screen drawn again from scratch first (what a stale pixel is compared with), then as `frame`.
//!
//! The link's own port carries the keys and the readback, as the radio's cable does.

use ferrite_sim::simcore::SimCore;
use ferrite_ui::panel::{H, W};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

pub struct TwinPort {
    listener: TcpListener,
    client: Option<TcpStream>,
    got: Vec<u8>,
}

impl TwinPort {
    pub fn new(port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        listener.set_nonblocking(true)?;
        Ok(TwinPort { listener, client: None, got: Vec::new() })
    }

    pub fn pump(&mut self, sim: &mut SimCore) {
        if let Ok((c, _)) = self.listener.accept() {
            let _ = c.set_nonblocking(true);
            let _ = c.set_nodelay(true);
            (self.client, self.got) = (Some(c), Vec::new());
        }
        let Some(c) = &mut self.client else { return };
        let mut buf = [0u8; 4096];
        loop {
            match c.read(&mut buf) {
                Ok(0) => {
                    self.client = None;
                    return;
                }
                Ok(n) => self.got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.client = None;
                    return;
                }
            }
        }
        while let Some((used, out)) = answer(&self.got, sim) {
            self.got.drain(..used);
            // a frame is 150 KB: written whole, waiting for the reader (the simulated radio stands still meanwhile)
            let _ = c.set_nonblocking(false);
            let done = c.write_all(&out);
            let _ = c.set_nonblocking(true);
            if done.is_err() {
                self.client = None;
                return;
            }
        }
    }
}

/// The first whole request in `got`: its length and the answer.
fn answer(got: &[u8], sim: &mut SimCore) -> Option<(usize, Vec<u8>)> {
    let end = got.iter().position(|&b| b == b'\n')?;
    let line = String::from_utf8_lossy(&got[..end]).into_owned();
    let mut w = line.split_whitespace();
    let ok = Some((end + 1, b"ok\n".to_vec()));
    match (w.next(), w.next().and_then(|n| n.parse::<u64>().ok())) {
        (Some("read"), Some(n)) => {
            let at = end + 1 + n as usize;
            let body = got.get(end + 1..at)?;
            sim.twin_read(&String::from_utf8_lossy(body));
            Some((at, b"ok\n".to_vec()))
        }
        (Some("clock"), Some(t)) => {
            sim.set_clock(t);
            ok
        }
        (Some(what @ ("frame" | "fresh")), None) => {
            let mut out = format!("frame {W} {H} {}\n", sim.dark() as u8).into_bytes();
            for px in sim.panel(what == "fresh") {
                out.extend_from_slice(&px.to_le_bytes());
            }
            Some((end + 1, out))
        }
        _ => Some((end + 1, format!("no such request: {line}\n").into_bytes())),
    }
}
