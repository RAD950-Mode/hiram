//! The RM-08's link task (in place of the RT-950's `tasks/link.rs`, picked by `tasks/mod.rs`): USB is its cable.
//!
//! - **USB HID, stock's identity** (`at32-usbd`: 2E3C:5745, 64-byte reports with ID 0xF0, the 0xF0 framing and its
//!   CRC-16/XMODEM). A host opens a session with stock's CPS handshake (`PROGRAMC8000U`), answered ACK with the data
//!   `FERRITE`; after it, CONSOLE ('c') reports carry a raw byte stream each way. **That stream is the RM-08's
//!   programming cable**: its bytes go to `TERM_IN` and `TERM_OUT`'s to the host, exactly as the RT-950's link task
//!   moves UART4's, so the UI task's ports run the terminal, the link protocol and KISS on it unchanged (TERM-2's
//!   first-byte switch, the link trusted as the cable is, LINK-7, remote keys `BY_CABLE`), and the cable log
//!   (TERM-28, bench builds) goes there too. What differs from the cable: no rate (`BAUD`'s answer changes
//!   nothing here: the request is taken and dropped), no XON/XOFF (a host report waits NAKed in the endpoint until
//!   there is room, so nothing is lost), no speaker-mic or keyed hold (the RM-08 has neither), and no receive audio
//!   (`ferrite_core::model::LINK_AUDIO`). What the UI writes while no host has handshaken is dropped, as a cable with
//!   nothing on its far end would, so no writer waits for room that never comes, and a host's first report after its
//!   handshake is its own answer.
//! - **A USB sound card beside it** (LINK-78, decided Dec 8, 2026; the app's descriptors only, the bootloader's are
//!   untouched): the device is composite, stock's HID interface 0 unchanged and a USB Audio Class 1 function joined to
//!   it (`at32_usbd::desc::CONFIG_AUDIO`) and named "Ferrite" (the product string), 16 kHz mono 16-bit each way. Radio to PC: while the host has the IN
//!   stream's alternate 1 ([`uac_in_on`]) the DSP task captures and hands each half's decoder samples to [`uac_rx`]
//!   (LINK-13.8's gain, silence while nothing is heard, 24 to 16 kHz) into a ring the interrupt empties a packet a
//!   millisecond ([`at32_usbd::uac`]). PC to radio (LINK-13.2, the remote head's mic): every packet counted
//!   ([`UAC_OUT`]); while a remote key-up from the cable's session (LINK-20) holds the transmitter keyed and the host
//!   streams ([`head_tx_on`]), the DSP task plays them out of DAC1 into the BK4829's mic input ([`head_start`],
//!   [`head_next`]: an 8 ms prebuffer, 16 to 48 kHz, the level clamped), and at no other time ([`TX_GATE`]). Nothing
//!   here keys the transmitter: audio arriving never does (no VOX from USB). The capture holds the clock at the
//!   build's speed (PWR-26.4) while it runs; the endpoints' two buffers each way ride out the governor's ~0.7 ms with
//!   interrupts off at other times.
//! - **A USB serial port for CAT control** (LINK-79, LINK-81, decided Dec 8, 2026): a CDC-ACM function joined by an
//!   interface association (interfaces 4 and 5: `at32_usbd::desc::CONFIG_FULL`), so a PC sees a serial port with no
//!   driver (Linux /dev/ttyACMn, macOS /dev/cu.usbmodem*, Windows 10+ COMn). Its bytes go to [`CAT_IN`] and come from
//!   [`CAT_OUT`]; the UI task answers them with `ferrite_app::cat` (a Kenwood TS-2000 subset: hamlib's model 2014),
//!   setting slots through the App as the link's `SLOT` does. It never transmits: every transmit command is refused.
//! - **The enlarged packet memory** (LINK-79): the three functions need more than the block's 512 bytes, so CRM_MISC1's
//!   USBBUFS is set before the block's clock ([`at32::big_buffer`]) and the buffer addressed at 0x40007800
//!   ([`at32::At32Ex`], the map in `at32_usbd::regs::full`). Stock's app and its bootloader run with it clear, so
//!   every way out of the bus (the bootloader jump [`to_bootloader`], the power-off [`usb_off`], the fault path's
//!   `at32::disconnect`) goes through [`at32::leave`]: the sound card's streams stopped, the block reset, powered
//!   down and off the bus, its clock off, then USBBUFS back to 0, and only then the jump.
//! - **The screen mirror** (LINK-80, in place of LINK-19's text readback and the Live View on this radio): while a
//!   host asks for it (an 's' report after the handshake), what the UI draws is also coded (`at32_usbd::screen`)
//!   into [`MIRROR`] by the panel (`display.rs`), and the USB interrupt sends it in 's' reports whenever no console
//!   bytes wait (each millisecond: about 57 KB/s), or, asked with the 's' request's argument 3, raw on the bulk
//!   endpoint EP6 (interface 6, `at32_usbd::desc::MIRROR_EP`: as fast as the drawing makes it; the remote head reads
//!   it there). A start makes the UI draw everything again ([`mirror_take_repaint`]). `tools/rm08_screen.py` shows
//!   it. Nothing waits for the link inside a draw ([`mirror_put`] drops an op that doesn't fit): what didn't fit, and
//!   a start's whole screen, go a strip of rows at a time, each drawn for the viewer alone once the ring has emptied
//!   (`display::Mirror`, `at32_usbd::screen::Strips`), so a big change takes the link's time without holding the UI
//!   task; a host that stops reading turns it off after [`MIRROR_STALL_MS`].
//! - **Stock's update path**: 'U' after the handshake is answered ACK (stock's reply), then the stock bootloader
//!   ([`to_bootloader`]). Every other stock command gets 0xE3, a damaged report 0xE4, as stock.
//! - **The USB clock**: the 48 MHz HICK trimmed by the ACC against the host's SOF (`at32::clock_hick48_acc`), not
//!   stock's PLL / 2.5: Ferrite's governor moves the PLL between 24, 120 and 240 MHz (through the 8 MHz crystal while
//!   it switches), and no USBDIV makes 48 MHz from 24 or 240. The HICK runs whatever the PLL does; the clock switch
//!   only holds interrupts off for about 0.7 ms, which the endpoints ride out NAKing (the host polls every 2 ms).
//! - **Leaving the bus** (`at32::disconnect`: the block reset and powered down, D+ held low): the fault path, the
//!   power-off ([`usb_off`]) and the bootloader jump.
//! - No link on the mic: UART4 is the hand mic's line (`board::MIC_RX`); the input task listens and sends only the
//!   mic's 3-byte reply (`rm08_input`).
//! - No Bluetooth link: the RM-08's module is another one with another command set (an audio module, not a data
//!   bridge); its own task drives it (`tasks::bt08`, board/rm08_bt.rs). What the UI queues for a Bluetooth link is
//!   dropped here.
//!
//! The USB interrupt (IRQ 20, USB_LP / CAN1_RX0, as stock's vector table has it; priority [`PRIO_USB`], above the DSP
//! and Radio executors) handles the block and moves reports to and from the pipe; this task moves the pipe's bytes to and from
//! the UI's rings, inside a critical section that the interrupt shares. IRQs 19 (USB_HP: isochronous and double-buffered
//! endpoints, none here), 42 (USB wake-up, EXINT 18: not enabled) and 72 (the ACC: its interrupts left off) stay
//! disabled and on the fault path, as every line Ferrite doesn't use.

use crate::chan::{LINK_BAUD, TERM_IN, TERM_OUT, TERM_WAKE};
use crate::ring::Ring;
use at32_usbd::{at32, AudioHooks, Pipe, Usbd};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};
use at32_usbd::uac;
use core::cell::RefCell;
use critical_section::Mutex;
use embassy_futures::select::select;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};

/// The USB interrupt's NVIC priority: the input executor's level (5), above the DSP (6) and Radio (7) executors, below
/// the UARTs (3) and the time driver (4). Its work is short (a report or a sound-card packet into or out of packet
/// memory). It was 8, below every executor: a DSP block (each 8 ms while the sound card streams) held it off for more
/// than a frame, the isochronous IN endpoint's two buffers ran out and the hardware sent a stale one again: duplicate
/// packets, the ring drained at well under 16 kHz and every packet went out at 17 samples (Dec 9, 2026, the remote
/// head: 17,268 of 17,529 packets). Level 5 adds nothing to the nested stack: it can't preempt the input task.
pub const PRIO_USB: u8 = 5;
/// D+ held low this long before the block comes on (as stock's start-up pulse), so a host that still had the
/// bootloader's device, or this image's before a restart, sees it leave.
const PULSE_MS: u32 = 10;
/// Before the bootloader: the device off the bus this long first, so the host sees it go before the bootloader's comes.
const LEAVE_MS: u32 = 50;
/// The ACK to 'U' gets this long to reach the host; the bootloader follows either way, as stock's does.
const ACK_WAIT: Duration = Duration::from_millis(250);

/// The pipe's rings: room for nine reports out (18 ms at one report per 2 ms interval; `TERM_OUT` holds the rest)
/// and two in (`TERM_IN` takes 64 bytes a turn).
type Con = Pipe<512, 128>;

struct Usb {
    dev: Usbd<at32::At32Ex>,
    con: Con,
    /// Bus resets seen when last looked at: a new one starts the pipe over (no host until its handshake).
    resets: u32,
    /// The screen mirror's report count (its reports' `arg`).
    screen_seq: u16,
}

/// A value set later, in `.bss` until then. `Option<T>`'s None is a niche byte inside a big T, which put all of it in
/// `.data`: 1 KB of zeros in flash, copied at start.
pub struct Late<T> {
    set: bool,
    v: core::mem::MaybeUninit<T>,
}
impl<T> Late<T> {
    pub const fn new() -> Self {
        Late { set: false, v: core::mem::MaybeUninit::uninit() }
    }
    pub fn as_mut(&mut self) -> Option<&mut T> {
        // SAFETY: `put` wrote it before it set the flag.
        if self.set { Some(unsafe { self.v.assume_init_mut() }) } else { None }
    }
    pub fn put(&mut self, v: T) {
        self.v.write(v);
        self.set = true;
    }
}

static USB: Mutex<RefCell<Late<Usb>>> = Mutex::new(RefCell::new(Late::new()));
/// The interrupt saw something: the task's next turn now.
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// IRQ 20 (`board::LINK_IRQ`): everything the block has pending, and reports moved to and from the pipe.
pub extern "C" fn usb_isr() {
    critical_section::with(|cs| {
        if let Some(u) = USB.borrow_ref_mut(cs).as_mut() {
            u.dev.poll();
            u.dev.pump(&mut u.con);
            if cdc_pump(u) {
                TERM_WAKE.signal(()); // CAT bytes for the UI task
            }
            screen_pump(u);
        }
    });
    WAKE.signal(());
}

/// IRQ 20 pended: the interrupt runs as soon as this context lets it (thread mode: at once).
fn pend_usb() {
    const NVIC_ISPR: u32 = 0xE000_E200;
    let irq = at32::IRQ_USB_LP as u32;
    // SAFETY: NVIC's set-pending register for IRQ 20; writing a 1 pends it, 0s change nothing.
    unsafe { core::ptr::write_volatile((NVIC_ISPR + 4 * (irq / 32)) as *mut u32, 1 << (irq % 32)) };
}

// ---- The CAT port (LINK-79, LINK-81) ----

static CAT_IN_BUF: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
static CAT_OUT_BUF: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
/// The serial port's bytes from the PC (the interrupt fills it, the UI task reads it).
pub static CAT_IN: Ring<'static> = Ring::new(&CAT_IN_BUF);
/// The answers (the UI task fills it, then [`cat_kick`]; the interrupt sends it).
pub static CAT_OUT: Ring<'static> = Ring::new(&CAT_OUT_BUF);

/// Answers wait in [`CAT_OUT`]: the interrupt sends them now.
pub fn cat_kick() {
    pend_usb();
}

/// The serial port's packets to and from the rings: a packet from the host only when it fits whole (it waits NAKed
/// in the endpoint meanwhile), answers up to 63 bytes a packet. True if bytes came.
fn cdc_pump(u: &mut Usb) -> bool {
    let mut got = false;
    if CAT_IN.room() as usize >= at32_usbd::desc::CDC_PACKET {
        if let Some((b, n)) = u.dev.cdc_take() {
            for &c in &b[..n] {
                CAT_IN.put(c);
            }
            got = n > 0;
        }
    }
    if u.dev.cdc_can_send() && CAT_OUT.count() > 0 {
        let mut b = [0u8; at32_usbd::desc::CDC_PACKET - 1];
        let mut n = 0;
        while n < b.len() {
            let Some(c) = CAT_OUT.get() else { break };
            b[n] = c;
            n += 1;
        }
        u.dev.cdc_send(&b[..n]);
    }
    got
}

// ---- The screen mirror (LINK-80) ----

static MIRROR_BUF: [AtomicU8; 1024] = [const { AtomicU8::new(0) }; 1024];
/// The screen's stream (`at32_usbd::screen`): the panel fills it, the interrupt sends it.
pub static MIRROR: Ring<'static> = Ring::new(&MIRROR_BUF);
/// A host wants the screen (its 's' report), and it is flowing.
pub static MIRROR_ON: AtomicBool = AtomicBool::new(false);
/// The stream goes on the bulk endpoint (EP6, the 's' request's argument 3), not in 's' reports.
static MIRROR_BULK: AtomicBool = AtomicBool::new(false);
/// LINK-80.1: the viewer is on Bluetooth: the UI task empties [`MIRROR`] itself, into the link's events, and the USB
/// interrupt leaves it alone. A USB viewer comes first: its start takes the mirror, and Bluetooth's comes back after.
static MIRROR_BT: AtomicBool = AtomicBool::new(false);
/// LINK-80.2: Bluetooth's viewer asked for pixels.
static MIRROR_PX: AtomicBool = AtomicBool::new(false);
/// A start: the UI task sends the whole screen again, from a SYNC ([`mirror_take_repaint`]).
static MIRROR_REPAINT: AtomicBool = AtomicBool::new(false);
/// The UI task waits for [`MIRROR`] to empty (a round of strips, `at32_usbd::screen::Strips`): the interrupt wakes
/// it (`TERM_WAKE`) when the ring runs dry.
static MIRROR_WAIT: AtomicBool = AtomicBool::new(false);
/// The mirror's reports sent (the link task's look for a host that stopped reading).
static MIRROR_SENT: AtomicU32 = AtomicU32::new(0);
/// With bytes waiting in [`MIRROR`] and none leaving it for this long, the mirror is off (the host stopped reading);
/// a host's next 's' (its keep-alive, arg 2, or 3 on the bulk endpoint) starts it again.
pub const MIRROR_STALL_MS: u64 = 1000;

/// A start asked for since the last call: the UI task sends the whole screen again.
pub fn mirror_take_repaint() -> bool {
    MIRROR_REPAINT.swap(false, Relaxed)
}

/// LINK-80.1, each UI pass: `want`, Bluetooth's session wants the screen; `start`, from its start. True when the
/// stream (re)starts here: its next event says so.
pub fn mirror_bt(want: bool, start: bool, pixels: bool) -> bool {
    critical_section::with(|_| {
        let (on, bt) = (MIRROR_ON.load(Relaxed), MIRROR_BT.load(Relaxed));
        if !want {
            if bt {
                MIRROR_BT.store(false, Relaxed);
                MIRROR_ON.store(false, Relaxed);
                MIRROR.clear();
            }
            return false;
        }
        if on && !(bt && start) {
            return false; // it flows already, or USB has it
        }
        MIRROR.clear();
        MIRROR_BULK.store(false, Relaxed);
        MIRROR_BT.store(true, Relaxed);
        MIRROR_PX.store(pixels, Relaxed);
        MIRROR_ON.store(true, Relaxed);
        MIRROR_REPAINT.store(true, Relaxed);
        true
    })
}

/// LINK-80.1: the stream is drawing commands: the viewer is on Bluetooth and didn't ask for pixels.
pub fn mirror_cmds() -> bool {
    MIRROR_BT.load(Relaxed) && !MIRROR_PX.load(Relaxed)
}

/// LINK-80.1: the stream's next byte for Bluetooth's event; None when none waits or the stream isn't Bluetooth's.
pub fn mirror_bt_get() -> Option<u8> {
    if MIRROR_BT.load(Relaxed) {
        MIRROR.get()
    } else {
        None
    }
}

/// One op of the stream into [`MIRROR`], whole, or false at once if it doesn't fit (or the mirror is off): never a
/// wait. The panel calls this from deep inside a draw, and the UI task waiting there for the link (then about 28 KB/s)
/// held its deepest stack for as long as a big redraw took to send, under the Radio and DSP tasks' interrupts (the
/// sound card's stream keeps the DSP task running): the radio reset with both on (Dec 9, 2026). What doesn't fit is
/// sent again later, a strip at a time, from a shallow point of the UI task's loop (`display::Mirror`).
pub fn mirror_put(op: &[u8]) -> bool {
    if !MIRROR_ON.load(Relaxed) || (MIRROR.room() as usize) < op.len() {
        return false;
    }
    let was = MIRROR.count() as usize;
    for &b in op {
        MIRROR.put(b);
    }
    // a packet's worth waiting: the interrupt starts sending now, mid-draw, rather than at the pass's end (on the
    // bulk endpoint each packet sent brings the next, so the ring drains as fast as the drawing fills it)
    if was < at32_usbd::desc::MIRROR_PACKET && was + op.len() >= at32_usbd::desc::MIRROR_PACKET {
        pend_usb();
    }
    true
}

/// The stream goes on the bulk endpoint.
pub fn mirror_bulk() -> bool {
    MIRROR_BULK.load(Relaxed)
}

/// What a strip may fill: the ring's room when empty, or on the bulk endpoint sixteen times that (the interrupt drains
/// the ring while the strip is drawn, far faster than the drawing fills it: a whole render made about 4 KB in 150 ms;
/// a strip that still overflows is sent again half as tall).
pub fn mirror_size() -> u32 {
    let ring = MIRROR.room() as u32 + MIRROR.count() as u32;
    if MIRROR_BULK.load(Relaxed) {
        ring * 16
    } else {
        ring
    }
}

/// True when [`MIRROR`] is empty; otherwise false, and the interrupt wakes the UI task once it is.
pub fn mirror_empty() -> bool {
    if MIRROR.count() == 0 {
        MIRROR_WAIT.store(false, Relaxed);
        return true;
    }
    MIRROR_WAIT.store(true, Relaxed);
    // the ring may have run dry between the look and the flag: look again
    MIRROR.count() == 0
}

/// What the UI task drew for the mirror goes now (the interrupt sends its first report at once).
pub fn mirror_kick() {
    if MIRROR_BT.load(Relaxed) {
        // the UI task's next pass sends it; with an event still going out, the Bluetooth task wakes it (its ring empty)
        if MIRROR.count() > 0 && crate::chan::BT_OUT.count() < super::bt08::LOW {
            TERM_WAKE.signal(());
        }
        return;
    }
    if MIRROR_ON.load(Relaxed) && MIRROR.count() > 0 {
        pend_usb();
    }
}

/// The host's screen requests, and the stream's next bytes: an 's' report when EP1 IN is free and no console bytes
/// wait, or (the host asked with argument 3) a bulk packet on EP6 whenever it is free, each burst ended by a short one.
fn screen_pump(u: &mut Usb) {
    match u.con.take_screen() {
        Some(0) if !MIRROR_BT.load(Relaxed) => MIRROR_ON.store(false, Relaxed),
        // 1 a start; 2 keep on (a start if off); 3 a start on the bulk endpoint, or keep on there
        Some(a) if a == 1 || !MIRROR_ON.load(Relaxed) || a == 3 && !MIRROR_BULK.load(Relaxed)
            || a > 0 && MIRROR_BT.load(Relaxed) => {
            MIRROR_BT.store(false, Relaxed); // LINK-80.1: USB first
            MIRROR.clear(); // the viewer reads from the SYNC the restart begins with
            MIRROR_BULK.store(a == 3, Relaxed);
            MIRROR_ON.store(true, Relaxed);
            MIRROR_REPAINT.store(true, Relaxed);
            u.screen_seq = 0;
            TERM_WAKE.signal(()); // the UI task's next pass now, not at its next tick
        }
        _ => {}
    }
    if !MIRROR_ON.load(Relaxed) || MIRROR_BT.load(Relaxed) {
        return;
    }
    if MIRROR_BULK.load(Relaxed) {
        if !u.dev.mirror_can_send() {
            return;
        }
        let mut d = [0u8; at32_usbd::desc::MIRROR_PACKET];
        let mut n = 0;
        while n < d.len() {
            let Some(c) = MIRROR.get() else { break };
            d[n] = c;
            n += 1;
        }
        if n == 0 && !u.dev.mirror_owes_short() {
            return;
        }
        u.dev.mirror_send(&d[..n]);
    } else {
        if !u.dev.can_send() || u.con.pending() > 0 || MIRROR.count() == 0 {
            return;
        }
        let mut d = [0u8; at32_usbd::frame::MAX_DATA];
        let mut n = 0;
        while n < d.len() {
            let Some(c) = MIRROR.get() else { break };
            d[n] = c;
            n += 1;
        }
        u.dev.send_report(&at32_usbd::frame::encode(at32_usbd::frame::SCREEN, u.screen_seq, &d[..n], 0));
        u.screen_seq = u.screen_seq.wrapping_add(1);
    }
    MIRROR_SENT.fetch_add(1, Relaxed);
    if MIRROR.count() == 0 && MIRROR_WAIT.swap(false, Relaxed) {
        TERM_WAKE.signal(()); // the UI task's next strip
    }
}

// ---- The USB sound card (LINK-78) ----

/// Receive audio at 16 kHz, from the DSP task to the interrupt.
static UAC_RING: uac::Ring<{ uac::RING }> = uac::Ring::new();
/// The interrupt's packet sizes (its own, inside its critical section).
static UAC_PACER: Mutex<RefCell<uac::Pacer>> = Mutex::new(RefCell::new(uac::Pacer::new()));
/// The host streams from the IN interface (its alternate 1).
static UAC_IN: AtomicBool = AtomicBool::new(false);
/// The tap starts over (its gain and phase) at the next half: a stream just started.
static UAC_FRESH: AtomicBool = AtomicBool::new(false);
/// What the PC sent (LINK-13.2: every packet counted, played or not; never keyed on).
pub static UAC_OUT: uac::OutStats = uac::OutStats::new();
/// LINK-13.2: the host streams to the OUT interface (its alternate 1).
static UAC_OUT_ON: AtomicBool = AtomicBool::new(false);
/// LINK-13.2: the remote head's mic, from the interrupt to the DSP task's playback (512 samples, 1 KB), and the gate
/// that lets the interrupt fill it only while that plays.
static TX_RING: uac::Ring<{ uac::TX_RING }> = uac::Ring::new();
static TX_GATE: uac::TxGate = uac::TxGate::new();
/// LINK-13.2: the cable's session holds a remote key-up and the transmitter is keyed (the UI task's, each pass:
/// `App::head_audio`).
static HEAD_KEYED: AtomicBool = AtomicBool::new(false);
/// LINK-13.2: the head's mic level into DAC1: the stream's full scale (32767) to a peak of 4000, every sample
/// clamped there. As the transmit test's sweep (`ferrite_core::txtest::SWEEP_AMP`: low enough that the voice set-up's
/// pre-emphasis doesn't drive its limiter at the top tones) and under the AFSK levels that reach 4 kHz deviation in
/// the voice set-up (5500, `ferrite_core::audio::AFSK_AMP`'s notes); a remote key-up is a voice one, so the chip's
/// mic gain and MIC AGC follow it. To confirm on the bench (deviation on the SDR).
const HEAD_GAIN_Q15: i32 = 4000;
const HEAD_PEAK: i16 = 4000;

/// The squelch fade's length in 24 kHz samples (5.3 ms): the stream fades in as a squelch opens and out as it shuts,
/// rather than cutting mid-wave (a click at each).
const FADE: i32 = 128;

/// The tap's own state: the DSP task's only.
struct Tap {
    to16: uac::To16k,
    agc: ferrite_core::rxlevel::Agc,
    /// The chunk held back one step (2 ms), so its gain ramps toward the next chunk's before that one arrives.
    held: [i16; ferrite_core::rxlevel::CHUNK],
    held_len: usize,
    held_gain: u16,
    held_open: bool,
    /// The gain the last ramp ended on (Q8).
    gain: u16,
    /// The squelch fade, 0 (shut) to [`FADE`] (open).
    fade: i32,
}

impl Tap {
    const fn new() -> Self {
        Tap {
            to16: uac::To16k::new(),
            agc: ferrite_core::rxlevel::Agc::new(),
            held: [0; ferrite_core::rxlevel::CHUNK],
            held_len: 0,
            held_gain: 0,
            held_open: false,
            gain: 0,
            fade: 0,
        }
    }

    /// One chunk in; the one held before it out to the ring, its gain ramped from where the last ramp ended to the
    /// lower of its own and this chunk's (each sample at most its own chunk's gain, so nothing passes PEAK_HI, and
    /// no step at a chunk's edge), faded as its squelch says.
    fn chunk(&mut self, c: &[i16], open: bool) {
        let g = self.agc.measure(c, open);
        if self.held_len == 0 {
            self.gain = g;
        } else {
            let (from, to) = (self.gain as i32, self.held_gain.min(g) as i32);
            let n = self.held_len as i32;
            for (i, &v) in self.held[..self.held_len].iter().enumerate() {
                let k = from + (to - from) * (i as i32 + 1) / n;
                self.fade = if self.held_open { (self.fade + 1).min(FADE) } else { (self.fade - 1).max(0) };
                let y = ((v as i32 * k) >> 8).clamp(-32767, 32767) * self.fade / FADE;
                self.to16.push(y as i16, |s| UAC_RING.push(s));
            }
            self.gain = to as u16;
        }
        self.held[..c.len()].copy_from_slice(c);
        (self.held_len, self.held_gain, self.held_open) = (c.len(), g, open);
    }
}

/// Only [`uac_rx`] (the DSP task, one executor) touches it, so no critical section: the level control and the 24 to
/// 16 kHz step over a whole half (192 samples) ran with interrupts off, and held the USB interrupt past a frame often
/// enough that about 2 % of the sound card's packets went out twice (the remote head, Dec 9, 2026: pops).
struct TapCell(core::cell::UnsafeCell<Tap>);
// SAFETY: one user, the DSP task (`uac_rx`); the interrupt only sets the `UAC_FRESH` flag.
unsafe impl Sync for TapCell {}
static TAP: TapCell = TapCell(core::cell::UnsafeCell::new(Tap::new()));

/// The host streams receive audio (the DSP task captures for it).
pub fn uac_in_on() -> bool {
    UAC_IN.load(Relaxed)
}

/// The DSP task's decoder samples of one capture half (24 kHz), to the IN stream: LINK-13.8's gain (its own, held
/// while nothing is heard, ramped with one chunk of look-ahead), faded in and out with the squelch, then 16 kHz into
/// the ring.
pub fn uac_rx(x: &[i16]) {
    if !uac_in_on() {
        return;
    }
    let open = ferrite_core::rxaudio::unpack_source(crate::chan::AUDIO_SRC.load(Relaxed)).1 & ferrite_core::rxaudio::SQ_OPEN != 0;
    // SAFETY: the DSP task alone runs this (see `TapCell`), and it never re-enters.
    let t = unsafe { &mut *TAP.0.get() };
    if UAC_FRESH.swap(false, Relaxed) {
        *t = Tap::new();
    }
    for c in x.chunks(ferrite_core::rxlevel::CHUNK) {
        t.chunk(c, open);
    }
}

/// EP2 IN wants its next packet (the USB interrupt).
fn uac_fill(b: &mut [u8; at32_usbd::desc::AUDIO_PACKET]) -> usize {
    critical_section::with(|cs| uac::fill(&UAC_RING, &mut UAC_PACER.borrow_ref_mut(cs), b))
}

/// EP3 OUT brought a packet (the USB interrupt): counted; queued for DAC1 only while a remote key-up plays it
/// ([`TX_GATE`]), dropped otherwise. Never a key-up: audio arriving keys nothing.
fn uac_sink(b: &[u8]) {
    UAC_OUT.packet(b);
    TX_GATE.packet(&TX_RING, b);
}

/// LINK-13.2: the UI task's look each pass: the cable's session holds a remote key-up and the transmitter is keyed.
/// A change wakes the link task, which tells the DSP task.
pub fn head_keyed(on: bool) {
    if HEAD_KEYED.swap(on, Relaxed) != on {
        WAKE.signal(());
    }
}

/// The UI task's look each pass (its `usb-audio` line after `App::tick`): the head's mic into the transmitter
/// (LINK-13.2, `App::head_audio`) and the link's speaker mute (LINK-82, `App::speaker_off`, `board::link_mute`).
pub fn link_pass(head: bool, speaker_off: bool) {
    head_keyed(head);
    crate::board::link_mute(speaker_off);
}

/// LINK-13.2: the head's mic plays into the transmitter now: a remote key-up keyed ([`head_keyed`]) and the host
/// streaming to the OUT interface. With no stream (alternate 0) a remote key-up uses the radio's own mic, as before
/// the sound card: nothing is played and PC12 stays low.
pub fn head_tx_on() -> bool {
    HEAD_KEYED.load(Relaxed) && UAC_OUT_ON.load(Relaxed)
}

/// The DSP task's playback of the head's mic (LINK-13.2).
pub type HeadPlay = uac::TxPlay;

/// LINK-13.2: the DSP task's playback starts: the ring emptied (nothing sent before the key-up is played), the gate
/// opened, the player fresh (silent until its prebuffer is in).
pub fn head_start() -> HeadPlay {
    TX_GATE.start(&TX_RING);
    uac::TxPlay::new(HEAD_GAIN_Q15, HEAD_PEAK)
}

/// LINK-13.2: the next 48 kHz sample for DAC1 (silence while the ring is short).
#[inline]
pub fn head_next(p: &mut HeadPlay) -> i16 {
    p.next(&TX_RING)
}

/// LINK-13.2: the playback ended: the gate shut, so nothing more is queued.
pub fn head_stop() {
    TX_GATE.stop();
}

/// A stream's alternate setting changed (the USB interrupt). The IN stream starting begins empty and unprimed; the
/// link task tells the DSP task at its next turn.
fn uac_alt(iface: u8, alt: u8) {
    if iface == at32_usbd::desc::AUDIO_IN_IF {
        if alt == 1 {
            UAC_RING.clear();
            critical_section::with(|cs| *UAC_PACER.borrow_ref_mut(cs) = uac::Pacer::new());
            UAC_FRESH.store(true, Relaxed);
        }
        UAC_IN.store(alt == 1, Relaxed);
        WAKE.signal(());
    } else if iface == at32_usbd::desc::AUDIO_OUT_IF {
        UAC_OUT_ON.store(alt == 1, Relaxed); // LINK-13.2: the link task tells the DSP task
        WAKE.signal(());
    }
}

const HOOKS: AudioHooks = AudioHooks { fill: uac_fill, sink: uac_sink, alt: uac_alt };

/// One turn's moves between the pipe and the UI's rings (interrupts off: the USB interrupt shares the pipe).
#[derive(Default)]
struct Turn {
    /// Bytes from the host went into `TERM_IN`.
    got: bool,
    /// Bytes left `TERM_OUT` (sent or dropped): room again for the terminal.
    took: bool,
    /// A host holds the session and output is waiting: turn again soon.
    busy: bool,
    /// 'U' acknowledged; whether its ACK has reached the host.
    boot: Option<bool>,
}

fn turn(u: &mut Usb) -> Turn {
    let mut t = Turn::default();
    u.dev.poll();
    if u.dev.seen.resets != u.resets {
        u.resets = u.dev.seen.resets;
        u.con.reset();
        if !MIRROR_BT.load(Relaxed) {
            MIRROR_ON.store(false, Relaxed); // a new host asks again
        }
    }
    let host = u.dev.configured() && u.con.connected;
    // Host -> UI, as much as TERM_IN has room for (the rest waits in the pipe, then in the endpoint).
    while TERM_IN.room() > 0 {
        let Some(c) = u.con.read() else { break };
        TERM_IN.put(c);
        t.got = true;
    }
    // UI -> host while a host has the session; dropped otherwise.
    if host {
        while u.con.room() > 0 {
            let Some(c) = TERM_OUT.get() else { break };
            u.con.write(&[c]);
            t.took = true;
        }
    } else {
        while TERM_OUT.get().is_some() {
            t.took = true;
        }
    }
    u.dev.pump(&mut u.con);
    t.got |= cdc_pump(u);
    screen_pump(u);
    t.busy = host && TERM_OUT.count() > 0 || MIRROR_ON.load(Relaxed) && !MIRROR_BT.load(Relaxed) && MIRROR.count() > 0;
    if u.con.boot_asked() {
        t.boot = Some(u.con.pending() == 0 && u.dev.can_send());
    }
    t
}

#[embassy_executor::task]
pub async fn task() {
    // LINK-79: the enlarged packet memory before the block's clock; every way out puts it back (`at32::leave`)
    at32::big_buffer();
    at32::clock_hick48_acc();
    at32::disconnect_pulse(|| crate::hal::time::delay_ms_busy(PULSE_MS));
    let mut dev = Usbd::new_full(at32::At32Ex, crate::hal::sys::uid(), HOOKS);
    dev.power_on();
    critical_section::with(|cs| USB.borrow_ref_mut(cs).put(Usb { dev, con: Con::new(), resets: 0, screen_seq: 0 }));
    crate::hal::irq::enable(at32::IRQ_USB_LP, PRIO_USB);
    let mut boot_at: Option<Instant> = None;
    // LINK-78: whether the DSP task was last told of the IN stream on or off (`Audio(0)` makes it look at
    // `board::rx_tap_on` again; on the RM-08 nothing else sends it but 0: `model::LINK_AUDIO`)
    let mut told_in = false;
    let mut told_head = false;
    // LINK-80: the mirror's reports sent as last seen, and since when bytes have waited with none sent
    let mut mirror_at = (0u32, Instant::now());
    loop {
        let sent = MIRROR_SENT.load(Relaxed);
        if MIRROR.count() == 0 || sent != mirror_at.0 || !MIRROR_ON.load(Relaxed) || MIRROR_BT.load(Relaxed) {
            mirror_at = (sent, Instant::now());
        } else if mirror_at.1.elapsed() >= Duration::from_millis(MIRROR_STALL_MS) {
            MIRROR_ON.store(false, Relaxed); // the host stopped reading
        }
        let on = uac_in_on();
        if on != told_in && crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Audio(0)).is_ok() {
            told_in = on;
        }
        // LINK-13.2: the head's mic to play: the DSP task looks at `head_tx_on` at its next command (it stops by
        // itself, looking each half while it plays)
        let head = head_tx_on();
        if head != told_head && crate::chan::DSP.try_send(ferrite_core::msg::DspCmd::Audio(0)).is_ok() {
            told_head = head;
        }
        let t = critical_section::with(|cs| USB.borrow_ref_mut(cs).as_mut().map(turn)).unwrap_or_default();
        if t.got || t.took {
            TERM_WAKE.signal(()); // bytes for the UI, or room again for the terminal's rows
        }
        // No rate on USB: `BAUD`'s agreement is taken and nothing changes (the host's side doesn't either).
        let _ = LINK_BAUD.try_take();
        if let Some(gone) = t.boot {
            let at = *boot_at.get_or_insert_with(Instant::now);
            if gone || at.elapsed() >= ACK_WAIT {
                to_bootloader();
            }
        }
        let wait = if t.busy || t.boot.is_some() { 1 } else { 10 };
        select(WAKE.wait(), Timer::after_millis(wait)).await;
    }
}

/// Off the bus now, from any context (registers only): its interrupt off, then `at32::disconnect` (`at32::leave`:
/// the sound card's streams off, the block off the bus, USBBUFS back to stock's 0). The power-off
/// (`board::PowerHold`); the fault path calls `at32::disconnect` itself (interrupts are off).
pub fn usb_off() {
    crate::hal::irq::disable(at32::IRQ_USB_LP);
    MIRROR_ON.store(false, Relaxed);
    at32::disconnect();
}

// ---- A restart that keeps the power on ----

/// The RM-08's restart (LINK-62's after a stamp, Console's REBOOT): Ferrite's own start again with no system reset.
/// A reset clears the GPIO ports, and with them the power hold (PC15): the RM-08 switches itself off and waits for its
/// power key. Here the ports keep their state (the hold stays up; the start drives it high again, never low first),
/// everything else is stopped as [`boot`]'s jump stops it (the USB block off the bus first, so the host sees the radio
/// go and come back), and the start runs from this image's own vector table. The independent watchdog, when the build
/// runs it (SAFE-8), keeps counting: the start feeds it as after a power-on.
pub fn restart() -> ! {
    const CRM: u32 = 0x4002_1000;
    const APB2RST: u32 = CRM + 0x0C;
    const APB1RST: u32 = CRM + 0x10;
    const AHBEN: u32 = CRM + 0x14;
    const KEEP_APB2: u32 = 0x7D; // IOMUX (bit 0) and GPIOA-E (bits 2-6)
    cortex_m::interrupt::disable();
    usb_off();
    crate::hal::time::delay_us(20_000); // the host sees the device go
    crate::hal::sys::quiesce();
    // SAFETY: CRM registers on this MCU; interrupts are off and nothing else runs.
    unsafe {
        let w = |a: u32, v: u32| core::ptr::write_volatile(a as *mut u32, v);
        let r = |a: u32| core::ptr::read_volatile(a as *const u32);
        w(AHBEN, r(AHBEN) & !0b11); // DMA1, DMA2 off
        w(APB1RST, 0xFFFF_FFFF);
        w(APB1RST, 0);
        w(APB2RST, !KEEP_APB2);
        w(APB2RST, 0);
    }
    restart_jump()
}

/// The jump to this image's start: VTOR at its table (0x08004000), CONTROL cleared, MSP and the reset vector from it.
#[inline(never)]
fn restart_jump() -> ! {
    // SAFETY: the jump never returns; the vector table at 0x08004000 is this image's (MSP, reset vector).
    unsafe {
        core::arch::asm!(
            "cpsid i",
            "ldr r2, =0x08004000",
            "ldr r3, =0xE000ED08",
            "str r2, [r3]",
            "dsb",
            "isb",
            "ldr r0, [r2, #4]",
            "movs r1, #0",
            "msr CONTROL, r1",
            "ldr r1, [r2, #0]",
            "msr MSP, r1",
            "cpsie i", // as a power-on leaves it (every NVIC line and SysTick are off)
            "blx r0",
            "2:",
            "b 2b",
            options(noreturn)
        )
    }
}

// ---- The stock bootloader ('U') ----

/// The flag that survives the reset and the jump itself, shared with the reader image's RM-08 build.
#[path = "rm08_boot.rs"]
mod boot;
pub use boot::bootloader_if_asked;

/// 'U' acknowledged: the radio quiet, off the bus, then a reset into [`bootloader_if_asked`]
/// (`boot::reset_into_bootloader`).
///
/// Why through a reset rather than jumping from here as stock does: Ferrite runs the independent watchdog
/// (SAFE-8), which nothing but a reset stops, and stock's app never starts it, so the bootloader has no reason to feed
/// it: jumped into with it running, the bootloader would be reset part way through an update. A reset also stops every
/// peripheral, DMA channel and interrupt this image started, which the bootloader knows nothing of. The start after it
/// sets the clock as stock's app has it when it jumps (the PLL at 120 MHz from the crystal) and jumps with stock's
/// sequence; everything else is as at power-on, which the bootloader handles at every start.
fn to_bootloader() -> ! {
    cortex_m::interrupt::disable();
    crate::board::safe_state();
    crate::hal::irq::disable(at32::IRQ_USB_LP);
    // LINK-79: the streams off, off the bus, USBBUFS back to stock's 0, then (only then) the bootloader
    at32::leave_then(&mut at32::Hw, |_| {
        crate::hal::time::delay_ms_busy(LEAVE_MS);
        // With the watchdog off (development, `board::WATCHDOG`), straight in with no reset: a reset switches the
        // RM-08 off. With it on, only a reset stops it, and the radio then needs the knob (or the keys) to come back.
        if crate::board::WATCHDOG {
            boot::reset_into_bootloader()
        } else {
            boot::jump_into_bootloader()
        }
    })
}
