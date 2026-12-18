//! The RM-08's Bluetooth module (a dual-mode audio module with KDH's own AT commands, not the RT-950's BT513): the
//! commands Ferrite may send, the module's lines, and the state machine that powers it, starts it, searches,
//! connects and reports. No hardware here: the RM-08's Bluetooth task (`firmware/src/board/rm08_bt.rs`) moves the
//! pins and USART1 as [`Out`] says. Stock V0.14's behaviour, every address and how sure each part is:
//! `~/Code/rm08/analysis/bluetooth.md`.
//!
//! Safety, by construction:
//! - **No transmit.** Nothing here can ask for one: [`Out`] has power, a command and the audio route, nothing else.
//!   A Bluetooth PTT (the module's PC8 / PC7 lines, a BLE PTT button, `BLEPTT_CONN`) and an accessory's channel
//!   keys (`+IM_DEVKEY_CH+/-`) are only counted ([`Status`]), where stock keys the transmitter and moves the channel.
//! - **Nothing that changes how the module talks or what it runs.** [`Cmd`] has no `AT+BAUD`, `AT+OTAEN`, `AT+RST`,
//!   `AT+PAIRCLR` (stock sends it before every search: Ferrite doesn't), `AT+TXPTT`, `AT+RXTRG`, `+++` or `ATO`.
//!   The role ([`Cmd::Role`], which the module keeps) is sent only when asked by hand, never at start-up; stock's
//!   `AT+BLE=` and `AT+SLEEP=0` at start-up are left out.
//! - The module stays off until 0 9 2 1 turns it on ([`Bt::poll`]'s `want`).

/// The longest line kept from the module (stock's buffer is 64); longer ones are dropped whole.
pub const LINE_MAX: usize = 64;
/// A Bluetooth address as the module writes it: 12 hex characters.
pub const ADDR_LEN: usize = 12;
/// A found device's name, as long as stock keeps it.
pub const NAME_MAX: usize = 16;
/// Found devices kept (stock's ten).
pub const DEVICES: usize = 10;
/// The longest command with its CR LF (`AT+CONN=` and an address).
pub const CMD_MAX: usize = 24;
/// The module's version text kept.
pub const VERSION_MAX: usize = 24;
/// USART1's rate (stock 0x0800A440: 115200 8N1).
pub const BAUD: u32 = 115_200;

/// After power-up, how long to wait for the module's boot lines (`BT_...`, `BLE_...`) before going on (stock 4 s).
pub const BOOT_MS: u32 = 4_000;
/// A command's answer (OK, ERROR or its reply line) within this long (stock 500 ms) ...
pub const REPLY_MS: u32 = 500;
/// ... else sent again, this many times in all (stock 3).
pub const TRIES: u8 = 3;
/// A module that answers nothing in [`TRIES`]: powered off this long, then started again (stock 500 ms) ...
pub const RESTART_OFF_MS: u32 = 500;
/// ... this many times; then it stays off until 0 9 2 1 is turned off and on (stock: more than 3, then given up).
pub const RESTARTS: u8 = 3;
/// A search lasts this long with nothing found (stock 30 s) ...
pub const SEARCH_MS: u32 = 30_000;
/// ... or this long after the last device found (stock 3 s), then `AT+SCAN=0`.
pub const SEARCH_AFTER_MS: u32 = 3_000;
/// Stock waits this long between `AT+SCANATCN=0`'s OK and `AT+SCAN`.
pub const SCAN_GAP_MS: u32 = 200;
/// The gains stock sends at every connect, at its default levels (3 of 0-5: 9; 3 of 0-4: 13).
pub const MIC_GAIN: u8 = 9;
pub const DAC_GAIN: u8 = 13;
/// Stock's BT Voice levels (0-4) as `AT+DACGAIN` values (0x0800A378's table).
pub const DAC_GAINS: [u8; 5] = [4, 7, 10, 13, 16];
/// Stock's BT Mic Gain levels (0-5) as `AT+MICGAIN` values (0x0800A3CC's table).
pub const MIC_GAINS: [u8; 6] = [0, 3, 6, 9, 12, 14];

/// The module's classic Bluetooth role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The radio's audio to a headset or speaker (stock's "Bluetooth Audio").
    Emitter,
    /// Audio from a phone into the radio (stock's "Bluetooth Data" puts the module here).
    Receiver,
}

/// The module's BLE role (only reported: Ferrite never sets it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BleRole {
    Master,
    Slave,
}

/// A command Ferrite may send. Only these exist (the module's own settings, its rate, its firmware and its
/// pairings can't be named here).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// `AT+GMR`: the module's firmware version (`+VERSION:`). Read only.
    Version,
    /// `AT+BT=EMITTER` / `AT+BT=RECEIVER`. The module keeps it (it reports its role at every power-up): sent only
    /// when asked by hand.
    Role(Role),
    /// `AT+SCANATCN=0`: stock's step before every search (no connecting by itself while searching, by its name).
    /// Always 0, as stock.
    ScanAutoConnOff,
    /// `AT+SCAN`: search.
    Scan,
    /// `AT+SCAN=0`: stop searching.
    ScanStop,
    /// `AT+CONN=` and a found device's address.
    Connect([u8; ADDR_LEN]),
    /// `AT+DISCN`: disconnect.
    Disconnect,
    /// `AT+MICGAIN=`, `AT+DACGAIN=` (stock, at every connect).
    MicGain(u8),
    DacGain(u8),
}

impl Cmd {
    /// The command as sent, CR LF included, into `out`; its length.
    pub fn text(&self, out: &mut [u8; CMD_MAX]) -> usize {
        let mut n = 0;
        let mut put = |s: &[u8]| {
            out[n..n + s.len()].copy_from_slice(s);
            n += s.len();
        };
        put(b"AT+");
        let mut num = [0u8; 3];
        match *self {
            Cmd::Version => put(b"GMR"),
            Cmd::Role(Role::Emitter) => put(b"BT=EMITTER"),
            Cmd::Role(Role::Receiver) => put(b"BT=RECEIVER"),
            Cmd::ScanAutoConnOff => put(b"SCANATCN=0"),
            Cmd::Scan => put(b"SCAN"),
            Cmd::ScanStop => put(b"SCAN=0"),
            Cmd::Connect(a) => {
                put(b"CONN=");
                put(&a);
            }
            Cmd::Disconnect => put(b"DISCN"),
            Cmd::MicGain(g) => {
                put(b"MICGAIN=");
                put(decimal(g, &mut num));
            }
            Cmd::DacGain(g) => {
                put(b"DACGAIN=");
                put(decimal(g, &mut num));
            }
        }
        put(b"\r\n");
        n
    }

    /// A short name for the terminal.
    pub fn name(&self) -> &'static str {
        match self {
            Cmd::Version => "AT+GMR",
            Cmd::Role(_) => "AT+BT",
            Cmd::ScanAutoConnOff => "AT+SCANATCN",
            Cmd::Scan => "AT+SCAN",
            Cmd::ScanStop => "AT+SCAN=0",
            Cmd::Connect(_) => "AT+CONN",
            Cmd::Disconnect => "AT+DISCN",
            Cmd::MicGain(_) => "AT+MICGAIN",
            Cmd::DacGain(_) => "AT+DACGAIN",
        }
    }
}

fn decimal(v: u8, b: &mut [u8; 3]) -> &[u8] {
    let (mut i, mut v) = (3, v);
    loop {
        i -= 1;
        b[i] = b'0' + v % 10;
        v /= 10;
        if v == 0 {
            return &b[i..];
        }
    }
}

/// Bytes from the module into lines: a line ends at LF, a CR before it is dropped; one longer than [`LINE_MAX`] is
/// dropped whole.
pub struct Lines {
    buf: [u8; LINE_MAX],
    n: u8,
    over: bool,
    done: bool,
}

impl Default for Lines {
    fn default() -> Self {
        Self::new()
    }
}

impl Lines {
    pub const fn new() -> Self {
        Lines { buf: [0; LINE_MAX], n: 0, over: false, done: false }
    }

    /// One byte; true when it ended a line ([`Lines::line`] until the next byte).
    pub fn push(&mut self, b: u8) -> bool {
        if self.done {
            (self.n, self.done) = (0, false);
        }
        match b {
            b'\n' => {
                let ok = !self.over && self.n > 0;
                self.over = false;
                if ok {
                    self.done = true;
                } else {
                    self.n = 0;
                }
                ok
            }
            b'\r' => false,
            _ if (self.n as usize) < LINE_MAX => {
                self.buf[self.n as usize] = b;
                self.n += 1;
                false
            }
            _ => {
                (self.over, self.n) = (true, 0);
                false
            }
        }
    }

    /// The line just ended.
    pub fn line(&self) -> &[u8] {
        &self.buf[..self.n as usize]
    }
}

/// A line from the module, as stock reads it (`analysis/bluetooth.md` section 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg<'a> {
    Ok,
    Error,
    /// `BT_CONN` / `BT_DISCN`: classic audio connected or not.
    Audio(bool),
    /// `BLEPTT_CONN` / `BLEPTT_DISCN`: a BLE PTT button connected or not.
    BlePtt(bool),
    /// `+IM_DEVKEY_CH+` (true) / `+IM_DEVKEY_CH-`: an accessory's channel key.
    ChKey(bool),
    /// `BT_EMITTER` / `BT_RECEIVER` (at power-up).
    Role(Role),
    /// `BLE_MASTER` / `BLE_SLAVE` (at power-up).
    Ble(BleRole),
    /// `+BTDEV:`: a device found by a search.
    Dev { addr: [u8; ADDR_LEN], name: &'a [u8] },
    /// `SCAN_START` / `SCAN_STOP`.
    Search(bool),
    /// `+STATE:`: classic audio and BLE PTT connected (a digit 2 or more each).
    State { audio: bool, ble_ptt: bool },
    /// `+VERSION:` and the text after it.
    Version(&'a [u8]),
    Other,
}

/// What a line says. Stock skips to the first `+`; its event words sit 4 characters in (after `+IM_`, it seems,
/// unconfirmed) and must fill the rest of the line.
pub fn parse(line: &[u8]) -> Msg<'_> {
    let Some(p) = line.iter().position(|&c| c == b'+') else {
        return if line.starts_with(b"OK") {
            Msg::Ok
        } else if line.starts_with(b"ER") {
            Msg::Error
        } else {
            Msg::Other
        };
    };
    let l = &line[p..];
    if let Some(r) = l.strip_prefix(b"+VERSION:") {
        return Msg::Version(r);
    }
    if l.starts_with(b"+STATE:") {
        let at = |i: usize| l.get(i).is_some_and(|&c| c >= b'2' && c.is_ascii_digit());
        return Msg::State { audio: at(7), ble_ptt: at(9) };
    }
    if l.starts_with(b"+BTDEV:") {
        // Characters 8-19 the address (all hex), the name from 21 to the next comma (stock 0x08017500).
        let Some(a) = l.get(8..8 + ADDR_LEN).filter(|a| a.iter().all(u8::is_ascii_hexdigit)) else { return Msg::Other };
        let mut addr = [0; ADDR_LEN];
        addr.copy_from_slice(a);
        let rest = l.get(21..).unwrap_or(&[]);
        let end = rest.iter().position(|&c| c == b',').unwrap_or(rest.len()).min(NAME_MAX);
        return Msg::Dev { addr, name: &rest[..end] };
    }
    match l {
        b"+IM_DEVKEY_CH+" => return Msg::ChKey(true),
        b"+IM_DEVKEY_CH-" => return Msg::ChKey(false),
        _ => {}
    }
    let Some(w) = l.get(4..) else { return Msg::Other };
    match w {
        b"BT_CONN" => Msg::Audio(true),
        b"BT_DISCN" => Msg::Audio(false),
        b"BLEPTT_CONN" => Msg::BlePtt(true),
        b"BLEPTT_DISCN" => Msg::BlePtt(false),
        b"BT_EMITTER" => Msg::Role(Role::Emitter),
        b"BT_RECEIVER" => Msg::Role(Role::Receiver),
        b"BLE_MASTER" => Msg::Ble(BleRole::Master),
        b"BLE_SLAVE" => Msg::Ble(BleRole::Slave),
        b"SCAN_START" => Msg::Search(true),
        b"SCAN_STOP" => Msg::Search(false),
        _ => Msg::Other,
    }
}

/// Where the module is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Powered down (0 9 2 1 off, or Low Power Mode).
    #[default]
    Off,
    /// Powered, waiting for its boot lines.
    Starting,
    /// Answering.
    Ready,
    /// Not answering: off for a moment before it is started again.
    Restarting,
    /// Not answering after [`RESTARTS`] restarts: off until 0 9 2 1 is turned off and on.
    Failed,
}

impl Phase {
    /// For the Link status screen and the terminal.
    pub fn word(self) -> &'static [u8] {
        match self {
            Phase::Off => b"Off",
            Phase::Starting => b"Starting",
            Phase::Ready => b"On",
            Phase::Restarting => b"Restarting",
            Phase::Failed => b"Not answering",
        }
    }
}

/// A device a search found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dev {
    pub addr: [u8; ADDR_LEN],
    pub name: [u8; NAME_MAX],
    pub name_n: u8,
}

impl Dev {
    pub const EMPTY: Dev = Dev { addr: [0; ADDR_LEN], name: [0; NAME_MAX], name_n: 0 };

    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_n as usize]
    }
}

/// What the module is doing, for the screens and the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    /// The roles the module reported at power-up (or [`Cmd::Role`] set), if it did.
    pub role: Option<Role>,
    pub ble: Option<BleRole>,
    /// Classic audio connected (`BT_CONN`): the audio route is the module's.
    pub audio: bool,
    /// A BLE PTT button connected (`BLEPTT_CONN`). Its presses never key the radio.
    pub ble_ptt: bool,
    /// A search runs.
    pub searching: bool,
    /// Devices found by the last search ([`Bt::devices`]).
    pub found: u8,
    /// The connected device's address, when Ferrite asked for the connection (`AT+CONN=`).
    pub peer: Option<[u8; ADDR_LEN]>,
    /// Connections Ferrite asked for that came up (`BT_CONN` after `AT+CONN=`), counted round: the UI saves the
    /// peer when it changes.
    pub conns: u8,
    pub version: [u8; VERSION_MAX],
    pub version_n: u8,
    /// Presses seen on the module's PTT lines (PC8, PC7) while it was on: counted, never keyed.
    pub ptt_presses: u16,
    /// Accessory channel keys seen (`+IM_DEVKEY_CH+/-`): counted, the channel not moved.
    pub ch_keys: u16,
    /// Commands that got ERROR [`TRIES`] times, or no answer.
    pub refused: u16,
    /// Restarts after the module stopped answering, since 0 9 2 1 was last turned on.
    pub restarts: u8,
}

impl Status {
    /// Powered down, nothing known (the default, as a constant).
    pub const OFF: Status = Status {
        phase: Phase::Off,
        role: None,
        ble: None,
        audio: false,
        ble_ptt: false,
        searching: false,
        found: 0,
        peer: None,
        conns: 0,
        version: [0; VERSION_MAX],
        version_n: 0,
        ptt_presses: 0,
        ch_keys: 0,
        refused: 0,
        restarts: 0,
    };

    pub fn version(&self) -> &[u8] {
        &self.version[..self.version_n as usize]
    }
}

/// What to do now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Out {
    /// Power the module (PB9 and PA3 high, USART1 at [`BAUD`]) or power it down (USART1 off, PB9 and PA3 low).
    pub power: Option<bool>,
    /// Send this command now.
    pub send: Option<Cmd>,
    /// The audio route: the module's (`true`: PE4 low, PE9 high, PC9 with the speaker) or the radio's own.
    pub route: Option<bool>,
}

/// What can be asked by hand (the bench terminal's `bt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Req {
    Version,
    Search,
    StopSearch,
    /// Connect to the found device with this index.
    Connect(u8),
    /// Connect to this address (a saved device).
    ConnectAddr([u8; ADDR_LEN]),
    Disconnect,
    Role(Role),
}

/// Why a request wasn't taken.
pub fn refused(st: &Status, r: Req) -> Option<&'static str> {
    if st.phase != Phase::Ready {
        return Some("the module isn't on (0 9 2 1), or isn't answering");
    }
    match r {
        Req::Connect(i) if i >= st.found => Some("no such device: bt search, then bt list"),
        Req::Disconnect if !st.audio => Some("nothing is connected"),
        Req::StopSearch if !st.searching => Some("no search runs"),
        _ => None,
    }
}

/// A step waiting its turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Send(Cmd),
    /// Wait this long before the next step.
    Pause(u32),
}

const QUEUE: usize = 6;

/// The module's state machine. One [`Bt::poll`] per line from the module and one per turn (every 10 ms or so).
pub struct Bt {
    st: Status,
    devs: [Dev; DEVICES],
    /// Steps to go, oldest first.
    queue: [Option<Job>; QUEUE],
    /// The command out: when sent and the tries left.
    out: Option<(Cmd, u32, u8)>,
    /// Starting: power came on at; Restarting: power went off at; a pause: ends at; a search: ends at.
    at: u32,
    pause_until: Option<u32>,
    search_until: u32,
    /// The module's PTT lines as last seen (PC8, PC7 pressed).
    ptt: (bool, bool),
    /// The address of the last `AT+CONN=` asked, until its `BT_CONN` (or its failure).
    connecting: Option<[u8; ADDR_LEN]>,
    /// `AT+MICGAIN=` and `AT+DACGAIN=` at each connect.
    gains: (u8, u8),
}

impl Default for Bt {
    fn default() -> Self {
        Self::new()
    }
}

impl Bt {
    pub const fn new() -> Self {
        Bt {
            st: Status::OFF,
            devs: [Dev::EMPTY; DEVICES],
            queue: [None; QUEUE],
            out: None,
            at: 0,
            pause_until: None,
            search_until: 0,
            ptt: (false, false),
            connecting: None,
            gains: (MIC_GAIN, DAC_GAIN),
        }
    }

    pub fn status(&self) -> &Status {
        &self.st
    }

    /// The devices the last search found.
    pub fn devices(&self) -> &[Dev] {
        &self.devs[..self.st.found as usize]
    }

    fn push(&mut self, j: Job) {
        if let Some(s) = self.queue.iter_mut().find(|s| s.is_none()) {
            *s = Some(j);
        }
    }

    fn pop(&mut self) -> Option<Job> {
        let j = self.queue[0].take();
        self.queue.rotate_left(1);
        j
    }

    fn clear(&mut self) {
        self.queue = [None; QUEUE];
        (self.out, self.pause_until) = (None, None);
    }

    /// A request by hand, at `now`. Err: why not.
    pub fn ask(&mut self, r: Req, now: u32) -> Result<(), &'static str> {
        if let Some(why) = refused(&self.st, r) {
            return Err(why);
        }
        match r {
            Req::Version => self.push(Job::Send(Cmd::Version)),
            Req::Search => {
                // Stock's search (0x08009E20, sub-step 2), without its AT+PAIRCLR (it wipes the module's pairings).
                if self.st.searching {
                    self.push(Job::Send(Cmd::ScanStop));
                }
                if self.st.audio {
                    self.push(Job::Send(Cmd::Disconnect));
                }
                self.push(Job::Send(Cmd::ScanAutoConnOff));
                self.push(Job::Pause(SCAN_GAP_MS));
                self.push(Job::Send(Cmd::Scan));
                self.st.found = 0;
            }
            Req::StopSearch => self.push(Job::Send(Cmd::ScanStop)),
            Req::Connect(i) => {
                if self.st.searching {
                    self.push(Job::Send(Cmd::ScanStop));
                }
                self.connect(self.devs[i as usize].addr);
            }
            Req::ConnectAddr(a) => {
                if self.st.searching {
                    self.push(Job::Send(Cmd::ScanStop));
                }
                self.connect(a);
            }
            Req::Disconnect => self.push(Job::Send(Cmd::Disconnect)),
            Req::Role(r) => self.push(Job::Send(Cmd::Role(r))),
        }
        let _ = now;
        Ok(())
    }

    fn connect(&mut self, a: [u8; ADDR_LEN]) {
        if self.st.audio {
            self.push(Job::Send(Cmd::Disconnect));
        }
        self.push(Job::Send(Cmd::Connect(a)));
        self.connecting = Some(a);
    }

    /// The gains to send at each connect (`AT+MICGAIN=`, `AT+DACGAIN=` values); while connected, sent now when
    /// they change (the menu's BT volume and mic gain).
    pub fn set_gains(&mut self, mic: u8, dac: u8) {
        if (mic, dac) == self.gains {
            return;
        }
        if self.st.audio && self.st.phase == Phase::Ready {
            if mic != self.gains.0 {
                self.push(Job::Send(Cmd::MicGain(mic)));
            }
            if dac != self.gains.1 {
                self.push(Job::Send(Cmd::DacGain(dac)));
            }
        }
        self.gains = (mic, dac);
    }

    /// The module's PTT lines (PC8 "PTT 1", PC7 "PTT 2", true = pulled low): a press is counted while the module
    /// is on, and that is all (stock keys the transmitter on them).
    pub fn ptt_lines(&mut self, pc8: bool, pc7: bool) {
        if self.st.phase == Phase::Off {
            self.ptt = (false, false);
            return;
        }
        if pc8 && !self.ptt.0 || pc7 && !self.ptt.1 {
            self.st.ptt_presses = self.st.ptt_presses.wrapping_add(1);
        }
        self.ptt = (pc8, pc7);
    }

    /// One turn at `now` (ms): `want` is 0 9 2 1 (the module on), `line` a line just received, if any.
    pub fn poll(&mut self, now: u32, want: bool, line: Option<&[u8]>) -> Out {
        let mut o = Out::default();
        let since = |t: u32| now.wrapping_sub(t);
        // On and off.
        match (want, self.st.phase) {
            (false, Phase::Off) => return o,
            (false, _) => {
                self.power_off(&mut o);
                self.st = Status { ptt_presses: self.st.ptt_presses, ch_keys: self.st.ch_keys, conns: self.st.conns, ..Status::default() };
                return o;
            }
            (true, Phase::Off) => {
                self.st.restarts = 0;
                self.power_on(now, &mut o);
                return o;
            }
            (true, Phase::Failed) => return o,
            (true, Phase::Restarting) => {
                if since(self.at) >= RESTART_OFF_MS {
                    self.power_on(now, &mut o);
                }
                return o;
            }
            _ => {}
        }
        if let Some(l) = line {
            self.line(now, parse(l), &mut o);
        }
        if o.power.is_some() {
            return o;
        }
        // Starting: the boot lines, or BOOT_MS.
        if self.st.phase == Phase::Starting {
            if since(self.at) >= BOOT_MS {
                self.ready();
            } else {
                return o;
            }
        }
        // The command out: its time.
        if let Some((c, at, tries)) = self.out {
            if since(at) < REPLY_MS {
                return o;
            }
            if tries > 1 {
                self.out = Some((c, now, tries - 1));
                o.send = Some(c);
                return o;
            }
            // Nothing in TRIES: the module isn't answering (stock: power cycled).
            self.st.refused = self.st.refused.wrapping_add(1);
            self.restart(now, &mut o);
            return o;
        }
        // A search's end.
        if self.st.searching && since(self.search_until) < 0x8000_0000 && !self.queue.contains(&Some(Job::Send(Cmd::ScanStop))) {
            self.push(Job::Send(Cmd::ScanStop));
        }
        if let Some(t) = self.pause_until {
            if since(t) >= 0x8000_0000 {
                return o;
            }
            self.pause_until = None;
        }
        match self.pop() {
            Some(Job::Send(c)) => {
                self.out = Some((c, now, TRIES));
                o.send = Some(c);
            }
            Some(Job::Pause(ms)) => self.pause_until = Some(now.wrapping_add(ms)),
            None => {}
        }
        o
    }

    fn power_on(&mut self, now: u32, o: &mut Out) {
        self.clear();
        self.st.phase = Phase::Starting;
        (self.st.role, self.st.ble, self.st.version_n) = (None, None, 0);
        self.at = now;
        o.power = Some(true);
    }

    fn power_off(&mut self, o: &mut Out) {
        self.clear();
        o.power = Some(false);
        if self.st.audio {
            o.route = Some(false);
        }
        (self.st.audio, self.st.ble_ptt, self.st.searching, self.st.peer) = (false, false, false, None);
        self.connecting = None;
        self.ptt = (false, false);
    }

    /// The module stopped answering: off, and on again after [`RESTART_OFF_MS`], or given up.
    fn restart(&mut self, now: u32, o: &mut Out) {
        self.power_off(o);
        self.st.restarts += 1;
        self.st.phase = if self.st.restarts > RESTARTS { Phase::Failed } else { Phase::Restarting };
        self.at = now;
    }

    /// Started: the version asked once (read only).
    fn ready(&mut self) {
        self.st.phase = Phase::Ready;
        self.push(Job::Send(Cmd::Version));
    }

    fn done(&mut self) {
        self.out = None;
    }

    fn line(&mut self, now: u32, m: Msg, o: &mut Out) {
        let out = self.out.map(|x| x.0);
        match m {
            Msg::Ok => match out {
                Some(Cmd::Scan) => {
                    self.st.searching = true;
                    self.search_until = now.wrapping_add(SEARCH_MS);
                    self.done();
                }
                Some(Cmd::ScanStop) => {
                    self.st.searching = false;
                    self.done();
                }
                Some(Cmd::Role(r)) => {
                    self.st.role = Some(r);
                    self.done();
                }
                Some(Cmd::Disconnect) => {
                    self.audio(false, o);
                    self.done();
                }
                Some(_) => self.done(),
                None => {}
            },
            Msg::Error => {
                if let Some((c, _, tries)) = self.out {
                    if tries > 1 {
                        self.out = Some((c, now, tries - 1));
                        o.send = Some(c);
                    } else {
                        // Refused TRIES times: dropped (stock power cycles; a module that answers is left on).
                        self.st.refused = self.st.refused.wrapping_add(1);
                        if matches!(c, Cmd::Connect(_)) {
                            self.connecting = None;
                        }
                        self.done();
                    }
                }
            }
            Msg::Version(v) => {
                let n = v.len().min(VERSION_MAX);
                self.st.version[..n].copy_from_slice(&v[..n]);
                self.st.version_n = n as u8;
                if out == Some(Cmd::Version) {
                    self.done();
                }
            }
            Msg::State { audio, ble_ptt } => {
                self.audio(audio, o);
                self.st.ble_ptt = ble_ptt;
            }
            Msg::Audio(on) => {
                self.audio(on, o);
                if on {
                    // Stock's gains at every connect (state 3, sub-steps 0x10-0x13).
                    self.push(Job::Send(Cmd::MicGain(self.gains.0)));
                    self.push(Job::Send(Cmd::DacGain(self.gains.1)));
                    if let Some(a) = self.connecting.take() {
                        self.st.peer = Some(a);
                        self.st.conns = self.st.conns.wrapping_add(1);
                    }
                } else {
                    self.st.peer = None;
                }
            }
            Msg::BlePtt(on) => self.st.ble_ptt = on,
            Msg::ChKey(_) => self.st.ch_keys = self.st.ch_keys.wrapping_add(1),
            Msg::Role(r) => self.st.role = Some(r),
            Msg::Ble(b) => {
                self.st.ble = Some(b);
                // Stock goes on at the BLE line (the last of the boot lines).
                if self.st.phase == Phase::Starting {
                    self.ready();
                }
            }
            Msg::Dev { addr, name } => {
                if !self.st.searching && out != Some(Cmd::Scan) {
                    return;
                }
                self.search_until = now.wrapping_add(SEARCH_AFTER_MS);
                let n = self.st.found as usize;
                if n >= DEVICES || self.devs[..n].iter().any(|d| d.addr == addr) {
                    return;
                }
                let d = &mut self.devs[n];
                d.addr = addr;
                d.name[..name.len()].copy_from_slice(name);
                d.name_n = name.len() as u8;
                self.st.found += 1;
            }
            Msg::Search(on) => {
                self.st.searching = on;
                if on {
                    self.search_until = now.wrapping_add(SEARCH_MS);
                }
            }
            Msg::Other => {}
        }
    }

    fn audio(&mut self, on: bool, o: &mut Out) {
        if on != self.st.audio {
            self.st.audio = on;
            o.route = Some(on);
        }
    }
}

/// The terminal's lines for `bt` (`i` from 0 until None) into `out`: the module's state, then (with `list`) the
/// devices found.
pub fn status_line(st: &Status, devs: &[Dev], list: bool, i: u8, out: &mut [u8; 48]) -> Option<usize> {
    let mut n = 0;
    let mut put = |s: &[u8]| {
        let k = s.len().min(48 - n);
        out[n..n + k].copy_from_slice(&s[..k]);
        n += k;
    };
    let mut num = [0u8; 3];
    if list {
        let d = devs.get(i as usize)?;
        put(b"  ");
        put(decimal(i, &mut num));
        put(b"  ");
        put(&d.addr);
        put(b"  ");
        put(d.name());
        return Some(n);
    }
    match i {
        0 => {
            put(b"  module: ");
            put(st.phase.word());
            if let Some(r) = st.role {
                put(if r == Role::Emitter { b", emitter" } else { b", receiver" });
            }
            if let Some(b) = st.ble {
                put(if b == BleRole::Master { b", BLE master" } else { b", BLE slave" });
            }
        }
        1 => {
            put(b"  version: ");
            put(if st.version_n > 0 { st.version() } else { b"-" });
        }
        2 => {
            put(b"  audio: ");
            if st.audio {
                put(b"connected");
                if let Some(d) = st.peer.and_then(|a| devs.iter().find(|d| d.addr == a)) {
                    put(b" to ");
                    put(d.name());
                }
            } else {
                put(b"not connected");
            }
            if st.searching {
                put(b", searching");
            }
        }
        3 => {
            put(b"  found ");
            put(decimal(st.found, &mut num));
            put(b", BLE PTT ");
            put(if st.ble_ptt { b"connected" } else { b"none" });
        }
        4 => {
            put(b"  ignored: PTT ");
            put(decimal(st.ptt_presses.min(255) as u8, &mut num));
            put(b", channel keys ");
            put(decimal(st.ch_keys.min(255) as u8, &mut num));
        }
        5 => {
            put(b"  refused ");
            put(decimal(st.refused.min(255) as u8, &mut num));
            put(b", restarts ");
            put(decimal(st.restarts, &mut num));
        }
        _ => return None,
    }
    Some(n)
}

#[cfg(test)]
mod tests;
