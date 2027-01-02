//! Input sampler: the knob every 2 ms, the keys every 10 ms (debounced; press and release); while the screen is
//! dark, one turn every 25 ms for both (PWR-26.17: a key or knob step there only wakes it; PTT acts). It
//! runs on its own interrupt executor, above the Radio task's, so neither a slow redraw nor a busy scan makes it
//! miss a knob step or a key;
//! the UI task owns what the keys mean.
//!
//! With the keys, the side connector's speaker-mic detect (PC15, SND-12): stock's boot check, then its 10 ms poll
//! and four-reading debounce (`ferrite_core::acc`). The state goes to [`ACCESSORY`]; each change to the Radio task,
//! which owns the audio switches (PE1, PB8).

use crate::board::{ACC_DET, ENC_A, ENC_B, KEY_DIRECT0, KEY_DIRECT1, KEY_DRIVE, KEY_PTT, KEY_SENSE, KEY_SIDE1, KEY_SIDE2};
use crate::bus::{BusyDelay, In, Out};
use crate::chan::{
    Input, ACCESSORY, INPUT, POLAR_MIC_ACTIVE, RAD950_KEYED, RADIO, RTCW_BT_PADDLES, RTCW_KEYER_ACTIVE,
    RTCW_KEYER_CFG, RTCW_KEY_DOWN, RTCW_MACRO_BUF, RTCW_MACRO_BUSY, RTCW_MACRO_SEQ,
    RTCW_SIDETONE_ON, RTCW_TX_ECHO, RTCW_TX_HOLD, RTCW_TX_READY, SCREEN_DARK,
};
use crate::hal::gpio::Mode;
use core::sync::atomic::Ordering::{Acquire, Relaxed};
use embassy_time::{Duration, Instant, Timer};
use ferrite_core::acc::AccDet;
use ferrite_core::msg::RadioCmd;
use ferrite_core::keys::{CODE_PTT_A, CODE_PTT_B, CODE_PTT_VFO, DIRECT, GROUND_ROW, ROWS};
use ferrite_core::urtcw::{
    AccDetPinMode, IambicKeyer, KeyerConfig, KeyerMode, PaddleInput, PaddleSource, PendingKeying,
    PogoPortDecoder, PogoSample,
};
use keypad::{Encoder, Keys, Matrix};

struct CwKeyerRt {
    was_active: bool,
    tone_on: bool,
    tone_pitch: u16,
    tone_vol: u8,
    last_macro_seq: u16,
    port: PogoPortDecoder,
    pending: PendingKeying,
}

impl CwKeyerRt {
    const fn new() -> Self {
        Self {
            was_active: false,
            tone_on: false,
            tone_pitch: 700,
            tone_vol: 0,
            last_macro_seq: 0,
            port: PogoPortDecoder::new(),
            pending: PendingKeying::new(),
        }
    }
}

/// Quadrature steps per click: 2 on the RT-950 Pro's channel knob (20 clicks a turn; with 4, only every other
/// click counted on the radio, Oct 12, 2026).
const PER_DETENT: i8 = 2;

/// PWR-26.17: after a knob step seen in the slow turn, the full speed for this long (ms), whatever the screen.
const FAST_AFTER_MS: u32 = 1000;
/// PWR-26.17: the turn: the knob's pins (a fast spin changes them about every 8 ms), and the keys' scan.
const KNOB_MS: u32 = 2;
const KEYS_MS: u32 = 10;
/// The dark screen's one turn for both: a key is seen in 25-50 ms (two readings to debounce).
const DARK_MS: u32 = 25;

#[embassy_executor::task]
pub async fn task() {
    for p in KEY_DRIVE {
        p.output(true, Mode::OutOd); // open drain: two keys in one column cannot short two rows
    }
    for p in KEY_SENSE.into_iter().chain([KEY_DIRECT0, KEY_DIRECT1, KEY_PTT, KEY_SIDE1, KEY_SIDE2, ENC_A, ENC_B]) {
        p.config(Mode::InPu);
    }
    let mut matrix = Matrix::new(
        KEY_DRIVE.map(Out),
        KEY_SENSE.map(In),
        [In(KEY_DIRECT0), In(KEY_DIRECT1)],
        Some(GROUND_ROW),
        ROWS,
        DIRECT,
        20,
    );
    let ptt = [(KEY_PTT, CODE_PTT_A), (KEY_SIDE1, CODE_PTT_B), (KEY_SIDE2, CODE_PTT_VFO)];
    // 20 ms debounce; press and release only: long press and repeat are the UI's (ferrite-app's KeyTracker,
    // KEY-3, KEY-4), which also handles keys held together.
    let mut keys = Keys::new(2, 0, 0);
    let mut enc = Encoder::new(PER_DETENT);
    // KEY-24: A before B again (Nov 9, 2026, reversing Oct 19's B before A: Alex, "turns the wrong way").
    enc.update(ENC_A.read(), ENC_B.read());
    // SND-12: PC15 (board::init made it an input with its pull-up) with the keys: stock's boot check, then its
    // debounce. What the Radio task has been told: it starts with PE1 low, nothing connected; a full queue is
    // tried again on the next poll.
    let mut acc = AccDet::new();
    let mut told = false;
    // PWR-26.17: the knob every 2 ms (was 1: 1000 wakes a second were about 5 % of the CPU at 24 MHz); while the
    // screen is dark one turn every 25 ms for keys and knob. The knob isn't decoded there: any change on its pins is
    // one step, which only wakes the screen (DISP-22's wake), and the full speed follows for FAST_AFTER_MS.
    let (mut ms, mut keys_at, mut fast_until, mut rad950_blank_until) = (0u32, 0u32, 0u32, 0u32);
    let mut ab = (ENC_A.read(), ENC_B.read());
    // Held across awaits in the input task's static future. No other task can borrow either object.
    let mut keyer = IambicKeyer::new(KeyerConfig::default_const());
    let mut rt = CwKeyerRt::new();
    let mut cw_was = false;
    let mut next = Instant::now();
    loop {
        let cw_active = RTCW_KEYER_ACTIVE.load(Relaxed);
        if cw_active || cw_was {
            cw_was = cw_active;
            if let Some((want_tone, pitch_hz, vol)) = cw_keyer_tick(&mut keyer, &mut rt, cw_active) {
                cw_update_tone(&mut rt, want_tone, pitch_hz, vol);
            }
        }
        if RAD950_KEYED.load(Relaxed) {
            rad950_blank_until = ms.wrapping_add(100);
        }
        let rad950_blank = RAD950_KEYED.load(Relaxed) || (ms.wrapping_sub(rad950_blank_until) as i32) < 0;
        let slow = !cw_active && SCREEN_DARK.load(Relaxed) && ms.wrapping_sub(fast_until) as i32 >= 0;
        if !cw_active || (ms & 1) == 0 {
            let now_ab = (ENC_A.read(), ENC_B.read());
            let d = enc.update(now_ab.0, now_ab.1);
            if !rad950_blank {
                if slow {
                    if now_ab != ab {
                        let _ = INPUT.try_send(Input::Knob(1));
                        fast_until = ms.wrapping_add(FAST_AFTER_MS);
                    }
                } else if d != 0 {
                    let _ = INPUT.try_send(Input::Knob(d));
                }
            }
            ab = now_ab;
        }
        if ms.wrapping_sub(keys_at) as i32 >= 0 {
            keys_at = ms.wrapping_add(if slow { DARK_MS } else { KEYS_MS });
            let raw = if rad950_blank {
                // Suppress HF RF-induced phantom keypad/side-key glitches during autonomous RAD950 TX bursts.
                // During PTT-held RTSSB Polar EER voice (`POLAR_MIC_ACTIVE`), keep reading physical PTT pins
                // so holding PTT stays keyed and releasing PTT cleanly unkeys!
                let mut r = 0u32;
                if POLAR_MIC_ACTIVE.load(Relaxed) {
                    for (p, code) in ptt {
                        if !p.read() {
                            r |= 1 << code;
                        }
                    }
                }
                r
            } else {
                let mut r = matrix.scan(&mut BusyDelay);
                let pogo_cw = crate::chan::RTCW_POGO_PADDLE.load(Relaxed);
                for (p, code) in ptt {
                    if pogo_cw && code == CODE_PTT_VFO {
                        continue; // PE6 is owned by the CW Pogo/K1 Dit paddle; never fire FM PTT toast/unkey.
                    }
                    if !p.read() {
                        r |= 1 << code;
                    }
                }
                r
            };
            keys.tick(raw, |e| INPUT.try_send(Input::Key(e)).is_ok());
            if !rad950_blank && !crate::chan::RTCW_POGO_PADDLE.load(Relaxed) {
                acc_poll(&mut acc, &mut told);
            }
        }
        let step = if cw_active { 1 } else if slow { DARK_MS } else { KNOB_MS };
        ms = ms.wrapping_add(step);
        next += Duration::from_millis(step as u64);
        if next < Instant::now() {
            next = Instant::now(); // behind (a long interrupt): no burst of turns to catch up
        }
        Timer::at(next).await;
    }
}

#[inline(never)]
fn cw_sync_macro(keyer: &mut IambicKeyer, rt: &mut CwKeyerRt) {
    critical_section::with(|cs| {
        let buf = RTCW_MACRO_BUF.borrow_ref(cs);
        if buf.is_empty() {
            keyer.abort_macro();
            rt.pending.reset();
        } else {
            keyer.send_text(buf.as_bytes());
        }
    });
}

#[inline(never)]
fn cw_update_tone(rt: &mut CwKeyerRt, want_tone: bool, pitch_hz: u16, sidetone_vol: u8) {
    if want_tone {
        if !rt.tone_on || rt.tone_pitch != pitch_hz || rt.tone_vol != sidetone_vol {
            rt.tone_on = true;
            rt.tone_pitch = pitch_hz;
            rt.tone_vol = sidetone_vol;
            crate::hal::tone::start_keep_ch2(pitch_hz as u32, sidetone_vol);
        }
    } else if rt.tone_on {
        rt.tone_on = false;
        crate::hal::tone::stop_keep_ch2();
    }
}

#[inline(never)]
fn cw_poll_paddles(rt: &mut CwKeyerRt, paddle_src: PaddleSource, cat_usb: bool) -> PaddleInput {
    let bt = RTCW_BT_PADDLES.load(Relaxed);
    let sample = PogoSample {
        btn: PaddleInput { dit: !KEY_DIRECT0.read(), dah: !KEY_DIRECT1.read() },
        bt: PaddleInput { dit: (bt & 1) != 0, dah: (bt & 2) != 0 },
        ser: PaddleInput { dit: (bt & 4) != 0, dah: (bt & 8) != 0 },
        pe6_low: !KEY_SIDE2.read(),
        acc_det_low: !ACC_DET.read(),
        pc11_low: !crate::hal::gpio::pin(crate::hal::gpio::GPIOC, 11).read(),
    };
    let link_busy = crate::chan::LINK_VALID.load(Relaxed);
    let prev_owner = rt.port.owner();
    let (paddle, pin_mode) = rt.port.poll_1ms(paddle_src, cat_usb, link_busy, sample);
    if let Some(m) = pin_mode {
        ACC_DET.config(match m {
            AccDetPinMode::InPu => Mode::InPu,
            AccDetPinMode::InFloat => Mode::InFloat,
        });
    }
    if rt.port.owner() != prev_owner {
        rt.pending.clear_queue();
    }
    paddle
}

/// Real-time 1 ms CW keyer & `DAC1` sidetone engine running at `PRIO_INPUT = 5` (above DSP, Radio, and UI).
/// Immune to LCD SPI draws and 52-channel FFT Skimmer CPU load; holds off element #1 until `RTCW_TX_READY`
/// confirms the TX relay, BK4829, and speaker amp have settled so the first dit is never clipped.
#[inline(never)]
fn cw_keyer_tick(keyer: &mut IambicKeyer, rt: &mut CwKeyerRt, active: bool) -> Option<(bool, u16, u8)> {
    if !active {
        if rt.was_active {
            rt.was_active = false;
            keyer.reset();
            rt.pending.reset();
            if rt.port.reset().is_some() {
                ACC_DET.config(Mode::InPu);
            }
            RTCW_KEY_DOWN.store(false, Relaxed);
            RTCW_TX_HOLD.store(false, Relaxed);
            RTCW_SIDETONE_ON.store(false, Relaxed);
            RTCW_MACRO_BUSY.store(false, Relaxed);
            return Some((false, 0, 0));
        }
        return None;
    }
    if !rt.was_active {
        rt.was_active = true;
        keyer.reset();
        rt.pending.reset();
        if rt.port.reset().is_some() {
            ACC_DET.config(Mode::InPu);
        }
        rt.last_macro_seq = RTCW_MACRO_SEQ.load(Acquire);
    }

    // Unpack live keyer config pushed atomically from UI task.
    const MODES: [KeyerMode; 5] = [KeyerMode::IambicB, KeyerMode::IambicA, KeyerMode::Ultimatic, KeyerMode::Straight, KeyerMode::Bug];
    const SRCS: [PaddleSource; 4] = [PaddleSource::Auto, PaddleSource::SideButtons, PaddleSource::AccPort, PaddleSource::Serial];
    let cfg = RTCW_KEYER_CFG.load(Relaxed);
    let wpm = ((cfg & 0xFF) as u8).clamp(5, 45);
    let mode = MODES[((cfg >> 8) as usize & 0x0F).min(4)];
    let practice = ((cfg >> 12) & 1) != 0;
    let reverse = ((cfg >> 13) & 1) != 0;
    let paddle_src = SRCS[((cfg >> 14) as usize) & 0x03];
    let cat_usb = ((cfg >> 16) & 1) != 0;
    let tx_ok = ((cfg >> 17) & 1) != 0;
    let sidetone_vol = (((cfg >> 18) & 0x0F) as u8).min(11);
    let pitch_hz = (((cfg >> 22) & 0x3FF) as u16).clamp(400, 900);

    keyer.cfg.wpm = wpm;
    keyer.cfg.mode = mode;
    keyer.cfg.practice = practice || !tx_ok;
    keyer.cfg.reverse_paddles = reverse;

    let m_seq = RTCW_MACRO_SEQ.load(Acquire);
    if m_seq != rt.last_macro_seq {
        rt.last_macro_seq = m_seq;
        cw_sync_macro(keyer, rt);
    }

    let paddle = cw_poll_paddles(rt, paddle_src, cat_usb);

    // Semi-break-in T/R pre-key gate: when live TX is requested from idle, latch `RTCW_TX_HOLD`
    // and wait for `Radio::rtcw_tx()` to settle the relay + BK4829 + speaker amp (`RTCW_TX_READY`)
    // before starting element #1, eliminating first-dit clipping on both sidetone and RF.
    let live_tx = !practice && tx_ok;
    let tx_ready = RTCW_TX_READY.load(Acquire);
    // Do not turn a held paddle or the remainder of a macro into another key-up after a cut.
    if crate::chan::RTCW_TX_INHIBIT.load(Acquire) {
        keyer.reset();
        rt.pending.reset();
        RTCW_KEY_DOWN.store(false, Relaxed);
        RTCW_TX_HOLD.store(false, Relaxed);
        RTCW_SIDETONE_ON.store(false, Relaxed);
        RTCW_MACRO_BUSY.store(false, Relaxed);
        if !paddle.dit && !paddle.dah {
            crate::chan::RTCW_TX_INHIBIT.store(false, core::sync::atomic::Ordering::Release);
        }
        return Some((false, pitch_hz, sidetone_vol));
    }

    let tick = rt.pending.tick_1ms(keyer, paddle, live_tx, tx_ready);
    if tick.wake_tx {
        // Wake UI task immediately so `RtcwTx` dispatches without waiting for next poll.
        let _ = INPUT.try_send(Input::Knob(0));
    }
    if let Some(ch) = tick.out.echoed_char {
        RTCW_TX_ECHO.store(ch, Relaxed);
    }

    RTCW_KEY_DOWN.store(tick.out.rf_key_down, Relaxed);
    RTCW_TX_HOLD.store(tick.out.tx_hold, Relaxed);
    RTCW_SIDETONE_ON.store(tick.out.sidetone_on, Relaxed);
    RTCW_MACRO_BUSY.store(keyer.macro_active(), Relaxed);

    let want_tone = tick.out.sidetone_on && sidetone_vol > 0;
    Some((want_tone, pitch_hz, sidetone_vol))
}

/// SND-12: one reading of PC15 into the debounce, the state to [`ACCESSORY`], a change to the Radio task.
#[inline(never)]
fn acc_poll(acc: &mut AccDet, told: &mut bool) {
    acc.poll(!ACC_DET.read());
    ACCESSORY.store(acc.pack(), Relaxed);
    if acc.on() != *told && RADIO.try_send(RadioCmd::Accessory(acc.on())).is_ok() {
        *told = acc.on();
    }
}
