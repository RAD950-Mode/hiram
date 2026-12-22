//! DSP: audio from ADC1 (PA2, the BK4829s' EARO) through the 4:1 step into the one decoder slot, and AFSK out
//! of DAC1 (APRS-1, APRS-14; roadmap 2f, 5b, 5c). Runs on its own interrupt executor, above the Radio task's (decision 357).
//!
//! - **Receive:** while a decoder runs, the capture runs ([`hal::audio`]); each 8 ms half goes through
//!   [`Decim`] to the slot. An AFSK frame with a good CRC goes to the UI task's APRS task through [`APRS_RX`], a
//!   page to the UI task through [`PAGES`].
//! - **One slot, two wanting it (DEC-18):** the APRS task asks for AFSK, the UI task for the pager decoder; APRS
//!   comes first (APRS mode gives it slot C), the pagers get the slot whenever APRS doesn't want it. Background
//!   jobs on watched slots (roadmap 6f) will share it more finely.
//! - **Transmit:** the UI task keys slot C, then hands a frame to [`AFSK_TX`]; it is played from TX delay's
//!   flags to the end (the flags cover the key-up), PC12 high meanwhile, and [`AFSK_DONE`] says it's out so the
//!   UI task unkeys. Receiving pauses while it plays.
//! - **Transmit test (TERM-33, TERM-34, the tx-bench build; TERM-38):** the Radio task, after a PTT key-up with `txtest` armed,
//!   signals [`TXTEST`] with the generator to play (a test signal at the arming's level, made a sample at a time:
//!   [`ferrite_core::txtest::Gen`]); a new generator while one plays takes over at the next half (the suite's
//!   steps, DAC1 running throughout); None at the release stops it. Receiving pauses while it plays, as for AFSK.

use crate::chan::DSP;
use crate::hal::{adc, audio, clock};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use embassy_futures::select::{select4, Either4};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as M;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use ferrite_app::aprs_live::FRAME_MAX;
use ferrite_core::audio::{afsk_tx_at, burst_bits, to_dac, uafsk, Decim, TxBits, BLOCK_DAC, BLOCK_IN, BLOCK_OUT, BURST_MAX};
use ferrite_core::decoders::{Claim, Decoder, Found};
use ferrite_core::msg::{DecoderKind, DspCmd};

/// An AX.25 frame without its FCS, as the demodulator gives it and the modulator takes it.
#[derive(Clone, Copy)]
pub struct Frame {
    pub len: u16,
    /// Transmit: the flags ahead of it, in 10 ms (KISS's TX delay; 30 = 300 ms, KISS-2's default).
    pub txdelay_10ms: u8,
    /// Transmit: FX.25 check bytes (16, 32, 64), or 0 for plain AX.25 (APRS-45).
    pub fx25: u8,
    /// Transmit: the AFSK level (APRS-49: 0 Low, 1 Mid, 2 High).
    pub level: u8,
    pub b: [u8; FRAME_MAX],
}

impl Frame {
    pub fn bytes(&self) -> &[u8] {
        &self.b[..self.len as usize]
    }
}

/// KISS-14 (decision 516): what one key-up sends: one frame (ours, or a KISS client's), or a KISS client's frames
/// back to back, each after its 2-byte length (`ferrite_core::audio::burst_push`), [`BURST_MAX`] bytes at most.
#[derive(Clone, Copy)]
pub struct Burst {
    pub len: u16,
    /// The flags ahead of it, in 10 ms (the TX delay: KISS's, or 0 5 9 3's).
    pub txdelay_10ms: u8,
    /// FX.25 check bytes (16, 32, 64) for a frame alone, or 0 for plain AX.25 (APRS-45).
    pub fx25: u8,
    /// The AFSK level (APRS-49: 0 Low, 1 Mid, 2 High).
    pub level: u8,
    pub b: [u8; BURST_MAX],
}

/// What the decoder heard, for the APRS task: a frame, or an FX.25 block for it to correct (APRS-44: 0.27 to 1.03
/// M instructions, 3 to 13 ms at 120 MHz, too long for this task's 8 ms halves).
pub enum Heard {
    Frame(Frame),
    Fx25(uafsk::Fx25Block),
    /// APRS-56: a packet heard but not decoded (bad FCS on every slicer) and the audio's peak (0-32767) then, for
    /// the decode log.
    Miss(uafsk::Miss, u16),
}

/// Frames heard, to the UI task's APRS task: two deep (a second waits while the first is read; 672 B).
pub static APRS_RX: Channel<M, Heard, 2> = Channel::new();
/// A frame to send on the transmission the UI task just keyed, and its "sent" (true) or "not sent" (false).
pub static AFSK_TX: Signal<M, Burst> = Signal::new();
pub static AFSK_DONE: Signal<M, bool> = Signal::new();
/// TERM-33, TERM-34: the transmit test's generator to play now (Some, from the key-up; another Some takes over
/// seamlessly) or to stop (None, at the release), and the equaliser its samples go through (TERM-33.16).
#[cfg(all(feature = "tx", feature = "bench"))]
pub static TXTEST: Signal<M, Option<(ferrite_core::txtest::Gen, ferrite_core::txeq::Eq)>> = Signal::new();
/// One capture half, ms (the blocks [`audio::ADC_HALF`] marks: 8 ms, decision 358).
const HALF_MS: u32 = BLOCK_IN as u32 * 1_000 / ferrite_core::audio::ADC_HZ;
/// Multi-radio phased-array narrowband complex I/Q packets (74 B each, 2 deep = 152 B).
pub static PHASED_IQ: Channel<M, [u8; ferrite_core::phased::PACKET_BYTES], 6> = Channel::new();
/// Live peak I/Q amplitude (0..=127) for the Phased Node screen's I/Q level bar.
pub static PHASED_RMS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// DEC-25: repeater MCW ID characters (stubbed on Hiram ARM builds; RTCW uses `RTCW_RX_CHAR`).
pub static CW_RX: Channel<M, u8, 16> = Channel::new();
/// Inline per-packet node telemetry bitfield stamped onto every outgoing `PHASED_IQ` packet.
pub static PHASED_META: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(0);
/// Count of dropped `PHASED_IQ` packets when the channel was full.
pub static PHASED_DROPS: AtomicU32 = AtomicU32::new(0);
/// LINK-13.4: blocks made; dropped (the queue below full: the cable's ring had no room for 128 ms); and the times
/// a block waited (the ring full, or a thread-mode writer mid-frame). The readback's `audio` line.
pub static AUDIO_MADE: AtomicU32 = AtomicU32::new(0);
pub static AUDIO_DROPS: AtomicU32 = AtomicU32::new(0);
pub static AUDIO_WAITS: AtomicU32 = AtomicU32::new(0);
/// TERM-32.1 (decision 294): raw PA2 counts at a rail since power-on, the loudest sample of the last second (after
/// the DC is taken off, full scale 32767), and the stream's gain (Q8, LINK-13.8). The readback's `audio` line.
pub static AUDIO_CLIPS: AtomicU32 = AtomicU32::new(0);
pub static AUDIO_PEAK: AtomicU32 = AtomicU32::new(0);
pub static AUDIO_GAIN: AtomicU32 = AtomicU32::new(ferrite_core::rxlevel::UNITY as u32);
/// PWR-26.4: how often (in capture halves: 10 s) a capture running at 24 MHz asks again for the build's speed.
const RECHECK_HALVES: u32 = 10_000 / HALF_MS;
/// The peak's window, in capture halves: one second.
const PEAK_HALVES: u32 = 1_000 / HALF_MS;
/// The miss log's level buckets (`lvl`), in capture halves: 64 ms each.
const LVL_HALVES: u32 = 64 / HALF_MS;
/// Decision 290: blocks waiting for room in `TERM_OUT`, at most this many (64 ms of 16 ms blocks),
/// each with what it was heard from.
const AUDIO_QUEUE: usize = 4;
/// A keep-alive this many blocks apart while nothing is heard (about 1 s, LINK-13.4).
const KEEPALIVE_BLOCKS: u8 = (ferrite_core::rxaudio::RATE_HZ as usize / ferrite_core::rxaudio::BLOCK) as u8;

/// Decision 290: the DSP task's own sender of receive audio. Blocks are framed and put straight into the cable's
/// output ring (its transmit interrupt sends them), never waiting for the UI task, whose redraws took longer than
/// the old six-block hand-off held. A block waits here only while the ring is full or a thread-mode writer is
/// mid-frame ([`crate::chan::TERM_OUT_LOCK`]).
/// Zero bytes are its starting state (an empty queue, sequence 0): [`Stream::set_listen`] makes it by zeroing it
/// where it lives (SAFE-8.3), so every field stays an integer.
struct AudioOut {
    q: [(ferrite_core::rxaudio::Block, u16); AUDIO_QUEUE],
    head: u8,
    n: u8,
    seq: u16,
    quiet: u8,
}

impl AudioOut {
    /// One whole frame into `TERM_OUT`, or nothing (`false`).
    fn put(&mut self, src: u16, blk: Option<&ferrite_core::rxaudio::Block>) -> bool {
        let (slot, flags) = ferrite_core::rxaudio::unpack_source(src);
        let mut w = [0u8; ferrite_core::link::MAX_WIRE];
        let Some(k) = ferrite_core::rxaudio::frame(self.seq, slot, flags, blk, &mut w) else { return false };
        if !to_cable(&w[..k]) {
            return false;
        }
        self.seq = self.seq.wrapping_add(1);
        true
    }

    /// A block made: queued if something is heard (the oldest dropped when full), a keep-alive about once a second
    /// otherwise; then as many queued as fit go out.
    fn block(&mut self, b: &ferrite_core::rxaudio::Block) {
        let src = crate::chan::AUDIO_SRC.load(Relaxed);
        if ferrite_core::rxaudio::unpack_source(src).1 & ferrite_core::rxaudio::SQ_OPEN != 0 {
            if self.n as usize == AUDIO_QUEUE {
                AUDIO_DROPS.fetch_add(1, Relaxed); // the oldest goes: the PC hears a gap
                self.head = (self.head + 1) % AUDIO_QUEUE as u8;
                self.n -= 1;
            }
            self.q[(self.head + self.n) as usize % AUDIO_QUEUE] = (*b, src);
            self.n += 1;
            self.quiet = 0;
        } else {
            self.quiet = self.quiet.saturating_add(1);
            if self.quiet >= KEEPALIVE_BLOCKS && self.n == 0 && self.put(src, None) {
                self.quiet = 0;
            }
        }
        self.drain(true);
    }

    /// As many queued as fit go out. `fresh`: a block was just made (a block still left then counts as waiting);
    /// else the capture half's retry (decision 331), which keeps the ring topped up between blocks.
    fn drain(&mut self, fresh: bool) {
        while self.n > 0 {
            let (b, src) = self.q[self.head as usize];
            if !self.put(src, Some(&b)) {
                if fresh {
                    AUDIO_WAITS.fetch_add(1, Relaxed);
                }
                return;
            }
            self.head = (self.head + 1) % AUDIO_QUEUE as u8;
            self.n -= 1;
        }
    }
}
/// A whole link frame into the cable's send ring (decision 290), or nothing (`false`): not while the bring-up log has
/// the cable, a thread-mode writer is mid-frame, or the ring lacks room. Decision 331: room for the frame and one
/// more of the session's ([`ferrite_core::link::MAX_WIRE`]) stays free, so a session that found room for its answer
/// before working it out still finds it after, whatever audio went in meanwhile.
fn to_cable(w: &[u8]) -> bool {
    use crate::chan::{TERM_OUT, TERM_OUT_LOCK};
    if crate::bringup::ON.load(Relaxed)
        || TERM_OUT_LOCK.load(core::sync::atomic::Ordering::SeqCst)
        || (TERM_OUT.room() as usize) < w.len() + ferrite_core::link::MAX_WIRE
    {
        return false;
    }
    for &b in w {
        TERM_OUT.put(b);
    }
    crate::hal::uart::tx_ring(crate::report::UART_CPS, &TERM_OUT);
    true
}

/// LINK-13.9 (decision 307): blocks of the 12-bit linear PCM stream waiting for room in `TERM_OUT`, at most this many
/// (38 ms at 12 kHz, 28 ms at 16 kHz; the ring itself holds four more).
const RAW_QUEUE: usize = 3;

/// LINK-13.9: 12-bit linear PCM receive audio (72 dB dynamic range), framed and sent by this task as the listening
/// stream is: every block, whatever the squelch; the oldest dropped when the queue is full (the PC sees the gap in
/// the sample index).
struct RawOut {
    pack: ferrite_core::rawaudio::Packer,
    q: [(ferrite_core::rawaudio::Block, u16); RAW_QUEUE],
    head: u8,
    n: u8,
    seq: u16,
}

impl RawOut {
    fn new(mode: u8) -> Self {
        let p = ferrite_core::rawaudio::Packer::new(mode);
        let blank = ferrite_core::rawaudio::Block { first: 0, clipped: false, bytes: [0; ferrite_core::rawaudio::BLOCK_BYTES] };
        RawOut { pack: p, q: [(blank, 0); RAW_QUEUE], head: 0, n: 0, seq: 0 }
    }

    /// A chunk of decoder samples in; the blocks made queued, and as many as fit sent. In a frame of its own
    /// (ferrite#471): inlined, its wire buffer sat in the task's poll frame on every block.
    #[inline(never)]
    fn chunk(&mut self, x: &[i16]) {
        let (q, head, n) = (&mut self.q, &mut self.head, &mut self.n);
        for &s in x {
            self.pack.push(s, |b| {
                AUDIO_MADE.fetch_add(1, Relaxed);
                if *n as usize == RAW_QUEUE {
                    AUDIO_DROPS.fetch_add(1, Relaxed);
                    *head = (*head + 1) % RAW_QUEUE as u8;
                    *n -= 1;
                }
                q[(*head + *n) as usize % RAW_QUEUE] = (*b, crate::chan::AUDIO_SRC.load(Relaxed));
                *n += 1;
            });
        }
        while self.n > 0 {
            let (b, src) = &self.q[self.head as usize];
            let (slot, flags) = ferrite_core::rxaudio::unpack_source(*src);
            let mut w = [0u8; ferrite_core::link::MAX_WIRE];
            let Some(k) = ferrite_core::rawaudio::frame(self.seq, slot, flags, b, &mut w) else { return };
            if !to_cable(&w[..k]) {
                AUDIO_WAITS.fetch_add(1, Relaxed);
                return;
            }
            self.seq = self.seq.wrapping_add(1);
            self.head = (self.head + 1) % RAW_QUEUE as u8;
            self.n -= 1;
        }
    }
}

/// LINK-13.4, LINK-13.9: the stream to the PC. One place in the task's future for any: the raw stream's coder and
/// queue sit where the listening stream's do. Boxing a variant isn't an option here: the room is the task's static
/// future, held whichever runs.
#[allow(clippy::large_enum_variant)]
/// `repr(u8)` (SAFE-8.3, as `ferrite_core::decoders::Decoder`): each variant is laid out as a `repr(C)` struct of the
/// tag and its fields, so [`Stream::set_listen`] can write the listener where it lives.
#[repr(u8)]
enum Stream {
    Off = 0,
    #[allow(dead_code)] // never built by value: `set_listen` writes it in place
    Listen { pack: ferrite_core::rxaudio::Packer, sender: AudioOut, agc: ferrite_core::rxlevel::Agc } = 1,
    Raw(RawOut) = 2,
}

/// [`Stream::Listen`] as the language lays it out under `repr(u8)`: the tag, then its fields in order.
#[repr(C)]
struct ListenSlot {
    tag: u8,
    pack: ferrite_core::rxaudio::Packer,
    sender: core::mem::MaybeUninit<AudioOut>,
    agc: ferrite_core::rxlevel::Agc,
}

impl Stream {
    /// Changed in place, in a frame of its own (ferrite#73, as `Decoder::set`): built by value in the task's poll,
    /// the stream's queue (about 1.6 KB) sat in that frame on every block of audio.
    /// SAFE-8.3: and each kind in its own frame, as large as that stream alone (one frame for both held the
    /// listener's and the bench's raw stream together, 3.6 KB in tx-bench, Dec 21, 2026).
    #[inline(never)]
    fn set(&mut self, mode: u8) {
        *self = Stream::Off;
        match mode {
            0 => {}
            m if ferrite_core::rawaudio::rate(m).is_some() => self.set_raw(m),
            _ => self.set_listen(),
        }
    }

    /// SAFE-8.3: the listener written in place, its queue (1.6 KB) zeroed where it lives: built by value, it was put
    /// together on the stack and copied over (3.1 KB of frame on the DSP task's deepest path, Dec 21, 2026).
    #[inline(never)]
    fn set_listen(&mut self) {
        use core::ptr::addr_of_mut;
        *self = Stream::Off; // Off is the tag alone: nothing to drop until the tag below
        let p = (self as *mut Stream).cast::<ListenSlot>();
        // SAFETY: under `repr(u8)` the variant `Listen { pack, sender, agc } = 1` is laid out as `ListenSlot` (the
        // Reference, "Primitive representation of enums with fields"), `MaybeUninit<AudioOut>` as `AudioOut`; every
        // field is written before the tag makes the slot that variant; `AudioOut` is integers alone, so zero bytes
        // are a valid one, its starting state.
        unsafe {
            addr_of_mut!((*p).pack).write(ferrite_core::rxaudio::Packer::new());
            addr_of_mut!((*p).sender).cast::<u8>().write_bytes(0, core::mem::size_of::<AudioOut>());
            addr_of_mut!((*p).agc).write(ferrite_core::rxlevel::Agc::new());
            addr_of_mut!((*p).tag).write(1);
        }
    }

    #[inline(never)]
    fn set_raw(&mut self, m: u8) {
        *self = Stream::Raw(RawOut::new(m));
    }
}

/// Single-threaded RX audio DSP (Auto-Notch + CW APF) owned exclusively by `dsp::task`.
/// Stored static so it never inflates `Stream::Listen` or `Stream::new`'s interrupt stack frame.
static mut RX_DSP: ferrite_core::rxaudio::RxDsp = ferrite_core::rxaudio::RxDsp::new();

/// TERM-44 (decision 315): the receive level meter's last report, for the Radio task's answer.
#[cfg(feature = "bench")]
static METER: embassy_sync::blocking_mutex::Mutex<M, core::cell::Cell<ferrite_core::rxmeter::Report>> =
    embassy_sync::blocking_mutex::Mutex::new(core::cell::Cell::new(ferrite_core::rxmeter::Report::OFF));

/// TERM-44: `meter on` zeroes the report, `meter off` keeps its bins.
#[cfg(feature = "bench")]
pub fn meter_reset(on: bool) {
    METER.lock(|m| {
        let r = m.get();
        m.set(if on { ferrite_core::rxmeter::FRESH.report } else { ferrite_core::rxmeter::Report { on: false, ..r } });
    });
}

/// TERM-44: a capture half through the meter, in a frame of its own (ferrite#471: inlined, the meter's report
/// copies sat in the DSP task's poll frame on every block).
#[cfg(feature = "bench")]
#[inline(never)]
fn meter_half(m: &mut ferrite_core::rxmeter::Meter, base: usize) {
    for s in &audio::ADC_BUF[base..base + BLOCK_IN] {
        if m.push(s.load(Relaxed)) {
            let r = m.report;
            METER.lock(|c| c.set(r));
        }
    }
}

/// TERM-44: the meter's last report.
#[cfg(feature = "bench")]
pub fn meter_report() -> ferrite_core::rxmeter::Report {
    METER.lock(|m| m.get())
}

/// Decision 316: the decimator for the listening mode: the data path (flat to 8 kHz) under the bench's raw stream
/// (LINK-13.9), the decoders' own otherwise. The decoders take the same samples.
fn decim(listen: u8) -> Decim {
    #[cfg(feature = "bench")]
    if ferrite_core::rawaudio::rate(listen).is_some() {
        return Decim::wide();
    }
    let _ = listen;
    Decim::new()
}

/// Frames decoded and dropped (the UI hadn't taken the last two). APRS-56: with the frames that failed their FCS
/// (an AX.25 address field: packets missed; none: noise between chance flags) and the FX.25 blocks the APRS task
/// couldn't correct, counted since power-on for the readback's `decode` line.
pub static FRAMES: AtomicU32 = AtomicU32::new(0);
pub static DROPPED: AtomicU32 = AtomicU32::new(0);
pub static MISSED: AtomicU32 = AtomicU32::new(0);
pub static NOISE: AtomicU32 = AtomicU32::new(0);
pub static FX25_FAILED: AtomicU32 = AtomicU32::new(0);
/// PWR-26.9.1: the last and the longest time from the APRS slot's squelch opening to the capture running, ms.
pub static CAPTURE_MS: AtomicU32 = AtomicU32::new(0);
pub static CAPTURE_MAX_MS: AtomicU32 = AtomicU32::new(0);
/// APRS-56.4: the receive path's later stages, counted since power-on: the AFSK capture starting on the APRS
/// squelch, and the demodulator hearing 1200-baud data (each start of its carrier detect). With the squelch's
/// opens (SQL-19.4), a packet lost shows where: no open, no capture, nothing heard, or heard but not framed.
pub static CAPTURES: AtomicU32 = AtomicU32::new(0);
/// APRS-56.7 (ferrite#566): captures found dead (running, but no half for [`CAPTURE_DEAD_MS`]) and started again.
/// A shared register written back stale (ADC1's CTRL2, the APB clock enables) left the capture running with no
/// samples, and APRS deaf until a restart; `hal::modify_shared` closes that, and this catches whatever else does it.
pub static CAPTURE_RESTARTS: AtomicU32 = AtomicU32::new(0);
/// A capture announces a half every 8 ms; none for this long and it's dead.
pub const CAPTURE_DEAD_MS: u64 = 100;
pub static HEARD: AtomicU32 = AtomicU32::new(0);
/// APRS-56.4: the longest a capture half waited for the DSP task after its interrupt, and the longest the task
/// spent on one, us since power-on: a half is 8 ms, so their sum over that loses audio (`late`).
#[cfg(feature = "bench")]
pub static WAKE_MAX_US: AtomicU32 = AtomicU32::new(0);
/// APRS-56.4, the last capture's timeline: the APRS squelch's lag (its first open reading to the slot opening, ms:
/// the Radio task's), the Radio task's tick period then (10 or 50 ms: a reading can be that late), and the time
/// from the capture starting to the demodulator first hearing data (ms; 0 when it already heard data in the
/// first half: the capture began inside the preamble or later).
pub static SQ_LAG_MS: AtomicU32 = AtomicU32::new(0);
pub static TICK_PERIOD_MS: AtomicU32 = AtomicU32::new(0);
pub static FIRST_DATA_MS: AtomicU32 = AtomicU32::new(0);

/// Run the PC listening stream (AGC + RX DSP + packer) in its own stack frame, processing `CHUNK`-sized slices
/// so `process_half` never holds a duplicate `BLOCK_OUT` copy alongside `feed()`'s decoder stack.
#[inline(never)]
fn stream_listen(
    samples: &[i16],
    pack: &mut ferrite_core::rxaudio::Packer,
    sender: &mut AudioOut,
    agc: &mut ferrite_core::rxlevel::Agc,
    rx_dsp_mode: u8,
    cw_pitch: u16,
) {
    // LINK-13.8: scaled for the PC only, held while nothing is heard
    let open = ferrite_core::rxaudio::unpack_source(crate::chan::AUDIO_SRC.load(Relaxed)).1 & ferrite_core::rxaudio::SQ_OPEN != 0;
    // SAFETY: accessed solely from the single-threaded `dsp::task` executor.
    let dsp = unsafe { &mut *core::ptr::addr_of_mut!(RX_DSP) };
    let mut made = false;
    let mut buf = [0i16; ferrite_core::rxlevel::CHUNK];
    // the AGC's steps are per 2 ms chunk (its release rate), whatever the half
    for src in samples.chunks(ferrite_core::rxlevel::CHUNK) {
        let len = src.len();
        buf[..len].copy_from_slice(src);
        agc.chunk(&mut buf[..len], open);
        for &x in &buf[..len] {
            pack.push_dsp(x, dsp, rx_dsp_mode, cw_pitch, |b| {
                AUDIO_MADE.fetch_add(1, Relaxed);
                sender.block(b);
                made = true;
            });
        }
    }
    AUDIO_GAIN.store(agc.gain() as u32, Relaxed);
    crate::chan::RX_NOTCH_HZ.store(dsp.notch_hz(), Relaxed);
    if !made {
        sender.drain(false); // decision 331: blocks left waiting go as soon as there's room
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn process_half(
    half: u8,
    halves: u32,
    #[cfg(feature = "bench")] running: DecoderKind,
    dec: &mut Decim,
    #[cfg(feature = "bench")] meter: &mut Option<ferrite_core::rxmeter::Meter>,
    peak: &mut i32,
    lvl: &mut (u16, u16),
    stream: &mut Stream,
    slot: &mut Decoder,
    heard: &mut bool,
    since_cap: &mut Option<u32>,
    #[cfg(feature = "bench")] t0: u32,
    #[cfg(feature = "bench")] mhz: u32,
) {
    let base = half as usize * BLOCK_IN;
    let mut out = [0i16; BLOCK_OUT];
    let mut n = 0;
    let mut clips = 0;
    for s in &audio::ADC_BUF[base..base + BLOCK_IN] {
        let s = s.load(Relaxed);
        clips += ferrite_core::rxlevel::at_rail(s) as u32; // TERM-32.1
        dec.push(s, |x| {
            if n < BLOCK_OUT {
                out[n] = x;
                n += 1;
            }
        });
    }
    #[cfg(feature = "bench")]
    if let Some(m) = meter {
        for s in &audio::ADC_BUF[base..base + BLOCK_IN] {
            if m.push(s.load(Relaxed)) {
                let r = m.report;
                METER.lock(|c| c.set(r));
            }
        }
    }
    if clips != 0 {
        AUDIO_CLIPS.fetch_add(clips, Relaxed);
    }
    *peak = out[..n].iter().fold(*peak, |p, &x| p.max((x as i32).abs()));
    lvl.0 = out[..n].iter().fold(lvl.0, |p, &x| p.max(x.unsigned_abs()));
    if halves.is_multiple_of(LVL_HALVES) {
        *lvl = (0, lvl.0);
    }
    if halves.is_multiple_of(PEAK_HALVES) {
        AUDIO_PEAK.store(*peak as u32, Relaxed);
        *peak = 0;
    }
    let cw_pitch = crate::chan::CW_PITCH_HZ.load(Relaxed);
    let rx_dsp_mode = crate::chan::RX_DSP_MODE.load(Relaxed);
    match stream {
        Stream::Off => {
            crate::chan::RX_NOTCH_HZ.store(0, Relaxed);
        }
        Stream::Listen { pack, sender, agc } => {
            stream_listen(&out[..n], pack, sender, agc, rx_dsp_mode, cw_pitch);
        }
        // LINK-13.9: 12-bit linear PCM (72 dB dynamic range, no µ-law companding or MCU AGC)
        Stream::Raw(r) => r.chunk(&out[..n]),
    }
    #[cfg(feature = "bench")]
    let late_in0 = crate::hal::audio::ADC_LATE.load(Relaxed);
    slot.set_cw_pitch(cw_pitch);
    // Bypass 52-channel FFT CW Skimmer while transmitting CW (SI4732 is muted; frees ~65% CPU for crisp 1 ms keying).
    if !crate::chan::RTCW_TX_HOLD.load(Relaxed) {
        feed(slot, &out[..n], lvl.0.max(lvl.1), heard, since_cap);
        crate::chan::CW_TUNE_ERR_HZ.store(slot.cw_tune_err_hz(), Relaxed);
    }
    if slot.claim() == Claim::Phased {
        let t0_us = embassy_time::Instant::now().as_micros() as u32;
        let meta = PHASED_META.load(Relaxed);
        slot.push_phased_wire(&out[..n], t0_us, meta, |wire, pk| {
            PHASED_RMS.store(pk, Relaxed);
            if PHASED_IQ.try_send(*wire).is_ok() {
                crate::chan::TERM_WAKE.signal(());
            } else {
                DROPPED.fetch_add(1, Relaxed);
                PHASED_DROPS.fetch_add(1, Relaxed);
            }
        });
    }
    if let Some(wf_col) = slot.rad950_take_wf() {
        crate::chan::RAD950_WF.signal(wf_col);
    }
    let live_dhz = slot.tone_cal_live_dhz();
    if live_dhz != 0 {
        crate::chan::TONE_CAL_LIVE_DHZ.store(live_dhz, Relaxed);
    }
    #[cfg(feature = "bench")]
    {
        let work_us = crate::hal::time::cycles().wrapping_sub(t0) / mhz;
        WORK_MAX_US.fetch_max(work_us, Relaxed);
        if running == DecoderKind::Rad950_60 {
            RAD950_SYM_BLOCKS.fetch_add(1, Relaxed);
            if mhz <= 24 {
                RAD950_WORK_MAX_US_24M.fetch_max(work_us, Relaxed);
            } else {
                RAD950_WORK_MAX_US_HI.fetch_max(work_us, Relaxed);
            }
            let late_in1 = crate::hal::audio::ADC_LATE.load(Relaxed);
            RAD950_INGEST_OVERRUNS.fetch_add(late_in1.wrapping_sub(late_in0), Relaxed);
        }
    }
}

/// Decoder samples through the slot's decoder: what it finds to the APRS task, the pager's to the UI task, and the
/// demodulator's carrier detect counted (APRS-56.4). `level`: the miss log's peak; `since_cap`: decoder samples since
/// the capture began, until data is first heard. Out of line: the live path, the backlog and the drain share it.
#[inline(never)]
fn feed(slot: &mut Decoder, x: &[i16], level: u16, heard: &mut bool, since_cap: &mut Option<u32>) {
    slot.push(x, |f| match f {
        Found::Frame(b) => frame_found(b),
        Found::Fx25(b) => fx25_found(b),
        Found::Miss(m) => miss_found(m, level),
        Found::Call(_) => {} // DSC: roadmap 6c
        Found::Wwv(st) => {
            crate::chan::WWV_STATUS.signal(st);
        }
        Found::Cw { ch, meter } => {
            crate::chan::RTCW_METER.signal(meter);
            if let Some(c) = ch {
                let _ = crate::chan::RTCW_RX_CHAR.try_send((0xFF, c));
            }
        }
        Found::CwSkim { bin, ch } => {
            let _ = crate::chan::RTCW_RX_CHAR.try_send((bin, ch));
        }
        Found::SstvStart(_) | Found::SstvLine(..) | Found::SstvEnd(_) => {}
        Found::Acars(_) => {} // ACARS evicted on hiram-exp
        Found::Scatter(dec) => {
            RAD950_DIAG[3].fetch_add(1, Relaxed);
            if crate::chan::FT8_RX.try_send(dec.to_ft8_decoded()).is_err() {
                DROPPED.fetch_add(1, Relaxed);
            }
            crate::chan::TERM_WAKE.signal(());
        }
        Found::AuxChar(ch) => {
            let _ = crate::chan::RTCW_RX_CHAR.try_send((0xFE, ch));
            crate::chan::TERM_WAKE.signal(());
        }
        Found::HellCol(col) => {
            let _ = crate::chan::RTCW_RX_CHAR.try_send((0xFD, col));
            if col != 0 {
                crate::chan::TERM_WAKE.signal(());
            }
        }
    });
    let at = since_cap.map(|s| s * 1_000 / ferrite_core::decoders::RATE_HZ);
    if let Some(s) = since_cap {
        *s += x.len() as u32;
    }
    let busy = slot.busy();
    if busy && !*heard {
        HEARD.fetch_add(1, Relaxed); // APRS-56.4
        if let Some(ms) = at {
            FIRST_DATA_MS.store(ms, Relaxed); // the start of the chunk it was heard in
            *since_cap = None;
        }
    }
    *heard = busy;
}
/// Diagnostic counters for `DspCmd::Rad950Finish`: `[finishes, last_syms, last_tracks, total_decoded]`.
pub static RAD950_DIAG: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
/// Step 1 RAD950-60 timing, overrun, and LDPC instrumentation (bench builds only).
#[cfg(feature = "bench")]
pub static RAD950_WORK_MAX_US_24M: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_WORK_MAX_US_HI: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_SYM_BLOCKS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_INGEST_OVERRUNS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_FINISH_OVERRUNS: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_FINISH_US: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_FINISH_MAX_US: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "bench")]
pub static RAD950_FINISH_MHZ: AtomicU32 = AtomicU32::new(0);
/// `[prim_attempts, prim_iters, prim_decoded, comp_attempts, comp_iters, comp_decoded]` for the last minute-end decode.
#[cfg(feature = "bench")]
pub static RAD950_STATS: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

/// What the decoder found, to the task that takes it, each in a frame of its own (ferrite#73): built inline, the
/// frames' copies for the queues (a frame, a block, ACARS's) all sat in `feed`'s frame on every block of audio, on
/// the stack the DSP task's interrupt adds to whatever it preempts.
#[inline(never)]
fn frame_found(_b: &[u8]) {}

#[inline(never)]
fn fx25_found(_b: &uafsk::Fx25Block) {}

#[inline(never)]
fn miss_found(_m: &uafsk::Miss, _level: u16) {}

#[cfg(feature = "bench")]
pub static WORK_MAX_US: AtomicU32 = AtomicU32::new(0);


#[inline(never)]
fn signal_rad950_soft(sc: &ferrite_core::rad950::urad950::SoftCandidate) {
    crate::chan::RAD950_SOFT.signal(*sc);
}

#[inline(never)]
fn signal_rad950_coop(rep: &ferrite_core::rad950::CoopRxReport) {
    crate::chan::RAD950_COOP.signal(*rep);
}

#[inline(never)]
fn rad950_finish_sync(slot: &mut Decoder, utc_slot: u32, dial_hz: u32, coop_capture: bool, captured: bool) {
    use ferrite_core::rad950::CoopRxReport;
    // SAFETY: `rad950_finish_sync` is called only from the single-threaded `dsp::task` executor;
    // keeping the scratch report static avoids holding `CoopRxReport` + signal temporaries on the DSP
    // interrupt stack simultaneously with `finish_minute_with_stats`.
    static mut RAD950_FIN_REP: CoopRxReport = CoopRxReport::EMPTY;
    let (d_syms, d_trk, _d_acq) = slot.rad950_diag();
    // SAFETY: single-threaded access from `dsp::task`; reference does not escape this function.
    let rep = unsafe { &mut *core::ptr::addr_of_mut!(RAD950_FIN_REP) };
    rep.utc_slot = utc_slot;
    rep.dial_hz = dial_hz;
    rep.decoded_len = 0;
    rep.soft = None;
    for d in &mut rep.decoded {
        *d = ferrite_core::rad950::urad950::Decoded::EMPTY;
    }
    let (n, fin_stats) = slot.rad950_finish_with_stats(&mut rep.decoded, Some(&mut rep.soft));
    rep.decoded_len = n as u8;
    if let Some(ref sc) = rep.soft {
        signal_rad950_soft(sc);
    }
    if coop_capture && captured {
        signal_rad950_coop(rep);
    }
    RAD950_DIAG[0].fetch_add(1, Relaxed);
    RAD950_DIAG[1].store(d_syms as u32, Relaxed);
    RAD950_DIAG[2].store(d_trk as u32, Relaxed);
    RAD950_DIAG[3].fetch_add(n as u32, Relaxed);
    #[cfg(feature = "bench")]
    {
        if let Some(st) = fin_stats {
            RAD950_STATS[0].store(st.primary_attempts as u32, Relaxed);
            RAD950_STATS[1].store(st.primary_iters as u32, Relaxed);
            RAD950_STATS[2].store(st.primary_decoded as u32, Relaxed);
            RAD950_STATS[3].store(st.compact_attempts as u32, Relaxed);
            RAD950_STATS[4].store(st.compact_iters as u32, Relaxed);
            RAD950_STATS[5].store(st.compact_decoded as u32, Relaxed);
        }
    }
    #[cfg(not(feature = "bench"))]
    let _ = fin_stats;
    for d in &rep.decoded[..n] {
        if crate::chan::RAD950_RX.try_send(*d).is_err() {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
    if n != 0 {
        crate::chan::TERM_WAKE.signal(());
    }
}

#[inline(never)]
fn ft4_finish_sync(slot: &mut Decoder) {
    static mut FT4_OUT: [ferrite_core::uft8::Decoded; ferrite_core::uft8::MAX_DECODED] =
        [ferrite_core::uft8::Decoded::EMPTY; ferrite_core::uft8::MAX_DECODED];
    let out = unsafe { &mut *core::ptr::addr_of_mut!(FT4_OUT) };
    let n = slot.ft4_finish(out);
    RAD950_DIAG[0].fetch_add(1, Relaxed);
    RAD950_DIAG[3].fetch_add(n as u32, Relaxed);
    for d in &out[..n] {
        if crate::chan::FT8_RX.try_send(*d).is_err() {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
    if n != 0 {
        crate::chan::TERM_WAKE.signal(());
    }
}

#[inline(never)]
fn ft8_finish_sync(slot: &mut Decoder, js8: bool, my_packed: u32, peer_packed: u32, meta: u16) {
    // SAFETY: called only from the single-threaded `dsp::task` executor.
    static mut FT8_OUT: [ferrite_core::uft8::Decoded; ferrite_core::uft8::MAX_DECODED] =
        [ferrite_core::uft8::Decoded::EMPTY; ferrite_core::uft8::MAX_DECODED];
    let out = unsafe { &mut *core::ptr::addr_of_mut!(FT8_OUT) };
    let ap = ferrite_core::uft8::ApContext {
        my_packed,
        peer_packed,
        parity: (meta & 1) as u8,
        band_tag: ((meta >> 1) & 0xFF) as u8,
        calling_cq: ((meta >> 9) & 1) != 0,
        center_hz: ((meta >> 10) & 0x3F) * 50,
    };
    let (n, rows) = slot.ft8_finish_with_ap(out, js8, ap);
    RAD950_DIAG[0].fetch_add(1, Relaxed);
    RAD950_DIAG[1].store(rows as u32, Relaxed);
    RAD950_DIAG[3].fetch_add(n as u32, Relaxed);
    for d in &out[..n] {
        if crate::chan::FT8_RX.try_send(*d).is_err() {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
    if n != 0 {
        crate::chan::TERM_WAKE.signal(());
    }
}

#[inline(never)]
fn wspr_finish_sync(slot: &mut Decoder, band_tag: u8) {
    // SAFETY: called only from the single-threaded `dsp::task` executor.
    static mut WSPR_OUT: [ferrite_core::uwspr::Decoded; ferrite_core::uwspr::MAX_DECODED] =
        [ferrite_core::uwspr::Decoded::EMPTY; ferrite_core::uwspr::MAX_DECODED];
    let out = unsafe { &mut *core::ptr::addr_of_mut!(WSPR_OUT) };
    let (n, rows) = slot.wspr_finish_band(band_tag, out);
    RAD950_DIAG[0].fetch_add(1, Relaxed);
    RAD950_DIAG[1].store(rows as u32, Relaxed);
    RAD950_DIAG[3].fetch_add(n as u32, Relaxed);
    for d in &out[..n] {
        if crate::chan::WSPR_RX.try_send(*d).is_err() {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
    if n != 0 {
        crate::chan::TERM_WAKE.signal(());
    }
}

#[embassy_executor::task]
pub async fn task() {
    // The slot lives in this task's future, which is a static: one decoder's memory, whichever is running.
    let mut slot = Decoder::off();
    let mut dec = Decim::new();
    let mut capturing = false;
    // What each side asks for, and what runs (DEC-18).
    let (mut aprs, mut running) = (DecoderKind::Off, DecoderKind::Off);
    // Phased-array narrowband I/Q DDC stream: (on, center_hz, rate_hz)
    let mut phased: Option<(u16, u16)> = None;
    // LINK-13.4: receive audio for the PC, coded from the same samples the decoder gets (the `AUDIO` mode: 0 none, 1
    // µ-law, 2 or 3 the bench's raw stream, LINK-13.9). LINK-13.8: the listening stream's gain is its own, ahead of its
    // coder only (the decoders take the samples as they are).
    let mut listen = 0u8;
    let mut stream = Stream::Off;
    let mut peak = 0i32;
    // APRS-56: the audio's peak over the last 64-128 ms (two 32-half buckets), a missed packet's level
    let mut lvl = (0u16, 0u16);
    let mut halves = 0u32;
    // TERM-44 (decision 315): the bench's receive level meter, on ADC1's 48 kHz samples ahead of `dec`
    let mut meter_on = false;
    #[cfg(feature = "bench")]
    let mut meter: Option<ferrite_core::rxmeter::Meter> = None;
    // PWR-26.9: the APRS slot's squelch (the Radio task's), and the halves left of the capture's tail once it shut
    let (mut sq, mut tail) = (false, 0u32);
    let mut sq_at: Option<embassy_time::Instant> = None;
    let mut heard = false; // APRS-56.4: the demodulator's carrier detect at the last block
    let mut since_cap: Option<u32> = None; // APRS-56.4: decoder samples since the capture began, until data is heard
    loop {
        // TERM-33's signal only in a `tx` bench build: the others never wait on it, nor carry its generators.
        #[cfg(all(feature = "tx", feature = "bench"))]
        let test = TXTEST.wait();
        #[cfg(not(all(feature = "tx", feature = "bench")))]
        let test = core::future::pending::<Option<core::convert::Infallible>>();
        // APRS is evicted on Hiram ARM builds; keep `AFSK_TX` arm pending so the dead 336 B signal &
        // `Burst` future slot are GC'd for extra interrupt stack headroom.
        let afsk_tx = core::future::pending::<Burst>();
        // APRS-56.7: while capturing, a half or, after CAPTURE_DEAD_MS without one, None (the capture is dead)
        let half = async {
            if !capturing {
                return Some(audio::ADC_HALF.wait().await);
            }
            match embassy_futures::select::select(audio::ADC_HALF.wait(), embassy_time::Timer::after_millis(CAPTURE_DEAD_MS)).await {
                embassy_futures::select::Either::First(h) => Some(h),
                embassy_futures::select::Either::Second(()) => None,
            }
        };
        match select4(DSP.receive(), half, afsk_tx, test).await {
            Either4::First(DspCmd::SstvForce(_)) => {}
            Either4::First(cmd @ (DspCmd::Decoder(_) | DspCmd::Audio(_) | DspCmd::Meter(_) | DspCmd::Squelch(_) | DspCmd::Sstv(_) | DspCmd::Acars(_) | DspCmd::Cw(_) | DspCmd::Phased { .. })) => {
                match cmd {
                    DspCmd::Sstv(_) | DspCmd::Acars(_) | DspCmd::Cw(_) => {}
                    DspCmd::Phased { center_hz, rate_hz, on } => {
                        phased = if on { Some((center_hz, rate_hz)) } else { None };
                    }
                    DspCmd::Decoder(k) => aprs = k,
                    DspCmd::Audio(mode) => {
                        if mode != listen {
                            stream.set(mode);
                            dec = decim(mode); // the raw stream takes the data path (decision 316)
                        }
                        listen = mode;
                    }
                    DspCmd::Meter(on) => {
                        meter_on = on && cfg!(feature = "bench");
                        #[cfg(feature = "bench")]
                        {
                            meter = on.then_some(ferrite_core::rxmeter::FRESH);
                        }
                    }
                    DspCmd::Squelch(open) => {
                        if sq && !open {
                            tail = ferrite_core::msg::SQ_TAIL_MS / HALF_MS;
                        }
                        if open && !sq {
                            sq_at = Some(embassy_time::Instant::now());
                        }
                        sq = open;
                    }
                    _ => {}
                }
                let kind = aprs; // DEC-18: AFSK or nothing (DEC-23: the pager is the Radio task's, on the chip's modem)
                let claim = if phased.is_some() { Claim::Phased } else { Claim::None };
                if let Some((c_hz, r_hz)) = phased {
                    if slot.claim() != Claim::Phased {
                        slot.set_phased(c_hz, r_hz);
                        running = DecoderKind::Off;
                    }
                } else if claim != slot.claim() {
                    slot.set(claim, DecoderKind::Off);
                    running = DecoderKind::Off;
                }
                if claim == Claim::None && (kind != running || kind == DecoderKind::Wwv || kind == DecoderKind::ToneCal) {
                    running = kind;
                    slot.set(Claim::None, kind);
                }
                // PWR-26.9: AFSK only while the APRS slot's squelch is open, and its tail; the pager decoder always
                let want = claim != Claim::None || kind != DecoderKind::Off && (kind != DecoderKind::Afsk || sq || tail != 0) || listen != 0 || meter_on; #[cfg(feature = "usb-audio")] let want = want || crate::board::rx_tap_on(); // LINK-78: the RM-08's USB sound card
                if want && !capturing {
                    clock::for_audio().await; // PWR-26.4: the speed first, never under a running capture
                    adc::init();
                    dec = decim(listen);
                    audio::capture_start();
                    if running == DecoderKind::Afsk {
                        CAPTURES.fetch_add(1, Relaxed);
                        since_cap = Some(0);
                    }
                    // PWR-26.9.1: how long after the squelch opened the capture started (the readback's `decode` line),
                    // to check it lands well inside a packet's TX delay
                    if let Some(at) = sq_at.take() {
                        let ms = at.elapsed().as_millis() as u32;
                        CAPTURE_MS.store(ms, Relaxed);
                        CAPTURE_MAX_MS.fetch_max(ms, Relaxed);
                    }
                } else if !want && capturing {
                    audio::capture_stop();
                }
                capturing = want; #[cfg(feature = "usb-audio")] if crate::tasks::link::head_tx_on() { head_tx(capturing, &mut dec, listen).await } // LINK-13.2: the RM-08's remote head
            }
            Either4::First(DspCmd::Rad950Finish { utc_slot, dial_hz, coop_capture }) => {
                if matches!(running, DecoderKind::Rad950 | DecoderKind::Rad950_60) {
                    #[cfg(feature = "bench")]
                    let (fin_t0, fin_mhz, late_before) = (
                        embassy_time::Instant::now(),
                        crate::hal::clock::mhz(),
                        crate::hal::audio::ADC_LATE.load(Relaxed),
                    );
                    let captured = capturing;
                    if capturing {
                        audio::capture_stop();
                    }
                    rad950_finish_sync(&mut slot, utc_slot, dial_hz, coop_capture, captured);
                    #[cfg(feature = "bench")]
                    {
                        let fin_us = fin_t0.elapsed().as_micros().min(u32::MAX as u64) as u32;
                        RAD950_FINISH_US.store(fin_us, Relaxed);
                        RAD950_FINISH_MAX_US.fetch_max(fin_us, Relaxed);
                        RAD950_FINISH_MHZ.store(fin_mhz, Relaxed);
                    }
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                    #[cfg(feature = "bench")]
                    {
                        let late_after = crate::hal::audio::ADC_LATE.load(Relaxed);
                        RAD950_FINISH_OVERRUNS.fetch_add(late_after.wrapping_sub(late_before), Relaxed);
                    }
                }
            }
            Either4::First(DspCmd::Rad950Reset) => {
                if matches!(running, DecoderKind::Rad950 | DecoderKind::Rad950_60) {
                    if capturing {
                        audio::capture_stop();
                    }
                    slot.rad950_reset();
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::Rad950Subslot) => {
                if running == DecoderKind::Rad950_60 {
                    slot.rad950_start_subslot();
                }
            }
            Either4::First(cmd @ (DspCmd::Ft8Finish { .. } | DspCmd::Js8Finish)) => {
                if running == DecoderKind::Ft8 {
                    if capturing {
                        audio::capture_stop();
                    }
                    let (js8, my_p, peer_p, meta) = match cmd {
                        DspCmd::Ft8Finish { my_packed, peer_packed, meta } => (false, my_packed, peer_packed, meta),
                        _ => (true, 0, 0, 0),
                    };
                    ft8_finish_sync(&mut slot, js8, my_p, peer_p, meta);
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::Ft4Finish) => {
                if running == DecoderKind::Ft4 {
                    if capturing {
                        audio::capture_stop();
                    }
                    ft4_finish_sync(&mut slot);
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::Ft4Reset) => {
                if running == DecoderKind::Ft4 {
                    if capturing {
                        audio::capture_stop();
                    }
                    slot.ft4_reset();
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::Ft8Reset) => {
                if running == DecoderKind::Ft8 {
                    if capturing {
                        audio::capture_stop();
                    }
                    slot.ft8_reset();
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::WsprFinish(band_tag)) => {
                if running == DecoderKind::Wspr {
                    if capturing {
                        audio::capture_stop();
                    }
                    wspr_finish_sync(&mut slot, band_tag);
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::WsprReset) => {
                if running == DecoderKind::Wspr {
                    if capturing {
                        audio::capture_stop();
                    }
                    slot.wspr_reset();
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::ToneCalFinish) => {
                if running == DecoderKind::ToneCal {
                    if capturing {
                        audio::capture_stop();
                    }
                    let res = slot.tone_cal_finish();
                    if let Some(r) = res {
                        if r.slope_1e4 != 0 {
                            crate::chan::REG40_SLOPE_1E4.store(r.slope_1e4, Relaxed);
                        }
                    }
                    crate::chan::TONE_CAL_DONE.signal(res);
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                } else {
                    // Never leave UI hanging in `SelfCalPhase::Measuring` if a late `ToneCalFinish` arrives.
                    crate::chan::TONE_CAL_DONE.signal(None);
                }
            }
            Either4::First(DspCmd::ScatterFinish) => {
                if matches!(
                    running,
                    DecoderKind::ScatterMsk
                        | DecoderKind::ScatterIscatA
                        | DecoderKind::ScatterIscatB
                        | DecoderKind::ScatterJt4
                ) {
                    if capturing {
                        audio::capture_stop();
                    }
                    if let Some(d) = slot.scatter_finish() {
                        RAD950_DIAG[3].fetch_add(1, Relaxed);
                        if crate::chan::FT8_RX.try_send(d.to_ft8_decoded()).is_err() {
                            DROPPED.fetch_add(1, Relaxed);
                        }
                        crate::chan::TERM_WAKE.signal(());
                    }
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::ScatterReset) => {
                if matches!(
                    running,
                    DecoderKind::ScatterMsk
                        | DecoderKind::ScatterIscatA
                        | DecoderKind::ScatterIscatB
                        | DecoderKind::ScatterJt4
                ) {
                    if capturing {
                        audio::capture_stop();
                    }
                    slot.scatter_reset();
                    if capturing {
                        clock::for_audio().await;
                        adc::init();
                        dec = decim(listen);
                        audio::capture_start();
                    }
                }
            }
            Either4::First(DspCmd::Beep { .. }) => {} // beeps are the BK4829's (SND-11)
            Either4::Second(None) => {
                // APRS-56.7: running with no samples: started again from scratch, and counted
                audio::capture_stop();
                adc::init();
                audio::capture_start();
                CAPTURE_RESTARTS.fetch_add(1, Relaxed);
            }
            Either4::Second(Some(half)) => {
                // APRS-56.4: the half's wake and work times, bench builds only (decision 363)
                #[cfg(feature = "bench")]
                let (t0, mhz) = (crate::hal::time::cycles(), crate::hal::clock::mhz().max(1));
                #[cfg(feature = "bench")]
                WAKE_MAX_US.fetch_max(t0.wrapping_sub(crate::hal::audio::ADC_AT.load(Relaxed)) / mhz, Relaxed);
                // PWR-26.4: a capture that started at 24 MHz (the governor didn't answer in time) gets the build's
                // speed: stopped, the speed asked for, started again; looked at every 10 s.
                halves = halves.wrapping_add(1);
                // PWR-26.9: the squelch shut and its tail done: AFSK's capture stops (the build's speed may go)
                if tail != 0 {
                    tail -= 1; #[cfg(feature = "usb-audio")] if tail == 0 && crate::board::rx_tap_on() { tail = 1; } // LINK-78: held while the USB sound card streams
                    if tail == 0 && !sq && running == DecoderKind::Afsk && listen == 0 && !meter_on {
                        audio::capture_stop();
                        capturing = false;
                        continue;
                    }
                }
                if halves.is_multiple_of(RECHECK_HALVES) && clock::is_low() && clock::AUDIO_RAISES.load(Relaxed) {
                    audio::capture_stop();
                    clock::for_audio().await;
                    dec = decim(listen);
                    audio::capture_start();
                    continue;
                }
                if crate::chan::POLAR_MIC_ACTIVE.load(Relaxed) {
                    continue;
                }
                process_half(
                    half,
                    halves,
                    #[cfg(feature = "bench")]
                    running,
                    &mut dec,
                    #[cfg(feature = "bench")]
                    &mut meter,
                    &mut peak,
                    &mut lvl,
                    &mut stream,
                    &mut slot,
                    &mut heard,
                    &mut since_cap,
                    #[cfg(feature = "bench")]
                    t0,
                    #[cfg(feature = "bench")]
                    mhz,
                );
            }
            Either4::Fourth(None) => {} // a stop with nothing playing
            #[cfg(not(all(feature = "tx", feature = "bench")))]
            Either4::Fourth(Some(never)) => match never {},
            #[cfg(all(feature = "tx", feature = "bench"))]
            Either4::Fourth(Some((g, eq))) => {
                if capturing {
                    audio::capture_stop();
                }
                dsp_own_frame(play_test(g, eq)).await;
                if capturing {
                    clock::for_audio().await;
                    dec = decim(listen);
                    audio::capture_start();
                }
            }
            Either4::Third(frame) => {
                if capturing {
                    audio::capture_stop();
                }
                dsp_own_frame(play(&frame)).await;
                // PWR-26.9.1: a digipeater's copy comes back before the squelch's open reaches here (Alex, Nov 4,
                // clear: the speaker broke squelch on the echo, nothing framed): capture now, whatever the squelch.
                if running == DecoderKind::Afsk {
                    tail = tail.max(ferrite_core::msg::AFTER_TX_MS / HALF_MS);
                }
                let want = capturing || running == DecoderKind::Afsk;
                if want {
                    clock::for_audio().await;
                    if !capturing {
                        adc::init();
                    }
                    dec = decim(listen);
                    audio::capture_start();
                }
                capturing = want;
                AFSK_DONE.signal(true);
                crate::chan::TERM_WAKE.signal(()); // the UI task's APRS unkeys now, not at its next 20 ms pass
            }
        }
    }
}

/// ferrite#471 (as the UI task's SBAR-23 wrapper): a future polled from a function never inlined, so its locals (a
/// burst's encoding, a picture's rows) live in that frame while it plays, not in the task's poll frame on every block
/// of audio. Here, not shared with the UI task's, so it stays in the zero-wait flash with this task (memory.x).
struct OwnFrame<F>(F);

impl<F: core::future::Future> core::future::Future for OwnFrame<F> {
    type Output = F::Output;
    #[inline(never)]
    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
        // SAFETY: a plain projection to the only field, which is never moved out of the pinned wrapper.
        unsafe { self.map_unchecked_mut(|s| &mut s.0) }.poll(cx)
    }
}

/// One frame out of DAC1: both halves filled, then each half refilled as it goes out; mid-scale after the last
/// sample, and stopped once that has played too.
async fn play(f: &Burst) {
    // The TX delay's flags first: the transmitter's key-up fits in them. FX.25 (APRS-45) when a frame alone asks
    // for it; KISS-14: a client's frames back to back.
    let cfg = afsk_tx_at(f.txdelay_10ms as u16 * 10, f.level);
    let mut enc = None;
    let mut m = uafsk::Modulator::from_bits(burst_bits(&f.b[..f.len as usize], f.fx25, &cfg, &mut enc), cfg);
    let fill = |half: usize, m: &mut uafsk::Modulator<TxBits>| -> bool {
        let mut more = true;
        for d in &audio::DAC_BUF[half * BLOCK_DAC..(half + 1) * BLOCK_DAC] {
            let s = if more { m.next() } else { None };
            more &= s.is_some();
            d.store(to_dac(s.unwrap_or(0)), Relaxed);
        }
        more
    };
    let mut more = fill(0, &mut m) && fill(1, &mut m);
    clock::for_audio().await; // PWR-26.4
    audio::DAC_HALF.reset();
    audio::play_start();
    // After the modulator ends: one half of silence written, then wait for it to play.
    let mut tail = 2;
    while tail > 0 {
        let half = audio::DAC_HALF.wait().await as usize;
        if more {
            more = fill(half, &mut m);
        } else {
            fill(half, &mut m);
            tail -= 1;
        }
    }
    audio::play_stop();
}

/// Non-inlined future wrapper local to `tasks::dsp` so interrupt-executor `play`/`play_test` frames stay in fast flash.
struct DspOwnFrame<F>(F);

impl<F: core::future::Future> core::future::Future for DspOwnFrame<F> {
    type Output = F::Output;
    #[inline(never)]
    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
        // SAFETY: a plain projection to the only field, which is never moved out of the pinned wrapper.
        unsafe { self.map_unchecked_mut(|s| &mut s.0) }.poll(cx)
    }
}

fn dsp_own_frame<F: core::future::Future>(f: F) -> DspOwnFrame<F> {
    DspOwnFrame(f)
}

/// TERM-33, TERM-34: the test signal out of DAC1 until [`TXTEST`] says stop (None); a new generator (Some) takes
/// over from the next half filled, DAC1 still running (the suite's steps). Each generator loops or ends in silence
/// by itself. Then a half of silence, and stopped once that has played. TERM-33.16: the samples through the
/// equaliser asked for (its 380-byte delay line lives here, in the DSP task's future: bench builds only).
#[cfg(all(feature = "tx", feature = "bench"))]
async fn play_test(mut g: ferrite_core::txtest::Gen, eq: ferrite_core::txeq::Eq) {
    use ferrite_core::txeq::Fir;
    let mut fir = Fir::new(eq);
    let fill = |half: usize, g: Option<&mut ferrite_core::txtest::Gen>, fir: &mut Fir| match g {
        Some(g) => {
            for d in &audio::DAC_BUF[half * BLOCK_DAC..(half + 1) * BLOCK_DAC] {
                d.store(to_dac(fir.run(g.sample())), Relaxed);
            }
        }
        None => {
            for d in &audio::DAC_BUF[half * BLOCK_DAC..(half + 1) * BLOCK_DAC] {
                d.store(to_dac(0), Relaxed);
            }
        }
    };
    fill(0, Some(&mut g), &mut fir);
    fill(1, Some(&mut g), &mut fir);
    clock::for_audio().await; // PWR-26.4
    audio::DAC_HALF.reset();
    audio::play_start();
    loop {
        use embassy_futures::select::{select, Either};
        match select(audio::DAC_HALF.wait(), TXTEST.wait()).await {
            Either::First(half) => fill(half as usize, Some(&mut g), &mut fir),
            Either::Second(Some((next, e))) => {
                g = next;
                if e != fir.eq() {
                    fir = Fir::new(e);
                }
            }
            Either::Second(None) => break,
        }
    }
    // Both halves silent, so whichever plays next is mid-scale; then off.
    for _ in 0..2 {
        let half = audio::DAC_HALF.wait().await as usize;
        fill(half, None, &mut fir);
    }
    audio::play_stop();
}

/// LINK-13.2 (the RM-08's USB sound card): the remote head's mic into the transmitter, while a remote key-up from the
/// cable's session holds it keyed and the host streams (`head_tx_on`, the RM-08's link task), as an APRS burst
/// plays: the capture paused, DAC1 played from the sound card's OUT stream (`head_next`: silent until its prebuffer
/// is in and whenever it runs short) with PC12 high, so into the BK4829's mic input, until either ends (looked at
/// each half); then the gate shut, a half of silence, DAC1 and PC12 off, and the capture back.
#[cfg(feature = "usb-audio")]
async fn head_tx(capturing: bool, dec: &mut Decim, listen: u8) {
    use crate::tasks::link::{head_next, head_start, head_stop, head_tx_on, HeadPlay};
    let fill = |half: usize, p: &mut HeadPlay, on: bool| {
        for d in &audio::DAC_BUF[half * BLOCK_DAC..(half + 1) * BLOCK_DAC] {
            d.store(to_dac(if on { head_next(p) } else { 0 }), Relaxed);
        }
    };
    if capturing {
        audio::capture_stop();
    }
    let mut p = head_start();
    fill(0, &mut p, true);
    fill(1, &mut p, true);
    clock::for_audio().await; // PWR-26.4
    audio::DAC_HALF.reset();
    audio::play_start();
    while head_tx_on() {
        let half = audio::DAC_HALF.wait().await as usize;
        fill(half, &mut p, true);
    }
    head_stop();
    // Both halves silent, so whichever plays next is mid-scale; then off (PC12 low first).
    for _ in 0..2 {
        let half = audio::DAC_HALF.wait().await as usize;
        fill(half, &mut p, false);
    }
    audio::play_stop();
    if capturing {
        clock::for_audio().await;
        adc::init();
        *dec = decim(listen);
        audio::capture_start();
    }
}
