//! The RM-08's Bluetooth task (`tasks::bt08`, the `bt-audio` feature, on with radio-rm08 only): the only owner of the module's
//! power (PB9), its control line (PA3), USART1 and the Bluetooth audio route (PE9, PC9 with the speaker, PE4 low
//! while it holds the route). The module's logic is `ferrite_core::rm08bt` (host-tested); stock's behaviour is
//! `~/Code/rm08/analysis/bluetooth.md`.
//!
//! - 0 3 9 1 / 0 9 2 1 (`chan::BT_ON`, off in Low Power Mode) powers it: USART1 at 115200 8N1, PB9 and PA3 high; off: USART1
//!   off (its pins analog), PB9 and PA3 low, the route back to the radio. Off at every power-on unless 0 9 2 1 is on.
//! - **The data pipe** ([`Bt::data`], stock's data mode: the module as classic receiver and BLE slave): FFE1's bytes go
//!   to the UI task (`BT_IN`) and its answers back (`BT_OUT`), for the link, the terminal or KISS, as the RT-950's link
//!   task does with the BT513. No speed unlock: the module runs at 115200 from power-on (LINK-15.1).
//! - **A headset's PTT** (LINK-36.4): the module's lines (PC8 "PTT 1", PC7 "PTT 2", pulled up) are read and counted while
//!   it is on. With MENU 0 3 9 8 on they are PTT A and B to the input and Radio tasks (`board::BT_PTT`), as stock:
//!   every check a PTT press meets applies. While the radio is keyed with the mic and a headset
//!   has the audio, PC8 is held low, as stock (0x08009E4C), which seems to be how the module is told to send its
//!   mic; at the release it goes high, then back to an input. An accessory's channel keys are only counted.
//! - MENU 0 3 9 (the App's requests and the two levels, [`ui_turn`]) and the terminal's `bt` ([`answer`]; every
//!   RM-08 app build has the line commands) search, connect, disconnect, set the levels and what the module is for; `bt role` the classic role alone. Every line to and from the module goes to the cable log (TERM-28) in
//!   builds that have one (the bench builds, which don't fit the RM-08's flash yet).

use crate::chan::{BT_IN, BT_ON, BT_OUT, TERM_WAKE};
use crate::hal::gpio::{pin, Mode, Pin, GPIOC};
use crate::hal::uart;
use crate::report::UART_BT;
use core::cell::RefCell;
use core::sync::atomic::Ordering::Relaxed;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::{Instant, Timer};
use ferrite_core::link::{BtPace, BtPacer};
use ferrite_core::rm08bt::{Bt, Dev, Out, Pipe, PttHold, Status, Use, BAUD, CMD_MAX, DEVICES};

/// PC8 / PC7: the module's "PTT 1" / "PTT 2" lines, low = pressed (stock 0x08009EDC). Inputs with pull-up, PC8 but for a key-up.
const PTT1: Pin = pin(GPIOC, 8);
const PTT2: Pin = pin(GPIOC, 7);

/// The module's state and the devices it knows, as last read.
type Seen = super::link::Late<(Status, [Dev; DEVICES])>;
/// The module as last seen, for the screens and the terminal.
static SEEN: Mutex<CriticalSectionRawMutex, RefCell<Seen>> = Mutex::new(RefCell::new(super::link::Late::new()));

/// A request from the terminal's `bt`, for the task's next turn.
static ASK: embassy_sync::signal::Signal<CriticalSectionRawMutex, ferrite_core::rm08bt::Req> = embassy_sync::signal::Signal::new();

/// The `AT+MICGAIN=` (high byte) and `AT+DACGAIN=` (low byte) values: MENU 0 3 9 5 and 0 3 9 6, from the UI task.
static GAINS: core::sync::atomic::AtomicU16 =
    core::sync::atomic::AtomicU16::new((ferrite_core::rm08bt::MIC_GAIN as u16) << 8 | ferrite_core::rm08bt::DAC_GAIN as u16);

/// MENU 0 3 9 7: the module is for headsets.
static HEADSET: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// MENU 0 3 9 8: a headset's PTT keys the radio.
static PTT_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// A session runs on Bluetooth (the UI task's ports).
pub static LINK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The data pipe's pace towards the module: about 5 KB/s with requests in flight, nothing lost in 240 of them (bench,
/// Dec 24, 2026). Unpaced lost nothing either (5.2 KB/s, one adapter): the gap is the margin for a slower phone.
const PACE: BtPace = BtPace { burst: 160, gap_ms: 10 };
/// Bytes sent per turn.
const CHUNK: usize = 64;

/// [`SEEN`], or the module off until the task's first turn.
#[inline(never)]
fn seen() -> (Status, [Dev; DEVICES]) {
    SEEN.lock(|s| s.borrow_mut().as_mut().map_or((Status::OFF, [Dev::EMPTY; DEVICES]), |s| *s))
}

/// The module's state now.
pub fn status() -> Status {
    seen().0
}

/// The UI task's turn: the App gets the module's state and found devices; its request (MENU 0 3 9) and the gains
/// go to this task.
pub fn ui_turn(app: &mut ferrite_app::App) {
    let (st, devs) = seen();
    app.bt_update(st, &devs[..(st.found as usize).min(DEVICES)]);
    if let Some(r) = app.bt.ask.take() {
        ASK.signal(r);
    }
    let (mic, dac) = ferrite_app::z_bluetooth::gains(app.settings());
    HEADSET.store(ferrite_app::z_bluetooth::uses(app.settings()) == Use::Headset, Relaxed);
    PTT_ON.store(ferrite_app::z_bluetooth::ptt(app.settings()), Relaxed);
    GAINS.store((mic as u16) << 8 | dac as u16, Relaxed);
}

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

#[embassy_executor::task]
pub async fn task() {
    let mut bt = Bt::new();
    let mut lines = ferrite_core::rm08bt::Lines::new();
    let mut held = false; // PC8 driven low
    let mut hold = PttHold::default();
    let mut pipe = Pipe::new();
    let mut pacer = BtPacer::default();
    loop {
        let want = BT_ON.load(Relaxed);
        if let Some(r) = ASK.try_take() {
            let _ = bt.ask(r, now_ms());
        }
        let g = GAINS.load(Relaxed);
        bt.set_gains((g >> 8) as u8, g as u8);
        bt.set_use(if HEADSET.load(Relaxed) { Use::Headset } else { Use::Data });
        bt.set_link(LINK.load(Relaxed));
        let data = bt.data(now_ms());
        let mut busy = false;
        if data {
            busy = receive(&mut pipe);
            busy |= send(&mut pacer).await;
        } else {
            BT_OUT.clear(); // nobody to answer
        }
        while let Some(b) = if data { None } else { uart::getc(UART_BT) } {
            if lines.push(b) {
                let l = lines.line();
                log(b"bt: < ", l);
                let o = bt.poll(now_ms(), want, Some(l));
                apply(o).await;
            }
        }
        let o = bt.poll(now_ms(), want, None);
        apply(o).await;
        bt.ptt_lines(!held && !PTT1.read(), !PTT2.read());
        let ptt = bt.ptt_keys(PTT_ON.load(Relaxed));
        crate::board::BT_PTT.store(ptt, Relaxed);
        let now = hold.turn(crate::board::VOICE_KEYED.load(Relaxed), crate::board::bt_routed(), ptt);
        if now != held {
            held = now;
            if held {
                PTT1.output(false, Mode::OutPp);
            } else {
                PTT1.write(true);
                cortex_m::asm::delay(12_000); // 100 us, as stock
                PTT1.config(Mode::InPu);
            }
        }
        SEEN.lock(|s| {
            let mut s = s.borrow_mut();
            if s.as_mut().is_none() {
                s.put((Status::OFF, [Dev::EMPTY; DEVICES]));
            }
            let Some(s) = s.as_mut() else { return };
            s.0 = *bt.status();
            let d = bt.devices();
            s.1[..d.len()].copy_from_slice(d);
        });
        Timer::after_millis(if busy { 1 } else { 10 }).await;
    }
}

/// [`BT_OUT`] with fewer bytes than this has room for the next pushed frame and an answer (`2 * MAX_WIRE`).
pub const LOW: u16 = (512 - 2 * ferrite_core::link::MAX_WIRE - 4) as u16;

/// The pipe's received bytes to the UI task, as many as it has room for (the rest wait in the UART's ring). True if
/// any came.
fn receive(pipe: &mut Pipe) -> bool {
    let now = now_ms();
    let mut got = false;
    // a byte can let a held start go with it
    while BT_IN.room() > 4 {
        let Some(b) = uart::getc(UART_BT) else {
            pipe.idle(now, &mut |b| {
                BT_IN.put(b);
            });
            break;
        };
        pipe.push(b, now, &mut |b| {
            BT_IN.put(b);
        });
        got = true;
    }
    if got || BT_IN.count() > 0 {
        TERM_WAKE.signal(());
    }
    got
}

/// A chunk of the answers to the module, paced. True while more waits.
async fn send(pacer: &mut BtPacer) -> bool {
    let now = Instant::now().as_millis();
    let most = pacer.allow(PACE, now).min(CHUNK);
    let mut n = 0;
    let was = BT_OUT.count();
    while n < most {
        let Some(b) = BT_OUT.get() else { break };
        while !uart::tx_free(UART_BT) {
            embassy_futures::yield_now().await;
        }
        uart::write(UART_BT, &[b]);
        n += 1;
    }
    pacer.sent(PACE, n, Instant::now().as_millis());
    if n > 0 && was >= LOW && was - (n as u16) < LOW {
        TERM_WAKE.signal(()); // room again: the next frame before this one's end, so the pipe stays full
    }
    BT_OUT.count() > 0
}

async fn apply(o: Out) {
    match o.power {
        Some(true) => {
            // Stock: USART1 already running, PA3 then PB9 high, no wait.
            uart::init(UART_BT, BAUD);
            crate::board::BT_CTL.write(true);
            crate::board::BT_PWR.write(true);
        }
        Some(false) => {
            uart::deinit(UART_BT);
            crate::board::BT_PWR.write(false);
            crate::board::BT_CTL.write(false);
        }
        None => {}
    }
    if let Some(on) = o.route {
        crate::board::bt_route(on);
    }
    if let Some(c) = o.send {
        let mut t = [0u8; CMD_MAX];
        let n = c.text(&mut t);
        log(b"bt: > ", &t[..n - 2]);
        // 115200: about 87 us a byte; each byte as the data register takes it, yielding between.
        for &b in &t[..n] {
            while !uart::tx_free(UART_BT) {
                embassy_futures::yield_now().await;
            }
            uart::write(UART_BT, &[b]);
        }
    }
}

/// TERM-28: the line on the cable log (bench builds; nothing otherwise).
fn log(tag: &[u8], l: &[u8]) {
    crate::bringup::linef(|w| {
        let _ = ufmt::uwrite!(w, "{}{}", core::str::from_utf8(tag).unwrap_or(""), core::str::from_utf8(l).unwrap_or("?"));
    });
}

/// The terminal's `bt` (`DebugReq::Bt08`): line `i` of the answer; at `i` 0 a request is taken (or refused).
#[cfg(feature = "line-cmds")]
pub fn answer(ask: ferrite_core::msg::Bt08Ask, i: u8) -> ferrite_core::msg::DebugAns {
    use ferrite_core::msg::{Bt08Ask, DebugAns};
    use ferrite_core::rm08bt::{refused, status_line};
    let (st, devs) = seen();
    let mut text = [0u8; 48];
    let (list, req) = match ask {
        Bt08Ask::Status => (false, None),
        Bt08Ask::List => (true, None),
        Bt08Ask::Do(r) => (false, Some(r)),
    };
    if let (0, Some(r)) = (i, req) {
        if let Some(why) = refused(&st, r) {
            return DebugAns::Refused(why);
        }
        ASK.signal(r);
        let s = b"  asked; bt shows the module";
        text[..s.len()].copy_from_slice(s);
        return DebugAns::Bt08 { text, n: s.len() as u8, more: false };
    }
    match status_line(&st, &devs[..st.found as usize], list, i, &mut text) {
        Some(n) => DebugAns::Bt08 { text, n: n as u8, more: true },
        None if i == 0 && list => {
            let s = b"  none found: bt search";
            text[..s.len()].copy_from_slice(s);
            DebugAns::Bt08 { text, n: s.len() as u8, more: false }
        }
        None => DebugAns::Bt08 { text, n: 0, more: false },
    }
}
