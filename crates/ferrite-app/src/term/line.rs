//! The terminal where the line commands are (the bench builds and the simulator; the `line-cmds` feature): a plain
//! command line. Enter starts it (TERM-2); each line typed runs as a command (TERM-12, a leading `:` is taken too),
//! its answer on the next line; lists, dump and load stream (TERM-13); Ctrl-C leaves. Bluetooth's PIN prompt
//! (LINK-30) comes first. The state is a few hundred bytes; no screen buffer.

use super::*;
use crate::chan::ChannelStore;
use ferrite_core::msg::{Device, LiveAll};

/// A lone ESC is the Esc key once nothing follows it for this long (arrows start with ESC).
const ESC_MS: u32 = 60;
/// The most a line can take on the wire: its text plus the cursor move and attributes.
const ROW_MAX: usize = MAX_COLS as usize + 48;

/// A line without its leading and trailing spaces.
fn cmd_trim(s: &[u8]) -> &[u8] {
    let a = s.iter().position(|c| *c != b' ').unwrap_or(s.len());
    let b = s.iter().rposition(|c| *c != b' ').map_or(a, |k| k + 1);
    &s[a..b]
}

/// "0.8.0" from "v0.8.0".
fn version() -> &'static [u8] {
    ferrite_core::VERSION.strip_prefix('v').unwrap_or(ferrite_core::VERSION).as_bytes()
}

/// A decoded key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum K {
    Ch(u8),
    Up,
    Enter,
    Esc,
    Bs,
    CtrlC,
    CtrlL,
}

/// Where an escape sequence is: none, after ESC, after ESC [, after ESC O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seq {
    None,
    Started,
    Csi,
    Ss3,
}

/// The console (several lines of answer: a dump, a load, help) instead of the prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Con {
    Off,
    Start(Body),
    Run(Body),
    /// Esc or Ctrl-C: say so, then the prompt.
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Body {
    List(cmd::List, u16),
    Dump(cmd::DumpPos),
    /// Lines read, applied and refused; `end` 1 when it ended, 2 when it was stopped.
    Load { line: u16, ok: u16, bad: u16, end: u8 },
    /// A debug command waiting on, or printing, the firmware's answers (TERM-21).
    Debug(debug::Job),
}

pub struct Term {
    /// Started (Enter) and not yet left (Ctrl-C).
    open: bool,
    /// Ctrl-C: say goodbye on the next poll and wait for Enter again.
    bye: bool,
    /// The PIN prompt's note: why the last PIN was refused.
    note: cmd::Msg,
    /// The command line and `load`'s line (TERM-13) share one buffer; `clast` is the last command's length while
    /// it is still there (Up brings it back).
    cbuf: [u8; cmd::LINE_MAX],
    clen: u8,
    clast: u8,
    /// A whole line waits in the buffer for the next poll to run it (after the store has caught up).
    pending: bool,
    /// `sat add` (SAT-3): the load's lines are a TLE or OMM CSV, and what the paste holds between them.
    sat: Option<cmd::SatPaste>,
    /// A load's line was longer than the buffer; the line before was ended by CR (its LF is no new line).
    long: bool,
    /// TERM-13.1: bytes of this load line were lost on the way ([`ferrite_core::link::LOST`]): it is refused.
    lost: bool,
    cr: bool,
    pub(super) con: Con,
    cols: u8,
    rows: u8,
    /// The prompt is to be sent again.
    dirty: bool,
    /// The banner is to be sent (start, Ctrl-L).
    clear: bool,
    esc: Seq,
    esc_at: u32,
    num: [u16; 2],
    nn: u8,
    /// The time of the last poll (ms): debug answers time out against it.
    now: u32,
    /// Bluetooth (TERM-25): auto start only (the cable port setting is the cable's). While the radio's PIN lock is
    /// on, a Bluetooth terminal asks for the PIN first and does nothing else until it's right (LINK-30, LINK-31):
    /// whether it's needed, given, and the digits typed so far.
    bt: bool,
    pin_need: bool,
    pin_ok: bool,
    pin: [u8; 6],
    pin_n: u8,
}

impl Default for Term {
    fn default() -> Self {
        Self::new()
    }
}

impl Term {
    pub const fn new() -> Self {
        Term {
            open: false,
            bye: false,
            note: Buf::new(),
            cbuf: [0; cmd::LINE_MAX],
            clen: 0,
            clast: 0,
            pending: false,
            sat: None,
            long: false,
            lost: false,
            cr: false,
            con: Con::Off,
            cols: MIN_COLS,
            rows: MIN_ROWS,
            dirty: false,
            clear: false,
            esc: Seq::None,
            esc_at: 0,
            num: [0; 2],
            nn: 0,
            now: 0,
            bt: false,
            pin_need: false,
            pin_ok: false,
            pin: [0; 6],
            pin_n: 0,
        }
    }

    /// The size in use: columns, rows.
    pub fn size(&self) -> (u8, u8) {
        (self.cols, self.rows)
    }

    /// The terminal's size from outside (the web simulator's pane); a cursor position report does the same.
    pub fn set_size(&mut self, cols: u16, rows: u16) {
        self.cols = cols.clamp(MIN_COLS as u16, MAX_COLS as u16) as u8;
        self.rows = rows.clamp(MIN_ROWS as u16, MAX_ROWS as u16) as u8;
        self.dirty = true;
    }

    /// The prompt or a goodbye is waiting for room in the sink, a line waits to run, or the console is streaming:
    /// poll again soon.
    pub fn busy(&self) -> bool {
        self.open && (self.dirty || self.clear || self.bye || self.pending || matches!(self.con, Con::Start(_) | Con::Run(_)))
    }

    /// It takes another byte now. False while a whole line waits to run (a load waits for the store between
    /// lines): leave the bytes where they are, the cable's flow control holds the sender (TERM-4, TERM-13).
    pub fn ready(&self) -> bool {
        !self.pending
    }

    /// The terminal is open (Enter started it and Ctrl-C hasn't ended it).
    pub fn on(&self) -> bool {
        self.open
    }

    /// Which port this terminal runs on: Bluetooth starts on Enter whatever the cable port setting says (TERM-25).
    pub fn set_bluetooth(&mut self, bt: bool) {
        self.bt = bt;
    }

    /// LINK-30: this terminal must be given the radio's PIN before anything else (Bluetooth with the PIN lock on).
    /// Set each poll; the PIN given lasts for this terminal (a new connection opens a new one).
    pub fn set_pin_needed(&mut self, need: bool) {
        self.pin_need = need;
    }

    /// Open and still waiting for the PIN (LINK-30).
    pub(super) fn pin_gate(&self) -> bool {
        self.open && self.pin_need && !self.pin_ok
    }

    /// LINK-31: one byte typed at the PIN prompt: digits (shown as *), Backspace, Enter checks it against the
    /// radio's PIN with its counter and wait, Ctrl-C leaves. Nothing else is read.
    fn pin_byte(&mut self, app: &mut App, b: u8) {
        match b {
            b'0'..=b'9' if (self.pin_n as usize) < self.pin.len() => {
                self.pin[self.pin_n as usize] = b;
                self.pin_n += 1;
            }
            0x08 | 0x7F => self.pin_n = self.pin_n.saturating_sub(1),
            b'\r' | b'\n' if self.pin_n > 0 => {
                let n = core::mem::take(&mut self.pin_n) as usize;
                match app.remote_pin(&self.pin[..n]) {
                    crate::screens::pin::RemotePin::Ok => {
                        self.pin_ok = true;
                        self.note.clear();
                        self.redraw();
                        return;
                    }
                    crate::screens::pin::RemotePin::Wrong => self.note.set("Wrong PIN".as_bytes()),
                    crate::screens::pin::RemotePin::Wait(w) => {
                        let mut b = Buf::<40>::new();
                        put!(b, "Too many tries: wait {} s", w);
                        self.note.set(b.as_bytes());
                    }
                }
                self.pin = [0; 6];
            }
            0x03 => self.bye = true,
            _ => {}
        }
        self.dirty = true;
    }

    /// The banner and the prompt again (Ctrl-L, TERM-16).
    fn redraw(&mut self) {
        self.clear = true;
        self.dirty = true;
    }

    fn start(&mut self) {
        *self = Term { cols: self.cols, rows: self.rows, bt: self.bt, pin_need: self.pin_need, open: true, ..Term::new() };
        self.redraw();
    }

    // ---- Input ----

    /// One byte from the cable, `now` in ms. Call the App's `pop_write` after each byte: a `ch` line writes a
    /// channel.
    pub fn feed<S: ChannelStore>(&mut self, app: &mut App, b: u8, now: u32, _store: &S, _dev: &Device, _live: &LiveAll) {
        self.byte(app, b, now)
    }

    #[inline(never)]
    fn byte(&mut self, app: &mut App, b: u8, now: u32) {
        if !self.open {
            // TERM-2: auto starts on a typed Enter; terminal on any byte; link and KISS never.
            let go = match if self.bt { 0 } else { app.set.cable_port } {
                0 => b == b'\r' || b == b'\n',
                2 => true,
                _ => false,
            };
            if go {
                self.start();
            }
            return;
        }
        if self.pin_gate() {
            return self.pin_byte(app, b);
        }
        if let Con::Run(Body::Load { .. }) = self.con {
            return self.load_byte(b);
        }
        let k = match (self.esc, b) {
            (Seq::None, 0x1B) => {
                (self.esc, self.esc_at) = (Seq::Started, now);
                return;
            }
            (Seq::Started, b'[') => {
                (self.esc, self.num, self.nn) = (Seq::Csi, [0; 2], 0);
                return;
            }
            (Seq::Started, b'O') => {
                self.esc = Seq::Ss3;
                return;
            }
            (Seq::Started, _) => {
                // ESC then something else: the Esc key, then that byte.
                self.esc = Seq::None;
                self.key(K::Esc);
                return self.byte(app, b, now);
            }
            (Seq::Csi, b'0'..=b'9') => {
                let i = (self.nn as usize).min(1);
                self.num[i] = self.num[i].saturating_mul(10).saturating_add((b - b'0') as u16);
                return;
            }
            (Seq::Csi, b';') => {
                self.nn = self.nn.saturating_add(1);
                return;
            }
            (Seq::Csi, _) => {
                self.esc = Seq::None;
                match b {
                    b'A' => K::Up,
                    b'R' => {
                        // The cursor position report: the terminal's size (the prompt's width).
                        let (r, c) = (self.num[0], self.num[1]);
                        if r > 0 && c > 0 {
                            self.set_size(c, r);
                        }
                        return;
                    }
                    _ => return,
                }
            }
            (Seq::Ss3, _) => {
                self.esc = Seq::None;
                match b {
                    b'A' => K::Up,
                    b'M' => K::Enter,
                    _ => return,
                }
            }
            (Seq::None, b'\r') => K::Enter,
            (Seq::None, b'\n') => return, // CR LF terminals: the CR was the Enter
            (Seq::None, 0x08 | 0x7F) => K::Bs,
            (Seq::None, 0x03) => K::CtrlC,
            (Seq::None, 0x0C) => K::CtrlL,
            (Seq::None, 0x20..=0x7E) => K::Ch(b),
            _ => return,
        };
        self.key(k);
    }

    /// A byte of a load (TERM-13): lines, not keys. Ctrl-C stops, Ctrl-D or a line `end` finishes.
    fn load_byte(&mut self, b: u8) {
        let Con::Run(Body::Load { line, ok, bad, .. }) = self.con else { return };
        let end = |t: &mut Term, how: u8| t.con = Con::Run(Body::Load { line, ok, bad, end: how });
        let was_cr = core::mem::replace(&mut self.cr, b == b'\r');
        match b {
            0x03 => end(self, 2),
            0x04 => end(self, 1),
            ferrite_core::link::LOST => self.lost = true,
            b'\n' if was_cr => {}
            b'\r' | b'\n' => {
                if !self.lost && cmd_trim(&self.cbuf[..self.clen as usize]) == b"end" {
                    self.clen = 0;
                    end(self, 1);
                } else {
                    self.pending = true;
                }
            }
            b'\t' | 0x20..=0x7E => {
                if (self.clen as usize) < cmd::LINE_MAX {
                    self.cbuf[self.clen as usize] = if b == b'\t' { b' ' } else { b };
                    self.clen += 1;
                } else {
                    self.long = true;
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, k: K) {
        self.dirty = true;
        if self.con != Con::Off {
            // Esc or Ctrl-C stops a list, a dump or a debug command.
            if matches!((self.con, k), (Con::Start(_) | Con::Run(_), K::Esc | K::CtrlC)) {
                self.con = Con::Stop;
            }
            return;
        }
        match k {
            K::CtrlC => self.bye = true,
            K::CtrlL => self.redraw(),
            K::Ch(b':') if self.clen == 0 => {} // the old pages' command key: typed out of habit
            K::Enter => {
                if self.clen > 0 {
                    (self.pending, self.clast) = (true, self.clen);
                }
            }
            K::Esc => self.clen = 0,
            K::Bs => self.clen = self.clen.saturating_sub(1),
            K::Up if self.clen == 0 => self.clen = self.clast,
            K::Ch(c) if (self.clen as usize) < cmd::LINE_MAX => {
                if self.clen < self.clast {
                    self.clast = 0; // typing over the last command: Up has nothing to bring back
                }
                self.cbuf[self.clen as usize] = c;
                self.clen += 1;
            }
            _ => {}
        }
    }

    // ---- Output ----

    /// A debug command's next request for the firmware (TERM-21), once: memory is read by the caller, the
    /// BK4829 and SI4732 requests go to the Radio task. Answer with [`Term::debug_answer`].
    pub fn debug_req(&mut self) -> Option<ferrite_core::msg::DebugReq> {
        match &mut self.con {
            Con::Run(Body::Debug(j)) => j.request(self.now),
            _ => None,
        }
    }

    /// The firmware's answer to the last [`Term::debug_req`]; ignored once the command has been stopped.
    pub fn debug_answer(&mut self, a: ferrite_core::msg::DebugAns) {
        if let Con::Run(Body::Debug(j)) = &mut self.con {
            j.answer(a);
        }
    }

    /// Sends what is waiting while the sink has room: the goodbye, a command's answer, the console's lines, the
    /// prompt.
    #[inline(never)] // its own stack frame, not the caller's for its whole run (SBAR-23)
    pub fn poll<S: ChannelStore>(&mut self, app: &mut App, store: &S, dev: &Device, live: &LiveAll, now: u32, out: &mut impl Sink) {
        self.now = now;
        if self.esc == Seq::Started && now.wrapping_sub(self.esc_at) >= ESC_MS {
            self.esc = Seq::None;
            self.key(K::Esc);
        }
        if !self.open {
            return;
        }
        if self.bye {
            if out.room() < 96 {
                return;
            }
            out.put(b"\x1b[0m\r\n");
            out.put("Ferrite terminal closed. Press Enter to open it again.\r\n".as_bytes());
            *self = Term { cols: self.cols, rows: self.rows, ..Term::new() };
            return;
        }
        // A whole line: run it once the store has taken the last one's writes (TERM-13 never drops a line).
        if self.pending && !app.write_pending() && !store.data().busy() && out.room() >= 2 * ROW_MAX {
            self.pending = false;
            self.exec(app, store, dev, out);
        }
        if self.con != Con::Off {
            return self.console(app, store, dev, live, out);
        }
        self.prompt(out);
    }

    /// Runs the line in the buffer: a typed command, or a load's next line (its result and the count go out).
    #[inline(never)]
    fn exec<S: ChannelStore>(&mut self, app: &mut App, store: &S, dev: &Device, out: &mut impl Sink) {
        let n = self.clen as usize;
        self.clen = if self.con == Con::Off { self.clen } else { 0 };
        if let Con::Run(Body::Load { mut line, mut ok, mut bad, end }) = self.con {
            line = line.saturating_add(1); // a paste can go on past 65,535 lines
            let r = if core::mem::take(&mut self.lost) {
                self.long = false;
                Err(cmd::Msg::from("bytes lost on the way: send slower (XON/XOFF, or a delay per line)".as_bytes()))
            } else if core::mem::take(&mut self.long) {
                Err(cmd::Msg::from("too long: 255 characters at most".as_bytes()))
            } else if let Some(p) = self.sat.as_mut() {
                cmd::sat_line(store, p, &self.cbuf[..n])
            } else {
                cmd::run(app, store, dev, &self.cbuf[..n], true)
            };
            match r {
                Ok(cmd::Done::Nothing) => {}
                Ok(_) => ok = ok.saturating_add(1),
                Err(m) => {
                    bad = bad.saturating_add(1);
                    let mut l = cmd::Line::new();
                    put!(l, "\r\x1b[K  line {}: ", line);
                    l.push(m.as_bytes());
                    out.put(l.as_bytes());
                    out.put(b"\r\n");
                }
            }
            self.con = Con::Run(Body::Load { line, ok, bad, end });
            let mut l = Buf::<64>::new();
            put!(l, "\r\x1b[K  {} lines read: {} applied, {} refused", line, ok, bad);
            out.put(l.as_bytes());
            return;
        }
        let m = match cmd::run(app, store, dev, &self.cbuf[..n], false) {
            Ok(cmd::Done::Nothing) => return,
            Ok(cmd::Done::Said(m)) | Err(m) => m,
            Ok(cmd::Done::List(l)) => return self.con = Con::Start(Body::List(l, 0)),
            Ok(cmd::Done::Dump) => return self.con = Con::Start(Body::Dump(cmd::DumpPos::default())),
            Ok(cmd::Done::Debug(j)) => return self.con = Con::Start(Body::Debug(j)),
            Ok(d @ (cmd::Done::Load | cmd::Done::SatPaste)) => {
                // The buffer takes the load's lines from here: the command that started it is gone.
                (self.clen, self.clast, self.cr, self.long, self.lost) = (0, 0, false, false, false);
                self.sat = matches!(d, cmd::Done::SatPaste).then(cmd::SatPaste::default);
                return self.con = Con::Start(Body::Load { line: 0, ok: 0, bad: 0, end: 0 });
            }
        };
        out.put(b"\r\x1b[K  ");
        out.put(m.as_bytes());
        out.put(b"\r\n");
        self.clen = 0;
        self.dirty = true;
    }

    /// The console: lines while the sink has room; then the prompt again.
    #[inline(never)]
    fn console<S: ChannelStore>(&mut self, app: &mut App, store: &S, dev: &Device, live: &LiveAll, out: &mut impl Sink) {
        const LINE_ROOM: usize = 300;
        match self.con {
            Con::Off => {}
            Con::Start(b) => {
                if out.room() < LINE_ROOM {
                    return;
                }
                out.put(b"\r\x1b[K");
                if let (Body::Load { .. }, Some(_)) = (b, self.sat) {
                    out.put(crate::text::load(txt!("Paste satellites: a TLE (name, line 1, line 2) or OMM CSV lines. One with a catalogue number\r\nheld gets the new elements; another is added. It ends at \"end\" or Ctrl-D; Ctrl-C stops.\r\n\r\n")).as_bytes());
                } else if let Body::Load { .. } = b {
                    out.put(crate::text::load(txt!("Load: send the dump now. A bad line is skipped and named. It ends at \"end\" or Ctrl-D;\r\nCtrl-C stops. Use XON/XOFF flow control, or a short delay per line.\r\n\r\n")).as_bytes());
                }
                self.con = Con::Run(b);
                self.console(app, store, dev, live, out);
            }
            Con::Run(Body::Load { line, ok, bad, end }) => {
                if end != 0 && !self.pending && out.room() >= LINE_ROOM {
                    let mut l = cmd::Line::new();
                    let how = if end == 2 { "Stopped" } else { "Done" };
                    self.sat = None;
                    put!(l, "\r\x1b[K  {}: {} lines read, {} applied, {} refused.\r\n", how, line, ok, bad);
                    out.put(l.as_bytes());
                    self.done();
                }
            }
            Con::Run(mut b) => {
                while out.room() >= LINE_ROOM {
                    let mut l = cmd::Line::new();
                    let more = match &mut b {
                        Body::List(what, i) => {
                            let m = cmd::list_line(app, store, dev, live, *what, *i, &mut l);
                            *i += 1;
                            m
                        }
                        Body::Dump(p) => cmd::dump_line(app, store, dev, p, &mut l),
                        Body::Load { .. } => false,
                        Body::Debug(j) => match j.line(self.now, &mut l) {
                            debug::Step::Line => true,
                            debug::Step::Wait => break,
                            debug::Step::Over => false,
                        },
                    };
                    if !more {
                        return self.done();
                    }
                    out.put(l.as_bytes());
                    out.put(b"\r\n");
                }
                self.con = Con::Run(b);
            }
            Con::Stop => {
                if out.room() >= LINE_ROOM {
                    out.put("\r\n  Stopped.\r\n".as_bytes());
                    self.pending = false;
                    self.sat = None;
                    self.done();
                }
            }
        }
    }

    fn done(&mut self) {
        (self.con, self.clen, self.dirty) = (Con::Off, 0, true); // the prompt again
    }

    /// The banner once, then the prompt and what is typed, when either changed.
    fn prompt(&mut self, out: &mut impl Sink) {
        if self.clear {
            if out.room() < 160 {
                return;
            }
            out.put(b"\x1b[0m\r\nFerrite ");
            out.put(version());
            out.put(" terminal: type a command and Enter (help lists them); Ctrl-C leaves.\r\n".as_bytes());
            self.clear = false;
        }
        if !self.dirty || out.room() < ROW_MAX {
            return;
        }
        self.dirty = false;
        out.put(b"\r\x1b[K");
        if self.pin_gate() {
            // LINK-30: the PIN, alone.
            if !self.note.is_empty() {
                out.put(self.note.as_bytes());
                out.put(b"  ");
            }
            out.put(b"PIN: ");
            for _ in 0..self.pin_n {
                out.put(b"*");
            }
            return;
        }
        let n = self.clen as usize;
        let keep = (self.cols as usize).saturating_sub(4);
        out.put(b"> ");
        out.put(&self.cbuf[n.saturating_sub(keep)..n]);
    }
}
